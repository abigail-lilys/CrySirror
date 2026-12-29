// SPDX-License-Identifier: MPL-2.0
//! Unity 2023.2 / 6000.0–6000.7 `AudioRandomContainer`, `AudioContainerElement`,
//! and `AudioSource.resource` / `generatorObject` bindings.
//!
//! Resolves enabled elements from a serialized or script-built
//! `AudioRandomContainer`, selects the next `AudioClip` according to
//! `playbackMode` (Sequential / Shuffle) and `avoidRepeatingLast`, applies
//! optional volume/pitch randomization, and routes playback through the
//! existing `AudioSource` clip transport.
use super::CLASS_AUDIO_CLIP;
use crate::managed::{Fields, Value as Field};
use crate::native::{
    Engine, R, Shared,
    bind::{
        material, on,
        props::{self, P, table},
    },
    math::boolean,
};
use crysirror_dotnet::clr::{Runtime, Value};
use std::collections::{HashMap, VecDeque};

const AS: &str = "UnityEngine.AudioSource";
pub(super) const ARC: &str = "UnityEngine.Audio.AudioRandomContainer";
const ELEM: &str = "UnityEngine.Audio.AudioContainerElement";
/// Unity 6000.x class IDs for AudioRandomContainer / AudioContainerElement.
pub(crate) const CLASS_ARC: i32 = 1233149941;
pub(crate) const CLASS_ELEM: i32 = 1995898324;

#[derive(Default)]
struct SourceContainer {
    container_id: i32,
    pending: Option<Modulation>,
    next_index: usize,
    recent: VecDeque<usize>,
}

#[derive(Default)]
pub(crate) struct Containers {
    by_source: HashMap<i32, SourceContainer>,
    /// Script-assigned element lists per AudioRandomContainer asset id.
    elements: HashMap<i32, Vec<i32>>,
}

fn containers(e: &Engine) -> R<std::sync::MutexGuard<'_, Containers>> {
    crate::native::lock(&e.audio_containers, "audio containers")
}

/// Resolves enabled `(clip_id, element_id)` entries from `container_id`.
fn resolve_elements(e: &Engine, vm: &mut Runtime, container_id: i32) -> R<Vec<(i32, Option<i32>)>> {
    let elem_ids: Vec<i32> = {
        let guard = containers(e)?;
        if let Some(list) = guard.elements.get(&container_id) {
            list.clone()
        } else {
            drop(guard);
            let (file, ptrs) = props::with_fields(e, container_id, |f, file| {
                let mut ptrs = Vec::new();
                if let Some(arr) = f.array("m_Elements") {
                    for entry in arr {
                        let ptr = match entry {
                            Field::PPtr(p) => Some(*p),
                            Field::Struct(s) => s.pptr("data").or_else(|| s.pptr("m_AudioClip")),
                            _ => None,
                        };
                        if let Some(p) = ptr {
                            ptrs.push(p);
                        }
                    }
                }
                (file, ptrs)
            })?;
            let mut out = Vec::new();
            for p in ptrs {
                if let Ok(v) = props::resolve_pointer(e, vm, file, Some(p))
                    && let Ok(w) = e.world()
                    && let Ok(id) = w.id(&v)
                {
                    out.push(id);
                }
            }
            out
        }
    };

    let mut clips = Vec::new();
    for elem_id in elem_ids {
        let class = e.world()?.obj(elem_id).map(|o| o.class).unwrap_or(0);
        if class == CLASS_AUDIO_CLIP {
            clips.push((elem_id, None));
            continue;
        }
        let (enabled, pptr, file) = props::with_fields(e, elem_id, |f, file| {
            let enabled = f.bool("m_Enabled").unwrap_or(true);
            (enabled, f.pptr("m_AudioClip"), file)
        })?;
        if !enabled {
            continue;
        }
        let clip_val = props::resolve_pointer(e, vm, file, pptr).unwrap_or(Value::Null);
        if let Some(clip_id) = e.world()?.try_id(&clip_val) {
            clips.push((clip_id, Some(elem_id)));
        }
    }
    Ok(clips)
}

/// Picks the next clip for `source_id` from `container_id` and assigns it to
/// the `AudioSource` via `set_clip`.
fn select_next_clip(
    e: &Engine,
    vm: &mut Runtime,
    source_id: i32,
    container_id: i32,
) -> R<bool> {
    let entries = resolve_elements(e, vm, container_id)?;
    if entries.is_empty() {
        if let Some(st) = containers(e)?.by_source.get_mut(&source_id) {
            st.pending = None;
        }
        props::set_object(e, source_id, "m_audioClip", &Value::Null)?;
        return Ok(false);
    }
    let (playback_mode, avoid_last, vol_rand_on, vol_range, pitch_rand_on, pitch_range) =
        props::with_fields(e, container_id, |f, _| {
            let mode = f.int("m_PlaybackMode").unwrap_or(0) as i32;
            let avoid = f.int("m_AvoidRepeatingLast").unwrap_or(0).max(0) as usize;
            let vol_on = f.bool("m_VolumeRandomizationEnabled").unwrap_or(false);
            let vol_r = f
                .components("m_VolumeRandomizationRange")
                .filter(|v| v.len() >= 2)
                .map(|v| (v[0], v[1]))
                .unwrap_or((0.0, 0.0));
            let pitch_on = f.bool("m_PitchRandomizationEnabled").unwrap_or(false);
            let pitch_r = f
                .components("m_PitchRandomizationRange")
                .filter(|v| v.len() >= 2)
                .map(|v| (v[0], v[1]))
                .unwrap_or((0.0, 0.0));
            (mode, avoid, vol_on, vol_r, pitch_on, pitch_r)
        })?;

    let chosen_idx = {
        let mut guard = containers(e)?;
        let st = guard
            .by_source
            .entry(source_id)
            .or_insert_with(|| SourceContainer {
                container_id,
                ..Default::default()
            });
        st.container_id = container_id;
        let idx = if playback_mode == 1 {
            // Shuffle: choose among indices not in `recent` (when possible).
            let mut pool: Vec<usize> = (0..entries.len())
                .filter(|i| !st.recent.contains(i))
                .collect();
            if pool.is_empty() {
                pool = (0..entries.len()).collect();
            }
            let r = crate::native::bind::runtime::unit(&mut e.settings()?.random);
            let pick = ((r * pool.len() as f32) as usize).min(pool.len() - 1);
            pool[pick]
        } else {
            // Sequential
            let i = st.next_index % entries.len();
            st.next_index = (i + 1) % entries.len();
            i
        };
        if avoid_last > 0 {
            let cap = avoid_last.min(entries.len().saturating_sub(1));
            if cap > 0 {
                while st.recent.len() >= cap {
                    st.recent.pop_front();
                }
                st.recent.push_back(idx);
            }
        }
        idx
    };

    let (clip_id, element) = entries[chosen_idx];
    let random_offset = |enabled: bool, (lo, hi): (f32, f32)| -> R<f32> {
        if !enabled { return Ok(0.); }
        let t = crate::native::bind::runtime::unit(&mut e.settings()?.random);
        Ok(lo + (hi - lo) * t)
    };
    let selected = Modulation {
        element,
        db: random_offset(vol_rand_on, vol_range)?,
        cents: random_offset(pitch_rand_on, pitch_range)?,
        gain: 1.,
        pitch: 1.,
    };
    if let Some(st) = containers(e)?.by_source.get_mut(&source_id) {
        st.pending = Some(selected);
    }
    let clip_val = e.world()?.wrapper_opt(Some(clip_id));
    props::set_object(e, source_id, "m_audioClip", &clip_val)?;
    Ok(true)
}

// AudioRandomContainerRuntime::GetLinearVolumeForPlayableSettings
// (2023.2 Linux 10668f0) and GetLinearPitchForPlayableSettings
// (1066ae0). Keep the per-play random offsets through observer updates.
// The source's own volume and pitch must remain independent.
#[derive(Clone, Copy, Debug)]
pub(super) struct Modulation {
    element: Option<i32>,
    db: f32,
    cents: f32,
    pub(super) gain: f32,
    pub(super) pitch: f32,
}

impl Modulation {
    fn volume(&mut self, e: &Engine, cid: i32) -> R<()> {
        let db = props::get_num(e, cid, "m_Volume", 0.)? as f32 + self.db;
        let element = match self.element {
            Some(id) => props::get_num(e, id, "m_Volume", 0.)? as f32,
            None => 0.,
        };
        self.gain = (10f64.powf(f64::from(db + element) / 20.) as f32).clamp(0., 1.);
        Ok(())
    }
    fn pitch(&mut self, e: &Engine, cid: i32) -> R<()> {
        let cents = props::get_num(e, cid, "m_Pitch", 0.)? as f32 + self.cents;
        self.pitch = (f64::from(cents) / 1200.).exp2() as f32;
        Ok(())
    }
}

pub(super) fn prepare(e: &Engine, vm: &mut Runtime, id: i32) -> R<Option<Modulation>> {
    let (cid, pending) = {
        let state = containers(e)?;
        let Some(s) = state.by_source.get(&id) else { return Ok(None) };
        (s.container_id, s.pending.is_some())
    };
    if !pending && !select_next_clip(e, vm, id, cid)? {
        return Ok(None);
    }
    let Some(mut m) = containers(e)?.by_source.get_mut(&id).and_then(|s| s.pending.take()) else {
        return Ok(None);
    };
    m.volume(e, cid)?;
    m.pitch(e, cid)?;
    Ok(Some(m))
}

// Linux 2023.2 1091400 -> 1069310. Volume and pitch update active
// playables. List calls AudioSource::Stop(false) then resets selection.
fn notify(e: &Engine, cid: i32, event: i32) -> R<()> {
    let ids: Vec<_> = containers(e)?.by_source.iter()
        .filter_map(|(&id,s)| (s.container_id == cid).then_some(id)).collect();
    for id in ids {
        if event == 2 {
            super::stop(e, id, false)?;
            if let Some(state) = containers(e)?.by_source.get_mut(&id) {
                *state = SourceContainer { container_id: cid, ..Default::default() };
            }
            props::set_object(e, id, "m_audioClip", &Value::Null)?;
            continue;
        }
        let Some(mut m) = e.audio()?.voices.get(&id).filter(|v| v.playing).and_then(|v| v.container) else {continue};
        match event {
            0 => m.volume(e, cid)?,
            1 => {
                m.pitch(e, cid)?;
                super::rebase_cursor(e, id, true)?;
            }
            _ => continue,
        }
        if let Some(v) = e.audio()?.voices.get_mut(&id) {
            v.container = Some(m);
        }
    }
    Ok(())
}

pub(super) fn assigned(e: &Engine, id: i32) -> R<Option<i32>> {
    Ok(containers(e)?.by_source.get(&id).map(|s| s.container_id))
}

pub(super) fn clear(e: &Engine, id: i32) -> R<()> {
    containers(e)?.by_source.remove(&id);
    Ok(())
}

pub(crate) fn forget(e: &Engine, id: i32, class: i32) -> R<()> {
    let mut state = containers(e)?;
    match class {
        CLASS_ARC => {
            state.by_source.retain(|_, s| s.container_id != id);
            state.elements.remove(&id);
        }
        CLASS_ELEM => {
            for list in state.elements.values_mut() { list.retain(|&item| item != id); }
        }
        _ => { state.by_source.remove(&id); }
    }
    Ok(())
}

pub(super) fn assign(e: &Engine, vm: &mut Runtime, id: i32, cid: i32) -> R<()> {
    let prev = containers(e)?.by_source.insert(id, SourceContainer { container_id: cid, ..Default::default() });
    if let Err(err) = select_next_clip(e, vm, id, cid) {
        clear(e, id)?;
        if let Some(prev) = prev { containers(e)?.by_source.insert(id, prev); }
        return Err(err);
    }
    Ok(())
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2023, 2) {
        return;
    }
    // Asset constructors and serialized properties for AudioRandomContainer & AudioContainerElement.
    on(vm, e, ARC, &["Internal_Create"], 1, true, |e, vm, a| {
        material::new_asset(e, vm, a[0].as_object()?, CLASS_ARC, "", Fields::default())?;
        Ok(None)
    });
    on(vm, e, ELEM, &["Internal_Create"], 1, true, |e, vm, a| {
        material::new_asset(e, vm, a[0].as_object()?, CLASS_ELEM, "", Fields::default())?;
        Ok(None)
    });
    table(
        vm,
        e,
        ARC,
        &[
            ("volumeRandomizationEnabled", "m_VolumeRandomizationEnabled", P::Bool(false)),
            ("pitchRandomizationEnabled", "m_PitchRandomizationEnabled", P::Bool(false)),
            ("volumeRandomizationRange", "m_VolumeRandomizationRange", P::Vec2([0.0, 0.0])),
            ("pitchRandomizationRange", "m_PitchRandomizationRange", P::Vec2([0.0, 0.0])),
            ("playbackMode", "m_PlaybackMode", P::Int(0)),
            ("triggerMode", "m_TriggerMode", P::Int(0)),
            ("automaticTriggerMode", "m_AutomaticTriggerMode", P::Int(0)),
            ("automaticTriggerTime", "m_AutomaticTriggerTime", P::Float(1.0)),
            (
                "automaticTriggerTimeRandomizationEnabled",
                "m_AutomaticTriggerTimeRandomizationEnabled",
                P::Bool(false),
            ),
            (
                "automaticTriggerTimeRandomizationRange",
                "m_AutomaticTriggerTimeRandomizationRange",
                P::Vec2([0.0, 0.0]),
            ),
            ("loopMode", "m_LoopMode", P::Int(0)),
            ("loopCount", "m_LoopCount", P::Int(1)),
            ("loopCountRandomizationEnabled", "m_LoopCountRandomizationEnabled", P::Bool(false)),
            ("loopCountRandomizationRange", "m_LoopCountRandomizationRange", P::Vec2([0.0, 0.0])),
            ("avoidRepeatingLast", "m_AvoidRepeatingLast", P::Int(1)),
        ],
    );
    table(
        vm,
        e,
        ELEM,
        &[
            ("audioClip", "m_AudioClip", P::Object),
            ("enabled", "m_Enabled", P::Bool(true)),
        ],
    );
    for (ty, property, key, low, high, event) in [
        (ARC, "volume", "m_Volume", -80., 0., Some(0)),
        (ARC, "pitch", "m_Pitch", -2400., 2400., Some(1)),
        (ELEM, "volume", "m_Volume", -80., 0., None),
    ] {
        on(vm, e, ty, &[&format!("get_{property}")], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(Some(Value::F32(props::get_num(e, id, key, 0.)? as f32)))
        });
        on(vm, e, ty, &[&format!("set_{property}")], 1, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let x = super::f32_arg(&a[1])?.clamp(low, high);
            if props::get_num(e, id, key, 0.)? as f32 != x {
                props::update_fields(e, id, |f| props::set_field(f, key, Field::Float(f64::from(x))))?;
                if let Some(event) = event { notify(e, id, event)?; }
            }
            Ok(None)
        });
    }
    on(vm, e, ARC, &["NotifyObservers"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        notify(e, id, a[1].as_i32()?)?;
        Ok(None)
    });
    on(vm, e, ARC, &["get_elements"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let ids: Vec<i32> = containers(e)?
            .elements
            .get(&id)
            .cloned()
            .unwrap_or_default();
        let ty = e
            .managed_type_if_loaded(vm, ELEM)?
            .unwrap_or_else(|| vm.builtin("System.Object"));
        let values: Vec<Value> = {
            let w = e.world()?;
            ids.into_iter().map(|i| w.wrapper_opt(Some(i))).collect()
        };
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });
    on(vm, e, ARC, &["set_elements"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let mut ids = Vec::new();
        if !a[1].is_null() {
            for item in crate::native::bind::renamed6000::elements(vm, &a[1])? {
                if let Some(eid) = e.world()?.try_id(&item) {
                    ids.push(eid);
                }
            }
        }
        containers(e)?.elements.insert(id, ids);
        notify(e, id, 2)?;
        Ok(None)
    });

    // Non-marshalled resource properties (older signatures and native hosts).
    if let (Some(get), Some(set)) = (
        crate::native::bind::generated_wrappers::shared(vm, e, AS, "get_clip", 0, false),
        crate::native::bind::generated_wrappers::shared(vm, e, AS, "set_clip", 1, false),
    ) {
        on(vm, e, AS, &["get_resource", "get_generatorObject"], 0, false, move |e, vm, a| {
            let source_id = e.world()?.id(&a[0])?;
            if let Some(cid) = containers(e)?.by_source.get(&source_id).map(|s| s.container_id) {
                return Ok(Some(e.world()?.wrapper_opt(Some(cid))));
            }
            get(vm, a)
        });
        on(vm, e, AS, &["set_resource", "set_generatorObject"], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let target = if a[1].is_null() {
                None
            } else {
                let w = e.world()?;
                let cid = w.id(&a[1])?;
                Some((cid, w.obj(cid)?.class))
            };
            match target {
                Some((cid, CLASS_ARC)) => assign(e, vm, id, cid)?,
                None | Some((_, CLASS_AUDIO_CLIP)) => {
                    clear(e, id)?;
                    return set(vm, a);
                }
                _ => return Err(crate::native::host("unsupported AudioSource resource")),
            }
            Ok(None)
        });
    }
    on(vm, e, AS, &["SkipToNextElementIfHasContainer"], 0, false, move |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        if let Some(cid) = assigned(e, id)? {
            let active = active_voice(e, id)?.is_some();
            select_next_clip(e, vm, id, cid)?;
            if active { super::play(e, vm, id, 0.)?; }
        }
        Ok(None)
    });
    on(vm, e, AS, &["get_isContainerPlaying"], 0, false, |e, _, a| {
        let source_id = e.world()?.id(&a[0])?;
        Ok(boolean(active_voice(e, source_id)?.is_some()))
    });
    on(vm, e, AS, &["GetAudioRandomContainerRuntimeMeterValue"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::F32(meter_db(e, id)?)))
    });
}

fn active_voice(e: &Engine, id: i32) -> R<Option<super::Voice>> {
    if !containers(e)?.by_source.contains_key(&id) { return Ok(None); }
    let Some(v) = e.audio()?.voices.get(&id).cloned() else { return Ok(None) };
    let time = super::now(e)?;
    let Some(clip) = v.clip else { return Ok(None) };
    if !v.playing || v.paused_at.is_some() || time < v.started
        || v.scheduled_end.is_some_and(|end| time >= end)
        || (props::get_num(e, id, "Loop", 0.)? == 0.
            && super::cursor(e, id, &v)? >= f64::from(super::clip_length(e, clip)?))
    {
        return Ok(None);
    }
    Ok(Some(v))
}

// Unity 6000.7 Linux AudioSource meter (0x1e5c4a0) reports -80 dB
// without a live meter. Estimate the active level from the most recent
// DSP buffer. Native attack/release smoothing is not established.
fn meter_db(e: &Engine, id: i32) -> R<f32> {
    const FLOOR: f32 = -80.;
    let Some(v) = active_voice(e, id)? else { return Ok(FLOOR) };
    let Some(clip) = v.clip else { return Ok(FLOOR) };
    if props::get_num(e, id, "Mute", 0.)? != 0. { return Ok(FLOOR); }
    let t = super::cursor(e, id, &v)?;
    let gain = props::get_num(e, id, "m_Volume", 1.)? as f32 * v.gain() * super::mixer::levels(e, &v)?.0;
    let n = e.audio()?.dsp_buffer_size() as usize;
    let (_, frames) = super::output::tap_window(e, clip, t, n)
        .map_err(|err| crate::native::host(format!("AudioSource meter: {err:#}")))?;
    let peak = frames.iter().flatten().fold(0.0_f32, |p, x| p.max(x.abs()));
    Ok((20. * (gain * peak).log10()).max(FLOOR))
}

#[cfg(test)]
#[path = "random_container_tests.rs"]
mod tests;
