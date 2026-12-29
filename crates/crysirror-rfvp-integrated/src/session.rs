//! Both VM ABIs use the same CrySirror clock, storage, input and output.
use super::{audio::Audio, rfvp};
use crate::{Config, Control, Nls, Output, Product};
use anyhow::Result;
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{ClientStorage, InputFrame, buttons},
};
use rfvp::host_api::*;
use rfvp::{RfvpBootConfig, RfvpCore, RfvpCoreConfig};
use std::sync::{Arc, mpsc};
pub(super) struct NativeHost {
    pub(super) root: String,
    default_font: String,
    pub(super) storage: Arc<dyn ClientStorage>,
    now_us: u64,
    renderer: SoftRaster,
    pub(super) audio: Audio,
}
impl NativeHost {
    fn asset(&self, path: &str) -> RfvpResult<VfsPath> {
        let path = path.replace('\\', "/");
        let path = path.strip_prefix("./").unwrap_or(&path);
        let rel = if path.eq_ignore_ascii_case("default.ttf") {
            self.default_font.clone()
        } else if self.root.is_empty() {
            path.to_owned()
        } else {
            format!("{}/{path}", self.root)
        };
        VfsPath::new(Mount::Asset, &rel).map_err(|_| RfvpError::InvalidArgument)
    }
    fn capability(&self) -> RfvpResult<&Arc<dyn ClientStorage>> {
        Ok(&self.storage)
    }
}
/// A file opened from the capability storage.
pub struct AssetFile(Arc<dyn crysirror_core::service::AssetReader>);
impl RfvpFile for AssetFile {
    fn len(&mut self) -> RfvpResult<u64> {
        self.0.len().map_err(|_| RfvpError::Io)
    }
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> RfvpResult<usize> {
        self.0.read_at(offset, buf).map_err(|_| RfvpError::Io)
    }
}

/// Saves under the save mount (`rfvp/<game path>`).
struct SaveStorage(Arc<dyn ClientStorage>);
impl SaveStorage {
    fn path(path: &str) -> RfvpResult<VfsPath> {
        let path = path.replace('\\', "/");
        let path = path.trim_start_matches("./").trim_start_matches('/');
        VfsPath::new(Mount::Save, &format!("rfvp/{path}")).map_err(|_| RfvpError::InvalidArgument)
    }
}
impl RfvpStorage for SaveStorage {
    fn read(&self, path: &str) -> RfvpResult<Vec<u8>> {
        self.0
            .read(&Self::path(path)?)
            .map_err(|_| RfvpError::NotFound)
    }
    fn write(&self, path: &str, bytes: &[u8]) -> RfvpResult<()> {
        self.0
            .write_atomic(&Self::path(path)?, bytes)
            .map_err(|_| RfvpError::Io)
    }
    fn exists(&self, path: &str) -> bool {
        Self::path(path).is_ok_and(|p| self.0.exists(&p))
    }
    fn remove(&self, path: &str) -> RfvpResult<()> {
        self.0.remove(&Self::path(path)?).map_err(|_| RfvpError::Io)
    }
    fn list(&self, dir: &str) -> RfvpResult<Vec<String>> {
        let dir = dir.replace('\\', "/");
        let dir = dir.trim_matches('/');
        let rel = if dir.is_empty() {
            "rfvp".to_owned()
        } else {
            format!("rfvp/{dir}")
        };
        self.0
            .list(Mount::Save, &rel)
            .map_err(|_| RfvpError::NotFound)
    }
}

impl RfvpFileSystem for NativeHost {
    type File = AssetFile;
    fn open(&mut self, path: &str) -> RfvpResult<AssetFile> {
        let p = self.asset(path)?;
        let reader = self
            .capability()?
            .open_asset(&p)
            .map_err(|_| RfvpError::NotFound)?;
        Ok(AssetFile(reader))
    }
    fn storage(&mut self) -> Option<Arc<dyn RfvpStorage>> {
        Some(Arc::new(SaveStorage(self.storage.clone())))
    }
    fn game_files(&mut self) -> Option<Arc<dyn RfvpStorage>> {
        Some(Arc::new(GameStorage {
            storage: self.storage.clone(),
            root: self.root.clone(),
        }))
    }
    fn metadata(&mut self, path: &str) -> RfvpResult<RfvpFileInfo> {
        let p = self.asset(path)?;
        let storage = self.capability()?;
        let meta = storage
            .metadata(Mount::Asset, p.relative())
            .map_err(|_| RfvpError::Io)?
            .ok_or(RfvpError::NotFound)?;
        Ok(if meta.is_directory {
            RfvpFileInfo {
                len: 0,
                kind: rfvp::host_api::RfvpFileKind::Directory,
            }
        } else {
            RfvpFileInfo::file(meta.size.unwrap_or(0))
        })
    }
    fn enumerate_by_extension(
        &mut self,
        root: &str,
        extension_without_dot: &str,
        visitor: &mut dyn FnMut(&str, RfvpFileInfo) -> RfvpResult<()>,
    ) -> RfvpResult<()> {
        let dir = self.asset(if root.is_empty() || root == "." {
            "."
        } else {
            root
        });
        let dir = match dir {
            Ok(d) => d.relative().to_owned(),
            Err(_) => self.root.clone(),
        };
        let dir = if root.is_empty() || root == "." {
            self.root.clone()
        } else {
            dir
        };
        let storage = self.capability()?.clone();
        let names = storage
            .list(Mount::Asset, &dir)
            .map_err(|_| RfvpError::NotFound)?;
        let ext = format!(".{}", extension_without_dot.to_ascii_lowercase());
        for name in names {
            if name.to_ascii_lowercase().ends_with(&ext) {
                let rel = if dir.is_empty() {
                    name.clone()
                } else {
                    format!("{dir}/{name}")
                };
                let len = storage
                    .metadata(Mount::Asset, &rel)
                    .ok()
                    .flatten()
                    .and_then(|m| m.size)
                    .unwrap_or(0);
                visitor(&name, RfvpFileInfo::file(len))?;
            }
        }
        Ok(())
    }
}

struct GameStorage {
    pub(super) storage: Arc<dyn ClientStorage>,
    pub(super) root: String,
}
impl GameStorage {
    fn path(&self, path: &str) -> RfvpResult<VfsPath> {
        let path = path.replace('\\', "/");
        let path = path.strip_prefix("./").unwrap_or(&path);
        VfsPath::new(
            Mount::Asset,
            &if self.root.is_empty() {
                path.into()
            } else {
                format!("{}/{path}", self.root)
            },
        )
        .map_err(|_| RfvpError::InvalidArgument)
    }
}
impl RfvpStorage for GameStorage {
    fn read(&self, p: &str) -> RfvpResult<Vec<u8>> {
        let mut file = self.open(p)?;
        file.read_to_vec(256 * 1024 * 1024)
    }
    fn read_prefix(&self, p: &str, n: usize) -> RfvpResult<Vec<u8>> {
        let mut file = self.open(p)?;
        let mut buf = vec![0; n.min(file.len()? as usize)];
        file.read_exact_at(0, &mut buf)?;
        Ok(buf)
    }
    fn open(&self, p: &str) -> RfvpResult<Box<dyn RfvpFile + Send>> {
        Ok(Box::new(AssetFile(
            self.storage
                .open_asset(&self.path(p)?)
                .map_err(|_| RfvpError::NotFound)?,
        )))
    }
    fn write(&self, _: &str, _: &[u8]) -> RfvpResult<()> {
        Err(RfvpError::Unsupported)
    }
    fn remove(&self, _: &str) -> RfvpResult<()> {
        Err(RfvpError::Unsupported)
    }
    fn exists(&self, p: &str) -> bool {
        self.path(p).is_ok_and(|p| self.storage.exists(&p))
    }
    fn list(&self, p: &str) -> RfvpResult<Vec<String>> {
        let rel = if p.is_empty() {
            self.root.clone()
        } else {
            self.path(p)?.relative().into()
        };
        self.storage
            .list(Mount::Asset, &rel)
            .map_err(|_| RfvpError::Io)
    }
}
impl RfvpClock for NativeHost {
    fn ticks_us(&mut self) -> u64 {
        self.now_us
    }
    fn wall_time(&mut self) -> Option<WallTime> {
        use chrono::{Datelike, Timelike};
        let t = chrono::Local::now();
        Some(WallTime {
            year: t.year() as u16,
            month: t.month() as u8,
            day: t.day() as u8,
            day_of_week: t.weekday().num_days_from_sunday() as u8,
            hour: t.hour() as u8,
            minute: t.minute() as u8,
        })
    }
}
impl RfvpHost for NativeHost {
    type FileSystem = Self;
    type Renderer = SoftRaster;
    type Audio = Audio;
    type Clock = Self;
    fn fs(&mut self) -> &mut Self {
        self
    }
    fn renderer(&mut self) -> &mut SoftRaster {
        &mut self.renderer
    }
    fn audio(&mut self) -> &mut Audio {
        &mut self.audio
    }
    fn clock(&mut self) -> &mut Self {
        self
    }
    fn log(&mut self, level: RfvpLogLevel, msg: &str) {
        if matches!(level, RfvpLogLevel::Error | RfvpLogLevel::Warn) {
            eprintln!("RFVP {level:?}: {msg}");
        }
    }
}
/// Only the extended host ABI exports cursor and movie command queues.
pub(super) struct Extensions {
    pub initialize: fn(&mut Session) -> Result<Vec<serde_json::Value>>,
    pub observe: fn(&mut Session, Option<crate::Movie>) -> Result<()>,
    pub updates: fn(&mut Session) -> Result<(Vec<crate::MovieOutput>, Vec<serde_json::Value>)>,
}
pub(super) struct Session {
    pub(super) core: RfvpCore,
    pub(super) host: NativeHost,
    size: [u32; 2],
    last_down: u64,
    last_pointer: [i32; 2],
    pub(super) extra: super::State,
}
impl Drop for Session {
    fn drop(&mut self) {
        super::shutdown(&mut self.core, &mut self.host);
    }
}
impl Session {
    fn push_input(&mut self, input: InputFrame) -> Result<()> {
        let pointer = [input.pointer_x, input.pointer_y];
        let in_screen = pointer[0] >= 0
            && pointer[1] >= 0
            && (pointer[0] as u32) < self.size[0]
            && (pointer[1] as u32) < self.size[1];
        let mut events = Vec::new();
        if pointer != self.last_pointer {
            events.push(RfvpEvent::PointerMove {
                x: pointer[0],
                y: pointer[1],
                in_screen,
            });
            self.last_pointer = pointer;
        }
        let down = input.buttons_down | input.buttons_pressed;
        let pressed = (down & !self.last_down) | input.buttons_pressed;
        let released = self.last_down & !input.buttons_down;
        let modifiers = if down & buttons::CTRL != 0 {
            InputModifiers::CONTROL
        } else {
            InputModifiers::empty()
        };
        for (bit, button) in [
            (buttons::MOUSE_LEFT, PointerButton::Left),
            (buttons::MOUSE_RIGHT, PointerButton::Right),
        ] {
            if pressed & bit != 0 {
                events.push(RfvpEvent::PointerDown {
                    button,
                    x: pointer[0],
                    y: pointer[1],
                });
            }
            if released & bit != 0 {
                events.push(RfvpEvent::PointerUp {
                    button,
                    x: pointer[0],
                    y: pointer[1],
                });
            }
        }
        for (bit, key) in [
            (buttons::ENTER, KeyCode::Return),
            (buttons::SPACE, KeyCode::Space),
            (buttons::ESCAPE, KeyCode::Escape),
            (buttons::LEFT, KeyCode::Left),
            (buttons::RIGHT, KeyCode::Right),
            (buttons::UP, KeyCode::Up),
            (buttons::DOWN, KeyCode::Down),
            (buttons::CTRL, KeyCode::Control),
            (buttons::SHIFT, KeyCode::Shift),
            (buttons::TAB, KeyCode::Tab),
            (buttons::BACKSPACE, KeyCode::Backspace),
            (buttons::F1, KeyCode::Function(1)),
            (buttons::F2, KeyCode::Function(2)),
            (buttons::F3, KeyCode::Function(3)),
            (buttons::F4, KeyCode::Function(4)),
            (buttons::F5, KeyCode::Function(5)),
            (buttons::F6, KeyCode::Function(6)),
            (buttons::F7, KeyCode::Function(7)),
            (buttons::F8, KeyCode::Function(8)),
            (buttons::F9, KeyCode::Function(9)),
            (buttons::F10, KeyCode::Function(10)),
            (buttons::F11, KeyCode::Function(11)),
            (buttons::F12, KeyCode::Function(12)),
        ] {
            if pressed & bit != 0 {
                events.push(RfvpEvent::KeyDown {
                    key,
                    repeat: false,
                    modifiers,
                });
            }
            if released & bit != 0 {
                events.push(RfvpEvent::KeyUp { key, modifiers });
            }
        }
        for (bit, delta_y) in [(buttons::WHEEL_UP, 1), (buttons::WHEEL_DOWN, -1)] {
            if input.buttons_pressed & bit != 0 {
                events.push(RfvpEvent::Wheel {
                    delta_x: 0,
                    delta_y,
                });
            }
        }
        self.last_down = down;
        for event in events {
            self.core
                .push_event(event)
                .map_err(|e| anyhow::anyhow!("RFVP input: {e:?}"))?;
        }
        Ok(())
    }
}
pub(super) fn native_error(e: RfvpError) -> anyhow::Error {
    anyhow::anyhow!("RFVP native host: {e:?}")
}

pub(crate) fn run(
    config: Config,
    storage: Arc<dyn ClientStorage>,
    commands: mpsc::Receiver<Control>,
    products: &mpsc::SyncSender<Output>,
) -> Result<()> {
    let size = config.screen.unwrap_or([1024, 640]);
    let mut s = Session {
        core: RfvpCore::new(RfvpCoreConfig {
            virtual_width: size[0],
            virtual_height: size[1],
            max_pending_events: 4096,
        }),
        host: NativeHost {
            root: config.root,
            default_font: config.default_font,
            storage,
            now_us: 0,
            renderer: SoftRaster::new(size[0], size[1]),
            audio: Audio::new(),
        },
        size,
        last_down: 0,
        last_pointer: [-1, -1],
        extra: Default::default(),
    };
    let nls = match config.nls {
        Nls::Sjis => rfvp::script::parser::Nls::ShiftJIS,
        Nls::Gbk => rfvp::script::parser::Nls::GBK,
        Nls::Utf8 => rfvp::script::parser::Nls::UTF8,
    };
    s.core
        .boot(
            &mut s.host,
            RfvpBootConfig {
                asset_root: ".",
                nls,
                ..Default::default()
            },
        )
        .map_err(|e| {
            anyhow::anyhow!(
                "RFVP boot: {e:?}: {}",
                s.core.last_error_detail().unwrap_or_default()
            )
        })?;
    let ui = if let Some(hooks) = super::EXTENSIONS {
        (hooks.initialize)(&mut s)?
    } else {
        Vec::new()
    };
    products.send(Output::Ready(super::NAME, ui))?;
    let mut last = None;
    let mut last_focus = true;
    while let Ok(command) = commands.recv() {
        match command {
            Control::Stop => {
                break;
            }
            Control::Tick {
                now,
                inputs,
                focused,
                movie,
            } => {
                if focused != last_focus {
                    s.core
                        .push_event(if focused {
                            RfvpEvent::FocusGained
                        } else {
                            RfvpEvent::FocusLost
                        })
                        .map_err(native_error)?;
                    last_focus = focused;
                }
                let elapsed = last
                    .replace(now)
                    .map_or(0, |p: u64| now.saturating_sub(p).min(100));
                s.host.now_us =
                    s.host
                        .now_us
                        .saturating_add(if focused { elapsed * 1000 } else { 0 });
                if let Some(hooks) = super::EXTENSIONS {
                    (hooks.observe)(&mut s, movie)?;
                } else if movie.is_some() {
                    anyhow::bail!("unexpected movie feedback on RFVP host-session");
                }
                for input in inputs {
                    s.push_input(if focused {
                        input
                    } else {
                        InputFrame::default()
                    })?;
                }
                if focused {
                    s.core.tick(&mut s.host).map_err(|e| {
                        anyhow::anyhow!(
                            "RFVP tick: {e:?}: {}",
                            s.core.last_error_detail().unwrap_or_default()
                        )
                    })?;
                }
                let pcm = s.host.audio.render(if focused { elapsed } else { 0 })?;
                let rgba = if focused {
                    s.host
                        .renderer
                        .frame()
                        .iter()
                        .flat_map(|p| p.to_le_bytes())
                        .collect()
                } else {
                    Vec::new()
                };
                let (movies, ui) = if let Some(hooks) = super::EXTENSIONS {
                    (hooks.updates)(&mut s)?
                } else {
                    Default::default()
                };
                let product = Product {
                    rgba,
                    pcm,
                    ui,
                    movies,
                    halted: s.core.quit_requested(),
                    frames: s.core.frame_index(),
                };
                products.send(Output::Frame(product))?;
            }
        }
    }
    Ok(())
}
