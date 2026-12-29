// SPDX-License-Identifier: MPL-2.0
//! Animation C# jobs and script-built animation graphs (2018.2
//! `UnityEngine.Experimental.Animations`, 2019 `UnityEngine.Animations`).
//!
//! Each Animator keeps a binding table: stream/scene transforms and
//! properties bound through `AnimatorJobExtensions`, under a version that
//! unbinding bumps. An `AnimationStream` value names a native stream: the
//! animated local TRS of transforms and float property values (with read
//! masks: present entries were written), root velocities, delta time,
//! weighted input streams and, for humanoid animators, a human pose record.
//! Entries absent from a stream read as the scene's current values.
//!
//! Graph evaluation (each frame for playing graphs, and `Evaluate`) walks
//! every AnimationPlayableOutput from its source: clip playables sample
//! their generic curves, mixers blend inputs by weight with the remainder
//! on the default pose, layer mixers override or add layers, and script
//! playables mix their inputs (when processing inputs) and then run the
//! job's `ProcessAnimation` through its reflection producer. The result is
//! written to the Animator hierarchy at the output weight.
//!
//! Not modelled: humanoid muscle curves and retargeting (the human stream
//! keeps its values for scripts; IK solving is reported), avatar masks,
//! root motion extraction, AnimatorControllerPlayable inputs (evaluated as
//! the default pose, reported once). Object-reference job channels require
//! the EntityId ABI (Linux Mono 6000.2–7).
use super::{on, pose};
use crate::animator::{Binding, crc32};
use crate::native::{
    Engine, R, Shared, host,
    bind::{extras::{get_field, put_fields}, props},
    math::{f32_arg, put},
    world::Kind,
};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Mat4, Quat, Vec3};
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

mod entities;

const NAMESPACES: [&str; 2] = ["UnityEngine.Animations", "UnityEngine.Experimental.Animations"];
const STREAM_BASE: isize = 0x5354_0000_0000;
const ANIMATOR_BASE: isize = 0x414e_0000_0000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Trs {
    pub position: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
    /// Written channels: 1 position, 2 rotation, 4 scale.
    pub mask: u8,
}

/// A float property: GameObject, class id (114 for scripts, -1 for custom
/// stream properties) and attribute hash.
type PropKey = (i32, i32, u32);
impl Stream {
    fn is_reference(&self, k: &PropKey) -> bool {
        self.clip_bindings.get(k).is_some_and(|(b, _)| b.pptr)
    }
}

#[derive(Clone, Debug)]
struct PropBind {
    reference: bool,
    go: i32,
    class: i32,
    property: String,
    /// The script type of a MonoBehaviour property.
    script: Option<String>,
}

impl PropBind {
    fn key(&self) -> PropKey {
        (self.go, self.class, crc32(&self.property))
    }
}

#[derive(Default)]
struct Bindings {
    version: u32,
    transforms: Vec<i32>,
    props: Vec<PropBind>,
    scene_transforms: Vec<i32>,
    scene_props: Vec<PropBind>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Human {
    pub body_local: (Vec3, Quat),
    pub body: (Vec3, Quat),
    pub goals: [(Vec3, Quat, f32, f32); 4],
    pub hints: [(Vec3, f32); 4],
    pub look_at: (Vec3, [f32; 4]),
    pub muscles: BTreeMap<(i32, i32), f32>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Stream {
    pub animator: i32,
    pub root: i32,
    pub trs: HashMap<i32, Trs>,
    pub props: HashMap<PropKey, f32>,
    // Job-written EntityIds are not floating-point clip table indices.
    entities: HashMap<PropKey, u64>,
    entity_inputs: std::collections::HashSet<PropKey>,
    /// Clip bindings of sampled non-transform properties, for writing.
    clip_bindings: HashMap<PropKey, (Binding, Vec<String>)>,
    pub velocity: Vec3,
    pub angular_velocity: Vec3,
    pub delta: f32,
    pub inputs: Vec<(isize, f32)>,
    pub human: Option<Human>,
}

#[derive(Default)]
struct State {
    animators: HashMap<i32, Bindings>,
    streams: HashMap<isize, Stream>,
    next: isize,
    reported: std::collections::HashSet<&'static str>,
}

type Key = usize;
static STATES: Mutex<Option<HashMap<Key, State>>> = Mutex::new(None);

fn with<T>(e: &Engine, f: impl FnOnce(&mut State) -> T) -> R<T> {
    let mut g = STATES.lock().map_err(|_| host("animation stream lock"))?;
    Ok(f(g.get_or_insert_with(HashMap::new).entry(std::ptr::from_ref(e) as usize).or_default()))
}

fn report(e: &Engine, what: &'static str) -> R<()> {
    if with(e, |s| s.reported.insert(what))? {
        e.warn(format!("animation jobs: {what}"));
    }
    Ok(())
}

fn bindings<T>(e: &Engine, animator: i32, f: impl FnOnce(&mut Bindings) -> T) -> R<T> {
    with(e, |s| {
        let b = s.animators.entry(animator).or_insert_with(|| Bindings { version: 2, ..Default::default() });
        f(b)
    })
}

// ------------------------------------------------------------ streams

fn new_stream(e: &Engine, animator: i32, delta: f32) -> R<isize> {
    let root = e.world()?.owner(animator)?;
    let human = super::runtime_state::animator_is_human(e, animator)?.then(Human::default);
    with(e, |s| {
        s.next += 1;
        let id = STREAM_BASE + s.next * 16;
        s.streams.insert(id, Stream { animator, root, delta, human, ..Default::default() });
        id
    })
}

fn free_stream(e: &Engine, id: isize) -> R<()> {
    with(e, |s| s.streams.remove(&id))?;
    Ok(())
}

fn stream<T>(e: &Engine, id: isize, f: impl FnOnce(&mut Stream) -> T) -> R<T> {
    with(e, |s| s.streams.get_mut(&id).map(f))?.ok_or_else(|| host("invalid AnimationStream"))
}

fn stream_type(e: &Engine, vm: &Runtime, name: &str) -> R<String> {
    for ns in NAMESPACES {
        let full = format!("{ns}.{name}");
        if e.managed_type(vm, &full).is_ok() {
            return Ok(full);
        }
    }
    Err(host(format!("{name} is not loaded")))
}

/// The managed AnimationStream value naming stream `id`.
fn stream_value(e: &Engine, vm: &mut Runtime, id: isize) -> R<Value> {
    let animator = stream(e, id, |s| s.animator)?;
    let version = bindings(e, animator, |b| b.version)?;
    let ty = stream_type(e, vm, "AnimationStream")?;
    let token = Value::NativeInt(ANIMATOR_BASE + animator as isize);
    let p = Value::NativeInt(id);
    super::super::text::make_struct(e, vm, &ty, &[
        ("m_AnimatorBindingsVersion", Value::I32(version as i32)),
        ("constant", token.clone()),
        ("input", p.clone()),
        ("output", p.clone()),
        ("workspace", p.clone()),
        ("inputStreamAccessor", p),
        ("animationHandleBinder", token),
    ])
}

fn stream_of(vm: &Runtime, v: &Value) -> R<isize> {
    let id = get_field(vm, v, "output")?.as_native_int()?;
    if id == 0 {
        return Err(host("The AnimationStream is invalid."));
    }
    Ok(id)
}

fn human_of(vm: &Runtime, v: &Value) -> R<isize> {
    let id = get_field(vm, v, "stream")?.as_native_int()?;
    if id == 0 {
        return Err(host("The AnimationHumanStream is invalid."));
    }
    Ok(id)
}

// -------------------------------------------------------- scene values

fn scene_local(e: &Engine, t: i32) -> R<Trs> {
    let w = e.world()?;
    let tr = w.tr(t)?;
    Ok(Trs { position: w.local_position(t)?, rotation: tr.rotation, scale: tr.scale, mask: 0 })
}

fn local_of(e: &Engine, s: &Stream, t: i32) -> R<Trs> {
    match s.trs.get(&t) {
        Some(v) => Ok(*v),
        None => scene_local(e, t),
    }
}

/// World matrix of `t` with the stream's local values below the root.
fn stream_world(e: &Engine, s: &Stream, t: i32) -> R<Mat4> {
    let (chain, above) = {
        let w = e.world()?;
        let root = w.transform_of(s.root)?;
        let mut chain = vec![t];
        let mut cur = t;
        let mut above = None;
        while cur != root {
            match w.tr(cur)?.parent {
                Some(p) => {
                    chain.push(p);
                    cur = p;
                }
                None => break,
            }
        }
        if cur == root {
            above = w.tr(root)?.parent;
        }
        (chain, above)
    };
    let mut m = match above {
        Some(p) => e.world()?.world_matrix(p)?,
        None => Mat4::IDENTITY,
    };
    for &id in chain.iter().rev() {
        let l = local_of(e, s, id)?;
        m *= Mat4::from_scale_rotation_translation(l.scale, l.rotation, l.position);
    }
    Ok(m)
}

fn parent_world(e: &Engine, s: &Stream, t: i32) -> R<Mat4> {
    let parent = e.world()?.tr(t)?.parent;
    match parent {
        Some(p) => stream_world(e, s, p),
        None => Ok(Mat4::IDENTITY),
    }
}

/// A scene property value.
fn scene_prop(e: &Engine, vm: &mut Runtime, b: &PropBind) -> R<f32> {
    if b.class == 4 {
        let transform = e.world()?.transform_of(b.go)?;
        let l = scene_local(e, transform)?;
        return Ok(transform_channel(&l, &b.property).unwrap_or(0.0));
    }
    let comp = component(e, vm, b)?;
    let Some((id, script)) = comp else { return Ok(0.0) };
    if let Some(obj) = script {
        let v = vm.get_field(obj, &b.property)?;
        return Ok(match v {
            Value::F32(f) => f,
            Value::F64(f) => f as f32,
            Value::I32(i) => i as f32,
            Value::I64(i) => i as f32,
            _ => 0.0,
        });
    }
    Ok(props::get_num(e, id, &b.property, 0.0)? as f32)
}

fn transform_channel(l: &Trs, property: &str) -> Option<f32> {
    let (group, c) = property.rsplit_once('.')?;
    let i = ["x", "y", "z", "w"].iter().position(|k| *k == c)?;
    Some(match group {
        "m_LocalPosition" => l.position[i.min(2)],
        "m_LocalRotation" => l.rotation.to_array()[i],
        "m_LocalScale" => l.scale[i.min(2)],
        _ => return None,
    })
}

/// The component (and script object) a property binds to.
fn component(e: &Engine, vm: &mut Runtime, b: &PropBind) -> R<Option<(i32, Option<crysirror_dotnet::clr::ObjectRef>)>> {
    let comps = e.world()?.go(b.go)?.components.clone();
    for c in comps {
        let (class, kind_script, ty, wrapper) = {
            let w = e.world()?;
            let o = w.obj(c)?;
            (o.class, matches!(o.kind, Kind::Script(_)), o.ty.clone(), o.wrapper.object())
        };
        if kind_script {
            if let Some(name) = &b.script
                && e.derives(vm, &ty, name)?
            {
                return Ok(Some((c, Some(wrapper))));
            }
        } else if class == b.class {
            return Ok(Some((c, None)));
        }
    }
    Ok(None)
}

fn write_prop(e: &Engine, vm: &mut Runtime, b: &PropBind, v: f32) -> R<()> {
    if b.class == 4 {
        return Ok(());
    }
    let Some((id, script)) = component(e, vm, b)? else { return Ok(()) };
    match script {
        Some(obj) => {
            let old = vm.get_field(obj, &b.property)?;
            let new = match old {
                Value::F64(_) => Value::F64(f64::from(v)),
                Value::I32(_) => Value::I32(v.round() as i32),
                Value::I64(_) => Value::I64(v.round() as i64),
                _ => Value::F32(v),
            };
            vm.set_field(obj, &b.property, new)?;
        }
        None => props::update_fields(e, id, |f| props::set_field(f, &b.property, crate::managed::Value::Float(f64::from(v))))?,
    }
    Ok(())
}

fn class_of(vm: &Runtime, e: &Engine, ty: &Value) -> R<(i32, Option<String>)> {
    let t = vm.type_of_object(ty)?.ok_or_else(|| host("BindStreamProperty requires a type"))?;
    let name = vm.type_name(&t)?;
    for id in 0..2000 {
        if crate::native::classes::is_component(id) && crate::native::classes::managed(id).as_deref() == Some(name.as_str()) {
            return Ok((id, None));
        }
    }
    let _ = e;
    Ok((114, Some(name)))
}

// --------------------------------------------------------- evaluation

/// Sample `clip` at `time` into a stream of `animator`.
fn sample_clip(e: &Engine, id: isize, clip: i32, time: f32) -> R<()> {
    let src = {
        let w = e.world()?;
        match &w.obj(clip)?.kind {
            Kind::Asset(a) => a.source,
            _ => None,
        }
    };
    let mut types = Vec::new();
    let decoded = match src {
        Some(src) => super::read_clip(&mut *e.files()?, src, &mut HashMap::new(), &mut types)?,
        None => {
            let mut decoded = props::with_fields(e, clip, |f, _| crate::animator::Clip::decode(f))?.map_err(crate::native::anyhow_err)?;
            super::slots::intern(&mut *e.files()?, None, &mut decoded);
            decoded
        }
    };
    let root = stream(e, id, |s| s.root)?;
    let paths = pose::targets(&*e.world()?, root)?;
    let values = decoded.bound_pose(time);
    let mut trs: HashMap<i32, Trs> = HashMap::new();
    let mut floats = Vec::new();
    for (b, channel, v) in values {
        let Some(&go) = paths.get(&b.path) else { continue };
        if b.class_id == 4 && matches!(b.attribute, 1..=3) {
            let t = e.world()?.transform_of(go)?;
            let entry = match trs.get(&t) {
                Some(x) => *x,
                None => stream(e, id, |s| s.trs.get(&t).copied())?.map_or_else(|| scene_local(e, t), Ok)?,
            };
            let mut x = entry;
            match b.attribute {
                1 => {
                    x.position[channel] = v;
                    x.mask |= 1;
                }
                2 => {
                    let mut q = x.rotation.to_array();
                    q[channel] = v;
                    x.rotation = Quat::from_array(q);
                    x.mask |= 2;
                }
                _ => {
                    x.scale[channel] = v;
                    x.mask |= 4;
                }
            }
            trs.insert(t, x);
        } else if b.class_id == 95 {
            continue;
        } else {
            floats.push(((go, b.class_id, b.attribute), b, v));
        }
    }
    let skipped_human = decoded.bindings.iter().any(|b| b.class_id == 95);
    stream(e, id, |s| {
        for (t, mut x) in trs {
            x.rotation = x.rotation.normalize();
            s.trs.insert(t, x);
        }
        for (k, b, v) in floats {
            s.props.insert(k, v);
            s.clip_bindings.insert(k, (b, types.clone()));
        }
    })?;
    if skipped_human {
        report(e, "humanoid (muscle) clip curves are not retargeted in script-built graphs")?;
    }
    Ok(())
}

fn blend_into(e: &Engine, out: &mut Stream, inputs: &[(Stream, f32)], normalize: bool) -> R<()> {
    let total: f32 = inputs.iter().map(|(_, w)| w.max(0.0)).sum();
    let scale = if normalize && total > 0.0 { 1.0 / total } else { 1.0 };
    let rest = (1.0 - total * scale).max(0.0);
    let mut keys: Vec<i32> = inputs.iter().flat_map(|(s, _)| s.trs.keys().copied()).collect();
    keys.sort_unstable();
    keys.dedup();
    for t in keys {
        let base = local_of(e, out, t)?;
        let (mut p, mut sc) = (base.position * rest, base.scale * rest);
        let mut q = base.rotation * rest;
        let mut mask = 0u8;
        for (s, w) in inputs {
            let w = w.max(0.0) * scale;
            let v = s.trs.get(&t).copied().map_or_else(|| local_of(e, out, t), Ok)?;
            mask |= s.trs.get(&t).map_or(0, |x| x.mask);
            p += v.position * w;
            sc += v.scale * w;
            let r = if q.dot(v.rotation) < 0.0 { -v.rotation } else { v.rotation };
            q = q + r * w;
        }
        out.trs.insert(t, Trs { position: p, rotation: q.normalize(), scale: sc, mask });
    }
    entities::mix(out, inputs);
    let mut pkeys: Vec<PropKey> = inputs.iter().flat_map(|(s, _)| s.props.keys().copied()).collect();
    pkeys.sort_unstable();
    pkeys.dedup();
    for k in pkeys {
        if out.entities.contains_key(&k) { continue; }
        if inputs.iter().any(|(s, _)| s.is_reference(&k)) {
            // References do not blend: the heaviest input shows.
            let best = inputs.iter().filter(|(s, w)| *w > 0.0 && s.props.contains_key(&k)).max_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((s, _)) = best {
                out.props.insert(k, s.props[&k]);
                if let Some(b) = s.clip_bindings.get(&k) {
                    out.clip_bindings.insert(k, b.clone());
                }
            }
            continue;
        }
        let base = out.props.get(&k).copied().unwrap_or_else(|| inputs.iter().find_map(|(s, _)| s.props.get(&k).copied()).unwrap_or(0.0));
        let mut v = base * rest;
        for (s, w) in inputs {
            v += s.props.get(&k).copied().unwrap_or(base) * w.max(0.0) * scale;
        }
        out.props.insert(k, v);
        if let Some(b) = inputs.iter().find_map(|(s, _)| s.clip_bindings.get(&k).cloned()) {
            out.clip_bindings.insert(k, b);
        }
    }
    Ok(())
}

fn layer_into(e: &Engine, out: &mut Stream, layers: &[(Stream, f32, bool)]) -> R<()> {
    for (i, (layer, w, additive)) in layers.iter().enumerate() {
        let w = if i == 0 { w.clamp(0.0, 1.0) } else { w.clamp(0.0, 1.0) };
        for (&t, v) in &layer.trs {
            let cur = local_of(e, out, t)?;
            let x = if *additive && i > 0 {
                let rest = scene_local(e, t)?;
                Trs {
                    position: cur.position + (v.position - rest.position) * w,
                    rotation: (Quat::IDENTITY.slerp(v.rotation * rest.rotation.inverse(), w) * cur.rotation).normalize(),
                    scale: cur.scale + (v.scale - rest.scale) * w,
                    mask: cur.mask | v.mask,
                }
            } else {
                Trs { position: cur.position.lerp(v.position, w), rotation: cur.rotation.slerp(v.rotation, w), scale: cur.scale.lerp(v.scale, w), mask: cur.mask | v.mask }
            };
            out.trs.insert(t, x);
        }
        if w >= 0.5 && !(*additive && i > 0) {
            for (&k, &v) in &layer.entities {
                out.entities.insert(k, v);
                out.props.remove(&k);
            }
        }
        for (&k, &v) in &layer.props {
            if out.entities.contains_key(&k) {
                if w < 0.5 || (*additive && i > 0) { continue; }
                out.entities.remove(&k);
            }
            let cur = out.props.get(&k).copied().unwrap_or(v);
            if layer.is_reference(&k) {
                out.props.insert(k, if w >= 0.5 && !(*additive && i > 0) { v } else { cur });
            } else {
                out.props.insert(k, if *additive && i > 0 { cur + v * w } else { cur + (v - cur) * w });
            }
            if let Some(b) = layer.clip_bindings.get(&k) {
                out.clip_bindings.insert(k, b.clone());
            }
        }
    }
    Ok(())
}

fn snapshot(e: &Engine, id: isize) -> R<Stream> {
    stream(e, id, |s| s.clone())
}

/// Evaluate playable `h` for `animator` into a new stream.
fn eval(e: &Engine, vm: &mut Runtime, h: isize, animator: i32, delta: f32, depth: usize) -> R<isize> {
    let out = new_stream(e, animator, delta)?;
    if depth > 64 || h == 0 {
        return Ok(out);
    }
    let Some(node) = crate::native::bind::playables::node(h)? else { return Ok(out) };
    let kind = node.kind.unwrap_or("");
    let short = kind.rsplit('.').next().unwrap_or(kind);
    let mut children = Vec::new();
    for &(input, w) in &node.inputs {
        let s = eval(e, vm, input, animator, delta, depth + 1)?;
        children.push((s, w));
    }
    let snapshots = children.iter().map(|(s, w)| Ok((snapshot(e, *s)?, *w))).collect::<R<Vec<_>>>()?;
    match short {
        "AnimationClipPlayable" => {
            // Drop the world guard before sample_clip looks up the clip asset.
            let clip_id = match &node.clip {
                Some(clip) => e.world()?.try_id(&Value::Object(clip.object())),
                None => None,
            };
            if let Some(id) = clip_id {
                sample_clip(e, out, id, node.time as f32)?;
            }
        }
        "AnimationMixerPlayable" | "AnimationScriptPlayable" if short != "AnimationScriptPlayable" || node.process_inputs => {
            let mut s = snapshot(e, out)?;
            blend_into(e, &mut s, &snapshots, node.normalize)?;
            stream(e, out, |o| *o = Stream { inputs: Vec::new(), ..s })?;
        }
        "AnimationLayerMixerPlayable" => {
            let mut s = snapshot(e, out)?;
            let layers: Vec<_> = snapshots.into_iter().enumerate().map(|(i, (st, w))| (st, w, node.additive.get(i).copied().unwrap_or(false))).collect();
            layer_into(e, &mut s, &layers)?;
            stream(e, out, |o| *o = s)?;
        }
        "AnimatorControllerPlayable" => report(e, "AnimatorControllerPlayable inputs of script-built graphs evaluate as the default pose")?,
        _ => {
            // Pass-through kinds use their first input.
            if !short.contains("Script")
                && let Some((first, _)) = snapshots.into_iter().next()
            {
                stream(e, out, |o| {
                    o.trs = first.trs;
                    o.props = first.props;
                    o.entities = first.entities;
                    o.clip_bindings = first.clip_bindings;
                })?;
            }
        }
    }
    if short == "AnimationScriptPlayable" && node.job != 0 && node.job_data != 0 {
        stream(e, out, |o| {
            o.inputs = children.clone();
            entities::capture_inputs(o);
        })?;
        run_job(e, vm, out, node.job, node.job_data)?;
    }
    for (s, _) in children {
        free_stream(e, s)?;
    }
    Ok(out)
}

/// `IAnimationJob.ProcessAnimation(stream)` on the job data at `data`.
fn run_job(e: &Engine, vm: &mut Runtime, id: isize, job: isize, data: isize) -> R<()> {
    let value = stream_value(e, vm, id)?;
    let ty = e.managed_type(vm, &stream_type(e, vm, "AnimationStream")?)?;
    let size = vm.unmanaged_size(&ty)?.unwrap_or(64).max(8);
    let buf = vm.allocate_domain_storage(size, 16)?;
    let result = (|| {
        vm.write_byref(&crysirror_dotnet::clr::value::ManagedByRef::Native { address: buf, element: ty.clone().into(), read_only: false }, value)?;
        let what = "IAnimationJob.ProcessAnimation";
        crate::native::lifecycle::guarded(e, vm, what, |vm| crate::native::bind::jobs::run_producer(e, vm, job, data as usize, buf as isize, 1).map(|_| None))?;
        Ok(())
    })();
    vm.release_domain_storage(buf)?;
    result
}

/// Write stream `id` to its Animator hierarchy at `weight`.
fn apply(e: &Engine, vm: &mut Runtime, id: isize, weight: f32) -> R<()> {
    let s = snapshot(e, id)?;
    let w = weight.clamp(0.0, 1.0);
    if w <= 0.0 {
        return Ok(());
    }
    {
        let mut world = e.world()?;
        for (&t, v) in &s.trs {
            if v.mask == 0 || world.tr(t).is_err() {
                continue;
            }
            let cur_pos = world.local_position(t)?;
            let tr = world.tr_mut(t)?;
            if v.mask & 2 != 0 {
                tr.rotation = tr.rotation.slerp(v.rotation, w).normalize();
            }
            if v.mask & 4 != 0 {
                tr.scale = tr.scale.lerp(v.scale, w);
            }
            if v.mask & 1 != 0 {
                world.set_local_position(t, cur_pos.lerp(v.position, w))?;
            }
            world.mark_animated(t, v.mask);
        }
    }
    let bound = bindings(e, s.animator, |b| b.props.clone())?;
    for b in bound.iter().filter(|b| b.reference) {
        if let Some(&raw) = s.entities.get(&b.key()) {
            entities::apply_value(e, vm, b, raw)?;
        }
    }
    for (k, v) in &s.props {
        if let Some(b) = bound.iter().find(|b| !b.reference && b.key() == *k) {
            write_prop(e, vm, b, *v)?;
        } else if let Some((binding, types)) = s.clip_bindings.get(k) {
            pose::apply(e, vm, s.root, types, &[(binding.clone(), 0, *v)])?;
        }
    }
    Ok(())
}

/// Evaluate the animation outputs of `graph` (all playing graphs when
/// `None`) and write them to their Animators.
pub(crate) fn evaluate(e: &Engine, vm: &mut Runtime, graph: Option<isize>, delta: f32) -> R<()> {
    let graphs = match graph {
        Some(g) => vec![g],
        None => crate::native::bind::playables::playing_graphs()?,
    };
    for g in graphs {
        for out in crate::native::bind::playables::animation_outputs(Some(g))? {
            let Some(target) = out.target.as_ref() else { continue };
            let Some(animator) = e.world()?.try_id(&Value::Object(target.object())) else { continue };
            if out.source == 0 {
                continue;
            }
            // Port selection: the output reads its source playable.
            let _ = out.port;
            let s = eval(e, vm, out.source, animator, delta, 0)?;
            let r = apply(e, vm, s, out.weight);
            free_stream(e, s)?;
            r?;
        }
    }
    Ok(())
}

/// Per-frame evaluation of playing graphs.
pub(crate) fn frame(e: &Engine, vm: &mut Runtime) -> R<()> {
    let delta = e.clock()?.delta;
    evaluate(e, vm, None, delta)
}

// ------------------------------------------------------------ handles

fn handle_index(vm: &Runtime, v: &Value) -> R<usize> {
    let i = get_field(vm, v, "handleIndex")?.as_i32()?;
    usize::try_from(i).map_err(|_| host("The handle is invalid."))
}

fn bound_transform(e: &Engine, vm: &Runtime, stream_id: isize, h: &Value, scene: bool) -> R<i32> {
    let i = if scene { usize::try_from(get_field(vm, h, "transformSceneHandleDefinitionIndex")?.as_i32()?).map_err(|_| host("The handle is invalid."))? } else { handle_index(vm, h)? };
    let animator = stream(e, stream_id, |s| s.animator)?;
    bindings(e, animator, |b| if scene { b.scene_transforms.get(i).copied() } else { b.transforms.get(i).copied() })?.ok_or_else(|| host("The handle is invalid."))
}

fn bound_prop(e: &Engine, vm: &Runtime, stream_id: isize, h: &Value, scene: bool) -> R<PropBind> {
    let i = handle_index(vm, h)?;
    let animator = stream(e, stream_id, |s| s.animator)?;
    bindings(e, animator, |b| if scene { b.scene_props.get(i).cloned() } else { b.props.get(i).cloned() })?.ok_or_else(|| host("The handle is invalid."))
}

fn vec3_out(e: &Engine, vm: &mut Runtime, out: &Value, v: Vec3) -> R<()> {
    let value = e.layouts.new_vec3(vm, v)?;
    put(vm, out, value)
}

fn quat_out(e: &Engine, vm: &mut Runtime, out: &Value, q: Quat) -> R<()> {
    let value = e.layouts.make(vm, "UnityEngine.Quaternion", &q.to_array())?;
    put(vm, out, value)
}

fn quat_in(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Quat> {
    let q = e.layouts.read(vm, "UnityEngine.Quaternion", v)?;
    Ok(Quat::from_xyzw(q[0], q[1], q[2], q[3]))
}

fn handle_stream(vm: &mut Runtime, a: &[Value]) -> R<isize> {
    let v = crate::native::math::deref(vm, &a[1])?;
    stream_of(vm, &v)
}

fn new_handle(e: &Engine, vm: &mut Runtime, ns: &str, name: &str, fields: &[(&str, Value)]) -> R<Value> {
    super::super::text::make_struct(e, vm, &format!("{ns}.{name}"), fields)
}

fn transform_handles(vm: &mut Runtime, e: &Shared, ns: &'static str) {
    let ty: &'static str = Box::leak(format!("{ns}.TransformStreamHandle").into_boxed_str());
    on(vm, e, ty, &["ResolveInternal_Injected"], 2, true, |_, vm, a| {
        let i = get_field(vm, &a[0], "handleIndex")?;
        put_fields(vm, &a[0], &[("skeletonIndex", i)])?;
        Ok(None)
    });
    // Getters: (local?, kind) with kind 0 position, 1 rotation, 2 scale.
    for (name, local, kind) in [
        ("GetPositionInternal_Injected", false, 0u8),
        ("GetRotationInternal_Injected", false, 1),
        ("GetLocalPositionInternal_Injected", true, 0),
        ("GetLocalRotationInternal_Injected", true, 1),
        ("GetLocalScaleInternal_Injected", true, 2),
    ] {
        on(vm, e, ty, &[name], 3, true, move |e, vm, a| {
            let sid = handle_stream(vm, a)?;
            let t = bound_transform(e, vm, sid, &a[0], false)?;
            let s = snapshot(e, sid)?;
            if local {
                let l = local_of(e, &s, t)?;
                match kind {
                    0 => vec3_out(e, vm, &a[2], l.position)?,
                    1 => quat_out(e, vm, &a[2], l.rotation)?,
                    _ => vec3_out(e, vm, &a[2], l.scale)?,
                }
            } else {
                let (_, r, p) = stream_world(e, &s, t)?.to_scale_rotation_translation();
                if kind == 0 { vec3_out(e, vm, &a[2], p)? } else { quat_out(e, vm, &a[2], r)? }
            }
            Ok(None)
        });
    }
    for (name, local, kind) in [
        ("SetPositionInternal_Injected", false, 0u8),
        ("SetRotationInternal_Injected", false, 1),
        ("SetLocalPositionInternal_Injected", true, 0),
        ("SetLocalRotationInternal_Injected", true, 1),
        ("SetLocalScaleInternal_Injected", true, 2),
    ] {
        on(vm, e, ty, &[name], 3, true, move |e, vm, a| {
            let sid = handle_stream(vm, a)?;
            let t = bound_transform(e, vm, sid, &a[0], false)?;
            let s = snapshot(e, sid)?;
            let mut l = local_of(e, &s, t)?;
            match (local, kind) {
                (true, 0) => {
                    l.position = e.layouts.vec3(vm, &a[2])?;
                    l.mask |= 1;
                }
                (true, 1) => {
                    l.rotation = quat_in(e, vm, &a[2])?;
                    l.mask |= 2;
                }
                (true, _) => {
                    l.scale = e.layouts.vec3(vm, &a[2])?;
                    l.mask |= 4;
                }
                (false, 0) => {
                    l.position = parent_world(e, &s, t)?.inverse().transform_point3(e.layouts.vec3(vm, &a[2])?);
                    l.mask |= 1;
                }
                (false, _) => {
                    let (_, pr, _) = parent_world(e, &s, t)?.to_scale_rotation_translation();
                    l.rotation = (pr.inverse() * quat_in(e, vm, &a[2])?).normalize();
                    l.mask |= 2;
                }
            }
            stream(e, sid, |s| s.trs.insert(t, l))?;
            Ok(None)
        });
    }
    for (name, bit) in [("GetPositionReadMaskInternal_Injected", 1u8), ("GetRotationReadMaskInternal_Injected", 2), ("GetScaleReadMaskInternal_Injected", 4)] {
        on(vm, e, ty, &[name], 2, true, move |e, vm, a| {
            let sid = handle_stream(vm, a)?;
            let t = bound_transform(e, vm, sid, &a[0], false)?;
            Ok(crate::native::math::boolean(stream(e, sid, |s| s.trs.get(&t).is_some_and(|x| x.mask & bit != 0))?))
        });
    }
    on(vm, e, ty, &["GetLocalTRSInternal_Injected"], 5, true, |e, vm, a| {
        let sid = handle_stream(vm, a)?;
        let t = bound_transform(e, vm, sid, &a[0], false)?;
        let l = local_of(e, &snapshot(e, sid)?, t)?;
        vec3_out(e, vm, &a[2], l.position)?;
        quat_out(e, vm, &a[3], l.rotation)?;
        vec3_out(e, vm, &a[4], l.scale)?;
        Ok(None)
    });
    on(vm, e, ty, &["SetLocalTRSInternal_Injected"], 6, true, |e, vm, a| {
        let sid = handle_stream(vm, a)?;
        let t = bound_transform(e, vm, sid, &a[0], false)?;
        let (p, r, s) = (e.layouts.vec3(vm, &a[2])?, quat_in(e, vm, &a[3])?, e.layouts.vec3(vm, &a[4])?);
        stream(e, sid, |st| st.trs.insert(t, Trs { position: p, rotation: r, scale: s, mask: 7 }))?;
        Ok(None)
    });
    on(vm, e, ty, &["GetGlobalTRInternal_Injected"], 4, true, |e, vm, a| {
        let sid = handle_stream(vm, a)?;
        let t = bound_transform(e, vm, sid, &a[0], false)?;
        let (_, r, p) = stream_world(e, &snapshot(e, sid)?, t)?.to_scale_rotation_translation();
        vec3_out(e, vm, &a[2], p)?;
        quat_out(e, vm, &a[3], r)?;
        Ok(None)
    });
    on(vm, e, ty, &["SetGlobalTRInternal_Injected"], 5, true, |e, vm, a| {
        let sid = handle_stream(vm, a)?;
        let t = bound_transform(e, vm, sid, &a[0], false)?;
        let s = snapshot(e, sid)?;
        let parent = parent_world(e, &s, t)?;
        let (_, pr, _) = parent.to_scale_rotation_translation();
        let mut l = local_of(e, &s, t)?;
        l.position = parent.inverse().transform_point3(e.layouts.vec3(vm, &a[2])?);
        l.rotation = (pr.inverse() * quat_in(e, vm, &a[3])?).normalize();
        l.mask |= 3;
        stream(e, sid, |st| st.trs.insert(t, l))?;
        Ok(None)
    });

    let scene: &'static str = Box::leak(format!("{ns}.TransformSceneHandle").into_boxed_str());
    on(vm, e, scene, &["HasValidTransform_Injected"], 2, true, |e, vm, a| {
        let sid = handle_stream(vm, a)?;
        Ok(crate::native::math::boolean(bound_transform(e, vm, sid, &a[0], true).is_ok_and(|t| e.world().is_ok_and(|w| w.tr(t).is_ok()))))
    });
    for (name, local, kind) in [
        ("GetPositionInternal_Injected", false, 0u8),
        ("GetRotationInternal_Injected", false, 1),
        ("GetLocalPositionInternal_Injected", true, 0),
        ("GetLocalRotationInternal_Injected", true, 1),
        ("GetLocalScaleInternal_Injected", true, 2),
    ] {
        on(vm, e, scene, &[name], 3, true, move |e, vm, a| {
            let sid = handle_stream(vm, a)?;
            let t = bound_transform(e, vm, sid, &a[0], true)?;
            if local {
                let l = scene_local(e, t)?;
                match kind {
                    0 => vec3_out(e, vm, &a[2], l.position)?,
                    1 => quat_out(e, vm, &a[2], l.rotation)?,
                    _ => vec3_out(e, vm, &a[2], l.scale)?,
                }
            } else {
                let (_, r, p) = e.world()?.world_matrix(t)?.to_scale_rotation_translation();
                if kind == 0 { vec3_out(e, vm, &a[2], p)? } else { quat_out(e, vm, &a[2], r)? }
            }
            Ok(None)
        });
    }
    for (name, local) in [("GetLocalToParentMatrixInternal_Injected", true), ("GetLocalToWorldMatrixInternal_Injected", false)] {
        on(vm, e, scene, &[name], 3, true, move |e, vm, a| {
            let sid = handle_stream(vm, a)?;
            let t = bound_transform(e, vm, sid, &a[0], true)?;
            let m = if local {
                let l = scene_local(e, t)?;
                glam::Mat4::from_scale_rotation_translation(l.scale, l.rotation, l.position)
            } else {
                e.world()?.world_matrix(t)?
            };
            e.layouts.put_mat4(vm, &a[2], m)?;
            Ok(None)
        });
        on(vm, e, ty, &[name], 3, true, move |e, vm, a| {
            let sid = handle_stream(vm, a)?;
            let t = bound_transform(e, vm, sid, &a[0], false)?;
            let s = snapshot(e, sid)?;
            let m = if local {
                let l = local_of(e, &s, t)?;
                glam::Mat4::from_scale_rotation_translation(l.scale, l.rotation, l.position)
            } else {
                stream_world(e, &s, t)?
            };
            e.layouts.put_mat4(vm, &a[2], m)?;
            Ok(None)
        });
    }
    on(vm, e, scene, &["GetLocalTRSInternal_Injected"], 5, true, |e, vm, a| {
        let sid = handle_stream(vm, a)?;
        let t = bound_transform(e, vm, sid, &a[0], true)?;
        let l = scene_local(e, t)?;
        vec3_out(e, vm, &a[2], l.position)?;
        quat_out(e, vm, &a[3], l.rotation)?;
        vec3_out(e, vm, &a[4], l.scale)?;
        Ok(None)
    });
    on(vm, e, scene, &["GetGlobalTRInternal_Injected"], 4, true, |e, vm, a| {
        let sid = handle_stream(vm, a)?;
        let t = bound_transform(e, vm, sid, &a[0], true)?;
        let (_, r, p) = e.world()?.world_matrix(t)?.to_scale_rotation_translation();
        vec3_out(e, vm, &a[2], p)?;
        quat_out(e, vm, &a[3], r)?;
        Ok(None)
    });
}

fn property_handles(vm: &mut Runtime, e: &Shared, ns: &'static str) {
    let ty: &'static str = Box::leak(format!("{ns}.PropertyStreamHandle").into_boxed_str());
    on(vm, e, ty, &["ResolveInternal_Injected"], 2, true, |_, vm, a| {
        let i = get_field(vm, &a[0], "handleIndex")?;
        put_fields(vm, &a[0], &[("valueArrayIndex", i)])?;
        Ok(None)
    });
    fn read(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<f32> {
        let sid = handle_stream(vm, a)?;
        let b = bound_prop(e, vm, sid, &a[0], false)?;
        match stream(e, sid, |s| s.props.get(&b.key()).copied())? {
            Some(v) => Ok(v),
            None => scene_prop(e, vm, &b),
        }
    }
    fn write(e: &Engine, vm: &mut Runtime, a: &[Value], v: f32) -> R<()> {
        let sid = handle_stream(vm, a)?;
        let b = bound_prop(e, vm, sid, &a[0], false)?;
        stream(e, sid, |s| s.props.insert(b.key(), v))?;
        Ok(())
    }
    on(vm, e, ty, &["GetFloatInternal_Injected"], 2, true, |e, vm, a| Ok(Some(Value::F32(read(e, vm, a)?))));
    on(vm, e, ty, &["GetIntInternal_Injected"], 2, true, |e, vm, a| Ok(Some(Value::I32(read(e, vm, a)?.round() as i32))));
    on(vm, e, ty, &["GetBoolInternal_Injected"], 2, true, |e, vm, a| Ok(crate::native::math::boolean(read(e, vm, a)? != 0.0)));
    on(vm, e, ty, &["SetFloatInternal_Injected"], 3, true, |e, vm, a| {
        write(e, vm, a, f32_arg(&a[2])?)?;
        Ok(None)
    });
    on(vm, e, ty, &["SetIntInternal_Injected"], 3, true, |e, vm, a| {
        write(e, vm, a, a[2].as_i32()? as f32)?;
        Ok(None)
    });
    on(vm, e, ty, &["SetBoolInternal_Injected"], 3, true, |e, vm, a| {
        write(e, vm, a, f32::from(u8::from(a[2].as_i32()? != 0)))?;
        Ok(None)
    });
    on(vm, e, ty, &["GetReadMaskInternal_Injected"], 2, true, |e, vm, a| {
        let sid = handle_stream(vm, a)?;
        let b = bound_prop(e, vm, sid, &a[0], false)?;
        Ok(crate::native::math::boolean(stream(e, sid, |s| s.props.contains_key(&b.key()))?))
    });

    let scene: &'static str = Box::leak(format!("{ns}.PropertySceneHandle").into_boxed_str());
    on(vm, e, scene, &["ResolveInternal_Injected"], 2, true, |_, _, _| Ok(None));
    on(vm, e, scene, &["HasValidTransform_Injected", "IsBound_Injected"], 2, true, |e, vm, a| {
        let sid = handle_stream(vm, a)?;
        Ok(crate::native::math::boolean(bound_prop(e, vm, sid, &a[0], true).is_ok_and(|b| e.world().is_ok_and(|w| w.go(b.go).is_ok()))))
    });
    fn scene_read(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<f32> {
        let sid = handle_stream(vm, a)?;
        let b = bound_prop(e, vm, sid, &a[0], true)?;
        scene_prop(e, vm, &b)
    }
    on(vm, e, scene, &["GetFloatInternal_Injected"], 2, true, |e, vm, a| Ok(Some(Value::F32(scene_read(e, vm, a)?))));
    on(vm, e, scene, &["GetIntInternal_Injected"], 2, true, |e, vm, a| Ok(Some(Value::I32(scene_read(e, vm, a)?.round() as i32))));
    on(vm, e, scene, &["GetBoolInternal_Injected"], 2, true, |e, vm, a| Ok(crate::native::math::boolean(scene_read(e, vm, a)? != 0.0)));

    // Batched reads/writes over native arrays of PropertyStreamHandle
    // (version, handleIndex, valueArrayIndex, bindType: 16 bytes each).
    let util: &'static str = Box::leak(format!("{ns}.AnimationStreamHandleUtility").into_boxed_str());
    for (name, ints, write) in [("ReadStreamFloatsInternal", false, false), ("ReadStreamIntsInternal", true, false), ("WriteStreamFloatsInternal", false, true), ("WriteStreamIntsInternal", true, true)] {
        let arity = if write { 5 } else { 4 };
        on(vm, e, util, &[name], arity, true, move |e, vm, a| {
            let v = crate::native::math::deref(vm, &a[0])?;
            let sid = stream_of(vm, &v)?;
            let (handles, buffer) = (a[1].as_native_int()? as usize, a[2].as_native_int()? as usize);
            let count = a[3].as_i32()?.max(0) as usize;
            let raw = vm.read_native(handles, count * 16)?;
            let animator = stream(e, sid, |s| s.animator)?;
            let table = bindings(e, animator, |b| b.props.clone())?;
            for i in 0..count {
                let index = i32::from_le_bytes(raw[i * 16 + 4..i * 16 + 8].try_into().unwrap_or_default());
                let Some(b) = usize::try_from(index).ok().and_then(|k| table.get(k)) else { continue };
                if write {
                    let bytes = vm.read_native(buffer + i * 4, 4)?;
                    let x = if ints { i32::from_le_bytes(bytes[..4].try_into().unwrap_or_default()) as f32 } else { f32::from_le_bytes(bytes[..4].try_into().unwrap_or_default()) };
                    stream(e, sid, |s| s.props.insert(b.key(), x))?;
                } else {
                    let x = match stream(e, sid, |s| s.props.get(&b.key()).copied())? {
                        Some(x) => x,
                        None => scene_prop(e, vm, b)?,
                    };
                    let bytes = if ints { (x.round() as i32).to_le_bytes() } else { x.to_le_bytes() };
                    vm.write_native(buffer + i * 4, &bytes)?;
                }
            }
            Ok(None)
        });
    }
}

/// Batched scene reads over native arrays of PropertySceneHandle (valid,
/// handleIndex: 8 bytes each), resolved against the stream's scene bindings
/// like the single-handle reads (2019.4 10C450/10C290). Unbound entries
/// leave their buffer slot unchanged.
fn scene_batch(vm: &mut Runtime, e: &Shared, ns: &'static str) {
    let util: &'static str = Box::leak(format!("{ns}.AnimationSceneHandleUtility").into_boxed_str());
    for (name, ints) in [("ReadSceneFloatsInternal", false), ("ReadSceneIntsInternal", true)] {
        on(vm, e, util, &[name], 4, true, move |e, vm, a| {
            let v = crate::native::math::deref(vm, &a[0])?;
            let sid = stream_of(vm, &v)?;
            let (handles, buffer) = (a[1].as_native_int()? as usize, a[2].as_native_int()? as usize);
            let count = a[3].as_i32()?.max(0) as usize;
            let raw = vm.read_native(handles, count * 8)?;
            let animator = stream(e, sid, |s| s.animator)?;
            let table = bindings(e, animator, |b| b.scene_props.clone())?;
            for i in 0..count {
                let index = i32::from_le_bytes(raw[i * 8 + 4..i * 8 + 8].try_into().unwrap_or_default());
                let Some(b) = usize::try_from(index).ok().and_then(|k| table.get(k)) else { continue };
                let x = scene_prop(e, vm, b)?;
                let bytes = if ints { (x.round() as i32).to_le_bytes() } else { x.to_le_bytes() };
                vm.write_native(buffer + i * 4, &bytes)?;
            }
            Ok(None)
        });
    }
}

fn stream_api(vm: &mut Runtime, e: &Shared, ns: &'static str) {
    let ty: &'static str = Box::leak(format!("{ns}.AnimationStream").into_boxed_str());
    fn sid(vm: &mut Runtime, a: &[Value]) -> R<isize> {
        let v = crate::native::math::deref(vm, &a[0])?;
        stream_of(vm, &v)
    }
    // Linux 2023.2.22f1 0x100b020 and 6000.7.0f1 0x1bf40c0
    // both test the destination stream input flag / human rig before
    // transferring output motion. No changes to input weights or pose.
    fn motion_profile(e: &Engine) -> bool {
        matches!(e.unity_version.as_str(), "2020.3.49f1" | "2021.3.45f2" | "2022.3.62f3")
            || (e.build_target == Some(24)
                && matches!(e.unity_version.as_str(), "2023.2.22f1" | "6000.0.85f2" | "6000.1.17f1"
                    | "6000.2.15f1" | "6000.3.30f1" | "6000.4.12f1" | "6000.5.11f1"
                    | "6000.6.12f1" | "6000.7.0f1"))
    }
    // Get/SetVelocity and their angular counterparts use the same input
    // flag and human-rig check as motion copy (8438f0/1094900/10a42f0).
    fn motion_enabled(e: &Engine, id: isize) -> R<bool> {
        if !motion_profile(e) {
            return Ok(true);
        }
        let (animator, human) = stream(e, id, |s| (s.animator, s.human.is_some()))?;
        if !human && props::get_num(e, animator, "m_ApplyRootMotion", 0.)? == 0. {
            report(e, "Root Motion is OFF")?;
            return Ok(false);
        }
        Ok(true)
    }
    // Linux Mono 2020.3.49f1/2021.3.45f2/2022.3.62f3 at
    // 843d70/1094de0/10a4860: only the output motion block transfers.
    // Keep the receiving stream's input time step, channels and pose.
    if motion_profile(e) {
        on(vm, e, ty, &["CopyAnimationStreamMotionInternal_Injected"], 2, true, |e, vm, a| {
            let dst = sid(vm, a)?;
            let src = sid(vm, &a[1..])?;
            if !motion_enabled(e, dst)? {
                return Ok(None);
            }
            let motion = stream(e, src, |s| (s.velocity, s.angular_velocity))?;
            stream(e, dst, |s| (s.velocity, s.angular_velocity) = motion)?;
            Ok(None)
        });
    }
    on(vm, e, ty, &["GetDeltaTime_Injected"], 1, true, |e, vm, a| {
        let id = sid(vm, a)?;
        Ok(Some(Value::F32(stream(e, id, |s| s.delta)?)))
    });
    on(vm, e, ty, &["GetIsHumanStream_Injected"], 1, true, |e, vm, a| {
        let id = sid(vm, a)?;
        Ok(crate::native::math::boolean(stream(e, id, |s| s.human.is_some())?))
    });
    on(vm, e, ty, &["GetVelocity_Injected"], 2, true, |e, vm, a| {
        let id = sid(vm, a)?;
        let v = if motion_enabled(e, id)? { stream(e, id, |s| s.velocity)? } else { Vec3::ZERO };
        vec3_out(e, vm, &a[1], v)?;
        Ok(None)
    });
    on(vm, e, ty, &["SetVelocity_Injected"], 2, true, |e, vm, a| {
        let id = sid(vm, a)?;
        let v = e.layouts.vec3(vm, &a[1])?;
        if motion_enabled(e, id)? { stream(e, id, |s| s.velocity = v)?; }
        Ok(None)
    });
    on(vm, e, ty, &["GetAngularVelocity_Injected"], 2, true, |e, vm, a| {
        let id = sid(vm, a)?;
        let v = if motion_enabled(e, id)? { stream(e, id, |s| s.angular_velocity)? } else { Vec3::ZERO };
        vec3_out(e, vm, &a[1], v)?;
        Ok(None)
    });
    on(vm, e, ty, &["SetAngularVelocity_Injected"], 2, true, |e, vm, a| {
        let id = sid(vm, a)?;
        let v = e.layouts.vec3(vm, &a[1])?;
        if motion_enabled(e, id)? { stream(e, id, |s| s.angular_velocity = v)?; }
        Ok(None)
    });
    // Root motion is not extracted: the root's position/rotation delta is zero.
    on(vm, e, ty, &["GetRootMotionPosition_Injected"], 2, true, |e, vm, a| {
        vec3_out(e, vm, &a[1], Vec3::ZERO)?;
        Ok(None)
    });
    on(vm, e, ty, &["GetRootMotionRotation_Injected"], 2, true, |e, vm, a| {
        quat_out(e, vm, &a[1], Quat::IDENTITY)?;
        Ok(None)
    });
    on(vm, e, ty, &["GetInputStreamCount_Injected"], 1, true, |e, vm, a| {
        let id = sid(vm, a)?;
        Ok(Some(Value::I32(stream(e, id, |s| s.inputs.len())? as i32)))
    });
    on(vm, e, ty, &["InternalGetInputWeight_Injected"], 2, true, |e, vm, a| {
        let id = sid(vm, a)?;
        let i = a[1].as_i32()?;
        Ok(Some(Value::F32(stream(e, id, |s| usize::try_from(i).ok().and_then(|i| s.inputs.get(i)).map_or(0.0, |x| x.1))?)))
    });
    on(vm, e, ty, &["InternalGetInputStream_Injected"], 3, true, |e, vm, a| {
        let id = sid(vm, a)?;
        let i = a[1].as_i32()?;
        let input = stream(e, id, |s| usize::try_from(i).ok().and_then(|i| s.inputs.get(i)).map(|x| x.0))?;
        let v = match input {
            Some(input) => stream_value(e, vm, input)?,
            None => {
                let ty = e.managed_type(vm, &stream_type(e, vm, "AnimationStream")?)?;
                vm.default_value(&ty)?
            }
        };
        put(vm, &a[2], v)?;
        Ok(None)
    });
    on(vm, e, ty, &["GetHumanStream_Injected"], 2, true, |e, vm, a| {
        let id = sid(vm, a)?;
        let v = new_handle(e, vm, ns, "AnimationHumanStream", &[("stream", Value::NativeInt(id))])?;
        put(vm, &a[1], v)?;
        Ok(None)
    });
    // Scene transforms are read live and written when the stream applies.
    on(vm, e, ty, &["InternalReadSceneTransforms_Injected", "InternalWriteSceneTransforms_Injected"], 1, true, |_, _, _| Ok(None));
}

fn human_api(vm: &mut Runtime, e: &Shared, ns: &'static str) {
    let ty: &'static str = Box::leak(format!("{ns}.AnimationHumanStream").into_boxed_str());
    fn human<T>(e: &Engine, vm: &mut Runtime, a: &[Value], f: impl FnOnce(&mut Human) -> T) -> R<T> {
        let v = crate::native::math::deref(vm, &a[0])?;
        let id = human_of(vm, &v)?;
        stream(e, id, |s| s.human.as_mut().map(f))?.ok_or_else(|| host("Cannot create an AnimationHumanStream for a generic rig."))
    }
    on(vm, e, ty, &["GetHumanScale_Injected"], 1, true, |e, vm, a| {
        human(e, vm, a, |_| ())?;
        Ok(Some(Value::F32(1.0)))
    });
    on(vm, e, ty, &["GetFootHeight_Injected"], 2, true, |e, vm, a| {
        human(e, vm, a, |_| ())?;
        Ok(Some(Value::F32(0.0)))
    });
    on(vm, e, ty, &["InternalResetToStancePose_Injected"], 1, true, |e, vm, a| {
        human(e, vm, a, |h| h.muscles.clear())?;
        Ok(None)
    });
    on(vm, e, ty, &["InternalSolveIK_Injected"], 1, true, |e, vm, a| {
        human(e, vm, a, |_| ())?;
        report(e, "AnimationHumanStream.SolveIK is not solved")?;
        Ok(None)
    });
    for (name, global) in [("InternalGetBodyLocalPosition_Injected", false), ("InternalGetBodyPosition_Injected", true)] {
        on(vm, e, ty, &[name], 2, true, move |e, vm, a| {
            let v = human(e, vm, a, |h| if global { h.body.0 } else { h.body_local.0 })?;
            vec3_out(e, vm, &a[1], v)?;
            Ok(None)
        });
    }
    for (name, global) in [("InternalGetBodyLocalRotation_Injected", false), ("InternalGetBodyRotation_Injected", true)] {
        on(vm, e, ty, &[name], 2, true, move |e, vm, a| {
            let v = human(e, vm, a, |h| if global { h.body.1 } else { h.body_local.1 })?;
            quat_out(e, vm, &a[1], v)?;
            Ok(None)
        });
    }
    for (name, global) in [("InternalSetBodyLocalPosition_Injected", false), ("InternalSetBodyPosition_Injected", true)] {
        on(vm, e, ty, &[name], 2, true, move |e, vm, a| {
            let v = e.layouts.vec3(vm, &a[1])?;
            human(e, vm, a, |h| if global { h.body.0 = v } else { h.body_local.0 = v })?;
            Ok(None)
        });
    }
    for (name, global) in [("InternalSetBodyLocalRotation_Injected", false), ("InternalSetBodyRotation_Injected", true)] {
        on(vm, e, ty, &[name], 2, true, move |e, vm, a| {
            let v = quat_in(e, vm, &a[1])?;
            human(e, vm, a, |h| if global { h.body.1 = v } else { h.body_local.1 = v })?;
            Ok(None)
        });
    }
    fn muscle_key(vm: &mut Runtime, v: &Value) -> R<(i32, i32)> {
        let m = crate::native::math::deref(vm, v)?;
        Ok((get_field(vm, &m, "<humanPartDof>k__BackingField")?.as_i32()?, get_field(vm, &m, "<dof>k__BackingField")?.as_i32()?))
    }
    on(vm, e, ty, &["InternalGetMuscle_Injected"], 2, true, |e, vm, a| {
        let k = muscle_key(vm, &a[1])?;
        Ok(Some(Value::F32(human(e, vm, a, |h| h.muscles.get(&k).copied().unwrap_or(0.0))?)))
    });
    on(vm, e, ty, &["InternalSetMuscle_Injected"], 3, true, |e, vm, a| {
        let k = muscle_key(vm, &a[1])?;
        let v = f32_arg(&a[2])?;
        human(e, vm, a, |h| h.muscles.insert(k, v))?;
        Ok(None)
    });
    for name in ["GetLeftFootVelocity_Injected", "GetRightFootVelocity_Injected"] {
        on(vm, e, ty, &[name], 2, true, |e, vm, a| {
            human(e, vm, a, |_| ())?;
            vec3_out(e, vm, &a[1], Vec3::ZERO)?;
            Ok(None)
        });
    }
    let goal = |i: i32| usize::try_from(i).ok().filter(|&i| i < 4).ok_or_else(|| host("invalid AvatarIKGoal"));
    for (name, rotation) in [("InternalGetGoalLocalPosition_Injected", false), ("InternalGetGoalPosition_Injected", false), ("InternalGetGoalPositionFromPose_Injected", false), ("InternalGetGoalLocalRotation_Injected", true), ("InternalGetGoalRotation_Injected", true), ("InternalGetGoalRotationFromPose_Injected", true)] {
        on(vm, e, ty, &[name], 3, true, move |e, vm, a| {
            let i = goal(a[1].as_i32()?)?;
            let (p, r, _, _) = human(e, vm, a, |h| h.goals[i])?;
            if rotation { quat_out(e, vm, &a[2], r)? } else { vec3_out(e, vm, &a[2], p)? }
            Ok(None)
        });
    }
    for (name, rotation) in [("InternalSetGoalLocalPosition_Injected", false), ("InternalSetGoalPosition_Injected", false), ("InternalSetGoalLocalRotation_Injected", true), ("InternalSetGoalRotation_Injected", true)] {
        on(vm, e, ty, &[name], 3, true, move |e, vm, a| {
            let i = goal(a[1].as_i32()?)?;
            if rotation {
                let q = quat_in(e, vm, &a[2])?;
                human(e, vm, a, |h| h.goals[i].1 = q)?;
            } else {
                let p = e.layouts.vec3(vm, &a[2])?;
                human(e, vm, a, |h| h.goals[i].0 = p)?;
            }
            Ok(None)
        });
    }
    for (name, rotation) in [("InternalSetGoalWeightPosition_Injected", false), ("InternalSetGoalWeightRotation_Injected", true)] {
        on(vm, e, ty, &[name], 3, true, move |e, vm, a| {
            let (i, w) = (goal(a[1].as_i32()?)?, f32_arg(&a[2])?);
            human(e, vm, a, |h| if rotation { h.goals[i].3 = w } else { h.goals[i].2 = w })?;
            Ok(None)
        });
    }
    for (name, rotation) in [("InternalGetGoalWeightPosition_Injected", false), ("InternalGetGoalWeightRotation_Injected", true)] {
        on(vm, e, ty, &[name], 2, true, move |e, vm, a| {
            let i = goal(a[1].as_i32()?)?;
            Ok(Some(Value::F32(human(e, vm, a, |h| if rotation { h.goals[i].3 } else { h.goals[i].2 })?)))
        });
    }
    on(vm, e, ty, &["InternalGetHintPosition_Injected"], 3, true, move |e, vm, a| {
        let i = goal(a[1].as_i32()?)?;
        let p = human(e, vm, a, |h| h.hints[i].0)?;
        vec3_out(e, vm, &a[2], p)?;
        Ok(None)
    });
    on(vm, e, ty, &["InternalSetHintPosition_Injected"], 3, true, move |e, vm, a| {
        let i = goal(a[1].as_i32()?)?;
        let p = e.layouts.vec3(vm, &a[2])?;
        human(e, vm, a, |h| h.hints[i].0 = p)?;
        Ok(None)
    });
    on(vm, e, ty, &["InternalSetHintWeightPosition_Injected"], 3, true, move |e, vm, a| {
        let (i, w) = (goal(a[1].as_i32()?)?, f32_arg(&a[2])?);
        human(e, vm, a, |h| h.hints[i].1 = w)?;
        Ok(None)
    });
    on(vm, e, ty, &["InternalGetHintWeightPosition_Injected"], 2, true, move |e, vm, a| {
        let i = goal(a[1].as_i32()?)?;
        Ok(Some(Value::F32(human(e, vm, a, |h| h.hints[i].1)?)))
    });
    on(vm, e, ty, &["InternalSetLookAtPosition_Injected"], 2, true, |e, vm, a| {
        let p = e.layouts.vec3(vm, &a[1])?;
        human(e, vm, a, |h| h.look_at.0 = p)?;
        Ok(None)
    });
    for (name, k) in [("InternalSetLookAtClampWeight_Injected", 0usize), ("InternalSetLookAtBodyWeight_Injected", 1), ("InternalSetLookAtHeadWeight_Injected", 2), ("InternalSetLookAtEyesWeight_Injected", 3)] {
        on(vm, e, ty, &[name], 2, true, move |e, vm, a| {
            let w = f32_arg(&a[1])?;
            human(e, vm, a, |h| h.look_at.1[k] = w)?;
            Ok(None)
        });
    }
}

fn job_extensions(vm: &mut Runtime, e: &Shared, ns: &'static str) {
    let ty: &'static str = Box::leak(format!("{ns}.AnimatorJobExtensions").into_boxed_str());
    for (name, scene) in [("InternalBindStreamTransform", false), ("InternalBindSceneTransform", true)] {
        on(vm, e, ty, &[name], 3, true, move |e, vm, a| {
            let animator = e.world()?.id(&a[0])?;
            let t = e.world()?.id(&a[1])?;
            let (version, index) = bindings(e, animator, |b| {
                let list = if scene { &mut b.scene_transforms } else { &mut b.transforms };
                let i = list.iter().position(|&x| x == t).unwrap_or_else(|| {
                    list.push(t);
                    list.len() - 1
                });
                (b.version, i as i32)
            })?;
            let v = if scene {
                new_handle(e, vm, ns, "TransformSceneHandle", &[("valid", Value::I32(version as i32)), ("transformSceneHandleDefinitionIndex", Value::I32(index))])?
            } else {
                new_handle(e, vm, ns, "TransformStreamHandle", &[("m_AnimatorBindingsVersion", Value::I32(version as i32)), ("handleIndex", Value::I32(index)), ("skeletonIndex", Value::I32(-1))])?
            };
            put(vm, &a[2], v)?;
            Ok(None)
        });
    }
    // 2019: (animator, transform, type, property, isObjectReference, out);
    // 2018.2: no isObjectReference.
    let entity_profile = entities::profile(vm, e);
    for (name, scene) in [("InternalBindStreamProperty", false), ("InternalBindSceneProperty", true)] {
        for arity in [6usize, 5] {
            on(vm, e, ty, &[name], arity, true, move |e, vm, a| {
                let animator = e.world()?.id(&a[0])?;
                let go = { let w = e.world()?; w.owner(w.id(&a[1])?)? };
                let (class, script) = class_of(vm, e, &a[2])?;
                let property = crate::native::text(vm, &a[3])?;
                let object = arity == 6 && a[4].as_i32()? != 0;
                let reference = object && entity_profile;
                if object && !reference {
                    report(e, "object-reference stream properties are not animated")?;
                }
                let bind = PropBind { go, class, property, script, reference };
                let (version, index) = bindings(e, animator, |b| {
                    let list = if scene { &mut b.scene_props } else { &mut b.props };
                    let i = list.iter().position(|x| x.key() == bind.key() && x.reference == reference).unwrap_or_else(|| {
                        list.push(bind.clone());
                        list.len() - 1
                    });
                    (b.version, i as i32)
                })?;
                let v = if scene {
                    new_handle(e, vm, ns, "PropertySceneHandle", &[("valid", Value::I32(if reference { 1 } else { version as i32 })), ("handleIndex", Value::I32(index))])?
                } else {
                    new_handle(e, vm, ns, "PropertyStreamHandle", &[("m_AnimatorBindingsVersion", Value::I32(version as i32)), ("handleIndex", Value::I32(index)), ("valueArrayIndex", Value::I32(-1)), ("bindType", Value::I32(if reference { 9 } else { 5 }))])?
                };
                put(vm, &a[arity - 1], v)?;
                Ok(None)
            });
        }
    }
    on(vm, e, ty, &["InternalBindCustomStreamProperty"], 4, true, move |e, vm, a| {
        let animator = e.world()?.id(&a[0])?;
        let go = e.world()?.owner(animator)?;
        let property = crate::native::text(vm, &a[1])?;
        let kind = a[2].as_i32()?;
        let bind = PropBind { go, class: -1, property, script: None, reference: entity_profile && kind == 9 };
        let (version, index) = bindings(e, animator, |b| {
            let i = b.props.iter().position(|x| x.key() == bind.key()).unwrap_or_else(|| {
                b.props.push(bind.clone());
                b.props.len() - 1
            });
            (b.version, i as i32)
        })?;
        let v = new_handle(e, vm, ns, "PropertyStreamHandle", &[("m_AnimatorBindingsVersion", Value::I32(version as i32)), ("handleIndex", Value::I32(index)), ("valueArrayIndex", Value::I32(-1)), ("bindType", Value::I32(kind))])?;
        put(vm, &a[3], v)?;
        Ok(None)
    });
    // Open: a stream of the live pose for direct reads/writes; Close
    // writes it back.
    on(vm, e, ty, &["InternalOpenAnimationStream"], 2, true, |e, vm, a| {
        let animator = e.world()?.id(&a[0])?;
        let delta = e.clock()?.delta;
        let id = new_stream(e, animator, delta)?;
        let v = stream_value(e, vm, id)?;
        put(vm, &a[1], v)?;
        Ok(crate::native::math::boolean(true))
    });
    on(vm, e, ty, &["InternalCloseAnimationStream"], 2, true, |e, vm, a| {
        let v = crate::native::math::deref(vm, &a[1])?;
        if let Ok(id) = stream_of(vm, &v) {
            apply(e, vm, id, 1.0)?;
            free_stream(e, id)?;
        }
        let ty = e.managed_type(vm, &stream_type(e, vm, "AnimationStream")?)?;
        let empty = vm.default_value(&ty)?;
        put(vm, &a[1], empty)?;
        Ok(None)
    });
    on(vm, e, ty, &["InternalResolveAllStreamHandles", "InternalResolveAllSceneHandles"], 1, true, |_, _, _| Ok(None));
    on(vm, e, ty, &["InternalUnbindAllHandles"], 1, true, |e, _, a| {
        let animator = e.world()?.id(&a[0])?;
        bindings(e, animator, |b| {
            let version = b.version + 1;
            *b = Bindings { version, ..Default::default() };
        })?;
        Ok(None)
    });
    // Scheduled jobs complete before the graph evaluates.
    on(vm, e, ty, &["InternalAddJobDependency_Injected"], 2, true, |e, vm, _| {
        crate::native::bind::jobs::complete_all(e, vm)?;
        Ok(None)
    });
}

/// 2018.2 scene handles also write: transforms and properties change in
/// the scene immediately.
fn scene_writes(vm: &mut Runtime, e: &Shared, ns: &'static str) {
    let ty: &'static str = Box::leak(format!("{ns}.TransformSceneHandle").into_boxed_str());
    for (name, local, kind) in [
        ("SetPositionInternal_Injected", false, 0u8),
        ("SetRotationInternal_Injected", false, 1),
        ("SetLocalPositionInternal_Injected", true, 0),
        ("SetLocalRotationInternal_Injected", true, 1),
        ("SetLocalScaleInternal_Injected", true, 2),
    ] {
        on(vm, e, ty, &[name], 3, true, move |e, vm, a| {
            let sid = handle_stream(vm, a)?;
            let t = bound_transform(e, vm, sid, &a[0], true)?;
            let (p, q) = match kind {
                1 => (Vec3::ZERO, quat_in(e, vm, &a[2])?),
                _ => (e.layouts.vec3(vm, &a[2])?, Quat::IDENTITY),
            };
            let mut w = e.world()?;
            let parent = w.tr(t)?.parent;
            let parent_world = match parent { Some(p) => w.world_matrix(p)?, None => Mat4::IDENTITY };
            match (local, kind) {
                (true, 0) => w.set_local_position(t, p)?,
                (true, 1) => w.tr_mut(t)?.rotation = q.normalize(),
                (true, _) => w.tr_mut(t)?.scale = p,
                (false, 0) => w.set_local_position(t, parent_world.inverse().transform_point3(p))?,
                (false, _) => {
                    let (_, pr, _) = parent_world.to_scale_rotation_translation();
                    w.tr_mut(t)?.rotation = (pr.inverse() * q).normalize();
                }
            }
            w.mark_animated(t, 1 << kind);
            Ok(None)
        });
    }
    let prop: &'static str = Box::leak(format!("{ns}.PropertySceneHandle").into_boxed_str());
    for (name, kind) in [("SetFloatInternal_Injected", 0u8), ("SetIntInternal_Injected", 1), ("SetBoolInternal_Injected", 2)] {
        on(vm, e, prop, &[name], 3, true, move |e, vm, a| {
            let sid = handle_stream(vm, a)?;
            let b = bound_prop(e, vm, sid, &a[0], true)?;
            let v = match kind {
                0 => f32_arg(&a[2])?,
                1 => a[2].as_i32()? as f32,
                _ => f32::from(u8::from(a[2].as_i32()? != 0)),
            };
            write_prop(e, vm, &b, v)?;
            Ok(None)
        });
    }
}

/// First muscle of each HumanPartDof (body, head, legs, arms, fingers).
const PART_FIRST: [usize; 16] = [0, 9, 21, 29, 37, 46, 55, 59, 63, 67, 71, 75, 79, 83, 87, 91];

fn muscles(vm: &mut Runtime, e: &Shared, ns: &'static str) {
    let ty: &'static str = Box::leak(format!("{ns}.MuscleHandle").into_boxed_str());
    on(vm, e, ty, &["GetMuscleHandles"], 1, true, move |e, vm, a| {
        let array = a[0].as_object()?;
        let n = vm.array_values(&a[0])?.len().min(crate::humanoid::MUSCLES);
        for i in 0..n {
            let part = PART_FIRST.iter().rposition(|&f| f <= i).unwrap_or(0);
            let dof = i - PART_FIRST[part];
            let v = new_handle(e, vm, ns, "MuscleHandle", &[("<humanPartDof>k__BackingField", Value::I32(part as i32)), ("<dof>k__BackingField", Value::I32(dof as i32))])?;
            vm.write_byref(&crysirror_dotnet::clr::value::ManagedByRef::ArrayElement { array, index: i }, v)?;
        }
        Ok(None)
    });
    on(vm, e, ty, &["GetName_Injected"], 1, true, |_, vm, a| {
        let m = crate::native::math::deref(vm, &a[0])?;
        let part = get_field(vm, &m, "<humanPartDof>k__BackingField")?.as_i32()?;
        let dof = get_field(vm, &m, "<dof>k__BackingField")?.as_i32()?;
        let index = usize::try_from(part).ok().and_then(|p| PART_FIRST.get(p)).map(|f| f + dof.max(0) as usize);
        let name = index.and_then(crate::humanoid::muscle_name).unwrap_or_default();
        Ok(Some(Value::Object(vm.string(&name)?)))
    });
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    scene_writes(vm, e, "UnityEngine.Experimental.Animations");
    for ns in NAMESPACES {
        muscles(vm, e, ns);
        transform_handles(vm, e, ns);
        property_handles(vm, e, ns);
        stream_api(vm, e, ns);
        scene_batch(vm, e, ns);
        human_api(vm, e, ns);
        job_extensions(vm, e, ns);
    }
    entities::install(vm, e);
}

#[test]
#[ignore = "requires original Unity Core and Animation modules"]
fn original_playable_clip_updates_scene_transform() -> anyhow::Result<()> {
    use crate::managed::{Fields, Value as F};
    use crate::native::{bind, session};
    use crysirror_dotnet::clr::value::ManagedByRef;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for module in [
        "mscorlib", "netstandard", "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule", "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule", "UnityEngine.AnimationModule",
    ] {
        let file = dir.join(format!("{module}.dll"));
        if file.is_file() {
            vm.load_assembly(&std::fs::read(file)?)?;
        }
    }
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Clip", "Clip.unity", 0);
    e.world()?.active_scene = scene;
    let go = bind::core::create_game_object(&e, &mut vm, None, "Target", false)?;
    let ty = e.managed_type(&vm, "UnityEngine.Animator")?;
    let animator = bind::core::add_component(&e, &mut vm, go, &ty)?;
    let clip_type = e.managed_type(&vm, "UnityEngine.AnimationClip")?;
    let clip = vm.new_object(&clip_type)?;
    let record = |pairs: Vec<(&str, F)>| {
        F::Struct(Fields(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()))
    };
    let constant = record(vec![("data", F::Floats(vec![11., 22., 33.]))]);
    let curves = record(vec![("m_ConstantClip", constant)]);
    let binding = record(vec![("typeID", F::Int(4)), ("attribute", F::Int(1)), ("path", F::Int(0))]);
    let fields = Fields(vec![
        ("m_MuscleClip".into(), record(vec![("m_StopTime", F::Float(4.)), ("m_Clip", curves)])),
        ("m_ClipBindingConstant".into(), record(vec![("genericBindings", F::Array(vec![binding]))])),
    ]);
    bind::material::new_asset(&e, &mut vm, clip, 74, "Move", fields)?;
    let graph_name = "UnityEngine.Playables.PlayableGraph";
    let graph_ty = e.managed_type(&vm, graph_name)?;
    let graph = vm.invoke_static(graph_ty.assembly, graph_name, "Create", &[])?.unwrap();
    let node = vm.invoke_static(
        clip_type.assembly, "UnityEngine.Animations.AnimationClipPlayable", "Create",
        &[graph.clone(), Value::Object(clip)],
    )?.unwrap();
    let handle = get_field(&vm, &node, "m_Handle")?;
    let id = get_field(&vm, &handle, "m_Handle")?.as_native_int()?;
    let x = PropBind { reference: false, go, class: 4, property: "m_LocalPosition.x".into(), script: None };
    assert_eq!(scene_prop(&e, &mut vm, &x)?, 0.);
    let stream = eval(&e, &mut vm, id, animator, 0.016, 0)?;
    apply(&e, &mut vm, stream, 1.)?;
    free_stream(&e, stream)?;
    assert_eq!(scene_prop(&e, &mut vm, &x)?, 11.);
    let t = e.world()?.transform_of(go)?;
    assert_eq!(e.world()?.local_position(t)?, Vec3::new(11., 22., 33.));
    let boxed = vm.box_value(graph, &graph_ty)?.as_object()?;
    let destroy = vm.find_method(graph_ty.assembly, graph_name, "Destroy", 0)?;
    vm.invoke(destroy, &[Value::ByRef(ManagedByRef::Boxed(boxed))])?;
    Ok(())
}

#[cfg(test)]
mod motion_tests;
