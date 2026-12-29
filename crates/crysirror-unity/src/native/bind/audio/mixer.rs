// SPDX-License-Identifier: MPL-2.0
//! Unity release mixer constants. Snapshot and group PPtrs identify the
//! objects, GUIDs identify rows in the separately packed constant tables.
use super::*;
use managed::{Fields, Value as Field};

mod curves;

const MIX: &str = "UnityEngine.Audio.AudioMixer";
const GROUP: &str = "UnityEngine.Audio.AudioMixerGroup";
const SNAP: &str = "UnityEngine.Audio.AudioMixerSnapshot";

fn fields(v: &Field) -> R<&Fields> {
    if let Field::Struct(f) = v {
        Ok(f)
    } else {
        Err(host("invalid mixer row"))
    }
}
fn guid(f: &Fields) -> R<[u32; 4]> {
    let mut v = [0; 4];
    for (i, word) in v.iter_mut().enumerate() {
        *word = f
            .int(&format!("data[{i}]"))
            .ok_or_else(|| host("invalid mixer GUID"))? as u32;
    }
    Ok(v)
}
fn guids(f: &Fields, key: &str) -> R<Vec<[u32; 4]>> {
    f.array(key)
        .unwrap_or_default()
        .iter()
        .map(|v| guid(fields(v)?))
        .collect()
}
fn words(f: &Fields, key: &str) -> R<Vec<u32>> {
    f.array(key)
        .unwrap_or_default()
        .iter()
        .map(|v| match v {
            Field::Int(n) => Ok(*n as u32),
            _ => Err(host("invalid mixer integer array")),
        })
        .collect()
}
fn list(e: &Engine, vm: &mut Runtime, id: i32, key: &str) -> R<Vec<i32>> {
    let (data, file) = props::component_fields(e, id)?;
    let mut out = Vec::new();
    for v in data.array(key).unwrap_or_default() {
        let Field::PPtr(p) = v else {
            return Err(host("expected mixer pointer"));
        };
        let obj = props::resolve_pointer(e, vm, file, Some(*p))?;
        if let Some(id) = e.world()?.try_id(&obj) {
            out.push(id);
        }
    }
    Ok(out)
}
fn lookup_groups(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let id = e.world()?.id(&a[0])?;
    let query = if a[1].is_null() {
        String::new()
    } else {
        text(vm, &a[1])?.to_lowercase()
    };
    let mut stack = Vec::new();
    if let Some(master) = props::object_id(e, vm, id, "m_MasterGroup")? {
        stack.push((master, String::new()));
    }
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    while let Some((group, mut path)) = stack.pop() {
        if !seen.insert(group) || path.len() > 16384 {
            return Err(host("invalid mixer group tree"));
        }
        if !path.is_empty() {
            path.push('/');
        }
        path.push_str(&e.world()?.obj(group)?.name);
        if path.to_lowercase().contains(&query) {
            result.push(e.world()?.wrapper(group)?);
        }
        for child in list(e, vm, group, "m_Children")?.into_iter().rev() {
            stack.push((child, path.clone()));
        }
    }
    let ty = e.managed_type(vm, GROUP)?;
    Ok(Some(Value::Object(vm.new_array(ty, result)?)))
}

struct Group {
    parent: Option<usize>,
    volume: usize,
    pitch: usize,
    mute: bool,
    solo: bool,
}
struct Snapshot {
    values: Vec<f32>,
    curves: Vec<curves::Curve>,
}
#[derive(Default)]
pub(super) struct State {
    exposed: HashMap<u32, usize>,
    overrides: HashMap<usize, f32>,
    snapshots: HashMap<[u32; 4], Snapshot>,
    // Win64 2021.3.33f1 HasValidSnapshots reads a mixer flag (+0x64),
    // independent of the current transition. Derive it while resolving the
    // starting object against the constant table, before blends can clear
    // single_target.
    has_valid_snapshots: bool,
    single_target: Option<[u32; 4]>,
    groups: Vec<Group>,
    ids: Vec<[u32; 4]>,
    from: Vec<f32>,
    to: Vec<f32>,
    started: f64,
    duration: f64,
    unscaled: bool,
}
impl State {
    fn load(e: &Engine, vm: &mut Runtime, id: i32) -> R<Self> {
        let (data, file) = props::component_fields(e, id)?;
        let mut s = Self {
            unscaled: data.int("m_UpdateMode") == Some(1),
            ..Self::default()
        };
        let Some(c) = data.fields("m_MixerConstant") else {
            return Ok(s);
        };
        s.ids = guids(c, "groupGUIDs")?;
        for g in c.array("groups").unwrap_or_default() {
            let g = fields(g)?;
            s.groups.push(Group {
                parent: g
                    .int("parentConstantIndex")
                    .and_then(|n| usize::try_from(n).ok()),
                volume: g.int("volumeIndex").unwrap_or(-1) as usize,
                pitch: g.int("pitchIndex").unwrap_or(-1) as usize,
                mute: g.bool("mute").unwrap_or(false),
                solo: g.bool("solo").unwrap_or(false),
            });
        }
        let ids = guids(c, "snapshotGUIDs")?;
        let rows = c.array("snapshots").unwrap_or_default();
        if ids.len() != rows.len() || s.ids.len() != s.groups.len() {
            return Err(host("mixer constant table size mismatch"));
        }
        for (key, row) in ids.iter().zip(rows) {
            let row = fields(row)?;
            let values = match row.get("values") {
                Some(Field::Floats(v)) => v.clone(),
                Some(Field::Array(v)) => v
                    .iter()
                    .map(|x| match x {
                        Field::Float(n) => Ok(*n as f32),
                        _ => Err(host("invalid snapshot value")),
                    })
                    .collect::<R<Vec<_>>>()?,
                _ => return Err(host("missing mixer snapshot values")),
            };
            if values.iter().any(|v| !v.is_finite()) {
                return Err(host("nonfinite snapshot"));
            }
            let curves = curves::read(row, values.len())?;
            s.snapshots.insert(*key, Snapshot { values, curves });
        }
        // UnityPlayer 2021.3.33f1 Win64 RVA 9b71a0 falls back to slot
        // zero of the object array, including a null slot. Constant rows
        // are addressed by GUID and need not be in object order.
        let start = match props::object_id(e, vm, id, "m_StartSnapshot")? {
            Some(snap) => Some(snap),
            None => match data.array("m_Snapshots").and_then(|v| v.first()) {
                Some(Field::PPtr(p)) => {
                    let obj = props::resolve_pointer(e, vm, file, Some(*p))?;
                    e.world()?.try_id(&obj)
                }
                Some(_) => return Err(host("invalid first mixer snapshot pointer")),
                None => None,
            },
        };
        let initial = start
            .map(|snap| object_guid(e, snap, "m_SnapshotID"))
            .transpose()?;
        s.single_target = initial;
        if let Some(key) = initial {
            s.to = s
                .snapshots
                .get(&key)
                .ok_or_else(|| host("missing mixer start snapshot"))?
                .values
                .clone();
            s.has_valid_snapshots = !s.to.is_empty();
        }
        let names = words(c, "exposedParameterNames")?;
        let indices = words(c, "exposedParameterIndices")?;
        if names.len() != indices.len() {
            return Err(host("mixer parameter count mismatch"));
        }
        for (name, idx) in names.into_iter().zip(indices) {
            if idx as usize >= s.to.len() {
                return Err(host("invalid mixer parameter index"));
            }
            s.exposed.insert(name, idx as usize);
        }
        Ok(s)
    }
    fn time(&self, e: &Engine) -> R<f64> {
        let clock = e.clock()?;
        Ok(if self.unscaled {
            clock.unscaled_time
        } else {
            clock.time
        })
    }
    fn value(&self, index: usize, time: f64) -> Option<f32> {
        let target = *self.to.get(index)?;
        if self.duration <= 0. {
            return Some(target);
        }
        let t = ((time - self.started) / self.duration).clamp(0., 1.) as f32;
        let old = *self.from.get(index)?;
        let curve = self.single_target
            .and_then(|key| self.snapshots.get(&key))
            .and_then(|snapshot| snapshot.curves.get(index))
            .copied()
            .unwrap_or_default();
        Some(curve.at(old, target, t))
    }
    fn parameter(&self, index: usize, time: f64) -> Option<f32> {
        self.overrides
            .get(&index)
            .copied()
            .or_else(|| self.value(index, time))
    }
    fn transition(
        &mut self,
        e: &Engine,
        weights: &[([u32; 4], f32)],
        seconds: f32,
        weighted: bool,
    ) -> R<()> {
        if weights.is_empty() || !seconds.is_finite() || seconds < 0. {
            return Err(host("invalid mixer transition"));
        }
        let now = self.time(e)?;
        let single = (!weighted).then_some(weights[0].0);
        // UnityPlayer 2021.3.33f1 9d5d30 retains normalized progress on a
        // repeated TransitionTo. The array overload starts a fresh linear
        // transition even when the array contains one snapshot.
        if single.is_some() && self.single_target == single {
            let progress = if self.duration > 0. {
                ((now - self.started) / self.duration).clamp(0., 1.)
            } else {
                self.from.clone_from(&self.to);
                1.
            };
            self.duration = f64::from(seconds);
            self.started = now - progress * self.duration;
            return Ok(());
        }
        let mut total = 0f32;
        for (key, w) in weights {
            let snap = self.snapshots.get(key).ok_or_else(|| host("unknown snapshot GUID"))?;
            if !w.is_finite() || snap.values.len() != self.to.len() {
                return Err(host("invalid snapshot blend"));
            }
            total += w.max(0.);
        }
        if !total.is_finite() {
            return Err(host("invalid mixer weights"));
        }
        // 9d5ba0 clamps the weights before summing. A zero total leaves
        // the cleared destination at zero, it does not divide by zero.
        let scale = if total > 0. { total.recip() } else { 0. };
        let mut target = vec![0f32; self.to.len()];
        for (key, w) in weights {
            let fraction = w.max(0.) * scale;
            for (dst, value) in target.iter_mut().zip(&self.snapshots[key].values) {
                *dst += value * fraction;
            }
        }
        if target.iter().any(|v| !v.is_finite()) {
            return Err(host("nonfinite mixer target"));
        }
        // Sample the old curve before replacing its target and mode.
        self.from = (0..self.to.len()).map(|i| self.value(i, now).unwrap()).collect();
        self.single_target = single;
        self.started = now;
        self.duration = f64::from(seconds);
        self.to = target;
        Ok(())
    }
}
fn object_guid(e: &Engine, id: i32, key: &str) -> R<[u32; 4]> {
    let (f, _) = props::component_fields(e, id)?;
    guid(
        f.fields(key)
            .ok_or_else(|| host(format!("missing {key}")))?,
    )
}
fn ensure(e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    if !e.audio()?.mixers.contains_key(&id) {
        let state = State::load(e, vm, id)?;
        e.audio()?.mixers.insert(id, state);
    }
    Ok(())
}
fn switch(e: &Engine, vm: &mut Runtime, id: i32, entries: &[(Value, f32)], seconds: f32, weighted: bool) -> R<()> {
    ensure(e, vm, id)?;
    let mut keys = Vec::new();
    for (snapshot, w) in entries {
        let snap = e.world()?.id(snapshot)?;
        if props::object_id(e, vm, snap, "m_AudioMixer")? != Some(id) {
            return Err(host("snapshot belongs to another mixer"));
        }
        keys.push((object_guid(e, snap, "m_SnapshotID")?, *w));
    }
    e.audio()?
        .mixers
        .get_mut(&id)
        .unwrap()
        .transition(e, &keys, seconds, weighted)
}

// Resolve lazy PPtrs once on the script thread. The audio service can then
// evaluate the current faders without entering the managed runtime.
pub(super) fn route(e: &Engine, vm: &mut Runtime, id: i32) -> R<Option<(i32, usize)>> {
    let Some(group) = props::object_id(e, vm, id, "OutputAudioMixerGroup")? else {
        return Ok(None);
    };
    group_route(e, vm, group).map(Some)
}
pub(super) fn group_route(e: &Engine, vm: &mut Runtime, group: i32) -> R<(i32, usize)> {
    let Some(mix) = props::object_id(e, vm, group, "m_AudioMixer")? else {
        return Err(host("unowned audio group"));
    };
    ensure(e, vm, mix)?;
    let key = object_guid(e, group, "m_GroupID")?;
    let audio = e.audio()?;
    let row = audio.mixers[&mix]
        .ids
        .iter()
        .position(|v| *v == key)
        .ok_or_else(|| host("missing mixer group row"))?;
    Ok((mix, row))
}
pub(super) fn contains(
    e: &Engine,
    (owner, row): (i32, usize),
    route: Option<(i32, usize)>,
) -> R<bool> {
    let Some((mix, mut index)) = route else {
        return Ok(false);
    };
    if owner != mix {
        return Ok(false);
    }
    let audio = e.audio()?;
    let Some(s) = audio.mixers.get(&mix) else {
        return Ok(false);
    };
    for _ in 0..s.groups.len() {
        if index == row {
            return Ok(true);
        }
        let Some(parent) = s.groups.get(index).and_then(|g| g.parent) else {
            return Ok(false);
        };
        index = parent;
    }
    Err(host("cyclic mixer group hierarchy"))
}
pub(super) fn levels(e: &Engine, voice: &Voice) -> R<(f32, f32)> {
    let Some((owner, index)) = voice.route else {
        return Ok((1., 1.));
    };
    let audio = e.audio()?;
    let Some(s) = audio.mixers.get(&owner) else {
        return Ok((1., 1.));
    };
    group_levels(s, index, s.time(e)?)
}

// The player's mixer reads channel audibility, independent of any individual
// source's distance, volume or playback state. In the group tree each path
// has a single parent. Use the same live path as the audio service.
fn audibility(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let id = e.world()?.id(&a[0])?;
    let group = e.world()?.id(&a[1])?;
    let guid = object_guid(e, group, "m_GroupID")?;
    ensure(e, vm, id)?;
    let audio = e.audio()?;
    let state = &audio.mixers[&id];
    let Some(index) = state.ids.iter().position(|key| *key == guid) else {
        return Ok(Some(Value::F32(-1.)));
    };
    Ok(Some(Value::F32(group_levels(state, index, state.time(e)?)?.0)))
}

fn group_levels(s: &State, mut index: usize, now: f64) -> R<(f32, f32)> {
    let mut db = 0.;
    let mut pitch = 1.;
    let mut audible = !s.groups.iter().any(|g| g.solo);
    for _ in 0..s.groups.len() {
        let g = s
            .groups
            .get(index)
            .ok_or_else(|| host("invalid mixer parent"))?;
        if g.mute {
            return Ok((0., 1.));
        }
        audible |= g.solo;
        db += s.parameter(g.volume, now).unwrap_or(0.);
        pitch *= s.parameter(g.pitch, now).unwrap_or(1.);
        let Some(parent) = g.parent else {
            let gain = if !audible || db <= -80. {
                0.
            } else {
                10f32.powf(db.min(80.) / 20.)
            };
            return Ok((gain, pitch));
        };
        index = parent;
    }
    Err(host("cyclic mixer group hierarchy"))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    table(
        vm,
        e,
        MIX,
        &[("outputAudioMixerGroup", "m_OutputGroup", P::Object)],
    );
    for ty in [GROUP, SNAP] {
        on(vm, e, ty, &["get_audioMixer"], 0, false, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(Some(props::get_object(e, vm, id, "m_AudioMixer")?))
        });
    }
    on(
        vm,
        e,
        "UnityEngine.AudioSource",
        &["get_outputAudioMixerGroup"],
        0,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(Some(props::get_object(e, vm, id, "OutputAudioMixerGroup")?))
        },
    );
    on(
        vm,
        e,
        "UnityEngine.AudioSource",
        &["set_outputAudioMixerGroup"],
        1,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let previous = props::get_object(e, vm, id, "OutputAudioMixerGroup")?;
            props::set_object(e, id, "OutputAudioMixerGroup", &a[1])?;
            if e.audio()?.voices.contains_key(&id) {
                let next = match route(e, vm, id) {
                    Ok(next) => next,
                    Err(err) => {
                        props::set_object(e, id, "OutputAudioMixerGroup", &previous)?;
                        return Err(err);
                    }
                };
                if let Some(v) = e.audio()?.voices.get_mut(&id) {
                    v.route = next;
                }
            }
            Ok(None)
        },
    );
    on(vm, e, MIX, &["get_updateMode"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(
            props::get_num(e, id, "m_UpdateMode", 0.)? as i32
        )))
    });
    on(vm, e, MIX, &["set_updateMode"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let mode = a[1].as_i32()?;
        if !matches!(mode, 0 | 1) {
            return Err(host("invalid mixer update mode"));
        }
        if let Some(s) = e.audio()?.mixers.get_mut(&id) {
            let elapsed = s.time(e)? - s.started;
            s.unscaled = mode == 1;
            s.started = s.time(e)? - elapsed;
        }
        props::update_fields(e, id, |f| {
            props::set_field(f, "m_UpdateMode", Field::Int(mode.into()))
        })?;
        Ok(None)
    });
    on(vm, e, MIX, &["GetAbsoluteAudibilityFromGroup"], 1, false, audibility);
    on(vm, e, MIX, &["FindMatchingGroups"], 1, false, lookup_groups);
    on(vm, e, MIX, &["HasValidSnapshots"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        ensure(e, vm, id)?;
        Ok(boolean(e.audio()?.mixers[&id].has_valid_snapshots))
    });
    on(vm, e, MIX, &["FindSnapshot"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let name = text(vm, &a[1])?;
        for snap in list(e, vm, id, "m_Snapshots")? {
            if e.world()?.obj(snap)?.name == name {
                return Ok(Some(e.world()?.wrapper(snap)?));
            }
        }
        Ok(Some(Value::Null))
    });
    // 2018.2 still exports the instance icall on the snapshot. Later
    // players move it to the mixer behind a managed TransitionTo wrapper.
    let snapshot_icall = vm.assemblies().any(|(module, asm)| {
        matches!(asm.name.as_str(), "UnityEngine" | "UnityEngine.AudioModule")
            && vm.find_method(module, SNAP, "TransitionTo", 1)
                .and_then(|m| asm.method(m.token))
                .is_ok_and(|m| m.signature.has_this && m.body.is_none() && m.impl_flags & 0x1003 == 0x1000)
    });
    if e.since(2018, 1) && !snapshot_icall {
        on(
            vm,
            e,
            MIX,
            &["TransitionToSnapshotInternal"],
            2,
            false,
            |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                switch(e, vm, id, &[(a[1].clone(), 1.)], f32_arg(&a[2])?, false)?;
                Ok(None)
            },
        );
    } else {
        on(vm, e, SNAP, &["TransitionTo"], 1, false, |e, vm, a| {
            let snap = e.world()?.id(&a[0])?;
            let id = props::object_id(e, vm, snap, "m_AudioMixer")?
                .ok_or_else(|| host("unowned mixer snapshot"))?;
            switch(e, vm, id, &[(a[0].clone(), 1.)], f32_arg(&a[1])?, false)?;
            Ok(None)
        });
    }
    on(
        vm,
        e,
        MIX,
        &["TransitionToSnapshots"],
        3,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let snapshots = vm.array_values(&a[1])?;
            let weights = vm.array_values(&a[2])?;
            if snapshots.len() != weights.len() {
                return Err(host("mixer weights and snapshot count differ"));
            }
            let entries = snapshots
                .into_iter()
                .zip(weights)
                .map(|(obj, w)| Ok((obj, f32_arg(&w)?)))
                .collect::<R<Vec<_>>>()?;
            switch(e, vm, id, &entries, f32_arg(&a[3])?, true)?;
            Ok(None)
        },
    );
    for (op, arity) in [("SetFloat", 2), ("GetFloat", 2), ("ClearFloat", 1)] {
        on(vm, e, MIX, &[op], arity, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let hash = crc32fast::hash(text(vm, &a[1])?.as_bytes());
            ensure(e, vm, id)?;
            let mut audio = e.audio()?;
            let state = audio.mixers.get_mut(&id).unwrap();
            let Some(&idx) = state.exposed.get(&hash) else {
                if op == "GetFloat" {
                    put(vm, &a[2], Value::F32(0.))?;
                }
                return Ok(boolean(false));
            };
            match op {
                "SetFloat" => {
                    let v = f32_arg(&a[2])?;
                    if !v.is_finite() {
                        return Ok(boolean(false));
                    }
                    state.overrides.insert(idx, v);
                }
                "ClearFloat" => {
                    state.overrides.remove(&idx);
                }
                _ => {
                    let value = state
                        .parameter(idx, state.time(e)?)
                        .ok_or_else(|| host("missing mixer parameter"))?;
                    put(vm, &a[2], Value::F32(value))?;
                }
            }
            Ok(boolean(true))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};
    use std::{fs, path::PathBuf};

    fn record<const N: usize>(pairs: [(&str, Field); N]) -> Fields {
        Fields(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
    }
    fn ptr(id: i32) -> Field {
        Field::PPtr(crate::PPtr {
            file_id: props::INSTANCE_FILE,
            path_id: id.into(),
        })
    }
    fn key(n: i64) -> Field {
        Field::Struct(record([
            ("data[0]", Field::Int(n)),
            ("data[1]", Field::Int(0)),
            ("data[2]", Field::Int(0)),
            ("data[3]", Field::Int(0)),
        ]))
    }
    fn row(db: f64) -> Field {
        Field::Struct(record([(
            "values",
            Field::Array(vec![Field::Float(db), Field::Float(1.)]),
        )]))
    }
    #[test]
    fn sparse_mixer_curves_validate_offsets_and_order() {
        let columns = |types: &[i64], indices: &[i64]| {
            let column =
                |values: &[i64]| Field::Array(values.iter().copied().map(Field::Int).collect());
            record([
                ("transitionTypes", column(types)),
                ("transitionIndices", column(indices)),
            ])
        };
        use curves::Curve::*;
        assert_eq!(
            curves::read(&columns(&[2, 5, 1], &[2, 0, 2]), 3).unwrap(),
            [End, Linear, Smooth]
        );
        for bad in [
            columns(&[1], &[]),
            columns(&[1], &[-1]),
            columns(&[0], &[3]),
            columns(&[7], &[0]),
        ] {
            assert!(curves::read(&bad, 3).is_err());
        }
        let from = -16.;
        let to = 0.;
        for (mode, expected) in [
            (Linear, -12.),
            (Smooth, -13.5),
            (Square, -15.),
            (Root, -8.),
            (Start, 0.),
            (End, -16.),
        ] {
            assert_eq!(mode.at(from, to, 0.25), expected);
            assert_eq!(mode.at(from, to, 0.), from);
            assert_eq!(mode.at(from, to, 1.), to);
        }
        assert_eq!(Start.at(from, to, 1e-9), from);
        assert!((Attenuation.at(-80., 0., 0.5) + 6.02).abs() < 0.02);
    }

    #[test]
    #[ignore = "requires the original Linux Mono Audio and Core modules"]
    fn original_mixer_snapshot_curves() -> anyhow::Result<()> {
        let dir = PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
        let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
        let mut vm = Runtime::with_game_config(Default::default());
        for name in [
            "Unity.Scripting",
            "UnityEngine.ScriptingModule",
            "UnityEngine.CoreModule",
        ] {
            let path = dir.join(format!("{name}.dll"));
            if path.is_file() {
                vm.load_assembly(&fs::read(path)?)?;
            }
        }
        let module = vm.load_assembly(&fs::read(dir.join("UnityEngine.AudioModule.dll"))?)?;
        let e = session::empty_engine_for_target(&version, [640, 480], Some(24));
        bind::install(&mut vm, &e);
        let mut asset = |class, name, fields| -> R<i32> {
            let ty = crate::native::classes::managed(class).unwrap();
            let obj = vm.new_object(&e.managed_type(&vm, &ty)?)?;
            bind::material::new_asset(&e, &mut vm, obj, class, name, fields)
        };
        let mix = asset(240, "Mixer", Fields::default())?;
        let group = asset(
            273,
            "Group",
            record([("m_GroupID", key(1)), ("m_AudioMixer", ptr(mix))]),
        )?;
        let a = asset(
            272,
            "A",
            record([("m_AudioMixer", ptr(mix)), ("m_SnapshotID", key(2))]),
        )?;
        let b = asset(
            272,
            "B",
            record([("m_AudioMixer", ptr(mix)), ("m_SnapshotID", key(3))]),
        )?;
        let custom = record([
            ("values", Field::Floats(vec![-16., 2.])),
            (
                "transitionTypes",
                Field::Array(vec![Field::Int(3), Field::Int(2)]),
            ),
            (
                "transitionIndices",
                Field::Array(vec![Field::Int(1), Field::Int(0)]),
            ),
        ]);
        let constants = record([
            ("groupGUIDs", Field::Array(vec![key(1)])),
            (
                "groups",
                Field::Array(vec![Field::Struct(record([
                    ("volumeIndex", Field::Int(0)),
                    ("pitchIndex", Field::Int(1)),
                ]))]),
            ),
            ("snapshotGUIDs", Field::Array(vec![key(2), key(3)])),
            (
                "snapshots",
                Field::Array(vec![row(0.), Field::Struct(custom)]),
            ),
        ]);
        props::update_fields(&e, mix, |f| {
            *f = record([
                ("m_StartSnapshot", ptr(a)),
                ("m_Snapshots", Field::Array(vec![ptr(a), ptr(b)])),
                ("m_MixerConstant", Field::Struct(constants)),
            ])
        })?;
        let (owner, g, from, to) = {
            let w = e.world()?;
            (
                w.wrapper(mix)?,
                w.wrapper(group)?,
                w.wrapper(a)?,
                w.wrapper(b)?,
            )
        };
        let transition = vm.find_method(module, SNAP, "TransitionTo", 1)?;
        let multi = vm.find_method(module, MIX, "TransitionToSnapshots", 3)?;
        // 2020.3 and 2021.3 expose snapshot transitions without a managed
        // audibility getter. Observe their effect through the live mixer.
        let gain = if e.since(2022, 3) {
            Some(vm.find_method(module, MIX, "GetAbsoluteAudibilityFromGroup", 1)?)
        } else {
            assert!(vm.find_method(module, MIX, "GetAbsoluteAudibilityFromGroup", 1).is_err());
            None
        };
        let check = |vm: &mut Runtime, db: f32, pitch: f32| -> anyhow::Result<()> {
            let args = [owner.clone(), g.clone()];
            let measured = match &gain {
                Some(method) => vm.invoke(method.clone(), &args)?,
                None => audibility(&e, vm, &args)?,
            };
            let Some(Value::F32(actual)) = measured else { panic!("gain") };
            assert!(
                (actual - 10f32.powf(db / 20.)).abs() < 1e-6,
                "{version} expected {db} dB, got {actual}"
            );
            let audio = e.audio()?;
            let s = &audio.mixers[&mix];
            assert_eq!(group_levels(s, 0, s.time(&e)?)?.1, pitch);
            Ok(())
        };
        for (start, db, pitch) in [(0, -16., 2.), (i32::MAX, -16., 2.), (a, 0., 1.)] {
            props::update_fields(&e, mix, |f| {
                props::set_field(f, "m_StartSnapshot", ptr(start));
                props::set_field(f, "m_Snapshots", Field::Array(vec![ptr(b), ptr(a)]));
            })?;
            check(&mut vm, db, pitch)?;
            assert!(e.audio()?.mixers[&mix].has_valid_snapshots);
            e.audio()?.mixers.remove(&mix);
        }
        for slots in [vec![], vec![ptr(0), ptr(b)]] {
            props::update_fields(&e, mix, |f| {
                props::set_field(f, "m_StartSnapshot", ptr(0));
                props::set_field(f, "m_Snapshots", Field::Array(slots));
            })?;
            let state = State::load(&e, &mut vm, mix)?;
            assert!(state.single_target.is_none());
            assert!(!state.has_valid_snapshots);
        }
        props::update_fields(&e, mix, |f| {
            props::set_field(f, "m_StartSnapshot", ptr(a));
            props::set_field(f, "m_Snapshots", Field::Array(vec![ptr(a), ptr(b)]));
        })?;
        vm.invoke(transition.clone(), &[from.clone(), Value::F32(4.)])?;
        check(&mut vm, 0., 1.)?;
        vm.invoke(transition.clone(), &[to.clone(), Value::F32(4.)])?;
        e.clock.lock().unwrap().time += 1.;
        check(&mut vm, -1., 1.5)?;
        vm.invoke(transition.clone(), &[to.clone(), Value::F32(8.)])?;
        e.clock.lock().unwrap().time += 2.;
        check(&mut vm, -4., 1. + 0.5f32.sqrt())?;
        vm.invoke(transition.clone(), &[from.clone(), Value::F32(2.)])?;
        e.clock.lock().unwrap().time += 1.;
        check(&mut vm, -2., 1. + 0.5f32.sqrt() / 2.)?;
        vm.invoke(transition, &[from.clone(), Value::F32(0.)])?;
        let blend = |vm: &mut Runtime,
                     nodes: Vec<Value>,
                     weights: Vec<f32>,
                     seconds: f32|
         -> anyhow::Result<()> {
            let ty = vm.find_type(module, SNAP)?;
            let snaps = vm.new_array(ty, nodes)?;
            let _root = vm.root(snaps)?;
            let single = vm.builtin("System.Single");
            let weights = vm.new_array(
                single,
                weights.into_iter().map(Value::F32).collect(),
            )?;
            vm.invoke(
                multi.clone(),
                &[
                    owner.clone(),
                    Value::Object(snaps),
                    Value::Object(weights),
                    Value::F32(seconds),
                ],
            )?;
            Ok(())
        };
        blend(&mut vm, vec![to.clone()], vec![1.], 2.)?;
        e.clock.lock().unwrap().time += 1.;
        check(&mut vm, -8., 1.5)?;
        blend(&mut vm, vec![from.clone(), to.clone()], vec![1., 3.], 0.)?;
        check(&mut vm, -12., 1.75)?;
        blend(&mut vm, vec![from.clone(), to.clone()], vec![-1., 2.], 0.)?;
        check(&mut vm, -16., 2.)?;
        assert!(blend(&mut vm, vec![from.clone(), to.clone()], vec![1.], 0.).is_err());
        check(&mut vm, -16., 2.)?;
        blend(&mut vm, vec![from, to], vec![0., 0.], 0.)?;
        check(&mut vm, 0., 0.)?;
        Ok(())
    }

    #[test]
    #[ignore = "requires original Mono CoreModule and AudioModule"]
    fn original_mixer_group_audibility() -> anyhow::Result<()> {
        let dir = PathBuf::from(std::env::var_os("UNITY_FRAMEWORK_DIR").unwrap());
        let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
        let mut vm = Runtime::with_game_config(Default::default());
        for name in ["Unity.Scripting", "UnityEngine.CoreModule"] {
            let path = dir.join(format!("{name}.dll"));
            if path.is_file() {
                vm.load_assembly(&fs::read(path)?)?;
            }
        }
        let module = vm.load_assembly(&fs::read(dir.join("UnityEngine.AudioModule.dll"))?)?;
        let e = session::empty_engine_for_target(&version, [640, 480], Some(24));
        bind::install(&mut vm, &e);
        let mut asset = |class, name, fields| -> R<i32> {
            let ty = crate::native::classes::managed(class).unwrap();
            let obj = vm.new_object(&e.managed_type(&vm, &ty)?)?;
            bind::material::new_asset(&e, &mut vm, obj, class, name, fields)
        };
        let constants = record([
            ("groupGUIDs", Field::Array(vec![key(1), key(2)])),
            ("groups", Field::Array(vec![
                Field::Struct(record([("volumeIndex", Field::Int(0))])),
                Field::Struct(record([("volumeIndex", Field::Int(1)), ("parentConstantIndex", Field::Int(0))])),
            ])),
            ("snapshotGUIDs", Field::Array(vec![key(3)])),
            ("snapshots", Field::Array(vec![Field::Struct(record([("values", Field::Floats(vec![-6., -14.]))]))])),
        ]);
        let mix = asset(240, "Mixer", record([("m_MixerConstant", Field::Struct(constants))]))?;
        let start = asset(272, "Start", record([("m_AudioMixer", ptr(mix)), ("m_SnapshotID", key(3))]))?;
        props::update_fields(&e, mix, |f| {
            props::set_field(f, "m_Snapshots", Field::Array(vec![ptr(start)]));
        })?;
        let group = asset(273, "Music", record([("m_GroupID", key(2)), ("m_AudioMixer", ptr(mix))]))?;
        let other = asset(273, "Unknown", record([("m_GroupID", key(5)), ("m_AudioMixer", ptr(mix))]))?;
        let entry = vm.find_method(module, MIX, "GetAbsoluteAudibilityFromGroup", 1)?;
        let mut check = |id, expected: f32| -> anyhow::Result<()> {
            let args = {
                let w = e.world()?;
                [w.wrapper(mix)?, w.wrapper(id)?]
            };
            let Some(Value::F32(actual)) = vm.invoke(entry.clone(), &args)? else { panic!("audibility") };
            assert!((actual - expected).abs() < 1e-6, "{version}: {actual} vs {expected}");
            Ok(())
        };
        check(other, -1.)?;
        check(group, 0.1)?;
        e.audio()?.mixers.get_mut(&mix).unwrap().overrides.insert(0, -26.);
        check(group, 0.01)?;
        e.audio()?.mixers.get_mut(&mix).unwrap().groups[0].mute = true;
        check(group, 0.)?;
        Ok(())
    }

    #[test]
    #[ignore = "requires the framework modules and MixerStates harnesses"]
    fn mixer_states() -> anyhow::Result<()> {
        let root = PathBuf::from(std::env::var_os("LEGACY_GUI_PROBES").unwrap());
        for version in ["2017.4.24f1", "2018.2.21f1", "2019.4.9f1"] {
            let year = &version[..4];
            let dir = PathBuf::from(std::env::var_os(format!("UNITY_MODULES_{year}")).unwrap());
            let mut vm = Runtime::with_game_config(Default::default());
            for module in ["CoreModule", "AudioModule"] {
                vm.load_assembly(&fs::read(dir.join(format!("UnityEngine.{module}.dll")))?)?;
            }
            let probe =
                vm.load_assembly(&fs::read(root.join(format!("MixerStates{year}.dll")))?)?;
            let e = session::empty_engine(version, [640, 480]);
            bind::install(&mut vm, &e);
            let scene = e.world()?.new_scene("Mixer", "Mixer.unity", 0);
            e.world()?.active_scene = scene;
            let go = bind::core::create_game_object(&e, &mut vm, None, "Source", false)?;
            let ty = e.managed_type(&vm, "UnityEngine.AudioSource")?;
            let source = bind::core::add_component(&e, &mut vm, go, &ty)?;
            let mut asset = |class, name, fields| -> R<i32> {
                let ty = crate::native::classes::managed(class).unwrap();
                let obj = vm.new_object(&e.managed_type(&vm, &ty)?)?;
                bind::material::new_asset(&e, &mut vm, obj, class, name, fields)
            };
            let mix = asset(240, "Mixer", Fields::default())?;
            let music = asset(
                273,
                "Music",
                record([("m_AudioMixer", ptr(mix)), ("m_GroupID", key(2))]),
            )?;
            let master = asset(
                273,
                "Master",
                record([
                    ("m_AudioMixer", ptr(mix)),
                    ("m_GroupID", key(1)),
                    ("m_Children", Field::Array(vec![ptr(music)])),
                ]),
            )?;
            let normal = asset(
                272,
                "Normal",
                record([("m_AudioMixer", ptr(mix)), ("m_SnapshotID", key(3))]),
            )?;
            let quiet = asset(
                272,
                "Quiet",
                record([("m_AudioMixer", ptr(mix)), ("m_SnapshotID", key(4))]),
            )?;
            let constants = record([
                ("groupGUIDs", Field::Array(vec![key(1), key(2)])),
                (
                    "groups",
                    Field::Array(vec![
                        Field::Struct(record([("parentConstantIndex", Field::Int(-1))])),
                        Field::Struct(record([
                            ("parentConstantIndex", Field::Int(0)),
                            ("volumeIndex", Field::Int(0)),
                            ("pitchIndex", Field::Int(1)),
                        ])),
                    ]),
                ),
                ("snapshotGUIDs", Field::Array(vec![key(4), key(3)])),
                ("snapshots", Field::Array(vec![row(-20.), row(0.)])),
                (
                    "exposedParameterNames",
                    Field::Array(vec![Field::Int(crc32fast::hash(b"Volume").into())]),
                ),
                ("exposedParameterIndices", Field::Array(vec![Field::Int(0)])),
            ]);
            props::update_fields(&e, mix, |f| {
                *f = record([
                    ("m_MasterGroup", ptr(master)),
                    ("m_StartSnapshot", ptr(normal)),
                    ("m_Snapshots", Field::Array(vec![ptr(normal), ptr(quiet)])),
                    ("m_MixerConstant", Field::Struct(constants)),
                ])
            })?;
            let args = {
                let w = e.world()?;
                [w.wrapper(mix)?, w.wrapper(source)?]
            };
            let check = |vm: &mut Runtime, name: &str, args: &[Value]| -> anyhow::Result<()> {
                eprintln!("{version} MixerStates.{name}");
                assert_eq!(
                    vm.invoke_static(probe, "MixerStates", name, args)?,
                    Some(Value::I32(0)),
                    "{version} {name}"
                );
                Ok(())
            };
            check(&mut vm, "Begin", &args)?;
            let voice = e.audio()?.voices[&source].clone();
            let gain = |db: f32| -> R<()> {
                let (level, pitch) = levels(&e, &voice)?;
                assert!(
                    (level - 10f32.powf(db / 20.)).abs() < 1e-6,
                    "{version} expected {db} dB, actual {level}, voice {voice:?}"
                );
                assert_eq!(pitch, 1.);
                Ok(())
            };
            gain(0.)?;
            e.clock.lock().unwrap().time += 1.;
            {
                let a = e.audio()?;
                let s = &a.mixers[&mix];
                assert_eq!(
                    s.parameter(0, s.time(&e)?),
                    Some(-10.),
                    "snapshot step {version}, start {} duration {} from {:?} to {:?}",
                    s.started,
                    s.duration,
                    s.from,
                    s.to
                );
            }
            gain(-10.)?;
            check(&mut vm, "Half", &[])?;
            gain(-3.)?;
            e.clock.lock().unwrap().unscaled_time += 1.;
            check(&mut vm, "End", &[])?;
            gain(-5.)?;
            check(&mut vm, "StartRecording", &args[1..])?;
            let tick = || -> R<()> {
                let mut c = e.clock.lock().unwrap();
                c.realtime += 16. / 48000.;
                c.unscaled_time += 16. / 48000.;
                Ok(())
            };
            tick()?;
            let buffer = vm
                .invoke_static(probe, "MixerStates", "Buffer", &[])?
                .unwrap();
            let group = e.world()?.wrapper(master)?;
            let renderer = "UnityEngine.AudioRenderer";
            let ty = e.managed_type(&vm, renderer)?;
            assert_eq!(
                vm.invoke_static(
                    ty.assembly,
                    renderer,
                    "AddMixerGroupSink",
                    &[group, buffer.clone(), Value::I32(1)]
                )?,
                Some(Value::I32(1))
            );
            check(&mut vm, "Record", &[buffer])?;
            tick()?;
            check(&mut vm, "SecondFrame", &[])?;
        }
        Ok(())
    }
}
