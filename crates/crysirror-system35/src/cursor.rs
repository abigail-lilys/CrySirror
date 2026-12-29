//! Pointer shapes, and pointer pictures from the resource archive.

use std::rc::Rc;

use crate::engine::Engine;
use crate::io::{Cursor, CursorImage, CursorShape, Kind};
use crate::script::{le16, le32};

/// Read the first picture of a Windows cursor file.
fn read_cursor(d: &[u8]) -> Option<CursorImage> {
    if d.len() < 22 || le16(d, 0) != 0 || le16(d, 2) != 2 || le16(d, 4) == 0 {
        return None;
    }
    let size = |v: u8| if v == 0 { 256 } else { usize::from(v) };
    let (w, h) = (size(d[6]), size(d[7]));
    let (hot_x, hot_y) = (i32::from(le16(d, 10)), i32::from(le16(d, 12)));
    let head = d.get(le32(d, 18) as usize..)?;
    if head.len() < 40 {
        return None;
    }
    let bits = usize::from(le16(head, 14));
    let used = le32(head, 32) as usize;
    let colors = match (bits, used) {
        (1 | 4 | 8, 0) => 1 << bits,
        (1 | 4 | 8, n) => n.min(256),
        (24 | 32, _) => 0,
        _ => return None,
    };
    let table = head.get(le32(head, 0) as usize..)?;
    let body = table.get(colors * 4..)?;
    let stride = |bits: usize| (w * bits).div_ceil(32) * 4;
    let (row, mask_row) = (stride(bits), stride(1));
    let mask = body.get(row * h..)?;
    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in (0..h).rev() {
        let line = body.get(y * row..(y + 1) * row)?;
        for x in 0..w {
            let clear = mask
                .get(y * mask_row + x / 8)
                .is_none_or(|b| b >> (7 - x % 8) & 1 == 1);
            let (c, own) = match bits {
                24 | 32 => {
                    let p = &line[x * bits / 8..];
                    ([p[2], p[1], p[0]], if bits == 32 { p[3] } else { 0 })
                }
                _ => {
                    let v = usize::from(line[x * bits / 8]) >> (8 - bits - x * bits % 8)
                        & ((1 << bits) - 1);
                    let p = table.get(v * 4..v * 4 + 3)?;
                    ([p[2], p[1], p[0]], 0)
                }
            };
            // A set mask bit keeps the screen. Inverted pixels show as black.
            let a = match (clear, own) {
                (_, 1..) => own,
                (true, _) if c == [0; 3] => 0,
                _ => 255,
            };
            let c = if clear && own == 0 { [0; 3] } else { c };
            rgba.extend_from_slice(&[c[0], c[1], c[2], a]);
        }
    }
    Some(CursorImage {
        width: w as u32,
        height: h as u32,
        hot_x,
        hot_y,
        rgba,
    })
}

/// The first picture inside an animated cursor.
fn first_frame(d: &[u8]) -> Option<&[u8]> {
    let mut at = 12;
    while at + 8 <= d.len() {
        let n = le32(d, at + 4) as usize;
        match &d[at..at + 4] {
            b"icon" => return d.get(at + 8..),
            b"LIST" if d.get(at + 8..at + 12) == Some(b"fram") => at += 12,
            _ => at += 8 + n + (n & 1),
        }
    }
    None
}

impl Engine {
    pub(crate) fn load_cursor(&mut self, no: i32, link: i32) {
        let data = usize::try_from(link - 1)
            .ok()
            .and_then(|n| self.files.read(Kind::Resource, n));
        let image = data.as_deref().and_then(|d| {
            let d = if d.starts_with(b"RIFF") {
                first_frame(d)?
            } else {
                d
            };
            read_cursor(d)
        });
        match image {
            Some(c) => {
                self.input.cursors.insert(no, Rc::new(c));
            }
            None => self.warn(format!("pointer picture {link} cannot be read")),
        }
    }
    pub(crate) fn set_cursor(&mut self, no: i32) {
        self.input.cursor = no;
        let cursor = match self.input.cursors.get(&no) {
            Some(c) => Cursor::Image(c.clone()),
            None => Cursor::Shape(match no {
                1 | 4 | 12 => CursorShape::Arrow,
                2 => CursorShape::Cross,
                3 => CursorShape::Beam,
                5 => CursorShape::No,
                6..=11 => CursorShape::Move,
                13 => CursorShape::Wait,
                _ => return,
            }),
        };
        self.io.borrow_mut().cursor = Some(cursor);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_bit_cursor() {
        let mut d = vec![
            0, 0, 2, 0, 1, 0, 32, 32, 0, 0, 3, 0, 4, 0, 0, 0, 0, 0, 22, 0, 0, 0,
        ];
        let mut head = vec![0u8; 40];
        head[0] = 40;
        head[14] = 1;
        d.extend(head);
        d.extend([0, 0, 0, 0, 255, 255, 255, 0]);
        let mut color = vec![0u8; 128];
        color[31 * 4] = 0x80;
        d.extend(color);
        let mut mask = vec![0xffu8; 128];
        mask[31 * 4] = 0x3f;
        d.extend(mask);
        let c = read_cursor(&d).unwrap();
        assert_eq!((c.width, c.height, c.hot_x, c.hot_y), (32, 32, 3, 4));
        assert_eq!(c.rgba[..12], [255, 255, 255, 255, 0, 0, 0, 255, 0, 0, 0, 0]);
    }
}
