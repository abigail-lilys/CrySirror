// SPDX-License-Identifier: MPL-2.0
//! Standalone YST pointer state and shared pixel coverage preparation.
use anyhow::{Result, bail, ensure};
use crysirror_core::{
    image_processing::{ImageInput, ImageJob, ImageProcessState, ImageResource},
    service::{HostServices, InputFrame, buttons},
    state::ClientId,
};
use std::{collections::VecDeque, sync::Arc};

#[derive(Default)]
pub(super) struct Pointer {
    pub point: [i32; 2],
    previous: u64,
    pub left: i32,
    pub right: i32,
    pub last_button: i32,
    /// Compiled programs: idle counters keep decreasing.
    pub negative_idle: bool,
}

impl Pointer {
    pub fn sample(&mut self, input: InputFrame, enabled: bool) {
        self.point = [input.pointer_x, input.pointer_y];
        let current = if enabled {
            (input.buttons_down | input.buttons_pressed)
                & (buttons::MOUSE_LEFT | buttons::MOUSE_RIGHT | buttons::MOUSE_MIDDLE)
        } else {
            0
        };
        // Release program counter (0x45c8a8..0x45c8f8): press = 1, +1 per
        // held frame, release = -1, then -1 per idle frame. Compiled ERIS
        // tests `< 0`; standalone samples keep the idle 0 they were
        // validated with.
        let compiled = self.negative_idle;
        let next = |mask, count: i32| match (current & mask != 0, self.previous & mask != 0) {
            (true, false) => 1,
            (true, true) => count.max(1).saturating_add(1),
            (false, true) => -1,
            (false, false) if compiled => count.saturating_sub(1),
            (false, false) => 0,
        };
        self.left = next(buttons::MOUSE_LEFT, self.left);
        self.right = next(buttons::MOUSE_RIGHT, self.right);
        let pressed = (current & !self.previous) | (input.buttons_pressed & current);
        if let Some(code) = [1, 2, 4].into_iter().find(|&code| {
            buttons::windows_virtual_key(code).is_some_and(|mask| pressed & mask != 0)
        }) {
            self.last_button = code as i32;
        }
        self.previous = current;
    }
}

#[derive(Clone, Copy)]
pub(super) enum HitValue {
    Alpha,
    Color,
    /// `CGINFO[COLOR]`: RGB regardless of alpha.
    Rgb,
    /// `CGINFO[ONMOUSE3]`: alpha in the top byte, then RGB.
    Argb,
}

impl HitValue {
    pub(super) fn read(self, pixel: Option<[u8; 4]>) -> i32 {
        let Some([r, g, b, a]) = pixel else {
            return -1;
        };
        match self {
            Self::Alpha => i32::from(a),
            Self::Color if a == 0 => -1,
            Self::Color | Self::Rgb => i32::from_be_bytes([0, r, g, b]),
            Self::Argb => i32::from_be_bytes([a, r, g, b]),
        }
    }
}

pub(super) struct PendingHit {
    key: String,
    dest: String,
    point: [u32; 2],
    job: ImageJob,
    kind: HitValue,
}

#[derive(Default)]
pub(super) struct Coverage {
    recent: VecDeque<(String, Arc<dyn ImageResource>)>,
    /// Decoded bytes held by `recent`.
    held: u64,
    pending: Option<PendingHit>,
}
/// Decoded pixels kept for hit tests. Menus test every button and mask
/// image each frame; the engine answers synchronously, so the working set
/// must stay resident instead of being decoded again every frame.
const COVERAGE_BYTES: u64 = 128 << 20;
impl Coverage {
    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }

    /// YST wants the original texel alpha. Decode through the owning host's
    /// shared source capability and wait before consuming the result, without
    /// reading back the GPU frame or redrawing a private VM surface.
    pub fn query(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        key: &str,
        destination: String,
        point: [u32; 2],
        kind: HitValue,
    ) -> Result<Option<(String, i32)>> {
        if let Some(index) = self.recent.iter().position(|(cached, _)| cached == key) {
            let entry = self.recent.remove(index).unwrap();
            let result = kind.read(entry.1.pixel_at(point)?);
            self.recent.push_back(entry);
            return Ok(Some((destination, result)));
        }
        ensure!(
            self.pending.is_none(),
            "a YST coverage request is already active"
        );
        let images = host.image_metadata(client)?;
        let size = images.size(key)?;
        ensure!(
            u64::from(size[0]) * u64::from(size[1]) <= 16_777_216,
            "YST coverage pixel budget"
        );
        let fingerprint = images.fingerprint(key)?;
        let job = images.begin_process(
            ImageInput::Asset {
                path: key.into(),
                size,
                fingerprint: Some(fingerprint),
            },
            Arc::from(&b"[]"[..]),
        )?;
        self.pending = Some(PendingHit {
            key: key.into(),
            dest: destination,
            point,
            job,
            kind,
        });
        Ok(None)
    }
    pub fn poll(&mut self) -> Result<Option<(String, i32)>> {
        let Some(pending) = &mut self.pending else {
            return Ok(None);
        };
        match pending.job.poll()? {
            ImageProcessState::Pending => Ok(None),
            ImageProcessState::Failed(error) => bail!("YST coverage: {error}"),
            ImageProcessState::Ready(image) => {
                let finished = self.pending.take().unwrap();
                let result = finished.kind.read(image.pixel_at(finished.point)?);
                // A game can inspect the stage and a goal sprite repeatedly
                // in the same VM tick. Keep a byte-bounded decode cache.
                let [w, h] = image.size();
                let bytes = u64::from(w) * u64::from(h) * 4;
                while self.held + bytes > COVERAGE_BYTES {
                    let Some((_, old)) = self.recent.pop_front() else { break };
                    let [ow, oh] = old.size();
                    self.held -= u64::from(ow) * u64::from(oh) * 4;
                }
                self.held += bytes;
                self.recent.push_back((finished.key, image));
                Ok(Some((finished.dest, result)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn left_button_edges_and_held_counter() {
        let mut state = Pointer::default();
        let held = InputFrame {
            buttons_down: buttons::MOUSE_LEFT,
            ..Default::default()
        };
        state.sample(held, true);
        assert_eq!(state.left, 1);
        state.sample(held, true);
        assert_eq!(state.left, 2);
        state.sample(InputFrame::default(), true);
        assert_eq!(state.left, -1);
        state.sample(InputFrame::default(), true);
        assert_eq!(state.left, 0);
        state.sample(held, false);
        assert_eq!(state.left, 0);
    }
}
