//! Pages above the picture, for what a program of elf draws itself and no
//! source describes: questions, lists and a field for a name.

use crate::engine::{Engine, Key, R};
use crate::gfx::{Rect, Surface, rect};
use crate::profile::Shadow;
use crate::text::stamp_on;
use crysirror_system35::io::vk;

/// Overlays for what stays on the screen, and for a page above it.
pub(super) const LOW: usize = 0;
pub(super) const HIGH: usize = 1;

pub(super) const LIGHT: u32 = 0xffff_ffff;
pub(super) const BRIGHT: u32 = 0xffff_f078;
pub(super) const GREY: u32 = 0xffb4_becd;
pub(super) const DARK: u32 = 0xe618_2034;
pub(super) const LINE: u32 = 0xff64_b4eb;
pub(super) const CHOSEN: u32 = 0xe6b8_6080;

pub(super) fn put(
    from: &Surface,
    s: Rect,
    to: &mut Surface,
    (x, y): (i32, i32),
    mut f: impl FnMut(u32, u32) -> u32,
) {
    for dy in 0..s.h {
        for dx in 0..s.w {
            let old = to.at(x + dx, y + dy);
            to.set(x + dx, y + dy, f(from.at(s.x + dx, s.y + dy), old));
        }
    }
}
pub(super) fn fill(to: &mut Surface, r: Rect, c: u32) {
    for y in r.y..r.y + r.h {
        for x in r.x..r.x + r.w {
            to.set(x, y, c);
        }
    }
}
pub(super) fn boxed(to: &mut Surface, r: Rect, ground: u32, line: u32) {
    fill(to, r, line);
    fill(to, rect(r.x + 2, r.y + 2, r.w - 4, r.h - 4), ground);
}

pub(super) struct Page {
    pub to: Surface,
    under: bool,
}
impl Page {
    /// Hide the window meanwhile when the page needs the whole screen.
    pub fn open(e: &mut Engine, alone: bool) -> Self {
        let under = e.gfx.overlays[LOW].shown;
        e.gfx.overlays[LOW].shown &= !alone;
        let (w, h) = e.gfx.view;
        Self {
            to: Surface::new(w, h, 0),
            under,
        }
    }
    pub async fn label(&mut self, e: &mut Engine, text: &str, x: i32, y: i32, c: u32) -> R {
        e.shapes(text, 16).await?;
        let line = e.shape(text, 16);
        stamp_on(&mut self.to, &line, x, y, c, 0xff00_0000, Shadow::Outline);
        Ok(())
    }
    /// Text in the middle of an area.
    pub async fn centred(&mut self, e: &mut Engine, text: &str, r: Rect, c: u32) -> R {
        e.shapes(text, 16).await?;
        let line = e.shape(text, 16);
        let (x, y) = (r.x + (r.w - line.w) / 2, r.y + (r.h - 16) / 2);
        stamp_on(&mut self.to, &line, x, y, c, 0xff00_0000, Shadow::Outline);
        Ok(())
    }
    pub fn show(&self, e: &mut Engine) {
        let o = &mut e.gfx.overlays[HIGH];
        o.surface.px.clone_from(&self.to.px);
        o.shown = true;
        e.gfx.dirty = true;
    }
    pub fn close(self, e: &mut Engine) {
        e.gfx.overlays[HIGH].shown = false;
        e.gfx.overlays[LOW].shown = self.under;
        e.gfx.dirty = true;
    }
}

/// What the player did on a page.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Act {
    Move,
    Take,
    Back,
}
/// One of several areas, by the pointer or by the keys.
pub(super) struct Aim {
    pub areas: Vec<Rect>,
    pub at: Option<usize>,
    pub pointer: (i32, i32),
    /// Turns of the wheel count as steps, too.
    pub wheel: bool,
    /// The last change by the keys: on or back. Zero for the pointer.
    pub step: i32,
}
impl Aim {
    pub fn new(e: &Engine, areas: Vec<Rect>, at: Option<usize>) -> Self {
        Self {
            areas,
            at,
            pointer: e.pointer(),
            wheel: false,
            step: 0,
        }
    }
    pub fn under(&self, (x, y): (i32, i32)) -> Option<usize> {
        self.areas.iter().position(|r| r.has(x, y))
    }
    /// Wait until something changes.
    pub async fn next(&mut self, e: &mut Engine) -> R<Act> {
        const STEPS: [(Key, bool); 4] = [
            (Key::Up, false),
            (Key::Left, false),
            (Key::Down, true),
            (Key::Right, true),
        ];
        loop {
            e.peek().await?;
            let now = e.pointer();
            if std::mem::replace(&mut self.pointer, now) != now
                && let Some(i) = self.under(now)
                && self.at != Some(i)
            {
                (self.at, self.step) = (Some(i), 0);
                return Ok(Act::Move);
            }
            let turned = if self.wheel { e.take_wheel() } else { 0 };
            let step = STEPS.into_iter().find(|&(k, _)| e.held(k));
            let step = step.or((turned != 0).then_some((Key::Space, turned < 0)));
            if let Some((key, on)) = step {
                self.step = if on { 1 } else { -1 };
                let count = self.areas.len().max(1);
                self.at = Some(match (self.at, on) {
                    (None, true) => 0,
                    (None, false) => count - 1,
                    (Some(i), true) => (i + 1) % count,
                    (Some(i), false) => (i + count - 1) % count,
                });
                e.wait_up(key).await?;
                return Ok(Act::Move);
            }
            if e.buttons()[0] {
                e.wait_up(Key::Enter).await?;
                (self.at, self.step) = (self.under(now), 0);
                return Ok(if self.at.is_some() {
                    Act::Take
                } else {
                    Act::Move
                });
            }
            if e.held(Key::Enter) {
                e.wait_up(Key::Enter).await?;
                return Ok(Act::Take);
            }
            if e.held(Key::Cancel) {
                e.wait_up(Key::Cancel).await?;
                return Ok(Act::Back);
            }
        }
    }
}
pub(super) async fn all_up(e: &mut Engine) -> R {
    e.wait_up(Key::Enter).await?;
    e.wait_up(Key::Cancel).await
}

pub(super) async fn confirm(e: &mut Engine, question: &str) -> R<bool> {
    all_up(e).await?;
    let mut page = Page::open(e, false);
    let (w, h) = e.gfx.view;
    let r = rect(w / 2 - 160, h / 2 - 60, 320, 120);
    let both = [
        rect(r.x + 40, r.y + 66, 100, 34),
        rect(r.x + 180, r.y + 66, 100, 34),
    ];
    let mut aim = Aim::new(e, both.to_vec(), Some(1));
    let yes = loop {
        boxed(&mut page.to, r, DARK, LINE);
        page.centred(e, question, rect(r.x, r.y + 16, r.w, 32), LIGHT)
            .await?;
        for (i, text) in ["はい", "いいえ"].into_iter().enumerate() {
            boxed(
                &mut page.to,
                both[i],
                if aim.at == Some(i) { CHOSEN } else { DARK },
                LINE,
            );
            page.centred(e, text, both[i], LIGHT).await?;
        }
        page.show(e);
        match aim.next(e).await? {
            Act::Take => break aim.at == Some(0),
            Act::Back => break false,
            Act::Move => {}
        }
    };
    page.close(e);
    Ok(yes)
}

/// A field for a name of a few letters. An empty one keeps the name.
pub(super) async fn ask(e: &mut Engine, title: &str, name: &str, most: usize) -> R<String> {
    all_up(e).await?;
    let mut page = Page::open(e, false);
    let mid = e.gfx.view.0 / 2;
    let r = rect(mid - 210, 130, 420, 200);
    let field = rect(mid - 170, 188, 340, 44);
    let buttons = [mid - 170, mid - 50, mid + 70].map(|x| rect(x, 260, 100, 40));
    let mut text = name.to_owned();
    {
        let mut io = e.io.borrow_mut();
        io.typed.clear();
        io.text_field = Some([field.x, field.y, field.w, field.h]);
    }
    let mut at = 0;
    let mut fresh = true;
    let mut erases = false;
    loop {
        if std::mem::take(&mut fresh) {
            page.to.px.fill(0x8000_0000);
            boxed(&mut page.to, r, DARK, LINE);
            page.label(e, title, r.x + 30, r.y + 20, GREY).await?;
            boxed(&mut page.to, field, 0xff10_1420, LINE);
            page.label(e, &text, field.x + 20, field.y + 14, LIGHT)
                .await?;
            for (i, text) in ["決定", "元の名前", "一字消す"].into_iter().enumerate() {
                boxed(
                    &mut page.to,
                    buttons[i],
                    if at == i { CHOSEN } else { DARK },
                    LINE,
                );
                page.centred(e, text, buttons[i], LIGHT).await?;
            }
            page.show(e);
        }
        e.peek().await?;
        let typed = std::mem::take(&mut e.io.borrow_mut().typed);
        for c in typed.chars().filter(|c| !c.is_control()) {
            text.push(c);
            if e.codecs.encode_text(e.options.encoding, &text).len() > most {
                text.pop();
            }
            fresh = true;
        }
        let composing = e.io.borrow().composing;
        let erase = !composing && e.io.borrow().keys.0[vk::BACKSPACE];
        if erase && !std::mem::replace(&mut erases, erase) {
            text.pop();
            fresh = true;
        }
        erases = erase;
        for (key, step) in [(Key::Left, 2), (Key::Right, 1)] {
            if e.held(key) {
                e.wait_up(key).await?;
                at = (at + step) % 3;
                fresh = true;
            }
        }
        // Space can be a letter, but Enter always takes the button.
        let click = e.buttons()[0];
        if !click && !e.held(Key::Enter) {
            continue;
        }
        let place = e.pointer();
        e.wait_up(Key::Enter).await?;
        if click {
            match buttons.iter().position(|b| b.has(place.0, place.1)) {
                Some(i) => at = i,
                None => continue,
            }
        }
        fresh = true;
        match at {
            0 => break,
            1 => text = name.to_owned(),
            _ => {
                text.pop();
            }
        }
    }
    e.io.borrow_mut().text_field = None;
    page.close(e);
    Ok(if text.trim().is_empty() {
        name.to_owned()
    } else {
        text
    })
}

/// Let the player take one of several texts. None when it may be left.
pub(super) async fn pick(e: &mut Engine, names: &[String], leave: bool) -> R<Option<usize>> {
    const ROWS: usize = 11;
    if names.is_empty() {
        return Ok(None);
    }
    all_up(e).await?;
    let mut page = Page::open(e, false);
    let x = (e.gfx.view.0 - 480) / 2;
    let mut at = 0;
    let taken = loop {
        let first = at / ROWS * ROWS;
        let shown = &names[first..names.len().min(first + ROWS)];
        let y = ((e.gfx.view.1 - shown.len() as i32 * 38 - 16) / 2).max(16);
        let areas = (0..shown.len() as i32).map(|i| rect(x + 10, y + 8 + i * 38, 460, 34));
        let mut aim = Aim::new(e, areas.collect(), Some(at - first));
        page.to.px.fill(0);
        boxed(
            &mut page.to,
            rect(x, y, 480, shown.len() as i32 * 38 + 16),
            DARK,
            LINE,
        );
        for (i, name) in shown.iter().enumerate() {
            let on = first + i == at;
            boxed(
                &mut page.to,
                aim.areas[i],
                if on { CHOSEN } else { DARK },
                LINE,
            );
            page.label(
                e,
                name,
                x + 24,
                aim.areas[i].y + 9,
                if on { BRIGHT } else { LIGHT },
            )
            .await?;
        }
        page.show(e);
        let act = aim.next(e).await?;
        // The keys go on to the next page at its ends.
        at = match aim.step {
            0 => first + aim.at.unwrap_or(at - first),
            _ if act != Act::Move => at,
            step => (at + names.len()).wrapping_add_signed(step as isize) % names.len(),
        };
        match act {
            Act::Take => break Some(at),
            Act::Back if leave => break None,
            _ => {}
        }
    };
    page.close(e);
    Ok(taken)
}
