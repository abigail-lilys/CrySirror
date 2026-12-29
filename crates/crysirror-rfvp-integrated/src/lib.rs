//! Integrated RFVP: complete native composition/mixing on one session owner.
#![forbid(unsafe_code)]
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    Error,
    service::{
        ClientStorage, HostServices, InputFrame, MediaPhase, MediaRequest, MediaSourceOptions,
    },
    state::{ClientId, Color, Command, Rect, Sprite, Visual, VisualNode},
    vm::{VmAdapter, VmYield},
};
mod extended;
pub use extended::session::AssetFile;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod embedded;
pub use crysirror_rfvp::Nls;
#[cfg(feature = "switch-framebuffer")]
pub use crysirror_rfvp_native::host_api::horizon;
use crysirror_rfvp_native::subsystem::resources::videoplayer::MovieCommand;
use crysirror_runtime::{AdapterRegistry, model::ClientSpec, runtime::VmFactory};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, mpsc};
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub root: String,
    #[serde(default)]
    pub nls: Nls,
    pub default_font: String,
    #[serde(default)]
    pub screen: Option<[u32; 2]>,
    /// Set only by a host that has mounted a remote asset capability.
    #[serde(default)]
    pub remote: bool,
}
impl Config {
    pub fn validate(&self) -> Result<()> {
        crysirror_rfvp::Config {
            root: self.root.clone(),
            nls: self.nls.clone(),
            default_font: self.default_font.clone(),
            screen: self.screen,
        }
        .validate()?;
        if let Some([w, h]) = self.screen {
            ensure!(
                u64::from(w) * u64::from(h) <= 8_388_608,
                "RFVP native frame pixel budget"
            );
        }
        #[cfg(not(any(feature = "nfs", feature = "smb")))]
        ensure!(
            !self.remote,
            "enable RFVP nfs or smb feature for remote resources"
        );
        Ok(())
    }
}
struct Factory;
impl VmFactory for Factory {
    fn create(&self, id: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(spec.program.is_empty(), "RFVP executes native HCB");
        Ok(Box::new(RfvpVm::new(
            id,
            serde_json::from_value(spec.config.clone())?,
        )?))
    }
}
pub fn register(registry: &mut AdapterRegistry) -> Result<()> {
    registry.register("rfvp", Arc::new(Factory))
}
const FRAME: u32 = 0x52000000;
struct Movie {
    epoch: u64,
    playing: bool,
    frame: Option<(u32, u32, Vec<u8>)>,
}
enum Control {
    Tick {
        now: u64,
        inputs: Vec<InputFrame>,
        focused: bool,
        movie: Option<Movie>,
    },
    Stop,
}
struct MovieOutput {
    command: MovieCommand,
    reader: Option<Arc<dyn crysirror_core::service::AssetReader>>,
}
struct Product {
    rgba: Vec<u8>,
    pcm: Vec<[f32; 2]>,
    ui: Vec<Value>,
    movies: Vec<MovieOutput>,
    halted: bool,
    frames: u64,
}
enum Output {
    Ready(&'static str, Vec<Value>),
    Frame(Product),
    Failed(String),
}
// Keep this last in Worker. Disconnect both bounded queues and the bootstrap
// channel before waiting for the VM to finish its exit save.
struct SessionExit(Option<std::thread::JoinHandle<()>>);
impl Drop for SessionExit {
    fn drop(&mut self) {
        if let Some(thread) = self.0.take() {
            let _ = thread.join();
        }
    }
}

struct Worker {
    storage: Option<mpsc::SyncSender<Arc<dyn ClientStorage>>>,
    tx: mpsc::SyncSender<Control>,
    rx: mpsc::Receiver<Output>,
    _session: SessionExit,
}
impl Worker {
    fn new(config: Config) -> Result<Self> {
        let (storage, srx) = mpsc::sync_channel::<Arc<dyn ClientStorage>>(1);
        let (tx, commands) = mpsc::sync_channel(1);
        let (products, rx) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("crysirror-rfvp-session".into())
            .spawn(move || {
                let run =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<()> {
                        let storage = srx
                            .recv()
                            .context("RFVP resource capability disconnected")?;
                        #[cfg(any(
                            target_os = "macos",
                            target_os = "windows",
                            target_os = "linux"
                        ))]
                        if !embedded::requires_extensions(&config, &storage)? {
                            return embedded::session::run(config, storage, commands, &products);
                        }
                        extended::session::run(config, storage, commands, &products)
                    }));
                let error = match run {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(format!("{e:#}")),
                    Err(_) => Some("RFVP owner thread panicked".into()),
                };
                if let Some(error) = error {
                    let _ = products.send(Output::Failed(error));
                }
            })?;
        Ok(Self {
            storage: Some(storage),
            tx,
            rx,
            _session: SessionExit(Some(thread)),
        })
    }
}
pub struct RfvpVm {
    client: ClientId,
    config: Config,
    worker: Worker,
    backend: &'static str,
    ready: bool,
    pending: bool,
    halted: bool,
    inputs: Vec<InputFrame>,
    last: Option<(u64, InputFrame)>,
    last_dispatch: Option<u64>,
    movie: Option<(u64, u64)>,
    frames: u64,
}
impl RfvpVm {
    pub fn new(client: ClientId, config: Config) -> Result<Self> {
        config.validate()?;
        Ok(Self {
            client,
            worker: Worker::new(config.clone())?,
            config,
            backend: "pending",
            ready: false,
            pending: false,
            halted: false,
            inputs: Vec::new(),
            last: None,
            last_dispatch: None,
            movie: None,
            frames: 0,
        })
    }
    fn ui(&self, host: &mut dyn HostServices, ops: Vec<Value>) -> Result<()> {
        if !ops.is_empty() {
            host.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"ui":ops}))?)?;
        }
        Ok(())
    }
    fn run(&mut self, host: &mut dyn HostServices, input: InputFrame) -> Result<VmYield> {
        if let Some(tx) = self.worker.storage.take() {
            tx.try_send(host.storage(self.client)?)
                .map_err(|_| anyhow::anyhow!("RFVP capability delivery"))?;
        }
        let was_ready = self.ready;
        loop {
            match self.worker.rx.try_recv() {
                Ok(Output::Ready(backend, ui)) => {
                    self.backend = backend;
                    self.ready = true;
                    self.ui(host, ui)?;
                }
                Ok(Output::Failed(e)) => bail!("{e}"),
                Ok(Output::Frame(p)) => {
                    self.pending = false;
                    self.halted = p.halted;
                    self.frames = p.frames;
                    self.ui(host, p.ui)?;
                    let [width, height] = self.config.screen.unwrap_or([1024, 640]);
                    if !p.rgba.is_empty() {
                        let asset =
                            host.present_surface(self.client, FRAME, width, height, &p.rgba)?;
                        host.submit(
                            self.client,
                            &[Command::PutVisual {
                                id: FRAME,
                                node: VisualNode {
                                    z: 0,
                                    visual: Visual::Sprite(Sprite {
                                        asset,
                                        bounds: Rect {
                                            x: 0,
                                            y: 0,
                                            width,
                                            height,
                                        },
                                        tint: Color([255; 4]),
                                    }),
                                },
                            }],
                        )?;
                    }
                    if !p.pcm.is_empty() {
                        host.submit_pcm(self.client, 48000, &p.pcm)?;
                    }
                    for MovieOutput { command: m, reader } in p.movies {
                        match m {
                            MovieCommand::Play { epoch, name, audio } => {
                                let _ = name;
                                host.media_reader(
                                    self.client,
                                    0,
                                    reader.context("RFVP native Movie reader missing")?,
                                    MediaSourceOptions {
                                        looping: false,
                                        audio,
                                        gain: 1.,
                                    },
                                )?;
                                self.movie = Some((epoch, 0));
                            }
                            MovieCommand::Stop { epoch } => {
                                if self.movie.is_some_and(|(e, _)| e == epoch) {
                                    host.media_request(self.client, MediaRequest::Stop { id: 0 })?;
                                    self.movie = None;
                                }
                            }
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(_) if self.halted => break,
                Err(_) => bail!("RFVP owner disconnected"),
            }
        }
        if self.halted {
            return Ok(VmYield::Halted);
        }
        let now = host.now_ms();
        let sample = (now, input);
        if self.last != Some(sample) {
            self.last = Some(sample);
            if input.buttons_pressed != 0 || self.inputs.last().is_none_or(|p| *p != input) {
                ensure!(self.inputs.len() < 4096, "RFVP pending input budget");
                self.inputs.push(input);
            }
        }
        if self.ready && was_ready && !self.pending && self.last_dispatch != Some(now) {
            let movie = if let Some((epoch, revision)) = self.movie {
                let status = host.media_info(self.client, 0)?;
                ensure!(status.phase != MediaPhase::Failed, "RFVP Movie failed");
                let frame = if status.published_frames != revision {
                    let p = host
                        .media_frame(self.client, 0)?
                        .context("movie picture missing")?;
                    let [w, h] = p.size();
                    Some((w, h, p.rgba().to_vec()))
                } else {
                    None
                };
                let playing = matches!(status.phase, MediaPhase::Loading | MediaPhase::Playing);
                self.movie = playing.then_some((epoch, status.published_frames));
                Some(Movie {
                    epoch,
                    playing,
                    frame,
                })
            } else {
                None
            };
            self.worker.tx.try_send(Control::Tick {
                now,
                inputs: std::mem::take(&mut self.inputs),
                focused: host.window_focused(self.client)?.unwrap_or(true),
                movie,
            })?;
            self.pending = true;
            self.last_dispatch = Some(now);
        }
        Ok(VmYield::WaitUntil(now.saturating_add(1)))
    }
}
impl VmAdapter for RfvpVm {
    fn engine_id(&self) -> &'static str {
        "rfvp"
    }
    fn snapshot_schema(&self) -> u32 {
        1
    }
    fn preparation_pending(&self) -> bool {
        !self.ready
    }
    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        if budget == 0 {
            return Ok(VmYield::BudgetExhausted);
        }
        self.run(host, input)
            .map_err(|e| Error::Io(format!("{e:#}")))
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported(
            "RFVP framework snapshot; use original game saves",
        ))
    }
    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("RFVP framework snapshot"))
    }
    fn diagnostics(&self) -> Vec<u8> {
        serde_json::to_vec(&json!({"engine":"rfvp","mode":"integrated","backend":self.backend,"ready":self.ready,"worker_pending":self.pending,"frames":self.frames})).unwrap_or_default()
    }
}
impl Drop for RfvpVm {
    fn drop(&mut self) {
        let _ = self.worker.tx.try_send(Control::Stop);
    }
}
