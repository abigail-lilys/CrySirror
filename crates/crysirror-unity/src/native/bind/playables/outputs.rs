// SPDX-License-Identifier: MPL-2.0
//! PlayableOutputHandle and the typed output constructors (script,
//! animation, audio, texture).
//!
//! Outputs record their source playable and port, weight, reference and
//! user objects, kind-specific target, and notification receivers.
//! `PushNotification` calls each receiver's `INotificationReceiver.OnNotify`
//! immediately. Outputs are bookkeeping only: graph outputs do not drive
//! their Animator, AudioSource or RenderTexture targets (see the module
//! notes in `playables.rs`).
use super::{GRAPH, handle, put_handle, tables};
use crate::native::bind::on;
use crate::native::math::{bool_arg, boolean, f32_arg};
use crate::native::{Engine, R, Shared, host};
use crysirror_dotnet::clr::heap::RootedObject;
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value};
use std::sync::Arc;

#[path = "data_output.rs"]
pub(super) mod data;

const OUTPUT: &str = "UnityEngine.Playables.PlayableOutputHandle";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum OutputKind {
    Script,
    Animation,
    Audio,
    Texture,
    Data,
}

impl OutputKind {
    fn type_name(self) -> &'static str {
        match self {
            Self::Data => data::TYPE,
            Self::Script => "UnityEngine.Playables.ScriptPlayableOutput",
            Self::Animation => "UnityEngine.Animations.AnimationPlayableOutput",
            Self::Audio => "UnityEngine.Audio.AudioPlayableOutput",
            Self::Texture => "UnityEngine.Experimental.Playables.TexturePlayableOutput",
        }
    }
}

pub(super) struct Output {
    graph: isize,
    pub(super) kind: OutputKind,
    pub(super) source: isize,
    source_port: i32,
    pub(super) weight: f32,
    reference: Option<Arc<RootedObject>>,
    user_data: Option<Arc<RootedObject>>,
    pub(super) target: Option<Arc<RootedObject>>,
    receivers: Vec<Arc<RootedObject>>,
    evaluate_on_seek: bool,
    sorting_order: i32,
    stream_source: i32,
    data: Option<Box<data::State>>,
}

/// An AnimationPlayableOutput as the animation evaluator sees it.
pub(crate) struct AnimationOutputView {
    pub source: isize,
    pub port: i32,
    pub weight: f32,
    pub target: Option<Arc<RootedObject>>,
}

pub(super) fn animation_views(t: &super::Tables, graph: Option<isize>) -> Vec<AnimationOutputView> {
    let mut ids: Vec<isize> = t.outputs.iter().filter(|(_, o)| o.kind == OutputKind::Animation && graph.is_none_or(|g| g == o.graph)).map(|(&h, _)| h).collect();
    ids.sort_unstable();
    ids.iter()
        .filter_map(|h| t.outputs.get(h))
        .map(|o| AnimationOutputView { source: o.source, port: o.source_port, weight: o.weight, target: o.target.clone() })
        .collect()
}

pub(super) fn create(graph: isize, name: String, kind: OutputKind) -> R<Option<isize>> {
    let mut t = tables()?;
    if !t.graphs.contains_key(&graph) {
        return Ok(None);
    }
    t.next += 1;
    let h = t.next;
    if let Some(g) = t.graphs.get_mut(&graph) {
        g.outputs.push((h, name));
    }
    t.outputs.insert(h, Output {
        graph, kind, source: 0, source_port: 0, weight: 1.0, reference: None, user_data: None, target: None,
        receivers: Vec::new(), evaluate_on_seek: true, sorting_order: 0, stream_source: 0, data: None,
    });
    Ok(Some(h))
}

pub(super) fn destroy(graph: isize, h: isize) -> R<()> {
    let mut t = tables()?;
    if let Some(g) = t.graphs.get_mut(&graph) {
        g.outputs.retain(|o| o.0 != h);
    }
    if t.outputs.get(&h).is_some_and(|o| o.graph == graph) { t.outputs.remove(&h); }
    Ok(())
}

/// Outputs of `graph` of `kind` (all outputs when `kind` is None), in
/// creation order.
pub(super) fn of_kind(graph: isize, kind: Option<OutputKind>) -> R<Vec<isize>> {
    let t = tables()?;
    let Some(g) = t.graphs.get(&graph) else { return Ok(Vec::new()) };
    Ok(g.outputs.iter().map(|o| o.0).filter(|h| kind.is_none() || t.outputs.get(h).map(|o| o.kind) == kind).collect())
}

/// The output kind a `System.Type` names (None for PlayableOutput itself).
pub(super) fn kind_of_type(vm: &Runtime, ty: &Value) -> R<Option<OutputKind>> {
    let Some(ty) = vm.type_of_object(ty)? else { return Err(host("output type is not a System.Type")) };
    let name = vm.type_name(&ty)?;
    if name == "UnityEngine.Playables.PlayableOutput" {
        return Ok(None);
    }
    [OutputKind::Script, OutputKind::Animation, OutputKind::Audio, OutputKind::Texture, OutputKind::Data]
        .into_iter()
        .find(|k| k.type_name() == name)
        .map(Some)
        .ok_or_else(|| host(format!("unknown playable output type {name}")))
}

fn output<T>(vm: &Runtime, v: &Value, f: impl FnOnce(&mut Output) -> T) -> R<T> {
    let h = handle(vm, v)?;
    let mut t = tables()?;
    let o = t.outputs.get_mut(&h).ok_or_else(|| host("invalid PlayableOutputHandle"))?;
    Ok(f(o))
}

fn root(vm: &mut Runtime, v: &Value) -> R<Option<Arc<RootedObject>>> {
    Ok(match v {
        Value::Object(o) => Some(Arc::new(vm.root(*o)?)),
        _ => None,
    })
}

fn rooted(r: &Option<Arc<RootedObject>>) -> Value {
    r.as_ref().map_or(Value::Null, |r| Value::Object(r.object()))
}

/// A struct of `ty` with the named fields set.
fn make(vm: &mut Runtime, ty: &TypeHandle, values: &[(&str, Value)]) -> R<Value> {
    let Value::Struct(mut rec) = vm.default_value(ty)? else { return Err(host("expected a struct type")) };
    let fields: Vec<_> = rec.fields.iter().map(|(f, _)| f.clone()).collect();
    for f in fields {
        let name = vm.assembly(f.assembly)?.field(f.token)?.name.clone();
        if let Some((_, v)) = values.iter().find(|(n, _)| *n == name) {
            rec.fields.insert(f, v.clone());
        }
    }
    Ok(Value::Struct(rec))
}

fn create_typed(vm: &mut Runtime, a: &[Value], kind: OutputKind) -> R<Option<Value>> {
    let g = handle(vm, &a[0])?;
    let name = if a[1].is_null() { String::new() } else { crate::native::text(vm, &a[1])? };
    let Some(h) = create(g, name, kind)? else { return Ok(boolean(false)) };
    put_handle(vm, &a[2], h)?;
    Ok(boolean(true))
}

fn notify(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<()> {
    let receivers: Vec<Value> = output(vm, &a[0], |o| o.receivers.iter().map(|r| Value::Object(r.object())).collect())?;
    if receivers.is_empty() {
        return Ok(());
    }
    let origin = crate::native::math::deref(vm, &a[1])?;
    let playable_ty = e.managed_type(vm, "UnityEngine.Playables.Playable")?;
    let playable = make(vm, &playable_ty, &[("m_Handle", origin)])?;
    let iface = e.managed_type(vm, "UnityEngine.Playables.INotificationReceiver")?;
    let method = vm.find_method(iface.assembly, "UnityEngine.Playables.INotificationReceiver", "OnNotify", 3)?;
    for r in receivers {
        let m = vm.virtual_method(method.clone(), &r)?;
        let args = [r.clone(), playable.clone(), a[2].clone(), a[3].clone()];
        crate::native::lifecycle::guarded(e, vm, "INotificationReceiver.OnNotify", |vm| vm.invoke(m, &args))?;
    }
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    data::install(vm, e);
    // ---- creation per kind ----
    on(vm, e, "UnityEngine.Animations.AnimationPlayableGraphExtensions", &["InternalCreateAnimationOutput"], 3, true, |_, vm, a| create_typed(vm, a, OutputKind::Animation));
    for owner in ["UnityEngine.Audio.AudioPlayableGraphExtensions", "UnityEngine.Playables.AudioPlayableGraphExtensions"] {
        on(vm, e, owner, &["InternalCreateAudioOutput"], 3, true, |_, vm, a| create_typed(vm, a, OutputKind::Audio));
    }
    on(vm, e, "UnityEngine.Experimental.Playables.TexturePlayableGraphExtensions", &["InternalCreateTextureOutput"], 3, true, |_, vm, a| create_typed(vm, a, OutputKind::Texture));
    const APGE: &str = "UnityEngine.Animations.AnimationPlayableGraphExtensions";
    on(vm, e, APGE, &["InternalAnimationOutputCount"], 1, true, |_, vm, a| {
        let g = handle(vm, &a[0])?;
        Ok(Some(Value::I32(of_kind(g, Some(OutputKind::Animation))?.len() as i32)))
    });
    on(vm, e, APGE, &["InternalGetAnimationOutput"], 3, true, |_, vm, a| {
        let g = handle(vm, &a[0])?;
        let h = of_kind(g, Some(OutputKind::Animation))?.get(a[1].as_i32()?.max(0) as usize).copied();
        put_handle(vm, &a[2], h.unwrap_or(0))?;
        Ok(boolean(h.is_some()))
    });
    on(vm, e, APGE, &["InternalDestroyOutput"], 2, true, |_, vm, a| {
        let (g, h) = (handle(vm, &a[0])?, handle(vm, &a[1])?);
        destroy(g, h)?;
        Ok(None)
    });
    // The graph takes the Animator's update mode: AnimatePhysics -> 0
    // (DSPClock is not used), UnscaledTime -> 2, Normal -> 1.
    on(vm, e, APGE, &["InternalSyncUpdateAndTimeMode"], 2, true, |e, vm, a| {
        let g = handle(vm, &a[0])?;
        let id = e.world()?.id(&a[1])?;
        let mode = crate::native::bind::props::get_num(e, id, "m_UpdateMode", 0.0)? as i32;
        let time_mode = if mode == 2 { 2 } else { 1 };
        if let Some(gr) = tables()?.graphs.get_mut(&g) {
            gr.update_mode = time_mode;
        }
        Ok(None)
    });

    // ---- targets ----
    for owner in ["UnityEngine.Animations.AnimationPlayableOutput", "UnityEngine.Audio.AudioPlayableOutput", "UnityEngine.Experimental.Playables.TexturePlayableOutput"] {
        on(vm, e, owner, &["InternalGetTarget"], 1, true, |_, vm, a| Ok(Some(output(vm, &a[0], |o| rooted(&o.target))?)));
        on(vm, e, owner, &["InternalSetTarget"], 2, true, |_, vm, a| {
            let r = root(vm, &a[1])?;
            output(vm, &a[0], |o| o.target = r)?;
            Ok(None)
        });
    }
    const APO: &str = "UnityEngine.Audio.AudioPlayableOutput";
    on(vm, e, APO, &["InternalGetEvaluateOnSeek"], 1, true, |_, vm, a| Ok(boolean(output(vm, &a[0], |o| o.evaluate_on_seek)?)));
    on(vm, e, APO, &["InternalSetEvaluateOnSeek"], 2, true, |_, vm, a| { let v = bool_arg(&a[1])?; output(vm, &a[0], |o| o.evaluate_on_seek = v)?; Ok(None) });
    const APOE: &str = "UnityEngine.Experimental.Animations.AnimationPlayableOutputExtensions";
    on(vm, e, APOE, &["InternalGetSortingOrder_Injected"], 1, true, |_, vm, a| Ok(Some(Value::I32(output(vm, &a[0], |o| o.sorting_order)?))));
    on(vm, e, APOE, &["InternalSetSortingOrder_Injected"], 2, true, |_, vm, a| { let v = a[1].as_i32()?; output(vm, &a[0], |o| o.sorting_order = v)?; Ok(None) });
    on(vm, e, APOE, &["InternalGetAnimationStreamSource_Injected"], 1, true, |_, vm, a| Ok(Some(Value::I32(output(vm, &a[0], |o| o.stream_source)?))));
    on(vm, e, APOE, &["InternalSetAnimationStreamSource_Injected"], 2, true, |_, vm, a| { let v = a[1].as_i32()?; output(vm, &a[0], |o| o.stream_source = v)?; Ok(None) });

    // ---- PlayableOutputHandle ----
    on(vm, e, OUTPUT, &["IsValid_Injected"], 1, true, |_, vm, a| Ok(boolean(tables()?.outputs.contains_key(&handle(vm, &a[0])?))));
    on(vm, e, OUTPUT, &["IsNull_Injected"], 1, true, |_, vm, a| Ok(boolean(handle(vm, &a[0])? == 0)));
    on(vm, e, OUTPUT, &["GetPlayableOutputType_Injected"], 1, true, |e, vm, a| {
        let kind = output(vm, &a[0], |o| o.kind)?;
        let ty = e.managed_type(vm, kind.type_name())?;
        Ok(Some(Value::Object(vm.type_object(&ty)?)))
    });
    on(vm, e, OUTPUT, &["GetReferenceObject_Injected"], 1, true, |_, vm, a| Ok(Some(output(vm, &a[0], |o| rooted(&o.reference))?)));
    on(vm, e, OUTPUT, &["SetReferenceObject_Injected"], 2, true, |_, vm, a| { let r = root(vm, &a[1])?; output(vm, &a[0], |o| o.reference = r)?; Ok(None) });
    on(vm, e, OUTPUT, &["GetUserData_Injected", "INTERNAL_CALL_GetInternalUserData"], 1, true, |_, vm, a| Ok(Some(output(vm, &a[0], |o| rooted(&o.user_data))?)));
    on(vm, e, OUTPUT, &["SetUserData_Injected", "INTERNAL_CALL_SetInternalUserData"], 2, true, |_, vm, a| { let r = root(vm, &a[1])?; output(vm, &a[0], |o| o.user_data = r)?; Ok(None) });
    on(vm, e, OUTPUT, &["GetSourcePlayable_Injected"], 2, true, |_, vm, a| {
        let h = output(vm, &a[0], |o| o.source)?;
        let h = if tables()?.playables.contains_key(&h) { h } else { 0 };
        put_handle(vm, &a[1], h)?;
        Ok(None)
    });
    on(vm, e, OUTPUT, &["SetSourcePlayable_Injected"], 2, true, |_, vm, a| {
        let h = handle(vm, &a[1])?;
        output(vm, &a[0], |o| o.source = h)?;
        Ok(None)
    });
    on(vm, e, OUTPUT, &["SetSourcePlayable_Injected"], 3, true, |_, vm, a| {
        let (h, port) = (handle(vm, &a[1])?, a[2].as_i32()?);
        let out = handle(vm, &a[0])?;
        let mut t = tables()?;
        if t.outputs.get(&out).is_some_and(|o| o.kind == OutputKind::Data) {
            data::set_source(&mut t, out, h, port)?;
        } else {
            let o = t.outputs.get_mut(&out).ok_or_else(|| host("invalid PlayableOutputHandle"))?;
            o.source = h;
            o.source_port = port;
        }
        Ok(None)
    });
    on(vm, e, OUTPUT, &["GetSourceOutputPort_Injected", "GetSourceInputPort_Injected"], 1, true, |_, vm, a| Ok(Some(Value::I32(output(vm, &a[0], |o| o.source_port)?))));
    on(vm, e, OUTPUT, &["SetSourceOutputPort_Injected", "SetSourceInputPort_Injected"], 2, true, |_, vm, a| { let p = a[1].as_i32()?; output(vm, &a[0], |o| o.source_port = p)?; Ok(None) });
    on(vm, e, OUTPUT, &["GetWeight_Injected"], 1, true, |_, vm, a| Ok(Some(Value::F32(output(vm, &a[0], |o| o.weight)?))));
    on(vm, e, OUTPUT, &["SetWeight_Injected"], 2, true, |_, vm, a| { let w = f32_arg(&a[1])?; output(vm, &a[0], |o| o.weight = w)?; Ok(None) });
    on(vm, e, OUTPUT, &["AddNotificationReceiver_Injected"], 2, true, |_, vm, a| {
        let Some(r) = root(vm, &a[1])? else { return Ok(None) };
        output(vm, &a[0], |o| if !o.receivers.iter().any(|x| x.object() == r.object()) { o.receivers.push(r) })?;
        Ok(None)
    });
    on(vm, e, OUTPUT, &["RemoveNotificationReceiver_Injected"], 2, true, |_, vm, a| {
        let Value::Object(target) = a[1] else { return Ok(None) };
        output(vm, &a[0], |o| o.receivers.retain(|x| x.object() != target))?;
        Ok(None)
    });
    on(vm, e, OUTPUT, &["GetNotificationReceivers_Injected"], 1, true, |e, vm, a| {
        let values: Vec<Value> = output(vm, &a[0], |o| o.receivers.iter().map(|r| Value::Object(r.object())).collect())?;
        let ty = e.managed_type(vm, "UnityEngine.Playables.INotificationReceiver")?;
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });
    on(vm, e, OUTPUT, &["PushNotification_Injected"], 4, true, |e, vm, a| {
        notify(e, vm, a)?;
        Ok(None)
    });
    let _ = (GRAPH, |o: &Output| o.graph);
}
