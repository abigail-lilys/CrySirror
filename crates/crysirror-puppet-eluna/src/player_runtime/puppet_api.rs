// SPDX-License-Identifier: MPL-2.0
//! CrySirror port change 7: read/drive wrappers so the engine's puppet
//! bridge (crysirror-puppet-eluna) can treat an E-mote player as a generic
//! puppet source. Only delegates to existing player calls; no behaviour of
//! the Siglus embedding changes.

use std::collections::{BTreeMap, HashMap};

use anyhow::{Context, Result, ensure};
use eluna::{EmotePlayerControl, EmoteStaticScene, EmoteVariableInfo, TimelinePlayMode, VariableWrite};

use super::{EmoteDecodedTexture, EmoteRuntime};

/// One authored timeline: name, length in E-mote ticks (60/s) and loop flag.
#[derive(Debug, Clone, PartialEq)]
pub struct EmoteTimelineSummary {
    pub name: String,
    pub total_ticks: Option<f32>,
    pub looping: bool,
}

fn windows_sdk_ticks(elapsed_ms: u64) -> f32 {
    // The Windows player multiplies its integer timer delta by a float literal.
    // Rounding 18 ms one ULP higher would open the eyelid one substep early.
    elapsed_ms as f32 * 0.06_f32
}

impl crate::ElunaPuppet {
    /// Read an authored character profile marker in model pixels.
    pub fn pixel_marker(&self, label: &str) -> Option<f32> {
        self.runtime.runtime.pixel_marker(label)
    }
    /// Advance the Windows E-mote SDK player by an integer elapsed host interval.
    pub fn advance_windows_sdk_ms(&mut self, elapsed_ms: u64) -> Result<()> {
        self.runtime.progress_and_publish(windows_sdk_ticks(elapsed_ms))
    }

    /// Set the opaque Windows driver colour. Like placement, a colour command
    /// becomes visible with the next published Update. 128 is neutral RGB.
    pub fn set_windows_player_rgb(&mut self, rgb: [u8; 3]) {
        self.runtime.player_rgb = rgb;
    }

    /// Queue an indexed SDK overlay as a parallel track. The player's next
    /// update publishes its controlled outputs and geometry.
    pub fn play_indexed_overlay(&mut self, index: usize) -> Result<String> {
        self.replace_indexed_overlay(None, index)
    }

    /// Resolve the new parallel track before removing its predecessor.
    pub fn replace_indexed_overlay(&mut self, previous: Option<&str>, index: usize) -> Result<String> {
        let name = self.runtime.indexed_timeline(index, true)
            .with_context(|| format!("unknown E-mote overlay index {index}"))?;
        if let Some(old) = previous { self.stop_sdk_timeline(old)?; }
        self.runtime.runtime.inner.play_timeline(&name, TimelinePlayMode::PARALLEL);
        Ok(name)
    }

    /// Stop an SDK timeline without resampling the presented pose.
    pub fn stop_sdk_timeline(&mut self, name: &str) -> Result<()> {
        let player = &mut self.runtime.runtime.inner;
        ensure!(name.is_empty() || player.timelines().contains_key(name), "unknown E-mote timeline {name:?}");
        player.stop_timeline(name);
        Ok(())
    }

    /// Stop a normal track and hold its currently sampled base pose. Other
    /// normal tracks retain ownership of their variables, and additive tracks
    /// continue separately. Unlike the low-level SDK stop operation, this
    /// explicitly cancels lingering interpolation for the stopped base track.
    pub fn hold_normal_timeline_pose(&mut self, name: &str) -> Result<()> {
        let player = &mut self.runtime.runtime.inner;
        let track = player.timelines().get(name)
            .with_context(|| format!("unknown E-mote timeline {name:?}"))?;
        let keep = if player.active_timelines().get(name).is_some_and(|mode| !mode.is_difference()) {
            track.variables.iter().filter_map(|variable| {
                let id = &variable.name;
                let shared = player.active_timelines().iter().any(|(other, mode)| other != name
                    && !mode.is_difference()
                    && player.timelines().get(other).is_some_and(|t| {
                        t.variables.iter().any(|v| &v.name == id)
                    }));
                (!shared).then(|| player.variable_value(id).map(|v| (id.clone(),v))).flatten()
            }).collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        player.stop_timeline(name);
        for (id, value) in keep {
            player.set_variable_immediate(&id, value);
        }
        Ok(())
    }

    /// Start a named SDK difference track and move its blend weight from zero
    /// to the authored target on the existing Eluna time base.
    pub fn play_weighted_difference(&mut self, name: &str, duration_ms: f32, ratio: f32) -> Result<()> {
        let player = &mut self.runtime.runtime.inner;
        ensure!(player.timelines().contains_key(name), "unknown E-mote timeline {name:?}");
        ensure!(duration_ms.is_finite() && duration_ms >= 0. && ratio.is_finite(),
            "invalid E-mote difference fade");
        if !player.is_timeline_playing(name) {
            player.play_timeline(name, TimelinePlayMode::PARALLEL_DIFFERENCE);
            player.set_timeline_blend_ratio(name, 0., 0., 0., false);
        }
        player.set_timeline_blend_ratio(name, ratio, duration_ms * 0.06, 0., false);
        Ok(())
    }

    /// Fade a named difference track out and stop it on the SDK clock.
    pub fn stop_weighted_difference(&mut self, name: &str, duration_ms: f32) -> Result<()> {
        let player = &mut self.runtime.runtime.inner;
        ensure!(player.timelines().contains_key(name), "unknown E-mote timeline {name:?}");
        ensure!(duration_ms.is_finite() && duration_ms >= 0., "invalid E-mote difference fade");
        player.fade_out_timeline(name, duration_ms * 0.06, 0.);
        Ok(())
    }

    /// Query the native player after Progress, including loops and unfinished fades.
    pub fn is_sdk_timeline_playing(&self, name: &str) -> bool {
        self.runtime.runtime.inner.is_timeline_playing(name)
    }

    /// Native SetVariable(name, value, 0, 0). Control targets change now;
    /// their output and the drawable scene are published by the next Update.
    /// The PuppetSource editor/baker setter separately supports immediate resampling.
    pub fn set_sdk_variable(&mut self, name: &str, value: f32) -> Result<()> {
        let player = &mut self.runtime.runtime.inner;
        ensure!(value.is_finite() && player.variable_value(name).is_some(), "invalid E-mote variable {name:?}");
        player.set_variable(name, value);
        Ok(())
    }

    /// SDK `PlayTimeline(label, flags)` (flags as the Windows player passes them).
    pub fn play_sdk_timeline(&mut self, name: &str, flags: u32) -> Result<()> {
        self.runtime.play_timeline(name, i64::from(flags))
    }

    /// SDK `Skip()`: finish running transitions and timelines now.
    pub fn skip_sdk(&mut self) -> Result<()> {
        self.runtime.skip()
    }

    /// SDK `SetVariable(name, value, ticks, easing)`; zero ticks sets at once.
    /// Like the other SDK commands it is published by the next Update.
    pub fn set_sdk_variable_over(&mut self, name: &str, value: f32, ticks: f32, easing: f32) -> Result<()> {
        let player = &mut self.runtime.runtime.inner;
        ensure!(value.is_finite() && ticks.is_finite() && ticks >= 0. && easing.is_finite(), "invalid E-mote variable write");
        ensure!(player.variable_value(name).is_some(), "unknown E-mote variable {name:?}");
        if ticks > 0. {
            player.set_variable_timed(name, value, ticks, easing);
        } else {
            player.set_variable(name, value);
        }
        Ok(())
    }

    /// SDK `SetSmoothing` (motion smoothing between frames).
    pub fn set_sdk_smoothing(&mut self, on: bool) {
        self.runtime.runtime.inner.set_smoothing(on);
    }

    /// SDK `SetQueuing` (queue timeline requests instead of interrupting).
    pub fn set_sdk_queuing(&mut self, on: bool) {
        self.runtime.runtime.inner.set_queuing(on);
    }

    /// SDK `StartWind(start, goal, speed, powMin, powMax)`; `None` stops it.
    pub fn set_sdk_wind(&mut self, wind: Option<[f32; 5]>) -> Result<()> {
        let player = &mut self.runtime.runtime.inner;
        match wind {
            Some(w) => {
                ensure!(w.iter().all(|v| v.is_finite()), "invalid E-mote wind");
                player.start_wind(w[0], w[1], w[2], w[3], w[4]);
            }
            None => player.stop_wind(),
        }
        Ok(())
    }

    /// SDK `IsAnimating()` after the last Update.
    pub fn is_sdk_animating(&self) -> bool {
        self.runtime.is_animating()
    }

    /// Authored timelines with their length and loop flag.
    pub fn sdk_timelines(&self) -> Vec<EmoteTimelineSummary> {
        self.runtime.timeline_summaries()
    }

    /// Whether an authored timeline is a loop.
    pub fn is_sdk_loop_timeline(&self, name: &str) -> bool {
        self.runtime.runtime.inner.is_loop_timeline(name)
    }

    /// Set the three SDK secondary-motion output gains without resetting the simulation.
    pub fn set_physics_gains(&mut self, hair: f32, bust: f32, parts: f32) -> Result<()> {
        ensure!([hair, bust, parts].into_iter().all(f32::is_finite), "invalid E-mote physics gain");
        let player = &mut self.runtime.runtime.inner;
        player.set_hair_scale(hair);
        player.set_bust_scale(bust);
        player.set_parts_scale(parts);
        Ok(())
    }

    /// Set SDK placement before stepping. Secondary-motion anchors use these same
    /// coordinates; the origin for presentation is the centre of the host canvas.
    pub fn set_placement(&mut self, coord: [f32; 2], scale: f32) -> Result<bool> {
        ensure!(coord.iter().all(|v| v.is_finite()) && scale.is_finite() && scale > 0.,
            "invalid E-mote placement");
        let player = &mut self.runtime.runtime.inner;
        let changed = player.scale() != scale || player.coord() != coord;
        if player.scale() != scale { player.set_scale(scale); }
        if player.coord() != coord { player.set_coord(coord[0], coord[1]); }
        Ok(changed)
    }

    /// Draw the last SDK Update into the logical canvas. Until the first
    /// update the canvas is empty. Commands cannot change an already presented pose.
    pub fn frame_on_canvas(&self, size: [f32; 2]) -> Result<crysirror_puppet::PuppetFrame> {
        let Some(pose) = &self.runtime.presented else {
            let frame = crysirror_puppet::PuppetFrame { size, ..Default::default() };
            frame.validate()?;
            return Ok(frame);
        };
        let scale = pose.scale;
        let [x, y] = pose.coord;
        self.frame_from_scene(&pose.scene, pose.player_rgb)?.into_canvas(size,
            [scale, 0., 0., scale, size[0] * 0.5 + x, size[1] * 0.5 + y])
    }

    /// Immutable scene behind the last published SDK frame, for native draw diagnostics.
    pub fn presented_scene(&self) -> Option<&EmoteStaticScene> {
        self.runtime.presented.as_ref().map(|pose| pose.scene.as_ref())
    }

    /// Active timelines and their current SDK blend weights, including fades.
    pub fn playing_timeline_weights(&self) -> BTreeMap<String, f32> {
        let player = &self.runtime.runtime.inner;
        player.active_timelines().keys()
            .map(|name| (name.clone(), player.timeline_blend_ratio(name)))
            .collect()
    }

    /// Variable values used for scene evaluation after the runtime mixes active tracks.
    pub fn evaluated_variables(&self) -> BTreeMap<String, f32> {
        self.runtime.runtime.inner.evaluated_variable_values()
    }
}

impl EmoteRuntime {
    pub fn variable_infos(&self) -> Vec<EmoteVariableInfo> {
        self.runtime
            .inner
            .variables()
            .values()
            .map(|state| state.info.clone())
            .collect()
    }

    pub fn variable_value(&self, name: &str) -> Option<f32> {
        self.runtime.inner.variable_value(name)
    }

    /// `SetVariable(name, value[, ticks, easing])`, then a scene rebuild.
    pub fn set_variable(&mut self, name: &str, value: f32, ticks: f32, easing: f32) -> Result<()> {
        self.stage_variable(name, value, ticks, easing);
        self.commit_variables()
            .with_context(|| format!("Eluna SetVariable({name:?}) failed"))
    }

    // Parameter state changes immediately inside a batch, so subsequent reads
    // and spring calculations see preceding writes. Geometry is evaluated once
    // at the batch boundary instead of once for every variable.
    pub(crate) fn stage_variable(&mut self, name: &str, value: f32, ticks: f32, easing: f32) {
        if ticks > 0.0 {
            self.runtime
                .inner
                .apply_write(VariableWrite::timed(name, value, ticks, easing));
        } else {
            self.runtime.inner.set_variable_immediate(name, value);
        }
    }

    pub(crate) fn commit_variables(&mut self) -> Result<()> {
        self.runtime
            .rebuild_scene(0.0)
            .context("Eluna parameter update failed")?;
        self.bump_version();
        Ok(())
    }

    pub fn set_variables_immediate(&mut self, values: &[(String, f32)]) -> Result<()> {
        for (name, value) in values { self.runtime.inner.set_variable_immediate(name, *value); }
        self.runtime.rebuild_scene(0.0).context("Eluna parameter batch failed")?;
        self.bump_version();
        Ok(())
    }

    pub fn timeline_summaries(&self) -> Vec<EmoteTimelineSummary> {
        let inner = &self.runtime.inner;
        inner
            .timelines()
            .keys()
            .map(|name| EmoteTimelineSummary {
                name: name.clone(),
                total_ticks: inner.timeline_total_frame_count(name),
                looping: inner.is_loop_timeline(name),
            })
            .collect()
    }

    pub(crate) fn indexed_timeline(&self, index: usize, difference: bool) -> Option<String> {
        self.runtime.indexed_timeline(index, difference).map(str::to_owned)
    }

    pub fn play_timeline_mode(&mut self, name: &str, mode: TimelinePlayMode) -> Result<()> {
        self.runtime
            .play_timeline(name, mode)
            .with_context(|| format!("Eluna PlayTimeline({name:?}) failed"))?;
        self.bump_version();
        Ok(())
    }

    pub fn is_timeline_playing(&self, name: &str) -> bool {
        self.runtime.inner.is_timeline_playing(name)
    }

    pub fn current_scene(&self) -> &EmoteStaticScene {
        self.runtime.scene()
    }

    pub fn decoded_textures(&self) -> &HashMap<u32, EmoteDecodedTexture> {
        &self.decoded_textures
    }
}

#[cfg(test)]
mod windows_sdk_clock_tests {
    use super::windows_sdk_ticks;

    #[test]
    fn native_millisecond_rounding_keeps_the_final_eye_hold_substep() {
        // A 16-tick blink holds the closed pose for 3.2 ticks. Its first three
        // substeps here end just before the opening boundary on the Windows SDK.
        let remaining = 3.2_f32
            - windows_sdk_ticks(17)
            - windows_sdk_ticks(18)
            - windows_sdk_ticks(19).min(1.1);
        assert_eq!(remaining, f32::EPSILON);
        assert_eq!(windows_sdk_ticks(18).to_bits(), 0x3f8a_3d70);
        assert_eq!(windows_sdk_ticks(250), 15.0);
    }
}
