// SPDX-License-Identifier: MPL-2.0
//! MSGBK line breaking. Measurement and painting must agree even when text
//! hangs beyond the last cell or the name ends inside an open quotation.
use super::forms::stage::is_mwnd_kinsoku_moji;
use crate::native_vm::text_render::FontCache;

fn cannot_start_line(ch: char) -> bool {
    is_mwnd_kinsoku_moji(ch)
        || matches!(
            ch,
            '，' | '．'
                | 'ﾞ'
                | 'ﾟ'
                | '｡'
                | '､'
                | '｣'
                | 'ｰ'
                | '･'
                | 'ｧ'
                | 'ｨ'
                | 'ｩ'
                | 'ｪ'
                | 'ｫ'
                | 'ｯ'
                | 'ｬ'
                | 'ｭ'
                | 'ｮ'
        )
}

#[derive(Default)]
struct Indent {
    x: i32,
    open: char,
    depth: usize,
}

impl Indent {
    fn advance(&mut self, ch: char, head: bool, x: i32) {
        if matches!(ch, '「' | '『' | '（') {
            if head {
                *self = Self {
                    x,
                    open: ch,
                    depth: 1,
                };
            } else if ch == self.open {
                self.depth += 1;
            }
        } else if matches!((self.open, ch), ('「', '」') | ('『', '』') | ('（', '）')) {
            self.depth -= 1;
            if self.depth == 0 {
                *self = Self::default();
            }
        }
    }
}

/// The width limits wrapping, not the ink. A trailing punctuation mark
/// may occupy one extra cell, subject to the window's display margin.
pub(super) fn layout(
    font: &FontCache,
    text: &str,
    size: i32,
    spacing: (i64, i64),
    bounds: (i32, i32),
    mut place: impl FnMut(char, i32, i32),
) -> i32 {
    let profile = font.layout_profile();
    let (width, height) = bounds;
    let pitch = size.saturating_add(spacing.1 as i32).max(1);
    let mut indent = Indent::default();
    let (mut x, mut y) = (0i32, 0i32);
    let mut head = true;
    let mut previous = None;
    let mut used = size;
    for display in profile.chars(text) {
        let ch = display.ch;
        if y >= height {
            break;
        }
        match ch {
            '\r' => continue,
            '\n' | '\u{0007}' => {
                if ch == '\u{0007}' {
                    indent = Indent::default();
                }
                used = y.saturating_add(size);
                y = y.saturating_add(pitch);
                x = indent.x;
                head = true;
                previous = None;
                continue;
            }
            _ => {}
        }
        let cell = if profile.uses_font_metrics(ch) {
            font.display_cell_width(ch, size as i64) as i32
        } else {
            match profile.columns(ch) {
                0 => 0,
                1 => (size / 2).max(1),
                _ => size,
            }
        };
        let advance = if cell == 0 {
            0
        } else {
            cell.saturating_add(spacing.0 as i32).max(1)
        };
        let end = x.saturating_add(advance);
        if display.cluster_start
            && end > width
            && (end > width.saturating_add(size) || !cannot_start_line(ch))
        {
            y = y.saturating_add(pitch);
            if y >= height {
                break;
            }
            x = indent.x;
            previous = None;
            if matches!(ch, ' ' | '　') {
                continue;
            }
        }
        let pos = if cell == 0 {
            previous.unwrap_or((x, y))
        } else {
            (x, y)
        };
        place(ch, pos.0, pos.1);
        previous = Some(pos);
        used = y.saturating_add(size);
        x = x.saturating_add(advance);
        indent.advance(ch, head, x);
        head = false;
    }
    used
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_vm::text_layout::TextLayoutProfile;

    #[test]
    fn hanging_punctuation_and_odd_half_cells_have_native_origins() {
        let mut placed = vec![];
        let height = layout(
            &FontCache::new(),
            "ABCD!新。\u{7}",
            25,
            (0, 6),
            (50, 100),
            |ch, x, y| placed.push((ch, x, y)),
        );
        assert_eq!(height, 56);
        assert_eq!(
            placed,
            [
                ('A', 0, 0),
                ('B', 12, 0),
                ('C', 24, 0),
                ('D', 36, 0),
                ('!', 48, 0),
                ('新', 0, 31),
                ('。', 25, 31)
            ]
        );
    }

    #[test]
    fn name_boundary_clears_indent_and_automatic_lines_keep_it_until_close() {
        let mut placed = vec![];
        layout(
            &FontCache::new(),
            "「名\u{7}「甲乙丙丁」戊己庚\u{7}",
            20,
            (0, 2),
            (60, 150),
            |ch, x, y| placed.push((ch, x, y)),
        );
        assert_eq!(
            &placed[2..],
            &[
                ('「', 0, 22),
                ('甲', 20, 22),
                ('乙', 40, 22),
                ('丙', 20, 44),
                ('丁', 40, 44),
                ('」', 60, 44),
                ('戊', 0, 66),
                ('己', 20, 66),
                ('庚', 40, 66)
            ]
        );
    }

    #[test]
    fn unicode_mark_stays_with_its_base_and_overflow_stops_at_the_last_allowed_row() {
        let font = FontCache::with_layout_profile(TextLayoutProfile::UnicodeCells);
        let mut placed = vec![];
        let height = layout(
            &font,
            "中\u{301}文末",
            20,
            (0, 4),
            (20, 44),
            |ch, x, y| placed.push((ch, x, y)),
        );
        assert_eq!(height, 44);
        assert_eq!(placed, [('中', 0, 0), ('\u{301}', 0, 0), ('文', 0, 24)]);
    }
}
