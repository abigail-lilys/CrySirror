// SPDX-License-Identifier: MPL-2.0
use anyhow::{Result, Context, ensure};
use crysirror_core::{path::{Mount,VfsPath}, service::ClientStorage, state::ClientId, vm::VmAdapter};
use crysirror_runtime::{AdapterRegistry, model::ClientSpec, runtime::VmFactory};
use serde::Deserialize;
use std::{path::PathBuf, sync::Arc};
mod native;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod embedded;
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
/// Host-injected configuration for the integrated Siglus runtime.
pub struct Config {
    #[serde(default)]
    pub remote_root: Option<String>,
    pub resource_root: PathBuf,
    pub user_root: PathBuf,
    #[serde(default = "scene_default")]
    pub scene: String,
    #[serde(default = "game_default")]
    pub gameexe: String,
    #[serde(default)]
    pub key_file: Option<String>,
    #[serde(default)]
    pub font_file: Option<PathBuf>,
    #[serde(default)]
    pub font_face_index: u32,
    #[serde(default)]
    pub font: Option<String>,
}
fn scene_default() -> String {
    "Scene.pck".into()
}
fn game_default() -> String {
    "Gameexe.dat".into()
}
struct Factory;
impl VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(
            spec.program.is_empty(),
            "Siglus integrated runtime executes native scenes"
        );
        let config: Config = serde_json::from_value(spec.config.clone())?;
        ensure!(
            config.resource_root.is_absolute() && config.user_root.is_absolute(),
            "Siglus requires host-owned resource/save roots"
        );
        for name in [&config.scene, &config.gameexe] {
            VfsPath::new(Mount::Asset, name)?;
        }
        // The hosted ABI only auto-discovers its default bootstrap. Keep
        // explicit language pairs and custom bootstrap paths on the native port.
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        if config.scene.eq_ignore_ascii_case("Scene.pck")
            && config.gameexe.eq_ignore_ascii_case("Gameexe.dat")
            && config.key_file.as_deref().is_none_or(|name| name.eq_ignore_ascii_case("key.toml"))
        {
            return embedded::driver::create(client, config);
        }
        native::driver::create(client, config)
    }
}
/// Install the host-owned resource/save/font scope on this thread. Localized
/// pairs use the supplied configuration. Shared by desktop and console hosts.
pub(crate) fn install_scope_with(
    config: &Config,
    root: &std::path::Path,
    system_font: Option<&'static [u8]>,
    save_storage: Option<Arc<dyn crysirror_core::service::ClientStorage>>,
) -> Result<()> {
    ensure!(crate::native_vm::resource::fs::metadata(root)?.is_dir(), "Siglus resource root");
    // Compare canonical forms on both sides: the platform's canonical spelling
    // can differ from the host-supplied root (Vita `ux0:data` vs `ux0:/data`).
    let canonical = |p: &std::path::Path| crate::native_vm::resource::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let root = canonical(root);
    let user_root = canonical(&config.user_root);
    let read = |name: &str, limit: u64| -> Result<Vec<u8>> {
        let path = crate::native_vm::resource::fs::canonicalize(root.join(name))?;
        ensure!(path.starts_with(&root), "Siglus bootstrap path escapes root");
        ensure!(
            crate::native_vm::resource::fs::metadata(&path)?.len() <= limit,
            "Siglus bootstrap size budget"
        );
        Ok(crate::native_vm::resource::fs::read(path)?)
    };
    let material = if let Some(key) = &config.key_file {
        crate::key_toml::parse_key_toml(std::str::from_utf8(&read(key, 65536)?)?)?
    } else {
        Default::default()
    };
    let localized = crysirror_translation::siglus::LOCALIZED_PAIRS.into_iter()
        .find(|(scene, game)| config.scene.eq_ignore_ascii_case(scene)
            || config.gameexe.eq_ignore_ascii_case(game));
    if let Some((scene, game)) = localized {
        ensure!(config.scene.eq_ignore_ascii_case(scene) && config.gameexe.eq_ignore_ascii_case(game),
            "Siglus scene and Gameexe languages differ");
    }
    let game_bytes = read(&config.gameexe, 16 * 1024 * 1024)?;
    // Translation applies to playback only. Bootstrap still reads the original pack.
    let packs = crate::native_vm::resource::scene_packs(&root, &root.join(&config.scene))?;
    let base = packs.base.strip_prefix(&root)?.to_str().context("Siglus scene name")?;
    let material = if localized.is_some() {
        let scene = crate::native_vm::resource::fs::canonicalize(&packs.base)?;
        ensure!(scene.starts_with(&root), "Siglus scene pack escapes root");
        crysirror_translation::siglus::validate_localized(
            crate::native_vm::resource::fs::File::open(scene)?,
            &game_bytes,
            material.exe_key16.is_some(),
        )?;
        let mut material = material;
        crate::decode_material::apply_defaults(&mut material);
        material
    } else {
        let scene_bytes = read(base, crysirror_translation::siglus::MAX_BYTES as u64)?;
        crate::decode_material::resolve(&game_bytes, &scene_bytes, material)?
    };
    crate::host_scope::install(crate::host_scope::Scope {
        resource_root: root.clone(),
        localized: localized.map(|_| (packs.base, root.join(&config.gameexe))),
        user_root,
        save_storage,
        font: config.font_file.as_deref().map(canonical),
        font_face_index: config.font_face_index,
        material,
        system_font,
    });
    Ok(())
}
pub fn register(registry: &mut AdapterRegistry) -> Result<()> {
    registry.register("siglus", Arc::new(Factory))
}
