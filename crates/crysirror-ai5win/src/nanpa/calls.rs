use super::*;
use crate::{audio::Channel, files::Kind};

fn cols(a: u16, b: u16, c: u16, d: u16) -> Rect {
    Rect::corners(a as i32 * 8, b.into(), c as i32 * 8 + 7, d.into())
}
impl Vm<'_> {
    pub(super) fn filename(&self, a: &Args) -> R<String> {
        let s = if let Some(s) = &a.string {
            s.as_slice()
        } else {
            let d = &self.m[a.v[0] as usize..];
            &d[..d
                .iter()
                .position(|&b| b == 0)
                .ok_or_else(|| bad("missing filename terminator"))?]
        };
        if !s.is_ascii() || s.is_empty() || s.len() > 128 {
            return Err(bad("invalid resource name"));
        }
        Ok(String::from_utf8_lossy(s).to_ascii_uppercase())
    }
    pub(super) async fn wait(&mut self) -> R {
        while !self.e.held(Key::Ctrl) {
            let held = self.e.held(Key::Enter);
            self.delay(1).await?;
            if held {
                self.e.wait_up(Key::Enter).await?;
                break;
            }
        }
        Ok(())
    }
    pub(super) fn clear(&mut self, color: Option<u16>) {
        self.set(17, self.sys(13));
        self.set(18, self.sys(14));
        let r = cols(self.sys(13), self.sys(14), self.sys(15), self.sys(16));
        self.e.gfx.fill(
            self.sys(6) as usize,
            r,
            color.unwrap_or(self.sys(19) >> 4).into(),
        );
    }
    pub(super) fn newline(&mut self) {
        self.set(17, self.sys(13));
        let step = self.sys(21) & 255;
        let y = self.sys(18).wrapping_add(step);
        self.set(
            18,
            if y.wrapping_add(step).wrapping_sub(2) >= self.sys(16) {
                self.sys(14)
            } else {
                y
            },
        );
    }
    pub(super) async fn text(&mut self, bytes: &[u8]) -> R {
        let (text, _, _) = encoding_rs::BIG5.decode(bytes);
        // Big5 A145 represents the centred punctuation dot.
        let text = text.replace('\u{2027}', "·");
        // 0x401900 selects one of four font sizes with the low two bits.
        let size = 16 + 8 * i32::from(self.sys(20) & 3);
        self.e.shapes(&text, size).await?;
        self.e.text.size = size;
        self.e.text.front = (self.sys(19) & 15).into();
        self.e.text.back = (self.sys(19) >> 4).into();
        for ch in text.chars() {
            let x = i32::from(self.sys(17)) * 8;
            let y = self.sys(18).into();
            self.e.gfx.fill(0, rect(x, y, size, size), self.e.text.back);
            self.e.draw_letter(ch, x, y, 0);
            let step = self.sys(21) >> 8;
            let x = self.sys(17).wrapping_add(step);
            self.set(17, x);
            if x.wrapping_add(step).wrapping_sub(2) >= self.sys(15) {
                self.newline()
            }
            if self.sys(8) != 0 && !self.e.held(Key::Ctrl) {
                self.delay((u64::from(self.sys(8)) / 4 + 1) * 16).await?
            }
        }
        Ok(())
    }
    pub(super) async fn number_text(&mut self, n: u16) -> R {
        let mode = self.sys(20) >> 8;
        let width = usize::from((mode & 15).min(5));
        let digits = format!("{n:0width$}");
        if mode & 0xf0 != 0 {
            return self.text(digits.as_bytes()).await;
        }
        let bytes: Vec<_> = digits
            .bytes()
            .flat_map(|d| [0xa2, 0xaf + d - b'0'])
            .collect();
        self.text(&bytes).await
    }
    pub(super) fn load_palette(&mut self, raw: &[u8]) {
        self.m[0xf494..0xf4b4].copy_from_slice(&raw[..32]);
        self.m[0x10036..0x10216].copy_from_slice(&raw[32..512]);
    }
    fn colors(&self) -> [[u8; 3]; 256] {
        std::array::from_fn(|i| {
            let v = self.word(if i < 16 {
                0xf494 + i * 2
            } else {
                0x10036 + (i - 16) * 2
            });
            codec::rgb(i, v)
        })
    }
    pub(super) fn apply_palette(&mut self) {
        self.e.gfx.set_palette(&self.colors(), 0)
    }
    fn draw(&mut self, data: &[u8], surface: usize, load_palette: bool) -> R {
        if !data.is_empty() {
            self.m
                .get_mut(SHEET..SHEET + data.len())
                .ok_or_else(|| bad("picture exceeds segment"))?
                .copy_from_slice(data);
        }
        let data = if data.is_empty() {
            &self.m[SHEET..]
        } else {
            data
        };
        let pic = codec::picture(data).ok_or_else(|| bad("invalid indexed picture"))?;
        if load_palette {
            self.m.copy_within(SHEET + 8..SHEET + 40, 0xf494);
            self.m.copy_within(SHEET + 40..SHEET + 520, 0x10036);
        }
        self.put(0xf512, pic.x as u16 / 8);
        self.put(0xf514, pic.y as u16);
        self.put(0xf516, pic.w as u16 / 8);
        self.put(0xf518, pic.h as u16);
        self.e.gfx.draw(surface, &pic, pic.x, pic.y);
        Ok(())
    }
    pub(super) async fn utility(&mut self, a: &Args) -> R {
        let [id, x, y, ..] = a.v;
        let v = match id {
            0 => {
                let off = DATA + self.word(DATA) as usize + 2;
                self.ani = self.m[DATA + 2..off].to_vec();
                let size = self.word(off + 4) as usize * self.word(off + 6) as usize + 520;
                let data = self
                    .m
                    .get(off..off + size)
                    .ok_or_else(|| bad("invalid animation sheet"))?
                    .to_vec();
                self.draw(&data, 1, false)?;
                0
            }
            1 => 255,
            2 => match (x, y) {
                (0, _) => {
                    self.apply_palette();
                    0
                }
                (1, 1) => ((self.e.now() - self.clock) / 16) as u16,
                (1, _) => 0,
                (_, 0) => {
                    self.clock = self.e.now();
                    (self.clock / 16) as u16
                }
                (_, 1) => 1,
                _ => x - 1,
            },
            3 => {
                self.e
                    .gfx
                    .swap(0, rect(64, x.into(), 512, 1), 1, (64, x.into()));
                0
            }
            4 => {
                // 0x401a50 reveals one of 128 positions in each 8 by 16 cell.
                let (mut row, mut bit) = (0i32, 128u8);
                for _ in 0..128 {
                    for line in (row..400).step_by(16) {
                        let start = line as usize * 640 + bit.leading_zeros() as usize;
                        for p in (start..start + 640).step_by(8) {
                            self.e.gfx.surfaces[0].px[p] = self.e.gfx.surfaces[2].px[p];
                        }
                    }
                    self.e.gfx.dirty = true;
                    bit = bit.rotate_left(1);
                    row = (row + 5 + i32::from(bit == 1)) % 16;
                    if !self.e.any_held(&[Key::Enter, Key::Cancel, Key::Ctrl]) {
                        self.delay(32).await?
                    }
                }
                x
            }
            5 => x,
            _ => return Err(bad(&format!("utility {id}"))),
        };
        self.put(RESULT, v);
        Ok(())
    }
    fn save(&mut self, op: u16, slot: u16) -> R<bool> {
        let name = format!("FLAG{slot}");
        if op == 1 {
            if !self.e.store.save(&name, &self.m[SAVE..SAVE + 3072]) {
                return Err(bad("save failed"));
            }
            return Ok(false);
        }
        let flags = self.sys(9) & 0x60;
        let data = self
            .e
            .store
            .load(&name)
            .or_else(|| self.e.files.loose(&name).map(|b| b.to_vec()))
            .ok_or_else(|| bad("missing save"))?;
        if data.len() != 3072 {
            return Err(bad("invalid save size"));
        }
        let s = if op == 0 { 0 } else { 32 };
        self.m[SAVE + s..SAVE + 3072].copy_from_slice(&data[s..]);
        self.set(9, (self.sys(9) & !0x60) | flags);
        self.init();
        if op == 0 {
            let n = data[..32]
                .iter()
                .position(|b| *b == 0)
                .ok_or_else(|| bad("invalid saved script"))?;
            self.load(&String::from_utf8_lossy(&data[..n]))?;
        }
        Ok(op == 0)
    }
    fn area(&self, list: u16, x: u16, y: u16) -> R<u16> {
        let mut p = self.bank()? + list as usize;
        while p + 10 <= self.m.len() {
            let id = self.word(p);
            if id == 0xffff
                || ((self.word(p + 2)..=self.word(p + 6)).contains(&x)
                    && (self.word(p + 4)..=self.word(p + 8)).contains(&y))
            {
                return Ok(id);
            }
            p += 10;
        }
        Err(bad("unterminated area list"))
    }
    pub(super) async fn system(&mut self, id: u8, a: Args, depth: usize) -> R<bool> {
        let [x, y, z, t, src, dx, dy, dst, ..] = a.v;
        let surface = self.sys(6) as usize;
        let r = cols(x, y, z, t);
        let dest = (dx as i32 * 8, dy.into());
        match id {
            0x13 => return self.menu(&a, depth).await,
            0x14 => self.choices(x)?,
            0x15 => match x {
                0 => self.e.plain_cursor(),
                1 => self.e.io.borrow_mut().cursor = None,
                2 => {} // 0x40691b dispatches directly to the next statement.
                3 => self.e.move_pointer(y.into(), z.into()),
                4 => self.e.plain_cursor(),
                _ => return Err(bad("cursor mode")),
            },
            0x16 if x == 2 || x == 3 => {
                if self.sys(9) & 16 == 0 {
                    self.m.copy_within(0xf494..0xf4b4, 0x10216);
                    self.m.copy_within(0x10036..0x10216, 0x10236);
                }
                if a.n > 1 {
                    self.load_palette(&y.to_le_bytes().repeat(256))
                }
                if x == 2 {
                    self.apply_palette()
                } else {
                    let colors = self.colors().into_iter().enumerate().collect::<Vec<_>>();
                    self.e.change_colors(&colors, 256).await?;
                }
                if self.sys(9) & 16 == 0 {
                    self.m.copy_within(0x10216..0x10236, 0xf494);
                    self.m.copy_within(0x10236..0x10416, 0x10036);
                }
            }
            0x16 => {} // The original returns immediately for other values.
            0x17 => self.e.gfx.fill(surface, r, (self.sys(19) >> 4).into()),
            0x18 => {
                let c = u32::from(self.sys(19) >> 4);
                self.e.gfx.surface(surface).each(r, |p| *p ^= c)
            }
            0x19 => self.e.gfx.copy(src.into(), r, dst.into(), dest),
            0x1a => self.e.gfx.swap(src.into(), r, dst.into(), dest),
            0x1b if a.n == 0 => {
                let r = rect(
                    i32::from(self.word(0xf512)) * 8,
                    self.word(0xf514).into(),
                    i32::from(self.word(0xf516)) * 8,
                    self.word(0xf518).into(),
                );
                self.e.gfx.copy_masked(1, r, 2, (r.x, r.y), 8)
            }
            0x1b => self.e.gfx.copy_masked(src.into(), r, dst.into(), dest, 8),
            0x1c => {
                let name = self.filename(&a)?;
                let d = self.resource(&name)?;
                let off = self.bank()? + y as usize;
                self.m
                    .get_mut(off..off + d.len())
                    .ok_or_else(|| bad("data outside memory"))?
                    .copy_from_slice(&d);
            }
            0x1d => {
                self.tracks = Default::default();
                let name = self.filename(&a)?;
                // 0x401050 returns without writing when fopen fails. The drawing
                // command still uses the last decoded buffer (0x406e47).
                let d = if self.e.files.source(&format!("DATA/{name}")).is_none() {
                    self.e.note(format!(
                        "missing picture {name}, retaining the previous GP4 buffer"
                    ));
                    Vec::new()
                } else {
                    self.resource(&name)?
                };
                self.draw(&d, surface, self.sys(9) & 1 == 0)?;
            }
            0x20 if x < 2 => self.hot[x as usize] = y.into(),
            0x21 => return self.save(x, y),
            0x22 => {} // 0x40739b consumes the parameters and returns.
            0x23 => {
                let v = self.area(x, y, z)?;
                self.put(RESULT, v);
            }
            0x24 if x == 0 => {
                let path = format!("MUSIC/{y:02}");
                if self.e.files.source(&format!("{path}.MP3")).is_some() {
                    self.e.play_music(format!("{path}.MP3").as_bytes())
                } else {
                    self.e.play_effect(format!("{path}.WAV").as_bytes(), 0)
                }
            }
            0x24 => self.e.stop_sound(Channel::Music),
            0x25 => {
                let name = self.filename(&a)?.replace('\\', "/");
                self.e.play(
                    Channel::Voice(0),
                    Kind::Voice,
                    format!("SPEECH/{name}").replace("//", "/").as_bytes(),
                    false,
                );
            }
            0x26 => {
                let v = self.field_call(a.v).await?;
                self.put(RESULT, v);
            }
            _ => return Err(bad(&format!("system {id:02x} {:?}", &a.v[..a.n]))),
        }
        Ok(false)
    }
}
impl Vm<'_> {
    async fn menu(&mut self, a: &Args, depth: usize) -> R<bool> {
        let at = if let Some(pos) = a.block {
            pos
        } else {
            self.proc(a.v[0].into())?
        };
        self.put(PROC + 80, at as u16);
        self.set(27, 1);
        if self.block(self.proc(38)?, depth).await? == 3 {
            return Ok(true);
        }
        while self.sys(27) != 0 {
            self.delay(1).await?;
            if self.block(self.proc(39)?, depth).await? == 3 {
                return Ok(true);
            }
            for (i, key) in [
                Key::Enter,
                Key::Cancel,
                Key::Up,
                Key::Down,
                Key::Left,
                Key::Right,
            ]
            .into_iter()
            .enumerate()
            {
                if self.sys(9) & (0x200 << i) != 0 && self.e.held(key) {
                    if self.block(self.proc(32 + i)?, depth).await? == 3 {
                        return Ok(true);
                    }
                    if self.sys(9) & 0x100 == 0 {
                        self.e.wait_up(key).await?
                    }
                    break;
                }
            }
        }
        Ok(false)
    }
    fn choices(&mut self, mode: u16) -> R {
        let saved = self.pc;
        self.pc = self.proc(40)?;
        let mut row = 0;
        let mut count = 0;
        let mut skip = self.sys(24) & 255;
        let mut slots = self.sys(25) & 255;
        let mut out = self.sys(22) as usize;
        if mode != 1 {
            self.m[out..out + slots as usize * 4].fill(0)
        }
        while self.next()? != 0 {
            self.pc += 1;
            row += 1;
            let active = !self.take(15) || self.expr()? != 0;
            let at = self.pc;
            while !matches!(self.next()?, 0 | 2) {
                self.pc += 1
            }
            if active {
                count += 1;
                if mode != 1 {
                    if skip > 0 {
                        skip -= 1;
                        continue;
                    }
                    if slots == 0 {
                        break;
                    }
                    self.put(out, at as u16);
                    self.put(out + 2, row);
                    out += 4;
                    slots -= 1;
                }
            }
        }
        if mode == 1 {
            self.set(26, count)
        }
        self.pc = saved;
        Ok(())
    }
}
