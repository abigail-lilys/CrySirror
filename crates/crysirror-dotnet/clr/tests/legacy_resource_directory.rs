// SPDX-License-Identifier: MPL-2.0
use unity_clr::Assembly;

const IMAGE: &[u8] = include_bytes!("../../tests/fixtures/UnityEngine.TestShim.dll.bytes");

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn write_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

#[test]
fn legacy_mono_empty_managed_resource_directory() {
    let pe = read_u32(IMAGE, 60) as usize;
    let optional = pe + 24;
    assert_eq!(read_u16(IMAGE, optional), 0x10b, "expected a PE32 fixture");
    let sections = optional + usize::from(read_u16(IMAGE, pe + 20));
    let rva_offset = |rva: u32| {
        (0..usize::from(read_u16(IMAGE, pe + 6)))
            .find_map(|index| {
                let section = sections + index * 40;
                let start = read_u32(IMAGE, section + 12);
                let size = read_u32(IMAGE, section + 16);
                (start..start + size)
                    .contains(&rva)
                    .then(|| (read_u32(IMAGE, section + 20) + (rva - start)) as usize)
            })
            .expect("mapped fixture RVA")
    };
    let cli = rva_offset(read_u32(IMAGE, optional + 96 + 14 * 8));
    let metadata_rva = read_u32(IMAGE, cli + 8);
    let metadata = rva_offset(metadata_rva);
    let length = read_u32(IMAGE, metadata + 12) as usize;
    assert_eq!(read_u32(IMAGE, cli + 24), 0);
    assert_eq!(read_u32(IMAGE, cli + 28), 0);

    let mut bytes = IMAGE.to_vec();
    write_u32(&mut bytes, cli + 24, metadata_rva);
    assert!(
        Assembly::parse(&bytes).is_err(),
        "the modern profile rejects the mixed directory"
    );

    bytes[cli + 4..cli + 8].copy_from_slice(&[2, 0, 0, 0]);
    for metadata_version in [b"v1.1.4322".as_slice(), b"v2.0.50727"] {
        let version = &mut bytes[metadata + 16..metadata + 16 + length];
        version.fill(0);
        version[..metadata_version.len()].copy_from_slice(metadata_version);

        let assembly = Assembly::parse(&bytes).expect("empty legacy Mono resource directory");
        assert!(assembly.manifest_resources.is_empty());
        assert_eq!(assembly.managed_resources.rva, 0);
        assert_eq!(assembly.managed_resources.size, 0);

        write_u32(&mut bytes, cli + 24, u32::MAX);
        assert!(
            Assembly::parse(&bytes).is_err(),
            "unmapped legacy resource RVA"
        );

        write_u32(&mut bytes, cli + 24, 0);
        write_u32(&mut bytes, cli + 28, 16);
        assert!(
            Assembly::parse(&bytes).is_err(),
            "nonempty directory without an RVA"
        );

        write_u32(&mut bytes, cli + 24, metadata_rva);
        write_u32(&mut bytes, cli + 28, 0);
    }
}

#[test]
#[ignore = "UNITY_23_INSTALLER_ASSETS must contain the original Unity 3.5.7 assemblies"]
fn unity_35_original_mono_executes_managed_math() -> Result<(), Box<dyn std::error::Error>> {
    use unity_clr::{Runtime, TypeHandle, Value};
    let root = std::path::PathBuf::from(
        std::env::var_os("UNITY_23_INSTALLER_ASSETS").ok_or("UNITY_23_INSTALLER_ASSETS")?,
    );
    let mut runtime = Runtime::with_game_config(Default::default());
    let core = runtime.load_file(root.join("three/Data/Mono/lib/mono/2.0/mscorlib.dll"))?;
    let unity = runtime.load_file(
        root.join("three/Data/PlaybackEngines/windowsstandaloneplayer/Managed/UnityEngine.dll"),
    )?;
    assert_eq!(runtime.assembly(core)?.version, [2, 0, 0, 0]);
    let references = &runtime.assembly(unity)?.references;
    assert_eq!(references.len(), 1);
    runtime.resolve_assembly_reference(unity, references[0].token)?;

    let math = runtime.find_type(unity, "UnityEngine.Mathf")?;
    let int32 = TypeHandle::builtin(8);
    let clamp =
        runtime.find_method_by_signature(&math, "Clamp", &[int32.clone(), int32.clone(), int32])?;
    for (input, expected) in [(-4, -2), (1, 1), (4, 3)] {
        let result = runtime.invoke(
            clamp.clone(),
            &[Value::I32(input), Value::I32(-2), Value::I32(3)],
        )?;
        assert!(matches!(result, Some(Value::I32(value)) if value == expected));
    }
    Ok(())
}
