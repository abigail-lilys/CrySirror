//! Drawing helpers of single titles: ShGraph's animation player and the tile
//! map of oujimisc.

use crate::engine::{Engine, R};
use crate::io::Kind;
use crate::raster::{Rect, rgb};
use crate::sound::wave_slot;
use crate::vars::Slot;

const SLOTS: usize = 40;
/// Offsets are stored around this value.
const ZERO: i32 = 10_000;

/// Where the pictures of one animation are.
#[derive(Clone, Copy, Default)]
struct Strip {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    columns: i32,
    rows: i32,
    key: u32,
}

/// A place on the screen that animations run at.
#[derive(Clone, Copy)]
struct Place {
    x: Slot,
    y: Slot,
    offset: (i32, i32),
    step: (i32, i32),
    /// Frames planned so far.
    frames: i32,
    /// The run added last.
    last: usize,
}

const NOWHERE: Place = Place {
    x: Slot::NONE,
    y: Slot::NONE,
    offset: (0, 0),
    step: (0, 0),
    frames: 0,
    last: 0,
};

/// Part of the plan: one strip at one place for a number of frames.
#[derive(Clone, Copy)]
struct Turn {
    strip: usize,
    place: usize,
    from: i32,
    left: i32,
    picture: Slot,
    sound: i32,
}

const IDLE: Turn = Turn {
    strip: 0,
    place: 0,
    from: 0,
    left: 0,
    picture: Slot::NONE,
    sound: 0,
};

pub(super) struct Anime {
    strips: [Strip; SLOTS],
    places: [Place; SLOTS],
    turns: [Turn; SLOTS],
    area: Rect,
    back: (Rect, i32, i32),
}

impl Default for Anime {
    fn default() -> Self {
        Self {
            strips: [Strip::default(); SLOTS],
            places: [NOWHERE; SLOTS],
            turns: [IDLE; SLOTS],
            area: Rect::default(),
            back: (Rect::default(), 0, 0),
        }
    }
}

fn index(no: i32) -> Option<usize> {
    (1..=SLOTS as i32).contains(&no).then(|| no as usize - 1)
}

impl Engine {
    pub(super) async fn call_graph(&mut self, name: &str) -> R<bool> {
        match name {
            "Init" => {
                self.value()?;
            }
            // The first only recolours equal pixels; the sources describe it
            // by name alone.
            "ChangeEquColor" | "ChangeNotColor" => {
                let [x, y, w, h] = self.values()?;
                let [from, to] = self.vars()?;
                self.value()?;
                let [from, to] = [from, to].map(|s| {
                    let c = self.v.copy_out(s, 3);
                    self.gfx.pack(rgb(c[0] as u8, c[1] as u8, c[2] as u8))
                });
                let equal = name == "ChangeEquColor";
                if let (Some(r), true) = (
                    self.gfx.clip_rect(Rect::new(x, y, w, h)),
                    self.gfx.depth() != 8,
                ) {
                    for y in r.y..r.bottom() {
                        for p in self.gfx.surface.raw.span(r.x, y, r.w) {
                            if (*p == from) == equal {
                                *p = to;
                            }
                        }
                    }
                }
                self.dll.shadow_hack |= !equal;
            }
            "ResetAnimeData" => {
                let no = self.value()?;
                let a = &mut self.dll.anime;
                match index(no) {
                    Some(n) => (a.strips[n], a.places[n]) = (Strip::default(), NOWHERE),
                    None => (a.strips, a.places) = ([Strip::default(); SLOTS], [NOWHERE; SLOTS]),
                }
                a.turns = [IDLE; SLOTS];
            }
            "SetAnimeSrc" => {
                let [no, x, y, w, h, columns, rows] = self.values()?;
                let key = self.var()?;
                let c = self.v.copy_out(key, 3);
                if let Some(n) = index(no) {
                    let key = rgb(c[0] as u8, c[1] as u8, c[2] as u8);
                    self.dll.anime.strips[n] = Strip {
                        x,
                        y,
                        w,
                        h,
                        columns: columns.max(1),
                        rows,
                        key,
                    };
                }
            }
            "SetAnimeDst" => {
                let no = self.value()?;
                let [x, y] = self.vars()?;
                let [ox, oy, sx, sy] = self.values()?;
                if let Some(n) = index(no) {
                    let offset = (ox - ZERO, oy - ZERO);
                    self.dll.anime.places[n] = Place {
                        x,
                        y,
                        offset,
                        step: (sx - ZERO, sy - ZERO),
                        ..NOWHERE
                    };
                }
            }
            "AddAnimeData" => {
                let [no, strip, place, count] = self.values()?;
                let picture = self.var()?;
                let sound = self.value()?;
                let a = &mut self.dll.anime;
                let free = a.turns.iter().position(|t| t.left == 0 && t.sound == 0);
                if let (Some(n), Some(i)) = (index(no), free) {
                    let p = &mut a.places[n];
                    let from = p.frames;
                    p.frames += count;
                    if count != 0 {
                        p.last = i;
                    }
                    let (strip, place) = (strip as usize - 1, place as usize - 1);
                    a.turns[i] = Turn {
                        strip,
                        place,
                        from,
                        left: count,
                        picture,
                        sound,
                    };
                }
            }
            "AddAnimeRemain" => {
                let no = self.value()?;
                let a = &mut self.dll.anime;
                let longest = a.places.iter().map(|p| p.frames).max().unwrap_or(0);
                if let Some(n) = index(no) {
                    let p = &mut a.places[n];
                    a.turns[p.last].left += longest - p.frames;
                    p.frames = longest;
                }
            }
            "SetAnimeRect" => {
                let [x, y, w, h] = self.values()?;
                self.dll.anime.area = Rect::new(x, y, w, h);
            }
            "SetAnimeBack" => {
                let [x, y, w, h, dx, dy] = self.values()?;
                self.dll.anime.back = (Rect::new(x, y, w, h), dx, dy);
            }
            "PlayAnimeData" => {
                let [frames, wait, _, _, _, _] = self.values()?;
                self.play_anime(frames, wait * 10).await?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    async fn play_anime(&mut self, frames: i32, ms: i32) -> R {
        let longest = self
            .dll
            .anime
            .places
            .iter()
            .map(|p| p.frames)
            .max()
            .unwrap_or(0);
        for frame in 0..if frames == 0 { longest } else { frames } {
            let start = self.now();
            let mut drawn = false;
            for i in 0..SLOTS {
                let t = self.dll.anime.turns[i];
                if frame < t.from {
                    continue;
                }
                if t.left != 0 && !drawn {
                    drawn = true;
                    let (s, x, y) = self.dll.anime.back;
                    self.gfx.copy(s, x, y);
                }
                if t.sound != 0 {
                    let slot = wave_slot(t.sound % 256);
                    if t.sound > 255 {
                        self.stop_wave(slot, 0);
                    }
                    self.play_wave(slot, 1);
                    self.dll.anime.turns[i].sound = 0;
                }
                if t.left != 0 {
                    self.draw_turn(t);
                    self.dll.anime.turns[i].left -= 1;
                }
            }
            if drawn {
                self.gfx.update(self.dll.anime.area);
            }
            let left = i64::from(ms) - (self.now() - start) as i64;
            self.sleep(left.max(0)).await?;
        }
        Ok(())
    }
    fn draw_turn(&mut self, t: Turn) {
        let a = &self.dll.anime;
        let (Some(&s), Some(&p)) = (a.strips.get(t.strip), a.places.get(t.place)) else {
            return;
        };
        let area = a.area;
        let n = i32::from(self.v.get(t.picture));
        let at = |slot: Slot, offset: i32, v: &crate::vars::Vars| {
            let to = i32::from(v.get(slot)) + offset;
            if to > ZERO { 0 } else { to }
        };
        let (x, y) = (at(p.x, p.offset.0, &self.v), at(p.y, p.offset.1, &self.v));
        let columns = s.columns.max(1);
        let from = Rect::new(s.x + n % columns * s.w, s.y + n / columns * s.h, s.w, s.h);
        self.gfx.copy_except(from, area.x + x, area.y + y, s.key);
        for (slot, step) in [(p.x, p.step.0), (p.y, p.step.1)] {
            let to = i32::from(self.v.get(slot)) + step;
            self.put(slot, if to as u16 as i32 >= ZERO { 0 } else { to });
        }
        self.put(t.picture, if n + 1 >= columns * s.rows { 0 } else { n + 1 });
    }

    pub(super) fn call_ouji(&mut self, name: &str) -> R<bool> {
        match name {
            "MakeMapInit" => {
                self.value()?;
            }
            "TempMapInit" => {
                self.values::<2>()?;
            }
            "MakeMapSetParam" => {
                let [layers, w, h, stride] = self.values()?;
                if layers == LAYERS as i32 {
                    let m = &mut self.dll.ouji;
                    (m.window, m.stride) = ((w, h), stride);
                    m.chips.clear();
                } else {
                    self.warn(format!("oujimisc map with {layers} layers"));
                }
            }
            "MakeMapSetChipParam" => {
                let [x, y, w, h, _] = self.values()?;
                if self.dll.ouji.chips.len() < LAYERS {
                    self.dll.ouji.chips.push(Rect::new(x, y, w, h));
                }
            }
            "MakeMapDraw" => {
                let [_, dx, dy, px, py] = self.values()?;
                let cells: [Slot; LAYERS] = self.vars()?;
                self.draw_ouji(dx, dy, px, py, cells);
            }
            "DrawNumber" => {
                let [_, x, y, w, h, dx, dy, n] = self.values()?;
                for (i, c) in format!("{n:5}")
                    .bytes()
                    .enumerate()
                    .filter(|(_, c)| *c != b' ')
                {
                    let from = Rect::new(x + i32::from(c - b'0') * w, y, w, h);
                    self.gfx.copy_shadow(from, dx + i as i32 * w, dy, 255);
                }
            }
            "TempMapCreateShadow" => {
                for i in 0..MAPS {
                    if let Some(d) = self.files.read(Kind::Data, i) {
                        let mut words: Vec<u16> = d
                            .chunks_exact(2)
                            .map(|b| u16::from_le_bytes([b[0], b[1]]))
                            .collect();
                        words.resize(MAP_WORDS, 0);
                        self.dll.ouji.maps[i] = Some(words);
                    }
                }
            }
            "TempMapLoadToShadow" | "TempMapSaveToShadow" => {
                let map = self.value()? as usize;
                let cells: [Slot; LAYERS] = self.vars()?;
                let count = self.value()? as usize;
                if cells.iter().any(|s| s.page == 0)
                    || self.dll.ouji.maps.get(map).is_none_or(Option::is_none)
                {
                    self.warn(format!("oujimisc.{name} without a map or an array"));
                    return Ok(true);
                }
                let load = name == "TempMapLoadToShadow";
                for (i, slot) in cells.into_iter().enumerate() {
                    let Some(Some(m)) = self.dll.ouji.maps.get_mut(map) else {
                        break;
                    };
                    let words = m.get_mut(i * count..).unwrap_or(&mut []);
                    let n = count.min(words.len());
                    if load {
                        self.v.copy_in(slot, &words[..n]);
                    } else {
                        words[..n].copy_from_slice(&self.v.copy_out(slot, n));
                    }
                }
            }
            "TempMapFileSave" => {
                let no = self.value()?;
                let mut out = Vec::new();
                for (i, words) in self.dll.ouji.maps.iter().enumerate() {
                    let Some(words) = words else { continue };
                    let raw: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
                    let packed = self.codecs.deflate(&raw);
                    out.extend_from_slice(&(packed.len() as u32).to_le_bytes());
                    out.extend_from_slice(&(i as u32).to_le_bytes());
                    out.extend_from_slice(&packed);
                }
                self.store.save(&ouji_file(no), &out);
            }
            "TempMapFileLoad" => {
                let no = self.value()?;
                match self.store.load(&ouji_file(no)) {
                    Some(d) => self.load_ouji(&d),
                    None => self.warn("the map save is missing"),
                }
            }
            "CalcMoveDiffer" => {
                let [dx, dy] = self.vars()?;
                let [left, up, right, down] = self.values()?;
                let step = self.var()?;
                let length = self.value()?.max(1);
                let t = i32::from(self.v.get(step)).min(length);
                let (go, back) = (|n: i32| n * t / length, |n: i32| n - n * t / length);
                let to = match (left, up, right, down) {
                    (n, ..) if n != 0 => Some((back(n), 0)),
                    (_, n, ..) if n != 0 => Some((0, back(n))),
                    (_, _, n, _) if n != 0 => Some((go(n), 0)),
                    (.., n) if n != 0 => Some((0, go(n))),
                    _ => None,
                };
                if let Some((x, y)) = to {
                    self.put(dx, x);
                    self.put(dy, y);
                }
                self.put(step, (t >= length).into());
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn draw_ouji(&mut self, dx: i32, dy: i32, px: i32, py: i32, cells: [Slot; LAYERS]) {
        let &[ground, over, cover] = self.dll.ouji.chips.as_slice() else {
            return;
        };
        let ((w, h), stride) = (self.dll.ouji.window, self.dll.ouji.stride);
        for y in 0..h {
            for x in 0..w {
                let at = ((y + py) * stride + x + px) as usize;
                let [a, b, c] =
                    cells.map(|s| i32::from(self.v.tail(s).get(at).copied().unwrap_or(0)));
                let chip = |r: Rect, n: i32| {
                    (
                        Rect::new(r.x + n * r.w, r.y, r.w, r.h),
                        dx + x * r.w,
                        dy + y * r.h,
                    )
                };
                if c != 0 {
                    let (r, x, y) = chip(cover, c);
                    self.gfx.copy(r, x, y);
                } else {
                    let (r, x, y) = chip(ground, a);
                    self.gfx.copy(r, x, y);
                    let (r, x, y) = chip(over, b);
                    self.gfx.copy_shadow(r, x, y, 255);
                }
            }
        }
    }
    fn load_ouji(&mut self, d: &[u8]) {
        let mut at = 0;
        while at + 8 <= d.len() {
            let (size, map) = (
                crate::script::le32(d, at) as usize,
                crate::script::le32(d, at + 4) as usize,
            );
            let raw = d
                .get(at + 8..at + 8 + size)
                .and_then(|z| self.codecs.inflate(z, MAP_WORDS * 2));
            let (Some(raw), Some(Some(m))) = (raw, self.dll.ouji.maps.get_mut(map)) else {
                return self.warn("the map save is damaged");
            };
            for (t, b) in m.iter_mut().zip(raw.chunks_exact(2)) {
                *t = u16::from_le_bytes([b[0], b[1]]);
            }
            at += 8 + size;
        }
    }
}

const MAPS: usize = 16;
const LAYERS: usize = 3;
const MAP_WORDS: usize = 128 * 128 * LAYERS;

/// Field maps of the one title that uses oujimisc.
#[derive(Default)]
pub(super) struct Ouji {
    maps: [Option<Vec<u16>>; MAPS],
    chips: Vec<Rect>,
    window: (i32, i32),
    stride: i32,
}

fn ouji_file(no: i32) -> String {
    format!("王子_M{no}.asd")
}
