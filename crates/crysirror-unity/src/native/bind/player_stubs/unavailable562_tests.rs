// SPDX-License-Identifier: MPL-2.0
use crate::native::{bind, session::empty_engine_for_target};
use anyhow::{Context, Result};
use crysirror_dotnet::clr::{Runtime, Value};
use std::{fs, path::Path};

fn check(data: &Path, authored: &[u8], target: i32) -> Result<i32> {
    let md = data.join("Managed");
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&fs::read(md.join("mscorlib.dll"))?)?;
    vm.load_assembly(&fs::read(md.join("UnityEngine.dll"))?)?;
    let probe = vm.load_assembly(authored)?;
    let e = empty_engine_for_target("5.6.2f1", [64, 64], Some(target));
    bind::install(&mut vm, &e);
    let seen = vm.invoke_static(probe, "AuthoredAndroidAvailability", "Run", &[])?;
    Ok(seen.context("authored catch bits")?.as_i32()?)
}

#[test]
#[ignore = "set UNITY_LEGACY_DATA and UNITY_562_UNAVAILABLE_PROBE to the exact authored probe"]
fn unity_562_win64_guest_catches_native_unavailable() -> Result<()> {
    let root = std::env::var_os("UNITY_LEGACY_DATA").context("5.6.2f1 files")?;
    let probe =
        fs::read(std::env::var_os("UNITY_562_UNAVAILABLE_PROBE").context("authored Mono probe")?)?;
    let data = Path::new(&root);
    let caught = check(data, &probe, 19)?;
    println!("CRYSUNAVAILABLE562:typed-catches={caught}");
    assert_eq!(caught, 15);
    for target in [5, 24, 27] {
        let error = check(data, &probe, target).expect_err("target lacks this Win64 configuration");
        assert!(
            error
                .to_string()
                .contains("UnityEngine.AndroidJNI::GetVersion"),
            "{error}"
        );
        assert!(
            error
                .to_string()
                .contains("requires an explicit host binding"),
            "{error}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "set UNITY_LEGACY_DATA to exact original 5.6.2f1 assemblies"]
fn unity_562_win64_all_146_original_unavailable_are_managed_errors() -> Result<()> {
    check_unavailable_tokens("5.6.2f1", "UNITY_LEGACY_DATA")
}

#[test]
#[ignore = "set UNITY_567_DATA to the exact original 5.6.7f1 Win64 data directory"]
fn unity_567_win64_all_146_original_unavailable_are_managed_errors() -> Result<()> {
    check_unavailable_tokens("5.6.7f1", "UNITY_567_DATA")
}

#[test]
#[ignore = "set UNITY_538_DATA, UNITY_546_DATA and UNITY_556_DATA to original Win64 data directories"]
fn earlier_win64_all_146_original_unavailable_are_managed_errors() -> Result<()> {
    for (version, data) in [
        ("5.3.8f2", "UNITY_538_DATA"),
        ("5.4.6f3", "UNITY_546_DATA"),
        ("5.5.6f1", "UNITY_556_DATA"),
    ] {
        check_unavailable_tokens(version, data)?;
    }
    Ok(())
}

fn check_unavailable_tokens(version: &str, data_env: &str) -> Result<()> {
    let tokens = super::unavailable562::tokens(version);
    use crysirror_dotnet::clr::{Error, MethodHandle, metadata::TypeSig, value::ManagedByRef};

    let data =
        std::env::var_os(data_env).with_context(|| format!("missing {version} framework"))?;
    let md = Path::new(&data).join("Managed");
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&fs::read(md.join("mscorlib.dll"))?)?;
    let module = vm.load_assembly(&fs::read(md.join("UnityEngine.dll"))?)?;
    let e = empty_engine_for_target(version, [64, 64], Some(19));
    let win32 = empty_engine_for_target(version, [64, 64], Some(5));
    bind::install(&mut vm, &e);

    let asm = vm.assembly(module)?;
    assert_eq!(
        crate::native::bind::player_stubs::unavailable562::keys(&vm, &e).len(),
        tokens.len()
    );
    let mvid = asm.module_version_id;
    for &token in tokens {
        let s = vm.assembly(module)?.method(token)?.signature.clone();
        assert!(!s.has_this);
        assert!(crate::native::bind::player_stubs::known_native_unavailable(
            &e,
            "UnityEngine.dll",
            mvid,
            token
        ));
        assert!(
            !crate::native::bind::player_stubs::known_native_unavailable(
                &win32,
                "UnityEngine.dll",
                mvid,
                token
            )
        );
        let mut argv = Vec::new();
        let mut roots = Vec::new();
        let mut refs = Vec::new();
        for p in &s.params {
            if let TypeSig::ByRef(d) = p {
                let ty = vm.signature_type(module, d, &[], &[])?;
                let initial = Value::NativeInt(0x1234);
                let o = vm.box_value(initial.clone(), &ty)?.as_object()?;
                roots.push(vm.root(o)?);
                let r = ManagedByRef::Boxed(o);
                argv.push(Value::ByRef(r.clone()));
                refs.push((r, initial));
            } else {
                let ty = vm.signature_type(module, p, &[], &[])?;
                argv.push(vm.default_value(&ty)?);
            }
        }
        let err = vm
            .invoke(MethodHandle::new(module, token), &argv)
            .unwrap_err();
        assert!(
            matches!(&err, Error::Managed {type_name, ..} if type_name == "System.MissingMethodException"),
            "{token:08X}: {err}"
        );
        for (r, untouched) in refs {
            assert_eq!(vm.read_byref(&r)?, untouched, "{token:08X} mutated out");
        }
    }
    Ok(())
}
