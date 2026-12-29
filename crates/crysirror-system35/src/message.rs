//! Message windows, choices, and the commands that configure them.

use crate::engine::{Engine, Quirk, R};
use crate::input::{CANCELABLE, RETURN, SPACE};
use crate::raster::{Rect, Region};
use crate::vars::{Slot, advance};

const WINDOWS: usize = 128;
const MAX_CHOICES: usize = 20;
const CHOICE_BYTES: usize = 100;

#[derive(Clone, Default)]
pub(crate) struct Window {
    pub area: Rect,
    pub keep: bool,
    under: Option<Region>,
}

/// Capture of message text into string variables.
pub(crate) struct Capture {
    pub on: bool,
    pub show: bool,
    pub first: usize,
    pub current: usize,
    pub on_line: i32,
    pub on_page: i32,
}

pub(crate) struct Message {
    pub size: i32,
    pub color: i32,
    pub frame_color: i32,
    pub back_color: i32,
    pub prompt_color: i32,
    pub opacity: i32,
    pub line_gap: i32,
    pub capture: Capture,
    pub window: usize,
    pub windows: Vec<Window>,
    frame: i32,
    x: i32,
    y: i32,
    full: bool,
    /// Half-width handling: 0 widens, 1 narrows, 2 keeps.
    pub width_mode: i32,
    pub shown: bool,
    /// The sprite module takes the text instead of the window.
    pub redirect: bool,
    pub wait_on: bool,
    pub wait_cancelled: bool,
    pub wait_time: i32,
    pub wait_cancel: bool,
}

impl Default for Message {
    fn default() -> Self {
        let mut windows = vec![
            Window {
                area: Rect::new(100, 300, 400, 90),
                ..Default::default()
            };
            WINDOWS
        ];
        windows[1].keep = true;
        Self {
            size: 16,
            color: 255,
            frame_color: 255,
            back_color: 0,
            prompt_color: 255,
            opacity: 255,
            line_gap: 2,
            capture: Capture {
                on: false,
                show: true,
                first: 1,
                current: 1,
                on_line: 0,
                on_page: 0,
            },
            window: 1,
            windows,
            frame: 0,
            x: 0,
            y: 0,
            full: false,
            width_mode: 0,
            shown: true,
            redirect: false,
            wait_on: false,
            wait_cancelled: false,
            wait_time: 0,
            wait_cancel: false,
        }
    }
}

impl Message {
    pub fn area(&self) -> Rect {
        self.windows[self.window].area
    }
    pub fn location(&self) -> (i32, i32) {
        (self.x, self.y)
    }
    pub fn set_location(&mut self, x: i32, y: i32) {
        (self.x, self.y) = (x, y);
        self.full = false;
    }
}

pub(crate) struct Element {
    pub text: Vec<u8>,
    pub target: usize,
}

pub(crate) struct Choice {
    pub frame: i32,
    pub frame_dots: i32,
    pub size: i32,
    pub color: i32,
    pub frame_color: i32,
    pub back_color: i32,
    pub selected_color: i32,
    pub opacity: i32,
    pub enclose: i32,
    pub clears_message: bool,
    pub fit_width: bool,
    pub fit_height: bool,
    pub window: usize,
    pub windows: Vec<Window>,
    pub adding: bool,
    pub elements: Vec<Element>,
    pub longest: i32,
    pub on_select: (usize, usize),
    pub on_cancel: (usize, usize),
    pub on_open: (usize, usize),
    pub preset: i32,
    pub last: i32,
}

impl Default for Choice {
    fn default() -> Self {
        let mut windows = vec![
            Window {
                area: Rect::new(450, 100, 150, 100),
                ..Default::default()
            };
            WINDOWS
        ];
        windows[1].keep = true;
        Self {
            frame: 0,
            frame_dots: 0,
            size: 16,
            color: 255,
            frame_color: 255,
            back_color: 0,
            selected_color: 0,
            opacity: 255,
            enclose: 0,
            clears_message: true,
            fit_width: false,
            fit_height: true,
            window: 1,
            windows,
            adding: false,
            elements: Vec::new(),
            longest: 0,
            on_select: (0, 0),
            on_cancel: (0, 0),
            on_open: (0, 0),
            preset: 1,
            last: 0,
        }
    }
}

impl Choice {
    pub fn clear(&mut self) {
        self.adding = false;
        self.elements.clear();
        self.longest = 0;
    }
}

fn grow(r: Rect, by: i32) -> Rect {
    Rect::new(r.x - by, r.y - by, r.w + 2 * by, r.h + 2 * by)
}

impl Engine {
    pub(crate) fn restore_text_color(&mut self, kind: u8, color: u8) {
        if kind == 0 {
            self.msg.color = color.into()
        } else {
            self.sel.color = color.into()
        }
    }
    pub(crate) fn restore_text_size(&mut self, kind: u8, size: i32) {
        if kind == 0 {
            self.msg.size = size
        } else {
            self.sel.size = size
        }
    }

    /// Text from the script: into the open choice, or onto the window.
    pub(crate) async fn add_text(&mut self, text: &[u8]) -> R {
        let text = match self.msg.width_mode {
            0 => crate::width::widen(text, self.v.encoding),
            1 => crate::width::narrow(text, self.v.encoding),
            2 => text.to_vec(),
            _ => return Ok(()),
        };
        if self.sel.adding {
            if let Some(e) = self.sel.elements.last_mut() {
                let room = CHOICE_BYTES.saturating_sub(e.text.len());
                let n = text.len().min(room);
                e.text.extend_from_slice(&text[..n]);
            }
            return Ok(());
        }
        if self.msg.shown {
            self.put_message(&text).await?;
        }
        if self.msg.redirect {
            self.sact_message(&text);
        }
        self.saw_message();
        Ok(())
    }

    async fn put_message(&mut self, text: &[u8]) -> R {
        if self.msg.full {
            self.any_key().await?;
            self.next_page(true).await?;
        }
        if self.msg.capture.on {
            self.v.append_text(self.msg.capture.current, text);
        }
        if !self.msg.capture.show {
            return Ok(());
        }
        let string = self.utf8(text);
        let (color, size) = (self.msg.color, self.msg.size);
        let (step, drawn) = self
            .draw_text(self.msg.x, self.msg.y, &string, color, size)
            .await?;
        self.msg.x += step;
        if self.msg.wait_on
            && self.msg.wait_time > 0
            && !self.msg.wait_cancelled
            && !self.is_skipping()
        {
            for x in (0..drawn.w).step_by(16) {
                self.gfx
                    .update(Rect::new(drawn.x + x, drawn.y, 16, drawn.h));
                if self.msg.wait_cancel && self.held_keys() != 0 {
                    self.msg.wait_cancelled = true;
                    self.gfx.update(drawn);
                    break;
                }
                self.sleep(i64::from(self.msg.wait_time) * 10).await?;
                self.background();
            }
        } else {
            self.gfx.update(drawn);
        }
        Ok(())
    }

    pub(crate) fn next_line(&mut self) {
        if self.msg.capture.on {
            if self.msg.capture.on_line != 1 {
                self.msg.capture.current += 1;
            }
            return;
        }
        let area = self.msg.area();
        self.msg.x = area.x;
        self.msg.y += self.msg.size + self.msg.line_gap;
        if self.msg.y + self.msg.size > area.bottom() {
            self.msg.full = true;
        }
    }

    pub(crate) async fn next_page(&mut self, clear: bool) -> R {
        let area = self.msg.area();
        if clear {
            if self.msg.opacity == 255 {
                self.gfx.fill(area, self.msg.back_color);
            } else {
                let dots = if self.msg.frame == 1 { 8 } else { 0 };
                if let Some(under) = &self.msg.windows[self.msg.window].under {
                    self.gfx.put(under, area.x - dots, area.y - dots);
                }
                self.gfx.tint(area, self.msg.back_color, self.msg.opacity);
            }
        }
        if self.msg.frame == 1 {
            self.line_frame(area, self.msg.frame_color, self.msg.back_color);
            self.gfx.update(grow(area, 8));
        } else if clear {
            self.gfx.update(area);
        }
        self.msg.x = area.x;
        self.msg.y = area.y + self.msg.line_gap;
        if std::mem::take(&mut self.msg.full) && self.msg.capture.on {
            let c = &mut self.msg.capture;
            match c.on_page {
                0 => c.current = c.first,
                1 => {
                    c.current += 1;
                    let n = c.current;
                    self.v.set_text(n, "");
                }
                2 => {
                    let n = c.current;
                    c.current += 1;
                    self.v.set_text(n, "");
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn line_frame(&mut self, r: Rect, line: i32, back: i32) {
        for (by, line_here) in [
            (8, true),
            (7, true),
            (6, true),
            (5, false),
            (4, false),
            (3, true),
            (2, false),
            (1, false),
        ] {
            self.gfx
                .frame_rect(grow(r, by), if line_here { line } else { back });
        }
    }

    async fn open_message_window(&mut self, frame: i32, keep_text: i32, mode: i32) -> R {
        self.msg.frame = frame;
        let n = self.msg.window;
        if frame == 0 || frame == 1 {
            let r = grow(self.msg.area(), if frame == 1 { 8 } else { 0 });
            if mode == 0 {
                self.msg.windows[n].under = if self.msg.windows[n].keep {
                    self.gfx.save(r)
                } else {
                    None
                };
            } else if let Some(under) = &self.msg.windows[n].under {
                self.gfx.put(under, r.x, r.y);
                self.gfx.update(r);
            }
        }
        if mode == 0 {
            self.next_page(keep_text == 0).await?;
        }
        Ok(())
    }

    pub(crate) async fn key_prompt(&mut self) -> R {
        let area = self.msg.area();
        let size = self.msg.size;
        let (x, y) = (area.right() - size, area.bottom() - size);
        let (_, r) = self
            .draw_text(x, y, "▼", self.msg.prompt_color, size)
            .await?;
        self.gfx.update(r);
        Ok(())
    }

    // Choices.

    /// The `$` command opens an element and closes it again.
    pub(crate) fn cmd_choice(&mut self) -> R {
        if std::mem::replace(&mut self.sel.adding, false) {
            if let Some(e) = self.sel.elements.last() {
                self.sel.longest = self.sel.longest.max(e.text.len() as i32 / 2);
            }
        } else {
            let target = self.addr()?;
            if self.sel.elements.len() >= MAX_CHOICES {
                return self.fault("too many choices");
            }
            self.sel.elements.push(Element {
                text: Vec::new(),
                target,
            });
            self.sel.adding = true;
        }
        Ok(())
    }

    async fn draw_choices(&mut self) -> R<(Rect, Option<Region>)> {
        let count = self.sel.elements.len() as i32;
        let win = self.sel.windows[self.sel.window].clone();
        let row = self.sel.size + 2;
        let r = Rect::new(
            win.area.x,
            win.area.y,
            4 + if self.sel.fit_width {
                self.sel.size * self.sel.longest
            } else {
                win.area.w
            },
            2 + if self.sel.fit_height {
                row * count
            } else {
                (row * count).max(win.area.h)
            },
        );
        let (saved, under) = if win.keep {
            let around = grow(r, self.sel.frame_dots);
            (around, self.gfx.save(around))
        } else {
            (r, None)
        };
        if self.sel.opacity == 255 {
            self.gfx.fill(r, self.sel.back_color);
        } else {
            self.gfx.tint(r, self.sel.back_color, self.sel.opacity);
        }
        if self.sel.frame == 1 {
            self.line_frame(r, self.sel.frame_color, self.sel.back_color);
        }
        for i in 0..self.sel.elements.len() {
            let text = self.utf8(&self.sel.elements[i].text);
            let (color, size) = (self.sel.color, self.sel.size);
            self.draw_text(r.x + 2, r.y + i as i32 * row + 2, &text, color, size)
                .await?;
        }
        self.gfx.update(saved);

        let x = r.x + r.w * 5 / 100;
        let y = match self.sel.preset {
            0 => {
                let (_, py) = self.pointer_on_surface();
                Some(if py < r.y {
                    r.y + row * 30 / 100
                } else if py > r.bottom() {
                    r.y + row * count * 30 / 100
                } else {
                    py * 30 / 100
                })
            }
            n if n < count => Some(r.y + row * n * 30 / 100),
            n if n < 1000 => Some(r.y + row * count * 30 / 100),
            _ => None,
        };
        if let Some(y) = y {
            self.move_pointer(x, y, true, true).await?;
        }
        Ok((saved, under))
    }

    async fn enclose(&mut self, r: Rect, index: usize) -> R<Option<Region>> {
        let outer = Rect::new(r.x, r.y, r.w + 2, r.h + 2);
        let under = self.gfx.save(outer);
        match self.sel.enclose {
            0 => {
                self.gfx.frame_rect(outer, self.sel.frame_color);
                self.gfx
                    .frame_rect(Rect::new(r.x + 1, r.y + 1, r.w, r.h), self.sel.frame_color);
            }
            1 => self.gfx.frame_rect(outer, 255),
            2 => {
                self.gfx.fill(outer, self.sel.color);
                let text = self.utf8(&self.sel.elements[index].text);
                self.draw_text(r.x + 2, r.y + 2, &text, self.sel.back_color, self.sel.size)
                    .await?;
            }
            _ => {}
        }
        self.gfx.update(outer);
        Ok(under)
    }
    fn unenclose(&mut self, r: Rect, under: &mut Option<Region>) {
        if let Some(u) = under.take() {
            self.gfx.put(&u, r.x, r.y);
            self.gfx.update(Rect::new(r.x, r.y, r.w + 2, r.h + 2));
        }
    }

    /// The `]` command: show the choices and wait for one.
    pub(crate) async fn cmd_select(&mut self) -> R {
        if self.misc.skip.stop_on_menu {
            self.misc.skip.active = false;
        }
        let (saved, under) = self.draw_choices().await?;
        let area = self.sel.windows[self.sel.window].area;
        let count = self.sel.elements.len();
        let row = self.sel.size + 2;
        let w = 2 + if self.sel.fit_width {
            self.sel.size * self.sel.longest
        } else {
            area.w
        };
        let rows: Vec<Rect> = (0..count)
            .map(|i| Rect::new(area.x, area.y + i as i32 * row, w, row))
            .collect();

        self.release_wait(RETURN, false).await?;
        let mut current: Option<usize> = None;
        let mut marked: Option<usize> = None;
        let mut mark = None;
        let mut before = 0;
        let mut by_keys = false;
        let mut seen = (0, 0);
        loop {
            let key = self.key_wait(25, CANCELABLE).await?;
            if key == SPACE {
                current = None;
                break;
            }
            if key == 0 && before == RETURN && current.is_some() {
                break;
            }
            before = key;
            if key & 15 != 0 {
                current = None;
                if key & 1 != 0 {
                    current = match marked {
                        Some(0) => None,
                        Some(n) => Some(n - 1),
                        None => Some(0),
                    };
                }
                if key & 2 != 0 && marked.map_or(0, |n| n + 1) < count {
                    current = Some(marked.map_or(0, |n| n + 1));
                }
                if key & 4 != 0 {
                    current = Some(0);
                }
                if key & 8 != 0 {
                    current = count.checked_sub(1);
                }
                match current {
                    Some(n) if n < count => {
                        if let Some(m) = marked {
                            self.unenclose(rows[m], &mut mark);
                        }
                        self.release_wait(key, false).await?;
                        mark = self.enclose(rows[n], n).await?;
                        marked = Some(n);
                    }
                    _ => current = marked,
                }
                by_keys = true;
                seen = self.pointer_on_surface();
                continue;
            }
            let p = self.pointer_on_surface();
            if by_keys {
                if (p.0 - seen.0).abs() <= 2 && (p.1 - seen.1).abs() <= 2 {
                    current = marked;
                    continue;
                }
                by_keys = false;
            }
            current = rows.iter().position(|r| r.contains(p.0, p.1));
            if current != marked {
                if let Some(m) = marked.take() {
                    self.unenclose(rows[m], &mut mark);
                }
                if let Some(n) = current {
                    mark = self.enclose(rows[n], n).await?;
                    marked = current;
                }
            }
        }

        let target = current.map(|n| self.sel.elements[n].target);
        self.sel.clear();
        if let Some(u) = under {
            self.gfx.put(&u, saved.x, saved.y);
            self.gfx.update(saved);
        }
        if self.sel.clears_message {
            self.next_page(true).await?;
        }
        self.sel.last = current.map_or(0, |n| n as i32 + 1);
        if let Some(at) = target {
            self.sc.index = at;
        }
        let (page, at) = if target.is_some() {
            self.sel.on_select
        } else {
            self.sel.on_cancel
        };
        if page != 0 {
            self.call_page_at(page - 1, at)?;
        }
        Ok(())
    }

    // Commands.

    fn window_no(&self, n: i32) -> Option<usize> {
        let n = n as usize;
        if n >= WINDOWS {
            self.warn("window number is out of range");
            return None;
        }
        Some(n)
    }

    pub(crate) async fn cmd_b(&mut self) -> R {
        match self.byte()? {
            0 => {
                let n = self.value()?;
                if n < 2 {
                    self.next_page(n == 0).await?;
                }
            }
            n @ (1 | 3) => {
                let [no, x, y, w, h, keep] = self.values()?;
                if let Some(no) = self.window_no(no) {
                    let list = if n == 1 {
                        &mut self.sel.windows
                    } else {
                        &mut self.msg.windows
                    };
                    list[no].area = Rect::new(x, y, w, h);
                    list[no].keep = keep != 0;
                }
            }
            2 => {
                let [no, frame, _, _, _, dots] = self.values()?;
                if let Some(no) = self.window_no(no) {
                    self.sel.window = no;
                    self.sel.frame = frame;
                    self.sel.frame_dots = match frame {
                        0 => 0,
                        1 => 8,
                        _ => dots,
                    };
                }
            }
            4 => {
                let [no, frame, _, _, keep_text, mode] = self.values()?;
                if let Some(no) = self.window_no(no) {
                    self.msg.window = no;
                    self.open_message_window(frame, keep_text, mode).await?;
                }
            }
            10 => {
                let [x, y] = self.vars()?;
                let at = self.msg.location();
                self.put(x, at.0);
                self.put(y, at.1);
            }
            11 => {
                let [s, m] = self.vars()?;
                self.put(s, self.sel.window as i32);
                self.put(m, self.msg.window as i32);
            }
            12 => {
                let v = self.var()?;
                self.put(v, self.sel.elements.len() as i32);
            }
            13 => {
                let v = self.var()?;
                self.put(v, self.sel.longest);
            }
            14 => {
                let v = self.var()?;
                let n = self
                    .sel
                    .elements
                    .iter()
                    .map(|e| e.text.len())
                    .max()
                    .unwrap_or(0);
                self.put(v, n as i32);
            }
            n @ (21..=24 | 31..=34) => {
                let no = self.value()?;
                let [a, b] = self.vars()?;
                let list_no = if n > 30 {
                    self.window_no(no)
                } else {
                    Some(usize::MAX)
                };
                let Some(mut at) = list_no else { return Ok(()) };
                let of_choice = matches!(n % 10, 1 | 2);
                if at == usize::MAX {
                    at = if of_choice {
                        self.sel.window
                    } else {
                        self.msg.window
                    };
                }
                let r = if of_choice {
                    self.sel.windows[at].area
                } else {
                    self.msg.windows[at].area
                };
                let (p, q) = if n % 2 == 1 { (r.x, r.y) } else { (r.w, r.h) };
                self.put(a, p);
                self.put(b, q);
            }
            n => return self.fault(format!("unknown command B{n}")),
        }
        Ok(())
    }

    pub(crate) fn cmd_mg(&mut self) -> R {
        let n = self.byte()?;
        if matches!(n, 5 | 7) {
            let v = self.var()?;
            let current = self.msg.capture.current;
            let value = if n == 5 {
                current
            } else {
                self.v.text_len(current)
            };
            self.put(v, value as i32);
            return Ok(());
        }
        let p = self.value()?;
        let c = &mut self.msg.capture;
        match n {
            0 => c.on = p == 1,
            1 => c.first = p as usize,
            2 => c.on_line = p,
            3 => c.on_page = p,
            4 => {
                c.current = c.first + p as usize;
                let n = c.current;
                self.v.set_text(n, "");
            }
            6 => match p {
                0 => c.current = c.current.saturating_sub(1),
                1 => c.current += 1,
                _ => {}
            },
            100 => c.show = p == 1,
            _ => self.warn(format!("MG {n} is unknown")),
        }
        Ok(())
    }

    /// MP: a string cut or padded to a number of characters.
    pub(crate) async fn cmd_mp(&mut self) -> R {
        let [no, chars] = self.values()?;
        let blank = self.native("\u{3000}");
        let mut text = self.v.text(no as usize).to_vec();
        let mut pad = chars as usize;
        if !matches!(self.quirk, Quirk::Rance3Eng | Quirk::Rance4Eng) {
            text.truncate(advance(&text, chars as usize, self.v.encoding));
            pad -= self.v.count_chars(&text);
        }
        for _ in 0..pad.min(1024) {
            text.extend_from_slice(&blank);
        }
        self.add_text(&text).await
    }

    pub(crate) fn cmd_f1_string(&mut self) -> R {
        let [no, skip] = self.values()?;
        for _ in 0..skip {
            self.table_string();
        }
        let s = self.table_string();
        self.v.set_text(no as usize, s);
        Ok(())
    }
    pub(crate) fn table_string(&mut self) -> Vec<u8> {
        let rest = self.sc.table_rest();
        let n = rest.iter().position(|&c| c == 0).unwrap_or(rest.len());
        let s = rest[..n].to_vec();
        self.sc.table_move(n + 1);
        s
    }
    pub(crate) fn table_words(&mut self, to: Slot, count: i32, advance: bool) {
        let rest = self.sc.table_rest();
        let words: Vec<u16> = rest
            .chunks_exact(2)
            .take(count.max(0) as usize)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect();
        self.v.copy_in(to, &words);
        if advance {
            self.sc.table_move(count.max(0) as usize * 2);
        }
    }
}
