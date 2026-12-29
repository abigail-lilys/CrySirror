//! Pictures from the archive: where they go and what they do to the palette.

use std::collections::VecDeque;
use std::rc::Rc;

use crate::engine::{Engine, R};
use crate::io::{Kind, Picture, PictureKind, Pixels};
use crate::raster::{Image, Rect, rgb};
use crate::vars::Slot;

/// How J commands move the next pictures.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Placing {
    #[default]
    Own,
    AtOnce,
    OffsetOnce,
    At,
    Offset,
}

const CACHE_BYTES: usize = 24 << 20;

pub(crate) struct CgState {
    pub bank: i32,
    /// Bit 0 draws, bit 1 shows the palette, bit 2 takes it over.
    pub flags: i32,
    pub counts: Option<Slot>,
    pub light: i32,
    placing: (Placing, i32, i32),
    kept: (Placing, i32, i32),
    cache: VecDeque<(usize, Rc<Picture>)>,
    cached: usize,
}

impl Default for CgState {
    fn default() -> Self {
        Self {
            bank: -1,
            flags: 7,
            counts: None,
            light: 255,
            placing: Default::default(),
            kept: Default::default(),
            cache: VecDeque::new(),
            cached: 0,
        }
    }
}

impl CgState {
    pub fn reset(&mut self) {
        let (cache, cached) = (std::mem::take(&mut self.cache), self.cached);
        *self = Self {
            cache,
            cached,
            ..Self::default()
        };
    }
    fn place(&mut self, x: i32, y: i32, how: Placing) {
        let lasting = matches!(self.placing.0, Placing::At | Placing::Offset);
        if matches!(how, Placing::AtOnce | Placing::OffsetOnce) && lasting {
            self.kept = self.placing;
        }
        self.placing = (how, x, y);
    }
    fn position(&self, p: &Picture) -> (i32, i32) {
        let (how, x, y) = self.placing;
        match how {
            Placing::Own => (p.x, p.y),
            Placing::AtOnce | Placing::At => (x, y),
            Placing::OffsetOnce | Placing::Offset => (p.x + x, p.y + y),
        }
    }
    fn placed(&mut self) {
        if matches!(self.placing.0, Placing::AtOnce | Placing::OffsetOnce) {
            self.placing = std::mem::take(&mut self.kept);
        }
    }
}

fn size_of(p: &Picture) -> usize {
    let n = (p.width * p.height) as usize;
    let color = match p.pixels {
        Pixels::Indexed(_) => 1,
        Pixels::High(_) => 2,
        Pixels::True(_) => 3,
    };
    n * (color + usize::from(p.alpha.is_some()))
}

/// The same picture as 32-bit colour. An 8-bit one can serve as alpha.
pub(crate) fn to_image(p: &Picture, as_alpha: bool) -> Image {
    let mut out = Image::new(p.width, p.height, 0xff00_0000);
    match &p.pixels {
        Pixels::Indexed(v) if as_alpha => {
            out.px
                .iter_mut()
                .zip(v)
                .for_each(|(t, &a)| *t = u32::from(a) << 24 | 0xff_ffff);
            return out;
        }
        Pixels::Indexed(v) => {
            if let Some(pal) = &p.palette {
                for (t, &i) in out.px.iter_mut().zip(v) {
                    let [r, g, b] = pal[i as usize];
                    *t = 0xff00_0000 | rgb(r, g, b);
                }
            }
        }
        Pixels::High(v) => {
            out.px
                .iter_mut()
                .zip(v)
                .for_each(|(t, &c)| *t = 0xff00_0000 | crate::raster::from565(c.into()));
        }
        Pixels::True(v) => {
            out.px
                .iter_mut()
                .zip(v.chunks_exact(3))
                .for_each(|(t, c)| *t = 0xff00_0000 | rgb(c[0], c[1], c[2]));
        }
    }
    if let Some(alpha) = &p.alpha {
        out.px
            .iter_mut()
            .zip(alpha)
            .for_each(|(t, &a)| *t = *t & 0xff_ffff | u32::from(a) << 24);
    }
    out
}

impl Engine {
    /// Picture `no`, counted from zero.
    pub(crate) fn load_picture(&mut self, no: usize) -> Option<Rc<Picture>> {
        if let Some(i) = self.cg.cache.iter().position(|c| c.0 == no) {
            let hit = self.cg.cache.remove(i)?;
            let p = hit.1.clone();
            self.cg.cache.push_back(hit);
            return Some(p);
        }
        let Some(data) = self.files.read(Kind::Graphics, no) else {
            self.warn(format!("picture {} is missing", no + 1));
            return None;
        };
        if let Some(counts) = self.cg.counts {
            let slot = counts.at(no + 1);
            let n = self.v.get(slot);
            self.v.set(slot, n.wrapping_add(1));
        }
        let picture = match self.codecs.picture(&data) {
            Ok(p) => Rc::new(p),
            Err(e) => {
                self.warn(format!("picture {} does not decode: {e}", no + 1));
                return None;
            }
        };
        let deep = matches!(picture.pixels, Pixels::High(_) | Pixels::True(_))
            && picture.kind != PictureKind::Qnt;
        if deep && self.gfx.depth() == 8 {
            self.warn("a true-colour picture on an indexed surface");
            return None;
        }
        self.cg.cached += size_of(&picture);
        self.cg.cache.push_back((no, picture.clone()));
        while self.cg.cached > CACHE_BYTES && self.cg.cache.len() > 1 {
            if let Some((_, old)) = self.cg.cache.pop_front() {
                self.cg.cached -= size_of(&old);
            }
        }
        Some(picture)
    }

    /// The G commands. `key` is a palette index to leave out, or -1.
    pub(crate) fn draw_cg(&mut self, no: i32, key: i32) {
        if no == 0 {
            self.cg.placed();
            return;
        }
        let Some(p) = self.load_picture(no as usize - 1) else {
            return;
        };
        let own_bank = p.kind == PictureKind::Vsp;
        let bank = own_bank.then(|| {
            if self.cg.bank < 0 {
                p.bank as u8 & 15
            } else {
                self.cg.bank as u8 & 15
            }
        });
        let key = match bank {
            Some(b) if key != -1 => key | i32::from(b) << 4,
            _ => key,
        };
        if self.cg.flags & 4 != 0 {
            if let Some(pal) = &p.palette {
                match p.kind {
                    PictureKind::Vsp => self
                        .gfx
                        .set_colors(usize::from(bank.unwrap_or(0)) << 4, &pal[..16]),
                    PictureKind::Pms8 => {
                        if p.bank & 1 != 0 {
                            self.gfx.set_colors(10, &pal[10..16]);
                        }
                        if p.bank & 0x8000 != 0 {
                            self.gfx.set_colors(240, &pal[240..246]);
                        }
                        for i in (1..15).filter(|i| p.bank >> i & 1 != 0) {
                            self.gfx.set_colors(i * 16, &pal[i * 16..][..16]);
                        }
                    }
                    PictureKind::Bmp8 => self.gfx.set_colors(10, &pal[10..246]),
                    _ => {}
                }
            }
        }
        if self.cg.flags & 2 != 0 && matches!(p.pixels, Pixels::Indexed(_)) {
            self.gfx.activate_colors(0, 256);
        }
        if self.cg.flags & 1 != 0 {
            let (x, y) = self.cg.position(&p);
            if let Some(alpha) = &p.alpha {
                self.gfx.alpha_put(x, y, p.width, p.height, alpha);
            }
            self.gfx
                .picture(&p, bank, x, y, self.cg.light, key, key != -1);
            self.gfx.update(Rect::new(x, y, p.width, p.height));
        }
        self.cg.placed();
    }

    /// GX: colour from one picture and shadow from another.
    fn draw_cg_shadow(&mut self, no: i32, shadow: i32) {
        let color = if no > 0 {
            match self.load_picture(no as usize - 1) {
                Some(p) if p.kind == PictureKind::Pms16 => Some(p),
                Some(_) => return self.warn("GX needs a 16-bit picture"),
                None => return,
            }
        } else {
            None
        };
        let Some(alpha) = self.load_picture(shadow as usize - 1) else {
            return;
        };
        let (PictureKind::Pms8, Pixels::Indexed(values)) = (alpha.kind, &alpha.pixels) else {
            return self.warn("GX needs an 8-bit shadow");
        };
        let (x, y) = self.cg.position(&alpha);
        self.gfx.alpha_put(x, y, alpha.width, alpha.height, values);
        if let Some(p) = color {
            let (x, y) = self.cg.position(&p);
            self.gfx.picture(&p, None, x, y, self.cg.light, -1, true);
            self.gfx.update(Rect::new(x, y, p.width, p.height));
        }
        self.cg.placed();
    }

    pub(crate) fn cmd_g(&mut self) -> R {
        match self.byte()? {
            0 => {
                let no = self.value()?;
                self.draw_cg(no, -1);
            }
            1 => {
                let [no, key] = self.values()?;
                self.draw_cg(no, key);
            }
            b'S' => {
                let no = self.value()?;
                let to = self.var()?;
                if no > 0 {
                    let r = self
                        .load_picture(no as usize - 1)
                        .map_or(Rect::default(), |p| {
                            let (x, y) = self.cg.position(&p);
                            Rect::new(x, y, p.width, p.height)
                        });
                    for (i, v) in [r.x, r.y, r.w, r.h].into_iter().enumerate() {
                        self.put(to.at(i), v);
                    }
                }
            }
            b'X' => {
                let [no, shadow] = self.values()?;
                if shadow > 0 {
                    self.draw_cg_shadow(no, shadow);
                }
            }
            c => return self.fault(format!("unknown command G{c:02x}")),
        }
        Ok(())
    }

    pub(crate) fn cmd_j(&mut self) -> R {
        let how = match self.byte()? {
            0 => Placing::AtOnce,
            1 => Placing::OffsetOnce,
            2 => Placing::At,
            3 => Placing::Offset,
            4 => {
                self.cg.place(0, 0, Placing::Own);
                return Ok(());
            }
            c => return self.fault(format!("unknown command J{c}")),
        };
        let [x, y] = self.values()?;
        self.cg.place(x, y, how);
        Ok(())
    }

    /// LC: a picture from a loose file.
    pub(crate) fn cmd_lc(&mut self, end: u8) -> R {
        let [x, y] = self.values()?;
        let name = self.string(end)?;
        let name = self.file_name(&name);
        let Some(data) = self.open_loose(&name) else {
            self.set_rnd(255);
            return Ok(());
        };
        self.cg.place(x, y, Placing::AtOnce);
        match self.codecs.picture(&data) {
            Ok(p)
                if matches!(
                    p.kind,
                    PictureKind::Bmp8 | PictureKind::Bmp24 | PictureKind::Jpeg
                ) =>
            {
                if let (Pixels::Indexed(_), Some(pal)) = (&p.pixels, &p.palette) {
                    if self.cg.flags & 4 != 0 {
                        self.gfx.set_colors(10, &pal[10..246]);
                    }
                    if self.cg.flags & 2 != 0 {
                        self.gfx.activate_colors(0, 256);
                    }
                }
                if self.cg.flags & 1 != 0 {
                    let (x, y) = self.cg.position(&p);
                    self.gfx.picture(&p, None, x, y, self.cg.light, -1, false);
                    self.gfx.update(Rect::new(x, y, p.width, p.height));
                    self.cg.placed();
                }
            }
            Ok(_) => self.warn("LC names a picture of another kind"),
            Err(e) => self.warn(format!("a loose picture does not decode: {e}")),
        }
        self.set_rnd(0);
        Ok(())
    }
}
