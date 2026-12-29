// SPDX-License-Identifier: MPL-2.0
//! Pre-versioned standalone files carry their own field trees. The matching
//! monolithic engine module identifies the API and the scene file generation.
use super::{Config, PlayerIdentity};
use crate::{
    SerializedFile,
    managed::{Fields, Value},
};
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
    service::{AssetReader, ClientStorage},
};
use crysirror_dotnet::clr::{ResourceLimits, Runtime, RuntimeConfig, metadata::Assembly};
use crysirror_tasks::Cancellation;
use std::{collections::HashMap, sync::Arc};

pub(crate) fn version(a: &Assembly) -> Option<&'static str> {
    if a.name != "UnityEngine" {
        return None;
    }
    Some(match u128::from_be_bytes(a.module_version_id) {
        0x7234f1367c7412499e7435194f27f078 => "1.2.2",
        0xc91aa3b32dfe9a49a882bf61486371ca => "1.6.1",
        0xf183b7181816bf4cb4dc5d148b654cf3 => "1.6.2",
        0xe4ef0a9459213b4aace02edfd7e282ab => "2.0.0",
        0xcb3f327767335d4cb34df29169e8e9e0 => "2.1.0",
        0x327d9a67c5c8ec46a668badaeb2b9a78 => "2.5.1",
        0xe7bf206292011a45824f0cdf37d20a0e => "2.6.1",
        _ => return None,
    })
}

pub(crate) fn matches(file: &SerializedFile, release: &str) -> bool {
    matches!(
        (file.format, release),
        (5, "1.2.2" | "1.6.1" | "1.6.2") | (6, "2.0.0" | "2.1.0" | "2.5.1" | "2.6.1")
    )
}

fn manager(main: &SerializedFile, class: i32) -> Result<Fields> {
    let mut rows = main.objects.iter().filter(|o| o.class_id == class);
    let info = rows
        .next()
        .with_context(|| format!("missing Unity manager {class}"))?;
    ensure!(rows.next().is_none(), "duplicate Unity manager {class}");
    main.decode(info)
        .with_context(|| format!("Unity manager {class}"))
}

fn strings(fields: &Fields, key: &str) -> Result<Vec<String>> {
    let a = fields
        .array(key)
        .with_context(|| format!("missing Unity {key}"))?;
    ensure!(a.len() <= 65536, "oversize Unity {key}");
    a.iter()
        .map(|v| match v {
            Value::String(s) if !s.is_empty() => Ok(s.clone()),
            _ => anyhow::bail!("bad string in Unity {key}"),
        })
        .collect()
}

pub(crate) fn resources(main: &SerializedFile) -> Result<Vec<(String, crate::PPtr)>> {
    if !main.objects.iter().any(|o| o.class_id == 147) {
        return Ok(vec![]);
    }
    let f = manager(main, 147)?;
    f.array("m_Container")
        .context("legacy resource map")?
        .iter()
        .map(|v| {
            let Value::Struct(row) = v else {
                anyhow::bail!("invalid legacy resource entry")
            };
            Ok((
                row.string("first")
                    .context("resource name")?
                    .to_ascii_lowercase(),
                row.pptr("second").context("resource reference")?,
            ))
        })
        .collect()
}

struct Header {
    scenes: Vec<String>,
    identity: PlayerIdentity,
    canvas: [u32; 2],
    scripts: Vec<(String, String)>,
}
fn header(main: &SerializedFile, release: &str, override_size: Option<[u32; 2]>) -> Result<Header> {
    ensure!(
        matches(main, release),
        "Unity scene format and engine generation differ"
    );
    let app = manager(main, 129)?;
    let size = |key| {
        app.int(key)
            .filter(|n| (1..=16384).contains(n))
            .map(|n| n as u32)
            .with_context(|| format!("invalid {key}"))
    };
    let canvas = match override_size {
        None => [size("defaultScreenWidth")?, size("defaultScreenHeight")?],
        Some(d) => {
            ensure!(
                d.iter().all(|n| (1..=16384).contains(n)),
                "invalid Unity canvas"
            );
            d
        }
    };
    let identity = PlayerIdentity {
        company_name: app
            .string("companyName")
            .context("Unity companyName")?
            .into(),
        product_name: app
            .string("productName")
            .context("Unity productName")?
            .into(),
        unity_version: release.into(),
    };
    let scenes = strings(&manager(main, 141)?, "levels")?;
    ensure!(!scenes.is_empty(), "empty Unity build");
    let mono = manager(main, 116)?;
    ensure!(
        mono.bool("m_HasCompileErrors") != Some(true),
        "Unity scripts have compilation errors"
    );
    let names = strings(&mono, "m_AssemblyNames")?;
    ensure!(names.len() <= 128, "too many legacy script modules");
    let identifiers = if mono.array("m_AssemblyIdentifiers").is_some() {
        strings(&mono, "m_AssemblyIdentifiers")?
    } else {
        names.clone()
    };
    ensure!(
        names.len() == identifiers.len(),
        "mismatched Unity script identifiers"
    );
    let mut scripts = Vec::new();
    for (filename, key) in names.into_iter().zip(identifiers) {
        // Some builds retain absolute editor paths and unbuilt language
        // slots in the manager. They are never valid player storage paths.
        if filename.contains(['/', '\\', ':']) || filename.contains(" - Editor") {
            continue;
        }
        ensure!(
            filename.ends_with(".dll")
                && filename.len() > 4
                && !filename.chars().any(char::is_control),
            "invalid script filename"
        );
        scripts.push((filename, key));
    }
    Ok(Header {
        canvas,
        identity,
        scenes,
        scripts,
    })
}

pub(super) fn probe(
    framework: Arc<dyn AssetReader>,
    main: Arc<dyn AssetReader>,
) -> Result<Option<[u32; 2]>> {
    let bytes = crysirror_resource::read_all(framework.as_ref(), 8 << 20)?;
    let Ok(a) = Assembly::parse(&bytes) else {
        return Ok(None);
    };
    let Some(release) = version(&a) else {
        return Ok(None);
    };
    let file = SerializedFile::open(main)?;
    if !matches(&file, release) {
        return Ok(None);
    }
    Ok(Some(header(&file, release, None)?.canvas))
}

pub(super) struct Player {
    pub vm: Runtime,
    pub scenes: Vec<String>,
    pub identity: PlayerIdentity,
    pub canvas: [u32; 2],
    pub aliases: HashMap<String, String>,
}
pub(super) fn prepare(
    config: &Config,
    storage: &dyn ClientStorage,
    cancel: &Cancellation,
    main: &SerializedFile,
) -> Result<Player> {
    let dir = &config.data_dir;
    let mac = dir.strip_suffix("/Data");
    let framework = match mac {
        Some(contents) => format!("{contents}/Resources/UnityEngine.dll"),
        None => format!("{dir}/Managed/UnityEngine.dll"),
    };
    let mut vm = Runtime::with_game_config(RuntimeConfig {
        max_steps: Some(1 << 62),
        ..Default::default()
    });
    let mut limits = ResourceLimits::default();
    limits.max_loaded_assemblies = Some(128);
    limits.max_metadata_bytes = Some(128 << 20);
    vm.set_resource_limits(limits)?;
    let mut budget = 128u64 << 20;
    let mut load = |vm: &mut Runtime, file: Arc<dyn AssetReader>| -> Result<usize> {
        cancel.check()?;
        let data =
            crysirror_resource::io::read_all_checked(file.as_ref(), budget.min(64 << 20), &|| {
                cancel.check()
            })?;
        budget -= data.len() as u64;
        Ok(vm.load_assembly(&data)?)
    };
    let id = load(
        &mut vm,
        storage.open_asset(&VfsPath::new(Mount::Asset, &framework)?)?,
    )?;
    let release = version(vm.assembly(id)?).context("unknown pre-versioned Unity framework")?;
    let Header {
        identity,
        canvas,
        scenes,
        scripts,
    } = header(main, release, config.canvas)?;
    let mut aliases = HashMap::new();
    // Early Mono writes a manifest name independent of the file name.
    // Resolve references by that identity, while MonoScripts use the
    // parallel MonoManager identifier and filename arrays.
    for (filename, key) in scripts {
        let folder = if mac.is_some() {
            dir.clone()
        } else {
            format!("{dir}/Managed")
        };
        let path = VfsPath::new(Mount::Asset, &format!("{folder}/{filename}"))?;
        let reader = match storage.open_asset(&path) {
            Err(Error::NotFound) => continue,
            other => other?,
        };
        let module = load(&mut vm, reader).with_context(|| format!("load {filename}"))?;
        let name = &vm.assembly(module)?.name;
        for alias in [key, filename] {
            if let Some(old) = aliases.insert(alias, name.clone()) {
                ensure!(&old == name, "conflicting legacy assembly identifiers");
            }
        }
    }
    Ok(Player {
        vm,
        identity,
        canvas,
        scenes,
        aliases,
    })
}
