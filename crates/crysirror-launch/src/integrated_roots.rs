//! Bind integrated runtimes to the desktop owner's selected game/save roots.
use anyhow::{Context, Result, ensure};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_runtime::model::Project;
use std::path::Path;
fn fallback_font(adapter: &str, config: &serde_json::Map<String, serde_json::Value>) -> Option<std::path::PathBuf> {
    let chinese = adapter == "siglus" && config.get("scene")
        .and_then(|v| v.as_str())
        .is_some_and(|scene| scene.eq_ignore_ascii_case("SceneZH.pck"));
    super::detect::system_font_for_locale(chinese.then_some("zh-CN"))
}

pub fn bind(
    project: &mut Project,
    assets: &Path,
    state: &Path,
    font: Option<&Path>,
) -> Result<()> {
    project.validate()?;
    let assets = assets.canonicalize().context("integrated asset root")?;
    for client in &mut project.clients {
        if client.adapter == "cmvs" {
            let config = client
                .config
                .as_object_mut()
                .context("integrated adapter config must be an object")?;
            if config
                .get("default_font")
                .and_then(|v| v.as_str())
                .is_none_or(str::is_empty)
            {
                let explicit = font.map(Path::to_path_buf).or_else(|| {
                    config
                        .get("font_file")
                        .and_then(|v| v.as_str())
                        .map(Into::into)
                });
                let declared = project.fonts.get("default").map(|path| assets.join(path));
                if let Some(path) = explicit.or(declared).or_else(|| fallback_font(&client.adapter, config)) {
                    let path = path.canonicalize().context("integrated runtime font")?;
                    ensure!(
                        path.is_file(),
                        "integrated runtime font is not a regular file"
                    );
                    config.insert("font_file".into(), serde_json::to_value(path)?);
                }
            }
            continue;
        }
        if !matches!(client.adapter.as_str(), "bgi" | "softpal" | "siglus") {
            continue;
        }
        let base = assets
            .join(&client.asset_prefix)
            .canonicalize()
            .context("integrated client asset root")?;
        ensure!(
            base.starts_with(&assets) && base.is_dir(),
            "integrated client root escapes assets"
        );
        let config = client
            .config
            .as_object_mut()
            .context("integrated adapter config must be an object")?;
        let relative = if client.adapter == "bgi" {
            config
                .get("root")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .replace('\\', "/")
        } else {
            String::new()
        };
        if !relative.is_empty() {
            VfsPath::new(Mount::Asset, &relative)?;
        }
        let resource = base
            .join(&relative)
            .canonicalize()
            .context("integrated resource root")?;
        ensure!(
            resource.starts_with(&base) && resource.is_dir(),
            "integrated resource root escapes client assets"
        );
        let user = state.join(&client.adapter).join(&client.game).join("save");
        std::fs::create_dir_all(&user).context("integrated native save directory")?;
        let user = user.canonicalize().context("integrated native save root")?;
        config.insert("resource_root".into(), serde_json::to_value(&resource)?);
        config.insert("user_root".into(), serde_json::to_value(user)?);
        if client.adapter == "bgi" {
            config.insert("root".into(), serde_json::json!(""));
        }
        let explicit = font.map(Path::to_path_buf).or_else(|| {
            config
                .get("font_file")
                .and_then(|v| v.as_str())
                .map(Into::into)
        });
        let alias = config
            .get("font")
            .and_then(|v| v.as_str())
            .unwrap_or("default");
        let declared = project.fonts.get(alias).map(|path| assets.join(path));
        if let Some(path) = explicit.or(declared).or_else(|| fallback_font(&client.adapter, config)) {
            let path = path.canonicalize().context("integrated runtime font")?;
            ensure!(
                path.is_file(),
                "integrated runtime font is not a regular file"
            );
            config.insert("font_file".into(), serde_json::to_value(path)?);
        }
    }
    Ok(())
}

/// Bind client-scoped providers without staging remote game data locally.
pub fn bind_network(project:&mut Project,state:&Path,font:Option<&Path>,origin:&str)->Result<()> {
    let integrated=project.clients.iter().any(|c|matches!(c.adapter.as_str(),"bgi"|"siglus"|"softpal"|"rfvp"|"cmvs"));
    if integrated {
        if origin.starts_with("nfs://") {ensure!(cfg!(feature="nfs"),"rebuild the player with --features nfs for integrated network games");}
        else if origin.starts_with("smb://") {ensure!(cfg!(feature="smb"),"rebuild the player with --features smb for integrated network games");}
    }
    for c in &mut project.clients {
        if c.adapter=="rfvp" {c.config.as_object_mut().context("RFVP configuration")?.insert("remote".into(),serde_json::json!(true));continue;}
        if c.adapter=="cmvs" {
            let config=c.config.as_object_mut().context("CMVS configuration")?;
            config.insert("remote".into(),serde_json::json!(true));
            if let Some(font)=font.map(Path::to_path_buf).or_else(super::detect::system_font){config.insert("font_file".into(),serde_json::to_value(font.canonicalize()?)?);}
            continue;
        }
        if !matches!(c.adapter.as_str(),"bgi"|"siglus"|"softpal"){continue;}
        let config=c.config.as_object_mut().context("integrated configuration")?;
        let relative=if c.adapter=="bgi"{config.get("root").and_then(|v|v.as_str()).unwrap_or("").to_owned()}else{String::new()};
        if !relative.is_empty(){VfsPath::new(Mount::Asset,&relative)?;}
        let user=state.join(&c.adapter).join(&c.game).join("save");std::fs::create_dir_all(&user)?;
        let local=state.join("network-assets").join(&c.asset_prefix);std::fs::create_dir_all(&local)?;
        config.insert("remote_root".into(),serde_json::json!(relative));
        config.insert("resource_root".into(),serde_json::to_value(local.canonicalize()?)?);
        config.insert("user_root".into(),serde_json::to_value(user.canonicalize()?)?);
        if c.adapter=="bgi"{config.insert("root".into(),serde_json::json!(""));}
        if let Some(font)=font.map(Path::to_path_buf).or_else(|| fallback_font(&c.adapter, config)){config.insert("font_file".into(),serde_json::to_value(font.canonicalize()?)?);}
    }
    Ok(())
}
