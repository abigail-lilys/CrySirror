// SPDX-License-Identifier: MPL-2.0
use std::{fs, path::Path, process::Command};
use unity_clr::{Runtime, Value};

#[test]
#[ignore = "requires ilasm"]
fn native_calls_use_declared_float_widths_on_first_and_cached_dispatch() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/harness/HostFloat.il");
    let dir = std::env::temp_dir().join(format!("crysirror-host-float-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let image = dir.join("HostFloat.dll");
    let result = Command::new("ilasm")
        .arg(source)
        .arg("/dll")
        .arg(format!("/output:{}", image.display()))
        .status()
        .unwrap();
    assert!(result.success());
    let bytes = fs::read(&image).unwrap();
    fs::remove_file(image).unwrap();
    fs::remove_dir(dir).unwrap();

    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        let asm = vm.load_assembly(&bytes).unwrap();
        vm.bind_named("Probe", "Check", 3, true, |vm, args| {
            let single = args[0].as_f32()?;
            let double = args[1].as_f64()?;
            assert_eq!(double.to_bits(), (-0.0_f64).to_bits());
            let Value::ByRef(out) = &args[2] else {
                panic!("ref float must remain a managed reference");
            };
            vm.write_byref(out, Value::F32(single))?;
            Ok(None)
        });
        for n in [0.1, -0.0, f64::MAX, f64::NEG_INFINITY, 0.375, 1.25] {
            let args = [Value::F64(n), Value::F32(-0.0)];
            let got = vm
                .invoke_static(asm, "Probe", "Run", &args)
                .unwrap()
                .unwrap();
            assert_eq!(got.as_f32().unwrap().to_bits(), (n as f32).to_bits());
        }
        // An integer is not a stack float and must still fail the strict binding.
        assert!(
            vm.invoke_static(
                asm,
                "Probe",
                "Check",
                &[Value::I32(1), Value::F64(-0.0), Value::Null]
            )
            .unwrap_err()
            .to_string()
            .contains("expected float32")
        );
    }
}
