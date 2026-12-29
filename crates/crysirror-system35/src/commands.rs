//! The command table, and the commands that need no file of their own.

use crate::engine::{Engine, Quirk, R, Stop};
use crate::io::{Kind, vk};
use crate::raster::Rect;
use crate::script::{COLOR, PLACE, SIZE};
use crate::vars::Slot;
use crate::width::{has_full, has_half, number, wide_number};

/// Answer of the registry command, and the one file name it stands for.
const REGISTRY: &[u8] = b"*regReadString*";

const FAILED: i32 = 255;

impl Engine {
    pub(crate) async fn command(&mut self) -> R {
        let c = self.byte()?;
        match c {
            0 => {}
            0x20 | 0x80.. => {
                self.sc.index -= 1;
                let text = self.message_text()?;
                self.add_text(&text).await?;
            }
            b'!' | 0x10..=0x17 => self.assign(c)?,
            b'#' => {
                let mut at = self.addr()?;
                let n = self.value()? as usize;
                if n != 0 {
                    at = crate::script::le32(&self.sc.code, at + 4 * (n - 1)) as usize;
                }
                self.set_table(self.sc.page, at)?;
            }
            b'$' => self.cmd_choice()?,
            b'%' => match self.value()? {
                0 => self.return_far()?,
                page => self.call_page(page as usize)?,
            },
            b'&' => {
                let page = self.value()? as usize;
                self.jump_page(page);
            }
            b'@' | b'>' => self.sc.index = self.addr()?,
            b'<' => self.loop_head()?,
            b'\\' => match self.addr()? {
                0 => self.return_near()?,
                at => self.call_near(at),
            },
            b'{' => {
                let yes = self.value()? != 0;
                let at = self.addr()?;
                if !yes {
                    self.sc.index = at;
                }
            }
            b'~' => match self.word()? {
                0 => {
                    self.misc.result = self.value()?;
                    self.return_far()?;
                }
                0xffff => {
                    let to = self.var()?;
                    self.put(to, self.misc.result);
                }
                page => {
                    let at = self.addr()?;
                    self.call_page_at(usize::from(page) - 1, at)?;
                }
            },
            b']' => self.cmd_select().await?,
            b'/' => self.long_command().await?,
            b'A' => {
                self.any_key().await?;
                self.next_page(true).await?;
            }
            b'B' => self.cmd_b().await?,
            b'C' => self.cmd_c().await?,
            b'D' => self.cmd_d()?,
            b'E' => self.cmd_e()?,
            b'F' => self.cmd_f()?,
            b'G' => self.cmd_g()?,
            b'H' => self.show_number(false).await?,
            b'I' => self.cmd_i().await?,
            b'J' => self.cmd_j()?,
            b'K' => self.cmd_k()?,
            b'L' => self.cmd_l()?,
            b'M' => self.cmd_m().await?,
            b'N' => self.cmd_n().await?,
            b'O' => {}
            b'P' => self.cmd_p().await?,
            b'Q' => self.cmd_q()?,
            b'R' => self.next_line(),
            b'S' => self.cmd_s()?,
            b'T' => {
                let [x, y] = self.values()?;
                self.msg.set_location(x, y);
            }
            b'U' => self.cmd_u()?,
            b'V' => self.cmd_v().await?,
            b'W' => self.cmd_w()?,
            b'X' => {
                let no = self.value()? as usize;
                let text = self.v.text(no).to_vec();
                self.add_text(&text).await?;
            }
            b'Y' => self.cmd_y().await?,
            b'Z' => self.cmd_z().await?,
            _ => return self.fault(format!("unknown command {c:02x}")),
        }
        Ok(())
    }

    fn message_text(&mut self) -> R<Vec<u8>> {
        use crate::io::Encoding::*;
        let mut out = Vec::new();
        loop {
            let c = self.peek();
            let pair = match (c, self.v.encoding) {
                (0x20, _) | (0x80.., Utf8) | (0xa0..=0xdf, Sjis) | (0x80 | 0xff, Gbk) => false,
                (0x80.., _) => true,
                _ => return Ok(out),
            };
            out.push(self.byte()?);
            if pair {
                out.push(self.byte()?);
            }
        }
    }

    fn assign(&mut self, op: u8) -> R {
        let to = self.variable()?;
        let by = self.value()?;
        let old = i32::from(self.v.get(to));
        let v = match op {
            0x10 => (old + by).min(0xffff),
            0x11 => (old - by).max(0),
            0x12 => old.saturating_mul(by).min(0xffff),
            0x13 => old.checked_div(by).unwrap_or(0),
            0x14 => old.checked_rem(by).unwrap_or(0),
            0x15 => old & by,
            0x16 => old | by,
            0x17 => old ^ by,
            _ => by,
        };
        self.put(to, v);
        Ok(())
    }

    fn loop_head(&mut self) -> R {
        let again = match self.byte()? {
            0 => {
                self.word()?;
                false
            }
            1 => true,
            n => return self.fault(format!("unknown loop kind {n}")),
        };
        let exit = self.addr()?;
        let var = self.var()?;
        let [limit, up, step] = self.values()?;
        let mut v = i32::from(self.v.get(var));
        let over = match up {
            0 => {
                v -= if again { step } else { 0 };
                let over = v < limit;
                if over && !again {
                    v -= step;
                }
                over
            }
            1 => {
                v += if again { step } else { 0 };
                v > limit
            }
            n => return self.fault(format!("unknown loop direction {n}")),
        };
        if over {
            self.sc.index = exit;
            v = v.max(0);
        }
        self.put(var, v);
        Ok(())
    }

    /// H and HH: a number in the message.
    async fn show_number(&mut self, half: bool) -> R {
        let width = self.byte()?;
        let n = self.value()?;
        let s = if half {
            number(n, width)
        } else {
            wide_number(n, width)
        };
        let s = self.native(&s);
        self.add_text(&s).await
    }

    // D: arrays.

    fn cmd_d(&mut self) -> R {
        match self.byte()? {
            b'C' => {
                let [page, last, save] = self.values()?;
                if !self.v.allocate(page as usize, last as usize + 1, save != 0) {
                    self.warn("array cannot be allocated");
                }
            }
            b'I' => {
                let page = self.value()?;
                let [used, size] = self.vars()?;
                let (a, b) = self.v.page_status(page as usize);
                self.v.set(used, a.into());
                self.v.set(size, b);
            }
            b'S' => {
                let pointer = self.var()?;
                let array = self.var()?;
                let [offset, page] = self.values()?;
                if !self.v.bind(array.var, pointer, offset as u32, page as u32) {
                    self.warn("array cannot be bound");
                }
            }
            b'R' => {
                let array = self.var()?;
                self.v.unbind(array.var);
            }
            b'F' => {
                let to = self.var()?;
                let [count, v] = self.values()?;
                self.each(to, count, |_| v as u16);
            }
            c => return self.fault(format!("unknown command D{c:02x}")),
        }
        Ok(())
    }
    /// Change up to `count` variables in a row.
    fn each(&mut self, from: Slot, count: i32, mut f: impl FnMut(u16) -> u16) {
        for v in self.v.tail_mut(from).iter_mut().take(count as usize) {
            *v = f(*v);
        }
    }

    // F: data tables.

    fn cmd_f(&mut self) -> R {
        let what = self.byte()?;
        match what {
            1 => self.cmd_f1_string()?,
            2 | 3 => {
                let to = self.var()?;
                let skip = self.value()? as usize * 2;
                if what == 2 {
                    self.sc.table_move(skip);
                    self.table_words(to, 1, true);
                } else {
                    let rest = self.sc.table_rest();
                    let v = rest
                        .get(skip..skip + 2)
                        .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
                    self.v.set(to, v);
                }
            }
            4 | 5 => {
                let to = self.var()?;
                let count = self.value()?;
                self.table_words(to, count, what == 4);
            }
            6 => {
                let to = self.var()?;
                let no = self.value()?;
                if let Some(c) = self.misc.columns.get_mut(no as usize) {
                    *c = to;
                }
            }
            7 => {
                let [width, count] = self.values()?;
                for i in 0..count as usize {
                    for j in 0..width as usize {
                        let to = self.misc.columns.get(j).copied().unwrap_or(Slot::NONE);
                        self.table_words(to.at(i), 1, true);
                    }
                }
            }
            8..=11 => {
                let [_, _] = self.values()?;
                self.missing(&format!("F{what}"));
            }
            _ => {}
        }
        Ok(())
    }

    // I: input and pointer.

    async fn cmd_i(&mut self) -> R {
        match self.byte()? {
            b'K' => self.cmd_ik().await?,
            b'M' => self.cmd_im()?,
            b'C' => {
                let no = self.value()?;
                let old = self.var()?;
                self.put(old, self.input.cursor);
                self.set_cursor(no);
            }
            b'Z' => {
                let [x, y] = self.values()?;
                self.move_pointer(x, y, true, false).await?;
            }
            b'X' => {
                let to = self.var()?;
                self.put(to, self.is_skipping().into());
            }
            b'Y' => match self.value()? {
                n @ (0 | 1) => self.misc.skip.active = n == 1,
                n @ (2 | 3) => self.misc.skip.stop_on_menu = n == 2,
                _ => {}
            },
            b'G' => {
                let to = self.var()?;
                let [first, count, _] = self.values()?;
                self.clock_checked();
                for i in 0..count as usize {
                    let down = self.is_down(first as usize + i);
                    self.v.set(to.at(i), down.into());
                }
            }
            b'E' => {
                let [no, link] = self.values()?;
                self.load_cursor(no, link);
            }
            c => return self.fault(format!("unknown command I{c:02x}")),
        }
        Ok(())
    }

    // K: network play. Nobody answers.

    fn cmd_k(&mut self) -> R {
        let c = self.byte()?;
        match c {
            b'I' => {
                let to = self.var()?;
                let [_, _] = self.values()?;
                self.put(to, 0);
            }
            b'K' => {
                self.value()?;
            }
            b'N' | b'P' | b'R' => {
                let to = self.var()?;
                self.put(to, 0);
            }
            b'Q' => {
                let to = self.var()?;
                self.value()?;
                self.put(to, 0);
            }
            b'W' => {
                self.var()?;
                self.value()?;
            }
            _ => return self.fault(format!("unknown command K{c:02x}")),
        }
        self.missing(&format!("K{}", c as char));
        Ok(())
    }

    // L: loading.

    fn cmd_l(&mut self) -> R {
        match self.byte()? {
            b'D' => {
                let no = self.value()?;
                let v = if no <= 0 {
                    FAILED
                } else {
                    self.load_all(no - 1)?
                };
                self.set_rnd(v);
            }
            b'P' => {
                let no = self.value()?;
                let to = self.var()?;
                let count = self.value()?;
                let v = if no <= 0 {
                    FAILED
                } else {
                    self.load_part(no - 1, to, count as usize)
                };
                self.set_rnd(v);
            }
            b'T' => {
                let no = self.value()?;
                let to = self.var()?;
                let time = self.save_name(no - 1).and_then(|n| self.store.modified(&n));
                self.put_time(to, time.unwrap_or_default());
                self.set_rnd(if time.is_some() { 0 } else { FAILED });
            }
            b'E' => self.load_loose(b':')?,
            b'L' => self.cmd_ll()?,
            b'H' => {
                let what = self.byte()?;
                let how = self.byte()?;
                let no = self.value()?;
                match what {
                    b'G' => match how {
                        1 => self.misc.registered = no,
                        2 => self.misc.registered = -1,
                        3 => self.set_rnd((no == self.misc.registered).into()),
                        _ => {}
                    },
                    b'D' | b'M' | b'S' | b'W' => self.set_rnd(FAILED),
                    c => return self.fault(format!("unknown command LH{c:02x}")),
                }
            }
            b'C' => self.cmd_lc(b':')?,
            b'X' => self.cmd_lx()?,
            c => return self.fault(format!("unknown command L{c:02x}")),
        }
        Ok(())
    }
    fn load_loose(&mut self, end: u8) -> R {
        let what = self.byte()?;
        let raw = self.string(end)?;
        let name = self.file_name(&raw);
        let v = if what == 0 {
            let to = self.var()?;
            let count = self.value()?;
            self.load_values(&name, to, count as usize)
        } else {
            let [first, count] = self.values()?;
            if what != 1 {
                self.missing(&format!("LE{what}"));
                return Ok(());
            }
            self.load_texts(&name, first as usize, count as usize)
        };
        self.set_rnd(v);
        Ok(())
    }
    fn save_loose(&mut self, end: u8) -> R {
        let what = self.byte()?;
        let raw = self.string(end)?;
        let name = self.file_name(&raw);
        let v = if what == 0 {
            let from = self.var()?;
            let count = self.value()?;
            self.save_values(&name, from, count as usize)
        } else {
            let [first, count] = self.values()?;
            if what != 1 {
                self.missing(&format!("QE{what}"));
                return Ok(());
            }
            self.save_texts(&name, first as usize, count as usize)
        };
        self.saved(v);
        Ok(())
    }
    fn cmd_ll(&mut self) -> R {
        let what = self.byte()?;
        let link = self.value()?;
        if what != 0 {
            let [_, _] = self.values()?;
            self.missing(&format!("LL{what}"));
            self.set_rnd(FAILED);
            return Ok(());
        }
        let to = self.var()?;
        let count = self.value()?;
        let data = usize::try_from(link - 1)
            .ok()
            .and_then(|n| self.files.read(Kind::Data, n));
        let v = match data {
            Some(d) => {
                let words: Vec<u16> = d
                    .chunks_exact(2)
                    .take(count as usize)
                    .map(|b| u16::from_le_bytes([b[0], b[1]]))
                    .collect();
                self.v.copy_in(to, &words);
                0
            }
            None => FAILED,
        };
        self.set_rnd(v);
        Ok(())
    }
    fn cmd_lx(&mut self) -> R {
        let c = self.byte()?;
        match c {
            b'X' => {
                let [kind, no] = self.values()?;
                let to = self.var()?;
                if kind != 5 {
                    self.missing(&format!("LXX{kind}"));
                    return Ok(());
                }
                match self.save_name(no - 1).and_then(|n| self.store.modified(&n)) {
                    Some(t) => {
                        self.put_time(to, t);
                        self.put(to.at(6), t.weekday.into());
                        self.set_rnd(0);
                    }
                    None => self.set_rnd(FAILED),
                }
                return Ok(());
            }
            b'G' => {
                self.value()?;
                self.string(b':')?;
                self.string(b':')?;
            }
            b'O' => {
                let [_, _, _] = self.values()?;
                self.set_rnd(FAILED);
            }
            b'C' => {
                self.value()?;
            }
            b'L' | b'P' => {
                let [_, _, _] = self.values()?;
            }
            b'S' => {
                self.value()?;
                let [_, _] = self.vars()?;
            }
            b'R' | b'W' => {
                self.value()?;
                self.var()?;
                self.value()?;
            }
            _ => return self.fault(format!("unknown command LX{c:02x}")),
        }
        self.missing(&format!("LX{}", c as char));
        Ok(())
    }

    // M: strings.

    async fn cmd_m(&mut self) -> R {
        match self.byte()? {
            b'S' => self.cmd_ms(b':')?,
            b'P' => self.cmd_mp().await?,
            b'I' => self.cmd_mi(b':').await?,
            b'A' => {
                let [to, from] = self.values()?;
                let text = self.v.text(from as usize).to_vec();
                self.v.append_text(to as usize, &text);
            }
            b'C' => {
                let [a, b] = self.values()?;
                let same = self.v.text(a as usize) == self.v.text(b as usize);
                self.set_rnd(same.into());
            }
            b'T' => self.cmd_mt(b':')?,
            b'M' => {
                let [to, from] = self.values()?;
                let text = self.v.text(from as usize).to_vec();
                self.v.set_text(to as usize, text);
            }
            b'H' => self.number_text(false)?,
            b'V' => self.misc.version = self.value()?,
            b'L' => {
                let to = self.var()?;
                let no = self.value()?;
                self.put(to, self.v.text_len(no as usize) as i32);
            }
            b'D' => {
                let [to, from, len] = self.values()?.map(|v| v as usize);
                self.v.copy_text(to, 0, from, 0, len);
            }
            b'E' => {
                let [to, at, from, start, len] = self.values()?.map(|v| v as usize);
                self.v.copy_text(to, at, from, start, len);
            }
            b'F' => {
                let to = self.var()?;
                let [no, key, start] = self.values()?.map(|v| v as usize);
                match self.v.find_text(no, start, &self.v.text(key).to_vec()) {
                    Some(at) => {
                        self.put(to, at as i32);
                        self.set_rnd(0);
                    }
                    None => self.set_rnd(FAILED),
                }
            }
            b'Z' => {
                self.byte()?;
                let [_, count, _] = self.values()?;
                self.v.resize_strings(count as usize);
            }
            b'G' => self.cmd_mg()?,
            b'J' => {
                let [no, x, y, size, max] = self.values()?;
                self.move_pointer(x, y, false, false).await?;
                let old = self.str_utf8(no);
                if let Some(s) = self.ask_text_at(x, y, size, &old, max).await? {
                    let s = self.native(&s);
                    self.v.set_text(no as usize, s);
                }
            }
            b'N' => {
                let what = self.byte()?;
                let no = self.value()? as usize;
                let at = self.var()?;
                match what {
                    0 => {
                        let n = self.v.text_to_vars(no, at);
                        self.set_rnd(n as i32);
                    }
                    1 => self.v.text_from_vars(no, at),
                    n => self.missing(&format!("MN{n}")),
                }
            }
            c => return self.fault(format!("unknown command M{c:02x}")),
        }
        Ok(())
    }
    fn cmd_ms(&mut self, end: u8) -> R {
        let no = self.value()?;
        let text = self.string(end)?;
        self.v.set_text(no as usize, text);
        Ok(())
    }
    async fn cmd_mi(&mut self, end: u8) -> R {
        let [no, max] = self.values()?;
        let title = self.string(end)?;
        let (title, old) = (self.utf8(&title), self.str_utf8(no));
        if let Some(s) = self.ask_text(&title, &old, max).await? {
            let s = self.native(&s);
            self.v.set_text(no as usize, s);
        }
        Ok(())
    }
    fn number_text(&mut self, half: bool) -> R {
        let [no, width, n] = self.values()?;
        let s = if half {
            number(n, width as u8)
        } else {
            wide_number(n, width as u8)
        };
        let s = self.native(&s);
        self.v.set_text(no as usize, s);
        Ok(())
    }
    fn cmd_mt(&mut self, end: u8) -> R {
        let title = self.string(end)?;
        let title = self.utf8(&title);
        if title == "Ｒａｎｃｅ４　－教団の遺産－　Ｆｏｒ　Ｗｉｎ９５　" {
            self.input.wait_flags = 0;
        }
        if self.quirk == Quirk::None {
            self.quirk = match title.as_str() {
                "闘神都市Ⅱ　ｆｏｒ　Ｗｉｎ９５　" => Quirk::Toushin2,
                "RanceⅣ　－教団の遺産－　for Windows　" => Quirk::Rance4V2,
                "ＲＡＮＣＥ２" => Quirk::Rance2,
                "Ｒａｎｃｅ３" => Quirk::Rance3,
                "Rance3" => Quirk::Rance3Eng,
                "Rance4 -Legacy of the Sect- For Win95 " => Quirk::Rance4Eng,
                "俺の下であがけ" => Quirk::Agake,
                "ＰＥＲＳＩＯＭ" => Quirk::Persiom,
                _ => Quirk::None,
            };
        }
        self.io.borrow_mut().title = Some(title.clone());
        self.misc.title = title;
        Ok(())
    }

    // N: numbers in bulk.

    async fn cmd_n(&mut self) -> R {
        let what = self.byte()?;
        match what {
            b'B' => {
                let [to, from] = self.vars()?;
                let count = self.value()? as usize;
                // Overlapping ranges fill forward, one value at a time.
                for i in 0..count {
                    let (a, b) = (to.at(i), from.at(i));
                    if !self.v.valid(a) || !self.v.valid(b) {
                        break;
                    }
                    self.v.set(a, self.v.get(b));
                }
            }
            b'C' => {
                let to = self.var()?;
                let count = self.value()?;
                self.each(to, count, |_| 0);
            }
            b'+' | b'-' | b'*' | b'/' => {
                let to = self.var()?;
                let [n, count] = self.values()?;
                let n = n as u16;
                self.each(to, count, |v| match what {
                    b'+' => v.wrapping_add(n),
                    b'-' => v.saturating_sub(n),
                    b'*' => v.wrapping_mul(n),
                    _ => v.checked_div(n).unwrap_or(0),
                });
            }
            b'>' | b'<' | b'=' => {
                let from = self.var()?;
                let [n, count] = self.values()?;
                let to = self.var()?;
                let n = n as u16;
                self.pairs(from, to, count, |a, _| {
                    match what {
                        b'>' => a > n,
                        b'<' => a < n,
                        _ => a == n,
                    }
                    .into()
                });
            }
            b'\\' | b'~' => {
                let to = self.var()?;
                let count = self.value()?;
                let mask = if what == b'~' { 0xffff } else { 1 };
                self.each(to, count, |v| v ^ mask);
            }
            b'&' | b'|' | b'^' => {
                let from = self.var()?;
                let count = self.value()?;
                let to = self.var()?;
                self.pairs(from, to, count, |a, b| match what {
                    b'&' => a & b,
                    b'|' => a | b,
                    _ => a ^ b,
                });
            }
            b'R' => {
                let n = self.value()?;
                let to = self.var()?;
                self.put(to, (n as f32).sqrt() as i32);
            }
            b'O' => {
                let how = self.byte()?;
                let [to, from] = self.vars()?;
                let count = self.value()? as usize;
                match how {
                    0 => {
                        let bits = self.v.copy_out(from, count);
                        let words: Vec<u16> = bits
                            .chunks(16)
                            .map(|c| {
                                c.iter()
                                    .enumerate()
                                    .fold(0, |w, (i, b)| w | (b & 1) << (15 - i))
                            })
                            .collect();
                        self.v.copy_in(to, if count == 0 { &[0] } else { &words });
                    }
                    1 => {
                        let words = self.v.copy_out(from, count.div_ceil(16));
                        let bits: Vec<u16> = (0..count)
                            .map(|i| words[i / 16] >> (15 - i % 16) & 1)
                            .collect();
                        self.v.copy_in(to, &bits);
                    }
                    n => self.missing(&format!("NO{n}")),
                }
            }
            b'P' => {
                let [a, b] = self.vars()?;
                let count = self.value()? as usize;
                let to = self.var()?;
                let same = self.v.copy_out(a, count) == self.v.copy_out(b, count);
                self.put(to, same.into());
            }
            b'I' => {
                let to = self.var()?;
                let [initial, low, high] = self.values()?;
                let title = self.misc.number_title.clone();
                match self.ask_number(&title, initial, low, high).await? {
                    Some(n) => {
                        self.put(to, n);
                        self.set_rnd(0);
                    }
                    None => self.set_rnd(FAILED),
                }
            }
            b'T' => self.cmd_nt(b':')?,
            b'D' => self.cmd_nd()?,
            c => return self.fault(format!("unknown command N{c:02x}")),
        }
        Ok(())
    }
    fn pairs(&mut self, from: Slot, to: Slot, count: i32, f: impl Fn(u16, u16) -> u16) {
        for i in 0..count as usize {
            let (a, b) = (from.at(i), to.at(i));
            if !self.v.valid(b) {
                break;
            }
            let v = f(self.v.get(a), self.v.get(b));
            self.v.set(b, v);
        }
    }
    fn cmd_nt(&mut self, end: u8) -> R {
        let title = self.string(end)?;
        self.misc.number_title = self.utf8(&title);
        Ok(())
    }
    fn cmd_nd(&mut self) -> R {
        let what = self.byte()?;
        let wide = |e: &Self, n: i32| e.v.wide.get(n as usize).copied().unwrap_or(0.);
        match what {
            b'C' => {
                let [to, n] = self.values()?;
                if let Some(w) = self.v.wide.get_mut(to as usize) {
                    *w = n.into();
                }
            }
            b'D' => {
                let to = self.var()?;
                let n = self.value()?;
                let v = wide(self, n);
                self.put(to, v as i64 as i32);
            }
            b'M' | b'A' | b'H' => {
                let [_, _] = self.values()?;
                self.missing(&format!("ND{}", what as char));
            }
            b'+' | b'-' | b'*' | b'/' => {
                let [to, a, b] = self.values()?;
                let (a, b) = (wide(self, a), wide(self, b));
                let v = match what {
                    b'+' => a + b,
                    b'-' => a - b,
                    b'*' => a * b,
                    _ => a / b,
                };
                if let Some(w) = self.v.wide.get_mut(to as usize) {
                    *w = v;
                }
            }
            c => return self.fault(format!("unknown command ND{c:02x}")),
        }
        Ok(())
    }

    // Q: saving.

    fn saved(&mut self, v: i32) {
        self.set_rnd(v);
        if v > 200 {
            self.warn(format!("saving failed with {v}"));
        }
    }
    fn cmd_q(&mut self) -> R {
        match self.byte()? {
            b'D' => {
                let no = self.value()?;
                let v = if no <= 0 {
                    FAILED
                } else {
                    self.save_all(no - 1)
                };
                self.saved(v);
            }
            b'P' => {
                let no = self.value()?;
                let from = self.var()?;
                let count = self.value()?;
                let v = if no <= 0 {
                    FAILED
                } else {
                    self.save_part(no - 1, from, count as usize)
                };
                self.saved(v);
            }
            b'C' => {
                let [to, from] = self.values()?;
                let v = if to <= 0 || from <= 0 {
                    FAILED
                } else {
                    self.copy_save(to - 1, from - 1)
                };
                self.saved(v);
            }
            b'E' => self.save_loose(b':')?,
            c => return self.fault(format!("unknown command Q{c:02x}")),
        }
        Ok(())
    }

    // U: the call stack.

    fn cmd_u(&mut self) -> R {
        match self.byte()? {
            b'C' => {
                let how = self.byte()?;
                let n = self.value()?;
                match how {
                    0 => self.clear_stack(true)?,
                    1 => self.drop_label_calls(n as u16)?,
                    2 => self.drop_page_calls(n as u16)?,
                    3 => self.clear_stack(false)?,
                    _ => {}
                }
            }
            b'D' => match self.value()? {
                0 => self.start_script()?,
                1 => self.return_far()?,
                n => self.warn(format!("UD {n} is unknown")),
            },
            b'R' => {
                let to = self.var()?;
                let i = self.sc.info();
                let values = [
                    0,
                    i.page_calls,
                    i.label_calls,
                    i.var_pushes,
                    i.label_calls_after_page_call,
                    i.var_pushes_after_call,
                ];
                self.v.copy_in(to, &values.map(|v| v as u16));
            }
            b'S' => {
                let from = self.var()?;
                let count = self.value()?;
                self.push_vars(from, count as usize);
            }
            b'G' => {
                let to = self.var()?;
                let count = self.value()?;
                self.pop_vars(to, count as usize)?;
            }
            b'P' => {
                let how = self.byte()?;
                match how {
                    0 => {
                        let [_, _] = self.values()?;
                    }
                    1 => {
                        self.string(b':')?;
                        self.value()?;
                    }
                    _ => {
                        self.string(b':')?;
                        self.string(b':')?;
                    }
                }
                self.missing(&format!("UP{how}"));
            }
            c => return self.fault(format!("unknown command U{c:02x}")),
        }
        Ok(())
    }

    // Z: settings.

    async fn cmd_z(&mut self) -> R {
        match self.byte()? {
            b'C' => {
                let [what, n] = self.values()?;
                *match what {
                    0 => &mut self.cg.bank,
                    1 => &mut self.msg.color,
                    2 => &mut self.sel.color,
                    3 => &mut self.sel.frame_color,
                    4 => &mut self.sel.back_color,
                    5 => &mut self.msg.frame_color,
                    6 => &mut self.msg.back_color,
                    7 => &mut self.msg.prompt_color,
                    10 => &mut self.sel.enclose,
                    11 => &mut self.sel.selected_color,
                    13 => &mut self.msg.opacity,
                    14 => &mut self.sel.opacity,
                    15 => &mut self.sel.preset,
                    _ => {
                        self.warn(format!("ZC {what} is unknown"));
                        return Ok(());
                    }
                } = n;
            }
            b'M' => self.msg.size = self.value()?.min(100),
            b'S' => self.sel.size = self.value()?,
            b'B' => self.text.bold = self.value()? > 5,
            b'H' => self.msg.width_mode = self.value()?,
            b'W' => {
                let n = self.value()?;
                if n < 256 {
                    self.msg.wait_on = n > 1 || self.quirk == Quirk::Rance2;
                    self.msg.wait_cancelled = false;
                } else {
                    self.msg.wait_time = n & 0xff;
                    self.msg.wait_cancel = n & 0x200 != 0;
                }
            }
            b'L' => self.msg.line_gap = self.value()?,
            b'E' => self.sel.clears_message = self.value()? != 0,
            b'F' => match self.value()? {
                0 => self.sel.fit_height = true,
                1 => self.sel.fit_height = false,
                2 => self.sel.fit_width = false,
                3 => self.sel.fit_width = true,
                _ => {}
            },
            b'D' => match self.byte()? {
                0..=3 => {
                    self.value()?;
                }
                4 => {
                    let to = self.var()?;
                    self.put(to, 0);
                }
                _ => {}
            },
            b'T' => {
                if matches!(self.peek(), 20 | 21) {
                    let flags = if self.byte()? == 21 {
                        crate::input::CANCELABLE
                    } else {
                        0
                    };
                    let ms = self.value()?;
                    let key = self.key_wait(ms, flags).await?;
                    self.set_rnd(key);
                } else {
                    self.cmd_zt()?;
                }
            }
            b'U' => {
                use crate::io::Encoding::*;
                match self.value()? {
                    0 if self.v.encoding == Utf8 => self.v.encoding = Sjis,
                    1 => self.v.encoding = Utf8,
                    _ => {}
                }
            }
            b'Z' => self.cmd_zz().await?,
            b'G' => {
                let to = self.var()?;
                self.cg.counts = Some(to);
            }
            b'I' => {
                let [key, mode] = self.values()?;
                self.input.set_mode(key, mode);
            }
            b'A' => {
                let what = self.byte()?;
                let n = self.value()?;
                match what {
                    0 => self.text.decoration = n,
                    1 => self.text.decoration_color = n,
                    // Automatic page turns, which the original always does.
                    2 | 3 => {}
                    _ => self.warn(format!("ZA {what} is unknown")),
                }
            }
            b'K' => {
                let [_, _] = self.values()?;
                self.string(b':')?;
            }
            b'R' => {
                let n = self.value()?;
                let to = self.var()?;
                let v = self.random_up_to(n);
                self.put(to, v);
            }
            c => return self.fault(format!("unknown command Z{c:02x}")),
        }
        Ok(())
    }
    async fn cmd_zz(&mut self) -> R {
        let what = self.byte()?;
        match what {
            0 => match self.value()? {
                0 => return Err(Stop::Quit),
                1 => loop {
                    self.frame().await?;
                },
                _ => {}
            },
            2 | 14 => {
                let no = self.value()?;
                if no > 0 {
                    self.v.set_text(
                        no as usize,
                        if what == 2 {
                            &b"Windows"[..]
                        } else {
                            &b"player"[..]
                        },
                    );
                }
            }
            13 => {
                let n = self.value()?;
                if n < 2 {
                    self.text.mincho = n == 1;
                }
            }
            1 | 3 | 4 | 5 | 7 | 8 | 9 | 10 => {
                let to = self.var()?;
                let (desktop, view) = (self.io.borrow().desktop, self.gfx.view);
                let depth = self.gfx.depth().into();
                let size: &[u16] = &match what {
                    3 | 9 => [desktop.0, desktop.1, 24],
                    4 => [self.gfx.width() as u16, self.gfx.height() as u16, depth],
                    5 => [view.w as u16, view.h as u16, depth],
                    _ => [0; 3],
                };
                match what {
                    1 => self.put(to, 1),
                    7 => self.put(to, 0xffff),
                    8 => self.missing("ZZ8"),
                    10 => self.put(to, 0),
                    _ => self.v.copy_in(to, size),
                }
            }
            n => return self.fault(format!("unknown command ZZ{n}")),
        }
        Ok(())
    }

    // 2F xx: the commands of System 3.8 and later.

    async fn long_command(&mut self) -> R {
        let what = self.byte()?;
        match what {
            0x00 => self.pop_state(COLOR)?,
            0x01 => self.pop_state(SIZE)?,
            0x02 => match self.value()? {
                0 => self.sc.push_color(0, self.msg.color as u8),
                1 => self.sc.push_color(1, self.sel.color as u8),
                n => self.warn(format!("TPC {n} is unknown")),
            },
            0x03 => match self.value()? {
                0 => self.sc.push_size(0, self.msg.size),
                1 => self.sc.push_size(1, self.sel.size),
                n => self.warn(format!("TPS {n} is unknown")),
            },
            0x04 => self.pop_state(PLACE)?,
            0x05 => {
                let (x, y) = self.msg.location();
                self.sc.push_place(x, y);
            }
            0x06 | 0x07 => {
                let to = self.var()?;
                let v = self.v.get(to);
                self.v.set(
                    to,
                    if what == 6 {
                        v.saturating_add(1)
                    } else {
                        v.saturating_sub(1)
                    },
                );
            }
            0x08 => self.text.antialias = self.value()? == 1,
            0x09 => {
                let to = self.var()?;
                self.put(to, self.text.antialias.into());
            }
            0x12 => {
                self.string(0)?;
            }
            0x0a..=0x20 | 0x2d..=0x30 | 0x35 | 0x6e | 0x6f | 0x73 => self.cmd_wave(what).await?,
            0x21 => {
                let text = self.string(0)?;
                self.add_text(&text).await?;
            }
            0x22 => self.show_number(true).await?,
            0x23 => self.cmd_lc(0)?,
            0x24 => self.load_loose(0)?,
            0x25 => {
                self.value()?;
                self.string(0)?;
                self.string(0)?;
                self.missing("LXG");
            }
            0x26 => self.cmd_mi(0).await?,
            0x27 => self.cmd_ms(0)?,
            0x28 => self.cmd_mt(0)?,
            0x29 => self.cmd_nt(0)?,
            0x2a => self.save_loose(0)?,
            0x2b => {
                self.byte()?;
                self.string(0)?;
                self.string(0)?;
                self.missing("UP");
            }
            0x2c => self.cmd_f()?,
            0x31 | 0x32 | 0x45 => {
                let at = (self.word()?.into(), self.addr()?);
                *match what {
                    0x31 => &mut self.sel.on_select,
                    0x32 => &mut self.sel.on_cancel,
                    _ => &mut self.sel.on_open,
                } = at;
            }
            0x33 => self.sel.on_select = (0, 0),
            0x34 => self.sel.on_cancel = (0, 0),
            0x46 => self.sel.on_open = (0, 0),
            0x47 => {
                let (page, at) = self.sel.on_open;
                if page != 0 {
                    self.call_page_at(page - 1, at)?;
                }
            }
            0x36 => {
                let [dx, dy, dw, dh, sx, sy, sw, sh, _] = self.values()?;
                let d = Rect::new(dx, dy, dw, dh);
                self.gfx.copy_scaled(Rect::new(sx, sy, sw, sh), d, 0);
                self.gfx.update(d);
            }
            0x37 => {
                self.values::<5>()?;
                self.missing("grFilterRect");
            }
            0x38 => {
                let mut io = self.io.borrow_mut();
                (io.wheel_up, io.wheel_down) = (0, 0);
            }
            0x39 => {
                let [up, down] = self.vars()?;
                self.clock_checked();
                let (a, b) = {
                    let mut io = self.io.borrow_mut();
                    (
                        std::mem::take(&mut io.wheel_up),
                        std::mem::take(&mut io.wheel_down),
                    )
                };
                self.put(up, a as i32);
                self.put(down, b as i32);
            }
            0x3a | 0x3b => {
                let to = self.var()?;
                self.put(
                    to,
                    if what == 0x3a {
                        self.sel.size
                    } else {
                        self.msg.size
                    },
                );
            }
            0x3c => {
                let [no, at] = self.values()?;
                let to = self.var()?;
                let v = self.v.char_type(no as usize, at as usize);
                self.v.set(to, v);
            }
            0x3d => {
                let no = self.value()?;
                let to = self.var()?;
                let n = self.v.text(no as usize).len();
                self.put(to, n as i32);
            }
            0x3e | 0x3f | 0x7a | 0x7b => {}
            0x40 => {
                let from = self.var()?;
                let [count, v] = self.values()?;
                let to = self.var()?;
                let n = self
                    .v
                    .tail(from)
                    .iter()
                    .take(count as usize)
                    .filter(|&&x| i32::from(x) == v)
                    .count();
                self.put(to, n as i32);
            }
            0x41 => {
                let from = self.var()?;
                let [count, v, by, most] = self.values()?;
                let to = self.var()?;
                let mut n = 0;
                self.each(from, count, |x| {
                    // The original stops after the change that reaches the limit.
                    if i32::from(x) == v && (n == 0 || n < most) {
                        n += 1;
                        by as u16
                    } else {
                        x
                    }
                });
                self.put(to, n);
            }
            0x42 => {
                self.values::<9>()?;
                self.missing("grBlendColorRect");
            }
            0x43 => {
                let [x, y, size, color] = self.values()?;
                self.gfx.circle(x, y, size, color);
                self.gfx.update(Rect::new(x, y, size, size));
            }
            0x44 => self.number_text(true)?,
            0x48 => {
                self.string(0)?;
                self.missing("sysOpenShell");
            }
            0x49 => {
                self.string(0)?;
                self.string(0)?;
                self.missing("sysAddWebMenu");
            }
            0x4a => self.input.cursor_ms = self.value()?,
            0x4b => {
                let to = self.var()?;
                self.put(to, self.input.cursor_ms);
            }
            0x4c => {
                let [x, y, sx, sy, w, h] = self.values()?;
                self.gfx.show(Rect::new(sx, sy, w, h), x, y);
            }
            0x4d => {
                self.value()?;
                self.string(0)?;
                self.missing("LXWT");
            }
            0x4e | 0x4f => {
                self.values::<2>()?;
                self.missing(if what == 0x4e { "LXWS" } else { "LXWE" });
            }
            0x50 | 0x51 => {
                self.value()?;
                self.byte()?;
                self.value()?;
                self.missing(if what == 0x50 { "LXWH" } else { "LXWHH" });
            }
            0x52 => {
                let no = self.value()?;
                if no > 0 {
                    self.v.set_text(no as usize, &b"Windows"[..]);
                }
            }
            0x53 => self.misc.patch_ec = self.value()? == 1,
            0x54 => {
                let [x, y, w, h] = self.values()?;
                self.misc.clip = Rect::new(x, y, w, h);
            }
            0x55 => {
                let [dx, dy, sx, sy, w, h] = self.vars()?;
                let get = |e: &Self, s| i32::from(e.v.get(s));
                let full = Rect::new(get(self, dx), get(self, dy), get(self, w), get(self, h));
                let r = full.clip(self.misc.clip);
                if r.is_empty() {
                    self.put(w, 0);
                    self.put(h, 0);
                } else {
                    let (x, y) = (get(self, sx) + r.x - full.x, get(self, sy) + r.y - full.y);
                    for (to, v) in [(sx, x), (sy, y), (dx, r.x), (dy, r.y), (w, r.w), (h, r.h)] {
                        self.put(to, v);
                    }
                }
            }
            0x56 => {
                self.value()?;
                self.string(0)?;
                self.string(0)?;
                self.missing("LXF");
            }
            0x57 => {
                let title = self.string(0)?;
                let [no, max] = self.values()?;
                let to = self.var()?;
                let (title, old) = (self.utf8(&title), self.str_utf8(no));
                if let Some(s) = self.ask_text(&title, &old, max).await? {
                    let s = self.native(&s);
                    self.v.set_text(no as usize, s);
                }
                self.put(to, self.v.text_len(no as usize) as i32);
            }
            0x58 | 0x59 => {
                let no = self.value()?;
                let to = self.var()?;
                let s = self.v.text(no as usize);
                let v = if what == 0x58 {
                    has_half(s)
                } else {
                    has_full(s)
                };
                self.put(to, v.into());
            }
            0x5a => {
                let text = self.string(0)?;
                let text = self.utf8(&text);
                self.notice(&text).await?;
            }
            0x5b => {
                let no = self.value()?;
                let text = self.str_utf8(no);
                self.notice(&text).await?;
            }
            0x5c => {
                let [dx, dy, sx, sy, w, h, level] = self.values()?;
                self.gfx.copy_shadow(Rect::new(sx, sy, w, h), dx, dy, level);
            }
            0x5d => {
                self.values::<2>()?;
                self.missing("grSetCEParam");
            }
            0x5e => self.pan_view().await?,
            0x5f => {
                self.value()?;
            }
            0x60 => {
                let (dll, no) = (self.addr()?, self.addr()?);
                self.call_module(dll, no).await?;
            }
            0x61 => {
                self.values::<2>()?;
                self.missing("gaijiSet");
            }
            0x62 => self.missing("gaijiClearAll"),
            0x63 => {
                let to = self.var()?;
                self.put(to, self.sel.last);
            }
            0x64 | 0x65 => {
                let [kind, no] = self.values()?;
                let to = self.var()?;
                let kind = match kind {
                    1 => Kind::Graphics,
                    2 => Kind::Midi,
                    3 => Kind::Scenario,
                    4 => Kind::Wave,
                    5 => Kind::Resource,
                    _ => Kind::Data,
                };
                let there = usize::try_from(no - 1).is_ok_and(|n| {
                    if what == 0x64 {
                        self.files.linked(kind, n)
                    } else {
                        self.files.exists(kind, n)
                    }
                });
                self.put(to, there.into());
            }
            0x66 => {
                let no = self.value()?;
                let at = (self.word()?, self.addr()? as u32);
                self.set_function(no, at);
            }
            0x67 => {
                let [no, name] = self.values()?;
                let to = self.var()?;
                let name = self.v.text(name as usize);
                let found = self
                    .ain
                    .functions
                    .iter()
                    .find(|f| f.name == name)
                    .map(|f| (f.page, f.index));
                if let Some(at) = found {
                    self.set_function(no, at);
                }
                self.put(to, found.is_some().into());
            }
            0x68 => {
                let no = self.value()?;
                self.set_function(no, (0, 0));
            }
            0x69 => {
                let no = self.value()?;
                match self.misc.functions.get(no as usize).copied() {
                    Some((0, _)) | None => {}
                    Some((page, at)) => self.call_page_at(usize::from(page) - 1, at as usize)?,
                }
            }
            0x6a => self.misc.result = self.value()?,
            0x6b => {
                let to = self.var()?;
                self.put(to, self.misc.result);
            }
            0x6c => self.msg.shown = self.value()? != 0,
            0x6d => {
                let no = self.value()?;
                let to = self.var()?;
                if let Some(name) = self.save_name(no - 1) {
                    self.store.remove(&name);
                }
                self.put(to, 1);
            }
            0x70 => self.misc.patch_em = self.value()? == 1,
            // Whether the player may use the skip menu.
            0x71 => {
                self.value()?;
            }
            0x72 => {
                self.var()?;
                self.missing("winGetFlipFlag");
            }
            0x74 => {
                let text = self.string(0)?;
                let to = self.var()?;
                let text = self.utf8(&text);
                self.notice(&text).await?;
                let cancelled = self.is_down(vk::ESCAPE);
                self.put(to, (!cancelled).into());
                self.missing("dlgErrorOkCancel");
            }
            0x75 => {
                let n = self.value()?;
                self.sel.elements.truncate(n as usize);
            }
            0x76 => {
                let to = self.var()?;
                self.put(to, self.sel.elements.len() as i32);
            }
            0x77 => {
                let [to, no] = self.values()?;
                let text = self.element(no).map(|e| e.text.clone()).unwrap_or_default();
                self.v.set_text(to as usize, text);
            }
            0x78 | 0x79 => {
                let [no, clear] = self.values()?;
                let Some(at) = self.element(no).map(|e| e.target) else {
                    return self.fault(format!("choice {no} does not exist"));
                };
                if what == 0x78 {
                    self.sc.index = at
                } else {
                    self.return_goto(at)?
                }
                if clear != 0 {
                    self.sel.clear();
                }
            }
            0x7c => {
                let no = self.addr()?;
                match self.ain.message(no).map(<[u8]>::to_vec) {
                    Some(text) => {
                        self.add_text(&text).await?;
                        self.saw_numbered(no as u32);
                    }
                    None if !self.ain.present => {
                        return self.fault("this game needs its System39.ain");
                    }
                    None => self.warn(format!("message {no} does not exist")),
                }
            }
            0x7d | 0x7e => {
                let no = self.addr()?;
                self.show_number(what == 0x7e).await?;
                self.saw_numbered(no as u32);
            }
            0x7f => {
                let no = self.addr()?;
                let text = self.value()? as usize;
                let text = self.v.text(text).to_vec();
                self.add_text(&text).await?;
                self.saw_numbered(no as u32);
            }
            0x80 => {
                let page = usize::from(self.word()?);
                let at = self.addr()?;
                self.set_table(page.wrapping_sub(1), at)?;
            }
            0x81 => {
                let to = self.var()?;
                let count = self.value()?;
                self.table_words(to, count, true);
            }
            0x82 => {
                let [first, count] = self.values()?;
                for i in first..first + count {
                    let s = self.table_string();
                    self.v.set_text(i as usize, s);
                }
            }
            0x83 => {
                let n = self.value()?;
                self.sc.table_move(n as usize * 2);
            }
            0x84 => {
                for _ in 0..self.value()? {
                    self.table_string();
                }
            }
            0x85 => {
                let to = self.var()?;
                self.put(to, self.ain.variables as i32);
            }
            0x86 => self.misc.patch_g0 = self.value()? == 1,
            0x87 => {
                let [_, _, answer] = self.values()?;
                let to = self.var()?;
                self.v.set_text(answer as usize, REGISTRY);
                self.put(to, 1);
            }
            0x88 => {
                let no = self.value()?;
                let to = self.var()?;
                let raw = self.v.text(no as usize);
                let there = raw == REGISTRY || self.open_loose(&self.file_name(raw)).is_some();
                self.put(to, there.into());
            }
            0x89 => {
                self.values::<3>()?;
                self.var()?;
                self.missing("timeCheckCurDate");
            }
            0x8a => {
                self.const_string()?;
                self.const_string()?;
                self.missing("dlgManualProtect");
            }
            0x8b => {
                self.const_string()?;
                self.values::<2>()?;
                self.const_string()?;
                let to = self.var()?;
                self.put(to, 1);
            }
            0x8c => return Err(Stop::Restart),
            _ => return self.fault(format!("unknown command 2F{what:02x}")),
        }
        Ok(())
    }
    fn element(&self, no: i32) -> Option<&crate::message::Element> {
        self.sel.elements.get((no as usize).wrapping_sub(1))
    }
    fn set_function(&mut self, no: i32, at: (u16, u32)) {
        match self.misc.functions.get_mut(no as usize) {
            Some(f) => *f = at,
            None => self.warn("function number is out of range"),
        }
    }

    /// Slide the view over the surface.
    async fn pan_view(&mut self) -> R {
        let [x, y, ms, cancel] = self.values()?;
        let from = self.gfx.view;
        let start = self.now();
        loop {
            let t = (self.now() - start) as i64;
            if t >= i64::from(ms) {
                break;
            }
            let at = |a: i32, b: i32| a + (i64::from(b - a) * t / i64::from(ms)) as i32;
            self.gfx
                .set_view(Rect::new(at(from.x, x), at(from.y, y), from.w, from.h));
            self.gfx.update_all();
            let flags = if cancel != 0 {
                crate::input::CANCELABLE
            } else {
                0
            };
            if self.key_wait(16, flags).await? != 0 && cancel != 0 {
                break;
            }
        }
        self.gfx.set_view(Rect::new(x, y, from.w, from.h));
        self.gfx.update_all();
        Ok(())
    }
}
