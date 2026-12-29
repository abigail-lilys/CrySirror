// SPDX-License-Identifier: MPL-2.0
//! Films of the older engine's own format: packed pictures of 256 colours, most of which
//! only say what is new.
//!
//! A head of 16 bytes has the bits of a pixel, the frames of a second and whether pictures
//! build on each other, then width and height. The size of each picture stands before it:
//! for the first one after the head, for the others at the end of the one before.

use crate::{
    bytes::{self, slice},
    image::Image,
    lzss,
    scene::Asset,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::ops::Range;

const HEAD: usize = 16;
/// The size of the next picture, and whether it stands alone.
const LINK: usize = 8;
const PALETTE: usize = 256 * 4;
/// In a picture that builds on the last one, this index leaves a pixel as it is.
const SAME: u8 = 0xff;
const MOST_PIXELS: usize = 1 << 22;
const MOST_FRAMES: usize = 1 << 20;

pub struct Film {
    data: Vec<u8>,
    pub size: [u32; 2],
    /// Frames per second.
    pub rate: u32,
    builds: bool,
    /// Where each picture is, and whether it stands alone.
    frames: Vec<(Range<usize>, bool)>,
}

impl Film {
    pub fn parse(data: Vec<u8>) -> Result<Self> {
        let head = slice(&data, 0, HEAD)?;
        let (bits, rate, builds) = (head[4], u32::from(head[5]), head[6] != 0);
        ensure!(bits == 8, "a film of {bits} bits");
        let size = [bytes::u32(&data, 8)?, bytes::u32(&data, 12)?];
        let pixels = size.iter().try_fold(1usize, |all, side| {
            all.checked_mul(*side as usize).filter(|all| *all > 0)
        });
        ensure!(
            pixels.is_some_and(|pixels| pixels <= MOST_PIXELS),
            "a film of {size:?} pixels"
        );
        let mut frames = Vec::new();
        let mut link = HEAD;
        while let Ok(length) = bytes::u32(&data, link) {
            // The sign belongs to something else.
            let alone = bytes::u32(&data, link + 4)? & 0x7fff_ffff != 0;
            let start = link + LINK;
            let end = start.checked_add(length as usize).context("a film")?;
            if length as usize <= LINK || start >= data.len() {
                break;
            }
            ensure!(frames.len() < MOST_FRAMES, "a film without an end");
            link = end - LINK;
            frames.push((start..link.min(data.len()), alone));
            if end > data.len() {
                break;
            }
        }
        ensure!(!frames.is_empty(), "a film without pictures");
        Ok(Self {
            data,
            size,
            rate: rate.max(1),
            builds,
            frames,
        })
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// The last picture up to this one that does not need others.
    fn first(&self, frame: usize) -> usize {
        if !self.builds {
            return frame;
        }
        let alone = |index: &usize| self.frames[*index].1;
        (0..=frame).rev().find(alone).unwrap_or(0)
    }

    fn draw(&self, frame: usize, image: &mut Image) -> Result<()> {
        let (place, alone) = self.frames[frame].clone();
        let data = &self.data[place];
        let size = PALETTE + image.rgba.len() / 4;
        let raw = match data.len() == size {
            true => data.to_vec(),
            false => lzss::unpack(data, size, b' ')?,
        };
        let (palette, indices) = raw.split_at(PALETTE);
        for (pixel, index) in image.rgba.chunks_exact_mut(4).zip(indices) {
            if self.builds && !alone && *index == SAME {
                continue;
            }
            let at = usize::from(*index) * 4;
            let [blue, green, red] = [0, 1, 2].map(|part| palette[at + part]);
            pixel.copy_from_slice(&[red, green, blue, 255]);
        }
        Ok(())
    }
}

/// Shows a film in order without beginning anew for each picture.
pub struct Reader {
    film: Film,
    last: Option<usize>,
    image: Image,
}

impl Reader {
    pub fn new(film: Film) -> Self {
        let [width, height] = film.size;
        let rgba = vec![0; width as usize * height as usize * 4];
        let image = Image {
            width,
            height,
            rgba,
        };
        Self {
            film,
            last: None,
            image,
        }
    }

    pub fn picture(&mut self, frame: usize) -> Result<Image> {
        let frame = frame.min(self.film.len() - 1);
        let first = self.film.first(frame);
        let next = match self.last {
            Some(last) if last >= first && last <= frame => last + 1,
            _ => first,
        };
        self.last = None;
        for index in next..=frame {
            let drawn = self.film.draw(index, &mut self.image);
            drawn.with_context(|| format!("picture {index}"))?;
        }
        self.last = Some(frame);
        Ok(self.image.clone())
    }
}

/// How far a film is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reel {
    frame: u32,
    frames: u32,
    rate: u32,
    /// Frames times ticks per second that are still to go by.
    due: u32,
    /// How often it still runs; 0 is without end.
    rounds: u32,
    running: bool,
}

impl Reel {
    pub fn new(film: &Film, rounds: u32) -> Self {
        Self {
            frame: 0,
            frames: film.len() as u32,
            rate: film.rate,
            due: 0,
            rounds,
            running: true,
        }
    }

    /// Whether something can wait for it. At the end the last picture stays.
    pub fn ends(&self) -> bool {
        self.running && self.rounds > 0
    }

    pub fn finish(&mut self) {
        if self.rounds > 0 {
            (self.running, self.frame) = (false, self.frames.saturating_sub(1));
        }
    }

    /// Lets one tick of so many in a second pass.
    pub fn tick(&mut self, ticks_per_second: u32) {
        if !self.running {
            return;
        }
        self.due += self.rate;
        while self.running && self.due >= ticks_per_second {
            self.due -= ticks_per_second;
            if self.frame + 1 < self.frames {
                self.frame += 1;
            } else if self.rounds == 1 {
                self.finish();
            } else {
                self.rounds = self.rounds.saturating_sub(1);
                self.frame = 0;
            }
        }
    }

    pub fn asset(&self, name: &str, key: Option<[u8; 3]>) -> Asset {
        Asset::Reel {
            name: name.to_owned(),
            frame: self.frame,
            key,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A film of two by one pixels.
    fn film(pictures: &[([u8; 2], bool)]) -> Vec<u8> {
        let mut out = vec![0, 0, 0, 0, 8, 30, 1, 0, 2, 0, 0, 0, 1, 0, 0, 0];
        for (index, (pixels, alone)) in pictures.iter().enumerate() {
            let mut picture = vec![0; PALETTE];
            picture[4..7].copy_from_slice(&[0, 0, 200]);
            picture[8..11].copy_from_slice(&[0, 100, 0]);
            picture.extend(pixels);
            if index % 2 == 1 {
                picture = lzss::pack(&picture);
            }
            out.extend((picture.len() as u32 + 8).to_le_bytes());
            out.extend(u32::from(*alone).to_le_bytes());
            out.extend(picture);
        }
        out
    }

    #[test]
    fn pictures_build_on_each_other() {
        let data = film(&[([1, 2], true), ([SAME, 1], false), ([2, SAME], false)]);
        let film = Film::parse(data).unwrap();
        assert_eq!((film.len(), film.rate, film.size), (3, 30, [2, 1]));
        let (red, green) = ([200, 0, 0, 255], [0, 100, 0, 255]);
        let mut reel = Reel::new(&film, 1);
        let mut reader = Reader::new(film);
        assert_eq!(reader.picture(1).unwrap().rgba, [red, red].concat());
        assert_eq!(reader.picture(2).unwrap().rgba, [green, red].concat());
        assert_eq!(reader.picture(0).unwrap().rgba, [red, green].concat());
        assert_eq!(reader.picture(2).unwrap().rgba, [green, red].concat());
        (0..5).for_each(|_| reel.tick(60));
        assert!(reel.ends());
        reel.tick(60);
        assert!(!reel.ends());
        assert_eq!(reel.frame, 2);
    }

    #[test]
    fn broken_films_are_refused() {
        assert!(Film::parse(vec![0; 16]).is_err());
        let mut data = film(&[([1, 2], true)]);
        data.truncate(500);
        let mut reader = Reader::new(Film::parse(data).unwrap());
        assert!(reader.picture(0).is_err());
    }
}
