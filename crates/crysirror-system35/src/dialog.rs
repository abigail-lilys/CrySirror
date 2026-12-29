//! Small boxes for typing and for notices, drawn over the game's picture.
//!
//! The original opened a system window for these. Here they are part of the
//! frame, so every host gets the same ones.

use crate::engine::{Engine, R};
use crate::io::vk;
use crate::raster::{Image, Rect, rgb};
use crate::text::{advance_of, width_of};

const SIZE: i32 = 16;
const PAD: i32 = 8;
const PAPER: u32 = 0xfff4_f4f4;
const EDGE: u32 = 0xff40_4040;

/// Accepted characters of a field.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Accept {
    Any,
    Digits,
}

/// Look of a field that the script placed itself.
struct Inline {
    x: i32,
    y: i32,
    size: i32,
}

impl Engine {
    fn dialog_paper(&self) -> Image {
        self.gfx.screen.clone()
    }
    fn show_dialog(&mut self, image: Image) {
        self.overlay = Some(image);
        self.gfx.dirty = true;
    }
    fn close_dialog(&mut self) {
        self.overlay = None;
        self.gfx.dirty = true;
    }
    async fn write(
        &mut self,
        out: &mut Image,
        x: i32,
        y: i32,
        text: &str,
        color: [u8; 3],
        size: i32,
    ) -> R {
        if !text.is_empty() {
            let mut style = self.style(size);
            style.bold = false;
            let line = self.text_image(text, color, style).await?;
            out.blend(&line, line.bounds(), x, y, 255);
        }
        Ok(())
    }
    fn framed(out: &mut Image, r: Rect) {
        out.fill(r, EDGE);
        out.fill(Rect::new(r.x + 1, r.y + 1, r.w - 2, r.h - 2), PAPER);
    }

    async fn edit(
        &mut self,
        title: &str,
        initial: &str,
        max: usize,
        accept: Accept,
        inline: Option<Inline>,
    ) -> R<Option<String>> {
        let max = max.clamp(1, 255);
        let mut text: Vec<char> = initial.chars().take(max).collect();
        let view = self.gfx.view;
        // Let go of the key that opened the field.
        self.release_wait(-1, false).await?;
        self.io.borrow_mut().typed.clear();
        let mut held = [false; 3];
        let answer = loop {
            let string: String = text.iter().collect();
            let mut out = self.dialog_paper();
            let field = match &inline {
                Some(p) => {
                    let r = Rect::new(p.x, p.y, p.size * max as i32 + 6, p.size + 4);
                    let paper = self.gfx.palette[self.msg.back_color as u8 as usize];
                    let ink = self.gfx.palette[self.msg.color as u8 as usize];
                    out.fill(r, 0xff00_0000 | rgb(paper[0], paper[1], paper[2]));
                    self.write(&mut out, r.x + 3, r.y + 2, &string, ink, p.size)
                        .await?;
                    let caret = Rect::new(r.x + 3 + width_of(&string, p.size), r.y + 2, 2, p.size);
                    out.fill(caret, 0xff00_0000 | rgb(ink[0], ink[1], ink[2]));
                    r
                }
                None => {
                    let need = width_of(title, SIZE).max(SIZE * (max as i32).min(32)) + 4 * PAD;
                    let w = need.clamp(200, view.w.max(200));
                    let h = SIZE * 3 + PAD * 5;
                    let b = Rect::new((view.w - w) / 2, (view.h - h) / 2, w, h);
                    Self::framed(&mut out, b);
                    self.write(&mut out, b.x + PAD, b.y + PAD, title, [0; 3], SIZE)
                        .await?;
                    let r = Rect::new(b.x + PAD, b.y + SIZE + PAD * 2, b.w - 2 * PAD, SIZE + 6);
                    Self::framed(&mut out, r);
                    self.write(&mut out, r.x + 3, r.y + 3, &string, [0; 3], SIZE)
                        .await?;
                    out.fill(
                        Rect::new(r.x + 3 + width_of(&string, SIZE), r.y + 3, 1, SIZE),
                        EDGE,
                    );
                    let hint = "Enter: OK   Esc: Cancel";
                    self.write(&mut out, b.x + PAD, r.bottom() + PAD, hint, [96; 3], SIZE)
                        .await?;
                    r
                }
            };
            self.show_dialog(out);
            self.io.borrow_mut().text_field = Some([field.x, field.y, field.w, field.h]);
            self.frame().await?;
            let (typed, composing) = {
                let mut io = self.io.borrow_mut();
                (std::mem::take(&mut io.typed), io.composing)
            };
            let fresh = !typed.is_empty();
            for c in typed.chars() {
                let ok = !c.is_control() && (accept == Accept::Any || c.is_ascii_digit());
                if ok && text.len() < max {
                    text.push(c);
                }
            }
            let now =
                [vk::RETURN, vk::ESCAPE, vk::BACKSPACE].map(|k| self.is_down(k) && !composing);
            let hit = [0, 1, 2].map(|i| now[i] && !held[i]);
            held = now;
            if hit[2] {
                text.pop();
            }
            // The key that ends a composition is not an answer.
            if hit[0] && !fresh {
                break Some(text.iter().collect());
            }
            if hit[1] {
                break None;
            }
        };
        self.io.borrow_mut().text_field = None;
        self.close_dialog();
        self.release_wait(-1, false).await?;
        Ok(answer)
    }

    pub(crate) async fn ask_text(
        &mut self,
        title: &str,
        initial: &str,
        max: i32,
    ) -> R<Option<String>> {
        self.edit(title, initial, max.max(1) as usize, Accept::Any, None)
            .await
    }
    pub(crate) async fn ask_text_at(
        &mut self,
        x: i32,
        y: i32,
        size: i32,
        initial: &str,
        max: i32,
    ) -> R<Option<String>> {
        let inline = Inline {
            x: x - self.gfx.view.x,
            y: y - self.gfx.view.y,
            size: size.clamp(8, 128),
        };
        self.edit("", initial, max.max(1) as usize, Accept::Any, Some(inline))
            .await
    }
    pub(crate) async fn ask_number(
        &mut self,
        title: &str,
        initial: i32,
        low: i32,
        high: i32,
    ) -> R<Option<i32>> {
        let title = format!("{title} ({low} - {high})");
        loop {
            let Some(text) = self
                .edit(&title, &initial.to_string(), 5, Accept::Digits, None)
                .await?
            else {
                return Ok(None);
            };
            if let Some(n) = text.parse().ok().filter(|n| (low..=high).contains(n)) {
                return Ok(Some(n));
            }
        }
    }

    /// Show a notice until a key.
    pub(crate) async fn notice(&mut self, text: &str) -> R {
        let view = self.gfx.view;
        let room = (view.w - 6 * PAD).max(SIZE * 4);
        let mut lines = vec![String::new()];
        let mut x = 0;
        for c in text.chars() {
            let step = advance_of(c, SIZE);
            if c == '\n' || x + step > room {
                lines.push(String::new());
                x = 0;
            }
            if !c.is_control() {
                lines.last_mut().expect("never empty").push(c);
                x += step;
            }
        }
        let w = lines.iter().map(|l| width_of(l, SIZE)).max().unwrap_or(0) + 2 * PAD;
        let row = SIZE + 4;
        let h = lines.len() as i32 * row + 2 * PAD;
        let b = Rect::new((view.w - w) / 2, (view.h - h) / 2, w, h);
        let mut out = self.dialog_paper();
        Self::framed(&mut out, b);
        for (i, l) in lines.iter().enumerate() {
            self.write(
                &mut out,
                b.x + PAD,
                b.y + PAD + i as i32 * row,
                l,
                [0; 3],
                SIZE,
            )
            .await?;
        }
        self.show_dialog(out);
        self.release_wait(-1, false).await?;
        let key = self
            .key_wait(crate::input::FOREVER, crate::input::CANCELABLE)
            .await?;
        self.close_dialog();
        self.release_wait(key, false).await
    }
}
