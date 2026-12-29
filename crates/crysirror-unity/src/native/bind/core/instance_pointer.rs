// SPDX-License-Identifier: MPL-2.0
//! The marshalled-object slow path. Linux 6000.7.0f1 UnityPlayer.so
//! 02d42360 clears the flag, looks up the complete id, checks the native
//! class range and sets the flag only for a successful script-object lookup.
//! A published instance id can designate a different live generation after
//! a resource reload. Return the native receiver used by m_CachedPtr, not
//! a rooted GC handle (which is for object return marshalling).
use super::*;
use crate::native::{
    bind::{entity_ids, matches_static_icall, props::mono6},
    math::{deref, put},
};
use crysirror_dotnet::clr::{metadata::TypeSig, runtime::MethodKey};

const OWNER: &str = "UnityEngine.Object";
const GET: &str = "GetPtrFromInstanceID";
const INJECTED: &str = "GetPtrFromInstanceID_Injected";

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Some((module, asm)) = vm.assemblies().find(|(_, a)| {
        a.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, a.module_version_id)
    }) else {
        return;
    };
    let Ok(owner) = vm.find_type(module, OWNER) else {
        return;
    };
    let id_ty = vm.find_type(module, "UnityEngine.EntityId").ok();
    let call = [GET, INJECTED].into_iter().find(|&name| {
        let Ok(m) = vm
            .find_method(module, OWNER, name, 3)
            .and_then(|h| asm.method(h.token))
        else {
            return false;
        };
        let [_, TypeSig::Class(t), _] = m.signature.params.as_slice() else {
            return false;
        };
        if m.owner != owner.token || !asm.type_name(*t).is_ok_and(|n| n == "System.Type") {
            return false;
        }
        let id = if name == INJECTED {
            let Some(t) = &id_ty else { return false };
            TypeSig::ByRef(Box::new(TypeSig::ValueType(t.token)))
        } else {
            TypeSig::I4
        };
        matches_static_icall(
            m,
            &[
                id,
                TypeSig::Class(*t),
                TypeSig::ByRef(Box::new(TypeSig::Bool)),
            ],
            &TypeSig::I,
        )
    });
    let Some(name) = call else { return };
    let id_type = if name == INJECTED {
        "UnityEngine.EntityId&"
    } else {
        "System.Int32"
    };
    let engine = e.clone();
    vm.bind(
        MethodKey::new(
            OWNER,
            name,
            &[id_type, "System.Type", "System.Boolean&"],
            true,
        ),
        move |vm, args| {
            let key = deref(vm, &args[0])?;
            put(vm, &args[2], Value::I32(0))?;
            // The adapter writes a zero high word. Never alias a stale 64-bit
            // EntityId with a currently live low word.
            let instance = if let Value::Struct(s) = &key {
                let data = vm.native_value_image(&s.ty, &key)?;
                if data.len() == 8 && data[4..] != [0; 4] {
                    return Ok(Some(Value::NativeInt(0)));
                }
                i32::from_le_bytes(
                    data.get(..4)
                        .and_then(|b| b.try_into().ok())
                        .ok_or_else(|| host("invalid entity id"))?,
                )
            } else {
                entity_ids::decode(vm, &key)?
            };
            let Some(id) = engine.world()?.generation_from_instance_id(instance) else {
                return Ok(Some(Value::NativeInt(0)));
            };
            let expected = type_arg(vm, &args[1])?;
            let (ty, script) = {
                let world = engine.world()?;
                let o = world.obj(id)?;
                (o.ty.clone(), o.class == world::CLASS_MONO_BEHAVIOUR)
            };
            if !vm.type_assignable(&expected, &owner)? || !vm.type_assignable(&ty, &expected)? {
                return Ok(Some(Value::NativeInt(0)));
            }
            put(vm, &args[2], Value::I32(i32::from(script)))?;
            Ok(Some(Value::NativeInt(id as isize)))
        },
    );
}

#[test]
#[ignore = "requires original Linux Mono 2023.1, 2023.2 or 6000.x CoreModule"]
fn original_instance_pointer_and_script_flag() -> anyhow::Result<()> {
    use crate::native::{assets::Source, bind, session};
    use crysirror_dotnet::clr::value::ManagedByRef;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for file in [
        "mscorlib.dll",
        "netstandard.dll",
        "UnityEngine.ScriptingModule.dll",
        "UnityEngine.ManagedKernelModule.dll",
    ] {
        let path = dir.join(file);
        if path.is_file() {
            vm.load_assembly(&std::fs::read(path)?)?;
        }
    }
    let asm = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version, [64, 64], Some(24));
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Object", "Object.unity", 0);
    e.world()?.active_scene = scene;
    let method = vm.find_method(asm, OWNER, GET, 3)?;
    let first = vm.assembly(asm)?.method(method.token)?.signature.params[0].clone();
    let go = create_game_object(&e, &mut vm, None, "Actor", false)?;
    let tr = e.world()?.transform_of(go)?;
    let mono = vm.find_type(asm, "UnityEngine.MonoBehaviour")?;
    let script = add_component(&e, &mut vm, go, &mono)?;
    let probe = |vm: &mut Runtime,
                 instance: i32,
                 name: &str,
                 pointer: i32,
                 script: bool,
                 stale: bool|
     -> anyhow::Result<()> {
        let requested = vm.find_type(asm, name)?;
        let ty = Value::Object(vm.type_object(&requested)?);
        let bool_type = vm.builtin("System.Boolean");
        let flag = vm.new_array(bool_type, vec![Value::I32(i32::from(!script))])?;
        let _root = vm.root(flag)?;
        let out = Value::ByRef(ManagedByRef::ArrayElement {
            array: flag,
            index: 0,
        });
        let mut value = entity_ids::typed(vm, asm, &first, Value::I32(instance))?;
        if stale {
            let Value::Struct(ref s) = value else {
                unreachable!()
            };
            let mut bytes = vm.native_value_image(&s.ty, &value)?;
            bytes[7] = 1;
            value = vm.native_value_from_image(&s.ty, &bytes)?;
        }
        let ptr = vm.invoke(method.clone(), &[value, ty, out])?;
        assert_eq!(
            ptr,
            Some(Value::NativeInt(pointer as isize)),
            "{name} {instance}"
        );
        assert_eq!(
            vm.array_values(&Value::Object(flag))?,
            vec![Value::I32(i32::from(script))]
        );
        Ok(())
    };
    probe(&mut vm, go, OWNER, go, false, false)?;
    probe(&mut vm, tr, "UnityEngine.Component", tr, false, false)?;
    probe(&mut vm, tr, "UnityEngine.Camera", 0, false, false)?;
    probe(
        &mut vm,
        script,
        "UnityEngine.Behaviour",
        script,
        true,
        false,
    )?;
    probe(&mut vm, script, "UnityEngine.GameObject", 0, false, false)?;
    probe(&mut vm, 0, OWNER, 0, false, false)?;
    if let TypeSig::ValueType(_) = first {
        let ty = vm.find_type(asm, "UnityEngine.EntityId")?;
        if vm.unmanaged_size(&ty)? == Some(8) {
            probe(&mut vm, go, OWNER, 0, false, true)?;
        }
    }
    lifecycle::destroy_now(&e, &mut vm, go)?;
    probe(&mut vm, script, OWNER, 0, false, false)?;
    probe(&mut vm, go, OWNER, 0, false, false)?;
    let replacement = create_game_object(&e, &mut vm, None, "Reload", false)?;
    let source = Source {
        file: 7,
        path_id: 99,
    };
    e.world()?.retain_resource_instance_id(source, go);
    e.world()?.publish_resource_instance_id(source, replacement);
    probe(&mut vm, go, OWNER, replacement, false, false)?;
    probe(&mut vm, replacement, OWNER, 0, false, false)?;
    Ok(())
}
