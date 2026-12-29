//! Game title resolution shared by runtime and platform UI integration.
//!
//! The title follows the engine configuration first and falls back to the game
//! directory name. `Gameexe.dat` decoding uses `key.toml` from the project
//! directory through the shared case-insensitive game resource resolver.

use std::path::Path;

use crate::native_assets::gameexe::{GameexeConfig, decode_gameexe_dat_bytes};

/// Return the display title for a game directory.
///
/// This is intended for platform/bundle UI code as well as runtime dialogs. It
/// reads `GAMENAME` from `Gameexe.ini` or `Gameexe.dat` when possible. If the
/// Gameexe file is missing, cannot be decoded, or does not contain a non-empty
/// `GAMENAME`, the returned value is the project directory name. As a final
/// fallback it returns `Siglus`.
pub fn resolve_game_title_from_project_dir(project_dir: impl AsRef<Path>) -> String {
    let project_dir = project_dir.as_ref();
    load_gameexe_config(project_dir)
        .as_ref()
        .and_then(game_title_from_config)
        .unwrap_or_else(|| fallback_title_from_project_dir(project_dir))
}

/// Return the runtime title using an already loaded Gameexe config first.
pub fn resolve_game_title(
    gameexe: Option<&GameexeConfig>,
    project_dir: impl AsRef<Path>,
) -> String {
    let project_dir = project_dir.as_ref();
    gameexe
        .and_then(game_title_from_config)
        .unwrap_or_else(|| fallback_title_from_project_dir(project_dir))
}

/// Extract `GAMENAME` from a parsed Gameexe config.
pub fn game_title_from_config(cfg: &GameexeConfig) -> Option<String> {
    if let Some(v) = cfg.get_unquoted("GAMENAME") {
        let s = normalize_game_title(v);
        if !s.is_empty() {
            return Some(s);
        }
    }
    for entry in cfg.entries.iter().rev() {
        if matches!(entry.key_parts.last().map(|s| s.as_str()), Some("GAMENAME")) {
            let s = normalize_game_title(entry.scalar_unquoted());
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    None
}

fn load_gameexe_config(project_dir: &Path) -> Option<GameexeConfig> {
    let gameexe_path = crate::native_vm::resource::find_initial_gameexe_path(project_dir).ok()?;
    let raw = crate::native_vm::resource::read_file_bytes(&gameexe_path).ok()?;
    let text = if gameexe_path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ini"))
    {
        String::from_utf8(raw).ok()?
    } else {
        let opt = crate::native_vm::resource::load_gameexe_decode_options(project_dir).ok()?;
        decode_gameexe_dat_bytes(&raw, &opt).ok()?.0
    };
    Some(GameexeConfig::from_text(&text))
}


fn normalize_game_title(raw: &str) -> String {
    raw.trim().trim_matches('"').trim().to_string()
}

fn fallback_title_from_project_dir(project_dir: &Path) -> String {
    project_dir
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Siglus")
        .to_string()
}
