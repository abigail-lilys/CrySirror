// SPDX-License-Identifier: MPL-2.0
//! Original Win64 Unity 5.0–5.2 `mainData` startup records. These
//! templates still embed the first build scene alongside the managers.

use super::{PlayerIdentity, legacy3};
use crate::{Reader, SerializedFile, class_id};
use anyhow::{Result, ensure};
use crysirror_dotnet::clr::{Runtime, metadata::Assembly};

const UNITY_50: &str = "5.0.4f1";
const UNITY_51: &str = "5.1.5f1";
const UNITY_52: &str = "5.2.5f1";
const UNITY_53: &str = "5.3.8f2";
const UNITY_54: &str = "5.4.6f3";
const UNITY_55: &str = "5.5.6f1";
const UNITY_562: &str = "5.6.2f1";
const UNITY_567: &str = "5.6.7f1";

pub(crate) fn release(version: &str) -> bool {
    matches!(version, UNITY_50 | UNITY_51 | UNITY_52)
}

pub(super) fn original_assembly(assembly: &Assembly, version: &str) -> bool {
    release(version) && matches_original_module(assembly, version)
}

fn matches_original_module(assembly: &Assembly, version: &str) -> bool {
    let mvid = match version {
        UNITY_50 => [0xd0, 0xfb, 0x40, 0xeb, 0xbd, 0xed, 0xfd, 0x43, 0xa4, 0x21, 0x84, 0xba, 0x1f, 0x98, 0x87, 0xd2],
        UNITY_51 => [0x81, 0xd2, 0x27, 0x31, 0x91, 0xdb, 0xa8, 0x4f, 0xae, 0xe8, 0x6d, 0x63, 0xa9, 0x33, 0x19, 0xee],
        UNITY_52 => [0xcc, 0xe1, 0x1e, 0x92, 0xeb, 0xec, 0x77, 0x44, 0x85, 0xd8, 0x69, 0xa3, 0xe0, 0xa5, 0x9e, 0xc8],
        UNITY_53 => [0xc4, 0x35, 0xda, 0xfb, 0x53, 0xd0, 0x3b, 0x43, 0x9a, 0x4c, 0xd0, 0x54, 0xd5, 0xa8, 0x1e, 0xeb],
        UNITY_54 => [0xcb, 0x1a, 0x9b, 0xa9, 0xa3, 0xce, 0xdd, 0x4c, 0x8f, 0xe1, 0x79, 0xfa, 0x5c, 0x18, 0xc2, 0x41],
        UNITY_55 => [0xd2, 0xa1, 0x61, 0x50, 0xff, 0x0e, 0xa6, 0x40, 0xbe, 0x16, 0xa6, 0xc1, 0x75, 0x23, 0xd8, 0x09],
        UNITY_562 => [0x11, 0x44, 0x85, 0xe5, 0xf0, 0x3c, 0x04, 0x4d, 0x8d, 0xa5, 0x31, 0x80, 0xf0, 0x32, 0x97, 0xfe],
        UNITY_567 => [0x22, 0x46, 0xf9, 0x70, 0xee, 0xf0, 0xe4, 0x40, 0xba, 0x11, 0xdc, 0x12, 0x8c, 0x0b, 0xe4, 0xa6],
        _ => return false,
    };
    assembly.name == "UnityEngine" && assembly.module_version_id == mvid
}

pub(crate) fn original_engine(vm: &Runtime, version: &str) -> Option<usize> {
    vm.assemblies().find_map(|(id, assembly)| original_assembly(assembly, version).then_some(id))
}

#[derive(Clone, Copy)]
pub(crate) struct StockMeshProfile {
    pub module: usize,
    pub format: u32,
    pub writer: &'static str,
}

/// Match the original Win64 module and its separate built-in resource writer.
pub(crate) fn original_stock_mesh_engine(vm: &Runtime, version: &str) -> Option<StockMeshProfile> {
    let (format, writer) = match version {
        UNITY_50 => (15, "5.0.1p3"),
        UNITY_51 => (15, "5.1.0b5"),
        UNITY_52 => (15, "5.2.1p3"),
        UNITY_53 => (15, "5.3.7f1"),
        UNITY_54 => (15, "5.4.4p1"),
        UNITY_55 => (17, "5.5.0p3"),
        UNITY_562 => (17, "5.6.1p1"),
        UNITY_567 => (17, "5.6.4p1"),
        _ => return None,
    };
    vm.assemblies().find_map(|(module, assembly)| {
        matches_original_module(assembly, version).then_some(StockMeshProfile { module, format, writer })
    })
}

pub(crate) fn original_windows_mono56(vm: &Runtime, version: &str) -> bool {
    matches!(version, UNITY_562 | UNITY_567)
        && vm.assemblies().any(|(_, assembly)| matches_original_module(assembly, version))
}

pub(crate) fn matches_main_data(file: &SerializedFile, version: &str) -> bool {
    release(version) && file.unity_version == version && !file.big_endian
        && (file.format, file.platform) == (15, 19)
}

pub(super) fn callbacks(main: &SerializedFile) -> Result<Vec<crate::player_init::Callback>> {
    match main.unity_version.as_str() {
        UNITY_50 | UNITY_51 => crate::player_init::early_main_data_callbacks(main),
        UNITY_52 => crate::player_init::load(main, || unreachable!("Unity 5 uses a binary initialization manager")),
        _ => anyhow::bail!("unverified Unity 5 initialization manager"),
    }
}

pub(super) fn build_scenes(main: &SerializedFile) -> Result<Vec<String>> {
    Ok(build_settings(&legacy3::manager(main, class_id::BUILD_SETTINGS)?, &main.unity_version)?.0)
}

// Display_CUSTOM_MultiDisplayLicenseImpl in the 5.0/5.1/5.2 Win64 players
// (328e10 / 33b110 / 349220) reads GetBuildSettings()+0xe6. The transfer
// order is d8,d9,dc..e3,da,db,e4..e7. Read only validated player data.
pub(crate) fn multi_display(main: &SerializedFile, version: &str) -> Result<bool> {
    ensure!(matches_main_data(main, version), "incompatible Unity 5 BuildSettings");
    Ok(build_settings(&legacy3::manager(main, class_id::BUILD_SETTINGS)?, version)?.1)
}

fn build_settings(bytes_in: &[u8], version: &str) -> Result<(Vec<String>, bool)> {
    use legacy3::{align, bytes, end, rows, string, strings};
    let mut r = Reader::new(bytes_in);
    let scenes = strings(&mut r, "BuildSettings.scenes")?;
    ensure!(!scenes.is_empty() && scenes.iter().all(|path| !path.trim().is_empty()),
        "empty Unity 5 build scene path");
    strings(&mut r, "BuildSettings.preloadedPlugins")?;
    let flags = r.take(16)?;
    ensure!(flags.iter().all(|&value| value <= 1), "invalid Unity 5 BuildSettings flag");
    align(&mut r)?;
    string(&mut r)?; // m_Version
    bytes(&mut r)?; // opaque build metadata
    let classes = rows(&mut r, 20, "BuildSettings.runtimeClassHashes")?;
    r.take(classes * 20)?;
    let scripts = rows(&mut r, 32, "BuildSettings.scriptHashes")?;
    r.take(scripts * 32)?;
    if matches!(version, UNITY_51 | UNITY_52) {
        let apis = rows(&mut r, 4, "BuildSettings.m_GraphicsAPIs")?;
        r.take(apis * 4)?;
    }
    end(&r, "Unity 5 BuildSettings")?;
    Ok((scenes, flags[14] != 0))
}

#[test]
fn original_build_settings_flag_order_and_validation() {
    for version in [UNITY_50, UNITY_51, UNITY_52] {
        let mut data = [1u32.to_le_bytes(), 4u32.to_le_bytes(), *b"test", 0u32.to_le_bytes()].concat();
        let offset = data.len();
        data.resize(offset + 16 + if version == UNITY_50 { 16 } else { 20 }, 0);
        data[offset + 13] = 1;
        data[offset + 15] = 1;
        assert_eq!(build_settings(&data, version).unwrap(), (vec!["test".to_string()], false));
        data[offset + 14] = 1;
        assert!(build_settings(&data, version).unwrap().1);
        assert!(build_settings(&data[..data.len()-1], version).is_err());
        data[offset + 14] = 2;
        assert!(build_settings(&data, version).is_err());
    }
}

pub(super) fn identity(main: &SerializedFile, canvas: Option<[u32; 2]>) -> Result<(PlayerIdentity, [u32; 2])> {
    use legacy3::{align, flag, floats, manager, string};
    let bytes = manager(main, 129)?;
    let mut r = Reader::new(&bytes);
    flag(&mut r)?; // AndroidProfiler
    align(&mut r)?;
    match main.unity_version.as_str() {
        UNITY_50 => { r.take(24)?; }
        UNITY_51 => { r.take(16)?; }
        UNITY_52 => {
            r.take(12)?;
            flag(&mut r)?; // useOnDemandResources
            align(&mut r)?;
            r.i32()?; // accelerometerFrequency
        }
        _ => anyhow::bail!("unverified Unity 5 PlayerSettings layout"),
    }
    let company_name = string(&mut r)?;
    let product_name = string(&mut r)?;
    if main.unity_version == UNITY_50 {
        string(&mut r)?; // cloudProjectId
    }
    r.pptr64()?; // defaultCursor
    floats::<2>(&mut r)?; // cursorHotspot
    flag(&mut r)?; // m_ShowUnitySplashScreen
    align(&mut r)?;
    let dimensions = canvas.unwrap_or([r.u32()?, r.u32()?]);
    ensure!(dimensions.iter().all(|n| (1..=16384).contains(n)), "invalid Unity 5 render dimensions");
    Ok((PlayerIdentity { unity_version: main.unity_version.clone(), company_name, product_name }, dimensions))
}

pub(crate) fn resources(main: &SerializedFile) -> Result<Vec<(String, crate::PPtr)>> {
    use legacy3::{end, manager, rows, string};
    if !main.objects.iter().any(|row| row.class_id == class_id::RESOURCE_MANAGER) {
        return Ok(Vec::new());
    }
    let bytes = manager(main, class_id::RESOURCE_MANAGER)?;
    let mut r = Reader::new(&bytes);
    let names = (0..rows(&mut r, 16, "ResourceManager.m_Container")?)
        .map(|_| Ok((string(&mut r)?.to_ascii_lowercase(), r.pptr64()?)))
        .collect::<Result<_>>()?;
    ensure!(rows(&mut r, 16, "ResourceManager.m_DependentAssets")? == 0,
        "Unity 5 mainData resource dependency preloading unsupported");
    end(&r, "Unity 5 ResourceManager")?;
    Ok(names)
}
