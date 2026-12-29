// SPDX-License-Identifier: MPL-2.0
//! Sprite's ordered ScriptableObject references. Keep the serialized PPtrs
//! so cloning or editing another sprite never changes the original asset.
use super::{Engine, R, Runtime, Shared, Value, boolean, host, props};
use crate::{PPtr, managed::Value as Field};
use crysirror_dotnet::clr::{metadata::TypeSig, runtime::MethodKey, value::ObjectData};
use props::mono6;

const OWNER: &str = "UnityEngine.Sprite";
const OBJECT: &str = "UnityEngine.ScriptableObject";
const FIELD: &str = "m_ScriptableObjects";

fn pointers(e: &Engine, id: i32) -> R<(Vec<Field>, Option<usize>)> {
    props::with_fields(e, id, |f, file| {
        (f.array(FIELD).unwrap_or_default().to_vec(), file)
    })
}

fn resolve(e: &Engine, vm: &mut Runtime, file: Option<usize>, field: &Field) -> R<Value> {
    let Field::PPtr(p) = field else {
        return Err(host("invalid Sprite ScriptableObject reference"));
    };
    props::resolve_pointer(e, vm, file, Some(*p))
}

fn edit(e: &Engine, vm: &mut Runtime, id: i32, at: Option<usize>, object: Option<i32>) -> R<bool> {
    let (mut refs, file) = pointers(e, id)?;
    if at.is_some_and(|i| i >= refs.len()) {
        return Ok(false);
    }
    if let Some(target) = object {
        // 6000.7 Linux x64 0x2c9d3a0 and 0x2c9d500 check the entire
        // vector, including the slot that Set would overwrite.
        for field in &refs {
            let value = resolve(e, vm, file, field)?;
            if e.world()?.try_id(&value) == Some(target) {
                return Ok(false);
            }
        }
        let entry = Field::PPtr(PPtr {
            file_id: props::INSTANCE_FILE,
            path_id: i64::from(target),
        });
        if let Some(i) = at {
            refs[i] = entry;
        } else {
            refs.push(entry);
        }
    } else if let Some(i) = at {
        refs.remove(i);
    } else {
        return Ok(false);
    }
    props::update_fields(e, id, |f| props::set_field(f, FIELD, Field::Array(refs)))?;
    Ok(true)
}

fn copy(e: &Engine, vm: &mut Runtime, id: i32, out: &Value) -> R<i32> {
    let (refs, file) = pointers(e, id)?;
    let capacity = match vm.heap.get(out.as_object()?)? {
        ObjectData::Array { elements, .. } => elements.len(),
        _ => return Err(host("expected ScriptableObject[]")),
    };
    let count = refs.len().min(capacity);
    let mut result = Vec::with_capacity(capacity);
    for field in &refs[..count] {
        result.push(resolve(e, vm, file, field)?);
    }
    // 0x2c9d0ca clips the count. 0x2c9d2d7 clears unused entries.
    result.resize(capacity, Value::Null);
    let ObjectData::Array { elements, .. } = vm.heap.get_mut(out.as_object()?)? else {
        unreachable!()
    };
    elements.write_range(0, &result)?;
    Ok(count as i32)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Some(asm) = vm.assemblies().find_map(|(i, a)| {
        (a.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, a.module_version_id))
            .then_some(i)
    }) else {
        return;
    };
    let (Ok(sprite), Ok(obj)) = (vm.find_type(asm, OWNER), vm.find_type(asm, OBJECT)) else {
        return;
    };
    use TypeSig::{Bool, I, U4};
    const PTR: &str = "System.IntPtr";
    const INDEX: &str = "System.UInt32";
    for (method, keys, args, result) in [
        ("GetScriptableObjectsCount_Injected", vec![PTR], vec![I], U4),
        (
            "GetScriptableObjects_Injected",
            vec![PTR, "UnityEngine.ScriptableObject[]"],
            vec![I, TypeSig::SzArray(Box::new(TypeSig::Class(obj.token)))],
            U4,
        ),
        (
            "AddScriptableObject_Injected",
            vec![PTR, PTR],
            vec![I, I],
            Bool,
        ),
        (
            "RemoveScriptableObjectAt_Injected",
            vec![PTR, INDEX],
            vec![I, U4],
            Bool,
        ),
        (
            "SetScriptableObjectAt_Injected",
            vec![PTR, PTR, INDEX],
            vec![I, I, U4],
            Bool,
        ),
    ] {
        if vm.has_any_binding(OWNER, method, args.len(), true)
            || !vm
                .find_method(asm, OWNER, method, args.len())
                .and_then(|h| vm.assembly(asm)?.method(h.token))
                .is_ok_and(|d| d.owner == sprite.token && mono6::matches_call(d, &args, &result))
        {
            continue;
        }
        let (e, sprite, obj) = (e.clone(), sprite.clone(), obj.clone());
        vm.bind(MethodKey::new(OWNER, method, &keys, true), move |vm, a| {
            let receiver = mono6::asset_receiver(&e, vm, &sprite, 213, &a[0])?;
            let id = e.world()?.id(&receiver)?;
            let result = match method {
                "GetScriptableObjectsCount_Injected" => {
                    Some(Value::I32(props::with_fields(&e, id, |f, _| {
                        f.array(FIELD).map_or(0, |v| v.len() as i32)
                    })?))
                }
                "GetScriptableObjects_Injected" => Some(Value::I32(copy(&e, vm, id, &a[1])?)),
                "RemoveScriptableObjectAt_Injected" => boolean(edit(
                    &e,
                    vm,
                    id,
                    Some(a[1].as_i32()? as u32 as usize),
                    None,
                )?),
                _ => {
                    let Value::NativeInt(raw) = a[1] else {
                        return Err(host("expected ScriptableObject pointer"));
                    };
                    let object = i32::try_from(raw)
                        .map_err(|_| host("invalid scriptable object pointer"))?;
                    let value = e.world()?.wrapper(object)?;
                    let ty = vm.runtime_type(&value)?;
                    if !vm.type_assignable(&ty, &obj)?
                        || vm.get_field(value.as_object()?, "m_CachedPtr")? != a[1]
                    {
                        return Err(host("expected a live ScriptableObject"));
                    }
                    let at = a
                        .get(2)
                        .map(Value::as_i32)
                        .transpose()?
                        .map(|n| n as u32 as usize);
                    boolean(edit(&e, vm, id, at, Some(object))?)
                }
            };
            Ok(result)
        });
    }
}

#[test]
#[ignore = "requires original Linux Mono player assemblies"]
fn original_sprite_scriptable_objects() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use std::{env, fs, path::PathBuf};
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib.dll",
        "netstandard.dll",
        "UnityEngine.ScriptingModule.dll",
    ] {
        let file = dir.join(name);
        if file.is_file() {
            vm.load_assembly(&fs::read(file)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    let obj = vm.find_type(asm, OBJECT)?;
    let mut create = |name: &str, class: i32| -> anyhow::Result<Value> {
        let ty = vm.find_type(asm, name)?;
        let o = vm.new_object(&ty)?;
        let id = bind::material::new_asset(&e, &mut vm, o, class, name, Default::default())?;
        Ok(e.world()?.wrapper(id)?)
    };
    let sprite = create(OWNER, 213)?;
    let other = create(OWNER, 213)?;
    let a = create(OBJECT, 114)?;
    let b = create(OBJECT, 114)?;
    let c = create(OBJECT, 114)?;
    let long = Value::Object(vm.new_array(obj.clone(), vec![a.clone(); 3])?);
    let short = Value::Object(vm.new_array(obj, vec![Value::Null])?);
    let invoke = |vm: &mut Runtime, name: &str, args: &[Value]| {
        let m = vm.find_method(asm, OWNER, name, args.len() - 1)?;
        vm.invoke(m, args)
    };
    let call =
        |vm: &mut Runtime, name: &str, args: &[Value], expected: i32| -> anyhow::Result<()> {
            assert_eq!(
                invoke(vm, name, args)?,
                Some(Value::I32(expected)),
                "{name}"
            );
            Ok(())
        };
    let add = "AddScriptableObject";
    let get = "GetScriptableObjects";
    let set = "SetScriptableObjectAt";
    let remove = "RemoveScriptableObjectAt";
    let count = "GetScriptableObjectsCount";
    call(&mut vm, add, &[sprite.clone(), a.clone()], 1)?;
    call(&mut vm, add, &[sprite.clone(), a.clone()], 0)?;
    call(&mut vm, add, &[sprite.clone(), b.clone()], 1)?;
    call(&mut vm, count, &[other], 0)?;
    call(&mut vm, count, std::slice::from_ref(&sprite), 2)?;
    call(&mut vm, get, &[sprite.clone(), short.clone()], 1)?;
    assert_eq!(vm.array_values(&short)?, vec![a.clone()]);
    call(&mut vm, set, &[sprite.clone(), b.clone(), Value::I32(0)], 0)?;
    call(&mut vm, set, &[sprite.clone(), a.clone(), Value::I32(0)], 0)?;
    call(&mut vm, set, &[sprite.clone(), c.clone(), Value::I32(2)], 0)?;
    call(&mut vm, set, &[sprite.clone(), c.clone(), Value::I32(0)], 1)?;
    call(&mut vm, get, &[sprite.clone(), long.clone()], 2)?;
    assert_eq!(vm.array_values(&long)?, vec![c, b.clone(), Value::Null]);
    call(&mut vm, remove, &[sprite.clone(), Value::I32(-1)], 0)?;
    call(&mut vm, remove, &[sprite.clone(), Value::I32(0)], 1)?;
    call(&mut vm, get, &[sprite.clone(), long.clone()], 1)?;
    assert_eq!(vm.array_values(&long)?, vec![b, Value::Null, Value::Null]);
    assert!(invoke(&mut vm, add, &[sprite.clone(), Value::Null]).is_err());
    call(&mut vm, count, &[sprite], 1)?;
    Ok(())
}
