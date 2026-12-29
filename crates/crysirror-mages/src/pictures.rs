// SPDX-License-Identifier: MPL-2.0
//! `pictures.bin`: what the screen showed at each save. The original has a file of its
//! own for this that nobody has described. This one holds no pixels but the list of what
//! was drawn, by the numbers of the game's files.
//!
//! Little-endian: `MGP1` and then, for each picture, the slot, the save's date, the
//! length and the list.

use crate::{
    bend::Bend,
    bytes,
    draw::{DEPTH, Draw, Mask, Paint, Texture, Vertex},
    geometry::{Affine, Rect, Vec2, rect, vec2},
    scene::background::Wave,
};
use anyhow::{Context, Result, bail, ensure};
use std::sync::Arc;

pub const FILE: &str = "pictures.bin";
const MAGIC: &[u8] = b"MGP1";
/// Longer lists are left out, like those of a shattering background.
const LARGEST: usize = 64 << 10;

/// A picture and the save that it belongs to.
pub struct Picture {
    pub slot: u32,
    pub date: [i32; 6],
    pub draws: Arc<Vec<Draw>>,
}

pub fn write<'a>(pictures: impl Iterator<Item = (u32, [i32; 6], &'a Arc<Vec<Draw>>)>) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    for (slot, date, draws) in pictures {
        let mut list = Vec::new();
        draws.put(&mut list);
        if list.len() <= LARGEST {
            slot.put(&mut out);
            date.put(&mut out);
            (list.len() as u32).put(&mut out);
            out.extend(list);
        }
    }
    out
}

/// Nothing from an empty file.
pub fn read(data: &[u8]) -> Result<Vec<Picture>> {
    if data.is_empty() {
        return Ok(Vec::new());
    }
    ensure!(data.starts_with(MAGIC), "not a list of pictures");
    let mut input = Input {
        data,
        at: MAGIC.len(),
        depth: 0,
    };
    let mut pictures = Vec::new();
    let mut seen = [false; crate::save::SLOTS * 2];
    while input.at < data.len() {
        let (slot, date) = (u32::take(&mut input)?, <[i32; 6]>::take(&mut input)?);
        let length = u32::take(&mut input)? as usize;
        let used = seen
            .get_mut(slot as usize)
            .context("picture slot out of range")?;
        ensure!(!*used, "duplicate picture for slot {slot}");
        *used = true;
        ensure!(length <= LARGEST, "oversized picture of slot {slot}");
        let mut record = Input {
            data: bytes::slice(data, input.at, length)?,
            at: 0,
            depth: 0,
        };
        let draws = Arc::take(&mut record)?;
        ensure!(record.at == length, "picture of slot {slot}");
        input.at += length;
        pictures.push(Picture { slot, date, draws });
    }
    Ok(pictures)
}

struct Input<'a> {
    data: &'a [u8],
    at: usize,
    /// Pictures within pictures.
    depth: usize,
}

trait Stored: Sized {
    fn put(&self, out: &mut Vec<u8>);
    fn take(input: &mut Input) -> Result<Self>;
}

impl Stored for u8 {
    fn put(&self, out: &mut Vec<u8>) {
        out.push(*self);
    }

    fn take(input: &mut Input) -> Result<Self> {
        input.at += 1;
        bytes::u8(input.data, input.at - 1)
    }
}

impl Stored for u32 {
    fn put(&self, out: &mut Vec<u8>) {
        out.extend(self.to_le_bytes());
    }

    fn take(input: &mut Input) -> Result<Self> {
        input.at += 4;
        bytes::u32(input.data, input.at - 4)
    }
}

impl Stored for i32 {
    fn put(&self, out: &mut Vec<u8>) {
        self.cast_unsigned().put(out);
    }

    fn take(input: &mut Input) -> Result<Self> {
        Ok(u32::take(input)?.cast_signed())
    }
}

impl Stored for f32 {
    fn put(&self, out: &mut Vec<u8>) {
        self.to_bits().put(out);
    }

    fn take(input: &mut Input) -> Result<Self> {
        let value = Self::from_bits(u32::take(input)?);
        ensure!(value.is_finite(), "a number of a picture");
        Ok(value)
    }
}

impl<T: Stored, const N: usize> Stored for [T; N] {
    fn put(&self, out: &mut Vec<u8>) {
        self.iter().for_each(|part| part.put(out));
    }

    fn take(input: &mut Input) -> Result<Self> {
        let parts: Vec<_> = (0..N).map(|_| T::take(input)).collect::<Result<_>>()?;
        parts.try_into().ok().context("parts of a picture")
    }
}

impl<T: Stored> Stored for Option<T> {
    fn put(&self, out: &mut Vec<u8>) {
        u8::from(self.is_some()).put(out);
        self.iter().for_each(|part| part.put(out));
    }

    fn take(input: &mut Input) -> Result<Self> {
        (u8::take(input)? != 0).then(|| T::take(input)).transpose()
    }
}

fn put_all<T: Stored>(parts: &[T], out: &mut Vec<u8>) {
    (parts.len() as u32).put(out);
    parts.iter().for_each(|part| part.put(out));
}

fn take_all<T: Stored>(input: &mut Input) -> Result<Vec<T>> {
    // Ends with the data at the latest, whatever the length says.
    let count = u32::take(input)?;
    (0..count).map(|_| T::take(input)).collect()
}

impl Stored for Arc<Vec<Draw>> {
    fn put(&self, out: &mut Vec<u8>) {
        put_all(self, out);
    }

    fn take(input: &mut Input) -> Result<Self> {
        // As deep as Canvas::capture allows.
        ensure!(input.depth < DEPTH - 2, "pictures nest too deep");
        input.depth += 1;
        let draws = take_all(input)?;
        input.depth -= 1;
        Ok(Self::new(draws))
    }
}

impl Stored for Vec2 {
    fn put(&self, out: &mut Vec<u8>) {
        [self.x, self.y].put(out);
    }

    fn take(input: &mut Input) -> Result<Self> {
        let [x, y] = Stored::take(input)?;
        Ok(vec2(x, y))
    }
}

impl Stored for Rect {
    fn put(&self, out: &mut Vec<u8>) {
        [self.x, self.y, self.w, self.h].put(out);
    }

    fn take(input: &mut Input) -> Result<Self> {
        let [x, y, w, h] = Stored::take(input)?;
        Ok(rect(x, y, w, h))
    }
}

impl Stored for Vertex {
    fn put(&self, out: &mut Vec<u8>) {
        [self.at, self.source].put(out);
        self.opacity.put(out);
    }

    fn take(input: &mut Input) -> Result<Self> {
        let [at, source] = Stored::take(input)?;
        Ok(Self {
            at,
            source,
            opacity: Stored::take(input)?,
        })
    }
}

impl Stored for Wave {
    fn put(&self, out: &mut Vec<u8>) {
        let Self {
            edges,
            amplitude,
            phase,
            speed,
            frequency,
        } = *self;
        [edges, amplitude, phase, speed, frequency].put(out);
    }

    fn take(input: &mut Input) -> Result<Self> {
        let [edges, amplitude, phase, speed, frequency] = Stored::take(input)?;
        Ok(Self {
            edges,
            amplitude,
            phase,
            speed,
            frequency,
        })
    }
}

impl Stored for Bend {
    fn put(&self, out: &mut Vec<u8>) {
        match self {
            Self::Blur { down, passes } => {
                [0, u8::from(*down)].put(out);
                passes.put(out);
            }
            Self::Mosaic(size) => {
                1u8.put(out);
                size.put(out);
            }
            Self::Waves(waves) => {
                2u8.put(out);
                put_all(waves, out);
            }
            Self::Silhouette => 3u8.put(out),
        }
    }

    fn take(input: &mut Input) -> Result<Self> {
        Ok(match u8::take(input)? {
            0 => Self::Blur {
                down: u8::take(input)? != 0,
                passes: Stored::take(input)?,
            },
            1 => Self::Mosaic(Stored::take(input)?),
            2 => Self::Waves(take_all(input)?.into()),
            3 => Self::Silhouette,
            kind => bail!("effect {kind} of a picture"),
        })
    }
}

impl Stored for Texture {
    fn put(&self, out: &mut Vec<u8>) {
        let (kind, id): (u8, u32) = match self {
            Self::System(id) => (0, *id),
            Self::Background(id) => (1, *id),
            Self::Mask(id) => (2, *id),
            Self::Alpha(id) => (3, *id),
            Self::Opaque(id) => (4, *id),
            Self::Character { file, .. } => (5, *file),
            Self::Movie(player) => (6, *player as u32),
            Self::Screen(_) => (7, 0),
            Self::Bent(..) => (8, 0),
        };
        kind.put(out);
        id.put(out);
        match self {
            Self::Character { state, .. } => state.put(out),
            Self::Screen(draws) => draws.put(out),
            Self::Bent(draws, bend) => {
                draws.put(out);
                bend.put(out);
            }
            _ => {}
        }
    }

    fn take(input: &mut Input) -> Result<Self> {
        let (kind, id) = (u8::take(input)?, u32::take(input)?);
        Ok(match kind {
            0 => Self::System(id),
            1 => Self::Background(id),
            2 => Self::Mask(id),
            3 => Self::Alpha(id),
            4 => Self::Opaque(id),
            5 => Self::Character {
                file: id,
                state: Stored::take(input)?,
            },
            6 if id < 2 => Self::Movie(id as usize),
            7 => Self::Screen(Stored::take(input)?),
            8 => Self::Bent(Stored::take(input)?, Stored::take(input)?),
            _ => bail!("texture {kind} of a picture"),
        })
    }
}

impl Stored for Mask {
    fn put(&self, out: &mut Vec<u8>) {
        self.texture.put(out);
        self.area.put(out);
        [self.scale, self.offset].put(out);
    }

    fn take(input: &mut Input) -> Result<Self> {
        let (texture, area) = (Stored::take(input)?, Stored::take(input)?);
        let [scale, offset] = Stored::take(input)?;
        Ok(Self {
            texture,
            area,
            scale,
            offset,
        })
    }
}

impl Stored for Draw {
    fn put(&self, out: &mut Vec<u8>) {
        match &self.paint {
            Paint::Fill => 0u8.put(out),
            Paint::Picture(texture, source) => {
                1u8.put(out);
                texture.put(out);
                source.put(out);
            }
            Paint::Mesh(texture, vertices) => {
                2u8.put(out);
                texture.put(out);
                put_all(vertices, out);
            }
        }
        self.target.put(out);
        self.transform.0.put(out);
        self.color.put(out);
        self.clip.put(out);
        self.mask.put(out);
    }

    fn take(input: &mut Input) -> Result<Self> {
        let paint = match u8::take(input)? {
            0 => Paint::Fill,
            1 => Paint::Picture(Stored::take(input)?, Stored::take(input)?),
            2 => Paint::Mesh(Stored::take(input)?, take_all(input)?.into()),
            kind => bail!("paint {kind} of a picture"),
        };
        Ok(Self {
            paint,
            target: Stored::take(input)?,
            transform: Affine(Stored::take(input)?),
            color: Stored::take(input)?,
            clip: Stored::take(input)?,
            mask: Stored::take(input)?,
        })
    }
}
