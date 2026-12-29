//! Surface 6 and the first free native task group used by the room library.
use super::{CANVAS, ClientStorage, Result, Value, read};
use anyhow::{bail, ensure};
use crysirror_core::{
    image_processing::RgbaImage,
    path::{Mount, VfsPath},
    state::ClientId,
};
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub(crate) struct SurfaceTween {
    pub rule: Option<u16>,
    steps: u32,
    step: u32,
    phase: f32,
}

impl SurfaceTween {
    pub(crate) fn new(rule: Option<u16>, steps: u32) -> Self {
        Self {
            rule,
            steps,
            step: 0,
            phase: 0.0,
        }
    }

    pub fn advance(&mut self, skip: bool) {
        if skip {
            self.step = self.steps;
            self.phase = 512.0;
        } else if self.step < self.steps {
            self.step += 1;
            // Native 0x4ccf40 accumulates the floating increment. The blitter
            // truncates once per draw, before subtracting the encoded rule byte.
            if self.rule.is_some() {
                self.phase += 512.0 / (self.steps - 1) as f32;
            }
        }
    }

    // Native surface opacity (0x4cd090) interpolates integer endpoints.
    pub fn opacity(self) -> u8 {
        (255 * u64::from(self.step) / u64::from(self.steps)) as u8
    }

    pub fn offset(self) -> u32 {
        self.phase.trunc().min(512.0) as u32
    }
    pub(crate) fn steps(self) -> u32 { self.steps }

    pub fn done(self) -> bool {
        self.step == self.steps
    }
}

#[derive(Clone, Copy, Default, Debug)]
pub(crate) enum SurfaceTask {
    #[default]
    Empty,
    Editing,
    Visible,
    Transition(Option<u16>),
    Timed(SurfaceTween),
    Allocated(SurfaceTween),
    Attached(SurfaceTween),
    Running(SurfaceTween),
    Released,
}

impl SurfaceTask {
    pub(crate) fn command(&mut self, args: &[Value]) -> Result<Option<Value>> {
        use SurfaceTask::*;
        use Value::Int;
        let mut result = None;
        *self = match (*self, args) {
            (Empty, [Int(6), Int(16)]) => Editing,
            (Editing, [Int(1), Int(6), Int(18)]) => Visible,
            (Visible, [Int(0), Int(1), Int(n), Int(6), Int(24)]) => {
                Transition(Some(u16::try_from(*n)?))
            }
            (Visible, [Int(255), Int(0), Int(6), Int(21)]) => Transition(None),
            // LIB's instant opacity transition still allocates, joins and releases
            // its task. The native timer (0x4ce8f0) has a one-step minimum.
            (Transition(None), [Int(0 | 1), Int(6), Int(17)]) => {
                Timed(SurfaceTween::new(None, 1))
            }
            (Transition(n), [Int(steps), Int(6), Int(17)]) if *steps >= 2 => {
                Timed(SurfaceTween::new(n, *steps as u32))
            }
            (Timed(t), [Int(25)]) => {
                result = Some(Int(0));
                Allocated(t)
            }
            (Allocated(t), [Int(6), Int(0), Int(26)]) => Attached(t),
            (Attached(t), [Int(1), Int(0), Int(27)]) => Running(t),
            (Running(t), [Int(0), Int(28)]) if t.done() => Released,
            (Released, [Int(6), Int(11)]) => Empty,
            _ => bail!("unsupported surface task {self:?} with arguments {args:?}"),
        };
        Ok(result)
    }
}

// For a plain 24-bit AKB the decoder fills the entire declared canvas with
// opaque background color before applying the (possibly empty) coded rectangle.
fn rule_canvas(head: &[u8; 32], allow_alpha: bool) -> bool {
    &head[..4] == b"AKB "
        && (allow_alpha || head[11] & 0x40 != 0)
        && u32::from(u16::from_le_bytes([head[4], head[5]])) == CANVAS[0]
        && u32::from(u16::from_le_bytes([head[6], head[7]])) == CANVAS[1]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(crate) struct RuleMask {
    pub index: u16,
    pub rect: [u32; 4],
}

impl RuleMask {
    pub fn full(rule: u16) -> Self {
        Self {
            index: rule,
            rect: [0, 0, CANVAS[0], CANVAS[1]],
        }
    }

    pub fn valid(self) -> bool {
        let [x, y, w, h] = self.rect;
        w > 0
            && h > 0
            && w <= CANVAS[0]
            && h <= CANVAS[1]
            && x <= CANVAS[0] - w
            && y <= CANVAS[1] - h
    }
}

pub(crate) fn read_rule(
    storage: &dyn ClientStorage,
    client: ClientId,
    mask: RuleMask,
    incoming: &str,
    allow_alpha: bool,
) -> Result<Arc<RgbaImage>> {
    let source = storage.open_asset(&VfsPath::new(Mount::Asset, incoming)?)?;
    let mut head = [0u8; 32];
    crysirror_resource::read_exact_at(source.as_ref(), 0, &mut head)?;
    ensure!(
        rule_canvas(&head, allow_alpha),
        "unsupported source format or canvas dimensions for rule at {incoming}"
    );
    ensure!(mask.valid(), "invalid surface rule rectangle");
    let [x, y, w, h] = mask.rect;
    let count = w * h;
    let path = format!("silky/data/{:02}.BIN", mask.index);
    let bytes = read(storage, &path, u64::from(count))?;
    ensure!(
        bytes.len() == count as usize,
        "invalid dimensions for surface rule {path}"
    );
    let colors = if allow_alpha {
        super::display_flash::pair_mask_table()
    } else {
        std::array::from_fn(|i| [i as u8, i as u8, i as u8, 255])
    };
    // The shared shader samples the mask and the source with identical UVs.
    let mut rgba = vec![0; (CANVAS[0] * CANVAS[1] * 4) as usize];
    for (row, pixels) in bytes.chunks_exact(w as usize).enumerate() {
        let start = ((y as usize + row) * CANVAS[0] as usize + x as usize) * 4;
        for (dst, &byte) in rgba[start..].chunks_exact_mut(4).zip(pixels) {
            dst.copy_from_slice(&colors[byte as usize]);
        }
    }
    Ok(Arc::new(RgbaImage::new(client, CANVAS, rgba.into())?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_canvas_rules_accept_solid_fills_and_cropped_color_data() {
        let mut head = [0; 32];
        head[..4].copy_from_slice(b"AKB ");
        head[4..6].copy_from_slice(&(CANVAS[0] as u16).to_le_bytes());
        head[6..8].copy_from_slice(&(CANVAS[1] as u16).to_le_bytes());
        head[11] = 0xc0;
        assert!(rule_canvas(&head, false));
        head[24..28].copy_from_slice(&64u32.to_le_bytes());
        head[28..32].copy_from_slice(&48u32.to_le_bytes());
        assert!(rule_canvas(&head, false));
        head[3] = b'+';
        assert!(!rule_canvas(&head, false));
        assert!(!rule_canvas(&head, true));
        head[3] = b' ';
        head[11] = 0;
        assert!(!rule_canvas(&head, false));
        assert!(rule_canvas(&head, true));
        head[11] = 0x40;
        head[4] ^= 1;
        assert!(!rule_canvas(&head, false));
        assert!(!rule_canvas(&head, true));
    }

    #[test]
    fn region_masks_use_canvas_coordinates_and_reject_overflow() {
        for (rect, expected) in [
            ([0, 178, 1280, 42], true),
            ([1279, 719, 1, 1], true),
            ([0, 0, 0, 42], false),
            ([1, 0, 1280, 1], false),
            ([0, u32::MAX, 1280, 42], false),
        ] {
            assert_eq!(RuleMask { index: 300, rect }.valid(), expected);
        }
    }

    #[test]
    fn instant_opacity_still_runs_one_step_before_join() -> Result<()> {
        use Value::Int;
        for duration in [0, 1] {
            let mut task = SurfaceTask::Transition(None);
            task.command(&[Int(duration), Int(6), Int(17)])?;
            let SurfaceTask::Timed(mut tween) = task else { panic!() };
            assert_eq!(tween.opacity(), 0);
            assert!(!tween.done());
            tween.advance(false);
            assert_eq!(tween.opacity(), 255);
            assert!(tween.done());
        }
        assert!(SurfaceTask::Transition(None).command(&[Int(-1), Int(6), Int(17)]).is_err());
        Ok(())
    }

    #[test]
    fn opacity_task_joins_after_its_last_frame_without_a_rule_image() {
        use Value::Int;
        let mut task = SurfaceTask::default();
        for command in [
            &[6, 16][..],
            &[1, 6, 18],
            &[255, 0, 6, 21],
            &[4, 6, 17],
            &[25],
            &[6, 0, 26],
            &[1, 0, 27],
        ] {
            task.command(&command.iter().copied().map(Int).collect::<Vec<_>>())
                .unwrap();
        }
        assert!(task.command(&[Int(0), Int(28)]).is_err());
        let SurfaceTask::Running(tween) = &mut task else {
            panic!("task has not started")
        };
        assert_eq!(tween.rule, None);
        for alpha in [0, 63, 127, 191] {
            assert_eq!(tween.opacity(), alpha);
            tween.advance(false);
        }
        assert_eq!(tween.opacity(), 255);
        assert!(tween.done());
        task.command(&[Int(0), Int(28)]).unwrap();
        task.command(&[Int(6), Int(11)]).unwrap();
        assert!(matches!(task, SurfaceTask::Empty));
    }

    #[test]
    fn surface_rules_preserve_three_digit_asset_numbers() -> Result<()> {
        use Value::Int;
        let mut task = SurfaceTask::Visible;
        task.command(&[Int(0), Int(1), Int(304), Int(6), Int(24)])?;
        assert!(matches!(task, SurfaceTask::Transition(Some(304))));
        assert_eq!(RuleMask::full(304).index, 304);
        for invalid in [-1, 65536] {
            assert!(SurfaceTask::Visible.command(&[Int(0), Int(1), Int(invalid), Int(6), Int(24)]).is_err());
        }
        Ok(())
    }

    #[test]
    fn rule_wait_advances_the_native_byte_threshold() {
        let mut t = SurfaceTween::new(Some(19), 16);
        for expected in [
            34, 68, 102, 136, 170, 204, 238, 273, 307, 341, 375, 409, 443, 477, 512, 512,
        ] {
            t.advance(false);
            assert_eq!(t.offset(), expected);
        }
        assert!(t.done());
        let mut skipped = SurfaceTween::new(Some(19), 16);
        skipped.advance(true);
        assert!(skipped.done());
        assert_eq!(skipped.offset(), t.offset());
    }
}
