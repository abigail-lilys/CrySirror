// SPDX-License-Identifier: MPL-2.0
//! SceneManager, Scene and AsyncOperation. Loads requested during a frame
//! complete at the start of the next frame, as in the player; Single loads
//! destroy every non-persistent scene first.
mod legacy_application;
mod source;
pub(in crate::native::bind) mod handle;
mod modern_mono;
mod modern_mono_metadata;
mod modern_mono_move;
mod modern_mono_operations;
mod roots_607;
#[cfg(test)]
mod modern_mono_tests;
#[cfg(test)]
mod modern_mono_operations_tests;
#[cfg(test)]
mod modern_mono_load_tests;
use source::SceneSource;
use super::on;
use crate::native::{
    Engine, R, Shared, anyhow_err,
    bind::core::scene_value,
    host, lifecycle, loader,
    math::{bool_arg, boolean, put},
    text,
};
use crysirror_dotnet::clr::{ObjectRef, Runtime, Value, heap::RootedObject};

pub(crate) fn release_operation_handle(e: &Engine, ptr: isize) -> R<()> {
    if ptr != 0 {
        e.ops.lock().map_err(|_| host("operation lock"))?.0.remove(&ptr);
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct Operation {
    pub done: bool,
    pub progress: f32,
    pub allow_activation: bool,
    pub(crate) scene_load: bool,
    pub priority: i32,
    pub result: Option<RootedObject>,
    pub results: Vec<RootedObject>,
    pub wrapper: Option<RootedObject>,
    pub owner_heap: u64,
    pub native_pending: bool,
    pub resource_async: Option<super::assets::resources_async::ResourceLoad>,
    /// Non-rooted managed identity after an original wrapper takes ownership.
    pub native_owner: Option<ObjectRef>,
    /// Completes at the start of the next frame.
    pub deferred: bool,
    pub(super) window_move: Option<(isize, [i32; 2])>,
    pub skip_bundle_checks: bool,
    pub bundle_check_mask: i32,
    pub legacy_2017_bundle: Option<super::assets::request_2017::Pending>,
    pub(crate) local_resources_2017: Option<super::assets::resources_2017::Pending>,
}

#[derive(Clone)]
enum SceneAction {
    Load { source: SceneSource, additive: bool, handle: i32 },
    Unload(i32),
}
#[derive(Clone)]
pub(crate) struct SceneRequest {
    action: SceneAction,
    must_complete_next_frame: bool,
    // The early void LoadLevel API queues a scene with no managed handle.
    op: Option<isize>,
}

impl Engine {
    pub(crate) fn new_operation(&self, vm: &mut Runtime, managed: &str, op: Operation) -> R<(ObjectRef, isize)> {
        let ty = self.managed_type(vm, managed)?;
        let obj = vm.new_object(&ty)?;
        let rooted = vm.root(obj)?;
        let mut t = self.ops.lock().map_err(|_| host("operation lock"))?;
        t.1 += 1;
        let id = t.1;
        t.0.insert(id, Operation { wrapper: Some(rooted), owner_heap: vm.heap.id(), allow_activation: true, ..op });
        drop(t);
        vm.set_field(obj, operation_pointer_field(self, vm), Value::NativeInt(id))?;
        Ok((obj, id))
    }
    pub(crate) fn with_op<T>(&self, id: isize, f: impl FnOnce(&mut Operation) -> T) -> R<T> {
        let mut t = self.ops.lock().map_err(|_| host("operation lock"))?;
        let op = t.0.get_mut(&id).ok_or_else(|| host("released AsyncOperation"))?;
        Ok(f(op))
    }
    /// Complete an operation on the next frame, as the player completes
    /// asynchronous loads (results are already available to `asset`).
    pub(crate) fn defer_op(&self, id: isize) -> R<()> {
        self.with_op(id, |o| {
            o.deferred = true;
            o.progress = 0.9;
        })
    }
    pub(super) fn move_window(&self, vm: &mut Runtime, target: (isize, [i32; 2]), pointer: bool) -> R<Value> {
        if pointer {
            let id = modern_mono_operations::allocate_operation(self, vm, false, |id| {
                self.with_op(id, |op| op.window_move = Some(target))?;
                self.defer_op(id)
            })?;
            Ok(Value::NativeInt(id))
        } else {
            let op = Operation { window_move: Some(target), ..Default::default() };
            let (obj, id) = self.new_operation(vm, "UnityEngine.AsyncOperation", op)?;
            self.defer_op(id)?;
            Ok(Value::Object(obj))
        }
    }
    /// Complete the operations deferred during the previous frame.
    pub(crate) fn complete_deferred(&self, vm: &mut Runtime) -> R<()> {
        let frame = self.clock()?.frame;
        let ids: Vec<isize> = {
            let t = self.ops.lock().map_err(|_| host("operation lock"))?;
            let mut ids: Vec<isize> = t.0.iter().filter(|(_, o)| o.deferred && !o.done && o.resource_async.as_ref().is_none_or(|r| r.created_frame != frame)).map(|(&id, _)| id).collect();
            ids.sort_unstable();
            ids
        };
        for id in ids {
            if super::assets::resources_async::discard_unclaimed(self, id)? {
                continue;
            }
            let (movement, unclaimed) = self.with_op(id, |o| {
                o.deferred = false;
                (o.window_move.take(), o.native_pending)
            })?;
            if let Some(target) = movement {
                if unclaimed {
                    self.ops.lock().map_err(|_| host("operation lock"))?.0.remove(&id);
                    continue;
                }
                self.gfx()?.main_window = target;
            }
            self.complete_op(vm, id)?;
        }
        Ok(())
    }
    /// Mark an operation complete and raise its `completed` event.
    pub(crate) fn complete_op(&self, vm: &mut Runtime, id: isize) -> R<()> {
        if super::assets::request_2017::active(self) {
            super::assets::request_2017::finish(self, vm, id)?;
        }
        super::assets::resources_async::publish(self, vm, id)?;
        super::assets::resources_2017::finish(self, vm, id)?;
        let (wrapper, release_root) = self.with_op(id, |o| {
            o.done = true;
            o.progress = 1.0;
            (o.wrapper.as_ref().map(|w| w.object()), o.native_owner.is_some())
        })?;
        let result: R<()> = (|| {
            if let Some(w) = wrapper {
                let ty = vm.runtime_type(&Value::Object(w))?;
                if let Some(m) = crate::player_scene::message(vm, &ty, "InvokeCompletionEvent").map_err(anyhow_err)? {
                    lifecycle::guarded(self, vm, "AsyncOperation.completed", |vm| vm.invoke(m, &[Value::Object(w)]))?;
                }
            }
            Ok(())
        })();
        if release_root {
            // Keep the wrapper alive during completion; then let real guest
            // references, not the operation table, decide its lifetime.
            let mut t = self.ops.lock().map_err(|_| host("operation lock"))?;
            if let Some(op) = t.0.get_mut(&id) { op.wrapper = None; }
        }
        result?;
        super::tasks::operation_done(self, vm, id)
    }
}

pub(super) fn operation_pointer_field(e: &Engine, vm: &Runtime) -> &'static str {
    use crate::player::legacy3::{UNITY_32, UNITY_33, UNITY_34, UNITY_35, original_main_data_engine};
    let version = e.unity_version.as_str();
    if matches!(version, "3.0.0f5" | "3.1.0f4" | UNITY_32 | UNITY_33 | UNITY_34 | UNITY_35)
        && original_main_data_engine(vm, version).is_some()
    {
        "m_AsyncOperation"
    } else {
        "m_Ptr"
    }
}

fn op_id(e: &Engine, vm: &mut Runtime, this: &Value) -> R<isize> {
    let field = operation_pointer_field(e, vm);
    match vm.get_field(this.as_object()?, field)? {
        Value::NativeInt(p) => Ok(p),
        other => Err(host(format!("AsyncOperation {field} {}", other.kind()))),
    }
}

pub(crate) fn can_stream(e: &Engine, vm: &Runtime, identifier: &Value) -> R<bool> {
    match identifier {
        Value::I32(i) => Ok(SceneSource::index(e, *i).is_some()),
        Value::Null => Ok(false),
        other => Ok(SceneSource::named(e, &text(vm, other)?)?.is_some()),
    }
}

fn handle_arg(e: &Engine, vm: &mut Runtime, v: &Value) -> R<i32> {
    let ty = e.layouts.get(vm, handle::SCENE)?.ty;
    handle::scene_id(vm, &ty, v)
}

fn scene_loading_state(e: &Engine, h: i32) -> R<i32> {
    let w = e.world()?;
    let q = e.scene_requests.lock().map_err(|_| host("scene requests"))?;
    let loaded = w.scene(h).is_some_and(|s| s.loaded);
    let loading = q.iter().any(|r| matches!(r.action, SceneAction::Load { handle, .. } if handle == h));
    let unloading = w.scene(h).is_some() && queued_unload(&q, h);
    Ok(if unloading { 3 } else if loaded { 2 } else if loading { 1 } else { 0 })
}

fn invoke_scene_event(e: &Engine, vm: &mut Runtime, name: &str, args: Vec<Value>) -> R<()> {
    let ty = e.managed_type(vm, "UnityEngine.SceneManagement.SceneManager")?;
    let asm = vm.assembly(ty.assembly)?;
    let def = asm.type_def(ty.token)?.clone();
    for &t in &def.methods {
        let m = asm.method(t)?;
        if m.name == name && !m.signature.has_this && m.signature.params.len() == args.len() {
            let h = crysirror_dotnet::clr::MethodHandle::new(ty.assembly, t);
            lifecycle::guarded(e, vm, name, |vm| vm.invoke(h, &args))?;
            return Ok(());
        }
    }
    Ok(())
}

/// Load a resolved scene into a new handle. The build index of a streamed
/// level is -1; its object file is the level CAB, independent of its path.
fn load_requested(e: &Engine, vm: &mut Runtime, source: SceneSource, additive: bool, handle: i32) -> R<i32> {
    let (_, _, file) = source.file(e)?;
    let previous = e.world()?.active_scene;
    let legacy_single = !additive && crate::player_objects::win64_mono_scene17(
        vm, &e.unity_version, e.build_target.unwrap_or(-1),
    ).is_some();
    if !additive { unload_all(e, vm, legacy_single)?; }
    let early_active = (legacy_single && previous != handle).then_some(previous);
    let file = source::instance_file(e, file)?;
    if !additive || e.world()?.scene(previous).is_none_or(|s| !s.loaded) {
        e.world()?.active_scene = handle;
    }
    if let Err(err) = load_file_into(e, vm, file, handle, additive, early_active) {
        crate::native::realtime_gi_2017::release_scene(e, handle)?;
        // Leave no publicly loaded empty scene when a file cannot be decoded.
        let mut w = e.world()?;
        w.scenes.retain(|s| s.handle != handle);
        if w.active_scene == handle {
            w.active_scene = w.scenes.iter().find(|s| s.loaded).map_or(0, |s| s.handle);
        }
        drop(w);
        super::auto::release_scene(e, handle)?;
        return Err(err);
    }
    if early_active.is_none() && previous != e.world()?.active_scene
        && !legacy_application::historical_level_messages(e, vm)
    {
        let old = scene_value(e, vm, previous)?;
        let new = scene_value(e, vm, handle)?;
        invoke_scene_event(e, vm, "Internal_ActiveSceneChanged", vec![old, new])?;
    }
    Ok(handle)
}

/// Bootstrap the first player scene into the handle created by Session.
pub(crate) fn load_into(e: &Engine, vm: &mut Runtime, index: i32, handle: i32) -> R<()> {
    let (_, _, file) = SceneSource::Build(index).file(e)?;
    load_file_into(e, vm, file, handle, false, None)
}

fn load_file_into(
    e: &Engine, vm: &mut Runtime, file: usize, handle: i32, additive: bool,
    early_active: Option<i32>,
) -> R<()> {
    super::auto::release_scene(e, handle)?;
    if let Some(s) = e.world()?.scene_mut(handle) { s.source_file = Some(file); }
    let gos = loader::load_scene(e, vm, file, handle)?;
    if let Some(s) = e.world()?.scene_mut(handle) {
        s.loaded = true;
    }
    {
        let mut clock = e.clock.lock().map_err(|_| host("clock"))?;
        clock.level_load_time = clock.time;
        clock.reset_smoothing = true;
    }
    let scripts = lifecycle::scripts_of(e, &gos)?;
    lifecycle::activate(e, vm, &scripts)?;
    if legacy_application::historical_level_messages(e, vm) {
        let index = e.world()?.scene(handle).map_or(-1, |s| s.build_index);
        legacy_application::level_loaded(e, vm, index)?;
    } else {
        if let Some(old) = early_active {
            let active = e.world()?.active_scene;
            if active != old {
                let (old, new) = (scene_value(e, vm, old)?, scene_value(e, vm, active)?);
                invoke_scene_event(e, vm, "Internal_ActiveSceneChanged", vec![old, new])?;
            }
        }
        let scene = scene_value(e, vm, handle)?;
        invoke_scene_event(e, vm, "Internal_SceneLoaded", vec![scene, Value::I32(i32::from(additive))])?;
    }
    Ok(())
}

fn unload_scene(e: &Engine, vm: &mut Runtime, handle: i32, legacy_single: bool) -> R<()> {
    let roots = e.world()?.roots(handle);
    for r in roots {
        lifecycle::destroy_now(e, vm, r)?;
    }
    crate::native::realtime_gi_2017::release_scene(e, handle)?;
    // Early Win64 Single replacement keeps isLoaded through the unload callback.
    if !legacy_single && let Some(s) = e.world()?.scene_mut(handle) {
        s.loaded = false;
    }
    let notified = if legacy_application::historical_level_messages(e, vm) {
        Ok(())
    } else {
        let scene = scene_value(e, vm, handle)?;
        invoke_scene_event(e, vm, "Internal_SceneUnloaded", vec![scene])
    };
    e.world()?.scenes.retain(|s| s.handle != handle);
    super::auto::release_scene(e, handle)?;
    super::runtime_services::content::retire_content_scene(e, vm, handle)?;
    notified
}

fn unload_all(e: &Engine, vm: &mut Runtime, legacy_single: bool) -> R<()> {
    let handles: Vec<i32> = e.world()?.scenes.iter().filter(|s| s.loaded).map(|s| s.handle).collect();
    for h in handles {
        unload_scene(e, vm, h, legacy_single)?;
    }
    Ok(())
}

fn unload_selected(e: &Engine, vm: &mut Runtime, handle: i32) -> R<()> {
    let replacement = {
        let w = e.world()?;
        if !w.scene(handle).is_some_and(|s| s.loaded) { return Ok(()); }
        let Some(other) = w.scenes.iter().find(|s| s.loaded && s.handle != handle) else { return Ok(()); };
        (w.active_scene == handle).then_some(other.handle)
    };
    unload_scene(e, vm, handle, false)?;
    if let Some(next) = replacement {
        e.world()?.active_scene = next;
        let old = scene_value(e, vm, handle)?;
        let active = scene_value(e, vm, next)?;
        invoke_scene_event(e, vm, "Internal_ActiveSceneChanged", vec![old, active])?;
    }
    Ok(())
}

fn unload_ready(e: &Engine, h: i32) -> R<bool> {
    let w = e.world()?;
    let queue = e.scene_requests.lock().map_err(|_| host("scene requests"))?;
    let unloading = |id| queued_unload(&queue, id);
    Ok(w.scene(h).is_some_and(|s| s.loaded) && !unloading(h)
        && w.scenes.iter().any(|s| s.loaded && s.handle != h && !unloading(s.handle)))
}

fn enqueue_unload(e: &Engine, h: i32, op: isize) -> R<()> {
    e.scene_requests.lock().map_err(|_| host("scene requests"))?.push_back(SceneRequest {
        action: SceneAction::Unload(h), must_complete_next_frame: false, op: Some(op),
    });
    Ok(())
}

fn request_unload(e: &Engine, vm: &mut Runtime, h: i32, immediately: bool) -> R<Option<Value>> {
    if !unload_ready(e, h)? {
        return Ok(Some(Value::Null));
    }
    let (obj, op) = e.new_operation(vm, "UnityEngine.AsyncOperation", Operation::default())?;
    if immediately {
        unload_selected(e, vm, h)?;
        e.complete_op(vm, op)?;
    } else {
        enqueue_unload(e, h, op)?;
    }
    Ok(Some(Value::Object(obj)))
}

/// ContentLoadInterface supplies its own serialized file and scene name,
/// but shares activation, lifecycle, teardown and notification ordering.
pub(super) fn queue_content_scene(e: &Engine, name: &str, file: usize, additive: bool) -> R<i32> {
    let source = SceneSource::Bundle { path: name.to_owned(), file };
    let mut world = e.world()?;
    let mut queue = e.scene_requests.lock().map_err(|_| host("scene requests"))?;
    let handle = world.new_scene(name, name, -1);
    queue.push_back(SceneRequest {
        action: SceneAction::Load { source, additive, handle },
        must_complete_next_frame: false, op: None,
    });
    Ok(handle)
}

pub(super) fn queue_content_unload(e: &Engine, handle: i32) -> R<bool> {
    if !unload_ready(e, handle)? { return Ok(false); }
    e.scene_requests.lock().map_err(|_| host("scene requests"))?.push_back(SceneRequest {
        action: SceneAction::Unload(handle), must_complete_next_frame: false, op: None,
    });
    Ok(true)
}

/// Advance scene operations from the previous frame. Leave the unprocessed
/// queue visible during callbacks: a queued unload already affects public
/// Scene.isLoaded, although its hierarchy remains active until teardown.
pub(crate) fn process_requests(e: &Engine, vm: &mut Runtime) -> R<()> {
    super::runtime_services::content::integrate_content(e, vm)?;
    let (count, forced) = {
        let queue = e.scene_requests.lock().map_err(|_| host("scene requests"))?;
        (queue.len(), queue.iter().rposition(|r| r.must_complete_next_frame))
    };
    for i in 0..count {
        let request = e.scene_requests.lock().map_err(|_| host("scene requests"))?
            .front().cloned().ok_or_else(|| host("scene request disappeared"))?;
        if forced.is_some_and(|until| i <= until) && let Some(op) = request.op {
            // Native forced scene loads drain earlier preload operations
            // before the corresponding scene can enter Awake. Keep the
            // separately verified TextAsset queue in that earlier order.
            super::assets::resources_async::complete_before_scene(e, vm, op)?;
        }
        let result = match request.action {
            SceneAction::Load { source, additive, handle } => {
                if let Some(op) = request.op
                    && forced.is_none_or(|until| i > until)
                    && !e.with_op(op, |o| o.allow_activation)?
                {
                    // Resolve the serialized scene before publishing readiness,
                    // but do not materialize objects or invoke guest callbacks.
                    match source.file(e) {
                        Ok(_) => {
                            e.with_op(op, |o| o.progress = 0.9)?;
                            break;
                        }
                        Err(err) => Err(err),
                    }
                } else {
                    load_requested(e, vm, source, additive, handle).map(|_| ())
                }.inspect_err(|_| {
                    if let Ok(mut w) = e.world() {
                        w.scenes.retain(|s| s.handle != handle);
                    }
                })
            }
            SceneAction::Unload(handle) => unload_selected(e, vm, handle),
        };
        let popped = e.scene_requests.lock().map_err(|_| host("scene requests"))?.pop_front();
        debug_assert!(popped.is_some_and(|r| r.op == request.op));
        result?;
        if let Some(op) = request.op { e.complete_op(vm, op)?; }
    }
    Ok(())
}

fn queued_unload(queue: &std::collections::VecDeque<SceneRequest>, handle: i32) -> bool {
    queue.iter().any(|r| matches!(r.action, SceneAction::Unload(h) if h == handle))
}

fn scene_source(e: &Engine, name: Option<&str>, index: i32) -> R<Option<SceneSource>> {
    let source = match name {
        Some(name) => SceneSource::named(e, name)?,
        None => SceneSource::index(e, index),
    };
    if source.is_none() {
        let index = index.to_string();
        e.warn(format!("Scene '{}' is unavailable in build settings and loaded AssetBundles", name.unwrap_or(&index)));
    }
    Ok(source)
}

fn request(e: &Engine, vm: &mut Runtime, name: &Value, index: i32, additive: bool, must_complete_next_frame: bool) -> R<Option<Value>> {
    let name = if name.is_null() { None } else { Some(text(vm, name)?) };
    let Some(source) = scene_source(e, name.as_deref(), index)? else {
        return Ok(Some(Value::Null));
    };
    if must_complete_next_frame && matches!(super::generated_wrappers::release(&e.unity_version), 1 | 2) {
        // No result is exposed by these overloads, and pre-2.6 frameworks
        // do not declare AsyncOperation. Preserve the normal frame boundary.
        queue_load(e, source, additive, true, None)?;
        return Ok(None);
    }
    let (obj, op) = e.new_operation(vm, "UnityEngine.AsyncOperation", Operation {
        scene_load: true, ..Operation::default()
    })?;
    enqueue_load(e, source, additive, must_complete_next_frame, op)?;
    Ok(Some(Value::Object(obj)))
}

fn enqueue_load(e: &Engine, source: SceneSource, additive: bool, must_complete_next_frame: bool, op: isize) -> R<()> {
    queue_load(e, source, additive, must_complete_next_frame, Some(op))
}

fn queue_load(e: &Engine, source: SceneSource, additive: bool, must_complete_next_frame: bool, op: Option<isize>) -> R<()> {
    // The public Scene is a value type holding a stable handle. Scripts
    // can cache it immediately after LoadScene and wait on that same
    // handle, before the hierarchy becomes reachable on the next frame.
    let (path, index) = match &source {
        SceneSource::Build(i) => (e.build_scenes[*i as usize].as_str(), *i),
        SceneSource::Bundle { path, .. } => (path.as_str(), -1),
    };
    let stem = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".unity");
    let mut world = e.world()?;
    let mut queue = e.scene_requests.lock().map_err(|_| host("scene requests"))?;
    let handle = world.new_scene(stem, path, index);
    queue.push_back(SceneRequest {
        action: SceneAction::Load { source, additive, handle }, must_complete_next_frame, op,
    });
    Ok(())
}

fn exception_win64_mono_scene17(
    vm: &mut Runtime,
    profile: crate::player_objects::Win64MonoScene17,
    index: bool,
    message: &str,
) -> R<crysirror_dotnet::clr::Error> {
    let (class, token) = if index {
        ("System.IndexOutOfRangeException", profile.index_ref)
    } else {
        ("System.ArgumentException", profile.argument_ref)
    };
    if vm.assembly(profile.module)?.type_name(token)? != class {
        return Err(host("Win64 2017 scene exception references the wrong type"));
    }
    let ty = vm.resolve_type(profile.module, token, &[], &[])?;
    if ty.is_builtin() {
        Ok(crysirror_dotnet::clr::Error::Managed {
            type_name: class.into(), message: message.into(), stack_trace: Vec::new(),
        })
    } else {
        vm.guest_exception(&ty, message)
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, binding_spans: Option<&super::binding_spans::Allocator>) {
    let win64_scene17 = crate::player_objects::win64_mono_scene17(
        vm, &e.unity_version, e.build_target.unwrap_or(-1),
    );
    modern_mono_move::install(vm, e);
    let modern_scene_metadata = binding_spans.is_some_and(|allocator| {
        modern_mono_metadata::install(vm, e, allocator)
    });
    legacy_application::install(vm, e);
    const SM: &str = "UnityEngine.SceneManagement.SceneManager";
    on(vm, e, SM, &["LoadSceneAsyncNameIndexInternal"], 4, true, |e, vm, a| {
        // 2017.4: (name, index, isAdditive, mustCompleteNextFrame); 2018+: (name, index, LoadSceneParameters, mustCompleteNextFrame)
        let additive = match &a[2] {
            Value::I32(v) => *v != 0,
            other => e.layouts.read(vm, "UnityEngine.SceneManagement.LoadSceneParameters", other).map(|c| c.first().copied().unwrap_or(0.0) != 0.0)?,
        };
        request(e, vm, &a[0], a[1].as_i32()?, additive, bool_arg(&a[3])?)
    });
    on(vm, e, SM, &["LoadSceneAsyncNameIndexInternal_Injected"], 4, true, |e, vm, a| {
        let additive = e.layouts.read(vm, "UnityEngine.SceneManagement.LoadSceneParameters", &a[2])?.first().copied().unwrap_or(0.0) != 0.0;
        request(e, vm, &a[0], a[1].as_i32()?, additive, bool_arg(&a[3])?)
    });
    on(vm, e, SM, &["get_sceneCount"], 0, true, |e, _, _| Ok(Some(Value::I32(e.world()?.scenes.len() as i32))));
    on(vm, e, SM, &["get_loadedSceneCount"], 0, true, |e, _, _| {
        let w = e.world()?;
        let q = e.scene_requests.lock().map_err(|_| host("scene requests"))?;
        let count = w.scenes.iter().filter(|s| s.loaded && !queued_unload(&q, s.handle)).count();
        Ok(Some(Value::I32(count as i32)))
    });
    on(vm, e, SM, &["get_sceneCountInBuildSettings"], 0, true, |e, _, _| Ok(Some(Value::I32(e.build_scenes.len() as i32))));
    on(vm, e, SM, &["GetActiveScene_Injected", "INTERNAL_CALL_GetActiveScene"], 1, true, |e, vm, a| {
        let h = e.world()?.active_scene;
        let v = scene_value(e, vm, h)?;
        put(vm, &a[0], v)?;
        Ok(None)
    });
    on(vm, e, SM, &["GetActiveScene"], 0, true, |e, vm, _| {
        let h = e.world()?.active_scene;
        Ok(Some(scene_value(e, vm, h)?))
    });
    on(vm, e, SM, &["SetActiveScene_Injected", "INTERNAL_CALL_SetActiveScene"], 1, true, move |e, vm, a| {
        let h = handle_arg(e, vm, &a[0])?;
        let (exists, current, loaded) = {
            let w = e.world()?;
            let q = e.scene_requests.lock().map_err(|_| host("scene requests"))?;
            let scene = w.scene(h);
            (scene.is_some(), w.active_scene,
             scene.is_some_and(|s| s.loaded && !queued_unload(&q, s.handle)))
        };
        if let Some(profile) = win64_scene17 {
            if !exists {
                return Err(exception_win64_mono_scene17(
                    vm, profile, false, "SceneManager.SetActiveScene failed; invalid scene",
                )?);
            }
            if current == h {
                return Ok(boolean(false));
            }
        }
        if loaded && current != h {
            e.world()?.active_scene = h;
            let (old, new) = (scene_value(e, vm, current)?, scene_value(e, vm, h)?);
            invoke_scene_event(e, vm, "Internal_ActiveSceneChanged", vec![old, new])?;
        }
        Ok(boolean(loaded))
    });
    on(vm, e, SM, &["GetSceneAt_Injected", "INTERNAL_CALL_GetSceneAt"], 2, true, move |e, vm, a| {
        let i = a[0].as_i32()?;
        let index = if win64_scene17.is_some() { usize::try_from(i).ok() } else { Some(i.max(0) as usize) };
        let h = {
            let w = e.world()?;
            index.and_then(|index| w.scenes.get(index).map(|s| s.handle))
        };
        if let (Some(profile), None) = (win64_scene17, h) {
            return Err(exception_win64_mono_scene17(
                vm, profile, true, &format!("Scene index \"{i}\" is out of range."),
            )?);
        }
        let scene = scene_value(e, vm, h.unwrap_or(0))?;
        put(vm, &a[1], scene)?;
        Ok(None)
    });
    for (names, by_path) in [
        (["GetSceneByName_Injected", "INTERNAL_CALL_GetSceneByName"], false),
        (["GetSceneByPath_Injected", "INTERNAL_CALL_GetSceneByPath"], true),
    ] {
        on(vm, e, SM, &names, 2, true, move |e, vm, a| {
            let lookup = if win64_scene17.is_some() && a[0].is_null() {
                String::new()
            } else {
                text(vm, &a[0])?
            };
            let h = e.world()?.scenes.iter().find(|s| {
                if win64_scene17.is_some() {
                    !lookup.is_empty() && if by_path {
                        s.path == lookup
                    } else {
                        s.name.eq_ignore_ascii_case(&lookup)
                    }
                } else {
                    s.name.eq_ignore_ascii_case(&lookup) || s.path.eq_ignore_ascii_case(&lookup)
                }
            }).map_or(0, |s| s.handle);
            let scene = scene_value(e, vm, h)?;
            put(vm, &a[1], scene)?;
            Ok(None)
        });
    }
    on(vm, e, SM, &["GetSceneByBuildIndex_Injected", "INTERNAL_CALL_GetSceneByBuildIndex"], 2, true, |e, vm, a| {
        let i = a[0].as_i32()?;
        let h = e.world()?.scenes.iter().find(|s| i >= 0 && s.build_index == i).map_or(0, |s| s.handle);
        let v = scene_value(e, vm, h)?;
        put(vm, &a[1], v)?;
        Ok(None)
    });
    on(vm, e, SM, &["MoveGameObjectToScene_Injected", "INTERNAL_CALL_MoveGameObjectToScene"], 2, true, |e, vm, a| {
        let h = handle_arg(e, vm, &a[1])?;
        let mut w = e.world()?;
        let go = w.id(&a[0])?;
        let old = w.go(go)?.scene;
        if let Some(r) = w.roots_mut(old) {
            r.retain(|&g| g != go);
        }
        if let Some(r) = w.roots_mut(h) {
            r.push(go);
        }
        w.set_scene_recursive(go, h)?;
        Ok(None)
    });
    on(vm, e, SM, &["UnloadSceneAsyncInternal_Injected", "INTERNAL_CALL_UnloadSceneAsyncInternal"], 1, true, move |e, vm, a| {
        let h = handle_arg(e, vm, &a[0])?;
        request_unload(e, vm, h, false)
    });
    on(vm, e, SM, &["UnloadSceneAsyncInternal_Injected"], 2, true, move |e, vm, a| {
        let h = handle_arg(e, vm, &a[0])?;
        request_unload(e, vm, h, false)
    });
    if e.unity_version.starts_with("5.") {
        // Before the async overload, all three forms return a synchronous
        // success flag. Do not allocate an AsyncOperation for these calls.
        let unload = |e: &Engine, vm: &mut Runtime, h: Option<i32>| {
            let Some(h) = h else { return Ok(Some(Value::I32(0))); };
            if !unload_ready(e, h)? { return Ok(Some(Value::I32(0))); }
            unload_selected(e, vm, h)?;
            Ok(Some(Value::I32(1)))
        };
        on(vm, e, SM, &["INTERNAL_CALL_UnloadScene"], 1, true, move |e, vm, a| {
            let h = handle_arg(e, vm, &a[0])?;
            unload(e, vm, Some(h))
        });
        for (ty, name) in [(SM, "UnloadSceneNameIndexInternal"), ("UnityEngine.Application", "UnloadLevel")] {
            on(vm, e, ty, &[name], 2, true, move |e, vm, a| {
                let name = if a[0].is_null() { String::new() } else { text(vm, &a[0])? };
                let index = a[1].as_i32()?;
                let h = e.world()?.scenes.iter().find(|s| {
                    if name.is_empty() { index >= 0 && s.build_index == index }
                    else { s.name.eq_ignore_ascii_case(&name) || s.path.eq_ignore_ascii_case(&name) }
                }).map(|s| s.handle);
                unload(e, vm, h)
            });
        }
    }
    // 2018.x (name, index, immediately, out success); 2019.x adds
    // UnloadSceneOptions before the out parameter.
    for arity in [4usize, 5] {
    on(vm, e, SM, &["UnloadSceneNameIndexInternal"], arity, true, move |e, vm, a| {
        // The public int overload passes a literal empty string beside the
        // build index (e.g. 2019.4.9f1 CoreModule MethodDef 0x06001907).
        let name = if a[0].is_null() { String::new() } else { text(vm, &a[0])? };
        let h = if name.is_empty() {
            let i = a[1].as_i32()?;
            e.world()?.scenes.iter().find(|s| i >= 0 && s.build_index == i).map(|s| s.handle)
        } else {
            let n = name.to_ascii_lowercase();
            e.world()?.scenes.iter().find(|s| s.name.to_ascii_lowercase() == n || s.path.to_ascii_lowercase() == n).map(|s| s.handle)
        };
        let result = match h {
            Some(h) => request_unload(e, vm, h, bool_arg(&a[2])?)?,
            None if arity == 4
                && (!name.is_empty() || a[1].as_i32()? >= 0)
                && let Some(profile) = win64_scene17 =>
            {
                return Err(exception_win64_mono_scene17(vm, profile, false, "Scene to unload is invalid")?);
            }
            None => Some(Value::Null),
        };
        if let Value::ByRef(_) = &a[arity - 1] {
            put(vm, &a[arity - 1], Value::I32(i32::from(result.as_ref().is_some_and(|v| !v.is_null()))))?;
        }
        Ok(result)
    });
    }

    // CreateScene: an empty loaded scene with no path or build index.
    for (name, arity) in [("CreateScene_Injected", 2usize), ("INTERNAL_CALL_CreateScene", 2), ("CreateScene_Injected", 3)] {
        if modern_scene_metadata && arity == 3 {
            continue;
        }
        on(vm, e, SM, &[name], arity, true, move |e, vm, a| {
            let scene_name = if a[0].is_null() { String::new() } else { text(vm, &a[0])? };
            if scene_name.is_empty() {
                return Err(crysirror_dotnet::clr::Error::Managed { type_name: "System.ArgumentException".into(), message: "sceneName is null or empty".into(), stack_trace: Vec::new() });
            }
            let handle = {
                let mut w = e.world()?;
                if w.scenes.iter().any(|s| s.loaded && s.name == scene_name) {
                    return Err(crysirror_dotnet::clr::Error::Managed {
                        type_name: "System.ArgumentException".into(),
                        message: format!("A scene with the name {scene_name} already exists"),
                        stack_trace: Vec::new(),
                    });
                }
                let h = w.new_scene(&scene_name, "", -1);
                if let Some(s) = w.scene_mut(h) {
                    s.loaded = true;
                }
                h
            };
            let v = scene_value(e, vm, handle)?;
            put(vm, &a[arity - 1], v)?;
            Ok(None)
        });
    }
    // MergeScenes moves the source roots into the destination and removes
    // the source scene; the destination becomes active if the source was.
    on(vm, e, SM, &["MergeScenes_Injected", "INTERNAL_CALL_MergeScenes"], 2, true, |e, vm, a| {
        let (src, dst) = (handle_arg(e, vm, &a[0])?, handle_arg(e, vm, &a[1])?);
        let mut w = e.world()?;
        let valid = |w: &crate::native::world::World, h: i32| w.scene(h).is_some_and(|s| s.loaded);
        if src == dst || !valid(&w, src) || !valid(&w, dst) {
            return Err(crysirror_dotnet::clr::Error::Managed { type_name: "System.ArgumentException".into(), message: "MergeScenes requires two different loaded scenes".into(), stack_trace: Vec::new() });
        }
        let roots = w.roots(src);
        for go in roots {
            if let Some(r) = w.roots_mut(dst) {
                r.push(go);
            }
            w.set_scene_recursive(go, dst)?;
        }
        w.scenes.retain(|s| s.handle != src);
        if w.active_scene == src {
            w.active_scene = dst;
        }
        drop(w);
        super::auto::release_scene(e, src)?;
        Ok(None)
    });
    // Obsolete synchronous UnloadScene.
    for (name, arity) in [("UnloadSceneInternal_Injected", 1usize), ("UnloadSceneInternal_Injected", 2), ("INTERNAL_CALL_UnloadSceneInternal", 1)] {
        on(vm, e, SM, &[name], arity, true, |e, vm, a| {
            let h = handle_arg(e, vm, &a[0])?;
            let r = request_unload(e, vm, h, true)?;
            Ok(boolean(r.is_some_and(|v| !v.is_null())))
        });
    }

    modern_mono::install(vm, e);
    roots_607::install(vm, e);
    const SC: &str = "UnityEngine.SceneManagement.Scene";
    on(vm, e, SC, &["GetLoadingStateInternal"], 1, true, |e, _, a| {
        Ok(Some(Value::I32(scene_loading_state(e, a[0].as_i32()?)?)))
    });
    on(vm, e, SC, &["SetNameInternal"], 2, true, |e, vm, a| {
        let name = if a[1].is_null() { String::new() } else { text(vm, &a[1])? };
        if let Some(s) = e.world()?.scene_mut(a[0].as_i32()?) {
            s.name = name;
        }
        Ok(None)
    });
    // Sub-scene marks (an editor workflow flag) are kept per handle.
    static SUBSCENES: std::sync::Mutex<std::collections::BTreeSet<i32>> = std::sync::Mutex::new(std::collections::BTreeSet::new());
    on(vm, e, SC, &["IsSubScene"], 1, true, |_, _, a| Ok(boolean(SUBSCENES.lock().map_err(|_| host("subscene lock"))?.contains(&a[0].as_i32()?))));
    on(vm, e, SC, &["SetIsSubScene"], 2, true, |_, _, a| {
        let h = a[0].as_i32()?;
        let mut set = SUBSCENES.lock().map_err(|_| host("subscene lock"))?;
        if bool_arg(&a[1])? { set.insert(h); } else { set.remove(&h); }
        Ok(None)
    });
    on(vm, e, SC, &["IsValidInternal"], 1, true, move |e, _, a| {
        let h = a[0].as_i32()?;
        Ok(boolean((win64_scene17.is_some() && h == crate::native::world::PERSISTENT_SCENE)
            || e.world()?.scene(h).is_some()))
    });
    on(vm, e, SC, &["GetIsLoadedInternal"], 1, true, move |e, _, a| {
        let h = a[0].as_i32()?;
        if win64_scene17.is_some() && h == crate::native::world::PERSISTENT_SCENE {
            return Ok(boolean(true));
        }
        let w = e.world()?;
        let q = e.scene_requests.lock().map_err(|_| host("scene requests"))?;
        Ok(boolean(w.scene(h).is_some_and(|s| s.loaded && !queued_unload(&q, h))))
    });
    on(vm, e, SC, &["GetGUIDInternal"], 1, true, |e, vm, a| {
        let scene = e.world()?.scene(a[0].as_i32()?).cloned();
        let Some(scene) = scene else { return Ok(Some(Value::Null)) };
        let files = e.files()?;
        let lookup = scene.source_file.and_then(|i|files.files.get(i)).map(|f|f.name.as_str());
        let path=crate::native::assets::key(&scene.path);
        // A player may strip editor GUIDs. Never synthesize one from its path.
        let guid=files.files.iter().flat_map(|file|file.file.externals.iter().zip(&file.file.external_guids))
            .find_map(|(name,guid)|{
                let key=crate::native::assets::key(name);
                (guid != &[0;16] && (Some(key.as_str())==lookup||!path.is_empty()&&key==path)).then(||{
                    crate::player_settings::guid_text(std::array::from_fn(|i|u32::from_le_bytes(guid[4*i..4*i+4].try_into().unwrap())))
                })
            }).unwrap_or_default();
        drop(files);
        e.string(vm,&guid)
    });
    on(vm, e, SC, &["GetNameInternal"], 1, true, move |e, vm, a| {
        let h = a[0].as_i32()?;
        if win64_scene17.is_some() && h == crate::native::world::PERSISTENT_SCENE {
            return e.string(vm, "DontDestroyOnLoad");
        }
        let n = e.world()?.scene(h).map(|s| s.name.clone());
        match n {
            Some(n) => e.string(vm, &n),
            None => Ok(Some(Value::Null)),
        }
    });
    on(vm, e, SC, &["GetPathInternal"], 1, true, |e, vm, a| {
        let n = e.world()?.scene(a[0].as_i32()?).map(|s| s.path.clone()).unwrap_or_default();
        e.string(vm, &n)
    });
    on(vm, e, SC, &["GetBuildIndexInternal"], 1, true, |e, _, a| Ok(Some(Value::I32(e.world()?.scene(a[0].as_i32()?).map_or(-1, |s| s.build_index)))));
    on(vm, e, SC, &["GetRootCountInternal"], 1, true, |e, _, a| Ok(Some(Value::I32(e.world()?.roots(a[0].as_i32()?).len() as i32))));
    on(vm, e, SC, &["GetIsDirtyInternal"], 1, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, SC, &["GetDirtyID"], 1, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, SC, &["GetRootGameObjectsInternal"], 2, true, |e, vm, a| {
        let values: Vec<Value> = {
            let w = e.world()?;
            w.roots(a[0].as_i32()?).into_iter().filter_map(|g| w.wrapper(g).ok()).collect()
        };
        vm.list_assign(a[1].as_object()?, values)?;
        Ok(None)
    });

    const AO: &str = "UnityEngine.AsyncOperation";
    on(vm, e, AO, &["get_isDone"], 0, false, |e, vm, a| {
        let id = op_id(e, vm, &a[0])?;
        Ok(boolean(e.with_op(id, |o| o.done)?))
    });
    on(vm, e, AO, &["get_progress"], 0, false, |e, vm, a| {
        let id = op_id(e, vm, &a[0])?;
        Ok(Some(Value::F32(e.with_op(id, |o| o.progress)?)))
    });
    on(vm, e, AO, &["get_allowSceneActivation"], 0, false, |e, vm, a| {
        let id = op_id(e, vm, &a[0])?;
        Ok(boolean(e.with_op(id, |o| o.allow_activation)?))
    });
    on(vm, e, AO, &["set_allowSceneActivation"], 1, false, |e, vm, a| {
        let id = op_id(e, vm, &a[0])?;
        let v = bool_arg(&a[1])?;
        e.with_op(id, |o| {
            // The standalone LoadSceneOperation overrides this setter; the
            // base AsyncOperation (including scene unload) does not.
            if o.scene_load { o.allow_activation = v; }
        })?;
        Ok(None)
    });
    on(vm, e, AO, &["get_priority"], 0, false, |e, vm, a| {
        let id = op_id(e, vm, &a[0])?;
        Ok(Some(Value::I32(e.with_op(id, |o| o.priority)?)))
    });
    on(vm, e, AO, &["set_priority"], 1, false, |e, vm, a| {
        let id = op_id(e, vm, &a[0])?;
        let v = a[1].as_i32()?;
        e.with_op(id, |o| o.priority = v)?;
        Ok(None)
    });
    on(vm, e, AO, &["InternalDestroy"], 1, true, |e, _, a| {
        if let Value::NativeInt(p) = a[0] {
            release_operation_handle(e, p)?;
        }
        Ok(None)
    });
    modern_mono_operations::install(vm, e);
}
