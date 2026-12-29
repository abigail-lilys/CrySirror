// SPDX-License-Identifier: MPL-2.0
//! The session worker resolves script queries, menu choices and drawing
//! against the same files. Never publish game paths or bytes globally.
use super::*;
use crate::native_vm::resource;
use crysirror_text::dynamic::{OutlineSource, outline_source_limit};
use std::{collections::HashMap, sync::Arc};

#[derive(Debug, Default)]
pub(super) struct FontFiles(Mutex<HashMap<PathBuf, Arc<FileInfo>>>);

#[derive(Debug)]
struct FileInfo {
    // Preserve display names for the menu. Normalize when comparing aliases.
    faces: Vec<Vec<String>>,
    source: OnceLock<OutlineSource>,
}

fn read_source(path: &Path) -> Option<Vec<u8>> {
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    {
        use std::io::Read;
        let mut file = resource::open_game_file(path).ok()?;
        let mut prefix = [0; 4];
        file.read_exact(&mut prefix).ok()?;
        let limit = outline_source_limit(&prefix);
        let len = usize::try_from(resource::game_file_len(path).ok()?).ok()?;
        if !(4..=limit).contains(&len) {
            return None;
        }
        let mut bytes = vec![0; len];
        bytes[..4].copy_from_slice(&prefix);
        file.read_exact(&mut bytes[4..]).ok()?;
        (file.read(&mut [0]).ok()? == 0).then_some(bytes)
    }
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    {
        let bytes = resource::read_file_bytes(path).ok()?;
        (bytes.len() <= outline_source_limit(&bytes)).then_some(bytes)
    }
}

impl FontFiles {
    // The first probe can consume the same bytes for selection. An unmatched
    // probe keeps names only. No file read or font parse holds the map lock.
    fn lookup(&self, path: &Path) -> Option<(Arc<FileInfo>, Option<Vec<u8>>)> {
        let path = resource::resolve_game_file(path).ok()??;
        if let Some(info) = self.0.lock().ok()?.get(&path).cloned() {
            return Some((info, None));
        }
        let bytes = read_source(&path)?;
        let info = Arc::new(FileInfo {
            faces: font_face_names(&bytes),
            source: OnceLock::new(),
        });
        self.0.lock().ok()?.insert(path, info.clone());
        Some((info, Some(bytes)))
    }

    fn select(&self, path: &Path, query: &str, partial: bool) -> Option<(OutlineSource, u32, u32)> {
        let (info, bytes) = self.lookup(path)?;
        let count = info.faces.len() as u32;
        let index = if query.is_empty() {
            0
        } else if let Some(index) = info
            .faces
            .iter()
            .position(|names| names.iter().any(|name| normalized_font_name(name) == query))
        {
            index as u32
        } else if file_alias(path, query) {
            // A collection filename alone addresses its first face.
            0
        } else if partial {
            info.faces.iter().position(|names| {
                names.iter().any(|name| {
                    let key = normalized_font_name(name);
                    !key.is_empty() && (key.contains(query) || query.contains(&key))
                })
            })? as u32
        } else {
            return None;
        };
        if index >= count {
            return None;
        }
        if info.source.get().is_none() {
            let bytes = bytes.or_else(|| read_source(path))?;
            let _ = info.source.set(OutlineSource::new(bytes.into()).ok()?);
        }
        Some((info.source.get()?.clone(), index, count))
    }

    pub(super) fn face(&self, path: &Path, query: &str, partial: bool) -> Option<(FontArc, u32)> {
        let (source, index, _) = self.select(path, query, partial)?;
        Some((source.face(index).ok()?, index))
    }

    pub(super) fn faces(&self, path: &Path, preferred: u32) -> Vec<FontArc> {
        let Some((source, _, count)) = self.select(path, "", false) else {
            return Vec::new();
        };
        let preferred = preferred.min(count);
        (preferred..count)
            .chain(0..preferred)
            .filter_map(|i| source.face(i).ok())
            .collect()
    }

    pub(super) fn at_index(&self, path: &Path, index: u32) -> Option<FontArc> {
        let (source, _, count) = self.select(path, "", false)?;
        if index >= count {
            return None;
        }
        source.face(index).ok()
    }

    fn has_face(&self, path: &Path, name: &str) -> bool {
        let Some((info, _)) = self.lookup(path) else {
            return false;
        };
        (file_alias(path, name) && info.faces.first().is_some_and(|names| !names.is_empty()))
            || info
                .faces
                .iter()
                .flatten()
                .any(|n| normalized_font_name(n) == name)
    }
}

pub(super) fn file_alias(path: &Path, name: &str) -> bool {
    [path.file_name(), path.file_stem()]
        .into_iter()
        .flatten()
        .filter_map(|n| n.to_str())
        .any(|n| normalized_font_name(n) == name)
}

pub(super) fn files_in(dir: &Path) -> Vec<PathBuf> {
    let Some(dir) = resource::resolve_game_path(dir).ok().flatten() else {
        return Vec::new();
    };
    let Ok(entries) = resource::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<_> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_supported_font_path(p) && resource::game_file_exists(p))
        .collect();
    files.sort_by_key(|p| font_path_priority(p));
    files
}

impl FontCache {
    /// A generic rendering fallback does not satisfy IS_FONT_EXIST.
    pub(crate) fn has_project_font(&self, root: &Path, requested: &str) -> bool {
        let name = normalized_font_name(requested);
        if name.is_empty() {
            return false;
        }
        if font_name_matches_embedded_default(requested.trim_start_matches('@')) {
            return true;
        }
        if project_font_dirs(root)
            .iter()
            .flat_map(|dir| files_in(dir))
            .chain(crate::host_scope::font())
            .any(|path| self.files.has_face(&path, &name))
        {
            return true;
        }
        crate::host_scope::system_font().is_some_and(|bytes| {
            font_face_names(bytes)
                .iter()
                .flatten()
                .any(|n| normalized_font_name(n) == name)
        })
    }

    pub(crate) fn menu_font_names(&self, root: &Path) -> Vec<String> {
        let mut names = self.project_families(root);
        for default in ["ＭＳ ゴシック", "ＭＳ 明朝", "メイリオ"] {
            if !names.iter().any(|n| n.eq_ignore_ascii_case(default)) {
                names.push(default.to_owned());
            }
        }
        names
    }

    pub(super) fn project_families(&self, root: &Path) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut result = Vec::new();
        for dir in project_font_dirs(root) {
            for path in files_in(&dir) {
                if let Some((info, _)) = self.files.lookup(&path) {
                    for name in info.faces.iter().filter_map(|names| names.first()) {
                        if seen.insert(normalized_font_name(name)) {
                            result.push(name.clone());
                        }
                    }
                }
            }
        }
        result
    }
}

/// OpenType family, full name, PostScript and typographic aliases. Invalid
/// collection indexes are kept empty so later faces retain their numbers.
pub(super) fn font_face_names(bytes: &[u8]) -> Vec<Vec<String>> {
    let count = ttf_parser::fonts_in_collection(bytes).unwrap_or(1);
    // Bound fan-out before allocating indexes or walking shared TTC tables.
    if count > 256 {
        return Vec::new();
    }
    let mut parsed = false;
    let faces = (0..count)
        .map(|index| {
            let Ok(face) = ttf_parser::Face::parse(bytes, index) else {
                return Vec::new();
            };
            parsed = true;
            let mut names = Vec::new();
            for name in face.names().into_iter().take(1024) {
                use ttf_parser::name::name_id::*;
                if name.name.len() > 512
                    || !matches!(
                        name.name_id,
                        FAMILY
                            | FULL_NAME
                            | POST_SCRIPT_NAME
                            | TYPOGRAPHIC_FAMILY
                            | WWS_FAMILY
                            | COMPATIBLE_FULL
                    )
                {
                    continue;
                }
                let Some(text) = name.to_string() else {
                    continue;
                };
                if !text.is_empty()
                    && text.len() <= 256
                    && !text.chars().any(char::is_control)
                    && !names.contains(&text)
                {
                    names.push(text);
                    if names.len() == 128 {
                        break;
                    }
                }
            }
            names
        })
        .collect();
    // An invalid file has no selectable face. Cache the negative lookup
    // without retaining its bytes when drawing tries the fallback chain.
    if parsed { faces } else { Vec::new() }
}
