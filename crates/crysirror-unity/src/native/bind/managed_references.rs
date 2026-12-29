// SPDX-License-Identifier: MPL-2.0
//! ManagedReferenceUtility. IDs are local to one serialization host. The
//! registry is weak: ObjectRef includes heap and generation, never a raw slot.
use super::mesh::ArrayCapsule;
use crate::native::{
    Engine, R, Shared, host,
    world::{Kind, World},
};
use crysirror_dotnet::clr::{ObjectRef, Runtime, Value, value::ObjectData};
const OWNER: &str = "UnityEngine.Serialization.ManagedReferenceUtility";
const SET: &str = "SetManagedReferenceIdForObjectInternal";
const ID: &str = "GetManagedReferenceIdForObjectInternal";
const GET: &str = "GetManagedReferenceInternal";
const IDS: &str = "GetManagedReferenceIdsForObjectInternal";

pub(crate) fn enabled(vm: &Runtime) -> bool {
    vm.has_named_binding(OWNER, SET, 3, true)
        || vm.has_named_binding(
            OWNER,
            "SetManagedReferenceIdForObjectInternal_Injected",
            3,
            true,
        )
}

fn host_id(w: &World, value: &Value) -> R<Option<i32>> {
    let id = match value {
        Value::NativeInt(n) => i32::try_from(*n)
            .ok()
            .filter(|id| w.objects.contains_key(id)),
        _ => w.try_id(value),
    };
    Ok(id.filter(|id| matches!(w.objects[id].kind, Kind::Script(_))))
}

// 2022.3.62f3 CanTransferTypeAsNestedObject (0xdf9c10, constraint 0)
// and 2023.2.22f1 (0xd59560). Managed wrappers reject UnityEngine.Object.
fn serializable(vm: &mut Runtime, object: ObjectRef) -> R<bool> {
    let ObjectData::Instance { ty, .. } = vm.heap.get(object)? else {
        return Ok(false);
    };
    if ty.is_builtin() || ty.token >> 24 != 2 {
        return Ok(false);
    }
    let assembly = vm.assembly(ty.assembly)?;
    let flags = assembly.type_def(ty.token)?.flags;
    Ok(!matches!(
        assembly.name.as_str(),
        "mscorlib" | "System.Private.CoreLib"
    ) && flags & 0x2000 != 0
        && flags & 0xa0 == 0)
}

fn set(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<bool> {
    let Some(id) = host_id(&*e.world()?, &a[0])? else {
        e.warn("The object does not support [SerializeReference]. Check that it derives from a supported type, for example MonoBehaviour or ScriptableObject.");
        return Ok(false);
    };
    if a[1].is_null() {
        return Ok(false);
    }
    let object = a[1].as_object()?;
    let rid = a[2].as_i64()?;
    if rid < 0 {
        e.warn("Negative managed reference IDs are reserved and cannot be set using SetManagedReferenceIdForObject.");
        return Ok(false);
    }
    if !serializable(vm, object)? {
        e.warn("The provided object cannot be assigned a managed reference ID because it cannot be serialized on a [SerializeReference] field.");
        return Ok(false);
    }
    let mut w = e.world()?;
    // Dead entries never
    // resolve, and a new object may immediately reuse a collected ID.
    let map = w.managed_references.entry(id).or_default();
    map.retain(|_, o| vm.heap.is_live(*o));
    // Original SetManagedReferenceIdForObject at 0xe4a9ce/0xdaa14e:
    // same pair is idempotent, changed IDs and occupied slots are refused.
    if let Some((&old, _)) = map.iter().find(|(_, o)| **o == object) {
        if old != rid {
            e.warn(format!("The provided object cannot be assigned managed reference ID {rid} because it is already assigned ID {old}."));
        }
        return Ok(old == rid);
    }
    if map.contains_key(&rid) {
        e.warn(format!(
            "SerializeReference error - RefId {rid} is already assigned to a different object"
        ));
        return Ok(false);
    }
    if map.len() >= crate::MAX_OBJECTS {
        return Err(host("Unity managed reference table limit"));
    }
    map.insert(rid, object);
    Ok(true)
}
fn query(
    e: &Engine,
    vm: &mut Runtime,
    name: &str,
    a: &[Value],
    capsule: Option<&ArrayCapsule>,
) -> R<Option<Value>> {
    if name == SET {
        return Ok(Some(Value::I32(i32::from(set(e, vm, a)?))));
    }
    // Null (-2) differs from an object absent from this host (-1).
    if name == ID && a[1].is_null() {
        return Ok(Some(Value::I64(-2)));
    }
    let w = e.world()?;
    let map = host_id(&w, &a[0])?.and_then(|id| w.managed_references.get(&id));
    if name == ID {
        let obj = a[1].as_object()?;
        let id = map
            .and_then(|m| m.iter().find(|(_, o)| **o == obj))
            .map_or(-1, |(&id, _)| id);
        return Ok(Some(Value::I64(id)));
    }
    if name == GET {
        let id = a[1].as_i64()?;
        let object = map
            .and_then(|m| m.get(&id))
            .copied()
            .filter(|o| vm.heap.is_live(*o));
        return Ok(Some(object.map_or(Value::Null, Value::Object)));
    }
    let ids: Vec<_> = map
        .into_iter()
        .flatten()
        .filter_map(|(&id, &obj)| vm.heap.is_live(obj).then_some(id))
        .collect();
    drop(w);
    if a.len() == 2 {
        let words = ids
            .into_iter()
            .flat_map(|id| [id as i32, (id >> 32) as i32])
            .collect::<Vec<_>>();
        capsule
            .ok_or_else(|| host("Missing managed reference array marshaller"))?
            .write_words(vm, &a[1], 2, &words)?;
        return Ok(None);
    }
    let long = vm.builtin("System.Int64");
    Ok(Some(Value::Object(vm.new_array(
        long,
        ids.into_iter().map(Value::I64).collect(),
    )?)))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, arrays: Option<&ArrayCapsule>) {
    let direct = e.unity_version == "2022.3.62f3" && super::diagnostic_switch::profile(vm, e);
    let injected = vm.assemblies().any(|(_, a)| {
        a.name == "UnityEngine.CoreModule"
            && super::props::mono6::verified_linux_core(e, a.module_version_id)
    });
    if !direct && !injected {
        return;
    }
    let wrapped = injected && e.unity_version != "2023.1.22f1";
    for (op, n) in [
        (SET, 3),
        (ID, 2),
        (GET, 2),
        (IDS, if wrapped { 2 } else { 1 }),
    ] {
        if op == IDS && wrapped && arrays.is_none() {
            continue;
        }
        let name = if injected {
            format!("{op}_Injected")
        } else {
            op.to_owned()
        };
        let capsule = arrays.cloned();
        // These handlers accept the actual wire ABI. Preserve the managed
        // Marshal(UnityEngine.Object) and array ownership wrappers in IL.
        super::register(
            vm,
            e,
            OWNER,
            &name,
            n,
            true,
            std::sync::Arc::new(move |e, vm, a| query(e, vm, op, a, capsule.as_ref())),
        );
    }
}

#[test]
#[ignore = "UNITY_FRAMEWORK_VERSION and UNITY_FRAMEWORK_DIR select original player"]
fn original_managed_reference_registry() -> anyhow::Result<()> {
    use crate::{
        managed::{Fields, Value as Field},
        native::{serial, session, world},
    };
    use std::{env, fs, path::PathBuf};
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let script = dir.join("UnityEngine.ScriptingModule.dll");
    if script.is_file() {
        vm.load_assembly(&fs::read(script)?)?;
    }
    if let Some(path) = env::var_os("UNITY_SUPPORT_DIR") {
        let s = PathBuf::from(path).join("Unity.Scripting.dll");
        if s.is_file() {
            vm.load_assembly(&fs::read(s)?)?;
        }
    }
    let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
    super::install(&mut vm, &e);
    let host_ty = vm.find_type(asm, "UnityEngine.ScriptableObject")?;
    let make_host = |vm: &mut Runtime| -> R<Value> {
        let object = vm.new_object(&host_ty)?;
        let mut w = e.world()?;
        let id = w.allocate_id(false);
        w.insert(
            vm,
            id,
            object,
            world::CLASS_MONO_BEHAVIOUR,
            host_ty.clone(),
            "host".into(),
            Kind::Script(world::Script::default()),
        )?;
        Ok(Value::Object(object))
    };
    let h = make_host(&mut vm)?;
    let h2 = make_host(&mut vm)?;
    let call = |vm: &mut Runtime, name: &str, args: &[Value]| -> R<Value> {
        let m = vm.find_method(asm, OWNER, name, args.len())?;
        vm.invoke(m, args)?.ok_or_else(|| host(name))
    };
    let set = |vm: &mut Runtime, h: &Value, o: &Value, id: i64| {
        call(
            vm,
            "SetManagedReferenceIdForObject",
            &[h.clone(), o.clone(), Value::I64(id)],
        )
    };
    let get = |vm: &mut Runtime, h: &Value, id: i64| {
        call(vm, "GetManagedReference", &[h.clone(), Value::I64(id)])
    };
    let id = |vm: &mut Runtime, h: &Value, o: &Value| {
        call(
            vm,
            "GetManagedReferenceIdForObject",
            &[h.clone(), o.clone()],
        )
    };
    let ids = |vm: &mut Runtime, h: &Value| -> R<Vec<Value>> {
        let a = call(vm, "GetManagedReferenceIds", std::slice::from_ref(h))?;
        vm.array_values(&a)
    };
    const CLASS: &str = "UnityEngine.Events.ArgumentCache";
    let ty = vm.find_type(asm, CLASS)?;
    let x = vm.new_object(&ty)?;
    let y = vm.new_object(&ty)?;
    let _roots = (vm.root(x)?, vm.root(y)?);
    let (x, y) = (Value::Object(x), Value::Object(y));
    assert_eq!(id(&mut vm, &h, &Value::Null)?, Value::I64(-2));
    assert_eq!(id(&mut vm, &h, &x)?, Value::I64(-1));
    assert_eq!(get(&mut vm, &h, 42)?, Value::Null);
    assert!(ids(&mut vm, &h)?.is_empty());
    let big = 0x2_abcdef12;
    let yes = Value::I32(1);
    let no = Value::I32(0);
    assert_eq!(set(&mut vm, &h, &x, -1)?, no);
    assert_eq!(set(&mut vm, &h, &x, big)?, yes);
    assert_eq!(set(&mut vm, &h, &x, big)?, yes);
    assert_eq!(set(&mut vm, &h, &x, 4)?, no);
    assert_eq!(set(&mut vm, &h, &y, big)?, no);
    assert_eq!(set(&mut vm, &h, &y, 0)?, yes);
    assert_eq!(get(&mut vm, &h, big)?, x);
    assert_eq!(id(&mut vm, &h, &x)?, Value::I64(big));
    assert_eq!(ids(&mut vm, &h)?, [Value::I64(0), Value::I64(big)]);
    assert_eq!(id(&mut vm, &h2, &x)?, Value::I64(-1));
    assert_eq!(set(&mut vm, &h2, &x, 3)?, yes);
    let entry = Field::Struct(Fields(vec![
        ("rid".into(), Field::Int(72)),
        ("class".into(), Field::String(CLASS.into())),
        (
            "assembly".into(),
            Field::String("UnityEngine.CoreModule".into()),
        ),
        (
            "data".into(),
            Field::Struct(Fields(vec![("m_IntArgument".into(), Field::Int(91))])),
        ),
    ]));
    let data = Fields(vec![(
        "references".into(),
        Field::Struct(Fields(vec![("RefIds".into(), Field::Array(vec![entry]))])),
    )]);
    serial::restore(
        &e,
        &mut vm,
        h2.as_object()?,
        &host_ty,
        &data,
        serial::Context::Instances,
        0,
    )?;
    assert_eq!(ids(&mut vm, &h2)?, [Value::I64(72)]);
    let loaded = get(&mut vm, &h2, 72)?;
    assert_eq!(
        vm.get_field(loaded.as_object()?, "m_IntArgument")?,
        Value::I32(91)
    );
    assert_eq!(id(&mut vm, &h2, &loaded)?, Value::I64(72));
    assert_eq!(get(&mut vm, &h, big)?, x);
    let invalid = Value::Object(vm.string("corlib")?);
    assert_eq!(set(&mut vm, &h, &invalid, 7)?, no);
    let temporary = vm.new_object(&ty)?;
    assert_eq!(set(&mut vm, &h, &Value::Object(temporary), 7)?, yes);
    assert_eq!(get(&mut vm, &h, 7)?, Value::Object(temporary));
    vm.collect_garbage()?;
    assert!(!vm.heap.is_live(temporary));
    assert_eq!(get(&mut vm, &h, 7)?, Value::Null);
    assert_eq!(ids(&mut vm, &h)?, [Value::I64(0), Value::I64(big)]);
    let replacement = Value::Object(vm.new_object(&ty)?);
    assert_eq!(set(&mut vm, &h, &replacement, 7)?, yes);
    assert_eq!(get(&mut vm, &h, 7)?, replacement);
    let owner = e.world()?.id(&h2)?;
    e.world()?.forget(&mut vm, owner)?;
    assert!(!e.world()?.managed_references.contains_key(&owner));
    Ok(())
}
