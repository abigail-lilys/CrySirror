// SPDX-License-Identifier: MPL-2.0
use std::path::PathBuf;
use unity_clr::{Runtime, Value};

#[test]
fn intrinsic_attribute_constraints_follow_metadata() -> unity_clr::Result<()> {
    let mut vm = Runtime::new();
    let attr = vm.builtin("System.Attribute");
    for name in [
        "System.Runtime.CompilerServices.FixedBufferAttribute",
        "System.Runtime.CompilerServices.CompilerGeneratedAttribute",
        "System.Runtime.InteropServices.ComVisibleAttribute",
    ] {
        let ty = vm.builtin(name);
        assert!(vm.type_assignable(&ty, &attr)?, "{name}");
        assert!(!vm.type_assignable(&attr, &ty)?);
    }
    for name in [
        "System.String",
        "System.AttributeTargets",
        "Example.BogusAttribute",
    ] {
        let ty = vm.builtin(name);
        assert!(!vm.type_assignable(&ty, &attr)?, "{name}");
    }
    Ok(())
}

#[test]
#[ignore = "requires UNITY_MODULES_2018 and ODIN_HARNESS"]
fn mono_odin_attribute_constraint() -> Result<(), Box<dyn std::error::Error>> {
    let m = PathBuf::from(std::env::var_os("UNITY_MODULES_2018").ok_or("modules")?);
    let mut vm = Runtime::with_game_config(Default::default());
    let core = vm.load_file(m.join("mscorlib.dll"))?;
    vm.select_core_library_types(
        core,
        &[
            "System.Collections.ObjectModel.ReadOnlyDictionary`2",
            "System.Buffer",
            "System.ThrowHelper",
            "System.ExceptionArgument",
            "System.ExceptionResource",
        ],
    )?;
    for name in [
        "System",
        "System.Core",
        "UnityEngine",
        "UnityEngine.CoreModule",
        "Sirenix.Utilities",
        "Sirenix.Serialization.Config",
        "Sirenix.OdinInspector.Attributes",
        "Sirenix.Serialization",
    ] {
        vm.load_file(m.join(format!("{name}.dll")))?;
    }
    let id = vm.load_file(PathBuf::from(
        std::env::var_os("ODIN_HARNESS").ok_or("harness")?,
    ))?;
    let got = vm.invoke_static(id, "OdinProbe", "Check", &[])?;
    assert_eq!(got, Some(Value::I32(7)));
    Ok(())
}
