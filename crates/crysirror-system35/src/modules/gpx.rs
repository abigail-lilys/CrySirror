//! Gpx: numbered 32-bit work surfaces with separate colour and alpha planes.
//! Number zero is the script's own surface.

use crate::cg::to_image;
use crate::effects::{Effect, Transition};
use crate::engine::{Engine, R};
use crate::io::PictureKind;
use crate::raster::{Image, Rect, clip_copy, mix};

const SHEETS: usize = 256;

struct Sheet {
    image: Image,
    color: bool,
    alpha: bool,
}

pub(super) struct Sheets {
    all: Vec<Option<Sheet>>,
    /// The number freed last is the next to be used.
    next: usize,
}

impl Default for Sheets {
    fn default() -> Self {
        Self {
            all: (0..SHEETS).map(|_| None).collect(),
            next: 1,
        }
    }
}

const ALPHA: u32 = 0xff00_0000;

fn keep_alpha(t: u32, color: u32) -> u32 {
    t & ALPHA | color & 0xff_ffff
}
fn with_alpha(t: u32, a: u32) -> u32 {
    t & 0xff_ffff | a << 24
}
fn add(a: u32, b: u32) -> u32 {
    let one = |shift: u32| ((a >> shift & 255) + (b >> shift & 255)).min(255) << shift;
    one(16) | one(8) | one(0)
}

impl Engine {
    fn new_sheet(&mut self, sheet: Sheet) -> i32 {
        let s = &mut self.dll.sheets;
        let free = Some(s.next)
            .filter(|&n| s.all[n].is_none())
            .or_else(|| (1..SHEETS).find(|&n| s.all[n].is_none()));
        match free {
            Some(n) => {
                s.all[n] = Some(sheet);
                n as i32
            }
            None => {
                self.warn("Gpx has no free surface");
                0
            }
        }
    }
    /// Size of a sheet, and which planes it has.
    fn sheet_info(&self, no: i32) -> Option<(Rect, bool, bool)> {
        if no == 0 {
            let s = &self.gfx.surface;
            return Some((s.raw.bounds(), true, !s.alpha.is_empty()));
        }
        let s = self.dll.sheets.all.get(no as usize)?.as_ref()?;
        Some((s.image.bounds(), s.color, s.alpha))
    }
    fn sheet_part(&self, no: i32, r: Rect) -> Image {
        if no == 0 {
            return self.gfx.snapshot_alpha(r);
        }
        self.dll
            .sheets
            .all
            .get(no as usize)
            .and_then(Option::as_ref)
            .map_or_else(Image::default, |s| s.image.part(r))
    }
    fn put_sheet(&mut self, no: i32, image: &Image, x: i32, y: i32) {
        if no == 0 {
            self.gfx.write(image, x, y);
        } else if let Some(Some(s)) = self.dll.sheets.all.get_mut(no as usize) {
            s.image.copy(image, image.bounds(), x, y);
        }
    }
    /// Whether every sheet named has the plane the operation works on.
    fn have(&self, what: &str, needs: &[(i32, bool)]) -> bool {
        let ok = needs.iter().all(|&(no, alpha)| {
            self.sheet_info(no)
                .is_some_and(|(_, c, a)| if alpha { a } else { c })
        });
        if !ok {
            self.warn(format!("Gpx.{what} on a surface without that plane"));
        }
        ok
    }
    /// Run `f(target, source)` over a clipped copy between two sheets.
    fn between(
        &mut self,
        to: i32,
        dx: i32,
        dy: i32,
        from: i32,
        s: Rect,
        f: impl FnMut(&mut u32, u32),
    ) {
        let (Some((from_all, ..)), Some((to_all, ..))) =
            (self.sheet_info(from), self.sheet_info(to))
        else {
            return;
        };
        let Some((sx, sy, d)) = clip_copy(s, dx, dy, from_all, to_all) else {
            return;
        };
        let part = self.sheet_part(from, Rect::new(sx, sy, d.w, d.h));
        let mut out = self.sheet_part(to, d);
        out.zip(&part, part.bounds(), 0, 0, f);
        self.put_sheet(to, &out, d.x, d.y);
    }
    fn within(&mut self, to: i32, r: Rect, f: impl FnMut(&mut u32)) {
        let Some((all, ..)) = self.sheet_info(to) else {
            return;
        };
        let d = r.clip(all);
        if d.is_empty() {
            return;
        }
        let mut out = self.sheet_part(to, d);
        out.px.iter_mut().for_each(f);
        self.put_sheet(to, &out, d.x, d.y);
    }

    pub(super) async fn call_gpx(&mut self, name: &str) -> R<bool> {
        match name {
            "Init" => {
                self.value()?;
                self.dll.sheets.next = 1;
            }
            "Create" | "CreatePixelOnly" | "CreateAMapOnly" => {
                let to = self.var()?;
                let [w, h] = self.values()?;
                let (color, alpha) = (name != "CreateAMapOnly", name != "CreatePixelOnly");
                if color {
                    self.value()?;
                }
                let no = self.new_sheet(Sheet {
                    image: Image::new(w, h, 0),
                    color,
                    alpha,
                });
                self.put(to, no);
            }
            "IsSurface" | "IsPixel" | "IsAlpha" | "GetWidth" | "GetHeight" => {
                let no = self.value()?;
                let to = self.var()?;
                let got = self
                    .sheet_info(no)
                    .map_or(0, |(r, color, alpha)| match name {
                        "IsPixel" => color.into(),
                        "IsAlpha" => alpha.into(),
                        "GetWidth" => r.w,
                        "GetHeight" => r.h,
                        _ => 1,
                    });
                self.put(to, got);
            }
            "LoadCG" => {
                let to = self.var()?;
                let no = self.value()?;
                let picture = usize::try_from(no - 1)
                    .ok()
                    .and_then(|n| self.load_picture(n));
                let got = match picture {
                    // An 8-bit picture only serves as an alpha plane.
                    Some(p) => {
                        let mask = p.kind == PictureKind::Pms8;
                        let sheet = Sheet {
                            image: to_image(&p, mask),
                            color: !mask,
                            alpha: mask || p.alpha.is_some(),
                        };
                        self.new_sheet(sheet)
                    }
                    None => 0,
                };
                self.put(to, got);
            }
            "Free" => {
                let no = self.value()? as usize;
                if (1..SHEETS).contains(&no) && self.dll.sheets.all[no].take().is_some() {
                    self.dll.sheets.next = no;
                }
            }
            "FreeAll" => self.dll.sheets = Sheets::default(),
            "Copy" | "CopyBright" | "CopyAMap" | "Blend" | "BlendAMap" | "SpriteCopyAMap" => {
                let [ds, dx, dy, ss, x, y, w, h] = self.values()?;
                let by = if matches!(name, "CopyBright" | "Blend" | "SpriteCopyAMap") {
                    self.value()? as u32
                } else {
                    0
                };
                let needs = match name {
                    "CopyAMap" | "SpriteCopyAMap" => [(ds, true), (ss, true), (ss, true)],
                    "BlendAMap" => [(ds, false), (ss, false), (ss, true)],
                    _ => [(ds, false), (ss, false), (ss, false)],
                };
                if !self.have(name, &needs) {
                    return Ok(true);
                }
                let s = Rect::new(x, y, w, h);
                match name {
                    "Copy" => self.between(ds, dx, dy, ss, s, |t, s| *t = keep_alpha(*t, s)),
                    "CopyBright" => self.between(ds, dx, dy, ss, s, |t, s| {
                        *t = keep_alpha(*t, mix(s, 0, by.min(255)))
                    }),
                    "Blend" => self.between(ds, dx, dy, ss, s, |t, s| {
                        *t = keep_alpha(*t, mix(s, *t, by.min(255)))
                    }),
                    "BlendAMap" => self.between(ds, dx, dy, ss, s, |t, s| {
                        *t = keep_alpha(*t, mix(s, *t, s >> 24))
                    }),
                    "CopyAMap" => {
                        self.between(ds, dx, dy, ss, s, |t, s| *t = with_alpha(*t, s >> 24))
                    }
                    _ => self.between(ds, dx, dy, ss, s, |t, s| {
                        if s >> 24 != by {
                            *t = with_alpha(*t, s >> 24);
                        }
                    }),
                }
            }
            "Fill"
            | "FillAlphaColor"
            | "FillAMap"
            | "FillAMapOverBorder"
            | "FillAMapUnderBorder"
            | "BrightDestOnly" => {
                let [ds, x, y, w, h] = self.values()?;
                let r = Rect::new(x, y, w, h);
                let plane = name.contains("AMap");
                let args: Vec<u32> = match name {
                    "Fill" => self.values::<3>()?.to_vec(),
                    "FillAlphaColor" => self.values::<4>()?.to_vec(),
                    "FillAMapOverBorder" | "FillAMapUnderBorder" => self.values::<2>()?.to_vec(),
                    _ => vec![self.value()?],
                }
                .into_iter()
                .map(|v| v as u32 & 255)
                .collect();
                if !self.have(name, &[(ds, plane)]) {
                    return Ok(true);
                }
                let a = args[0];
                match name {
                    "Fill" | "FillAlphaColor" => {
                        let c = a << 16 | args[1] << 8 | args[2];
                        let level = args.get(3).copied().unwrap_or(255);
                        self.within(ds, r, |t| *t = keep_alpha(*t, mix(c, *t, level)));
                    }
                    "FillAMap" => self.within(ds, r, |t| *t = with_alpha(*t, a)),
                    "FillAMapOverBorder" => self.within(ds, r, |t| {
                        if *t >> 24 >= a {
                            *t = with_alpha(*t, args[1]);
                        }
                    }),
                    "FillAMapUnderBorder" => self.within(ds, r, |t| {
                        if *t >> 24 <= a {
                            *t = with_alpha(*t, args[1]);
                        }
                    }),
                    _ => self.within(ds, r, |t| *t = keep_alpha(*t, mix(*t, 0, a))),
                }
            }
            "CopyStretch" | "CopyStretchBlendAMap" => {
                let [ds, dx, dy, dw, dh, ss, x, y, w, h] = self.values()?;
                let blend = name != "CopyStretch";
                if !self.have(name, &[(ds, false), (ss, false), (ss, blend)]) {
                    return Ok(true);
                }
                let part = self.sheet_part(ss, Rect::new(x, y, w, h));
                let mut scaled = Image::new(dw, dh, 0);
                scaled.stretch(
                    &part,
                    [0., 0., w as f32, h as f32],
                    scaled.bounds(),
                    |t, s| *t = s,
                );
                let Some((all, ..)) = self.sheet_info(ds) else {
                    return Ok(true);
                };
                let d = Rect::new(dx, dy, dw, dh).clip(all);
                let mut out = self.sheet_part(ds, d);
                let from = Rect::new(d.x - dx, d.y - dy, d.w, d.h);
                out.zip(&scaled, from, 0, 0, |t, s| {
                    *t = keep_alpha(*t, mix(s, *t, if blend { s >> 24 } else { 255 }))
                });
                self.put_sheet(ds, &out, d.x, d.y);
            }
            "BlendScreenWDS" | "StretchBlendScreen2x2WDS" => {
                let [ds, dx, dy, s1, x1, y1, s2, x2, y2, w, h] = self.values()?;
                let twice = name != "BlendScreenWDS";
                if !self.have(name, &[(ds, false), (s1, false), (s2, false), (s1, !twice)]) {
                    return Ok(true);
                }
                // The top picture is added to the lower one, which the top one's
                // alpha covers first. The scaled form has no alpha.
                let (over, under) = if twice {
                    let small = self.sheet_part(s2, Rect::new(x2, y2, w, h));
                    let mut big = Image::new(w * 2, h * 2, 0);
                    big.stretch(
                        &small,
                        [0., 0., w as f32, h as f32],
                        big.bounds(),
                        |t, s| *t = s,
                    );
                    (big, self.sheet_part(s1, Rect::new(x1, y1, w * 2, h * 2)))
                } else {
                    (
                        self.sheet_part(s1, Rect::new(x1, y1, w, h)),
                        self.sheet_part(s2, Rect::new(x2, y2, w, h)),
                    )
                };
                let Some((all, ..)) = self.sheet_info(ds) else {
                    return Ok(true);
                };
                let d = Rect::new(dx, dy, over.w, over.h).clip(all);
                let from = Rect::new(d.x - dx, d.y - dy, d.w, d.h);
                let mut sum = under;
                sum.zip(&over, over.bounds(), 0, 0, |t, s| {
                    *t = add(s, mix(s, *t, if twice { 0 } else { s >> 24 }))
                });
                let mut out = self.sheet_part(ds, d);
                out.zip(&sum, from, 0, 0, |t, s| *t = keep_alpha(*t, s));
                self.put_sheet(ds, &out, d.x, d.y);
            }
            "EffectCopy" => self.gpx_effect().await?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    async fn gpx_effect(&mut self) -> R {
        let [no, x, y, s1, x1, y1, s2, x2, y2, w, h, time] = self.values()?;
        let end = self.var()?;
        if !self.have("EffectCopy", &[(s1, false), (s2, false)]) {
            return Ok(());
        }
        self.put(end, 0);
        let all = self.gfx.surface.raw.bounds();
        let Some((ox, oy, d)) = clip_copy(Rect::new(0, 0, w, h), x, y, Rect::new(0, 0, w, h), all)
        else {
            return Ok(());
        };
        let mut old = self.sheet_part(s1, Rect::new(x1 + ox, y1 + oy, d.w, d.h));
        let mut new = self.sheet_part(s2, Rect::new(x2 + ox, y2 + oy, d.w, d.h));
        for p in old.px.iter_mut().chain(&mut new.px) {
            *p |= ALPHA;
        }
        let kind = Transition::for_sact(no).unwrap_or_else(|| {
            self.missing(&format!("Gpx.EffectCopy {no}"));
            Transition::Crossfade
        });
        let ms = if time != 0 {
            time
        } else if matches!(no, 12 | 13) {
            1150
        } else {
            2700
        };
        let view = self.gfx.view;
        let shown = Rect::new(d.x - view.x, d.y - view.y, d.w, d.h);
        let on_view = shown.clip(Rect::new(0, 0, view.w, view.h));
        if !on_view.is_empty() {
            let part = Rect::new(
                on_view.x - shown.x,
                on_view.y - shown.y,
                on_view.w,
                on_view.h,
            );
            let effect = Effect::new(kind, on_view, old.part(part), new.part(part));
            self.run_effect(effect, ms, false).await?;
        }
        // The fades out leave their own colour behind.
        match no {
            2 => new.fill(new.bounds(), ALPHA),
            4 => new.fill(new.bounds(), 0xffff_ffff),
            _ => {}
        }
        self.gfx.blend_image(&new, d.x, d.y, 255);
        self.gfx.update(d);
        Ok(())
    }
}
