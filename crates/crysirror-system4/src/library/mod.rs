// Behaviour of the libraries: xsystem4 src/hll at 5d7336a6eee9 and libsys4 at
// 5fdced557357, (C) 2019 Nunuhara Cabbage; Rust (C) 2026 CrySirror contributors.
//! Native libraries that need no engine actor of their own: tables, files,
//! containers, small drawing helpers.
//!
//! A function is written as straight code over a [`Desk`]. Storage and heavy
//! work run on a worker: the function returns [`Stop::Wait`] and is started again
//! from its first line when the result is there. Results are kept in order, so
//! nothing may be changed before the last thing that can wait.
mod aar;
mod battle;
mod calc;
mod canvas;
mod datafile;
mod dungeon;
mod exfile;
mod extras;
mod files;
mod film;
mod fonts;
mod gaiden;
mod gpx;
mod layers;
mod loaders;
mod names;
mod particles;
mod parts;
mod plain;
mod planes;
mod register;
mod reign;
mod small;
mod solid;
mod sound;
mod stoat;
#[cfg(test)]
mod tests;
mod text;
mod views;

use crate::{
    adapter::{Bridge, Dispatch},
    ain::{Function, HllFunction, Library, Program},
    code_page::CodePage,
    native_audio::NativeAudio,
    native_cg::NativeCg,
    native_files::NativeFiles,
    native_sact_text::NativeText,
    vm::{
        self, ExternalCall, ExternalTarget, Machine,
        external::{Argument, HllReturn},
        heap::{Object, Page, PageKind},
    },
};
use anyhow::{Context, Result, anyhow, ensure};
pub(crate) use canvas::Canvas;
use crysirror_core::{
    Error,
    image_processing::{
        GlyphImageBatchQuery, GlyphImageBatchResource, GlyphImageBatchState, ImageJob,
        ImageProcessState, ImageResource, RgbaImage,
    },
    path::{Mount, VfsPath},
    service::{CivilTimeQuery, CivilTimeState, ClientStorage, HostServices},
    state::ClientId,
};
use crysirror_tasks::{Cancellation, Task, TaskPool};
pub(crate) use names::{SpriteEngine, SpriteLibraries, unify};
use std::{any::Any, sync::Arc};

/// Largest file one of these libraries reads into memory.
const FILE_LIMIT: u64 = 256 * 1024 * 1024;
/// How many parts of a large picture are drawn at the same time.
const PAINT_SHARES: u32 = 12;

/// Why a library function did not finish.
#[derive(Debug)]
pub(crate) enum Stop {
    Wait,
    Failed(anyhow::Error),
}
impl From<anyhow::Error> for Stop {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}
impl From<Error> for Stop {
    fn from(error: Error) -> Self {
        Self::Failed(error.into())
    }
}
impl From<std::num::TryFromIntError> for Stop {
    fn from(error: std::num::TryFromIntError) -> Self {
        Self::Failed(error.into())
    }
}
pub(crate) type Outcome<T> = std::result::Result<T, Stop>;

type Done = Arc<dyn Any + Send + Sync>;
enum Step {
    Task(Task<Done>),
    Image(ImageJob),
    Glyphs(Box<dyn GlyphImageBatchQuery>),
    Clock(Box<dyn CivilTimeQuery>),
    /// A call of the sound part, made from a script of its own.
    Sound(Box<Machine>, ExternalCall),
    Done(Done),
}

/// One call in progress and everything it may use.
pub(crate) struct Desk<'a> {
    pub(crate) owner: ClientId,
    pub(crate) machine: &'a mut Machine,
    pub(crate) bridge: &'a mut Bridge,
    pub(crate) cg: &'a mut NativeCg,
    pub(crate) files: &'a NativeFiles,
    pub(crate) texts: &'a mut NativeText,
    pub(crate) audio: &'a mut NativeAudio,
    pub(crate) host: &'a mut dyn HostServices,
    arguments: Vec<Argument>,
    pool: TaskPool,
    painters: &'a mut Option<TaskPool>,
    steps: &'a mut Vec<Step>,
    next: usize,
    /// The kind of value that the script expects.
    pub(crate) returns: i32,
    /// Set by a function that showed a picture: the script goes on after it was seen.
    pub(crate) shown: bool,
}
impl Desk<'_> {
    fn argument(&self, i: usize) -> Result<&Argument> {
        self.arguments
            .get(i)
            .with_context(|| format!("argument {} is missing", i + 1))
    }
    pub(crate) fn count(&self) -> usize {
        self.arguments.len()
    }
    pub(crate) fn is_text(&self, i: usize) -> bool {
        matches!(self.arguments.get(i), Some(Argument::String { .. }))
    }
    pub(crate) fn int(&self, i: usize) -> Result<i32> {
        match self.argument(i)? {
            Argument::Scalar { bits, .. } => Ok(*bits),
            other => Err(anyhow!("argument {} is not a number: {other:?}", i + 1)),
        }
    }
    pub(crate) fn ints<const N: usize>(&self, from: usize) -> Result<[i32; N]> {
        let mut out = [0; N];
        for (n, v) in out.iter_mut().enumerate() {
            *v = self.int(from + n)?;
        }
        Ok(out)
    }
    pub(crate) fn flag(&self, i: usize) -> Result<bool> {
        Ok(self.int(i)? != 0)
    }
    pub(crate) fn float(&self, i: usize) -> Result<f32> {
        Ok(f32::from_bits(self.int(i)? as u32))
    }
    /// A number of either kind.
    pub(crate) fn exact(&self, i: usize) -> Result<f64> {
        match self.argument(i)? {
            Argument::Scalar { kind: 11, bits } => Ok(f32::from_bits(*bits as u32).into()),
            _ => Ok(self.int(i)?.into()),
        }
    }
    pub(crate) fn real(&self, i: usize) -> Result<f32> {
        Ok(self.exact(i)? as f32)
    }
    /// A text up to its first zero byte, as every original library sees it.
    pub(crate) fn text(&self, i: usize) -> Result<Vec<u8>> {
        let bytes = match self.argument(i)? {
            Argument::String { bytes, .. } => bytes.clone(),
            Argument::HeapReference { kind: 20, slot } => self.machine.heap.string(*slot)?,
            other => return Err(anyhow!("argument {} is not a text: {other:?}", i + 1)),
        };
        Ok(bytes.split(|b| *b == 0).next().unwrap_or(&[]).to_vec())
    }
    pub(crate) fn code_page(&self) -> CodePage {
        self.machine.program.code_page
    }
    pub(crate) fn unicode(&self, i: usize) -> Result<String> {
        Ok(self.code_page().readable(&self.text(i)?).into_owned())
    }
    pub(crate) fn set(&mut self, i: usize, value: i32) -> Result<()> {
        match *self.argument(i)? {
            Argument::Reference { page, index, .. } => self.machine.heap.set(page, index, value),
            ref other => Err(anyhow!("argument {} is not a reference: {other:?}", i + 1)),
        }
    }
    /// What a reference refers to at this moment.
    pub(crate) fn now(&self, i: usize) -> Result<i32> {
        match *self.argument(i)? {
            Argument::Reference { page, index, .. } => self.machine.heap.get(page, index),
            ref other => Err(anyhow!("argument {} is not a reference: {other:?}", i + 1)),
        }
    }
    pub(crate) fn set_text(&mut self, i: usize, value: Vec<u8>) -> Result<()> {
        match *self.argument(i)? {
            Argument::HeapReference { kind: 20, slot } => {
                self.machine.heap.set_string(slot, Arc::new(value))
            }
            ref other => Err(anyhow!(
                "argument {} is not a reference to a text: {other:?}",
                i + 1
            )),
        }
    }
    /// The page behind an array or a structure, by value or by reference.
    pub(crate) fn page(&self, i: usize) -> Result<i32> {
        match self.argument(i)? {
            Argument::Page { slot, .. } => Ok(*slot),
            Argument::HeapReference { kind, slot } if *kind != 20 => Ok(*slot),
            other => Err(anyhow!("argument {} has no page: {other:?}", i + 1)),
        }
    }
    /// The elements of an array; an array that was never allocated has none.
    pub(crate) fn array(&self, i: usize) -> Result<Vec<i32>> {
        Ok(self
            .machine
            .heap
            .page_opt(self.page(i)?)?
            .map_or(Vec::new(), |p| p.values.clone()))
    }
    /// Overwrites the first elements of an array of numbers.
    pub(crate) fn set_array(&mut self, i: usize, values: &[i32]) -> Result<()> {
        let slot = self.page(i)?;
        if self.machine.heap.page_opt(slot)?.is_none() {
            return Ok(());
        }
        let page = self.machine.heap.page_mut(slot)?;
        ensure!(
            matches!(
                page.kind,
                PageKind::Array {
                    kind: 14 | 15,
                    rank: 1,
                    ..
                }
            ),
            "argument {} is not a flat array of numbers",
            i + 1
        );
        for (to, from) in page.values.iter_mut().zip(values) {
            *to = *from;
        }
        Ok(())
    }
    /// Replaces an array of numbers by one of any length.
    pub(crate) fn set_numbers(&mut self, i: usize, values: Vec<i32>) -> Result<()> {
        let slot = self.page(i)?;
        let kind = PageKind::Array {
            kind: 14,
            structure: -1,
            rank: 1,
        };
        self.machine
            .heap
            .set_page(slot, Some(Page { kind, values }))
    }
    /// Replaces an array of texts.
    pub(crate) fn set_texts(&mut self, i: usize, texts: Vec<Vec<u8>>) -> Result<()> {
        let slot = self.page(i)?;
        let old = self
            .machine
            .heap
            .page_opt(slot)?
            .map_or(Vec::new(), |p| p.values.clone());
        let mut values = Vec::with_capacity(texts.len());
        for text in texts {
            values.push(self.machine.heap.alloc(Object::String(Arc::new(text)))?);
        }
        let kind = PageKind::Array {
            kind: 16,
            structure: -1,
            rank: 1,
        };
        self.machine
            .heap
            .set_page(slot, Some(Page { kind, values }))?;
        for text in old {
            self.machine.release_text(text)?;
        }
        Ok(())
    }

    /// Runs `work` on a worker and gives its result, now or on a later start.
    pub(crate) fn work<T: Send + Sync + 'static>(
        &mut self,
        work: impl FnOnce(&Cancellation) -> Result<T> + Send + 'static,
    ) -> Outcome<Arc<T>> {
        let pool = self.pool.clone();
        self.work_on(&pool, work)
    }
    fn work_on<T: Send + Sync + 'static>(
        &mut self,
        pool: &TaskPool,
        work: impl FnOnce(&Cancellation) -> Result<T> + Send + 'static,
    ) -> Outcome<Arc<T>> {
        let at = self.next;
        self.next += 1;
        if self.steps.len() == at {
            let task = pool.reserve()?.spawn(move |cancel| {
                cancel.check()?;
                Ok(Arc::new(work(&cancel)?) as Done)
            })?;
            self.steps.push(Step::Task(task));
        }
        if let Step::Task(task) = &mut self.steps[at] {
            let Some(done) = task.try_take()? else {
                return Err(Stop::Wait);
            };
            self.steps[at] = Step::Done(done);
        }
        match &self.steps[at] {
            Step::Done(done) => Ok(done
                .clone()
                .downcast()
                .map_err(|_| anyhow!("a library call changed while it waited"))?),
            _ => Err(anyhow!("a library call changed while it waited").into()),
        }
    }
    /// Like [`Self::work`], for something that is kept: what was `kept` already is
    /// taken as the result, so that a restarted call finds the same steps.
    pub(crate) fn work_once<T: Send + Sync + 'static>(
        &mut self,
        kept: Option<Arc<T>>,
        work: impl FnOnce(&Cancellation) -> Result<T> + Send + 'static,
    ) -> Outcome<Arc<T>> {
        if let Some(kept) = kept.filter(|_| self.steps.len() == self.next) {
            self.steps.push(Step::Done(kept));
        }
        self.work(work)
    }
    /// Forgets the steps so far, for a call that goes through them many times.
    /// When there were none, those that wait belong to what comes next.
    pub(crate) fn over_again(&mut self) {
        if self.next > 0 {
            self.steps.clear();
            self.next = 0;
        }
    }
    /// Year, month, day of the week, day, hour, minute, second, millisecond.
    pub(crate) fn civil_time(&mut self) -> Outcome<[i32; 8]> {
        let at = self.next;
        self.next += 1;
        if self.steps.len() == at {
            let query = self.host.begin_civil_time(self.owner)?;
            self.steps.push(Step::Clock(query));
        }
        if let Step::Clock(query) = &mut self.steps[at] {
            let t = match query.poll()? {
                CivilTimeState::Pending => return Err(Stop::Wait),
                CivilTimeState::Failed(error) => {
                    return Err(anyhow!("reading the clock: {error}").into());
                }
                CivilTimeState::Ready(time) => time,
            };
            let weekday = t.weekday().unwrap_or(0).into();
            let [month, day, hour, minute, second] =
                [t.month, t.day, t.hour, t.minute, t.second].map(i32::from);
            let time = [
                t.year,
                month,
                weekday,
                day,
                hour,
                minute,
                second,
                t.millisecond.into(),
            ];
            self.steps[at] = Step::Done(Arc::new(time));
        }
        match &self.steps[at] {
            Step::Done(done) => Ok(*done
                .downcast_ref()
                .context("a library call changed while it waited")?),
            _ => Err(anyhow!("a library call changed while it waited").into()),
        }
    }
    /// Calls a function of the sprite engine's sound part with these numbers.
    pub(crate) fn sound(&mut self, name: &str, values: &[i32]) -> Outcome<i32> {
        self.sound_call(name, values, None)
    }
    /// Puts a sound file on a channel.
    pub(crate) fn sound_file(&mut self, channel: i32, file: &[u8]) -> Outcome<i32> {
        self.sound_call("Sound_PrepareFromFile", &[channel], Some(file))
    }
    /// Puts a sound that no file name leads to on a channel.
    pub(crate) fn loose_sound(
        &mut self,
        channel: i32,
        sound: crate::native_audio::Loose,
    ) -> Outcome<i32> {
        if self.steps.len() == self.next {
            self.audio.loose = Some(sound);
        }
        self.sound_call("Sound_PrepareLoose", &[channel], None)
    }
    fn sound_call(&mut self, name: &str, values: &[i32], file: Option<&[u8]>) -> Outcome<i32> {
        let at = self.next;
        self.next += 1;
        if self.steps.len() == at {
            let (machine, call) = sound_script(name, values, file)?;
            self.steps.push(Step::Sound(Box::new(machine), call));
        }
        if let Step::Sound(machine, call) = &mut self.steps[at] {
            let done = self
                .audio
                .dispatch(self.owner, machine, call, self.bridge, self.host)?;
            match done.with_context(|| format!("there is no {name}"))? {
                Dispatch::WaitUntil(_) => return Err(Stop::Wait),
                Dispatch::Completed | Dispatch::Presented => {}
            }
            let value = machine.stack.pop().unwrap_or(0);
            self.steps[at] = Step::Done(Arc::new(value));
        }
        match &self.steps[at] {
            Step::Done(done) => Ok(*done
                .downcast_ref()
                .context("a library call changed while it waited")?),
            _ => Err(anyhow!("a library call changed while it waited").into()),
        }
    }
    /// Waits for an image service. `start` runs once.
    fn image(
        &mut self,
        start: impl FnOnce(&mut Self) -> Result<ImageJob>,
    ) -> Outcome<Option<Arc<dyn ImageResource>>> {
        let at = self.next;
        self.next += 1;
        if self.steps.len() == at {
            let job = start(self)?;
            self.steps.push(Step::Image(job));
        }
        if let Step::Image(job) = &mut self.steps[at] {
            let done: Option<Arc<dyn ImageResource>> = match job.poll()? {
                ImageProcessState::Pending => return Err(Stop::Wait),
                ImageProcessState::Ready(image) => Some(image),
                ImageProcessState::Failed(error) => {
                    log::warn!("System4 library image: {error}");
                    None
                }
            };
            self.steps[at] = Step::Done(Arc::new(done));
        }
        match &self.steps[at] {
            Step::Done(done) => Ok(done
                .downcast_ref::<Option<Arc<dyn ImageResource>>>()
                .context("a library call changed while it waited")?
                .clone()),
            _ => Err(anyhow!("a library call changed while it waited").into()),
        }
    }
    /// Waits for drawn characters. `start` runs once.
    fn glyphs(
        &mut self,
        start: impl FnOnce(&mut Self) -> Result<Box<dyn GlyphImageBatchQuery>>,
    ) -> Outcome<Arc<dyn GlyphImageBatchResource>> {
        let at = self.next;
        self.next += 1;
        if self.steps.len() == at {
            let query = start(self)?;
            if query.client() != self.owner {
                return Err(anyhow!("foreign glyphs").into());
            }
            self.steps.push(Step::Glyphs(query));
        }
        if let Step::Glyphs(query) = &mut self.steps[at] {
            let done = match query.poll()? {
                GlyphImageBatchState::Pending => return Err(Stop::Wait),
                GlyphImageBatchState::Ready(glyphs) => glyphs,
                GlyphImageBatchState::Failed(error) => {
                    return Err(anyhow!("drawing characters: {error}").into());
                }
                GlyphImageBatchState::Cancelled => {
                    return Err(anyhow!("drawing characters was cancelled").into());
                }
            };
            self.steps[at] = Step::Done(Arc::new(done));
        }
        match &self.steps[at] {
            Step::Done(done) => Ok(done
                .downcast_ref::<Arc<dyn GlyphImageBatchResource>>()
                .context("a library call changed while it waited")?
                .clone()),
            _ => Err(anyhow!("a library call changed while it waited").into()),
        }
    }
    /// Decodes an image of any format the player knows.
    pub(crate) fn decode(&mut self, bytes: &[u8]) -> Outcome<Option<Canvas>> {
        Ok(self
            .decoded(bytes)?
            .map(|i| Canvas::from_resource(i.as_ref()))
            .transpose()?)
    }
    /// The same, without a copy of the pixels.
    pub(crate) fn decoded(&mut self, bytes: &[u8]) -> Outcome<Option<Arc<dyn ImageResource>>> {
        let name = match bytes.get(..4) {
            Some(b"QNT\0") => "image.qnt",
            Some(b"AJP\0") => "image.ajp",
            Some([b'P', b'M', ..]) => "image.pms",
            Some([b'V', b'S', ..]) => "image.vsp",
            Some(b"DCF ") => "image.dcf",
            Some(b"ROU\0") => "image.rou",
            Some(b"RIFF") => "image.webp",
            Some([0x89, b'P', ..]) => "image.png",
            Some([0xff, 0xd8, ..]) => "image.jpg",
            _ => "image.bmp",
        };
        let owner = self.owner;
        self.image(move |desk| {
            Ok(desk
                .host
                .image_metadata(owner)?
                .begin_encoded(name, bytes.into())?)
        })
    }
    /// Many of them, some at the same time.
    pub(crate) fn decoded_all(
        &mut self,
        files: &[Option<&[u8]>],
    ) -> Outcome<Vec<Option<Arc<dyn ImageResource>>>> {
        let (mut all, mut waits) = (Vec::with_capacity(files.len()), 0);
        for file in files {
            if waits == 8 {
                break;
            }
            match file.map(|file| self.decoded(file)).transpose() {
                Ok(image) => all.push(image.flatten()),
                Err(Stop::Wait) => waits += 1,
                Err(failed) => return Err(failed),
            }
        }
        if waits > 0 { Err(Stop::Wait) } else { Ok(all) }
    }
    /// Lets several workers do parts of the same work: `work` gets the number of
    /// the part and how many there are, at most `most`.
    pub(crate) fn work_shared<T: Send + Sync + 'static, W>(
        &mut self,
        most: u32,
        work: impl Fn([u32; 2]) -> W,
    ) -> Outcome<Vec<Arc<T>>>
    where
        W: FnOnce(&Cancellation) -> Result<T> + Send + 'static,
    {
        let shares = PAINT_SHARES.min(most);
        let pool = match &*self.painters {
            Some(pool) => pool.clone(),
            None => self
                .painters
                .insert(TaskPool::new("system4-pictures", 4, PAINT_SHARES as usize)?)
                .clone(),
        };
        let (mut all, mut waits) = (Vec::with_capacity(shares as usize), false);
        for n in 0..shares {
            match self.work_on(&pool, work([n, shares])) {
                Ok(done) => all.push(done),
                Err(Stop::Wait) => waits = true,
                Err(failed) => return Err(failed),
            }
        }
        if waits { Err(Stop::Wait) } else { Ok(all) }
    }
    /// Reads a file of the game; `None` when there is none.
    pub(crate) fn asset_file(&mut self, name: &str) -> Outcome<Option<Arc<Vec<u8>>>> {
        let path = VfsPath::new(Mount::Asset, &name.replace('\\', "/"))?;
        let storage = self.host.storage(self.owner)?;
        let found = self.work(move |_| read(storage.as_ref(), &path))?;
        Ok(found.as_ref().clone())
    }
    /// Reads a file that scripts name themselves: from the save folder when it
    /// is there, and from the game otherwise.
    pub(crate) fn named_file(&mut self, name: &[u8]) -> Outcome<Option<Arc<Vec<u8>>>> {
        let (mount, name) = self.files.hll_path(name, Mount::Asset)?;
        let folder = self.files.folder().to_owned();
        let storage = self.host.storage(self.owner)?;
        let found = self.work(move |_| {
            let saved = read(storage.as_ref(), &VfsPath::new(Mount::Save, &name)?)?;
            if saved.is_some() {
                return Ok(saved);
            }
            let original = if mount == Mount::Save {
                format!("{folder}/{name}")
            } else {
                name
            };
            read(storage.as_ref(), &VfsPath::new(Mount::Asset, &original)?)
        })?;
        Ok(found.as_ref().clone())
    }
    /// Writes a file a script names. All of them go to the save folder, since the
    /// game itself is read only.
    pub(crate) fn write_file(&mut self, name: &[u8], bytes: Vec<u8>) -> Outcome<bool> {
        let (_, name) = self.files.hll_path(name, Mount::Save)?;
        let path = VfsPath::new(Mount::Save, &name)?;
        let storage = self.host.storage(self.owner)?;
        let done = self.work(move |_| {
            let target = existing(storage.as_ref(), &path)?.unwrap_or(path);
            Ok(match storage.write_atomic(&target, &bytes) {
                Ok(()) => true,
                Err(Error::NotFound | Error::ReadOnly | Error::Io(_)) => false,
                Err(error) => return Err(error.into()),
            })
        })?;
        Ok(*done)
    }
    /// Reads a member of the game's numbered archives.
    pub(crate) fn numbered(
        &mut self,
        class: crate::assets::Class,
        number: i32,
    ) -> Outcome<Option<Arc<Vec<u8>>>> {
        let assets = self
            .bridge
            .assets
            .clone()
            .context("the game's archives are not open")?;
        let owner = self.owner;
        let found = self.work(move |cancel| {
            let mut cx =
                crysirror_resource::DecodeContext::new(owner).with_cancellation(cancel.clone());
            cx.limits.max_entry_size = FILE_LIMIT;
            let Some(reader) = assets.open(class, number, &cx)? else {
                return Ok(None);
            };
            Ok(Some(Arc::new(crysirror_resource::read_all(
                reader.as_ref(),
                FILE_LIMIT,
            )?)))
        })?;
        Ok(found.as_ref().clone())
    }
    pub(crate) fn has_sprite(&self, number: i32) -> bool {
        self.bridge
            .sact
            .as_ref()
            .and_then(|s| s.sprites.as_ref())
            .is_some_and(|s| s.get(number).is_some())
    }
    /// The pixels of a sprite; `None` when there is no such sprite.
    pub(crate) fn sprite(&self, number: i32) -> Result<Option<Canvas>> {
        let exists = self
            .bridge
            .sact
            .as_ref()
            .and_then(|s| s.sprites.as_ref())
            .and_then(|s| s.graphics(number))
            .is_some_and(|s| s.surface.is_some());
        if !exists {
            return Ok(None);
        }
        Canvas::from_input(&self.cg.sprite_input(self.owner, number, self.bridge)?).map(Some)
    }
    /// Gives a sprite new pixels of the size it has.
    pub(crate) fn set_sprite(&mut self, number: i32, canvas: Canvas) -> Result<()> {
        let image = Arc::new(RgbaImage::new(
            self.owner,
            canvas.size,
            canvas.pixels.into(),
        )?);
        self.cg
            .publish_draw_result(self.owner, number, image, self.bridge, self.host)
    }
    /// Gives a sprite a picture and takes over its size.
    pub(crate) fn set_picture(&mut self, number: i32, canvas: Canvas) -> Result<()> {
        let sprites = self
            .bridge
            .sact
            .as_mut()
            .and_then(|s| s.sprites.as_mut())
            .context("sprites are not ready")?;
        sprites.create(self.owner, number, canvas.size, [0, 0, 0, 0], self.host)?;
        self.set_sprite(number, canvas)
    }
}
/// A script that makes one call of the sound part, up to that call.
fn sound_script(
    name: &str,
    values: &[i32],
    file: Option<&[u8]>,
) -> Result<(Machine, ExternalCall)> {
    let kinds = values.iter().map(|_| 10).chain(file.map(|_| 12));
    let function = HllFunction {
        name: name.into(),
        return_kind: 10,
        arguments: kinds.map(|k| (Vec::new(), k)).collect(),
    };
    let main = Function {
        name: b"main".to_vec(),
        address: 0,
        is_label: false,
        return_kind: 0,
        return_structure: -1,
        arguments: 0,
        crc: 0,
        variables: Vec::new(),
    };
    let mut machine = Machine::new(Arc::new(Program {
        version: 5,
        // CALLHLL 0, 0 and RETURN.
        code: vec![0x5a, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x2f, 0],
        functions: vec![main],
        libraries: vec![Library {
            name: b"SACT2".to_vec(),
            functions: vec![function],
        }],
        ..Default::default()
    }))?;
    machine.stack.extend(values);
    if let Some(file) = file {
        let slot = machine
            .heap
            .alloc(Object::String(Arc::new(file.to_vec())))?;
        machine.stack.push(slot);
    }
    for _ in 0..100 {
        if let vm::Step::External(call) = machine.step()? {
            return Ok((machine, call));
        }
    }
    Err(anyhow!("a call of the sound part did not come"))
}
fn existing(storage: &dyn ClientStorage, path: &VfsPath) -> Result<Option<VfsPath>> {
    crysirror_resource::capability_lookup::resolve_ascii_case_insensitive(storage, path)
}
fn read(storage: &dyn ClientStorage, path: &VfsPath) -> Result<Option<Arc<Vec<u8>>>> {
    let Some(path) = existing(storage, path)? else {
        return Ok(None);
    };
    let reader = if path.mount() == Mount::Asset {
        storage.open_asset(&path)
    } else {
        storage.open_read(&path)
    };
    match reader {
        Ok(reader) => Ok(Some(Arc::new(crysirror_resource::read_all(
            reader.as_ref(),
            FILE_LIMIT,
        )?))),
        Err(Error::NotFound | Error::Io(_)) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// What a function gives back: `None` when the library has no such function.
pub(crate) type Answer = Outcome<Option<HllReturn>>;
pub(crate) fn int(value: i32) -> Answer {
    Ok(Some(HllReturn::Scalar(value)))
}
pub(crate) fn truth(value: bool) -> Answer {
    int(value.into())
}
pub(crate) fn float(value: f32) -> Answer {
    int(value.to_bits() as i32)
}
pub(crate) fn text(value: Vec<u8>) -> Answer {
    Ok(Some(HllReturn::String(value)))
}
pub(crate) fn nothing() -> Answer {
    Ok(Some(HllReturn::Void))
}

/// The libraries and what they remember between calls.
#[derive(Default)]
struct State {
    battle: battle::Battle,
    calc: calc::Calc,
    data: datafile::Data,
    tables: datafile::DataFile,
    ex: exfile::MainEx,
    dungeons: dungeon::Dungeons,
    extras: extras::Extras,
    files: files::Files,
    film: film::Film,
    fonts: fonts::Fonts,
    gaiden: gaiden::Gaiden,
    gpx: gpx::Gpx,
    loaders: loaders::Loaders,
    particles: particles::Particles,
    parts: parts::Parts,
    planes: planes::Planes,
    registers: register::Registers,
    reign: reign::Reign,
    small: small::Small,
    sound: sound::Sound,
    stoat: stoat::Stoat,
    text: text::Texts,
    views: views::Views,
}
impl State {
    fn call(&mut self, library: &[u8], name: &[u8], desk: &mut Desk<'_>) -> Answer {
        let name = std::str::from_utf8(name).unwrap_or("");
        if library == b"SACT2"
            && (matches!(name, "Update" | "Effect") || name.starts_with("TRANS_"))
        {
            self.dungeons.paint(desk)?;
            self.reign.paint(desk)?;
            self.parts.show_scenes(desk, &mut self.reign)?;
            self.parts.paint(desk, self.film.showing())?;
        }
        match library {
            engine if parts::Parts::LIBRARIES.contains(&engine) => {
                if parts::Parts::is_about_scenes(name) {
                    return self.parts.scenes(name, desk, &mut self.reign);
                }
                if name.contains("Save") {
                    self.parts.write_scenes(&self.reign);
                }
                let answer = self.parts.call(engine, name, desk, &mut self.fonts)?;
                self.parts.read_scenes(&mut self.reign);
                Ok(answer)
            }
            b"DrawDungeon" | b"DrawDungeon2" | b"DrawDungeon14" | b"DrawField"
            | b"PastelChime2" => self.dungeons.call(library, name, desk),
            engine if reign::Reign::LIBRARIES.contains(&engine) => {
                self.reign.call(engine, name, desk)
            }
            b"MonsterInfo" => self.battle.monster(name, desk),
            b"Toushin3Loader" => self.battle.maps(name, desk),
            b"Data" => self.data.call(name, desk),
            b"DataFile" => self.tables.call(name, desk),
            b"MainEXFile" => self.ex.call(name, desk),
            b"CalcTable" => self.calc.table(name, desk),
            b"Bitarray" => self.calc.bits(name, desk),
            b"File2" => self.files.file2(name, desk),
            b"VSFile" => self.files.vsfile(name, desk),
            b"FileOperation" => files::operation(name, desk),
            b"PassRegister" => self.registers.call(name, desk),
            b"MADLoader" => self.loaders.mad(name, desk),
            b"ChrLoader" => self.loaders.chr(name, desk),
            b"MapLoader" => self.loaders.map(name, desk),
            b"Gpx2Plus" => self.gpx.call(name, desk, &mut self.fonts),
            b"DrawRain" | b"DrawSnow" | b"DrawRipple" | b"DrawNumeral" => {
                self.particles.call(library, name, desk)
            }
            b"FillAngle" | b"P3MapSprite" | b"P3SquareSprite" | b"DrawEffect" | b"DrawGraph" => {
                self.planes.call(library, name, desk)
            }
            b"SengokuRanceFont" => self.text.sengoku(name, desk, &mut self.fonts),
            b"DrawSimpleText" => self.text.simple(name, desk, &mut self.fonts),
            b"NewFont" => self.text.new_font(name, desk, &mut self.fonts),
            b"SACT2" if name == "Update" => {
                self.particles.animate(desk)?;
                Ok(None)
            }
            b"SACT2" if name == "Sleep" => self.small.call(library, name, desk),
            b"SACT2" => match self.views.call(name, desk)? {
                None => match self.stoat.call(name, desk, &mut self.fonts)? {
                    None => match self.extras.groups(name, desk)? {
                        None => self.sound.by_name(name, desk),
                        done => Ok(done),
                    },
                    done => Ok(done),
                },
                done => Ok(done),
            },
            b"AnteaterADVEngine" => self.stoat.history(name, desk),
            b"vmSound" if name == "LoadMemory" => {
                self.gaiden
                    .call(library, name, desk, &mut self.fonts, &mut self.loaders)
            }
            b"BanMisc" | b"SoundFilePlayer" | b"vmMusic" | b"vmSound" => {
                self.sound.call(library, name, desk)
            }
            b"DrawMovie" | b"DrawMovie2" | b"DrawMovie3" => self.film.call(name, desk),
            other if other.starts_with(b"vm") || other == b"DALKDemo" => {
                self.gaiden
                    .call(library, name, desk, &mut self.fonts, &mut self.loaders)
            }
            other => match self.small.call(other, name, desk)? {
                None => self.extras.call(other, name, desk),
                done => Ok(done),
            },
        }
    }
}

pub(crate) struct Libraries {
    owner: ClientId,
    pool: TaskPool,
    /// Workers for large pictures, from the first one on.
    painters: Option<TaskPool>,
    state: State,
    pending: Option<(ExternalCall, Vec<Step>)>,
}
impl Libraries {
    pub(crate) fn new(owner: ClientId, pool: TaskPool) -> Self {
        Self {
            owner,
            pool,
            painters: None,
            state: State::default(),
            pending: None,
        }
    }
    pub(crate) fn has_pending(&self) -> bool {
        self.pending.is_some()
    }
    /// The pictures the libraries hold, which a restart of the game gives back.
    pub(crate) fn published_paths(&self) -> Vec<String> {
        self.state
            .stoat
            .paths()
            .into_iter()
            .chain(self.state.parts.paths().cloned())
            .collect()
    }
    pub(crate) fn cancel(&mut self) {
        self.pending = None;
        self.state.parts.cancel();
        self.state.dungeons.cancel();
        self.state.reign.cancel();
        self.state.gaiden.cancel();
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn dispatch(
        &mut self,
        owner: ClientId,
        machine: &mut Machine,
        call: &ExternalCall,
        bridge: &mut Bridge,
        cg: &mut NativeCg,
        files: &NativeFiles,
        texts: &mut NativeText,
        audio: &mut NativeAudio,
        host: &mut dyn HostServices,
    ) -> Result<Option<Dispatch>> {
        let ExternalTarget::Hll { library, function } = call.target else {
            ensure!(
                self.pending.is_none(),
                "System4 changed a waiting library call"
            );
            return Ok(None);
        };
        ensure!(owner == self.owner, "System4 foreign library owner");
        let program = machine.program.clone();
        let library = &program.libraries[library];
        let function = &library.functions[function];
        let mut steps = match self.pending.take() {
            Some((waiting, steps)) => {
                ensure!(waiting == *call, "System4 changed a waiting library call");
                steps
            }
            None => Vec::new(),
        };
        let mut desk = Desk {
            owner,
            arguments: machine.hll_arguments(call)?,
            machine,
            bridge,
            cg,
            files,
            texts,
            audio,
            host,
            pool: self.pool.clone(),
            painters: &mut self.painters,
            steps: &mut steps,
            next: 0,
            returns: function.return_kind,
            shown: false,
        };
        let answer = self.state.call(&library.name, &function.name, &mut desk);
        let shown = desk.shown;
        let returned = match answer {
            Ok(Some(returned)) => returned,
            Ok(None) => return Ok(None),
            Err(Stop::Wait) => {
                self.pending = Some((call.clone(), steps));
                return Ok(Some(Dispatch::WaitUntil(host.now_ms().saturating_add(1))));
            }
            Err(Stop::Failed(error)) => {
                return Err(error.context(format!(
                    "System4 library function {}.{} at {:#x}",
                    String::from_utf8_lossy(&library.name),
                    String::from_utf8_lossy(&function.name),
                    call.pc
                )));
            }
        };
        // Declarations differ in whether a success is reported.
        let returned = match (function.return_kind, returned) {
            (0, _) => HllReturn::Void,
            (10 | 47, HllReturn::Void) => HllReturn::Scalar(1),
            (_, returned) => returned,
        };
        machine.complete_hll(call, returned)?;
        Ok(Some(if shown {
            Dispatch::Presented
        } else {
            Dispatch::Completed
        }))
    }
}

/// Little-endian fields of a file in memory; a read past the end gives nothing.
pub(crate) struct Reader<'a> {
    pub(crate) bytes: &'a [u8],
    pub(crate) at: usize,
}
impl<'a> Reader<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }
    pub(crate) fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let out = self.bytes.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(out)
    }
    pub(crate) fn int(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    /// A number of items, each of at least `size` bytes that still follow.
    pub(crate) fn items(&mut self, size: usize) -> Option<usize> {
        let n = usize::try_from(self.int()?).ok()?;
        (n.checked_mul(size)? <= self.bytes.len() - self.at).then_some(n)
    }
    /// A text that a zero byte ends.
    pub(crate) fn text(&mut self) -> Option<Vec<u8>> {
        let rest = &self.bytes[self.at..];
        let end = rest.iter().position(|b| *b == 0)?;
        self.at += end + 1;
        Some(rest[..end].to_vec())
    }
    pub(crate) fn magic(&mut self, magic: &[u8]) -> Option<()> {
        (self.take(magic.len())? == magic).then_some(())
    }
}
/// The four bytes at an offset.
pub(crate) fn word(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}
/// Unpacks a zlib stream that must give exactly `size` bytes.
pub(crate) fn inflate(bytes: &[u8], size: usize) -> Option<Vec<u8>> {
    use std::io::Read;
    if size as u64 > FILE_LIMIT {
        return None;
    }
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(bytes)
        .take(size as u64 + 1)
        .read_to_end(&mut out)
        .ok()?;
    (out.len() == size).then_some(out)
}
