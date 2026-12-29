// SPDX-License-Identifier: MPL-2.0
//! Shared proximity trigger and scene effects for actions 42, 44 and 45.
use super::{Behavior, Observations};
use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reaction {
    Approach,
    Interrupted,
    Continue,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Activity {
    triggered: bool,
    phase: u8,
}
impl Behavior {
    pub(super) fn check_approach(&mut self, op: u32, obs: Observations) -> Result<()> {
        if obs.release_approach {
            self.activity.triggered = false;
        }
        if !obs.same_map || self.activity.triggered {
            return Ok(());
        }
        let (actor, player) = obs
            .distances_to_place
            .context("missing AI2 distances to destination")?;
        ensure!(
            actor.is_finite() && player.is_finite() && actor >= 0. && player >= 0.,
            "invalid AI2 approach distances"
        );
        if actor > 20. || (!obs.target_visible && player > 5.) {
            return Ok(());
        }
        if op != 42 || self.activity.phase == 0 {
            self.motion.reaction = Some(Reaction::Approach);
            self.activity.triggered = true;
        } else if self.activity.phase == 1 {
            self.motion.reaction = Some(Reaction::Interrupted);
            self.activity.phase = 2;
        }
        Ok(())
    }
    pub(super) fn activity_blocked(&self) -> bool {
        self.activity.triggered
    }
    pub(super) fn update_prop(&mut self, obs: Observations) {
        if !obs.same_map {
            return;
        }
        if (3.0..4.5).contains(&self.elapsed) && self.activity.phase == 0 {
            self.motion.play_e00 = true;
            self.activity.phase = 1;
        } else if self.elapsed >= 4.5 && self.activity.phase == 1 {
            self.motion.reaction = Some(Reaction::Continue);
            self.activity.phase = 2;
        }
        if self.activity.phase != 0 && self.program.selector() != Some(19) {
            self.motion.prop_pose = Some(if self.elapsed >= 6.5 { 3 } else { 1 });
        }
    }
}
