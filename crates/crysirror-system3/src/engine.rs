//! The running game: shared state, the command loop, and every way to wait.
//!
//! As in the System 3.5 engine, a command that waits is a future that the host
//! polls once per step.

use std::rc::Rc;
use std::sync::Arc;

use crysirror_system35::io::{Codecs, Encoding, Report, SaveStore, SharedIo, vk};
use crysirror_system35::{R, Running, Step, Stop};

use crate::audio::Audio;
use crate::pictures::{self, Format};
use crate::screen::{Area, Screen, Sheet, Side};
use crate::script::{self, START, Script};
use crate::title::{Game, Title};
use crate::titles::Extra;
use crate::window::{Style, Text, Window};

/// Read-only access to the installed game.
pub trait Files {
    /// Page `no`, counted from one, of the volumes whose first one is `name`.
    fn page(&self, name: &str, no: usize) -> Option<Arc<[u8]>>;
    /// A loose file, found without regard to letter case.
    fn loose(&self, name: &str) -> Option<Arc<[u8]>>;
}

/// Words the engine itself shows.
#[derive(Clone, Debug)]
pub struct Words {
    pub back: String,
    pub next_page: String,
    /// First strings of the D.P.S. titles.
    pub names: [String; 7],
}

impl Words {
    pub fn new(english: bool) -> Self {
        let (back, next) = if english {
            ("Back", "Next Page")
        } else {
            ("戻る", "次のページ")
        };
        Self {
            back: back.into(),
            next_page: next.into(),
            names: [
                "カスタム",
                "リーナス",
                "かつみ",
                "由美子",
                "いつみ",
                "ひとみ",
                "真理子",
            ]
            .map(String::from),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    pub title: &'static Title,
    pub encoding: Encoding,
    pub words: Words,
    pub antialias: bool,
    /// Show text one letter after the other.
    pub typing: bool,
    /// Files of the disc tracks, index one based.
    pub playlist: Vec<String>,
    /// Seed of the random numbers.
    pub seed: u32,
}

impl Options {
    pub fn new(title: &'static Title) -> Self {
        Self {
            title,
            encoding: Encoding::Sjis,
            words: Words::new(title.english),
            antialias: true,
            typing: false,
            playlist: Vec::new(),
            seed: 1,
        }
    }
}

/// Variables that an expression can name.
const VARS: usize = 0x4000;
/// Commands in one step. The original gave way to the system about as often.
const PER_STEP: u32 = 800;

/// Bits of the keys, as scripts see them.
pub mod key {
    pub const UP: u16 = 1;
    pub const DOWN: u16 = 2;
    pub const LEFT: u16 = 4;
    pub const RIGHT: u16 = 8;
    pub const ENTER: u16 = 16;
    pub const CANCEL: u16 = 32;
    pub const ESCAPE: u16 = 64;
    pub const TAB: u16 = 128;
}

/// What loading a picture does.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PictureUse {
    pub draw: bool,
    pub show_colors: bool,
    pub read_colors: bool,
}

pub struct Engine {
    pub(crate) io: SharedIo,
    pub(crate) files: Rc<dyn Files>,
    pub(crate) store: Rc<dyn SaveStore>,
    pub(crate) codecs: Rc<dyn Codecs>,
    pub(crate) options: Options,
    pub(crate) title: &'static Title,
    pub(crate) game: Game,
    pub(crate) sc: Script,
    pub(crate) var: Vec<u16>,
    pub(crate) var_stack: Vec<[u16; 20]>,
    pub(crate) strings: [Vec<u8>; 10],
    pub(crate) string_stack: Vec<[Vec<u8>; 10]>,
    pub(crate) string_index: i32,
    pub(crate) scr: Screen,
    pub(crate) pictures: String,
    pub(crate) picture_use: PictureUse,
    /// Where the next picture goes instead of its own place.
    pub(crate) place: Option<(i32, i32)>,
    /// Pictures whose colours are not shown.
    pub(crate) keep_colors: Vec<i32>,
    pub(crate) boxes: [(u8, Area); 20],
    pub(crate) text: Text,
    pub(crate) text_style: Style,
    pub(crate) menu_style: Style,
    pub(crate) text_w: [Window; 10],
    pub(crate) menu_w: [Window; 10],
    pub(crate) audio: Audio,
    pub(crate) cursors: Vec<Option<Rc<crysirror_system35::io::CursorImage>>>,
    pub(crate) seed: u32,
    /// Places are given in columns of eight pixels.
    pub(crate) columns: bool,
    pub(crate) mouse_step: i32,
    pub(crate) keys_end_waits: bool,
    pub(crate) extra: Extra,
    steps: u32,
}

impl Engine {
    pub fn new(
        io: SharedIo,
        files: Rc<dyn Files>,
        store: Rc<dyn SaveStore>,
        codecs: Rc<dyn Codecs>,
        options: Options,
    ) -> Self {
        let title = options.title;
        let pages = files.clone();
        let sc = Script::new(
            title.scenario(),
            Rc::new(move |name: &str, no: usize| pages.page(name, no)),
        );
        let mut scr = Screen::new(title.version);
        if title.game == Game::GakuenSenki {
            (scr.width, scr.height) = ((512, 582), 424);
        }
        let style = Style::first(title.version);
        let mut e = Self {
            sc,
            var: vec![0; VARS],
            var_stack: vec![[0; 20]; 30],
            strings: Default::default(),
            string_stack: vec![Default::default(); 30],
            string_index: 0,
            scr,
            pictures: "ACG.DAT".into(),
            picture_use: PictureUse {
                draw: true,
                show_colors: true,
                read_colors: true,
            },
            place: None,
            keep_colors: Vec::new(),
            boxes: crate::window::boxes(title.game),
            text: Text::new(),
            text_style: style,
            menu_style: Style { space: 4, ..style },
            text_w: crate::window::text_windows(title.game),
            menu_w: crate::window::menu_windows(title),
            audio: Audio::default(),
            cursors: vec![None; 10],
            seed: options.seed.max(1),
            columns: true,
            mouse_step: 16,
            keys_end_waits: true,
            extra: Extra::default(),
            steps: 0,
            title,
            game: title.game,
            io,
            files,
            store,
            codecs,
            options,
        };
        e.prepare();
        e
    }

    fn prepare(&mut self) {
        let w = self.text_w[0].area;
        self.text.move_to(w.sx, w.sy + 2);
        self.read_words();
        self.read_own_characters();
        if self.game.is_dps() {
            for (t, name) in self.strings.iter_mut().zip(&self.options.words.names) {
                *t = self.codecs.encode_text(self.options.encoding, name);
            }
        }
        if matches!(self.game, Game::NiseNaguri | Game::GakuenKing) {
            self.prepare_field();
        }
    }

    pub fn start(mut self) -> Running {
        Running::new(async move {
            loop {
                if let Err(end) = self.run().await {
                    // Show the last picture before the end.
                    self.publish();
                    return end;
                }
            }
        })
    }
    async fn run(&mut self) -> R {
        self.go(0, START)?;
        self.io.borrow_mut().title = Some(self.title.name.into());
        loop {
            self.execute().await?;
            self.steps += 1;
            if self.steps >= PER_STEP {
                self.frame().await;
            }
        }
    }

    // Reports.

    pub(crate) fn note(&mut self, text: String) {
        let mut io = self.io.borrow_mut();
        if Report::note(&mut io.report.warnings, &text) {
            io.log.push(text);
        }
    }
    /// A command that changes nothing here.
    pub(crate) fn missing(&mut self, what: &str) {
        let mut io = self.io.borrow_mut();
        if Report::note(&mut io.report.missing_commands, what) {
            let at = format!("{}:{:04x}", self.sc.page, self.sc.command_at);
            io.log.push(format!("{what} at {at} is not supported"));
        }
    }

    // The script.

    pub(crate) fn go(&mut self, page: usize, at: usize) -> R {
        self.sc.go(page, at).map_err(Stop::Fault)?;
        self.io.borrow_mut().report.pages.insert(page);
        Ok(())
    }
    pub(crate) fn value(&mut self) -> R<i32> {
        let v = self.sc.value(self.title, &self.var);
        v.map(i32::from).map_err(Stop::Fault)
    }
    pub(crate) fn byte(&mut self) -> R<u8> {
        self.sc.byte().map_err(Stop::Fault)
    }
    pub(crate) fn address(&mut self) -> R<usize> {
        self.sc.word().map_err(Stop::Fault)
    }
    /// Numbers of a command that has nothing else, in order.
    pub(crate) fn numbers(&mut self, command: u8) -> R<[i32; 30]> {
        let mut out = [0; 30];
        let list = script::operands(self.title, command)
            .ok_or_else(|| Stop::Fault(self.sc.unknown(command)))?;
        for (t, o) in out.iter_mut().zip(list.bytes()) {
            *t = match o {
                b'd' => self.byte()?.into(),
                _ => self.value()?,
            };
        }
        Ok(out)
    }
    pub(crate) fn rnd(&self) -> u16 {
        self.var[0]
    }
    pub(crate) fn set_rnd(&mut self, v: i32) {
        self.var[0] = v as u16;
    }
    pub(crate) fn random(&mut self, range: i32) -> i32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 15;
        (((range as u32 & 0xffff) * (self.seed & 0xffff)) >> 16) as i32 + 1
    }

    // Time.

    pub(crate) fn publish(&mut self) {
        let mut io = self.io.borrow_mut();
        io.place = (self.sc.page, self.sc.command_at);
        if let Some(f) = self.scr.frame() {
            io.frame = Some(f);
        }
    }
    /// Give the host its turn.
    pub(crate) async fn frame(&mut self) {
        self.publish();
        self.steps = 0;
        Step::default().await;
    }
    pub(crate) fn now(&self) -> u64 {
        self.io.borrow().now_ms
    }
    /// At least one step.
    pub(crate) async fn sleep(&mut self, ms: i32) {
        let end = self.now() + ms.max(1) as u64;
        loop {
            self.frame().await;
            if self.now() >= end {
                return;
            }
        }
    }
    /// Milliseconds of a number of screen refreshes.
    pub(crate) fn ticks(n: i32) -> i32 {
        n * 1000 / 60
    }
    /// The game is over but its last picture stays.
    pub(crate) async fn halt(&mut self) -> R {
        loop {
            self.frame().await;
        }
    }

    // Keys and the pointer.

    pub(crate) fn key(&self) -> u16 {
        use key::*;
        let io = self.io.borrow();
        [
            (UP, [vk::UP, vk::PAD_8]),
            (DOWN, [vk::DOWN, vk::PAD_2]),
            (LEFT, [vk::LEFT, vk::PAD_4]),
            (RIGHT, [vk::RIGHT, vk::PAD_6]),
            (ENTER, [vk::RETURN, vk::MOUSE_LEFT]),
            (CANCEL, [vk::SPACE, vk::MOUSE_RIGHT]),
            (ESCAPE, [vk::ESCAPE; 2]),
            (TAB, [vk::TAB; 2]),
        ]
        .iter()
        .filter(|(_, codes)| codes.iter().any(|&c| io.keys.0[c]))
        .fold(0, |bits, (bit, _)| bits | bit)
    }
    pub(crate) fn mouse_held(&self, code: usize) -> bool {
        self.io.borrow().keys.0[code]
    }
    /// Text runs on while the control key is held.
    pub(crate) fn skipping(&self) -> bool {
        self.io.borrow().keys.0[vk::CTRL]
    }
    pub(crate) async fn release(&mut self, mask: u16) {
        while self.key() & mask != 0 {
            self.frame().await;
        }
    }
    pub(crate) fn pointer(&self) -> (i32, i32) {
        let (own, wide) = self.scr.width;
        let (x, y) = self.io.borrow().pointer;
        (x * own / wide, y)
    }
    pub(crate) fn move_pointer(&mut self, x: i32, y: i32) {
        let (own, wide) = self.scr.width;
        let to = (x * wide / own, y);
        let mut io = self.io.borrow_mut();
        (io.pointer, io.warp) = (to, Some(to));
    }
    pub(crate) fn take_wheel(&mut self) -> i32 {
        let mut io = self.io.borrow_mut();
        let turned = io.wheel_up as i32 - io.wheel_down as i32;
        (io.wheel_up, io.wheel_down) = (0, 0);
        turned
    }

    // Pictures.

    fn picture_format(&self, data: &[u8]) -> Format {
        use Game::*;
        let old = data.get(8).is_none_or(|&b| b == 0);
        match (self.title.version, self.game) {
            (1, LittleVampire) => Format::Vsp200,
            (1, Bunkasai | GakuenSenki | Intruder) => Format::Vsp,
            (1, _) | (_, AyumiProto) => Format::Gl3,
            (_, AyumiFd | AyumiHint) => Format::Vsp,
            (_, g) if g.is_sdps() => Format::Pms,
            _ if old => Format::Vsp,
            _ => Format::Pms,
        }
    }
    // The Windows photo edition switches away from numbered DRI volumes.
    // Only the two literal templates select loose files.
    fn bitmap_prefix(&self) -> Option<&'static str> {
        Some(match self.pictures.as_str() {
            "CGA000.BMP" => "CGA",
            "CGB000.BMP" => "CGB",
            _ => return None,
        })
    }

    fn bitmap_page(
        &mut self,
        name: &str,
        no: i32,
        clear: i32,
        uses: PictureUse,
    ) -> Result<Sheet, String> {
        use crysirror_system35::io::{PictureKind, Pixels};

        let data = self.files.loose(name).ok_or("file missing")?;
        if !data.starts_with(b"BM") {
            return Err("expected a BMP file".into());
        }
        let p = self.codecs.picture(&data)?;
        match (p.kind, p.pixels, p.palette, p.alpha) {
            (PictureKind::Bmp8, Pixels::Indexed(px), Some(colors), None) => {
                let sheet = Sheet::indexed(0, 0, p.width, p.height, px, u8::try_from(clear).ok())
                    .ok_or("invalid indexed BMP extent")?;
                if uses.read_colors {
                    self.scr.palette = *colors;
                }
                if uses.show_colors && !self.keep_colors.contains(&no) {
                    self.scr.show_colors(0, 256);
                }
                Ok(sheet)
            }
            (PictureKind::Bmp24, Pixels::True(rgb), None, None) => {
                // There is no confirmed mapping from a U index to an RGB colour.
                if clear >= 0 {
                    return Err("colour key on a direct-colour BMP is unsupported".into());
                }
                Sheet::rgb(p.width, p.height, &rgb).ok_or_else(|| "invalid RGB BMP extent".into())
            }
            _ => Err("unsupported BMP planes".into()),
        }
    }

    /// Read a picture and use its colours. `clear` is an index that is not
    /// drawn.
    pub(crate) fn read_picture(&mut self, no: i32, clear: i32, uses: PictureUse) -> Option<Sheet> {
        use Game::*;
        if let Some(prefix) = self.bitmap_prefix() {
            let name = format!("{prefix}{no:03}.BMP");
            return self
                .bitmap_page(&name, no, clear, uses)
                .map_err(|e| self.note(format!("{name}: {e}")))
                .ok();
        }
        let data = self.files.page(&self.pictures, no.max(0) as usize);
        let Some(data) = data else {
            self.note(format!("picture {no} is missing"));
            return None;
        };
        let format = self.picture_format(&data);
        let own_place = self.game == GakuenSenki;
        let Some(p) = pictures::decode(format, &data, own_place) else {
            self.note(format!("picture {no} is no {format:?}"));
            return None;
        };
        if p.cut {
            self.note(format!("picture {no} ends early"));
        }
        let mut show = uses.show_colors && !self.keep_colors.contains(&no);
        let mut mask = 0;
        let mut colors: Vec<(usize, [u8; 3])> = Vec::new();
        if format == Format::Pms {
            show |= self.game == FunnybeeCd;
            let banks = match self.game {
                Rance41 | Rance42 | Hashirionna2 => 1..15,
                Mugen if clear >= 0 => 2..14,
                _ => 0..16usize,
            };
            for bank in banks.filter(|b| p.bank >> b & 1 == 0) {
                colors.extend((bank * 16..bank * 16 + 16).map(|i| (i, p.palette[i])));
            }
        } else {
            if matches!(self.game, FunnybeeCd | FunnybeeFd) {
                show = !self.keep_colors.contains(&no);
            }
            let own = matches!(self.game, AmbivalenzFd | AmbivalenzCd);
            let bank = self.scr.bank.filter(|_| !own);
            mask = bank.unwrap_or(p.bank as u8) << 4;
            let base = usize::from(mask);
            if format == Format::Vsp200 {
                // Its colours are those of the machine.
                for i in 0..8 {
                    let on = |bit: usize| if i & bit != 0 { 255 } else { 0 };
                    self.scr.shown[base + i] = [on(2), on(4), on(1)];
                }
                self.scr.dirty = true;
            } else {
                colors.extend(p.palette.iter().enumerate().map(|(i, c)| (base + i, *c)));
            }
        }
        if uses.read_colors && !(format == Format::Vsp && clear == 101) {
            for &(i, c) in &colors {
                if self.game != GakuenSenki || c != [0; 3] {
                    self.scr.palette[i] = c;
                }
            }
        }
        if show {
            for &(i, _) in &colors {
                self.scr.show_colors(i, 1);
            }
        }
        let mut px = p.pixels;
        if mask != 0 {
            px.iter_mut().for_each(|v| *v |= mask);
        }
        let mut sheet = Sheet::indexed(
            p.x,
            p.y,
            p.w as i32,
            p.h as i32,
            px,
            (clear >= 0).then_some(clear as u8 | mask),
        )?;
        // Three pictures of this title are narrower than whole columns.
        let width = match (sheet.x, sheet.y) {
            _ if !own_place => None,
            (289, 26) => Some(188),
            (289, 92) => Some(190),
            (278, 208) => Some(212),
            _ => None,
        };
        if let Some(w) = width {
            let mut part = sheet.part(Area::sized(0, 0, w, sheet.h));
            (part.x, part.y, part.clear) = (sheet.x, sheet.y, sheet.clear);
            sheet = part;
        }
        Some(sheet)
    }
    pub(crate) fn show_picture(&mut self, no: i32, clear: i32) {
        let uses = self.picture_use;
        self.draw_picture(no, clear, self.scr.target, uses);
    }
    pub(crate) fn draw_picture(&mut self, no: i32, clear: i32, side: Side, uses: PictureUse) {
        // The loose bitmap loader consumes J even if extraction is disabled
        // or the file is missing. Archive loads still consume it on success.
        let place = if self.bitmap_prefix().is_some() {
            let place = self.place.take();
            if !uses.draw {
                return;
            }
            place
        } else {
            None
        };
        let Some(p) = self.read_picture(no, clear, uses) else {
            return;
        };
        let (x, y) = place.or_else(|| self.place.take()).unwrap_or((p.x, p.y));
        if uses.draw {
            let whole = p.whole();
            self.scr.side_mut(side).draw(&p, whole, x, y);
        }
    }
    pub(crate) fn picture_behind(&mut self, no: i32) {
        let uses = self.picture_use;
        self.draw_picture(no, -1, Side::Back, uses);
    }

    // Fades.

    pub(crate) async fn fade_out(&mut self, ms: i32, white: bool) {
        if self.scr.fade == 0 {
            self.scr.fade_white = white;
            self.fade(ms, |t| t).await;
        }
    }
    pub(crate) async fn fade_in(&mut self, ms: i32) {
        if self.scr.fade != 0 {
            self.fade(ms, |t| 255 - t).await;
        }
    }
    async fn fade(&mut self, ms: i32, level: impl Fn(u8) -> u8) {
        let start = self.now();
        loop {
            self.frame().await;
            let t = (self.now() - start) as i64;
            let done = t >= i64::from(ms);
            let at = if done {
                255
            } else {
                (t * 255 / i64::from(ms)) as u8
            };
            (self.scr.fade, self.scr.dirty) = (level(at), true);
            if done {
                return;
            }
        }
    }
}
