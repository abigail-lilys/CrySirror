//! Small moving parts of a picture: programs in a data file that copy cells
//! of a sheet to the screen, one step per frame.

use crate::engine::{Engine, R};
use crate::games;
use crate::gfx::{Rect, rect};
use crate::memory::DATA;
use crate::profile::{Animation, Game};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum State {
    #[default]
    Halted,
    Running,
    /// Ends at the next place that allows it.
    Ending,
    /// The script waits for its end.
    Waited,
    Pausing,
    Paused,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Slot {
    pub state: State,
    pub ready: bool,
    /// The file in memory, and the program in it.
    file: usize,
    code: usize,
    program: usize,
    ip: usize,
    stall: u32,
    /// Count and start of the two loops.
    loops: [(u32, usize); 2],
    /// The pause that runs now is not cut short.
    whole: bool,
    pub offset: (i32, i32),
}

/// A drawing that has just been made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Drawn {
    pub surface: usize,
    pub area: Rect,
    /// The file names both a front and a ground.
    pub composed: bool,
    pub filled: bool,
    /// Some pixels were left out.
    pub masked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Draw {
    Copy(bool),
    Swap,
    /// Front over a ground.
    Compose {
        from: usize,
        at: (i32, i32),
    },
    Fill,
    /// Nothing that shows.
    Nothing,
}

pub(crate) struct Animations {
    pub slots: Vec<Slot>,
    pub frame_ms: u64,
    last: u64,
}

impl Animations {
    pub fn new(frame_ms: u64, count: usize) -> Self {
        Self {
            slots: vec![Slot::default(); count],
            frame_ms,
            last: 0,
        }
    }
    pub fn running(&self, range: std::ops::Range<usize>) -> bool {
        let done = |s: &Slot| matches!(s.state, State::Halted | State::Paused);
        let end = range.end.min(self.slots.len());
        !self.slots[range.start.min(end)..end].iter().all(done)
    }
    /// Any that has not ended, also one that is paused.
    pub fn any(&self) -> bool {
        self.slots.iter().any(|s| s.state != State::Halted)
    }
    pub fn stop_all(&mut self) {
        for s in self.slots.iter_mut().filter(|s| s.state != State::Halted) {
            s.state = State::Ending;
        }
    }
    pub fn halt_all(&mut self) {
        for s in &mut self.slots {
            (s.state, s.ready) = (State::Halted, false);
        }
    }
    /// End them now. They can be started again.
    pub fn rest(&mut self, range: std::ops::Range<usize>) {
        for s in self.slots.iter_mut().take(range.end).skip(range.start) {
            s.state = State::Halted;
        }
    }
    /// Stop where they are.
    pub fn pause(&mut self) {
        for s in self.slots.iter_mut().filter(|s| s.state == State::Running) {
            s.state = State::Paused;
        }
    }
    pub fn go_on(&mut self, range: std::ops::Range<usize>) {
        for s in self.slots.iter_mut().take(range.end).skip(range.start) {
            if s.state == State::Paused {
                s.state = State::Running;
            }
        }
    }
}

impl Engine {
    fn narrow(&self) -> bool {
        matches!(self.p.animation, Animation::S4 | Animation::A8)
    }
    fn data_place(&self) -> usize {
        self.sl(self.p.longs.data) as usize
    }
    fn slot(&mut self, i: usize) -> Option<&mut Slot> {
        if i >= self.anim.slots.len() {
            self.note(format!("there is no animation {i}"));
        }
        self.anim.slots.get_mut(i)
    }

    pub(crate) fn load_animation(&mut self, slot: usize, program: usize) {
        self.load_animation_at(slot, program, self.data_place());
    }
    pub(crate) fn load_animation_at(&mut self, slot: usize, program: usize, at: usize) {
        let file = DATA + at;
        let code = if self.narrow() {
            self.m.u16(file + 1 + program * 2).into()
        } else {
            self.m.u32(file + 2 + program * 4) as usize
        };
        let remake = self.p.animation == Animation::Remake;
        let code = if remake {
            self.m.u32(file + program * 4) as usize
        } else {
            code
        };
        let fits = program < self.anim.slots.len() && at + code < self.m.raw.len() - DATA;
        let fits = fits && !(remake && code == 0);
        if !fits && !remake {
            self.note(format!("there is no animation program {program}"));
        }
        if let Some(s) = self.slot(slot) {
            *s = Slot {
                ready: fits,
                file,
                code: file + code,
                program,
                ..Slot::default()
            };
        }
    }
    pub(crate) fn start_animation(&mut self, slot: usize) {
        if let Some(s) = self.slot(slot).filter(|s| s.ready) {
            (s.state, s.ip, s.stall) = (State::Running, 0, 0);
        }
    }
    pub(crate) fn stop_animation(&mut self, slot: usize) {
        if let Some(s) = self.slot(slot) {
            s.state = State::Ending;
        }
    }
    pub(crate) fn halt_animation(&mut self, slot: usize) {
        if let Some(s) = self.slot(slot) {
            (s.state, s.ready) = (State::Halted, false);
        }
    }
    pub(crate) fn place_animation(&mut self, slot: usize, x: i32, y: i32) {
        if let Some(s) = self.slot(slot) {
            s.offset = (x, y);
        }
    }
    /// Read the programs again, as when another file was loaded.
    pub(crate) fn reload_animations(&mut self) {
        for i in 0..self.anim.slots.len() {
            if self.anim.slots[i].state != State::Halted {
                self.load_animation(i, self.anim.slots[i].program);
            }
        }
    }
    pub(crate) fn restart_animations(&mut self) {
        for i in 0..self.anim.slots.len() {
            if self.anim.slots[i].state != State::Halted {
                let program = self.anim.slots[i].program;
                self.load_animation(i, program);
                self.step_animation(i);
                self.load_animation(i, program);
                self.start_animation(i);
            }
        }
    }
    pub(crate) async fn wait_animation(&mut self, slot: usize) -> R {
        let Some(s) = self.slot(slot).filter(|s| s.ready) else {
            return Ok(());
        };
        s.state = State::Waited;
        while self.anim.slots[slot].state != State::Halted {
            if !self.is(self.p.flags.animation) {
                self.anim.slots[slot].state = State::Halted;
                break;
            }
            self.peek().await?;
        }
        Ok(())
    }
    pub(crate) async fn wait_animations(&mut self) -> R {
        while self.anim.any() {
            if !self.is(self.p.flags.animation) {
                self.anim.halt_all();
                break;
            }
            self.peek().await?;
        }
        Ok(())
    }
    /// Pause all that run in a range, and wait until they do.
    pub(crate) async fn pause_animations(&mut self, range: std::ops::Range<usize>) -> R {
        let count = self.anim.slots.len();
        let range = range.start.min(count)..range.end.min(count);
        for s in &mut self.anim.slots[range.clone()] {
            if s.state == State::Running {
                s.state = State::Pausing;
            }
        }
        while self.anim.running(range.clone()) {
            if !self.is(self.p.flags.animation) {
                for s in &mut self.anim.slots[range.clone()] {
                    if matches!(s.state, State::Pausing | State::Running) {
                        s.state = State::Paused;
                    }
                }
                break;
            }
            self.peek().await?;
        }
        Ok(())
    }

    /// Called once per host step.
    pub(crate) fn run_animations(&mut self) {
        let now = self.now();
        if !self.is(self.p.flags.animation) || now < self.anim.last + self.anim.frame_ms {
            return;
        }
        self.anim.last = now;
        for i in 0..self.anim.slots.len() {
            if !matches!(self.anim.slots[i].state, State::Halted | State::Paused) {
                // The later engine goes on until something shows.
                let kind = self.p.animation;
                let most = if matches!(kind, Animation::Many | Animation::Remake) {
                    64
                } else {
                    1
                };
                for _ in 0..most {
                    if if kind == Animation::Remake {
                        self.step_remake(i)
                    } else {
                        self.step_animation(i)
                    } {
                        break;
                    }
                }
            }
        }
    }
    fn animation_value(&mut self, i: usize) -> u16 {
        let narrow = self.narrow();
        let s = &mut self.anim.slots[i];
        let at = s.code + s.ip;
        if narrow {
            s.ip += 1;
            u16::from(self.m.u8(at))
        } else {
            s.ip += 2;
            self.m.u16(at)
        }
    }
    /// Do one step. True when it is one that takes its frame.
    fn step_animation(&mut self, i: usize) -> bool {
        let many = self.p.animation == Animation::Many;
        let slot = &mut self.anim.slots[i];
        if !slot.ready {
            slot.state = State::Halted;
            return true;
        }
        if slot.stall > 0 {
            slot.stall -= 1;
            if many && slot.state == State::Ending {
                slot.state = State::Halted;
            }
            return true;
        }
        let op = self.animation_value(i);
        match op {
            0 => {}
            1 => {
                let s = &mut self.anim.slots[i].state;
                *s = match *s {
                    State::Ending => State::Halted,
                    State::Pausing => State::Paused,
                    s => s,
                };
            }
            2 => self.anim.slots[i].stall = self.animation_value(i).into(),
            3 if many && self.anim.slots[i].state == State::Ending => {
                self.anim.slots[i].state = State::Halted
            }
            3 => self.anim.slots[i].ip = 0,
            4 | 0xff if self.narrow() || op == 4 => self.anim.slots[i].state = State::Halted,
            0xffff => self.anim.slots[i].state = State::Halted,
            5 | 7 => {
                let count = self.animation_value(i);
                let s = &mut self.anim.slots[i];
                s.loops[usize::from(op == 7)] = (count.into(), s.ip);
            }
            6 | 8 => {
                let s = &mut self.anim.slots[i];
                let (count, start) = &mut s.loops[usize::from(op == 8)];
                *count = count.saturating_sub(1);
                if *count > 0 {
                    s.ip = *start;
                }
            }
            0x96 if self.loads_colors(i) => {
                let s = &mut self.anim.slots[i];
                let place = s.file + usize::from(self.m.u16(s.code + s.ip));
                s.ip += 2;
                games::animation_colors(self, place);
            }
            _ => self.draw_animation(i, op),
        }
        matches!(op, 0 | 2 | 9..) || self.anim.slots[i].state == State::Halted
    }
    /// The remakes write steps as bytes, with values of 32 bits. All drawings
    /// go from the sheet to the screen.
    fn step_remake(&mut self, i: usize) -> bool {
        let s = &mut self.anim.slots[i];
        let ends = s.state == State::Ending;
        if s.stall > 0 {
            s.stall -= 1;
            if ends && !s.whole {
                s.state = State::Halted;
            }
            return true;
        }
        let op = self.m.u8(s.code + s.ip);
        s.ip += 1;
        let mut value = || {
            let v = self.m.u32(s.code + s.ip);
            s.ip += 4;
            v
        };
        match op {
            0 => return true,
            1 | 2 => {
                s.stall = value();
                s.whole = op == 2;
                if ends && !s.whole {
                    s.state = State::Halted;
                }
                return true;
            }
            3 if !ends => s.ip = 0,
            3 | 4 | 0xff => {
                s.state = State::Halted;
                return true;
            }
            5 | 7 => {
                let count = value();
                s.loops[usize::from(op == 7)] = (count, s.ip);
            }
            6 | 8 => {
                let (count, start) = &mut s.loops[usize::from(op == 8)];
                *count = count.saturating_sub(1);
                if *count > 0 {
                    s.ip = *start;
                }
            }
            _ => {
                let at = s.file + 0x500 + value() as usize * self.p.drawing;
                let v = |i: usize| self.m.u32(at + i * 4) as i32;
                if (0..=1).contains(&v(0)) {
                    let (area, to) = (rect(v(1), v(2), v(3), v(4)), (v(5), v(6)));
                    let mask = self.sl(self.p.longs.mask);
                    self.gfx.copy_masked(self.p.sheet, area, 0, to, mask);
                }
                return true;
            }
        }
        false
    }
    /// The same number is a drawing in files that have so many.
    fn loads_colors(&self, i: usize) -> bool {
        games::has_animation_colors(self)
            || self.p.animation == Animation::A8 && self.m.u8(self.anim.slots[i].file) <= 0x96 - 20
    }

    fn draw_animation(&mut self, i: usize, op: u16) {
        let s = self.anim.slots[i];
        let Some(no) = op.checked_sub(20).map(usize::from) else {
            return self.note(format!("an animation has the unknown step {op}"));
        };
        let head = match self.p.animation {
            Animation::S4 => 1 + usize::from(self.m.u8(s.file)) * 2,
            Animation::A8 => 21,
            Animation::A | Animation::Remake => 402,
            Animation::Many => 1282,
        };
        if !self.narrow() && no >= usize::from(self.m.u16(s.file)) {
            return self.note("an animation asks for a drawing that is not there");
        }
        let at = s.file + head + no * self.p.drawing;
        let sheet = match self.p.game {
            g if g.is_aiwin() => 6 + usize::from(i >= 10),
            _ => self.p.sheet,
        };
        let Some((draw, from, area, to, (x, y))) = self.read_drawing(at, sheet) else {
            return self.note(format!(
                "an animation has the unknown drawing {:02x}",
                self.m.u8(at)
            ));
        };
        let place = (x + s.offset.0, y + s.offset.1);
        let mask = self.animation_mask();
        match draw {
            Draw::Copy(false) => self.gfx.copy(from, area, to, place),
            Draw::Copy(true) => self.gfx.copy_masked(from, area, to, place, mask),
            Draw::Swap => self.gfx.swap(from, area, to, place),
            Draw::Compose { from: ground, at } => {
                self.gfx.compose(from, area, ground, at, to, place, mask);
            }
            Draw::Fill => self.gfx.fill(to, rect(place.0, place.1, area.w, area.h), 8),
            Draw::Nothing => return,
        }
        let drawn = Drawn {
            surface: to,
            area: rect(x, y, area.w, area.h),
            composed: matches!(draw, Draw::Compose { .. }),
            filled: draw == Draw::Fill,
            masked: draw == Draw::Copy(true),
        };
        games::after_animation(self, drawn);
    }
    pub(crate) fn animation_mask(&self) -> u32 {
        match self.p.game {
            g if g.is_aiwin() => games::aiwin::mask(self),
            _ if self.p.depth.is_true() => self.wide_mask(),
            _ => self.mask(),
        }
    }
    #[allow(clippy::type_complexity)]
    fn read_drawing(
        &self,
        at: usize,
        sheet: usize,
    ) -> Option<(Draw, usize, Rect, usize, (i32, i32))> {
        let op = self.m.u8(at);
        let side = |bit: u8| if op >> bit & 1 != 0 { sheet } else { 0 };
        if self.p.animation == Animation::S4 {
            // Columns of eight pixels, and corners that belong to the area.
            let point = |i: usize| {
                let at = at + 1 + i * 3;
                (i32::from(self.m.u8(at)) * 8, i32::from(self.m.u16(at + 1)))
            };
            let ((x, y), (r, b)) = (point(0), point(1));
            let area = rect(x, y, r + 8 - x, b + 1 - y);
            return Some(match op & 0xf0 {
                0x10 => (Draw::Copy(false), side(1), area, side(0), point(2)),
                0x20 => (Draw::Copy(true), side(1), area, side(0), point(2)),
                0x30 => (Draw::Swap, side(1), area, side(0), point(2)),
                0x50 => {
                    let ground = Draw::Compose {
                        from: side(0),
                        at: point(2),
                    };
                    (ground, side(1), area, side(2), point(3))
                }
                0x60 => (Draw::Fill, 0, area, side(1), (x, y)),
                0x40 | 0x80 => (Draw::Nothing, 0, area, 0, (0, 0)),
                _ => return None,
            });
        }
        let v = |i: usize| i32::from(self.m.u16(at + 1 + i * 2));
        let area = rect(v(0), v(1), v(2), v(3));
        let to = (v(4), v(5));
        if self.p.animation == Animation::A8 {
            return Some(match op & 0xf0 {
                0x10 => (Draw::Copy(false), side(1), area, side(0), to),
                0x20 => (Draw::Copy(true), side(1), area, side(0), to),
                0x30 => (Draw::Swap, side(1), area, side(0), to),
                0x40 => (
                    Draw::Compose { from: 3, at: to },
                    side(1),
                    area,
                    side(0),
                    to,
                ),
                0x50 => (Draw::Copy(true), side(1), area, side(0), to),
                0x60 => (Draw::Fill, 0, area, side(1), to_of(area)),
                _ => return None,
            });
        }
        if self.p.animation == Animation::Many {
            return Some(match op & 0xf0 {
                0x10 => (Draw::Copy(false), side(1), area, side(0), to),
                0x20 => (Draw::Copy(true), side(1), area, side(0), to),
                0x30 => (Draw::Swap, side(1), area, side(0), to),
                0x40 => (Draw::Compose { from: 12, at: to }, sheet, area, 0, to),
                _ => return None,
            });
        }
        Some(match op {
            0x10..=0x1f => (Draw::Copy(false), sheet, area, 0, to),
            0x20..=0x2f => (Draw::Copy(true), sheet, area, 0, to),
            0x30..=0x3f if self.p.game == Game::Beyond => (Draw::Nothing, sheet, area, 0, to),
            0x30..=0x3f => (Draw::Swap, sheet, area, 0, to),
            0x40..=0x4f => (Draw::Compose { from: 2, at: to }, sheet, area, 0, to),
            0x60..=0x66 => (Draw::Nothing, sheet, area, 0, to),
            _ => return None,
        })
    }
    /// Draw the first cell of a program at once.
    pub(crate) fn draw_first_cell(&mut self, program: usize) {
        let file = DATA + self.data_place();
        let code = file + self.m.u32(file + 2 + program * 4) as usize;
        let no = usize::from(self.m.u16(code)).wrapping_sub(20);
        if no >= usize::from(self.m.u16(file)) {
            return self.note("an animation asks for a drawing that is not there");
        }
        let at = file + 402 + no * self.p.drawing;
        let v = |i: usize| i32::from(self.m.u16(at + 1 + i * 2));
        let (area, to) = (rect(v(0), v(1), v(2), v(3)), (v(4), v(5)));
        let (target, mask) = (self.target(), self.animation_mask());
        self.gfx.copy_masked(1, area, target, to, mask);
    }
}
fn to_of(r: Rect) -> (i32, i32) {
    (r.x, r.y)
}
