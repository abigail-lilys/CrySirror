// SPDX-License-Identifier: MPL-2.0
use super::*;
use crysirror_dotnet::clr::value::ManagedByRef;
use std::{env, fs, path::PathBuf};

fn expect_argument(r: R<Option<Value>>) {
    match r {
        Err(Error::Managed {
            type_name, message, ..
        }) => {
            assert_eq!(type_name, "System.ArgumentException");
            assert!(message.contains("failed"));
        }
        _ => panic!("expected managed ArgumentException"),
    }
}

#[test]
#[ignore = "requires original Linux Mono UnityEngine.MarshallingModule and matching CoreModule"]
fn original_string_marshalling() -> anyhow::Result<()> {
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "Unity.Scripting",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
    ] {
        let file = dir.join(format!("{name}.dll"));
        if file.is_file() {
            vm.load_assembly(&fs::read(file)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join(format!("{MODULE}.dll")))?)?;
    let e = crate::native::session::empty_engine_for_target(&version, [320, 240], Some(24));
    crate::native::bind::install(&mut vm, &e);
    let owner = vm.find_type(asm, OWNER)?;
    let module = vm.assembly(asm)?;
    let mut count = 0;
    for &token in &module.type_def(owner.token)?.methods {
        let method = module.method(token)?;
        if method.impl_flags == 0x1000 {
            assert!(
                vm.has_any_binding(OWNER, &method.name, method.signature.params.len(), true),
                "{}",
                method.name
            );
            count += 1;
        }
    }
    assert!(count >= 25);
    let call =
        |vm: &mut Runtime, name: &str, args: &[Value]| vm.invoke_static(asm, OWNER, name, args);
    let text = |vm: &mut Runtime, name: &str| -> R<String> {
        let v = call(vm, name, &[])?.unwrap();
        assert!(!v.is_null(), "{name} must return a non-null string");
        string(vm, &v)
    };
    let good = Value::Object(vm.string("test")?);
    let bad = Value::Object(vm.string("bad")?);
    let empty = Value::Object(vm.string("")?);
    let nullable = vm
        .find_method(asm, OWNER, "ParameterNullableString", 1)
        .is_ok();
    for (name, v, rejected) in [
        ("ParameterICallString", &good, &bad),
        ("ParameterICallNullString", &Value::Null, &empty),
        ("ParameterCoreString", &good, &bad),
        ("ParameterConstCharPtr", &good, &bad),
        ("ParameterConstCharPtrNull", &Value::Null, &empty),
        ("ParameterConstCharPtrEmptyString", &empty, &bad),
        ("ParameterNullableString", &good, &bad),
        ("ParameterNullableStringNull", &Value::Null, &empty),
        ("ParameterNullableStringEmptyString", &empty, &bad),
    ] {
        if !nullable && name.contains("Nullable") {
            continue;
        }
        call(&mut vm, name, std::slice::from_ref(v))?;
        expect_argument(call(&mut vm, name, std::slice::from_ref(rejected)));
    }
    assert_eq!(text(&mut vm, "ReturnCoreString")?, "test");
    let custom = "測試 🧭 mixed output longer than inline storage";
    let set = Value::Object(vm.string(&format!("{custom}\0trailing"))?);
    call(&mut vm, "SetTestOutString", &[set])?;
    for method in [
        "ReturnCoreString",
        "ReturnCoreStringRef",
        "ReturnConstCharPtr",
    ] {
        assert_eq!(text(&mut vm, method)?, custom);
    }
    assert_eq!(text(&mut vm, "FalseConditional")?, "");
    for (name, input, result) in [
        ("ParameterOutString", bad.clone(), custom),
        ("ParameterOutStringInNull", Value::Null, custom),
        ("ParameterOutStringNotSet", bad.clone(), ""),
        ("ParameterRefString", good.clone(), custom),
        ("ParameterRefStringInNull", Value::Null, custom),
        ("ParameterRefStringNotSet", Value::Null, ""),
    ] {
        let ty = vm.builtin("System.String");
        let holder = vm.new_array(ty, vec![input])?;
        let slot = ManagedByRef::ArrayElement {
            array: holder,
            index: 0,
        };
        call(&mut vm, name, &[Value::ByRef(slot.clone())])?;
        let returned = vm.read_byref(&slot)?;
        assert!(!returned.is_null(), "{name}");
        assert_eq!(string(&vm, &returned)?, result, "{name}");
    }
    let ty = vm.builtin("System.String");
    let holder = vm.new_array(ty, vec![bad.clone()])?;
    let slot = ManagedByRef::ArrayElement {
        array: holder,
        index: 0,
    };
    expect_argument(call(
        &mut vm,
        "ParameterRefString",
        &[Value::ByRef(slot.clone())],
    ));
    assert_eq!(string(&vm, &vm.read_byref(&slot)?)?, "bad");

    let list = |vm: &Runtime, v: &Value| -> R<Vec<String>> {
        vm.array_values(v)?.iter().map(|x| string(vm, x)).collect()
    };
    let ty = vm.builtin("System.String");
    let short = Value::Object(vm.new_array(ty.clone(), vec![bad.clone()])?);
    let wrong = Value::Object(vm.new_array(ty, vec![bad.clone(), Value::Null])?);
    let dynamic = vm
        .find_method(asm, OWNER, "ReturnNullStringDynamicArray", 0)
        .is_ok();
    for suffix in ["Vector", "DynamicArray"] {
        if !dynamic && suffix == "DynamicArray" {
            continue;
        }
        let get = format!("ReturnCoreString{suffix}");
        let param = format!("ParameterCoreString{suffix}");
        let v = call(&mut vm, &get, &[])?.unwrap();
        assert_eq!(list(&vm, &v)?, ["test1", "test2"]);
        assert_ne!(call(&mut vm, &get, &[])?.unwrap(), v);
        call(&mut vm, &param, &[v])?;
        for rejected in [&short, &wrong, &Value::Null] {
            expect_argument(call(&mut vm, &param, std::slice::from_ref(rejected)));
        }
    }
    let null_method = if dynamic {
        "ReturnNullStringDynamicArray"
    } else {
        "ReturnNullStringVector"
    };
    assert!(call(&mut vm, null_method, &[])?.unwrap().is_null());
    let record = call(&mut vm, "ReturnStructCoreString", &[])?.unwrap();
    assert_eq!(string(&vm, &get_field(&vm, &record, "field")?)?, "test");
    call(
        &mut vm,
        "ParameterStructCoreString",
        std::slice::from_ref(&record),
    )?;
    if vm
        .find_method(asm, OWNER, "TestCoreStringViaProxy", 1)
        .is_ok()
    {
        let proxy = call(&mut vm, "TestCoreStringViaProxy", &[record])?.unwrap();
        assert_eq!(string(&vm, &get_field(&vm, &proxy, "field")?)?, custom);
    }
    let vector = call(&mut vm, "ReturnStructCoreStringVector", &[])?.unwrap();
    assert_eq!(
        list(&vm, &get_field(&vm, &vector, "field")?)?,
        ["test1", "test2"]
    );
    call(&mut vm, "ParameterStructCoreStringVector", &[vector])?;
    call(&mut vm, "SetTestOutString", &[empty])?;
    assert_eq!(text(&mut vm, "ReturnConstCharPtr")?, "");
    eprintln!("original string marshalling {version}: {count} internal calls");
    Ok(())
}
