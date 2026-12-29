//! Small Flash films in an AFF cover: bitmaps that move, tint and fade.
//!
//! Only what the games use of Flash is here, as in xsystem4 `swf.c` and
//! `parts/flash.c`. Anything else in a film is passed over with a line in the log.
use super::super::{Answer, Canvas, Desk, Outcome, Reader, inflate, int, truth};
use super::{
    Parts,
    faces::look,
    input::Cue,
    shelf::{Shown, Want, find},
    space::{ADD, MULTIPLY, Matrix, NORMAL, SCREEN, Sheet},
};
use crate::assets::Class;
use std::{collections::BTreeMap, sync::Arc};

/// The first 64 bytes are covered with this.
const COVER: [u8; 16] = [
    0xc8, 0xbb, 0x8f, 0xb7, 0xed, 0x43, 0x99, 0x4a, 0xa2, 0x7e, 0x5b, 0xb0, 0x68, 0x18, 0xf8, 0x88,
];

#[derive(Clone, Debug, PartialEq)]
struct Tint {
    multiply: [i32; 4],
    add: [i32; 4],
}
/// A change to what stands at a depth.
#[derive(Clone, Debug, Default, PartialEq)]
struct Place {
    depth: i32,
    character: Option<u16>,
    matrix: Option<[f32; 6]>,
    tint: Option<Tint>,
    blend: Option<u8>,
}
#[derive(Debug)]
enum Tag {
    Show,
    End,
    Place(Place),
    Remove(i32),
    Sound(u16),
    Play,
    Stop,
    Go(i32),
}
/// A rectangle with a bitmap on it, in pixels.
#[derive(Clone, Debug)]
struct Shape {
    bounds: [f32; 4],
    bitmap: u16,
}
#[derive(Debug, Default)]
pub(super) struct Movie {
    size: [i32; 2],
    /// Frames in 256 seconds.
    rate: i32,
    frames: i32,
    tags: Vec<Tag>,
    shapes: BTreeMap<u16, Shape>,
    /// Things with one thing in them.
    groups: BTreeMap<u16, Place>,
    sounds: BTreeMap<u16, Arc<Vec<u8>>>,
    bitmaps: BTreeMap<u16, Arc<Shown>>,
}

/// Numbers of any width, the highest bit first.
struct Bits<'a, 'b> {
    from: &'a mut Reader<'b>,
    byte: u8,
    left: u32,
}
impl<'a, 'b> Bits<'a, 'b> {
    fn new(from: &'a mut Reader<'b>) -> Self {
        Self {
            from,
            byte: 0,
            left: 0,
        }
    }
    fn take(&mut self, count: u32) -> Option<u32> {
        let mut out = 0u32;
        for _ in 0..count {
            if self.left == 0 {
                (self.byte, self.left) = (self.from.byte()?, 8);
            }
            self.left -= 1;
            out = out << 1 | u32::from(self.byte >> self.left & 1);
        }
        Some(out)
    }
    fn signed(&mut self, count: u32) -> Option<i32> {
        let value = self.take(count)?;
        let shift = 32 - count.clamp(1, 32);
        Some((value << shift) as i32 >> shift)
    }
    fn signs<const N: usize>(&mut self, count: u32) -> Option<[i32; N]> {
        let mut out = [0; N];
        for v in &mut out {
            *v = self.signed(count)?;
        }
        Some(out)
    }
    /// Left, right, top, bottom.
    fn rect(&mut self) -> Option<[i32; 4]> {
        let count = self.take(5)?;
        self.signs(count)
    }
    fn matrix(&mut self) -> Option<[f32; 6]> {
        let mut pair = |none: i32| {
            if self.take(1)? == 0 {
                return Some([none; 2]);
            }
            let count = self.take(5)?;
            self.signs::<2>(count)
        };
        let [sx, sy] = pair(1 << 16)?;
        let [r0, r1] = pair(0)?;
        let count = self.take(5)?;
        let [x, y] = self.signs(count)?;
        let whole = |n: i32| n as f32 / 65536.0;
        Some([
            whole(sx),
            whole(r0),
            whole(r1),
            whole(sy),
            x as f32 / 20.0,
            y as f32 / 20.0,
        ])
    }
    fn tint(&mut self) -> Option<Tint> {
        let (add, multiply, count) = (self.take(1)?, self.take(1)?, self.take(4)?);
        let mut four = |has: u32, none: i32| {
            if has == 1 {
                self.signs(count)
            } else {
                Some([none; 4])
            }
        };
        Some(Tint {
            multiply: four(multiply, 256)?,
            add: four(add, 0)?,
        })
    }
}
impl Reader<'_> {
    fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn short(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    fn place(&mut self, third: bool) -> Option<Place> {
        let flags = if third {
            self.short()?
        } else {
            self.byte()?.into()
        };
        let has = |bit: u16| flags & 1 << bit != 0;
        let mut place = Place {
            depth: self.short()?.into(),
            ..Default::default()
        };
        // Clipping and effects of the player have no place here.
        if flags >> 11 != 0 || has(6) || has(7) || has(8) {
            return None;
        }
        if has(1) {
            place.character = Some(self.short()?);
        }
        if has(2) {
            place.matrix = Some(Bits::new(self).matrix()?);
        }
        if has(3) {
            place.tint = Some(Bits::new(self).tint()?);
        }
        if has(4) {
            self.short()?;
        }
        if has(5) {
            self.text()?;
        }
        if has(9) {
            place.blend = Some(self.byte()?);
        }
        Some(place)
    }
    /// A rectangle filled with a bitmap, the only shape there is.
    fn shape(&mut self) -> Option<Shape> {
        let bounds = Bits::new(self).rect()?;
        let mut bitmaps = Vec::new();
        for _ in 0..self.byte()? {
            if !matches!(self.byte()?, 0x41 | 0x43) {
                return None;
            }
            bitmaps.push(self.short()?);
            Bits::new(self).matrix()?;
        }
        if self.byte()? != 0 {
            return None;
        }
        let fill_bits = u32::from(self.byte()? >> 4);
        let mut bits = Bits::new(self);
        let flags = bits.take(6)?;
        if flags >> 3 != 0 || !matches!(flags >> 1 & 3, 1 | 2) {
            return None;
        }
        if flags & 1 != 0 {
            let count = bits.take(5)?;
            bits.signs::<2>(count)?;
        }
        let bitmap = *bitmaps.get(bits.take(fill_bits)?.checked_sub(1)? as usize)?;
        let [left, right, top, bottom] = bounds.map(|n| n as f32 / 20.0);
        Some(Shape {
            bounds: [left, top, right - left, bottom - top],
            bitmap,
        })
    }
    /// A sound without packing, as a WAVE file.
    fn wave(&mut self) -> Option<Vec<u8>> {
        let mut bits = Bits::new(self);
        let (format, rate) = (
            bits.take(4)?,
            [5512u32, 11025, 22050, 44100][bits.take(2)? as usize],
        );
        let (size, channels) = (
            if bits.take(1)? == 1 { 16u16 } else { 8 },
            bits.take(1)? as u16 + 1,
        );
        self.int()?;
        // 0 and 3 both mean plain samples.
        if !matches!(format, 0 | 3) {
            return None;
        }
        let data = self.take(self.bytes.len() - self.at)?;
        let block = size / 8 * channels;
        let mut out = b"RIFF".to_vec();
        out.extend((data.len() as u32 + 36).to_le_bytes());
        out.extend(b"WAVEfmt \x10\0\0\0\x01\0");
        out.extend(channels.to_le_bytes());
        out.extend(rate.to_le_bytes());
        out.extend((rate * u32::from(block)).to_le_bytes());
        out.extend(block.to_le_bytes());
        out.extend(size.to_le_bytes());
        out.extend(b"data");
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(data);
        Some(out)
    }
    /// The kind of the next tag and what is in it.
    fn tag(&mut self) -> Option<(u16, &[u8])> {
        let head = self.short()?;
        let size = if head & 0x3f == 0x3f {
            usize::try_from(self.int()?).ok()?
        } else {
            usize::from(head & 0x3f)
        };
        Some((head >> 6, self.take(size)?))
    }
}
fn bitmap(kind: u16, r: &mut Reader<'_>) -> Option<Canvas> {
    let (format, w, h) = (r.byte()?, r.short()?, r.short()?);
    let size = usize::from(w) * usize::from(h) * 4;
    if format != 5 || size == 0 {
        return None;
    }
    let mut pixels = inflate(&r.bytes[r.at..], size)?;
    for p in pixels.chunks_exact_mut(4) {
        p.rotate_left(1);
        if kind == 20 {
            p[3] = 255;
        }
    }
    Some(Canvas {
        size: [w.into(), h.into()],
        pixels,
    })
}
impl Movie {
    /// Reads a film. Its bitmaps come beside it.
    fn read(file: &[u8]) -> Option<(Self, Vec<(u16, Canvas)>)> {
        let mut r = Reader::new(file);
        r.magic(b"AFF\0")?;
        let [version, size, check] = [r.int()?, r.int()?, r.int()?];
        if version != 1 || size as u32 as usize != file.len() || check != 0x4d2 {
            return None;
        }
        let mut film = file[16..].to_vec();
        film.iter_mut()
            .zip(COVER.into_iter().cycle())
            .take(64)
            .for_each(|(b, c)| *b ^= c);
        let mut body = film.get(8..)?.to_vec();
        match film.get(..3)? {
            b"FWS" => {}
            b"CWS" => {
                let size = u32::from_le_bytes(film[4..8].try_into().ok()?) as usize;
                body = inflate(&body, size.checked_sub(8)?)?;
            }
            _ => return None,
        }
        let mut r = Reader::new(&body);
        let [_, right, _, bottom] = Bits::new(&mut r).rect()?;
        let mut movie = Self {
            size: [right / 20, bottom / 20],
            rate: r.short()?.into(),
            frames: r.short()?.into(),
            ..Default::default()
        };
        let mut bitmaps = Vec::new();
        while let Some((kind, body)) = r.tag() {
            if movie
                .take(kind, &mut Reader::new(body), &mut bitmaps)
                .is_none()
            {
                log::warn!("System4 flash: part of a film cannot be shown, kind {kind}");
            }
            if kind == 0 {
                break;
            }
        }
        Some((movie, bitmaps))
    }
    fn take(
        &mut self,
        kind: u16,
        r: &mut Reader<'_>,
        bitmaps: &mut Vec<(u16, Canvas)>,
    ) -> Option<()> {
        match kind {
            0 => self.tags.push(Tag::End),
            1 => self.tags.push(Tag::Show),
            2 => _ = self.shapes.insert(r.short()?, r.shape()?),
            // The colour behind it, the head of a stream, and the file's attributes.
            9 | 45 | 69 => {}
            12 => self.actions(r)?,
            14 => {
                let id = r.short()?;
                self.sounds.insert(id, Arc::new(r.wave()?));
            }
            15 => self.tags.push(Tag::Sound(r.short()?)),
            20 | 36 => bitmaps.push((r.short()?, bitmap(kind, r)?)),
            26 | 70 => self.tags.push(Tag::Place(r.place(kind == 70)?)),
            28 => self.tags.push(Tag::Remove(r.short()?.into())),
            39 => {
                let id = r.short()?;
                r.short()?;
                while let Some((kind, body)) = r.tag() {
                    if matches!(kind, 26 | 70) {
                        self.groups.insert(id, Reader::new(body).place(kind == 70)?);
                        break;
                    }
                }
            }
            _ => return None,
        }
        Some(())
    }
    fn actions(&mut self, r: &mut Reader<'_>) -> Option<()> {
        while r.at < r.bytes.len() {
            let code = r.byte()?;
            let size = if code < 0x80 { 0 } else { r.short()?.into() };
            let mut body = Reader::new(r.take(size)?);
            match code {
                0x00 => break,
                0x06 => self.tags.push(Tag::Play),
                0x07 => self.tags.push(Tag::Stop),
                0x81 => self.tags.push(Tag::Go(body.short()?.into())),
                // Calls of the page around the film, which there is not.
                0x17 | 0x3d | 0x88 | 0x96 => {}
                _ => return None,
            }
        }
        Some(())
    }
}

#[derive(Clone, Debug)]
struct Thing {
    depth: i32,
    character: u16,
    matrix: [f32; 6],
    tint: Tint,
    blend: u8,
}
impl Thing {
    fn new(depth: i32) -> Self {
        let tint = Tint {
            multiply: [256; 4],
            add: [0; 4],
        };
        Self {
            depth,
            character: 0,
            matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            tint,
            blend: 0,
        }
    }
    fn change(&mut self, place: &Place) {
        if let Some(character) = place.character {
            *self = Self {
                character,
                blend: self.blend,
                ..Self::new(self.depth)
            };
        }
        self.matrix = place.matrix.unwrap_or(self.matrix);
        self.blend = place.blend.unwrap_or(self.blend);
        if let Some(tint) = &place.tint {
            self.tint = tint.clone();
        }
    }
}
/// A film that a part shows.
#[derive(Clone, Debug, Default)]
pub(super) struct Flash {
    pub(super) name: Vec<u8>,
    movie: Option<Arc<Movie>>,
    pub(super) stopped: bool,
    ended: bool,
    elapsed: i32,
    pub(super) frame: i32,
    next: usize,
    things: Vec<Thing>,
}
impl Flash {
    fn new(name: Vec<u8>, movie: Arc<Movie>) -> Self {
        Self {
            name,
            movie: Some(movie),
            ..Default::default()
        }
    }
    fn end(&self) -> i32 {
        self.movie.as_ref().map_or(0, |m| m.frames)
    }
    pub(super) fn size(&self) -> [i32; 2] {
        self.movie.as_ref().map_or([0, 0], |m| m.size)
    }
    /// Goes to a frame, and says whether it was another one. Sounds on the way are
    /// put into `cues`.
    pub(super) fn go(&mut self, mut frame: i32, cues: &mut Vec<Cue>) -> bool {
        let Some(movie) = self.movie.clone().filter(|_| self.frame != frame) else {
            return false;
        };
        let mut jumps = 0;
        let back = |film: &mut Self, frame: i32| {
            if film.frame > frame {
                (film.frame, film.next) = (0, 0);
                film.things.clear();
            }
        };
        back(self, frame);
        while let Some(tag) = movie.tags.get(self.next).filter(|_| self.frame < frame) {
            self.next += 1;
            match tag {
                Tag::Show => self.frame += 1,
                Tag::End | Tag::Stop => self.ended = true,
                Tag::Play => self.ended = false,
                Tag::Go(to) => {
                    jumps += 1;
                    if jumps < 100 {
                        frame = (*to).max(1);
                        back(self, frame);
                    }
                }
                Tag::Sound(id) => cues.extend(movie.sounds.get(id).map(|s| Cue::Wave(s.clone()))),
                Tag::Remove(depth) => self.things.retain(|t| t.depth != *depth),
                Tag::Place(place) => {
                    let at = self.things.partition_point(|t| t.depth < place.depth);
                    if self.things.get(at).is_none_or(|t| t.depth != place.depth) {
                        if place.character.is_none() {
                            continue;
                        }
                        self.things.insert(at, Thing::new(place.depth));
                    }
                    self.things[at].change(place);
                }
            }
        }
        true
    }
    pub(super) fn step(&mut self, passed: i32, cues: &mut Vec<Cue>) -> bool {
        let rate = self.movie.as_ref().map_or(0, |m| i64::from(m.rate));
        if rate <= 0 || self.ended || self.stopped {
            return false;
        }
        self.elapsed = self.elapsed.saturating_add(passed);
        let frames = i64::from(self.elapsed) * rate / 256_000;
        if frames <= 0 {
            return false;
        }
        self.elapsed -= (frames * 256_000 / rate) as i32;
        self.go(self.frame.saturating_add(frames as i32), cues)
    }
    /// What shows, from the lowest to the highest.
    pub(super) fn sheets(
        &self,
        root: Matrix,
        alpha: f32,
        add: [u8; 3],
        multiply: [u8; 3],
    ) -> Vec<Sheet> {
        let mut out = Vec::new();
        let Some(movie) = &self.movie else {
            return out;
        };
        let place = |[a, b, c, d, x, y]: [f32; 6]| {
            Matrix([
                [a, b, 0.0, 0.0],
                [c, d, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [x, y, 0.0, 1.0],
            ])
        };
        for thing in &self.things {
            let (mut matrix, mut tint, mut character) = (
                root.then(place(thing.matrix)),
                thing.tint.clone(),
                thing.character,
            );
            if let Some(inner) = movie.groups.get(&character) {
                let mut one = Thing::new(0);
                one.change(inner);
                matrix = matrix.then(place(one.matrix));
                tint.add = [0, 1, 2, 3].map(|i| tint.add[i] + one.tint.add[i]);
                tint.multiply = [0, 1, 2, 3].map(|i| tint.multiply[i] * one.tint.multiply[i] / 256);
                character = one.character;
            }
            let Some((shape, picture)) = movie
                .shapes
                .get(&character)
                .and_then(|s| Some((s, movie.bitmaps.get(&s.bitmap)?)))
            else {
                continue;
            };
            let size = picture.size.map(|n| n as f32);
            let [x, y, w, h] = shape.bounds;
            out.push(Sheet {
                picture: picture.clone(),
                crop: [0, 0, size[0] as i32, size[1] as i32],
                place: matrix.moved(x, y).scaled(w / size[0], h / size[1]).flat(),
                alpha: alpha * tint.multiply[3] as f32 / 256.0,
                add: [0, 1, 2].map(|i| (f32::from(add[i]) + tint.add[i] as f32) / 255.0),
                multiply: [0, 1, 2]
                    .map(|i| f32::from(multiply[i]) / 255.0 * tint.multiply[i] as f32 / 256.0),
                filter: match thing.blend {
                    3 => MULTIPLY,
                    4 => SCREEN,
                    8 => ADD,
                    _ => NORMAL,
                },
            });
        }
        out
    }
}

impl Parts {
    pub(super) fn flash_called(
        &mut self,
        desk: &mut Desk<'_>,
        name: &[u8],
    ) -> Outcome<Option<Flash>> {
        let Some(number) = find(desk, Class::Flash, name)? else {
            return Ok(None);
        };
        if let Some(movie) = self
            .shelf
            .flashes
            .get(&number)
            .and_then(std::sync::Weak::upgrade)
        {
            return Ok(Some(Flash::new(name.to_vec(), movie)));
        }
        let movie = self.shelf.once(desk, Want::Flash(number), |shelf, desk| {
            let Some(bytes) = desk.numbered(Class::Flash, number)? else {
                return Ok(None);
            };
            let read = desk.work(move |_| Ok(std::sync::Mutex::new(Movie::read(&bytes))))?;
            let Some((mut movie, bitmaps)) = read.lock().ok().and_then(|mut read| read.take())
            else {
                log::warn!("System4 parts: film {number} cannot be read");
                return Ok(None);
            };
            for (id, bitmap) in bitmaps {
                movie.bitmaps.insert(id, shelf.show_canvas(desk, bitmap)?);
            }
            let movie = Arc::new(movie);
            shelf.flashes.insert(number, Arc::downgrade(&movie));
            Ok(Some(movie))
        })?;
        Ok(movie
            .as_ref()
            .clone()
            .map(|movie| Flash::new(name.to_vec(), movie)))
    }
    pub(super) fn flashes(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        if name == "ExistsFlashFile" {
            return truth(find(desk, Class::Flash, &desk.text(0)?)?.is_some());
        }
        let what = match name.split_once("PartsFlash") {
            Some(("Set", "")) => "Set",
            Some(("Set", "AndStop")) => "SetAndStop",
            Some(("Is", "End")) => "IsEnd",
            Some(("Get", "CurrentFrameNumber")) => "Frame",
            Some(("Get", "EndFrame")) => "End",
            Some(("Back", "BeginFrame")) => "Back",
            Some(("Step", "FinalFrame")) => "Final",
            Some((what @ ("Stop" | "Start" | "GoFrame"), "")) => what,
            _ => return Ok(None),
        };
        let Some(look) = look(desk, desk.count().saturating_sub(1))? else {
            return truth(false);
        };
        let number = desk.int(0)?;
        if let "Set" | "SetAndStop" = what {
            let file = desk.text(1)?;
            let found = self.flash_called(desk, &file)?;
            let open = found.is_some();
            let mut film = found.unwrap_or_default();
            if what == "Set" {
                film.go(1, &mut self.cues);
            } else {
                film.stopped = true;
            }
            let size = film.size();
            let part = self.scene.part(number);
            *part.flash(look) = film;
            if open {
                part.resize(look, size);
            }
            return truth(open);
        }
        let film = self.scene.part(number).flash(look);
        match what {
            "IsEnd" => return truth(film.movie.is_some() && film.frame == film.end()),
            "Frame" => return int(film.frame),
            "End" => return int(film.end()),
            _ if film.movie.is_none() => return truth(false),
            "Stop" => film.stopped = true,
            "Start" => film.stopped = false,
            _ => {
                let to = match what {
                    "Back" => 1,
                    "Final" => film.end(),
                    _ => desk.int(1)?,
                };
                film.ended &= what != "Back";
                film.go(to, &mut self.cues);
                film.elapsed = 0;
            }
        }
        truth(true)
    }
}
