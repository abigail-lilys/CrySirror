// SPDX-License-Identifier: MPL-2.0
//! Legacy Animation components use named, independently mutable AnimationState
//! handles. They do not have AnimatorController state machines.
mod bindings;
mod culling;
mod curves;
mod events;
pub(super) use events::info::install as install_event_info;
use super::*;
use crate::animator::{Binding, mix_poses};
use crate::managed::Value as Field;
use crysirror_dotnet::clr::heap::RootedObject;
use curves::{Data, wrapped};
use std::collections::{BTreeMap, HashSet};

// AnimationClips predate Mecanim and the m_Legacy flag.
fn predates_mecanim(e: &Engine) -> bool {
    matches!(e.unity_version.split('.').next(), Some("1" | "2" | "3"))
}

pub(super) fn sample_clip(e:&Engine, vm:&mut Runtime, go:i32, cl:i32, time:f32, mode:i32) -> R<()> {
            let legacy=props::with_fields(e,cl,|f,_| f.bool("m_Legacy").unwrap_or_else(|| predates_mecanim(e)))?;
            if !legacy {
                let src = {
                    let w = e.world()?;
                    match &w.obj(cl)?.kind {
                        Kind::Asset(asset) => asset.source,
                        _ => None,
                    }
                };
                let mut types = Vec::new();
                let mut clip = if let Some(src)=src {
                    read_clip(&mut *e.files()?,src,&mut HashMap::new(),&mut types)?
                } else {
                    let mut clip = props::with_fields(e,cl,|f,_| Clip::decode(f))?.map_err(anyhow_err)?;
                    slots::intern(&mut *e.files()?, None, &mut clip);
                    clip
                };
                let t = wrapped(
                    time - clip.start,
                    clip.duration(),
                    if mode == 0 && clip.looping { 2 } else { mode },
                );
                clip.looping = false;
                pose::apply(e, vm, go, &types, &clip.bound_pose(t))?;
                return Ok(());
            }
            let c = data(e, cl)?;
            let t = c.start
                + wrapped(
                    time - c.start,
                    c.end - c.start,
                    if mode == 0 { c.wrap } else { mode },
                );
            pose::apply(e, vm, go, &[], &c.values(t)?)?;
    Ok(())
}

#[derive(Default)]
pub(super) struct Registry {
    next_event: isize,
    borrowed_events: HashMap<isize, native_event::Data>,
    next: isize,
    components: HashMap<i32, Component>,
    states: HashMap<isize, State>,
    clips: HashMap<i32, Arc<Data>>,
}
#[derive(Default)]
struct Component {
    order: Vec<isize>,
    names: HashMap<String, isize>,
    queue: std::collections::VecDeque<(isize, i32, f32)>,
    active: bool,
    sync_layers: std::collections::BTreeSet<i32>,
    rest: HashMap<(Binding, usize), f32>,
}
#[derive(Clone)]
struct State {
    wrapper: Option<RootedObject>,
    owner: i32,
    clip: i32,
    name: String,
    start: f32,
    end: f32,
    loop_frame: f32,
    // Retain the requested range, even when edits temporarily empty the clip.
    source_range: (f32, f32),
    clip_wrap: i32,
    wrap: i32,
    layer: i32,
    additive: bool,
    speed: f32,
    time: f32,
    weight: f32,
    enabled: bool,
    temporary: bool,
    fire_first: bool,
    culled_elapsed: f32,
    mixing: HashMap<i32, bool>,
    fade: Option<(f32, f32, f32, f32)>,
}
impl State {
    fn length(&self) -> f32 {
        (self.end - self.start).max(0.) + self.loop_frame
    }
    fn mode(&self, component: i32) -> i32 {
        if self.wrap != 0 {
            self.wrap
        } else if self.clip_wrap != 0 {
            self.clip_wrap
        } else if component != 0 {
            component
        } else {
            1
        }
    }
    fn fade_to(&mut self, target: f32, duration: f32) {
        if duration <= 0. {
            self.weight = target;
            self.fade = None;
            self.enabled = target > 0.;
        } else {
            self.fade = Some((self.weight, target, duration, 0.));
            self.enabled = true;
        }
    }
    fn rewind(&mut self) {
        self.culled_elapsed = 0.;
        self.fire_first = true;
        self.time = if self.speed < 0. { self.length() } else { 0. };
    }
    fn stop(&mut self) {
        self.enabled = false;
        self.fade = None;
        self.rewind();
    }
}
fn add(
    e: &Engine,
    vm: &mut Runtime,
    owner: i32,
    clip: i32,
    name: String,
    frames: Option<(i32, i32, bool)>,
) -> R<isize> {
    let (f, _) = props::component_fields(e, clip)?;
    if !f.bool("m_Legacy").unwrap_or_else(|| predates_mecanim(e)) {
        return Err(host("Animation.AddClip requires a legacy clip"));
    }
    let (lo, hi) = clips::time_bounds(&f)?;
    let (first, last, extra) = if let Some((first, last, loop_frame)) = frames {
        let rate = f.float("m_SampleRate").unwrap_or(60.) as f32;
        if !rate.is_finite() || rate <= 0. || first > last {
            return Err(host("invalid legacy clip frame range"));
        }
        (
            if first == i32::MIN { f32::NEG_INFINITY } else { first as f32 / rate },
            if last == i32::MAX { f32::INFINITY } else { last as f32 / rate },
            if loop_frame { 1. / rate } else { 0. },
        )
    } else {
        (f32::NEG_INFINITY, f32::INFINITY, 0.)
    };
    // 1.2 exposes the clip itself. There is no managed AnimationState.
    let root = if e.unity_version.starts_with("1.2.") {
        None
    } else {
        let ty = e.managed_type(vm, "UnityEngine.AnimationState")?;
        let wrapper = vm.new_object(&ty)?;
        Some(vm.root(wrapper)?)
    };
    let mut a = e.animators()?;
    let r = &mut a.legacy;
    let key = r
        .next
        .checked_add(1)
        .ok_or_else(|| host("AnimationState handle overflow"))?;
    if let Some(wrapper) = &root {
        vm.set_field(wrapper.object(), "m_Ptr", Value::NativeInt(key))?;
    }
    r.next = key;
    if let Some(old) = r
        .components
        .get(&owner)
        .and_then(|c| c.names.get(&name))
        .copied()
    {
        r.remove(vm, old)?;
    }
    let c = r.components.entry(owner).or_default();
    c.order.push(key);
    c.names.insert(name.clone(), key);
    r.states.insert(
        key,
        State {
            wrapper: root,
            owner,
            clip,
            name,
            start: first.clamp(lo, hi),
            end: last.clamp(lo, hi),
            loop_frame: extra,
            source_range: (first, last),
            clip_wrap: f.int("m_WrapMode").unwrap_or(0) as i32,
            wrap: 0,
            layer: 0,
            additive: false,
            speed: 1.,
            time: 0.,
            weight: 1.,
            enabled: false,
            temporary: false,
            fire_first: true,
            culled_elapsed: 0.,
            mixing: HashMap::new(),
            fade: None,
        },
    );
    Ok(key)
}
impl Registry {
    fn remove(&mut self, vm: &mut Runtime, key: isize) -> R<()> {
        if let Some(s) = self.states.remove(&key) {
            if let Some(wrapper) = s.wrapper {
                vm.set_field(wrapper.object(), "m_Ptr", Value::NativeInt(0))?;
            }
            if let Some(c) = self.components.get_mut(&s.owner) {
                c.order.retain(|&k| k != key);
                c.queue.retain(|(k, _, _)| *k != key);
                if c.names.get(&s.name) == Some(&key) {
                    c.names.remove(&s.name);
                }
            }
        }
        Ok(())
    }
    fn play(&mut self, key: isize, mode: i32, fade: f32) {
        let Some(s) = self.states.get(&key) else {
            return;
        };
        let (owner, layer) = (s.owner, s.layer);
        for &k in &self.components[&owner].order {
            let Some(st) = self.states.get_mut(&k) else {
                continue;
            };
            if k == key {
                if !st.enabled {
                    st.rewind();
                    st.weight = 0.;
                }
                st.enabled = true;
                st.fade_to(1., fade);
            } else if st.enabled && (mode == 4 || st.layer == layer) {
                if fade > 0. {
                    st.fade_to(0., fade)
                } else {
                    st.stop()
                }
            }
        }
    }
}
pub(in crate::native::bind) fn play_clip(e: &Engine, vm: &mut Runtime, animation: &Value, clip: &Value) -> R<()> {
    let (id, clip, name) = {
        let w = e.world()?;
        let id = w.id(animation)?;
        let cl = w.id(clip)?;
        if w.obj(cl)?.class != 74 { return Err(host("expected AnimationClip")); }
        (id, cl, w.obj(cl)?.name.clone())
    };
    ensure_component(e, vm, id)?;
    let existing = {
        let guard = e.animators()?;
        let r = &guard.legacy;
        r.components[&id].order.iter().copied().find(|k| r.states[k].clip == clip)
    };
    let key = match existing {
        Some(key) => key,
        None => add(e, vm, id, clip, name, None)?,
    };
    e.animators()?.legacy.play(key, 4, 0.);
    Ok(())
}

fn ensure_component(e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    if e.animators()?.legacy.components.contains_key(&id) {
        return Ok(());
    }
    let (f, file) = props::component_fields(e, id)?;
    let mut clips = vec![];
    for p in f.array("m_Animations").unwrap_or_default() {
        let Field::PPtr(p) = p else {
            return Err(host("invalid serialized Animation clip list"));
        };
        if p.is_null() {
            continue;
        }
        let clip = if p.file_id == props::INSTANCE_FILE {
            e.world()?.wrapper(p.path_id as i32)?
        } else {
            loader::load_pptr(
                e,
                vm,
                file.ok_or_else(|| host("missing Animation serialized file"))?,
                *p,
            )?
        };
        let w = e.world()?;
        let cl = w.id(&clip)?;
        clips.push((cl, w.obj(cl)?.name.clone()));
    }
    e.animators()?
        .legacy
        .components
        .insert(id, Component::default());
    let created = (|| -> R<()> {
        for (clip, name) in clips {
            add(e, vm, id, clip, name, None)?;
        }
        Ok(())
    })();
    if created.is_err() {
        let mut a = e.animators()?;
        if let Some(c) = a.legacy.components.remove(&id) {
            for k in c.order {
                a.legacy.remove(vm, k)?;
            }
        }
    }
    created
}
pub(super) fn edited(e: &Engine, clip: i32, (lo, hi): (f32, f32)) -> R<()> {
    let mut guard = e.animators()?;
    guard.legacy.clips.remove(&clip);
    for state in guard.legacy.states.values_mut().filter(|s| s.clip == clip) {
        state.start = state.source_range.0.clamp(lo, hi);
        state.end = state.source_range.1.clamp(lo, hi);
    }
    Ok(())
}
pub(super) fn data(e: &Engine, clip: i32) -> R<Arc<Data>> {
    if let Some(c) = e.animators()?.legacy.clips.get(&clip) {
        return Ok(c.clone());
    }
    let (f, _) = props::component_fields(e, clip)?;
    let c = Arc::new(Data::from_fields(&f)?);
    e.animators()?.legacy.clips.insert(clip, c.clone());
    Ok(c)
}
fn sample(e: &Engine, vm: &mut Runtime, id: i32, dt: f32) -> R<()> {
    ensure_component(e, vm, id)?;
    let go = {
        let w = e.world()?;
        let Kind::Component(c) = &w.obj(id)?.kind else {
            return Err(host("expected Animation component"));
        };
        c.go
    };
    let wrap = props::get_num(e, id, "m_WrapMode", 0.)? as i32;
    let mut playing = Vec::new();
    {
        let mut a = e.animators()?;
        let r = &mut a.legacy;
        let keys = r.components[&id].order.clone();
        // AI 2018.2 SyncLayer (0x8567c0) registers a layer until destruction.
        // The animation update at 0x7eb0f0 averages enabled states' weighted
        // normalized clocks and speeds. It writes the effective rate separately
        // from AnimationState.speed (native offsets +0x40 and +0x3c).
        let mut synced = HashMap::new();
        for &layer in &r.components[&id].sync_layers {
            let (mut w, mut time, mut speed) = (0f32, 0f32, 0f32);
            for &key in &keys {
                let s = &r.states[&key];
                let d = s.length();
                if s.enabled && s.layer == layer && d > 0. {
                    let n = s.weight.max(0.);
                    w += n;
                    time += n * s.time / d;
                    speed += n * s.speed / d;
                }
            }
            if w > 0.0001 {
                synced.insert(layer, (time / w, speed / w));
            }
        }
        for key in keys {
            let Some(s) = r.states.get_mut(&key) else {
                continue;
            };
            if !s.enabled {
                continue;
            }
            let dt = if dt > 0. {
                dt + std::mem::take(&mut s.culled_elapsed)
            } else {
                dt
            };
            if let Some((from, to, n, elapsed)) = s.fade {
                let elapsed = (elapsed + dt).min(n);
                s.weight = from + (to - from) * elapsed / n;
                if elapsed == n {
                    s.fade = None;
                    if to == 0. {
                        s.stop();
                        continue;
                    }
                } else {
                    s.fade = Some((from, to, n, elapsed));
                }
            }
            let rate = if let Some(&(t, speed)) = synced.get(&s.layer) {
                s.time = t * s.length();
                speed * s.length()
            } else {
                s.speed
            };
            let old = s.time;
            let first = s.fire_first;
            s.time += dt * rate;
            if dt > 0. {
                s.fire_first = false;
            }
            let duration = s.length();
            let mode = s.mode(wrap);
            let local = wrapped(s.time, duration, mode);
            if s.weight > 0. {
                playing.push((s.clone(), local, old, first, mode));
            }
            if mode == 1
                && dt > 0.
                && ((s.speed >= 0. && s.time >= duration) || (s.speed < 0. && s.time <= 0.))
            {
                s.stop();
            }
        }
    }
    let mut layers: BTreeMap<i32, Vec<(f32, Vec<(Binding, usize, f32)>)>> = BTreeMap::new();
    let mut callbacks = Vec::new();
    let mut additive = Vec::new();
    for (s, t, old, first, mode) in &playing {
        let c = data(e, s.clip)?;
        if dt > 0. && !c.events.is_empty() {
            for event in events::collect(&c.events, s, *old, *mode, *first)? {
                callbacks.push((s.clone(), event));
            }
        }
        let time = s.start + *t;
        let mut pose = if time > s.end && s.loop_frame > 0. {
            mix_poses(c.values(s.end)?, c.values(s.start)?, &|_| {
                ((time - s.end) / s.loop_frame).clamp(0., 1.)
            })
        } else {
            c.values(time)?
        };
        if !s.mixing.is_empty() {
            let w = e.world()?;
            let paths = pose::targets(&w, go)?;
            let mut allowed = HashSet::new();
            for (&transform, &recursive) in &s.mixing {
                if let Ok(t) = w.tr(transform) {
                    if recursive {
                        allowed.extend(w.hierarchy(t.go));
                    } else {
                        allowed.insert(t.go);
                    }
                }
            }
            pose.retain(|(b, _, _)| paths.get(&b.path).is_some_and(|go| allowed.contains(go)));
        }
        if s.additive {
            additive.push((s.layer, s.weight, pose, c.values(s.start)?));
        } else {
            layers.entry(s.layer).or_default().push((s.weight, pose));
        }
    }
    if !layers.is_empty() || !additive.is_empty() {
        let mut a = e.animators()?;
        let rest = &mut a.legacy.components.get_mut(&id).unwrap().rest;
        let mut known = HashSet::new();
        let missing: Vec<_> = layers
            .values()
            .flatten()
            .flat_map(|(_, p)| p)
            .chain(additive.iter().flat_map(|(_, _, p, _)| p))
            .map(|(b, k, _)| (b.clone(), *k))
            .filter(|v| !rest.contains_key(v) && known.insert(v.clone()))
            .collect();
        for (key, value) in missing
            .iter()
            .cloned()
            .zip(pose::rest(e, vm, go, &[], &missing)?)
        {
            if let Some(v) = value {
                rest.insert(key, v);
            }
        }
        let mut result: Vec<_> = rest.iter().map(|((b, k), v)| (b.clone(), *k, *v)).collect();
        drop(a);
        for group in layers.into_values() {
            let mut sums = HashMap::<Binding, f32>::new();
            let mut mixed = Vec::new();
            for (w, p) in group {
                let bindings: HashSet<_> = p.iter().map(|(b, _, _)| b.clone()).collect();
                for b in bindings {
                    *sums.entry(b).or_default() += w;
                }
                mixed = mix_poses(mixed, p, &|b| w / sums[b]);
            }
            result = mix_poses(result, mixed, &|b| sums[b].min(1.));
        }
        additive.sort_by_key(|s| s.0);
        for (_, weight, p, reference) in additive {
            add_delta(&mut result, &p, &reference, weight)?;
        }
        pose::apply(e, vm, go, &[], &result)?;
    }
    for (s, event) in callbacks {
        events::send(e, vm, go, &s, &event)?;
    }
    let mut a = e.animators()?;
    let r = &mut a.legacy;
    let queued = r.components[&id].queue.front().copied();
    if let Some((key, mode, fade)) = queued {
        let layer = r.states[&key].layer;
        if !r.components[&id].order.iter().any(|k| {
            r.states
                .get(k)
                .is_some_and(|s| s.enabled && (mode == 4 || s.layer == layer))
        }) {
            r.components.get_mut(&id).unwrap().queue.pop_front();
            r.play(key, mode, fade);
        }
    }
    let c = &r.components[&id];
    let expired: Vec<_> = c
        .order
        .iter()
        .copied()
        .filter(|k| {
            r.states[k].temporary && !r.states[k].enabled && !c.queue.iter().any(|(q, _, _)| q == k)
        })
        .collect();
    for k in expired {
        r.remove(vm, k)?;
    }
    Ok(())
}
pub(super) fn frame(e: &Engine, vm: &mut Runtime, fixed: bool) -> R<()> {
    let w = e.world()?;
    let mut stale = vec![];
    {
        let mut a = e.animators()?;
        a.legacy.clips.retain(|id, _| w.objects.contains_key(id));
        stale.extend(
            a.legacy
                .components
                .keys()
                .copied()
                .filter(|k| !w.objects.contains_key(k)),
        );
    }
    let mut entries = Vec::new();
    for &id in w.component_ids(111) {
        let Some(o) = w.objects.get(&id) else {
            continue;
        };
        let Kind::Component(c) = &o.kind else {
            continue;
        };
        if w.go(c.go)?.scene == loader::ASSET_SCENE
            || c.fields.bool("m_AnimatePhysics").unwrap_or(false) != fixed
        {
            continue;
        }
        entries.push((
            id,
            c.enabled && w.active_in_hierarchy(c.go),
            c.fields.bool("m_PlayAutomatically").unwrap_or(true),
            culling::mode(&c.fields),
            c.go,
        ));
    }
    drop(w);
    if !stale.is_empty() {
        let mut a = e.animators()?;
        let r = &mut a.legacy;
        for id in stale {
            if let Some(c) = r.components.remove(&id) {
                for k in c.order {
                    r.remove(vm, k)?;
                }
            }
        }
    }
    let clock = e.clock()?;
    let mut views = None;
    for (id, active, auto, cull, go) in entries {
        if !active {
            let mut a = e.animators()?;
            let r = &mut a.legacy;
            if let Some(c) = r.components.get_mut(&id) {
                if c.active {
                    c.active = false;
                    c.queue.clear();
                    for k in &c.order {
                        if let Some(s) = r.states.get_mut(k) {
                            s.stop()
                        }
                    }
                }
            }
            continue;
        }
        ensure_component(e, vm, id)?;
        let first = {
            let mut a = e.animators()?;
            let c = a.legacy.components.get_mut(&id).unwrap();
            !std::mem::replace(&mut c.active, true)
        };
        if first && auto {
            if let Some(clip) = props::object_id(e, vm, id, "m_Animation")? {
                let mut a = e.animators()?;
                let r = &mut a.legacy;
                if let Some(k) = r.components[&id]
                    .order
                    .iter()
                    .find(|k| r.states[k].clip == clip)
                    .copied()
                {
                    r.play(k, 0, 0.);
                }
            }
        }
        let dt = if fixed {
            clock.fixed_delta
        } else {
            clock.delta
        };
        if cull != 0 {
            let has_work = {
                let a = e.animators()?;
                let r = &a.legacy;
                let c = &r.components[&id];
                !c.queue.is_empty()
                    || c.order
                        .iter()
                        .any(|k| r.states[k].enabled || r.states[k].temporary)
            };
            if !has_work {
                continue;
            }
            if views.is_none() {
                views = Some(culling::views(e)?);
            }
            if !culling::visible(e, vm, go, views.as_deref().unwrap_or_default())? {
                // AI 0x7e4060 unlinks the component from the update list.
                // 0x7f2750 subtracts the last evaluated timestamp when seen
                // again. No pose or events are submitted while invisible.
                let mut a = e.animators()?;
                let r = &mut a.legacy;
                for key in &r.components[&id].order {
                    let state = r.states.get_mut(key).unwrap();
                    if state.enabled {
                        state.culled_elapsed += dt;
                    }
                }
                continue;
            }
        }
        sample(e, vm, id, dt)?;
    }
    Ok(())
}
pub(super) use bindings::install;

type Pose = Vec<(Binding, usize, f32)>;
// Additive legacy clips use their first frame as their reference pose.
// https://docs.unity3d.com/2018.4/Documentation/Manual/AnimationScripting.html
fn add_delta(base: &mut Pose, sample: &Pose, reference: &Pose, weight: f32) -> R<()> {
    let reference = reference
        .iter()
        .map(|(b, k, v)| ((b, *k), *v))
        .collect::<HashMap<_, _>>();
    let indices = base
        .iter()
        .enumerate()
        .map(|(i, (b, k, _))| ((b.clone(), *k), i))
        .collect::<HashMap<_, _>>();
    let mut rotations = HashMap::<Binding, ([f32; 4], [f32; 4], [f32; 4])>::new();
    for (b, k, v) in sample {
        let Some(&i) = indices.get(&(b.clone(), *k)) else {
            continue;
        };
        let Some(&r) = reference.get(&(b, *k)) else {
            continue;
        };
        if b.pptr {
            continue;
        }
        if b.class_id == 4 && b.attribute == 2 {
            let (a, c, refq) = rotations.entry(b.clone()).or_default();
            a[*k] = base[i].2;
            c[*k] = *v;
            refq[*k] = r;
        } else {
            base[i].2 += weight * (*v - r);
        }
    }
    for (b, (a, c, r)) in rotations {
        let (a, c, r) = (
            glam::Quat::from_array(a),
            glam::Quat::from_array(c),
            glam::Quat::from_array(r),
        );
        if !a.is_normalized() || !c.is_normalized() || !r.is_normalized() {
            return Err(host("invalid additive rotation pose"));
        }
        let q = (a * glam::Quat::IDENTITY.slerp(r.inverse() * c, weight)).normalize();
        for (i, v) in q.to_array().into_iter().enumerate() {
            base[indices[&(b.clone(), i)]].2 = v;
        }
    }
    Ok(())
}
