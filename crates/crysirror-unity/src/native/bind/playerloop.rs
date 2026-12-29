// SPDX-License-Identifier: MPL-2.0
//! `PlayerLoop` (2018.1+ `Experimental.LowLevel`, 2019.3+ `LowLevel`). The
//! default loop lists the phase structs of `UnityEngine.PlayerLoop` and their
//! nested system types in declaration order. Once the game sets a loop, each
//! frame walks it: engine systems run their native step where they appear
//! and managed `updateDelegate`s run in place.
use super::on;
use crate::native::{Engine, R, Shared, host, lifecycle};
use crysirror_dotnet::clr::{MethodHandle, Runtime, TypeHandle, Value, heap::RootedObject, value::StructValue};

// Both Mono and IL2CPP enumerate actual player types. Older players
// begin at Initialization and have no TimeUpdate declaration.
pub(crate) const PHASES: [&str; 8] = ["TimeUpdate", "Initialization", "EarlyUpdate", "FixedUpdate", "PreUpdate", "Update", "PreLateUpdate", "PostLateUpdate"];

#[derive(Clone)]
pub(crate) struct Entry {
    /// Simple name of the system type (`ScriptRunBehaviourUpdate`), empty for
    /// the root and for systems without a type.
    pub name: String,
    pub ty: Option<TypeHandle>,
    pub delegate: Option<std::sync::Arc<RootedObject>>,
    pub update_fn: isize,
    pub condition_fn: isize,
    /// Descendant count (the flattened subtree size), as Unity stores it.
    pub children: i32,
}

#[derive(Default)]
pub(crate) struct Loop {
    pub custom: Option<Vec<Entry>>,
}

impl Engine {
    pub(crate) fn player_loop(&self) -> R<std::sync::MutexGuard<'_, Loop>> {
        self.player_loop.try_lock().map_err(|_| host("reentrant player loop lock"))
    }
}

fn namespace(e: &Engine, vm: &Runtime) -> &'static str {
    let _ = vm;
    if e.unity_version.starts_with("2018") || e.unity_version.starts_with("2019.1") || e.unity_version.starts_with("2019.2") {
        "UnityEngine.Experimental.PlayerLoop"
    } else {
        "UnityEngine.PlayerLoop"
    }
}

fn internal_type(e: &Engine) -> &'static str {
    if e.unity_version.starts_with("2018") || e.unity_version.starts_with("2019.1") || e.unity_version.starts_with("2019.2") {
        "UnityEngine.Experimental.LowLevel.PlayerLoopSystemInternal"
    } else {
        "UnityEngine.LowLevel.PlayerLoopSystemInternal"
    }
}

fn simple(name: &str) -> String {
    name.rsplit(['/', '+', '.']).next().unwrap_or(name).to_owned()
}

/// The default loop, preorder-flattened.
fn default_loop(e: &Engine, vm: &mut Runtime) -> R<Vec<Entry>> {
    let ns = namespace(e, vm);
    let mut phases = Vec::new();
    for phase in PHASES {
        let Ok(ty) = e.managed_type(vm, &format!("{ns}.{phase}")) else { continue };
        let asm = vm.assembly(ty.assembly)?;
        let mut nested: Vec<u32> = asm.nested_types.iter().filter(|(_, outer)| *outer == ty.token).map(|(n, _)| *n).collect();
        nested.sort_unstable();
        let mut subs = Vec::new();
        for t in nested {
            let name = asm.type_name(t)?;
            subs.push(Entry { name: simple(&name), ty: Some(TypeHandle::new(ty.assembly, t)), delegate: None, update_fn: 1, condition_fn: 0, children: 0 });
        }
        phases.push((Entry { name: phase.to_owned(), ty: Some(ty), delegate: None, update_fn: 0, condition_fn: 0, children: subs.len() as i32 }, subs));
    }
    let expected = PHASES.len() - usize::from(!phases.iter().any(|(entry, _)| entry.name == "TimeUpdate"));
    if phases.len() != expected {
        e.warn(format!("player loop: {} of {expected} phase types found under {ns}", phases.len()));
    }
    let total: usize = phases.iter().map(|(_, subs)| 1 + subs.len()).sum();
    let mut out = vec![Entry { name: String::new(), ty: None, delegate: None, update_fn: 0, condition_fn: 0, children: total as i32 }];
    for (p, subs) in phases {
        out.push(p);
        out.extend(subs);
    }
    Ok(out)
}

fn to_array(e: &Engine, vm: &mut Runtime, entries: &[Entry]) -> R<Value> {
    let layout = e.layouts.get(vm, internal_type(e))?;
    let names: Vec<String> = layout.fields.iter().map(|f| vm.assembly(f.assembly).and_then(|a| a.field(f.token)).map(|d| d.name.clone()).unwrap_or_default()).collect();
    let mut values = Vec::with_capacity(entries.len());
    for en in entries {
        let mut s = match vm.default_value(&layout.ty)? {
            Value::Struct(s) => *s,
            _ => StructValue::new(layout.ty.clone()),
        };
        let ty = match &en.ty {
            Some(t) => Value::Object(vm.type_object(t)?),
            None => Value::Null,
        };
        for (f, n) in layout.fields.iter().zip(&names) {
            let v = match n.as_str() {
                "type" => ty.clone(),
                "updateDelegate" => en.delegate.as_ref().map_or(Value::Null, |d| Value::Object(d.object())),
                "updateFunction" => Value::NativeInt(en.update_fn),
                "loopConditionFunction" => Value::NativeInt(en.condition_fn),
                "numSubSystems" => Value::I32(en.children),
                _ => continue,
            };
            s.fields.insert(f.clone(), v);
        }
        values.push(Value::Struct(Box::new(s)));
    }
    Ok(Value::Object(vm.new_array(layout.ty, values)?))
}

fn from_array(e: &Engine, vm: &mut Runtime, array: &Value) -> R<Vec<Entry>> {
    let layout = e.layouts.get(vm, internal_type(e))?;
    let names: Vec<String> = layout.fields.iter().map(|f| vm.assembly(f.assembly).and_then(|a| a.field(f.token)).map(|d| d.name.clone()).unwrap_or_default()).collect();
    let mut out = Vec::new();
    for v in vm.array_values(array)? {
        let Value::Struct(s) = v else { return Err(host("PlayerLoopSystemInternal element")) };
        let mut en = Entry { name: String::new(), ty: None, delegate: None, update_fn: 0, condition_fn: 0, children: 0 };
        for (f, n) in layout.fields.iter().zip(&names) {
            let Some(v) = s.fields.get(f) else { continue };
            match n.as_str() {
                "type" => {
                    en.ty = vm.type_of_object(v)?;
                    if let Some(t) = &en.ty {
                        en.name = simple(&vm.type_name(t)?);
                    }
                }
                "updateDelegate" => {
                    if let Value::Object(o) = v {
                        en.delegate = Some(std::sync::Arc::new(vm.root(*o)?));
                    }
                }
                "updateFunction" => en.update_fn = match v { Value::NativeInt(p) => *p, _ => 0 },
                "loopConditionFunction" => en.condition_fn = match v { Value::NativeInt(p) => *p, _ => 0 },
                "numSubSystems" => en.children = v.as_i32()?,
                _ => {}
            }
        }
        out.push(en);
    }
    Ok(out)
}

fn invoke_delegate(e: &Engine, vm: &mut Runtime, d: &Value) -> R<()> {
    let ty = vm.runtime_type(d)?;
    let method = {
        let asm = vm.assembly(ty.assembly)?;
        let def = asm.type_def(ty.token)?;
        def.methods.iter().copied().find(|&t| asm.method(t).is_ok_and(|m| m.name == "Invoke"))
    };
    let Some(t) = method else { return Err(host("player loop delegate without Invoke")) };
    lifecycle::guarded(e, vm, "PlayerLoop update delegate", |vm| vm.invoke(MethodHandle::new(ty.assembly, t), std::slice::from_ref(d)))?;
    Ok(())
}

/// Native work of an engine system, by phase and system name.
pub(super) fn native_step(e: &Engine, vm: &mut Runtime, phase: &str, system: &str) -> R<()> {
    match (phase, system) {
        ("EarlyUpdate", "ScriptRunDelayedStartupFrame") => lifecycle::run_starts(e, vm),
        ("EarlyUpdate", "UpdateInputManager") => super::runtime::native_events::phase(e, vm, 1),
        ("FixedUpdate", "ScriptRunBehaviourFixedUpdate") => {
            super::physics2d::low_level::run_phase(e,vm,super::physics2d::low_level::Phase::BeforeFixedScripts)?;
            super::runtime::native_events::phase(e, vm, 2)?;
            lifecycle::run_starts(e, vm)?;
            lifecycle::broadcast(e, vm, "FixedUpdate")
        }
        ("FixedUpdate", "PhysicsFixedUpdate") => super::physics::body::fixed(e, vm),
        ("FixedUpdate", "Physics2DFixedUpdate") => {
            if !e.since(6000,5) {
                super::physics2d::low_level::run_phase(e,vm,super::physics2d::low_level::Phase::Fixed)?;
            }
            super::physics2d::fixed(e, vm)
        }
        ("FixedUpdate","PhysicsCore2DFixedUpdate") if e.since(6000,5) =>
            super::physics2d::low_level::run_phase(e,vm,super::physics2d::low_level::Phase::Fixed),
        ("PreUpdate","Physics2DUpdate") if !e.since(6000,5) =>
            super::physics2d::low_level::run_phase(e,vm,super::physics2d::low_level::Phase::Update),
        ("PreUpdate","PhysicsCore2DUpdate") if e.since(6000,5) =>
            super::physics2d::low_level::run_phase(e,vm,super::physics2d::low_level::Phase::Update),
        ("PreLateUpdate","Physics2DLateUpdate") if !e.since(6000,5) =>
            super::physics2d::low_level::run_phase(e,vm,super::physics2d::low_level::Phase::Late),
        ("PreLateUpdate","PhysicsCore2DLateUpdate") if e.since(6000,5) =>
            super::physics2d::low_level::run_phase(e,vm,super::physics2d::low_level::Phase::Late),
        ("FixedUpdate", "DirectorFixedUpdate") => {
            super::playables::system_stage(e, vm, 0)?;
            super::animation::fixed_frame(e, vm)
        }
        ("FixedUpdate", "DirectorFixedUpdatePostPhysics") => super::playables::system_stage(e, vm, 1),
        ("Update", "DirectorUpdate") => super::playables::system_stage(e, vm, 2),
        ("FixedUpdate", "ScriptRunDelayedFixedFrameRate") => {
            lifecycle::run_coroutines(e, vm, lifecycle::CoroutinePhase::Fixed)?;
            super::runtime::native_events::legacy_end_phase(e, vm, 8)
        }
        ("PreUpdate", "UpdateVideo") => super::video::frame(e, vm),
        ("Update", "ScriptRunBehaviourUpdate") => {
            lifecycle::run_starts(e, vm)?;
            lifecycle::broadcast(e, vm, "Update")
        }
        ("Update", "ScriptRunDelayedDynamicFrameRate") => {
            lifecycle::run_invokes(e, vm)?;
            lifecycle::run_coroutines(e, vm, lifecycle::CoroutinePhase::Update)
        }
        ("PreLateUpdate", "AIUpdatePostScript") => super::nav_settings::agent_frame(e, e.clock()?.delta),
        ("PreLateUpdate", "DirectorUpdateAnimationBegin") => {
            super::playables::frame(e, vm)?;
            super::indirect::frame(e)?;
            super::culling::frame(e, vm)?;
            super::animation::frame(e, vm)
        }
        ("PreLateUpdate", "DirectorUpdateAnimationEnd") => {
            super::animation::stream::frame(e, vm)?;
            super::playables::system_stage(e, vm, 4)
        }
        ("PostLateUpdate", "DirectorLateUpdate") => super::playables::system_stage(e, vm, 5),
        ("PreLateUpdate", "UNetUpdate") => super::legacy_network::frame(e, vm),
        ("PreLateUpdate", "ScriptRunBehaviourLateUpdate") => {
            lifecycle::run_starts(e, vm)?;
            lifecycle::broadcast(e, vm, "LateUpdate")?;
            super::runtime::native_events::legacy_end_phase(e, vm, 16)
        }
        ("PostLateUpdate", "PlayerUpdateCanvases") => {
            super::runtime::native_events::phase(e, vm, 4)?;
            lifecycle::will_render_canvases(e, vm)
        }
        ("PostLateUpdate", "ParticleSystemEndUpdateAll") => super::particles::collision::frame(e, vm),
        ("PostLateUpdate", "VFXUpdate") => super::vfx::spawner::frame(e, vm),
        ("PostLateUpdate", "PhysicsSkinnedClothBeginUpdate") => super::cloth::frame(e, vm),
        _ => Ok(()),
    }
}

/// Validate preorder spans before replacing the live schedule. A sibling
/// must never be consumed as a descendant of the preceding node.
pub(crate) fn validate(entries: &[Entry]) -> Result<(), &'static str> {
    if entries.is_empty() {
        return Err("empty player loop");
    }
    let mut ends = vec![entries.len()];
    for (i, entry) in entries.iter().enumerate() {
        while ends.last() == Some(&i) {
            ends.pop();
        }
        if entry.children < 0
            || ends.len() > 129
            || (i == 0 && entry.children as usize + 1 != entries.len())
        {
            return Err("invalid player loop subtree");
        }
        let end = i + 1 + entry.children as usize;
        if ends.last().is_none_or(|parent| end > *parent) {
            return Err("player loop exceeds parent");
        }
        if entry.children > 0 {
            ends.push(end);
        }
    }
    Ok(())
}

/// One frame over the game's loop. Returns false when no loop was set.
pub(crate) fn run(e: &Engine, vm: &mut Runtime) -> R<bool> {
    #[cfg(feature = "il2cpp-guest")]
    if crate::player_il2cpp::run_registered_loop(e, vm)? { return Ok(true); }
    let Some(entries) = e.player_loop()?.custom.clone() else { return Ok(false) };
    run_entries(e, vm, &entries, &mut |_,_| Ok(false))?;
    Ok(true)
}

/// The guest and CLR loops share the same native schedule. A foreign
/// delegate belongs to its own runtime, so dispatch it by entry index.
pub(crate) fn run_entries(
    e: &Engine,
    vm: &mut Runtime,
    entries: &[Entry],
    dispatch: &mut dyn FnMut(usize, &mut Runtime) -> R<bool>,
) -> R<()> {
    fn walk(
        e: &Engine, vm: &mut Runtime, entries: &[Entry], at: &mut usize,
        phase: &str, depth: usize,
        dispatch: &mut dyn FnMut(usize, &mut Runtime) -> R<bool>,
    ) -> R<()> {
        if depth > 128 { return Err(host("PlayerLoop nesting limit")); }
        let index = *at;
        let en = &entries[index];
        let end = (index + 1 + en.children.max(0) as usize).min(entries.len());
        let phase = if depth == 1 { en.name.as_str() } else { phase };
        let mut step = || {
            if let Some(d) = &en.delegate {
                invoke_delegate(e, vm, &Value::Object(d.object()))?;
            } else if !dispatch(index, vm)? && depth >= 2 && en.update_fn != 0 {
                native_step(e, vm, phase, &en.name)?;
            }
            let mut pos = index + 1;
            while pos < end {
                walk(e, vm, entries, &mut pos, phase, depth + 1, dispatch)?;
            }
            Ok(())
        };
        if depth == 1 && phase == "FixedUpdate" {
            crate::native::clock::fixed_updates(e, &mut step)?;
        } else {
            step()?;
        }
        *at = end;
        Ok(())
    }
    let mut at = 0;
    while at < entries.len() {
        walk(e, vm, entries, &mut at, "", 0, dispatch)?;
    }
    Ok(())
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    for owner in ["UnityEngine.LowLevel.PlayerLoop", "UnityEngine.Experimental.LowLevel.PlayerLoop"] {
        on(vm, e, owner, &["GetDefaultPlayerLoopInternal"], 0, true, |e, vm, _| {
            let d = default_loop(e, vm)?;
            to_array(e, vm, &d).map(Some)
        });
        on(vm, e, owner, &["GetCurrentPlayerLoopInternal"], 0, true, |e, vm, _| {
            let current = e.player_loop()?.custom.clone();
            let d = match current {
                Some(c) => c,
                None => default_loop(e, vm)?,
            };
            to_array(e, vm, &d).map(Some)
        });
        on(vm, e, owner, &["SetPlayerLoopInternal"], 1, true, |e, vm, a| {
            let entries = if a[0].is_null() { default_loop(e, vm)? } else { from_array(e, vm, &a[0])? };
            validate(&entries).map_err(host)?;
            e.player_loop()?.custom = Some(entries);
            Ok(None)
        });
    }
}

#[test]
#[ignore = "set UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION to an original Mono player"]
fn original_player_loop_phases_round_trip() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = crate::native::session::empty_engine(&version, [640,480]);
    crate::native::bind::install(&mut vm, &e);
    let loop_type = internal_type(&e).strip_suffix("SystemInternal").unwrap();
    let get = |vm: &mut Runtime, method| -> anyhow::Result<Value> {
        Ok(vm.invoke_static(core, loop_type, method, &[])?.unwrap())
    };
    let default = get(&mut vm, "GetDefaultPlayerLoopInternal")?;
    let _root = vm.root(default.as_object()?)?;
    let entries = from_array(&e, &mut vm, &default)?;
    assert_eq!(entries[0].children as usize, entries.len() - 1);
    let mut roots = Vec::new();
    let mut i = 1;
    while i < entries.len() {
        roots.push(entries[i].name.as_str());
        i += 1 + entries[i].children as usize;
    }
    assert_eq!(i, entries.len());
    if matches!(version.split('.').next(), Some("2020" | "2021" | "2022" | "2023" | "6000")) {
        assert_eq!(roots, PHASES);
        assert_eq!(entries[2].name, "WaitForLastPresentationAndUpdateTime");
        if version.starts_with("2020.") {
            // In 2020.3 ProfilerStartFrame is nested under EarlyUpdate.
            assert_eq!(entries[1].children, 1);
            let start = entries.iter().position(|e| e.name == "EarlyUpdate").unwrap();
            assert!(entries[start+1..=start+entries[start].children as usize].iter().any(|e| e.name == "ProfilerStartFrame"));
        } else {
            assert_eq!(entries[1].children, 2);
            assert_eq!(entries[3].name, "ProfilerStartFrame");
        }
    } else {
        assert!(version.starts_with("2019.") || version.starts_with("2018."));
        assert_eq!(roots, PHASES[1..]);
    }
    vm.invoke_static(core, loop_type, "SetPlayerLoopInternal", &[default])?;
    let restored = if loop_type.starts_with("UnityEngine.Experimental.") {
        // These players expose GetDefault and Set, without GetCurrent.
        e.player_loop()?.custom.clone().expect("SetPlayerLoopInternal applied")
    } else {
        let current = get(&mut vm, "GetCurrentPlayerLoopInternal")?;
        from_array(&e, &mut vm, &current)?
    };
    // A bad descendant count must fail atomically, leaving the active
    // schedule and its delegates intact on every player version.
    let mut invalid = entries.clone();
    invalid[1].children = entries.len() as i32;
    let bad = to_array(&e,&mut vm,&invalid)?;
    assert!(vm.invoke_static(core,loop_type,"SetPlayerLoopInternal",&[bad]).is_err());
    assert_eq!(e.player_loop()?.custom.as_ref().unwrap()[1].children, entries[1].children);
    assert_eq!(restored.len(), entries.len());
    for (a, b) in restored.iter().zip(&entries) {
        assert_eq!((&a.ty, a.children, a.update_fn), (&b.ty, b.children, b.update_fn));
    }
    Ok(())
}
