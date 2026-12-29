//! Save the public control fields, not scene pointers, API traces or worker
//! handles. Field layout follows krkr2-k2 7149e207 PlayerCore.cpp and
//! PlayerInternal.h. Times here are in model ticks.
use super::*;
use PsbValue::{Float, Int, List, Object};

pub(super) fn physics(metadata: &PsbValue) -> Vec<PhysicsControl> {
    [
        ("bustControl", PhysicsControlKind::Bust),
        ("hairControl", PhysicsControlKind::Hair),
        ("partsControl", PhysicsControlKind::Parts),
    ]
    .into_iter()
    .flat_map(|(name, kind)| parse_physics_controls(metadata.field(name), kind))
    .collect()
}

impl ElunaPlayer {
    /// The physics integrators (bust springs, pendulums, wind pulses), for a
    /// host save or the optional portable script extension.
    pub fn physics_snapshot(&self) -> crysirror_puppet_physics::emote::EmotePhysicsSnapshot {
        crysirror_puppet_physics::emote::EmotePhysicsSnapshot { bust: self.bust_states.clone(), pend: self.hair_states.clone(), wind: self.wind.clone() }
    }
    /// Restores integrators saved from the same controller layout.
    pub fn restore_physics_snapshot(&mut self, s: &crysirror_puppet_physics::emote::EmotePhysicsSnapshot) -> Result<(), String> {
        if s.bust.len() != self.bust_states.len() || s.pend.len() != self.hair_states.len() {
            return Err("physics snapshot does not match the controllers".into());
        }
        self.bust_states.clone_from(&s.bust);
        self.hair_states.clone_from(&s.pend);
        self.wind.clone_from(&s.wind);
        self.modified = true;
        Ok(())
    }
    /// Replace only the physics controllers and reset their integrators.
    /// An empty script rule set selects the original resource's controllers.
    pub fn reset_physics_rules(&mut self, script: Option<&PsbValue>, authored: Option<&PsbValue>) {
        let mut rules = script.map(physics).unwrap_or_default();
        if rules.is_empty() {
            rules = authored.map(physics).unwrap_or_default()
        }
        self.runtime_pipeline.physics_controls = rules;
        self.wind = None;
        self.outer_force_states
            .values_mut()
            .for_each(|v| *v = Vector2TransitionState::default());
        self.pre_physics_output_values.clear();
        self.set_physics_enabled(true);
        self.reset_physics();
        self.modified = true;
    }

    /// Skip all active tracks to the shared sync boundary (PlayerTimeline.cpp).
    /// Seeking never posts intermediate action callbacks.
    pub fn seek_sync(&mut self, duration: f32) -> Result<(), String> {
        let time = self.timelines.values().fold(duration, |end, t| {
            let last = end.max(t.last_time_ticks);
            if t.loop_end_ticks >= t.loop_begin_ticks {
                last.max(t.loop_end_ticks)
            } else {
                last
            }
        });
        for (label, _) in self.playing_timeline_info() {
            let done = !self.is_loop_timeline(&label)
                && self
                    .timeline_total_frame_count(&label)
                    .is_some_and(|n| n > 0. && n <= time);
            self.set_timeline_time(&label, time)?;
            if done {
                self.stop_timeline(&label)
            }
        }
        Ok(())
    }

    /// Portable dictionaries for control values, variable tweens and timelines.
    pub fn save_controls(&self) -> Vec<(String, PsbValue)> {
        let mut values = Vec::new();
        let mut animators = Vec::new();
        for (label, state) in &self.variables {
            values.push((label.clone(), Float(state.value)));
            if let Some(t) = &state.target
                && t.duration_ticks > 0.
            {
                animators.push((
                    label.clone(),
                    Object(vec![
                        ("current".into(), Float(state.value)),
                        ("from".into(), Float(t.start_value)),
                        ("to".into(), Float(t.target_value)),
                        ("duration".into(), Float(t.duration_ticks)),
                        ("progress".into(), Float(t.elapsed_ticks / t.duration_ticks)),
                        ("weight".into(), Float(t.easing)),
                    ]),
                ));
            }
        }
        let items = self.timeline_info(true);
        let mut out = vec![
            ("variables".into(), Object(values)),
            ("timelines".into(), List(items)),
        ];
        if !animators.is_empty() {
            out.push(("variableAnimators".into(), Object(animators)))
        }
        out
    }

    /// Native playing-timeline fields, optionally including the pending fade.
    pub fn timeline_info(&self, include_blend: bool) -> Vec<PsbValue> {
        let mut items = vec![];
        for (label, s) in &self.active_timeline_states {
            let mut fields = vec![
                ("label".into(), PsbValue::String(label.clone())),
                ("flags".into(), Int(s.mode.flags.into())),
                ("loop".into(), Int(self.is_loop_timeline(label).into())),
                ("playing".into(), Int(1)),
                ("currentTime".into(), Float(s.elapsed_ticks)),
                (
                    "totalFrames".into(),
                    Float(self.timeline_total_frame_count(label).unwrap_or_default()),
                ),
                ("blendRatio".into(), Float(s.blend_ratio)),
            ];
            if include_blend && let Some(t) = &s.blend_target {
                fields.push((
                    "blend".into(),
                    Object(vec![
                        ("from".into(), Float(t.start_value)),
                        ("to".into(), Float(t.target_value)),
                        ("start".into(), Float(s.elapsed_ticks - t.elapsed_ticks)),
                        ("duration".into(), Float(t.duration_ticks)),
                        ("easing".into(), Float(t.easing)),
                        ("autoStop".into(), Int(s.stop_when_blend_idle.into())),
                    ]),
                ));
            }
            if include_blend && !s.blend_queue.is_empty() {
                let queue = s.blend_queue.iter().map(|cmd| Object(vec![
                    ("to".into(), Float(cmd.target_value)),
                    ("duration".into(), Float(cmd.duration_ticks)),
                    ("easing".into(), Float(cmd.easing)),
                ])).collect();
                fields.push(("blendQueue".into(), List(queue)));
                fields.push(("stopWhenIdle".into(), Int(s.stop_when_blend_idle.into())));
            }
            items.push(Object(fields));
        }
        items
    }

    /// Seek each timeline independently, including parallel and difference
    /// tracks. Restore the sampled ordinary variables after seeking, as a
    /// track can have been overridden by a script since its last key frame.
    pub fn restore_controls(&mut self, data: &PsbValue) -> Result<(), String> {
        if let Some(items) = data.field("timelines").and_then(PsbValue::as_list) {
            if items.len() > 1024 {
                return Err("too many saved timelines".into());
            }
            self.stop_timeline("");
            for item in items {
                let Some(label) = item.field_str("label") else {
                    continue;
                };
                if !self.timelines.contains_key(label) || self.active_timelines.contains_key(label)
                {
                    continue;
                }
                let flags = item.field_i64("flags").unwrap_or(0);
                if !(0..=3).contains(&flags) {
                    return Err("invalid saved timeline flags".into());
                }
                let mode = TimelinePlayMode::from_flags(flags as u32);
                self.active_timelines.insert(label.to_owned(), mode);
                let time = item.field_f32("currentTime").unwrap_or(0.);
                self.set_timeline_time(label, time)?;
                let state = self
                    .active_timeline_states
                    .get_mut(label)
                    .ok_or("missing restored timeline")?;
                state.blend_ratio = item.field_f32("blendRatio").unwrap_or(1.);
                state.published_blend_ratio = state.blend_ratio;
                if let Some(t) = item.field("blend") {
                    let duration = t.field_f32("duration").unwrap_or(0.);
                    let elapsed = (time - t.field_f32("start").unwrap_or(0.)).max(0.);
                    if duration > elapsed {
                        state.blend_target = Some(TimelineBlendTarget {
                            start_value: t.field_f32("from").unwrap_or(state.blend_ratio),
                            target_value: t.field_f32("to").unwrap_or(state.blend_ratio),
                            elapsed_ticks: elapsed,
                            duration_ticks: duration,
                            easing: t.field_f32("easing").unwrap_or(0.),
                        });
                        state.stop_when_blend_idle = t.field_i64("autoStop").unwrap_or(0) != 0;
                    }
                }
                if let Some(list) = item.field("blendQueue") {
                    let commands = list.as_list().ok_or("invalid saved blend queue")?;
                    if commands.len() > 1024 { return Err("saved blend queue too large".into()) }
                    for cmd in commands {
                        let param = |k| cmd.field_f32(k).filter(|n| n.is_finite()).ok_or("invalid saved blend command");
                        let duration_ticks = param("duration")?;
                        if duration_ticks <= 0. { return Err("invalid queued duration".into()) }
                        state.blend_queue.push_back(TimelineBlendCommand {
                            target_value: param("to")?, duration_ticks, easing: param("easing")?,
                        });
                    }
                    state.stop_when_blend_idle = item.field_i64("stopWhenIdle").unwrap_or(0) != 0;
                }
            }
        }
        self.pending_writes.clear();
        self.pre_physics_output_values.clear();
        if let Some(values) = data.field("variables").and_then(PsbValue::as_object) {
            for (label, v) in values {
                if let Some(n) = v.as_f32() {
                    let state = self.ensure_variable(label);
                    state.value = n;
                    state.target = None;
                }
            }
        }
        if let Some(items) = data
            .field("variableAnimators")
            .and_then(PsbValue::as_object)
        {
            for (label, t) in items {
                let duration = t.field_f32("duration").unwrap_or(0.);
                let progress = t.field_f32("progress").unwrap_or(1.);
                if duration <= 0. || !(0.0..1.0).contains(&progress) {
                    continue;
                }
                let state = self.ensure_variable(label);
                state.value = t.field_f32("current").unwrap_or(state.value);
                state.target = Some(EmoteVariableTarget {
                    start_value: t.field_f32("from").unwrap_or(state.value),
                    target_value: t.field_f32("to").unwrap_or(state.value),
                    duration_ticks: duration,
                    elapsed_ticks: duration * progress,
                    easing: t.field_f32("weight").unwrap_or(1.),
                });
            }
        }
        self.modified = true;
        Ok(())
    }
}
