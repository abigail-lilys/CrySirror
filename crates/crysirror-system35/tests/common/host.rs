//! A host made of plain memory for the adapters of System 1 to 3.9: files,
//! saves, glyphs, sound and the window batches it is sent.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{
    AssetReader, AudioPlaybackInfo, AudioPreparation, AudioPreparePhase, AudioRequest,
    ClientStorage, FileSystem, FontHandle, FontInfo, FontJob, FontLibrary, FontLoadSpec,
    FontLoadState, GlyphCell, HostServices, InputFrame, MemoryAssetReader, SessionSeedMaterial,
    SessionSeedQuery, SessionSeedSource, SessionSeedState, StorageMetadata,
};
use crysirror_core::state::{ClientId, Command};
use crysirror_core::vm::{VmAdapter, VmYield};
use crysirror_core::{Error, Result};

#[derive(Default)]
pub struct Disk(
    pub Mutex<BTreeMap<(Mount, String), Vec<u8>>>,
    pub Mutex<Option<(Mount, String)>>,
);

impl ClientStorage for Disk {
    fn read(&self, path: &VfsPath) -> Result<Vec<u8>> {
        if self
            .1
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|(mount, name)| *mount == path.mount() && name == path.relative())
        {
            return Err(Error::Io("test read failure".into()));
        }
        self.0
            .lock()
            .unwrap()
            .get(&(path.mount(), path.relative().into()))
            .cloned()
            .ok_or(Error::NotFound)
    }
    fn open_read(&self, path: &VfsPath) -> Result<Arc<dyn AssetReader>> {
        Ok(Arc::new(MemoryAssetReader(self.read(path)?.into())))
    }
    fn write_atomic(&self, path: &VfsPath, data: &[u8]) -> Result<()> {
        assert_eq!(path.mount(), Mount::Save, "the game folder is read-only");
        self.0
            .lock()
            .unwrap()
            .insert((path.mount(), path.relative().into()), data.to_vec());
        Ok(())
    }
    fn remove(&self, path: &VfsPath) -> Result<()> {
        self.0
            .lock()
            .unwrap()
            .remove(&(path.mount(), path.relative().into()))
            .map(drop)
            .ok_or(Error::NotFound)
    }
    fn list(&self, mount: Mount, dir: &str) -> Result<Vec<String>> {
        if self
            .1
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|(m, name)| *m == mount && name == dir)
        {
            return Err(Error::Io("test directory failure".into()));
        }
        let head = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let all = self.0.lock().unwrap();
        let mut names: Vec<String> = all
            .keys()
            .filter(|k| k.0 == mount)
            .filter_map(|k| {
                k.1.strip_prefix(&head)?
                    .split('/')
                    .next()
                    .map(str::to_owned)
            })
            .collect();
        names.dedup();
        Ok(names)
    }
    fn metadata(&self, mount: Mount, name: &str) -> Result<Option<StorageMetadata>> {
        let all = self.0.lock().unwrap();
        Ok(all.get(&(mount, name.into())).map(|d| StorageMetadata {
            is_directory: false,
            size: Some(d.len() as u64),
            created_ms: None,
            // 1996-12-19 03:04:06 UTC
            modified_ms: Some(850_964_646_000),
            accessed_ms: None,
        }))
    }
}

/// Every glyph is a filled box of half its size on the base line.
struct Boxes;

impl FontLibrary for Boxes {
    fn begin(&self, _: FontLoadSpec) -> Result<FontJob> {
        Err(Error::Unsupported("test"))
    }
    fn status(&self, _: FontJob) -> Result<FontLoadState> {
        Err(Error::Unsupported("test"))
    }
    fn resolve(&self, _: &str) -> Result<Option<FontInfo>> {
        Ok(None)
    }
    fn release_job(&self, _: FontJob) -> Result<()> {
        Ok(())
    }
    fn release_font(&self, _: FontHandle) -> Result<()> {
        Ok(())
    }
    fn is_loaded(&self, _: &str) -> Result<bool> {
        Ok(true)
    }
    fn resolve_alias(&self, name: &str) -> Result<Option<String>> {
        Ok(Some(format!("real-{name}")))
    }
    fn line_height_for_em(&self, _: &str, em: f32) -> Result<f32> {
        Ok(em * 1.25)
    }
    fn glyph_id(&self, _: &str, c: char) -> Result<u32> {
        Ok(c as u32)
    }
    fn glyph_cell(&self, alias: &str, size: f32, _: u32) -> Result<GlyphCell> {
        assert_eq!(alias, "real-default");
        let side = (size / 1.25 / 2.) as u32;
        Ok(GlyphCell {
            origin: [0, -(side as i32)],
            width: side,
            height: side,
            coverage: vec![1.; (side * side) as usize],
        })
    }
}

struct Seed(ClientId);

impl SessionSeedQuery for Seed {
    fn client(&self) -> ClientId {
        self.0
    }
    fn poll(&mut self) -> Result<SessionSeedState> {
        Ok(SessionSeedState::Ready(SessionSeedMaterial {
            client: self.0,
            words: vec![7],
        }))
    }
    fn cancel(&mut self) {}
}

#[derive(Default)]
pub struct Host {
    pub disk: Arc<Disk>,
    pub now: u64,
    pub screen: (u32, u32, Vec<u8>),
    pub batches: Vec<String>,
    pub audio: Vec<AudioRequest>,
    pub released: Vec<u64>,
    pub audio_phase: Option<AudioPreparePhase>,
    pub playback: Option<(u32, AudioPlaybackInfo)>,
}

impl FileSystem for Host {
    fn read(&mut self, _: ClientId, path: &VfsPath) -> Result<Vec<u8>> {
        self.disk.read(path)
    }
    fn write_atomic(&mut self, _: ClientId, path: &VfsPath, data: &[u8]) -> Result<()> {
        self.disk.write_atomic(path, data)
    }
}

impl HostServices for Host {
    fn submit(&mut self, _: ClientId, _: &[Command]) -> Result<()> {
        Ok(())
    }
    fn now_ms(&self) -> u64 {
        self.now
    }
    fn storage(&mut self, _: ClientId) -> Result<Arc<dyn ClientStorage>> {
        Ok(self.disk.clone())
    }
    fn begin_session_seed(
        &mut self,
        client: ClientId,
        _: SessionSeedSource,
    ) -> Result<Box<dyn SessionSeedQuery>> {
        Ok(Box::new(Seed(client)))
    }
    fn font_library(&mut self, _: ClientId) -> Result<Arc<dyn FontLibrary>> {
        Ok(Arc::new(Boxes))
    }
    fn present_surface(
        &mut self,
        _: ClientId,
        id: u32,
        w: u32,
        h: u32,
        rgba: &[u8],
    ) -> Result<VfsPath> {
        self.screen = (w, h, rgba.to_vec());
        VfsPath::new(Mount::Asset, &format!("surface-{id}"))
    }
    fn submit_engine(&mut self, _: ClientId, schema: u32, data: &[u8]) -> Result<()> {
        assert_eq!(schema, 1);
        self.batches.push(String::from_utf8(data.to_vec()).unwrap());
        Ok(())
    }
    fn begin_audio(&mut self, _: ClientId, request: AudioRequest) -> Result<u64> {
        self.audio.push(request);
        Ok(self.audio.len() as u64)
    }
    fn submit_audio(&mut self, _: ClientId, request: AudioRequest) -> Result<()> {
        self.audio.push(request);
        Ok(())
    }
    fn audio_preparation(&mut self, _: ClientId, ticket: u64) -> Result<AudioPreparation> {
        let channel = match self.audio[ticket as usize - 1] {
            AudioRequest::Play { channel, .. }
            | AudioRequest::PlayResident { channel, .. }
            | AudioRequest::PlayMidiStream { channel, .. } => channel,
            _ => panic!("ticket did not address a play request"),
        };
        Ok(AudioPreparation {
            channel,
            phase: self.audio_phase.unwrap_or(AudioPreparePhase::Ready),
            error: None,
        })
    }
    fn release_audio(&mut self, _: ClientId, ticket: u64) -> Result<()> {
        self.released.push(ticket);
        Ok(())
    }
    fn audio_info(&self, _: ClientId, channel: u32) -> Result<Option<AudioPlaybackInfo>> {
        Ok(self.playback.filter(|p| p.0 == channel).map(|p| p.1))
    }
}

pub fn client() -> ClientId {
    ClientId(1)
}

/// A game in the folder `game`, with its VM.
pub struct Run<V> {
    pub host: Host,
    pub vm: V,
}

impl<V: VmAdapter> Run<V> {
    pub fn new(vm: V, files: Vec<(&str, Vec<u8>)>) -> Self {
        let host = Host::default();
        for (name, data) in files {
            let path = (Mount::Asset, format!("game/{name}"));
            host.disk.0.lock().unwrap().insert(path, data);
        }
        Self { host, vm }
    }
    pub fn steps(&mut self, n: usize, input: InputFrame) -> Result<VmYield> {
        let mut last = VmYield::WaitForInput;
        for _ in 0..n {
            last = self.vm.step(&mut self.host, input, 1024)?;
            self.host.now += 16;
        }
        Ok(last)
    }
    pub fn saved(&self, name: &str) -> Vec<u8> {
        let all = self.host.disk.0.lock().unwrap();
        let data = all.get(&(Mount::Save, name.into())).cloned();
        data.unwrap_or_else(|| panic!("no save {name}"))
    }
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * self.host.screen.0 + x) * 4) as usize;
        self.host.screen.2[i..i + 3].try_into().unwrap()
    }
}
