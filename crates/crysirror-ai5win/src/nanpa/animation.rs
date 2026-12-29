use super::*;
#[derive(Clone, Copy, Default)]
pub(super) struct Track {
    start: usize,
    at: usize,
    playing: bool,
    stop: bool,
    wait: u8,
    loops: [(u8, usize); 2],
    offset: (i32, i32),
}
impl Vm<'_> {
    pub(super) async fn animation(&mut self, a: &Args) -> R {
        let [mode, slot, i, y, ..] = a.v;
        let s = slot as usize;
        let t = self
            .tracks
            .get_mut(s)
            .ok_or_else(|| bad("animation slot"))?;
        match mode {
            0 => {
                let start = crate::formats::u16_at(&self.ani, 1 + 2 * i as usize)
                    .ok_or_else(|| bad("animation table"))? as usize;
                *t = Track {
                    start,
                    at: start,
                    ..Default::default()
                };
            }
            1 | 4 => {
                t.at = t.start;
                t.playing = true;
                t.stop = false;
                if mode == 4 {
                    while self.tracks[s].playing {
                        self.delay(16).await?
                    }
                }
            }
            2 => t.stop = true,
            3 => t.playing = false,
            5 => t.offset = (i as i16 as i32, y as i16 as i32),
            6 => {
                for t in &mut self.tracks[1..8] {
                    t.stop = true
                }
            }
            7 => self.tracks = Default::default(),
            _ => return Err(bad("animation mode")),
        }
        Ok(())
    }
    pub(super) async fn delay(&mut self, ms: u64) -> R {
        let end = self.e.now() + ms;
        while self.e.now() < end {
            self.e.peek().await?;
            self.animate()?;
        }
        Ok(())
    }
    pub(super) fn animate(&mut self) -> R {
        if self.last_tick == self.e.now() || self.sys(9) & 2 != 0 {
            return Ok(());
        }
        self.last_tick = self.e.now();
        for i in 0..10 {
            let mut t = self.tracks[i];
            if !t.playing {
                continue;
            }
            if t.wait > 0 {
                self.tracks[i].wait -= 1;
                continue;
            }
            let mut budget = 1024;
            loop {
                if budget == 0 {
                    return Err(bad("animation loop"));
                }
                budget -= 1;
                let op = *self.ani.get(t.at).ok_or_else(|| bad("animation address"))?;
                t.at += 1;
                match op {
                    0 => t.playing = false,
                    1 => {
                        if t.stop {
                            t.playing = false
                        }
                    }
                    3 => t.at = t.start,
                    2 | 4 | 6 => {
                        let n = *self.ani.get(t.at).ok_or_else(|| bad("animation delay"))?;
                        t.at += 1;
                        if op == 2 {
                            t.wait = n
                        } else {
                            t.loops[(op as usize - 4) / 2] = (n, t.at)
                        }
                    }
                    5 | 7 => {
                        let (n, at) = &mut t.loops[(op as usize - 5) / 2];
                        *n = n.wrapping_sub(1);
                        if *n != 0 {
                            t.at = *at
                        }
                    }
                    8..=10 => {
                        let p = crate::formats::u16_at(&self.ani, t.at)
                            .ok_or_else(|| bad("animation reference"))?
                            as usize;
                        t.at += 2;
                        if op == 10 {
                            let raw = self
                                .ani
                                .get(p..p + 512)
                                .ok_or_else(|| bad("animation palette"))?
                                .to_vec();
                            self.load_palette(&raw);
                            self.apply_palette();
                        } else {
                            let mut a = [0i32; 6];
                            for (j, v) in a.iter_mut().enumerate() {
                                *v = crate::formats::u16_at(&self.ani, p + j * 2)
                                    .ok_or_else(|| bad("animation copy"))?
                                    as i32;
                            }
                            let [x, y, sx, sy, w, h] = a;
                            let r = rect(sx, sy, w, h);
                            if op == 8 {
                                self.e.gfx.copy(1, r, 0, (x, y))
                            } else {
                                self.e.gfx.copy_masked(1, r, 0, (x, y), 8)
                            }
                        }
                        continue;
                    }
                    _ => return Err(bad("animation instruction")),
                }
                break;
            }
            self.tracks[i] = t;
        }
        Ok(())
    }
}
