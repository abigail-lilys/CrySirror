// SPDX-License-Identifier: MPL-2.0
use crysirror_core::service::MemoryAssetReader;
use crysirror_unity::{PPtr, SerializedFile, class_id};
use std::sync::Arc;

fn open(bytes: Vec<u8>) -> anyhow::Result<SerializedFile> {
    SerializedFile::open(Arc::new(MemoryAssetReader(bytes.into())))
}

// An early blob table with a signed MonoBehaviour key in format 15 and
// a table index in format 16. It carries a separate script-table reference.
fn early_blob(format: u32) -> (Vec<u8>, usize) {
    let mut metadata = b"5.4.0f1\0".to_vec();
    metadata.extend(19i32.to_le_bytes());
    metadata.push(0);
    metadata.extend(1i32.to_le_bytes());
    let type_key = if format == 15 { -7i32 } else { 114 };
    metadata.extend(type_key.to_le_bytes());
    if format == 16 {
        metadata.push(0);
    }
    metadata.extend([0x31; 16]);
    metadata.extend([0x42; 16]);
    metadata.extend(1i32.to_le_bytes());
    metadata.resize(metadata.len().next_multiple_of(4), 0);
    metadata.extend(120i64.to_le_bytes());
    metadata.extend(0u32.to_le_bytes());
    metadata.extend(4u32.to_le_bytes());
    let object_type_offset = 20 + metadata.len();
    if format == 15 {
        metadata.extend(type_key.to_le_bytes());
        metadata.extend(114u16.to_le_bytes());
    } else {
        metadata.extend(0i32.to_le_bytes());
    }
    metadata.extend(0i16.to_le_bytes());
    metadata.push(1);
    metadata.extend(1i32.to_le_bytes());
    metadata.extend(0i32.to_le_bytes());
    metadata.resize(metadata.len().next_multiple_of(4), 0);
    metadata.extend(34i64.to_le_bytes());
    metadata.extend(0i32.to_le_bytes());
    metadata.push(0);
    let data_offset = (20 + metadata.len()).next_multiple_of(16);
    let mut bytes = Vec::new();
    for field in [
        metadata.len() as u32,
        data_offset as u32 + 4,
        format,
        data_offset as u32,
        0,
    ] {
        bytes.extend(field.to_be_bytes());
    }
    bytes.extend(metadata);
    bytes.resize(data_offset, 0);
    bytes.extend(b"body");
    (bytes, object_type_offset)
}

#[test]
fn blob_formats_15_and_16_resolve_early_script_types() -> anyhow::Result<()> {
    for format in [15, 16] {
        let file = open(early_blob(format).0)?;
        assert_eq!(file.format, format);
        let object = file.object(120).unwrap();
        assert_eq!(object.class_id, class_id::MONO_BEHAVIOUR);
        assert_eq!(object.type_index, Some(0));
        assert_eq!(object.type_id, if format == 15 { -7 } else { 0 });
        assert_eq!(file.types[0].script_type_index, 0);
        assert_eq!(file.types[0].script_id, Some([0x31; 16]));
        assert_eq!(file.bytes(object)?, b"body");
    }
    Ok(())
}

#[test]
fn blob_format_15_rejects_invalid_type_keys_and_class_ids() {
    let (example, key) = early_blob(15);
    for (offset, byte, description) in [
        (0, 0xf8, "unknown type key"),
        (4, 4, "inconsistent class"),
        (8, 3, "invalid stripped flag"),
    ] {
        let mut bytes = example.clone();
        bytes[key + offset] = byte;
        let error = open(bytes).err().expect(description);
        assert!(error.to_string().contains(description), "{error}");
    }
}

#[test]
#[ignore = "set UNITY_LEGACY5_STOCK_DIR to extracted 5.2.5f1, 5.3.8f2 and 5.4.6f3 Win64 resources"]
fn unity_legacy5_stock_resources_keep_signed_script_keys() -> anyhow::Result<()> {
    let root = std::path::PathBuf::from(std::env::var("UNITY_LEGACY5_STOCK_DIR")?);
    for (package, writer, count) in [
        ("5.2.5f1", "5.2.1p3", 82),
        ("5.3.8f2", "5.3.7f1", 83),
        ("5.4.6f3", "5.4.4p1", 66),
    ] {
        let file = open(std::fs::read(
            root.join(package).join("Resources/unity default resources"),
        )?)?;
        assert_eq!(file.format, 15);
        assert_eq!(file.unity_version, writer);
        assert_eq!(file.platform, 5);
        assert_eq!(file.objects.len(), count);
        assert_eq!(file.types.len(), 7);
        let script = file
            .objects
            .iter()
            .find(|o| o.class_id == class_id::MONO_BEHAVIOUR)
            .unwrap();
        assert!(script.type_id < 0);
        assert!(file.types[script.type_index.unwrap()].script_id.is_some());
        assert!(file.tree(script).is_none());
        let cube = file.object(10202).unwrap();
        assert_eq!(cube.class_id, class_id::MESH);
        assert_eq!(
            crysirror_unity::reader::Reader::new(&file.bytes(cube)?).string()?,
            "Cube"
        );
    }
    Ok(())
}

fn append_i32s(data: &mut Vec<u8>, values: &[i32]) {
    for value in values {
        data.extend(value.to_be_bytes());
    }
}

fn node(meta: &mut Vec<u8>, kind: &[u8], name: &[u8], size: i32, children: i32) {
    meta.extend(kind);
    meta.push(0);
    meta.extend(name);
    meta.push(0);
    append_i32s(meta, &[size, 0, 0, 1, 0, children]);
}

fn format5(object_offset: i32) -> Vec<u8> {
    let mut data = vec![0; 16];
    append_i32s(&mut data, &[3]);
    data.extend(b"abc");
    data.push(1);
    append_i32s(&mut data, &[1, -2]);
    let mut meta = vec![1];
    append_i32s(&mut meta, &[1, -7]);
    node(&mut meta, b"MonoBehaviour", b"Base", -1, 3);
    node(&mut meta, b"string", b"m_Name", -1, 0);
    node(&mut meta, b"bool", b"m_Enabled", 1, 0);
    node(&mut meta, b"PPtr<GameObject>", b"m_GameObject", 8, 0);
    append_i32s(&mut meta, &[1, -9, object_offset, 16, -7]);
    meta.extend(114u16.to_be_bytes());
    meta.extend(0u16.to_be_bytes());
    append_i32s(&mut meta, &[1]);
    meta.extend([0; 16]);
    append_i32s(&mut meta, &[0]);
    meta.extend(b"sharedassets.assets\0\0");
    let metadata_size = meta.len() as u32;
    data.extend(meta);
    let size = data.len() as u32;
    for (word, value) in data[..16]
        .chunks_exact_mut(4)
        .zip([metadata_size, size, 5, 0])
    {
        word.copy_from_slice(&value.to_be_bytes());
    }
    data
}

#[test]
fn recursive_tree_resolves_signed_types_and_decodes_big_endian_fields() -> anyhow::Result<()> {
    let file = open(format5(16))?;
    let object = file.object(-9).unwrap();
    assert_eq!(object.class_id, class_id::MONO_BEHAVIOUR);
    assert_eq!(object.type_id, -7);
    assert_eq!(file.external(1)?, "sharedassets.assets");
    let fields = file.decode(object)?;
    assert_eq!(fields.string("m_Name"), Some("abc"));
    assert_eq!(fields.bool("m_Enabled"), Some(true));
    assert_eq!(
        fields.pptr("m_GameObject"),
        Some(PPtr {
            file_id: 1,
            path_id: -2
        })
    );
    Ok(())
}

#[test]
fn format5_objects_cannot_overlap_the_metadata() {
    assert!(open(format5(17)).is_err());
}

#[test]
#[ignore = "requires the original Unity 2.x and 3.x installer assets"]
fn unity_2_and_3_installer_assets() -> anyhow::Result<()> {
    use crysirror_unity::managed::Fields;
    let root = std::path::PathBuf::from(std::env::var_os("UNITY_23_INSTALLER_ASSETS").unwrap());
    let read = |path: &str| open(std::fs::read(root.join(path))?);
    let resource_root = "two/Data/Resources";
    let big = read(&format!(
        "{resource_root}/unity default resources player big endian"
    ))?;
    let little = read(&format!(
        "{resource_root}/unity default resources player little endian"
    ))?;
    let materials = |file: &SerializedFile| -> anyhow::Result<Vec<Fields>> {
        assert_eq!(file.format, 6);
        assert_eq!(file.objects.len(), 129);
        assert!(file.unity_version.is_empty());
        file.objects
            .iter()
            .filter(|o| o.class_id == class_id::MATERIAL)
            .map(|o| file.decode(o))
            .collect()
    };
    let materials_be = materials(&big)?;
    assert_eq!(materials_be.len(), 3);
    assert_eq!(materials_be, materials(&little)?);

    for (path, format, version, count, game_objects) in [
        (
            "two/$DOCUMENTS/Unity Projects/Island Demo/Assets/Islands.unity",
            6,
            "",
            4802,
            777,
        ),
        (
            "three0/$DOCUMENTS/Unity Projects/Bootcamp Demo/Assets/Bootcamp.unity",
            8,
            "3.0.0f2",
            20380,
            2477,
        ),
        (
            "three/$DOCUMENTS/Unity Projects/3-5_AngryBots/Assets/AngryBots.unity",
            9,
            "3.5.0f5",
            25218,
            5118,
        ),
    ] {
        let scene = read(path)?;
        assert_eq!(scene.format, format, "{path}");
        assert_eq!(scene.unity_version, version, "{path}");
        assert_eq!(scene.objects.len(), count, "{path}");
        for class in [class_id::GAME_OBJECT, class_id::TRANSFORM] {
            let mut decoded = 0;
            for object in scene.objects.iter().filter(|o| o.class_id == class) {
                scene.decode(object).map_err(|e| {
                    anyhow::anyhow!("{path}, class {class} object {}: {e}", object.path_id)
                })?;
                decoded += 1;
            }
            assert_eq!(decoded, game_objects, "{path}");
        }
    }
    let resources = read("three/Data/Resources/unity default resources")?;
    assert_eq!(resources.unity_version, "3.5.3f3");
    assert_eq!(resources.objects.len(), 131);
    for object in resources
        .objects
        .iter()
        .filter(|o| o.class_id == class_id::MATERIAL)
    {
        resources.decode(object)?;
    }
    let stripped = read(
        "three/Data/PlaybackEngines/windowsstandaloneplayer/Data/Resources/unity default resources",
    )?;
    assert_eq!(stripped.unity_version, "3.5.7f5");
    assert_eq!(stripped.objects.len(), 131);
    assert!(stripped.types.is_empty());
    Ok(())
}

#[test]
#[ignore = "requires the original Unity 1.x samples"]
fn unity_1x_installed_assets() -> anyhow::Result<()> {
    let demo = std::path::PathBuf::from(std::env::var_os("UNITY_1X_SAMPLE_DIR").unwrap());
    for (name, count) in [
        ("ShaderMatrix-mainData", 243),
        ("ShaderMatrix-sharedassets.assets", 57),
    ] {
        let file = open(std::fs::read(demo.join(name))?)?;
        assert_eq!(file.objects.len(), count, "{name}");
        for class in [
            class_id::GAME_OBJECT,
            class_id::TRANSFORM,
            class_id::MATERIAL,
            class_id::TEXTURE_2D,
        ] {
            for object in file.objects.iter().filter(|o| o.class_id == class) {
                file.decode(object).map_err(|error| {
                    anyhow::anyhow!("{name} class {class} object {}: {error}", object.path_id)
                })?;
            }
        }
    }
    let bundle = std::path::PathBuf::from(std::env::var_os("UNITY_1X_GOOBALL_DATA").unwrap());
    let file = open(std::fs::read(bundle.join("level0"))?)?;
    assert_eq!(file.objects.len(), 656);
    for object in file
        .objects
        .iter()
        .filter(|o| matches!(o.class_id, class_id::GAME_OBJECT | class_id::TRANSFORM))
    {
        file.decode(object)?;
    }
    use crysirror_unity::{legacy_scene, world6::GlbOptions};
    let (models, report) = legacy_scene::import(
        "level3",
        |name| match std::fs::read(bundle.join(name)) {
            Ok(bytes) => Ok(Some(open(bytes)?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        },
        &GlbOptions::default(),
    )?;
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(report.renderers, 101);
    assert_eq!(report.textures, 20);
    assert_eq!(models.len(), 1);
    Ok(())
}

#[cfg(feature = "legacy-web")]
#[test]
#[ignore = "requires the original Unity 1.x web packages"]
fn unity_1x_web_packages_import_static_scenes() -> anyhow::Result<()> {
    use crysirror_unity::{legacy_scene, legacy_web::WebPlayer, world6::GlbOptions};
    let directory = std::path::PathBuf::from(std::env::var_os("UNITY_1X_SAMPLE_DIR").unwrap());
    for (name, version, objects, renderers, textures) in [
        ("ShaderMatrix.unityweb", "1.5.0f1", 243, 22, 5),
        ("ShaderWater.unityweb", "1.5.0f1", 99, 8, 6),
        ("CarDemo01.unityweb", "1.5.0b5", 359, 46, 30),
    ] {
        let bytes = std::fs::read(directory.join(name))?;
        let web = WebPlayer::open(&bytes)?;
        assert_eq!(web.build_version(), version, "{name}");
        let scene = web.serialized("mainData")?.unwrap();
        assert_eq!(scene.objects.len(), objects, "{name}");
        let (models, report) = legacy_scene::import(
            "mainData",
            |name| web.serialized(name),
            &GlbOptions::default(),
        )?;
        assert!(report.errors.is_empty(), "{name}: {:?}", report.errors);
        assert_eq!(report.renderers, renderers, "{name}");
        assert_eq!(report.textures, textures, "{name}");
        assert_eq!(models.len(), 1, "{name}");
        assert_eq!(&models[0][..8], b"glTF\x02\x00\x00\x00", "{name}");
    }
    Ok(())
}
