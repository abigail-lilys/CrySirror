// SPDX-License-Identifier: MPL-2.0
//! Renderer shader modules resolved to the native PSV GXP catalog.
//!
//! `cooked/index.json` is written by `crysirror-shader-tools cook-vita` from a
//! renderer capture: it is keyed by the blake3 of the exact WGSL the shared
//! renderer creates and joins each entry with its compiled GXP programs
//! (`crysirror_shaders::native::PSV_PROGRAMS`) and reflection. No shader is
//! compiled on the device. A module that has no native program still yields a
//! pipeline, but the driver refuses each of its draws visibly.
use crysirror_wgpu_deko3d::driver::Driver;
use crysirror_wgpu_deko3d::library::{Program, Reflection, ShaderLibrary, Stage};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub const INDEX: &str = include_str!("../cooked/index.json");

#[derive(Deserialize)]
struct Index {
    modules: HashMap<String, Vec<Entry>>,
}
#[derive(Deserialize)]
struct Entry {
    entry: String,
    stage: String,
    #[serde(default)]
    unavailable: bool,
    #[serde(default)]
    uniforms: Vec<(u32, u32, u32)>,
    #[serde(default)]
    storage: Vec<(u32, u32, u32)>,
    #[serde(default)]
    textures: Vec<(u32, u32, u32, u32, u32)>,
    /// Storage outputs of a compute entry with a fragment lowering.
    #[serde(default)]
    images: Vec<(u32, u32, u32)>,
    #[serde(default)]
    gxm: Value,
}

pub struct Library {
    index: Index,
    loaded: Mutex<HashMap<(String, String, Stage), Arc<Program>>>,
}

impl Library {
    pub fn embedded() -> Result<Self, String> {
        let index = serde_json::from_str(INDEX).map_err(|e| format!("PSV shader index: {e}"))?;
        Ok(Self { index, loaded: Mutex::new(HashMap::new()) })
    }
    /// The program description the driver receives for one entry.
    pub fn code(&self, hash: &str, entry: Option<&str>, stage: Stage) -> Result<(Vec<u8>, Reflection), String> {
        let stage_name = match stage {
            Stage::Vertex => "vertex",
            Stage::Fragment => "fragment",
            Stage::Compute => "compute",
        };
        let Some(entries) = self.index.modules.get(hash) else {
            return Ok((format!("unavailable {hash} {stage_name} {}", entry.unwrap_or("-")).into_bytes(), Reflection::default()));
        };
        let found: Vec<&Entry> = entries.iter().filter(|e| e.stage == stage_name && entry.is_none_or(|n| n == e.entry)).collect();
        let e = match found.as_slice() {
            [one] => *one,
            [] => return Ok((format!("unavailable {hash} {stage_name} {}", entry.unwrap_or("-")).into_bytes(), Reflection::default())),
            _ => return Err(format!("PSV shader module {hash}: {stage_name} entry is ambiguous")),
        };
        if e.unavailable {
            return Ok((format!("unavailable {hash} {stage_name} {}", e.entry).into_bytes(), Reflection::default()));
        }
        let code = serde_json::to_vec(&serde_json::json!({"name": format!("{hash}-{}", e.entry), "stage": stage_name, "gxm": e.gxm}))
            .map_err(|err| err.to_string())?;
        let reflection = Reflection { uniforms: e.uniforms.clone(), storage: e.storage.clone(), textures: e.textures.clone(), images: e.images.clone() };
        Ok((code, reflection))
    }
}

impl ShaderLibrary for Library {
    fn prepare_canvas(&self, driver: &dyn Driver, source: &str, stage: Stage) -> Result<(), String> {
        let hash = crysirror_wgpu_deko3d::library::hash(source);
        let (code, _) = self.code(&hash, None, stage)?;
        if code.starts_with(b"unavailable ") {
            return Err(format!("missing Canvas GXP {hash} {stage:?}"));
        }
        self.program(driver, source, &hash, None, stage, &[]).map(|_| ())
    }
    fn program(&self, driver: &dyn Driver, _source: &str, hash: &str, entry: Option<&str>, stage: Stage, _constants: &[(&str, f64)]) -> Result<Arc<Program>, String> {
        let key = (hash.to_string(), entry.unwrap_or("-").to_string(), stage);
        if let Some(p) = self.loaded.lock().unwrap().get(&key) {
            return Ok(p.clone());
        }
        let (code, reflection) = self.code(hash, entry, stage)?;
        let shader = driver.shader(&code);
        if shader <= 0 {
            return Err(format!("PSV shader {hash} {entry:?}: GXM driver rejected the program"));
        }
        let program = Arc::new(Program { shader, reflection });
        self.loaded.lock().unwrap().insert(key, program.clone());
        Ok(program)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn renderer_quad_source_resolves_all_filter_permutations() {
        // A self-consistent catalogue can still be stale after a WGSL edit.
        let library = Library::embedded().unwrap();
        let hash = crysirror_wgpu_deko3d::library::hash(crysirror_shaders::wgsl::QUAD_V2);
        for (stage, entry) in [
            (Stage::Vertex, "vs_main"),
            (Stage::Vertex, "vs_plain"),
            (Stage::Fragment, "fs_main"),
            (Stage::Fragment, "fs_premultiply"),
            (Stage::Fragment, "fs_filtered"),
            (Stage::Fragment, "fs_filtered_premultiply"),
            (Stage::Fragment, "fs_stored"),
        ] {
            let (code, _) = library.code(&hash, Some(entry), stage).unwrap();
            assert!(!code.starts_with(b"unavailable "), "{hash} {entry}");
            let spec: Value = serde_json::from_slice(&code).unwrap();
            let variants = spec["gxm"]["variants"].as_array().unwrap();
            if !matches!(entry, "fs_filtered" | "fs_filtered_premultiply" | "fs_stored") {
                assert_eq!(variants.len(), 1, "{entry}");
                continue;
            }
            let mut routes = std::collections::BTreeSet::new();
            for v in variants {
                let mask = v["quad_mask"].as_bool().unwrap_or(false);
                let d = v["distortion"].as_u64().unwrap();
                let s = v["sampling"].as_u64().unwrap();
                assert!(d <= 10 && s < 5 && (!mask || (entry != "fs_stored" && d == 0)));
                assert!(routes.insert((mask, d, s)), "duplicate {entry} {mask} {d} {s}");
            }
            assert_eq!(routes.len(), if entry == "fs_stored" { 55 } else { 60 });
        }
    }

    #[test]
    fn renderer_effects_resolve_by_source_stage_and_binding() {
        let library = Library::embedded().unwrap();
        let sources = crysirror_shaders::modules();
        let pbr = "vs_main vs_skinned vs_aux vs_skinned_aux vs_outline vs_outline_skinned vs_screen_light fs_main fs_outline fs_reduced_scene_fog fs_screen_light";
        for (name, entries) in [
            ("smaa", "vs_main fs_edges fs_weights fs_neighborhood"),
            ("dof", "vs_main fs_horizontal fs_vertical"),
            ("lines", "vs_line fs_line"),
            ("fog_pattern", "vs_main fs_fog"),
            ("vfx_composite", "vs fs fs_reduced fs_half_depth"),
            ("vfx_heat_source", "vs fs"),
            ("vfx_heat_displacement", "vs fs"),
            ("vfx_render", "vs_sprite vs_mesh vs_ribbon fs_additive_color"),
            ("pbr", pbr),
            ("sun_shadow_mask", pbr),
            ("sun_shadow_mask", "vs_shadow_mask fs_shadow_mask"),
            ("nd_spatial_bloom", "cs_nd_bloom_horizontal cs_nd_bloom_vertical"),
            ("present", "vs_main fs_decode fs_copy fs_encode"),
            (
                "puppet",
                "vs_part vs_full vs_backdrop fs_part fs_mask fs_coverage fs_covered fs_destination fs_destination_covered fs_unpremultiply",
            ),
        ] {
            let module = sources.iter().find(|m| m.name == name).unwrap();
            let hash = crysirror_wgpu_deko3d::library::hash(&module.source);
            for entry in entries.split_whitespace() {
                let stage = if entry.starts_with("vs") {
                    Stage::Vertex
                } else if entry.starts_with("fs") {
                    Stage::Fragment
                } else {
                    Stage::Compute
                };
                let (code, reflection) = library.code(&hash, Some(entry), stage).unwrap();
                assert!(!code.starts_with(b"unavailable "), "{name}/{entry}");
                let spec: Value = serde_json::from_slice(&code).unwrap();
                let g = &spec["gxm"];
                if name == "nd_spatial_bloom" {
                    assert_eq!(
                        g["lowering"],
                        if entry.ends_with("vertical") {
                            "nd_vertical"
                        } else {
                            "nd_horizontal"
                        }
                    );
                    assert_eq!(reflection.uniforms, [(0, 0, 0)]);
                    assert_eq!(reflection.storage, [(0, 1, 1), (0, 2, 2)]);
                    continue;
                }
                let variant = &g["variants"][0];
                let program = crysirror_shaders::native::psv_program(variant["program"].as_str().unwrap()).unwrap();
                assert_eq!(program.stage, if entry.starts_with("vs") { "vertex" } else { "fragment" });
                let family = if name == "sun_shadow_mask" && !entry.ends_with("shadow_mask") {
                    "pbr"
                } else {
                    name
                };
                assert!(program.name.starts_with(&format!("shared_{family}_{entry}_")), "{}", program.name);
                match entry {
                    "vs_skinned" | "vs_skinned_aux" | "vs_outline_skinned" => {
                        assert!(reflection.storage.iter().any(|&(g, b, _)| (g, b) == (2, 1)))
                    }
                    "vs_sprite" | "vs_mesh" => assert_eq!(reflection.storage, [(0, 1, 1), (0, 2, 2)]),
                    "fs_screen_light" => assert!(reflection.storage.iter().any(|&(g, b, _)| (g, b) == (0, 9))),
                    "fs_reduced" => assert!(reflection.uniforms.iter().any(|&(g, b, _)| (g, b) == (0, 3))),
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn every_cooked_variant_is_in_the_native_catalog() {
        let library = Library::embedded().unwrap();
        let mut programs = 0;
        for entries in library.index.modules.values() {
            for e in entries.iter().filter(|e| !e.unavailable) {
                for v in e.gxm["variants"].as_array().unwrap() {
                    let name = v["program"].as_str().unwrap();
                    assert!(crysirror_shaders::native::psv_program(name).is_some(), "{name}");
                    programs += 1;
                }
            }
        }
        assert!(programs > 0);
    }
}
