// SPDX-License-Identifier: MPL-2.0
//! Bidirectional bridge between an x86-64 IL2CPP guest (`GameAssembly.dll`)
//! and CrySirror's Unity native engine + CLR handlers.
//!
//! - Guest -> Host: every `UnityEngine.*` / `Unity.*` internal call compiled
//!   into `GameAssembly.dll` is intercepted and routed to the handler bound on
//!   the CLR by `crate::native::bind::install`, with full Windows x64 ABI
//!   marshalling (including floating-point registers and hidden `sret` struct
//!   return buffers) and `UnityEngine.Object` identity matched through
//!   `Engine::world()` + `m_CachedPtr`.
//! - Host -> Guest: when the Unity native engine (`Session`, `lifecycle`,
//!   `loader`, `scenes`, `bind::*`) invokes a managed method on the metadata-
//!   only CLR, `Runtime`'s external-method fallback dispatches into this bridge
//!   via a thread-local RAII guard, swapping the `Runtime` into a reentrant
//!   slot so arbitrarily nested `Host -> Guest -> Host -> Guest` calls run
//!   synchronously without `unsafe` code or lock contention.
mod arrays;
mod byref;
mod callback_arrays;
mod text;
#[cfg(test)]
mod installed_buffers;
#[cfg(test)]
mod installed_devices;
mod culling;
pub(crate) mod yoga;
pub(crate) use culling::refresh_culling;
mod class_record;
mod script_fields;
mod collections;
pub(crate) use collections::{expire_guest_temp,guest_buffer_serial};
mod lists;
mod records;
mod managed;
mod json;
mod jobs;
mod runtime_slot;

type NativeRelease = fn(&crate::native::Engine, isize) -> crate::native::R<()>;

fn native_release(signature: &str) -> Option<NativeRelease> {
    use crate::native::{bind, lifecycle};
    Some(match signature {
        "UnityEngine.RectOffset::InternalDestroy(System.IntPtr)"
        | "UnityEngine.AnimationCurve::Internal_Destroy(System.IntPtr)" => |e, ptr| {
            e.native_drop(ptr);
            Ok(())
        },
        "UnityEngine.GUIStyle::Internal_Destroy(System.IntPtr)" => bind::imgui::destroy_style,
        "UnityEngine.Event::Internal_Destroy(System.IntPtr)" => bind::imgui::destroy_event,
        "UnityEngine.TextGenerator::Internal_Destroy(System.IntPtr)" => bind::text::release_generator,
        "UnityEngine.MaterialPropertyBlock::DestroyImpl(System.IntPtr)" => bind::renderer::release_block,
        "UnityEngine.Coroutine::ReleaseCoroutine(System.IntPtr)" => lifecycle::release_coroutine_handle,
        "UnityEngine.AsyncOperation::InternalDestroy(System.IntPtr)" => bind::scenes::release_operation_handle,
        "UnityEngine.VFX.VFXEventAttribute::Internal_Destroy(System.IntPtr)"
        | "UnityEngine.Experimental.VFX.VFXEventAttribute::Internal_Destroy(System.IntPtr)" => bind::vfx::destroy_attribute,
        "UnityEngine.VFX.VFXSpawnerState::Internal_Destroy(System.IntPtr)"
        | "UnityEngine.Experimental.VFX.VFXSpawnerState::Internal_Destroy(System.IntPtr)" => bind::vfx::spawner::destroy_state,
        _ => return None,
    })
}

fn map_stop(err: Stop) -> ClrError {
    ClrError::Host(format!("IL2CPP guest: {err}"))
}

use super::metadata::{MetadataMap, guest_class_by_name};
use crate::native::Shared;
use crysirror_dotnet::clr::{
    Error as ClrError, MethodHandle, ObjectRef, Runtime, TypeHandle, Value,
    runtime::HostCallback,
    value::{FieldHandle, ManagedByRef, ObjectData},
};
use crysirror_guest_x64::{
    Machine, Out, Pause, Res, Stop,
    il2cpp::{Handle, Il2Cpp, InvokeArg, Outcome},
};
use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap, HashSet},
    rc::Rc,
    sync::Arc,
};

thread_local! {
    static ACTIVE_BRIDGE: RefCell<Option<Rc<GuestBridge>>> = const { RefCell::new(None) };
}

/// Raw player pointers refer to the active game address space, never a host
/// address. Only lend the matching engine's machine for the individual copy.
pub(crate) fn guest_memory<T>(
    engine: &crate::native::Engine,
    copy: impl FnOnce(&mut Machine) -> Res<T>,
) -> crysirror_dotnet::clr::Result<Option<T>> {
    let Some(bridge) = ACTIVE_BRIDGE.with(|slot| slot.borrow().clone()) else {
        return Ok(None);
    };
    if !std::ptr::eq(engine, bridge.engine.as_ref()) { return Ok(None); }
    let mut machine = bridge.machine.try_borrow_mut()
        .map_err(|_| crate::native::host("IL2CPP guest memory already borrowed"))?;
    copy(&mut machine).map(Some).map_err(|err| crate::native::host(format!("IL2CPP buffer: {err:?}")))
}

/// A generated _Injected method passes Object.m_CachedPtr, i.e. our
/// guest header, not the CLR mirror's integer world key. Only resolve a
/// header still owned by the current bridge. Never trust its ID alone.
pub(crate) fn guest_object_id(
    engine: &crate::native::Engine,
    header: u64,
) -> crate::native::R<Option<i32>> {
    use crate::native::world::destroyed;
    let Some(bridge) = ACTIVE_BRIDGE.with(|slot| slot.borrow().clone()) else {
        return Ok(None);
    };
    if !std::ptr::eq(engine, bridge.engine.as_ref()) {
        return Ok(None);
    }
    if header == 0 {
        return Ok(Some(0));
    }
    let address = header.checked_add(12).ok_or_else(destroyed)?;
    let mut m = bridge.machine.try_borrow_mut()
        .map_err(|_| crate::native::host("IL2CPP object header already borrowed"))?;
    let id = m.r32(address).map_err(|_| destroyed())? as i32;
    let known = bridge.wrappers.borrow().get(&id).copied().ok_or_else(destroyed)?;
    if !known.world_owned || known.header != header {
        return Err(destroyed());
    }
    let object = bridge.guest.target(&mut m, known.handle).map_err(|_| destroyed())?;
    if object == 0 || m.r64(object + bridge.cached_ptr).map_err(|_| destroyed())? != header {
        return Err(destroyed());
    }
    engine.world()?.obj(id)?;
    Ok(Some(id))
}

/// Action<T> lives in the guest, including its multicast list. Invoke the
/// closed method on the original object, never an open Action definition
/// or a CLR delegate synthesized from the mirror's unpopulated fields.
pub(crate) fn invoke_value_action(
    e: &crate::native::Engine, vm: &mut Runtime, cb: &Value, ty: &TypeHandle, value: &Value,
) -> crate::native::R<bool> {
    let Some(b) = ACTIVE_BRIDGE.with(|slot| slot.borrow().clone()) else { return Ok(false) };
    if !std::ptr::eq(e, b.engine.as_ref()) { return Ok(false); }
    let bytes = vm.native_value_image(ty, value)?;
    let (receiver, invoke) = {
        let mut m = b.machine.borrow_mut();
        let receiver = b.clr_object_to_guest(&mut m, vm, cb).map_err(map_stop)?;
        let class = b.guest.class_of(&mut m, receiver).map_err(map_stop)?;
        let arg = b.metadata.class_for_type(vm, &b.guest, &mut m, ty).map_err(map_stop)?
            .ok_or_else(|| crate::native::host("missing IL2CPP callback argument type"))?;
        let params = b.guest.generic_arguments(&mut m, class).map_err(map_stop)?.unwrap_or_default();
        if params.len() != 1 || b.guest.class_from_type(&mut m, params[0]).map_err(map_stop)? != arg {
            return Err(crate::native::host("IL2CPP Action argument type mismatch"));
        }
        let (size, _) = b.guest.class_value_size(&mut m, arg).map_err(map_stop)?;
        if size as usize != bytes.len() {
            return Err(crate::native::host("IL2CPP callback argument layout mismatch"));
        }
        let invoke = b.guest.method_in_hierarchy(&mut m, class, "Invoke", 1).map_err(map_stop)?
            .ok_or_else(|| crate::native::host("missing IL2CPP Action<T>.Invoke"))?;
        (receiver, invoke)
    };
    let _swap = b.runtime_slot.park(vm).ok_or_else(|| crate::native::host("guest CLR already parked"))?;
    match b.invoke_guest_reentrant(invoke, receiver, &[InvokeArg::Value(&bytes)]).map_err(map_stop)? {
        Outcome::Returned(_) => Ok(true),
        Outcome::Threw {class, message} => Err(ClrError::Managed {
            type_name: class, message, stack_trace: Vec::new(),
        }),
    }
}

pub(crate) fn run_registered_loop(e: &crate::native::Engine, vm: &mut Runtime) -> crate::native::R<bool> {
    let Some(bridge) = ACTIVE_BRIDGE.with(|slot| slot.borrow().clone()) else { return Ok(false) };
    if !std::ptr::eq(e, bridge.engine.as_ref()) { return Ok(false); }
    let Some(loop_) = &bridge.player_loop else { return Ok(false) };
    loop_.frame(&bridge, vm)
}

pub(crate) fn restore_targets(engine: &crate::native::Engine) -> Option<Vec<FieldHandle>> {
    ACTIVE_BRIDGE.with(|slot|slot.borrow().as_ref()
        .filter(|b|std::ptr::eq(engine,b.engine.as_ref())).map(|_|Vec::new()))
}

/// IL2CPP reflection can omit SerializeField attributes. Keep the exact
/// instance fields that were populated from the serialized object, including
/// private references. Do not copy mere CLR defaults over guest initializers.
pub(crate) fn restored_fields(
    engine: &crate::native::Engine, object: ObjectRef,
) -> Option<Vec<FieldHandle>> {
    ACTIVE_BRIDGE.with(|slot| {
        let slot = slot.borrow();
        let bridge = slot.as_ref()?;
        if !std::ptr::eq(engine, bridge.engine.as_ref()) {
            return None;
        }
        bridge.managed.borrow().restored.get(&object).cloned()
    })
}

/// Publish fields after deserialization, including inline classes and
/// ScriptableObjects which receive no callbacks after their constructor.
pub(crate) fn publish_restore(
    engine: &crate::native::Engine,
    vm: &mut Runtime,
    object: ObjectRef,
    fields: &[FieldHandle],
) -> crysirror_dotnet::clr::Result<()> {
    let Some(bridge) = ACTIVE_BRIDGE.with(|slot| slot.borrow().clone()) else {
        return Ok(());
    };
    if !std::ptr::eq(engine, bridge.engine.as_ref()) || fields.is_empty() {
        return Ok(());
    }
    let value = Value::Object(object);
    {
        let mut mirrors = bridge.managed.borrow_mut();
        let schema = mirrors.restored.entry(object).or_default();
        for field in fields {
            let def = vm.assembly(field.assembly)?.field(field.token)?;
            if def.flags & 0xf0 == 0 && !schema.contains(field) {
                schema.push(field.clone());
            }
        }
    }
    let id = engine.world()?.try_id(&value);
    let known = bridge.managed.borrow().handle(object);
    if id.is_none() && known.is_none() {
        // Inline serializable classes need no constructor or Unity message.
        // Never invent an instance for an unavailable open generic class.
        let ty = vm.runtime_type(&value)?;
        if !ty.generic_args.is_empty() || !bridge.metadata.type_to_class.contains_key(&ty) {
            return Ok(());
        }
    }
    let result = (|| -> Res<()> {
        let ptr = bridge.receiver_to_guest(vm, &value)?;
        if ptr == 0 {
            return Ok(());
        }
        bridge.sync_clr_fields_to_guest(vm, object, ptr, Some(fields))?;
        if let Some(id) = id {
            bridge.synced_scripts.borrow_mut().insert(id);
        }
        Ok(())
    })();
    result.map_err(|err| ClrError::Host(format!("IL2CPP field restore: {err}")))
}

/// Keeps `bridge` active on the current thread for CLR -> Guest callbacks.
pub(crate) struct ActiveGuard {
    previous: Option<Rc<GuestBridge>>,
}

impl ActiveGuard {
    pub(super) fn enter(bridge: &Rc<GuestBridge>) -> Self {
        let previous = ACTIVE_BRIDGE.with(|slot| slot.borrow_mut().replace(bridge.clone()));
        Self { previous }
    }
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        let prev = self.previous.take();
        ACTIVE_BRIDGE.with(|slot| {
            *slot.borrow_mut() = prev;
        });
    }
}

/// How one type crosses between the guest x64 ABI and the CLR.
#[derive(Clone)]
enum Shape {
    Void,
    /// Integers, enums, `bool` and `char`: bytes and signedness.
    Integer(u8, bool),
    F32,
    F64,
    Pointer,
    Text,
    TextOut,
    SystemType,
    /// Reference retained or round-tripped by identity. No field copy.
    ManagedReference,
    DynamicArray,
    InputList,
    OutputList,
    /// A reference-free value type of this byte size.
    Plain(TypeHandle, usize),
    PlainRef(TypeHandle, usize),
    /// An accessor struct with a single managed UnityEngine.Object field.
    /// It is passed by address, never marshalled as a native pointer.
    OwnerRef(TypeHandle, FieldHandle, TypeHandle),
    RecordRef(Rc<records::Record>),
    TrailRef(Rc<lists::trails::TrailLayout>, bool),
    RecordOut(Rc<records::Record>),
    RecordArray(Rc<records::Record>),
    ClassRecord(Rc<class_record::Layout>, bool),
    /// Unity 2023.2–6000.7 `ManagedSpanWrapper&`, `BlittableArrayWrapper&`, `BlittableListWrapper&`.
    ManagedSpanRef(TypeHandle, usize),
    BlittableArrayRef(TypeHandle, usize),
    BlittableListRef(TypeHandle, usize),
    ScalarRef(u8, bool),
    F32Ref,
    F64Ref,
    PointerRef,
    PlainArray(TypeHandle, usize),
    RectArray(TypeHandle, usize, usize),
    StringArray,
    /// A `UnityEngine.Object` matched by instance id (`m_CachedPtr`).
    Engine(TypeHandle),
    EngineRef(TypeHandle),
    EngineArray(TypeHandle),
    /// A non-`UnityEngine.Object` wrapper backed by an `IntPtr` `m_Ptr` field.
    NativePtr {
        ty: TypeHandle,
        ptr_field: String,
        guest_offset: u64,
    },
}

impl Shape {
    /// Windows x64 ABI passes a hidden return-buffer pointer in `RCX` (arg 0)
    /// when a function returns an aggregate whose size is not 1, 2, 4 or 8.
    fn uses_sret(&self) -> bool {
        matches!(self, Shape::Plain(_, size) if !matches!(size, 1 | 2 | 4 | 8))
    }
}

struct Call {
    signature: String,
    short: String,
    owner: String,
    name: String,
    parameters: Vec<String>,
}

/// What `install` could and could not connect.
#[derive(Default)]
pub(super) struct Coverage {
    pub(super) connected: usize,
    pub(super) no_owner: Vec<String>,
    pub(super) no_signature: Vec<String>,
    /// Calls the engine does not implement.
    pub(super) unbound: Vec<String>,
    /// Calls whose types have no conversion yet.
    pub(super) unconverted: Vec<String>,
}

struct BoundCall {
    signature: String,
    shapes: Vec<Shape>,
    result: Shape,
    handler: HostCallback,
}

pub(super) type CustomHandler = Rc<dyn Fn(&GuestBridge) -> Res<Out>>;

#[derive(Clone, Copy)]
struct EngineHandle {
    handle: Handle,
    header: u64,
    world_owned: bool,
}

pub(super) struct GuestBridge {
    pub(super) machine: RefCell<Machine>,
    pub(super) guest: Arc<Il2Cpp>,
    pub(super) engine: Shared,
    pub(super) metadata: MetadataMap,
    pub(super) runtime_slot: runtime_slot::RuntimeSlot,
    pub(super) player_loop: Option<Rc<super::PlayerLoop>>,
    managed: RefCell<managed::Mirrors>,
    buffers: RefCell<collections::Buffers>,
    list_layouts: RefCell<HashMap<u64, lists::Offsets>>,
    jobs: RefCell<jobs::Scheduler>,
    pub(super) burst: super::burst::State,
    pub(super) trace_calls: bool,
    wrappers: RefCell<HashMap<i32, EngineHandle>>,
    // Bundle wrappers live in Engine::bundles rather than the scene. Their
    // IDs can overlap the world after a large number of asset allocations.
    bundle_handles: RefCell<HashMap<i32, EngineHandle>>,
    native_wrappers: RefCell<HashMap<(u64, u64), Handle>>,
    synced_scripts: RefCell<HashSet<i32>>,
    script_fields: RefCell<script_fields::Layouts>,
    cached_ptr: u64,
    handlers: RefCell<HashMap<String, BoundCall>>,
    custom_handlers: RefCell<HashMap<String, CustomHandler>>,
}

fn clr<T, E: std::fmt::Display>(r: Result<T, E>) -> Res<T> {
    r.map_err(|e| Stop::Error(format!("engine call: {e}")))
}

/// The `Type::Method(parameters)` names compiled into the image.
fn calls(image: &[u8]) -> Vec<Call> {
    let mut found = BTreeSet::new();
    for text in image.split(|b| *b == 0) {
        if !(text.starts_with(b"UnityEngine") || text.starts_with(b"Unity.")) {
            continue;
        }
        if text.ends_with(b")") {
            if let Ok(text) = std::str::from_utf8(text) {
                found.insert(text);
            }
        } else if text.ends_with(b"PlayerLoopInternal")
            && let Some(signature) = super::PlayerLoop::expand_short(text)
        {
            found.insert(signature);
        }
    }
    found
        .into_iter()
        .filter_map(|text| {
            let (head, parameters) = text.strip_suffix(')')?.split_once('(')?;
            let (owner, name) = head.split_once("::")?;
            Some(Call {
                signature: text.to_owned(),
                short: head.to_owned(),
                owner: owner.to_owned(),
                name: name.to_owned(),
                parameters: split(parameters),
            })
        })
        .collect()
}

/// Splits at the commas outside generic argument lists.
fn split(list: &str) -> Vec<String> {
    let (mut out, mut depth, mut start) = (vec![], 0, 0);
    for (i, c) in list.char_indices() {
        match c {
            '<' | '[' => depth += 1,
            '>' | ']' => depth -= 1,
            ',' if depth == 0 => {
                out.push(list[start..i].to_owned());
                start = i + 1;
            }
            _ => {}
        }
    }
    if !list.is_empty() {
        out.push(list[start..].to_owned());
    }
    out
}

fn find(vm: &Runtime, name: &str) -> Option<TypeHandle> {
    let name = name.replace('/', "+");
    let ids: Vec<usize> = vm.assemblies().map(|(id, _)| id).collect();
    ids.into_iter().find_map(|id| vm.find_type(id, &name).ok())
}

// Unity's generated resolver can print either the compact type-name form
// or the zero-based bounds form. Keep the exact resolver key for dispatch.
fn rectangular_type(name: &str) -> Option<(&str, usize)> {
    let (element, dims) = name.strip_suffix(']')?.rsplit_once('[')?;
    let rank = dims.split(',').count();
    if !(2..=32).contains(&rank) || element.is_empty()
        || !(dims.split(',').all(str::is_empty) || dims.split(',').all(|dim| dim == "0..."))
    {
        return None;
    }
    Some((element, rank))
}

#[test]
fn rectangular_signatures_preserve_rank_and_argument_boundaries() {
    for (name, rank) in [("System.Single[,]", 2), ("System.Single[0...,0...]", 2),
                         ("System.Single[,,]", 3), ("System.Single[0...,0...,0...]", 3)] {
        assert_eq!(rectangular_type(name), Some(("System.Single", rank)));
        assert_eq!(split(&format!("System.Int32,{name},System.Boolean")), ["System.Int32", name, "System.Boolean"]);
    }
    for name in ["System.Int32[]", "T[0...]", "T[-1...,0...]", "T[0...,]", "T[0...1,0...2]", "[,]"] {
        assert_eq!(rectangular_type(name), None);
    }
}

fn shape(
    vm: &mut Runtime,
    guest: &Il2Cpp,
    m: &mut Machine,
    metadata: &MetadataMap,
    name: &str,
) -> Option<Shape> {
    if let Some(record) = class_record::Layout::shape(vm,guest,m,metadata,name) {
        return Some(record);
    }
    let plain = |vm: &mut Runtime, name: &str| {
        let ty = match name.strip_prefix("System.") {
            Some(_) => vm.builtin(name),
            None => find(vm, name)?,
        };
        if !vm.value_type_handle(&ty).ok()? {
            return None;
        }
        let size = vm.unmanaged_size(&ty).ok()??;
        if let Some(actual) = metadata.type_to_class.get(&ty)
            .and_then(|c| metadata.value_sizes.get(c))
            && size != *actual
        {
            return None;
        }
        Some((ty, size))
    };
    if let Some((element, rank)) = rectangular_type(name) {
        let (ty, size) = plain(vm, element)?;
        if size == 0 || !["il2cpp_array_new_full", "il2cpp_array_class_get",
            "il2cpp_class_get_rank", "il2cpp_offset_of_array_bounds_in_array_object_header"]
            .iter().all(|s| m.has_export(s)) {
            return None;
        }
        return Some(Shape::RectArray(ty, size, rank));
    }
    Some(match name {
        "System.Void" => Shape::Void,
        "System.Boolean" | "System.Byte" => Shape::Integer(1, false),
        "System.SByte" => Shape::Integer(1, true),
        "System.Char" | "System.UInt16" => Shape::Integer(2, false),
        "System.Int16" => Shape::Integer(2, true),
        "System.Int32" => Shape::Integer(4, true),
        "System.UInt32" => Shape::Integer(4, false),
        "System.Int64" | "System.UInt64" => Shape::Integer(8, true),
        "System.Single" => Shape::F32,
        "System.Double" => Shape::F64,
        "System.IntPtr" | "System.UIntPtr" => Shape::Pointer,
        "System.String" => Shape::Text,
        "System.Type" => Shape::SystemType,
        "System.Collections.IEnumerator" | "UnityEngine.IExposedPropertyTable"
        | "UnityEngine.Playables.INotification" | "UnityEngine.Playables.INotificationReceiver"
            => Shape::ManagedReference,
        _ if name.ends_with('*') => Shape::Pointer,
        _ if name.ends_with('&') => {
            let inner = name.trim_end_matches('&');
            match inner {
                "System.Boolean" | "System.Byte" => Shape::ScalarRef(1, false),
                "System.SByte" => Shape::ScalarRef(1, true),
                "System.Char" | "System.UInt16" => Shape::ScalarRef(2, false),
                "System.Int16" => Shape::ScalarRef(2, true),
                "System.Int32" => Shape::ScalarRef(4, true),
                "System.UInt32" => Shape::ScalarRef(4, false),
                "System.Int64" | "System.UInt64" => Shape::ScalarRef(8, true),
                "System.Single" => Shape::F32Ref,
                "System.Double" => Shape::F64Ref,
                "System.IntPtr" | "System.UIntPtr" => Shape::PointerRef,
                "UnityEngine.Bindings.ManagedSpanWrapper" => {
                    let (ty, size) = plain(vm, inner)?;
                    Shape::ManagedSpanRef(ty, size)
                }
                "UnityEngine.Bindings.BlittableArrayWrapper" => {
                    let (ty, size) = plain(vm, inner)?;
                    Shape::BlittableArrayRef(ty, size)
                }
                "UnityEngine.Bindings.BlittableListWrapper" => {
                    let (ty, size) = plain(vm, inner)?;
                    Shape::BlittableListRef(ty, size)
                }
                _ => {
                    if let Some((ty, size)) = plain(vm, inner) {
                        Shape::PlainRef(ty, size)
                    } else {
                        let ty = find(vm, inner)?;
                        if vm.value_type_handle(&ty).ok()? {
                            if let Some(underlying) = vm.enum_underlying(&ty).ok()? {
                                let uname = vm.type_name(&underlying).ok()?;
                                return shape(vm, guest, m, metadata, &format!("{uname}&"));
                            }
                            if let Some(layout) = records::Record::layout(vm, guest, m, metadata, &ty) {
                                return Some(Shape::RecordRef(Rc::new(layout)));
                            }
                            return owner_ref_shape(vm, guest, m, metadata, ty);
                        }
                        let object = find(vm, "UnityEngine.Object")?;
                        if vm.type_assignable(&ty, &object).ok()? {
                            Shape::EngineRef(ty)
                        } else {
                            return None;
                        }
                    }
                }
            }
        }
        _ if name.ends_with("[]") => {
            let elem = name.trim_end_matches("[]");
            if elem == "System.String" {
                Shape::StringArray
            } else if let Some((ty, size)) = plain(vm, elem) {
                Shape::PlainArray(ty, size)
            } else {
                let ty = find(vm, elem)?;
                if let Some(layout) = records::Record::layout(vm, guest, m, metadata, &ty) {
                    return Some(Shape::RecordArray(Rc::new(layout)));
                }
                let object = find(vm, "UnityEngine.Object")?;
                if vm.type_assignable(&ty, &object).ok()? {
                    Shape::EngineArray(ty)
                } else {
                    return None;
                }
            }
        }
        _ => {
            let ty = find(vm, name)?;
            if vm.value_type_handle(&ty).ok()? {
                match vm.enum_underlying(&ty).ok()? {
                    Some(underlying) => {
                        let uname = vm.type_name(&underlying).ok()?;
                        return shape(vm, guest, m, metadata, &uname);
                    }
                    None => {
                        let (ty, size) = plain(vm, name)?;
                        Shape::Plain(ty, size)
                    }
                }
            } else {
                let object = find(vm, "UnityEngine.Object")?;
                if vm.type_assignable(&ty, &object).ok()? {
                    Shape::Engine(ty)
                } else if let Some(ptr_field) = native_ptr_field(vm, &ty)
                    && let Ok(Some(class)) = metadata.class_for_type(vm, guest, m, &ty)
                    && let Ok(Some(guest_offset)) = guest.field_offset_opt(m, class, &ptr_field)
                {
                    Shape::NativePtr {
                        ty,
                        ptr_field,
                        guest_offset,
                    }
                } else {
                    return None;
                }
            }
        }
    })
}

// MainModule, EmissionModule and other Unity value-type views. Verify
// both sides of the ABI. A boxed field offset includes the object header,
// whereas the byref argument points straight at the unboxed payload.
fn owner_ref_shape(
    vm: &mut Runtime,
    guest: &Il2Cpp,
    m: &mut Machine,
    metadata: &MetadataMap,
    ty: TypeHandle,
) -> Option<Shape> {
    let fields = vm.instance_fields(&ty).ok()?;
    let [field] = fields.as_slice() else { return None };
    let owner = vm.field_type(field).ok()?;
    let object = find(vm, "UnityEngine.Object")?;
    if !vm.type_assignable(&owner, &object).ok()? || !m.has_export("il2cpp_class_value_size") {
        return None;
    }
    let name = &vm.assembly(field.assembly).ok()?.field(field.token).ok()?.name;
    let class = metadata.class_for_type(vm, guest, m, &ty).ok()??;
    if guest.class_value_size(m, class).ok()?.0 != 8
        || guest.field_offset_opt(m, class, name).ok()?? != guest.object_header_size(m).ok()?
    {
        return None;
    }
    Some(Shape::OwnerRef(ty, field.clone(), owner))
}

fn native_ptr_field(vm: &mut Runtime, ty: &TypeHandle) -> Option<String> {
    let fields = vm.instance_fields(ty).ok()?;
    for f in fields {
        let name = vm.assembly(f.assembly).ok()?.field(f.token).ok()?.name.clone();
        if name == "m_Ptr" {
            return Some(name);
        }
        // Win64 2020.3: capture resources use m_NativePtr, unlike the
        // ordinary m_Ptr wrappers. A similarly named field on a script is
        // not a native handle. Never use the cached frame properties as one.
        if name == "m_NativePtr"
            && matches!(
                vm.type_name(ty).ok()?.as_str(),
                "UnityEngine.Windows.WebCam.PhotoCapture"
                    | "UnityEngine.Windows.WebCam.VideoCapture"
                    | "UnityEngine.Windows.WebCam.PhotoCaptureFrame"
            )
            && vm.field_type(&f).ok()? == vm.builtin("System.IntPtr")
        {
            return Some(name);
        }
    }
    None
}

fn integer(bits: u64, size: u8, signed: bool) -> Value {
    match (size, signed) {
        (1, false) => Value::I32(i32::from(bits as u8)),
        (1, true) => Value::I32(i32::from(bits as i8)),
        (2, false) => Value::I32(i32::from(bits as u16)),
        (2, true) => Value::I32(i32::from(bits as i16)),
        (4, _) => Value::I32(bits as i32),
        _ => Value::I64(bits as i64),
    }
}

fn integer_bits(value: &Value) -> Res<u64> {
    match value {
        Value::I32(v) => Ok(i64::from(*v) as u64),
        Value::I64(v) => Ok(*v as u64),
        Value::NativeInt(v) => Ok(*v as u64),
        _ => Err(Stop::Error(format!(
            "engine call: expected integer value, got {value:?}"
        ))),
    }
}

fn integer_result(value: &Value, size: u8, signed: bool) -> Res<u64> {
    let bits = integer_bits(value)?;
    Ok(match (size, signed) {
        (1, false) => u64::from(bits as u8),
        (1, true) => i64::from(bits as i8) as u64,
        (2, false) => u64::from(bits as u16),
        (2, true) => i64::from(bits as i16) as u64,
        (4, false) => u64::from(bits as u32),
        (4, true) => i64::from(bits as i32) as u64,
        _ => bits,
    })
}

fn f32_bits(value: &Value) -> Res<u32> {
    match value {
        Value::F32(v) => Ok(v.to_bits()),
        Value::F64(v) => Ok((*v as f32).to_bits()),
        _ => Err(Stop::Error(format!(
            "engine call: expected Single value, got {value:?}"
        ))),
    }
}

fn f64_bits(value: &Value) -> Res<u64> {
    match value {
        Value::F64(v) => Ok(v.to_bits()),
        Value::F32(v) => Ok(f64::from(*v).to_bits()),
        _ => Err(Stop::Error(format!(
            "engine call: expected Double value, got {value:?}"
        ))),
    }
}

fn write_scalar(m: &mut Machine, to: u64, size: u8, value: &Value) -> Res<()> {
    let bits = integer_bits(value)?;
    let bytes = bits.to_le_bytes();
    m.write(to, &bytes[..usize::from(size)])
}

/// Work that remains after the CLR handler returns.
enum After {
    Record(Rc<records::Record>, ManagedByRef, u64),
    Trails(lists::trails::Output),
    List(lists::Layout, ObjectRef, TypeHandle),
    CheckOwner { from: ManagedByRef, field: FieldHandle, object: Value },
    StorePlain {
        from: ManagedByRef,
        ty: TypeHandle,
        to: u64,
    },
    StoreManagedSpan {
        from: ManagedByRef,
        ty: TypeHandle,
        to: u64,
        temp_clr_ptr: usize,
        guest_orig_ptr: u64,
    },
    StoreBlittableWrapper {
        from: ManagedByRef,
        ty: TypeHandle,
        to: u64,
        temp_clr_ptr: usize,
        guest_orig_ptr: u64,
    },
    StoreScalar {
        from: ManagedByRef,
        size: u8,
        to: u64,
    },
    StoreF32 {
        from: ManagedByRef,
        to: u64,
    },
    StoreF64 {
        from: ManagedByRef,
        to: u64,
    },
    StorePointer {
        from: ManagedByRef,
        to: u64,
    },
    StoreText { from: ManagedByRef, to: u64 },
    StoreEngine {
        from: ManagedByRef,
        to: u64,
    },
    References {
        array: Value,
        before: Vec<Value>,
        to: u64,
    },
    Elements {
        array: Value,
        ty: TypeHandle,
        to: u64,
        byte_len: usize,
    },
    AdoptEngine {
        object: Value,
        guest: u64,
    },
    AdoptNativePtr {
        object: Value,
        guest: u64,
        ptr_field: String,
        guest_offset: u64,
    },
}

impl GuestBridge {
    /// Creates a bridge over a booted guest machine, metadata-populated CLR,
    /// and Unity `Engine`, installing all matching engine calls.
    pub(super) fn new(
        mut machine: Machine,
        guest: Arc<Il2Cpp>,
        engine: Shared,
        mut metadata: MetadataMap,
        vm: &mut Runtime,
        image: &[u8],
    ) -> Res<(Rc<Self>, Coverage)> {
        crate::native::bind::win32::guest::install(&mut machine, &engine);
        let Some(object) = guest.class(&mut machine, "UnityEngine", "Object")? else {
            return Err(Stop::Error("the player has no UnityEngine.Object".into()));
        };
        let cached_ptr = guest.field_offset(&mut machine, object, "m_CachedPtr")?;
        let mut coverage = Coverage::default();
        let mut bound = HashMap::new();
        let mut custom: HashMap<String, CustomHandler> = HashMap::new();

        let found_calls = calls(image);
        let player_loop = if found_calls.iter().any(|c| c.owner.ends_with(".LowLevel.PlayerLoop")) {
            super::PlayerLoop::discover(guest.clone(), &mut machine)?
        } else { None };
        let mut short_counts: HashMap<String, usize> = HashMap::new();
        for call in &found_calls {
            *short_counts.entry(call.short.clone()).or_default() += 1;
        }

        let link_methods = std::mem::take(&mut metadata.link_methods);
        // Stripped players often return no managed stack trace. Only collect
        // approximate symbol names when tracing or sampling. These addresses must never
        // enter the PE resolver or select a method for execution.
        let trace_calls = std::env::var_os("CRYSIRROR_IL2CPP_TRACE_CALLS").is_some();
        if trace_calls || (cfg!(target_os = "macos")
            && std::env::var_os("CRYSIRROR_GUEST_JIT_MAP").is_some())
        {
            let (base,len)=machine.image;
            for (class, methods) in &link_methods {
                let Some(owner)=metadata.class_names.get(class) else {continue};
                for method in methods {
                    if let Ok(addr)=machine.r64(method.ptr)
                        && addr>=base && addr-base<len {
                        machine.debug_symbols.entry(addr).or_insert_with(||format!("{owner}::{}",method.name));
                    }
                }
            }
        }
        let report_shapes = std::env::var_os("CRYSIRROR_IL2CPP_ICALL_REPORT").is_some();
        let nested = managed::nested_names(&metadata);
        let mut owners = HashMap::new();
        for call in found_calls {
            let class = match owners.get(&call.owner) {
                Some(class) => *class,
                None => {
                    let class = guest_class_by_name(&guest, &mut machine, &call.owner)?;
                    owners.insert(call.owner.clone(), class);
                    class
                }
            };
            let Some(class) = class else {
                coverage.no_owner.push(call.signature);
                continue;
            };
            let Some((is_static, result_name)) =
                guest.shape_with_methods(
                    &mut machine, class, &call.name, &call.parameters,
                    link_methods.get(&class).map(Vec::as_slice),
                )?
            else {
                coverage.no_signature.push(call.signature);
                continue;
            };
            let owner_clr = call.owner.replace('/', "+");
            let param_clr: Vec<String> = call
                .parameters
                .iter()
                .map(|p| p.replace('/', "+"))
                .collect();
            let Some(handler) = vm.any_callback(&owner_clr, &call.name, &param_clr, is_static)
            else {
                coverage.unbound.push(call.signature);
                continue;
            };
            let direct: Option<CustomHandler> = match (call.signature.as_str(), is_static, result_name.as_str()) {
                ("UnityEngine.DebugLogHandler::Internal_LogException(System.Exception,UnityEngine.Object)", true, "System.Void")
                    if machine.has_export("il2cpp_format_exception") => Some(Rc::new(GuestBridge::log_exception)),
                (_, true, ret) if call.owner.ends_with(".LowLevel.PlayerLoop") =>
                    player_loop.as_ref().and_then(|p| p.handler(&call.owner, &call.name, &call.parameters, ret)),
                ("UnityEngine.SystemInfo::GetProcessorCount()" | "UnityEngine.SystemInfo::get_processorCount()", true, "System.Int32") =>
                    Some(Rc::new(|b| Ok(Out::Ret(u64::from(b.machine.borrow().cpu_count()))))),
                (json::FROM, true, "System.Object") => Some(Rc::new(GuestBridge::read_json)),
                (json::TO, true, "System.String") => Some(Rc::new(GuestBridge::write_json)),
                (sig, true, result) if call.owner == "Unity.Burst.LowLevel.BurstCompilerService" =>
                    super::burst::handler(sig, result),
                (sig, true, _) if call.owner == "Unity.Collections.LowLevel.Unsafe.UnsafeUtility" =>
                    collections::handler(sig),
                (sig, true, _) if call.owner == "Unity.Jobs.LowLevel.Unsafe.JobsUtility" => jobs::handler(sig),
                (lists::EXTRACT, true, "System.Array") => Some(Rc::new(GuestBridge::extract_list)),
                (lists::RESIZE, true, "System.Void") => Some(Rc::new(GuestBridge::resize_list)),
                _ => None,
            };
            if let Some(handler) = direct {
                guest.intercept(&mut machine, &call.signature)?;
                custom.insert(call.signature,handler.clone());
                if short_counts.get(&call.short).copied()==Some(1) {
                    guest.intercept(&mut machine,&call.short)?;
                    custom.insert(call.short,handler);
                }
                coverage.connected += 1;
                continue;
            }
            let receiver = if is_static {
                None
            } else {
                Some(call.owner.clone())
            };
            let shapes: Option<Vec<Shape>> = receiver
                .iter()
                .chain(&call.parameters)
                .enumerate()
                .map(|(index, name)| {
                    let arg = if let Some(kind) = records::Record::parameter(
                        vm, &guest, &mut machine, &metadata, &call.owner, &call.name, name,
                    ) {
                        Some(kind)
                    } else if call.owner == "UnityEngine.ParticleSystem" && index == 1
                        && name == "UnityEngine.ParticleSystem/Trails&" && !is_static
                    {
                        lists::trails::parameter(vm, &guest, &mut machine, &metadata, &call.name)
                    } else if let Some(kind) = lists::parameter(&call.signature, name, index) {
                        Some(kind)
                    } else if name == "System.String&"
                        && call.signature == "UnityEngine.Shader::FindTextureStackImpl(UnityEngine.Shader,System.Int32,System.String&,System.Int32&)"
                        && machine.has_export("il2cpp_gc_wbarrier_set_field")
                        && machine.has_export("il2cpp_string_new_utf16")
                    {
                        // The generated thunk takes an output slot. A ref string
                        // would require reading and preserving the old value.
                        Some(Shape::TextOut)
                    } else if call.signature == "UnityEngine.Yoga.Native::YGSetManagedObject(System.IntPtr,UnityEngine.Yoga.YogaNode)"
                        && index == 1 && name == "UnityEngine.Yoga.YogaNode" {
                        // A strong CLR mirror would prevent the YogaNode finalizer
                        // from ever freeing the owning native node.
                        Some(Shape::Pointer)
                    } else if name == "System.Action`1<UnityEngine.Rendering.AsyncGPUReadbackRequest>"
                        && ((call.owner == "UnityEngine.Rendering.AsyncGPUReadbackRequest" && call.name == "SetScriptingCallback_Injected")
                            || (call.owner == "UnityEngine.Rendering.CommandBuffer" && call.name.starts_with("Internal_RequestAsyncReadback_")))
                    {
                        Some(Shape::ManagedReference)
                    } else if is_static && index == 1 && matches!(
                        (call.signature.as_str(), result_name.as_str()),
                        ("UnityEngine.Windows.WebCam.PhotoCapture::Instantiate_Internal(System.Boolean,UnityEngine.Windows.WebCam.PhotoCapture/OnCaptureResourceCreatedCallback)", "System.IntPtr")
                        | ("UnityEngine.Windows.WebCam.VideoCapture::Instantiate_Internal(System.Boolean,UnityEngine.Windows.WebCam.VideoCapture/OnVideoCaptureResourceCreatedCallback)", "System.Void")
                    ) {
                        // Return the actual callback to the managed creation relay.
                        Some(Shape::ManagedReference)
                    } else if call.owner == "UnityEngine.GUI"
                        && matches!(call.name.as_str(), "Internal_DoWindow_Injected" | "Internal_DoModalWindow_Injected")
                        && matches!((index, name.as_str()), (3, "UnityEngine.GUI/WindowFunction") | (6, "System.Object"))
                    {
                        // GUI.CallWindowDelegate needs the actual guest delegate
                        // and GUISkin, including the delegate's invocation list.
                        Some(Shape::ManagedReference)
                    } else if name == "System.Object" && matches!(
                        (call.owner.as_str(),call.name.as_str()),
                        ("UnityEngine.GameObject", "SendMessage" | "SendMessageUpwards" | "BroadcastMessage") |
                        ("UnityEngine.MonoBehaviour", "StartCoroutineManaged") |
                        ("UnityEngine.CullingGroup", "Init") |
                        ("UnityEngine.Camera", "SubmitRenderRequestsInternal") |
                        ("UnityEngine.Playables.PlayableHandle","SetScriptInstance_Injected" | "SetScriptInstance") |
                        ("UnityEngine.Playables.PlayableOutputHandle","PushNotification_Injected" | "PushNotification")
                    ) {
                        // These references go back to script. Keep the guest object
                        // intact until the actual callback parameter type is known.
                        Some(Shape::ManagedReference)
                    } else if call.signature == "UnityEngine.AnimationClip::AddEventInternal(System.Object)" && name == "System.Object" {
                        class_record::Layout::shape(vm,&guest,&mut machine,&metadata,"UnityEngine.AnimationEvent")
                    } else if call.signature == "UnityEngine.AnimationClip::SetEventsInternal(System.Array)" && name == "System.Array" {
                        class_record::Layout::shape(vm,&guest,&mut machine,&metadata,"UnityEngine.AnimationEvent[]")
                    } else if name == "System.Array" && call.owner != "UnityEngine.AnimationClip" {
                        Some(Shape::DynamicArray)
                    } else {
                        shape(vm, &guest, &mut machine, &metadata, name)
                    };
                    if report_shapes && arg.is_none() {
                        eprintln!("unity il2cpp-abi missing-input {name} {}", call.signature);
                    }
                    arg
                })
                .collect();
            let result_type = nested.get(&result_name).and_then(|name| *name).unwrap_or(&result_name);
            let result = if result_type == "System.Object"
                && call.signature == "UnityEngine.GUIUtility::Internal_GetDefaultSkin(System.Int32)"
            {
                // The object returned by GUIUtility is the GameSkin asset.
                // The managed wrapper casts it to GUISkin after this call.
                shape(vm, &guest, &mut machine, &metadata, "UnityEngine.GUISkin")
            } else if result_type == "System.Object"
                && call.owner == "UnityEngine.Playables.PlayableHandle"
                && matches!(call.name.as_str(),"GetScriptInstance_Injected" | "GetScriptInstance")
            {
                Some(Shape::ManagedReference)
            } else if result_type == "System.Array" && call.signature == "UnityEngine.AnimationClip::GetEventsInternal()" {
                class_record::Layout::shape(vm,&guest,&mut machine,&metadata,"UnityEngine.AnimationEvent[]")
            } else if result_type == "System.Array" && call.owner != "UnityEngine.AnimationClip" {
                Some(Shape::DynamicArray)
            } else {
                shape(vm, &guest, &mut machine, &metadata, result_type)
            };
            if report_shapes && result.is_none() {
                eprintln!("unity il2cpp-abi missing-return {result_name} {}", call.signature);
            }
            let (Some(shapes), Some(result)) = (shapes, result) else {
                coverage.unconverted.push(call.signature);
                continue;
            };

            // An IL2CPP allocation inside a direct export (e.g. array_new)
            // can run finalizers while the bridge already borrows the VM.
            // Give Machine::call the same native-only teardown as the normal
            // intercepted path. Do not borrow the CLR or re-enter the guest.
            if is_static && result_name == "System.Void"
                && let Some(destroy) = native_release(&call.signature)
            {
                let owner = Arc::downgrade(&engine);
                let release = Arc::new(move |m: &mut Machine| {
                    let e = owner.upgrade().ok_or_else(|| Stop::Error("Unity engine dropped during finalization".into()))?;
                    let handle = m.arg(0)? as isize;
                    clr(destroy(&e, handle))?;
                    Ok(Out::Ret(0))
                });
                machine.provide(&call.signature, release.clone());
                if short_counts.get(&call.short) == Some(&1) {
                    machine.provide(&call.short, release);
                }
            }
            guest.intercept(&mut machine, &call.signature)?;
            bound.insert(
                call.signature.clone(),
                BoundCall {
                    signature: call.signature.clone(),
                    shapes: shapes.clone(),
                    result: result.clone(),
                    handler: handler.clone(),
                },
            );
            // Also register the short `Type::Method` spelling when unambiguous.
            if short_counts.get(&call.short).copied() == Some(1) && !bound.contains_key(&call.short)
            {
                guest.intercept(&mut machine, &call.short)?;
                bound.insert(
                    call.short.clone(),
                    BoundCall {
                        signature: call.signature,
                        shapes,
                        result,
                        handler,
                    },
                );
            }
            coverage.connected += 1;
        }

        clr(engine.world())?.retired_guest_objects = Some(Vec::new());
        let bridge = Rc::new(Self {
            machine: RefCell::new(machine),
            guest,
            engine,
            metadata,
            runtime_slot: Default::default(),
            player_loop,
            managed: RefCell::default(),
            buffers: RefCell::default(),
            list_layouts: RefCell::default(),
            trace_calls,
            wrappers: RefCell::new(HashMap::new()),
            bundle_handles: RefCell::new(HashMap::new()),
            native_wrappers: RefCell::new(HashMap::new()),
            synced_scripts: RefCell::new(HashSet::new()),
            script_fields: RefCell::default(),
            cached_ptr,
            handlers: RefCell::new(bound),
            custom_handlers: RefCell::new(custom),
            jobs: RefCell::default(),
            burst: Default::default(),
        });
        Ok((bridge, coverage))
    }

    // Report overlap separately. Installing a guest handler after reflection
    // is not proof that its native behavior is complete.
    pub(super) fn has_direct_handler(&self, signature: &str) -> bool {
        self.custom_handlers.borrow().contains_key(signature)
    }

    /// Registers an intercepted custom handler (e.g. `DebugLogHandler` or
    /// `PlayerLoop`) that runs without holding `machine` borrowed across calls.
    pub(super) fn register_custom(&self, name: &str, handler: CustomHandler) -> Res<()> {
        {
            let mut m = self.machine.borrow_mut();
            self.guest.intercept(&mut m, name)?;
        }
        self.custom_handlers
            .borrow_mut()
            .insert(name.to_owned(), handler);
        Ok(())
    }

    /// Installs the stateless CLR external-method fallback that routes
    /// `vm.invoke` on metadata-only IL2CPP methods into the active `GuestBridge`.
    pub(super) fn install_clr_fallback(vm: &mut Runtime) {
        vm.set_external_method_fallback(Some(Arc::new(|vm, method, args| {
            ACTIVE_BRIDGE.with(|slot| {
                let bridge = slot.borrow().clone().ok_or_else(|| {
                    ClrError::Host("IL2CPP guest method invoked with no active guest bridge".into())
                })?;
                bridge.invoke_guest_from_clr(vm, method, args)
            })
        })));
    }

    /// Drives a guest `il2cpp_runtime_invoke` call reentrantly, yielding out of
    /// `machine.borrow_mut()` on every intercepted import so handlers can call
    /// back into the guest arbitrarily deeply.
    pub(super) fn invoke_guest_reentrant(
        &self,
        method: u64,
        this: u64,
        args: &[InvokeArg<'_>],
    ) -> Res<Outcome> {
        let prepared = {
            let mut m = self.machine.borrow_mut();
            self.guest.prepare_invoke(&mut m, method, this, args)?
        };
        let returned = match self.drive_guest_call(prepared.entry, &prepared.args) {
            Ok(v) => v,
            Err(e) => {
                let mut m = self.machine.borrow_mut();
                self.guest.free_invoke(&mut m, prepared);
                return Err(e);
            }
        };
        let mut m = self.machine.borrow_mut();
        self.guest.finish_invoke(&mut m, prepared, returned)
    }

    /// Drives a raw guest function call using `begin_call` / `resume_call`.
    pub(super) fn drive_guest_call(&self, entry: u64, args: &[u64]) -> Res<u64> {
        self.retire_world_objects()?;
        let mut frame = self.machine.borrow_mut().begin_call(entry, args)?;
        loop {
            let res = self.machine.borrow_mut().resume_call(&mut frame);
            let pause = match res {
                Ok(pause) => pause,
                Err(e) => {
                    if !matches!(e, Stop::Jumped) {
                        self.machine.borrow_mut().end_call(frame);
                    }
                    return Err(e);
                }
            };
            match pause {
                Pause::Returned(val) => {
                    self.machine.borrow_mut().end_call(frame);
                    return Ok(val);
                }
                Pause::Import(name) => {
                    let out = self.dispatch_import(&name).and_then(|result| {
                        self.retire_world_objects()?;
                        Ok(result)
                    });
                    let done = self.machine.borrow_mut().complete_import(&mut frame, out);
                    if let Err(e) = done {
                        if !matches!(e, Stop::Jumped) {
                            self.machine.borrow_mut().end_call(frame);
                        }
                        return Err(e);
                    }
                }
            }
        }
    }

    fn dispatch_import(&self, name: &str) -> Res<Out> {
        if self.trace_calls && (name.starts_with("Unity") || name.contains("::")) {
            eprintln!("unity guest -> {name}");
        }
        if let Some(custom) = self.custom_handlers.borrow().get(name).cloned() {
            return custom(self);
        }
        let bound = self.handlers.borrow().get(name).map(|b| {
            (
                b.signature.clone(),
                b.shapes.clone(),
                b.result.clone(),
                b.handler.clone(),
            )
        });
        if let Some((signature, shapes, result_shape, handler)) = bound {
            return self.dispatch_bound_call(&signature, &shapes, &result_shape, &handler);
        }
        let mut m = self.machine.borrow_mut();
        match m.call_provided(name) {
            Some(res) => res,
            None => Err(Stop::Error(format!(
                "unhandled intercepted import {name}"
            ))),
        }
    }

    fn dispatch_bound_call(
        &self,
        signature: &str,
        shapes: &[Shape],
        result_shape: &Shape,
        handler: &HostCallback,
    ) -> Res<Out> {
        self.runtime_slot.with_host(|rt| -> Res<Out> {
            let has_sret = result_shape.uses_sret();
            let sret = if has_sret {
                self.machine.borrow_mut().arg(0)?
            } else {
                0
            };
            let arg_offset = usize::from(has_sret);
            let mut values = Vec::with_capacity(shapes.len());
            let mut after = Vec::new();
            {
                let mut m = self.machine.borrow_mut();
                for (i, shape) in shapes.iter().enumerate() {
                    values.push(self.argument(
                        &mut m,
                        rt,
                        i + arg_offset,
                        shape,
                        &mut after,
                    )?);
                }
                // Unity retains this array by reference. A one-off copy would
                // stop noticing positions changed by scripts after registration.
                if signature == "UnityEngine.CullingGroup::SetBoundingSpheres(UnityEngine.BoundingSphere[])"
                    && let [_, Value::Object(spheres)] = values.as_slice()
                {
                    let raw = m.arg(1)?;
                    self.remember_managed(&mut m, *spheres, raw)?;
                }
            }
            // Machine is NOT borrowed while `handler` runs: `handler` may
            // synchronously invoke guest managed code via `rt.invoke(...)`!
            // Win64 player 2021.3.33f1, GameObject thunk RVA 0x76070
            // (store target at 0x7619d). The later one-argument form
            // returns a component directly and must use normal dispatch.
            let slot = match (signature, values.as_slice()) {
                ("UnityEngine.GameObject::GetComponentFastPath(System.Type,System.IntPtr)"
                | "UnityEngine.GameObject::TryGetComponentFastPath(System.Type,System.IntPtr)"
                | "UnityEngine.Component::GetComponentFastPath(System.Type,System.IntPtr)",
                 [_, _, Value::NativeInt(address)]) => Some(*address as u64),
                _ => None,
            };
            let result = if slot.is_some() {
                crate::native::bind::core::fast_component(&self.engine, rt, &values[0], &values[1]).map(Some)
            } else {
                handler(rt, &values)
            };
            let value = match result {
                Ok(v) => v,
                Err(ClrError::Managed {
                    type_name, message, ..
                }) => {
                    let mut m = self.machine.borrow_mut();
                    if m.has_export("il2cpp_exception_from_name_msg")
                        && m.has_export("il2cpp_raise_exception")
                        && m.has_export("il2cpp_get_corlib")
                    {
                        let (ns, name) = type_name
                            .rsplit_once('.')
                            .unwrap_or(("System", type_name.as_str()));
                        let mut exc = self
                            .guest
                            .exception_from_name_msg(&mut m, ns, name, &message)
                            .unwrap_or(0);
                        if exc == 0 {
                            exc = self
                                .guest
                                .exception_from_name_msg(
                                    &mut m,
                                    "System",
                                    "Exception",
                                    &format!("{type_name}: {message}"),
                                )
                                .unwrap_or(0);
                        }
                        if exc != 0 {
                            return self.guest.tail_raise_exception(&mut m, exc);
                        }
                    }
                    return Err(Stop::Error(format!(
                        "{signature}: managed {type_name}: {message}"
                    )));
                }
                Err(e) => return Err(Stop::Error(format!("{signature}: {e}"))),
            };
            let mut m = self.machine.borrow_mut();
            self.finish(&mut m, rt, after)?;
            if signature.starts_with("UnityEngine.AssetBundle::Unload") {
                self.retire_bundle_handles(&mut m)?;
            }
            if let Some(address) = slot {
                self.write_component_slot(&mut m, rt, address, value.as_ref()
                    .ok_or_else(|| Stop::Error("missing component lookup result".into()))?)?;
                return Ok(Out::Ret(0));
            }
            let ret = self.result(&mut m, rt, result_shape, value, sret)?;
            Ok(Out::Ret(ret))
        }).ok_or_else(|| Stop::Error(format!(
            "{signature}: CLR runtime is not parked for guest engine call"
        )))?
    }

    /// Invokes a guest IL2CPP method on behalf of `Runtime::invoke`.
    fn invoke_guest_from_clr(
        &self,
        vm: &mut Runtime,
        method: &MethodHandle,
        args: &[Value],
    ) -> crysirror_dotnet::clr::Result<Option<Value>> {
        let (method_name, is_static, param_sigs, ret_sig, owner_ty) = {
            let asm = vm.assembly(method.assembly)?;
            let def = asm.method(method.token)?;
            let owner = TypeHandle {
                assembly: method.assembly,
                token: def.owner,
                generic_args: method.type_args.clone(),
            };
            (
                def.name.clone(),
                !def.signature.has_this,
                def.signature.params.clone(),
                def.signature.return_type.clone(),
                owner,
            )
        };

        let guest_method = match self.metadata.guest_method(method) {
            Some(ptr) => ptr,
            None => {
                let mut m = self.machine.borrow_mut();
                let Some(class) = self
                    .metadata
                    .class_for_type(vm, &self.guest, &mut m, &owner_ty)
                    .map_err(map_stop)?
                else {
                    return Err(ClrError::MissingMethod(format!(
                        "{}::{method_name}",
                        vm.type_name(&owner_ty).unwrap_or_default()
                    )));
                };
                self.guest
                    .method_in_hierarchy(&mut m, class, &method_name, param_sigs.len() as u64)
                    .map_err(map_stop)?
                    .ok_or_else(|| {
                        ClrError::MissingMethod(format!(
                            "{}::{method_name}",
                            vm.type_name(&owner_ty).unwrap_or_default()
                        ))
                    })?
            }
        };

        // Resolve receiver `this` for instance methods, syncing serialized
        // MonoBehaviour/ScriptableObject fields before non-.ctor messages.
        let (guest_this, param_values) = if is_static {
            (0u64, args)
        } else {
            let Some((first, rest)) = args.split_first() else {
                return Err(ClrError::Host(format!(
                    "missing receiver for guest method {method_name}"
                )));
            };
            let this_ptr = self.receiver_to_guest(vm, first).map_err(map_stop)?;
            if this_ptr != 0
                && method_name != ".ctor"
                && let Value::Object(clr_obj) = first
                && let Some(id) = self.engine.world().ok().and_then(|w| w.try_id(first))
                && self.synced_scripts.borrow_mut().insert(id)
            {
                self.sync_clr_fields_to_guest(vm, *clr_obj, this_ptr, None).map_err(map_stop)?;
            }
            (this_ptr, rest)
        };

        // A closed parent can supply a distinct MethodInfo even for a
        // nonvirtual Unity message. Resolve it before virtual dispatch.
        let guest_method = if guest_this != 0 && let Some(&class) = self.metadata.type_to_class.get(
            &TypeHandle { generic_args: Default::default(), ..owner_ty.clone() }
        ) && (!owner_ty.generic_args.is_empty()
            || self.metadata.class_names.get(&class).is_some_and(|n| n.contains('`'))) {
            self.guest.instance_method(&mut self.machine.borrow_mut(), guest_this, class, guest_method)
                .map_err(map_stop)?
        } else {
            guest_method
        };
        // Resolve virtual dispatch for non-constructor instance calls.
        let resolved_method = if guest_this != 0 && method_name != ".ctor" {
            let mut m = self.machine.borrow_mut();
            self.guest
                .virtual_method(&mut m, guest_this, guest_method)
                .unwrap_or(guest_method)
        } else {
            guest_method
        };

        if self.trace_calls {
            eprintln!("unity guest <- {}::{method_name} this={guest_this:#x}", vm.type_name(&owner_ty)?);
        }

        // Marshal CLR arguments into guest values/objects while `vm` is live.
        let mut owned_buffers: Vec<Vec<u8>> = Vec::with_capacity(param_values.len());
        let mut arg_kinds: Vec<Option<u64>> = Vec::with_capacity(param_values.len());
        let mut refs = Vec::new();
        let mut arrays = Vec::new();
        {
            let mut m = self.machine.borrow_mut();
            for (val, sig) in param_values.iter().zip(&param_sigs) {
                if let crysirror_dotnet::clr::metadata::TypeSig::ByRef(inner) = sig {
                    let Value::ByRef(slot) = val else {
                        return Err(ClrError::Host(format!("{method_name}: expected managed reference")));
                    };
                    let ty = vm.signature_type(method.assembly, inner, &method.type_args, &method.method_args)?;
                    if !vm.value_type_handle(&ty)? {
                        return Err(ClrError::Host(format!("{method_name}: managed object ref unsupported")));
                    }
                    let Some(size) = vm.unmanaged_size(&ty)? else {
                        return Err(ClrError::Host(format!("{method_name}: ref contains managed references")));
                    };
                    let value = vm.read_byref(slot)?;
                    let bytes = vm.native_value_image(&ty, &value)?;
                    if bytes.len() != size || self.metadata.type_to_class.get(&ty)
                        .and_then(|class| self.metadata.value_sizes.get(class))
                        .is_some_and(|n| *n != size)
                    {
                        return Err(ClrError::Host(format!("{method_name}: incompatible ref layout")));
                    }
                    refs.push(byref::Slot::new(arg_kinds.len(), slot.clone(), ty, size));
                    arg_kinds.push(None);
                    owned_buffers.push(bytes);
                    continue;
                }
                let ty = vm.signature_type(
                    method.assembly,
                    sig,
                    &method.type_args,
                    &method.method_args,
                )?;
                if !val.is_null()
                    && matches!(sig, crysirror_dotnet::clr::metadata::TypeSig::SzArray(_))
                    && let Some(elem) = vm.array_element_type(&ty)
                    && vm.value_type_handle(&elem)?
                    && let Some(size) = vm.unmanaged_size(&elem)?
                {
                    let (ptr, buffer) = callback_arrays::Buffer::send(self, &mut m, vm, val, elem, size)
                        .map_err(map_stop)?;
                    arrays.push(buffer);
                    arg_kinds.push(Some(ptr));
                    owned_buffers.push(Vec::new());
                    continue;
                }
                if vm.value_type_handle(&ty)? {
                    let bytes = match self.forwarded_payload(&mut m, vm, val, &ty).map_err(map_stop)? {
                        Some(payload) => payload,
                        None => vm.native_value_image(&ty, val)?,
                    };
                    arg_kinds.push(None);
                    owned_buffers.push(bytes);
                } else {
                    let ptr = self
                        .clr_object_to_guest(&mut m, vm, val)
                        .map_err(map_stop)?;
                    arg_kinds.push(Some(ptr));
                    owned_buffers.push(Vec::new());
                }
            }
        }
        let invoke_args: Vec<InvokeArg<'_>> = arg_kinds
            .iter()
            .zip(&owned_buffers)
            .map(|(obj, buf)| match obj {
                Some(ptr) => InvokeArg::Object(*ptr),
                None => InvokeArg::Value(buf.as_slice()),
            })
            .collect();

        // Park `vm` into `runtime_slot` so guest engine calls can borrow it,
        // then run `il2cpp_runtime_invoke` reentrantly.
        let outcome = {
            let _swap = self.runtime_slot.park(vm).ok_or_else(|| ClrError::Host("guest CLR already parked".into()))?;
            self.invoke_with_refs(resolved_method, guest_this, &invoke_args, &mut refs)
                .map_err(map_stop)?
        };
        // Managed side effects precede even a managed exception.
        for slot in refs {
            slot.write_back(vm)?;
        }
        for array in arrays {
            array.publish(&mut self.machine.borrow_mut(), vm).map_err(map_stop)?;
        }

        match outcome {
            Outcome::Threw { class, message } => Err(ClrError::Managed {
                type_name: class,
                message,
                stack_trace: Vec::new(),
            }),
            Outcome::Returned(raw) => {
                // Native-value constructors (AnimationCurve, Gradient, ...)
                // store their new handle with a guest stfld, not an icall.
                // Publish it to the CLR mirror before restore or Instantiate.
                if method_name == ".ctor" && guest_this != 0
                    && let Some(Value::Object(obj)) = args.first()
                    && let Some(ptr_field) = native_ptr_field(vm, &owner_ty)
                {
                    self.sync_native_constructor(vm, *obj, guest_this, &ptr_field).map_err(map_stop)?;
                }
                if ret_sig.is_void() {
                    return Ok(None);
                }
                let ret_ty = vm.signature_type(
                    method.assembly,
                    &ret_sig,
                    &method.type_args,
                    &method.method_args,
                )?;
                if raw == 0 {
                    return Ok(Some(vm.default_value(&ret_ty)?));
                }
                let mut m = self.machine.borrow_mut();
                if vm.value_type_handle(&ret_ty)? {
                    Ok(Some(self.unbox_guest_return(&mut m, vm, raw, &ret_ty)?))
                } else {
                    let val = self
                        .guest_object_to_clr(&mut m, vm, raw, &ret_ty)
                        .map_err(map_stop)?;
                    Ok(Some(val))
                }
            }
        }
    }

    // il2cpp_runtime_invoke boxes value returns. A struct containing managed
    // references (e.g. an async result with a source) has no native CLR byte
    // image. Keep its guest box rooted just like a boxed message argument.
    // forwarded_payload will unbox it in the guest when it is passed back.
    fn unbox_guest_return(
        &self,
        m: &mut Machine,
        vm: &mut Runtime,
        raw: u64,
        ty: &TypeHandle,
    ) -> crysirror_dotnet::clr::Result<Value> {
        let Some(size) = vm.unmanaged_size(ty)? else {
            if self.trace_calls {
                eprintln!("unity guest boxed return {}", vm.type_name(ty)?);
            }
            return self.managed_reference(m, vm, raw).map_err(map_stop);
        };
        let payload = self.guest.unbox(m, raw).map_err(map_stop)?;
        let bytes = m.read(payload, size).map_err(map_stop)?;
        vm.native_value_from_image(ty, &bytes)
    }

    /// Converts a CLR reference `Value` into a guest `Il2CppObject*`.
    /// Allocating a script instance can run its type initializer, including
    /// managed-to-engine calls. Keep both the VM and the CPU available to
    /// nested imports just as for il2cpp_runtime_invoke.
    pub(super) fn receiver_to_guest(&self, vm: &mut Runtime, value: &Value) -> Res<u64> {
        let id = clr(self.engine.world())?.try_id(value);
        let Some(id) = id else {
            // Inline classes also have static constructors. An import during
            // il2cpp_object_new must be dispatched before .ctor runs.
            if let Value::Object(obj) = value
                && self.managed.borrow().handle(*obj).is_none()
            {
                let ty = clr(vm.runtime_type(value))?;
                if self.metadata.type_to_class.contains_key(&ty)
                    && !clr(vm.value_type_handle(&ty))?
                    && native_ptr_field(vm, &ty).is_none()
                    && let Some(base) = find(vm, "UnityEngine.Object")
                    && !clr(vm.type_assignable(&ty, &base))?
                {
                    let class = self.class_for(&mut self.machine.borrow_mut(), vm, &ty)?;
                    let ptr = self.allocate_receiver(vm, class)?;
                    let mut m = self.machine.borrow_mut();
                    if let Some(handle) = self.managed.borrow().handle(*obj) {
                        return self.guest.target(&mut m, handle);
                    }
                    self.remember_managed(&mut m, *obj, ptr)?;
                    return Ok(ptr);
                }
            }
            return self.clr_object_to_guest(&mut self.machine.borrow_mut(), vm, value);
        };
        let bundle = self.bundle_wrapper(id)?.as_ref() == Some(value);
        let handles = if bundle { &self.bundle_handles } else { &self.wrappers };
        if let Some(old) = handles.borrow().get(&id).copied() {
            return self.guest.target(&mut self.machine.borrow_mut(), old.handle);
        }
        let ty = clr(vm.runtime_type(value))?;
        let class = self.class_for(&mut self.machine.borrow_mut(), vm, &ty)?;
        let ptr = self.allocate_receiver(vm, class)?;
        // An initializer may have populated this very wrapper.
        if let Some(old) = handles.borrow().get(&id).copied() {
            return self.guest.target(&mut self.machine.borrow_mut(), old.handle);
        }
        let handle = self.link_object(&mut self.machine.borrow_mut(), ptr, id, bundle)?;
        handles.borrow_mut().insert(id, handle);
        Ok(ptr)
    }

    fn allocate_receiver(&self, vm: &mut Runtime, class: u64) -> Res<u64> {
        let entry = Il2Cpp::export_addr(&self.machine.borrow(), "il2cpp_object_new")?;
        let _parked = self.runtime_slot.park(vm).ok_or_else(|| Stop::Error("guest CLR already parked".into()))?;
        let ptr = self.drive_guest_call(entry, &[class])?;
        if ptr == 0 {
            return Err(Stop::Error("guest object allocation failed".into()));
        }
        Ok(ptr)
    }

    fn clr_object_to_guest(&self, m: &mut Machine, vm: &mut Runtime, value: &Value) -> Res<u64> {
        if value.is_null() {
            return Ok(0);
        }
        if let Value::Object(object) = value
            && let Some(handle) = self.managed.borrow().handle(*object)
        {
            return self.guest.target(m, handle);
        }
        let ty = clr(vm.runtime_type(value))?;
        let name = clr(vm.type_name(&ty))?;
        if name == "System.String" {
            let units = clr(vm.string_value(value))?;
            return text::new(m, &units);
        }
        if name == "System.Type" || name == "System.RuntimeType" {
            if let Some(target_ty) = clr(vm.type_of_object(value))?
                && let Some(class) = self.metadata.class_for_type(vm, &self.guest, m, &target_ty)?
            {
                return self.guest.type_object(m, class);
            }
            return Ok(0);
        }
        if let Some(object_ty) = find(vm, "UnityEngine.Object")
            && clr(vm.type_assignable(&ty, &object_ty))?
        {
            return self.engine_value_to_guest(m, vm, value);
        }
        if let Some(ptr_field) = native_ptr_field(vm, &ty)
            && let Ok(Some(class)) = self.metadata.class_for_type(vm, &self.guest, m, &ty)
            && let Ok(Some(guest_offset)) = self.guest.field_offset_opt(m, class, &ptr_field)
        {
            return self.native_ptr_value_to_guest(m, vm, value, &ty, &ptr_field, guest_offset);
        }
        if let Some(class) = self.metadata.class_for_type(vm, &self.guest, m, &ty)? {
            let ptr = self.guest.new_object(m, class)?;
            self.remember_managed(m, clr(value.as_object())?, ptr)?;
            return Ok(ptr);
        }
        Err(Stop::Error(format!("no guest class for {name}")))
    }

    /// Converts a guest `Il2CppObject*` into a CLR `Value` of expected `ty`.
    fn guest_object_to_clr(
        &self,
        m: &mut Machine,
        vm: &mut Runtime,
        raw: u64,
        ty: &TypeHandle,
    ) -> Res<Value> {
        if raw == 0 {
            return Ok(Value::Null);
        }
        let name = clr(vm.type_name(ty))?;
        if name == "System.String" {
            return text::read(m, vm, raw);
        }
        if name == "System.Type" {
            if let Some(class) = self.guest.class_from_system_type(m, raw)?
                && let Some(target_ty) =
                    self.metadata.type_for_class(vm, &self.guest, m, class)?
            {
                return Ok(Value::Object(clr(vm.type_object(&target_ty))?));
            }
            return Ok(Value::Null);
        }
        if let Some(object_ty) = find(vm, "UnityEngine.Object")
            && clr(vm.type_assignable(ty, &object_ty))?
        {
            let mut after = Vec::new();
            return self.engine_object(m, vm, raw, ty, &mut after);
        }
        self.managed_reference(m, vm, raw)
    }

    /// Copies serialized field values restored by `native::serial::restore` on
    /// the CLR mirror wrapper into the corresponding guest `Il2CppObject*`.
    fn sync_clr_fields_to_guest(
        &self,
        vm: &mut Runtime,
        clr_obj: ObjectRef,
        guest_obj: u64,
        restored: Option<&[FieldHandle]>,
    ) -> Res<()> {
        let fields_snapshot: Vec<(String, TypeHandle, Value)> = {
            let ObjectData::Instance { fields, .. } = clr(vm.heap.get(clr_obj))? else {
                return Ok(());
            };
            let pairs: Vec<_> = fields
                .iter()
                .filter(|(fh, _)| restored.is_none_or(|selected| selected.contains(fh)))
                .map(|(fh, val)| (fh.clone(), val.clone()))
                .collect();
            let mut out = Vec::with_capacity(pairs.len());
            for (fh, val) in pairs {
                let field_name = {
                    let Ok(asm) = vm.assembly(fh.assembly) else {
                        continue;
                    };
                    let Ok(def) = asm.field(fh.token) else {
                        continue;
                    };
                    if def.name == "m_CachedPtr" || def.flags & 0x10 != 0 {
                        continue;
                    }
                    def.name.clone()
                };
                let Ok(fty) = vm.field_type(&fh) else {
                    continue;
                };
                out.push((field_name, fty, val));
            }
            out
        };

        // A serialized PPtr can introduce a script before its first message.
        // Allocate the wrapper with a reentrant VM before taking the CPU for
        // the field copy. A failed .cctor would poison every later access.
        for (_, ty, val) in &fields_snapshot {
            let Value::Object(obj) = val else { continue };
            if clr(self.engine.world())?.try_id(val).is_some() {
                self.receiver_to_guest(vm, val)?;
                continue;
            }
            // Collection elements can introduce PPtrs too. In particular,
            // volume component type initializers call Shader.PropertyToID.
            // Calling object_new with Machine borrowed during list publication
            // cannot dispatch that call back into the engine.
            let values = if ty.is_builtin() && ty.generic_args.len() == 1
                && vm.type_name(ty).is_ok_and(|n| n.starts_with("System.Collections.Generic.List`1"))
                && !clr(vm.value_type_handle(&ty.generic_args[0]))?
            {
                clr(vm.list_values(*obj))?
            } else if let Some(elem) = vm.array_element_type(ty)
                && !clr(vm.value_type_handle(&elem))?
            {
                clr(vm.array_values(val))?
            } else {
                continue;
            };
            for element in &values {
                if matches!(element, Value::Object(_)) && clr(self.engine.world())?.try_id(element).is_some() {
                    self.receiver_to_guest(vm, element)?;
                }
            }
        }
        let m = &mut *self.machine.borrow_mut();
        let class = self.guest.class_of(m, guest_obj)?;
        let guest_fields = self.script_layout(m, class)?;

        for (name, fty, val) in fields_snapshot {
            let Some(&(offset,field_ty)) = guest_fields.get(&name) else {
                continue;
            };
            if offset == 0 {
                continue;
            }
            let slot = guest_obj + offset;
            if clr(vm.value_type_handle(&fty))? {
                match vm.native_value_image(&fty, &val) {
                    Ok(bytes) if restored.is_some() || bytes.iter().any(|&b| b != 0) => {
                        m.write(slot, &bytes)?;
                    }
                    Err(_) if matches!(val, Value::Struct(_)) && restored.is_some() => {
                        // Structs with references (e.g. FaceInfo's names and
                        // metrics) need the actual IL2CPP offsets and barriers.
                        if !self.restore_record(m, vm, guest_obj, slot, &fty, &val)?
                            && self.trace_calls {
                            eprintln!("unity il2cpp-abi unsupported serialized struct {name} {}", clr(vm.type_name(&fty))?);
                        }
                    }
                    _ => {}
                }
            } else if !val.is_null() && fty.is_builtin() && fty.generic_args.len()==1
                && vm.type_name(&fty).is_ok_and(|n|n.starts_with("System.Collections.Generic.List`1")) {
                self.restore_list(m,vm,guest_obj,slot,field_ty,clr(val.as_object())?,&fty.generic_args[0])?;
            } else if val.is_null() {
                if restored.is_some() { self.guest.set_reference(m,guest_obj,slot,0)?; }
            } else {
                if let Ok(elem_ty) = vm
                    .array_element_type(&fty)
                    .ok_or(())
                {
                    if let Ok(arr_ptr) = self.clr_array_to_guest(m, vm, &val, &elem_ty)
                        && arr_ptr != 0
                    {
                        self.guest.set_reference(m, guest_obj, slot, arr_ptr)?;
                    }
                } else if let Ok(ptr) = self.clr_object_to_guest(m, vm, &val)
                    && ptr != 0
                {
                    self.guest.set_reference(m, guest_obj, slot, ptr)?;
                }
            }
        }
        Ok(())
    }

    fn clr_array_to_guest(
        &self,
        m: &mut Machine,
        vm: &mut Runtime,
        value: &Value,
        elem_ty: &TypeHandle,
    ) -> Res<u64> {
        let values = clr(vm.array_values(value))?;
        let Some(elem_class) = self.metadata.class_for_type(vm, &self.guest, m, elem_ty)? else {
            return Ok(0);
        };
        let array = self.guest.new_array(m, elem_class, values.len() as u64)?;
        let held = self.guest.retain(m, array)?;
        let written = self.write_array_elements(m, vm, array, elem_ty, &values, 0);
        self.guest.release(m, held)?;
        written.map(|()| array)
    }

    // The caller keeps the destination rooted until all write barriers finish,
    // including when a nested conversion fails or reports a mismatched stride.
    fn write_array_elements(
        &self,
        m: &mut Machine,
        vm: &mut Runtime,
        array: u64,
        elem: &TypeHandle,
        values: &[Value],
        old: u64,
    ) -> Res<()> {
        let (data, len, stride) = self.guest.array(m, array)?;
        let count = values.len() as u64;
        if len < old.max(count) {
            return Err(Stop::Error("array output truncated".into()));
        }
        if clr(vm.value_type_handle(elem))? {
            if let Some(first) = values.first()
                && matches!(first, Value::Struct(_))
                && vm.native_value_image(elem, first).is_err()
                && let Some(layout) = records::Record::inspect(vm, &self.guest, m, &self.metadata, elem)
            {
                return layout.replace(self, m, vm, array, values, old);
            }
            for (i, v) in values.iter().enumerate() {
                let bytes = clr(vm.native_value_image(elem, v))?;
                if bytes.len() as u64 != stride {
                    return Err(Stop::Error("invalid value element stride".into()));
                }
                m.write(data + i as u64 * stride, &bytes)?;
            }
        } else {
            if stride != 8 {
                return Err(Stop::Error("invalid reference stride".into()));
            }
            for (i, v) in values.iter().enumerate() {
                let ptr = self.clr_object_to_guest(m, vm, v)?;
                self.guest
                    .set_reference(m, array, data + i as u64 * stride, ptr)?;
            }
            for i in count..old {
                self.guest.set_reference(m, array, data + i * stride, 0)?;
            }
        }
        Ok(())
    }

    fn argument(
        &self,
        m: &mut Machine,
        vm: &mut Runtime,
        i: usize,
        shape: &Shape,
        after: &mut Vec<After>,
    ) -> Res<Value> {
        let raw = match shape {
            Shape::F32 | Shape::F64 => m.float_arg(i)?,
            _ => m.arg(i)?,
        };
        Ok(match shape {
            Shape::Void => return Err(Stop::Error("void engine call argument".into())),
            Shape::Integer(size, signed) => integer(raw, *size, *signed),
            Shape::F32 => Value::F32(f32::from_bits(raw as u32)),
            Shape::F64 => Value::F64(f64::from_bits(raw)),
            Shape::Pointer => Value::NativeInt(raw as isize),
            _ if raw == 0 && !matches!(shape, Shape::Plain(..)) => Value::Null,
            Shape::DynamicArray => {
                let kind = self.input_array_shape(m, vm, raw)?;
                return self.argument(m, vm, i, &kind, after);
            }
            Shape::InputList | Shape::OutputList => self.list_argument(
                m, vm, raw, matches!(shape, Shape::InputList), after,
            )?,
            Shape::ManagedReference => self.managed_reference(m, vm, raw)?,
            Shape::TextOut => {
                let ty = vm.builtin("System.String");
                let array = clr(vm.new_array(ty, vec![Value::Null]))?;
                let from = ManagedByRef::ArrayElement { array, index: 0 };
                after.push(After::StoreText { from: from.clone(), to: raw });
                Value::ByRef(from)
            }
            Shape::Text => text::read(m, vm, raw)?,
            Shape::SystemType => {
                let Some(class) = self.guest.class_from_system_type(m, raw)? else {
                    return Ok(Value::Null);
                };
                let Some(ty) = self.metadata.type_for_class(vm, &self.guest, m, class)? else {
                    return Err(Stop::Error(format!(
                        "unresolved guest System.Type {}",
                        self.guest.class_full_name(m, class)?
                    )));
                };
                Value::Object(clr(vm.type_object(&ty))?)
            }
            // The Windows x64 ABI passes non-{1,2,4,8}-byte aggregates by address.
            Shape::Plain(ty, size) => {
                let bytes = if matches!(size, 1 | 2 | 4 | 8) {
                    raw.to_le_bytes()[..*size].to_vec()
                } else {
                    m.read(raw, *size)?
                };
                clr(vm.native_value_from_image(ty, &bytes))?
            }
            Shape::RecordRef(layout) => layout.arg(self, m, vm, raw)?,
            Shape::TrailRef(layout, output) => layout.argument(self, m, vm, raw, *output, after)?,
            Shape::RecordOut(layout) => layout.output(vm, raw, after)?,
            Shape::RecordArray(layout) => layout.array(self, m, vm, raw)?,
            Shape::ClassRecord(layout, array) => layout.read(self, m, vm, raw, *array)?,
            Shape::OwnerRef(ty, field, owner) => {
                let ptr = m.r64(raw)?;
                let object = if ptr == 0 {
                    Value::Null
                } else {
                    self.engine_object(m, vm, ptr, owner, after)?
                };
                let Value::Struct(mut module) = clr(vm.default_value(ty))? else {
                    return Err(Stop::Error("expected a managed accessor struct".into()));
                };
                module.fields.insert(field.clone(), object.clone());
                let boxed = clr(clr(vm.box_value(Value::Struct(module), ty))?.as_object())?;
                let from = ManagedByRef::Boxed(boxed);
                after.push(After::CheckOwner { from: from.clone(), field: field.clone(), object });
                Value::ByRef(from)
            }
            Shape::PlainRef(ty, size) => {
                let bytes = m.read(raw, *size)?;
                let value = clr(vm.native_value_from_image(ty, &bytes))?;
                let boxed = clr(clr(vm.box_value(value, ty))?.as_object())?;
                let from = ManagedByRef::Boxed(boxed);
                after.push(After::StorePlain {
                    from: from.clone(),
                    ty: ty.clone(),
                    to: raw,
                });
                Value::ByRef(from)
            }
            Shape::ManagedSpanRef(ty, size) => {
                let mut bytes = m.read(raw, (*size).max(12))?;
                let guest_begin = u64::from_le_bytes(bytes[0..8].try_into().unwrap());
                let len = i32::from_le_bytes(bytes[8..12].try_into().unwrap());
                let mut temp_clr_ptr = 0usize;
                if guest_begin > 1 && len > 0 {
                    let n = len as usize;
                    let data = m
                        .read(guest_begin, n.saturating_mul(2))
                        .or_else(|_| m.read(guest_begin, n))?;
                    temp_clr_ptr = clr(vm.allocate_domain_storage(data.len().max(2), 16))?;
                    clr(vm.write_native(temp_clr_ptr, &data))?;
                    bytes[0..8].copy_from_slice(&(temp_clr_ptr as u64).to_le_bytes());
                }
                let value = clr(vm.native_value_from_image(ty, &bytes[..*size]))?;
                let boxed = clr(clr(vm.box_value(value, ty))?.as_object())?;
                let from = ManagedByRef::Boxed(boxed);
                after.push(After::StoreManagedSpan {
                    from: from.clone(),
                    ty: ty.clone(),
                    to: raw,
                    temp_clr_ptr,
                    guest_orig_ptr: guest_begin,
                });
                Value::ByRef(from)
            }
            Shape::BlittableArrayRef(ty, size) | Shape::BlittableListRef(ty, size) => {
                let mut bytes = m.read(raw, (*size).max(16))?;
                let guest_data = u64::from_le_bytes(bytes[0..8].try_into().unwrap());
                let count = i32::from_le_bytes(bytes[8..12].try_into().unwrap());
                let mut temp_clr_ptr = 0usize;
                if guest_data > 1 && count > 0 {
                    // Copy leading elements (assume up to 16 bytes per element if readable,
                    // falling back to 4 then 1 byte per element for tight buffers).
                    let n = count as usize;
                    let data = m
                        .read(guest_data, n.saturating_mul(16))
                        .or_else(|_| m.read(guest_data, n.saturating_mul(4)))
                        .or_else(|_| m.read(guest_data, n))?;
                    temp_clr_ptr = clr(vm.allocate_domain_storage(data.len().max(16), 16))?;
                    clr(vm.write_native(temp_clr_ptr, &data))?;
                    bytes[0..8].copy_from_slice(&(temp_clr_ptr as u64).to_le_bytes());
                }
                let value = clr(vm.native_value_from_image(ty, &bytes[..*size]))?;
                let boxed = clr(clr(vm.box_value(value, ty))?.as_object())?;
                let from = ManagedByRef::Boxed(boxed);
                after.push(After::StoreBlittableWrapper {
                    from: from.clone(),
                    ty: ty.clone(),
                    to: raw,
                    temp_clr_ptr,
                    guest_orig_ptr: guest_data,
                });
                Value::ByRef(from)
            }
            Shape::ScalarRef(size, signed) => {
                let bytes = m.read(raw, usize::from(*size))?;
                let mut padded = [0u8; 8];
                padded[..bytes.len()].copy_from_slice(&bytes);
                let value = integer(u64::from_le_bytes(padded), *size, *signed);
                let ty = vm.builtin(if *size == 8 { "System.Int64" } else { "System.Int32" });
                let boxed = clr(clr(vm.box_value(value, &ty))?.as_object())?;
                let from = ManagedByRef::Boxed(boxed);
                after.push(After::StoreScalar {
                    from: from.clone(),
                    size: *size,
                    to: raw,
                });
                Value::ByRef(from)
            }
            Shape::F32Ref => {
                let val = Value::F32(f32::from_bits(m.r32(raw)?));
                let ty = vm.builtin("System.Single");
                let boxed = clr(clr(vm.box_value(val, &ty))?.as_object())?;
                let from = ManagedByRef::Boxed(boxed);
                after.push(After::StoreF32 {
                    from: from.clone(),
                    to: raw,
                });
                Value::ByRef(from)
            }
            Shape::F64Ref => {
                let val = Value::F64(f64::from_bits(m.r64(raw)?));
                let ty = vm.builtin("System.Double");
                let boxed = clr(clr(vm.box_value(val, &ty))?.as_object())?;
                let from = ManagedByRef::Boxed(boxed);
                after.push(After::StoreF64 {
                    from: from.clone(),
                    to: raw,
                });
                Value::ByRef(from)
            }
            Shape::PointerRef => {
                let val = Value::NativeInt(m.r64(raw)? as isize);
                let ty = vm.builtin("System.IntPtr");
                let boxed = clr(clr(vm.box_value(val, &ty))?.as_object())?;
                let from = ManagedByRef::Boxed(boxed);
                after.push(After::StorePointer {
                    from: from.clone(),
                    to: raw,
                });
                Value::ByRef(from)
            }
            Shape::PlainArray(ty, size) | Shape::RectArray(ty, size, _) => {
                let (data, length, stride) = self.guest.array(m, raw)?;
                let dims = if let Shape::RectArray(_, _, rank) = shape {
                    Some(self.guest.rect_dims(m, raw, *rank, length)?)
                } else {
                    None
                };
                if stride != *size as u64 {
                    return Err(Stop::Error(format!(
                        "guest array elements have {stride} bytes, not {size}"
                    )));
                }
                let byte_len = size.checked_mul(length as usize)
                    .ok_or_else(|| Stop::Error("guest array length overflow".into()))?;
                let lengths = [length as usize];
                let array = Value::Object(clr(vm.array_from_native_image(
                    ty,
                    dims.as_deref().unwrap_or(&lengths),
                    m.read(data, byte_len)?,
                ))?);
                after.push(After::Elements {
                    array: array.clone(),
                    ty: ty.clone(),
                    to: data,
                    byte_len,
                });
                array
            }
            Shape::StringArray => {
                let (data, length, stride) = self.guest.array(m, raw)?;
                let mut values = Vec::with_capacity(length as usize);
                for idx in 0..length {
                    let elem = m.r64(data + stride * idx)?;
                    if elem == 0 {
                        values.push(Value::Null);
                    } else {
                        values.push(text::read(m, vm, elem)?);
                    }
                }
                let str_ty = vm.builtin("System.String");
                Value::Object(clr(vm.new_array(str_ty, values))?)
            }
            Shape::Engine(ty) => self.engine_object(m, vm, raw, ty, after)?,
            Shape::EngineRef(ty) => {
                let current_ptr = m.r64(raw)?;
                let initial = if current_ptr == 0 {
                    Value::Null
                } else {
                    self.engine_object(m, vm, current_ptr, ty, after)?
                };
                let arr_elem = ty.clone();
                let arr = clr(vm.new_array(arr_elem, vec![initial]))?;
                let from = ManagedByRef::ArrayElement {
                    array: arr,
                    index: 0,
                };
                after.push(After::StoreEngine {
                    from: from.clone(),
                    to: raw,
                });
                Value::ByRef(from)
            }
            Shape::EngineArray(ty) => {
                let (data, length, stride) = self.guest.array(m, raw)?;
                if stride != 8 {
                    return Err(Stop::Error("invalid engine array element stride".into()));
                }
                let mut values = Vec::with_capacity(length as usize);
                for idx in 0..length {
                    let elem = m.r64(data + stride * idx)?;
                    if elem == 0 {
                        values.push(Value::Null);
                    } else {
                        values.push(self.engine_object(m, vm, elem, ty, after)?);
                    }
                }
                let array = Value::Object(clr(vm.new_array(ty.clone(), values.clone()))?);
                after.push(After::References { array: array.clone(), before: values, to: raw });
                array
            }
            Shape::NativePtr {
                ty,
                ptr_field,
                guest_offset,
            } => {
                if ptr_field == "m_NativePtr" {
                    let expected = self.class_for(m, vm, ty)?;
                    let actual = self.guest.class_of(m, raw)?;
                    if actual != expected && !self.guest.class_is_assignable_from(m, expected, actual)? {
                        return Err(Stop::Error("invalid capture receiver type".into()));
                    }
                }
                let ptr = m.r64(raw + *guest_offset)?;
                // An attachment is removed by its managed identity. Creating a
                // new CLR mirror per call breaks RemoveCommandBuffer.
                let obj = if ptr != 0 && clr(vm.type_name(ty))? == "UnityEngine.Rendering.CommandBuffer" {
                    clr(self.managed_reference(m, vm, raw)?.as_object())?
                } else {
                    clr(vm.new_object(ty))?
                };
                if ptr == 0 {
                    after.push(After::AdoptNativePtr {
                        object: Value::Object(obj),
                        guest: raw,
                        ptr_field: ptr_field.clone(),
                        guest_offset: *guest_offset,
                    });
                } else {
                    clr(vm.set_field(obj, ptr_field, Value::NativeInt(ptr as isize)))?;
                }
                Value::Object(obj)
            }
        })
    }

    fn engine_object(
        &self,
        m: &mut Machine,
        vm: &mut Runtime,
        guest: u64,
        ty: &TypeHandle,
        after: &mut Vec<After>,
    ) -> Res<Value> {
        let header = m.r64(guest + self.cached_ptr)?;
        if header == 0 {
            // A constructor passes the fresh wrapper it is about to bind.
            let object = Value::Object(clr(vm.new_object(ty))?);
            after.push(After::AdoptEngine {
                object: object.clone(),
                guest,
            });
            return Ok(object);
        }
        let id = m.r32(header + 12)? as i32;
        let bundle_handle = self.bundle_handles.borrow().get(&id).copied();
        if let Some(handle) = bundle_handle
            && handle.header == header && self.guest.target(m, handle.handle)? == guest
        {
            return self.bundle_wrapper(id)?
                .ok_or_else(|| Stop::Error("IL2CPP received an unloaded AssetBundle".into()));
        }
        if self.wrappers.borrow().get(&id).is_none_or(|entry| entry.header != header) {
            return Err(Stop::Error("unknown IL2CPP Unity object header".into()));
        }
        // Prefer the canonical CLR wrapper registered in `Engine::world()` so
        // `World::id()` resolves it without creating a duplicate unregistered object.
        if let Ok(world) = self.engine.world()
            && let Ok(existing) = world.wrapper(id)
        {
            return Ok(existing);
        }
        let object = clr(vm.new_object(ty))?;
        let _ = vm.set_field(object, "m_CachedPtr", Value::NativeInt(id as isize));
        Ok(Value::Object(object))
    }

    fn engine_id(&self, vm: &mut Runtime, object: &Value) -> Res<i32> {
        if let Ok(world) = self.engine.world()
            && let Some(id) = world.try_id(object)
        {
            return Ok(id);
        }
        match clr(vm.get_field(clr(object.as_object())?, "m_CachedPtr"))? {
            Value::NativeInt(id) => Ok(id as i32),
            other => Ok(integer_bits(&other)? as i32),
        }
    }

    pub(super) fn write_component_slot(
        &self, m: &mut Machine, vm: &mut Runtime, next: u64, value: &Value,
    ) -> Res<()> {
        let thread = &m.threads[m.current];
        if next < thread.limit + 8 || next >= thread.base || !next.is_multiple_of(8) {
            return Err(Stop::Error("invalid guest CastHelper stack address".into()));
        }
        let pointer = if value.is_null() { 0 } else { self.engine_value_to_guest(m, vm, value)? };
        m.w64(next - 8, pointer)
    }

    fn bundle_wrapper(&self, id: i32) -> Res<Option<Value>> {
        let Some(index) = crate::native::world::reference::bundle_index(id) else {
            return Ok(None);
        };
        let bundles = clr(self.engine.bundles())?;
        Ok(bundles.live.values().find(|b| b.index == index)
            .map(|b| Value::Object(b.wrapper.object())))
    }

    // UnityEngine.Object.GetInstanceID on IL2CPP dereferences m_CachedPtr
    // directly. Expose the same +8 offset as the CLR player. Keep our world
    // generation in a separate word: reloaded resources may reuse an ID.
    fn link_object(&self, m: &mut Machine, object: u64, id: i32, bundle: bool) -> Res<EngineHandle> {
        let instance = if bundle { None } else {
            let world = clr(self.engine.world())?;
            world.instance_id(id).ok()
        };
        let header = m.alloc(16)?;
        let result = (|| {
            m.w32(header + 8, instance.unwrap_or(id) as u32)?;
            m.w32(header + 12, id as u32)?;
            m.w64(object + self.cached_ptr, header)?;
            self.guest.retain(m, object)
        })();
        match result {
            Ok(handle) => Ok(EngineHandle { handle, header, world_owned: instance.is_some() }),
            Err(err) => {
                let _ = m.w64(object + self.cached_ptr, 0);
                m.dealloc(header);
                Err(err)
            }
        }
    }

    fn unlink_object(&self, m: &mut Machine, entry: EngineHandle) -> Res<()> {
        let ptr = self.guest.target(m, entry.handle)?;
        if ptr != 0 && m.r64(ptr + self.cached_ptr)? == entry.header {
            m.w64(ptr + self.cached_ptr, 0)?;
        }
        self.guest.release(m, entry.handle)?;
        m.dealloc(entry.header);
        Ok(())
    }

    pub(super) fn retire_bundle_handles(&self, m: &mut Machine) -> Res<()> {
        let retained: Vec<_> = self.bundle_handles.borrow().iter()
            .map(|(&id, &handle)| (id, handle)).collect();
        for (id, handle) in retained {
            if self.bundle_wrapper(id)?.is_none() {
                self.unlink_object(m, handle)?;
                self.bundle_handles.borrow_mut().remove(&id);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn check_owner_view(
        &self, m: &mut Machine, vm: &mut Runtime, ptr: u64, object: &Value,
    ) {
        let kind = shape(vm, &self.guest, m, &self.metadata, "UnityEngine.OwnerView&").unwrap();
        let Shape::OwnerRef(_, field, _) = &kind else { panic!("expected a managed owner") };
        let slot = m.alloc(16).unwrap();
        m.w64(slot + 8, 0xaa55).unwrap();
        for (input, expected) in [(ptr, object), (0, &Value::Null)] {
            m.w64(slot, input).unwrap();
            m.set(10, slot);
            let mut after = vec![];
            let Value::ByRef(r) = self.argument(m, vm, 0, &kind, &mut after).unwrap() else {
                panic!("missing byref");
            };
            let Value::Struct(view) = vm.read_byref(&r).unwrap() else { panic!("missing owner view") };
            assert_eq!(view.fields.get(field), Some(expected));
            self.finish(m, vm, after).unwrap();
            assert_eq!(m.r64(slot).unwrap(), input);
            assert_eq!(m.r64(slot + 8).unwrap(), 0xaa55);
        }
        m.dealloc(slot);
    }

    #[cfg(test)]
    pub(super) fn round_trip_engine_wrapper(
        &self, m: &mut Machine, vm: &mut Runtime, value: &Value,
    ) -> Res<(u64, Value)> {
        let ptr = self.engine_value_to_guest(m, vm, value)?;
        let ty = clr(vm.runtime_type(value))?;
        Ok((ptr, self.engine_object(m, vm, ptr, &ty, &mut vec![])?))
    }

    fn engine_value_to_guest(
        &self,
        m: &mut Machine,
        vm: &mut Runtime,
        value: &Value,
    ) -> Res<u64> {
        let id = self.engine_id(vm, value)?;
        if id == 0 {
            return Ok(0);
        }
        let is_bundle = self.bundle_wrapper(id)?.as_ref() == Some(value);
        let wrappers = if is_bundle {
            &self.bundle_handles
        } else {
            &self.wrappers
        };
        let known = wrappers.borrow().get(&id).copied();
        if let Some(handle) = known {
            return self.guest.target(m, handle.handle);
        }
        let ty = clr(vm.runtime_type(value))?;
        let class = self.class_for(m, vm, &ty)?;
        let object = self.guest.new_object(m, class)?;
        let handle = self.link_object(m, object, id, is_bundle)?;
        wrappers.borrow_mut().insert(id, handle);
        Ok(object)
    }

    pub(super) fn sync_native_constructor(
        &self, vm: &mut Runtime, object: ObjectRef, raw: u64, field: &str,
    ) -> Res<()> {
        let mut m = self.machine.borrow_mut();
        let class = self.guest.class_of(&mut m, raw)?;
        let offset = self.guest.field_offset(&mut m, class, field)?;
        let ptr = m.r64(raw + offset)?;
        clr(vm.set_field(object, field, Value::NativeInt(ptr as isize)))?;
        // Keep the constructed wrapper alive only for its CLR mirror's
        // lifetime. A permanent strong handle would prevent finalization.
        if self.managed.borrow().handle(object).is_none() {
            self.remember_managed(&mut m, object, raw)?;
        }
        Ok(())
    }

    fn native_ptr_value_to_guest(
        &self,
        m: &mut Machine,
        vm: &mut Runtime,
        value: &Value,
        ty: &TypeHandle,
        ptr_field: &str,
        guest_offset: u64,
    ) -> Res<u64> {
        let ptr = match clr(vm.get_field(clr(value.as_object())?, ptr_field))? {
            Value::NativeInt(p) => p as u64,
            other => integer_bits(&other)?,
        };
        let actual_ty = clr(vm.runtime_type(value)).unwrap_or_else(|_| ty.clone());
        let class = self.class_for(m, vm, &actual_ty)?;
        // A coroutine yields its AsyncOperation as System.Object. Join the
        // bidirectional object table before exposing the operation so Current,
        // completion callbacks and the scheduler all see the same live wrapper.
        if ptr != 0 && let Some(base) = find(vm, "UnityEngine.AsyncOperation")
            && clr(vm.type_assignable(&actual_ty, &base))?
        {
            let owner = clr(value.as_object())?;
            if let Some(handle) = self.managed.borrow().handle(owner) {
                return self.guest.target(m, handle);
            }
            let object = self.guest.new_object(m, class)?;
            m.w64(object + guest_offset, ptr)?;
            self.remember_managed(m, owner, object)?;
            return Ok(object);
        }
        if ptr != 0
            && let Some(handle) = self.native_wrappers.borrow().get(&(class, ptr)).copied()
        {
            return self.guest.target(m, handle);
        }
        let object = self.guest.new_object(m, class)?;
        m.w64(object + guest_offset, ptr)?;
        if ptr != 0 {
            let handle = self.guest.retain(m, object)?;
            self.native_wrappers.borrow_mut().insert((class, ptr), handle);
        }
        Ok(object)
    }

    fn finish(&self, m: &mut Machine, vm: &mut Runtime, after: Vec<After>) -> Res<()> {
        for step in after {
            match step {
                After::Trails(output) => output.publish(self, m, vm)?,
                After::Record(layout, from, ptr) => {
                    let value = clr(vm.read_byref(&from))?;
                    layout.publish_out(self, m, vm, ptr, &value)?;
                }
                After::CheckOwner { from, field, object } => {
                    // Module accessors mutate the owner. They must leave
                    // the original GC-tracked reference slot untouched.
                    let Value::Struct(module) = clr(vm.read_byref(&from))? else {
                        return Err(Stop::Error("invalid accessor after callback".into()));
                    };
                    if module.fields.get(&field) != Some(&object) {
                        return Err(Stop::Error("replacing a Unity accessor owner is unsupported".into()));
                    }
                }
                After::StorePlain { from, ty, to } => {
                    let value = clr(vm.read_byref(&from))?;
                    let bytes = clr(vm.native_value_image(&ty, &value))?;
                    m.write(to, &bytes)?;
                }
                After::StoreManagedSpan {
                    from,
                    ty,
                    to,
                    temp_clr_ptr,
                    guest_orig_ptr,
                } => {
                    let value = clr(vm.read_byref(&from))?;
                    let mut bytes = clr(vm.native_value_image(&ty, &value))?;
                    if bytes.len() >= 12 {
                        let new_ptr = u64::from_le_bytes(bytes[0..8].try_into().unwrap());
                        let new_len = i32::from_le_bytes(bytes[8..12].try_into().unwrap());
                        if new_ptr == temp_clr_ptr as u64 {
                            bytes[0..8].copy_from_slice(&guest_orig_ptr.to_le_bytes());
                        } else if new_ptr > 1 && new_len > 0 {
                            let n = new_len as usize;
                            let out_data = vm
                                .read_native(new_ptr as usize, n.saturating_mul(2))
                                .or_else(|_| vm.read_native(new_ptr as usize, n));
                            if let Ok(data) = out_data {
                                let guest_buf = m.alloc(data.len().max(2) as u64)?;
                                m.write(guest_buf, &data)?;
                                bytes[0..8].copy_from_slice(&guest_buf.to_le_bytes());
                            }
                        }
                    }
                    m.write(to, &bytes)?;
                    if temp_clr_ptr != 0 {
                        let _ = vm.release_domain_storage(temp_clr_ptr);
                    }
                }
                After::StoreBlittableWrapper {
                    from,
                    ty,
                    to,
                    temp_clr_ptr,
                    guest_orig_ptr,
                } => {
                    let value = clr(vm.read_byref(&from))?;
                    let mut bytes = clr(vm.native_value_image(&ty, &value))?;
                    if bytes.len() >= 12 {
                        let new_ptr = u64::from_le_bytes(bytes[0..8].try_into().unwrap());
                        let new_size = i32::from_le_bytes(bytes[8..12].try_into().unwrap());
                        if new_ptr == temp_clr_ptr as u64 {
                            bytes[0..8].copy_from_slice(&guest_orig_ptr.to_le_bytes());
                        } else if new_ptr > 1 && new_size > 0 {
                            let n = new_size as usize;
                            let out_data = vm
                                .read_native(new_ptr as usize, n.saturating_mul(4))
                                .or_else(|_| vm.read_native(new_ptr as usize, n));
                            if let Ok(data) = out_data {
                                let guest_buf = m.alloc(data.len().max(4) as u64)?;
                                m.write(guest_buf, &data)?;
                                bytes[0..8].copy_from_slice(&guest_buf.to_le_bytes());
                            }
                        }
                    }
                    m.write(to, &bytes)?;
                    if temp_clr_ptr != 0 {
                        let _ = vm.release_domain_storage(temp_clr_ptr);
                    }
                }
                After::StoreScalar { from, size, to } => {
                    let value = clr(vm.read_byref(&from))?;
                    write_scalar(m, to, size, &value)?;
                }
                After::StoreF32 { from, to } => {
                    let value = clr(vm.read_byref(&from))?;
                    m.w32(to, f32_bits(&value)?)?;
                }
                After::StoreF64 { from, to } => {
                    let value = clr(vm.read_byref(&from))?;
                    m.w64(to, f64_bits(&value)?)?;
                }
                After::StorePointer { from, to } => {
                    let value = clr(vm.read_byref(&from))?;
                    let bits = match value {
                        Value::NativeInt(p) => p as u64,
                        other => integer_bits(&other)?,
                    };
                    m.w64(to, bits)?;
                }
                After::StoreText { from, to } => {
                    let value = clr(vm.read_byref(&from))?;
                    let ptr = self.result(m, vm, &Shape::Text, Some(value), 0)?;
                    // Byref slots have no enclosing object. IL2CPP's barrier
                    // marks the destination page from the slot address.
                    self.guest.set_reference(m, 0, to, ptr)?;
                }
                After::StoreEngine { from, to } => {
                    let value = clr(vm.read_byref(&from))?;
                    let ptr = if value.is_null() {
                        0
                    } else {
                        self.engine_value_to_guest(m, vm, &value)?
                    };
                    self.guest.set_reference(m, 0, to, ptr)?;
                }
                After::References { array, before, to } => {
                    self.publish_engine_elements(m, vm, to, &array, &before)?;
                }
                After::List(layout, list, elem) => layout.publish(self, m, vm, list, &elem)?,
                After::Elements { array, ty, to, byte_len } => {
                    let (_, bytes) = clr(vm.native_array_image(&array, &ty))?;
                    if bytes.len() != byte_len {
                        return Err(Stop::Error("guest array storage changed during call".into()));
                    }
                    if byte_len != 0 {
                        m.write(to, &bytes)?;
                    }
                }
                After::AdoptEngine { object, guest } => {
                    let id = self.engine_id(vm, &object)?;
                    if id != 0 {
                        let handle = self.link_object(m, guest, id, false)?;
                        let previous = self.wrappers.borrow_mut().insert(id, handle);
                        if let Some(old) = previous { self.unlink_object(m, old)?; }
                    }
                }
                After::AdoptNativePtr {
                    object,
                    guest,
                    ptr_field,
                    guest_offset,
                } => {
                    let ptr = match clr(vm.get_field(clr(object.as_object())?, &ptr_field))? {
                        Value::NativeInt(p) => p as u64,
                        other => integer_bits(&other)?,
                    };
                    if ptr != 0 {
                        m.w64(guest + guest_offset, ptr)?;
                        let class = self.guest.class_of(m, guest)?;
                        let handle = self.guest.retain(m, guest)?;
                        self.native_wrappers.borrow_mut().insert((class, ptr), handle);
                    }
                }
            }
        }
        Ok(())
    }

    fn result(
        &self,
        m: &mut Machine,
        vm: &mut Runtime,
        shape: &Shape,
        value: Option<Value>,
        sret: u64,
    ) -> Res<u64> {
        let Some(value) = value else {
            return Ok(if shape.uses_sret() { sret } else { 0 });
        };
        Ok(match shape {
            Shape::Void => 0,
            Shape::Integer(size, signed) => integer_result(&value, *size, *signed)?,
            Shape::F32 => {
                m.return_float(u64::from(f32_bits(&value)?));
                0
            }
            Shape::F64 => {
                m.return_float(f64_bits(&value)?);
                0
            }
            Shape::Pointer => match value {
                Value::NativeInt(p) => p as u64,
                Value::Null => 0,
                other => integer_bits(&other)?,
            },
            _ if value.is_null() => 0,
            Shape::DynamicArray => {
                let ty = clr(vm.runtime_type(&value))?;
                let element = vm.array_element_type(&ty)
                    .ok_or_else(|| Stop::Error("engine call returned a non-array".into()))?;
                let kind = self.array_shape(vm, element)?;
                return self.result(m, vm, &kind, Some(value), sret);
            }
            Shape::ManagedReference => self.clr_object_to_guest(m, vm, &value)?,
            Shape::Text => {
                let units = clr(vm.string_value(&value))?;
                text::new(m, &units)?
            }
            Shape::SystemType => {
                let Some(ty) = clr(vm.type_of_object(&value))? else {
                    return Ok(0);
                };
                let class = self.class_for(m, vm, &ty)?;
                self.guest.type_object(m, class)?
            }
            Shape::Plain(ty, size) => {
                let mut bytes = clr(vm.native_value_image(ty, &value))?;
                if matches!(size, 1 | 2 | 4 | 8) {
                    bytes.resize(8, 0);
                    u64::from_le_bytes(bytes.try_into().unwrap_or_default())
                } else {
                    // Windows x64 ABI: copy aggregate into caller's hidden buffer
                    // and return that buffer pointer in RAX.
                    m.write(sret, &bytes)?;
                    sret
                }
            }
            Shape::PlainRef(..)
            | Shape::ManagedSpanRef(..)
            | Shape::BlittableArrayRef(..)
            | Shape::BlittableListRef(..)
            | Shape::ScalarRef(..)
            | Shape::F32Ref
            | Shape::F64Ref
            | Shape::PointerRef
            | Shape::RecordRef(_)
            | Shape::TrailRef(..)
            | Shape::RecordOut(_)
            | Shape::OwnerRef(..)
            | Shape::InputList
            | Shape::OutputList
            | Shape::TextOut
            | Shape::EngineRef(..) => {
                return Err(Stop::Error("engine call returns a reference".into()));
            }
            Shape::RecordArray(layout) => layout.publish(self, m, vm, &value)?,
            Shape::ClassRecord(layout, array) => layout.publish(self, m, vm, &value, *array)?,
            Shape::PlainArray(ty, size) | Shape::RectArray(ty, size, _) => {
                let class = self.class_for(m, vm, ty)?;
                let (array, values) = if let Shape::RectArray(_, _, rank) = shape {
                    let (dims, values) = clr(vm.array_dims(&value))?;
                    if dims.len() != *rank {
                        return Err(Stop::Error("wrong engine output array rank".into()));
                    }
                    (self.guest.new_rect_array(m, class, &dims)?, values)
                } else {
                    let values = clr(vm.array_values(&value))?;
                    (self.guest.new_array(m, class, values.len() as u64)?, values)
                };
                let (data, length, stride) = self.guest.array(m, array)?;
                if length != values.len() as u64 || stride != *size as u64 {
                    return Err(Stop::Error("incompatible guest output array layout".into()));
                }
                for (i, value) in values.iter().enumerate() {
                    let bytes = clr(vm.native_value_image(ty, value))?;
                    m.write(data + (i * size) as u64, &bytes)?;
                }
                array
            }
            Shape::StringArray => {
                let values = clr(vm.array_values(&value))?;
                let Some(class) = self.guest.class(m, "System", "String")? else {
                    return Err(Stop::Error("guest has no System.String".into()));
                };
                let array = self.guest.new_array(m, class, values.len() as u64)?;
                let held = self.guest.retain(m, array)?;
                let elem = vm.builtin("System.String");
                let written = self.write_array_elements(m, vm, array, &elem, &values, 0);
                self.guest.release(m, held)?;
                written?;
                array
            }
            Shape::Engine(_) => self.engine_value_to_guest(m, vm, &value)?,
            Shape::EngineArray(elem_ty) => {
                let values = clr(vm.array_values(&value))?;
                // FindObjectsOfType(Type) is declared Object[] but its native
                // result must pass an isinst T[] even when the array is empty.
                let actual = match clr(vm.heap.get(clr(value.as_object())?))? {
                    ObjectData::Array { element_type, .. } => element_type.clone(),
                    _ => return Err(Stop::Error("expected engine array".into())),
                };
                if actual != *elem_ty && !clr(vm.type_assignable(&actual, elem_ty))? {
                    return Err(Stop::Error("incompatible engine array element type".into()));
                }
                let class = self.class_for(m, vm, &actual)?;
                let array = self.guest.new_array(m, class, values.len() as u64)?;
                let held = self.guest.retain(m, array)?;
                let (data, _, stride) = self.guest.array(m, array)?;
                for (i, item) in values.iter().enumerate() {
                    if !item.is_null() {
                        let ptr = self.engine_value_to_guest(m, vm, item)?;
                        self.guest
                            .set_reference(m, array, data + stride * i as u64, ptr)?;
                    }
                }
                self.guest.release(m, held)?;
                array
            }
            Shape::NativePtr {
                ty,
                ptr_field,
                guest_offset,
            } => self.native_ptr_value_to_guest(m, vm, &value, ty, ptr_field, *guest_offset)?,
        })
    }

    fn class_for(&self, m: &mut Machine, vm: &Runtime, ty: &TypeHandle) -> Res<u64> {
        match self.metadata.class_for_type(vm, &self.guest, m, ty)? {
            Some(class) => Ok(class),
            None => Err(Stop::Error(format!(
                "the player stripped {}",
                vm.type_name(ty).unwrap_or_default()
            ))),
        }
    }
}

#[test]
fn signatures_are_read_from_the_image() {
    let found = calls(
        b"\0UnityEngine.Time::get_time()\0junk\0UnityEngine.A/B::Set(System.Int32,X<Y,Z>&)\0UnityEngine.Text\0",
    );
    assert_eq!(found.len(), 2);
    let nested = found.iter().find(|c| c.owner == "UnityEngine.A/B").unwrap();
    assert_eq!(
        (nested.name.as_str(), nested.parameters.as_slice()),
        (
            "Set",
            &["System.Int32".to_owned(), "X<Y,Z>&".to_owned()][..]
        )
    );
    assert!(
        found
            .iter()
            .any(|c| c.name == "get_time" && c.parameters.is_empty())
    );
}

#[test]
#[ignore = "requires a Win64 IL2CPP player with Shader.FindTextureStackImpl"]
fn original_guest_texture_stack_out_string() -> Res<()> {
    use crate::native::bind::material::{CLASS_SHADER, new_asset};
    let (mut vm, bridge, coverage) = crate::player_il2cpp::installed::boot()?;
    let signature = "UnityEngine.Shader::FindTextureStackImpl(UnityEngine.Shader,System.Int32,System.String&,System.Int32&)";
    assert!(!coverage.unconverted.iter().any(|s| s == signature));
    let handlers = bridge.handlers.borrow();
    let call = handlers.get(signature).expect("guest shader stack binding");
    let ty = find(&vm, "UnityEngine.Shader").unwrap();
    let shader = clr(vm.new_object(&ty))?;
    let _root = clr(vm.root(shader))?;
    clr(new_asset(&bridge.engine, &mut vm, shader, CLASS_SHADER, "Stack probe",
        crate::shader::texture_stacks::stack_fields()))?;
    let (raw, slot) = {
        let mut m = bridge.machine.borrow_mut();
        let raw = bridge.engine_value_to_guest(&mut m, &mut vm, &Value::Object(shader))?;
        (raw, m.alloc(24)?)
    };
    for (index, expected, name, layer) in [(4, 1, "海", 3), (2, 0, "", 0), (7, 1, "Gloss", 1)] {
        {
            let mut m = bridge.machine.borrow_mut();
            m.w64(slot, u64::MAX)?;
            m.w64(slot + 8, u64::MAX)?;
            m.w64(slot + 16, 0x12345678)?;
            for (reg, value) in [(10, raw), (2, index), (8, slot), (9, slot + 8)] {
                m.set(reg, value);
            }
        }
        let result = {
            let _parked = bridge.runtime_slot.park(&mut vm).unwrap();
            bridge.dispatch_bound_call(signature, &call.shapes, &call.result, &call.handler)?
        };
        assert!(matches!(result, Out::Ret(v) if v == expected));
        let mut m = bridge.machine.borrow_mut();
        let text = m.r64(slot)?;
        assert_ne!(text, 0);
        assert_eq!(bridge.guest.string(&mut m, text)?, name);
        assert_eq!(m.r64(slot + 8)?, 0xffffffff00000000 | layer);
        assert_eq!(m.r64(slot + 16)?, 0x12345678);
    }
    bridge.machine.borrow_mut().dealloc(slot);
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "requires installed Unity Windows IL2CPP 2021.3.33"]
fn original_guest_intermediate_renderer() -> Res<()> {
    use crate::native::bind::{material::new_asset, uir::intermediate};
    let (mut vm, bridge, coverage) = crate::player_il2cpp::installed::boot()?;
    let sig = "UnityEngine.UIElements.UIR.Utility::RegisterIntermediateRenderer_Injected(UnityEngine.Camera,UnityEngine.Material,UnityEngine.Matrix4x4&,UnityEngine.Bounds&,System.Int32,System.Int32,System.Boolean,System.Int32,System.UInt64,System.Int32,System.IntPtr,System.Int32)";
    assert!(
        !coverage
            .unbound
            .iter()
            .chain(&coverage.unconverted)
            .any(|s| s == sig)
    );
    let handlers = bridge.handlers.borrow();
    let call = handlers.get(sig).expect("guest UIR handler");
    let ty = find(&vm, "UnityEngine.Camera").unwrap();
    let camera = clr(vm.new_object(&ty))?;
    let _root = clr(vm.root(camera))?;
    let id = clr(new_asset(
        &bridge.engine,
        &mut vm,
        camera,
        20,
        "UIR camera",
        Default::default(),
    ))?;
    let _guard = ActiveGuard::enter(&bridge);
    let (sp, block) = {
        let mut m = bridge.machine.borrow_mut();
        let raw = bridge.engine_value_to_guest(&mut m, &mut vm, &Value::Object(camera))?;
        let block = m.alloc(256)?;
        m.write(block, &[0; 256])?;
        let sp = m.reg(4);
        for (reg, value) in [
            (4, block),
            (10, raw),
            (2, 0),
            (8, block + 112),
            (9, block + 176),
        ] {
            m.set(reg, value);
        }
        for (index, n) in [3, 0, 0, 42, 0x1_0000_0001u64, 7, block + 208, 8]
            .into_iter()
            .enumerate()
        {
            m.w64(block + 40 + index as u64 * 8, n)?;
        }
        for i in 0..4 {
            m.w32(block + 112 + i * 20, 1f32.to_bits())?;
        }
        m.w32(block + 112 + 14 * 4, 4f32.to_bits())?;
        m.w32(block + 176 + 12, 5f32.to_bits())?;
        m.w64(block + 208, 0x1020304050607080)?;
        (sp, block)
    };
    clr(intermediate::test_collect(&bridge.engine, id, true))?;
    {
        let _parked = bridge.runtime_slot.park(&mut vm).unwrap();
        bridge.dispatch_bound_call(sig, &call.shapes, &call.result, &call.handler)?;
    }
    {
        let mut m = bridge.machine.borrow_mut();
        m.set(4, sp);
        m.write(block, &[0; 256])?;
        m.dealloc(block);
    }
    clr(intermediate::test_collect(&bridge.engine, id, false))?;
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "requires Windows x64 IL2CPP 2021.3.33f1 player"]
fn original_guest_imgui_window_references() -> Res<()> {
    let (mut vm, bridge, _) = crate::player_il2cpp::installed::boot()?;
    let sig = "UnityEngine.GUI::Internal_DoWindow_Injected(System.Int32,System.Int32,UnityEngine.Rect&,UnityEngine.GUI/WindowFunction,UnityEngine.GUIContent,UnityEngine.GUIStyle,System.Object,System.Boolean,UnityEngine.Rect&)";
    let handlers = bridge.handlers.borrow();
    let call = handlers.get(sig).expect("GUI.Window handler");
    assert!(matches!(call.shapes[3], Shape::ManagedReference));
    assert!(matches!(call.shapes[6], Shape::ManagedReference));
    let gui = find(&vm, "UnityEngine.GUI").unwrap();
    let callback = clr(vm.find_method(gui.assembly, "UnityEngine.GUI", "CallWindowDelegate", 8))?;
    let ty = find(&vm, "UnityEngine.GUI/WindowFunction").unwrap();
    let mut m = bridge.machine.borrow_mut();
    let class = bridge.class_for(&mut m, &mut vm, &ty)?;
    let raw = bridge.guest.new_object(&mut m, class)?;
    let delegate = bridge.managed_reference(&mut m, &mut vm, raw)?;
    let _root = clr(vm.root(clr(delegate.as_object())?))?;
    assert_eq!(clr(vm.runtime_type(&delegate))?, ty);
    assert_eq!(bridge.clr_object_to_guest(&mut m, &mut vm, &delegate)?, raw);
    assert!(bridge.managed_reference(&mut m, &mut vm, 0)?.is_null());
    let def = clr(clr(vm.assembly(callback.assembly))?.method(callback.token))?;
    assert_eq!(def.signature.params.len(), 8);
    Ok(())
}
