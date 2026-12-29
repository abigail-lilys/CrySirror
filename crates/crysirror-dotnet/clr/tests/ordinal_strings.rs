// SPDX-License-Identifier: MPL-2.0
use unity_clr::{MethodHandle, Runtime, Value, metadata::TypeSig};

const IMAGE: &[u8] = include_bytes!("../../tests/fixtures/OrdinalStrings.exe.bytes");

fn check(mut vm: Runtime, old_profile: bool) {
    let asm = vm.load_assembly(IMAGE).unwrap();
    let mut errors = vec![];
    for name in [
        "Whole",
        "Slice",
        "Comparison",
        "Chars",
        "Copy",
        "Clone",
        "Profile",
    ] {
        let expected = if name == "Profile" && old_profile {
            100
        } else {
            0
        };
        match vm.invoke_static(asm, "OrdinalStrings", name, &[]) {
            Ok(Some(Value::I32(actual))) if actual == expected => {}
            result => errors.push(format!("{name}: expected {expected}, got {result:?}")),
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn string_ranges_and_identity_match_mono_and_coreclr() {
    check(Runtime::new(), false);
    check(Runtime::with_game_config(Default::default()), false);
}

#[test]
#[ignore = "UNITY_MONO_DATA selects a Unity 2017–2019 Mono player with nativeCompareOrdinalEx"]
fn original_mono_ordinal_profile() {
    let data = std::path::PathBuf::from(std::env::var_os("UNITY_MONO_DATA").unwrap());
    let mut vm = Runtime::with_game_config(Default::default());
    let core = vm.load_file(data.join("Managed/mscorlib.dll")).unwrap();
    vm.select_core_library_types(core, &[]).unwrap();
    let ordinal = vm
        .find_method(core, "System.String", "CompareOrdinal", 5)
        .unwrap();
    // Compare also has a six-argument Boolean overload. Resolve the
    // StringComparison overload using this image's enum token.
    let image = vm.assembly(core).unwrap();
    let string_ty = image.type_def_by_name("System.String").unwrap();
    let mode = image.type_def_by_name("System.StringComparison").unwrap();
    let compare = image
        .type_def(string_ty)
        .unwrap()
        .methods
        .iter()
        .find_map(|&id| {
            let m = image.method(id).unwrap();
            (m.name == "Compare"
                && m.signature.params
                    == [
                        TypeSig::String,
                        TypeSig::I4,
                        TypeSig::String,
                        TypeSig::I4,
                        TypeSig::I4,
                        TypeSig::ValueType(mode),
                    ])
            .then(|| MethodHandle::new(core, id))
        })
        .unwrap();
    let source = Value::Object(vm.string("xa").unwrap());
    let other = Value::Object(vm.string("yz").unwrap());
    let _source = vm.root(source.as_object().unwrap()).unwrap();
    let _other = vm.root(other.as_object().unwrap()).unwrap();
    assert_eq!(
        vm.invoke(
            compare,
            &[
                source.clone(),
                Value::I32(1),
                other.clone(),
                Value::I32(1),
                Value::I32(1),
                Value::I32(4),
            ]
        )
        .unwrap(),
        Some(Value::I32(-25))
    );
    let clone = vm.find_method(core, "System.String", "Clone", 0).unwrap();
    assert_eq!(
        vm.invoke(clone, std::slice::from_ref(&source)).unwrap(),
        Some(source.clone())
    );
    assert_eq!(
        vm.invoke(
            ordinal.clone(),
            &[
                source.clone(),
                Value::I32(1),
                other,
                Value::I32(1),
                Value::I32(i32::MAX)
            ]
        )
        .unwrap(),
        Some(Value::I32(-25))
    );
    assert_eq!(
        vm.invoke(
            ordinal,
            &[
                Value::Null,
                Value::I32(-1),
                source,
                Value::I32(-1),
                Value::I32(-1)
            ]
        )
        .unwrap(),
        Some(Value::I32(-1))
    );
    check(vm, true);
}

#[test]
#[ignore = "UNITY_MONO_DATA selects a Unity 2017–2019 player with MonoString fields"]
fn original_mono_string_storage_and_copy() {
    let data = std::path::PathBuf::from(std::env::var_os("UNITY_MONO_DATA").unwrap());
    let mut vm = Runtime::with_game_config(Default::default());
    let core = vm.load_file(data.join("Managed/mscorlib.dll")).unwrap();
    vm.select_core_library_types(core, &[]).unwrap();
    let copy = vm.find_method(core, "System.String", "Copy", 1).unwrap();
    let chars = vm
        .find_method(core, "System.String", "ToCharArray", 0)
        .unwrap();
    let range = vm
        .find_method(core, "System.String", "ToCharArray", 2)
        .unwrap();
    let compare = vm
        .find_method(core, "System.String", "CompareOrdinal", 2)
        .unwrap();
    let b = Value::Object(vm.string("azzz").unwrap());
    let _b = vm.root(b.as_object().unwrap()).unwrap();
    for (units, expected) in [
        (vec![], -97),
        (vec![97], -122),
        (vec![97, 122], -2),
        (vec![97, 0xd800, 0, 0xdc00, 0xffff], 0xd800 - 122),
    ] {
        let a = Value::Object(vm.string_utf16(units.clone()).unwrap());
        let _a = vm.root(a.as_object().unwrap()).unwrap();
        let cloned = vm
            .invoke(copy.clone(), std::slice::from_ref(&a))
            .unwrap()
            .unwrap();
        assert_ne!(cloned, a);
        assert_eq!(vm.string_value(&cloned).unwrap(), units);
        assert_eq!(
            vm.invoke(compare.clone(), &[a.clone(), b.clone()]).unwrap(),
            Some(Value::I32(expected))
        );
        let array = vm
            .invoke(chars.clone(), std::slice::from_ref(&a))
            .unwrap()
            .unwrap();
        let want: Vec<_> = units.iter().map(|&c| Value::I32(i32::from(c))).collect();
        assert_eq!(vm.array_values(&array).unwrap(), want);
        for start in 0..=units.len() {
            let tail = vm
                .invoke(
                    range.clone(),
                    &[
                        a.clone(),
                        Value::I32(start as i32),
                        Value::I32((units.len() - start) as i32),
                    ],
                )
                .unwrap()
                .unwrap();
            assert_eq!(vm.array_values(&tail).unwrap(), &want[start..]);
        }
        assert_eq!(vm.string_value(&a).unwrap(), units);
        assert_eq!(vm.resource_usage().unwrap().heap.pinned_buffer_bytes, 0);
    }
    // Four UTF-16 units and the terminator occupy one 16-byte mirror.
    // Deny the second pin while copying and verify unwinding retires the first.
    let mut limits = vm.resource_limits();
    limits.heap.max_pinned_buffer_bytes = Some(16);
    vm.set_resource_limits(limits).unwrap();
    let error = vm.invoke(copy, std::slice::from_ref(&b)).unwrap_err();
    assert!(
        matches!(error, unity_clr::Error::ResourceLimit(_)),
        "{error:?}"
    );
    assert_eq!(vm.resource_usage().unwrap().heap.pinned_buffer_bytes, 0);
    assert_eq!(vm.string_value(&b).unwrap(), [97, 122, 122, 122]);
}

#[test]
#[ignore = "UNITY_MONO_DATA selects a Unity 2017–2019 player with MonoString fields"]
fn original_mono_string_allocation_and_bounds() {
    let data = std::path::PathBuf::from(std::env::var_os("UNITY_MONO_DATA").unwrap());
    let mut vm = Runtime::with_game_config(Default::default());
    let core = vm.load_file(data.join("Managed/mscorlib.dll")).unwrap();
    vm.select_core_library_types(core, &[]).unwrap();
    let allocate = vm
        .find_method(core, "System.String", "FastAllocateString", 1)
        .unwrap();
    let range = vm
        .find_method(core, "System.String", "ToCharArray", 2)
        .unwrap();
    for n in [0, 1, 5, 127] {
        let fresh = vm
            .invoke(allocate.clone(), &[Value::I32(n)])
            .unwrap()
            .unwrap();
        assert_eq!(vm.string_value(&fresh).unwrap(), vec![0; n as usize]);
        assert_eq!(vm.resource_usage().unwrap().heap.pinned_buffer_bytes, 0);
    }
    let source = Value::Object(vm.string_utf16(vec![0xd800, 0, 0xdc00]).unwrap());
    let _source = vm.root(source.as_object().unwrap()).unwrap();
    for (start, len) in [(-1, 1), (4, 0), (1, 3), (0, -1), (0, i32::MIN)] {
        let error = vm
            .invoke(
                range.clone(),
                &[source.clone(), Value::I32(start), Value::I32(len)],
            )
            .unwrap_err();
        assert!(
            matches!(&error, unity_clr::Error::Managed { type_name, .. }
            if type_name == "System.ArgumentOutOfRangeException"),
            "{start}, {len}: {error:?}"
        );
    }
    assert_eq!(vm.string_value(&source).unwrap(), [0xd800, 0, 0xdc00]);
    let mut limits = vm.resource_limits();
    limits.heap.max_string_code_units = Some(128);
    vm.set_resource_limits(limits).unwrap();
    assert!(matches!(
        vm.invoke(allocate, &[Value::I32(129)]),
        Err(unity_clr::Error::ResourceLimit(_))
    ));
    assert_eq!(vm.resource_usage().unwrap().heap.pinned_buffer_bytes, 0);
}
