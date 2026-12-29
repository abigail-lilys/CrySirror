// SPDX-License-Identifier: MPL-2.0
//! Original Windows standalone Unity `mainData` startup and the Unity 3 and
//! 4 native layouts with narrow PPtrs. The serialized envelope alone is
//! insufficient to select the player layout.
#[path = "player_legacy3/audio.rs"]
pub(crate) mod audio;

use super::{Config, DisplayClears, Prepared, StartupScene, legacy5};
use crate::{
    PPtr, Reader, SerializedFile, TreeRegistry, class_id as id,
    managed::{Fields, Value},
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
    service::{AssetReader, ClientStorage},
};
use crysirror_dotnet::clr::{ResourceLimits, RuntimeConfig};
use crysirror_tasks::Cancellation;
use std::sync::Arc;

const MAX_ROWS: usize = 65_536;

pub(crate) fn exact_release(version: &str) -> bool {
    matches!(version, "3.0.0f5" | "3.1.0f4")
}

pub(crate) const UNITY_32: &str = "3.2.0f4";
pub(crate) const UNITY_33: &str = "3.3.0f4";
pub(crate) const UNITY_34: &str = "3.4.2f3";
pub(crate) const UNITY_35: &str = "3.5.7f6";
pub(crate) const UNITY_40: &str = "4.0.1f2";
pub(crate) const UNITY_41: &str = "4.1.5f1";
pub(crate) const UNITY_42: &str = "4.2.2f1";
pub(crate) const UNITY_43: &str = "4.3.4f1";
pub(crate) const UNITY_45: &str = "4.5.5f1";
pub(crate) const UNITY_46: &str = "4.6.9f1";
pub(crate) const UNITY_47: &str = "4.7.2f1";

pub(crate) fn win64_release(version: &str) -> bool {
    matches!(
        version,
        UNITY_34 | UNITY_35 | UNITY_40 | UNITY_41 | UNITY_42 | UNITY_43 | UNITY_45 | UNITY_46 | UNITY_47
    )
}

pub(crate) fn rigid_mesh_release(version: &str) -> bool {
    rigid_mesh_layout(version).is_some()
}

pub(crate) fn rigid_mesh_layout(version: &str) -> Option<crate::classes::HistoricalMeshLayout> {
    use crate::classes::HistoricalMeshLayout;
    match version {
        UNITY_40 => Some(HistoricalMeshLayout::Unity40),
        UNITY_41 | UNITY_42 => Some(HistoricalMeshLayout::Unity41),
        UNITY_43 | UNITY_45 | UNITY_46 | UNITY_47 => Some(HistoricalMeshLayout::Unity4),
        _ => None,
    }
}

pub(crate) fn matches_builtin_mesh(file: &SerializedFile, version: &str) -> bool {
    let stamp = match version {
        // Both Win32 player templates carry the same format-8 built-ins.
        UNITY_32 | UNITY_33 => return !file.big_endian && file.format == 8
            && file.platform == 5 && file.unity_version == "3.2.0b3",
        UNITY_35 => return crate::legacy_scene::mesh35::matches_stock(file),
        UNITY_40 => "4.0.0b12",
        UNITY_41 => "4.1.0b3",
        UNITY_42 => "4.2.0f1",
        UNITY_43 => "4.3.0b5",
        UNITY_45 => "4.5.0f1",
        UNITY_46 | UNITY_47 => "4.6.4p4",
        _ => return false,
    };
    !file.big_endian && file.format == 9 && file.platform == 5 && file.unity_version == stamp
}

pub(crate) fn original_main_data_assembly(
    assembly: &crysirror_dotnet::clr::metadata::Assembly,
    version: &str,
) -> bool {
    let mvid = match version {
        UNITY_34 => [
            0xcb, 0x1d, 0x6e, 0xa0, 0x4b, 0x77, 0x39, 0x40, 0x92, 0xb0, 0xd6, 0x15, 0x6d, 0x9c,
            0xb7, 0x2f,
        ],
        // Original Win64 standalone player from the 4.0.1f2 installer.
        UNITY_40 => [
            0x26, 0x60, 0x05, 0xfe, 0x02, 0x24, 0x39, 0x49, 0x9d, 0x00, 0x00, 0xbb, 0xf5, 0xff,
            0x46, 0x4b,
        ],
        UNITY_41 => [
            0x6d, 0x3a, 0x01, 0xe0, 0x5e, 0xd3, 0x6b, 0x44, 0x95, 0x3b, 0x6e, 0x8f, 0xdf, 0x15,
            0xb5, 0xe7,
        ],
        UNITY_42 => [
            0x9f, 0xf6, 0x16, 0x26, 0xf7, 0xc3, 0x77, 0x4f, 0xb2, 0x2d, 0xf2, 0xba, 0xf8, 0x71,
            0xb1, 0xf8,
        ],
        UNITY_43 => [
            0x00, 0x42, 0x4f, 0x9f, 0x1e, 0x11, 0xa6, 0x41, 0x95, 0x40, 0x83, 0xe8, 0x59, 0x98,
            0xd4, 0x6a,
        ],
        // Original Win64 development player variations.
        UNITY_45 => [
            0x1f, 0x52, 0x4f, 0x5f, 0x88, 0xed, 0x73, 0x4a, 0xb5, 0x6a, 0x5d, 0x90, 0x67, 0x75,
            0x70, 0x70,
        ],
        UNITY_46 => [
            0x89, 0xd7, 0x03, 0x88, 0xe8, 0xa5, 0x81, 0x4f, 0x8d, 0xc7, 0x79, 0xf1, 0xb0, 0x24,
            0x88, 0x37,
        ],
        UNITY_47 => [
            0x7e, 0xd7, 0x8a, 0x10, 0xe6, 0xe8, 0x12, 0x42, 0xa5, 0x6e, 0x1b, 0x6e, 0x5d, 0x20,
            0xee, 0x03,
        ],
        _ => return crate::player_objects::original_unity3_assembly(assembly, version),
    };
    assembly.name == "UnityEngine" && assembly.module_version_id == mvid
}

pub(crate) fn original_main_data_engine(
    vm: &crysirror_dotnet::clr::Runtime,
    version: &str,
) -> Option<usize> {
    vm.assemblies()
        .find(|(_, assembly)| original_main_data_assembly(assembly, version))
        .map(|(id, _)| id)
}

pub(crate) fn matches_main_data(file: &SerializedFile, version: &str) -> bool {
    if file.big_endian || file.unity_version != version {
        return false;
    }
    match version {
        "3.0.0f5" | "3.1.0f4" | UNITY_32 | UNITY_33 => (file.format, file.platform) == (8, 5),
        UNITY_34 => matches!(file.format, 8 | 9) && file.platform == 19,
        release if win64_release(release) => (file.format, file.platform) == (9, 19),
        _ => false,
    }
}

pub(super) fn rows(r: &mut Reader<'_>, width: usize, context: &str) -> Result<usize> {
    let n = r.count(width)?;
    ensure!(n <= MAX_ROWS, "Unity legacy {context} exceeds row budget");
    Ok(n)
}
pub(super) fn align(r: &mut Reader<'_>) -> Result<()> {
    r.take((4 - r.position() % 4) % 4)?;
    Ok(())
}
pub(super) fn bytes<'a>(r: &mut Reader<'a>) -> Result<&'a [u8]> {
    let count = r.count(1)?;
    let raw = r.take(count)?;
    align(r)?;
    Ok(raw)
}
pub(super) fn string(r: &mut Reader<'_>) -> Result<String> {
    let raw = bytes(r)?;
    ensure!(raw.len() <= 16 * 1024, "Unity legacy string bound");
    Ok(std::str::from_utf8(raw)
        .context("invalid Unity legacy UTF-8")?
        .to_owned())
}
pub(super) fn strings(r: &mut Reader<'_>, context: &str) -> Result<Vec<String>> {
    (0..rows(r, 4, context)?).map(|_| string(r)).collect()
}
pub(super) fn end(r: &Reader<'_>, record: &str) -> Result<()> {
    ensure!(
        r.remaining() == 0,
        "unexpected Unity legacy {record} tail: {} B",
        r.remaining()
    );
    Ok(())
}
pub(super) fn manager(main: &SerializedFile, class: i32) -> Result<Vec<u8>> {
    let mut found = main.objects.iter().filter(|o| o.class_id == class);
    let one = found
        .next()
        .with_context(|| format!("Unity legacy manager {class} missing"))?;
    ensure!(
        found.next().is_none(),
        "duplicate Unity legacy manager {class}"
    );
    ensure!(one.size <= 16 << 20, "Unity legacy manager {class} size");
    main.bytes(one)
}

// The original native BuildSettings transfers the vector first, followed by
// the release's one-byte flags, version and auth text, and optional class map.
fn build_scenes(main: &SerializedFile) -> Result<Vec<String>> {
    let b = manager(main, id::BUILD_SETTINGS)?;
    let mut r = Reader::new(&b);
    let paths = strings(&mut r, "BuildSettings.levels")?;
    ensure!(
        !paths.is_empty() && paths.iter().all(|p| !p.trim().is_empty()),
        "empty Unity legacy scene path"
    );
    let count = match main.unity_version.as_str() {
        "3.1.0f4" | UNITY_32 | UNITY_33 | UNITY_34 => 8,
        UNITY_35 => 10,
        UNITY_40 | UNITY_41 => 12,
        UNITY_42 | UNITY_43 | UNITY_45 => 14,
        UNITY_46 | UNITY_47 => 15,
        _ => 7,
    };
    ensure!(
        r.take(count)?.iter().all(|&flag| flag <= 1),
        "invalid Unity legacy BuildSettings flag"
    );
    align(&mut r)?;
    let _version = string(&mut r)?;
    bytes(&mut r)?;
    if win64_release(&main.unity_version) && main.unity_version != UNITY_34 {
        let count = rows(&mut r, 8, "BuildSettings map")?;
        r.take(count * 8)?;
    }
    end(&r, "BuildSettings")?;
    Ok(paths)
}

fn plain_dll(name: &str) -> bool {
    name.len() > 4
        && name.ends_with(".dll")
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control)
}

fn assembly_names(main: &SerializedFile) -> Result<Vec<String>> {
    let b = manager(main, 116)?;
    let mut r = Reader::new(&b);
    let n = rows(&mut r, 8, "MonoManager.m_Scripts")?;
    r.take(n * 8)?; // set<PPtr<MonoScript>>, narrow FileID + PathID
    let names = strings(&mut r, "MonoManager.m_AssemblyNames")?;
    end(&r, "MonoManager")?;
    ensure!(
        names.iter().all(|n| plain_dll(n)),
        "invalid Unity legacy Managed filename"
    );
    Ok(names)
}

fn identity(
    main: &SerializedFile,
    canvas: Option<[u32; 2]>,
) -> Result<(super::PlayerIdentity, [u32; 2])> {
    let b = manager(main, 129)?;
    let mut r = Reader::new(&b);
    if !exact_release(&main.unity_version) {
        flag(&mut r)?;
        align(&mut r)?;
        let fields = match main.unity_version.as_str() {
            UNITY_32 | UNITY_33 | UNITY_34 => 4,
            UNITY_46 | UNITY_47 => 6,
            _ => 5,
        };
        r.take(fields * 4)?;
    } else {
        bytes(&mut r)?;
        r.take(4 * 4)?;
        flag(&mut r)?;
        align(&mut r)?;
    }
    let company_name = string(&mut r)?;
    let product_name = string(&mut r)?;
    match main.unity_version.as_str() {
        UNITY_32 | UNITY_33 | UNITY_34 | UNITY_35 => {
            bytes(&mut r)?;
        }
        UNITY_40 | UNITY_41 | UNITY_42 | UNITY_43 | UNITY_45 | UNITY_46 | UNITY_47 => {
            r.pptr()?; // defaultCursor
            floats::<2>(&mut r)?; // cursorHotspot
        }
        _ => {}
    }
    let default = [r.u32()?, r.u32()?];
    // Later PlayerSettings fields are intentionally not decoded here.
    let dimensions = canvas.unwrap_or(default);
    ensure!(
        dimensions.iter().all(|n| (1..=16384).contains(n)),
        "invalid Unity legacy render dimensions"
    );
    Ok((
        super::PlayerIdentity {
            unity_version: main.unity_version.clone(),
            company_name,
            product_name,
        },
        dimensions,
    ))
}

/// Recognize the exact framework and standalone mainData bootstrap before
/// selecting this old Windows data layout in the launcher.
pub fn probe_unity3_win32(
    framework: Arc<dyn AssetReader>,
    main: Arc<dyn AssetReader>,
) -> Result<Option<[u32; 2]>> {
    probe(framework, main, false, false)
}

/// Recognize the original Windows standalone mainData layouts.
pub fn probe_unity3_standalone(
    framework: Arc<dyn AssetReader>,
    main: Arc<dyn AssetReader>,
) -> Result<Option<[u32; 2]>> {
    probe(framework, main, true, false)
}

/// Recognize the exact historical Windows standalone mainData layouts.
pub fn probe_historical_standalone(
    framework: Arc<dyn AssetReader>,
    main: Arc<dyn AssetReader>,
) -> Result<Option<[u32; 2]>> {
    probe(framework, main, true, true)
}

fn probe(
    framework: Arc<dyn AssetReader>,
    main: Arc<dyn AssetReader>,
    win64: bool,
    newer: bool,
) -> Result<Option<[u32; 2]>> {
    let mut format = [0; 4];
    if crate::read_exact(main.as_ref(), 8, &mut format).is_err() {
        return Ok(None);
    }
    let format = u32::from_be_bytes(format);
    if newer && matches!(format, 5 | 6) {
        return super::legacy12::probe(framework, main);
    }
    if format != 8 && !(win64 && format == 9) && !(newer && format == 15) {
        return Ok(None);
    }
    let main = SerializedFile::open(main)?;
    let early5 = legacy5::matches_main_data(&main, &main.unity_version);
    if (!early5 && !matches_main_data(&main, &main.unity_version))
        || (!win64 && main.platform != 5)
        || (!newer && main.unity_version.starts_with("4."))
    {
        return Ok(None);
    }
    let bytes = crysirror_resource::read_all(framework.as_ref(), 8 << 20)?;
    let Ok(managed) = crysirror_dotnet::clr::metadata::Assembly::parse(&bytes) else {
        return Ok(None);
    };
    if early5 {
        if !legacy5::original_assembly(&managed, &main.unity_version) {
            return Ok(None);
        }
        legacy5::build_scenes(&main)?;
        crate::player_init::assembly_names(&main, || unreachable!("Unity 5 uses a binary MonoManager"))?;
        return Ok(Some(legacy5::identity(&main, None)?.1));
    }
    if !original_main_data_assembly(&managed, &main.unity_version) {
        return Ok(None);
    }
    build_scenes(&main)?;
    assembly_names(&main)?;
    Ok(Some(identity(&main, None)?.1))
}

pub(super) fn prepare(
    config: &Config,
    storage: Arc<dyn ClientStorage>,
    cancel: &Cancellation,
) -> Result<Option<Prepared>> {
    let path = |name: &str| VfsPath::new(Mount::Asset, &format!("{}/{name}", config.data_dir));
    let source = match storage.open_asset(&path("mainData")?) {
        Ok(s) => s,
        Err(Error::NotFound) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    cancel.check()?;
    let mut fmt = [0u8; 4];
    crate::read_exact(source.as_ref(), 8, &mut fmt)?;
    let format = u32::from_be_bytes(fmt);
    if matches!(format, 5 | 6) {
        let file = SerializedFile::open(source)?;
        let player = super::legacy12::prepare(config, storage.as_ref(), cancel, &file)?;
        return finish(config, storage, cancel, player.vm, player.identity, player.canvas,
            player.scenes, vec![], false, player.aliases);
    }
    if !matches!(format, 8 | 9 | 15) {
        return Ok(None);
    }
    let main = SerializedFile::open(source).context("Unity mainData")?;
    // Early postsplit producers of format 9 can coexist with modern
    // globalgamemanagers. Only select named format-9 revisions.
    if (format == 9 && !win64_release(&main.unity_version))
        || (format == 15 && !legacy5::release(&main.unity_version))
    {
        return Ok(None);
    }
    let early5 = format == 15;
    ensure!(
        matches_main_data(&main, &main.unity_version)
            || legacy5::matches_main_data(&main, &main.unity_version),
        "unverified Unity format-{format} release {} on target platform {}",
        main.unity_version, main.platform
    );
    let (scenes, mut scripts, mut callbacks, (identity, canvas)) = if early5 {
        (
            legacy5::build_scenes(&main)?,
            crate::player_init::assembly_names(&main, || unreachable!("Unity 5 uses a binary MonoManager"))?,
            legacy5::callbacks(&main)?,
            legacy5::identity(&main, config.canvas)?,
        )
    } else {
        (build_scenes(&main)?, assembly_names(&main)?, Vec::new(), identity(&main, config.canvas)?)
    };
    callbacks.retain(|callback| {
        let filename = super::filename(&callback.assembly);
        filename == "UnityEngine.dll" || scripts.iter().any(|name| name.eq_ignore_ascii_case(&filename))
    });
    for assembly in ["mscorlib.dll", "System.dll", "System.Xml.dll"] {
        if !scripts.iter().any(|s| s.eq_ignore_ascii_case(assembly)) {
            scripts.push(assembly.into());
        }
    }
    let mut limits = ResourceLimits::default();
    limits.max_loaded_assemblies = Some(128);
    limits.max_metadata_bytes = Some(128 << 20);
    let (mut vm, _) = crate::managed_runtime::load_player_domain(
        &path("Managed")?,
        "UnityEngine.dll",
        &scripts,
        RuntimeConfig {
            max_steps: Some(1 << 62),
            ..Default::default()
        },
        limits,
        |path| {
            cancel.check()?;
            Ok(storage.open_asset(path)?)
        },
    )?;
    ensure!(
        super::original_main_data_engine(&vm, &main.unity_version).is_some(),
        "mainData does not identify its original UnityEngine module"
    );
    let corlib = vm
        .assemblies()
        .find(|(_, a)| a.name == "mscorlib")
        .map(|(id, _)| id)
        .context("original Unity mscorlib missing")?;
    vm.select_core_library_types(corlib, crate::native::CORLIB_IL_TYPES)?;
    finish(config, storage, cancel, vm, identity, canvas, scenes, callbacks, early5, Default::default())
}

#[allow(clippy::too_many_arguments)]
fn finish(config: &Config, storage: Arc<dyn ClientStorage>, cancel: &Cancellation,
    mut vm: crysirror_dotnet::clr::Runtime, identity: super::PlayerIdentity, canvas: [u32; 2],
    scenes: Vec<String>, callbacks: Vec<super::Callback>, early5: bool,
    script_aliases: std::collections::HashMap<String,String>,
) -> Result<Option<Prepared>> {
    crate::player_objects::install_legacy_constructor(&mut vm, &identity.unity_version)?;
    vm.set_game_network_interfaces(Vec::new())?;
    let mut log = Vec::new();
    let registry = if early5 {
        crate::native::trees::build(&*storage, &config.data_dir, &|| Ok(cancel.check()?), &mut log)?
    } else {
        TreeRegistry::default()
    };
    crate::player_prefs::install(
        &mut vm,
        storage.clone(),
        &identity.company_name,
        &identity.product_name,
    )?;
    let catalog = crate::player_paths::install(&mut vm, &config.data_dir, storage.clone());
    let setup = crate::native::session::Setup {
        host_font: None,
        script_aliases,
        catalog,
        storage,
        data_dir: config.data_dir.clone(),
        registry,
        build_scenes: scenes.clone(),
        unity_version: identity.unity_version.clone(),
        identity: crate::player_settings::ApplicationInfo {
            product: identity.product_name.clone(),
            company: identity.company_name.clone(),
            version: None,
            cloud_project: None,
            build_guid: None,
            pro_build: None,
        },
        canvas,
        log,
    };
    Ok(Some(Prepared {
        native: Some(setup),
        display: DisplayClears::default(),
        canvas,
        domain: vm.into_shared(),
        identity,
        scene: StartupScene {
            game_objects: vec![],
            behaviours: vec![],
        },
        build_scenes: scenes,
        callbacks,
    }))
}

/// The native class 147 transfer contains a string-to-PPtr32 map (not
/// the AssetBundle class 142 preload vector / AssetInfo records).
pub(crate) fn resources(main: &SerializedFile) -> Result<Vec<(String, PPtr)>> {
    if !main
        .objects
        .iter()
        .any(|o| o.class_id == id::RESOURCE_MANAGER)
    {
        return Ok(Vec::new());
    }
    let b = manager(main, id::RESOURCE_MANAGER)?;
    let mut r = Reader::new(&b);
    let names = (0..rows(&mut r, 12, "ResourceManager.m_Container")?)
        .map(|_| Ok((string(&mut r)?.to_ascii_lowercase(), r.pptr()?)))
        .collect::<Result<_>>()?;
    if win64_release(&main.unity_version) && main.unity_version != UNITY_34 {
        // The additional vector stores an object with its dependent PPtrs.
        // It needs a preload policy before a nonempty vector can be admitted.
        ensure!(
            rows(&mut r, 12, "ResourceManager.m_DependentAssets")? == 0,
            "Unity format-9 resource dependency preloading unsupported"
        );
    }
    end(&r, "ResourceManager")?;
    Ok(names)
}

pub(super) fn floats<const N: usize>(r: &mut Reader<'_>) -> Result<Value> {
    let tuple = r.f32s::<N>()?;
    ensure!(
        tuple.iter().all(|v| v.is_finite()),
        "nonfinite Unity legacy geometry"
    );
    Ok(Value::Floats(tuple.to_vec()))
}
fn scalar(r: &mut Reader<'_>) -> Result<Value> {
    let value = r.f32()?;
    ensure!(value.is_finite(), "nonfinite Unity legacy float");
    Ok(Value::Float(f64::from(value)))
}
pub(super) fn flag(r: &mut Reader<'_>) -> Result<Value> {
    let byte = r.u8()?;
    ensure!(byte <= 1, "invalid Unity legacy boolean");
    Ok(Value::Bool(byte == 1))
}

fn pairs(
    r: &mut Reader<'_>,
    unit: usize,
    label: &str,
    mut value: impl FnMut(&mut Reader<'_>) -> Result<Value>,
) -> Result<Value> {
    let n = rows(r, 4 + unit, label)?;
    let pairs = (0..n)
        .map(|_| {
            Ok(Value::Struct(Fields(vec![
                ("first".into(), Value::String(string(r)?)),
                ("second".into(), value(r)?),
            ])))
        })
        .collect::<Result<_>>()?;
    Ok(Value::Array(pairs))
}

fn property_sheet(r: &mut Reader<'_>) -> Result<Value> {
    let tex = pairs(r, 24, "TexEnv", |r| {
        Ok(Value::Struct(Fields(vec![
            ("m_Texture".into(), Value::PPtr(r.pptr()?)),
            ("m_Scale".into(), floats::<2>(r)?),
            ("m_Offset".into(), floats::<2>(r)?),
        ])))
    })?;
    let scalars = pairs(r, 4, "Float", scalar)?;
    let colors = pairs(r, 16, "Color", floats::<4>)?;
    Ok(Value::Struct(Fields(vec![
        ("m_TexEnvs".into(), tex),
        ("m_Floats".into(), scalars),
        ("m_Colors".into(), colors),
    ])))
}

fn shaderlab_name(script: &[u8]) -> Result<String> {
    let title = std::str::from_utf8(script)
        .context("invalid format-8 ShaderLab UTF-8")?
        .trim_start()
        .strip_prefix("Shader")
        .map(str::trim_start)
        .and_then(|s| s.strip_prefix('"'))
        .and_then(|s| s.split_once('"'))
        .map(|(name, _)| name)
        .context("missing format-8 ShaderLab name")?;
    ensure!(
        !title.is_empty() && title.len() <= 1024 && !title.chars().any(char::is_control),
        "invalid format-8 ShaderLab name"
    );
    Ok(title.to_owned())
}

fn mono_behaviour_fields(r: &mut Reader<'_>) -> Result<Vec<(&'static str, Value)>> {
    let owner = r.pptr()?;
    let enabled = flag(r)?;
    align(r)?;
    Ok(vec![
        ("m_GameObject", Value::PPtr(owner)),
        ("m_Enabled", enabled),
        ("m_Script", Value::PPtr(r.pptr()?)),
        ("m_Name", Value::String(string(r)?)),
    ])
}

pub(crate) fn attached_script_fields(data: &[u8]) -> Result<(Fields, &[u8])> {
    let mut r = Reader::new(data);
    let fields = mono_behaviour_fields(&mut r)?;
    let fields = Fields(fields.into_iter().map(|(name, value)| (name.into(), value)).collect());
    Ok((fields, &data[r.position()..]))
}

/// Decode only native field layouts proven in the exact Player templates, after
/// session admission. Managed tails require a schema-aware reader.
pub(crate) fn decode(class: i32, data: &[u8]) -> Result<Fields> {
    decode_scene_object(class, data, "")
}

pub(crate) fn decode_main_data_layout(class: i32, data: &[u8], release: &str) -> Result<Fields> {
    ensure!(
        matches!(
            class,
            id::GAME_OBJECT | id::TRANSFORM | id::MONO_BEHAVIOUR | id::CAMERA | id::MONO_SCRIPT | id::TEXT_ASSET | 81..=83
        ) || (class == id::MESH && rigid_mesh_release(release))
            || (matches!(release, UNITY_32 | UNITY_33)
                && matches!(class, id::MESH_FILTER | id::MESH_RENDERER | id::MATERIAL | id::MESH | 48)),
        "unsupported Unity {release} stripped native class {class}"
    );
    decode_scene_object(class, data, release)
}

fn decode_scene_object(class: i32, data: &[u8], release: &str) -> Result<Fields> {
    let mut r = Reader::new(data);
    if class == id::MESH {
        // The rendering and managed Mesh path validates the raw body exactly
        // once on demand. A resource listing needs only the leading name.
        return Ok(Fields(vec![(
            "m_Name".into(),
            Value::String(string(&mut r)?),
        )]));
    }
    let values: Vec<(&str, Value)> = match class {
        id::GAME_OBJECT => {
            let components = (0..rows(&mut r, 12, "GameObject.m_Component")?)
                .map(|_| {
                    let _class = r.i32()?;
                    Ok(Value::PPtr(r.pptr()?))
                })
                .collect::<Result<_>>()?;
            vec![
                ("m_Component", Value::Array(components)),
                ("m_Layer", Value::Int(i64::from(r.u32()?))),
                ("m_Name", Value::String(string(&mut r)?)),
                ("m_Tag", Value::Int(i64::from(r.u16()?))),
                ("m_IsActive", flag(&mut r)?),
            ]
        }
        id::TRANSFORM => {
            let values = vec![
                ("m_GameObject", Value::PPtr(r.pptr()?)),
                ("m_LocalRotation", floats::<4>(&mut r)?),
                ("m_LocalPosition", floats::<3>(&mut r)?),
                ("m_LocalScale", floats::<3>(&mut r)?),
            ];
            let children = (0..rows(&mut r, 8, "Transform.m_Children")?)
                .map(|_| Ok(Value::PPtr(r.pptr()?)))
                .collect::<Result<_>>()?;
            [
                values,
                vec![
                    ("m_Children", Value::Array(children)),
                    ("m_Father", Value::PPtr(r.pptr()?)),
                ],
            ]
            .concat()
        }
        id::MONO_BEHAVIOUR => mono_behaviour_fields(&mut r)?,
        id::CAMERA => {
            let mut values = vec![
                ("m_GameObject", Value::PPtr(r.pptr()?)),
                ("m_Enabled", flag(&mut r)?),
            ];
            align(&mut r)?;
            values.extend([
                ("m_ClearFlags", Value::Int(i64::from(r.u32()?))),
                ("m_BackGroundColor", floats::<4>(&mut r)?),
                ("m_NormalizedViewPortRect", floats::<4>(&mut r)?),
                ("near clip plane", scalar(&mut r)?),
                ("far clip plane", scalar(&mut r)?),
                ("field of view", scalar(&mut r)?),
                ("orthographic", flag(&mut r)?),
            ]);
            align(&mut r)?;
            values.extend([
                ("orthographic size", scalar(&mut r)?),
                ("m_Depth", scalar(&mut r)?),
                ("m_CullingMask", Value::Int(i64::from(r.u32()?))),
                ("m_RenderingPath", Value::Int(i64::from(r.i32()?))),
                ("m_TargetTexture", Value::PPtr(r.pptr()?)),
            ]);
            if matches!(release, UNITY_45 | UNITY_46 | UNITY_47) {
                values.push(("m_TargetDisplay", Value::Int(i64::from(r.i32()?))));
            }
            if win64_release(release) && release != UNITY_34 {
                values.push(("m_HDR", flag(&mut r)?));
            }
            if matches!(release, UNITY_43 | UNITY_45 | UNITY_46 | UNITY_47) {
                values.push(("m_OcclusionCulling", flag(&mut r)?));
            }
            if matches!(release, UNITY_45 | UNITY_46 | UNITY_47) {
                align(&mut r)?;
                values.extend([
                    ("m_StereoConvergence", scalar(&mut r)?),
                    ("m_StereoSeparation", scalar(&mut r)?),
                ]);
            }
            values
        }
        id::MONO_SCRIPT => {
            let name = string(&mut r)?;
            let order = if win64_release(release) {
                let order = r.i32()?;
                r.take(4)?; // properties word
                order
            } else {
                0
            };
            let values = vec![
                ("m_Name", Value::String(name)),
                ("m_ExecutionOrder", Value::Int(i64::from(order))),
                ("m_ClassName", Value::String(string(&mut r)?)),
                ("m_Namespace", Value::String(string(&mut r)?)),
                ("m_AssemblyName", Value::String(string(&mut r)?)),
            ];
            ensure!(r.u8()? == 0, "editor MonoScript in Unity Player");
            values
        }
        81 => audio::listener(&mut r)?,
        82 => audio::source(&mut r, release)?,
        83 if audio::stream_before_payload(release) => audio::clip_with_stream_mode(&mut r)?,
        83 => audio::clip(&mut r)?,
        id::MESH_FILTER => vec![
            ("m_GameObject", Value::PPtr(r.pptr()?)),
            ("m_Mesh", Value::PPtr(r.pptr()?)),
        ],
        id::MESH_RENDERER => {
            let mut fields = vec![
                ("m_GameObject", Value::PPtr(r.pptr()?)),
                ("m_Enabled", flag(&mut r)?),
                ("m_CastShadows", flag(&mut r)?),
                ("m_ReceiveShadows", flag(&mut r)?),
            ];
            let lightmap = r.u8()?;
            // This branch only projects the verified unlightmapped Renderer.
            ensure!(
                lightmap == 255,
                "Unity format-8 baked lightmaps unsupported"
            );
            let lightmap_rect = floats::<4>(&mut r)?;
            let n = rows(&mut r, 8, "Renderer.m_Materials")?;
            let materials = (0..n)
                .map(|_| Ok(Value::PPtr(r.pptr()?)))
                .collect::<Result<_>>()?;
            ensure!(
                r.u32()? == 0 && r.pptr()?.is_null(),
                "Unity format-8 static batching unsupported"
            );
            fields.extend([
                ("m_LightmapIndex", Value::Int(0xffff)),
                ("m_LightmapTilingOffset", lightmap_rect),
                ("m_Materials", Value::Array(materials)),
            ]);
            fields
        }
        id::MATERIAL => vec![
            ("m_Name", Value::String(string(&mut r)?)),
            ("m_Shader", Value::PPtr(r.pptr()?)),
            ("m_SavedProperties", property_sheet(&mut r)?),
        ],
        48 => {
            let original_asset_name = string(&mut r)?;
            let raw = bytes(&mut r)?;
            let name = shaderlab_name(raw)?;
            // Old Shader serializes the ShaderLab string rather than the
            // modern parsed shader object. Preserve the true public name.
            // Compiled programs within this text are not executed.
            let _path_name = string(&mut r)?;
            let mut fields = vec![
                ("m_Name", Value::String(original_asset_name)),
                ("m_Format8ShaderName", Value::String(name)),
            ];
            // All 70 shaders in the 3.2.0b3 stock file end at m_PathName.
            // Saved properties still belong to the corresponding Material.
            if !matches!(release, UNITY_32 | UNITY_33) {
                fields.push(("m_SavedProperties", property_sheet(&mut r)?));
            }
            fields
        }
        id::TEXT_ASSET => {
            let name = string(&mut r)?;
            let script = bytes(&mut r)?.to_vec();
            let file = string(&mut r)?;
            vec![
                ("m_Name", Value::String(name)),
                ("m_Script", Value::Bytes(script)),
                ("m_PathName", Value::String(file)),
            ]
        }
        _ => bail!("unsupported Unity format-8 Player native class {class}"),
    };
    end(&r, &format!("class {class} (including any managed fields)"))?;
    Ok(Fields(
        values.into_iter().map(|(n, v)| (n.into(), v)).collect(),
    ))
}

#[cfg(test)]
#[path = "player_legacy3_tests.rs"]
mod tests;
