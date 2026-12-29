// SPDX-License-Identifier: MPL-2.0
//! Director before the public graph API. Nodes belong to a player-local
//! implicit graph. Each DirectorPlayer advances only its connected inputs.
use super::*;
mod objects;
use crysirror_dotnet::clr::value::ManagedByRef;
use std::collections::HashSet;
const NODE: &str = "UnityEngine.Experimental.Director.Playable";
const API: &str = "UnityEngine.Experimental.Director.Playables";
const PLAYER: &str = "UnityEngine.Experimental.Director.DirectorPlayer";
const CLIP: &str = "UnityEngine.Experimental.Director.AnimationClipPlayable";

#[derive(Default)]
pub(crate) struct LegacyDirector {
    graph: Option<isize>,
    objects: HashMap<isize, crysirror_dotnet::clr::heap::WeakObject>,
    unique: i32,
    players: HashMap<i32, Player>,
    auto_delete: HashSet<isize>,
}

struct Player {
    root: isize,
    time: f64,
    mode: i32,
}
impl Default for Player {
    fn default() -> Self {
        Self {
            root: 0,
            time: 0.,
            mode: 1,
        }
    }
}

impl Drop for LegacyDirector {
    fn drop(&mut self) {
        if let Some(id) = self.graph
            && let Ok(mut t) = tables()
        {
            t.drop_graph(id);
        }
    }
}

pub(super) fn handle_slot(vm: &mut Runtime, out: &Value) -> R<Value> {
    let Value::ByRef(mut r) = out.clone() else {
        return Err(host("expected a playable reference"));
    };
    for _ in 0..2 {
        let Value::Struct(s) = vm.read_byref(&r)? else {
            return Err(host("expected a playable struct"));
        };
        if !vm
            .type_name(&s.ty)?
            .starts_with("UnityEngine.Experimental.Director.")
        {
            break;
        }
        let Some(field) = vm.instance_fields(&s.ty)?.into_iter().find(|f| {
            vm.assembly(f.assembly)
                .and_then(|a| a.field(f.token))
                .is_ok_and(|x| x.name == "handle")
        }) else {
            break;
        };
        r = ManagedByRef::StructField {
            parent: Box::new(r),
            field: field.into(),
        };
    }
    Ok(Value::ByRef(r))
}

fn graph(e: &Engine) -> R<isize> {
    let mut gfx = e.gfx()?;
    if let Some(g) = gfx.early_director.graph {
        return Ok(g);
    }
    let mut t = tables()?;
    t.next += 1;
    let g = t.next;
    t.graphs.insert(
        g,
        Graph {
            update_mode: 3,
            ..Default::default()
        },
    );
    gfx.early_director.graph = Some(g);
    Ok(g)
}
fn visit(t: &mut Tables, root: isize, mut f: impl FnMut(isize, &mut Playable)) {
    let mut seen = HashSet::new();
    let mut todo = vec![root];
    while let Some(h) = todo.pop() {
        if !seen.insert(h) {
            continue;
        }
        if let Some(p) = t.playables.get_mut(&h) {
            f(h, p);
            todo.extend(p.inputs.iter().rev().map(|i| i.0).filter(|&i| i != 0));
        }
    }
}
// 5.5.6f1 Playable::PrepareFrame / SetTime / SetPlayState at
// d3320 / d37d0 / d38c0. Never retain the player or graph mutex during
// a managed override: callbacks can change the graph or destroy a node.
fn notify(e: &Engine, vm: &mut Runtime, h: isize, name: &str, value: Value) -> R<()> {
    let (owner, root) = {
        let t = tables()?;
        let Some(node) = t.playables.get(&h) else {
            return Ok(());
        };
        if let Some(root) = node.script.clone() {
            (
                "UnityEngine.Experimental.Director.CustomAnimationPlayable",
                Some(root),
            )
        } else {
            (NODE, None)
        }
    };
    let object = if let Some(root) = &root {
        Value::Object(root.object())
    } else {
        objects::lookup(e, vm, h)?
    };
    if object.is_null() {
        return Ok(());
    }
    let ty = e.managed_type(vm, owner)?;
    let base = vm.find_method(ty.assembly, owner, name, 1)?;
    let target = vm.virtual_method(base.clone(), &object)?;
    if target != base {
        vm.invoke(target, &[object, value])?;
    }
    Ok(())
}

fn seek(e: &Engine, vm: &mut Runtime, h: isize, time: f64) -> R<()> {
    let mut ids = Vec::new();
    visit(&mut *tables()?, h, |id, p| {
        p.previous = time;
        p.time = time;
        p.done = false;
        ids.push(id);
    });
    for id in ids {
        notify(e, vm, id, "OnSetTime", Value::F32(time as f32))?;
    }
    Ok(())
}

fn set_time(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let h = handle(vm, &a[0])?;
    if !playable_exists(h)? {
        return Err(kinds::invalid(h));
    }
    seek(e, vm, h, a[1].as_f64()?)?;
    Ok(None)
}

fn set_play_state(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let state = a[1].as_i32()?;
    if !(0..=1).contains(&state) {
        return Err(host("invalid play state"));
    }
    let h = handle(vm, &a[0])?;
    playable(vm, &a[0], |p| p.playing = state == 1)?;
    notify(e, vm, h, "OnSetPlayState", Value::I32(state))?;
    Ok(None)
}

pub(super) fn frame(e: &Engine, vm: &mut Runtime, dt: f64) -> R<()> {
    let clock = e.clock()?;
    let mut batch = Vec::new();
    {
        let w = e.world()?;
        let mut gfx = e.gfx()?;
        if gfx.early_director.players.is_empty() {
            return Ok(());
        }
        let mut t = tables()?;
        let director = &mut gfx.early_director;
        director.players.retain(|id, _| w.objects.contains_key(id));
        let mut order: Vec<_> = director.players.keys().copied().collect();
        order.sort_unstable();
        for id in order {
            let crate::native::world::Kind::Component(c) = &w.obj(id)?.kind else {
                continue;
            };
            if !c.enabled
                || !w.active_in_hierarchy(c.go)
                || w.go(c.go)?.scene == crate::native::loader::ASSET_SCENE
            {
                continue;
            }
            let Some(p) = director.players.get_mut(&id) else {
                continue;
            };
            if p.root == 0 || p.mode == 3 {
                continue;
            }
            let delta = if p.mode == 1 {
                dt
            } else {
                f64::from(clock.unscaled_delta)
            };
            p.time += delta;
            visit(&mut t, p.root, |h, n| {
                super::advance_node(n, delta);
                if n.script.is_some() || director.objects.contains_key(&h) {
                    batch.push((h, n.time, n.previous, n.speed));
                }
            });
        }
    }
    for (h, now, last, scale) in batch {
        let info = crate::native::bind::text::make_struct(
            e,
            vm,
            "UnityEngine.Experimental.Director.FrameData",
            &[
                ("m_UpdateId", Value::I32(clock.frame)),
                ("m_Time", Value::F64(now)),
                ("m_LastTime", Value::F64(last)),
                ("m_TimeScale", Value::F64(scale)),
            ],
        )?;
        notify(e, vm, h, "PrepareFrame", info)?;
    }
    Ok(())
}
fn player(vm: &mut Runtime, e: &Shared) {
    on(
        vm,
        e,
        PLAYER,
        &["INTERNAL_CALL_PlayStructInternal"],
        2,
        true,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let h = handle(vm, &a[1])?;
            let time = playable(vm, &a[1], |p| p.time)?;
            let mut gfx = e.gfx()?;
            let p = gfx.early_director.players.entry(id).or_default();
            p.root = h;
            p.time = time;
            Ok(None)
        },
    );
    for (name, n) in [
        ("Stop", 0),
        ("GetTime", 0),
        ("SetTime", 1),
        ("GetTimeUpdateMode", 0),
        ("SetTimeUpdateMode", 1),
    ] {
        on(vm, e, PLAYER, &[name], n, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let mut gfx = e.gfx()?;
            let p = gfx.early_director.players.entry(id).or_default();
            match name {
                "Stop" => {
                    p.root = 0;
                    p.time = 0.;
                }
                "GetTime" => return Ok(Some(Value::F64(p.time))),
                "GetTimeUpdateMode" => return Ok(Some(Value::I32(p.mode))),
                "SetTimeUpdateMode" => {
                    let m = a[1].as_i32()?;
                    if !(0..=3).contains(&m) {
                        return Err(host("invalid DirectorUpdateMode"));
                    }
                    p.mode = m;
                }
                _ => {
                    let Value::F64(time) = a[1] else {
                        return Err(host("expected double time"));
                    };
                    p.time = time;
                    let root = p.root;
                    drop(gfx);
                    seek(e, vm, root, time)?;
                }
            }
            Ok(None)
        });
    }
}

fn boxed_handle(vm: &mut Runtime, ty: &crysirror_dotnet::clr::TypeHandle, h: isize) -> R<Value> {
    let initial = vm.default_value(ty)?;
    let value = vm.box_value(initial, ty)?;
    put_handle(
        vm,
        &Value::ByRef(ManagedByRef::Boxed(value.as_object()?)),
        h,
    )?;
    Ok(value)
}

fn auto_port(ports: impl Iterator<Item = bool>, requested: i32) -> i32 {
    if requested != -1 {
        return requested;
    }
    let mut next = 0;
    for used in ports {
        if !used {
            break;
        }
        next += 1;
    }
    next
}

fn connect(e: &Engine, src: isize, dst: isize, a: &[Value]) -> R<Option<Value>> {
    let g = graph(e)?;
    let mut t = tables()?;
    let (Some(s), Some(d)) = (t.playables.get(&src), t.playables.get(&dst)) else {
        return Ok(boolean(false));
    };
    let out = auto_port(s.outputs.iter().map(|&p| p != 0), a[2].as_i32()?);
    let input = auto_port(d.inputs.iter().map(|p| p.0 != 0), a[3].as_i32()?);
    Ok(boolean(t.connect(g, src, out, dst, input)))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.unity_version.starts_with("5.2.") || e.unity_version.starts_with("5.3.") {
        player(vm, e);
        objects::install(vm, e);
        return;
    }
    if !e.unity_version.starts_with("5.4.") && !e.unity_version.starts_with("5.5.") {
        return;
    }
    player(vm, e);
    experimental::controller(vm, e);
    // Both retail functions jump to the same bare RET in 5.4 (299080)
    // and 5.5 (5321a0). The allocation tracker is development-only.
    on(
        vm,
        e,
        API,
        &["BeginIgnoreAllocationTracker", "EndIgnoreAllocationTracker"],
        0,
        true,
        |_, _, _| Ok(None),
    );
    on(vm, e, NODE, &["InternalCreate"], 1, true, |e, vm, a| {
        // DirectorManager::FinishConstruction writes the nested handle
        // before invoking the default constructor. The base ctor tests it.
        let ty =
            vm.type_of_object(&a[0])?
                .ok_or_else(|| crysirror_dotnet::clr::Error::Managed {
                    type_name: "System.ArgumentNullException".into(),
                    message: "type".into(),
                    stack_trace: vec![],
                })?;
        let ctor = vm.find_method(ty.assembly, &vm.type_name(&ty)?, ".ctor", 0)?;
        let field = vm
            .instance_fields(&ty)?
            .into_iter()
            .find(|f| {
                vm.assembly(f.assembly)
                    .and_then(|a| a.field(f.token))
                    .is_ok_and(|x| x.name == "handle")
            })
            .ok_or_else(|| host("missing CustomAnimationPlayable.handle"))?;
        let obj = vm.new_object(&ty)?;
        let root = Arc::new(vm.root(obj)?);
        let graph = graph(e)?;
        let h = create_playable(graph)?;
        tables()?
            .playables
            .get_mut(&h)
            .ok_or_else(|| kinds::invalid(h))?
            .script = Some(root);
        let slot = Value::ByRef(ManagedByRef::Field { object: obj, field: field.into() });
        if let Err(error) =
            put_handle(vm, &slot, h).and_then(|_| vm.invoke(ctor, &[Value::Object(obj)]))
        {
            if playable_exists(h)? {
                tables()?.remove_nodes(graph, h, false)?;
            }
            return Err(error);
        }
        Ok(Some(Value::Object(obj)))
    });
    for (name, n) in [
        ("GetInputCount", 1),
        ("GetOutputCount", 1),
        ("CanSetWeights", 1),
        ("CanChangeInputs", 1),
        ("CanDestroy", 1),
        ("GetDuration", 1),
        ("SetDuration", 2),
        ("GetTime", 1),
        ("IsValid", 1),
        ("GetPlayState", 1),
        ("SetInputWeightFromIndex", 3),
        ("SetInputWeight", 3),
        ("GetInput", 3),
        ("GetOutput", 3),
        ("GetInputWeight", 2),
    ] {
        let dest = match name {
            "GetInput" => "GetInputHandle",
            "GetOutput" => "GetOutputHandle",
            "GetInputWeight" => "GetInputWeightFromIndex",
            _ => name,
        };
        experimental::forward(
            vm,
            e,
            NODE,
            &format!("INTERNAL_CALL_{name}Internal"),
            n,
            HANDLE,
            &format!("{dest}_Injected"),
        );
    }
    on(
        vm,
        e,
        NODE,
        &["INTERNAL_CALL_SetPlayStateInternal"],
        2,
        true,
        set_play_state,
    );
    on(
        vm,
        e,
        NODE,
        &["INTERNAL_CALL_SetTimeInternal"],
        2,
        true,
        set_time,
    );
    for (kind, n) in [
        ("GenericMixerPlayable", 1),
        ("AnimationMixerPlayable", 1),
        ("AnimationLayerMixerPlayable", 1),
        ("AnimationOffsetPlayable", 1),
        ("AnimationClipPlayable", 2),
        ("AnimatorControllerPlayable", 2),
    ] {
        let owner = format!("UnityEngine.Experimental.Director.{kind}");
        let new = format!("UnityEngine.Animations.{kind}");
        if n == 2 {
            if let Some(create) = vm.named_callback(&new, "CreateHandleInternal_Injected", 3, true)
            {
                on(
                    vm,
                    e,
                    &owner,
                    &["InternalCreate"],
                    2,
                    true,
                    move |e, vm, a| {
                        let ty = e.managed_type(vm, NODE)?;
                        let boxed = boxed_handle(vm, &ty, graph(e)?)?.as_object()?;
                        let _guard = vm.root(boxed)?;
                        create(
                            vm,
                            &[
                                Value::ByRef(ManagedByRef::Boxed(boxed)),
                                a[0].clone(),
                                a[1].clone(),
                            ],
                        )?;
                        Ok(None)
                    },
                );
            }
        } else {
            on(
                vm,
                e,
                &owner,
                &["InternalCreate"],
                1,
                true,
                move |e, vm, a| {
                    let h = create_playable(graph(e)?)?;
                    let ty = match kind {
                        "GenericMixerPlayable" => {
                            "UnityEngine.Experimental.Director.GenericMixerPlayable"
                        }
                        "AnimationMixerPlayable" => "UnityEngine.Animations.AnimationMixerPlayable",
                        "AnimationLayerMixerPlayable" => {
                            "UnityEngine.Animations.AnimationLayerMixerPlayable"
                        }
                        _ => "UnityEngine.Animations.AnimationOffsetPlayable",
                    };
                    tables()?
                        .playables
                        .get_mut(&h)
                        .ok_or_else(|| kinds::invalid(h))?
                        .kind = Some(ty);
                    put_handle(vm, &a[0], h)?;
                    Ok(None)
                },
            );
        }
    }
    for name in ["GetPosition", "SetPosition", "GetRotation", "SetRotation"] {
        experimental::forward(
            vm,
            e,
            "UnityEngine.Experimental.Director.AnimationOffsetPlayable",
            &format!("INTERNAL_CALL_{name}"),
            2,
            "UnityEngine.Animations.AnimationOffsetPlayable",
            &format!("{name}Internal_Injected"),
        );
    }
    for (name, n) in [
        ("GetAnimationClip", 1),
        ("GetApplyFootIK", 1),
        ("SetApplyFootIK", 2),
        ("GetRemoveStartOffset", 1),
        ("SetRemoveStartOffset", 2),
    ] {
        experimental::forward(
            vm,
            e,
            CLIP,
            name,
            n,
            "UnityEngine.Animations.AnimationClipPlayable",
            &format!("{name}Internal"),
        );
    }
    on(vm, e, CLIP, &["GetSpeed"], 1, true, |_, vm, a| {
        Ok(Some(Value::F32(playable(vm, &a[0], |p| p.speed as f32)?)))
    });
    on(vm, e, CLIP, &["SetSpeed"], 2, true, |_, vm, a| {
        let f = f32_arg(&a[1])?;
        playable(vm, &a[0], |p| p.speed = f64::from(f))?;
        Ok(None)
    });
    on(
        vm,
        e,
        API,
        &["INTERNAL_CALL_InternalDestroy"],
        1,
        true,
        |e, vm, a| {
            let h = handle(vm, &a[0])?;
            let g = graph(e)?;
            tables()?.remove_nodes(g, h, false)?;
            e.gfx()?.early_director.auto_delete.remove(&h);
            Ok(None)
        },
    );
    on(
        vm,
        e,
        API,
        &["INTERNAL_CALL_ConnectInternal"],
        4,
        true,
        |e, vm, a| connect(e, handle(vm, &a[0])?, handle(vm, &a[1])?, a),
    );
    on(
        vm,
        e,
        API,
        &["INTERNAL_CALL_SetPlayableDeleteOnDisconnect"],
        2,
        true,
        |e, vm, a| {
            let h = handle(vm, &a[0])?;
            let mut gfx = e.gfx()?;
            if bool_arg(&a[1])? {
                gfx.early_director.auto_delete.insert(h);
            } else {
                gfx.early_director.auto_delete.remove(&h);
            }
            Ok(None)
        },
    );
    on(
        vm,
        e,
        API,
        &["INTERNAL_CALL_DisconnectInternal"],
        2,
        true,
        |e, vm, a| {
            let h = handle(vm, &a[0])?;
            let i = a[1].as_i32()? as usize;
            let g = graph(e)?;
            let mut gfx = e.gfx()?;
            let mut t = tables()?;
            let src = t
                .playables
                .get(&h)
                .and_then(|p| p.inputs.get(i))
                .map_or(0, |x| x.0);
            t.disconnect(h, i);
            if t.playables
                .get(&src)
                .is_some_and(|p| p.outputs.iter().all(|&x| x == 0))
                && gfx.early_director.auto_delete.remove(&src)
            {
                t.remove_nodes(g, src, false)?;
            }
            Ok(None)
        },
    );
    for (name, n) in [("GetTypeOfInternal", 2), ("CastToInternal", 3)] {
        on(vm, e, API, &[name], n, true, move |e, vm, a| {
            let h = a[n - 2].as_native_int()?;
            let Some(kind) = tables()?.playables.get(&h).map(|p| p.kind) else {
                return Ok(Some(Value::Null));
            };
            if a[n - 1].as_i32()? != 1 {
                return Ok(Some(Value::Null));
            }
            let short = kind
                .and_then(|s| s.rsplit('.').next())
                .unwrap_or("Playable");
            let full = format!("UnityEngine.Experimental.Director.{short}");
            if n == 2 {
                let ty = e.managed_type(vm, &full)?;
                return Ok(Some(Value::Object(vm.type_object(&ty)?)));
            }
            let ty = vm
                .type_of_object(&a[0])?
                .ok_or_else(|| host("expected a playable type"))?;
            let target = vm.type_name(&ty)?;
            if target != NODE
                && target != full
                && !(target == "UnityEngine.Experimental.Director.AnimationPlayable"
                    && short.starts_with("Animat"))
            {
                return Ok(Some(Value::Null));
            }
            Ok(Some(boxed_handle(vm, &ty, h)?))
        });
    }
}
