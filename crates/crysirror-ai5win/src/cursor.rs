//! Pointer pictures from the resources of the game's program.

use std::rc::Rc;
use std::sync::Arc;

use crysirror_system35::io::{Cursor, CursorImage, CursorShape};

use crate::engine::Engine;
use crate::formats::{u16_at, u32_at};

const GROUPS: u32 = 12;
const PICTURES: u32 = 1;

#[derive(Default)]
pub(crate) struct Cursors {
    images: Vec<Option<Rc<CursorImage>>>,
    /// The frames that alternate, and how long each stays.
    frames: Vec<(usize, u64)>,
    frame: usize,
    since: u64,
    hidden: bool,
    dirty: bool,
}

/// The sections of a program, and where its resources begin.
pub(crate) struct Program<'a> {
    data: &'a [u8],
    /// Address in memory, size, and place in the file.
    sections: Vec<[u32; 3]>,
    names: Vec<[u8; 8]>,
    root: u32,
    /// Where the program expects its first byte.
    pub base: u32,
}

impl<'a> Program<'a> {
    pub fn read(data: &'a [u8]) -> Option<Self> {
        let head = u32_at(data, 0x3c)? as usize;
        if !data.starts_with(b"MZ") || data.get(head..head + 4)? != b"PE\0\0" {
            return None;
        }
        let count = usize::from(u16_at(data, head + 6)?);
        let more = usize::from(u16_at(data, head + 20)?);
        let sections = (0..count)
            .map(|i| {
                let at = head + 24 + more + i * 40;
                Some([
                    u32_at(data, at + 12)?,
                    u32_at(data, at + 16)?,
                    u32_at(data, at + 20)?,
                ])
            })
            .collect::<Option<_>>()?;
        let name = |i: usize| {
            data.get(head + 24 + more + i * 40..)?
                .first_chunk()
                .copied()
        };
        Some(Self {
            data,
            sections,
            names: (0..count).map(name).collect::<Option<_>>()?,
            base: u32_at(data, head + 24 + 28)?,
            root: u32_at(data, head + 24 + 96 + 16)?,
        })
    }
    /// A section by its name.
    pub fn section(&self, name: &[u8; 8]) -> Option<&'a [u8]> {
        let i = self.names.iter().position(|n| n == name)?;
        let [_, size, place] = self.sections[i];
        let rest = self.data.get(place as usize..)?;
        Some(&rest[..rest.len().min(size as usize)])
    }
    pub fn at(&self, address: u32) -> Option<&'a [u8]> {
        self.sections.iter().find_map(|&[from, size, place]| {
            let by = address.checked_sub(from).filter(|&by| by < size)?;
            self.data.get(place.checked_add(by)? as usize..)
        })
    }
    /// Entries of a folder: number and place.
    fn folder(&self, place: u32) -> Vec<(u32, u32)> {
        let read = || {
            let d = self.at(self.root.checked_add(place)?)?;
            let count = u16_at(d, 12)? + u16_at(d, 14)?;
            (0..usize::from(count.min(4096)))
                .map(|i| Some((u32_at(d, 16 + i * 8)?, u32_at(d, 20 + i * 8)?)))
                .collect::<Option<Vec<_>>>()
        };
        read().unwrap_or_default()
    }
    /// Entries of a kind, each with its data.
    fn kind(&self, kind: u32) -> Vec<(u32, Option<&'a [u8]>)> {
        let own = self.folder(0).into_iter().find(|e| e.0 == kind);
        let Some((_, place)) = own else {
            return Vec::new();
        };
        let entries = self.folder(place & 0x7fff_ffff);
        entries
            .into_iter()
            .map(|(id, place)| {
                let leaf = self
                    .folder(place & 0x7fff_ffff)
                    .first()
                    .and_then(|&(_, leaf)| {
                        let d = self.at(self.root.checked_add(leaf)?)?;
                        self.at(u32_at(d, 0)?)?.get(..u32_at(d, 4)? as usize)
                    });
                (id, leaf)
            })
            .collect()
    }
}

fn picture(d: &[u8]) -> Option<CursorImage> {
    let (w, h) = (u32_at(d, 8)?, u32_at(d, 12)? / 2);
    let bits = u16_at(d, 18)?;
    if !(1..=256).contains(&w) || !(1..=256).contains(&h) || !matches!(bits, 1 | 8) {
        return None;
    }
    let colors = match u32_at(d, 36)? {
        0 => 1 << bits,
        n => n.min(256),
    };
    let px = 44 + colors as usize * 4;
    let (w, h) = (w as usize, h as usize);
    let mask_row = w.div_ceil(32) * 4;
    let row = if bits == 8 {
        w.next_multiple_of(4)
    } else {
        mask_row
    };
    let bit = |at: usize, x: usize| Some(d.get(at + x / 8)? >> (7 - x % 8) & 1 != 0);
    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in (0..h).rev() {
        for x in 0..w {
            let clear = bit(px + h * row + y * mask_row, x)?;
            let c = match bits {
                8 => {
                    let at = 44 + usize::from(*d.get(px + y * row + x)?) * 4;
                    let c = d.get(at..at + 3).unwrap_or(&[0; 3]);
                    [c[2], c[1], c[0]]
                }
                _ if bit(px + y * row, x)? => [255; 3],
                _ => [0; 3],
            };
            rgba.extend(c);
            rgba.push(if clear { 0 } else { 255 });
        }
    }
    Some(CursorImage {
        width: w as u32,
        height: h as u32,
        hot_x: u16_at(d, 0)?.into(),
        hot_y: u16_at(d, 2)?.into(),
        rgba,
    })
}

impl Cursors {
    pub fn new(program: Option<Arc<[u8]>>) -> Self {
        let Some(p) = program.as_deref().and_then(Program::read) else {
            return Self::default();
        };
        let pictures = p.kind(PICTURES);
        let images = p.kind(GROUPS).into_iter().map(|(_, group)| {
            let id = u32::from(u16_at(group?, 6 + 12)?);
            let d = pictures.iter().find(|e| e.0 == id)?.1?;
            picture(d).map(Rc::new)
        });
        Self {
            images: images.collect(),
            ..Self::default()
        }
    }
}

impl Engine {
    /// Show a picture of the program, or several in turn.
    pub(crate) fn use_cursor(&mut self, first: usize, times: &[u64]) {
        let count = times.len().max(1);
        let there = |i: &usize| self.cursors.images.get(*i).is_some_and(Option::is_some);
        let frames: Vec<_> = (first..first + count).filter(there).collect();
        if frames.is_empty() && !self.cursors.images.is_empty() {
            self.note(format!("there is no pointer picture {first}"));
        }
        let time = |i: usize| times.get(i).copied().filter(|&t| t > 0).unwrap_or(500);
        self.cursors.frames = frames.into_iter().map(|i| (i, time(i - first))).collect();
        (self.cursors.frame, self.cursors.since) = (0, self.now());
        self.cursors.dirty = true;
    }
    pub(crate) fn plain_cursor(&mut self) {
        self.cursors.frames.clear();
        self.cursors.dirty = true;
    }
    pub(crate) fn show_cursor(&mut self, on: bool) {
        self.cursors.dirty |= self.cursors.hidden == on;
        self.cursors.hidden = !on;
    }
    pub(crate) fn run_cursor(&mut self) {
        let now = self.now();
        let c = &mut self.cursors;
        if c.frames.len() > 1 && now >= c.since + c.frames[c.frame].1 {
            c.frame = (c.frame + 1) % c.frames.len();
            (c.since, c.dirty) = (now, true);
        }
        if std::mem::take(&mut c.dirty) {
            let image = c.frames.get(c.frame).and_then(|f| c.images[f.0].clone());
            self.io.borrow_mut().cursor = Some(match image {
                _ if c.hidden => Cursor::Shape(CursorShape::Hidden),
                Some(i) => Cursor::Image(i),
                None => Cursor::Shape(CursorShape::Arrow),
            });
        }
    }
}
