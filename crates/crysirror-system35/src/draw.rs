//! Commands that draw on the surface, and the ones that play transitions.

use crate::effects::{Effect, Transition, copy_duration};
use crate::engine::{Engine, R};
use crate::raster::{Plane, Rect};

impl Engine {
    fn rect(&mut self) -> R<Rect> {
        let [x, y, w, h] = self.values()?;
        Ok(Rect::new(x, y, w, h))
    }
    fn copy_args(&mut self) -> R<(Rect, i32, i32)> {
        let r = self.rect()?;
        let [x, y] = self.values()?;
        Ok((r, x, y))
    }

    pub(crate) async fn cmd_c(&mut self) -> R {
        let what = self.byte()?;
        match what {
            b'C' => {
                let (s, x, y) = self.copy_args()?;
                self.gfx.copy(s, x, y);
                self.gfx.update(Rect::new(x, y, s.w, s.h));
            }
            b'S' => {
                let (s, x, y) = self.copy_args()?;
                let key = self.value()?;
                self.gfx.copy_key(s, x, y, key);
                self.gfx.update(Rect::new(x, y, s.w, s.h));
            }
            b'X' => {
                let mode = self.value()?;
                let (s, x, y) = self.copy_args()?;
                let color = self.value()?;
                let target = Rect::new(x, y, s.w, s.h);
                let low = if color == 1 { Plane::Low } else { Plane::High };
                let part = match color {
                    1 => Plane::Red,
                    2 => Plane::Green,
                    _ => Plane::Blue,
                };
                let level = if std::mem::take(&mut self.dll.shadow_hack) {
                    254
                } else {
                    255
                };
                match mode {
                    0 => self.gfx.copy_shadow(s, x, y, level),
                    1 => self.gfx.copy_key(s, x, y, color),
                    2 => self.gfx.alpha_to_pixels(s, x, y, low),
                    3 => self.gfx.pixels_to_alpha(s, x, y, low),
                    4 => self.gfx.alpha_to_pixels(s, x, y, part),
                    5 => self.gfx.pixels_to_alpha(s, x, y, part),
                    _ => self.missing(&format!("CX{mode}")),
                }
                if matches!(mode, 0 | 1 | 2 | 4) {
                    self.gfx.update(target);
                }
            }
            b'M' => {
                let s = self.rect()?;
                let d = self.rect()?;
                let mirror = self.value()?;
                self.gfx.copy_scaled(s, d, mirror);
                self.gfx.update(d);
            }
            b'E' => {
                let (s, x, y) = self.copy_args()?;
                let [no, option, wait] = self.values()?;
                let key = self
                    .copy_with_effect(s, x, y, no, option, wait != 0)
                    .await?;
                if wait == 1 {
                    self.set_rnd(key);
                }
            }
            b'D' => {
                let (s, x, y) = self.copy_args()?;
                let [no, option, wait, color] = self.values()?;
                let key = self
                    .sprite_with_effect(s, x, y, no, option, wait != 0, color)
                    .await?;
                if wait == 1 {
                    self.set_rnd(key);
                }
            }
            b'K' => {
                let no = self.byte()?;
                let r = self.rect()?;
                let [a, b, c, _] = self.values()?;
                match no {
                    1 => self.gfx.tint(r, a, b),
                    3 => self.gfx.renumber(r, a, b, c),
                    _ => self.missing(&format!("CK{no}")),
                }
                self.gfx.update(r);
            }
            b'L' => {
                let [x0, y0, x1, y1, color] = self.values()?;
                self.gfx.line(x0, y0, x1, y1, color);
                self.gfx.update(Rect::new(
                    x0.min(x1),
                    y0.min(y1),
                    (x1 - x0).abs() + 1,
                    (y1 - y0).abs() + 1,
                ));
            }
            b'B' | b'F' => {
                let r = self.rect()?;
                let color = self.value()?;
                if what == b'B' {
                    self.gfx.frame_rect(r, color)
                } else {
                    self.gfx.fill(r, color)
                }
                self.gfx.update(r);
            }
            b'P' => {
                let [x, y, color] = self.values()?;
                let r = self.gfx.flood(x, y, color);
                self.gfx.update(r);
            }
            b'T' => {
                let to = self.var()?;
                let [x, y] = self.values()?;
                if let Some(a) = self.gfx.alpha_get(x, y) {
                    self.put(to, a.into());
                }
            }
            b'U' | b'V' => {
                let r = self.rect()?;
                let [border, set] = self.values()?;
                if what == b'U' {
                    self.gfx.alpha_low(r, border, set)
                } else {
                    self.gfx.alpha_high(r, border, set)
                }
            }
            b'Y' => {
                let r = self.rect()?;
                let level = self.value()?;
                self.gfx.alpha_fill(r, level);
            }
            b'Z' => {
                let (s, x, y) = self.copy_args()?;
                self.value()?;
                self.gfx.alpha_copy(s, x, y);
            }
            c => return self.fault(format!("unknown command C{c:02x}")),
        }
        Ok(())
    }

    fn on_view(&self, x: i32, y: i32, s: Rect) -> Rect {
        Rect::new(x - self.gfx.view.x, y - self.gfx.view.y, s.w, s.h)
    }

    /// Copy inside the surface while the window shows a transition.
    pub(crate) async fn copy_with_effect(
        &mut self,
        s: Rect,
        x: i32,
        y: i32,
        no: i32,
        option: i32,
        cancel: bool,
    ) -> R<i32> {
        let Some((s, x, y)) = self.gfx.clip_pair(s, x, y) else {
            return Ok(0);
        };
        let d = Rect::new(x, y, s.w, s.h);
        if no == 43 {
            let view = self.gfx.view;
            let picture = self.gfx.snapshot(view);
            let part = Rect::new(s.x - view.x, s.y - view.y, s.w, s.h);
            let effect = Effect::magnify(Rect::new(0, 0, view.w, view.h), picture, part);
            let key = self
                .run_effect(effect, copy_duration(no, option, s), cancel)
                .await?;
            self.gfx.copy_scaled(s, view, 0);
            self.gfx.update_all();
            return Ok(key);
        }
        if let Some(kind) = Transition::for_copy(no) {
            let area = self.on_view(x, y, s);
            let old = self.gfx.screen.part(area);
            let effect = Effect::new(kind, area, old, self.gfx.snapshot(s));
            let ms = copy_duration(no, option, area);
            let key = if self.gfx.expose {
                self.run_effect(effect, ms, cancel).await?
            } else {
                0
            };
            match no {
                29 => self.gfx.fill_rgb(d, 0),
                30 => self.gfx.fill_rgb(d, 0xff_ffff),
                _ => self.gfx.copy(s, x, y),
            }
            self.gfx.update(d);
            return Ok(key);
        }
        match no {
            5 | 6 | 9 | 16 | 17 | 22 | 23 => {
                let key = self.tile_effect(s, x, y, no, option, cancel).await?;
                self.gfx.copy(s, x, y);
                self.gfx.update(d);
                return Ok(key);
            }
            2000 if self.gfx.depth() > 8 => {
                self.gfx.fill_rgb(d, 0);
                self.gfx.copy_level(s, x, y, option);
            }
            2001 if self.gfx.depth() > 8 => self.gfx.copy_blend(s, x, y, option),
            1000 | 2000 | 2001 => {
                self.missing(&format!("CE{no}"));
                return Ok(0);
            }
            _ => {
                self.missing(&format!("CE{no}"));
                self.gfx.copy(s, x, y);
            }
        }
        self.gfx.update(d);
        Ok(self.held_keys())
    }

    /// Transitions that uncover the picture tile by tile, with their own clock.
    async fn tile_effect(
        &mut self,
        s: Rect,
        x: i32,
        y: i32,
        no: i32,
        option: i32,
        cancel: bool,
    ) -> R<i32> {
        const X5: [i32; 16] = [0, 32, 16, 48, 0, 32, 16, 48, 16, 48, 0, 32, 16, 48, 0, 32];
        let (steps, pause) = match no {
            5 => (16, 20),
            6 => (7, 30),
            9 => (4, 80),
            16 => (8, 30),
            17 => (18, 30),
            22 => (2, 80),
            _ => (4, 80),
        };
        let pause = if option == 0 { pause } else { option };
        let picture = self.gfx.snapshot(s);
        let at = self.on_view(x, y, s);
        let (w, h) = (s.w, s.h);
        // Whole tiles only. The rest follows with the final copy.
        let whole = |size: i32, tile: i32| (0..(size - tile + 1).max(0)).step_by(tile as usize);
        let (mut key, mut due) = (0, self.now());
        for i in 0..steps {
            due += pause.max(0) as u64;
            let mut parts: Vec<Rect> = Vec::new();
            match no {
                5 | 9 | 22 | 23 => {
                    let (tile, size) = match no {
                        5 => (64, 16),
                        9 => (16, 8),
                        _ => (4, 2),
                    };
                    let n = i as usize;
                    let spots: &[(i32, i32)] = match no {
                        5 => &[(X5[n], (n as i32 % 8 / 2) * 16)],
                        9 => &[[(0, 0), (8, 8), (0, 8), (8, 0)][n]],
                        22 if n == 0 => &[(0, 0), (2, 0)],
                        22 => &[(2, 2), (0, 2)],
                        _ => &[[(0, 0), (2, 2), (2, 0), (0, 2)][n]],
                    };
                    for ty in whole(h, tile) {
                        for tx in whole(w, tile) {
                            parts.extend(
                                spots
                                    .iter()
                                    .map(|&(a, b)| Rect::new(tx + a, ty + b, size, size)),
                            );
                        }
                    }
                }
                6 => {
                    for tx in whole(w, 64) {
                        parts.push(Rect::new(tx + i * 4, 0, 4, h));
                        parts.push(Rect::new(tx + 60 - i * 4, 0, 4, h));
                    }
                    for ty in whole(h, 64) {
                        parts.push(Rect::new(4, ty + i * 4, w - 8, 4));
                        parts.push(Rect::new(4, ty + 60 - i * 4, w - 8, 4));
                    }
                }
                16 => {
                    for tx in whole(w, 16) {
                        parts.push(Rect::new(tx + 7 - i, 0, 1, h));
                        parts.push(Rect::new(tx + 8 + i, 0, 1, h));
                    }
                }
                _ => parts.extend(whole(h, 18).map(|ty| Rect::new(0, ty + i, w, 1))),
            }
            if self.gfx.expose && !self.gfx.faded {
                for p in parts {
                    self.gfx.screen.copy(&picture, p, at.x + p.x, at.y + p.y);
                }
                self.gfx.dirty = true;
            }
            key |= self.held_keys();
            if key != 0 && cancel {
                break;
            }
            let left = due as i64 - self.now() as i64;
            if left > 0 {
                key = self
                    .key_wait(left as i32, u8::from(cancel) * crate::input::CANCELABLE)
                    .await?;
            }
        }
        Ok(key)
    }

    #[allow(clippy::too_many_arguments)]
    async fn sprite_with_effect(
        &mut self,
        s: Rect,
        x: i32,
        y: i32,
        no: i32,
        option: i32,
        cancel: bool,
        color: i32,
    ) -> R<i32> {
        let Some((s, x, y)) = self.gfx.clip_pair(s, x, y) else {
            return Ok(0);
        };
        let d = Rect::new(x, y, s.w, s.h);
        if no == 1001 {
            if self.gfx.depth() == 8 {
                self.gfx.copy_bank(s, x, y, color);
                self.gfx.update(d);
            }
            return Ok(self.held_keys());
        }
        let Some(kind) = Transition::for_sprite(no) else {
            self.missing(&format!("CD{no}"));
            self.gfx.copy_key(s, x, y, color);
            self.gfx.update(d);
            return Ok(0);
        };
        let area = self.on_view(x, y, s);
        let new = if no == 5 {
            self.gfx.snapshot_alpha(s)
        } else {
            self.gfx.snapshot_key(s, color)
        };
        let effect = Effect::sprite(kind, area, self.gfx.screen.part(area), new);
        let key = if self.gfx.expose {
            self.run_effect(effect, copy_duration(no, option, area), cancel)
                .await?
        } else {
            0
        };
        if no == 5 {
            self.gfx.copy_shadow(s, x, y, 255)
        } else {
            self.gfx.copy_key(s, x, y, color)
        }
        self.gfx.update(d);
        Ok(key)
    }

    // Areas (E commands).

    pub(crate) fn cmd_e(&mut self) -> R {
        let what = self.byte()?;
        match what {
            b'S' => {
                let [no, color] = self.values()?;
                let r = self.rect()?;
                match (no as usize)
                    .checked_sub(1)
                    .and_then(|i| self.misc.areas.get_mut(i))
                {
                    Some(a) => *a = (r, color),
                    None => self.warn("area number is out of range"),
                }
            }
            b'C' => {
                let no = self.value()?;
                let (mut r, color) = if no == 0 {
                    (self.gfx.view, 0)
                } else {
                    self.area(no)
                };
                if !self.misc.patch_ec {
                    r.w -= 1;
                    r.h -= 1;
                }
                self.gfx.fill(r, color);
                self.gfx.update(r);
            }
            b'G' => {
                let no = self.value()?;
                let to = self.vars::<4>()?;
                let (r, _) = self.area(no);
                for (to, v) in to.into_iter().zip([r.x, r.y, r.w, r.h]) {
                    self.put(to, v);
                }
            }
            b'M' => {
                let no = self.value()?;
                let to = self.var()?;
                let [x, y] = self.values()?;
                let hit = self.in_area(no, x, y);
                self.put(to, hit.into());
            }
            b'N' => {
                let to = self.var()?;
                let [first, last, x, y] = self.values()?;
                let last = last.min(self.misc.areas.len() as i32);
                let hit = (first..=last)
                    .rev()
                    .find(|&n| self.in_area(n, x, y))
                    .unwrap_or(0);
                self.put(to, hit);
            }
            c => return self.fault(format!("unknown command E{c:02x}")),
        }
        Ok(())
    }
    fn area(&self, no: i32) -> (Rect, i32) {
        (no as usize)
            .checked_sub(1)
            .and_then(|i| self.misc.areas.get(i))
            .copied()
            .unwrap_or_default()
    }
    fn in_area(&self, no: i32, x: i32, y: i32) -> bool {
        let mut r = self.area(no).0;
        if !self.misc.patch_em {
            r.w -= 1;
            r.h -= 1;
        }
        r.contains(x, y)
    }

    // Palette and fades (P commands).

    pub(crate) async fn cmd_p(&mut self) -> R {
        let what = self.byte()?;
        match what {
            b'F' | b'W' => {
                let how = self.byte()?;
                let rate = self.value()?;
                let cancel = matches!(how, 2 | 3) && self.value()? != 0;
                if how > 3 {
                    return Ok(());
                }
                let key = self.fade(how & 1 == 1, what == b'W', rate, cancel).await?;
                if how >= 2 {
                    self.set_rnd(key);
                }
            }
            b'S' => {
                let [no, r, g, b] = self.values()?;
                self.gfx
                    .set_colors(no as usize, &[[r as u8, g as u8, b as u8]]);
                self.gfx.activate_colors(no as usize, 1);
            }
            b'G' => {
                let to = self.var()?;
                let [first, count] = self.values()?;
                let colors: Vec<u16> = self
                    .gfx
                    .palette
                    .iter()
                    .skip(first as usize)
                    .take(count as usize)
                    .flatten()
                    .map(|&c| c.into())
                    .collect();
                self.v.copy_in(to, &colors);
            }
            b'P' => {
                let from = self.var()?;
                let [first, count] = self.values()?;
                let values = self.v.copy_out(from, count as usize * 3);
                let colors: Vec<[u8; 3]> = values
                    .chunks_exact(3)
                    .map(|c| [c[0] as u8, c[1] as u8, c[2] as u8])
                    .collect();
                self.gfx.set_colors(first as usize, &colors);
                self.gfx.activate_colors(first as usize, colors.len());
            }
            b'C' => self.cg.flags = self.value()?,
            b'D' => self.cg.light = self.value()?,
            b'N' => {
                self.value()?;
                self.missing("PN");
            }
            b'T' => match self.byte()? {
                0 => {
                    let to = self.var()?;
                    let [x, y] = self.values()?;
                    let (raw, _) = self.gfx.pixel(x, y);
                    self.put(to, raw as i32);
                }
                1 => {
                    let to = self.vars::<3>()?;
                    let [x, y] = self.values()?;
                    let (_, rgb) = self.gfx.pixel(x, y);
                    for (to, v) in to.into_iter().zip(rgb) {
                        self.put(to, v.into());
                    }
                }
                2 => {
                    let [high, low] = self.vars()?;
                    let [x, y] = self.values()?;
                    let (_, [r, g, b]) = self.gfx.pixel(x, y);
                    let v = i32::from(r & 0xf8) << 8 | i32::from(g & 0xfc) << 3 | i32::from(b >> 3);
                    self.put(high, v >> 8);
                    self.put(low, v & 0xff);
                }
                n => return self.fault(format!("unknown command PT{n}")),
            },
            c => return self.fault(format!("unknown command P{c:02x}")),
        }
        Ok(())
    }

    async fn fade(&mut self, out: bool, white: bool, rate: i32, cancel: bool) -> R<i32> {
        use Transition::*;
        let indexed = self.gfx.depth() == 8;
        let kind = match (out, white, indexed) {
            (true, false, true) => FadeOutNew,
            (true, true, true) => WhiteOutNew,
            (false, false, true) => FadeIn,
            (false, true, true) => WhiteIn,
            (true, false, false) => DitherOut,
            (true, true, false) => DitherWhiteOut,
            (false, false, false) => DitherIn,
            (false, true, false) => DitherWhiteIn,
        };
        let was_faded = self.gfx.faded;
        if !out {
            self.gfx.faded = false;
            self.gfx.activate_colors(0, 256);
        }
        let view = self.gfx.view;
        let mut key = 0;
        if self.gfx.expose && !(out && was_faded) {
            let all = Rect::new(0, 0, view.w, view.h);
            let effect = Effect::new(kind, all, self.gfx.screen.clone(), self.gfx.snapshot(view));
            key = self
                .run_effect(effect, rate.saturating_mul(16_000) / 60, cancel)
                .await?;
        }
        if out {
            let color = if white { 0xffff_ffff } else { 0xff00_0000 };
            if self.gfx.expose || indexed {
                let all = self.gfx.screen.bounds();
                self.gfx.screen.fill(all, color);
                self.gfx.dirty = true;
            }
            self.gfx.faded = true;
            if indexed {
                self.gfx.active = [[if white { 255 } else { 0 }; 3]; 256];
                self.gfx.palette_changed = false;
            }
        } else {
            self.gfx.update_all();
        }
        Ok(key)
    }

    // Surface and view (W commands).

    pub(crate) fn cmd_w(&mut self) -> R {
        let what = self.byte()?;
        match what {
            b'W' => {
                let [w, h, depth] = self.values()?;
                if w == 0 || h == 0 || !matches!(depth, 8 | 16 | 24 | 32) {
                    return self.fault(format!("surface of {w}x{h} at {depth} bits"));
                }
                self.gfx
                    .set_world(w, h, if depth == 32 { 24 } else { depth as u8 });
            }
            b'V' => {
                let r = self.rect()?;
                if r.w == 0 || r.h == 0 {
                    return self.fault("view without an area");
                }
                self.gfx.set_view(r);
                self.gfx.update_all();
            }
            b'Z' => {
                let how = self.byte()?;
                let on = self.value()?;
                if how > 1 {
                    return Ok(());
                }
                self.gfx.expose = on != 0;
                if how == 0 && on == 1 {
                    self.gfx.activate_colors(0, 256);
                    self.gfx.update_all();
                }
            }
            b'X' => {
                let r = self.rect()?;
                self.gfx.expose = true;
                self.gfx.update(r);
            }
            c => return self.fault(format!("unknown command W{c:02x}")),
        }
        Ok(())
    }
}
