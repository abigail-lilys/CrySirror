#![cfg_attr(target_os = "vita", feature(stdarch_arm_neon_intrinsics))]

//! BGI host adapter and platform-specific runtime ports.
//! The host owns the window, presentation device and PCM output device.
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
extern crate wgpu as bgi_wgpu;
#[cfg(feature = "crysirror-host")]
mod adapter;
/// Standalone SWF movies on the embedded Ruffle player.
#[cfg(all(
    feature = "crysirror-host",
    not(any(target_os = "vita", target_os = "horizon"))
))]
pub use crysirror_flash as flash;
#[cfg(all(target_os = "vita", feature = "vita-gxm"))]
pub mod console;
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod native_app;
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod native_archive;
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod native_audio;
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod native_core;
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod native_image;
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod native_render;
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod native_script;
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod native_vm;
#[cfg(all(target_os = "vita", feature = "vita-gxm"))]
pub mod vita;
#[cfg(feature = "crysirror-host")]
pub use adapter::{Config, register};
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub use native_app::host_runtime::{HostConfig, HostEvent, HostFrame, HostRuntime};

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use ethornell_vm::archive as native_archive;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub use ethornell_vm::{HostConfig, HostEvent, HostFrame, HostRuntime, is_bootstrap_image};

/// Bootstrap container names accepted by the retained publisher-language view.
/// Selection and fallback order remain owned by the original archive manager.
pub fn is_bootstrap_archive(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name == "system.arc"
        || name
            .strip_prefix("system.")
            .and_then(|name| name.strip_suffix(".arc"))
            .is_some_and(|tag| native_archive::ArchiveLanguage::from_tag(tag).is_some())
}

/// Inspect the same declared image bounds as the runtime, including tail data.
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn is_bootstrap_image(bytes: &[u8]) -> bool {
    native_script::is_declared_bp_image(bytes)
}
