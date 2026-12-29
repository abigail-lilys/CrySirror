//! Bounded I/O -> CPU -> publication font jobs, with client-owned immutable faces.
use anyhow::{ensure, Context, Result};
use crysirror_core::{service::*, state::ClientId};
use crysirror_tasks::{Task, TaskPermit, TaskPool};
use crysirror_text::{
    dynamic::{outline_source_limit, PreparedFontFace, MAX_FONT_BYTES},
    TextSystem,
};
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
};
mod bounds;
const MAX_RESIDENT: usize = 256 * 1024 * 1024;
struct Charge {
    used: Arc<AtomicUsize>,
    bytes: usize,
}
impl Charge {
    fn finish_read(&mut self, len: usize) {
        self.used.fetch_sub(self.bytes - len, Ordering::AcqRel);
        self.bytes = len;
    }
}
impl Drop for Charge {
    fn drop(&mut self) {
        self.used.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}
fn charge(used: &Arc<AtomicUsize>, len: usize, reading: bool, source_limit: usize) -> Result<Charge> {
    ensure!(len > 0 && len <= source_limit, "font source size limit");
    // Moving an I/O buffer into Arc<[u8]> temporarily holds two copies.
    // An immutable buffer supplied by the caller is already shareable.
    let bytes = if reading { len * 2 } else { len };
    used.try_update(Ordering::AcqRel, Ordering::Acquire, |old| {
        old.checked_add(bytes).filter(|n| *n <= MAX_RESIDENT)
    })
    .map_err(|_| anyhow::anyhow!("font resident byte budget"))?;
    Ok(Charge {
        used: used.clone(),
        bytes,
    })
}
fn charge_precomputed(used: &Arc<AtomicUsize>, bytes: usize) -> Result<Arc<Charge>> {
    ensure!(bytes <= MAX_RESIDENT, "precomputed font reservation limit");
    used.try_update(Ordering::AcqRel, Ordering::Acquire, |old| {
        old.checked_add(bytes).filter(|n| *n <= MAX_RESIDENT)
    })
    .map_err(|_| anyhow::anyhow!("precomputed font resident byte budget"))?;
    Ok(Arc::new(Charge {
        used: used.clone(),
        bytes,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(all(target_pointer_width = "64", any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    fn large_collections_keep_the_full_io_reservation() {
        let used = Arc::new(AtomicUsize::new(0));
        let len = MAX_FONT_BYTES + 1;
        assert!(charge(&used, len, true, outline_source_limit(b"OTTO")).is_err());
        let limit = outline_source_limit(b"ttcf");
        let mut lease = charge(&used, len, true, limit).unwrap();
        assert_eq!(used.load(Ordering::Acquire), len * 2);
        lease.finish_read(len);
        assert_eq!(used.load(Ordering::Acquire), len);
        assert!(charge(&used, limit + 1, true, limit).is_err());
        drop(lease);
        assert_eq!(used.load(Ordering::Acquire), 0);
    }

    #[test]
    fn reading_reserves_overlap_and_publication_only_retains_shared_font_bytes() {
        let used = Arc::new(AtomicUsize::new(0));
        let half = MAX_FONT_BYTES / 2;
        let resources: Vec<_> = (0..15)
            .map(|_| {
                let mut charge = charge(&used, half, true, MAX_FONT_BYTES).unwrap();
                charge.finish_read(half);
                charge
            })
            .collect();
        assert_eq!(used.load(Ordering::Acquire), 15 * half);
        assert!(charge(&used, half, true, MAX_FONT_BYTES).is_err());
        let supplied = charge(&used, half, false, MAX_FONT_BYTES).unwrap();
        assert_eq!(used.load(Ordering::Acquire), MAX_RESIDENT);
        drop(supplied);
        drop(resources);
        assert_eq!(used.load(Ordering::Acquire), 0);
    }
}
enum EncodedSource {
    Storage(crysirror_core::path::VfsPath),
    Bytes(Arc<[u8]>),
}
struct Loaded {
    bytes: Arc<[u8]>,
    charge: Charge,
    pixel_size: Option<u16>,
}
enum Stage {
    Read(Task<Loaded>, Option<TaskPermit>),
    Prepare(Task<Arc<PreparedFontFace>>),
    Done(FontLoadState),
}
struct Job {
    owner: ClientId,
    name: String,
    index: u32,
    stage: Stage,
}
struct State {
    next: u64,
    jobs: BTreeMap<u64, Job>,
    fonts: BTreeMap<u64, FontInfo>,
}
struct Shared {
    text: TextSystem,
    io: TaskPool,
    cpu: TaskPool,
    used: Arc<AtomicUsize>,
    state: Mutex<State>,
}
/// Shared font resource owner. Clones refer to one bounded catalog and job queue.
#[derive(Clone)]
pub struct FontResources(Arc<Shared>);
fn err(e: impl std::fmt::Display) -> crysirror_core::Error {
    crysirror_core::Error::Io(e.to_string())
}
impl FontResources {
    pub fn new(text: TextSystem, io: TaskPool, cpu: TaskPool) -> Self {
        Self(Arc::new(Shared {
            text,
            io,
            cpu,
            used: Arc::new(AtomicUsize::new(0)),
            state: Mutex::new(State {
                next: 1,
                jobs: BTreeMap::new(),
                fonts: BTreeMap::new(),
            }),
        }))
    }
    pub fn for_client(
        &self,
        owner: ClientId,
        storage: Arc<dyn ClientStorage>,
    ) -> Arc<dyn FontLibrary> {
        self.for_client_with_text(owner, storage, &self.0.text)
    }
    /// Bind the host's current static aliases while retaining the live shared
    /// dynamic catalog. Desktop font installation can precede VM startup.
    pub fn for_client_with_text(
        &self,
        owner: ClientId,
        storage: Arc<dyn ClientStorage>,
        text: &TextSystem,
    ) -> Arc<dyn FontLibrary> {
        Arc::new(ClientFonts {
            resources: self.clone(),
            owner,
            storage,
            text: text.for_client(owner),
        })
    }
    // Hold the publication lock from active-handle validation through
    // acquiring an immutable rendering lease. A retired render alias alone
    // never authorizes a new scene to capture that face.
    pub(crate) fn pin_for_restore(&self, client: ClientId, alias: &str) -> Result<TextSystem> {
        let state = self.0.state.lock().map_err(|_| anyhow::anyhow!("font queue poisoned"))?;
        ensure!(
            state.fonts.values().any(|face| face.handle.owner == client && face.alias == alias),
            "native restore needs an installed static font or an active client font"
        );
        self.0.text.for_client(client).frozen_font(alias)
    }
    /// Whether a snapshot would need explicit dynamic-font reconstruction.
    pub fn has_resources(&self) -> bool {
        self.0
            .state
            .lock()
            .map(|s| !s.jobs.is_empty() || !s.fonts.is_empty())
            .unwrap_or(true)
    }
    pub fn measurement(&self, owner: ClientId) -> Arc<dyn TextMeasurement> {
        Arc::new(self.0.text.for_client(owner))
    }
    /// Poll completed workers without blocking the engine tick.
    pub fn advance(&self) -> Result<()> {
        let mut s = self
            .0
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("font queue poisoned"))?;
        let keys = s.jobs.keys().copied().collect::<Vec<_>>();
        for id in keys {
            let job = s.jobs.get_mut(&id).unwrap();
            let result: Result<Option<Arc<PreparedFontFace>>> = (|| match &mut job.stage {
                Stage::Read(task, permit) => {
                    if let Some(input) = task.try_take()? {
                        let index = job.index;
                        let used = self.0.used.clone();
                        let task = permit.take().context("font CPU permit consumed")?.spawn(
                            move |cancel| {
                                cancel.check()?;
                                let face = if let Some(pixel_size)=input.pixel_size {
                                    let needed=crysirror_text::precomputed_font::PrecomputedFont::required_resident_bytes(&input.bytes,&||cancel.check())?;
                                    let extra=charge_precomputed(&used,needed)?;
                                    let mut face=PreparedFontFace::prepare_precomputed(input.bytes,pixel_size,&||cancel.check())?;
                                    face.retain_storage(Arc::new((input.charge,extra)));
                                    face
                                } else {
                                    let mut face=PreparedFontFace::prepare(input.bytes,index)?;
                                    face.retain_storage(Arc::new(input.charge));
                                    face
                                };
                                cancel.check()?;
                                Ok(Arc::new(face))
                            },
                        )?;
                        job.stage = Stage::Prepare(task);
                    }
                    Ok(None)
                }
                Stage::Prepare(task) => task.try_take(),
                Stage::Done(_) => Ok(None),
            })();
            match result {
                Err(e) => {
                    s.jobs.get_mut(&id).unwrap().stage =
                        Stage::Done(FontLoadState::Failed(format!("{e:#}")));
                }
                Ok(Some(face)) => {
                    let (owner, name) = {
                        let j = &s.jobs[&id];
                        (j.owner, j.name.clone())
                    };
                    let mut identity = blake3::Hasher::new();
                    identity.update(name.as_bytes());
                    identity.update(&[0]);
                    identity.update(face.digest.as_bytes());
                    // Also fits UI/menu font aliases, whose shared bound is 128.
                    let canonical = format!("__font/{}/{}", owner.0, identity.finalize().to_hex());
                    let existing = s
                        .fonts
                        .values()
                        .find(|f| f.handle.owner == owner && f.alias == canonical)
                        .cloned();
                    let info = if let Some(info) = existing {
                        Ok(info)
                    } else {
                        (|| {
                            ensure!(
                                s.fonts.len() < 128
                                    && s.fonts.values().filter(|f| f.handle.owner == owner).count()
                                        < 64,
                                "font resource capacity"
                            );
                            self.0.text.publish_font(owner, &canonical, face.clone())?;
                            let info = FontInfo {
                                handle: FontHandle { owner, id },
                                logical_alias: name,
                                alias: canonical,
                                digest: face.digest.clone(),
                                revision: id,
                                families: face.families.clone(),
                                collection_faces: face.collection_faces,
                                face_index: face.face_index,
                                byte_len: face.byte_len(),
                            };
                            s.fonts.insert(id, info.clone());
                            Ok(info)
                        })()
                    };
                    s.jobs.get_mut(&id).unwrap().stage = Stage::Done(match info {
                        Ok(info) => FontLoadState::Ready(info),
                        Err(e) => FontLoadState::Failed(format!("{e:#}")),
                    });
                }
                Ok(None) => {}
            }
        }
        Ok(())
    }
}
struct ClientFonts {
    resources: FontResources,
    owner: ClientId,
    storage: Arc<dyn ClientStorage>,
    text: TextSystem,
}
impl FontLibrary for ClientFonts {
    fn visit_outlines(&self, visit: &mut dyn FnMut(&str, &[u8], u32) -> bool) -> crysirror_core::Result<()> {
        self.text.visit_outlines(visit).map_err(err)
    }
    fn line_height_for_em(&self, alias:&str,em:f32)->crysirror_core::Result<f32> {
        self.text.line_height_for_em(alias,em).map_err(err)
    }
    fn outline_em_metrics(&self, alias: &str, em: f32) -> crysirror_core::Result<crysirror_core::service::OutlineEmMetrics> {
        self.text.outline_em_metrics(alias, em).map_err(err)
    }
    fn catalog(&self)->crysirror_core::Result<Vec<crysirror_core::service::FontCatalogFace>> {self.text.font_catalog().map_err(err)}
    fn aliases(&self) -> crysirror_core::Result<Vec<String>> {
        self.text.font_aliases().map_err(err)
    }
    fn begin_glyph_bounds(&self,spec:GlyphBoundsSpec)->crysirror_core::Result<Box<dyn GlyphBoundsQuery>> {
        bounds::begin(self,spec)
    }
    fn begin(&self, spec: FontLoadSpec) -> crysirror_core::Result<FontJob> {
        if spec.name.is_empty()
            || spec.name.len() > 256
            || spec.name.starts_with("__font/")
            || spec.name.chars().any(char::is_control)
        {
            return Err(crysirror_core::Error::Invalid("font logical alias"));
        }
        let mut s = self.resources.0.state.lock().map_err(err)?;
        if s.jobs.len() >= 64 || s.jobs.values().filter(|j| j.owner == self.owner).count() >= 16 {
            return Err(crysirror_core::Error::Limit("font job capacity"));
        }
        let permit = self.resources.0.cpu.reserve().map_err(err)?;
        let used = self.resources.0.used.clone();
        let storage = self.storage.clone();
        let (source, pixel_size) = match spec.source {
            FontLoadSource::Storage(path) => (EncodedSource::Storage(path), None),
            FontLoadSource::Bytes(bytes) => (EncodedSource::Bytes(bytes), None),
            FontLoadSource::PrecomputedStorage { path, pixel_size } => {
                (EncodedSource::Storage(path), Some(pixel_size))
            }
            FontLoadSource::PrecomputedBytes { bytes, pixel_size } => {
                (EncodedSource::Bytes(bytes), Some(pixel_size))
            }
        };
        if let Some(size) = pixel_size {
            if !(1..=512).contains(&size) || spec.face_index != 0 {
                return Err(crysirror_core::Error::Invalid(
                    "precomputed font size/face index",
                ));
            }
        }
        // Charge supplied bytes before queueing: queued jobs also retain memory.
        let supplied_charge = match &source {
            EncodedSource::Bytes(bytes) => {
                let limit = if pixel_size.is_none() { outline_source_limit(bytes) } else { MAX_FONT_BYTES };
                Some(charge(&used, bytes.len(), false, limit).map_err(err)?)
            }
            EncodedSource::Storage(_) => None,
        };
        let read = self
            .resources
            .0
            .io
            .spawn(move |cancel| {
                cancel.check()?;
                match source {
                    EncodedSource::Bytes(bytes) => {
                        let charge = supplied_charge.context("font bytes reservation")?;
                        Ok(Loaded {
                            bytes,
                            charge,
                            pixel_size,
                        })
                    }
                    EncodedSource::Storage(path) => {
                        let reader = storage.open_read(&path)?;
                        let len = usize::try_from(reader.len()?)?;
                        let mut prefix = [0; 4];
                        if len > MAX_FONT_BYTES && pixel_size.is_none() {
                            crysirror_resource::read_exact_at(reader.as_ref(), 0, &mut prefix)?;
                        }
                        let mut charge = charge(&used, len, true, outline_source_limit(&prefix))?;
                        let mut bytes = vec![0; len];
                        let mut offset = 0;
                        while offset < len {
                            cancel.check()?;
                            let n = reader.read_at(offset as u64, &mut bytes[offset..])?;
                            ensure!(n > 0 && n <= len - offset, "short/invalid font stream");
                            offset += n;
                        }
                        drop(reader);
                        let bytes = bytes.into();
                        charge.finish_read(len);
                        Ok(Loaded { bytes, charge, pixel_size })
                    }
                }
            })
            .map_err(err)?;
        let id = s.next;
        s.next = s
            .next
            .checked_add(1)
            .filter(|v| *v < (1u64 << 53))
            .ok_or(crysirror_core::Error::Limit("font handle sequence"))?;
        s.jobs.insert(
            id,
            Job {
                owner: self.owner,
                name: spec.name,
                index: spec.face_index,
                stage: Stage::Read(read, Some(permit)),
            },
        );
        Ok(FontJob {
            owner: self.owner,
            id,
        })
    }
    fn status(&self, job: FontJob) -> crysirror_core::Result<FontLoadState> {
        if job.owner != self.owner {
            return Err(crysirror_core::Error::Invalid("foreign font job"));
        }
        self.resources.advance().map_err(err)?;
        let s = self.resources.0.state.lock().map_err(err)?;
        let j = s
            .jobs
            .get(&job.id)
            .filter(|j| j.owner == self.owner)
            .ok_or(crysirror_core::Error::NotFound)?;
        Ok(match &j.stage {
            Stage::Done(state) => state.clone(),
            _ => FontLoadState::Pending,
        })
    }
    fn resolve(&self, name: &str) -> crysirror_core::Result<Option<FontInfo>> {
        self.resources.advance().map_err(err)?;
        let s = self.resources.0.state.lock().map_err(err)?;
        Ok(s.fonts
            .values()
            .rev()
            .find(|f| {
                f.handle.owner == self.owner
                    && (f.alias == name
                        || f.logical_alias == name
                        || f.families.iter().any(|v| v.eq_ignore_ascii_case(name)))
            })
            .cloned())
    }
    fn resolve_alias(&self,name:&str)->crysirror_core::Result<Option<String>> {
        if name.is_empty() || name.len()>256 || name.chars().any(char::is_control) {return Err(crysirror_core::Error::Invalid("font alias/name"));}
        if let Some(info)=self.resolve(name)? {return Ok(Some(info.alias));}
        Ok(self.text.static_font_alias(name))
    }
    fn glyph_cell(&self, alias: &str, size: f32, glyph_id: u32) -> crysirror_core::Result<crysirror_core::service::GlyphCell> {
        self.text.rasterize_glyph_cell(alias, crysirror_text::glyph::GlyphRaster {
            glyph_id, size, baseline: [0.; 2],
        }).map_err(err)
    }
    fn decorated_glyph_cell(&self, alias:&str, size:f32, glyph_id:u32, underline:bool, strikeout:bool) -> crysirror_core::Result<crysirror_core::service::GlyphCell> {
        let cell=self.glyph_cell(alias,size,glyph_id)?;
        if !underline && !strikeout { return Ok(cell); }
        let request=crysirror_text::glyph::GlyphRaster { glyph_id, size, baseline:[0.;2] };
        self.text.decorate_glyph_cell(alias,request,1.,cell,underline,strikeout).map_err(err)
    }
    fn glyph_advances(&self, alias: &str, size: f32, id: u32) -> crysirror_core::Result<[f32; 2]> {
        self.text.glyph_advances(alias, size, id).map_err(err)
    }
    fn glyph_id(&self,alias:&str,character:char)->crysirror_core::Result<u32> {self.text.glyph_id(alias,character).map_err(err)}
    fn face_style(&self,alias:&str)->crysirror_core::Result<Option<crysirror_core::service::FontFaceStyle>> {self.text.font_style(alias).map_err(err)}
    fn metrics(&self,alias:&str,size:f32,character:char)->crysirror_core::Result<FontMetrics> {
        self.text.metrics(alias,size,character).map_err(err)
    }
    fn kerning(&self, alias: &str, size: f32, left: char, right: char) -> crysirror_core::Result<f32> {
        self.text.kerning(alias, size, left, right).map_err(err)
    }
    fn outline_text(&self, request: &crysirror_core::service::ShapeRequest) -> crysirror_core::Result<crysirror_core::service::OutlineText> {
        self.text.outline_text(request).map_err(err)
    }
    fn shape(&self, request: &crysirror_core::service::ShapeRequest) -> crysirror_core::Result<Vec<crysirror_core::service::ShapedGlyph>> {
        self.text.shape(request).map_err(err)
    }
    fn glyph_outline(&self, alias: &str, size: f32, glyph_id: u32, variations: &[([u8; 4], f32)]) -> crysirror_core::Result<Vec<crysirror_core::vector_scene::PathCommand>> {
        self.text.glyph_outline(alias, size, glyph_id, variations).map_err(err)
    }
    fn variations(&self, alias: &str) -> crysirror_core::Result<crysirror_core::service::FontVariations> {
        self.text.variations(alias).map_err(err)
    }
    fn is_loaded(&self, alias: &str) -> crysirror_core::Result<bool> {
        Ok(self.text.font_digest(alias).is_ok())
    }
    fn release_job(&self, job: FontJob) -> crysirror_core::Result<()> {
        let mut s = self.resources.0.state.lock().map_err(err)?;
        if job.owner != self.owner || !s.jobs.get(&job.id).is_some_and(|j| j.owner == self.owner) {
            return Err(crysirror_core::Error::NotFound);
        }
        s.jobs.remove(&job.id);
        Ok(())
    }
    fn release_font(&self, handle: FontHandle) -> crysirror_core::Result<()> {
        let mut s = self.resources.0.state.lock().map_err(err)?;
        let info = s
            .fonts
            .get(&handle.id)
            .filter(|f| handle.owner == self.owner && f.handle.owner == self.owner)
            .ok_or(crysirror_core::Error::NotFound)?;
        self.resources
            .0
            .text
            .unpublish_font(self.owner, &info.alias)
            .map_err(err)?;
        s.fonts.remove(&handle.id);
        for job in s.jobs.values_mut() {
            if matches!(&job.stage,Stage::Done(FontLoadState::Ready(info)) if info.handle==handle) {
                job.stage = Stage::Done(FontLoadState::Failed("font resource released".into()));
            }
        }
        Ok(())
    }
}
