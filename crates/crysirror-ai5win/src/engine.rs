//! The running game: shared state, reports, input, and every way to wait.
//!
//! A statement that waits is a future that the host polls once per step.

use std::cell::Cell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

pub use crysirror_system35::R;
use crysirror_system35::io::{Civil, Codecs, Encoding, Frame, Report, SaveStore, SharedIo, vk};
use crysirror_system35::{Running, Step, Stop};

use crate::anim::Animations;
use crate::audio::Audio;
use crate::backlog::Backlog;
use crate::cursor::Cursors;
use crate::files::Files;
use crate::games::{self, Own};
use crate::gfx::{Gfx, Rect};
use crate::ini::Ini;
use crate::memory::Memory;
use crate::menu::Menu;
use crate::profile::{ALWAYS, Animation, Game, NONE, Profile};
use crate::script::Script;
use crate::text::Text;

pub(crate) type Boxed<'a, T = ()> = Pin<Box<dyn Future<Output = R<T>> + 'a>>;

/// Statements in one step. Scripts have no loop that waits by counting.
const PER_STEP: u32 = 10_000;

/// What the installation says about itself.
#[derive(Clone, Debug)]
pub struct Options {
    pub profile: Profile,
    pub encoding: Encoding,
    pub title: String,
    /// First script, and one that stays loaded behind it.
    pub start: Vec<u8>,
    pub resident: Option<Vec<u8>>,
    pub ini: Ini,
    /// Name of the program, which holds the pointer pictures.
    pub program: Option<String>,
    pub seed: u32,
}

/// One value of a call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Param {
    Number(u32),
    Text(Vec<u8>),
}

/// The values of a call.
#[derive(Clone, Debug, Default)]
pub struct Params {
    pub list: Vec<Param>,
    /// A value was missing or had the wrong kind.
    pub lack: Cell<bool>,
}

impl Params {
    pub fn len(&self) -> usize {
        self.list.len()
    }
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
    pub fn n(&self, i: usize) -> u32 {
        match self.list.get(i) {
            Some(Param::Number(n)) => *n,
            _ => {
                self.lack.set(true);
                0
            }
        }
    }
    /// The number, or another one when it is not written.
    pub fn or(&self, i: usize, other: u32) -> u32 {
        match self.list.get(i) {
            Some(Param::Number(n)) => *n,
            _ => other,
        }
    }
    /// A signed number, small enough to count on with.
    pub fn i(&self, i: usize) -> i32 {
        (self.n(i) as i32).clamp(-0xff_ffff, 0xff_ffff)
    }
    /// A coordinate. What lies far outside stays outside.
    fn near(&self, i: usize) -> i32 {
        self.i(i).clamp(-0x3fff, 0x3fff)
    }
    pub fn u(&self, i: usize) -> usize {
        self.n(i) as usize
    }
    pub fn at(&self, i: usize) -> (i32, i32) {
        (self.near(i), self.near(i + 1))
    }
    pub fn text(&self, i: usize) -> Option<&[u8]> {
        match self.list.get(i) {
            Some(Param::Text(t)) => Some(t),
            _ => None,
        }
    }
    pub fn s(&self, i: usize) -> &[u8] {
        self.text(i).unwrap_or_else(|| {
            self.lack.set(true);
            &[]
        })
    }
    /// Two corners that belong to the area.
    pub fn corners(&self, i: usize) -> Rect {
        Rect::corners(
            self.near(i),
            self.near(i + 1),
            self.near(i + 2),
            self.near(i + 3),
        )
    }
}

/// What the player holds down, by the numbers that scripts use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Key {
    Enter,
    Cancel,
    Up,
    Down,
    Left,
    Right,
    Shift,
    Ctrl,
    Space = 9,
    Backspace,
    PageUp,
    PageDown,
    L,
    S,
    Tab,
}

impl Key {
    pub const ALL: [Self; 15] = [
        Self::Enter,
        Self::Cancel,
        Self::Up,
        Self::Down,
        Self::Left,
        Self::Right,
        Self::Shift,
        Self::Ctrl,
        Self::Space,
        Self::Backspace,
        Self::PageUp,
        Self::PageDown,
        Self::L,
        Self::S,
        Self::Tab,
    ];
    pub fn of(no: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|&k| k as u32 == no)
    }
    fn codes(self) -> [usize; 2] {
        match self {
            Self::Enter => [vk::RETURN, vk::MOUSE_LEFT],
            Self::Cancel => [vk::ESCAPE, vk::MOUSE_RIGHT],
            Self::Up => [vk::UP, vk::PAD_8],
            Self::Down => [vk::DOWN, vk::PAD_2],
            Self::Left => [vk::LEFT, vk::PAD_4],
            Self::Right => [vk::RIGHT, vk::PAD_6],
            Self::Shift => [vk::SHIFT; 2],
            Self::Ctrl => [vk::CTRL; 2],
            Self::Space => [vk::SPACE; 2],
            Self::Backspace => [vk::BACKSPACE; 2],
            Self::PageUp => [vk::PAGE_UP; 2],
            Self::PageDown => [vk::PAGE_DOWN; 2],
            Self::L => [0x4c; 2],
            Self::S => [0x53; 2],
            Self::Tab => [vk::TAB; 2],
        }
    }
}

pub struct Engine {
    pub(crate) io: SharedIo,
    pub(crate) files: Files,
    pub(crate) store: Rc<dyn SaveStore>,
    pub(crate) codecs: Rc<dyn Codecs>,
    pub(crate) options: Options,
    pub(crate) p: Profile,
    pub(crate) m: Memory,
    pub(crate) sc: Script,
    pub(crate) gfx: Gfx,
    pub(crate) text: Text,
    pub(crate) anim: Animations,
    pub(crate) menu: Menu,
    pub(crate) log: Backlog,
    pub(crate) audio: Audio,
    pub(crate) cursors: Cursors,
    /// State that only one title has.
    pub(crate) own: Own,
    seed: u32,
    steps: u32,
    updating: bool,
    /// The left and the right button are no keys now.
    pub(crate) mouse_off: [bool; 2],
    /// The game asked to begin again.
    pub(crate) restart: bool,
}

impl Engine {
    pub fn new(
        io: SharedIo,
        mut files: Files,
        store: Rc<dyn SaveStore>,
        codecs: Rc<dyn Codecs>,
        options: Options,
    ) -> Self {
        let p = options.profile.clone();
        files.tables = p.tables;
        let program = options.program.as_deref().and_then(|n| files.loose(n));
        Self {
            m: Memory::new(p.layout),
            sc: Script::default(),
            gfx: Gfx::new(p.depth, p.view, &p.surfaces),
            text: Text::new(p.shadow),
            anim: Animations::new(
                p.frame_ms,
                if matches!(p.animation, Animation::Many | Animation::Remake) {
                    320
                } else {
                    100
                },
            ),
            menu: Menu::default(),
            log: Backlog::default(),
            audio: Audio::default(),
            cursors: Cursors::new(program),
            own: Own::default(),
            seed: options.seed.max(1),
            steps: 0,
            updating: false,
            mouse_off: [false; 2],
            restart: false,
            io,
            files,
            store,
            codecs,
            options,
            p,
        }
    }

    pub fn start(mut self) -> Running {
        Running::new(async move {
            let end = self.run().await.err().unwrap_or(Stop::Quit);
            // Show the last picture before the end.
            self.publish();
            end
        })
    }
    async fn run(&mut self) -> R {
        self.io.borrow_mut().title = Some(self.options.title.clone());
        if self.game() == Game::WordsWorth {
            return crate::ai6::run(self).await;
        }
        if self.options.program.as_deref() == Some("nanpa2.exe") {
            return crate::nanpa::run(self).await;
        }
        loop {
            self.restart = false;
            self.m.clear_low();
            self.sc = Script::default();
            self.mouse_off = [false; 2];
            games::prepare(self);
            if let Some(name) = self.options.resident.clone() {
                self.run_resident(&name, 0x58_0000).await?;
            }
            let start = self.options.start.clone();
            self.load_script(&start)?;
            self.exec().await?;
            if !self.restart {
                return Ok(());
            }
        }
    }
    pub(crate) fn game(&self) -> Game {
        self.p.game
    }

    // Reports.

    pub(crate) fn note(&self, text: impl Into<String>) {
        let text = text.into();
        let mut io = self.io.borrow_mut();
        if Report::note(&mut io.report.warnings, &text) {
            io.log.push(text);
        }
    }
    /// A call that changes nothing here.
    pub(crate) fn missing(&self, what: String) {
        let at = format!("{}:{:x}", self.script_name(), self.sc.ip);
        let mut io = self.io.borrow_mut();
        if Report::note(&mut io.report.missing_functions, &what) {
            io.log.push(format!("{what} at {at} is not supported"));
        }
    }
    pub(crate) fn script_name(&self) -> String {
        self.files.decode(&self.m.script())
    }
    pub(crate) fn fault<T>(&self, what: impl std::fmt::Display) -> R<T> {
        let at = format!("{}:{:x}", self.script_name(), self.sc.ip);
        Err(Stop::Fault(format!("{what} at {at}")))
    }

    // System variables and flags.

    pub(crate) fn sw(&self, i: usize) -> u16 {
        if i == NONE { 0 } else { self.m.system_word(i) }
    }
    pub(crate) fn set_sw(&mut self, i: usize, v: u32) {
        if i != NONE {
            self.m.set_system_word(i, v);
        }
    }
    pub(crate) fn sl(&self, i: usize) -> u32 {
        if i == NONE { 0 } else { self.m.system_long(i) }
    }
    pub(crate) fn set_sl(&mut self, i: usize, v: u32) {
        if i != NONE {
            self.m.set_system_long(i, v);
        }
    }
    pub(crate) fn is(&self, flag: u16) -> bool {
        flag == ALWAYS || self.sw(self.p.words.flags) & flag != 0
    }
    pub(crate) fn turn(&mut self, flag: u16, on: bool) {
        if flag != 0 && flag != ALWAYS {
            let i = self.p.words.flags;
            let old = self.sw(i);
            self.set_sw(i, u32::from(if on { old | flag } else { old & !flag }));
        }
    }
    /// The surface that text and fills go to.
    pub(crate) fn target(&self) -> usize {
        self.sw(self.p.words.surface).into()
    }
    /// The colour that a masked copy leaves out.
    pub(crate) fn mask(&self) -> u32 {
        self.sw(self.p.words.mask).into()
    }
    pub(crate) fn wide_mask(&self) -> u32 {
        self.sl(self.p.longs.mask)
    }
    /// The answer of a call.
    pub(crate) fn answer(&mut self, v: u32) {
        self.m.set_long(18, v);
    }
    pub(crate) fn answer_word(&mut self, v: u32) {
        self.m.set_word(18, v);
    }

    pub(crate) fn random(&mut self, range: u32) -> u32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        if range == 0 {
            0
        } else {
            (self.seed >> 1) % range
        }
    }

    // Time.

    pub(crate) fn publish(&mut self) {
        if std::mem::take(&mut self.gfx.dirty) {
            let (w, h) = self.gfx.view;
            let rgba = self.gfx.picture_with(self.classic_sprite());
            let rgba = rgba
                .iter()
                .flat_map(|c| [(c >> 16) as u8, (c >> 8) as u8, *c as u8, 255]);
            self.io.borrow_mut().frame = Some(Frame {
                width: w as u32,
                height: h as u32,
                rgba: rgba.collect(),
            });
        }
        if let Some(i) = self.gfx.wrong.take() {
            self.note(format!("there is no surface {i}"));
        }
        self.io.borrow_mut().place = (self.sc.no, self.sc.ip);
    }
    pub(crate) fn now(&self) -> u64 {
        self.io.borrow().now_ms
    }
    /// Give the host its turn, then let time pass in the game.
    pub(crate) async fn peek(&mut self) -> R {
        self.publish();
        self.steps = 0;
        Step::default().await;
        // YU-NO pumps host events over the menu without resuming script execution.
        // Use signed host coordinates before pointer() clamps to the view.
        while self.own.classic.pause_above && {
            let pos = self.io.borrow().pointer;
            pos.1 < 0 && pos != (-1, -1)
        } {
            Step::default().await;
        }
        self.run_animations();
        self.run_audio();
        self.run_cursor();
        if !self.updating {
            self.updating = true;
            let done = Box::pin(games::update(self)).await;
            self.updating = false;
            done?;
        }
        Ok(())
    }
    /// At least one step.
    pub(crate) async fn delay(&mut self, ms: u64) -> R {
        let end = self.now() + ms;
        loop {
            self.peek().await?;
            if self.now() >= end {
                return Ok(());
            }
        }
    }
    /// Keep up with a plan of steps: `at` moves on by `ms`, and only when the
    /// clock has not reached it the host gets its turn.
    pub(crate) async fn pace(&mut self, at: &mut u64, ms: u64) -> R {
        *at += ms;
        while self.now() < *at {
            self.peek().await?;
        }
        Ok(())
    }
    /// Wait until `ms` have passed since the last time. Gives the new one.
    pub(crate) async fn keep_pace(&mut self, last: u64, ms: u64) -> R<u64> {
        let mut at = last.max(self.now().saturating_sub(ms));
        self.pace(&mut at, ms).await?;
        Ok(at)
    }
    /// Called for each statement.
    pub(crate) async fn count(&mut self) -> R {
        self.steps += 1;
        self.io.borrow_mut().report.commands += 1;
        if self.steps >= PER_STEP {
            self.peek().await?;
        }
        Ok(())
    }
    pub(crate) fn civil(&self) -> Civil {
        self.io.borrow().civil.unwrap_or(Civil {
            year: 2000,
            month: 1,
            day: 1,
            ..Civil::default()
        })
    }

    // Keys and the pointer.

    pub(crate) fn held(&self, key: Key) -> bool {
        let io = self.io.borrow();
        let off = |c| {
            c == vk::MOUSE_LEFT && self.mouse_off[0] || c == vk::MOUSE_RIGHT && self.mouse_off[1]
        };
        !io.composing && key.codes().iter().any(|&c| io.keys.0[c] && !off(c))
    }
    /// The two mouse buttons themselves.
    pub(crate) fn buttons(&self) -> [bool; 2] {
        let io = self.io.borrow();
        [vk::MOUSE_LEFT, vk::MOUSE_RIGHT].map(|c| io.keys.0[c])
    }
    pub(crate) fn any_held(&self, keys: &[Key]) -> bool {
        keys.iter().any(|&k| self.held(k))
    }
    pub(crate) async fn wait_up(&mut self, key: Key) -> R {
        while self.held(key) {
            self.peek().await?;
        }
        Ok(())
    }
    /// The same where the title asks for it.
    pub(crate) async fn release(&mut self, key: Key) -> R {
        if self.is(self.p.flags.wait_release) {
            self.wait_up(key).await?;
        }
        Ok(())
    }
    pub(crate) fn pointer(&self) -> (i32, i32) {
        let (x, y) = self.io.borrow().pointer;
        let (w, h) = self.gfx.view;
        (x.clamp(0, w - 1), y.clamp(0, h - 1))
    }
    pub(crate) fn move_pointer(&mut self, x: i32, y: i32) {
        let mut io = self.io.borrow_mut();
        (io.pointer, io.warp) = ((x, y), Some((x, y)));
    }
    /// Turns of the wheel since the last question, up counts positive.
    pub(crate) fn take_wheel(&mut self) -> i32 {
        let mut io = self.io.borrow_mut();
        let turned = io.wheel_up as i32 - io.wheel_down as i32;
        (io.wheel_up, io.wheel_down) = (0, 0);
        turned
    }

    // Data files.

    pub(crate) fn load_data(&mut self, name: &[u8], at: u32) -> bool {
        let Some(data) = self.files.data(name) else {
            self.note(format!("{} is missing", self.files.decode(name)));
            return false;
        };
        if !self.m.load(at as usize, &data) {
            self.note(format!("{} does not fit", self.files.decode(name)));
            return false;
        }
        true
    }
}
