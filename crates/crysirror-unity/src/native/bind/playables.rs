// SPDX-License-Identifier: MPL-2.0
//! The managed Playables API: PlayableGraph and PlayableHandle values are
//! (m_Handle, m_Version) pairs into graph and playable tables owned here.
//! Playables keep their inputs, weights, timing, play state and script
//! instance; `Evaluate` and playing graphs advance local time by speed.
//! Script creation is synchronous. Frame and output processing are separate
//! (the PlayableDirector timeline path evaluates its own compiled graph).
use super::on;
use crate::native::bind::extras::{get_field, put_fields};
use crate::native::math::{bool_arg, boolean, f32_arg};
use crate::native::{Engine, R, Shared, host};
use crysirror_dotnet::clr::heap::RootedObject;
use crysirror_dotnet::clr::{Runtime, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

mod experimental;
mod legacy;
pub(crate) use legacy::LegacyDirector;
mod edges;
pub(in crate::native::bind) mod audio_clip;
mod kinds;
mod outputs;

const GRAPH: &str = "UnityEngine.Playables.PlayableGraph";
const HANDLE: &str = "UnityEngine.Playables.PlayableHandle";

#[derive(Default)]
struct Graph {
    name: String,
    playing: bool,
    update_mode: i32,
    resolver: Option<Arc<RootedObject>>,
    playables: Vec<isize>,
    outputs: Vec<(isize, String)>,
}

#[derive(Clone)]
struct Playable {
    data_payload: bool,
    audio: Option<audio_clip::Transport>,
    graph: isize,
    script: Option<Arc<RootedObject>>,
    inputs: Vec<(isize, f32)>,
    outputs: Vec<isize>,
    time: f64,
    previous: f64,
    duration: f64,
    speed: f64,
    delay: f64,
    lead: f32,
    done: bool,
    playing: bool,
    wrap: i32,
    traversal: i32,
    propagate: bool,
    /// The managed struct type of a native playable type.
    kind: Option<&'static str>,
    props: HashMap<String, kinds::Prop>,
}

#[derive(Default)]
struct Tables {
    graphs: HashMap<isize, Graph>,
    playables: HashMap<isize, Playable>,
    outputs: HashMap<isize, outputs::Output>,
    // Destination input -> source output port, including parallel edges.
    ports: HashMap<(isize, usize), usize>,
    /// Graphs standing for a native-owned graph, by owner instance id.
    owned: HashMap<i32, isize>,
    next: isize,
}

fn tables() -> R<std::sync::MutexGuard<'static, Tables>> {
    static T: std::sync::OnceLock<Mutex<Tables>> = std::sync::OnceLock::new();
    T.get_or_init(Default::default).lock().map_err(|_| host("playables lock"))
}

fn handle(vm: &Runtime, v: &Value) -> R<isize> {
    if let Value::Object(obj) = v {
        if let crysirror_dotnet::clr::value::ObjectData::Instance {fields,..} = vm.heap.get(*obj)? {
            for (field, value) in fields.iter() {
                if vm.assembly(field.assembly)?.field(field.token)?.name == "m_Ptr" {
                    return Ok(value.as_native_int()?);
                }
            }
        }
        return Err(host("missing Director.Playable.m_Ptr"));
    }
    let mut value = v.clone();
    for _ in 0..=2 {
        if let Ok(field) = get_field(vm, &value, "m_Handle") {
            return Ok(field.as_native_int()?);
        }
        value = get_field(vm, &value, "handle")?;
    }
    Err(host("invalid nested Director handle"))
}

fn put_handle(vm: &mut Runtime, out: &Value, h: isize) -> R<()> {
    let target = legacy::handle_slot(vm, out)?;
    put_fields(vm, &target, &[("m_Handle", Value::NativeInt(h)), ("m_Version", Value::I32(i32::from(h != 0)))])
}

fn playable<T>(vm: &Runtime, v: &Value, f: impl FnOnce(&mut Playable) -> T) -> R<T> {
    let h = handle(vm, v)?;
    let mut t = tables()?;
    let p = t.playables.get_mut(&h).ok_or_else(|| kinds::invalid(h))?;
    Ok(f(p))
}

fn advance(t: &mut Tables, graph: isize, delta: f64) {
    outputs::data::prepare(t, graph);
    let ids = t.graphs.get(&graph).map(|g| g.playables.clone()).unwrap_or_default();
    for id in ids {
        if let Some(p) = t.playables.get_mut(&id)
            && p.playing
        {
            advance_node(p,delta);
        }
    }
}

fn advance_node(p: &mut Playable, delta: f64) {
    if !p.playing {return;}
    p.previous = p.time;
    p.time += delta * p.speed;
    if p.duration.is_finite() && p.duration > 0.0 && p.time >= p.duration {
        match p.wrap {
            1 => p.time %= p.duration, // Loop
            0 => { p.time = p.duration; p.done = true; } // Hold
            _ => p.done = true,         // None
        }
    }
}

pub(super) fn controller_kind(h: isize, kind: &'static str) -> R<()> {
    tables()?.playables.get_mut(&h).ok_or_else(|| kinds::invalid(h))?.kind = Some(kind);
    Ok(())
}

/// A new playable in `graph`.
pub(crate) fn create_playable(g: isize) -> R<isize> {
    add_node(&mut *tables()?, g)
}

fn add_node(t: &mut Tables, g: isize) -> R<isize> {
    if !t.graphs.contains_key(&g) {
        return Err(host("invalid PlayableGraph"));
    }
    t.next += 1;
    let h = t.next;
    t.playables.insert(h, Playable {
        data_payload: false, audio: None, graph: g, script: None, inputs: Vec::new(), outputs: Vec::new(), time: 0.0, previous: 0.0,
        duration: f64::INFINITY, speed: 1.0, delay: 0.0, lead: 0.0, done: false, playing: true,
        wrap: 0, traversal: 0, propagate: false, kind: None, props: HashMap::new(),
    });
    t.graphs.get_mut(&g).ok_or_else(|| host("invalid PlayableGraph"))?.playables.push(h);
    Ok(h)
}

/// The graph handle standing for the native graph `owner` (a
/// PlayableDirector) runs. Its play state follows the owner; its playables
/// are evaluated by the owner and are not listed through it.
pub(crate) fn owned_graph(owner: i32, name: &str, playing: bool) -> R<isize> {
    let mut t = tables()?;
    let h = match t.owned.get(&owner) {
        Some(&h) => h,
        None => {
            t.next += 1;
            let h = t.next;
            t.graphs.insert(h, Graph { name: name.to_owned(), update_mode: 1, ..Default::default() });
            t.owned.insert(owner, h);
            h
        }
    };
    if let Some(g) = t.graphs.get_mut(&h) {
        g.playing = playing;
    }
    Ok(h)
}

/// Destroy the graph standing for `owner`'s native graph.
pub(crate) fn release_owned_graph(owner: i32) -> R<()> {
    let mut t = tables()?;
    if let Some(h) = t.owned.remove(&owner) {
        t.drop_graph(h);
    }
    Ok(())
}

/// Whether a playable handle is live.
pub(crate) fn playable_exists(h: isize) -> R<bool> {
    Ok(tables()?.playables.contains_key(&h))
}

pub(crate) fn handle_value(vm: &Runtime, v: &Value) -> R<isize> {
    handle(vm, v)
}

pub(crate) fn put_handle_value(vm: &mut Runtime, out: &Value, h: isize) -> R<()> {
    put_handle(vm, out, h)
}

/// A playable as the animation evaluator sees it.
pub(crate) struct NodeView {
    pub kind: Option<&'static str>,
    pub time: f64,
    pub inputs: Vec<(isize, f32)>,
    pub clip: Option<Arc<RootedObject>>,
    /// Job reflection data and job storage of an AnimationScriptPlayable.
    pub job: isize,
    pub job_data: isize,
    pub process_inputs: bool,
    pub normalize: bool,
    /// Per-input additive flags of a layer mixer.
    pub additive: Vec<bool>,
}

pub(crate) fn node(h: isize) -> R<Option<NodeView>> {
    let t = tables()?;
    let Some(p) = t.playables.get(&h) else { return Ok(None) };
    let ptr = |k: &str| match p.props.get(k) { Some(kinds::Prop::Ptr(v)) => *v, _ => 0 };
    let flag = |k: &str, d: bool| match p.props.get(k) { Some(kinds::Prop::Bool(b)) => *b, _ => d };
    Ok(Some(NodeView {
        kind: p.kind,
        time: p.time,
        inputs: p.inputs.clone(),
        clip: match p.props.get("clip") { Some(kinds::Prop::Obj(o)) => o.clone(), _ => None },
        job: ptr("job"),
        job_data: ptr("jobData"),
        process_inputs: flag("processInputs", true),
        normalize: flag("normalize", false),
        additive: (0..p.inputs.len()).map(|i| flag(&format!("additive:{i}"), false)).collect(),
    }))
}

/// Animation outputs of `graph` (all graphs when `None`).
pub(crate) fn animation_outputs(graph: Option<isize>) -> R<Vec<outputs::AnimationOutputView>> {
    Ok(outputs::animation_views(&*tables()?, graph))
}

/// Playing graphs that advance with game time.
pub(crate) fn playing_graphs() -> R<Vec<isize>> {
    let t = tables()?;
    let mut g: Vec<isize> = t.graphs.iter().filter(|(_, g)| g.playing && g.update_mode != 3).map(|(&h, _)| h).collect();
    g.sort_unstable();
    Ok(g)
}

/// DirectorManager forwards its seven player-loop stages separately.
/// Manual graphs receive them through explicit PlayableGraph.Evaluate.
pub(crate) fn system_stage(e: &Engine, vm: &mut Runtime, stage: u8) -> R<()> {
    if !e.since(2023, 2) { return Ok(()); }
    if stage > 6 { return Err(host("invalid PlayableSystemStage")); }
    let graphs = playing_graphs()?;
    outputs::data::systems::dispatch(e, vm, &graphs, stage..stage + 1)
}

/// Playing graphs in game-time mode advance with the frame.
pub(crate) fn frame(e: &Engine, vm: &mut Runtime) -> R<()> {
    let delta = f64::from(e.clock()?.delta);
    if e.unity_version.starts_with("5.") {legacy::frame(e, vm, delta)?;}
    let mut t = tables()?;
    let graphs: Vec<isize> = t.graphs.iter().filter(|(_, g)| g.playing && g.update_mode == 1).map(|(&h, _)| h).collect();
    for &g in &graphs {
        advance(&mut t, g, delta);
    }
    drop(t);
    // This entry is the DirectorUpdateAnimationBegin tick.
    system_stage(e, vm, 3)
}

// SetScriptInstance is the first point at which the managed behaviour and
// the live handle are both available. OnPlayableCreate can immediately add
// inputs to the same graph, so never enter managed code under the table lock.
fn notify_create(e: &Engine, vm: &mut Runtime, script: Value, handle: &Value) -> R<()> {
    let layout = e.layouts.get(vm, "UnityEngine.Playables.Playable")?;
    let mut ty = vm.runtime_type(&script)?;
    let mut target = None;
    for _ in 0..64 {
        if ty.is_builtin() { break; }
        let asm = vm.assembly(ty.assembly)?;
        let def = asm.type_def(ty.token)?;
        let parent = def.extends;
        let mut candidates = Vec::new();
        for &token in &def.methods {
            let method = asm.method(token)?;
            if method.signature.has_this && method.signature.generic_arity == 0
                && matches!(method.name.as_str(), "OnPlayableCreate" | "UnityEngine.Playables.IPlayableBehaviour.OnPlayableCreate")
                && let [arg] = method.signature.params.as_slice()
            {
                candidates.push((token, arg.clone()));
            }
        }
        for (token, param) in candidates {
            if vm.signature_type(ty.assembly, &param, &ty.generic_args, &[])? == layout.ty {
                let mut method = crysirror_dotnet::clr::MethodHandle::new(ty.assembly, token);
                method.type_args = ty.generic_args.clone().into();
                target = Some(method);
                break;
            }
        }
        if target.is_some() { break; }
        let Some(parent) = parent else { break };
        ty = vm.resolve_type(ty.assembly, parent, &ty.generic_args, &[])?;
    }
    let Some(target) = target else { return Ok(()) };
    let Value::ByRef(slot) = handle else { return Err(host("expected PlayableHandle reference")) };
    let Value::Struct(mut playable) = vm.default_value(&layout.ty)? else {
        return Err(host("invalid Playable layout"));
    };
    let [field] = layout.fields.as_slice() else { return Err(host("expected Playable handle field")) };
    playable.fields.insert(field.clone(), vm.read_byref(slot)?);
    vm.invoke(target, &[script, Value::Struct(playable)])?;
    Ok(())
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    // ---- PlayableGraph ----
    on(vm, e, GRAPH, &["Create_Injected"], 2, true, |_, vm, a| {
        let name = if a[0].is_null() { String::new() } else { crate::native::text(vm, &a[0])? };
        let h = { let mut t = tables()?; t.next += 1; let h = t.next; t.graphs.insert(h, Graph { name, update_mode: 1, ..Default::default() }); h };
        put_handle(vm, &a[1], h)?;
        Ok(None)
    });
    on(vm, e, GRAPH, &["Create_Injected"], 1, true, |_, vm, a| {
        let h = { let mut t = tables()?; t.next += 1; let h = t.next; t.graphs.insert(h, Graph { update_mode: 1, ..Default::default() }); h };
        put_handle(vm, &a[0], h)?;
        Ok(None)
    });
    on(vm, e, GRAPH, &["Destroy_Injected"], 1, true, |_, vm, a| {
        let h = handle(vm, &a[0])?;
        let mut t = tables()?;
        t.drop_graph(h);
        Ok(None)
    });
    on(vm, e, GRAPH, &["IsValid_Injected"], 1, true, |_, vm, a| Ok(boolean(tables()?.graphs.contains_key(&handle(vm, &a[0])?))));
    on(vm, e, GRAPH, &["IsPlaying_Injected"], 1, true, |_, vm, a| Ok(boolean(tables()?.graphs.get(&handle(vm, &a[0])?).is_some_and(|g| g.playing))));
    on(vm, e, GRAPH, &["IsDone_Injected"], 1, true, |_, vm, a| {
        let h = handle(vm, &a[0])?;
        let t = tables()?;
        let done = t.graphs.get(&h).is_none_or(|g| g.playables.iter().all(|p| t.playables.get(p).is_none_or(|p| p.done)));
        Ok(boolean(done))
    });
    for (name, playing) in [("Play_Injected", true), ("Stop_Injected", false)] {
        on(vm, e, GRAPH, &[name], 1, true, move |_, vm, a| {
            let h = handle(vm, &a[0])?;
            let mut t = tables()?;
            let ids = t.graphs.get_mut(&h).map(|g| { g.playing = playing; g.playables.clone() }).unwrap_or_default();
            for id in ids {
                if let Some(p) = t.playables.get_mut(&id) {
                    p.playing = playing;
                    if !playing && let Some(a) = &mut p.audio { a.seek(p.time); }
                }
            }
            Ok(None)
        });
    }
    on(vm, e, GRAPH, &["Evaluate_Injected"], 2, true, |e, vm, a| {
        let h = handle(vm, &a[0])?;
        let delta = f32_arg(&a[1])?;
        advance(&mut *tables()?, h, f64::from(delta));
        outputs::data::systems::dispatch(e, vm, &[h], 0..4)?;
        super::animation::stream::evaluate(e, vm, Some(h), delta)?;
        outputs::data::systems::dispatch(e, vm, &[h], 4..7)?;
        Ok(None)
    });
    on(vm, e, GRAPH, &["GetTimeUpdateMode_Injected"], 1, true, |_, vm, a| Ok(Some(Value::I32(tables()?.graphs.get(&handle(vm, &a[0])?).map_or(1, |g| g.update_mode)))));
    on(vm, e, GRAPH, &["SetTimeUpdateMode_Injected"], 2, true, |_, vm, a| {
        let (h, m) = (handle(vm, &a[0])?, a[1].as_i32()?);
        if let Some(g) = tables()?.graphs.get_mut(&h) { g.update_mode = m; }
        Ok(None)
    });
    on(vm, e, GRAPH, &["GetResolver_Injected"], 1, true, |_, vm, a| {
        let h = handle(vm, &a[0])?;
        Ok(Some(tables()?.graphs.get(&h).and_then(|g| g.resolver.as_ref()).map_or(Value::Null, |r| Value::Object(r.object()))))
    });
    on(vm, e, GRAPH, &["SetResolver_Injected"], 2, true, |_, vm, a| {
        let h = handle(vm, &a[0])?;
        let root = match &a[1] { Value::Object(o) => Some(Arc::new(vm.root(*o)?)), _ => None };
        if let Some(g) = tables()?.graphs.get_mut(&h) { g.resolver = root; }
        Ok(None)
    });
    on(vm, e, GRAPH, &["CreatePlayableHandle_Injected"], 2, true, |_, vm, a| {
        let g = handle(vm, &a[0])?;
        let h = create_playable(g)?;
        put_handle(vm, &a[1], h)?;
        Ok(None)
    });
    for (name, recursive) in [("DestroyPlayableInternal_Injected",false), ("DestroySubgraphInternal_Injected",true)] {
        on(vm, e, GRAPH, &[name], 2, true, move |_, vm, a| {
            let (graph, id) = (handle(vm, &a[0])?, handle(vm, &a[1])?);
            tables()?.remove_nodes(graph, id, recursive)?;
            Ok(None)
        });
    }
    on(vm, e, GRAPH, &["ConnectInternal_Injected"], 5, true, |_, vm, a| {
        let (g, source, dest) = (handle(vm, &a[0])?, handle(vm, &a[1])?, handle(vm, &a[3])?);
        Ok(boolean(tables()?.connect(g, source, a[2].as_i32()?, dest, a[4].as_i32()?)))
    });
    on(vm, e, GRAPH, &["DisconnectInternal_Injected"], 3, true, |_, vm, a| {
        let (g, h) = (handle(vm, &a[0])?, handle(vm, &a[1])?);
        let i = usize::try_from(a[2].as_i32()?).map_err(|_| host("negative playable input"))?;
        let mut t = tables()?;
        if t.playables.get(&h).is_none_or(|p| p.graph != g) {return Err(host("foreign playable"));}
        t.disconnect(h, i);
        Ok(None)
    });
    on(vm, e, GRAPH, &["GetPlayableCount_Injected"], 1, true, |_, vm, a| Ok(Some(Value::I32(tables()?.graphs.get(&handle(vm, &a[0])?).map_or(0, |g| g.playables.len() as i32)))));
    fn roots(t: &Tables, g: isize) -> Vec<isize> {
        t.graphs.get(&g).map(|g| g.playables.iter().copied().filter(|p| t.playables.get(p).is_some_and(|p| p.outputs.iter().all(|&o| o == 0))).collect()).unwrap_or_default()
    }
    on(vm, e, GRAPH, &["GetRootPlayableCount_Injected"], 1, true, |_, vm, a| {
        let g = handle(vm, &a[0])?;
        Ok(Some(Value::I32(roots(&*tables()?, g).len() as i32)))
    });
    on(vm, e, GRAPH, &["GetRootPlayableInternal_Injected"], 3, true, |_, vm, a| {
        let (g, i) = (handle(vm, &a[0])?, a[1].as_i32()?.max(0) as usize);
        let h = roots(&*tables()?, g).get(i).copied().unwrap_or(0);
        put_handle(vm, &a[2], h)?;
        Ok(None)
    });
    on(vm, e, GRAPH, &["CreateScriptOutputInternal_Injected"], 3, true, |_, vm, a| {
        let g = handle(vm, &a[0])?;
        let name = if a[1].is_null() { String::new() } else { crate::native::text(vm, &a[1])? };
        let Some(h) = outputs::create(g, name, outputs::OutputKind::Script)? else { return Ok(boolean(false)) };
        put_handle(vm, &a[2], h)?;
        Ok(boolean(true))
    });
    on(vm, e, GRAPH, &["GetOutputCount_Injected"], 1, true, |_, vm, a| Ok(Some(Value::I32(tables()?.graphs.get(&handle(vm, &a[0])?).map_or(0, |g| g.outputs.len() as i32)))));
    on(vm, e, GRAPH, &["GetOutputInternal_Injected"], 3, true, |_, vm, a| {
        let (g, i) = (handle(vm, &a[0])?, a[1].as_i32()?.max(0) as usize);
        let h = tables()?.graphs.get(&g).and_then(|g| g.outputs.get(i)).map(|o| o.0);
        put_handle(vm, &a[2], h.unwrap_or(0))?;
        Ok(boolean(h.is_some()))
    });
    on(vm, e, GRAPH, &["DestroyOutputInternal_Injected"], 2, true, |_, vm, a| {
        let (g, h) = (handle(vm, &a[0])?, handle(vm, &a[1])?);
        outputs::destroy(g, h)?;
        Ok(None)
    });
    on(vm, e, GRAPH, &["GetOutputCountByTypeInternal_Injected"], 2, true, |_, vm, a| {
        let g = handle(vm, &a[0])?;
        let kind = outputs::kind_of_type(vm, &a[1])?;
        Ok(Some(Value::I32(outputs::of_kind(g, kind)?.len() as i32)))
    });
    on(vm, e, GRAPH, &["GetOutputByTypeInternal_Injected"], 4, true, |_, vm, a| {
        let (g, i) = (handle(vm, &a[0])?, a[2].as_i32()?.max(0) as usize);
        let kind = outputs::kind_of_type(vm, &a[1])?;
        let h = outputs::of_kind(g, kind)?.get(i).copied();
        put_handle(vm, &a[3], h.unwrap_or(0))?;
        Ok(boolean(h.is_some()))
    });
    outputs::install(vm, e);
    kinds::install(vm, e);

    // ---- PlayableHandle ----
    on(vm, e, HANDLE, &["IsValid_Injected"], 1, true, |_, vm, a| Ok(boolean(tables()?.playables.contains_key(&handle(vm, &a[0])?))));
    on(vm, e, HANDLE, &["IsNull_Injected"], 1, true, |_, vm, a| Ok(boolean(handle(vm, &a[0])? == 0)));
    on(vm, e, HANDLE, &["CanChangeInputs_Injected", "CanSetWeights_Injected", "CanDestroy_Injected"], 1, true, |_, vm, a| Ok(boolean(tables()?.playables.contains_key(&handle(vm, &a[0])?))));
    on(vm, e, HANDLE, &["GetGraph_Injected"], 2, true, |_, vm, a| {
        let g = playable(vm, &a[0], |p| p.graph)?;
        put_handle(vm, &a[1], g)?;
        Ok(None)
    });
    on(vm, e, HANDLE, &["GetInputCount_Injected"], 1, true, |_, vm, a| Ok(Some(Value::I32(playable(vm, &a[0], |p| p.inputs.len() as i32)?))));
    on(vm, e, HANDLE, &["SetInputCount_Injected"], 2, true, |_, vm, a| { tables()?.resize_ports(handle(vm, &a[0])?, a[1].as_i32()?, true)?; Ok(None) });
    on(vm, e, HANDLE, &["GetOutputCount_Injected"], 1, true, |_, vm, a| Ok(Some(Value::I32(playable(vm, &a[0], |p| p.outputs.len() as i32)?))));
    on(vm, e, HANDLE, &["SetOutputCount_Injected"], 2, true, |_, vm, a| { tables()?.resize_ports(handle(vm, &a[0])?, a[1].as_i32()?, false)?; Ok(None) });
    edges::install(vm, e);
    on(vm, e, HANDLE, &["GetInputHandle_Injected"], 3, true, |_, vm, a| {
        let i = a[1].as_i32()?.max(0) as usize;
        let h = playable(vm, &a[0], |p| p.inputs.get(i).map_or(0, |x| x.0))?;
        put_handle(vm, &a[2], h)?;
        Ok(None)
    });
    on(vm, e, HANDLE, &["GetOutputHandle_Injected"], 3, true, |_, vm, a| {
        let i = a[1].as_i32()?.max(0) as usize;
        let h = playable(vm, &a[0], |p| p.outputs.get(i).copied().unwrap_or(0))?;
        put_handle(vm, &a[2], h)?;
        Ok(None)
    });
    on(vm, e, HANDLE, &["GetInputWeightFromIndex_Injected"], 2, true, |_, vm, a| {
        let i = a[1].as_i32()?.max(0) as usize;
        Ok(Some(Value::F32(playable(vm, &a[0], |p| p.inputs.get(i).map_or(0.0, |x| x.1))?)))
    });
    on(vm, e, HANDLE, &["SetInputWeightFromIndex_Injected"], 3, true, |_, vm, a| {
        let (i, w) = (a[1].as_i32()?.max(0) as usize, f32_arg(&a[2])?);
        playable(vm, &a[0], |p| if let Some(x) = p.inputs.get_mut(i) { x.1 = w })?;
        Ok(None)
    });
    on(vm, e, HANDLE, &["SetInputWeight_Injected"], 3, true, |_, vm, a| {
        let (input, w) = (handle(vm, &a[1])?, f32_arg(&a[2])?);
        playable(vm, &a[0], |p| for x in &mut p.inputs { if x.0 == input { x.1 = w; } })?;
        Ok(None)
    });
    for (name, which) in [("GetTime_Injected", 0), ("GetPreviousTime_Injected", 1), ("GetDuration_Injected", 2), ("GetSpeed_Injected", 3), ("GetDelay_Injected", 4)] {
        on(vm, e, HANDLE, &[name], 1, true, move |_, vm, a| {
            Ok(Some(Value::F64(playable(vm, &a[0], |p| [p.time, p.previous, p.duration, p.speed, p.delay][which])?)))
        });
    }
    for (name, which) in [("SetTime_Injected", 0), ("SetDuration_Injected", 2), ("SetSpeed_Injected", 3), ("SetDelay_Injected", 4)] {
        on(vm, e, HANDLE, &[name], 2, true, move |_, vm, a| {
            let v = match a[1] { Value::F64(v) => v, Value::F32(v) => f64::from(v), _ => return Err(host("expected double")) };
            playable(vm, &a[0], |p| match which {
                0 => { p.previous = v; p.time = v; p.done = false; if let Some(a) = &mut p.audio { a.seek(v); } }
                2 => p.duration = v,
                3 => p.speed = v,
                _ => p.delay = v,
            })?;
            Ok(None)
        });
    }
    on(vm, e, HANDLE, &["GetLeadTime_Injected"], 1, true, |_, vm, a| Ok(Some(Value::F32(playable(vm, &a[0], |p| p.lead)?))));
    on(vm, e, HANDLE, &["SetLeadTime_Injected"], 2, true, |_, vm, a| { let v = f32_arg(&a[1])?; playable(vm, &a[0], |p| p.lead = v)?; Ok(None) });
    on(vm, e, HANDLE, &["IsDone_Injected"], 1, true, |_, vm, a| Ok(boolean(playable(vm, &a[0], |p| p.done)?)));
    on(vm, e, HANDLE, &["SetDone_Injected"], 2, true, |_, vm, a| { let v = bool_arg(&a[1])?; playable(vm, &a[0], |p| p.done = v)?; Ok(None) });
    on(vm, e, HANDLE, &["IsDelayed_Injected"], 1, true, |_, vm, a| Ok(boolean(playable(vm, &a[0], |p| p.delay > 0.0)?)));
    on(vm, e, HANDLE, &["GetPlayState_Injected"], 1, true, |_, vm, a| Ok(Some(Value::I32(playable(vm, &a[0], |p| if p.playing { 1 } else { 0 })?))));
    on(vm, e, HANDLE, &["Play_Injected"], 1, true, |_, vm, a| { playable(vm, &a[0], |p| p.playing = true)?; Ok(None) });
    on(vm, e, HANDLE, &["Pause_Injected"], 1, true, |_, vm, a| { playable(vm, &a[0], |p| p.playing = false)?; Ok(None) });
    on(vm, e, HANDLE, &["GetTimeWrapMode_Injected"], 1, true, |_, vm, a| Ok(Some(Value::I32(playable(vm, &a[0], |p| p.wrap)?))));
    on(vm, e, HANDLE, &["SetTimeWrapMode_Injected"], 2, true, |_, vm, a| { let v = a[1].as_i32()?; playable(vm, &a[0], |p| p.wrap = v)?; Ok(None) });
    on(vm, e, HANDLE, &["GetTraversalMode_Injected"], 1, true, |_, vm, a| Ok(Some(Value::I32(playable(vm, &a[0], |p| p.traversal)?))));
    on(vm, e, HANDLE, &["SetTraversalMode_Injected"], 2, true, |_, vm, a| { let v = a[1].as_i32()?; playable(vm, &a[0], |p| p.traversal = v)?; Ok(None) });
    on(vm, e, HANDLE, &["GetPropagateSetTime_Injected"], 1, true, |_, vm, a| Ok(boolean(playable(vm, &a[0], |p| p.propagate)?)));
    on(vm, e, HANDLE, &["SetPropagateSetTime_Injected"], 2, true, |_, vm, a| { let v = bool_arg(&a[1])?; playable(vm, &a[0], |p| p.propagate = v)?; Ok(None) });
    on(vm, e, HANDLE, &["GetScriptInstance_Injected"], 1, true, |_, vm, a| {
        Ok(Some(playable(vm, &a[0], |p| p.script.clone())?.map_or(Value::Null, |r| Value::Object(r.object()))))
    });
    on(vm, e, HANDLE, &["SetScriptInstance_Injected"], 2, true, |e, vm, a| {
        let root = match &a[1] { Value::Object(o) => Some(Arc::new(vm.root(*o)?)), _ => None };
        let changed = playable(vm, &a[0], |p| {
            let changed = p.script.as_ref().map(|r| r.object()) != root.as_ref().map(|r| r.object());
            p.script = root;
            changed && !p.data_payload
        })?;
        if changed && !a[1].is_null() {
            notify_create(e, vm, a[1].clone(), &a[0])?;
        }
        Ok(None)
    });
    // ScriptPlayable<T> checks that the handle's payload type is assignable to T.
    on(vm, e, HANDLE, &["GetPlayableType_Injected"], 1, true, |e, vm, a| {
        let (script, kind) = playable(vm, &a[0], |p| (p.script.clone(), p.kind))?;
        if let Some(kind) = kind {
            return kinds::kind_type(e, vm, kind).map(Some);
        }
        let ty = match script {
            Some(r) => vm.runtime_type(&Value::Object(r.object()))?,
            None => e.managed_type(vm, "UnityEngine.Playables.Playable")?,
        };
        Ok(Some(Value::Object(vm.type_object(&ty)?)))
    });
    on(vm, e, HANDLE, &["GetAdditionalPayload_Injected"], 1, true, |_, _, _| Ok(Some(Value::NativeInt(0))));
    // AnimationScriptPlayable job storage and its job struct type.
    on(vm, e, HANDLE, &["GetJobData_Injected"], 1, true, |_, vm, a| {
        Ok(Some(Value::NativeInt(playable(vm, &a[0], |p| match p.props.get("jobData") { Some(kinds::Prop::Ptr(v)) => *v, _ => 0 })?)))
    });
    on(vm, e, HANDLE, &["GetJobType_Injected"], 1, true, |e, vm, a| {
        let job = playable(vm, &a[0], |p| match p.props.get("job") { Some(kinds::Prop::Ptr(v)) => *v, _ => 0 })?;
        if job == 0 {
            return Ok(Some(Value::Null));
        }
        let ty = super::jobs::reflection_type(e, job)?;
        Ok(Some(Value::Object(vm.type_object(&ty)?)))
    });
    if e.unity_version.starts_with("5.") {
        experimental::install(vm, e);
        legacy::install(vm, e);
    }
}

#[cfg(test)]
mod script_tests;
