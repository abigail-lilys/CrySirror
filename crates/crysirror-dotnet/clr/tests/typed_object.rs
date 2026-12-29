// SPDX-License-Identifier: MPL-2.0
use std::{fs, path::Path, process::Command};
use unity_clr::{Runtime, Value};

#[test]
#[ignore = "requires Mono and ilasm"]
fn typed_object_reads_and_writes_across_adjacent_fields() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/harness/TypedObject.il");
    let dir = std::env::temp_dir().join(format!("crysirror-typed-object-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let image = dir.join("TypedObject.exe");
    assert!(
        Command::new("ilasm")
            .arg(source)
            .arg(format!("/output:{}", image.display()))
            .status()
            .unwrap()
            .success()
    );
    let reference = Command::new("mono").arg(&image).output().unwrap();
    assert!(reference.status.success());
    assert_eq!(String::from_utf8(reference.stdout).unwrap().trim(), "6397");
    let bytes = fs::read(&image).unwrap();
    fs::remove_file(image).unwrap();
    fs::remove_dir(dir).unwrap();

    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        let asm = vm.load_assembly(&bytes).unwrap();
        for method in ["ShortRead", "ShortWrite"] {
            let error = vm
                .invoke_static(asm, "Probe", method, &[])
                .unwrap_err()
                .to_string();
            assert!(error.contains("exceeds source"), "{method} {error}");
        }
        for _ in 0..4 {
            assert_eq!(
                vm.invoke_static(asm, "Probe", "RoundTrip", &[]).unwrap(),
                Some(Value::I32(6397))
            );
        }
    }
}
