// SPDX-License-Identifier: MPL-2.0
//! MonoBehaviour messages in Unity's order: Awake and OnEnable when an
//! object becomes active, Start before its first Update, then Update,
//! coroutines resumed after Update, LateUpdate, end-of-frame coroutines and
//! deferred destruction. Guest exceptions in messages are logged and the
//! frame continues, as in the player; host capability errors propagate.
use super::{Engine, R, host, loader::Pending, world::Kind};
use crysirror_dotnet::clr::{
    Error, MethodHandle, ObjectRef, Runtime, TypeHandle, Value, heap::RootedObject,
};

pub(crate) enum Wait {
    // Frame that yielded. StartCoroutine runs immediately, even when called
    // from Update, before this frame's coroutine queue has been collected.
    Frame(i32),
    Seconds { until: f64, scaled: bool },
    EndOfFrame,
    Fixed,
    Child(u64),
    Custom(RootedObject),
}

pub(crate) struct Coroutine {
    pub id: u64,
    pub owner: i32,
    pub enumerator: RootedObject,
    pub method: Option<String>,
    pub handle: Option<RootedObject>,
    pub wait: Wait,
    pub done: bool,
}

pub(crate) struct Invoke {
    pub owner: i32,
    pub method: String,
    pub at: f64,
    pub repeat: Option<f64>,
}

pub(crate) struct Schedule {
    pub pending: Pending,
    pub coroutines: Vec<Coroutine>,
    next_coroutine: u64,
    pub invokes: Vec<Invoke>,
    pub destroy: Vec<(i32, f64)>,
}

impl Default for Schedule {
    fn default() -> Self {
        Self {
            pending: Pending::default(),
            coroutines: Vec::new(),
            next_coroutine: 1,
            invokes: Vec::new(),
            destroy: Vec::new(),
        }
    }
}

/// Deliver a message; guest exceptions are reported and swallowed.
pub(crate) fn send(engine: &Engine, vm: &mut Runtime, id: i32, name: &str) -> R<Option<Value>> {
    let (wrapper, ty) = {
        let w = engine.world()?;
        let Ok(o) = w.obj(id) else { return Ok(None) };
        (o.wrapper.object(), o.ty.clone())
    };
    let Some(method) = engine.message(vm, &ty, name)? else { return Ok(None) };
    let _update = super::bind::core::modern_object_immediate::callback_scope(engine, name);
    let _native_message_phase =
        super::bind::core::modern_component_messages::callback_phase(engine, name);
    static TRACE_SLOW: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let began = TRACE_SLOW.get_or_init(|| std::env::var_os("CRYSIRROR_UNITY_TRANSITION_REPORT")
        .is_some_and(|flag| flag == "1")).then(std::time::Instant::now);
    let result = guarded_with(
        engine,
        vm,
        |vm| format!("{}.{name}", vm.type_name(&ty).unwrap_or_default()),
        |vm| vm.invoke(method, &[Value::Object(wrapper)]),
    );
    if let Some(began) = began {
        let elapsed = began.elapsed();
        if elapsed.as_millis() >= 50 {
            let frame = engine.clock.try_lock().ok().map(|c| c.frame);
            eprintln!("Unity callback frame={frame:?} id={id} method={}.{name} elapsed_ms={}",
                vm.type_name(&ty).unwrap_or_default(), elapsed.as_millis());
        }
    }
    result
}

pub(crate) fn guarded(
    engine: &Engine,
    vm: &mut Runtime,
    what: &str,
    f: impl FnOnce(&mut Runtime) -> R<Option<Value>>,
) -> R<Option<Value>> {
    guarded_with(engine, vm, |_| what.to_owned(), f)
}

/// `guarded` with the diagnostic label built only when a report is made.
pub(crate) fn guarded_with(
    engine: &Engine,
    vm: &mut Runtime,
    what: impl FnOnce(&Runtime) -> String,
    f: impl FnOnce(&mut Runtime) -> R<Option<Value>>,
) -> R<Option<Value>> {
    match f(vm) {
        Ok(v) => Ok(v),
        Err(Error::Managed { type_name, message, stack_trace }) => {
            let what = what(vm);
            let mut text = format!("{type_name}: {message} ({what})");
            for line in stack_trace.iter().take(12) {
                text.push_str("\n  ");
                text.push_str(line);
            }
            engine.warn(text);
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

fn script_state(engine: &Engine, id: i32) -> R<Option<(bool, bool, bool, bool)>> {
    let w = engine.world()?;
    let Ok(o) = w.obj(id) else { return Ok(None) };
    let Kind::Script(s) = &o.kind else { return Ok(None) };
    let active = s.go.is_some_and(|g| w.active_in_hierarchy(g));
    Ok(Some((active, s.enabled, s.awoken, s.enable_called)))
}

fn set_script(engine: &Engine, id: i32, f: impl FnOnce(&mut super::world::Script)) -> R<()> {
    let mut w = engine.world()?;
    if let Ok(o) = w.obj_mut(id)
        && let Kind::Script(s) = &mut o.kind
    {
        f(s);
    }
    Ok(())
}

/// Unity's project script order overrides the inherited managed
/// DefaultExecutionOrder attribute. Both are per script class.
pub(crate) fn register_script_order(engine: &Engine, vm: &mut Runtime, ty: &TypeHandle, project: i32) -> R<()> {
    use crysirror_dotnet::clr::metadata::{decode_attribute_fixed, AttributeType, AttributeValueData, Constant};
    if project != 0 {
        { let mut w = engine.world()?; w.script_execution_order.insert(ty.clone(), project); w.membership += 1; w.script_generation += 1; }
        return Ok(());
    }
    if engine.world()?.script_execution_order.contains_key(ty) { return Ok(()); }
    let mut current = ty.clone();
    let mut visited = std::collections::HashSet::new();
    let mut order = 0;
    while !current.is_builtin() {
        if !visited.insert(current.clone()) { return Err(host("cyclic Unity script inheritance")); }
        let asm = vm.assembly(current.assembly)?;
        if let Some(attr) = asm.custom_attributes_for(current.token).find(|a| {
            asm.custom_attribute_type_name(a).ok().as_deref() == Some("UnityEngine.DefaultExecutionOrder")
        }) {
            let (args, _) = decode_attribute_fixed(&attr.value, &[AttributeType::I4], |_| Err(host("unexpected execution order enum")))?;
            let AttributeValueData::Scalar(Constant::I4(value)) = args[0].value else { return Err(host("invalid DefaultExecutionOrder")); };
            order = value;
            break;
        }
        let Some(base) = asm.type_def(current.token)?.extends else { break };
        current = vm.resolve_type(current.assembly, base, &current.generic_args, &[])?;
    }
    { let mut w = engine.world()?; w.script_execution_order.insert(ty.clone(), order); w.membership += 1; w.script_generation += 1; }
    Ok(())
}

fn order_callbacks(w: &super::world::World, ids: &mut [i32], awake: bool) {
    // KKS 2019.4 AwakeFromLoadQueue comparator RVA 0x9008d0 uses a signed
    // descending instance ID for ties. Update lists keep registration order.
    ids.sort_by_cached_key(|&id| {
        let order = w.objects.get(&id).and_then(|o| w.script_execution_order.get(&o.ty)).copied().unwrap_or_default();
        (order, std::cmp::Reverse(if awake { id } else { 0 }))
    });
}

/// Awake/OnEnable for newly created or loaded scripts (in order).
pub(crate) fn activate(engine: &Engine, vm: &mut Runtime, ids: &[i32]) -> R<()> {
    let mut ids = ids.to_vec();
    order_callbacks(&*engine.world()?, &mut ids, true);
    for id in ids {
        let Some((active, enabled, awoken, _)) = script_state(engine, id)? else { continue };
        if !active {
            continue;
        }
        if !awoken {
            set_script(engine, id, |s| s.awoken = true)?;
            send(engine, vm, id, "Awake")?;
        }
        let Some((active, enabled_now, _, enable_called)) = script_state(engine, id)? else { continue };
        let _ = enabled;
        if active && enabled_now && !enable_called {
            {
                let mut w = engine.world()?;
                if let Kind::Script(s) = &mut w.obj_mut(id)?.kind {
                    s.enable_called = true;
                    if !s.started {
                        w.pending_starts.insert(id);
                    }
                }
            }
            send(engine, vm, id, "OnEnable")?;
        }
    }
    Ok(())
}

/// Scripts (in creation order) of the given GameObjects.
pub(crate) fn scripts_of(engine: &Engine, gos: &[i32]) -> R<Vec<i32>> {
    let w = engine.world()?;
    let mut out = Vec::new();
    for &g in gos {
        if let Ok(go) = w.go(g) {
            for &c in &go.components {
                if matches!(w.objects.get(&c).map(|o| &o.kind), Some(Kind::Script(_))) {
                    out.push(c);
                }
            }
        }
    }
    Ok(out)
}

pub(crate) fn scriptable_loaded(engine: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    set_script(engine, id, |s| {
        s.awoken = true;
        s.enable_called = true;
    })?;
    send(engine, vm, id, "Awake")?;
    send(engine, vm, id, "OnEnable")?;
    Ok(())
}

/// Apply a change of `activeInHierarchy`/`enabled`: OnEnable or OnDisable
/// for scripts whose effective state changed (Awake first when needed).
pub(crate) fn refresh(engine: &Engine, vm: &mut Runtime, ids: &[i32]) -> R<()> {
    let mut ids = ids.to_vec();
    order_callbacks(&*engine.world()?, &mut ids, true);
    for id in ids {
        let Some((active, enabled, awoken, enable_called)) = script_state(engine, id)? else { continue };
        if active && enabled && !enable_called {
            activate(engine, vm, &[id])?;
        } else if active && !awoken {
            activate(engine, vm, &[id])?;
        } else if (!active || !enabled) && enable_called {
            set_script(engine, id, |s| s.enable_called = false)?;
            send(engine, vm, id, "OnDisable")?;
        }
    }
    Ok(())
}

pub(crate) fn all_scripts(engine: &Engine) -> R<Vec<i32>> {
    Ok(ordered_scripts(&*engine.world()?))
}

fn ordered_scripts(w: &super::world::World) -> Vec<i32> {
    let mut cache = w.callback_order.borrow_mut();
    if cache.0 != w.script_generation {
        let mut ids: Vec<_> = w.order.iter().copied()
            .filter(|id| matches!(w.objects.get(id).map(|o| &o.kind), Some(Kind::Script(s)) if s.go.is_some()))
            .collect();
        order_callbacks(w, &mut ids, false);
        *cache = (w.script_generation, ids);
    }
    // Reentrant callbacks may add or destroy components. Snapshot the IDs
    // only, then check enablement and hierarchy at actual delivery.
    cache.1.clone()
}

fn runnable(engine: &Engine, id: i32) -> R<bool> {
    Ok(matches!(script_state(engine, id)?, Some((true, true, _, true))))
}

fn pending_starts(w: &super::world::World) -> Vec<i32> {
    let mut ids: Vec<i32> = w.pending_starts
        .iter()
        .copied()
        .filter(|id| match w.objects.get(id).map(|o| &o.kind) {
            Some(Kind::Script(s)) => {
                s.enabled && s.awoken && s.enable_called && s.go.is_some_and(|g| w.active_in_hierarchy(g))
            }
            _ => false,
        })
        .collect();
    if ids.len() > 1 {
        // Ties follow registration order, including mixed file and runtime IDs.
        ids = w.order.iter().copied().filter(|id| ids.binary_search(id).is_ok()).collect();
        order_callbacks(w, &mut ids, false);
    }
    ids
}

mod legacy_start;

/// Start for scripts that became enabled since the last call.
pub(crate) fn run_starts(engine: &Engine, vm: &mut Runtime) -> R<()> {
    let legacy = legacy_start::enabled(engine, vm);
    // Scripts on inactive objects keep their pending Start until activated;
    // repeat only while Start calls enable further scripts.
    loop {
        let pending = pending_starts(&*engine.world()?);
        if pending.is_empty() {
            return Ok(());
        }
        for id in pending {
            if !runnable(engine, id)? {
                continue;
            }
            if !engine.world()?.pending_starts.remove(&id) {
                continue;
            }
            set_script(engine, id, |s| s.started = true)?;
            let begin = |vm: &mut Runtime, name: &str| -> R<()> {
                if let Some(Value::Object(result)) = send(engine, vm, id, name)? {
                    let enumerator = if legacy {
                        legacy_start::enumerator(engine, vm, result)?
                    } else {
                        // A boxed async result can carry a source and token
                        // without being an IEnumerator. Only step iterators.
                        let ty = vm.runtime_type(&Value::Object(result))?;
                        find_method(vm, &ty, &["MoveNext"])?.map(|_| result)
                    };
                    if let Some(iter) = enumerator {
                        start_coroutine(engine, vm, id, iter)?;
                    }
                }
                Ok(())
            };
            if legacy {
                begin(vm, "Main")?;
                if !runnable(engine, id)? {
                    continue;
                }
            }
            begin(vm, "Start")?;
        }
    }
}

pub(crate) fn broadcast(engine: &Engine, vm: &mut Runtime, name: &str) -> R<()> {
    let _update = super::bind::core::modern_object_immediate::update_scope(engine, name);
    for id in receivers(engine, vm, name)? {
        if receives(engine, id)? {
            send(engine, vm, id, name)?;
        }
    }
    Ok(())
}

/// Scripts whose class declares `name`, cached per world membership.
pub(crate) fn receivers(engine: &Engine, vm: &mut Runtime, name: &str) -> R<Vec<i32>> {
    // Only classes that declare the message take part; the per-call state
    // check (`receives`) still observes changes made by earlier receivers.
    let membership = engine.world()?.script_generation;
    let cached = engine
        .broadcast_cache
        .lock()
        .map_err(|_| super::host("broadcast cache"))?
        .get(name)
        .filter(|(m, _)| *m == membership)
        .map(|(_, ids)| ids.clone());
    Ok(match cached {
        Some(ids) => ids,
        None => {
            let ids = broadcast_receivers(engine, vm, name)?;
            engine
                .broadcast_cache
                .lock()
                .map_err(|_| super::host("broadcast cache"))?
                .insert(name.to_owned(), (membership, ids.clone()));
            ids
        }
    })
}

/// A started, enabled script on an active GameObject.
pub(crate) fn receives(engine: &Engine, id: i32) -> R<bool> {
    let w = engine.world()?;
    Ok(match w.objects.get(&id).map(|o| &o.kind) {
        Some(Kind::Script(s)) => s.started && s.enabled && s.enable_called && s.go.is_some_and(|g| w.active_in_hierarchy(g)),
        _ => false,
    })
}

/// Scripts in callback order whose class declares `name`.
fn broadcast_receivers(engine: &Engine, vm: &mut Runtime, name: &str) -> R<Vec<i32>> {
    let mut receivers = Vec::new();
    let mut ty_cache: Option<(TypeHandle, bool)> = None;
    for id in all_scripts(engine)? {
        let ty = {
            let w = engine.world()?;
            let Ok(o) = w.obj(id) else { continue };
            o.ty.clone()
        };
        let has = match &ty_cache {
            Some((t, has)) if *t == ty => *has,
            _ => {
                let has = engine.message(vm, &ty, name)?.is_some();
                ty_cache = Some((ty, has));
                has
            }
        };
        if has {
            receivers.push(id);
        }
    }
    Ok(receivers)
}

// ---- coroutines ----

fn find_method(vm: &mut Runtime, ty: &TypeHandle, names: &[&str]) -> R<Option<MethodHandle>> {
    let mut current = ty.clone();
    for _ in 0..64 {
        if current.is_builtin() {
            return Ok(None);
        }
        let assembly = vm.assembly(current.assembly)?;
        let def = assembly.type_def(current.token)?;
        for want in names {
            for &token in &def.methods {
                let m = assembly.method(token)?;
                if m.signature.has_this
                    && m.signature.params.is_empty()
                    && m.signature.generic_arity == 0
                    && (m.name == *want || m.name.ends_with(&format!(".{want}")))
                {
                    let mut h = MethodHandle::new(current.assembly, token);
                    h.type_args = (current.generic_args.clone()).into();
                    return Ok(Some(h));
                }
            }
        }
        let Some(base) = def.extends else { return Ok(None) };
        current = vm.resolve_type(current.assembly, base, &current.generic_args, &[])?;
    }
    Ok(None)
}

/// IEnumerator.MoveNext; then the yielded Current.
fn step(engine: &Engine, vm: &mut Runtime, e: ObjectRef) -> R<Option<Option<Value>>> {
    let ty = vm.runtime_type(&Value::Object(e))?;
    let move_next = find_method(vm, &ty, &["MoveNext"])?
        .ok_or_else(|| host(format!("{} has no MoveNext", vm.type_name(&ty).unwrap_or_default())))?;
    let what = format!("coroutine {}", vm.type_name(&ty).unwrap_or_default());
    let more = guarded(engine, vm, &what, |vm| vm.invoke(move_next, &[Value::Object(e)]))?;
    if !matches!(more, Some(Value::I32(v)) if v != 0) {
        return Ok(None);
    }
    let current = find_method(vm, &ty, &["System.Collections.IEnumerator.get_Current", "get_Current"])?;
    let Some(current) = current else { return Ok(Some(None)) };
    let v = guarded(engine, vm, &what, |vm| vm.invoke(current, &[Value::Object(e)]))?;
    Ok(Some(v))
}

pub(crate) fn start_coroutine(engine: &Engine, vm: &mut Runtime, owner: i32, e: ObjectRef) -> R<u64> {
    start_named_coroutine(engine, vm, owner, e, None)
}

pub(crate) fn start_named_coroutine(engine: &Engine, vm: &mut Runtime, owner: i32, e: ObjectRef, method: Option<String>) -> R<u64> {
    let id = {
        let mut s = engine.schedule()?;
        let id = s.next_coroutine;
        s.next_coroutine += 1;
        id
    };
    let rooted = vm.root(e)?;
    let frame = engine.clock()?.frame;
    engine.schedule()?.coroutines.push(Coroutine {
        id,
        owner,
        enumerator: rooted,
        method,
        handle: None,
        wait: Wait::Frame(frame),
        done: false,
    });
    resume(engine, vm, id)?;
    Ok(id)
}

fn wait_for(engine: &Engine, vm: &mut Runtime, owner: i32, v: Option<Value>) -> R<Wait> {
    let Some(Value::Object(o)) = v else { return Ok(Wait::Frame(engine.clock()?.frame)) };
    let ty = vm.runtime_type(&Value::Object(o))?;
    let name = vm.type_name(&ty)?;
    let clock = engine.clock()?;
    if name == "UnityEngine.WaitForSeconds" {
        let s = vm.get_field(o, "m_Seconds").ok().and_then(|v| super::math::f32_arg(&v).ok()).unwrap_or(0.0);
        return Ok(Wait::Seconds { until: clock.time + f64::from(s), scaled: true });
    }
    if name == "UnityEngine.WaitForEndOfFrame" {
        return Ok(Wait::EndOfFrame);
    }
    if name == "UnityEngine.WaitForFixedUpdate" {
        return Ok(Wait::Fixed);
    }
    if name == "UnityEngine.Coroutine" {
        let child = engine
            .schedule()?
            .coroutines
            .iter()
            .find(|c| c.handle.as_ref().is_some_and(|h| h.object() == o))
            .map(|c| c.id);
        return Ok(child.map_or(Wait::Frame(clock.frame), Wait::Child));
    }
    if !ty.is_builtin() && engine.derives(vm, &ty, "UnityEngine.CustomYieldInstruction")? {
        return Ok(Wait::Custom(vm.root(o)?));
    }
    // WWW became a CustomYieldInstruction in 5.3; it was awaited before that.
    if !ty.is_builtin() && (engine.derives(vm, &ty, "UnityEngine.AsyncOperation")? || engine.derives(vm, &ty, "UnityEngine.WWW")?) {
        return Ok(Wait::Custom(vm.root(o)?));
    }
    if !ty.is_builtin() && find_method(vm, &ty, &["MoveNext"])?.is_some() {
        let child = start_coroutine(engine, vm, owner, o)?;
        let done = engine.schedule()?.coroutines.iter().find(|c| c.id == child).is_none_or(|c| c.done);
        return Ok(if done { Wait::Frame(clock.frame) } else { Wait::Child(child) });
    }
    Ok(Wait::Frame(clock.frame))
}

fn resume(engine: &Engine, vm: &mut Runtime, id: u64) -> R<()> {
    let Some((owner, e)) = engine
        .schedule()?
        .coroutines
        .iter()
        .find(|c| c.id == id && !c.done)
        .map(|c| (c.owner, c.enumerator.object()))
    else {
        return Ok(());
    };
    let next = step(engine, vm, e)?;
    let wait = match next {
        None => None,
        Some(v) => Some(wait_for(engine, vm, owner, v)?),
    };
    let mut s = engine.schedule()?;
    if let Some(c) = s.coroutines.iter_mut().find(|c| c.id == id) {
        match wait {
            None => c.done = true,
            Some(w) => c.wait = w,
        }
    }
    Ok(())
}

fn keep_waiting(engine: &Engine, vm: &mut Runtime, o: ObjectRef) -> R<bool> {
    let ty = vm.runtime_type(&Value::Object(o))?;
    for name in ["get_keepWaiting", "get_isDone"] {
        if let Some(m) = find_method(vm, &ty, &[name])? {
            let m = vm.virtual_method(m, &Value::Object(o))?;
            let v = guarded(engine, vm, name, |vm| vm.invoke(m, &[Value::Object(o)]))?;
            let flag = matches!(v, Some(Value::I32(v)) if v != 0);
            return Ok(if name == "get_isDone" { !flag } else { flag });
        }
    }
    Ok(false)
}

/// Resume coroutines whose wait of `phase` is satisfied.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CoroutinePhase { Update, Fixed, End }

pub(crate) fn run_coroutines(engine: &Engine, vm: &mut Runtime, phase: CoroutinePhase) -> R<()> {
    let clock = engine.clock()?;
    let ids: Vec<u64> = engine.schedule()?.coroutines.iter().filter(|c| !c.done).map(|c| c.id).collect();
    for id in ids {
        let ready = {
            let s = engine.schedule()?;
            let Some(c) = s.coroutines.iter().find(|c| c.id == id) else { continue };
            if c.done {
                continue;
            }
            // Coroutines of inactive or destroyed owners do not run.
            let w = engine.world()?;
            let owner_ok = w.obj(c.owner).is_ok_and(|o| match &o.kind {
                Kind::Script(s) => s.go.is_some_and(|g| w.active_in_hierarchy(g)),
                _ => true,
            });
            if !owner_ok {
                drop(w);
                drop(s);
                engine.schedule()?.coroutines.iter_mut().filter(|c| c.id == id).for_each(|c| c.done = true);
                continue;
            }
            match &c.wait {
                Wait::Frame(yielded) => phase == CoroutinePhase::Update && *yielded != clock.frame,
                Wait::EndOfFrame => phase == CoroutinePhase::End,
                Wait::Fixed => phase == CoroutinePhase::Fixed,
                Wait::Seconds { until, scaled } => {
                    phase == CoroutinePhase::Update && if *scaled { clock.time >= *until } else { clock.unscaled_time >= *until }
                }
                Wait::Child(child) => {
                    phase == CoroutinePhase::Update && s.coroutines.iter().find(|x| x.id == *child).is_none_or(|x| x.done)
                }
                Wait::Custom(_) => phase == CoroutinePhase::Update,
            }
        };
        if !ready {
            continue;
        }
        let custom = engine.schedule()?.coroutines.iter().find(|c| c.id == id).and_then(|c| match &c.wait {
            Wait::Custom(o) => Some(o.object()),
            _ => None,
        });
        if let Some(o) = custom
            && keep_waiting(engine, vm, o)?
        {
            continue;
        }
        resume(engine, vm, id)?;
    }
    engine.schedule()?.coroutines.retain(|c| !c.done);
    super::bind::tasks::phase(engine, vm, phase)
}

// The managed Coroutine owns its handle, not the lifetime of the
// scheduled enumerator. A finalizer can run inside another IL2CPP export.
pub(crate) fn release_coroutine_handle(engine: &Engine, token: isize) -> R<()> {
    if token > 0 {
        let id = token as u64 - 1;
        if let Some(c) = engine.schedule()?.coroutines.iter_mut().find(|c| c.id == id) {
            c.handle = None;
        }
    }
    Ok(())
}

pub(crate) fn stop_coroutines(engine: &Engine, owner: i32, which: Option<ObjectRef>) -> R<()> {
    let mut s = engine.schedule()?;
    for c in s.coroutines.iter_mut().filter(|c| c.owner == owner) {
        if which.is_none_or(|w| w == c.enumerator.object() || c.handle.as_ref().is_some_and(|h| h.object() == w)) {
            c.done = true;
        }
    }
    Ok(())
}

pub(crate) fn run_invokes(engine: &Engine, vm: &mut Runtime) -> R<()> {
    let now = engine.clock()?.time;
    let due: Vec<(i32, String)> = {
        let mut s = engine.schedule()?;
        let mut due = Vec::new();
        for i in &mut s.invokes {
            if i.at <= now {
                due.push((i.owner, i.method.clone()));
                match i.repeat {
                    Some(r) if r > 0.0 => i.at += r,
                    _ => i.at = f64::INFINITY,
                }
            }
        }
        s.invokes.retain(|i| i.at.is_finite());
        due
    };
    for (owner, method) in due {
        if engine.world()?.obj(owner).is_ok() {
            send(engine, vm, owner, &method)?;
        }
    }
    Ok(())
}

/// `MonoBehaviour.destroyCancellationToken` of a script that created one.
fn raise_cancellation(engine: &Engine, vm: &mut Runtime, s: i32) -> R<()> {
    if !engine.cancellation.lock().map_err(|_| host("cancellation lock"))?.remove(&s) {
        return Ok(());
    }
    const BEHAVIOUR: &str = "UnityEngine.MonoBehaviour";
    let this = engine.world()?.wrapper(s)?;
    let ty = engine.managed_type(vm, BEHAVIOUR)?;
    let method = vm.find_method(ty.assembly, BEHAVIOUR, "RaiseCancellation", 0)?;
    vm.invoke(method, &[this])?;
    Ok(())
}

fn destroy_script(engine: &Engine, vm: &mut Runtime, s: i32) -> R<()> {
    let Some((_, _, awoken, enable_called)) = script_state(engine, s)? else { return Ok(()) };
    set_script(engine, s, |x| x.destroying = true)?;
    if enable_called {
        set_script(engine, s, |x| x.enable_called = false)?;
        send(engine, vm, s, "OnDisable")?;
    }
    if awoken {
        send(engine, vm, s, "OnDestroy")?;
    }
    raise_cancellation(engine, vm, s)?;
    stop_coroutines(engine, s, None)?;
    engine.schedule()?.invokes.retain(|i| i.owner != s);
    Ok(())
}

/// 6.7's explicit GO destruction first deactivates the subtree, then sets
/// bit 4 on each individual GO immediately before its component callbacks,
/// then visits its *current* children. Reading the children after callbacks
/// is important: a still-unmarked child can accept a clone from its parent's
/// OnDestroy; that clone is owned by the hierarchy still being destroyed.
fn explicit_targets607(engine: &Engine, vm: &mut Runtime, id: i32) -> R<Vec<i32>> {
    use super::world::Destruction607;
    super::bind::core::set_active(engine, vm, id, false)?;
    let mut stack = vec![id];
    let mut visited = std::collections::HashSet::new();
    let mut nodes = Vec::new();
    let mut targets = Vec::new();
    while let Some(go) = stack.pop() {
        if !visited.insert(go) {
            continue;
        }
        let scripts = {
            let mut w = engine.world()?;
            let Ok(g) = w.go(go) else { continue };
            let scripts = g.components.iter().copied().filter(|c| {
                matches!(w.objects.get(c).map(|o| &o.kind), Some(Kind::Script(s)) if s.go == Some(go))
            }).collect::<Vec<_>>();
            w.destruction607.insert(go, Destruction607::Mark);
            scripts
        };
        nodes.push(go);
        for s in scripts {
            destroy_script(engine, vm, s)?;
        }
        let w = engine.world()?;
        let Ok(g) = w.go(go) else { continue };
        targets.extend_from_slice(&g.components);
        if let Ok(t) = w.transform_of(go).and_then(|tr| w.tr(tr)) {
            stack.extend(t.children.iter().rev().filter_map(|&c| w.tr(c).ok().map(|t| t.go)));
        }
    }
    targets.extend(nodes);
    Ok(targets)
}

pub(in crate::native) fn destroy_explicit(engine: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    release_hierarchy(engine, vm, id, true)
}

/// Generic unload/quit use the legacy traversal. They are not evidence for
/// the separate 6.7 GameObject flag during those callbacks.
pub(crate) fn destroy_now(engine: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    release_hierarchy(engine, vm, id, false)
}

fn release_hierarchy(engine: &Engine, vm: &mut Runtime, id: i32, explicit: bool) -> R<()> {
    use super::bind::core::modern_destruction607;
    use super::world::Destruction607;
    let active = modern_destruction607::active(vm, engine);
    let exact_tree = {
        let w = engine.world()?;
        let Ok(o) = w.obj(id) else { return Ok(()) };
        if w.destruction607.get(&id) == Some(&Destruction607::Mark) {
            return Ok(());
        }
        active && explicit && matches!(&o.kind, Kind::GameObject(g)
            if w.scene(g.scene).is_some_and(|s| s.loaded))
    };
    let targets = if exact_tree {
        engine.world()?.retire_legacy_views(id);
        explicit_targets607(engine, vm, id)?
    } else {
        let (targets, scripts) = {
            let mut w = engine.world()?;
            let Ok(o) = w.obj(id) else { return Ok(()) };
            match &o.kind {
                Kind::GameObject(_) => {
                    let gos = w.hierarchy(id);
                    let mut all = Vec::new();
                    for &g in &gos {
                        all.extend(w.go(g)?.components.iter().copied());
                        if active {
                            w.destruction607.entry(g).or_insert(Destruction607::Unverified);
                        }
                    }
                    all.extend(gos.iter().copied());
                    drop(w);
                    (all, scripts_of(engine, &gos)?)
                }
                Kind::Transform(_) => return Err(host("Destroying the transform component is not allowed")),
                Kind::Script(_) => (vec![id], vec![id]),
                _ => (vec![id], vec![]),
            }
        };
        engine.world()?.retire_legacy_views(id);
        for s in scripts {
            destroy_script(engine, vm, s)?;
        }
        targets
    };
    let mut w = engine.world()?;
    // Detach the root from its parent or scene.
    if let Ok(o) = w.obj(id) {
        match &o.kind {
            Kind::GameObject(g) => {
                let scene = g.scene;
                let tr = w.transform_of(id)?;
                match w.tr(tr)?.parent {
                    Some(p) => w.tr_mut(p)?.children.retain(|&c| c != tr),
                    None => {
                        if let Some(r) = w.roots_mut(scene) {
                            r.retain(|&g| g != id);
                        }
                    }
                }
            }
            Kind::Component(c) => {
                let go = c.go;
                if let Ok(g) = w.go_mut(go) {
                    g.components.retain(|&c| c != id);
                }
            }
            Kind::Script(s) => {
                if let Some(go) = s.go
                    && let Ok(g) = w.go_mut(go)
                {
                    g.components.retain(|&c| c != id);
                }
            }
            _ => {}
        }
    }
    for t in targets {
        if let Some(o) = w.forget(vm, t)? {
            engine.gfx()?.indirect.remove(t);
            engine.gfx()?.sprites.remove(vm, t)?;
            engine.gfx()?.registered_atlases.retain(|&a|a!=t);
            engine.gfx()?.pages.remove(vm, t)?;
            if o.class == super::bind::ui::CLASS_CANVAS_RENDERER {
                let mut gfx = engine.gfx()?;
                if let Some(view) = gfx.renderers.remove(&t).and_then(|r| r.mesh_view)
                    && let Some(mesh) = w.forget(vm, view)?
                {
                    gfx.forget_asset(view, mesh.class);
                }
                gfx.canvas_depths.remove(&t);
            }
            engine.gfx()?.forget_asset(t, o.class);
            match o.class {
                super::bind::camera::CLASS_CAMERA if super::bind::camera::sorting_2017::active(engine) => {
                    super::bind::commandbuffer::remove_sky_camera_2017(engine, t)?;
                    let mut gfx = engine.gfx()?;
                    gfx.cameras.sort_2017.remove(t);
                    gfx.cameras.culling_2017.remove(t);
                }
                super::bind::sprite_shape::CLASS => {engine.gfx()?.shapes.remove(&t);}
                super::bind::tilemap::CLASS_TILEMAP => engine.gfx()?.tilemaps.forget(t),
                198 | 330 => super::bind::particles::forget(engine, t)?,
                81 => { engine.audio()?.listener_velocity.remove(&t); }
                240 | 241 => { engine.audio()?.forget_mixer(t); }
                super::bind::audio::CLASS_AUDIO_CLIP => { engine.audio()?.forget_clip(t); }
                super::bind::audio::CLASS_AUDIO_SOURCE => {
                    engine.audio()?.voices.remove(&t);
                    super::bind::audio::random_container::forget(engine, t, super::bind::audio::CLASS_AUDIO_SOURCE)?;
                }
                class @ (super::bind::audio::random_container::CLASS_ARC | super::bind::audio::random_container::CLASS_ELEM) => {
                    super::bind::audio::random_container::forget(engine, t, class)?;
                }
                _ => {}
            }
        }
    }
    let live: std::collections::HashSet<i32> = w.objects.keys().copied().collect();
    w.order.retain(|i| live.contains(i));
    Ok(())
}

pub(crate) fn run_destroys(engine: &Engine, vm: &mut Runtime) -> R<()> {
    let now = engine.clock()?.time;
    let due: Vec<i32> = {
        let mut s = engine.schedule()?;
        let due = s.destroy.iter().filter(|(_, at)| *at <= now).map(|(id, _)| *id).collect();
        s.destroy.retain(|(_, at)| *at > now);
        due
    };
    for id in due {
        destroy_explicit(engine, vm, id)?;
    }
    Ok(())
}

/// `Canvas.SendWillRenderCanvases`: the UI layout and graphic rebuild pass.
pub(crate) fn will_render_canvases(engine: &Engine, vm: &mut Runtime) -> R<()> {
    super::bind::text::notify_rebuilt(engine, vm)?;
    // These original engines have immediate-mode GUI, not Canvas/uGUI.
    // Do not turn a missing modern Canvas module into a silent fallback.
    if crate::player_objects::original_unity3_engine(vm, &engine.unity_version)
        .is_some_and(|id| vm.find_type(id, "UnityEngine.Canvas").is_err())
    {
        return Ok(());
    }
    super::bind::ui::drive_root_canvases(engine, vm)?;
    // No loaded Canvas is a valid standalone configuration if and only if
    // the actual world has no Canvas components. Preserve loaded static events.
    let Some(ty) = engine.managed_type_if_loaded(vm, "UnityEngine.Canvas")? else {
        if !engine.world()?.component_ids(super::bind::ui::CLASS_CANVAS).is_empty() {
            return Err(host("Canvas components require loaded UnityEngine.Canvas"));
        }
        return super::bind::ui::refresh_canvas_depths(engine);
    };
    let method = {
        let asm = vm.assembly(ty.assembly)?;
        let def = asm.type_def(ty.token)?;
        def.methods.iter().copied().find(|&t| asm.method(t).is_ok_and(|m| m.name == "SendWillRenderCanvases" && !m.signature.has_this))
    };
    if let Some(t) = method {
        guarded(engine, vm, "Canvas.SendWillRenderCanvases", |vm| vm.invoke(MethodHandle::new(ty.assembly, t), &[]))?;
    }
    super::bind::ui::drive_root_canvases(engine, vm)?;
    super::bind::ui::refresh_canvas_depths(engine)?;
    Ok(())
}

/// One player frame after the clock was advanced.
pub(crate) fn frame(engine: &Engine, vm: &mut Runtime) -> R<()> {
    let _scope = engine.scope();
    super::bind::physics2d::low_level::watchers::automatic(engine, vm, 1)?;
    super::bind::readback::frame(engine, vm)?;
    super::bind::audio::activate_sources(engine, vm)?;
    super::bind::tilemap::present::frame(engine, vm)?;
    if super::bind::playerloop::run(engine, vm)? {
        super::bind::imgui::on_gui(engine, vm)?;
        run_coroutines(engine, vm, CoroutinePhase::End)?;
        run_destroys(engine, vm)?;
        super::bind::object_dispatcher::frame(engine)?;
        coroutine_report(engine, vm)?;
        return Ok(());
    }
    run_starts(engine, vm)?;
    super::bind::legacy_network::frame(engine, vm)?;
    super::clock::fixed_updates(engine, || {
        super::bind::physics2d::low_level::run_phase(engine, vm, super::bind::physics2d::low_level::Phase::BeforeFixedScripts)?;
        super::bind::runtime::native_events::phase(engine, vm, 2)?;
        broadcast(engine, vm, "FixedUpdate")?;
        super::bind::playables::system_stage(engine, vm, 0)?;
        super::bind::animation::fixed_frame(engine, vm)?;
        super::bind::physics::body::fixed(engine, vm)?;
        super::bind::physics2d::low_level::run_phase(engine, vm, super::bind::physics2d::low_level::Phase::Fixed)?;
        super::bind::physics2d::fixed(engine, vm)?;
        super::bind::playables::system_stage(engine, vm, 1)?;
        run_coroutines(engine, vm, CoroutinePhase::Fixed)?;
        super::bind::runtime::native_events::legacy_end_phase(engine, vm, 8)
    })?;
    super::bind::physics2d::low_level::run_phase(engine, vm, super::bind::physics2d::low_level::Phase::Update)?;
    super::bind::runtime::native_events::phase(engine, vm, 1)?;
    broadcast(engine, vm, "Update")?;
    super::bind::playables::system_stage(engine, vm, 2)?;
    run_invokes(engine, vm)?;
    run_coroutines(engine, vm, CoroutinePhase::Update)?;
    run_starts(engine, vm)?;
    super::bind::physics2d::low_level::run_phase(engine, vm, super::bind::physics2d::low_level::Phase::Late)?;
    super::bind::nav_settings::agent_frame(engine, engine.clock()?.delta)?;
    super::bind::playables::frame(engine, vm)?;
    super::bind::indirect::frame(engine)?;
    super::bind::video::frame(engine, vm)?;
    super::bind::vfx::spawner::frame(engine, vm)?;
    super::bind::culling::frame(engine, vm)?;
    super::bind::animation::frame(engine, vm)?;
    super::bind::animation::stream::frame(engine, vm)?;
    super::bind::playables::system_stage(engine, vm, 4)?;
    broadcast(engine, vm, "LateUpdate")?;
    super::bind::runtime::native_events::legacy_end_phase(engine, vm, 16)?;
    super::bind::playables::system_stage(engine, vm, 5)?;
    super::bind::particles::collision::frame(engine, vm)?;
    super::bind::cloth::frame(engine, vm)?;
    super::bind::runtime::native_events::phase(engine, vm, 4)?;
    will_render_canvases(engine, vm)?;
    super::bind::imgui::on_gui(engine, vm)?;
    run_coroutines(engine, vm, CoroutinePhase::End)?;
    run_destroys(engine, vm)?;
    super::bind::object_dispatcher::frame(engine)?;
    coroutine_report(engine, vm)?;
    Ok(())
}

/// `CRYSIRROR_UNITY_COROUTINE_REPORT=<file>`: live coroutines after each
/// frame (owner path, enumerator type and wait).
pub(crate) fn coroutine_report(engine: &Engine, vm: &mut Runtime) -> R<()> {
    static PATH: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    let Some(path) = PATH.get_or_init(|| std::env::var_os("CRYSIRROR_UNITY_COROUTINE_REPORT").map(Into::into)).as_deref() else {
        return Ok(());
    };
    let rows: Vec<(u64, i32, ObjectRef, String)> = engine
        .schedule()?
        .coroutines
        .iter()
        .filter(|c| !c.done)
        .map(|c| {
            let wait = match &c.wait {
                Wait::Frame(_) => "frame".to_owned(),
                Wait::Seconds { until, scaled } => format!("seconds until {until:.2} scaled={scaled}"),
                Wait::EndOfFrame => "end of frame".into(),
                Wait::Fixed => "fixed".into(),
                Wait::Child(id) => format!("child #{id}"),
                Wait::Custom(o) => format!("custom {:?}", o.object()),
            };
            (c.id, c.owner, c.enumerator.object(), wait)
        })
        .collect();
    let mut out = format!("time {:.2}\n", engine.clock()?.time);
    for (id, owner, en, wait) in rows {
        let ty = vm.runtime_type(&Value::Object(en)).ok().and_then(|t| vm.type_name(&t).ok()).unwrap_or_default();
        let who = {
            let w = engine.world()?;
            w.owner(owner).ok().map(|g| w.path(g)).unwrap_or_default()
        };
        // Read compiler-generated resume labels directly. Diagnostics must
        // not invoke guest code, advance a wait or expose user field contents.
        let mut label = String::new();
        let mut current = en;
        // IEnumerator wrappers (including Rx) often remain on the same
        // yield while the underlying state machine advances. Follow only
        // direct enumerator fields and bound the walk even for cycles.
        for _ in 0..4 {
            let Ok(crysirror_dotnet::clr::value::ObjectData::Instance { fields, .. }) =
                vm.heap.get(current) else { break };
            let mut nested = None;
            for (field, value) in fields.iter() {
                let Some(name) = vm.assembly(field.assembly).ok()
                    .and_then(|a| a.field(field.token).ok()).map(|f| f.name.as_str())
                else { continue };
                match (name, value) {
                    ("$PC" | "<>1__state", Value::I32(n)) => label.push_str(&format!(" state={n}")),
                    ("enumerator" | "_enumerator", Value::Object(o)) => nested = Some(*o),
                    _ => {}
                }
            }
            let Some(next) = nested.filter(|&o| o != current && o != en) else { break };
            let Ok(crysirror_dotnet::clr::value::ObjectData::Instance { ty, .. }) =
                vm.heap.get(next) else { break };
            let Ok(name) = vm.type_name(ty) else { break };
            label.push_str(&format!(" inner={name}"));
            current = next;
        }
        out.push_str(&format!("#{id} {who} {ty} {wait}{label}\n"));
    }
    let _ = std::fs::write(path, out);
    Ok(())
}

#[test]
#[ignore = "requires the installed player's UNITY_MONO_DATA"]
fn registered_components_and_pending_starts_follow_live_world() -> anyhow::Result<()> {
    use super::world::{Component, GameObject, Script, Transform, World};
    use anyhow::Context;
    use glam::{Quat, Vec3};
    use std::{fs, path::PathBuf};

    let managed = PathBuf::from(std::env::var_os("UNITY_MONO_DATA").context("UNITY_MONO_DATA")?)
        .join("Managed");
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&fs::read(managed.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&fs::read(managed.join("UnityEngine.CoreModule.dll"))?)?;
    let mut world = World::new();
    let add = |world: &mut World, vm: &mut Runtime, id, class, name, kind| -> R<()> {
        let ty = vm.find_type(core, name)?;
        let wrapper = vm.new_object(&ty)?;
        world.insert(vm, id, wrapper, class, ty, String::new(), kind)?;
        Ok(())
    };
    add(&mut world, &mut vm, 1, 1, "UnityEngine.GameObject", Kind::GameObject(GameObject {
        components: vec![2], layer: 0, tag: String::new(), active_self: true, scene: 1,
    }))?;
    add(&mut world, &mut vm, 2, 4, "UnityEngine.Transform", Kind::Transform(Transform {
        go: 1, parent: None, children: vec![], position: Vec3::ZERO, rotation: Quat::IDENTITY,
        scale: Vec3::ONE, rect: None, has_changed: false,
    }))?;
    for id in [17, -4] {
        add(&mut world, &mut vm, id, 20, "UnityEngine.Camera", Kind::Component(Component {
            go: 1, enabled: true, file: None, fields: Default::default(),
        }))?;
        world.go_mut(1)?.components.push(id);
        assert_eq!(world.component_ids(20).last(), Some(&id));
    }
    assert_eq!(world.component_ids(20), &[17, -4]);
    world.forget(&mut vm, 17)?;
    world.go_mut(1)?.components.retain(|&c| c != 17);
    assert_eq!(world.component_ids(20), &[-4]);

    for id in [25, -6] {
        add(&mut world, &mut vm, id, 114, "UnityEngine.MonoBehaviour", Kind::Script(Script {
            go: Some(1), enabled: true, awoken: true, enable_called: true, ..Default::default()
        }))?;
        world.go_mut(1)?.components.push(id);
        world.pending_starts.insert(id);
    }
    assert_eq!(pending_starts(&world), [25, -6]);
    assert_eq!(ordered_scripts(&world), [25, -6]);
    let generation = world.script_generation;
    world.forget(&mut vm, -4)?;
    assert_eq!(world.script_generation, generation);
    assert_eq!(ordered_scripts(&world), [25, -6]);
    world.go_mut(1)?.active_self = false;
    assert!(pending_starts(&world).is_empty());
    world.go_mut(1)?.active_self = true;
    world.forget(&mut vm, 25)?;
    assert_eq!(pending_starts(&world), [-6]);
    assert_eq!(ordered_scripts(&world), [-6]);
    assert!(!world.pending_starts.contains(&25));
    assert!(world.ordered_colliders().is_empty());
    for (id, class) in [(29, 65), (-10, 136), (8, 135)] {
        add(&mut world, &mut vm, id, class, "UnityEngine.Component", Kind::Component(Component {
            go: 1, enabled: true, file: None, fields: Default::default(),
        }))?;
    }
    assert_eq!(world.ordered_colliders(), [29, -10, 8]);
    world.forget(&mut vm, -10)?;
    assert_eq!(world.ordered_colliders(), [29, 8]);
    Ok(())
}
