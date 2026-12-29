// SPDX-License-Identifier: MPL-2.0
use std::{cell::RefCell, path::PathBuf, sync::Arc};
use crysirror_core::{path::{Mount, VfsPath}, service::ClientStorage};
#[derive(Clone)]
pub struct Scope {
    pub resource_root: PathBuf,
    pub user_root: PathBuf,
    pub save_storage: Option<Arc<dyn ClientStorage>>,
    /// A language-specific installation has no unsuffixed root pair.
    pub localized: Option<(PathBuf, PathBuf)>,
    pub font: Option<PathBuf>,
    pub font_face_index: u32,
    pub material: crate::native_assets::key_toml::KeyTomlConfig,
    /// Host system font in memory (console shared font), used after game and
    /// configured fonts. Never copied to storage.
    pub system_font: Option<&'static [u8]>,
}
thread_local! {static SCOPE:RefCell<Option<Scope>>=const {RefCell::new(None)};}
pub fn install(scope: Scope) {
    SCOPE.with(|s| *s.borrow_mut() = Some(scope));
}
pub(crate) fn localized_pair(root: &std::path::Path) -> Option<(PathBuf, PathBuf)> {
    SCOPE.with(|s| {
        let scope = s.borrow();
        let scope = scope.as_ref().filter(|s| s.resource_root == root)?;
        scope.localized.clone()
    })
}
/// The session worker owns the capability. Release the scope borrow before
/// calling storage, and never fall back to a path after a provider error.
pub(crate) fn save_target(path: &std::path::Path) -> anyhow::Result<Option<(Arc<dyn ClientStorage>, VfsPath)>> {
    SCOPE.with(|s| {
        let scope = s.borrow();
        let Some(scope) = scope.as_ref() else { return Ok(None) };
        let Some(storage) = &scope.save_storage else { return Ok(None) };
        let relative = path.strip_prefix(&scope.user_root)
            .map_err(|_| anyhow::anyhow!("Siglus save outside client root"))?;
        anyhow::ensure!(
            relative.components().count() == 1 || relative.starts_with("captures"),
            "invalid Siglus save directory"
        );
        let name = relative.to_str()
            .ok_or_else(|| anyhow::anyhow!("invalid Siglus save name"))?
            .replace(std::path::MAIN_SEPARATOR, "/");
        Ok(Some((storage.clone(), VfsPath::new(Mount::Save, &name)?)))
    })
}
pub(crate) fn installed() -> bool {
    SCOPE.with(|s| s.borrow().is_some())
}
pub fn user_root() -> Option<PathBuf> {
    SCOPE.with(|s| s.borrow().as_ref().map(|s| s.user_root.clone()))
}
pub fn font() -> Option<PathBuf> {
    SCOPE.with(|s| s.borrow().as_ref().and_then(|s| s.font.clone()))
}
pub fn material() -> Option<crate::native_assets::key_toml::KeyTomlConfig> {
    SCOPE.with(|s| s.borrow().as_ref().map(|s| s.material.clone()))
}
pub fn admit_read(path: &std::path::Path) -> anyhow::Result<()> {
    SCOPE.with(|scope| {
        if let Some(scope) = scope.borrow().as_ref() {
            let path = crate::native_vm::resource::fs::canonicalize(path)?;
            anyhow::ensure!(
                path.starts_with(&scope.resource_root)
                    || path.starts_with(&scope.user_root)
                    || scope.font.as_ref().is_some_and(|font| font == &path),
                "Siglus resource escapes its host roots"
            );
        }
        Ok(())
    })
}

pub fn system_font() -> Option<&'static [u8]> {
    SCOPE.with(|s| s.borrow().as_ref().and_then(|s| s.system_font))
}

pub fn font_face_index() -> u32 {
    SCOPE.with(|s| s.borrow().as_ref().map_or(0, |s| s.font_face_index))
}

/// Carry only the game's read root across the worker boundary. No client
/// storage handle, save directory, external font or script material is shared.
pub(crate) fn asset_scope() -> Option<Scope> {
    SCOPE.with(|s| s.borrow().as_ref().map(|s| resource_scope(s.resource_root.clone())))
}

fn resource_scope(root: PathBuf) -> Scope {
    Scope {
        resource_root: root.clone(),
        user_root: root,
        save_storage: None,
        localized: None,
        font: None,
        font_face_index: 0,
        material: Default::default(),
        system_font: None,
    }
}

pub(crate) fn with_scope<T>(scope: Option<Scope>, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<Scope>);
    impl Drop for Restore {
        fn drop(&mut self) {
            SCOPE.with(|scope| scope.replace(self.0.take()));
        }
    }
    let _restore = Restore(SCOPE.with(|s| s.replace(scope)));
    run()
}

#[cfg(test)]
pub(crate) fn with_system_font<T>(font: &'static [u8], run: impl FnOnce() -> T) -> T {
    let mut scope = resource_scope(std::env::temp_dir().canonicalize().unwrap());
    scope.system_font = Some(font);
    with_scope(Some(scope), run)
}
