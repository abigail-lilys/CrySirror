// SPDX-License-Identifier: MPL-2.0
//! Dump the D3D11 programs of every Shader in an installed player's files
//! (corpus for the DXBC translator). Output files are local test state.
use super::assets::{Files, Source};
use anyhow::{Context, Result, ensure};
use crysirror_core::state::ClientId;
use std::path::PathBuf;

/// DXBC containers in a decompressed per-platform shader blob.
pub(crate) fn containers(bytes: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(pos) = bytes[at..].windows(4).position(|w| w == b"DXBC") {
        let start = at + pos;
        let size = bytes.get(start + 24..start + 28).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
        match size.and_then(|n| bytes.get(start..start + n)) {
            Some(c) if c.len() >= 32 => {
                out.push(c);
                at = start + c.len();
            }
            _ => at = start + 4,
        }
    }
    out
}

/// Decompressed D3D11 (platform 4) programs of a Shader's fields.
pub(crate) fn d3d11_blob(fields: &crate::managed::Fields) -> Option<Vec<u8>> {
    use crate::managed::Value;
    let element = |key: &str, i: usize| match fields.array(key)?.get(i)? {
        Value::Int(n) => usize::try_from(*n).ok(),
        _ => None,
    };
    let index = fields.array("platforms")?.iter().position(|p| matches!(p, Value::Int(4)))?;
    let (offset, compressed, length) = (element("offsets", index)?, element("compressedLengths", index)?, element("decompressedLengths", index)?);
    let Value::Bytes(blob) = fields.get("compressedBlob")? else { return None };
    lz4_flex::block::decompress(blob.get(offset..offset + compressed)?, length).ok()
}

#[test]
#[ignore = "set UNITY_DATA, UNITY_QA_STATE and UNITY_DXBC_OUT"]
fn installed_shaders_dump_d3d11_programs() -> Result<()> {
    let data = PathBuf::from(std::env::var_os("UNITY_DATA").context("UNITY_DATA")?);
    let qa = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let out = PathBuf::from(std::env::var_os("UNITY_DXBC_OUT").context("UNITY_DXBC_OUT")?);
    std::fs::create_dir_all(&out)?;
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &qa)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "shader-corpus")?;
    let storage = vfs.storage(client)?;
    let data_dir = data.file_name().unwrap().to_str().unwrap().to_owned();
    let mut log = Vec::new();
    let registry = super::trees::build(&*storage, &data_dir, &|| Ok(()), &mut log)?;
    let mut files = Files::new(storage.clone(), &data_dir, registry);
    let mut names = super::trees::player_file_names(&*storage, &data_dir)?;
    names.push("Resources/unity default resources".into());
    let (mut shaders, mut programs) = (0, 0);
    for name in names {
        let Ok(file) = files.player_file(&name) else { continue };
        let ids: Vec<i64> = files.files[file].file.objects.iter().filter(|o| o.class_id == 48).map(|o| o.path_id).collect();
        for path_id in ids {
            let Ok(fields) = files.decode(Source { file, path_id }) else { continue };
            let Some(blob) = d3d11_blob(&fields) else { continue };
            shaders += 1;
            let shader = fields.fields("m_ParsedForm").and_then(|f| f.string("m_Name").map(str::to_owned)).unwrap_or_default();
            for (i, c) in containers(&blob).into_iter().enumerate() {
                programs += 1;
                let stem = format!("{}_{path_id}_{i:03}", name.replace(['/', ' '], "_"));
                std::fs::write(out.join(format!("{stem}.dxbc")), c)?;
                std::fs::write(out.join(format!("{stem}.name")), &shader)?;
            }
        }
    }
    eprintln!("{shaders} shaders, {programs} D3D11 programs");
    assert!(programs > 0);
    Ok(())
}

fn outline(v: &crate::managed::Value, depth: usize, max: usize, out: &mut String) {
    use crate::managed::Value;
    use std::fmt::Write;
    match v {
        Value::Struct(f) => {
            for (k, x) in &f.0 {
                let kind = match x {
                    Value::Struct(_) => "{}".to_owned(),
                    Value::Array(a) => format!("[{}]", a.len()),
                    Value::String(s) => format!("{s:?}"),
                    Value::Int(i) => i.to_string(),
                    Value::Float(f) => f.to_string(),
                    Value::Bool(b) => b.to_string(),
                    Value::Floats(f) => format!("{f:?}"),
                    Value::Bytes(b) => format!("bytes({})", b.len()),
                    Value::PPtr(p) => format!("pptr({},{})", p.file_id, p.path_id),
                };
                let _ = writeln!(out, "{}{k}: {kind}", "  ".repeat(depth));
                if depth < max {
                    match x {
                        Value::Struct(_) => outline(x, depth + 1, max, out),
                        Value::Array(a) if !a.is_empty() && k.contains("lobIndices") => { let _ = writeln!(out, "{a:?}"); }
                        Value::Array(a) if k == "m_PlayerSubPrograms" => { let _ = writeln!(out, "{a:?}"); }
                        Value::Array(a) if !a.is_empty() => outline(&a[0], depth + 1, max, out),
                        _ => {}
                    }
                }
            }
        }
        Value::Array(a) if !a.is_empty() => outline(&a[0], depth, max, out),
        _ => {}
    }
}

#[test]
#[ignore = "set UNITY_DATA, UNITY_QA_STATE and UNITY_SHADER_NAME"]
fn installed_shader_outline() -> Result<()> {
    let data = PathBuf::from(std::env::var_os("UNITY_DATA").context("UNITY_DATA")?);
    let qa = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let wanted = std::env::var("UNITY_SHADER_NAME").context("UNITY_SHADER_NAME")?;
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &qa)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "shader-corpus")?;
    let storage = vfs.storage(client)?;
    let data_dir = data.file_name().unwrap().to_str().unwrap().to_owned();
    let mut log = Vec::new();
    let registry = super::trees::build(&*storage, &data_dir, &|| Ok(()), &mut log)?;
    let mut files = Files::new(storage.clone(), &data_dir, registry);
    let mut all = super::trees::player_file_names(&*storage, &data_dir)?;
    all.push("Resources/unity default resources".into());
    for name in all {
        let Ok(file) = files.player_file(&name) else { continue };
        let ids: Vec<i64> = files.files[file].file.objects.iter().filter(|o| o.class_id == 48).map(|o| o.path_id).collect();
        for path_id in ids {
            let Ok(fields) = files.decode(Source { file, path_id }) else { continue };
            if fields.fields("m_ParsedForm").and_then(|f| f.string("m_Name")) != Some(wanted.as_str()) {
                continue;
            }
            let mut out = String::new();
            outline(&crate::managed::Value::Struct(fields.clone()), 0, 9, &mut out);
            eprintln!("{out}");
            if let Some(index) = std::env::var("UNITY_BLOB_ENTRY").ok().and_then(|v| v.parse().ok()) {
                let blob = crate::shader::d3d11_blob(&fields)?;
                eprintln!("{:?}", String::from_utf8_lossy(blob.entry(index)?));
                eprintln!("{:x?}", blob.entry(index)?.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect::<Vec<_>>());
                return Ok(());
            }
            let blob = d3d11_blob(&fields).context("d3d11 blob")?;
            let words: Vec<u32> = blob[..64.min(blob.len())].chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
            eprintln!("blob {} bytes, head {words:?}", blob.len());
            let count = words[0] as usize;
            for i in 0..count {
                let off = u32::from_le_bytes(blob[4 + 8 * i..8 + 8 * i].try_into().unwrap()) as usize;
                let len = u32::from_le_bytes(blob[8 + 8 * i..12 + 8 * i].try_into().unwrap()) as usize;
                let entry = &blob[off..off + len];
                let head: Vec<u32> = entry[..24.min(entry.len())].chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
                let dxbc = entry.windows(4).position(|w| w == b"DXBC");
                let stage = dxbc.and_then(|p| crysirror_dxbc::Shader::parse(&entry[p..]).ok()).map(|s| format!("{:?}", s.program.stage));
                eprintln!("entry {i}: off {off} len {len} head {head:?} dxbc at {dxbc:?} stage {stage:?}");
            }
            return Ok(());
        }
    }
    anyhow::bail!("shader {wanted} not found")
}

/// Link and translate every pass variant pair of every shader; validate
/// both stages with naga and check their varyings and Unity's bindings.
#[test]
#[ignore = "set UNITY_DATA and UNITY_QA_STATE"]
fn installed_shader_passes_translate() -> Result<()> {
    use crate::shader::{ShaderInfo, d3d11_blob as blob_of, program};
    use crysirror_dxbc::{Binding, Linkage, Shader};
    let data = PathBuf::from(std::env::var_os("UNITY_DATA").context("UNITY_DATA")?);
    let qa = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &qa)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "shader-corpus")?;
    let storage = vfs.storage(client)?;
    let data_dir = data.file_name().unwrap().to_str().unwrap().to_owned();
    let mut log = Vec::new();
    let registry = super::trees::build(&*storage, &data_dir, &|| Ok(()), &mut log)?;
    let mut files = Files::new(storage.clone(), &data_dir, registry);
    let mut names = super::trees::player_file_names(&*storage, &data_dir)?;
    names.push("Resources/unity default resources".into());
    let (mut ok, mut unsupported) = (0usize, 0usize);
    let mut shadowed = 0usize;
    let mut failures: std::collections::BTreeMap<String, (usize, String)> = Default::default();
    let validate = |wgsl: &str| -> Result<()> {
        let m = naga::front::wgsl::parse_str(wgsl).map_err(|e| anyhow::anyhow!("{}", e.emit_to_string(wgsl)))?;
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&m).map_err(|e| anyhow::anyhow!("{}", e.emit_to_string(wgsl)))?;
        Ok(())
    };
    // UNITY_VARIANT_STEP: check every n-th variant of a large corpus.
    let step = std::env::var("UNITY_VARIANT_STEP").ok().and_then(|v| v.parse().ok()).unwrap_or(1usize).max(1);
    let mut sources = Vec::new();
    // UNITY_BUNDLES: comma-separated asset paths, instead of the player files.
    if let Ok(bundles) = std::env::var("UNITY_BUNDLES") {
        for name in bundles.split(',') {
            let path = crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset, name)?;
            let bundle = crate::bundle::Bundle::open(storage.open_asset(&path)?)?;
            match files.open_bundle(&path, bundle) {
                Ok(index) => sources.extend(files.bundles[index].files.iter().map(|&f| (name.to_owned(), f))),
                Err(e) => eprintln!("{name}: {e:#}"),
            }
        }
        names.clear();
    }
    for name in names {
        match files.player_file(&name) {
            Ok(file) => sources.push((name, file)),
            Err(e) => eprintln!("{name}: {e:#}"),
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    for (name, file) in sources {
        let ids: Vec<i64> = files.files[file].file.objects.iter().filter(|o| o.class_id == 48).map(|o| o.path_id).collect();
        for path_id in ids {
            let read = files.decode(Source { file, path_id }).and_then(|fields| Ok((blob_of(&fields)?, fields)));
            let (blob, fields) = match read {
                Ok(read) => read,
                Err(e) => { eprintln!("{name} {path_id}: {e:#}"); continue }
            };
            let info = ShaderInfo::decode(&fields)?;
            // Editor-only frame debugger display.
            if info.name.starts_with("Hidden/FrameDebugger") {
                continue;
            }
            if !seen.insert(info.name.clone()) {
                continue;
            }
            for (si, ss) in info.sub_shaders.iter().enumerate() {
                for (pi, pass) in ss.passes.iter().enumerate() {
                    if pass.kind != 0 {
                        continue;
                    }
                    for vs in pass.vertex.iter().step_by(step) {
                        let Some(ps) = pass.fragment.iter().find(|f| f.keywords == vs.keywords && f.tier == vs.tier) else { continue };
                        let label = format!("{} sub{si} pass{pi} [{}]", info.name, vs.keywords.iter().cloned().collect::<Vec<_>>().join(" "));
                        let r = (|| -> Result<()> {
                            let (vs, ps) = (&vs.resolved(&blob)?, &ps.resolved(&blob)?);
                            ensure!(!pass.extra_stages, "unsupported: pass with geometry/tessellation programs");
                            let v = Shader::parse(program(&blob, vs.blob_index)?)?;
                            let f = Shader::parse(program(&blob, ps.blob_index)?)?;
                            let varyings = Linkage::varyings(&v.outputs, &f.inputs);
                            let vt = v.to_wgsl(0, &Linkage { inputs: Default::default(), outputs: varyings.clone(), reversed_depth: true })?;
                            let link = Linkage { inputs: varyings, outputs: Default::default(), reversed_depth: false };
                            let ft = f.to_wgsl(1, &link)?;
                            // The sun's shadow map may be read from the engine's mask.
                            if let Some(map) = ps.textures.iter().find(|t| t.name == "_MainLightShadowmapTexture") {
                                let options = crysirror_dxbc::wgsl::Options { visibility: Some(map.slot), ..Default::default() };
                                let masked = crysirror_dxbc::wgsl::translate_pixel(&f, 1, &link, options)?;
                                ensure!(!masked.wgsl.contains("textureSampleCompare") || ps.textures.len() > 1, "an unread shadow map");
                                validate(&masked.wgsl).context("masked fragment")?;
                                shadowed += 1;
                            }
                            validate(&vt.wgsl).context("vertex")?;
                            validate(&ft.wgsl).context("fragment")?;
                            for i in &ft.inputs {
                                if let Some(loc) = i.location {
                                    let o = vt.outputs.iter().find(|o| o.location == Some(loc)).with_context(|| format!("fragment input {}{} without a vertex output (vertex writes {:?})", i.element.semantic, i.element.index, vt.outputs.iter().map(|o| format!("{}{}", o.element.semantic, o.element.index)).collect::<Vec<_>>()))?;
                                    ensure!(o.element.component == i.element.component, "varying {} type mismatch", i.element.semantic);
                                }
                            }
                            for (sub, t) in [(vs, &vt), (ps, &ft)] {
                                for cb in &sub.buffers {
                                    ensure!(t.bindings.iter().any(|b| matches!(b, Binding::Uniform { slot, .. } if *slot == cb.slot)) || cb.params.is_empty(), "constant buffer {} b{} not declared", cb.name, cb.slot);
                                }
                                let declared: Vec<u32> = t.bindings.iter().filter_map(|b| match b { Binding::Texture { slot, .. } | Binding::Storage { slot, .. } => Some(*slot), _ => None }).collect();
                                crate::shader::resolve_textures(sub, &declared)?;
                            }
                            Ok(())
                        })();
                        match r {
                            Ok(()) => ok += 1,
                            Err(e) if format!("{e:#}").contains("unsupported:") => unsupported += 1,
                            Err(e) => {
                                let msg = format!("{e:#}");
                                let key: String = msg.lines().next().unwrap_or("").chars().take(140).collect();
                                failures.entry(key).or_insert((0, label)).0 += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    eprintln!("{seen:?}");
    let failed: usize = failures.values().map(|f| f.0).sum();
    eprintln!("{shadowed} variants read the sun shadow mask");
    eprintln!("pass variants: {ok} translated, {failed} failed, {unsupported} need features WebGPU lacks");
    for (k, (n, ex)) in failures.iter().take(30) {
        eprintln!("{n:6} {k}  e.g. {ex}");
    }
    assert_eq!(failed, 0);
    Ok(())
}

#[test]
#[ignore = "UNITY_DATA player files and isolated UNITY_QA_STATE"]
fn installed_shader_name_index_matches_full_decoding() -> Result<()> {
    use crate::typetree::ShaderName;
    use std::time::{Duration, Instant};
    let data = PathBuf::from(std::env::var_os("UNITY_DATA").context("UNITY_DATA")?);
    let qa = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &qa)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "shader-index")?;
    let storage = vfs.storage(client)?;
    let dir = data.file_name().unwrap().to_str().unwrap();
    let registry = super::trees::build(&*storage, dir, &|| Ok(()), &mut Vec::new())?;
    let mut files = Files::new(storage, dir, registry);
    let (mut total, mut fast, mut slow) = (0, Duration::ZERO, Duration::ZERO);
    for path in ["resources/unity_builtin_extra", "library/unity default resources", "globalgamemanagers.assets"] {
        let Ok(file) = files.player_file(path) else { continue };
        let data = &files.files[file].file;
        let mut plans = std::collections::HashMap::new();
        for info in data.objects.iter().filter(|o| o.class_id == 48) {
            let src = Source { file, path_id: info.path_id };
            let Some(tree) = files.tree(src) else { continue };
            let bytes = data.bytes(info)?;
            let start = Instant::now();
            let layout = plans.entry(std::ptr::from_ref(tree)).or_insert_with(|| ShaderName::compile(tree));
            let plan = layout.as_ref().context("unsupported shader name layout")?;
            let got = plan.read(&bytes)?;
            fast += start.elapsed();
            let start = Instant::now();
            let fields = files.decode(src)?;
            let expected = super::bind::material::shader_field_name(&fields);
            slow += start.elapsed();
            assert_eq!(got, expected, "{path}: {}", info.path_id);
            // Reader::align allows up to three absent trailing pad bytes.
            // Require a failure after removing actual field data.
            assert!(plan.read(&bytes[..bytes.len() - 4]).is_err());
            total += 1;
        }
    }
    eprintln!("shader names {total}, projection {fast:?}, full {slow:?}");
    ensure!(total > 0, "no original shader objects with type trees");
    Ok(())
}

#[test]
#[ignore = "set UNITY_DATA to a player with Hidden/SoftMask and UNITY_QA_STATE"]
fn installed_soft_mask_program_and_pass_state() -> Result<()> {
    let data = PathBuf::from(std::env::var_os("UNITY_DATA").context("UNITY_DATA")?);
    let qa = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &qa)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "soft-mask")?;
    let storage = vfs.storage(client)?;
    let data_dir = data.file_name().and_then(|n| n.to_str()).context("data directory")?;
    let registry = super::trees::build(&*storage, data_dir, &|| Ok(()), &mut Vec::new())?;
    let mut files = Files::new(storage, data_dir, registry);
    let file = files.player_file("resources.assets")?;
    let path_id = files.fallback_shader(file, "Hidden/SoftMask").context("mask shader")?;
    let fields = files.decode(Source { file, path_id })?;
    assert!(super::shader_program::matches_pair(&fields, (420, 0x2e2427f5), (216, 0x7022587a)));
    let shader = crate::shader::ShaderInfo::decode(&fields)?;
    let state = &shader.sub_shaders[0].passes[0].state;
    let blend = &state.blend[0];
    assert_eq!((blend.src.value, blend.dst.value, blend.op.value), (5., 1., 0.));
    assert_eq!((blend.src_alpha.value, blend.dst_alpha.value, blend.op_alpha.value), (5., 1., 0.));
    assert_eq!(blend.mask.property.as_deref(), Some("_ColorMask"));
    assert_eq!((state.cull.value, state.z_test.value, state.z_write.value), (0., 4., 0.));
    Ok(())
}
