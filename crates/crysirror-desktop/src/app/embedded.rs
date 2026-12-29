// SPDX-License-Identifier: MPL-2.0
//! Native view host. The session thread exclusively owns VM, renderer and audio;
//! UIKit/Android/SwiftUI submit bounded state, never touch a Runtime or GPU.
use super::{materialize_canvases, Audio, Core, CoreHost as _};
use anyhow::{Context, Result};
use crysirror_core::service::{DisplayInfo, InputFrame, buttons};
const MOUSE_BUTTONS: u64 = buttons::MOUSE_LEFT | buttons::MOUSE_RIGHT | buttons::MOUSE_MIDDLE;
const POINTER_EDGES: u64 = MOUSE_BUTTONS | buttons::WHEEL_UP | buttons::WHEEL_DOWN;
use crysirror_runtime::{Project, Runtime};
use crysirror_wgpu::{geometry::Viewport, Gpu, RenderTarget, Renderer};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    sync::{Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Options {
    pub game: PathBuf,
    // Only the native host may inject live capabilities.
    #[serde(skip)]
    pub provider: Option<Arc<dyn crysirror_network::RemoteStorage>>,
    #[serde(skip)]
    pub desktop: Option<Arc<dyn crysirror_core::service::DesktopProvider>>,
    #[serde(skip)]
    pub display_backends: Option<wgpu::Backends>,
    pub state_dir: PathBuf,
    #[serde(default)]
    pub font: Option<PathBuf>,
    #[serde(default)]
    pub nls: Option<String>,
    #[serde(default)]
    pub muted: bool,
    /// Explicit `pc2android-l10n.tsv` override artifact. Absent means no
    /// translation; no directory scan is performed.
    #[serde(default)]
    pub translation: Option<PathBuf>,
}
#[derive(Clone, Serialize)]
pub struct Status {
    pub phase: &'static str,
    pub message: String,
    pub frames: u64,
    pub text_focused: bool,
    pub text_dropped: u64,
    pub attached: bool,
    pub surface_generation: u64,
    /// Translation override counters; absent while no table is mounted.
    pub translation: Option<crysirror_runtime::translation::Status>,
}
impl Status {
    fn finish(&mut self, result: thread::Result<Result<()>>) {
        match result {
            Ok(Ok(())) => self.phase = "stopped",
            Ok(Err(error)) => {
                self.phase = "failed";
                self.message = format!("{error:#}");
            }
            Err(payload) => {
                self.phase = "failed";
                let reason = payload.downcast_ref::<String>().map(String::as_str)
                    .or_else(|| payload.downcast_ref::<&str>().copied())
                    .unwrap_or("non-string panic payload");
                self.message = format!("Native session panicked: {reason}");
            }
        }
    }
}

pub type SurfaceFactory =
    Box<dyn Fn(&wgpu::Instance) -> Result<wgpu::Surface<'static>> + Send + Sync + 'static>;
struct SurfaceRequest {
    generation: u64,
    factory: Option<SurfaceFactory>,
}
#[derive(Debug, PartialEq, Eq)]
enum TextEdit {
    Insert(String),
    Backspace(usize),
}
mod menus;
struct Mailbox {
    menus: menus::Menus,
    text_edits: Vec<TextEdit>,
    input_requested: u64,
    size: [u32; 2],
    pointer: [f64; 2],
    down: u64,
    host_sources: Option<crysirror_core::service::InputSourcesFrame>,
    host_events: Vec<crysirror_engine::input_api::GamepadEvent>,
    pressed: u64,
    pointer_activity: u64,
    paused: bool,
    /// The platform's multi-window observation; absent until reported.
    fullscreen: Option<bool>,
    stop: bool,
    close: bool,
    status: Status,
    surface_request: Option<SurfaceRequest>,
    surface_revision: u64,
    surface_in_use: Option<u64>,
    worker_done: bool,
}
struct Shared {
    state: Mutex<Mailbox>,
    changed: Condvar,
}
pub struct Session {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

pub fn probe(game: &std::path::Path) -> Result<Value> {
    if game.is_file() && game.extension().is_some_and(|s| s == "json") {
        let p = crate::load_project(game)?;
        let adapter = p.clients.first().map(|c| c.adapter.as_str()).unwrap_or("");
        return Ok(
            json!({"engine":adapter,"title":p.name,"nls_options":crate::nls::options(adapter)}),
        );
    }
    probe_source(crate::source_path::SourcePath::local(game))
}
pub fn probe_provider(provider: Arc<dyn crysirror_network::RemoteStorage>) -> Result<Value> {
    probe_source(crate::source_path::SourcePath::from_provider(provider))
}
fn probe_source(source: crate::source_path::SourcePath) -> Result<Value> {
    let plan = crate::detect::detect_source(&source)?;
    let adapter = plan.project["clients"][0]["adapter"].as_str().unwrap_or("");
    Ok(
        json!({"engine":plan.engine,"title":plan.project["name"],"nls_options":crate::nls::options(adapter)}),
    )
}
impl Session {
    /// The factory and its native view lease stay alive until generation 1 is
    /// detached, replaced, or the session stops. Runtime ownership is independent
    /// of Surface lifetime; replacing a view never recreates the VM.
    pub fn start(
        options: Options,
        size: [u32; 2],
        fullscreen: Option<bool>,
        surface: impl Fn(&wgpu::Instance) -> Result<wgpu::Surface<'static>> + Send + Sync + 'static,
    ) -> Result<Self> {
        anyhow::ensure!(
            size.iter().all(|n| *n > 0 && *n <= 16384),
            "native surface size"
        );
        let shared = Arc::new(Shared {
            state: Mutex::new(Mailbox {
                menus: Default::default(),
                size,
                pointer: [0.; 2],
                down: 0,
                host_sources: None,
                host_events: Vec::new(),
                pressed: 0,
                text_edits: Vec::new(),
                input_requested: 0,
                pointer_activity: 0,
                paused: false,
                fullscreen,
                stop: false,
                close: false,
                status: Status {
                    phase: "loading",
                    message: String::new(),
                    text_focused: false,
                    text_dropped: 0,
                    frames: 0,
                    attached: false,
                    surface_generation: 0,
                    translation: None,
                },
                surface_request: Some(SurfaceRequest {
                    generation: 1,
                    factory: Some(Box::new(surface)),
                }),
                surface_revision: 1,
                surface_in_use: None,
                worker_done: false,
            }),
            changed: Condvar::new(),
        });
        let state = shared.clone();
        let worker = thread::Builder::new()
            .name("crysirror-session".into())
            .spawn(move || {
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(options, &state)));
                let mut m = state.state.lock().unwrap_or_else(|p| p.into_inner());
                // run's stack (including any active native view lease) has
                // unwound before publishing the final retirement boundary.
                m.surface_request = None;
                m.surface_in_use = None;
                m.worker_done = true;
                m.status.attached = false;
                m.status.finish(result);
                state.changed.notify_all();
            })?;
        Ok(Self {
            shared,
            worker: Some(worker),
        })
    }
    pub fn attach(&self, size: [u32; 2], factory: SurfaceFactory) -> Result<u64> {
        anyhow::ensure!(
            size.iter().all(|n| *n > 0 && *n <= 16384),
            "native surface size"
        );
        let mut m = self.shared.state.lock().unwrap();
        anyhow::ensure!(!m.worker_done && !m.stop, "native session has stopped");
        let generation = m
            .surface_revision
            .checked_add(1)
            .context("surface generation exhausted")?;
        m.surface_revision = generation;
        m.size = size;
        m.down = 0;
        m.pressed = 0;
        let retired = m.surface_request.replace(SurfaceRequest {
            generation,
            factory: Some(factory),
        });
        drop(m);
        drop(retired);
        self.shared.changed.notify_all();
        Ok(generation)
    }
    /// Blocks only until this particular view is no longer used by the owner.
    /// Boot with no active surface can detach immediately. A late callback for
    /// an older generation never removes a newer pending/active view.
    pub fn detach(&self, generation: u64) -> Result<()> {
        anyhow::ensure!(generation > 0, "native surface generation");
        let mut m = self.shared.state.lock().unwrap();
        if m.surface_revision == generation && !m.worker_done {
            let revision = m
                .surface_revision
                .checked_add(1)
                .context("surface generation exhausted")?;
            m.surface_revision = revision;
            m.surface_request = Some(SurfaceRequest {
                generation: revision,
                factory: None,
            });
            m.down = 0;
            m.pressed = 0;
            self.shared.changed.notify_all();
        }
        while m.surface_in_use == Some(generation) && !m.worker_done {
            m = self.shared.changed.wait(m).unwrap();
        }
        Ok(())
    }
    pub fn text(&self, text: &str) {
        if text.len() > 4096 {
            let mut m = self.shared.state.lock().unwrap();
            m.status.text_dropped = m.status.text_dropped.saturating_add(1);
            return;
        }
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        if text.is_empty() {
            return;
        }
        let mut m = self.shared.state.lock().unwrap();
        if m.paused || !m.status.attached {
            m.status.text_dropped = m.status.text_dropped.saturating_add(1);
            return;
        }
        if let Some(TextEdit::Insert(existing)) = m.text_edits.last_mut() {
            if existing.len().saturating_add(text.len()) <= 4096 {
                existing.push_str(&text);
                self.shared.changed.notify_one();
                return;
            }
        }
        if m.text_edits.len() >= 128 {
            m.text_edits.remove(0);
            m.status.text_dropped = m.status.text_dropped.saturating_add(1);
        }
        m.text_edits.push(TextEdit::Insert(text));
        self.shared.changed.notify_one();
    }
    /// Platform input-method backspace (one or more Unicode scalars). Queued
    /// alongside [`Self::text`] so rapid/multi-char deletes and subsequent
    /// commits preserve exact arrival order without bitmask coalescing.
    pub fn backspace(&self, count: usize) {
        let count = count.min(256);
        if count == 0 {
            return;
        }
        let mut m = self.shared.state.lock().unwrap();
        if m.paused || !m.status.attached {
            m.status.text_dropped = m.status.text_dropped.saturating_add(1);
            return;
        }
        if let Some(TextEdit::Backspace(existing)) = m.text_edits.last_mut() {
            *existing = existing.saturating_add(count).min(256);
        } else {
            if m.text_edits.len() >= 128 {
                m.text_edits.remove(0);
                m.status.text_dropped = m.status.text_dropped.saturating_add(1);
            }
            m.text_edits.push(TextEdit::Backspace(count));
        }
        self.shared.changed.notify_one();
    }
    /// Tell the platform shell whether a text field is waiting for keys, so it
    /// can show or hide its soft keyboard.
    pub fn text_input_state(&self) -> serde_json::Value {
        let mut m = self.shared.state.lock().unwrap();
        let wanted = m.input_requested > 0;
        m.input_requested = 0;
        serde_json::json!({"wanted": wanted, "focused": m.status.text_focused})
    }
    /// Opt in to host-rendered bars. Context menus stay with the engine.
    pub fn menu_state(&self, known: u64) -> Value {
        self.shared.state.lock().unwrap().menus.snapshot(known)
    }
    pub fn select_menu(&self, revision: u64, owner: u32, bar: u32, item: u32) -> bool {
        let mut m = self.shared.state.lock().unwrap();
        !m.paused && !m.stop && m.menus.enqueue(revision, owner, bar, item)
    }
    pub fn status(&self) -> Status {
        self.shared.state.lock().unwrap().status.clone()
    }
    pub fn resize(&self, width: u32, height: u32) {
        let mut m = self.shared.state.lock().unwrap();
        m.size = [width.min(16384), height.min(16384)];
        self.shared.changed.notify_one();
    }
    pub fn input(&self, x: f64, y: f64, down: u64) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        let mut m = self.shared.state.lock().unwrap();
        if m.paused || !m.status.attached {
            return;
        }
        if m.pointer != [x, y] || m.down != down {
            m.pointer_activity = m.pointer_activity.wrapping_add(1);
        }
        m.pointer = [x, y];
        m.pressed |= down & !m.down;
        m.down = down;
        self.shared.changed.notify_one();
    }
    /// Native desktop shell publishes checked per-device samples separately
    /// from legacy navigation. No OS handle crosses the session mailbox.
    pub fn host_input(&self,frame:InputFrame,sources:crysirror_core::service::InputSourcesFrame,events:Vec<crysirror_engine::input_api::GamepadEvent>)->Result<()> {
        sources.validate().map_err(|e|anyhow::anyhow!("{e}"))?;
        let mut m=self.shared.state.lock().unwrap();
        if m.paused || !m.status.attached { return Ok(()); }
        anyhow::ensure!(m.host_events.len()+events.len()<=4096,"native input event queue full");
        let point = [frame.pointer_x as f64, frame.pointer_y as f64];
        if point != m.pointer || (frame.buttons_down ^ m.down) & MOUSE_BUTTONS != 0
            || frame.buttons_pressed & POINTER_EDGES != 0 {
            m.pointer_activity = m.pointer_activity.wrapping_add(1);
        }
        m.pointer = point;
        m.pressed|=frame.buttons_pressed|(frame.buttons_down&!m.down);m.down=frame.buttons_down;
        m.host_sources=Some(sources);m.host_events.extend(events);
        self.shared.changed.notify_one();Ok(())
    }
    /// Drop queued guest edges when a native modal takes or releases input ownership.
    /// The next host packet republishes controller identities and neutral samples.
    pub fn clear_host_input(&self) {
        let mut m = self.shared.state.lock().unwrap();
        m.menus.cancel();
        m.host_events.clear();
        m.host_sources = None;
        m.down = 0;
        m.pressed = 0;
    }
    pub fn pause(&self, paused: bool) {
        let mut m = self.shared.state.lock().unwrap();
        m.paused = paused;
        if paused {
            m.menus.cancel();
            m.host_sources=None;
            m.host_events.clear();
            m.down = 0;
            m.pressed = 0;
        }
        self.shared.changed.notify_one();
    }
    pub fn request_close(&self) {
        self.shared.state.lock().unwrap().close = true;
        self.shared.changed.notify_one();
    }
    /// The platform's multi-window observation; the worker publishes it to
    /// `SharedHost.window_fullscreen` on its next tick.
    pub fn set_fullscreen(&self, fullscreen: bool) {
        let mut m = self.shared.state.lock().unwrap();
        m.fullscreen = Some(fullscreen);
        self.shared.changed.notify_one();
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.shared
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .stop = true;
        self.shared.changed.notify_one();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
fn prepare(options: &Options, shared: &Shared) -> Result<Core> {
    let cancelled = || shared.state.lock().unwrap().stop;
    anyhow::ensure!(!cancelled(), "native launch cancelled");
    std::fs::create_dir_all(&options.state_dir)?;
    let state = options.state_dir.canonicalize()?;
    let (mut rt, plan) = if let Some(provider) = &options.provider {
        let dir = crate::source_path::SourcePath::from_provider(provider.clone());
        let plan = crate::detect::detect_source(&dir)?;
        anyhow::ensure!(!cancelled(), "native launch cancelled");
        let mut value = plan.project.clone();
        crate::nls::apply(&mut value, options.nls.as_deref())?;
        let project = serde_json::from_value(value)?;
        let rt = crate::provider_runtime(&dir, project, &state, options.font.as_deref())?;
        (rt, Some(plan))
    } else {
        let game = options.game.canonicalize().context("game source")?;
        let (mut project, root, plan) =
            if game.is_file() && game.extension().is_some_and(|s| s == "json") {
                let p = crate::load_project(&game)?;
                let root = crysirror_runtime::runtime::asset_root(&game, &p)?;
                (p, root, None)
            } else {
                anyhow::ensure!(game.is_dir(), "select a game folder or project JSON");
                let plan = crate::detect::detect(&game)?;
                (
                    serde_json::from_value::<Project>(plan.project.clone())?,
                    game,
                    Some(plan),
                )
            };
        anyhow::ensure!(!cancelled(), "native launch cancelled");
        let mut value = serde_json::to_value(&project)?;
        crate::nls::apply(&mut value, options.nls.as_deref())?;
        project = serde_json::from_value(value)?;
        crate::integrated_roots::bind(&mut project, &root, &state, options.font.as_deref())?;
        let rt = Runtime::with_asset_root(project, &root, &state, crate::adapter_registry()?)?;
        (rt, plan)
    };
    rt.host.desktop_provider = options.desktop.clone();
    // A configured override installs before any VM starts; a malformed table
    // terminates the session by name instead of silently rendering the source.
    if let Some(path) = &options.translation {
        rt.install_translation_override(path)
            .context("translation override")?;
    }
    // Interactive OS services need a presenter-specific implementation. Do not
    // invoke desktop subprocess dialogs from a mobile application.
    #[cfg(target_os = "macos")]
    crate::desktop_provider::install(&mut rt, false)?;
    rt.assets
        .decoders
        .register("g00", Arc::new(crysirror_siglus::SiglusImageDecoder))?;
    rt.set_audio_nonblocking(true);
    let font = options.font.clone().or_else(|| {
        (!rt.project.fonts.contains_key("default"))
            .then(crate::detect::system_font)
            .flatten()
    });
    super::load_fonts(&mut rt, font.as_deref())?;
    match plan {
        Some(plan) => crate::launch::bootstrap_interruptible(rt, &plan, cancelled),
        None => Ok(Core::Plain(rt)),
    }
}
/// The native reference captured by factory must outlive surface; fields drop
/// in declaration order. The shared renderer/device survive view replacement.
struct AttachedSurface {
    surface: wgpu::Surface<'static>,
    _factory: SurfaceFactory,
    config: wgpu::SurfaceConfiguration,
}
// GPU initialization is polled by the owner so a destroyed native view can
// cancel its request before acquiring a device. No UI callback joins a blocking
// pollster future. The waker only wakes this owner, never touches engine state.
fn request_gpu(
    instance: &wgpu::Instance,
    surface: &wgpu::Surface<'_>,
    shared: &Shared,
    generation: u64,
) -> Result<Gpu> {
    use std::{
        future::Future,
        task::{Context, Poll, Wake, Waker},
    };
    struct OwnerWake(thread::Thread);
    impl Wake for OwnerWake {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(OwnerWake(thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = std::pin::pin!(Gpu::request(instance, Some(surface)));
    loop {
        {
            let m = shared.state.lock().unwrap();
            anyhow::ensure!(
                !m.stop && m.surface_revision == generation,
                "native Surface request cancelled"
            );
        }
        match future.as_mut().poll(&mut context) {
            Poll::Ready(result) => return result,
            Poll::Pending => thread::park_timeout(Duration::from_millis(2)),
        }
    }
}
/// Pick the surface format the renderer must use.
///
/// The renderer writes linear colour and depends on the attachment to encode
/// it to sRGB. `get_default_config` cannot be trusted for that: GLES lists the
/// non-sRGB `Rgba8Unorm` first, and a host that follows it presents every frame
/// about `x^2.2` too dark — on device a QLIE title read a mean of 9/255 where
/// the windowed host reads 62/255 for the same scene.
fn surface_format(
    caps: &wgpu::SurfaceCapabilities,
    default: wgpu::TextureFormat,
    current: Option<wgpu::TextureFormat>,
) -> wgpu::TextureFormat {
    if let Some(format) = current {
        if caps.formats.contains(&format) {
            return format;
        }
    }
    if default.is_srgb() {
        return default;
    }
    caps.formats
        .iter()
        .copied()
        .find(|f| f.is_srgb())
        .unwrap_or(default)
}

fn attach_surface(
    instance: &wgpu::Instance,
    factory: SurfaceFactory,
    size: [u32; 2],
    renderer: &mut Option<(Renderer, wgpu::TextureFormat)>,
    core: &mut Core,
    shared: &Shared,
    generation: u64,
) -> Result<AttachedSurface> {
    let surface = factory(instance)?;
    let gpu = match renderer.as_ref() {
        Some((r, _)) => r.gpu.clone(),
        None => Arc::new(request_gpu(instance, &surface, shared, generation)?),
    };
    anyhow::ensure!(
        gpu.adapter.is_surface_supported(&surface),
        "replacement Surface is incompatible with the current GPU"
    );
    let mut config = surface
        .get_default_config(&gpu.adapter, size[0], size[1])
        .context("native surface configuration")?;
    let caps = surface.get_capabilities(&gpu.adapter);
    // `get_default_config` takes whichever format the backend lists first.
    // GLES lists the non-sRGB `Rgba8Unorm` ahead of `Rgba8UnormSrgb`, so an
    // Android host configured that way stores the shader's linear colour
    // verbatim and presents every frame about `x^2.2` too dark. The renderer
    // prefers hardware encoding. On UNORM-only displays the final presentation
    // pass performs this conversion explicitly.
    let previous_format = renderer.as_ref().map(|(_, format)| *format);
    config.format = surface_format(&caps, config.format, previous_format);
    log::info!(
        "native surface {}x{} format {:?} (sRGB {})",
        size[0],
        size[1],
        config.format,
        config.format.is_srgb()
    );
    if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque) {
        config.alpha_mode = wgpu::CompositeAlphaMode::Opaque;
    }
    config.present_mode = wgpu::PresentMode::Fifo;
    surface.configure(&gpu.device, &config);
    if renderer
        .as_ref()
        .is_none_or(|(_, format)| *format != config.format)
    {
        let mut next = Renderer::new_for_surface(gpu, config.format);
        // Embedded sessions target mobile GPUs (Android/iOS) where the shared
        // system memory comfortably holds a larger texture set than the
        // desktop-class 256 MiB default; the Artemis 七人 boot legitimately
        // referenced 325 textures / 268 MB in one scene and the first game
        // frame referenced 540 textures / 534 MB and the Motion opening's
        // frame sequence peaked at 588 textures / 803 MB and the tachie
        // animation reached 1410 textures / 2 GB — the animation's frames are
        // live layers until the scene ends (2026-12-09). The budget is
        // host-side GPU memory; the guest CPU lease catalog keeps its 2 GiB
        // bound inside the 4 GB emulator. Console
        // hosts keep the default through the console player path.
        next.set_texture_budget(6144 * 1024 * 1024);
        core.rt().host.mesh_frame_history = Some(next.mesh_frame_history_provider());
        core.rt().host.program_device = Some(next.program_device_provider());
        *renderer = Some((next, config.format));
    }
    core.rt().set_canvas_image_presenter(true);
    // Same platform-budget reasoning as the GPU texture budget above: the
    // resident CPU lease catalog carries the same Motion working set, so the
    // embedded mobile host raises its 512 MiB desktop default.
    core.rt().set_published_image_budget(2048 * 1024 * 1024);
    Ok(AttachedSurface {
        surface,
        _factory: factory,
        config,
    })
}
fn should_request_text_input(
    previous_focus: Option<(u32, u32)>,
    focused_widget: Option<(u32, u32)>,
    pointer_on_focused: bool,
    ticked_press: u64,
) -> bool {
    let Some(focused) = focused_widget else {
        return false;
    };
    let newly_focused = Some(focused) != previous_focus;
    let tapped_focused = (ticked_press & crysirror_core::service::buttons::MOUSE_LEFT != 0)
        && pointer_on_focused;
    newly_focused || tapped_focused
}

fn run(options: Options, shared: &Shared) -> Result<()> {
    let mut core = prepare(&options, shared)?;
    let mut audio = Audio::new(options.muted);
    let result = (|| {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
        if let Some(backends) = options.display_backends {
            descriptor.backends = backends;
        }
        let instance = wgpu::Instance::new(descriptor);
        let mut attached: Option<AttachedSurface> = None;
        let mut renderer: Option<(Renderer, wgpu::TextureFormat)> = None;
        let mut pending: Option<crysirror_runtime::frame::PendingFrame> = None;
        let mut snapshot: Option<crysirror_runtime::frame::RenderSnapshot> = None;
        let mut previous = Instant::now();
        let mut paused = true;
        let mut frames = 0u64;
        let mut audio_remainder_us = 0u64;
        let mut text_focus_widget = None;
        let mut pointer_activity = None;
        let mut epoch = (core.rt().assets.store_id(), core.rt().restored);
        audio.pause()?;
        loop {
            let request = {
                let mut m = shared.state.lock().unwrap();
                if m.stop {
                    break;
                }
                let request = m.surface_request.take();
                // Retirement is published only after dropping the previous
                // Surface and its lease, never merely after dequeuing a request.
                if request.is_some() {
                    m.status.attached = false;
                }
                request
            };
            if let Some(request) = request {
                drop(attached.take());
                {
                    let mut m = shared.state.lock().unwrap();
                    m.surface_in_use = None;
                    shared.changed.notify_all();
                    // A detach/attach may have overtaken this dequeued request.
                    if m.surface_revision != request.generation {
                        continue;
                    }
                    if request.factory.is_some() {
                        m.surface_in_use = Some(request.generation);
                    }
                }
                if let Some(factory) = request.factory {
                    let size = shared.state.lock().unwrap().size;
                    let binding = attach_surface(
                        &instance,
                        factory,
                        size,
                        &mut renderer,
                        &mut core,
                        shared,
                        request.generation,
                    );
                    let mut m = shared.state.lock().unwrap();
                    match binding {
                        Ok(binding) if m.surface_revision == request.generation => {
                            attached = Some(binding);
                            m.status.attached = true;
                            m.status.surface_generation = request.generation;
                            m.status.message.clear();
                        }
                        Ok(binding) => {
                            drop(binding);
                            m.surface_in_use = None;
                        }
                        Err(error) => {
                            m.surface_in_use = None;
                            if m.surface_revision == request.generation {
                                m.status.message = format!("{error:#}");
                            }
                        }
                    }
                    shared.changed.notify_all();
                }
                previous = Instant::now();
            }
            let (size, pointer, down, pressed, activity, suspend, close) = {
                let mut m = shared.state.lock().unwrap();
                if m.stop {
                    break;
                }
                let observation = window_observation(&m, attached.is_some());
                core.rt().host.window_focused = observation.focused;
                core.rt().host.window_minimized = observation.minimized;
                core.rt().host.window_fullscreen = observation.fullscreen;
                m.status.translation = core.rt().translation_status();
                let suspend = m.paused || m.size.contains(&0) || attached.is_none();
                if suspend {
                    if !paused {
                        audio.pause()?;
                        paused = true;
                    }
                    m.status.phase = if attached.is_none() {
                        "waiting_surface"
                    } else {
                        "paused"
                    };
                    // Process replacement/close before sleeping, including when
                    // the app remains suspended throughout surface recreation.
                    if m.surface_request.is_some() {
                        continue;
                    }
                    if m.close {
                        m.close = false;
                        drop(m);
                        if !core.rt().request_close() {
                            break;
                        }
                        continue;
                    }
                    let _guard = shared
                        .changed
                        .wait_timeout(m, Duration::from_millis(100))
                        .unwrap();
                    previous = Instant::now();
                    continue;
                }
                m.status.phase = "running";
                let pressed = if !core.frame_pending(&audio) && !audio.device_opening() {
                    std::mem::take(&mut m.pressed)
                } else {
                    0
                };
                // A tap can begin and end between ticks. Polling guests also
                // need one down sample, followed by the actual released state.
                let down = if m.host_sources.is_some() {
                    m.down | (pressed & MOUSE_BUTTONS)
                } else { m.down };
                (
                    m.size,
                    m.pointer,
                    down,
                    pressed,
                    m.pointer_activity,
                    suspend,
                    std::mem::take(&mut m.close),
                )
            };
            if paused && !suspend {
                audio.resume()?;
                paused = false;
                previous = Instant::now();
            }
            if close && !core.rt().request_close() {
                break;
            }
            let binding = attached.as_mut().expect("attached surface while running");
            let (renderer, _) = renderer.as_mut().expect("renderer with attached surface");
            let config = &mut binding.config;
            if [config.width, config.height] != size {
                config.width = size[0];
                config.height = size[1];
                binding.surface.configure(&renderer.gpu.device, config);
            }
            core.rt().host.display = Some(DisplayInfo {
                screen: size,
                work: [0, 0, size[0] as i32, size[1] as i32],
            });
            core.rt().host.engine.ui.pointer_surface = size;
            let mode = core
                .rt()
                .host
                .engine
                .ui
                .presentation_scale
                .map(|(_, m)| m)
                .unwrap_or_default();
            renderer.set_presentation_scale(mode);
            let vp = Viewport::with_mode(core.rt().project.canvas, size, mode);
            let [x, y] = vp.pointer(pointer[0], pointer[1], core.rt().project.canvas);
            if pointer_activity != Some(activity) {
                core.rt().host.note_pointer_activity()?;
                pointer_activity = Some(activity);
            }
            core.rt().host.pointer_observation = crysirror_core::service::PointerObservation {
                position: Some([x, y]),
                inside: Some(x >= 0 && y >= 0),
            };
            materialize_canvases(renderer, core.rt())?;
            if !core.frame_pending(&audio) && !audio.device_opening() {
                let ui = &core.rt().host.engine.ui;
                if let Some(focus) = ui.focus.filter(|_| ui.focused_text_field()) {
                    let edits = std::mem::take(&mut shared.state.lock().unwrap().text_edits);
                    let mut ops = Vec::new();
                    for edit in edits {
                        match edit {
                            TextEdit::Insert(text) => ops.push(json!({"op":"insert_text","text":text})),
                            TextEdit::Backspace(count) => ops.extend((0..count).map(|_| json!({"op":"backspace","id":focus.id}))),
                        }
                    }
                    if !ops.is_empty() {
                        crysirror_core::service::HostServices::submit_engine(
                            &mut core.rt().host, crysirror_core::state::ClientId(focus.owner), 1,
                            &serde_json::to_vec(&json!({"ui":ops}))?,
                        )?;
                    }
                }
                let now = Instant::now();
                let elapsed_us = (now.duration_since(previous).as_micros().min(2_000_000) as u64)
                    .saturating_add(audio_remainder_us);
                previous = now;
                let ms = elapsed_us / 1000;
                audio_remainder_us = elapsed_us % 1000;
                {
                    let mut mailbox=shared.state.lock().unwrap();
                    mailbox.menus.sync(&mut core.rt().host.engine.ui);
                    let sources=mailbox.host_sources.clone();
                    let events=std::mem::take(&mut mailbox.host_events);
                    drop(mailbox);
                    if let Some(mut sources)=sources {
                        sources.keyboard_pointer.pointer_x=x;sources.keyboard_pointer.pointer_y=y;
                        // Pointer edges belong to the consumed tick, not the latest cached snapshot.
                        let pointer = &mut sources.keyboard_pointer;
                        pointer.buttons_pressed = (pointer.buttons_pressed & !POINTER_EDGES) | (pressed & POINTER_EDGES);
                        pointer.buttons_down = (pointer.buttons_down & !MOUSE_BUTTONS) | (down & MOUSE_BUTTONS);
                        if let Core::Scripted(app)=&mut core {
                            use crysirror_engine::input_api::{GamepadEvent,GamepadFamily};
                            let state=app.context().state()?;
                            let actions=&mut state.actions;
                            let before=actions.controller_samples();
                            for old in &before {if !sources.controllers.iter().any(|p|p.id==old.id){actions.inject_gamepad(GamepadEvent::Disconnected{id:old.id})?;}}
                            for pad in &sources.controllers {if !before.iter().any(|p|p.id==pad.id){
                                let family=events.iter().find_map(|e|match e {GamepadEvent::Connected{id,family} if *id==pad.id=>Some(*family),_=>None}).unwrap_or(GamepadFamily::Generic);
                                actions.inject_gamepad(GamepadEvent::Connected{id:pad.id,family})?;
                            }}
                            for event in events {match event {
                                GamepadEvent::Button{id,..}|GamepadEvent::Axis{id,..} if sources.controllers.iter().any(|p|p.id==id)=>actions.inject_gamepad(event)?,_=>{}
                            }}
                        }
                        core.rt().host.publish_input_sources(sources)?;
                    }
                }
                core.begin_tick(
                    &mut audio,
                    if frames == 0 { 0 } else { ms },
                    InputFrame {
                        buttons_down: down,
                        buttons_pressed: pressed,
                        pointer_x: x,
                        pointer_y: y,
                    },
                )?;
            }
            materialize_canvases(renderer, core.rt())?;
            if !core.poll_tick(&mut audio)? {
                thread::sleep(Duration::from_millis(1));
                continue;
            }
            {
                let ui = &core.rt().host.engine.ui;
                let focused_widget = ui
                    .focused_text_field()
                    .then_some(ui.focus)
                    .flatten()
                    .map(|id| (id.owner, id.id));
                let pointer_on_focused = focused_widget
                    .and_then(|(owner, id)| ui.interaction(owner, id))
                    .is_some_and(|i| i.hovered || i.pressed);
                let request = should_request_text_input(
                    text_focus_widget,
                    focused_widget,
                    pointer_on_focused,
                    pressed,
                );
                text_focus_widget = focused_widget;
                let mut m = shared.state.lock().unwrap();
                if request {
                    m.input_requested = m.input_requested.saturating_add(1);
                }
                m.status.text_focused = focused_widget.is_some();
            }
            if core.should_exit() {
                break;
            }
            let rt = core.rt();
            let next_epoch = (rt.assets.store_id(), rt.restored);
            if epoch != next_epoch {
                snapshot = None;
                pending = None;
                epoch = next_epoch;
            }
            if pending.is_none() && (snapshot.is_none() || !rt.presentation_pending()) {
                pending = Some(rt.schedule_render_snapshot()?);
            }
            if let Some(p) = &mut pending {
                if let Some(s) = p.poll(rt)? {
                    snapshot = Some(s);
                    pending = None;
                }
            }
            let Some(s) = &snapshot else {
                thread::sleep(Duration::from_millis(1));
                continue;
            };
            let frame = match binding.surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(f)
                | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
                wgpu::CurrentSurfaceTexture::Lost => {
                    // Recreate the swap-chain surface from the same retained
                    // native view; this does not replace Runtime or GPU state.
                    binding.surface = (binding._factory)(&instance)?;
                    binding.surface.configure(&renderer.gpu.device, config);
                    continue;
                }
                wgpu::CurrentSurfaceTexture::Outdated => {
                    binding.surface.configure(&renderer.gpu.device, config);
                    continue;
                }
                wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                    thread::sleep(Duration::from_millis(8));
                    continue;
                }
                wgpu::CurrentSurfaceTexture::Validation => {
                    anyhow::bail!("native surface validation failed")
                }
            };
            let view = frame.texture.create_view(&Default::default());
            renderer.set_scene3d(s.simple.as_ref())?;
            renderer.set_pbr_scene(s.pbr.clone())?;
            renderer.set_engine_frame(s.layers.clone())?;
            renderer.set_transition(s.transition.clone())?;
            rt.assets
                .with_frame_surfaces(s.surfaces.clone(), |assets| {
                    renderer.render(
                        &s.scene,
                        assets,
                        RenderTarget { view: &view, size },
                        rt.project.canvas,
                        rt.project.background,
                    )
                })?;
            renderer.gpu.queue.present(frame);
            frames += 1;
            shared.state.lock().unwrap().status.frames = frames;
        }
        // Surface drops before its retained factory, before the renderer/device.
        drop(attached);
        Ok(())
    })();
    let shutdown = core.shutdown(&mut audio);
    result.and(shutdown)
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    use crate::app::embedded::surface_format;
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Lease(Arc<AtomicUsize>);
    impl Drop for Lease {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    fn factory(drops: &Arc<AtomicUsize>) -> SurfaceFactory {
        let lease = Lease(drops.clone());
        Box::new(move |_| {
            let _ = &lease;
            anyhow::bail!("test factory must never acquire a GPU")
        })
    }
    #[test]
    fn native_modal_discards_queued_edges_without_pausing_session() {
        use crysirror_core::service::{InputFrame, InputSourcesFrame, buttons};
        use crysirror_engine::input_api::{GamepadEvent, GamepadFamily};
        let session = loading(&Arc::new(AtomicUsize::new(0)));
        session.shared.state.lock().unwrap().status.attached = true;
        let frame = InputFrame { buttons_down: buttons::ENTER, buttons_pressed: buttons::ENTER, ..Default::default() };
        session.host_input(frame, InputSourcesFrame::default(), vec![GamepadEvent::Connected {id:1, family:GamepadFamily::Generic}]).unwrap();
        session.clear_host_input();
        let state = session.shared.state.lock().unwrap();
        assert_eq!(state.down | state.pressed, 0);
        assert!(state.host_events.is_empty() && state.host_sources.is_none());
        assert!(!state.paused);
    }
    fn loading(drops: &Arc<AtomicUsize>) -> Session {
        Session {
            worker: None,
            shared: Arc::new(Shared {
                changed: Condvar::new(),
                state: Mutex::new(Mailbox {
                    menus: Default::default(),
                    size: [640, 360],
                    pointer: [0.; 2],
                    down: 0,
                    host_sources: None,
                    host_events: Vec::new(),
                    pressed: 0,
                    text_edits: Vec::new(),
                    input_requested: 0,
                    pointer_activity: 0,
                    paused: false,
                    fullscreen: None,
                    stop: false,
                    close: false,
                    status: Status {
                        phase: "loading",
                        message: String::new(),
                        text_focused: false,
                        text_dropped: 0,
                        frames: 73,
                        attached: false,
                        surface_generation: 0,
                        translation: None,
                    },
                    surface_request: Some(SurfaceRequest {
                        generation: 1,
                        factory: Some(factory(drops)),
                    }),
                    surface_revision: 1,
                    surface_in_use: None,
                    worker_done: false,
                }),
            }),
        }
    }
    #[test]
    fn session_status_exposes_worker_panic_reason() {
        let session = loading(&Arc::new(AtomicUsize::new(0)));
        let mut status = session.status();
        for (payload, expected) in [
            (Box::new("borrowed") as Box<dyn std::any::Any + Send>, "borrowed"),
            (Box::new(String::from("owned")), "owned"),
            (Box::new(42u32), "non-string panic payload"),
        ] {
            status.finish(Err(payload));
            assert_eq!(status.phase, "failed");
            assert_eq!(status.message, format!("Native session panicked: {expected}"));
        }
    }

    #[test]
    fn detach_during_boot_releases_view_without_waiting_for_vm_or_resetting_frames() {
        let drops = Arc::new(AtomicUsize::new(0));
        let session = loading(&drops);
        session.detach(1).unwrap();
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        assert_eq!(session.status().frames, 73);
        let m = session.shared.state.lock().unwrap();
        assert_eq!(m.surface_revision, 2);
        assert!(m.surface_request.as_ref().unwrap().factory.is_none());
    }
    #[test]
    fn replacing_pending_view_retires_only_its_lease_and_ignores_late_detach() {
        let drops = Arc::new(AtomicUsize::new(0));
        let session = loading(&drops);
        let next = session.attach([800, 600], factory(&drops)).unwrap();
        assert_eq!(next, 2);
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        session.detach(1).unwrap();
        {
            let m = session.shared.state.lock().unwrap();
            assert_eq!(m.surface_revision, 2);
            assert!(m.surface_request.as_ref().unwrap().factory.is_some());
            assert_eq!(m.status.frames, 73);
        }
        drop(session);
        assert_eq!(drops.load(Ordering::SeqCst), 2);
    }
    #[test]
    fn detach_waits_until_owner_retires_active_surface() {
        let drops = Arc::new(AtomicUsize::new(0));
        let session = loading(&drops);
        {
            let mut m = session.shared.state.lock().unwrap();
            m.surface_request = None;
            m.surface_in_use = Some(1);
        }
        let shared = session.shared.clone();
        let done = Arc::new(AtomicUsize::new(0));
        let completion = done.clone();
        let caller = thread::spawn(move || {
            session.detach(1).unwrap();
            completion.store(1, Ordering::SeqCst);
        });
        {
            let mut m = shared.state.lock().unwrap();
            while m.surface_revision == 1 {
                m = shared.changed.wait(m).unwrap();
            }
            assert_eq!(done.load(Ordering::SeqCst), 0);
            m.surface_in_use = None;
            shared.changed.notify_all();
        }
        caller.join().unwrap();
        assert_eq!(done.load(Ordering::SeqCst), 1);
    }
    #[test]
    fn late_destroy_of_old_view_never_detaches_active_successor() {
        let drops = Arc::new(AtomicUsize::new(0));
        let session = loading(&drops);
        {
            let mut m = session.shared.state.lock().unwrap();
            m.surface_request = None;
            m.surface_revision = 5;
            m.surface_in_use = Some(5);
            m.down = 3;
        }
        session.detach(1).unwrap();
        let m = session.shared.state.lock().unwrap();
        assert_eq!(m.surface_in_use, Some(5));
        assert!(m.surface_request.is_none());
        assert_eq!(m.down, 3);
    }
    #[test]
    fn a_gles_style_format_list_still_presents_in_srgb() {
        // GLES lists the non-sRGB formats first. Following that order is what
        // dimmed every Android frame; the picker must override it.
        let caps = wgpu::SurfaceCapabilities {
            formats: vec![
                wgpu::TextureFormat::Rgba8Unorm,
                wgpu::TextureFormat::Bgra8Unorm,
                wgpu::TextureFormat::Rgba8UnormSrgb,
                wgpu::TextureFormat::Bgra8UnormSrgb,
            ],
            ..Default::default()
        };
        assert_eq!(
            surface_format(&caps, wgpu::TextureFormat::Rgba8Unorm, None),
            wgpu::TextureFormat::Rgba8UnormSrgb
        );
    }

    #[test]
    fn an_existing_format_wins_when_the_surface_still_offers_it() {
        let caps = wgpu::SurfaceCapabilities {
            formats: vec![
                wgpu::TextureFormat::Rgba8Unorm,
                wgpu::TextureFormat::Bgra8UnormSrgb,
            ],
            ..Default::default()
        };
        assert_eq!(
            surface_format(
                &caps,
                wgpu::TextureFormat::Rgba8Unorm,
                Some(wgpu::TextureFormat::Bgra8UnormSrgb)
            ),
            wgpu::TextureFormat::Bgra8UnormSrgb
        );
    }

    #[test]
    fn a_surface_without_srgb_keeps_its_default() {
        let caps = wgpu::SurfaceCapabilities {
            formats: vec![wgpu::TextureFormat::Rgba8Unorm],
            ..Default::default()
        };
        assert_eq!(
            surface_format(&caps, wgpu::TextureFormat::Rgba8Unorm, None),
            wgpu::TextureFormat::Rgba8Unorm
        );
    }
}

/// The window state one worker tick publishes to [`crysirror_runtime`]'s host.
///
/// `fullscreen` stays absent until the platform reports one: an unreported
/// state is never read as windowed and never as fullscreen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WindowObservation {
    pub focused: Option<bool>,
    pub minimized: Option<bool>,
    pub fullscreen: Option<bool>,
}

fn window_observation(m: &Mailbox, attached: bool) -> WindowObservation {
    WindowObservation {
        focused: Some(!m.paused && attached),
        minimized: Some(m.paused),
        fullscreen: m.fullscreen,
    }
}

#[cfg(test)]
mod window_observation_tests {
    use super::*;

    fn mailbox(paused: bool, fullscreen: Option<bool>) -> Mailbox {
        Mailbox {
            menus: Default::default(),
            size: [1280, 720],
            pointer: [0.; 2],
            down: 0,
            host_sources: None,
            host_events: Vec::new(),
            pressed: 0,
            text_edits: Vec::new(),
            input_requested: 0,
            pointer_activity: 0,
            paused,
            fullscreen,
            stop: false,
            close: false,
            status: Status {
                phase: "running",
                message: String::new(),
                text_focused: false,
                text_dropped: 0,
                frames: 0,
                attached: true,
                surface_generation: 1,
                translation: None,
            },
            surface_request: None,
            surface_revision: 1,
            surface_in_use: None,
            worker_done: false,
        }
    }

    /// The projection the worker writes into `SharedHost.window_fullscreen`.
    #[test]
    fn fullscreen_observation_reaches_host_services() {
        let observed = window_observation(&mailbox(false, Some(true)), true);
        assert_eq!(observed.fullscreen, Some(true));
        let windowed = window_observation(&mailbox(false, Some(false)), true);
        assert_eq!(windowed.fullscreen, Some(false));
        assert_eq!(observed.focused, Some(true));
        assert_eq!(observed.minimized, Some(false));
    }

    /// A platform that never reports a mode must not read as windowed.
    #[test]
    fn fullscreen_observation_absent_never_reads_as_windowed() {
        let observed = window_observation(&mailbox(false, None), true);
        assert_eq!(observed.fullscreen, None);
    }

    /// The same mailbox projects the same observation on every tick.
    #[test]
    fn window_observation_repeat_is_stable() {
        let m = mailbox(true, Some(false));
        let first = window_observation(&m, false);
        let second = window_observation(&m, false);
        assert_eq!(first, second);
        assert_eq!(first.fullscreen, Some(false));
        assert_eq!(first.focused, Some(false));
        assert_eq!(first.minimized, Some(true));
    }
}
