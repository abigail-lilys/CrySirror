//! System calls that several titles share.

use crate::engine::{Engine, Key, Params, R};
use crate::formats::picture::{self, Kind as Format, Picture, Pixels};
use crate::gfx::Rect;
use crate::memory::{DATA, DATA_SIZE, PALETTE};
use crate::profile::{Game, NONE};

/// Milliseconds between two looks at a held Ctrl key.
const SKIP: u64 = 16;

impl Engine {
    fn decode_picture(&self, name: &str, data: &[u8]) -> Result<Picture, String> {
        let upright = matches!(self.game(), Game::Elle | Game::Koihime);
        let format = Format::of(name, data).ok_or("unknown picture format")?;
        picture::decode(format, data, upright)
    }
    /// A picture that is drawn later.
    pub(crate) fn read_picture(&self, name: &[u8]) -> Option<Picture> {
        let found = self.files.picture(name);
        let pic = found.and_then(|(n, d)| self.decode_picture(&n, &d).ok());
        if pic.is_none() {
            self.note(format!(
                "the picture {} is missing",
                self.files.decode(name)
            ));
        }
        pic
    }
    /// Load a picture into memory and draw it where it says. Gives its place.
    pub(crate) fn show_picture(&mut self, name: &[u8], surface: usize) -> Option<Rect> {
        let Some((found, data)) = self.files.picture(name) else {
            self.note(format!(
                "the picture {} is missing",
                self.files.decode(name)
            ));
            return None;
        };
        let at = self.sl(self.p.longs.picture) as usize;
        if !self.m.load(at, &data) {
            self.note(format!("the picture {found} does not fit"));
        }
        let pic = match self.decode_picture(&found, &data) {
            Ok(p) => p,
            Err(e) => {
                self.note(format!("{found}: {e}"));
                return None;
            }
        };
        let (f, w, column) = (self.p.flags, self.p.words.picture, self.p.column);
        let place = crate::gfx::rect(pic.x, pic.y, pic.w as i32, pic.h as i32);
        if !self.is(f.palette_only) {
            if w != NONE {
                self.set_sw(w, (place.x / column) as u32);
                self.set_sw(w + 1, place.y as u32);
                self.set_sw(w + 2, (place.w / column) as u32);
                self.set_sw(w + 3, place.h as u32);
            }
            self.gfx.draw(surface, &pic, pic.x, pic.y);
        }
        if let (Pixels::Indexed(_, colors), true) = (&pic.pixels, self.is(f.load_palette)) {
            let raw: Vec<u8> = colors
                .iter()
                .flat_map(|&rgb| {
                    let [r, g, b] = self.own.classic.palette_color(rgb);
                    [b, g, r, 0]
                })
                .collect();
            self.m.put(PALETTE, &raw);
        }
        Some(place)
    }
    pub(crate) fn picture_call(&mut self, p: &Params) {
        self.anim.halt_all();
        let surface = self.target();
        self.show_picture(p.s(0), surface);
    }

    /// Wait for a key, or for a time in units of the original's clock.
    pub(crate) async fn wait_call(&mut self, p: &Params) -> R {
        let time = p.or(0, 0);
        if time == 0 {
            loop {
                if self.held(Key::Ctrl) {
                    return self.delay(SKIP).await;
                }
                if self.held(Key::Enter) {
                    return self.release(Key::Enter).await;
                }
                self.peek().await?;
            }
        }
        let end = self.now() + u64::from(time / 4) * 15;
        while self.now() < end && !self.held(Key::Shift) {
            self.peek().await?;
        }
        Ok(())
    }

    /// Copies and fills. The number of the call comes first, then the places.
    pub(crate) fn copy_call(&mut self, p: &Params) {
        self.gfx.copy(p.u(5), p.corners(1), p.u(8), p.at(6));
    }
    pub(crate) fn masked_call(&mut self, p: &Params, mask: u32) {
        self.gfx
            .copy_masked(p.u(5), p.corners(1), p.u(8), p.at(6), mask);
    }
    pub(crate) fn swap_call(&mut self, p: &Params) {
        self.gfx.swap(p.u(5), p.corners(1), p.u(8), p.at(6));
    }
    pub(crate) fn compose_call(&mut self, p: &Params, mask: u32) {
        self.gfx.compose(
            p.u(5),
            p.corners(1),
            p.u(8),
            p.at(6),
            p.u(11),
            p.at(9),
            mask,
        );
    }
    pub(crate) fn blend_call(&mut self, p: &Params) {
        match p.n(9) {
            0 => {}
            a @ 1..=15 => self
                .gfx
                .blend(p.u(5), p.corners(1), p.u(8), p.at(6), a * 16 - 8),
            _ => self.copy_call(p),
        }
    }
    /// Mix by a table in memory, behind its width and height.
    pub(crate) fn blend_table_call(&mut self, p: &Params) {
        let r = p.corners(1);
        if r.w <= 0 || r.h <= 0 {
            return;
        }
        let table = self
            .m
            .get(p.u(9) + 4, (r.w * r.h) as usize)
            .map(<[u8]>::to_vec);
        match table {
            Some(t) => self.gfx.blend_table(p.u(5), r, p.u(8), p.at(6), &t, 15),
            None => self.note("a mixing table is outside of memory"),
        }
    }
    pub(crate) fn invert_call(&mut self, p: &Params) {
        let i = self.target();
        self.gfx.invert(i, p.corners(1));
    }

    /// Which of the areas in a list holds a point.
    pub(crate) fn area_at(&mut self, x: u32, y: u32, list: u32) {
        let answer = self.area_id(x, y, list);
        self.answer_word(answer);
    }
    // Drawing a pointer also queries this table, without writing the answer word.
    pub(crate) fn area_id(&self, x: u32, y: u32, list: u32) -> u32 {
        /// Longest list that is believed.
        const MOST: usize = 4096;
        let mut at = DATA + list as usize;
        let end = (at + MOST * 10).min(DATA + DATA_SIZE);
        loop {
            if at + 10 > end {
                self.note("a list of areas has no end");
                break 0xffff;
            }
            let v = |i: usize| u32::from(self.m.u16(at + i * 2));
            let inside = (v(1)..=v(3)).contains(&x) && (v(2)..=v(4)).contains(&y);
            if v(0) == 0xffff || inside {
                break v(0);
            }
            at += 10;
        }
    }
    pub(crate) fn area_call(&mut self, p: &Params) {
        let list = self.sl(self.p.longs.areas);
        self.area_at(p.n(0), p.n(1), list);
    }
    pub(crate) fn time_call(&mut self) {
        let t = self.civil();
        let all = [
            t.year,
            t.month,
            t.weekday,
            t.day,
            t.hour,
            t.minute,
            t.second.min(59),
        ];
        for (i, v) in all.into_iter().enumerate() {
            self.m.set_word(i, v.into());
        }
    }
    pub(crate) fn key_call(&mut self, p: &Params) {
        let down = Key::of(p.n(0)).is_some_and(|k| self.held(k));
        self.answer(u32::from(down == (p.n(1) != 0)));
    }
    pub(crate) fn length_call(&mut self, p: &Params) {
        self.answer(self.m.text(p.u(0)).len() as u32);
    }
    pub(crate) fn keep_pointer(&mut self) {
        let (x, y) = self.pointer();
        let at = self.p.words.cursor;
        self.set_sw(at, x as u32);
        self.set_sw(at + 1, y as u32);
    }
    pub(crate) fn data_call(&mut self, p: &Params, first: usize) {
        self.load_data(p.s(first), p.n(first + 1));
    }
}

impl Engine {
    pub(crate) fn scene_texture(
        &self,
        name: &[u8],
    ) -> R<crysirror_puppet::cpu_snapshot::SnapshotTexture> {
        let Some(pic) = self.read_picture(name) else {
            return self.fault(format!("missing texture {}", self.files.decode(name)));
        };
        let Pixels::Direct(pixels) = pic.pixels else {
            return self.fault("indexed 3D texture");
        };
        let rgba = pixels
            .into_iter()
            .flat_map(|p| {
                let [a, r, g, b] = p.to_be_bytes();
                [r, g, b, if pic.alpha { a } else { 255 }]
            })
            .collect::<Vec<_>>();
        Ok(crysirror_puppet::cpu_snapshot::SnapshotTexture {
            size: [pic.w as u32, pic.h as u32],
            rgba: rgba.into(),
        })
    }
    pub(crate) fn draw_scene(
        &mut self,
        scene: &crysirror_scene::primitive_scene::Scene,
        size: [u32; 2],
    ) -> R {
        let image = scene
            .render_repeating(size, &|| Ok(()))
            .map_err(|err| crysirror_system35::Stop::Fault(err.to_string()))?;
        let screen = self.gfx.surface(0);
        if screen.w != size[0] as i32 || screen.h != size[1] as i32 {
            return self.fault("3D target dimensions");
        }
        for (p, c) in screen.px.iter_mut().zip(image.rgba.chunks_exact(4)) {
            *p = u32::from_be_bytes([255, c[0], c[1], c[2]]);
        }
        self.gfx.dirty = true;
        Ok(())
    }
}
