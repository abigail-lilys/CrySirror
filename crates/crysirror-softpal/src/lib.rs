//! SoftPAL original runtime, hosted by CrySirror without a second window or device.
//! Native execution and its host PCM/frame port are owned by a dedicated worker.
mod adapter;
pub mod mixer;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub use pal_asset as native_asset;
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub mod native_asset;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub use pal_script as native_script;
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub mod native_script;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub use pal_vm as native_vm;
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub mod native_vm;
pub use adapter::{Config, SoftpalVm, register};
mod detection;
pub use detection::{detect_game, detect_storage};
#[cfg(all(target_os = "vita", feature = "vita-gxm"))]
pub mod vita;
