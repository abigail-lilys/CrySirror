//! Lines that the player can read again.
//!
//! A line keeps the statements that made it. The script runs them once more
//! to show it.

use crate::engine::Engine;
use crate::memory::{BACKLOG, BACKLOG_LINE, BACKLOG_LINES};

#[derive(Clone, Copy, Default)]
struct Line {
    size: usize,
    there: bool,
    voice: bool,
}

pub(crate) struct Backlog {
    lines: [Line; BACKLOG_LINES],
    head: usize,
    tail: usize,
    pub empty: bool,
}

impl Default for Backlog {
    fn default() -> Self {
        Self {
            lines: [Line::default(); BACKLOG_LINES],
            head: 0,
            tail: 0,
            empty: true,
        }
    }
}

fn after(i: usize) -> usize {
    (i + 1) % BACKLOG_LINES
}

impl Engine {
    pub(crate) fn clear_log(&mut self) {
        self.log = Backlog::default();
        self.m.fill(BACKLOG, BACKLOG_LINE * BACKLOG_LINES, 0);
    }
    fn open_line(&mut self, there: bool) {
        let head = self.log.head;
        self.log.lines[head] = Line {
            there,
            ..Line::default()
        };
        self.m.fill(BACKLOG + head * BACKLOG_LINE, 1, 0);
        self.turn(self.p.flags.log_text, true);
    }
    pub(crate) fn begin_line(&mut self) {
        let f = self.p.flags;
        if !self.is(f.log_on) || self.is(f.log_text) {
            return;
        }
        if self.log.head == self.log.tail && !self.log.empty {
            self.log.tail = after(self.log.tail);
        }
        self.open_line(false);
    }
    pub(crate) fn end_line(&mut self) {
        let f = self.p.flags;
        if !self.is(f.log_on) || !self.is(f.log_text) {
            return;
        }
        let head = self.log.head;
        self.log.lines[head].there = true;
        self.log.head = after(head);
        self.log.empty = false;
        self.turn(f.log_text, false);
    }
    /// The older engines count a line from its first letter on.
    pub(crate) fn begin_old_line(&mut self) {
        let f = self.p.flags;
        if !self.is(f.log_on) || self.is(f.log_text) || self.is(f.log) {
            return;
        }
        if self.log.lines[self.log.head].there {
            self.log.head = after(self.log.head);
            if self.log.head == self.log.tail {
                self.log.tail = after(self.log.tail);
            }
        }
        self.log.empty = false;
        self.open_line(true);
    }
    pub(crate) fn end_old_line(&mut self) {
        let f = self.p.flags;
        if self.is(f.log_on) {
            self.turn(f.log_text, false);
            self.turn(f.log, false);
        }
    }
    pub(crate) fn push_log(&mut self, b: u8) {
        let head = self.log.head;
        let line = &mut self.log.lines[head];
        if line.size + 1 >= BACKLOG_LINE {
            return self.note("a line is too long to be kept");
        }
        let at = BACKLOG + head * BACKLOG_LINE + line.size;
        line.size += 1;
        self.m.put(at, &[b, 0]);
    }
    pub(crate) fn log_count(&self) -> u32 {
        if self.log.empty {
            return 0;
        }
        let all = (0..BACKLOG_LINES).map(|i| (self.log.tail + i) % BACKLOG_LINES);
        all.take_while(|&i| self.log.lines[i].there).count() as u32
    }
    /// Address of a line, counted from the oldest one. Zero when it is not
    /// there.
    pub(crate) fn log_place(&self, no: u32) -> u32 {
        let i = (self.log.tail + no as usize % BACKLOG_LINES) % BACKLOG_LINES;
        if (no as usize) < BACKLOG_LINES && self.log.lines[i].there {
            (BACKLOG + i * BACKLOG_LINE) as u32
        } else {
            0
        }
    }
    pub(crate) fn log_has_voice(&self, no: u32) -> bool {
        let i = (self.log.tail + no as usize) % BACKLOG_LINES;
        (no as usize) < BACKLOG_LINES && self.log.lines[i].there && self.log.lines[i].voice
    }
    pub(crate) fn log_voice(&mut self) {
        self.log.lines[self.log.head].voice = true;
    }
}
