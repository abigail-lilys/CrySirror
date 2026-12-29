//! The commands of the three versions.

use crysirror_system35::io::Civil;
use crysirror_system35::{R, Stop};

use crate::engine::Engine;
use crate::screen::{Area, Side};
use crate::script::{START, is_text};
use crate::title::Game;
use crate::window::Style;

fn side(back: bool) -> Side {
    if back { Side::Back } else { Side::Front }
}
/// Sizes that scripts choose by number.
fn font_size(n: i32) -> i32 {
    match n {
        2 => 24,
        3 => 32,
        4 => 48,
        5 => 64,
        _ => 16,
    }
}

impl Engine {
    /// Run one command.
    pub(crate) async fn execute(&mut self) -> R {
        let at_start = self.sc.page == 0 && self.sc.at == START;
        if self.title.version == 1 && at_start {
            self.opening().await?;
        }
        let command = self.sc.command().map_err(Stop::Fault)?;
        self.io.borrow_mut().report.commands += 1;
        if self.text.verbs && !matches!(command, b'[' | b':') {
            self.sc.at -= 1;
            return self.open_verbs().await;
        }
        match command {
            b'!' => {
                let v = self.sc.target().map_err(Stop::Fault)?;
                self.var[v] = self.value()? as u16;
            }
            b'{' => {
                let yes = self.value()? != 0;
                if self.title.version == 3 {
                    let end = self.address()?;
                    if !yes {
                        self.sc.jump(end);
                    }
                } else if !yes {
                    let left = self.sc.leave_block(self.title, self.options.encoding);
                    left.map_err(Stop::Fault)?;
                }
            }
            b'}' => {}
            b'@' => {
                let to = self.address()?;
                self.sc.jump(to);
            }
            b'\\' => match self.address()? {
                0 => match self.sc.take_call(false) {
                    Some(c) if c.page == self.sc.page => self.sc.jump(c.at),
                    Some(_) => return Err(self.fault("a label call returns in another page")),
                    None => self.note("a return without a label call".into()),
                },
                to => {
                    self.sc.call(false);
                    self.sc.jump(to);
                }
            },
            b'&' => {
                let page = self.value()?;
                self.go(page as usize, START)?;
            }
            b'%' => match self.value()? {
                0 => match self.sc.take_call(true) {
                    Some(c) => self.go(c.page, c.at)?,
                    None => self.note("a return without a page call".into()),
                },
                page => {
                    self.sc.call(true);
                    self.go(page as usize, START)?;
                }
            },
            b'$' => self.menu_line()?,
            b'[' => self.add_verb(false)?,
            b':' => self.add_verb(true)?,
            b']' => self.open_menu().await?,
            b'A' => self.next_page().await?,
            b'F' => self.sc.jump(START),
            b'R' => self.return_line().await?,
            b'S' => {
                let page = self.byte()?;
                self.play_music(page.into());
            }
            b'X' => {
                let i = usize::from(self.byte()?);
                if (1..=10).contains(&i) {
                    let s = self.strings[i - 1].clone();
                    self.show_text(&s).await?;
                }
            }
            b'\'' | b'"' => self.message(command).await?,
            c if is_text(c) => self.message(c).await?,
            c => self.letter(c).await?,
        }
        Ok(())
    }

    pub(crate) fn fault(&self, what: &str) -> Stop {
        Stop::Fault(format!(
            "page {} at {:#06x}: {what}",
            self.sc.page, self.sc.command_at
        ))
    }
    async fn next_page(&mut self) -> R {
        if self.game == Game::GakuenKing {
            self.field_push();
        }
        self.wait_page().await
    }

    async fn letter(&mut self, command: u8) -> R {
        use Game::*;
        match (self.game, command) {
            // Commands with operands of their own.
            (_, b'M') => return self.set_string(),
            (_, b'O') if self.title.version == 3 => return self.bits(),
            (NiseNaguri | GakuenKing, _) => {
                if self.field_command(command).await? {
                    return Ok(());
                }
            }
            _ => {}
        }
        let a = self.numbers(command)?;
        if self.title.version == 1 && self.own_command(command, &a).await? {
            return Ok(());
        }
        match (self.title.version, command) {
            (_, b'Y') => match self.title.version {
                1 => self.y1(a[0], a[1]).await?,
                2 => self.y2(a[0], a[1]).await?,
                _ => self.y3(a[0], a[1]).await?,
            },
            (_, b'G') => self.picture(a[0]).await,
            (_, b'U') => {
                // One colour of these two titles was moved.
                let moved = self.game.is_rance4x() && a[1] == 28;
                self.show_picture(a[0], if moved { 12 } else { a[1] });
            }
            (3, b'L') => self.load_command(a[0])?,
            (3, b'Q') if a[0] == 0 => self.save_strings(),
            (_, b'L') => {
                if (1..=26).contains(&a[0]) && self.load(a[0])? && self.title.version == 2 {
                    self.set_rnd(0);
                }
            }
            (v, b'Q') => {
                if (1..=26).contains(&a[0]) {
                    self.save(a[0]);
                    if v > 1 {
                        self.set_rnd(1);
                    }
                }
            }
            (_, b'H') => self.show_number(a[0], a[1]).await?,
            (1 | 2, b'P') => {
                if !matches!(self.game, Yakata2 | DalkHint | Rance3Hint) {
                    self.text_style.color = (a[0] & 7) as u8 + 16;
                }
            }
            (2, b'K') => self.return_line().await?,
            (2, b'B') if !matches!(self.game, Rance4 | Rance4Opt) => self.windows_2(&a),
            (2, b'W') if !matches!(self.game, Rance4 | Rance4Opt) => {
                self.scr.mesh(a[0], a[1], a[2] - a[0], a[3] - a[1]);
            }
            (3, b'P') if self.game == Toushin2 => self.text_style.color = a[0] as u8,
            (3, b'B' | b'I' | b'N' | b'T' | b'Z') if self.game == Toushin2 => {
                self.missing(&format!("{}", command as char));
            }
            (3, b'B') => {
                let ayumi = matches!(self.game, AyumiCd | AyumiLive256 | AyumiLiveFull);
                let mut p = [a[2], a[3], a[4], a[5], a[6]];
                if ayumi && a[0] == 1 {
                    p[4] = 1;
                }
                self.windows(a[0], a[1], p);
            }
            (3, b'E') => {
                let (x, ex) = if self.columns {
                    (a[2] * 8, a[4] * 8 - 1)
                } else {
                    (a[2], a[4])
                };
                match a[0] {
                    i @ 1..=20 => {
                        self.boxes[i as usize - 1] = (a[1] as u8, Area::new(x, a[3], ex, a[5]));
                    }
                    i => self.note(format!("box {i} does not exist")),
                }
            }
            (3, b'I') => {
                let sx = self.column(a[0]);
                let ex = match self.game {
                    Ningyo if !self.columns => (a[2] & !7) + 7,
                    _ => self.column(a[2]) - 1,
                };
                let dx = self.column(a[4]);
                let (from, to) = (self.scr.source, self.scr.target);
                self.scr
                    .copy(from, to, Area::new(sx, a[1], ex, a[3]), dx, a[5], None);
            }
            (3, b'J') => self.place = Some((self.column(a[0]), a[1])),
            (3, b'K') => self.key_command(a[0]).await?,
            (3, b'T') => (self.text.x, self.text.y) = (self.column(a[0]), a[1]),
            (3, b'P') => {
                self.scr
                    .set_color(a[0] as u8, [a[1] as u8, a[2] as u8, a[3] as u8]);
            }
            (3, b'V') => self.keep_variables(a[0], a[1]),
            (3, b'W') => self.scr.paint(a[0], a[1], a[2] as u8),
            (3, b'Z') => self.colors(a[0], a[1]),
            // Known by their operands alone.
            _ => self.missing(&(command as char).to_string()),
        }
        Ok(())
    }

    pub(crate) fn column(&self, x: i32) -> i32 {
        if self.columns { x * 8 } else { x & !7 }
    }
    async fn picture(&mut self, mut no: i32) {
        use Game::*;
        if matches!(self.game, SdpsTono | SdpsKaizoku) && (20..=100).contains(&no) {
            no -= 1;
        }
        self.show_picture(no, -1);
        if matches!((self.game, no), (DalkHint, 3) | (Rance3Hint, 25)) {
            self.sleep(2000).await;
        }
    }

    fn windows_2(&mut self, a: &[i32; 30]) {
        use Game::*;
        let mut p = [a[2], a[3], a[4], a[5], a[6]];
        let ayumi = self.game.is_ayumi_fd();
        if ayumi || self.game == Drstop {
            match a[0] {
                1 => p[4] = 1,
                2 => p[0] = 1,
                4 => {
                    p[0] = 1;
                    if ayumi {
                        p[4] = 0;
                    }
                }
                _ => {}
            }
        }
        self.windows(a[0], a[1], p);
    }
    fn windows(&mut self, what: i32, index: i32, p: [i32; 5]) {
        if !(1..=10).contains(&index) {
            return self.note(format!("window {index} does not exist"));
        }
        let i = index as usize;
        let (sx, ex) = (self.column(p[0]), self.column(p[2]) - 1);
        let area = Area::new(sx, p[1], ex, p[3]);
        let old = match what {
            1 => &mut self.menu_w[i - 1],
            3 => &mut self.text_w[i - 1],
            2 => {
                self.menu_w[i - 1].frame = p[0] != 0;
                self.text.menu = i;
                return;
            }
            4 if p[4] == 0 => {
                self.text_w[i - 1].frame = p[0] != 0;
                return self.open_text(i, p[3] == 0);
            }
            4 => return self.close_text(i),
            _ => return self.missing(&format!("B {what}")),
        };
        *old = crate::window::Window::new(area, old.frame, p[4] != 0);
    }

    // Variables and strings.

    fn set_string(&mut self) -> R {
        let s = self.sc.string(self.options.encoding);
        let s = s.map_err(Stop::Fault)?;
        if let i @ 1..=10 = self.string_index {
            self.strings[i as usize - 1] = s;
            return Ok(());
        }
        if self.title.version < 3 {
            return Ok(());
        }
        let name = self.codecs.decode_text(self.options.encoding, &s);
        match self.string_index {
            31 => self.sc.switch(&name),
            32 => self.pictures = name,
            33 => self.audio.music = name,
            _ => {}
        }
        Ok(())
    }
    /// `O`: take a number apart into sixteen variables, or put it together.
    fn bits(&mut self) -> R {
        const FIRST: usize = 41;
        if self.value()? == 0 {
            let v = self.value()?;
            for i in 0..16 {
                self.var[FIRST + i] = (v >> i & 1) as u16;
            }
        } else {
            let to = self.sc.reference().map_err(Stop::Fault)?;
            self.var[to] = (0..16).fold(0, |v, i| v | u16::from(self.var[FIRST + i] != 0) << i);
        }
        Ok(())
    }
    fn keep_variables(&mut self, what: i32, slot: i32) {
        let Some(i) = usize::try_from(slot - 1).ok().filter(|&i| i < 30) else {
            return self.note(format!("variable set {slot} does not exist"));
        };
        if what == 0 {
            self.var[21..41].copy_from_slice(&self.var_stack[i]);
            self.strings = self.string_stack[i].clone();
        } else {
            self.var_stack[i].copy_from_slice(&self.var[21..41]);
            self.string_stack[i] = self.strings.clone();
        }
    }
    fn clear_variables(&mut self, group: i32) {
        match group {
            0 => self.var[1..=20].fill(0),
            1 => self.var[21..=40].fill(0),
            2 => self.var[41..=56].fill(0),
            _ => {}
        }
    }
    fn colors(&mut self, what: i32, v: i32) {
        let c = v as u8;
        match what {
            0 => self.scr.bank = Some(c & 15),
            1 => self.text_style.color = c,
            2 => self.menu_style.color = c,
            3 => self.menu_style.frame = c,
            4 => self.menu_style.back = c,
            5 => self.text_style.frame = c,
            6 => self.text_style.back = c,
            101..=199 => self.audio.tracks[what as usize - 100] = v,
            _ => self.missing(&format!("Z {what}")),
        }
    }
    /// Zero for a range of zero, else from one on.
    fn dice(&mut self, range: i32) {
        // The older two versions also refuse a range of one.
        let none = range == 0 || range == 1 && self.title.version < 3;
        let v = if none { 0 } else { self.random(range) };
        self.set_rnd(v);
    }
    /// A string filled up with spaces.
    async fn show_padded(&mut self, length: i32, index: i32) -> R {
        if (1..=10).contains(&index) {
            let mut s = self.strings[index as usize - 1].clone();
            let more = (length as usize).saturating_sub(self.characters(&s));
            s.extend(std::iter::repeat_n(b' ', more));
            self.show_text(&s).await?;
        }
        Ok(())
    }
    /// `Y 255`.
    async fn quit(&mut self, how: i32) -> R {
        if how == 1 {
            return self.halt().await;
        }
        Err(Stop::Quit)
    }

    // The many functions of `Y`.

    pub(crate) async fn y1(&mut self, what: i32, p: i32) -> R {
        match what {
            0 => self.clear_text(true),
            1 => self.show_text(p.to_string().as_bytes()).await?,
            2 => self.var[..=16].fill(0),
            3 => self.sleep(Self::ticks(p)).await,
            4 => self.dice(p),
            240 => self.text.half_width = p == 1,
            253 => return Err(Stop::Quit),
            254 => self.set_rnd(0),
            255 => return self.halt().await,
            _ => self.missing(&format!("Y {what}")),
        }
        Ok(())
    }

    /// What System 2 and 3 have in common. False when it is none of it.
    async fn y(&mut self, what: i32, p: i32) -> R<bool> {
        match what {
            1 => self.clear_text(p == 0),
            2 => self.clear_variables(p),
            4 => self.dice(p),
            7 => self.draw_box(p),
            8 => self.string_index = p,
            10 => self.keep_colors.push(p),
            25 => self.menu_style.size = font_size(p),
            26 => self.text_style.size = font_size(p),
            40 | 42 => self.fade_in(Self::ticks(p * 16)).await,
            41 | 43 => self.fade_out(Self::ticks(p * 16), what == 43).await,
            221..=229 => self.show_padded(what - 220, p).await?,
            240 => self.text.half_width = p == 1,
            255 => return self.quit(p).await.map(|()| true),
            _ => return Ok(false),
        }
        Ok(true)
    }
    async fn y2(&mut self, what: i32, p: i32) -> R {
        match what {
            3 => self.sleep(Self::ticks(p)).await,
            7 if self.game == Game::SdpsMaria => {}
            14 => self.set_rnd(1),
            27 => self.type_string(p, 8).await?,
            252 => self.set_rnd(8),
            253 => {
                while self.key() == 0 {
                    self.frame().await;
                }
                self.sleep(100).await;
                self.release(0x1f).await;
            }
            254 => self.set_rnd(0),
            _ if self.y(what, p).await? => {}
            _ => self.missing(&format!("Y {what}")),
        }
        Ok(())
    }

    pub(crate) async fn y3(&mut self, what: i32, p: i32) -> R {
        use Game::*;
        match what {
            3 => match p {
                10000 => self.keys_end_waits = false,
                10001 => self.keys_end_waits = true,
                _ => {
                    let end = self.now() + Self::ticks(p) as u64;
                    loop {
                        self.set_rnd(self.key().into());
                        let over = self.rnd() != 0 && self.keys_end_waits;
                        if over || self.now() >= end {
                            break;
                        }
                        self.frame().await;
                    }
                }
            },
            13 => self.text.letter_ms = Self::ticks((p - 1).max(0)),
            14 => {
                let has = p != 2 || self.has_disc();
                self.set_rnd(has.into());
            }
            16 => self.stop_music(),
            17 => {
                let plays = p == 0 && self.music_plays();
                self.set_rnd(plays.into());
            }
            18 => {
                let (mark, round) = self.music_mark();
                (self.var[1], self.var[2]) = (mark as u16, round as u16);
            }
            19 => self.audio.passes = p,
            27 => self.type_string(self.string_index, p).await?,
            28 => self.text_style.space = if p == 0 { 2 } else { 0 },
            30 => self.scr.source = side(p != 0),
            31 => self.scr.target = side(p != 0),
            32 => self.set_rnd(p.min(480)),
            45 => self.picture_use.show_colors = p != 0,
            46 => {
                self.picture_use = crate::engine::PictureUse {
                    draw: p & 1 != 0,
                    show_colors: p & 2 != 0,
                    read_colors: p & 4 != 0,
                }
            }
            60 => (self.scr.scroll, self.scr.dirty) = (p - 400, true),
            61 => {
                let [x, y, back] = [1, 2, 3].map(|i| i32::from(self.var[i]));
                let s = side(back != 0);
                if p != 0 {
                    let color = self.rnd() as u8;
                    self.scr.side_mut(s).set(x, y, color);
                } else {
                    self.set_rnd(self.scr.side(s).get(x, y).into());
                }
            }
            70 => match p {
                2 => {
                    let (x, y) = self.pointer();
                    (self.var[57], self.var[58]) = (x.min(639) as u16, y.clamp(0, 479) as u16);
                    self.set_rnd(self.key().into());
                    self.release(0xff).await;
                }
                3 => {
                    let [x, y] = [57, 58].map(|i| i32::from(self.var[i]));
                    self.move_pointer(x, y);
                }
                _ => {}
            },
            71 => self.mouse_step = p,
            72 => self.read_cursors(p),
            73 => self.choose_cursor(p),
            80 if p < 2 => self.set_rnd(self.sc.depth(p == 1).into()),
            81 if p < 2 => drop(self.sc.take_call(p == 1)),
            82 if p < 2 => self.sc.forget_calls(p == 1),
            100 => self.set_rnd(p),
            101 => self.audio.wave = p,
            102 => {
                if let Some(w) = self.audio.waves.get_mut(self.audio.wave as usize) {
                    *w = p;
                }
            }
            103 => {
                if let Some(&w) = self.audio.waves.get(self.audio.wave as usize) {
                    self.play_wave(w, p);
                }
            }
            104 => self.stop_wave(),
            105 => self.set_rnd(self.wave_plays().into()),
            230 => self.text.clear_after_menu = p != 0,
            231 => {
                let height = if p == 1 { self.scr.height } else { 480 };
                let colors = if self.game == Yakata3Fd { 16 } else { 256 };
                (self.var[1], self.var[2], self.var[3]) = (640, height as u16, colors);
            }
            232 => (self.scr.height, self.scr.dirty) = (if p != 0 { 480 } else { 400 }, true),
            234 => self.text.fixed_menu = p != 0,
            236 => self.set_rnd(1024),
            238 => {
                let now = self.io.borrow().civil.unwrap_or_default();
                self.set_date(now);
                self.var[7] = now.weekday + 1;
            }
            239 => {
                let name = (1..=26).contains(&p).then(|| Self::save_name(p));
                let date = name.and_then(|n| self.store.modified(&n));
                self.set_date(date.unwrap_or_default());
            }
            250 => self.set_rnd(1),
            251 => self.columns = p == 0,
            252 => self.set_rnd(if self.game == Yakata3Fd { 4 } else { 8 }),
            253 => self.text.show_push = p == 0,
            254 => {
                let known = matches!(self.game, Yakata3Cd | Yakata3Fd | Ningyo);
                self.set_rnd(known.into());
            }
            // Settings of machines and drivers that are not there.
            5 | 6 | 15 | 21..=24 | 33 | 80..=82 | 106 | 233 | 235 | 237 | 241 => {}
            _ if self.y(what, p).await? => {}
            _ => self.missing(&format!("Y {what}")),
        }
        Ok(())
    }
    fn set_date(&mut self, t: Civil) {
        let parts = [t.year, t.month, t.day, t.hour, t.minute, t.second];
        self.var[1..7].copy_from_slice(&parts);
    }

    // Keys.

    async fn key_command(&mut self, what: i32) -> R {
        if what == 6 {
            self.set_rnd(self.key().into());
            return Ok(());
        }
        if what == 3 && self.pointer_choice().await? {
            return Ok(());
        }
        let (x, y) = self.pointer();
        let key = loop {
            let k = self.key();
            if k != 0 {
                break k;
            }
            if (1..=3).contains(&what) {
                // Moving the pointer counts as an arrow key.
                let (px, py) = self.pointer();
                let (dx, dy) = (px - x, py - y);
                let step = self.mouse_step.max(1);
                let k = if dy.abs() > dx.abs() && dy.abs() >= step {
                    if dy < 0 { 1 } else { 2 }
                } else if dx.abs() > dy.abs() && dx.abs() >= step {
                    if dx < 0 { 4 } else { 8 }
                } else {
                    0
                };
                if k != 0 {
                    self.set_rnd(k);
                    return Ok(());
                }
            }
            self.frame().await;
        };
        if what != 0 && what != 4 {
            self.set_rnd(key.into());
        }
        if what != 1 {
            self.sleep(100).await;
            self.release(0xff).await;
        }
        if what == 0 {
            self.return_line().await?;
        }
        Ok(())
    }

    pub(crate) fn styles(&mut self) -> [&mut Style; 2] {
        [&mut self.menu_style, &mut self.text_style]
    }
}
