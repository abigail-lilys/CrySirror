// SPDX-License-Identifier: MPL-2.0
//! CPU VFX callback tasks. State belongs to the engine instance; managed
//! callbacks borrow handles for the duration of one virtual invocation.
use super::*;
use crate::native::assets::{Files, Source};
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    sync::MutexGuard,
};

pub(crate) fn destroy_state(e: &Engine, ptr: isize) -> R<()> {
    let ev = with_state(e, ptr, |s| s.event)?;
    e.native_drop(ev);
    e.native_drop(ptr);
    Ok(())
}

pub(super) mod population;
mod batches;
mod burst;
const CUSTOM: i64 = 0x10000004;
const CLASS: i32 = 2083052967;

#[derive(Default)]
pub(crate) struct Manager {
    fixed: Option<f32>,
    max: Option<f32>,
    path: String,
    batches: batches::Batches,
    ray: population::standalone::RayState,
    instances: HashMap<i32, Instance>,
    active: HashSet<i32>,
    pub(super) buffers: camera::Buffers,
}
impl Manager {
    pub(crate) fn load(files: &Files, file: usize) -> anyhow::Result<Self> {
        let mut result = Self::default();
        if let Some(info) = files.files[file]
            .file
            .objects
            .iter()
            .find(|o| o.class_id == 937362698)
        {
            let src = Source {
                file,
                path_id: info.path_id,
            };
            if files.tree(src).is_some() {
                let f = files.decode(src)?;
                if let Some(n) = f.int("m_BatchEmptyLifetime") {
                    result.batches.lifetime = n as u32;
                }
                if let Some(n) = f.int("m_MaxCapacity") {
                    result.batches.max_capacity = n as u32;
                }
                result.fixed = f.float("m_FixedTimeStep").map(|v| v as f32);
                result.max = f.float("m_MaxDeltaTime").map(|v| v as f32);
                result.path = f
                    .string("m_RenderPipeSettingsPath")
                    .unwrap_or_default()
                    .to_owned();
            }
        }
        Ok(result)
    }
}

pub(super) fn manager(e: &Engine) -> R<MutexGuard<'_, Manager>> {
    e.vfx.lock().map_err(|_| host("VFX manager lock"))
}
#[derive(Clone, Debug, Default)]
pub(crate) struct State {
    phase: i32,
    phase_time: f64,
    loop_index: i32,
    loop_count: i32,
    new_loop: bool,
    spawn: f32,
    delta: f32,
    total: f32,
    duration: f32,
    before: f32,
    after: f32,
    event: isize,
}
#[derive(Clone, Debug)]
pub(crate) struct Expressions {
    component: i32,
    asset: i32,
    bindings: HashMap<i32, i64>,
}
struct Lane {
    bursts: HashMap<usize, burst::Timer>,
    random: [u32; 4],
    state: State,
    event: Attributes,
}
#[derive(Default)]
struct Instance {
    graph: Option<Graph>,
    asset: i32,
    started: bool,
    elapsed: f64,
    counts: HashMap<usize, u32>,
    padding: HashMap<usize, [f32; 3]>,
    lanes: BTreeMap<usize, Lane>,
    queue: VecDeque<(String, Option<Attributes>)>,
}
fn with_state<T>(e: &Engine, p: isize, f: impl FnOnce(&mut State) -> T) -> R<T> {
    let mut store = e.natives.lock().map_err(|_| host("native value lock"))?;
    let Some(NativeValue::Spawner(s)) = store.0.get_mut(&p) else {
        return Err(host("expired VFX spawner state"));
    };
    Ok(f(s))
}
fn borrowed(e: &Engine, vm: &mut Runtime, ty: &str, p: isize) -> R<Value> {
    let obj = vm.new_object(&e.managed_type(vm, ty)?)?;
    vm.set_field(obj, "m_Ptr", Value::NativeInt(p))?;
    Ok(Value::Object(obj))
}
fn state_methods(vm: &mut Runtime, e: &Shared) {
    on(vm, e, owner!(e, "VFXSpawnerState"), &["Internal_Create"], 0, true, |e, _, _| {
        let event = e.native_new(NativeValue::Event(Attributes::default()))?;
        let ptr = e.native_new(NativeValue::Spawner(State {
            event,
            ..Default::default()
        }))?;
        Ok(Some(Value::NativeInt(ptr)))
    });
    on(vm, e, owner!(e, "VFXSpawnerState"), &["Internal_Destroy"], 1, true, |e, _, a| {
        let ptr = a[0].as_native_int()?;
        destroy_state(e, ptr)?;
        Ok(None)
    });
    macro_rules! field {
        ($property:literal,$field:ident,$kind:ident,$read:path) => {
            on(
                vm,
                e,
                owner!(e, "VFXSpawnerState"),
                &[concat!("get_", $property)],
                0,
                false,
                |e, vm, a| {
                    Ok(Some(with_state(e, values::ptr(vm, &a[0])?, |s| {
                        Value::$kind(s.$field)
                    })?))
                },
            );
            on(
                vm,
                e,
                owner!(e, "VFXSpawnerState"),
                &[concat!("set_", $property)],
                1,
                false,
                |e, vm, a| {
                    let v = $read(&a[1])?;
                    with_state(e, values::ptr(vm, &a[0])?, |s| s.$field = v)?;
                    Ok(None)
                },
            );
        };
    }
    if experimental(&e.unity_version) {
        // Before loopState, playing was itself the native property.
        let state = owner!(e, "VFXSpawnerState");
        on(vm, e, state, &["get_playing"], 0, false, |e, vm, a| {
            with_state(e, values::ptr(vm, &a[0])?, |s| boolean(s.phase != 0))
        });
        on(vm, e, state, &["set_playing"], 1, false, |e, vm, a| {
            let playing = bool_arg(&a[1])?;
            with_state(e, values::ptr(vm, &a[0])?, |s| {
                s.phase = if playing { 2 } else { 0 };
            })?;
            Ok(None)
        });
    }
    field!("loopState", phase, I32, Value::as_i32);
    field!("loopIndex", loop_index, I32, Value::as_i32);
    field!("loopCount", loop_count, I32, Value::as_i32);
    field!("spawnCount", spawn, F32, f32_arg);
    field!("totalTime", total, F32, f32_arg);
    field!("deltaTime", delta, F32, f32_arg);
    field!("loopDuration", duration, F32, f32_arg);
    field!("delayBeforeLoop", before, F32, f32_arg);
    field!("delayAfterLoop", after, F32, f32_arg);
    on(vm, e, owner!(e, "VFXSpawnerState"), &["get_newLoop"], 0, false, |e, vm, a| {
        with_state(e, values::ptr(vm, &a[0])?, |s| boolean(s.new_loop))
    });
    on(
        vm,
        e,
        owner!(e, "VFXSpawnerState"),
        &["get_vfxEventAttribute", "Internal_GetVFXEventAttribute"],
        0,
        false,
        |e, vm, a| {
            let p = with_state(e, values::ptr(vm, &a[0])?, |s| s.event)?;
            let value = borrowed(e, vm, owner!(e, "VFXEventAttribute"), p)?;
            // 2019.1 has just m_Ptr and m_Owner.
            if e.unity_version.starts_with("2019.1.") {
                return Ok(Some(value));
            }
            let asset = with_event(e, p, |ev| Ok(ev.asset))?;
            vm.set_field(
                value.as_object()?,
                "m_VfxAsset",
                e.world()?.wrapper_opt(asset),
            )?;
            Ok(Some(value))
        },
    );
}

// A task input name does not have to equal the exposed property name.
// Resolve the task index first, then follow any component override.
fn expression(e: &Engine, vm: &mut Runtime, a: &[Value], field: &str) -> R<(Field, Option<usize>)> {
    let ptr = values::ptr(vm, &a[0])?;
    let key = a[1].as_i32()?;
    let (asset, component, index) = {
        let store = e.natives.lock().map_err(|_| host("native value lock"))?;
        let Some(NativeValue::Expressions(ctx)) = store.0.get(&ptr) else {
            return Err(host("expired VFX expression values"));
        };
        let index = *ctx
            .bindings
            .get(&key)
            .ok_or_else(|| host(format!("unknown VFX task input {key}")))?;
        (ctx.asset, ctx.component, index)
    };
    expression_at(e, vm, asset, component, index, field)
}
fn expression_at(
    e: &Engine,
    vm: &mut Runtime,
    asset: i32,
    component: i32,
    index: i64,
    field: &str,
) -> R<(Field, Option<usize>)> {
    let (name, constant) = props::with_fields(e, asset, |f, file| {
        let info = f.fields("m_Infos")?;
        let name = records(info, "m_ExposedExpressions")
            .map(super::mapping)
            .find(|v| v.int("index") == Some(index))
            .and_then(|v| v.string("nameId"))
            .map(str::to_owned);
        let value = records(info.fields("m_PropertySheet")?.fields(field)?, "m_Array")
            .find(|v| v.int("m_ExpressionIndex") == Some(index))?
            .get("m_Value")?
            .clone();
        Some((name, (value, file)))
    })?
    .ok_or_else(|| host(format!("unresolved VFX expression {index} for {field}")))?;
    if let Some(name) = name {
        let key = e.gfx()?.property_id(&name);
        return fetch(e, vm, component, key, field)?
            .ok_or_else(|| host("VFX expression asset changed during callback"));
    }
    Ok(constant)
}
fn expression_methods(vm: &mut Runtime, e: &Shared) {
    for ty in TYPES {
        let injected = ty.words() > 1;
        let name = format!("Get{}{}", ty.api(), if injected { "_Injected" } else { "" });
        on(
            vm,
            e,
            owner!(e, "VFXExpressionValues"),
            &[&name],
            if injected { 2 } else { 1 },
            false,
            move |e, vm, a| {
                let (v, _) = expression(e, vm, a, ty.field())?;
                ty.output(e, vm, &v, a)
            },
        );
    }
    for (method, curve) in [
        ("Internal_GetAnimationCurveFromScript", true),
        ("Internal_GetGradientFromScript", false),
    ] {
        on(vm, e, owner!(e, "VFXExpressionValues"), &[method], 2, false, move |e, vm, a| {
            let (Field::Struct(f), _) = expression(
                e,
                vm,
                a,
                if curve {
                    "m_AnimationCurve"
                } else {
                    "m_Gradient"
                },
            )?
            else {
                return Err(host("VFX task curve or gradient layout"));
            };
            let p = values::ptr(vm, &a[2])?;
            let value = match e.native_get(p)? {
                NativeValue::Curve(_) if curve => NativeValue::Curve(values::curve_from_fields(&f)),
                NativeValue::Gradient(_) if !curve => {
                    NativeValue::Gradient(values::gradient_from_fields(&f))
                }
                _ => return Err(host("invalid VFX task output type")),
            };
            e.native_set(p, value)?;
            Ok(None)
        });
    }
    for (method, mesh) in [("GetTexture", false), ("GetMesh", true)] {
        on(vm, e, owner!(e, "VFXExpressionValues"), &[method], 1, false, move |e, vm, a| {
            let (Field::PPtr(p), file) = expression(e, vm, a, "m_NamedObject")? else {
                return Err(host("VFX task reference layout"));
            };
            let v = props::resolve_pointer(e, vm, file, Some(p))?;
            if !v.is_null() {
                let w = e.world()?;
                let class = w.obj(w.id(&v)?)?.class;
                if !(if mesh {
                    class == 43
                } else {
                    resources::dimension(class).is_some()
                }) {
                    return Err(host("VFX task resource type mismatch"));
                }
            }
            Ok(Some(v))
        })
    }
}

enum Task {
    Burst(burst::Burst),
    Rate(i64),
    Callback {
        processor: crate::PPtr,
        inputs: HashMap<i32, i64>,
    },
}
struct Graph {
    file: Option<usize>,
    initial: String,
    events: HashMap<String, (Vec<usize>, Vec<usize>)>,
    particles: Vec<population::Particle>,
    systems: Vec<Vec<Task>>,
}
fn indices(f: &Fields, name: &str) -> R<Vec<usize>> {
    f.array(name)
        .unwrap_or_default()
        .iter()
        .map(|v| match v {
            Field::Int(x) => usize::try_from(*x).map_err(|_| host("VFX negative system index")),
            _ => Err(host("VFX system index type")),
        })
        .collect()
}
fn graph(e: &Engine, asset: i32) -> R<Graph> {
    // Snapshot only CPU scheduling records. Do not retain a World lock
    // during PPtr loads, property interning or managed callback invocation.
    let (file, initial, events, systems) = props::with_fields(e, asset, |f, file| {
        let info = f
            .fields("m_Infos")
            .ok_or_else(|| host("missing VFX asset info"))?;
        let initial = info
            .string("m_InitialEventName")
            .unwrap_or("OnPlay")
            .to_owned();
        let mut events = HashMap::new();
        for event in records(info, "m_Events") {
            let name = event
                .string("name")
                .ok_or_else(|| host("VFX unnamed event"))?;
            events.insert(
                name.to_owned(),
                (
                    indices(event, "playSystems")?,
                    indices(event, "stopSystems")?,
                ),
            );
        }
        Ok::<_, crysirror_dotnet::clr::Error>((
            file,
            initial,
            events,
            f.array("m_Systems").unwrap_or_default().to_vec(),
        ))
    })??;
    let mut particles = population::compile(&systems)?;
    // VFXManager.maxCapacity applies per particle system at graph setup,
    // independently of how many VisualEffect instances share a batch.
    if e.since(2023, 2) {
        let max = manager(e)?.batches.max_capacity;
        particles.retain(|p| p.capacity <= max);
    }
    let mut compiled = vec![];
    for system in systems {
        let Field::Struct(sys) = system else {
            return Err(host("VFX system layout"));
        };
        if sys.int("type") == Some(1) {
            compiled.push(vec![]);
            continue;
        }
        if sys.int("type") != Some(0) {
            return Err(host(format!(
                "unsupported VFX system type {:?}",
                sys.int("type")
            )));
        }
        let mut tasks = vec![];
        for task in records(&sys, "tasks") {
            if task.int("type") == Some(0x10000000) {
                let index = population::binding(task, "values", "Rate")
                    .ok_or_else(|| host("missing VFX Rate expression"))?;
                tasks.push(Task::Rate(index));
                continue;
            }
            if matches!(task.int("type"), Some(0x10000001 | 0x10000002)) {
                tasks.push(Task::Burst(burst::Burst::compile(task)?));
                continue;
            }
            if task.int("type") != Some(CUSTOM) {
                return Err(host(format!(
                    "unsupported VFX spawner task {:?}",
                    task.int("type")
                )));
            }
            let processor = task
                .pptr("processor")
                .filter(|p| !p.is_null())
                .ok_or_else(|| host("missing VFX callback processor"))?;
            let mut inputs = HashMap::new();
            for row in records(task, "values") {
                let key = e.gfx()?.property_id(
                    row.string("nameId")
                        .ok_or_else(|| host("unnamed task input"))?,
                );
                let index = row
                    .int("index")
                    .ok_or_else(|| host("missing task expression index"))?;
                inputs.insert(key, index);
            }
            tasks.push(Task::Callback { processor, inputs });
        }
        compiled.push(tasks);
    }
    for (play, stop) in events.values() {
        if play
            .iter()
            .chain(stop)
            .any(|&k| k >= compiled.len() || particles.iter().any(|p| p.index == k))
        {
            return Err(host("invalid VFX event spawner index"));
        }
    }
    if particles.iter().any(|p| p.gpu_count) {
        e.warn(format!("VFX asset {asset}: GPU particle population readback unavailable"));
    }
    Ok(Graph {
        file,
        initial,
        events,
        particles,
        systems: compiled,
    })
}

// Native keys are monotonically allocated and never used as host pointers.
// A wrapper saved by user code cannot alias a later invocation.
struct Scope<'a> {
    e: &'a Engine,
    handles: Vec<isize>,
}
impl Scope<'_> {
    fn push(&mut self, v: NativeValue) -> R<isize> {
        let p = self.e.native_new(v)?;
        self.handles.push(p);
        Ok(p)
    }
}
impl Drop for Scope<'_> {
    fn drop(&mut self) {
        for p in self.handles.drain(..) {
            self.e.native_drop(p)
        }
    }
}
fn dispatch(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
    g: &Graph,
    system: usize,
    lane: &mut Lane,
    method: &str,
) -> R<()> {
    for (index, task) in g.systems[system].iter().enumerate() {
        let (processor, inputs) = match task {
            Task::Burst(burst) => {
                if method == "OnUpdate" {
                    burst.update(e, vm, id, lane, index)?;
                }
                continue;
            }
            Task::Rate(index) => {
                if method == "OnUpdate" && lane.state.phase == 2 {
                    let asset = lane
                        .event
                        .asset
                        .ok_or_else(|| host("missing VFX task asset"))?;
                    let (rate, _) = expression_at(e, vm, asset, id, *index, "m_Float")?;
                    let rate =
                        props::num(Some(&rate)).ok_or_else(|| host("invalid VFX Rate"))? as f32;
                    lane.state.spawn += rate * lane.state.delta;
                }
                continue;
            }
            Task::Callback { processor, inputs } => (*processor, inputs),
        };
        let base = e.managed_type(vm, owner!(e, "VFXSpawnerCallbacks"))?;
        let entry = vm.find_method(base.assembly, owner!(e, "VFXSpawnerCallbacks"), method, 3)?;
        let component = e.world()?.wrapper(id)?;
        let receiver = props::resolve_pointer(e, vm, g.file, Some(processor))?;
        if receiver.is_null() {
            return Err(host("unresolved VFX callback processor"));
        }
        let method = vm.virtual_method(entry.clone(), &receiver)?;
        let mut scope = Scope { e, handles: vec![] };
        let ev = scope.push(NativeValue::Event(lane.event.clone()))?;
        let state = scope.push(NativeValue::Spawner(State {
            event: ev,
            ..lane.state.clone()
        }))?;
        let ctx = Expressions {
            asset: lane
                .event
                .asset
                .ok_or_else(|| host("missing VFX task asset"))?,
            component: id,
            bindings: inputs.clone(),
        };
        let expr = scope.push(NativeValue::Expressions(ctx))?;
        let args = [
            receiver,
            borrowed(e, vm, owner!(e, "VFXSpawnerState"), state)?,
            borrowed(e, vm, owner!(e, "VFXExpressionValues"), expr)?,
            component.clone(),
        ];
        vm.invoke(method, &args)?;
        let previous_phase = lane.state.phase;
        lane.state = with_state(e, state, |s| State {
            event: 0,
            ..s.clone()
        })?;
        if lane.state.phase != previous_phase {
            lane.state.phase_time = 0.;
            lane.state.new_loop = lane.state.phase == 2;
        }
        lane.event = event(e, ev)?;
    }
    Ok(())
}

impl State {
    // Consume elapsed time across phase boundaries without replaying the
    // managed callback once per skipped loop. Keep the total clock independent
    // of the current phase and of writes to totalTime by a processor.
    fn advance(&mut self, dt: f32) -> R<bool> {
        self.delta = dt;
        self.total += dt;
        self.spawn = self.spawn.fract();
        self.phase_time += f64::from(dt);
        if self.loop_count == 0 {
            self.phase = 0;
        }
        // A complete cycle is skipped arithmetically at the end of phase 3.
        for _ in 0..8 {
            let length = match self.phase {
                0 => return Ok(false),
                1 => self.before,
                2 => self.duration,
                3 => self.after,
                _ => return Err(host("invalid VFX loop state")),
            };
            if length.is_nan() || length < 0. {
                return Err(host("invalid VFX loop duration"));
            }
            if self.phase_time < f64::from(length) {
                return Ok(true);
            }
            self.phase_time -= f64::from(length);
            self.new_loop = false;
            match self.phase {
                1 => {
                    self.phase = 2;
                    self.new_loop = true;
                }
                2 => self.phase = 3,
                _ => {
                    let cycle =
                        f64::from(self.before) + f64::from(self.duration) + f64::from(self.after);
                    if cycle <= 0. {
                        self.phase = 0;
                        return Ok(false);
                    }
                    let skipped = (self.phase_time / cycle).floor() as i32;
                    self.loop_index = self.loop_index.saturating_add(1).saturating_add(skipped);
                    if self.loop_count > 0 && self.loop_index >= self.loop_count {
                        self.loop_index = self.loop_count;
                        self.phase = 0;
                        return Ok(false);
                    }
                    self.phase_time %= cycle;
                    self.phase = 1;
                }
            }
        }
        Err(host("non-progressing VFX loop"))
    }
}

fn step(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
    g: &Graph,
    instance: &mut Instance,
    delta: f32,
) -> R<()> {
    if !instance.started {
        let initial = props::with_fields(e, id, |f, _| {
            if f.bool("m_InitialEventNameOverriden") == Some(true) {
                f.string("m_InitialEventName").map(str::to_owned)
            } else {
                None
            }
        })?
        .unwrap_or_else(|| g.initial.clone());
        instance.queue.push_front((initial, None));
        instance.started = true;
    }
    while let Some((name, payload)) = instance.queue.pop_front() {
        let Some((play, stop)) = g.events.get(&name) else {
            continue;
        };
        for &sys in stop {
            if let Some(mut lane) = instance.lanes.remove(&sys) {
                if let Some(p) = &payload {
                    lane.event = p.clone()
                }
                lane.state.phase = 0;
                lane.state.new_loop = false;
                dispatch(e, vm, id, g, sys, &mut lane, "OnStop")?;
            }
        }
        for &sys in play {
            let event = match &payload {
                Some(ev) => ev.clone(),
                None => from_asset(e, instance.asset)?,
            };
            let seed = if g.systems[sys].iter().any(|t| matches!(t, Task::Burst(_))) {
                props::with_fields(e, id, |f, _| f.int("m_StartSeed").unwrap_or(0) as u32)?
            } else {
                0
            };
            let mut lane = Lane {
                bursts: HashMap::new(),
                random: crate::native::bind::runtime::seed(seed),
                event,
                state: State {
                    phase: 2,
                    new_loop: true,
                    loop_count: -1,
                    duration: f32::INFINITY,
                    ..Default::default()
                },
            };
            dispatch(e, vm, id, g, sys, &mut lane, "OnPlay")?;
            instance.lanes.insert(sys, lane);
        }
    }
    for (&sys, lane) in &mut instance.lanes {
        if lane.state.phase == 0 {
            continue;
        }
        if !lane.state.advance(delta)? {
            continue;
        }
        dispatch(e, vm, id, g, sys, lane, "OnUpdate")?;
        lane.state.new_loop = false;
    }
    for p in &g.particles {
        p.sample_padding(e, vm, id, instance)?;
        if p.gpu_count {
            // Never report accumulated CPU births as survivors of GPU kills.
            continue;
        }
        let n = instance.counts.entry(p.index).or_default();
        for source in &p.sources {
            if let Some(lane) = instance.lanes.get(source) {
                *n = n.saturating_add(lane.state.spawn as u32).min(p.capacity);
            }
        }
    }
    Ok(())
}

fn simulate(e: &Engine, vm: &mut Runtime, id: i32, dt: f32, count: u32) -> R<()> {
    if !dt.is_finite() || dt < 0. {
        return Err(host("invalid VFX step"));
    }
    if count == 0 {
        return Ok(());
    }
    if count > 1_000_000 {
        return Err(host("VFX simulation step budget exceeded"));
    }
    let Some(asset) = props::object_id(e, vm, id, "m_Asset")? else {
        return Ok(());
    };
    let mut inst = {
        let mut m = manager(e)?;
        if !m.active.insert(id) {
            return Err(host("recursive VFX simulation"));
        }
        m.instances
            .remove(&id)
            .filter(|i| i.asset == asset)
            .unwrap_or_else(|| Instance {
                asset,
                ..Default::default()
            })
    };
    let result = (|| {
        if inst.graph.is_none() {
            inst.graph = Some(graph(e, asset)?)
        }
        let graph = inst
            .graph
            .take()
            .ok_or_else(|| host("missing VFX task graph"))?;
        let (warm, warm_dt) = if inst.started {
            (0, 0.)
        } else {
            props::with_fields(e, asset, |fields, _| {
                let info = fields.fields("m_Infos");
                let steps = info.and_then(|f| f.int("m_PreWarmStepCount")).unwrap_or(0);
                let delta = info.and_then(|f| f.float("m_PreWarmDeltaTime")).unwrap_or(0.);
                (steps, delta as f32)
            })?
        };
        let warm = u32::try_from(warm).map_err(|_| host("invalid VFX prewarm step count"))?;
        if warm > 1_000_000 - count || (warm != 0 && (!warm_dt.is_finite() || warm_dt <= 0.)) {
            return Err(host("invalid VFX prewarm budget or timestep"));
        }
        // Warm up the initial event before consuming events explicitly sent
        // by the script. Callback-generated events stay on the normal queue.
        let mut delayed = if warm == 0 { VecDeque::new() } else { std::mem::take(&mut inst.queue) };
        for index in 0..warm + count {
            if index == warm {
                inst.queue.append(&mut delayed);
            }
            let delta = if index < warm { warm_dt } else { dt };
            step(e, vm, id, &graph, &mut inst, delta)?;
            inst.elapsed += f64::from(delta);
            if let Some(pending) = manager(e)?.instances.get_mut(&id) {
                if pending.asset == asset {
                    inst.queue.append(&mut pending.queue)
                }
            }
        }
        inst.graph = Some(graph);
        Ok(())
    })();
    let mut m = manager(e)?;
    m.active.remove(&id);
    if let Some(mut pending) = m.instances.remove(&id) {
        if pending.asset != asset {
            inst = pending
        } else {
            inst.queue.append(&mut pending.queue)
        }
    }
    m.instances.insert(id, inst);
    result
}

pub(crate) fn frame(e: &Engine, vm: &mut Runtime) -> R<()> {
    if !supported(&e.unity_version) {
        return Ok(());
    }
    let (all, enabled) = {
        let w = e.world()?;
        let all = w.component_ids(CLASS).to_vec();
        let mut enabled = vec![];
        for &id in &all {
            let go = w.owner(id)?;
            if w.go(go)?.scene != crate::native::loader::ASSET_SCENE
                && w.active_in_hierarchy(go)
                && matches!(&w.obj(id)?.kind, crate::native::world::Kind::Component(c) if c.enabled)
            {
                enabled.push(id)
            }
        }
        (all, enabled)
    };
    if experimental(&e.unity_version) {
        camera::prepare(e, vm, &enabled)?;
    }
    batches::sync(e, vm, &all, None, true)?;
    let max = {
        let mut m = manager(e)?;
        m.ray.tick();
        m.instances.retain(|id, _| all.contains(id));
        m.max.unwrap_or(f32::INFINITY)
    };
    let delta = e.clock()?.delta.min(max);
    for id in enabled {
        if props::get_num(e, id, "crysirror.vfxPaused", 0.)? != 0. {
            continue;
        }
        let rate = props::get_num(e, id, "crysirror.vfxPlayRate", 1.)? as f32;
        if rate > 0. && delta > 0. {
            simulate(e, vm, id, delta * rate, 1)?
        }
    }
    Ok(())
}

fn enqueue(e: &Engine, vm: &mut Runtime, component: &Value, name: String, attribute: &Value) -> R<Option<Value>> {
    let id = e.world()?.id(component)?;
    let Some(asset) = props::object_id(e, vm, id, "m_Asset")? else {
        return Ok(None);
    };
    let payload = if attribute.is_null() {
        None
    } else {
        let ev = event(e, values::ptr(vm, attribute)?)?;
        if ev.asset != Some(asset) {
            return Err(host("VFX event asset mismatch"));
        }
        Some(ev)
    };
    let mut m = manager(e)?;
    let inst = m.instances.entry(id).or_default();
    if inst.asset != asset {
        *inst = Instance {
            asset,
            ..Default::default()
        }
    }
    inst.queue
        .try_reserve(1)
        .map_err(|_| host("VFX event queue allocation"))?;
    inst.queue.push_back((name, payload));
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    batches::install(vm, e);
    state_methods(vm, e);
    expression_methods(vm, e);
    props::table(
        vm,
        e,
        owner!(e, "VisualEffect"),
        &[
            ("pause", "crysirror.vfxPaused", props::P::Bool(false)),
            ("playRate", "crysirror.vfxPlayRate", props::P::Float(1.)),
        ],
    );
    for (name, fixed) in [("fixedTimeStep", true), ("maxDeltaTime", false)] {
        on(
            vm,
            e,
            owner!(e, "VFXManager"),
            &[&format!("get_{name}")],
            0,
            true,
            move |e, _, _| {
                let clock = e.clock()?;
                let m = manager(e)?;
                Ok(Some(Value::F32(if fixed {
                    m.fixed.unwrap_or(clock.fixed_delta)
                } else {
                    m.max.unwrap_or(clock.maximum_delta)
                })))
            },
        );
        on(
            vm,
            e,
            owner!(e, "VFXManager"),
            &[&format!("set_{name}")],
            1,
            true,
            move |e, _, a| {
                let t = f32_arg(&a[0])?;
                if !t.is_finite() || t <= 0. {
                    return Err(host(format!("invalid VFX {name}")));
                }
                let mut m = manager(e)?;
                if fixed {
                    m.fixed = Some(t)
                } else {
                    m.max = Some(t)
                }
                Ok(None)
            },
        )
    }
    on(
        vm,
        e,
        owner!(e, "VFXManager"),
        &["get_renderPipeSettingsPath"],
        0,
        true,
        |e, vm, _| {
            let path = manager(e)?.path.clone();
            e.string(vm, &path)
        },
    );
    let fx = owner!(e, "VisualEffect");
    let send = if e.unity_version.starts_with("2019.1.") {
        "SendEvent"
    } else if experimental(&e.unity_version) {
        "Internal_SendEvent"
    } else {
        "SendEventFromScript"
    };
    on(vm, e, fx, &[send], 2, false, |e, vm, a| {
        let name = e.gfx()?.property_name(a[1].as_i32()?);
        enqueue(e, vm, &a[0], name, &a[2])
    });
    if experimental(&e.unity_version) {
        let (play, stop) = if e.unity_version.starts_with("2019.1.") {
            ("Play", "Stop")
        } else {
            ("SendPlay", "SendStop")
        };
        for (method, event) in [(play, "OnPlay"), (stop, "OnStop")] {
            on(vm, e, fx, &[method], 1, false, move |e, vm, a| {
                enqueue(e, vm, &a[0], event.to_owned(), &a[1])
            });
        }
    }
    on(vm, e, owner!(e, "VisualEffect"), &["Simulate"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        simulate(e, vm, id, f32_arg(&a[1])?, a[2].as_i32()? as u32)?;
        Ok(None)
    });
    on(vm, e, owner!(e, "VisualEffect"), &["AdvanceOneFrame"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        if props::get_num(e, id, "crysirror.vfxPaused", 0.)? != 0. {
            let dt = manager(e)?.fixed.unwrap_or(e.clock()?.fixed_delta);
            simulate(e, vm, id, dt, 1)?
        }
        Ok(None)
    });
    let fx = owner!(e, "VisualEffect");
    on(vm, e, fx, &["get_time"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let asset = props::object_id(e, vm, id, "m_Asset")?;
        let elapsed = manager(e)?.instances.get(&id)
            .filter(|inst| Some(inst.asset) == asset).map_or(0., |inst| inst.elapsed);
        Ok(Some(Value::F32(elapsed as f32)))
    });
    let reset = |e: &Engine, vm: &mut Runtime, a: &[Value]| {
        let id = e.world()?.id(&a[0])?;
        let send_initial = a.get(1).map(bool_arg).transpose()?.unwrap_or(true);
        let asset = props::object_id(e, vm, id, "m_Asset")?;
        let mut m = manager(e)?;
        if m.active.contains(&id) {
            return Err(host("reentrant VFX Reinit during callback"));
        }
        m.instances.remove(&id);
        if !send_initial && let Some(asset) = asset {
            m.instances.insert(id, Instance { asset, started: true, ..Instance::default() });
        }
        Ok(None)
    };
    on(vm, e, fx, &["Reinit"], 0, false, reset);
    if !super::super::is_2019(&e.unity_version) {
        on(vm, e, fx, &["Reinit"], 1, false, reset);
    }
}

#[cfg(test)]
mod timeline_tests {
    use super::State;

    #[test]
    fn delays_wrap_and_finish_without_clock_drift() {
        let mut s = State {
            phase: 1,
            before: 0.25,
            duration: 0.5,
            after: 0.125,
            loop_count: 3,
            ..State::default()
        };
        assert!(s.advance(0.125).unwrap());
        assert_eq!((s.phase, s.new_loop), (1, false));
        assert!(s.advance(0.125).unwrap());
        assert_eq!((s.phase, s.new_loop), (2, true));
        assert!(s.advance(0.5).unwrap());
        assert_eq!((s.phase, s.new_loop), (3, false));
        assert!(s.advance(1.25).unwrap());
        assert_eq!(
            (s.phase, s.loop_index, s.new_loop, s.total),
            (2, 2, true, 2.)
        );
        assert!(!s.advance(0.625).unwrap());
        assert_eq!((s.phase, s.loop_index, s.total), (0, 3, 2.625));
    }

    #[test]
    fn zero_duration_and_large_steps_are_bounded() {
        let mut s = State {
            phase: 2,
            loop_count: -1,
            ..State::default()
        };
        assert!(!s.advance(0.).unwrap());
        s.phase = 2;
        s.duration = 0.125;
        assert!(s.advance(10000.).unwrap());
        assert_eq!((s.phase, s.loop_index, s.new_loop), (2, 80000, true));
        s.duration = f32::NAN;
        assert!(s.advance(0.).is_err());
    }
}
