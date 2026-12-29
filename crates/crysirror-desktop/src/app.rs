// SPDX-License-Identifier: MPL-2.0
#[cfg(feature = "embedded-host")]
pub mod embedded;
mod frame_clock;
use frame_clock::FrameClock;
pub(crate) use crysirror_launch::core::{Core, load_fonts, materialize_canvases, settle_vm_preparations};
use crate::audio::Audio;
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::service::{InputFrame, buttons};
use crysirror_runtime::{Runtime, vfs};
use crysirror_wgpu::{Gpu, RenderTarget, Renderer, RenderingPath, geometry::Viewport};
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalSize,
    event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{KeyCode, PhysicalKey},
    window::{Window, WindowId},
};

pub(crate) trait CoreHost {
    fn frame_pending(&self, audio: &Audio) -> bool;
    fn begin_tick(&mut self, audio: &mut Audio, ms: u64, input: InputFrame) -> Result<()>;
    fn poll_tick(&mut self, audio: &mut Audio) -> Result<bool>;
    fn shutdown(&mut self, audio: &mut Audio) -> Result<()>;
    fn quit_requested(&self) -> bool;
    fn should_exit(&mut self) -> bool;
}
impl CoreHost for Core {
    fn frame_pending(&self, audio: &Audio) -> bool {
        match self {
            Core::Plain(_) => audio.frame_pending(),
            Core::Scripted(app) => app.frame_pending(),
        }
    }
    fn begin_tick(&mut self, audio: &mut Audio, ms: u64, input: InputFrame) -> Result<()> {
        ensure!(
            !self.frame_pending(audio) && !audio.device_opening(),
            "desktop frame/audio-output dependency pending before simulation"
        );
        match self {
            Core::Plain(rt) => {
                rt.tick_control(ms, input)?;
                audio.begin_frame(rt, ms)
            }
            Core::Scripted(app) => app.begin_frame(ms, input),
        }
    }
    fn poll_tick(&mut self, audio: &mut Audio) -> Result<bool> {
        audio.poll_device()?;
        match self {
            Core::Plain(rt) => audio.poll_frame(rt),
            Core::Scripted(app) => {
                if !app.poll_frame()? {
                    return Ok(false);
                }
                let frames = app.context().state()?.mixer_audio.take_output();
                let rt = app.runtime()?;
                audio.sync_mixed(&frames, !rt.host.scene.voices().is_empty(), rt.restored)?;
                Ok(true)
            }
        }
    }
    fn shutdown(&mut self, audio: &mut Audio) -> Result<()> {
        let result = match self {
            Core::Plain(rt) => {
                audio.cancel_frame(rt);
                Ok(())
            }
            Core::Scripted(app) => app.shutdown(),
        };
        audio.close_device();
        result
    }
    fn quit_requested(&self) -> bool {
        match self {
            Core::Plain(_) => false,
            Core::Scripted(app) => app.quit_requested(),
        }
    }
    fn should_exit(&mut self) -> bool {
        if self.quit_requested() {
            return true;
        }
        let rt = self.rt();
        // A data VM may halt after declaring a scene while World animation and
        // JS/TS behaviours keep running. Only native games own a VM-driven end.
        rt.project
            .clients
            .iter()
            .any(|client| client.adapter != "crysirror-script-v1")
            && rt.vm_sessions_halted()
    }
}

pub struct RunOptions {
    pub window_track: Option<crate::input_track::InputTrack>,
    pub font: Option<PathBuf>,
    pub muted: bool,
    pub frames: Option<u64>,
    pub capture: Option<PathBuf>,
    pub profile_path: Option<PathBuf>,
    pub state_dir: PathBuf,
    pub rendering_path: RenderingPath,
    /// Permit a native game to remove the title bar in windowed mode.
    /// Fullscreen selection is independent of this host preference.
    pub allow_borderless: bool,
}

/// Desktop accessibility/navigation policy is separate from a game's retained
/// native window request. A standard window keeps its OS title bar by default.
fn window_is_fullscreen(window: &winit::window::Window) -> bool {
    #[cfg(target_os = "macos")]
    if winit::platform::macos::WindowExtMacOS::simple_fullscreen(window) {
        return true;
    }
    window.fullscreen().is_some()
}

fn apply_game_fullscreen(window: &winit::window::Window, enabled: bool) {
    #[cfg(target_os = "macos")]
    if window.fullscreen().is_none() {
        // In-place AppKit fullscreen preserves the window frame and does not
        // require a Spaces transition or a new foreground Space on launch.
        if winit::platform::macos::WindowExtMacOS::set_simple_fullscreen(window, enabled) {
            return;
        }
    }
    window.set_fullscreen(enabled.then_some(winit::window::Fullscreen::Borderless(None)));
}

fn window_decorations(requested: bool, fullscreen: bool, allow_borderless: bool) -> bool {
    requested || (!fullscreen && !allow_borderless)
}
fn navigation_button(code: KeyCode) -> Option<u64> {
    match code {
        KeyCode::Enter | KeyCode::NumpadEnter => Some(buttons::ENTER),
        KeyCode::Space => Some(buttons::SPACE),
        KeyCode::ArrowLeft => Some(buttons::LEFT),
        KeyCode::ArrowRight => Some(buttons::RIGHT),
        KeyCode::ArrowUp => Some(buttons::UP),
        KeyCode::ArrowDown => Some(buttons::DOWN),
        KeyCode::Tab => Some(buttons::TAB),
        KeyCode::Escape => Some(buttons::ESCAPE),
        _ => None,
    }
}

fn update_button(input: &mut InputFrame, bit: u64, down: bool) {
    if down {
        if input.buttons_down & bit == 0 {
            input.buttons_pressed |= bit;
        }
        input.buttons_down |= bit;
    } else {
        input.buttons_down &= !bit;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DesktopShortcut { Save, Load, Capture }

fn owns_shortcut(adapter: &str, game: &str, code: KeyCode) -> bool {
    adapter == "siglus"
        || (adapter == "silky" && game == "silky-fuyukuru-101"
            && matches!(code, KeyCode::F5 | KeyCode::F9))
}

fn desktop_shortcut(code: KeyCode, pressed: bool, repeat: bool, owned: bool) -> Option<DesktopShortcut> {
    if !pressed || repeat || owned { return None; }
    match code {
        KeyCode::F5 => Some(DesktopShortcut::Save),
        KeyCode::F9 => Some(DesktopShortcut::Load),
        KeyCode::F12 => Some(DesktopShortcut::Capture),
        _ => None,
    }
}

#[cfg(windows)]
#[allow(unsafe_code)] // Win32 takes a virtual key by value and returns a bit mask; no handle or pointer is passed.
fn physical_ctrl_down() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL};
    // The high bit is the current physical level. The low bit is process-shared
    // press history and must not create fresh input edges.
    (unsafe { GetAsyncKeyState(i32::from(VK_CONTROL)) }) < 0
}

#[cfg(any(windows, test))]
fn reconcile_ctrl_release(input: &mut InputFrame, sides: &mut u8, physically_down: bool) {
    if !physically_down {
        *sides = 0;
        input.buttons_down &= !buttons::CTRL;
    }
}

#[cfg(test)]
#[test]
fn a_long_ctrl_hold_ends_even_without_a_window_key_up() {
    let mut input = InputFrame { buttons_down: buttons::CTRL | buttons::SHIFT, ..Default::default() };
    let mut sides = 3;
    for _ in 0..10_000 { reconcile_ctrl_release(&mut input, &mut sides, true); }
    assert_eq!(sides, 3);
    reconcile_ctrl_release(&mut input, &mut sides, false);
    assert_eq!(input.buttons_down, buttons::SHIFT);
    assert_eq!(sides, 0);
    assert_eq!(input.buttons_pressed, 0);
}

struct WindowState {
    pending_snapshot: Option<crysirror_runtime::frame::PendingFrame>,
    render_snapshot: Option<crysirror_runtime::frame::RenderSnapshot>,
    presented_bitmap: Option<(u64, [u32; 2], crysirror_core::service::PresentationScale)>,
    snapshot_store: u64,
    snapshot_restored: u64,
    surface: wgpu::Surface<'static>,
    window: Arc<Window>,
    renderer: Renderer,
    config: wgpu::SurfaceConfiguration,
    minimized: bool,
    repaint: bool,
    window_policy: Option<(bool, bool)>,
    applied_fullscreen_request: Option<(u32, bool)>,
    fps_sample: (Instant, u32),
}
impl WindowState {
    fn configure_size(&mut self, size: PhysicalSize<u32>) -> Result<()> {
        let limit = self.renderer.gpu.device.limits().max_texture_dimension_2d;
        ensure!(
            size.width <= limit && size.height <= limit,
            "window exceeds GPU target dimensions"
        );
        self.config.width = size.width;
        self.config.height = size.height;
        self.surface
            .configure(&self.renderer.gpu.device, &self.config);
        self.repaint = true;
        log::info!(
            "window resized: {}x{} scale {}",
            size.width,
            size.height,
            self.window.scale_factor()
        );
        Ok(())
    }
}

pub struct App {
    core: Core,
    options: RunOptions,
    instance: wgpu::Instance,
    window: Option<WindowState>,
    audio: Audio,
    #[cfg(feature = "gamepad")]
    gamepad: Option<crate::gamepad::Backend>,
    input: InputFrame,
    ctrl_sides: u8,
    /// Held keys outside the buttons mask (`InputSourcesFrame::extended_keys`).
    extended_keys: u64,
    focused: bool,
    ime_composing: bool,
    text_input: crate::text_input::Presenter,
    frame_clock: FrameClock,
    presented: u64,
    native_monitor_frames: Vec<serde_json::Value>,
    replay_tick: u32,
    error: Option<anyhow::Error>,
    /// OS menu bar mirroring engine menu bars (default; opt out with
    /// `CRYSIRROR_ENGINE_MENU=1` for the engine-drawn bar).
    native_menu: Option<crate::native_menu::NativeMenu>,
    #[cfg(any(target_os="macos",target_os="windows",target_os="linux"))]
    settings: crate::settings::Host,
    cursor: crate::cursor::CursorPresenter,
}

/// What a movie advances between frames: the bare runtime, or an engine
/// App whose scripts keep running.
pub trait MovieSource {
    fn advance(&mut self, step_ms: u64) -> Result<()>;
    fn prepare_capture(&mut self) -> Result<()> {
        Ok(())
    }
    fn runtime(&mut self) -> &mut Runtime;
}
impl MovieSource for Runtime {
    fn prepare_capture(&mut self) -> Result<()> {
        self.finish_vfx_offline()
    }
    fn advance(&mut self, step_ms: u64) -> Result<()> {
        self.tick(step_ms, crysirror_core::service::InputFrame::default())
    }
    fn runtime(&mut self) -> &mut Runtime {
        self
    }
}

/// Renders `frames` consecutive frames with one renderer (caches, TAA and
/// probe state carry over like a running game), advancing the source by
/// `step_ms` between them. `output` receives the last frame.
#[allow(clippy::too_many_arguments)]
pub fn movie_on(
    gpu: Arc<Gpu>,
    source: &mut dyn MovieSource,
    font: Option<&Path>,
    output: &Path,
    dir: &Path,
    frames: u32,
    step_ms: u64,
    rendering_path: RenderingPath,
) -> Result<serde_json::Value> {
    std::fs::create_dir_all(dir)?;
    let mut renderer = Renderer::new(
        gpu,
        // Developer diagnostic: the BGRA surface format of macOS windows.
        if std::env::var_os("CRYSIRROR_CAPTURE_BGRA").is_some() {
            wgpu::TextureFormat::Bgra8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8UnormSrgb
        },
    );
    renderer.set_rendering_path(rendering_path)?;
    load_fonts(source.runtime(), font)?;
    let mut last = None;
    let mut frame_samples = std::collections::VecDeque::new();
    for i in 0..frames {
        if i > 0 {
            source.advance(step_ms)?;
        }
        source.prepare_capture()?;
        let rt = source.runtime();
        let snapshot = rt.schedule_render_snapshot()?.wait(rt)?;
        renderer.set_profiler(rt.profiler.clone(), snapshot.frame);
        renderer.set_scene3d(snapshot.simple.as_ref())?;
        renderer.set_pbr_scene(snapshot.pbr)?;
        renderer.set_engine_frame(snapshot.layers)?;
        renderer.set_transition(snapshot.transition)?;
        let capture_start = Instant::now();
        let image = rt.assets.with_frame_surfaces(snapshot.surfaces, |assets| {
            renderer.capture(
                &snapshot.scene,
                assets,
                rt.project.canvas,
                rt.project.background,
            )
        })?;
        let capture_ms = capture_start.elapsed().as_secs_f64() * 1000.;
        if frame_samples.len() == 256 {
            frame_samples.pop_front();
        }
        frame_samples.push_back(serde_json::json!({"frame":i,"time_ms":rt.now_ms(),"capture_wall_ms":capture_ms,"world_entities":rt.host.engine.world.len(),"cpu_asset_bytes":rt.assets.tasks_inspect()["resident_bytes"],"rt":renderer.hardware_rt_stats(),"vfx":renderer.pbr().map(|p|p.vfx_stats())}));
        image
            .save_with_format(
                dir.join(format!("frame_{i:05}.png")),
                image::ImageFormat::Png,
            )
            .context("save movie frame")?;
        last = Some(image);
    }
    if let Some(image) = last {
        image.save_with_format(output, image::ImageFormat::Png)?;
    }
    Ok(
        serde_json::json!({"movie_frames": frames, "movie_dir": dir, "step_ms": step_ms,
        "hardware_rt_report":renderer.gpu.hardware_rt_report(),
        "hardware_rt_stats":renderer.hardware_rt_stats(),"vfx":renderer.pbr().map(|p|p.vfx_stats()),"programs":renderer.pbr().map(|p|p.program_stats()),"frame_samples":frame_samples,"frame_samples_dropped":frames.saturating_sub(256),"profile":renderer.profile_report_offline()?}),
    )
}
/// Explicit capture fence on the live renderer, retaining GPU simulation state.
pub(crate) fn capture_existing(
    renderer: &mut Renderer,
    rt: &mut Runtime,
    font: Option<&Path>,
    path: &Path,
) -> Result<serde_json::Value> {
    let previous = rt.assets.is_nonblocking();
    rt.assets.set_nonblocking(false);
    let result = capture_ready_with_renderer(renderer, rt, font, path);
    rt.assets.set_nonblocking(previous);
    result
}
fn capture_ready_with_renderer(
    renderer: &mut Renderer,
    rt: &mut Runtime,
    font: Option<&Path>,
    path: &Path,
) -> Result<serde_json::Value> {
    rt.finish_vfx_offline()?;
    let snapshot = rt.schedule_render_snapshot()?.wait(rt)?;
    renderer.set_profiler(rt.profiler.clone(), snapshot.frame);
    renderer.set_scene3d(snapshot.simple.as_ref())?;
    renderer.set_pbr_scene(snapshot.pbr)?;
    renderer.set_engine_frame(snapshot.layers)?;
    renderer.set_transition(snapshot.transition)?;
    load_fonts(rt, font)?;
    let scale = rt.host.engine.ui.capture_scale.map_or(1, |(_, scale)| scale);
    let image = rt.assets.with_frame_surfaces(snapshot.surfaces, |assets| {
        renderer.capture_scaled(
            &snapshot.scene,
            assets,
            rt.project.canvas,
            rt.project.background,
            scale,
        )
    })?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    image
        .save_with_format(path, image::ImageFormat::Png)
        .with_context(|| format!("save {}", path.display()))?;
    // Resource reports and encoded-work counters accompany the captured frame;
    // capability advertisement alone is not evidence that rays were dispatched.
    let mut stats = match renderer.pbr() {
        Some(p) => {
            let (l, r, v, g) = (p.lod_stats(), p.probe_stats(), p.vsm_stats(), p.gi_stats());
            serde_json::json!({
                "geometry_lod": {"primitives": l.lod_primitives, "source_triangles": l.source_triangles,
                    "drawn_triangles": l.drawn_triangles, "clusters_drawn": l.clusters_drawn},
                "reflection_probes": {"submitted": r.submitted, "active": r.active},
                "virtual_shadows": {"requested": v.requested, "resident": v.resident, "rendered": v.rendered, "dropped": v.dropped, "invalidations": v.invalidations},
                "irradiance_volume": {"probes": g.probes, "refreshed": g.refreshed, "total_refreshed": g.total_refreshed, "sweeps": g.sweeps, "converged": g.converged},
                "vfx": p.vfx_stats(),
                "programs": p.program_stats(),
            })
        }
        None => serde_json::json!({}),
    };
    stats["profile"] = renderer.profile_report_offline()?;
    stats["hardware_rt_report"] = serde_json::to_value(renderer.gpu.hardware_rt_report())?;
    stats["hardware_rt_stats"] = renderer
        .hardware_rt_stats()
        .unwrap_or(serde_json::Value::Null);
    Ok(stats)
}
impl App {
    pub fn run(mut core: Core, options: RunOptions) -> Result<()> {
        let audio = Audio::new(options.muted);
        #[cfg(feature = "gamepad")]
        let gamepad = match crate::gamepad::Backend::new() {
            Ok(backend) => Some(backend),
            Err(error) => {
                log::warn!("gamepad backend unavailable: {error:#}; keyboard/mouse remain active");
                None
            }
        };
        #[cfg(target_os = "windows")]
        let event_loop = {
            use winit::platform::windows::EventLoopBuilderExtWindows;
            EventLoop::builder()
                .with_msg_hook(crate::native_menu::accelerator_hook)
                .build()?
        };
        #[cfg(target_os = "macos")]
        let event_loop = {
            use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
            EventLoop::builder()
                .with_activation_policy(ActivationPolicy::Regular)
                .with_default_menu(false)
                .build()?
        };
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let event_loop = EventLoop::new()?;
        if options.frames.is_none() {
            core.rt().enable_task_driven_presentation();
        }
        let frame_clock = FrameClock::new(Instant::now(), core.rt().now_ms());
        let mut app = Self {
            core,
            options,
            instance: wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(
                Box::new(event_loop.owned_display_handle()),
            )),
            window: None,
            audio,
            #[cfg(feature = "gamepad")]
            gamepad,
            input: InputFrame::default(),
            ctrl_sides: 0,
            extended_keys: 0,
            focused: true,
            ime_composing: false,
            text_input: Default::default(),
            frame_clock,
            presented: 0,
            native_monitor_frames: Vec::new(),
            replay_tick: 0,
            native_menu: None,
            #[cfg(any(target_os="macos",target_os="windows",target_os="linux"))]
            settings: crate::settings::Host::new()?,
            cursor: Default::default(),
            error: None,
        };
        let event_result = event_loop.run_app(&mut app);
        let shutdown_result = app.core.shutdown(&mut app.audio);
        event_result?;
        shutdown_result?;
        if let Some(path) = &app.options.profile_path {
            let mut report = match &mut app.window {
                Some(w) => {
                    let mut r = w.renderer.profile_report_offline()?;
                    r["hardware_rt_stats"] = w
                        .renderer
                        .hardware_rt_stats()
                        .unwrap_or(serde_json::Value::Null);
                    r
                }
                None => serde_json::json!({"timings":app.core.rt().profiler.snapshot()}),
            };
            let mut trace = report
                .as_object_mut()
                .and_then(|m| m.remove("cpu_trace"))
                .unwrap_or_else(|| app.core.rt().profiler.chrome_trace());
            trace["engine_profile"] = report;
            if !app.native_monitor_frames.is_empty() {
                trace["native_monitor_frames"] = serde_json::Value::Array(
                    std::mem::take(&mut app.native_monitor_frames));
                let rt = app.core.rt();
                let state = rt.inspect();
                trace["native_monitor_final"] = serde_json::json!({
                    "presented": app.presented,
                    "simulation_tick": app.replay_tick,
                    "logical_canvas": rt.project.canvas,
                    "sessions": state["sessions"],
                    "layers": state["engine"]["layers"]["clients"],
                });
            }
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)?;
                }
            }
            std::fs::write(path, serde_json::to_vec(&trace)?)?;
        }
        match app.error {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
    fn committed_text(rt: &mut Runtime, text: &str) -> Result<()> {
        // winit KeyEvent.text also contains control-key text (Enter is "\r",
        // Backspace is U+0008). Those keys are delivered through InputFrame;
        // inserting them first would reject the UI batch and close the game.
        // Apply the same boundary to IME commits without weakening the shared
        // single-line UI contract or dropping printable text in a mixed commit.
        let multiline=rt.host.engine.ui.focused_multiline_field();
        // Enter's KeyEvent is handled by the input clock. Multicharacter IME
        // commits/paste may contain actual paragraphs; keep those in editors.
        let text: String = text.chars().filter(|c| !c.is_control()||multiline&&text.chars().count()>1&&matches!(c,'\n'|'\r'|'\t')).collect();
        if text.is_empty() {
            return Ok(());
        }
        if let Some(id) = rt.host.engine.ui.focus {
            if rt.host.engine.ui.focused_text_field() {
                crysirror_core::service::HostServices::submit_engine(
                    &mut rt.host,
                    crysirror_core::state::ClientId(id.owner),
                    1,
                    &serde_json::to_vec(
                        &serde_json::json!({"ui":[{"op":"insert_text","text":text}]}),
                    )?,
                )
                .map_err(|e| anyhow::anyhow!("{e}"))?;
                return Ok(());
            }
        }
        rt.host.text_input.commit(&text)?;
        Ok(())
    }
    fn init(&mut self, el: &ActiveEventLoop) -> Result<()> {
        if self.window.is_some() {
            return Ok(());
        }
        // Native adapters retain their first-use resource/wait contract until
        // they explicitly integrate asynchronous readiness fences.
        let progressive = self
            .core
            .rt()
            .project
            .clients
            .iter()
            .all(|client| client.adapter == "crysirror-script-v1");
        self.core.rt().assets.set_nonblocking(progressive);
        self.core.rt().set_audio_nonblocking(true);
        let canvas = if self.core.rt().native_monitor_boot_requested() {
            let monitor = el.primary_monitor().context("native game requires a physical monitor")?;
            let size = monitor.size();
            ensure!((1..=8192).contains(&size.width) && (1..=8192).contains(&size.height),
                "native monitor dimensions exceed the game canvas limit");
            [size.width, size.height]
        } else {
            self.core.rt().project.canvas
        };
        let window = Arc::new(
            el.create_window(
                Window::default_attributes()
                    .with_title(format!("CrySirror | {}", self.core.rt().project.name))
                    // Game canvas dimensions are pixels, not desktop points.
                    // Start at native resolution even on a Retina display.
                    .with_inner_size(PhysicalSize::new(canvas[0], canvas[1]))
                    .with_resizable(true),
            )?,
        );
        window.set_ime_allowed(true);
        crysirror_scene::ui::theme::set_dark(window.theme() == Some(winit::window::Theme::Dark));
        self.core.rt().host.text_input.set_presenter_available(true);
        self.core.rt().host.text_input.focus(self.focused);
        crate::desktop_provider::install(self.core.rt(),true)?;
        self.focused = window.has_focus();
        self.core.rt().host.window_focused = Some(self.focused);
        self.core.rt().host.window_minimized=window.is_minimized();
        self.core.rt().host.window_maximized = Some(window.is_maximized());
        self.core.rt().host.window_fullscreen=Some(window_is_fullscreen(&window));
        self.core.rt().host.window_geometry=Some(crysirror_core::service::WindowGeometry{
            inner_size:[window.inner_size().width,window.inner_size().height],
            outer_size:[window.outer_size().width,window.outer_size().height],
            outer_position:window.outer_position().ok().map(|p|[p.x,p.y]),
        });
        // The display VMs size their windows against, in the same physical
        // pixel units as the game canvas. winit has no work-area query; the whole
        // monitor is reported as the work area.
        if let Some(monitor) = window.current_monitor().or_else(|| el.primary_monitor()) {
            let size = monitor.size();
            let (w, h) = (size.width, size.height);
            if w > 0 && h > 0 {
                self.core.rt().host.display = Some(crysirror_core::service::DisplayInfo {
                    screen: [w, h],
                    work: [0, 0, w as i32, h as i32],
                });
            }
        }
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        self.core.rt().admit_native_game_window();
        // Engine menu bars are presented by the OS menu bar, outside the
        // game canvas. CRYSIRROR_ENGINE_MENU=1 keeps the engine-drawn bar
        // inside the window (debugging).
        {
            let name = self.core.rt().project.name.clone();
            match crate::native_menu::NativeMenu::new(&name, &window) {
                Ok(menu) => self.native_menu = Some(menu),
                Err(e) => log::warn!("native menu bar unavailable: {e:#}"),
            }
        }
        #[cfg(any(target_os="macos",target_os="windows",target_os="linux"))]
        self.settings.initialize()?;
        let surface = self.instance.create_surface(window.clone())?;
        let gpu = Arc::new(pollster::block_on(Gpu::request_for(
            &self.instance,
            Some(&surface),
            self.options.rendering_path,
        ))?);
        log::info!("GPU: {:?}", gpu.adapter.get_info());
        let caps = surface.get_capabilities(&gpu.adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|format| format.is_srgb())
            .context("surface has no sRGB format")?;
        let size = window.inner_size();
        // Developer diagnostic: CRYSIRROR_SURFACE_CAPTURE=<png> saves the last
        // presented swapchain image of a `--frames` run.
        let surface_capture = std::env::var_os("CRYSIRROR_SURFACE_CAPTURE").is_some();
        let config = wgpu::SurfaceConfiguration {
            color_space: wgpu::SurfaceColorSpace::Auto,
            usage: if surface_capture {
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC
            } else {
                wgpu::TextureUsages::RENDER_ATTACHMENT
            },
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            // The engine frame is the window's final image: never let its
            // alpha composite with the desktop (krkr base layers carry alpha 0).
            alpha_mode: if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque) {
                wgpu::CompositeAlphaMode::Opaque
            } else {
                *caps.alpha_modes.first().context("surface alpha modes")?
            },
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&gpu.device, &config);
        log::info!(
            "window: inner {}x{} scale {} surface {}x{} {:?} alpha {:?} (alpha modes {:?})",
            size.width,
            size.height,
            window.scale_factor(),
            config.width,
            config.height,
            format,
            config.alpha_mode,
            caps.alpha_modes
        );
        let mut renderer = Renderer::new(gpu, format);
        self.core.rt().set_canvas_image_presenter(true);
        if std::env::var_os("CRYSIRROR_CPU_FRAME_HISTORY").is_none() {
            self.core.rt().host.mesh_frame_history = Some(renderer.mesh_frame_history_provider());
        }
        self.core.rt().host.program_device = Some(renderer.program_device_provider());
        renderer.set_scene3d(self.core.rt().render_scene3d()?.as_ref())?;
        renderer.set_pbr_scene(self.core.rt().render_pbr()?)?;
        renderer.set_rendering_path(self.options.rendering_path)?;
        load_fonts(self.core.rt(), self.options.font.as_deref())?;
        self.window = Some(WindowState {
            pending_snapshot: None,
            render_snapshot: None,
            presented_bitmap: None,
            snapshot_store: 0,
            snapshot_restored: 0,
            surface,
            window,
            renderer,
            config,
            minimized: false,
            repaint: true,
            fps_sample: (Instant::now(), 0),
            window_policy: None,
            applied_fullscreen_request: None,
        });
        self.core.rt().host.note_pointer_activity()?;
        self.frame_clock.reanchor(Instant::now());
        self.audio.resume()?;
        Ok(())
    }
    fn fail(&mut self, el: &ActiveEventLoop, error: anyhow::Error) {
        // Exit is asynchronous: queued events must not overwrite the first
        // fault with a subsequent lifecycle error from the same runtime.
        if self.error.is_none() {
            log::error!("{error:#}");
            self.error = Some(error);
        }
        el.exit();
    }
    fn save(&mut self) -> Result<()> {
        let bytes = self.core.rt().snapshot()?;
        std::fs::create_dir_all(&self.options.state_dir)?;
        // App-selected state root. VM writes still go through per-client capabilities.
        let dir = cap_dir(&self.options.state_dir)?;
        vfs::write_atomic(&dir, "quick.save", &bytes).map_err(|e| anyhow::anyhow!("{e}"))?;
        log::info!(
            "saved {}",
            self.options.state_dir.join("quick.save").display()
        );
        Ok(())
    }
    fn load(&mut self) -> Result<()> {
        let dir = cap_dir(&self.options.state_dir)?;
        let bytes = vfs::read_limited(&dir, "quick.save").map_err(|e| anyhow::anyhow!("{e}"))?;
        self.core.rt().restore(&bytes)?;
        if let Some(w) = &mut self.window { w.repaint = true; }
        self.input.buttons_pressed = 0;
        self.frame_clock = FrameClock::new(Instant::now(), self.core.rt().now_ms());
        log::info!("restored quick.save; audio restarts at sample zero");
        Ok(())
    }
    fn redraw(&mut self, el: &ActiveEventLoop) -> Result<()> {
        let profiler = self.core.rt().profiler.clone();
        let _redraw_span = profiler.span(profiler.frame(), "desktop.redraw");
        let Some(w) = self.window.as_mut() else {
            return Ok(());
        };
        if w.minimized {
            return Ok(());
        }
        self.audio.poll_device()?;
        if self.audio.device_opening() {
            w.window.request_redraw();
            return Ok(());
        }
        if !self.core.frame_pending(&self.audio) {
            let now = Instant::now();
            let (ms, presentation_ms) = self.frame_clock.sample(
                now,
                self.options.frames.is_some(),
                self.audio.device_opening_interval(now),
            );
            if let Some(menu) = &mut self.native_menu {
                let selection = menu.drain(&mut self.core.rt().host.engine.ui)?;
                #[cfg(any(target_os="macos",target_os="windows",target_os="linux"))]
                if selection.settings { self.settings.show(); }
                if selection.quit && !self.core.rt().request_close() {
                    el.exit();
                    return Ok(());
                }
            }
            #[cfg(windows)]
            if self.focused && self.input.buttons_down & buttons::CTRL != 0 {
                reconcile_ctrl_release(&mut self.input, &mut self.ctrl_sides, physical_ctrl_down());
            }
            #[allow(unused_mut)]
            let mut frame_input = self.input;
            #[cfg(any(target_os="macos",target_os="windows",target_os="linux"))]
            { frame_input = if self.settings.model.visible {InputFrame::default()} else {self.settings.model.keyboard(frame_input)?}; }
            let keyboard_input = frame_input;
            #[cfg(feature = "gamepad")]
            if let Some(gamepad) = &mut self.gamepad {
                let events = gamepad.poll()?;
                #[cfg(any(target_os="macos",target_os="windows",target_os="linux"))]
                let events = {
                    let mapped=self.settings.model.events(&events,gamepad.devices())?;
                    std::mem::take(&mut self.settings.lifecycle).into_values().chain(mapped).collect::<Vec<_>>()
                };
                gamepad.apply(&events)?;
                if let Core::Scripted(app) = &mut self.core {
                    for event in events {
                        if self.focused
                            || matches!(
                                event,
                                crysirror_engine::input_api::GamepadEvent::Connected { .. }
                                    | crysirror_engine::input_api::GamepadEvent::Disconnected { .. }
                            )
                        {
                            app.context().state()?.actions.inject_gamepad(event)?;
                        }
                    }
                }
                if self.focused {
                    frame_input = gamepad.navigation_frame(frame_input);
                }
            }
            if !self.focused {
                frame_input = InputFrame::default();
            }
            let mut sources=crysirror_core::service::InputSourcesFrame{keyboard_pointer:if self.focused{keyboard_input}else{InputFrame::default()},extended_keys:if self.focused{self.extended_keys}else{0},..Default::default()};
            #[cfg(feature="gamepad")]
            if let Some(gamepad)=&self.gamepad{sources.controller_backend=gamepad.ready;sources.controllers=if self.focused {gamepad.controller_samples()} else {vec![]};}
            #[cfg(any(target_os="macos",target_os="windows",target_os="linux"))]
            if self.settings.model.visible { sources.keyboard_pointer=InputFrame::default();sources.extended_keys=0;sources.controllers.clear();frame_input=InputFrame::default(); }
            if let Some(replay)=self.options.window_track.as_ref(){
                // Replay at simulation boundaries. Presentation and GPU-readiness
                // polls may occur more often; none may advance the track.
                frame_input=replay.at(self.replay_tick);
                sources=replay.sources_at(self.replay_tick,frame_input);
            }
            self.core.rt().host.publish_input_sources(sources)?;
            self.core.rt().host.presentation_clock_ms = presentation_ms;
            // A monitor-sized native game can start its normal script
            // cadence as soon as its real window exists, even when AppKit
            // is still withholding the first drawable from a background run.
            let first_tick = if self.core.rt().native_monitor_boot_requested() {
                self.replay_tick == 0
            } else {
                self.presented == 0
            };
            self.core.begin_tick(
                &mut self.audio,
                if first_tick { 0 } else { ms },
                frame_input,
            )?;
            self.replay_tick=self.replay_tick.saturating_add(1);
            self.input.buttons_pressed = 0;
        }
        materialize_canvases(&mut w.renderer, self.core.rt())?;
        let canvas=self.core.rt().project.canvas;
        self.text_input.sync(&w.window,&mut self.core.rt().host,canvas,[w.config.width,w.config.height])?;
        self.core.rt().host.engine.ui.pointer_surface=[w.config.width,w.config.height];
        self.core.rt().host.window_minimized=w.window.is_minimized();
        self.core.rt().host.window_maximized = Some(w.window.is_maximized());
        self.core.rt().host.window_fullscreen=Some(window_is_fullscreen(&w.window));
        self.core.rt().host.window_geometry=Some(crysirror_core::service::WindowGeometry{
            inner_size:[w.window.inner_size().width,w.window.inner_size().height],
            outer_size:[w.window.outer_size().width,w.window.outer_size().height],
            outer_position:w.window.outer_position().ok().map(|p|[p.x,p.y]),
        });
        let tick_ready=self.core.poll_tick(&mut self.audio)?;
        // Cursor visibility/animation follows live input even when a native
        // resource continuation is holding the scene presentation fence.
        if let Some((_, visible)) = self.core.rt().host.engine.ui.cursor {
            w.window.set_cursor_visible(visible);
        }
        self.cursor.sync(el, &w.window, &self.core.rt().host.engine.ui);
        if !tick_ready {
            w.window.request_redraw();
            return Ok(());
        }
        let exiting = self.core.should_exit();
        #[cfg(feature = "gamepad")]
        if let Some(gamepad) = &self.gamepad {
            // Synthetic input tracks never drive physical devices.
            let enabled = self.focused && !w.minimized && self.options.window_track.is_none();
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            let enabled = enabled && !self.settings.model.visible;
            gamepad.set_rumble(if enabled && !exiting {
                self.core.rt().host.controller_rumble()
            } else {
                Default::default()
            });
        }
        if exiting {
            el.exit();
        }
        if let Some(menu) = &mut self.native_menu {
            menu.sync(&mut self.core.rt().host.engine.ui)?;
        }
        // KiriKiri setCursorPos: move the OS pointer to a canvas position.
        if let Some((_, [x, y])) = self.core.rt().host.engine.ui.pointer_warp.take() {
            let canvas = self.core.rt().project.canvas;
            let mode=self.core.rt().host.engine.ui.presentation_scale.map(|(_,mode)|mode).unwrap_or_default();
            let vp = Viewport::with_mode(canvas, [w.config.width, w.config.height],mode);
            let wx = f64::from(vp.x) + f64::from(x) / f64::from(canvas[0]) * f64::from(vp.width);
            let wy = f64::from(vp.y) + f64::from(y) / f64::from(canvas[1]) * f64::from(vp.height);
            if let Err(e) = w.window.set_cursor_position(winit::dpi::PhysicalPosition::new(wx, wy)) {
                log::warn!("pointer warp: {e}");
            }
        }
        let fullscreen_request = self.core.rt().host.engine.ui.fullscreen;
        if w.applied_fullscreen_request != fullscreen_request {
            w.applied_fullscreen_request = fullscreen_request;
            if let Some((_, enabled)) = fullscreen_request
                && window_is_fullscreen(&w.window) != enabled
            {
                // AppKit changes Spaces asynchronously. Reissuing the request
                // during that animation can alternate fullscreen and windowed.
                apply_game_fullscreen(&w.window, enabled);
                log::debug!("applied game fullscreen request {enabled}");
            }
        }
        #[cfg(target_os = "windows")]
        if let Some(menu) = &mut self.native_menu {
            menu.sync_fullscreen(window_is_fullscreen(&w.window))?;
        }
        if let Some((_, policy)) = self.core.rt().host.engine.ui.window_policy {
            let decorated = window_decorations(
                policy.decorated,
                window_is_fullscreen(&w.window),
                self.options.allow_borderless,
            );
            // The desktop player permits resizing the presentation independently
            // of the native VM's retained window style. Canvas coordinates and
            // pointer mapping keep the original game's resolution.
            let next = (decorated, true);
            if w.window_policy != Some(next) {
                w.window.set_decorations(decorated);
                w.window.set_resizable(true);
                log::info!(
                    "window policy: requested decorations={}, applied decorations={}, requested resizable={}, applied resizable=true",
                    policy.decorated, decorated, policy.resizable
                );
                w.window_policy = Some(next);
            }
        }
        if let Some((_, topmost)) = self.core.rt().host.engine.ui.window_requests.topmost.take() {
            use winit::window::WindowLevel;
            w.window.set_window_level(if topmost { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal });
            log::debug!("applied native game window topmost={topmost}");
        }
        // The window owner applies shared logical requests after fullscreen and
        // decoration changes. Native VMs never own a winit window or DPI state.
        if let Some((_,size))=self.core.rt().host.engine.ui.window_requests.size.take(){
            let _=w.window.request_inner_size(winit::dpi::PhysicalSize::new(size[0],size[1]));
        }
        if let Some((_, icon)) = self.core.rt().host.engine.ui.window_requests.icon.take() {
            let icon = winit::window::Icon::from_rgba(icon.rgba, icon.size[0], icon.size[1])?;
            w.window.set_window_icon(Some(icon));
        }
        if let Some((_,position))=self.core.rt().host.engine.ui.window_requests.position.take(){
            w.window.set_outer_position(winit::dpi::PhysicalPosition::new(position[0],position[1]));
        }
        if let Some((_,visible))=self.core.rt().host.engine.ui.window_requests.visible.take(){w.window.set_visible(visible);}
        if let Some((_,minimized))=self.core.rt().host.engine.ui.window_requests.minimized.take(){w.window.set_minimized(minimized);}
        if self.core.rt().host.engine.ui.window_requests.drag.take().is_some(){
            w.window.drag_window().context("native window drag request")?;
        }
        if self.core.rt().host.engine.ui.window_requests.reset_shape.take().is_some(){w.window.set_transparent(false);}
        if let Some((_,[x,y,width,height]))=self.core.rt().host.engine.ui.window_requests.ime_cursor_area.take(){
            let canvas=self.core.rt().project.canvas;
            let mode=self.core.rt().host.engine.ui.presentation_scale.map(|(_,mode)|mode).unwrap_or_default();
            let vp=Viewport::with_mode(canvas,[w.config.width,w.config.height],mode);
            let sx=f64::from(vp.width)/f64::from(canvas[0]);let sy=f64::from(vp.height)/f64::from(canvas[1]);
            w.window.set_ime_cursor_area(winit::dpi::PhysicalPosition::new(f64::from(vp.x)+f64::from(x)*sx,f64::from(vp.y)+f64::from(y)*sy),
                winit::dpi::PhysicalSize::new((f64::from(width)*sx).ceil().max(1.) as u32,(f64::from(height)*sy).ceil().max(1.) as u32));
        }
        if let Some((_, title)) = &self.core.rt().host.engine.ui.title {
            w.window.set_title(title);
        }
        // On Windows, changing styles, the menu or fullscreen can resize the
        // client synchronously. The queued Resized event arrives only after
        // this redraw. Do not present the old swapchain stretched for one frame.
        #[cfg(target_os = "windows")]
        {
            let size = w.window.inner_size();
            if size.width == 0 || size.height == 0 {
                return Ok(());
            }
            if (size.width, size.height) != (w.config.width, w.config.height) {
                w.configure_size(size)?;
            }
        }
        let rt = self.core.rt();
        // A profile with explicit finite replay is a simulation diagnostic.
        // Some background WindowServer sessions create the physical window
        // but never deliver a drawable (ordinary fixed-size games are also
        // affected). Keep this monitor-only readback bounded by the requested
        // input ticks and label presented frames independently.
        if self.options.profile_path.is_some() && self.options.frames.is_some()
            && self.options.window_track.is_some() && rt.native_monitor_boot_requested()
        {
            if (self.replay_tick % 15 == 0 || rt.vm_sessions_halted())
                && self.native_monitor_frames.len() < 12
                && self.native_monitor_frames.last().and_then(|f| f["simulation_tick"].as_u64())
                    != Some(u64::from(self.replay_tick))
            {
                let state = rt.inspect();
                self.native_monitor_frames.push(serde_json::json!({
                    "presented": self.presented,
                    "simulation_tick": self.replay_tick,
                    "logical_canvas": rt.project.canvas,
                    "surface": [w.config.width,w.config.height],
                    "sessions": state["sessions"],
                    "layers": state["engine"]["layers"]["clients"],
                }));
            }
            if self.options.frames.is_some_and(|limit| u64::from(self.replay_tick) >= limit)
                || rt.vm_sessions_halted()
            {
                if let Some(path) = &self.options.capture {
                    capture_existing(&mut w.renderer, rt, self.options.font.as_deref(), path)?;
                }
                el.exit();
                return Ok(());
            }
        }
        if w.snapshot_store != rt.assets.store_id() || w.snapshot_restored != rt.restored {
            w.pending_snapshot = None;
            w.render_snapshot = None;
            w.presented_bitmap = None;
            w.snapshot_store = rt.assets.store_id();
            w.snapshot_restored = rt.restored;
        }
        if let Some(pending) = &mut w.pending_snapshot {
            if let Some(snapshot) = pending.poll(rt)? {
                w.render_snapshot = Some(snapshot);
                w.pending_snapshot = None;
            }
        }
        // Start the successor as soon as the previous extraction is consumed.
        // Workers can extract it while the completed picture is presented.
        if w.pending_snapshot.is_none()
            && (w.render_snapshot.is_none() || !rt.presentation_pending())
        {
            w.pending_snapshot = Some(rt.schedule_render_snapshot()?);
        }
        let Some(snapshot) = &w.render_snapshot else {
            return Ok(());
        };
        let surface_size = [w.config.width, w.config.height];
        let scale = rt.host.engine.ui.presentation_scale.map(|(_, mode)| mode).unwrap_or_default();
        let bitmap = (snapshot.frame, surface_size, scale);
        // A parked bitmap transaction keeps the previous complete frame.
        // Windows already has that frame. Advance input and VM work above
        // without preparing and presenting the same 2D picture again.
        if cfg!(target_os = "windows")
            && self.options.frames.is_none()
            && rt.presentation_pending()
            && snapshot.simple.is_none()
            && snapshot.pbr.is_none()
            && snapshot.transition.is_none()
            && w.presented_bitmap == Some(bitmap)
        {
            let _held = profiler.span(profiler.frame(), "desktop.hold_presented_bitmap");
            return Ok(());
        }
        w.renderer.set_profiler(rt.profiler.clone(), snapshot.frame);
        let acquire_span = profiler.span(profiler.frame(), "desktop.acquire");
        if !w.repaint && rt.frame_schedule().is_some_and(|hint| !hint.redraw) {
            return Ok(());
        }
        let (frame, reconfigure) = match w.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => (frame, false),
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => (frame, true),
            wgpu::CurrentSurfaceTexture::Lost => {
                w.repaint = true;
                w.surface = self.instance.create_surface(w.window.clone())?;
                w.surface.configure(&w.renderer.gpu.device, &w.config);
                w.presented_bitmap = None;
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                w.repaint = true;
                w.surface.configure(&w.renderer.gpu.device, &w.config);
                w.presented_bitmap = None;
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                bail!("surface acquisition validation failed")
            }
        };
        drop(acquire_span);
        let view = frame.texture.create_view(&Default::default());
        let rt = self.core.rt();
        let render_span = profiler.span(profiler.frame(), "desktop.render");
        w.renderer.set_presentation_scale(scale);
        w.renderer.set_scene3d(snapshot.simple.as_ref())?;
        w.renderer.set_pbr_scene(snapshot.pbr.clone())?;
        w.renderer.set_engine_frame(snapshot.layers.clone())?;
        w.renderer.set_transition(snapshot.transition.clone())?;
        rt.assets
            .with_frame_surfaces(snapshot.surfaces.clone(), |assets| {
                w.renderer.render(
                    &snapshot.scene,
                    assets,
                    RenderTarget {
                        view: &view,
                        size: surface_size,
                    },
                    rt.project.canvas,
                    rt.project.background,
                )
            })?;
        drop(render_span);
        if self.options.frames.is_some_and(|limit| self.presented + 1 >= limit) {
            if let Some(path) = std::env::var_os("CRYSIRROR_SURFACE_CAPTURE") {
                w.renderer
                    .read_texture(&frame.texture, w.config.width, w.config.height)?
                    .save_with_format(&path, image::ImageFormat::Png)?;
            }
        }
        w.window.pre_present_notify();
        {
            let _present_span = profiler.span(profiler.frame(), "desktop.present");
            w.renderer.gpu.queue.present(frame);
            w.repaint = false;
        }
        w.presented_bitmap = Some(bitmap);
        if reconfigure {
            w.surface.configure(&w.renderer.gpu.device, &w.config);
            w.presented_bitmap = None;
        }
        let now = Instant::now();
        w.fps_sample.1 += 1;
        let elapsed = now.duration_since(w.fps_sample.0).as_secs_f64();
        if elapsed >= 1.0 {
            rt.host.presentation_fps = Some((f64::from(w.fps_sample.1) / elapsed).round() as u32);
            w.fps_sample = (now, 0);
        }
        self.presented += 1;
        if self.presented % 120 == 0 {
            log::debug!("presented {} frames", self.presented);
        }
        if self
            .options
            .frames
            .is_some_and(|limit| self.presented >= limit)
        {
            if let Some(path) = &self.options.capture {
                capture_existing(
                    &mut w.renderer,
                    self.core.rt(),
                    self.options.font.as_deref(),
                    path,
                )?;
            }
            el.exit();
        }
        Ok(())
    }
    fn event(&mut self, el: &ActiveEventLoop, event: WindowEvent) -> Result<()> {
        #[cfg(any(target_os="macos",target_os="windows",target_os="linux"))]
        if self.settings.model.visible && matches!(&event, WindowEvent::KeyboardInput{..}|WindowEvent::Ime(_)|WindowEvent::MouseInput{..}|WindowEvent::MouseWheel{..}|WindowEvent::ModifiersChanged(_)|WindowEvent::CursorMoved{..}|WindowEvent::CursorEntered{..}|WindowEvent::CursorLeft{..}) { return Ok(()); }
        if self.error.is_some() {
            el.exit();
            return Ok(());
        }
        if matches!(event, WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
            | WindowEvent::Occluded(false) | WindowEvent::Focused(true))
            && let Some(window) = self.window.as_mut()
        {
            window.repaint = true;
        }
        match event {
            // A running game may confirm or save first; it halts when done.
            WindowEvent::CloseRequested => {
                if !self.core.rt().request_close() {
                    el.exit();
                }
            }
            WindowEvent::RedrawRequested => self.redraw(el)?,
            WindowEvent::Resized(size) => {
                let now = Instant::now();
                if let Some(w) = self.window.as_mut() {
                    // Several intermediate non-client sizes may already be
                    // queued behind the synchronous fullscreen change.
                    #[cfg(target_os = "windows")]
                    if size.width != 0 && size.height != 0 && size != w.window.inner_size() {
                        return Ok(());
                    }
                    let restoring = w.minimized;
                    if w.minimized {
                        self.frame_clock.reanchor(now);
                    } else {
                        self.frame_clock
                            .finish_active_interval(now, self.audio.device_opening_interval(now));
                    }

                    w.presented_bitmap = None;
                    w.minimized = size.width == 0 || size.height == 0;
                    if !w.minimized
                        && (!cfg!(target_os = "windows")
                            || restoring
                            || (size.width, size.height) != (w.config.width, w.config.height))
                    {
                        w.configure_size(size)?;
                    }
                }
            }
            WindowEvent::Occluded(false) => {
                if let Some(w) = self.window.as_mut() {
                    w.presented_bitmap = None;
                }
            }
            WindowEvent::ThemeChanged(theme) => {
                crysirror_scene::ui::theme::set_dark(theme == winit::window::Theme::Dark);
                if let Some(w) = self.window.as_ref() { w.window.request_redraw(); }
            }
            WindowEvent::Focused(focused) => {
                self.focused = focused;
                #[cfg(any(target_os="macos",target_os="windows",target_os="linux"))]
                if !self.settings.model.visible { self.settings.model.reset_controls(); }
                self.core.rt().host.text_input.focus(focused);
                if !focused { self.ime_composing=false; }
                self.core.rt().host.window_focused = Some(focused);
                if let Some(w) = self.window.as_ref() {
                    self.core.rt().host.window_minimized = w.window.is_minimized();
                    self.core.rt().host.window_maximized = Some(w.window.is_maximized());
                }
                self.input = InputFrame::default();
                self.extended_keys = 0;
                self.ctrl_sides = 0;
                #[cfg(feature = "gamepad")]
                if let Some(backend) = &mut self.gamepad {
                    backend.reset_navigation();
                }
                if let Core::Scripted(app) = &mut self.core {
                    let actions = &mut app.context().state()?.actions;
                    actions.reset_devices();
                    actions.cancel_rebind();
                }
            }
            WindowEvent::ModifiersChanged(modifiers) if self.focused => {
                // A native menu can consume the physical key-up. Reconcile
                // the logical Ctrl level with the window's modifier state.
                let down = modifiers.state().control_key();
                #[cfg(windows)]
                let down = down && physical_ctrl_down();
                if !down { self.ctrl_sides = 0; }
                update_button(&mut self.input, buttons::CTRL, down);
            }
            WindowEvent::Ime(winit::event::Ime::Preedit(text, cursor)) => {
                self.ime_composing = !text.is_empty();
                let rt=self.core.rt();
                if !rt.host.engine.ui.focused_text_field(){rt.host.text_input.preedit(&text,cursor)?;}else{rt.host.text_input.preedit("",None)?;}
            }
            WindowEvent::Ime(winit::event::Ime::Commit(text)) => {
                let rt=self.core.rt();
                if rt.host.engine.ui.focused_text_field() || !rt.host.text_input.commit(&text)? {Self::committed_text(rt, &text)?;}
                self.ime_composing = false;
            }
            WindowEvent::Ime(winit::event::Ime::Enabled) => {
                self.core.rt().host.text_input.ime_enabled(true);
            }
            WindowEvent::Ime(winit::event::Ime::Disabled) => {
                self.ime_composing = false;
                self.core.rt().host.text_input.ime_enabled(false);
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if !self.focused {
                    return Ok(());
                }
                let pressed = event.state == ElementState::Pressed;
                if pressed && !self.ime_composing {
                    let edit_key = match event.physical_key {
                        PhysicalKey::Code(KeyCode::ArrowLeft) => buttons::LEFT,
                        PhysicalKey::Code(KeyCode::ArrowRight) => buttons::RIGHT,
                        PhysicalKey::Code(KeyCode::ArrowUp) => buttons::UP,
                        PhysicalKey::Code(KeyCode::ArrowDown) => buttons::DOWN,
                        PhysicalKey::Code(KeyCode::Home) => buttons::HOME,
                        PhysicalKey::Code(KeyCode::End) => buttons::END,
                        PhysicalKey::Code(KeyCode::Delete) => buttons::DELETE,
                        PhysicalKey::Code(KeyCode::Backspace) => buttons::BACKSPACE,
                        PhysicalKey::Code(KeyCode::KeyA) => buttons::KEY_A,
                        _ => 0,
                    };
                    let modifiers = self.input.buttons_down & (buttons::SHIFT | buttons::CTRL);
                    if edit_key != 0 && self.core.rt().focused_editor_key(edit_key, modifiers)? {
                        return Ok(());
                    }
                }
                // KiriKiri owns the close decision. Consume this shortcut so
                // the same Escape cannot also dismiss the game's new dialog.
                if event.physical_key == PhysicalKey::Code(KeyCode::Escape)
                    && self.core.rt().project.clients.iter().any(|c| c.adapter == "krkr")
                    && !self.core.rt().host.engine.ui.focused_text_field()
                {
                    if pressed && !event.repeat && !self.ime_composing {
                        self.core.rt().request_close();
                    }
                    return Ok(());
                }
                if pressed && !self.ime_composing {
                    if let Some(text) = event.text.as_ref() {
                        Self::committed_text(self.core.rt(), text.as_str())?;
                    }
                }
                if let PhysicalKey::Code(code) = event.physical_key {
                    // Native save keys still reach InputFrame below. Do not run a second,
                    // unsupported desktop snapshot before the adapter can handle them.
                    let owned = self.core.rt().project.clients.iter()
                        .any(|client| owns_shortcut(&client.adapter, &client.game, code));
                    if let Some(shortcut) = desktop_shortcut(code, pressed, event.repeat, owned) {
                        match shortcut {
                            DesktopShortcut::Save => self.save()?,
                            DesktopShortcut::Load => self.load()?,
                            DesktopShortcut::Capture => {
                                let path = self.options.capture.clone().unwrap_or_else(|| {
                                    self.options.state_dir.join(format!(
                                        "capture-{}.png",
                                        self.core.rt().host.scene.frame()
                                    ))
                                });
                                if let Some(w) = &mut self.window {
                                    capture_existing(
                                        &mut w.renderer,
                                        self.core.rt(),
                                        self.options.font.as_deref(),
                                        &path,
                                    )?;
                                }
                            }
                        }
                    }
                    let bit = match code {
                        KeyCode::KeyW => Some(1 << 7),
                        KeyCode::KeyA => Some(1 << 8),
                        KeyCode::KeyS => Some(1 << 9),
                        KeyCode::KeyD => Some(1 << 10),
                        KeyCode::ShiftLeft | KeyCode::ShiftRight => Some(1 << 11),
                        KeyCode::ControlLeft | KeyCode::ControlRight => {
                            if !event.repeat {
                                let side = if code == KeyCode::ControlLeft { 1 } else { 2 };
                                if pressed { self.ctrl_sides |= side; } else { self.ctrl_sides &= !side; }
                                update_button(&mut self.input, buttons::CTRL, self.ctrl_sides != 0);
                            }
                            None
                        }
                        KeyCode::AltLeft | KeyCode::AltRight => Some(buttons::ALT),
                        KeyCode::KeyE => Some(1 << 13),
                        KeyCode::KeyQ => Some(1 << 14),
                        KeyCode::KeyF => Some(1 << 15),
                        KeyCode::KeyR => Some(1 << 18),
                        KeyCode::KeyC => Some(buttons::KEY_C),
                        KeyCode::KeyL => Some(buttons::KEY_L),
                        KeyCode::KeyZ => Some(buttons::KEY_Z),
                        KeyCode::KeyH => Some(buttons::KEY_H),
                        KeyCode::KeyI => Some(buttons::KEY_I),
                        KeyCode::KeyJ => Some(buttons::KEY_J),
                        KeyCode::KeyM => Some(buttons::KEY_M),
                        KeyCode::KeyV => Some(buttons::KEY_V),
                        KeyCode::KeyT => Some(buttons::KEY_T),
                        KeyCode::KeyB => Some(buttons::KEY_B),
                        KeyCode::KeyN => Some(buttons::KEY_N),
                        KeyCode::KeyG | KeyCode::KeyK | KeyCode::KeyO | KeyCode::KeyP | KeyCode::KeyU | KeyCode::KeyX | KeyCode::KeyY
                        | KeyCode::Minus | KeyCode::NumpadSubtract | KeyCode::Equal | KeyCode::NumpadAdd => {
                            use crysirror_core::service::extended_keys as k;
                            let bit = match code {
                                KeyCode::KeyG => k::KEY_G,
                                KeyCode::KeyK => k::KEY_K,
                                KeyCode::KeyO => k::KEY_O,
                                KeyCode::KeyP => k::KEY_P,
                                KeyCode::KeyU => k::KEY_U,
                                KeyCode::KeyX => k::KEY_X,
                                KeyCode::KeyY => k::KEY_Y,
                                KeyCode::Minus | KeyCode::NumpadSubtract => k::MINUS,
                                _ => k::PLUS,
                            };
                            if pressed { self.extended_keys |= bit } else { self.extended_keys &= !bit }
                            None
                        }
                        KeyCode::Delete => Some(buttons::DELETE),
                        KeyCode::Backspace => Some(buttons::BACKSPACE),
                        KeyCode::Home => Some(buttons::HOME),
                        KeyCode::End => Some(buttons::END),
                        KeyCode::PageUp => Some(buttons::PAGE_UP),
                        KeyCode::Insert=>Some(buttons::INSERT),
                        KeyCode::PageDown => Some(buttons::PAGE_DOWN),
                        KeyCode::Digit0 | KeyCode::Numpad0 => Some(buttons::KEY_0),
                        KeyCode::Digit1 | KeyCode::Numpad1 => Some(buttons::KEY_1),
                        KeyCode::Digit2 | KeyCode::Numpad2 => Some(buttons::KEY_2),
                        KeyCode::Digit3 | KeyCode::Numpad3 => Some(buttons::KEY_3),
                        KeyCode::Digit4 | KeyCode::Numpad4 => Some(buttons::KEY_4),
                        KeyCode::Digit5 | KeyCode::Numpad5 => Some(buttons::KEY_5),
                        KeyCode::Digit6 | KeyCode::Numpad6 => Some(buttons::KEY_6),
                        KeyCode::Digit7 | KeyCode::Numpad7 => Some(buttons::KEY_7),
                        KeyCode::Digit8 | KeyCode::Numpad8 => Some(buttons::KEY_8),
                        KeyCode::Digit9 | KeyCode::Numpad9 => Some(buttons::KEY_9),
                        KeyCode::F1 => Some(buttons::F1),
                        KeyCode::F2 => Some(buttons::F2),
                        KeyCode::F3 => Some(buttons::F3),
                        KeyCode::F4 => Some(buttons::F4),
                        KeyCode::F5 => Some(buttons::F5),
                        KeyCode::F6 => Some(buttons::F6),
                        KeyCode::F7 => Some(buttons::F7),
                        KeyCode::F8 => Some(buttons::F8),
                        KeyCode::F9 => Some(buttons::F9),
                        KeyCode::F10 => Some(buttons::F10),
                        KeyCode::F11 => Some(buttons::F11),
                        KeyCode::F12 => Some(buttons::F12),
                        _ => navigation_button(code),
                    };
                    if let Some(bit) = bit {
                        update_button(&mut self.input, bit, pressed);
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if self.focused {
                    let y = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y as f64,
                        MouseScrollDelta::PixelDelta(p) => p.y,
                    };
                    if y != 0.0 {
                        self.input.buttons_pressed |= if y > 0.0 {
                            buttons::WHEEL_UP
                        } else {
                            buttons::WHEEL_DOWN
                        };
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let bit = match button {
                    MouseButton::Left => Some(1 << 16),
                    MouseButton::Right => Some(1 << 17),
                    MouseButton::Middle => Some(buttons::MOUSE_MIDDLE),
                    _ => None,
                };
                if let Some(bit) = bit {
                    update_button(&mut self.input, bit, state == ElementState::Pressed);
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if let Some(w) = &self.window {
                    if !w.minimized {
                        let mode=self.core.rt().host.engine.ui.presentation_scale.map(|(_,mode)|mode).unwrap_or_default();
                        let vp = Viewport::with_mode(
                            self.core.rt().project.canvas,
                            [w.config.width, w.config.height],mode,
                        );
                        let [x, y] =
                            vp.pointer(position.x, position.y, self.core.rt().project.canvas);
                        self.core.rt().host.note_pointer_activity()?;
                        self.input.pointer_x = x;
                        self.input.pointer_y = y;
                        self.core.rt().host.pointer_observation = crysirror_core::service::PointerObservation {
                            position: Some([x, y]),
                            inside: Some(true),
                        };
                    }
                }
            }
            WindowEvent::CursorEntered { .. } => {
                self.core.rt().host.note_pointer_activity()?;
                self.core.rt().host.pointer_observation.inside = Some(true);
            }
            WindowEvent::CursorLeft { .. } => {
                self.core.rt().host.pointer_observation.inside = Some(false);
            }
            _ => {}
        }
        Ok(())
    }
}
fn cap_dir(path: &Path) -> Result<cap_std::fs::Dir> {
    Ok(cap_std::fs::Dir::open_ambient_dir(
        path,
        cap_std::ambient_authority(),
    )?)
}
impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if let Err(e) = self.init(el) {
            self.fail(el, e);
        }
    }
    fn suspended(&mut self, el: &ActiveEventLoop) {
        if self.window.as_ref().is_some_and(|w| !w.minimized) {
            let now = Instant::now();
            self.frame_clock
                .finish_active_interval(now, self.audio.device_opening_interval(now));
        }
        self.core.rt().host.text_input.set_presenter_available(false);
        self.text_input.reset();
        self.window = None;
        self.core.rt().host.window_focused = None;
        if let Err(error)=crate::desktop_provider::install(self.core.rt(),false){self.fail(el,error);return;}
        self.core.rt().host.window_minimized=None;
        self.core.rt().host.presentation_fps=None;
        self.core.rt().host.window_maximized = None;
        self.core.rt().host.window_fullscreen=None;
        self.core.rt().host.window_geometry=None;
        self.core.rt().host.pointer_observation = Default::default();
        if let Err(error) = self.audio.pause() {
            self.fail(el, error);
        }
        self.input = InputFrame::default();
        #[cfg(feature = "gamepad")]
        if let Some(backend) = &mut self.gamepad {
            backend.reset_navigation();
        }
        if let Core::Scripted(app) = &mut self.core {
            if let Ok(state) = app.context().state() {
                state.actions.reset_devices();
                state.actions.cancel_rebind();
            }
        }
    }
    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if self.window.as_ref().is_some_and(|w| w.window.id() == id) {
            if let Err(e) = self.event(el, event) {
                self.fail(el, e);
            }
        }
    }
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        #[cfg(any(target_os="macos",target_os="windows",target_os="linux"))]
        {
            if self.native_menu.as_mut().is_some_and(|m|m.settings_requested()){self.settings.show();}
            if self.settings.pump() {
                self.input=InputFrame::default();self.extended_keys=0;self.ctrl_sides=0;
                #[cfg(feature="gamepad")]
                if let Some(gamepad)=&mut self.gamepad{gamepad.reset_navigation();}
                if let Core::Scripted(app)=&mut self.core{if let Ok(state)=app.context().state(){state.actions.reset_devices();}}
            }
            #[cfg(feature="gamepad")]
            if self.settings.model.visible || self.window.as_ref().is_some_and(|w|w.minimized) {
                if let Some(gamepad)=&mut self.gamepad {
                    match gamepad.poll().and_then(|e|self.settings.model.events(&e,gamepad.devices())) {
                        Ok(events)=>{
                            if let Err(e)=gamepad.apply(&events){log::warn!("settings devices: {e:#}");}
                            for event in events{match event{
                                crysirror_engine::input_api::GamepadEvent::Connected{id,..}|crysirror_engine::input_api::GamepadEvent::Disconnected{id}=>{self.settings.lifecycle.insert(id,event);},_=>{}
                            }}
                        },
                        Err(e)=>self.settings.model.status=format!("Controller input unavailable: {e:#}"),
                    }
                }
            }
        }
        if self.error.is_some() {
            el.exit();
            return;
        }
        if let Err(error) = self.audio.poll_device() {
            self.fail(el, error);
            return;
        }
        let now = Instant::now();
        let can_wait = self.window.as_ref().is_some_and(|w| !w.minimized && !w.repaint)
            && !self.core.frame_pending(&self.audio) && !self.audio.device_opening();
        if can_wait && let Some(remaining) = {
            let rt = self.core.rt();
            rt.frame_schedule().map(|s| s.next_tick_ms.saturating_sub(rt.now_ms()))
        } {
            let wait = self.frame_clock.until_next_tick(now, remaining, self.audio.device_opening_interval(now));
            // Native application tasks share a millisecond poll loop. Only a
            // due task, an invalidated window or unfinished host work needs a redraw.
            el.set_control_flow(ControlFlow::WaitUntil(now + Duration::from_millis(1)));
            if wait.is_zero() && let Some(w) = &self.window {
                w.window.request_redraw();
            }
            return;
        }
        el.set_control_flow(ControlFlow::WaitUntil(
            Instant::now() + Duration::from_millis(16),
        ));
        if let Some(w) = &self.window {
            if !w.minimized {
                w.window.request_redraw();
            }
        }
    }
}

#[cfg(test)]
mod audio_frame_tests {
    use super::*;
    use crysirror_core::{
        service::{AudioParameters, AudioRequest, HostServices, PcmAudio},
        state::ClientId,
    };
    #[test]
    fn fit_pointer_keeps_button_centers_and_rejects_letterbox_edges() {
        let canvas = [1280, 720];
        for size in [[1280, 720], [1920, 1080], [2048, 1280], [2560, 1600], [1473, 971]] {
            let viewport = Viewport::fit(canvas, size);
            let scale = f64::from(size[0]) / 1280.;
            let top = (f64::from(size[1]) - 720. * scale) / 2.;
            for [x, y] in [[0, 0], [1279, 719], [1013, 332], [488, 202], [455, 549]] {
                let physical = [(f64::from(x) + 0.5) * scale, top + (f64::from(y) + 0.5) * scale];
                assert_eq!(viewport.pointer(physical[0], physical[1], canvas), [x, y]);
            }
            for outside in [top - 0.5, top + 720. * scale + 0.5] {
                assert_eq!(viewport.pointer(500., outside, canvas), [-1, -1]);
            }
        }
    }
    #[test]
    fn desktop_title_bar_policy_preserves_fullscreen_and_explicit_opt_out() {
        assert!(window_decorations(false, false, false));
        assert!(!window_decorations(false, false, true));
        assert!(!window_decorations(false, true, false));
        assert!(window_decorations(true, false, true));
    }
    fn runtime() -> (tempfile::TempDir, Runtime) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("assets")).unwrap();
        let path = dir.path().join("project.json");
        std::fs::write(&path,serde_json::to_vec(&serde_json::json!({"schema":2,"name":"desktop-mix","content_revision":"1","canvas":[64,64],"assets":"assets","clients":[{"name":"game","adapter":"crysirror-script-v1","game":"test"}]})).unwrap()).unwrap();
        let rt = Runtime::load(&path, &dir.path().join("state")).unwrap();
        (dir, rt)
    }
    #[test]
    fn fuyukuru_routes_save_keys_only_to_the_game() {
        for key in [KeyCode::F5, KeyCode::F9] {
            assert!(owns_shortcut("silky", "silky-fuyukuru-101", key));
            assert!(!owns_shortcut("silky", "other", key));
            assert!(!owns_shortcut("other", "silky-fuyukuru-101", key));
        }
        assert!(!owns_shortcut("silky", "silky-fuyukuru-101", KeyCode::F12));
        assert!(owns_shortcut("siglus", "other", KeyCode::F12));
    }

    #[test]
    fn physical_escape_reaches_the_game_once_per_press() {
        for siglus in [false, true] {
            let mut input = InputFrame::default();
            for (pressed, repeat, expected_edge) in [
                (true, false, true), (true, true, false), (false, false, false), (true, false, true),
            ] {
                assert_eq!(desktop_shortcut(KeyCode::Escape, pressed, repeat, siglus), None);
                input.buttons_pressed = 0;
                update_button(&mut input, navigation_button(KeyCode::Escape).unwrap(), pressed);
                assert_eq!(input.buttons_down & buttons::ESCAPE != 0, pressed);
                assert_eq!(input.buttons_pressed & buttons::ESCAPE != 0, expected_edge);
            }
        }
        assert_eq!(desktop_shortcut(KeyCode::F5, true, false, false), Some(DesktopShortcut::Save));
        assert_eq!(desktop_shortcut(KeyCode::F5, true, true, false), None);
        assert_eq!(desktop_shortcut(KeyCode::F5, true, false, true), None);
    }

    #[test]
    fn committed_controls_do_not_abort_text_entry_or_replace_key_actions() {
        use crysirror_scene::ui::{UiCommand, WidgetSpec};
        let (_dir, mut rt) = runtime();
        let client = ClientId(1);
        let field: WidgetSpec = serde_json::from_value(serde_json::json!({
            "id": 1, "kind": "text_field", "rect": [0, 0, 60, 20],
            "text": "", "max_length": 32, "font": "project-font"
        })).unwrap();
        rt.host.engine.ui.install(client, &[field]).unwrap();
        rt.host.engine.ui.apply_batch(client, &[UiCommand::Focus { id: 1 }]).unwrap();
        App::committed_text(&mut rt, "太郎😀e\u{301}").unwrap();
        for text in ["\r", "\n", "\r\n", "\u{8}", "\t", "\u{1b}", ""] {
            App::committed_text(&mut rt, text).unwrap();
        }
        assert_eq!(rt.host.engine.ui.get(1, 1).unwrap().text, "太郎😀e\u{301}");
        App::committed_text(&mut rt, "\r花\n子\t").unwrap();
        assert_eq!(rt.host.engine.ui.get(1, 1).unwrap().text, "太郎😀e\u{301}花子");
        rt.host.engine.ui.tick(InputFrame {
            buttons_pressed: buttons::BACKSPACE, ..Default::default()
        }, [64, 64]).unwrap();
        assert_eq!(rt.host.engine.ui.get(1, 1).unwrap().text, "太郎😀e\u{301}花");
        rt.host.engine.ui.tick(InputFrame::default(), [64, 64]).unwrap();
        rt.host.engine.ui.tick(InputFrame {
            buttons_pressed: buttons::ENTER, ..Default::default()
        }, [64, 64]).unwrap();
        assert_eq!(rt.host.engine.ui.events.last().unwrap().kind, "submit");
    }
    #[test]
    fn halted_data_scene_keeps_plain_and_scripted_windows_open() {
        let (_dir, mut rt) = runtime();
        rt.tick(0, InputFrame::default()).unwrap();
        assert!(rt.vm_sessions_halted());
        let mut core = Core::Plain(rt);
        assert!(!core.should_exit());
        // A data scene still allows the OS close action to close immediately.
        assert!(!core.rt().request_close());

        let (_dir, mut rt) = runtime();
        rt.tick(0, InputFrame::default()).unwrap();
        assert!(rt.vm_sessions_halted());
        let mut app = crysirror_engine::App::new(rt, "game").unwrap();
        app.init().unwrap();
        app.start().unwrap();
        let mut core = Core::Scripted(Box::new(app));
        assert!(!core.should_exit());
        if let Core::Scripted(app) = &mut core {
            app.context().state().unwrap().quit_requested = true;
        }
        assert!(core.should_exit());
    }
    #[test]
    fn native_game_still_closes_only_after_its_vm_halts() {
        use crysirror_core::vm::{VmAdapter, VmYield};
        use crysirror_runtime::{AdapterRegistry, model::ClientSpec, runtime::VmFactory};
        struct Native(bool);
        impl VmAdapter for Native {
            fn engine_id(&self) -> &'static str {
                "desktop-exit-test"
            }
            fn snapshot_schema(&self) -> u32 {
                1
            }
            fn step(
                &mut self,
                _: &mut dyn HostServices,
                _: InputFrame,
                _: u32,
            ) -> crysirror_core::Result<VmYield> {
                let yielded = if self.0 {
                    VmYield::Halted
                } else {
                    VmYield::WaitForInput
                };
                self.0 = true;
                Ok(yielded)
            }
            fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
                Ok(vec![])
            }
            fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
                Ok(())
            }
        }
        struct Factory;
        impl VmFactory for Factory {
            fn create(&self, _: ClientId, _: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
                Ok(Box::new(Native(false)))
            }
        }
        let (dir, rt) = runtime();
        let mut project = rt.project.clone();
        project.clients[0].adapter = "desktop-exit-test".into();
        let mut registry = AdapterRegistry::default();
        registry
            .register("desktop-exit-test", Arc::new(Factory))
            .unwrap();
        let rt = Runtime::with_registry(
            project,
            &dir.path().join("project.json"),
            &dir.path().join("native-state"),
            registry,
        )
        .unwrap();
        let mut core = Core::Plain(rt);
        core.rt().tick(0, InputFrame::default()).unwrap();
        assert!(!core.should_exit());
        core.rt().tick(16, InputFrame::default()).unwrap();
        assert!(core.should_exit());
    }
    fn verify(mut core: Core) {
        core.rt()
            .host
            .submit_audio(
                ClientId(1),
                AudioRequest::PlayPcm {
                    channel: 2,
                    source: PcmAudio::new(48000, vec![[0.125; 2]; 48000]).unwrap(),
                    parameters: AudioParameters::default(),
                },
            )
            .unwrap();
        let mut audio = Audio::new(true); // no window, output device or GPU
        let pool = core.rt().assets.cpu_tasks();
        let permits = (0..pool.stats().capacity)
            .map(|_| pool.reserve().unwrap())
            .collect::<Vec<_>>();
        core.begin_tick(&mut audio, 10, InputFrame::default())
            .unwrap();
        assert!(core.frame_pending(&audio));
        assert!(!core.poll_tick(&mut audio).unwrap());
        assert!(
            core.begin_tick(&mut audio, 10, InputFrame::default())
                .is_err()
        );
        assert_eq!(core.rt().now_ms(), 10);
        drop(permits);
        let limit = Instant::now() + Duration::from_secs(5);
        while !core.poll_tick(&mut audio).unwrap() {
            assert!(Instant::now() < limit);
            std::thread::yield_now();
        }
        assert!(!core.frame_pending(&audio));
        assert_eq!(
            core.rt()
                .host
                .audio_info(ClientId(1), 2)
                .unwrap()
                .unwrap()
                .age_frames,
            480
        );
        assert!(core.rt().host.take_pcm_output().is_empty());
        assert!(core.poll_tick(&mut audio).unwrap());
        assert_eq!(core.rt().now_ms(), 10);
        let permits = (0..pool.stats().capacity)
            .map(|_| pool.reserve().unwrap())
            .collect::<Vec<_>>();
        core.begin_tick(&mut audio, 10, InputFrame::default())
            .unwrap();
        assert!(core.frame_pending(&audio));
        core.shutdown(&mut audio).unwrap();
        assert!(!core.frame_pending(&audio));
        assert!(!core.rt().host.channel_audio.mixer.is_rendering());
        drop(permits);
    }
    #[cfg(feature = "audio")]
    #[test]
    fn opening_device_is_a_dependency_before_any_second_simulation_tick() {
        use crysirror_audio::pcm_output::*;
        use std::sync::{Arc, Condvar, Mutex, mpsc};
        struct Stream;
        impl OutputStream for Stream {}
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        struct Release(Arc<(Mutex<bool>, Condvar)>);
        impl Drop for Release {
            fn drop(&mut self) {
                *self.0.0.lock().unwrap() = true;
                self.0.1.notify_all();
            }
        }
        let release = Release(gate.clone());
        let (tx, rx) = mpsc::channel();
        let output = PcmOutput::with_backend(move |_: OutputConsumer, _: OutputSignals| {
            tx.send(())?;
            let lock = gate
                .1
                .wait_timeout_while(gate.0.lock().unwrap(), Duration::from_secs(5), |v| !*v)
                .unwrap();
            anyhow::ensure!(*lock.0, "authored opening gate timeout");
            OpenedOutput::new(
                OutputFormat {
                    sample_rate: 48000,
                    channels: 2,
                    sample_format: "f32".into(),
                },
                Stream,
            )
        });
        let watch = output.watch();
        let mut audio = Audio::with_output(output);
        let (_dir, rt) = runtime();
        let mut core = Core::Plain(rt);
        assert!(audio.device_opening_interval(Instant::now()).is_none());
        audio.sync_mixed(&[[0.25; 2]], false, 0).unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(audio.device_opening());
        let observed = Instant::now();
        let pending = audio.device_opening_interval(observed).unwrap();
        assert_eq!(pending.end, observed);
        assert!(
            core.begin_tick(&mut audio, 10, InputFrame::default())
                .is_err()
        );
        assert_eq!(core.rt().now_ms(), 0);
        drop(release);
        let deadline = Instant::now() + Duration::from_secs(5);
        while audio.device_opening() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        audio.poll_device().unwrap();
        let completed = audio.device_opening_interval(Instant::now()).unwrap();
        assert_eq!(completed.start, pending.start);
        assert!(completed.end >= observed);
        let after = completed.end + Duration::from_millis(10);
        let mut clock = FrameClock::new(completed.start, 0);
        assert_eq!(
            clock.sample(after, false, audio.device_opening_interval(after)),
            (10, Some(10))
        );
        core.begin_tick(&mut audio, 10, InputFrame::default())
            .unwrap();
        while !core.poll_tick(&mut audio).unwrap() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert_eq!(core.rt().now_ms(), 10);
        core.shutdown(&mut audio).unwrap();
        while !watch.is_closed() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
    }
    #[test]
    fn plain_desktop_uses_worker_frame_completion_and_preserves_clock_under_backpressure() {
        let (_dir, rt) = runtime();
        verify(Core::Plain(rt));
    }
    #[test]
    fn scripted_desktop_uses_worker_frame_completion_and_preserves_clock_under_backpressure() {
        let (_dir, rt) = runtime();
        let mut app = crysirror_engine::App::new(rt, "game").unwrap();
        app.init().unwrap();
        app.start().unwrap();
        verify(Core::Scripted(Box::new(app)));
    }
}
