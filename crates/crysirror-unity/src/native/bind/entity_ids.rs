// SPDX-License-Identifier: MPL-2.0
//! Object and scene ids changed from `int` to `EntityId` structs during
//! Unity 6: 6000.2–6000.4 wrap an Int32, 6000.5 and later an UInt64 whose
//! low half is the former id. `InstanceID` and `SceneHandle` wrap the same
//! value. Shared handlers keep taking and returning the Int32; generated
//! methods declaring one of these structs convert at the binding.
use super::{Engine, R, Runtime, Shared, Value, on};
use crate::native::{host, math::{boolean, deref}};
use crysirror_dotnet::clr::{TypeHandle, metadata::TypeSig, runtime::MethodKey, value::StructValue};

const ENTITY: &str = "UnityEngine.EntityId";
const STORE: &str = "UnityEngine.EntityIdStore";

pub(super) fn is_id_type(name: &str) -> bool {
    matches!(name, ENTITY | "UnityEngine.InstanceID" | "UnityEngine.SceneManagement.SceneHandle")
}

/// The former Int32 id held by an id struct or a plain integer.
pub(super) fn decode(vm: &mut Runtime, v: &Value) -> R<i32> {
    match deref(vm, v)? {
        Value::Struct(s) => {
            let ty = s.ty.clone();
            let image = vm.native_value_image(&ty, &Value::Struct(s))?;
            let low = image.get(..4).and_then(|b| b.try_into().ok()).ok_or_else(|| host("Unity entity id layout"))?;
            Ok(i32::from_le_bytes(low))
        }
        v => v.as_i32(),
    }
}

pub(super) fn encode(vm: &mut Runtime, ty: &TypeHandle, id: i32) -> R<Value> {
    let size = vm.unmanaged_size(ty)?.filter(|n| matches!(n, 4 | 8)).ok_or_else(|| host("Unity entity id layout"))?;
    let mut image = vec![0; size];
    image[..4].copy_from_slice(&id.to_le_bytes());
    vm.native_value_from_image(ty, &image)
}

/// `value` as the declared type of a field: an id becomes its id struct.
pub(crate) fn typed(vm: &mut Runtime, assembly: usize, sig: &TypeSig, value: Value) -> R<Value> {
    if let (TypeSig::ValueType(_), Value::I32(id)) = (sig, &value) {
        let ty = vm.signature_type(assembly, sig, &[], &[])?;
        if is_id_type(&vm.type_name(&ty)?) {
            return encode(vm, &ty, *id);
        }
    }
    Ok(value)
}

/// Turn plain ids a host filled in into the id structs of this release.
pub(super) fn fit(vm: &mut Runtime, s: &mut StructValue) -> R<()> {
    let plain: Vec<_> = s.fields.iter().filter(|(_, v)| matches!(v, Value::I32(_))).map(|(f, v)| (f.clone(), v.clone())).collect();
    for (f, v) in plain {
        let sig = vm.assembly(f.assembly)?.field(f.token)?.ty.clone();
        if matches!(sig, TypeSig::ValueType(_)) {
            let v = typed(vm, f.assembly, &sig, v)?;
            s.fields.insert(f, v);
        }
    }
    Ok(())
}

/// The id in the first of `names` which the record declares.
pub(super) fn field(vm: &mut Runtime, record: &Value, names: &[&str]) -> R<i32> {
    let mut last = Err(host("no id field name"));
    for name in names {
        last = super::physics::member(vm, record, name);
        if let Ok(v) = &last {
            return decode(vm, v);
        }
    }
    last.map(|_| 0)
}

/// Bytes of one id in native arrays of this release.
pub(super) fn stride(e: &Engine, vm: &mut Runtime) -> R<usize> {
    match e.managed_type_if_loaded(vm, ENTITY)? {
        Some(ty) => vm.unmanaged_size(&ty)?.ok_or_else(|| host("Unity entity id layout")),
        None => Ok(4),
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Ok(Some(entity)) = e.managed_type_if_loaded(vm, ENTITY) else { return };
    // The original bodies read the id behind the native object pointer.
    let ty = entity.clone();
    let engine = std::sync::Arc::downgrade(e);
    vm.bind(MethodKey::new("UnityEngine.Object", "GetEntityId", &[], false), move |vm, a| {
        let id = match engine.upgrade() {
            Some(e) => {
                let world = e.world()?;
                match world.try_id(&a[0]) {
                    Some(id) => world.instance_id(id)?,
                    None => 0,
                }
            }
            None => 0,
        };
        encode(vm, &ty, id).map(Some)
    });
    // Ids are allocated by the world; the managed store would otherwise walk
    // the player's slot table.
    let ty = entity.clone();
    let engine = std::sync::Arc::downgrade(e);
    vm.bind(MethodKey::new(STORE, "Exists", &[ENTITY], true), move |vm, a| {
        let id = decode(vm, &a[0])?;
        let Some(e) = engine.upgrade() else { return Ok(boolean(false)) };
        let exists = e.world()?.generation_from_instance_id(id).is_some();
        Ok(boolean(exists))
    });
    for name in ["AllocateEntityId", "AllocateNextLowestEntityId"] {
        let ty = ty.clone();
        let engine = std::sync::Arc::downgrade(e);
        vm.bind(MethodKey::new(ENTITY, name, &[], true), move |vm, _| {
            let e = engine.upgrade().ok_or_else(|| host("entity id store is gone"))?;
            let id = e.world()?.allocate_id(false);
            encode(vm, &ty, id).map(Some)
        });
    }
    on(vm, e, "UnityEngine.GameObject", &["IsDestroying"], 0, false, |e, _, a| {
        Ok(boolean(e.world()?.try_id(&a[0]).is_none()))
    });
    on(vm, e, "UnityEngine.GameObject", &["GetSceneInternal"], 1, true, |e, vm, a| {
        let id = a[0].as_i32()?;
        let handle = {
            let w = e.world()?;
            w.generation_from_instance_id(id).and_then(|id| w.owner(id).ok()).and_then(|go| w.go(go).ok().map(|g| g.scene)).unwrap_or(0)
        };
        let ty = e.managed_type(vm, "UnityEngine.SceneManagement.Scene")?;
        super::scenes::handle::scene_value(vm, ty, handle).map(Some)
    });
}
