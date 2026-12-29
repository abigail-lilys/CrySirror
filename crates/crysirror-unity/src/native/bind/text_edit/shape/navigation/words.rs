// SPDX-License-Identifier: MPL-2.0
//! Word movement and editing use the last shaped paragraph's break table.
use super::*;
use crysirror_text::font_face::{utf16_is_letter, utf16_word_boundaries};

#[derive(Debug)]
pub(super) struct Words {
    breaks: Vec<bool>,
    stops: Vec<i32>,
}

fn space(unit: u16) -> bool {
    matches!(unit, 0x1c..=0x1f) || char::from_u32(unit.into()).is_some_and(char::is_whitespace)
}

impl Display {
    fn words(&self) -> &Words {
        self.stops().words.get_or_init(|| {
            // 1a2b300 records break-iterator results. A scan (1a2d8eb)
            // additionally stops adjacent to a period touching a letter,
            // but never inside a single glyph. ComputeWordBounds probes
            // the unmodified bit first when testing an exact start.
            let breaks = self.breaks.as_ref().map_or_else(
                || utf16_word_boundaries(&self.text),
                |b| b.words(&self.text),
            );
            let mut stops = vec![0];
            for (i, pair) in self.text.windows(2).enumerate() {
                let [a, b] = [pair[0], pair[1]];
                let dot = (a == 46 && utf16_is_letter(b)) || (b == 46 && utf16_is_letter(a));
                let pos = i as i32 + 1;
                if (breaks[i + 1] || dot) && self.glyph_index(pos - 1) != self.glyph_index(pos) {
                    stops.push(pos);
                }
            }
            if !self.text.is_empty() {
                stops.push(self.text.len() as i32);
            }
            Words { breaks, stops }
        })
    }

    // Linux 6000.7 1a0dc53 uses the raw word break bit. Unlike
    // navigation it neither splits at dots nor merges adjacent whitespace.
    pub(in super::super) fn ranges(&self) -> Vec<[i32; 2]> {
        let mut start = 0;
        let mut ranges = Vec::new();
        for (end, &boundary) in self.words().breaks.iter().enumerate().skip(1) {
            if !boundary {
                continue;
            }
            if char::decode_utf16(self.text[start..end].iter().copied())
                .flatten()
                .any(crysirror_text::font_face::unicode_word_character)
            {
                ranges.push([start as i32, (end - start) as i32]);
            }
            start = end;
        }
        ranges
    }

    fn word_stop(&self, pos: i32, forward: bool) -> i32 {
        let stops = &self.words().stops;
        if forward {
            stops
                .get(stops.partition_point(|&k| k <= pos))
                .copied()
                .unwrap_or(self.text.len() as i32)
        } else {
            stops[stops.partition_point(|&k| k < pos).saturating_sub(1)]
        }
    }

    // 1a2e690 skips one intervening whitespace run, except for LF.
    pub(super) fn word_step(&self, pos: i32, right: bool) -> i32 {
        let forward = right != self.rtl;
        let mut at = self.word_stop(pos.clamp(0, self.text.len() as i32), forward);
        if self
            .text
            .get(at as usize)
            .is_some_and(|&c| c != 10 && space(c))
        {
            at = self.word_stop(at, forward);
        }
        at
    }

    pub(super) fn word_bounds(&self, pos: i32) -> (i32, i32) {
        if self.text.is_empty() {
            return (0, 0);
        }
        let at = pos.clamp(0, self.text.len() as i32 - 1);
        let end = self.word_stop(at, true);
        let start = if self.words().breaks[at as usize] {
            at
        } else {
            self.word_stop(at, false)
        };
        if space(self.text[at as usize]) || space(self.text[start as usize]) {
            (-1, end)
        } else {
            (start, end)
        }
    }
}

impl Editor {
    pub(super) fn select_word(&mut self, method: &str) {
        let len = self.display.text.len() as i32;
        let selected = self.cursor != self.anchor;
        self.cursor = self.cursor.clamp(0, len);
        self.anchor = self.anchor.clamp(0, len);
        // MoveWordLeft preserves the preferred horizontal position (1a42f82).
        if method != "MoveWordLeft" {
            self.clear_position();
        }
        let right = matches!(
            method,
            "MoveWordRight"
                | "MoveToStartOfNextWord"
                | "SelectToStartOfNextWord"
                | "SelectWordRight"
        );
        let edge = if right {
            self.cursor.max(self.anchor)
        } else {
            self.cursor.min(self.anchor)
        };
        match method {
            "MoveWordLeft" | "MoveWordRight" => {
                self.cursor = self.display.word_step(edge, right);
                self.anchor = self.cursor;
            }
            "MoveToEndOfPreviousWord" | "MoveToStartOfNextWord" => {
                self.cursor = if selected {
                    if self.cursor == self.anchor {
                        self.display.step(edge, right)
                    } else {
                        edge
                    }
                } else {
                    self.display.word_step(edge, right)
                };
                self.anchor = self.cursor;
            }
            "SelectToStartOfNextWord" | "SelectToEndOfPreviousWord" => {
                self.cursor = self.display.word_step(self.cursor, right);
            }
            "SelectWordLeft" | "SelectWordRight" => {
                let next = self.display.word_step(self.cursor, right);
                self.cursor = if right && self.cursor < self.anchor {
                    next.min(self.anchor)
                } else if !right && self.cursor > self.anchor {
                    next.max(self.anchor)
                } else {
                    next
                };
            }
            "SelectCurrentWord" => {
                let (mut start, end) = self.display.word_bounds(self.cursor);
                if start < 0 {
                    start = self.cursor;
                    while start > 0 && space(self.display.text[(start - 1) as usize]) {
                        start -= 1;
                    }
                }
                (self.cursor, self.anchor) = if self.cursor < self.anchor {
                    (start, end)
                } else {
                    (end, start)
                };
                self.word_selection = true;
            }
            _ => unreachable!(),
        }
    }

    pub(super) fn erase_word(&mut self, back: bool) -> R<i32> {
        self.erase_to_boundary(back, false)
    }

    pub(in crate::native::bind::text_edit::shape) fn erase_line_back(&mut self) -> R<i32> {
        self.erase_to_boundary(true, true)
    }

    fn erase_to_boundary(&mut self, back: bool, line: bool) -> R<i32> {
        let before = self.endpoints();
        self.restore();
        if self.cursor != self.anchor {
            self.replace(None)?;
            return Ok(self.changes(before) | 8);
        }
        let len = self.text.len() as i32;
        let i = self.cursor.clamp(0, len);
        if !back && i == len {
            return Ok(self.changes(before));
        }
        let next = if line {
            self.display.row_index("GetFirstCharacterIndexOnLine", i)
        } else {
            self.display.word_step(i, !back)
        };
        if back && i == next {
            return Ok(self.changes(before));
        }
        // A negative span in an RTL run leaves the units intact. The
        // player still moves the backward caret and reports an edit.
        let (start, end) = if back { (next, i) } else { (i, next) };
        if start > len {
            return Err(host(
                "TextCore word deletion starts outside the edit buffer",
            ));
        }
        let end = end.clamp(start, len);
        self.text.drain(start as usize..end as usize);
        if back {
            self.cursor = next;
            self.anchor = next;
        }
        Ok(self.changes(before) | 8)
    }
}
