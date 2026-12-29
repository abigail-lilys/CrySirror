//! Shared standalone and embedded SWF playback through Ruffle.
//!
//! Mode: `integrated`. Ruffle is a complete runtime; it runs on a session
//! worker with an offscreen wgpu or software renderer. CrySirror owns the window,
//! presentation and audio device: each tick returns the read-back RGBA
//! frame (presented as one dynamic surface) and 48 kHz stereo PCM mixed by
//! Ruffle's software mixer. The movie is read through the client's scoped
//! asset storage. Embedded loading denies external resources except an explicit,
//! same-name FLV companion and host-selected local SWF levels.
pub mod capture;
mod control;
mod keyboard;
mod levels;
pub use control::{MovieCommand, MovieSettings, MovieValue};
use capture::{capture_player_frame, panic_message};
#[cfg(any(feature="software",target_os="vita",target_os="horizon"))]
mod software;
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
    service::{ClientStorage, HostServices, InputFrame, buttons},
    state::{ClientId, Color, Command, Rect, Sprite, Visual, VisualNode},
    vm::{VmAdapter, VmYield},
};
use crysirror_runtime::{AdapterRegistry, model::ClientSpec, runtime::VmFactory};
use ruffle_core::backend::audio::{
    AudioBackend, AudioMixer, AudioMixerProxy, DecodeError, RegisterError, SoundHandle,
    SoundInstanceHandle, SoundStreamInfo, SoundTransform, swf,
};
use ruffle_core::events::{
    KeyDescriptor, KeyLocation, LogicalKey, MouseButton, NamedKey, PhysicalKey, PlayerEvent,
};
use ruffle_core::backend::navigator::{
    ErrorResponse, NavigationMethod, NavigatorBackend, NullNavigatorBackend, OwnedFuture,
    Request as NavRequest, SuccessResponse, async_return, create_specific_fetch_error, url_from_relative_url,
};
use ruffle_core::limits::ExecutionLimit;
use ruffle_core::loader;
use ruffle_core::socket::{SocketAction, SocketHandle};
use ruffle_core::tag_utils::SwfMovie;
use ruffle_core::{FloatDuration, PlayerBuilder, impl_audio_mixer_backend};

use serde::Deserialize;
use serde_json::json;
use std::io::Read;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, mpsc};
use std::time::Duration;
use url::{ParseError, Url};

#[path = "flash_flv.rs"]
mod flash_flv;

const FRAME: u32 = 0xf1a5_0000;
const SAMPLE_RATE: u32 = 48_000;
const MAX_MOVIE_BYTES: u64 = 512 << 20;
/// Longest clock step one tick advances; a stalled host does not replay
/// minutes of timeline at once.
const MAX_STEP_MS: u64 = 250;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The SWF, relative to the client's asset root.
    pub movie: String,
}

pub fn register(registry: &mut AdapterRegistry) -> Result<()> {
    registry.register("flash", Arc::new(Factory))
}

struct Factory;
impl VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(spec.program.is_empty(), "Flash plays an SWF movie, not a program");
        let config: Config = serde_json::from_value(spec.config.clone())?;
        let path = VfsPath::new(Mount::Asset, &config.movie)?;
        ensure!(path.relative() == config.movie, "Flash canonical movie path");
        Ok(Box::new(FlashVm::new(client, path)))
    }
}

/// Ruffle's software mixer as the player's audio backend; the worker
/// drains it through a proxy once per tick.
struct MixerBackend {
    mixer: AudioMixer,
}
impl AudioBackend for MixerBackend {
    impl_audio_mixer_backend!(mixer);
    fn play(&mut self) {}
    fn pause(&mut self) {}
}

/// AVM `trace` and warnings go to the host log; the newest traces are
/// kept for the adapter diagnostics.
struct TraceLog(Arc<std::sync::Mutex<std::collections::VecDeque<String>>>);
const KEPT_TRACES: usize = 32;
impl ruffle_core::backend::log::LogBackend for TraceLog {
    fn avm_trace(&self, message: &str) {
        if control::capture(message) { return; }
        tracing::info!(target: "crysirror::flash", "trace: {message}");
        if let Ok(mut kept) = self.0.lock() {
            if kept.len() == KEPT_TRACES {
                kept.pop_front();
            }
            kept.push_back(message.chars().take(256).collect());
        }
    }
    fn avm_warning(&self, message: &str) {
        tracing::warn!(target: "crysirror::flash", "{message}");
    }
}

enum Request {
    Control(MovieCommand, Vec<PlayerEvent>, mpsc::SyncSender<Result<MovieValue>>),
    /// `frames > 0` advances exactly that many frame durations instead of
    /// `elapsed_ms` (a host-clocked timeline).
    Tick { settings: Option<MovieSettings>, elapsed_ms: u64, frames: u32, events: Vec<PlayerEvent>, control: Option<(Option<u16>,bool)> },
    Stop,
}

enum Reply {
    Ready { size: [u32; 2], total: u16, rate: f64 },
    Frame { rgba: Vec<u8>, size: [u32; 2], pcm: Vec<[f32; 2]>, traces: Vec<String>, position: TimelinePosition, commands: Vec<(String, String)> },
    Failed(String),
}

struct Worker {
    requests: mpsc::SyncSender<Request>,
    replies: mpsc::Receiver<Reply>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TimelinePosition {
    pub frame: u16,
    pub playing: bool,
}

// Default Ruffle's navigator can open file URLs. Inline SWF assets do not
// receive that capability or any browser/network/fs handles.
struct ClosedNavigator {
    null: NullNavigatorBackend,
    base: String,
    companion: Option<flash_flv::Companion>,
    admission: levels::Admission,
}
impl NavigatorBackend for ClosedNavigator {
    fn navigate_to_url(
        &self, _: &str, _: &str, _: Option<(NavigationMethod, indexmap::IndexMap<String, String>)>,
    ) {}
    fn fetch(&self, request: NavRequest) -> OwnedFuture<Box<dyn SuccessResponse>, ErrorResponse> {
        if let Some(response) = self.admission.fetch(&request) {
            return async_return(Ok(response));
        }
        if let Some(response) = self.companion.as_ref().and_then(|c| c.fetch(&request)) {
            return async_return(Ok(response));
        }
        async_return(Err(create_specific_fetch_error("external Flash resources disabled", &self.base, "")))
    }
    fn resolve_url(&self, url: &str) -> Result<Url, ParseError> {
        url_from_relative_url(&self.base, url)
    }
    fn spawn_future(&mut self, future: OwnedFuture<(), loader::Error>) {
        if let Some(future) = self.admission.spawn(future)
            && let Some(companion) = &self.companion { companion.spawn(future); }
    }
    fn pre_process_url(&self, url: Url) -> Url { url }
    fn connect_socket(
        &mut self, host: String, port: u16, timeout: Duration, handle: SocketHandle,
        receiver: async_channel::Receiver<Vec<u8>>, sender: async_channel::Sender<SocketAction>,
    ) {
        self.null.connect_socket(host, port, timeout, handle, receiver, sender);
    }
}

enum PlaybackScope {
    Standalone,
    Embedded(InlineOptions),
    Controlled(MovieSettings),
}

/// How an embedding host presents and drives an inline movie.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct InlineOptions {
    pub autoplay: bool,
    /// Render without the stage background (window mode `transparent`), so
    /// the frame composites over the host's own pixels.
    pub transparent: bool,
    /// Transport stops only the root timeline. Child clips, frame events and
    /// timers keep running while the host advances the clock.
    pub timeline_transport: bool,
}

const MAX_INLINE_SWF_BYTES: u64 = 32 << 20;

/// Admit only plain FWS or bounded zlib CWS; never pass a compressed buffer
/// straight to Ruffle's unbounded decompression path in the inline adapter.
fn inline_movie_bytes(mut data: Vec<u8>) -> Result<Vec<u8>> {
    ensure!(data.len() >= 8 && matches!(&data[..3], b"FWS" | b"CWS"),
        "expected plain FWS or CWS");
    let declared = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
    ensure!((8..=MAX_INLINE_SWF_BYTES as usize).contains(&declared), "inline SWF declared size");
    if &data[..3] == b"CWS" {
        let mut plain = data[..8].to_vec();
        plain[0] = b'F';
        flate2::bufread::ZlibDecoder::new(&data[8..])
            .take((declared - 8) as u64 + 1).read_to_end(&mut plain)?;
        data = plain;
    }
    ensure!(data.len() == declared, "inline SWF length mismatch");
    let rect_bits = usize::from(*data.get(8).context("missing SWF frame header")? >> 3);
    let mut rest = data.get(8 + (5 + 4 * rect_bits).div_ceil(8) + 4..)
        .context("short SWF frame header")?;
    loop {
        let tag = u16::from_le_bytes(rest.get(..2).context("missing SWF tag header")?.try_into().unwrap());
        rest = &rest[2..];
        let kind = tag >> 6;
        ensure!(!matches!(kind, 24 | 58 | 64), "protected SWF tag {kind} is unsupported");
        let len = if tag & 63 == 63 {
            let n = u32::from_le_bytes(rest.get(..4).context("short SWF tag length")?.try_into().unwrap());
            rest = &rest[4..];
            n as usize
        } else { usize::from(tag & 63) };
        rest = rest.get(len..).context("short SWF tag")?;
        if kind == 0 { break; }
    }
    Ok(data)
}

fn read_asset(storage: &dyn ClientStorage, path: &VfsPath, max: u64) -> Result<Vec<u8>> {
    let reader = storage.open_read(path).with_context(|| format!("open {}", path.relative()))?;
    let len = reader.len()?;
    ensure!(len > 0 && len <= max, "unsupported asset size {len}: {}", path.relative());
    let mut data = vec![0; len as usize];
    let mut at = 0;
    while at < data.len() {
        let n = reader.read_at(at as u64, &mut data[at..])?;
        ensure!(n > 0 && n <= data.len() - at, "invalid read: {}", path.relative());
        at += n;
    }
    Ok(data)
}

fn inline_url(name: &str) -> Result<Url> {
    let mut url = Url::parse("asset-local://movie/")?;
    url.path_segments_mut().map_err(|_| anyhow::anyhow!("invalid embedded Flash origin"))?
        .pop_if_empty().push(name);
    Ok(url)
}

fn run_worker(storage: Arc<dyn ClientStorage>, path: VfsPath, scope: PlaybackScope, requests: mpsc::Receiver<Request>,
    replies: mpsc::SyncSender<Reply>) -> Result<()> {
    let embedded = !matches!(scope, PlaybackScope::Standalone);
    let max = if embedded { MAX_INLINE_SWF_BYTES } else { MAX_MOVIE_BYTES };
    let mut data = read_asset(storage.as_ref(), &path, max)?;
    let name = path.relative().rsplit('/').next().context("Flash name")?;
    let mut companion = None;
    let origin = if embedded {
        data = inline_movie_bytes(data)?;
        if name.to_ascii_lowercase().ends_with(".flv.swf") {
            let relative = &path.relative()[..path.relative().len() - 4];
            let asset = VfsPath::new(Mount::Asset, relative)?;
            ensure!(asset.relative() == relative, "noncanonical Flash companion path");
            let bytes = read_asset(storage.as_ref(), &asset, flash_flv::MAX_COMPANION_BYTES)
                .with_context(|| format!("Flash needs companion {relative}"))?;
            // Admit only a supported ordinary FLV, not arbitrary local files.
            crysirror_video::flv::FlvStream::new(std::io::Cursor::new(bytes.as_slice()), || false)
                .with_context(|| format!("unsupported Flash companion {relative}"))?;
            let companion_name = relative.rsplit('/').next().context("Flash companion name")?;
            companion = Some(flash_flv::Companion::new(inline_url(companion_name)?, bytes));
        }
        inline_url(name)?.to_string()
    } else {
        format!("file:///flash/{}", name.replace(' ', "%20"))
    };
    let mut movie = SwfMovie::from_data(&data, origin.clone(), None, None)
        .map_err(|e| anyhow::anyhow!("SWF {}: {e}", path.relative()))?;
    let version = movie.version();
    let avm2 = movie.is_action_script_3();
    if let PlaybackScope::Controlled(settings) = &scope {
        movie.append_parameters(url::form_urlencoded::parse(settings.flash_vars.as_bytes()).into_owned());
    }
    let size = [movie.width().to_pixels().round() as u32, movie.height().to_pixels().round() as u32];
    ensure!(size.iter().all(|v| (1..=8192).contains(v)), "unsupported SWF stage {size:?}");
    let total = movie.num_frames();
    #[cfg(any(feature="software",target_os="vita",target_os="horizon"))]
    let renderer = software::Renderer::new(size)?;
    #[cfg(not(any(feature="software",target_os="vita",target_os="horizon")))]
    let renderer = {
        use ruffle_render_wgpu::{backend::WgpuRenderBackend, target::TextureTarget};
        let descriptors = capture::new_descriptors().map_err(anyhow::Error::msg)?;
        let target = TextureTarget::new(&descriptors.device, (size[0], size[1])).map_err(|e| anyhow::anyhow!("{e}"))?;
        WgpuRenderBackend::new(descriptors, target).map_err(|e| anyhow::anyhow!("{e}"))?
    };
    let traces = Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
    let mixer = AudioMixer::new(2, SAMPLE_RATE);
    let audio: AudioMixerProxy = mixer.proxy();
    let builder = PlayerBuilder::new()
        .with_renderer(renderer)
        .with_audio(MixerBackend { mixer })
        .with_log(TraceLog(traces.clone()))
        .with_movie(movie)
        .with_viewport_dimensions(size[0], size[1], 1.0);
    let inline = match &scope {
        PlaybackScope::Embedded(options) => Some(*options),
        PlaybackScope::Controlled(s) => Some(InlineOptions { autoplay: s.autoplay, timeline_transport: true, transparent:false }),
        PlaybackScope::Standalone => None,
    };
    let embedded_autoplay = inline.map(|o| o.autoplay);
    let timeline_transport = inline.is_some_and(|o| o.timeline_transport);
    let mut levels = levels::Levels::default();
    let futures = companion.as_ref().map(|c| c.futures.clone());
    let commands = Arc::new(std::sync::Mutex::new(Vec::new()));
    let builder = if embedded_autoplay.is_some() {
        builder.with_navigator(ClosedNavigator { null: NullNavigatorBackend::default(), base: origin, companion, admission: levels.admission.clone() })
            .with_fs_commands(Box::new(FsCommands(commands.clone())))
            .with_video(flash_flv::SharedVideo::default())
            .with_autoplay(true)
            .with_max_execution_duration(Duration::from_millis(100))
    } else {
        builder.with_autoplay(true)
    };
    let builder = if matches!(scope, PlaybackScope::Controlled(_)) {
        builder.with_external_interface(Box::new(control::LocalInterface))
    } else { builder };
    let player = builder.build();
    {
        let mut p = player.lock().map_err(|_| anyhow::anyhow!("Ruffle player mutex was poisoned"))?;
        // Preload to make the first stage available; the AVM frame-time budget
        // is independent from decompression and bounded movie admission.
        p.preload(&mut ExecutionLimit::none());
        if let PlaybackScope::Controlled(settings) = &scope { settings.apply(&mut p)?; }
        if inline.is_some_and(|o| o.transparent) {
            p.set_window_mode("transparent");
        }
    }
    let rate = player.lock().map_err(|_| anyhow::anyhow!("Ruffle player mutex was poisoned"))?.frame_rate();
    let _ = replies.send(Reply::Ready { size, total, rate });
    let mut carry = 0f64;
    let mut fraction = 0u64;
    let mut first = true;
    while let Ok(request) = requests.recv() {
        if let Request::Control(cmd, events, response) = request {
            let result = catch_unwind(AssertUnwindSafe(|| {
                let mut p = player.lock().map_err(|_| anyhow::anyhow!("Flash worker lock"))?;
                for event in events {
                    p.handle_event(event);
                }
                if let MovieCommand::LoadLevel { level, path } = cmd {
                    ensure!(!avm2 && matches!(scope, PlaybackScope::Controlled(_)), "levels require controlled AVM1 playback");
                    drop(p);
                    return levels.load(&player, storage.as_ref(), version, level, path);
                }
                control::execute(&mut p, cmd, version, avm2)
            })).unwrap_or_else(|payload| Err(anyhow::anyhow!("Flash command: {}", panic_message(payload))));
            let _ = response.send(result);
            continue;
        }
        let Request::Tick { settings, elapsed_ms, frames, events, control } = request else { break };
        // A host-clocked step passes exactly whole frame durations.
        let step_ms = (frames > 0).then(|| f64::from(frames) * 1000.0 / rate.max(1.0));
        let result = catch_unwind(AssertUnwindSafe(|| -> Result<Reply> {
            if let Some(futures) = &futures {
                // NetStream loader takes the player lock. Poll only outside it.
                flash_flv::poll_futures(futures)?;
            }
            let position = {
                let mut p = player.lock().map_err(|_| anyhow::anyhow!("Ruffle player mutex was poisoned"))?;
                if let Some(settings) = settings { settings.apply(&mut p)?; }
                if let Some((seek, playing)) = control {
                    if !timeline_transport {
                        p.set_is_playing(playing);
                    }
                    p.mutate_with_update_context(|context| {
                        if let Some(clip) = context.stage.root_clip().and_then(|root| root.as_movie_clip()) {
                            if let Some(frame) = seek {
                                clip.goto_frame(context, frame, !playing);
                            } else if playing {
                                clip.play();
                            } else {
                                clip.stop(context);
                            }
                        }
                    });
                }
                for event in events {
                    p.handle_event(event);
                }
                if first && let Some(autoplay) = embedded_autoplay {
                    // Render frame one before the hosting script can query.
                    // A paused movie still presents that frame.
                    let first_frame_ms = 1000. / p.frame_rate().max(1.) + 0.1;
                    p.tick(FloatDuration::from_millis(first_frame_ms));
                    if !autoplay && timeline_transport {
                        p.mutate_with_update_context(|context| {
                            if let Some(clip) = context.stage.root_clip().and_then(|root| root.as_movie_clip()) {
                                clip.stop(context);
                            }
                        });
                    } else if !autoplay {
                        p.set_is_playing(false);
                    }
                } else if let Some(ms) = step_ms {
                    p.tick(FloatDuration::from_millis(ms));
                } else if elapsed_ms > 0 {
                    p.tick(FloatDuration::from_millis(elapsed_ms as f64));
                }
                first = false;
                if embedded_autoplay.is_some() {
                    let running = p.is_playing();
                    p.mutate_with_update_context(|context| {
                        context.stage.root_clip().and_then(|root| root.as_movie_clip()).map_or(
                            TimelinePosition { frame: 0, playing: running },
                            |clip| TimelinePosition { frame: clip.current_frame(), playing: running && clip.playing() },
                        )
                    })
                } else { TimelinePosition::default() }
            };
            let image = capture_player_frame(&player).context("Ruffle produced no frame")?;
            // Stereo frames for the elapsed time, carrying the remainder.
            let frames = if let Some(ms) = step_ms {
                carry += ms * f64::from(SAMPLE_RATE) / 1000.0;
                let n = carry.floor();
                carry -= n;
                n as usize
            } else {
                let total = fraction + elapsed_ms * u64::from(SAMPLE_RATE);
                fraction = total % 1000;
                (total / 1000) as usize
            };
            let mut samples = vec![0f32; frames * 2];
            audio.mix(&mut samples);
            let pcm = samples.chunks_exact(2).map(|s| [s[0], s[1]]).collect();
            let traces = traces.lock().map(|t| t.iter().cloned().collect()).unwrap_or_default();
            let commands = commands.lock().map(|mut c| std::mem::take(&mut *c)).unwrap_or_default();
            Ok(Reply::Frame { rgba: image.rgba, size: [image.width, image.height], pcm, traces, position, commands })
        }));
        let reply = match result {
            Ok(Ok(reply)) => reply,
            Ok(Err(error)) => Reply::Failed(format!("{error:#}")),
            Err(payload) => Reply::Failed(format!("Ruffle panicked: {}", panic_message(payload))),
        };
        let failed = matches!(reply, Reply::Failed(_));
        if replies.send(reply).is_err() || failed {
            break;
        }
    }
    Ok(())
}

impl Worker {
    fn spawn(storage: Arc<dyn ClientStorage>, path: VfsPath, scope: PlaybackScope) -> Result<Self> {
        let (requests, request_rx) = mpsc::sync_channel(4);
        let (reply_tx, replies) = mpsc::sync_channel(4);
        std::thread::Builder::new().name("crysirror-flash".into()).spawn(move || {
            if let Err(error) = run_worker(storage, path, scope, request_rx, reply_tx.clone()) {
                let _ = reply_tx.send(Reply::Failed(format!("{error:#}")));
            }
        })?;
        Ok(Self { requests, replies })
    }
}

/// Single-owner embedded playback with at most one outstanding frame.
pub struct InlineSwf {
    settings: Option<MovieSettings>,
    response: Option<mpsc::Receiver<Result<MovieValue>>>,
    control: Option<(Option<u16>,bool)>,
    input: InputFrame,
    events: Vec<PlayerEvent>,
    worker: Worker,
    in_flight: bool,
    total: Option<u16>,
    rate: Option<f64>,
    pub position: TimelinePosition,
}

pub struct InlineSwfFrame {
    pub rgba: Vec<u8>,
    pub size: [u32; 2],
    pub pcm: Vec<[f32; 2]>,
    /// `fscommand(command, args)` calls made while producing this frame,
    /// in order (an embedding container receives them as FSCommand events).
    pub commands: Vec<(String, String)>,
}

/// Collects a movie's FSCommands for its embedding host.
struct FsCommands(Arc<std::sync::Mutex<Vec<(String, String)>>>);
impl ruffle_core::external::FsCommandProvider for FsCommands {
    fn on_fs_command(&self, command: &str, args: &str) -> bool {
        let Ok(mut queue) = self.0.lock() else { return false };
        // Bounded like the other per-frame queues; extra commands are refused.
        if queue.len() >= 256 {
            return false;
        }
        queue.push((command.to_owned(), args.to_owned()));
        true
    }
}

impl InlineSwf {
    pub const PLAYER_VERSION: u8 = ruffle_core::DEFAULT_PLAYER_VERSION;
    pub const SAMPLE_RATE: u32 = SAMPLE_RATE;

    pub fn start(storage: Arc<dyn ClientStorage>, path: VfsPath, autoplay: bool) -> Result<Self> {
        Self::start_with(storage, path, InlineOptions { autoplay, ..Default::default() })
    }

    pub fn start_with(storage: Arc<dyn ClientStorage>, path: VfsPath, options: InlineOptions) -> Result<Self> {
        Self::spawn_inline(storage,path,PlaybackScope::Embedded(options),options.autoplay)
    }

    fn spawn_inline(storage:Arc<dyn ClientStorage>,path:VfsPath,scope:PlaybackScope,autoplay:bool)->Result<Self>{
        ensure!(path.mount() == Mount::Asset && path.relative().to_lowercase().ends_with(".swf"),
            "inline Flash needs an owner asset SWF");
        Ok(Self {
            settings: None, response: None,
            worker: Worker::spawn(storage, path, scope)?,
            control: None, input: InputFrame::default(), events: Vec::new(),
            in_flight: false,
            total: None,
            rate: None,
            position: TimelinePosition { frame: 0, playing: autoplay },
        })
    }

    pub fn total_frames(&self) -> Option<u16> { self.total }

    /// Frames per second the movie header declares, once loaded.
    pub fn frame_rate(&self) -> Option<f64> { self.rate }

    /// A tick was sent and its frame has not arrived yet.
    pub fn busy(&self) -> bool { self.in_flight }

    pub fn poll(&mut self) -> Result<Option<InlineSwfFrame>> {
        loop {
            match self.worker.replies.try_recv() {
                Ok(Reply::Ready { total, rate, .. }) => {
                    self.total = Some(total);
                    self.rate = Some(rate);
                }
                Ok(Reply::Frame { rgba, size, pcm, position, commands, .. }) => {
                    self.in_flight = false;
                    self.position = position;
                    return Ok(Some(InlineSwfFrame { rgba, size, pcm, commands }));
                }
                Ok(Reply::Failed(msg)) => bail!("Flash: {msg}"),
                Err(mpsc::TryRecvError::Empty) => return Ok(None),
                Err(mpsc::TryRecvError::Disconnected) => bail!("Flash worker disconnected"),
            }
        }
    }

    /// Queue a one-based root timeline seek or a transport change.
    pub fn control(&mut self, frame: Option<u16>, playing: bool) {
        let seek = frame.or_else(|| self.control.and_then(|v| v.0));
        self.control = Some((seek, playing));
    }

    /// Preserve edges even if the worker has not consumed its last tick.
    pub fn input(&mut self, next: InputFrame) -> Result<()> {
        let events = input_events(&self.input, &next);
        ensure!(self.events.len()+events.len()<=4096,"Flash pending input budget");
        self.events.extend(events);
        self.input = next;
        Ok(())
    }

    pub fn tick(&mut self, elapsed_ms: u64) -> Result<bool> {
        self.send(elapsed_ms.min(MAX_STEP_MS), 0)
    }

    /// Advance exactly `frames` frame durations (a host-clocked timeline);
    /// zero applies pending input and transport and renders.
    pub fn tick_frames(&mut self, frames: u32) -> Result<bool> {
        ensure!(frames <= 64, "Flash frame step limit");
        self.send(0, frames)
    }

    fn send(&mut self, elapsed_ms: u64, frames: u32) -> Result<bool> {
        if self.total.is_none() || self.in_flight {
            return Ok(false);
        }
        self.worker.requests.try_send(Request::Tick {
            settings: self.settings.take(), elapsed_ms, frames, events: std::mem::take(&mut self.events), control: self.control.take()
        }).map_err(|e| anyhow::anyhow!("Flash worker admission: {e}"))?;
        self.in_flight = true;
        Ok(true)
    }
}

/// Ruffle events for the change between two host input frames.
fn input_events(previous: &InputFrame, input: &InputFrame) -> Vec<PlayerEvent> {
    let mut out = Vec::new();
    let [x, y] = [f64::from(input.pointer_x), f64::from(input.pointer_y)];
    if (input.pointer_x, input.pointer_y) != (previous.pointer_x, previous.pointer_y) {
        out.push(PlayerEvent::MouseMove { x, y });
    }
    // Down/up per held-state change; a press released within one host
    // frame is still a click.
    let edge = |mask: u64| {
        let (was, is) = (previous.buttons_down & mask != 0, input.buttons_down & mask != 0);
        (is && !was || !was && !is && input.buttons_pressed & mask != 0,
            was && !is || !was && !is && input.buttons_pressed & mask != 0)
    };
    for (mask, button) in [(buttons::MOUSE_LEFT, MouseButton::Left), (buttons::MOUSE_RIGHT, MouseButton::Right),
        (buttons::MOUSE_MIDDLE, MouseButton::Middle)] {
        let (down, up) = edge(mask);
        if down {
            out.push(PlayerEvent::MouseDown { x, y, button, index: None });
        }
        if up {
            out.push(PlayerEvent::MouseUp { x, y, button });
        }
    }
    for &(mask, vk) in keyboard::HOST_KEYS {
        let (down, up) = edge(mask);
        if down || up {
            let key = keyboard::descriptor(vk).expect("mapped host key");
            if down {
                out.push(PlayerEvent::KeyDown { key });
                if let LogicalKey::Character(codepoint) = key.logical_key {
                    out.push(PlayerEvent::TextInput { codepoint });
                }
            }
            if up {
                out.push(PlayerEvent::KeyUp { key });
            }
        }
    }
    out
}

struct FlashVm {
    client: ClientId,
    path: VfsPath,
    worker: Option<Worker>,
    size: Option<[u32; 2]>,
    in_flight: bool,
    halted: bool,
    last_ms: Option<u64>,
    previous: InputFrame,
    events: Vec<PlayerEvent>,
    traces: Vec<String>,
    pcm_frames: u64,
    pcm_peak: f32,
}

impl FlashVm {
    fn new(client: ClientId, path: VfsPath) -> Self {
        Self { client, path, worker: None, size: None, in_flight: false, halted: false, last_ms: None,
            previous: InputFrame::default(), events: Vec::new(), traces: Vec::new(), pcm_frames: 0, pcm_peak: 0. }
    }

    fn poll(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let worker = self.worker.as_ref().context("Flash worker")?;
        loop {
            match worker.replies.try_recv() {
                Ok(Reply::Ready { size, .. }) => {
                    host.request_canvas_size(self.client, size)?;
                    self.size = Some(size);
                }
                Ok(Reply::Frame { rgba, size, pcm, traces, .. }) => {
                    self.in_flight = false;
                    self.traces = traces;
                    let path = host.present_surface(self.client, FRAME, size[0], size[1], &rgba)?;
                    host.submit(self.client, &[Command::PutVisual {
                        id: FRAME,
                        node: VisualNode {
                            z: 0,
                            visual: Visual::Sprite(Sprite {
                                asset: path,
                                bounds: Rect { x: 0, y: 0, width: size[0], height: size[1] },
                                tint: Color([255; 4]),
                            }),
                        },
                    }])?;
                    if !pcm.is_empty() {
                        host.submit_pcm(self.client, SAMPLE_RATE, &pcm)?;
                        self.pcm_frames += pcm.len() as u64;
                        self.pcm_peak = pcm.iter().flatten().fold(self.pcm_peak, |m, v| m.max(v.abs()));
                    }
                }
                Ok(Reply::Failed(error)) => bail!("Flash: {error}"),
                Err(mpsc::TryRecvError::Empty) => return Ok(()),
                Err(mpsc::TryRecvError::Disconnected) => bail!("Flash worker disconnected"),
            }
        }
    }
}

impl VmAdapter for FlashVm {
    fn engine_id(&self) -> &'static str {
        "flash"
    }
    fn snapshot_schema(&self) -> u32 {
        1
    }
    fn preparation_pending(&self) -> bool {
        self.size.is_none() && !self.halted
    }
    fn step(&mut self, host: &mut dyn HostServices, input: InputFrame, _budget: u32) -> crysirror_core::Result<VmYield> {
        let mut run = || -> Result<VmYield> {
            if self.halted {
                return Ok(VmYield::Halted);
            }
            if self.worker.is_none() {
                self.worker = Some(Worker::spawn(host.storage(self.client)?, self.path.clone(), PlaybackScope::Standalone)?);
            }
            self.poll(host)?;
            let now = host.now_ms();
            if self.size.is_some() {
                let events = input_events(&self.previous, &input);
                self.previous = input;
                ensure!(self.events.len() + events.len() <= 4096, "Flash pending input budget");
                self.events.extend(events);
                if !self.in_flight {
                    let elapsed_ms = self.last_ms.map_or(0, |last| now.saturating_sub(last).min(MAX_STEP_MS));
                    self.last_ms = Some(now);
                    let request = Request::Tick { settings: None, elapsed_ms, frames: 0, events: std::mem::take(&mut self.events), control: None };
                    self.worker.as_ref().context("Flash worker")?.requests.try_send(request)
                        .map_err(|e| anyhow::anyhow!("Flash worker admission: {e}"))?;
                    self.in_flight = true;
                }
            }
            Ok(VmYield::WaitUntil(now.saturating_add(1)))
        };
        run().map_err(|error| Error::Io(format!("Flash: {error:#}")))
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("Flash movie snapshots"))
    }
    fn restore(&mut self, _bytes: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("Flash movie snapshots"))
    }
    fn diagnostics(&self) -> Vec<u8> {
        serde_json::to_vec(&json!({"runtime":"flash","movie":self.path.relative(),"stage":self.size,"pending":self.in_flight,"traces":self.traces,"pcm_frames":self.pcm_frames,"pcm_peak":self.pcm_peak}))
            .unwrap_or_default()
    }
    fn request_close(&mut self) -> bool {
        self.halted = true;
        true
    }
}

impl Drop for FlashVm {
    fn drop(&mut self) {
        if let Some(worker) = &self.worker {
            let _ = worker.requests.try_send(Request::Stop);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_navigation_returns_denial_for_every_external_scheme() {
        let closed = ClosedNavigator { null: NullNavigatorBackend::default(), base: "file:///flash/authored.swf".into(), companion: None };
        for url in ["peer.flv", "file:///nonexistent-test-resource", "https://example.invalid/x"] {
            let reply = pollster::block_on(closed.fetch(NavRequest::get(url.into())));
            assert!(reply.is_err());
        }
    }

    #[test]
    fn inline_movie_admission_is_bounded_and_rejects_protection_tags() {
        let mut raw = b"FWS\x07\x0f\0\0\0\x08\0\0\x18\x01\0\0".to_vec();
        raw.push(0);
        raw[4] = raw.len() as u8;
        assert_eq!(inline_movie_bytes(raw.clone()).unwrap(), raw);
        use std::io::Write;
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(&raw[8..]).unwrap();
        let mut compressed = raw[..8].to_vec();
        compressed[0] = b'C';
        compressed.extend(z.finish().unwrap());
        assert_eq!(inline_movie_bytes(compressed.clone()).unwrap(), raw);
        compressed[4] -= 1;
        assert!(inline_movie_bytes(compressed).unwrap_err().to_string().contains("length mismatch"));
        let n = raw.len() - 2;
        raw[n] = 0;
        raw[n + 1] = 6;
        raw.extend_from_slice(&[0, 0]);
        raw[4] = raw.len() as u8;
        assert!(inline_movie_bytes(raw).unwrap_err().to_string().contains("protected SWF tag"));
    }

    #[test]
    fn fs_commands_queue_in_order_and_stay_bounded() {
        use ruffle_core::external::FsCommandProvider;
        let queue = Arc::new(std::sync::Mutex::new(Vec::new()));
        let provider = FsCommands(queue.clone());
        assert!(provider.on_fs_command("Go", "*label"));
        assert!(provider.on_fs_command("quit", ""));
        assert_eq!(*queue.lock().unwrap(), [("Go".into(), "*label".into()), ("quit".into(), String::new())]);
        for _ in 2..256 {
            assert!(provider.on_fs_command("x", "y"));
        }
        assert!(!provider.on_fs_command("over", ""));
    }

    #[test]
    fn input_edges_become_ruffle_events() {
        let up = InputFrame { pointer_x: 10, pointer_y: 20, ..Default::default() };
        let down = InputFrame { buttons_down: buttons::MOUSE_LEFT | buttons::ENTER,
            buttons_pressed: buttons::MOUSE_LEFT | buttons::ENTER, pointer_x: 10, pointer_y: 20 };
        let events = input_events(&up, &down);
        assert!(matches!(events[0], PlayerEvent::MouseDown { button: MouseButton::Left, .. }));
        assert!(matches!(events[1], PlayerEvent::KeyDown { .. }));
        let events = input_events(&down, &up);
        assert!(matches!(events[0], PlayerEvent::MouseUp { button: MouseButton::Left, .. }));
        assert!(matches!(events[1], PlayerEvent::KeyUp { .. }));
        let click = InputFrame { buttons_pressed: buttons::MOUSE_LEFT, ..up };
        assert_eq!(input_events(&up, &click).len(), 2);
    }

    #[test]
    fn movie_paths_stay_inside_the_asset_root() {
        let spec = |movie: &str| -> ClientSpec {
            serde_json::from_value(json!({"name":"game","adapter":"flash","game":"local-installed","config":{"movie":movie}})).unwrap()
        };
        assert!(Factory.create(ClientId(1), &spec("movie.swf")).is_ok());
        assert!(Factory.create(ClientId(1), &spec("../movie.swf")).is_err());
    }
}
