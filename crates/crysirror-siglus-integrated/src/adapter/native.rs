// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native_vm as backend;
use backend::{
    host::{SiglusHost, SiglusHostConfig},
    render::Renderer,
};
#[path = "driver.rs"]
pub(super) mod driver;
const NAME: &str = "native";
struct Output {
    _mount: Option<game_network::fs::Mount>,
}
fn open(
    config: &Config,
    storage: Arc<dyn ClientStorage>,
) -> Result<(SiglusHost, Output, [u32; 2])> {
    #[cfg(any(feature = "nfs", feature = "smb"))]
    let _mount = if let Some(prefix) = &config.remote_root {
        Some(game_network::fs::Mount::from_directory(
            game_network::Directory::from_client_storage(storage.clone(), prefix)?,
            &config.user_root,
        )?)
    } else {
        None
    };
    #[cfg(not(any(feature = "nfs", feature = "smb")))]
    ensure!(
        config.remote_root.is_none(),
        "enable this adapter's nfs or smb feature for remote resources"
    );
    #[cfg(any(feature = "nfs", feature = "smb"))]
    let root = if let Some(mount) = &_mount {
        mount.path().to_path_buf()
    } else {
        config.resource_root.canonicalize()?
    };
    #[cfg(not(any(feature = "nfs", feature = "smb")))]
    let (root, _mount) = (config.resource_root.canonicalize()?, None);
    install_scope_with(config, &root, None, Some(storage))?;
    let native = SiglusHostConfig::new(root);
    let (w, h) = SiglusHost::resolve_initial_size(&native);
    // Console hosts drive this runtime through its native
    // GXM/deko3d presenter (switch_host / Vita player),
    // not through a CPU readback of an offscreen frame.
    #[cfg(any(target_os = "horizon", target_os = "vita"))]
    let renderer: Renderer = anyhow::bail!(
        "console hosts present integrated Siglus natively; the offscreen session is desktop-only"
    );
    #[cfg(not(any(target_os = "horizon", target_os = "vita")))]
    let renderer = pollster::block_on(Renderer::new_offscreen(w, h))?;
    let session = SiglusHost::new_with_renderer_sync(native, renderer)?;

    Ok((session, Output { _mount }, [w, h]))
}
impl Output {
    fn collect(
        &mut self,
        session: &mut SiglusHost,
        count: usize,
    ) -> Result<(Option<backend::assets::RgbaImage>, Vec<[f32; 2]>)> {
        #[cfg(not(any(target_os = "horizon", target_os = "vita")))]
        let frame = session.renderer_mut().take_host_frame();
        #[cfg(any(target_os = "horizon", target_os = "vita"))]
        let frame = None;
        let pcm = session.render_host_pcm(count)?;

        Ok((frame, pcm))
    }
}
fn cancel(s: &mut SiglusHost) {
    s.cancel_host_input()
}
fn focus(s: &mut SiglusHost, focused: bool) {
    s.host_focus(focused)
}
fn copy_message(s: &mut SiglusHost) -> Option<String> {
    s.host_message_copy()
}
fn cursor(s: &mut SiglusHost) -> Option<(i32, i32)> {
    s.take_cursor_position()
}
fn diagnostics(s: &mut SiglusHost) -> String {
    s.host_diagnostics()
}
fn editbox(s: &mut SiglusHost) -> Option<((u32, usize), [i32; 4])> {
    s.editbox_target()
}
fn finish(s: &mut SiglusHost) -> Result<()> {
    s.persist_global_if_changed(None);
    Ok(())
}
const PAGEUP: backend::runtime::input::VmKey = backend::runtime::input::VmKey::PageUp;
const PAGEDOWN: backend::runtime::input::VmKey = backend::runtime::input::VmKey::PageDown;
const INSERT: backend::runtime::input::VmKey = backend::runtime::input::VmKey::Insert;
const PLUS: backend::runtime::input::VmKey = backend::runtime::input::VmKey::Plus;
const MINUS: backend::runtime::input::VmKey = backend::runtime::input::VmKey::Minus;

#[cfg(test)]
mod tests {
    use super::{
        backend,
        driver::{EXTRA_KEYS, KEY_CODES},
    };
    use crysirror_core::service::buttons;
    #[test]
    fn all_keyboard_bits_round_trip_without_colliding_with_function_keys() {
        use backend::runtime::input::vmkey_to_vk_code;
        let mut seen = 0u64;
        let mut keys = std::collections::BTreeSet::new();
        for &(bit, key) in KEY_CODES {
            let code = vmkey_to_vk_code(key).unwrap();
            assert_eq!(buttons::windows_virtual_key(code.into()), Some(bit));
            assert!(keys.insert(code));
            seen |= bit;
        }
        for &(bit, key) in EXTRA_KEYS {
            assert!(bit.is_power_of_two());
            assert!(keys.insert(vmkey_to_vk_code(key).unwrap()));
        }
        assert!((b'A'..=b'Z').all(|code| keys.contains(&code)));
        let pointer = buttons::MOUSE_LEFT
            | buttons::MOUSE_MIDDLE
            | buttons::MOUSE_RIGHT
            | buttons::WHEEL_UP
            | buttons::WHEEL_DOWN;
        assert_eq!(seen, !pointer);
    }
}
