// SPDX-License-Identifier: MPL-2.0
//! ToHeart2 PC save menu. The page holds the VM at the selected wait until
//! the owner publishes a complete record or drops the capture and worker.
use super::*;
use crate::host::{CaptureSlot, SlotCapture};
use crate::lf::original::SMALL;
use crysirror_core::{image_processing::ImageProcessState, service::CivilTimeState};

pub(super) struct Pending {
    pub(super) slot: usize,
    phase: Phase,
}

enum Phase {
    Requested,
    Capture(SlotCapture, Option<CivilTime>),
    Encode(Task<Vec<u8>>),
}

impl Player {
    pub(super) fn pc_page(&self) -> bool {
        matches!(self.screen, Screen::Save(p) if p >= PAGES)
    }

    pub(super) fn visible_slots(&self, page: usize) -> impl Iterator<Item = usize> {
        let count = if self.pc_page() {
            2 * SLOTS
        } else {
            SLOTS + self.originals.len()
        };
        (page * PAGE_SLOTS..count).take(PAGE_SLOTS)
    }

    pub(super) fn client_slot(&self, number: usize) -> Option<&Original> {
        self.originals
            .iter()
            .find(|entry| entry.number == number && entry.local.is_some())
    }

    // Save pages have fixed PC numbers, while load pages pack both roots.
    pub(super) fn displayed_original(&self, slot: usize) -> Option<&Original> {
        let number = slot.checked_sub(SLOTS)?;
        if self.pc_page() {
            self.client_slot(number)
        } else {
            self.originals.get(number)
        }
    }

    pub(super) fn begin_export(&mut self, slot: usize) {
        if self.can_save() && self.pc_page() && slot < SLOTS {
            self.export = Some(Pending {
                slot,
                phase: Phase::Requested,
            });
        }
    }

    fn export_failed(&mut self, slot: usize, error: anyhow::Error) {
        log::warn!("Leaf PC save {}: {error:#}", original_name(slot));
        self.tell("PCセーブできません。JSON保存をお試しください");
    }

    pub(super) fn capture_export(&mut self, sizes: Sizes, capture: CaptureSlot) {
        let Some(Pending {
            slot,
            phase: Phase::Requested,
        }) = self.export
        else {
            return;
        };
        // GM_Save.cpp scales BMP_CAP from 800x600 to 80x60. As with
        // the JSON preview, keep both picture planes and omit the menu.
        let mut begin = || {
            let engine = self.engine.as_ref().context("missing LF story")?;
            let [mut scene, front] = engine.stage().layers(engine.now(), sizes);
            scene.extend(front);
            capture(SMALL.map(|n| n as u32), scene)
        };
        match begin() {
            Ok(receipts) => {
                self.export = Some(Pending {
                    slot,
                    phase: Phase::Capture(receipts, None),
                });
            }
            Err(error) => {
                self.export = None;
                self.export_failed(slot, error);
            }
        }
    }

    pub(super) fn poll_export(&mut self, cancel: bool) {
        let Some(mut pending) = self.export.take() else {
            return;
        };
        if cancel {
            self.tell("PCセーブを中止しました");
            return;
        }
        let slot = pending.slot;
        match self.step_export(&mut pending) {
            Ok(false) => self.export = Some(pending),
            Ok(true) => self.tell("PCセーブしました"),
            Err(error) => self.export_failed(slot, error),
        }
    }

    fn step_export(&mut self, pending: &mut Pending) -> Result<bool> {
        match &mut pending.phase {
            Phase::Requested => anyhow::bail!("missing Leaf save presenter"),
            Phase::Capture(receipts, sampled) => {
                let time = match *sampled {
                    Some(time) => time,
                    None => match receipts.clock.poll()? {
                        CivilTimeState::Pending => return Ok(false),
                        CivilTimeState::Failed(error) => anyhow::bail!("{error}"),
                        CivilTimeState::Ready(time) => {
                            ensure!(time.client == receipts.client, "foreign Leaf save time");
                            *sampled = Some(time);
                            time
                        }
                    },
                };
                let image = match receipts.image.poll()? {
                    ImageProcessState::Pending => return Ok(false),
                    ImageProcessState::Failed(error) => anyhow::bail!("{error}"),
                    ImageProcessState::Ready(image) => image,
                };
                let [width, height] = SMALL.map(|n| n as u32);
                ensure!(
                    image.client() == receipts.client && image.size() == [width, height],
                    "invalid Leaf thumbnail owner or dimensions"
                );
                let thumbnail = Image {
                    width,
                    height,
                    rgba: image.rgba().to_vec(),
                };
                let snapshot = self
                    .engine
                    .as_ref()
                    .context("missing LF story")?
                    .original_snapshot()?;
                let game = self.game.clone();
                pending.phase = Phase::Encode(self.progress_pool.spawn(move |cancel| {
                    ensure!(!cancel.is_cancelled(), "cancelled Leaf PC save");
                    snapshot.encode(&game, time, &thumbnail)
                })?);
                Ok(false)
            }
            Phase::Encode(job) => {
                let Some(bytes) = job.poll_owner()? else {
                    return Ok(false);
                };
                self.publish_original(pending.slot, bytes)?;
                Ok(true)
            }
        }
    }
}
