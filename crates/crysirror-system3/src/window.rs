//! Text and menu windows, and the characters in them.

use crysirror_system35::io::{Encoding, FontKey, vk};
use crysirror_system35::text::{self, width_of};
use crysirror_system35::{R, Stop};

use crate::engine::{Engine, key};
use crate::screen::{Area, Sheet, Side};
use crate::script;
use crate::title::{Game, Title};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Style {
    pub space: i32,
    pub size: i32,
    pub color: u8,
    pub frame: u8,
    pub back: u8,
}

impl Style {
    pub fn first(version: u8) -> Self {
        // System 1 pictures own the first bank, so text uses the second.
        let bank = if version == 1 { 16 } else { 0 };
        Self {
            space: 2,
            size: 16,
            color: bank + 15,
            frame: bank + 15,
            back: bank,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Window {
    pub area: Area,
    pub frame: bool,
    pub save: bool,
    /// What the window covers, and what it held when it was closed.
    pub under: Option<Sheet>,
    pub held: Option<Sheet>,
}

impl Window {
    pub const fn new(area: Area, frame: bool, save: bool) -> Self {
        Self {
            area,
            frame,
            save,
            under: None,
            held: None,
        }
    }
    fn outer(&self) -> Area {
        self.area.grow(if self.frame { 8 } else { 0 })
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Item {
    pub at: usize,
    pub verb: u8,
    pub object: u8,
}

pub(crate) struct Text {
    pub x: i32,
    pub y: i32,
    left: i32,
    line: i32,
    /// Windows in use, counted from one.
    pub window: usize,
    pub menu: usize,
    pub items: Vec<Item>,
    lines: Vec<String>,
    /// The menu line that is being written.
    pub open_line: Option<String>,
    /// Verbs and objects are being listed.
    pub verbs: bool,
    verb_names: Vec<String>,
    object_names: Vec<String>,
    /// Keep the height of the menu window.
    pub fixed_menu: bool,
    pub clear_after_menu: bool,
    pub show_push: bool,
    pub push: [u8; 32],
    pub half_width: bool,
    pub letter_ms: i32,
    /// The text window is empty. Only the D.P.S. titles ask.
    pub fresh: bool,
    own: Vec<[u8; 32]>,
}

/// "Push" and a line under it, for a page that waits.
const PUSH: [u8; 32] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xe0, 0, 0x90, 0, 0x99, 0x74, 0xe9, 0x44, 0x89, 0x77,
    0x89, 0x15, 0x87, 0x75, 0, 0, 0xff, 0xff,
];

/// First of the characters a game brings itself, in a private plane.
const OWN: u32 = 0xf_0000;
const OWN_COUNT: usize = 188;

impl Text {
    pub fn new() -> Self {
        Self {
            x: 0,
            y: 0,
            left: 0,
            line: 0,
            window: 1,
            menu: 1,
            items: Vec::new(),
            lines: Vec::new(),
            open_line: None,
            verbs: false,
            verb_names: Vec::new(),
            object_names: Vec::new(),
            fixed_menu: false,
            clear_after_menu: true,
            show_push: true,
            push: PUSH,
            half_width: false,
            letter_ms: 100,
            fresh: false,
            own: Vec::new(),
        }
    }
    pub fn move_to(&mut self, x: i32, y: i32) {
        (self.x, self.y, self.left, self.line) = (x, y, x, 0);
    }
}

pub(crate) fn text_windows(game: Game) -> [Window; 10] {
    use Game::*;
    std::array::from_fn(|i| {
        let [sx, sy, ex, ey] = match game {
            Bunkasai => [24, 304, 616, 384],
            Crescent => [24, 288, 616, 378],
            Rance2 | Rance2Hint => [8, 285, 502, 396],
            Fukei | Tengu => [44, 282, 593, 396],
            Intruder => [8, 280, 629, 393],
            ToushinHint => [8, 311, 623, 391],
            LittleVampire => [8, 255, 615, 383],
            Yakata => [48, 288, 594, 393],
            g if g.is_dps() => [48, 288, 594, 393],
            DalkHint => [24, 308, 376, 386],
            Rance3Hint => [104, 304, 615, 383],
            Yakata2 => [104, 304, 620, 382],
            GakuenSenki => [8, 260, 505, 384],
            NiseNaguri => match i {
                1 => [48, 308, 592, 397],
                2 => [0, 0, 639, 399],
                3 => [48, 350, 592, 397],
                _ => [112, 310, 624, 388],
            },
            GakuenKing => match i {
                1 => [48, 310, 591, 391],
                2 => [0, 0, 639, 391],
                3 => [24, 310, 183, 391],
                4 => [464, 310, 623, 391],
                _ => [112, 310, 623, 391],
            },
            _ => return Window::new(Area::new(8, 311, 623, 391), true, false),
        };
        Window::new(Area::new(sx, sy, ex, ey), false, false)
    })
}

pub(crate) fn menu_windows(title: &Title) -> [Window; 10] {
    use Game::*;
    std::array::from_fn(|i| {
        let (framed, [sx, sy, ex, ey]) = match title.game {
            Bunkasai => (true, [440, 18, 620, 178]),
            Crescent => (true, [464, 50, 623, 240]),
            Rance2 | Rance2Hint => (false, [431, 19, 624, 181]),
            Fukei => (false, [460, 14, 635, 214]),
            Intruder => (true, [448, 136, 623, 340]),
            Tengu | Yakata => (false, [452, 14, 627, 214]),
            ToushinHint => (true, [452, 14, 627, 214]),
            LittleVampire if title.english => (false, [448, 11, 615, 234]),
            LittleVampire => (false, [448, 11, 615, 224]),
            g if g.is_dps() => (false, [48, 288, 594, 393]),
            DalkHint => (true, [404, 28, 604, 244]),
            Rance3Hint => (true, [464, 24, 623, 200]),
            Yakata2 => (true, [420, 28, 620, 244]),
            GakuenSenki if i == 1 => (true, [128, 32, 337, 178]),
            GakuenSenki => (true, [288, 30, 433, 210]),
            NiseNaguri => (
                true,
                match i {
                    1 => [32, 16, 192, 216],
                    2 => [448, 16, 608, 216],
                    3 => [32, 256, 192, 400],
                    4 => [448, 256, 608, 400],
                    _ => [416, 24, 592, 248],
                },
            ),
            GakuenKing => (
                true,
                match i {
                    1 => [32, 16, 191, 216],
                    2 => [448, 16, 607, 216],
                    3 => [32, 223, 191, 383],
                    4 => [448, 223, 607, 383],
                    _ => [416, 24, 591, 248],
                },
            ),
            _ => (true, [464, 80, 623, 240]),
        };
        Window::new(Area::new(sx, sy, ex, ey), framed, true)
    })
}

/// Colour and area of the boxes that a title sets up before its script runs.
pub(crate) fn boxes(game: Game) -> [(u8, Area); 20] {
    let mut all = [(0, Area::new(0, 0, 639, 399)); 20];
    let set: &[(u8, Area)] = match game {
        Game::SdpsTono | Game::SdpsKaizoku => &[(0, Area::new(40, 8, 598, 271))],
        Game::ProgFd => &[
            (0, Area::new(64, 13, 407, 289)),
            (0, Area::new(24, 298, 111, 390)),
            (0, Area::new(0, 0, 639, 307)),
            (0, Area::new(0, 0, 319, 399)),
            (0, Area::new(128, 310, 615, 390)),
            (0, Area::new(32, 310, 607, 390)),
            (0, Area::new(16, 317, 447, 389)),
            (15, Area::new(64, 13, 407, 289)),
            (0, Area::new(0, 0, 319, 399)),
            (0, Area::new(320, 0, 639, 40)),
        ],
        Game::NiseNaguri | Game::GakuenKing => &[
            (0, Area::new(16, 8, 367, 295)),
            (0, Area::new(40, 0, 599, 298)),
        ],
        _ => &[],
    };
    all[..set.len()].copy_from_slice(set);
    all
}

/// Half-width kana stand for hiragana, from U+FF61.
const KANA: &str = "。「」、・をぁぃぅぇぉゃゅょっーあいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめもやゆよらりるれろわん゛゜";

/// The full-width form a character is shown in.
fn full(c: char) -> char {
    match c {
        ' ' => '\u{3000}',
        '"' => '”',
        '\'' => '’',
        '`' => '‘',
        '\\' => '￥',
        '!'..='~' => char::from_u32(c as u32 + 0xfee0).unwrap_or(c),
        '\u{ff61}'..='\u{ff9f}' => KANA.chars().nth(c as usize - 0xff61).unwrap_or(c),
        _ => c,
    }
}
/// The half-width form, when half-width text is on.
fn half(c: char) -> char {
    match c {
        '\u{3000}' => ' ',
        '”' => '"',
        '’' => '\'',
        '‘' => '`',
        '￥' => '\\',
        '\u{ff01}'..='\u{ff5d}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
        '\u{ff61}'..='\u{ff9f}' => full(c),
        _ => c,
    }
}

impl Engine {
    // Names and characters of the game.

    /// Names of verbs and objects: a line of four counts, then the names.
    pub(crate) fn read_words(&mut self) {
        let Some(data) = self.files.loose(self.title.words()) else {
            return;
        };
        let mut lines = data
            .split(|&b| b == b'\n')
            .map(|l| l.strip_suffix(b"\r").unwrap_or(l));
        let head = lines.next().unwrap_or(&[]);
        let counts: Vec<usize> = String::from_utf8_lossy(head)
            .split(',')
            .map_while(|n| n.trim().parse().ok())
            .collect();
        let &[_, verbs, objects, ..] = &counts[..] else {
            return self.note("the list of verbs has no counts".into());
        };
        let names: Vec<String> = lines
            .take(verbs.min(128) + objects.min(256))
            .map(|l| self.decode(l))
            .collect();
        let (v, o) = names.split_at(verbs.min(names.len()));
        (self.text.verb_names, self.text.object_names) = (v.to_vec(), o.to_vec());
    }
    pub(crate) fn read_own_characters(&mut self) {
        let Some(data) = self.files.loose("GAIJI.DAT") else {
            return;
        };
        self.text.own = vec![[0; 32]; OWN_COUNT];
        // Two bytes of the JIS code, low one first, then sixteen rows.
        for c in data.chunks_exact(34) {
            if let ([cell @ 0x21..=0x7e, row @ 0x76..=0x77], rows) = (&[c[0], c[1]], &c[2..]) {
                let at = usize::from(row - 0x76) * 94 + usize::from(cell - 0x21);
                self.text.own[at].copy_from_slice(rows);
            }
        }
    }
    /// Text in the form it is shown in.
    pub(crate) fn decode(&self, bytes: &[u8]) -> String {
        let encoding = self.options.encoding;
        let mut out = String::new();
        let mut rest = bytes;
        while let Some(&first) = rest.first() {
            let n = script::width(encoding, first).min(rest.len());
            let (c, more) = rest.split_at(n);
            rest = more;
            let own = match (encoding, c) {
                (Encoding::Sjis, [0xeb, low @ 0x9f..=0xfc]) => Some(u32::from(low - 0x9f)),
                (Encoding::Sjis, [0xec, low @ 0x40..=0x9e]) => Some(u32::from(low - 0x40) + 94),
                _ => None,
            };
            if let Some(c) = own.and_then(|n| char::from_u32(OWN + n)) {
                out.push(c);
                continue;
            }
            let form = if self.text.half_width { half } else { full };
            out.extend(self.codecs.decode_text(encoding, c).chars().map(form));
        }
        out
    }
    /// Characters of a string, whatever their width.
    pub(crate) fn characters(&self, bytes: &[u8]) -> usize {
        let (mut n, mut at) = (0, 0);
        while at < bytes.len() {
            at += script::width(self.options.encoding, bytes[at]);
            n += 1;
        }
        n
    }

    // Drawing text.

    /// Draw a line. Gives the place behind it.
    pub(crate) async fn draw_line(
        &mut self,
        x: i32,
        y: i32,
        text: &str,
        size: i32,
        color: u8,
    ) -> i32 {
        let style = text::Style {
            font: FontKey {
                mincho: false,
                size: size.clamp(1, 512) as u16,
            },
            bold: false,
            antialias: self.options.antialias,
        };
        // The font knows nothing of the game's own characters.
        let own = |c: char| (OWN..OWN + OWN_COUNT as u32).contains(&(c as u32));
        let plain = text.replace(own, "\u{3000}");
        while !text::request(&mut self.io.borrow_mut(), style.font, &plain) {
            self.frame().await;
        }
        let line = text::compose(&self.io.borrow(), &plain, style);
        self.scr.text(&line, x, y, color);
        let target = self.scr.target;
        for (i, c) in text.char_indices() {
            let own = (c as u32).wrapping_sub(OWN) as usize;
            if let Some(rows) = self.text.own.get(own).copied() {
                let at = x + width_of(&text[..i], size);
                self.scr.bitmap(target, &rows, at, y, size, color);
            }
        }
        x + width_of(text, size)
    }
    pub(crate) async fn show_text(&mut self, bytes: &[u8]) -> R {
        let shown = self.decode(bytes);
        self.show(&shown, false).await
    }
    async fn show(&mut self, shown: &str, typing: bool) -> R {
        if shown.is_empty() {
            return Ok(());
        }
        if let Some(line) = &mut self.text.open_line {
            line.push_str(shown);
            return Ok(());
        }
        let Style { size, color, .. } = self.text_style;
        self.text.line = self.text.line.max(size);
        let (x, y) = (self.text.x, self.text.y);
        if !typing {
            self.text.x = self.draw_line(x, y, shown, size, color).await;
            return Ok(());
        }
        for c in shown.chars() {
            let x = self.text.x;
            self.text.x = self.draw_line(x, y, &c.to_string(), size, color).await;
            let end = self.now() + self.text.letter_ms.max(0) as u64;
            while !self.skipping() && self.now() < end && !(self.keys_end_waits && self.key() != 0)
            {
                self.frame().await;
            }
        }
        Ok(())
    }
    /// Text of the script.
    pub(crate) async fn message(&mut self, first: u8) -> R {
        let encoding = self.options.encoding;
        let bytes = if matches!(first, b'\'' | b'"') {
            self.sc.quoted(encoding, first)
        } else {
            self.sc.text(encoding, first)
        }
        .map_err(Stop::Fault)?;
        let shown = self.decode(&bytes);
        self.show(&shown, self.options.typing).await?;
        if self.text.open_line.is_none() {
            self.text.fresh = false;
        }
        Ok(())
    }
    /// A number with leading spaces. Length zero takes what it needs.
    pub(crate) async fn show_number(&mut self, length: i32, value: i32) -> R {
        let text = match length {
            0 => value.to_string(),
            n => {
                let all = format!("{value:>8}");
                all[8 - n.clamp(0, 8) as usize..].to_owned()
            }
        };
        self.show_text(text.as_bytes()).await
    }

    // The text window.

    fn window_at(&mut self, index: usize) -> &mut Window {
        &mut self.text_w[index.clamp(1, 10) - 1]
    }
    pub(crate) fn clear_text(&mut self, erase: bool) {
        let w = &self.text_w[self.text.window.clamp(1, 10) - 1];
        let (area, frame) = (w.area, w.frame);
        let s = self.text_style;
        if erase && frame && self.scr.fade != 0 {
            self.scr.window(area.grow(8), true, s.frame, s.back);
        } else if erase {
            self.scr.side_mut(Side::Front).fill(area, s.back);
        }
        self.text.move_to(area.sx, area.sy + 2);
    }
    /// True when the window is full.
    pub(crate) fn new_line(&mut self) -> bool {
        let Style { size, space, .. } = self.text_style;
        let t = &mut self.text;
        t.x = t.left;
        t.y += size.max(t.line) + space;
        t.line = 0;
        t.y + size > self.text_w[self.text.window.clamp(1, 10) - 1].area.ey
    }
    pub(crate) async fn return_line(&mut self) -> R {
        if self.new_line() {
            self.wait_page().await?;
        }
        Ok(())
    }
    /// Wait for a key, then empty the text window.
    pub(crate) async fn wait_page(&mut self) -> R {
        if self.text.show_push && !self.skipping() {
            let area = self.text_w[self.text.window.clamp(1, 10) - 1].area;
            let (push, color) = (self.text.push, self.text_style.color);
            let (x, y) = (area.ex - 16, area.ey - 16);
            self.scr.bitmap(Side::Front, &push, x, y, 16, color);
        }
        self.take_wheel();
        while !self.skipping() && self.key() == 0 && self.take_wheel() >= 0 {
            self.frame().await;
        }
        self.sleep(30).await;
        if !self.skipping() {
            self.release(0x1f).await;
        }
        self.clear_text(true);
        self.text.fresh = true;
        Ok(())
    }
    pub(crate) fn open_text(&mut self, index: usize, erase: bool) {
        let s = self.text_style;
        let game = self.game;
        let outer = self.window_at(index).outer();
        let under = self.scr.front.part(outer);
        let w = self.window_at(index);
        if game == Game::ProgCd && !erase {
            (w.under, w.held) = (None, None);
        }
        if w.save {
            w.under = Some(under);
        }
        let (area, frame) = (w.area, w.frame);
        let held = w.held.clone().filter(|_| w.save);
        if erase {
            self.scr.window(outer, frame, s.frame, s.back);
        } else if let Some(held) = held {
            self.scr.restore(&held);
        }
        self.text.move_to(area.sx, area.sy + s.space);
        self.text.window = index;
    }
    pub(crate) fn close_text(&mut self, index: usize) {
        let outer = self.window_at(index).outer();
        let held = self.scr.front.part(outer);
        let w = self.window_at(index);
        let area = w.area;
        if w.save {
            w.held = Some(held);
            if let Some(under) = w.under.clone() {
                self.scr.restore(&under);
            }
        }
        if self.text.window == index {
            self.text.move_to(area.sx, area.sy + self.text_style.space);
        }
    }
    pub(crate) fn draw_box(&mut self, index: i32) {
        let to = self.scr.to();
        match index {
            0 => to.fill(Area::new(0, 0, 639, 479), 0),
            1..=20 => {
                let (color, area) = self.boxes[index as usize - 1];
                if index <= 10 {
                    to.fill(area, color);
                } else {
                    to.outline(area, color);
                }
            }
            _ => {}
        }
    }

    // Menus.

    /// `$`: open a line of the menu, or finish it.
    pub(crate) fn menu_line(&mut self) -> R {
        if let Some(line) = self.text.open_line.take() {
            self.text.lines.push(line);
            return Ok(());
        }
        if self.text.items.is_empty() {
            self.text.lines.clear();
        }
        let at = self.address()?;
        self.text.items.push(Item {
            at,
            verb: 0,
            object: 0,
        });
        self.text.open_line = Some(String::new());
        if self.game == Game::GakuenSenki {
            self.text.menu = 2;
        }
        Ok(())
    }
    pub(crate) async fn open_menu(&mut self) -> R {
        if self.text.items.is_empty() {
            self.sc.jump(self.sc.default_address());
            return Ok(());
        }
        if self.game.is_dps() && !self.text.fresh {
            self.wait_page().await?;
        }
        let choice = self.choose().await?;
        if let Some(item) = choice.and_then(|i| self.text.items.get(i)) {
            self.sc.jump(item.at);
        }
        self.text.items.clear();
        Ok(())
    }
    pub(crate) fn add_verb(&mut self, conditional: bool) -> R {
        let shown = !conditional || self.value()? != 0;
        let (verb, object) = (self.byte()?, self.byte()?);
        let at = self.address()?;
        if shown {
            self.text.items.push(Item { at, verb, object });
        }
        self.text.verbs = true;
        Ok(())
    }

    /// Longest menu of names before it is split into pages.
    fn page_length(&self) -> usize {
        match self.game {
            _ if self.title.version != 1 => usize::MAX,
            Game::Intruder => 6,
            Game::GakuenSenki => {
                let area = self.menu_w[self.text.menu.clamp(1, 10) - 1].area;
                ((area.ey - area.sy) / (self.menu_style.size + 4)).max(3) as usize
            }
            _ => 11,
        }
    }
    /// Choose among names, with fixed lines after them. A number is that of
    /// the name, `Err` that of the fixed line.
    async fn choose_name(
        &mut self,
        names: &[(usize, String)],
        fixed: &[String],
    ) -> R<Option<Result<usize, usize>>> {
        let room = self.page_length().saturating_sub(fixed.len());
        let paged = names.len() > room;
        let step = if paged { room.max(2) - 1 } else { names.len() };
        let mut from = 0;
        loop {
            let page = &names[from.min(names.len())..(from + step).min(names.len())];
            let mut lines: Vec<String> = page.iter().map(|n| n.1.clone()).collect();
            lines.extend_from_slice(fixed);
            if paged {
                let more = self.options.words.next_page.clone();
                lines.push(self.form(&more));
            }
            self.text.lines = lines;
            let Some(i) = self.choose().await? else {
                return Ok(None);
            };
            if let Some(name) = page.get(i) {
                return Ok(Some(Ok(name.0)));
            }
            if i < page.len() + fixed.len() {
                return Ok(Some(Err(i - page.len())));
            }
            from += step;
            if from >= names.len() {
                from = 0;
            }
        }
    }
    fn form(&self, text: &str) -> String {
        let form = if self.text.half_width { half } else { full };
        text.chars().map(form).collect()
    }
    fn named(names: &[String], i: usize) -> String {
        names.get(i).cloned().unwrap_or_default()
    }
    /// The verbs were listed: ask for one, then for its object.
    pub(crate) async fn open_verbs(&mut self) -> R {
        self.text.verbs = false;
        if self.game == Game::GakuenSenki {
            self.text.menu = 1;
        }
        let items = std::mem::take(&mut self.text.items);
        let mut verbs: Vec<u8> = items.iter().map(|i| i.verb).collect();
        verbs.sort_unstable();
        verbs.dedup();
        let names: Vec<_> = verbs
            .iter()
            .map(|&v| {
                let name = Self::named(&self.text.verb_names, v.into());
                (usize::from(v), name)
            })
            .collect();
        let verb = self.choose_name(&names, &[]).await?;
        let Some(Ok(verb)) = verb else {
            self.sc.jump(self.sc.default_address());
            return Ok(());
        };
        // The last address of an object counts.
        let mut objects = std::collections::BTreeMap::new();
        for i in items.iter().filter(|i| usize::from(i.verb) == verb) {
            objects.insert(usize::from(i.object), i.at);
        }
        let alone = objects.get(&0).copied();
        if let Some(at) = alone.filter(|_| self.title.version != 1 || objects.len() == 1) {
            self.sc.jump(at);
            return Ok(());
        }
        objects.remove(&0);
        let names: Vec<_> = objects
            .keys()
            .map(|&o| (o, Self::named(&self.text.object_names, o)))
            .collect();
        let back = self.form(&self.options.words.back.clone());
        let at = match self.choose_name(&names, &[back]).await? {
            Some(Ok(o)) => objects[&o],
            _ => self.sc.default_address(),
        };
        self.sc.jump(at);
        Ok(())
    }

    fn menu_area(&self) -> Area {
        let a = self.menu_w[self.text.menu.clamp(1, 10) - 1].area;
        if self.text.fixed_menu {
            return a;
        }
        let s = self.menu_style;
        let ey = a.sy + self.text.lines.len() as i32 * (s.size + s.space) - 1;
        Area { ey, ..a }
    }
    async fn draw_menu(&mut self, area: Area, marked: usize) {
        let s = self.menu_style;
        let target = std::mem::replace(&mut self.scr.target, Side::Front);
        self.scr.front.fill(area, s.back);
        let mut y = area.sy + 2;
        for line in self.text.lines.clone() {
            self.draw_line(area.sx + 2, y, &line, s.size, s.color).await;
            y += s.size + s.space;
        }
        self.scr.target = target;
        let row = s.size + 4;
        let sy = area.sy + row * marked as i32;
        let mark = Area {
            sy,
            ey: sy + row - 1,
            ..area
        };
        self.scr.side_mut(Side::Front).outline(mark, s.frame);
    }
    /// Let the player choose a line of the menu.
    async fn choose(&mut self) -> R<Option<usize>> {
        let count = self.text.lines.len();
        if count == 0 {
            return Ok(None);
        }
        let area = self.menu_area();
        let s = self.menu_style;
        let index = self.text.menu.clamp(1, 10) - 1;
        let w = &self.menu_w[index];
        let outer = Window {
            area,
            ..Window::new(area, w.frame, w.save)
        }
        .outer();
        let (save, frame) = (w.save, w.frame);
        if save {
            self.menu_w[index].under = Some(self.scr.front.part(outer));
        }
        self.scr.window(outer, frame, s.frame, s.back);
        self.draw_menu(area, 0).await;
        let row = s.size + 4;
        let (mut x, mut y) = (area.ex - 16, area.sy + 10);
        self.move_pointer(x, y);
        // Without this a click that ended the text would choose.
        self.sleep(400).await;
        self.release(0xff).await;
        let (mut at, mut on_line) = (0, true);
        let choice = loop {
            let k = loop {
                let (px, py) = self.pointer();
                if (px - x).pow(2) + (py - y).pow(2) > 10 {
                    (x, y) = (px, py);
                    break 0;
                }
                let k = self.key();
                if k != 0 {
                    self.sleep(100).await;
                    self.release(0xff).await;
                    break k;
                }
                self.frame().await;
            };
            let before = at;
            match k {
                0 => {
                    let line = (y - area.sy).div_euclid(row);
                    on_line = (area.sx..=area.ex).contains(&x) && (0..count as i32).contains(&line);
                    if on_line {
                        at = line as usize;
                    }
                }
                key::UP => at = (at + count - 1) % count,
                key::DOWN => at = (at + 1) % count,
                key::LEFT => at = 0,
                key::RIGHT => at = count - 1,
                key::ENTER if on_line => break Some(at),
                key::CANCEL => break None,
                _ => continue,
            }
            on_line |= k != 0;
            if at != before {
                self.draw_menu(area, at).await;
            }
        };
        if let Some(under) = self.menu_w[index].under.take().filter(|_| save) {
            self.scr.restore(&under);
        }
        if self.text.clear_after_menu {
            self.clear_text(true);
        }
        Ok(choice)
    }

    // Typing.

    /// Let the player change the current string. Up to `max` characters.
    pub(crate) async fn type_string(&mut self, index: i32, max: i32) -> R {
        let Some(slot) = usize::try_from(index - 1).ok().filter(|&i| i < 10) else {
            return Ok(());
        };
        const SIZE: i32 = 16;
        let max = max.clamp(1, 32) as usize;
        let encoding = self.options.encoding;
        let old = self.codecs.decode_text(encoding, &self.strings[slot]);
        let mut text: Vec<char> = old.chars().take(max).collect();
        let box_w = (SIZE * (max as i32 + 1) + 16).max(160);
        let area = Area::sized((640 - box_w) / 2, 180, box_w, SIZE + 20);
        let outer = area.grow(8);
        let under = self.scr.front.part(outer);
        let s = self.menu_style;
        self.release(0xff).await;
        {
            let mut io = self.io.borrow_mut();
            io.typed.clear();
            io.text_field = Some([area.sx, area.sy, box_w, SIZE + 20]);
        }
        let (mut changed, mut held) = (true, true);
        let done = loop {
            if std::mem::take(&mut changed) {
                let target = std::mem::replace(&mut self.scr.target, Side::Front);
                self.scr.window(outer, true, s.frame, s.back);
                let line: String = text.iter().collect();
                let (x, y) = (area.sx + 8, area.sy + 10);
                let end = self.draw_line(x, y, &line, SIZE, s.color).await;
                let caret = Area::sized(end + 1, y, 2, SIZE);
                self.scr.side_mut(Side::Front).fill(caret, s.color);
                self.scr.target = target;
            }
            self.frame().await;
            let (typed, composing, keys) = {
                let mut io = self.io.borrow_mut();
                let codes = [vk::RETURN, vk::ESCAPE, vk::BACKSPACE];
                let keys = codes.map(|c| io.keys.0[c]);
                (std::mem::take(&mut io.typed), io.composing, keys)
            };
            for c in typed.chars().filter(|c| !c.is_control()) {
                if text.len() < max {
                    text.push(c);
                    changed = true;
                }
            }
            let any = keys.contains(&true);
            if composing || std::mem::replace(&mut held, any) && any {
                continue;
            }
            match keys {
                // An empty name is not taken.
                [true, ..] if !text.is_empty() => break true,
                [_, true, _] => break false,
                [_, _, true] => {
                    text.pop();
                    changed = true;
                }
                _ => {}
            }
        };
        self.io.borrow_mut().text_field = None;
        if done {
            let line: String = text.iter().collect();
            self.strings[slot] = self.codecs.encode_text(encoding, &line);
        }
        self.scr.restore(&under);
        self.release(0xff).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_change_their_width() {
        let wide: String = "Az 1~!｢ｶﾞﾝ".chars().map(full).collect();
        assert_eq!(wide, "Ａｚ\u{3000}１～！「か゛ん");
        let narrow: String = "Ａ１！　かｶ\u{ff5e}".chars().map(half).collect();
        assert_eq!(narrow, "A1! かか\u{ff5e}");
        assert_eq!(KANA.chars().count(), 63);
    }
}
