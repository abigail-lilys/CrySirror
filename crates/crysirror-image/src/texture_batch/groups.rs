// SPDX-License-Identifier: MPL-2.0
//! Ordered offscreen composites. All sources remain immutable until the
//! complete batch has passed the cancellation fence.
use super::*;
use super::gl_effect::{self, Stage};

pub struct Mask {
    pub size: [u32; 2],
    pub source: Arc<[u8]>,
    pub origin: [f32; 2],
}
impl Mask {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.origin.iter().all(|v| v.is_finite())
                && self.size.iter().all(|n| *n > 0)
                && crate::rgba_len(self.size[0], self.size[1])? == self.source.len(),
            "invalid capture mask"
        );
        Ok(())
    }
    /// Bilinear mask alpha in 0..=1 at a fragment centre. `inclusive`
    /// accepts the far edge like the mask-composite shader; the stencil quad
    /// covers a half-open rectangle.
    pub(super) fn alpha(&self, x: i32, y: i32, inclusive: bool) -> f32 {
        let [w, h] = self.size;
        let (u, v) = (x as f32 - self.origin[0], y as f32 - self.origin[1]);
        let (fw, fh) = (w as f32 - 0.5, h as f32 - 0.5);
        let inside = |t: f32, e: f32| t >= -0.5 && if inclusive { t <= e } else { t < e };
        if !inside(u, fw) || !inside(v, fh) {
            return 0.;
        }
        let sample = |i: i32, j: i32| {
            let x = i.clamp(0, w as i32 - 1) as usize;
            let y = j.clamp(0, h as i32 - 1) as usize;
            [self.source[4 * (y * w as usize + x) + 3] as f32; 4]
        };
        bilinear_at(u, v, sample)[3] / 255.
    }
}

pub enum Command {
    Draw(Draw),
    /// Resolve an immutable mesh against the current group's premultiplied
    /// target at this point in the command stream.
    Backdrop(Box<dyn Fn([u32; 2], &[u8], &dyn Fn() -> Result<()>) -> Result<Draw> + Send + Sync>),
    /// Draw in place into the current group's target with its own stencil
    /// plane (2D mesh batches); the active stencil test, if any, is passed
    /// as the host stencil clip.
    Paint(Box<dyn Fn(Paint) -> Result<()> + Send + Sync>),
    /// Write the mask's alpha test into the current target's stencil and
    /// enable the test, or disable it with `None`.
    Stencil(Option<(Mask, u8)>),
    /// Redirect drawing to a cleared offscreen target with its own stencil.
    Begin,
    /// Filter the innermost offscreen target as stored, then draw it into
    /// its parent without the stencil test.
    Composite {
        mask: Option<Mask>,
        effects: Vec<Stage>,
        /// Noise seed of this composite.
        seed: f32,
        opacity: u8,
        blend: Blend,
        clip: Option<[i32; 4]>,
    },
}

/// Replay `commands` like the GLES adaptor: every target is RGBA8 as
/// stored by the blend unit, groups left open at the end are discarded and
/// the stencil test applies to layer draws only.
/// The target handed to [`Command::Paint`].
pub struct Paint<'a> {
    pub size: [u32; 2],
    pub rgba: &'a mut [u8],
    /// The paint's own stencil plane, persistent per target group.
    pub stencil: &'a mut [u8],
    /// The adaptor's stencil test plane (1 where drawing is allowed).
    pub test: Option<&'a [u8]>,
    pub check: &'a dyn Fn() -> Result<()>,
}

pub fn render_commands(
    size: [u32; 2],
    clear: [u8; 4],
    commands: &[Command],
    straight: bool,
    check: &dyn Fn() -> Result<()>,
) -> Result<Vec<u8>> {
    let [w, h] = size;
    let len = crate::rgba_len(w, h)?;
    ensure!(
        w > 0 && h > 0 && len <= 64 << 20 && commands.len() <= 2048,
        "texture command budget"
    );
    let pixels = len / 4;
    let mut remaining = 128u64 << 20;
    // Parent targets with their stencil planes; `None` is a cleared plane.
    let mut stack: Vec<(Vec<u8>, Option<Vec<u8>>)> = Vec::new();
    let mut out = clear.repeat(pixels);
    let mut plane: Option<Vec<u8>> = None;
    let mut testing = false;
    // Stencil planes of in-place paints, one per open group.
    let mut paint_stencil: Option<Vec<u8>> = None;
    let mut paint_stack: Vec<Option<Vec<u8>>> = Vec::new();
    for command in commands {
        check()?;
        let composite;
        let draw = match command {
            Command::Draw(d) => d,
            Command::Backdrop(resolve) => {
                composite = resolve(size, &out, check)?;
                &composite
            }
            Command::Paint(paint) => {
                let own = paint_stencil.get_or_insert_with(|| vec![0; pixels]);
                // A cleared plane fails every fragment.
                let cleared;
                let test = if !testing {
                    None
                } else if let Some(p) = plane.as_deref() {
                    Some(p)
                } else {
                    cleared = vec![0u8; pixels];
                    Some(&cleared[..])
                };
                paint(Paint { size, rgba: &mut out, stencil: own, test, check })?;
                continue;
            }
            Command::Stencil(None) => {
                testing = false;
                continue;
            }
            Command::Stencil(Some((m, threshold))) => {
                m.validate()?;
                remaining = remaining
                    .checked_sub(pixels as u64)
                    .context("stencil pixel limit")?;
                let limit = f32::from(*threshold.max(&1)) / 255.;
                let mut bits = vec![0u8; pixels];
                for y in 0..h as i32 {
                    check()?;
                    for x in 0..w as i32 {
                        if m.alpha(x, y, false) >= limit {
                            bits[(y as usize) * w as usize + x as usize] = 1;
                        }
                    }
                }
                plane = Some(bits);
                testing = true;
                continue;
            }
            Command::Begin => {
                ensure!(
                    stack.len() < 16 && (stack.len() + 2) * len <= 128 << 20,
                    "offscreen stack limit"
                );
                stack.push((std::mem::replace(&mut out, vec![0; len]), plane.take()));
                paint_stack.push(paint_stencil.take());
                continue;
            }
            Command::Composite {
                mask,
                effects,
                seed,
                opacity,
                blend,
                clip,
            } => {
                let Some((parent, old)) = stack.pop() else {
                    // endEffect and endMaskClip ignore an empty capture stack.
                    continue;
                };
                let mut img = std::mem::replace(&mut out, parent);
                plane = old;
                paint_stencil = paint_stack.pop().flatten();
                gl_effect::apply(effects, size, &mut img, *seed, &mut remaining, check)?;
                if let Some(m) = mask {
                    m.validate()?;
                }
                remaining = remaining
                    .checked_sub(pixels as u64)
                    .context("composite pixel limit")?;
                let [l, t, cw, ch] = clip.unwrap_or([0, 0, w as i32, h as i32]);
                let x0 = l.max(0);
                let y0 = t.max(0);
                let x1 = l.saturating_add(cw.max(0)).min(w as i32);
                let y1 = t.saturating_add(ch.max(0)).min(h as i32);
                let a = f32::from(*opacity) / 255.;
                for y in y0..y1.max(y0) {
                    check()?;
                    for x in x0..x1.max(x0) {
                        let at = (y as usize * w as usize + x as usize) * 4;
                        let mut s: [f32; 4] = std::array::from_fn(|c| f32::from(img[at + c]));
                        if let Some(m) = mask {
                            s[3] *= m.alpha(x, y, true);
                        }
                        s[3] *= a;
                        super::apply(&mut out[at..at + 4], s, *blend);
                    }
                }
                continue;
            }
        };
        // A cleared plane fails every fragment.
        let gate = testing.then(|| plane.as_deref().unwrap_or(&[]));
        render_one(size, &mut out, draw, gate, &mut remaining, check)?;
    }
    if let Some((root, _)) = stack.into_iter().next() {
        out = root;
    }
    if straight {
        straight_pixels(&mut out, w, check)?;
    }
    Ok(out)
}
