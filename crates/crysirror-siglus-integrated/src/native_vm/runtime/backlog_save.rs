// SPDX-License-Identifier: MPL-2.0
//! Message history snapshots belong to one running script. Only native time
//! IDs and message records go to disk, never the snapshots themselves.
use super::{
    CommandContext, LocalSaveSnapshot,
    globals::{SyscomPendingProc, SyscomPendingProcKind},
};
use std::collections::VecDeque;

pub(crate) struct PendingPoint {
    row: usize,
    count: usize,
}

struct Point {
    row: usize,
    serial: i64,
    snapshot: LocalSaveSnapshot,
    bytes: usize,
}

#[derive(Default)]
pub(crate) struct Backlog {
    points: VecDeque<Point>,
    next_serial: i64,
    bytes: usize,
}

impl Backlog {
    pub(crate) fn contains(&self, serial: i64) -> bool {
        self.points.iter().any(|point| point.serial == serial)
    }

    pub(crate) fn rewind(
        &mut self,
        serial: i64,
        apply: impl FnOnce(&LocalSaveSnapshot) -> anyhow::Result<()>,
    ) -> anyhow::Result<LocalSaveSnapshot> {
        let Some(index) = self.points.iter().position(|point| point.serial == serial) else {
            anyhow::bail!("expired message history save");
        };
        // A failed jump has no abandoned branch. Keep the target and later
        // messages until the VM has accepted the saved continuation.
        apply(&self.points[index].snapshot)?;
        self.points.truncate(index + 1);
        let point = self.points.pop_back().expect("target retained");
        self.bytes = self.points.iter().map(|point| point.bytes).sum();
        Ok(point.snapshot)
    }
}

impl CommandContext {
    pub(super) fn clear_backlog_points(&mut self) {
        self.backlog = Backlog::default();
        self.globals.syscom.msg_back_load_tid = -1;
        self.globals.syscom.msg_back_pressed_row = None;
    }

    /// CD_TEXT has already consumed this message. Freeze the next
    /// interval position in *every* auto save, including skipped rows.
    pub(crate) fn advance_backlog_interval(&mut self) -> Option<PendingPoint> {
        // The previous row may still be open. A non-recorded page must not
        // redirect its load button or consume a slot in the save interval.
        if self.globals.script.msg_back_off {
            return None;
        }
        let count = self
            .gameexe_i64_default("MESSAGE_BACK_SAVE.CNT", 0)
            .clamp(0, self.msg_back_capacity() as i64) as usize;
        if count == 0 {
            return None;
        }
        let history = self.msg_back_state()?;
        if history.history_cnt == 0 || history.new_msg_flag {
            return None;
        }
        let row = history.history_last_pos;
        history.history.get(row)?;
        let interval = self
            .gameexe_i64_default("MESSAGE_BACK_SAVE.INTERVAL", 1)
            .max(1);
        let counter = &mut self.globals.script.msg_back_save_cntr;
        let save = *counter % interval == 0;
        *counter = counter.saturating_add(1);
        save.then_some(PendingPoint { row, count })
    }

    /// Publish the link only after building the stream. A restored row
    /// cannot jump to itself, and an over-budget point has no button.
    pub(crate) fn capture_backlog_point(&mut self, PendingPoint { row, count }: PendingPoint) {
        let Some(snapshot) = self.local_save_snapshot.as_ref() else {
            return;
        };
        let Some(entry) = self
            .globals
            .msgbk_forms
            .get_mut(&self.ids.form_global_msgbk)
            .and_then(|history| history.history.get_mut(row))
        else {
            return;
        };

        // Bound the extra retained stream data separately from the live save.
        // Count shared selection envelopes conservatively on each admission.
        let bytes = snapshot.local_stream.len()
            + snapshot.local_ex_stream.len()
            + snapshot.save_scene_title.len()
            + snapshot.save_msg.len()
            + snapshot.save_full_msg.len()
            + snapshot.append_dir.len()
            + snapshot.append_name.len();
        let bytes = bytes.saturating_add(snapshot.retained_selection_bytes());
        const MIB: usize = 1024 * 1024;
        let budget = if cfg!(target_os = "vita") {
            16 * MIB
        } else if cfg!(target_os = "horizon") {
            64 * MIB
        } else {
            128 * MIB
        };
        if bytes > budget {
            log::warn!("Siglus message history snapshot exceeds the stream budget");
            return;
        }
        let cache = &mut self.backlog;
        while cache.points.len() >= count || cache.bytes > budget - bytes {
            let Some(evicted) = cache.points.pop_front() else {
                break;
            };
            cache.bytes -= evicted.bytes;
        }
        entry.save_id = snapshot.save_id;
        entry.save_id_check_flag = true;
        cache.next_serial = cache.next_serial.saturating_add(1);
        cache.points.push_back(Point {
            row,
            serial: cache.next_serial,
            snapshot: snapshot.clone(),
            bytes,
        });
        cache.bytes += bytes;
    }

    pub(super) fn backlog_serial(&self, row: usize) -> Option<i64> {
        let entry = self.msg_back_state()?.history.get(row)?;
        if !entry.save_id_check_flag {
            return None;
        }
        self.backlog
            .points
            .iter()
            .rev()
            .find(|p| p.row == row && p.snapshot.save_id == entry.save_id)
            .map(|p| p.serial)
    }

    pub(super) fn request_backlog_load(&mut self, row: usize) {
        let Some(serial) = self.backlog_serial(row) else {
            return;
        };
        self.globals.syscom.pending_proc = Some(SyscomPendingProc {
            kind: SyscomPendingProcKind::BacklogLoad,
            warning: true,
            se_play: true,
            fade_out: true,
            leave_msgbk: true,
            save_id: serial,
        });
    }
}
