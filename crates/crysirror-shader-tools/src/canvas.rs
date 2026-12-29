// SPDX-License-Identifier: MPL-2.0
//! Feed GLSL ES pairs into the same native cookers as renderer captures.
use super::programs::Sources;
use anyhow::{Context, Result, ensure};
use crysirror_shaders::{glsl_program, kzgpu};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

#[derive(Default)]
struct CanvasSources {
    stages: Sources,
    // Keep a matching vertex stage for GXM patcher validation after deduplication.
    vertex_for_fragment: BTreeMap<String, String>,
}

fn pair(out: &mut CanvasSources, vs: &str, fs: &str, dynamic: bool) -> Result<()> {
    let program = glsl_program::translate_console(vs, fs)?;
    let program = if dynamic {
        glsl_program::translate_console_variant(vs, fs)?.0
    } else {
        program
    };
    let key = |s: &str| blake3::hash(s.as_bytes()).to_hex()[..32].to_owned();
    out.vertex_for_fragment
        .entry(key(&program.fragment_wgsl))
        .or_insert_with(|| key(&program.vertex_wgsl));
    for (source, stage, tag) in [
        (program.vertex_wgsl, naga::ShaderStage::Vertex, "vertex"),
        (
            program.fragment_wgsl,
            naga::ShaderStage::Fragment,
            "fragment",
        ),
    ] {
        let module = naga::front::wgsl::parse_str(&source)
            .map_err(|e| anyhow::anyhow!("{}", e.emit_to_string(&source)))?;
        let [ep] = module.entry_points.as_slice() else {
            anyhow::bail!("expected one Canvas {tag} entry")
        };
        ensure!(ep.stage == stage, "wrong Canvas stage for {tag}");
        out.stages.add(source, &format!("{tag} {}", ep.name))?;
    }
    Ok(())
}

fn sources(dirs: &[String]) -> Result<CanvasSources> {
    let mut out = CanvasSources::default();
    for (name, vs, fs) in kzgpu::PROGRAMS {
        pair(&mut out, vs, fs, false).with_context(|| format!("kzgpu {name}"))?;
    }
    for dir in dirs {
        let mut pairs = BTreeMap::new();
        for file in fs::read_dir(dir)? {
            let file = file?;
            let name = file.file_name();
            let name = name.to_str().context("non-UTF8 shader name")?;
            let name = name.strip_suffix(".glsl").unwrap_or(name);
            let (id, index) = if let Some(id) = name.strip_suffix(".vert") {
                (id, 0)
            } else if let Some(id) = name.strip_suffix(".frag") {
                (id, 1)
            } else {
                continue;
            };
            ensure!(
                !id.is_empty() && file.file_type()?.is_file() && file.metadata()?.len() <= 4 << 20,
                "invalid Canvas stage {name}"
            );
            let slot = &mut pairs.entry(id.to_owned()).or_insert([None, None])[index];
            ensure!(
                slot.replace(file.path()).is_none(),
                "duplicate stage {name}"
            );
        }
        ensure!(!pairs.is_empty(), "no Canvas pairs in {dir}");
        for (id, files) in pairs {
            let [Some(vs), Some(fs)] = files else {
                anyhow::bail!("missing Canvas stage for {dir}/{id}")
            };
            pair(
                &mut out,
                &fs::read_to_string(vs)?,
                &fs::read_to_string(fs)?,
                id.ends_with(".dynamic"),
            )
            .with_context(|| format!("Canvas {dir}/{id}"))?;
        }
    }
    Ok(out)
}

pub fn capture(args: Vec<String>) -> Result<()> {
    let (dir, dirs) = args
        .split_first()
        .context("usage: canvas-glsl CAPTURE [GLSL_DIR ...]")?;
    let mut stages = sources(dirs)?.stages;
    // Include transition variants that short captures may never exercise.
    stages.add(
        crysirror_shaders::wgsl::COMPOSITE.into(),
        "vertex vs_main\nfragment fs_main",
    )?;
    let dir = Path::new(dir);
    fs::create_dir_all(dir)?;
    for (hash, (source, entries)) in stages.0 {
        let path = dir.join(format!("{hash}.wgsl"));
        if path.try_exists()? {
            ensure!(
                fs::read_to_string(&path)? == source,
                "capture hash collision {hash}"
            );
        } else {
            fs::write(&path, source)?;
        }
        let path = path.with_extension("entries");
        let old = if path.try_exists()? {
            fs::read_to_string(&path)?
        } else {
            String::new()
        };
        let lines = old
            .lines()
            .chain(entries.lines())
            .filter(|s| !s.is_empty())
            .collect::<BTreeSet<_>>();
        fs::write(
            path,
            lines
                .into_iter()
                .map(|s| format!("{s}\n"))
                .collect::<String>(),
        )?;
    }
    Ok(())
}

pub fn vita(out: &Path, dirs: &[String]) -> Result<Vec<serde_json::Value>> {
    let mut exports = Vec::new();
    let canvas = sources(dirs)?;
    for (hash, (source, entries)) in canvas.stages.0 {
        for line in entries.lines().collect::<BTreeSet<_>>() {
            let (tag, name) = line.split_once(' ').context("Canvas stage name")?;
            let stage = match tag {
                "vertex" => naga::ShaderStage::Vertex,
                "fragment" => naga::ShaderStage::Fragment,
                _ => anyhow::bail!("unexpected Canvas stage {tag}"),
            };
            let mut programs =
                super::psv::export(out, &format!("canvas_{hash}"), &source, name, stage)?;
            if stage == naga::ShaderStage::Fragment {
                let vertex = &canvas.vertex_for_fragment[&hash];
                for program in &mut programs {
                    program["validation_vertex_module"] = format!("canvas_{vertex}").into();
                }
            }
            exports.extend(programs);
        }
    }
    Ok(exports)
}

#[cfg(test)]
mod tests {
    #[test]
    fn canvas_template_keys_and_vita_source_manifest_agree() -> anyhow::Result<()> {
        use super::*;
        let dir = std::env::temp_dir().join(format!(
            "crysirror-canvas-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        fs::create_dir(&dir)?;
        let vs = "attribute vec2 a_pos;void main(){gl_Position=vec4(a_pos,0.0,1.0);}";
        let fs = "precision mediump float;void main(){gl_FragColor=vec4(0.25,1.0,0.0,1.0);}";
        fs::write(dir.join("tint.dynamic.vert"), vs)?;
        fs::write(dir.join("tint.dynamic.frag"), fs)?;
        let out = dir.join("export");
        let args = vec![
            out.to_string_lossy().into_owned(),
            dir.to_string_lossy().into_owned(),
        ];
        vita_catalog(args.clone())?;
        assert!(vita_catalog(args).is_err());
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(out.join("manifest.json"))?)?;
        let files = fs::read_to_string(out.join("programs.txt"))?;
        assert_eq!(manifest["native_compiled"], false);
        let entries = manifest["entries"].as_array().unwrap();
        assert!(entries.iter().all(|e| e.get("gxp").is_none()));
        for e in entries.iter().filter(|e| {
            e["module"].as_str().is_some_and(|m| {
                m.starts_with("canvas_") && m != "canvas_composite" && e["stage"] == "fragment"
            })
        }) {
            let vertex = e["validation_vertex_module"].as_str().unwrap();
            assert!(
                entries
                    .iter()
                    .any(|v| v["module"] == vertex && v["stage"] == "vertex")
            );
        }
        let wipe = blake3::hash(crysirror_shaders::wgsl::WIPE.as_bytes()).to_hex();
        for kind in [1001, 1002] {
            let matches = entries.iter().filter(|e| {
                e["module"] == "wipe"
                    && e["entry"] == "fs_main"
                    && e["wipe_variant"] == kind
                    && e["wgsl_blake3"] == wipe.as_str()
            });
            assert_eq!(matches.count(), 1);
        }
        let composite = blake3::hash(crysirror_shaders::wgsl::COMPOSITE.as_bytes()).to_hex();
        for entry in ["vs_main", "fs_main"] {
            assert_eq!(
                entries
                    .iter()
                    .filter(|e| e["entry"] == entry && e["wgsl_blake3"] == composite.as_str())
                    .count(),
                1
            );
        }
        assert_eq!(
            files.lines().count(),
            entries.iter().filter(|e| e.get("file").is_some()).count()
        );
        let (p, _) = glsl_program::translate_console_variant(vs, &fs.replace("0.25", "0.875"))?;
        for stage in [p.vertex_wgsl, p.fragment_wgsl] {
            let hash = blake3::hash(stage.as_bytes()).to_hex();
            let e = entries
                .iter()
                .find(|e| e["wgsl_blake3"] == hash.as_str())
                .unwrap();
            assert!(
                files
                    .lines()
                    .any(|f| f == e["file"] && out.join(f).is_file())
            );
        }
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn canvas_has_exactly_one_entry_per_module() {
        let modules = super::sources(&[]).unwrap();
        for (hash, (source, entries)) in modules.stages.0 {
            assert_eq!(hash, &blake3::hash(source.as_bytes()).to_hex()[..32]);
            assert_eq!(entries.lines().collect::<super::BTreeSet<_>>().len(), 1);
        }
    }
}

/// Build a complete set of compiler inputs against the player's pinned Vita
/// catalogue, without regenerating unrelated (possibly newer) renderer tiers.
/// Keep the existing full-export and GXP receipt checks independent.
pub fn vita_catalog(args: Vec<String>) -> Result<()> {
    use crysirror_shaders::native;
    use serde_json::{Value, json};
    let (out, dirs) = args
        .split_first()
        .context("usage: psv-canvas OUT [GLSL_DIR ...]")?;
    let out = Path::new(out);
    fs::create_dir_all(out)?;
    ensure!(
        !out.join("manifest.json").try_exists()?,
        "use a fresh Vita export directory"
    );
    let mut manifest: Value = serde_json::from_str(native::PSV_MANIFEST)?;
    ensure!(
        manifest["target"] == "psv"
            && manifest["errors"] == json!([])
            && manifest["native_compiled"] == true,
        "incomplete pinned Vita catalogue"
    );
    let sources = native::psv_lite_sources()
        .map_err(anyhow::Error::msg)?
        .into_iter()
        .chain(native::psv_shared_sources())
        .chain(native::ray_lite_sources("psv").context("Vita ray lite sources")?)
        .map(|s| (s.file, s.source))
        .collect::<BTreeMap<_, _>>();
    let entries = manifest["entries"]
        .as_array_mut()
        .context("Vita catalogue entries")?;
    // Replacing a local Canvas set must never keep stale script pairs.
    entries.retain(|e| {
        !e["module"]
            .as_str()
            .is_some_and(|m| m.starts_with("canvas_") || m == "wipe")
    });
    for entry in entries.iter_mut().filter(|e| e["status"] == "gxp_compiled") {
        let file = entry["file"]
            .as_str()
            .context("missing pinned Vita source file")?;
        let cg = sources
            .get(file)
            .with_context(|| format!("missing pinned source {file}"))?;
        ensure!(
            entry["cg_blake3"] == blake3::hash(cg.as_bytes()).to_hex().as_str(),
            "stale pinned source {file}"
        );
        fs::write(out.join(file), cg)?;
        let row = entry.as_object_mut().context("Vita program")?;
        for k in ["compiler_options", "gxp", "gxp_blake3", "cg_blake3"] {
            row.remove(k);
        }
        entry["status"] = json!("native_source_uncompiled");
    }
    entries.extend(vita(out, dirs)?);
    // Refresh the full wipe family together, including any newly added selectors.
    let wipe = crysirror_shaders::wgsl::WIPE;
    // canvas-glsl also captures the current transition module. A pinned
    // catalogue may only have an older WGSL revision. Retain its programs
    // and compile missing stages under the replaceable Canvas namespace.
    let source = crysirror_shaders::wgsl::COMPOSITE;
    let hash = blake3::hash(source.as_bytes()).to_hex();
    for (entry, stage) in [
        ("vs_main", naga::ShaderStage::Vertex),
        ("fs_main", naga::ShaderStage::Fragment),
    ] {
        entries.extend(super::psv::export(out, "wipe", wipe, entry, stage)?);
        if !entries
            .iter()
            .any(|e| e["entry"] == entry && e["wgsl_blake3"] == hash.as_str())
        {
            entries.extend(super::psv::export(
                out,
                "canvas_composite",
                source,
                entry,
                stage,
            )?);
        }
    }
    let wipe_file = manifest["source_files"]
        .as_array_mut()
        .and_then(|files| files.iter_mut().find(|file| file["name"] == "wipe.wgsl"))
        .context("missing wipe source metadata")?;
    wipe_file["blake3"] = json!(blake3::hash(wipe.as_bytes()).to_hex().as_str());
    let root = manifest.as_object_mut().context("Vita catalogue")?;
    root.remove("compiler_module_sha256");
    root.remove("native_program_count");
    manifest["device_execution"] = json!(false);
    manifest["native_compiled"] = json!(false);
    write_programs(out, &manifest)?;
    fs::write(
        out.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    Ok(())
}

/// shaderc's build script and the bounded compiler driver consume this list.
pub fn write_programs(out: &Path, manifest: &serde_json::Value) -> Result<()> {
    let mut seen = BTreeSet::new();
    let mut programs = String::new();
    for e in manifest["entries"]
        .as_array()
        .context("Vita compiler entries")?
    {
        if let Some(file) = e["file"].as_str().filter(|f| f.ends_with(".cg")) {
            ensure!(
                seen.insert(file) && out.join(file).is_file(),
                "duplicate or missing program {file}"
            );
            programs.push_str(file);
            programs.push('\n');
        }
    }
    fs::write(out.join("programs.txt"), programs)?;
    Ok(())
}
