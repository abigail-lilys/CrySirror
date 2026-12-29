// SPDX-License-Identifier: MPL-2.0
//! Lower MS-EMFPLUS 2.2.1.7 pens and 2.2.2.13 custom line caps into
//! ordinary retained paths. This keeps the commands editable on re-export.
use super::*;

#[derive(Clone)]
pub(super) struct Style {
    pub matrix: Affine2,
    pub caps: [Option<Arc<Custom>>; 2],
}

pub(super) struct Custom {
    inset: f32,
    scale: f32,
    start: End,
    end: End,
    join: Join,
    limit: f32,
    fill: Option<(Vec<Cmd>, bool)>,
    line: Option<Vec<Cmd>>,
}

pub(super) fn read_cap(r: &mut Input, width: f32) -> Result<(End, Option<Arc<Custom>>)> {
    let n = r.count(MAX_BYTES)?;
    let mut data = Input(r.take(n)?);
    data.version()?;
    match data.dword()? {
        1 => Ok((
            End::Arrow {
                width: data.float()? * width,
                height: data.float()? * width,
                middle_inset: data.float()? * width,
                filled: data.dword()? != 0,
            },
            None,
        )),
        0 => {
            let flags = data.dword()?;
            ensure!(flags <= 3, "invalid custom line cap flags");
            let base = objects::cap(data.dword()?)?;
            let inset = data.float()? * width;
            let start = objects::cap(data.dword()?)?;
            let end = objects::cap(data.dword()?)?;
            let join = match data.dword()? {
                0 => Join::Miter,
                1 => Join::Bevel,
                2 => Join::Round,
                3 => Join::MiterClip,
                _ => bail!("custom cap join"),
            };
            let limit = data.float()?.max(1.);
            let scale = data.float()? * width;
            ensure!(
                scale > 0. && scale.is_finite() && inset.is_finite(),
                "custom line cap dimensions"
            );
            data.take(16)?; // Reserved fill and stroke hotspots.
            let mut path = || {
                let n = data.count(MAX_BYTES)?;
                objects::path(&mut Input(data.take(n)?))
            };
            let fill = (flags & 1 != 0).then(&mut path).transpose()?;
            let line = (flags & 2 != 0).then(path).transpose()?.map(|p| p.0);
            Ok((
                base,
                Some(Arc::new(Custom {
                    inset,
                    scale,
                    start,
                    end,
                    join,
                    limit,
                    fill,
                    line,
                })),
            ))
        }
        k => bail!("unknown custom cap type {k}"),
    }
}

pub(super) fn map(commands: &mut [Cmd], m: Affine2) {
    let apply = |p: &mut Point| *p = geo::transform_point(m, *p);
    for cmd in commands {
        match cmd {
            Cmd::Move { to } | Cmd::Line { to } => apply(to),
            Cmd::Quad { control, to } => {
                apply(control);
                apply(to)
            }
            Cmd::Cubic {
                control1,
                control2,
                to,
            } => {
                apply(control1);
                apply(control2);
                apply(to)
            }
            Cmd::Close => {}
        }
    }
}

fn endpoint(cmd: &mut Cmd) -> Option<&mut Point> {
    match cmd {
        Cmd::Move { to } | Cmd::Line { to } | Cmd::Quad { to, .. } | Cmd::Cubic { to, .. } => {
            Some(to)
        }
        Cmd::Close => None,
    }
}

pub(super) struct Decoration {
    pub fill: Option<(Vec<Cmd>, bool)>,
    pub line: Option<(Vec<Cmd>, Pen)>,
}

impl Style {
    pub(super) fn prepare(&self, commands: &mut [Cmd], pen: &mut Pen) -> Result<Vec<Decoration>> {
        if self.matrix != IDENTITY {
            // Stroke in inverse nib space. Restore the linear part with the
            // draw transform, leaving the pen's translation as a real offset.
            let [a, b, c, d, _, _] = self.matrix;
            let inv = invert_affine([a, b, c, d, 0., 0.]).context("singular EMF+ pen")?;
            map(commands, inv);
            match &mut pen.brush {
                Brush::LinearGradient { transform, .. }
                | Brush::RadialGradient { transform, .. }
                | Brush::PathGradient { transform, .. }
                | Brush::Texture { transform, .. }
                | Brush::Bitmap { transform, .. } => {
                    *transform = geo::append_affine(*transform, inv)?;
                }
                _ => {}
            }
        }
        if self.caps.iter().all(Option::is_none) {
            return Ok(vec![]);
        }
        let mut decorations = vec![];
        let mut remaining = MAX_COMMANDS;
        for (side, custom) in self.caps.iter().enumerate() {
            let Some(cap) = custom else { continue };
            let mut fill = cap.fill.as_ref().map(|(_, odd)| (Vec::new(), *odd));
            let mut line = cap.line.as_ref().map(|_| {
                (
                    Vec::new(),
                    Pen {
                        brush: pen.brush.clone(),
                        width: pen.width,
                        cap: Cap::Butt,
                        start_cap: Some(cap.start),
                        end_cap: Some(cap.end),
                        join: cap.join,
                        miter_limit: cap.limit,
                        dash: vec![],
                        dash_offset: 0.,
                        compound: vec![],
                        inset: false,
                        outset: false,
                        side: 0,
                        min_device_width: pen.min_device_width,
                    },
                )
            });
            let mut rest = &mut *commands;
            while rest.len() >= 2 {
                let len = rest[1..]
                    .iter()
                    .position(|c| matches!(c, Cmd::Move { .. }))
                    .map_or(rest.len(), |i| i + 1);
                let (figure, next) = rest.split_at_mut(len);
                rest = next;
                if len < 2 || figure.iter().any(|cmd| matches!(cmd, Cmd::Close)) {
                    continue;
                }
                let at = if side == 0 { 0 } else { len - 1 };
                let [x, y] = *endpoint(&mut figure[at]).context("cap position")?;
                // First non-coincident control point defines the endpoint tangent.
                let points = figure
                    .iter()
                    .flat_map(|cmd| match *cmd {
                        Cmd::Move { to } | Cmd::Line { to } => [None, None, Some(to)],
                        Cmd::Quad { control, to } => [None, Some(control), Some(to)],
                        Cmd::Cubic {
                            control1,
                            control2,
                            to,
                        } => [Some(control1), Some(control2), Some(to)],
                        Cmd::Close => [None; 3],
                    })
                    .flatten();
                let tangent = |[u, v]: Point| {
                    let d = (x - u).hypot(y - v);
                    (d > 1e-6).then(|| [(x - u) / d, (y - v) / d])
                };
                let Some([dx, dy]) = (if side == 0 {
                    points.into_iter().find_map(tangent)
                } else {
                    points.rev().find_map(tangent)
                }) else {
                    continue;
                };
                let s = cap.scale;
                let m = [dy * s, -dx * s, dx * s, dy * s, x, y];
                *endpoint(&mut figure[at]).unwrap() = [x - cap.inset * dx, y - cap.inset * dy];
                let mut append = |out: &mut Vec<Cmd>, path: &[Cmd]| -> Result<()> {
                    remaining = remaining
                        .checked_sub(path.len())
                        .context("custom line cap expansion limit")?;
                    let start = out.len();
                    out.extend_from_slice(path);
                    map(&mut out[start..], m);
                    Ok(())
                };
                if let (Some((out, _)), Some((path, _))) = (&mut fill, &cap.fill) {
                    append(out, path)?
                }
                if let (Some((out, _)), Some(path)) = (&mut line, &cap.line) {
                    append(out, path)?
                }
            }
            decorations.push(Decoration { fill, line });
        }
        Ok(decorations)
    }
}
