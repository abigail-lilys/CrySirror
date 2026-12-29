//! The running game: shared state, the command loop, and every way to wait.
//!
//! Commands of this engine block: they wait for keys, play transitions, or
//! open a choice and come back with the answer. The interpreter is therefore
//! one `async` call tree. The host polls it once per step, and a wait inside
//! it only gives control back for that step.

use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use crate::ain::Ain;
use crate::cg::CgState;
use crate::effects::Effect;
use crate::input::Input;
use crate::io::{Codecs, GameFiles, Report, SaveStore, SharedIo};
use crate::map::UnitMaps;
use crate::message::{Choice, Message};
use crate::misc::Misc;
use crate::modules::Modules;
use crate::raster::{Gfx, Image};
use crate::save::SaveFormat;
use crate::script::Script;
use crate::sound::Sound;
use crate::text::Text;
use crate::vars::{Slot, Vars};

/// Why the script stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    /// The game ended itself.
    Quit,
    /// The game asked to begin again.
    Restart,
    /// The data or the script is outside what the engine knows.
    Fault(String),
}

pub type R<T = ()> = Result<T, Stop>;

/// Titles whose scripts rely on a quirk of the original engine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Quirk {
    #[default]
    None,
    Toushin2,
    Rance2,
    Rance3,
    Rance3Eng,
    Rance4Eng,
    Rance4V2,
    Agake,
    Persiom,
}

/// Choices made outside the script.
#[derive(Clone, Debug)]
pub struct Options {
    pub encoding: crate::io::Encoding,
    pub quirk: Quirk,
    pub save_format: SaveFormat,
    /// Names of the 26 save files, in order.
    pub save_names: Vec<String>,
    pub antialias: bool,
    /// Play music tracks from the wave archive.
    pub music_in_waves: bool,
    /// Tracks of the disc, index one based, empty when a track is missing.
    pub playlist: Vec<String>,
    /// Loop table next to the music archive.
    pub loop_table: Option<String>,
    /// Seed of the random numbers.
    pub seed: u32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            encoding: Default::default(),
            quirk: Quirk::None,
            save_format: SaveFormat::System38,
            save_names: (b'a'..=b'z')
                .map(|c| format!("{}sleep.asd", c as char))
                .collect(),
            antialias: true,
            music_in_waves: false,
            playlist: Vec::new(),
            loop_table: None,
            seed: 4357,
        }
    }
}

/// Detects scripts that only poll a clock or a device, so they give up the
/// rest of the step instead of spinning.
#[derive(Default)]
pub(crate) struct Pace {
    pub wanted: bool,
    commands: u32,
    seen_at: Option<u32>,
    places: u64,
    /// Commands since the last step, busy loop or not.
    budget: u32,
}

impl Pace {
    const BUDGET: u32 = 60_000;

    fn slept(&mut self) {
        *self = Self::default();
    }
    pub fn checked(&mut self, page: usize, index: usize, hit: bool) {
        if self.seen_at == Some(self.commands) {
            return;
        }
        self.seen_at = Some(self.commands);
        if hit {
            self.places = 0;
            return;
        }
        let hash = |x: usize, s: u32| (x as u32).wrapping_mul(2_654_435_761) >> s;
        let (h1, h2) = (hash(page, 7), hash(index, 15));
        let bits = (1..=4u32).fold(0u64, |b, i| {
            b | 1 << (h1.wrapping_add(i.wrapping_mul(h2)) % 64)
        });
        if self.places & bits == bits {
            self.wanted = true;
            self.places = 0;
        } else {
            self.places |= bits;
        }
    }
}

pub struct Engine {
    pub(crate) io: SharedIo,
    pub(crate) files: Rc<dyn GameFiles>,
    pub(crate) store: Rc<dyn SaveStore>,
    pub(crate) codecs: Rc<dyn Codecs>,
    pub(crate) options: Options,
    pub(crate) v: Vars,
    pub(crate) sc: Script,
    pub(crate) ain: Ain,
    pub(crate) gfx: Gfx,
    pub(crate) overlay: Option<Image>,
    pub(crate) text: Text,
    pub(crate) msg: Message,
    pub(crate) sel: Choice,
    pub(crate) input: Input,
    pub(crate) cg: CgState,
    pub(crate) snd: Sound,
    pub(crate) maps: UnitMaps,
    pub(crate) misc: Misc,
    pub(crate) dll: Modules,
    pub(crate) pace: Pace,
    pub(crate) quirk: Quirk,
}

/// Gives control back to the host once.
#[derive(Default)]
pub struct Step(bool);

impl Future for Step {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
        if std::mem::replace(&mut self.0, true) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

pub(crate) type Boxed<'a, T = ()> = Pin<Box<dyn Future<Output = R<T>> + 'a>>;

/// A game that has been started. Poll it once per host step.
pub struct Running(Pin<Box<dyn Future<Output = Stop>>>);

impl Running {
    pub fn new(game: impl Future<Output = Stop> + 'static) -> Self {
        Self(Box::pin(game))
    }
    /// Run until the script waits. Some when it ended.
    pub fn step(&mut self) -> Option<Stop> {
        match self
            .0
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(end) => Some(end),
            Poll::Pending => None,
        }
    }
}

impl Engine {
    pub fn new(
        io: SharedIo,
        files: Rc<dyn GameFiles>,
        store: Rc<dyn SaveStore>,
        codecs: Rc<dyn Codecs>,
        ain: Option<&[u8]>,
        options: Options,
    ) -> R<Self> {
        let ain = match ain {
            Some(data) => Ain::parse(data).map_err(Stop::Fault)?,
            None => Ain::default(),
        };
        let mut e = Self {
            io,
            files,
            store,
            codecs,
            v: Vars::default(),
            sc: Script::default(),
            gfx: Gfx::default(),
            overlay: None,
            text: Text::new(options.antialias),
            msg: Message::default(),
            sel: Choice::default(),
            input: Input::default(),
            cg: CgState::default(),
            snd: Sound::default(),
            maps: UnitMaps::default(),
            misc: Misc::new(options.seed),
            dll: Modules::default(),
            pace: Pace::default(),
            quirk: options.quirk,
            ain,
            options,
        };
        e.prepare()?;
        Ok(e)
    }

    fn prepare(&mut self) -> R {
        self.v.encoding = self.options.encoding;
        self.start_script()?;
        self.misc.patch_ec = !self.sc.is_s380;
        self.sound_init();
        self.skip_init();
        self.bind_modules();
        Ok(())
    }

    /// Everything a restart forgets. The window and the archives stay.
    fn reset(&mut self) -> R {
        self.sound_reset();
        self.v = Vars::default();
        self.gfx.reset_palette();
        self.overlay = None;
        self.msg = Message::default();
        self.sel = Choice::default();
        self.cg.reset();
        self.maps = UnitMaps::default();
        self.misc.reset();
        self.dll = Modules::default();
        self.prepare()
    }

    pub fn start(mut self) -> Running {
        Running(Box::pin(async move {
            loop {
                match self.run().await {
                    Err(Stop::Restart) => {
                        if let Err(e) = self.reset() {
                            return e;
                        }
                    }
                    Err(e) => return e,
                    Ok(()) => return Stop::Quit,
                }
            }
        }))
    }

    async fn run(&mut self) -> R {
        loop {
            self.one_command().await?;
        }
    }

    pub(crate) async fn one_command(&mut self) -> R {
        {
            let mut io = self.io.borrow_mut();
            if io.report.commands == 0 || io.place.0 != self.sc.page {
                io.report.pages.insert(self.sc.page);
            }
            io.place = (self.sc.page, self.sc.index);
            io.report.commands += 1;
        }
        self.command().await?;
        self.pace.commands = self.pace.commands.wrapping_add(1);
        self.pace.budget += 1;
        if self.pace.budget & 255 == 0 {
            self.sact_tick();
        }
        if self.pace.wanted || self.pace.budget > Pace::BUDGET {
            self.background();
            self.held_keys();
            self.rest().await?;
        }
        Ok(())
    }

    async fn rest(&mut self) -> R {
        match self.quirk {
            Quirk::Agake => self.sleep(6).await,
            Quirk::Persiom => self.sleep(10).await,
            _ => self.frame().await,
        }
    }

    // Waiting.

    pub(crate) fn now(&self) -> u64 {
        self.io.borrow().now_ms
    }

    /// Show what changed and give the host one step.
    pub(crate) async fn frame(&mut self) -> R {
        self.present();
        Step(false).await;
        self.pace.slept();
        self.sound_tick();
        self.skip_tick();
        if self.io.borrow().stop {
            Err(Stop::Quit)
        } else {
            Ok(())
        }
    }

    pub(crate) async fn sleep(&mut self, ms: i64) -> R {
        let end = self.now() + ms.max(0) as u64;
        loop {
            self.frame().await?;
            if self.now() >= end {
                return Ok(());
            }
        }
    }

    /// Work the original did from its idle callback.
    pub(crate) fn background(&mut self) {
        if self.maps.animating {
            self.animate_units();
        }
        self.sact_tick();
    }

    fn present(&mut self) {
        if !std::mem::take(&mut self.gfx.dirty) {
            return;
        }
        let image = self.overlay.as_ref().unwrap_or(&self.gfx.screen);
        let mut rgba = Vec::with_capacity(image.px.len() * 4);
        for &c in &image.px {
            rgba.extend_from_slice(&[(c >> 16) as u8, (c >> 8) as u8, c as u8, 255]);
        }
        self.io.borrow_mut().frame = Some(crate::io::Frame {
            width: image.w as u32,
            height: image.h as u32,
            rgba,
        });
    }

    /// Play a transition. Gives the key that ended it, or zero.
    pub(crate) async fn run_effect(&mut self, mut effect: Effect, ms: i32, cancel: bool) -> R<i32> {
        let start = self.now();
        let mut key = 0;
        loop {
            let t = (self.now() - start) as i64;
            if t >= i64::from(ms) {
                break;
            }
            self.effect_step(&mut effect, t as f32 / ms as f32);
            let left = start as i64 + t + 16 - self.now() as i64;
            key = self
                .key_wait(
                    left as i32,
                    if cancel { crate::input::CANCELABLE } else { 0 },
                )
                .await?;
            if cancel && key != 0 {
                break;
            }
            key = 0;
        }
        self.effect_step(&mut effect, 1.);
        // The last picture stays up until the command draws its result.
        self.present();
        self.overlay = None;
        Ok(key)
    }

    fn effect_step(&mut self, effect: &mut Effect, progress: f32) {
        let mut out = self.overlay.take().unwrap_or_default();
        out.clone_from(&self.gfx.screen);
        effect.draw(&mut out, progress);
        self.overlay = Some(out);
        self.gfx.dirty = true;
    }

    // Reports.

    pub(crate) fn warn(&self, what: impl std::fmt::Display) {
        let mut io = self.io.borrow_mut();
        let text = what.to_string();
        if Report::note(&mut io.report.warnings, &text) {
            let line = format!("{} ({:03}:{:05x})", text, self.sc.page, self.sc.index);
            io.log.push(line);
        }
    }
    pub(crate) fn missing(&self, command: &str) {
        let mut io = self.io.borrow_mut();
        if Report::note(&mut io.report.missing_commands, command) {
            let line = format!(
                "command {command} is not implemented ({:03}:{:05x})",
                self.sc.page, self.sc.index
            );
            io.log.push(line);
        }
    }

    // Short forms used by every command file.

    pub(crate) fn set_rnd(&mut self, value: i32) {
        self.v.set(Slot::system(0), value as u16);
    }
    pub(crate) fn put(&mut self, slot: Slot, value: i32) {
        self.v.set(slot, value as u16);
    }
    pub(crate) fn utf8(&self, s: &[u8]) -> String {
        self.codecs.decode_text(self.v.encoding, s)
    }
    pub(crate) fn native(&self, s: &str) -> Vec<u8> {
        self.codecs.encode_text(self.v.encoding, s)
    }
    pub(crate) fn str_utf8(&self, no: i32) -> String {
        self.utf8(self.v.text(no as usize))
    }
}
