// SPDX-License-Identifier: MPL-2.0
//! Compiled-program movies: `MOVIE[]`, `MOVIEINFO[]`, `MOVIEEND[]`
//! (manual `movie/*.html`). The movie plays above every layer through the
//! shared media service; until MOVIEEND the layers stay hidden behind it.
//! 0.5xx adds `MOVIEINFO[CODEC=file]` (a debug-mode format probe).
use super::{Runtime, syn};
use anyhow::{Context, Result, bail};
use crysirror_core::service::{HostServices, MediaPhase, MediaRequest};
use serde_json::json;

// SharedHost allocates a surface for each client-local media slot
// (0..1024). Only the compositing layer uses the high ID range.
const MOVIE_MEDIA: u32 = 0;
const MOVIE2_MEDIA: u32 = 1;
/// Host layer id of the movie surface (outside the CG id range).
const MOVIE_LAYER: u32 = 0x5a00_0002;


/// 0.5xx `MOVIE2`: a Theora movie drawn into a layer (`0x44ab28`).
#[derive(Clone, Debug, Default)]
pub(super) struct Movie2 {
    layer: String,
    frames: Option<String>,
    size: [i64; 2],
    playing: bool,
    shown: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Movie {
    file: String,
    asset: Option<String>,
    rect: Option<[i64; 4]>,
    volume: i64,
    playing: bool,
    /// Media frame path once playback is published.
    frames: Option<String>,
    shown: bool,
    open: bool,
}

impl Runtime {
    fn movie_rect(&self) -> [i64; 4] {
        let m = &self.movie;
        m.rect.unwrap_or([0, 0, i64::from(self.config.canvas[0]), i64::from(self.config.canvas[1])])
    }
    fn movie_layer(&self, host: &mut dyn HostServices, paint: serde_json::Value) -> Result<()> {
        let [x, y, w, h] = self.movie_rect();
        host.submit_engine(
            self.id,
            1,
            &serde_json::to_vec(&json!({"layers":[{"op":"put","layer":{"id":MOVIE_LAYER,
                "rect":[x,y,w.max(1),h.max(1)],"order":[i32::MAX,0],"paint":paint}}]}))?,
        )?;
        Ok(())
    }

    pub(super) fn movie_command(&mut self, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        let a = syn::args(raw)?;
        for k in a.keys() {
            anyhow::ensure!(matches!(k.as_str(), "FILE" | "PLAY" | "X" | "Y" | "SX" | "SY" | "VOLUME" | "METHOD"), "unsupported MOVIE attribute {k}");
        }
        // 0.2xx `METHOD` (0.292 `0x432bf4`) picks the Windows playback
        // path: 0 an MCI window (`0x432efc`), 1 the engine's own player.
        // Both draw above every layer; the shared media service is used
        // for either, so the value is only evaluated.
        if let Some(v) = a.get("METHOD") {
            self.value(v)?;
        }
        if self.movie.volume == 0 && !self.movie.open {
            self.movie.volume = 256;
        }
        if let Some(file) = a.get("FILE") {
            let file = self.cg_text(file)?.replace('\\', "/");
            super::source::relative(&file)?;
            let storage = host.storage(self.id)?;
            let asset = [String::new(), ".mpg".into(), ".wmv".into(), ".avi".into(), ".mp4".into()]
                .iter()
                .map(|e| format!("{file}{e}"))
                .find(|p| storage.metadata(crysirror_core::path::Mount::Asset, p).ok().flatten().is_some_and(|m| !m.is_directory));
            self.movie.file = file;
            self.movie.asset = asset;
        }
        let mut rect = self.movie_rect();
        let mut sized = false;
        for (k, i) in [("X", 0), ("Y", 1), ("SX", 2), ("SY", 3)] {
            if let Some(v) = a.get(k) {
                rect[i] = self.value(v)?.int();
                sized = true;
            }
        }
        if sized {
            self.movie.rect = Some(rect);
        }
        if let Some(v) = a.get("VOLUME") {
            self.movie.volume = self.value(v)?.int().clamp(0, 256);
            if self.movie.playing {
                host.media_request(self.id, MediaRequest::SetGain { id: MOVIE_MEDIA, gain: self.movie.volume as f32 / 256. })?;
            }
        }
        match a.get("PLAY").map(|v| self.value(v).map(|v| v.int() != 0)).transpose()? {
            Some(true) => {
                let asset = self.movie.asset.clone().with_context(|| format!("MOVIE file {} not found", self.movie.file))?;
                let path = host.media_request(
                    self.id,
                    MediaRequest::Play { id: MOVIE_MEDIA, asset, looping: false, audio: true, gain: self.movie.volume as f32 / 256. },
                )?;
                self.movie.frames = Some(path.relative().to_owned());
                self.movie.playing = true;
                self.movie.shown = false;
                self.movie.open = true;
                // The movie window covers the layers from the start.
                self.movie_layer(host, json!({"kind":"solid","color":[0,0,0,255]}))?;
            }
            Some(false) => {
                if self.movie.playing {
                    host.media_request(self.id, MediaRequest::Stop { id: MOVIE_MEDIA })?;
                }
                self.movie.playing = false;
            }
            None => {
                if sized && self.movie.open {
                    let paint = match (&self.movie.frames, self.movie.shown) {
                        (Some(p), true) => json!({"kind":"image","asset":p}),
                        _ => json!({"kind":"solid","color":[0,0,0,255]}),
                    };
                    self.movie_layer(host, paint)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn movie_info(&mut self, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        let a = syn::args(raw)?;
        let out = a.get("LET").context("MOVIEINFO needs LET")?.clone();
        if let Some(file) = a.get("CODEC") {
            // Debug-mode probe of the stream header: 1 = MPEG-1 system
            // stream, 2 = other MPEG program stream, 3 = anything else.
            let file = self.cg_text(file)?.replace('\\', "/");
            let path = super::saves::file_path(&file)?;
            let head = host.storage(self.id)?.read(&path).map(|b| b[..b.len().min(5)].to_vec()).unwrap_or_default();
            let codec = match head.as_slice() {
                [0, 0, 1, 0xba, b] if b >> 4 == 2 => 1,
                [0, 0, 1, 0xba, _] => 2,
                _ => 3,
            };
            return self.store_number(&out, syn::Value::Int(codec));
        }
        self.movie_poll(host)?;
        let rect = self.movie_rect();
        let flag = |k: &str| -> Result<bool> { a.get(k).map(|v| self.value(v).map(|v| v.int() != 0)).transpose().map(|v| v.unwrap_or(false)) };
        let value = if flag("PLAY")? {
            i64::from(self.movie.playing)
        } else if flag("X")? {
            rect[0]
        } else if flag("Y")? {
            rect[1]
        } else if flag("SX")? {
            rect[2]
        } else if flag("SY")? {
            rect[3]
        } else if flag("VOLUME")? {
            self.movie.volume
        } else {
            bail!("MOVIEINFO without a query: {raw}")
        };
        self.store_number(&out, syn::Value::Int(value))
    }

    pub(super) fn movie_end(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if self.movie.open {
            host.media_request(self.id, MediaRequest::Stop { id: MOVIE_MEDIA })?;
            host.media_request(self.id, MediaRequest::Remove { id: MOVIE_MEDIA })?;
            host.submit_engine(self.id, 1, &serde_json::to_vec(&json!({"layers":[{"op":"remove","id":MOVIE_LAYER}]}))?)?;
        }
        let volume = self.movie.volume;
        self.movie = Movie { volume, ..Default::default() };
        Ok(())
    }

    /// Show decoded frames once published; a finished movie stops playing.
    pub(super) fn movie_poll(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if !self.movie.playing {
            return Ok(());
        }
        let info = host.media_info(self.id, MOVIE_MEDIA)?;
        if matches!(info.phase, MediaPhase::Ended | MediaPhase::Stopped | MediaPhase::Failed) {
            self.movie.playing = false;
            return Ok(());
        }
        if info.published_frames > 0 && !self.movie.shown {
            if let Some(p) = self.movie.frames.clone() {
                self.movie_layer(host, json!({"kind":"image","asset":p}))?;
                self.movie.shown = true;
            }
        }
        Ok(())
    }
}

/// `.ymv` frame movies on layers (`YMV`, `YMVINFO`, `YMVEND`; 0.495
/// `0x458ee0`/`0x459b98`/`0x459a64`, 0.555 `0x458578`/`0x4590b8`/`0x458f80`).
/// The movie is a frame store: FRAME=n decodes frame n (clamped) into the
/// layer image; nothing plays by itself.
impl Runtime {
    fn ymv_layer(&self, a: &syn::Args) -> Result<String> {
        let id = a.get("ID").map(|v| self.cg_text(v)).transpose()?.context("YMV needs ID")?;
        let id = match a.get("IDNO") {
            Some(n) => format!("{id}.{}", self.value(n)?.int()),
            None => id,
        };
        let tree = self.cg.as_deref().context("YMV without layers")?;
        let path = tree.resolve(&id)?;
        anyhow::ensure!(tree.nodes.contains_key(&path), "YMV names a missing layer {id} (error 101250)");
        Ok(path)
    }

    pub(super) fn ymv_command(&mut self, name: &str, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        let a = syn::args(raw)?;
        let keys: &[&str] = match name {
            "YMV" => &["ID", "IDNO", "FILE", "FRAME"],
            "YMVEND" => &["ID", "IDNO"],
            _ => &["ID", "IDNO", "LET", "NUM", "SX", "SY", "FPS"],
        };
        for k in a.keys() {
            anyhow::ensure!(keys.contains(&k.as_str()), "unsupported {name} attribute {k}");
        }
        let path = self.ymv_layer(&a)?;
        match name {
            "YMVEND" => {
                self.ymvs.remove(&path);
            }
            "YMVINFO" => {
                let out = a.get("LET").context("YMVINFO needs LET")?.clone();
                let on = |rt: &Self, k: &str| -> Result<bool> { Ok(a.get(k).map(|v| rt.value(v).map(|v| v.int())).transpose()?.unwrap_or(0) != 0) };
                let value = match self.ymvs.get(&path) {
                    None => 0,
                    Some(m) if on(self, "NUM")? => i64::from(m.frames),
                    Some(m) if on(self, "SX")? => i64::from(m.size[0]),
                    Some(m) if on(self, "SY")? => i64::from(m.size[1]),
                    Some(m) if on(self, "FPS")? => i64::from(m.fps),
                    Some(_) => return Ok(()),
                };
                self.store_number(&out, syn::Value::Int(value))?;
            }
            _ => {
                if let Some(file) = a.get("FILE") {
                    let file = self.cg_text(file)?.replace('\\', "/");
                    super::source::relative(&file)?;
                    let storage = host.storage(self.id)?;
                    let vfs = crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset, &file)?;
                    anyhow::ensure!(storage.metadata(vfs.mount(), vfs.relative())?.is_some(), "YMV file {file} is missing (error 104010)");
                    let bytes = storage.read(&vfs)?;
                    anyhow::ensure!(bytes.len() <= 256 << 20, "YMV size");
                    let movie = crysirror_image::ymv::Ymv::parse(bytes).with_context(|| format!("YMV {file}"))?;
                    self.ymvs.insert(path.clone(), std::sync::Arc::new(movie));
                }
                if let Some(frame) = a.get("FRAME") {
                    let frame = self.value(frame)?.int();
                    let Some(movie) = self.ymvs.get(&path).cloned() else { return Ok(()) };
                    let image = movie.frame(frame)?;
                    let size = [image.width, image.height];
                    let rgba = crysirror_core::image_processing::RgbaImage::new(self.id, size, std::sync::Arc::from(image.rgba))?;
                    let tree = self.cg.as_deref_mut().context("YMV without layers")?;
                    let host_id = tree.nodes.get(&path).map(|n| n.host).context("YMV layer vanished")?;
                    let published = host.publish_image_resource(self.id, host_id, std::sync::Arc::new(rgba))?;
                    let asset = published.path.relative().to_owned();
                    self.owned_bitmaps.insert(asset.clone());
                    let tree = self.cg.as_deref_mut().unwrap();
                    let n = tree.entry(&path, false)?.context("YMV layer vanished")?;
                    n.image = super::cg::CgImage::Asset { path: asset, size };
                    n.set = false;
                    tree.dirty = true;
                }
            }
        }
        Ok(())
    }
}

impl Runtime {
    /// `MOVIE2[ID IDNO FILE SX SY]` (0.555 `0x44ab28`): play FILE into the
    /// layer ID (missing layer: error 101250). PLAY and VOLUME are declared
    /// but the handler never reads them. SX/SY default to the screen.
    pub(super) fn movie2_command(&mut self, name: &str, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        let a = syn::args(raw)?;
        match name {
            "MOVIE2END" => {
                // `0x44b1b4` stops the stream (`0x40fe84`).
                anyhow::ensure!(a.is_empty(), "MOVIE2END takes no attributes");
                if let Some(m) = self.movie2.take() {
                    host.media_request(self.id, MediaRequest::Stop { id: MOVIE2_MEDIA })?;
                    host.media_request(self.id, MediaRequest::Remove { id: MOVIE2_MEDIA })?;
                    if let Some(tree) = self.cg.as_deref_mut()
                        && let Some(n) = tree.entry(&m.layer, false)?
                        && m.shown
                    {
                        n.image = super::cg::CgImage::None;
                        tree.dirty = true;
                    }
                }
                Ok(())
            }
            "MOVIE2INFO" => {
                // `0x44b1d8`: PLAY the playing flag, SX the stream's current
                // sample (`theoralib_w_nowsample`), SY the movie height,
                // VOLUME the volume, CODEC the stream kind of a file.
                for k in a.keys() {
                    anyhow::ensure!(matches!(k.as_str(), "PLAY" | "SX" | "SY" | "VOLUME" | "CODEC" | "LET"), "unsupported MOVIE2INFO attribute {k}");
                }
                let out = a.get("LET").context("MOVIE2INFO needs LET")?.clone();
                self.movie2_poll(host)?;
                let flag = |rt: &Self, k: &str| -> Result<bool> { a.get(k).map(|v| rt.value(v).map(|v| v.int() != 0)).transpose().map(|v| v.unwrap_or(false)) };
                let value = if flag(self, "PLAY")? {
                    i64::from(self.movie2.as_ref().is_some_and(|m| m.playing))
                } else if flag(self, "SX")? {
                    match &self.movie2 {
                        Some(_) => {
                            let info = host.media_info(self.id, MOVIE2_MEDIA)?;
                            if info.frame_ms > 0 { (info.position_ms / info.frame_ms) as i64 } else { 0 }
                        }
                        None => 0,
                    }
                } else if flag(self, "SY")? {
                    self.movie2.as_ref().map_or(0, |m| m.size[1])
                } else if flag(self, "VOLUME")? {
                    self.movie.volume
                } else if let Some(file) = a.get("CODEC") {
                    let file = self.cg_text(file)?.replace('\\', "/");
                    let path = super::saves::file_path(&file)?;
                    match host.storage(self.id)?.read(&path) {
                        Ok(b) => match b.get(..5) {
                            Some([0, 0, 1, 0xba, x]) if x & 0xf0 == 0x20 => 1,
                            Some([0, 0, 1, 0xba, x]) if x & 0xc0 == 0x40 => 2,
                            _ => 255,
                        },
                        Err(_) => 0,
                    }
                } else {
                    return Ok(());
                };
                self.store_number(&out, syn::Value::Int(value))
            }
            _ => {
                for k in a.keys() {
                    anyhow::ensure!(matches!(k.as_str(), "ID" | "IDNO" | "FILE" | "PLAY" | "SX" | "SY" | "VOLUME"), "unsupported MOVIE2 attribute {k}");
                }
                let layer = match a.get("ID") {
                    Some(id) => {
                        let mut id = self.cg_text(id)?;
                        if let Some(n) = a.get("IDNO") {
                            id = format!("{id}.{}", self.value(n)?.int());
                        }
                        let tree = self.cg.as_deref().context("MOVIE2 without layers")?;
                        let path = tree.resolve(&id)?;
                        anyhow::ensure!(tree.nodes.contains_key(&path), "MOVIE2 names a missing layer {id} (error 101250)");
                        path
                    }
                    None => bail!("MOVIE2 without ID draws over the screen; no evidence for that path"),
                };
                let mut size = self.movie2.as_ref().map_or([i64::from(self.config.canvas[0]), i64::from(self.config.canvas[1])], |m| m.size);
                for (k, i) in [("SX", 0), ("SY", 1)] {
                    if let Some(v) = a.get(k) {
                        size[i] = self.value(v)?.int();
                    }
                }
                if let Some(file) = a.get("FILE") {
                    if !a.contains_key("SX") {
                        size[0] = i64::from(self.config.canvas[0]);
                    }
                    if !a.contains_key("SY") {
                        size[1] = i64::from(self.config.canvas[1]);
                    }
                    let file = self.cg_text(file)?.replace('\\', "/");
                    super::source::relative(&file)?;
                    let storage = host.storage(self.id)?;
                    // A missing file leaves the current movie untouched.
                    if storage.metadata(crysirror_core::path::Mount::Asset, &file)?.is_none() {
                        return Ok(());
                    }
                    if self.movie2.is_some() {
                        host.media_request(self.id, MediaRequest::Stop { id: MOVIE2_MEDIA })?;
                        host.media_request(self.id, MediaRequest::Remove { id: MOVIE2_MEDIA })?;
                    }
                    let path = host.media_request(
                        self.id,
                        MediaRequest::Play { id: MOVIE2_MEDIA, asset: file, looping: false, audio: true, gain: self.movie.volume.max(0) as f32 / 256. },
                    )?;
                    self.movie2 = Some(Movie2 { layer, frames: Some(path.relative().to_owned()), size, playing: true, shown: false });
                } else if let Some(m) = &mut self.movie2 {
                    m.size = size;
                }
                Ok(())
            }
        }
    }

    /// Show MOVIE2 frames on the layer once the decoder publishes them.
    pub(super) fn movie2_poll(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let Some(m) = &mut self.movie2 else { return Ok(()) };
        if !m.playing {
            return Ok(());
        }
        let info = host.media_info(self.id, MOVIE2_MEDIA)?;
        if matches!(info.phase, MediaPhase::Ended | MediaPhase::Stopped | MediaPhase::Failed) {
            m.playing = false;
        }
        if info.published_frames > 0 && !m.shown {
            m.shown = true;
            let (layer, frames, size) = (m.layer.clone(), m.frames.clone(), m.size);
            if let (Some(tree), Some(frames)) = (self.cg.as_deref_mut(), frames)
                && let Some(n) = tree.entry(&layer, false)?
            {
                n.image = super::cg::CgImage::Asset { path: frames, size: [size[0].clamp(1, 8192) as u32, size[1].clamp(1, 8192) as u32] };
                n.set = false;
                tree.dirty = true;
            }
        }
        Ok(())
    }
}


#[test]
fn movie_uses_client_media_slot_with_independent_layer_id() {
    use crysirror_runtime::{AdapterRegistry, Project};
    let root = tempfile::tempdir().unwrap();
    let save = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("op.dat"),
        include_bytes!("../../crysirror-video/tests/fixtures/red_blue.mpg"),
    ).unwrap();
    let config = crate::YstConfig {
        scripts: vec![], canvas: [320, 240], sound: false, compiled: Some("ysbin".into()),
    };
    let project: Project = serde_json::from_value(json!({
        "schema":2, "name":"movie", "content_revision":"1", "assets":"game", "canvas":[320,240],
        "clients":[{"name":"game","game":"movie","adapter":crate::YST_ENGINE_ID,"config":config}]
    })).unwrap();
    let mut registry = AdapterRegistry::default();
    crate::register(&mut registry).unwrap();
    let mut rt = crysirror_runtime::Runtime::with_asset_root(project, root.path(), save.path(), registry).unwrap();
    let id = rt.client_id("game").unwrap();
    let mut vm = Runtime::new(id, config);
    vm.movie_command(r#"FILE="op.dat""#, &mut rt.host).unwrap();
    vm.movie_command("PLAY=1", &mut rt.host).unwrap();
    assert!(vm.movie.playing && vm.movie.open);
    assert_ne!(MOVIE_MEDIA, MOVIE2_MEDIA);
    assert!(rt.host.media_info(id, MOVIE_MEDIA).is_ok());
    vm.movie_end(&mut rt.host).unwrap();
    assert!(!vm.movie.playing && !vm.movie.open);
}
