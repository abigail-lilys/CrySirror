// SPDX-License-Identifier: MPL-2.0
use super::*;
use backend::{
    assets::RgbaImage,
    host::{SiglusHost, SiglusHostConfig},
    render::Renderer,
};
use crysirror_wgpu::EmbeddedTarget;
use siglus_scene_vm as backend;

#[path = "driver.rs"]
pub(super) mod driver;
const NAME: &str = "siglus_scene_vm/embedded";
struct Output {
    target: EmbeddedTarget,
    previous: Option<blake3::Hash>,
}
fn open(
    config: &Config,
    storage: Arc<dyn ClientStorage>,
) -> Result<(SiglusHost, Output, [u32; 2])> {
    #[cfg(not(any(feature = "nfs", feature = "smb")))]
    ensure!(
        config.remote_root.is_none(),
        "enable nfs or smb for remote Siglus resources"
    );
    let directory = game_network::Directory::from_client_storage(
        storage,
        config.remote_root.as_deref().unwrap_or(""),
    )?;
    let files = game_network::embedded_directory!(siglus_scene_vm::storage, directory)?;
    // Boot determines the game's native canvas size.
    let mut target = pollster::block_on(EmbeddedTarget::request([320, 180]))?;
    let renderer = Renderer::for_host(
        &target.instance,
        &target.gpu.adapter,
        &target.gpu.device,
        &target.gpu.queue,
        target.view(),
        EmbeddedTarget::FORMAT,
        320,
        180,
    )?;
    let mut session = SiglusHost::new_with_resources(
        SiglusHostConfig::new(config.resource_root.clone()),
        renderer,
        files,
        &config.user_root,
    )?;
    if let Some(font) = &config.font_file {
        session.install_host_font(
            std::fs::read(font).context("Siglus host font")?,
            config.font_face_index,
        )?;
    }
    let (w, h) = session.logical_size();
    target.resize([w, h])?;
    session
        .renderer_mut()
        .set_host_target(target.view(), w, h)?;
    session.resize(w, h, 1.0);
    Ok((
        session,
        Output {
            target,
            previous: None,
        },
        [w, h],
    ))
}
impl Output {
    fn collect(
        &mut self,
        s: &mut SiglusHost,
        count: usize,
    ) -> Result<(Option<RgbaImage>, Vec<[f32; 2]>)> {
        let mut pcm = vec![[0.; 2]; count];
        s.render_host_pcm(&mut pcm)?;
        let image = self.target.capture()?;
        let digest = blake3::hash(image.as_raw());
        let frame = (self.previous.replace(digest) != Some(digest)).then(|| RgbaImage {
            width: image.width(),
            height: image.height(),
            center_x: 0,
            center_y: 0,
            rgba: image.into_raw(),
        });
        Ok((frame, pcm))
    }
}
fn cancel(s: &mut SiglusHost) {
    let ctx = &mut s.vm_mut().ctx;
    ctx.input.clear_all();
    ctx.script_input.clear_all();
    s.ime_disabled();
}
fn focus(s: &mut SiglusHost, focused: bool) {
    s.vm_mut().ctx.globals.system.active_flag = focused
}
fn cursor(s: &mut SiglusHost) -> Option<(i32, i32)> {
    s.vm_mut().ctx.pending_cursor_position.take()
}
fn diagnostics(s: &mut SiglusHost) -> String {
    s.debug_status_summary()
}
fn editbox(s: &mut SiglusHost) -> Option<((u32, usize), [i32; 4])> {
    let (x, y, w, h) = s.focused_editbox_ime_area()?;
    Some((
        s.vm_mut().ctx.globals.focused_editbox?,
        [x.max(0), y.max(0), w, h],
    ))
}
fn finish(s: &mut SiglusHost) -> Result<()> {
    s.try_save_before_exit()
}
fn copy_message(s: &mut SiglusHost) -> Option<String> {
    let ctx = &s.vm_mut().ctx;
    let sys = &ctx.globals.syscom;
    let (name, body) = if sys.msg_back_open {
        let i = usize::try_from(sys.msg_back_mouse_target_no).ok()?;
        let row = ctx
            .ui
            .msg_back
            .projection
            .as_ref()?
            .text_entries
            .iter()
            .find(|e| e.history_index == i)?;
        ("", row.text.as_str())
    } else {
        if ctx.editbox_accepts_keyboard_input() || sys.menu_open || sys.hide_mwnd.onoff {
            return None;
        }
        let window = &ctx.ui.mwnd;
        (
            window.name.text.as_deref().unwrap_or_default(),
            window.msg.text.as_deref()?,
        )
    };
    if body.is_empty() || name.len().saturating_add(body.len()) >= 1024 * 1024 {
        return None;
    }
    let text = [name, body]
        .into_iter()
        .flat_map(|s| s.split('\u{7}'))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    (!text.is_empty() && !text.contains('\0')).then_some(text)
}
const PAGEUP: backend::runtime::input::VmKey = backend::runtime::input::VmKey::Other(33);
const PAGEDOWN: backend::runtime::input::VmKey = backend::runtime::input::VmKey::Other(34);
const INSERT: backend::runtime::input::VmKey = backend::runtime::input::VmKey::Other(45);
const PLUS: backend::runtime::input::VmKey = backend::runtime::input::VmKey::Other(187);
const MINUS: backend::runtime::input::VmKey = backend::runtime::input::VmKey::Other(189);
