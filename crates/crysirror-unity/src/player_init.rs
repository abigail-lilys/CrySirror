// SPDX-License-Identifier: MPL-2.0
//! RuntimeInitializeOnLoadManager and MonoManager data shipped in a Unity player.
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

use crate::{SerializedFile, reader::Reader};

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Callback {
    #[serde(rename = "assemblyName")]
    pub assembly: String,
    #[serde(rename = "nameSpace")]
    pub namespace: String,
    #[serde(rename = "className")]
    pub class: String,
    #[serde(rename = "methodName")]
    pub method: String,
    #[serde(rename = "loadTypes")]
    pub phase: i32,
}

// RuntimeInitializeLoadType enum values differ from the player startup sequence.
const PHASES: [i32; 5] = [4, 2, 3, 1, 0];

// These bounds apply to startup metadata, independently of scene/asset budgets.
const MAX_TABLE_ROWS: usize = 65_536;
const MAX_NAME_BYTES: usize = 16 * 1024;
const MAX_JSON_BYTES: usize = 4 << 20;
const MAX_CALLBACK_NAME_BYTES: usize = 8 << 20;

fn rows(r: &mut Reader<'_>, unit: usize) -> Result<usize> {
    let count = r.count(unit)?;
    ensure!(
        count <= MAX_TABLE_ROWS,
        "Unity startup table exceeds row budget"
    );
    Ok(count)
}

fn name<'a>(r: &mut Reader<'a>) -> Result<&'a str> {
    let bytes = r.bytes()?;
    ensure!(
        bytes.len() <= MAX_NAME_BYTES,
        "Unity startup name exceeds byte budget"
    );
    Ok(std::str::from_utf8(bytes).context("invalid UTF-8 in Unity startup name")?)
}

fn names<'a>(r: &mut Reader<'a>) -> Result<Vec<&'a str>> {
    (0..rows(r, 4)?).map(|_| name(r)).collect()
}

fn manager_bytes(managers: &SerializedFile, id: i32) -> Result<Vec<u8>> {
    let mut objects = managers.objects.iter().filter(|obj| obj.class_id == id);
    let obj = objects
        .next()
        .with_context(|| format!("missing Unity manager class {id}"))?;
    ensure!(
        objects.next().is_none(),
        "multiple Unity manager class {id} objects"
    );
    ensure!(
        obj.size <= 64 << 20,
        "Unity manager class {id} exceeds byte budget"
    );
    managers.bytes(obj)
}

pub fn assembly_names(
    managers: &SerializedFile,
    json: impl FnOnce() -> Result<Vec<u8>>,
) -> Result<Vec<String>> {
    let names = match managers.format {
        15 | 17 | 19..=21 => {
            let bytes = manager_bytes(managers, 116)?;
            let mut r = Reader::new(&bytes);
            let scripts = r.count(12)?;
            r.take(scripts * 12)?;
            let names: Vec<_> = names(&mut r)?.into_iter().map(str::to_owned).collect();
            // The Unity 5 layout ends immediately after the names. Later players
            // append a parallel type array, including slots whose name is empty.
            if !(managers.format <= 17 && managers.unity_version.starts_with("5.")) {
                let types = r.count(4)?;
                ensure!(
                    types == names.len(),
                    "MonoManager assembly name/type count mismatch"
                );
                r.take(types * 4)?;
            }
            ensure!(r.remaining() == 0, "unexpected MonoManager fields");
            names.into_iter().filter(|n| !n.is_empty()).collect()
        }
        22.. => {
            #[derive(Deserialize)]
            struct Assemblies {
                names: Vec<String>,
                types: Vec<i32>,
            }
            let bytes = json()?;
            ensure!(
                bytes.len() <= MAX_JSON_BYTES,
                "Unity assembly JSON exceeds byte budget"
            );
            let assemblies: Assemblies =
                serde_json::from_slice(&bytes).context("ScriptingAssemblies.json")?;
            ensure!(
                assemblies.names.len() <= MAX_TABLE_ROWS,
                "Unity assembly list exceeds row budget"
            );
            ensure!(
                assemblies.names.len() == assemblies.types.len(),
                "Unity assembly name/type count mismatch"
            );
            assemblies.names
        }
        format => bail!("unsupported Unity scripting assembly manager format {format}"),
    };
    for name in &names {
        ensure!(
            name.len() <= MAX_NAME_BYTES,
            "Unity assembly name exceeds byte budget"
        );
        ensure!(
            !name.is_empty()
                && name != "."
                && name != ".."
                && !name.contains(['/', '\\', ':', '\0']),
            "invalid Unity assembly filename {name:?}"
        );
    }
    Ok(names)
}

pub fn load(
    managers: &SerializedFile,
    json: impl FnOnce() -> Result<Vec<u8>>,
) -> Result<Vec<Callback>> {
    match managers.format {
        15 | 17 | 19..=21 => binary_callbacks(&manager_bytes(managers, 300)?, managers.format),
        22.. => json_callbacks(&json()?),
        format => bail!("unsupported Unity runtime initialization manager format {format}"),
    }
}

fn json_callbacks(bytes: &[u8]) -> Result<Vec<Callback>> {
    #[derive(Deserialize)]
    struct Manifest {
        root: Vec<Callback>,
    }
    ensure!(
        bytes.len() <= MAX_JSON_BYTES,
        "Unity initialization JSON exceeds byte budget"
    );
    let Manifest { mut root } =
        serde_json::from_slice(bytes).context("RuntimeInitializeOnLoads.json")?;
    ensure!(
        root.len() <= MAX_TABLE_ROWS,
        "Unity initialization list exceeds row budget"
    );
    for callback in &root {
        ensure!(
            [
                &callback.assembly,
                &callback.namespace,
                &callback.class,
                &callback.method
            ]
            .iter()
            .all(|name| name.len() <= MAX_NAME_BYTES),
            "Unity startup name exceeds byte budget"
        );
        ensure!(
            PHASES.contains(&callback.phase),
            "unknown Unity initialization phase {}",
            callback.phase
        );
        ensure!(
            !callback.assembly.is_empty()
                && !callback.class.is_empty()
                && !callback.method.is_empty(),
            "empty Unity initialization method identity"
        );
    }
    // Preserve the manifest order (including duplicate entries) within each stage.
    root.sort_by_key(|callback| PHASES.iter().position(|phase| *phase == callback.phase));
    Ok(root)
}

fn index(r: &mut Reader<'_>, len: usize, table: &str) -> Result<usize> {
    let raw = r.i32()?;
    let i = usize::try_from(raw).ok().filter(|i| *i < len);
    i.with_context(|| format!("Unity initialization {table} index {raw} outside {len} entries"))
}

fn binary_callbacks(bytes: &[u8], format: u32) -> Result<Vec<Callback>> {
    // Startup first stores before/after Unity callbacks, then before/after
    // game callbacks. 2019.1 adds the assembly and splash pairs. The
    // subsystem-registration pair first appears in the 2019.2 layout.
    let lists: &[i32] = match format {
        15 | 17 => &[1, 0, 1, 0],
        19 => &[1, 0, 1, 0, 2, 2, 3, 3],
        20 | 21 => &[1, 0, 1, 0, 2, 2, 3, 3, 4, 4],
        _ => bail!("unsupported Unity binary initialization table format {format}"),
    };
    binary_callback_lists(bytes, lists)
}

pub(crate) fn early_main_data_callbacks(managers: &SerializedFile) -> Result<Vec<Callback>> {
    // Unity 5.0 and 5.1 run their single pair after the first scene's Awake.
    binary_callback_lists(&manager_bytes(managers, 300)?, &[0, 0])
}

fn binary_callback_lists(bytes: &[u8], lists: &[i32]) -> Result<Vec<Callback>> {
    let mut r = Reader::new(bytes);
    struct ClassInfo<'a> {
        assembly: &'a str,
        namespace: &'a str,
        name: &'a str,
        first_method: i32,
        method_count: usize,
    }
    let assemblies = names(&mut r)?;
    let namespaces = names(&mut r)?;
    let nclasses = rows(&mut r, 24)?;
    let mut classes = Vec::with_capacity(nclasses);
    for _ in 0..nclasses {
        let assembly = assemblies[index(&mut r, assemblies.len(), "assembly")?];
        let namespace = namespaces[index(&mut r, namespaces.len(), "namespace")?];
        let class = name(&mut r)?;
        let method_count =
            usize::try_from(r.i32()?).context("negative Unity class method count")?;
        let first_method = r.i32()?;
        r.bool()?;
        r.align()?;
        classes.push(ClassInfo {
            assembly,
            namespace,
            name: class,
            first_method,
            method_count,
        });
    }
    let nmethods = rows(&mut r, 12)?;
    // The class ranges in m_ClassInfos address the contiguous m_ClassMethodInfos table.
    let count = classes
        .iter()
        .try_fold(0usize, |sum, c| sum.checked_add(c.method_count));
    ensure!(
        count == Some(nmethods),
        "Unity class method ranges disagree with method count"
    );
    let mut methods = Vec::with_capacity(nmethods);
    for i in 0..nmethods {
        let class = &classes[index(&mut r, classes.len(), "class")?];
        let first = usize::try_from(class.first_method).context("negative Unity first method")?;
        ensure!(
            i.checked_sub(first).is_some_and(|j| j < class.method_count),
            "Unity method outside declaring class range"
        );
        let method = name(&mut r)?;
        r.i32()?; // m_OrderNumber; the generated execution lists already specify order.
        methods.push((class, method));
    }
    let mut by_phase: [Vec<Callback>; 5] = Default::default();
    let mut rows_left = MAX_TABLE_ROWS;
    let mut name_bytes_left = MAX_CALLBACK_NAME_BYTES;
    for &phase in lists {
        let count = r.count(4)?;
        rows_left = rows_left
            .checked_sub(count)
            .context("Unity callbacks exceed row budget")?;
        for _ in 0..count {
            let idx = index(&mut r, methods.len(), "execution method")?;
            let (class, method) = methods[idx];
            let name_bytes =
                class.assembly.len() + class.namespace.len() + class.name.len() + method.len();
            name_bytes_left = name_bytes_left
                .checked_sub(name_bytes)
                .context("expanded Unity callback names exceed byte budget")?;
            by_phase[phase as usize].push(Callback {
                assembly: class.assembly.to_owned(),
                namespace: class.namespace.to_owned(),
                class: class.name.to_owned(),
                method: method.to_owned(),
                phase,
            });
        }
    }
    ensure!(
        r.remaining() == 0,
        "unexpected runtime initialization manager fields"
    );
    Ok(PHASES
        .into_iter()
        .flat_map(|phase| std::mem::take(&mut by_phase[phase as usize]))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::service::MemoryAssetReader;
    use std::{fs, path::PathBuf, sync::Arc};

    #[test]
    fn json_keeps_declared_order_and_duplicates_within_phase() -> Result<()> {
        let rows: Vec<_> = [("After", 0), ("Before", 1), ("Sub", 4), ("Loaded", 2), ("Splash", 3), ("Before", 1)]
            .into_iter().map(|(method, phase)| serde_json::json!({
                "assemblyName":"Lib", "nameSpace":"", "className":"Init", "methodName":method, "loadTypes":phase
            })).collect();
        let bytes = serde_json::to_vec(&serde_json::json!({"root":rows}))?;
        let result = json_callbacks(&bytes)?;
        assert_eq!(
            result.iter().map(|m| m.method.as_str()).collect::<Vec<_>>(),
            ["Sub", "Loaded", "Splash", "Before", "Before", "After"]
        );
        Ok(())
    }

    #[test]
    fn execution_order_requires_a_declared_method() {
        // Four empty lookup tables, then the first execution list references method 0.
        let bytes: Vec<_> = [0_i32, 0, 0, 0, 1, 0, 0, 0, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        let error = binary_callbacks(&bytes, 17).unwrap_err().to_string();
        assert!(error.contains("execution method index 0 outside 0 entries"));
    }

    #[test]
    fn binary_startup_2019_requires_the_release_phase_table() -> Result<()> {
        // Four empty lookup tables followed by the empty callback lists.
        let format19 = [0; (4 + 8) * 4];
        let format20 = [0; (4 + 10) * 4];
        assert!(binary_callbacks(&format19, 19)?.is_empty());
        assert!(binary_callbacks(&format20, 20)?.is_empty());
        assert!(binary_callbacks(&format19, 20).is_err());
        assert!(binary_callbacks(&format20, 19).is_err());
        Ok(())
    }

    #[test]
    fn repeated_rows_cannot_expand_one_name_without_bound() {
        fn int(bytes: &mut Vec<u8>, n: i32) {
            bytes.extend(n.to_le_bytes());
        }
        fn string(bytes: &mut Vec<u8>, s: &str) {
            int(bytes, s.len() as i32);
            bytes.extend(s.as_bytes());
            bytes.resize(bytes.len().next_multiple_of(4), 0);
        }
        let mut bytes = Vec::new();
        int(&mut bytes, 1);
        string(&mut bytes, &"A".repeat(MAX_NAME_BYTES));
        int(&mut bytes, 1);
        string(&mut bytes, "");
        int(&mut bytes, 1); // Class 0, assembly 0, namespace 0.
        int(&mut bytes, 0);
        int(&mut bytes, 0);
        string(&mut bytes, "MyClass");
        int(&mut bytes, 1); // One method, starting at method 0.
        int(&mut bytes, 0);
        int(&mut bytes, 0); // m_IsUnityClass and padding.
        int(&mut bytes, 1);
        int(&mut bytes, 0);
        string(&mut bytes, "Init");
        int(&mut bytes, 0); // m_OrderNumber.
        let count = MAX_CALLBACK_NAME_BYTES / MAX_NAME_BYTES + 1;
        int(&mut bytes, count as i32);
        bytes.resize(bytes.len() + count * 4 + 12, 0);
        assert!(
            binary_callbacks(&bytes, 17)
                .unwrap_err()
                .to_string()
                .contains("expanded Unity callback names exceed byte budget")
        );
    }

    #[test]
    #[ignore = "set UNITY_DATA to one of the installed player sample Data directories"]
    fn installed_startup_managers() -> Result<()> {
        let data = PathBuf::from(std::env::var("UNITY_DATA")?);
        let managers = SerializedFile::open(Arc::new(MemoryAssetReader(
            fs::read(data.join("globalgamemanagers"))?.into(),
        )))?;
        let assemblies = assembly_names(&managers, || {
            Ok(fs::read(data.join("ScriptingAssemblies.json"))?)
        })?;
        let callbacks = load(&managers, || {
            Ok(fs::read(data.join("RuntimeInitializeOnLoads.json"))?)
        })?;
        let (count, stages, first) = match data.file_name().and_then(|name| name.to_str()) {
            Some("Koikatu_Data" | "CharaStudio_Data") => (18, [0, 0, 0, 3, 0], "UnityAdsEditor"),
            Some("EmotionCreators_Data") => (75, [0, 0, 0, 15, 1], "UnityAdsEditor"),
            Some("AI-Syoujyo_Data" | "StudioNEOV2_Data") => (88, [0, 0, 0, 6, 4], "UnityAdsEditor"),
            Some("KoikatsuSunshine_Data") => (112, [0, 1, 1, 9, 6], "BurstRuntime"),
            Some("RoomGirl_Data") => (124, [0, 2, 1, 16, 9], "xxHash3"),
            _ => bail!("unknown installed test fixture"),
        };
        assert_eq!(assemblies.len(), count);
        assert_eq!(callbacks.first().map(|m| m.class.as_str()), Some(first));
        assert_eq!(
            callbacks.iter().map(|m| m.phase).collect::<Vec<_>>(),
            PHASES
                .into_iter()
                .zip(stages)
                .flat_map(|(p, n)| std::iter::repeat_n(p, n))
                .collect::<Vec<_>>()
        );
        // Build-generated callback manifests can retain editor/stripped assemblies.
        let mut absent: Vec<_> = callbacks
            .iter()
            .map(|cb| cb.assembly.as_str())
            .filter(|name| !assemblies.contains(&format!("{name}.dll")))
            .collect();
        absent.sort_unstable();
        absent.dedup();
        let expected: &[&str] = match managers.format {
            17 => &["UnityEditor.Advertisements"],
            21 => &[],
            22 => &[
                "Sirenix.Serialization",
                "Sirenix.Utilities",
                "Sirenix.Utilities.Editor",
            ],
            _ => unreachable!(),
        };
        assert_eq!(absent, expected);
        Ok(())
    }
}
