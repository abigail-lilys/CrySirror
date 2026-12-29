// SPDX-License-Identifier: MPL-2.0
//! AudioClipPlayable -> AudioMixerPlayable* -> AudioPlayableOutput. Linux 2023.2
//! 109b870/1097a70: report PCM frames / source frequency only when a
//! live channel reports a cursor. Graph time is never a playback sample.
use super::kinds::Prop;
use super::*;
use std::sync::Weak;
const CLIP: &str = "UnityEngine.Audio.AudioClipPlayable";
#[derive(Clone)]
pub(super) struct Transport {
    domain: Weak<Engine>,
    serial: u64,
    start: f64,
    position: Option<(u64, u32, bool)>,
}
impl Transport {
    pub(super) fn seek(&mut self, t: f64) {
        self.serial = self.serial.wrapping_add(1);
        self.start = t.max(0.);
        self.position = None;
    }
}

pub(super) fn domain(vm: &Runtime, e: &Shared) -> Option<Transport> {
    vm.assemblies()
        .any(|(_, m)| {
            m.name == "UnityEngine.CoreModule"
                && crate::native::bind::props::mono6::verified_linux_core(e, m.module_version_id)
        })
        .then(|| Transport {
            domain: Arc::downgrade(e),
            serial: 0,
            start: 0.,
            position: None,
        })
}

pub(in crate::native::bind) struct Plan {
    pub id: isize,
    pub serial: u64,
    pub source: i32,
    pub clip: i32,
    pub gain: f32,
    pub pan: f32,
    pub speed: f32,
    pub looping: bool,
    pub paused: bool,
    pub start: f64,
    pub delay: f64,
    pub end: f64,
}

// AudioPlayableTraverser::Traverse (Linux 2023.2 1098d10) multiplies
// each port's gain with its parent's. The mixer constructor discards
// normalizeInputVolumes (109c320, also Linux 6000.7 1e6a690).
// Walk the reachable ports in parent-first order. Rejoining paths add
// gain, never new transports. Avoid recursion on guest-controlled graphs.
fn mixer_leaves(t: &Tables, root: isize, gain: f32) -> R<Vec<(isize, f32)>> {
    const MIXER: &str = "UnityEngine.Audio.AudioMixerPlayable";
    let mut pending = HashMap::from([(root, (0usize, gain))]);
    let mut todo = vec![root];
    while let Some(id) = todo.pop() {
        let Some(p) = t.playables.get(&id).filter(|p| p.kind == Some(MIXER)) else {
            continue;
        };
        for &(src, _) in &p.inputs {
            if src == 0 {
                continue;
            }
            let count = &mut pending.entry(src).or_default().0;
            if *count == 0 && src != root {
                todo.push(src)
            }
            *count += 1;
        }
    }
    if pending[&root].0 == 0 {
        todo.push(root)
    }
    let mut leaves = Vec::new();
    while let Some(id) = todo.pop() {
        let (_, weight) = pending.remove(&id).unwrap();
        let Some(p) = t.playables.get(&id) else {
            continue;
        };
        if p.kind != Some(MIXER) {
            if p.audio.is_some() {
                leaves.push((id, weight))
            }
            continue;
        }
        for &(src, w) in &p.inputs {
            if src == 0 {
                continue;
            }
            let (count, total) = pending.get_mut(&src).unwrap();
            *total += weight * w;
            *count -= 1;
            if *count == 0 {
                todo.push(src)
            }
        }
    }
    if !pending.is_empty() {
        return Err(host("cyclic AudioMixerPlayable graph"));
    }
    Ok(leaves)
}

pub(in crate::native::bind) fn plans(e: &Engine) -> R<Vec<Plan>> {
    let t = tables()?;
    let mut result = std::collections::BTreeMap::<isize, Plan>::new();
    for o in t
        .outputs
        .values()
        .filter(|o| o.kind == outputs::OutputKind::Audio)
    {
        let Some(target) = &o.target else { continue };
        let Some(root) = t.playables.get(&o.source) else {
            continue;
        };
        if !t.graphs.get(&root.graph).is_some_and(|g| g.playing) {
            continue;
        }
        let direct = [(o.source, o.weight)];
        let mixed;
        let inputs = if root.audio.is_some() {
            &direct[..]
        } else {
            mixed = mixer_leaves(&t, o.source, o.weight)?;
            mixed.as_slice()
        };
        for &(id, weight) in inputs {
            let p = &t.playables[&id];
            let Some(a) = p
                .audio
                .as_ref()
                .filter(|a| std::ptr::eq(a.domain.as_ptr(), e))
            else {
                continue;
            };
            let Some(Prop::Obj(Some(clip))) = p.props.get("clip") else {
                continue;
            };
            let w = e.world()?;
            let Some(source) = w.try_id(&Value::Object(target.object())) else {
                continue;
            };
            let Some(clip) = w.try_id(&Value::Object(clip.object())) else {
                continue;
            };
            let f = |key: &str, def| match p.props.get(key) {
                Some(Prop::F32(x)) => *x,
                _ => def,
            };
            let d = |key: &str| match p.props.get(key) {
                Some(Prop::F64(x)) => *x,
                _ => 0.,
            };
            let gain = weight * f("volume", 1.);
            if let Some(existing) = result.get_mut(&id) {
                if existing.source != source {
                    return Err(host(
                        "one audio playable routed to multiple AudioSource targets",
                    ));
                }
                existing.gain += gain;
                continue;
            }
            result.insert(
                id,
                Plan {
                    id,
                    serial: a.serial,
                    source,
                    clip,
                    gain,
                    pan: f("pan", 0.),
                    speed: p.speed as f32,
                    looping: matches!(p.props.get("looped"), Some(Prop::Bool(true))),
                    paused: !p.playing || p.speed == 0.,
                    start: a.start,
                    delay: d("startDelay"),
                    end: d("pauseDelay"),
                },
            );
        }
    }
    Ok(result.into_values().collect())
}

pub(in crate::native::bind) fn observe(
    id: isize,
    serial: u64,
    position: Option<(u64, u32, bool)>,
) -> R<()> {
    if let Some(a) = tables()?
        .playables
        .get_mut(&id)
        .and_then(|p| p.audio.as_mut())
        && a.serial == serial
    {
        a.position = position.filter(|(_, rate, _)| *rate > 0);
    }
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if domain(vm, e).is_some() {
        vm.bind_named(CLIP, "GetClipPositionSecInternal", 1, true, |vm, a| {
            let pos = playable(vm, &a[0], |p| p.audio.as_ref().and_then(|s| s.position))?;
            Ok(Some(Value::F32(pos.map_or(0., |(frame, rate, _)| {
                frame as f32 / rate as f32
            }))))
        });
    }
    on(
        vm,
        e,
        CLIP,
        &["GetIsChannelPlayingInternal"],
        1,
        true,
        |_, vm, a| {
            Ok(boolean(playable(vm, &a[0], |p| {
                p.audio
                    .as_ref()
                    .and_then(|s| s.position)
                    .is_some_and(|(_, _, playing)| playing)
            })?))
        },
    );
}
