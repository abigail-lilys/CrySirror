//! Random numbers, timers, read-message skipping and small switches.

use crate::engine::{Engine, R};
use crate::io::{Civil, vk};
use crate::raster::Rect;

/// Mersenne Twister with the seeding of its 1998 release.
pub(crate) struct Random {
    mt: Box<[u32; 624]>,
    at: usize,
}

impl Random {
    pub fn new(seed: u32) -> Self {
        let mut mt = Box::new([0u32; 624]);
        mt[0] = if seed == 0 { 4357 } else { seed };
        for i in 1..624 {
            mt[i] = mt[i - 1].wrapping_mul(69069);
        }
        Self { mt, at: 624 }
    }
    pub fn next(&mut self) -> u32 {
        if self.at >= 624 {
            for i in 0..624 {
                let y = self.mt[i] & 0x8000_0000 | self.mt[(i + 1) % 624] & 0x7fff_ffff;
                self.mt[i] =
                    self.mt[(i + 397) % 624] ^ y >> 1 ^ if y & 1 == 1 { 0x9908_b0df } else { 0 };
            }
            self.at = 0;
        }
        let mut y = self.mt[self.at];
        self.at += 1;
        y ^= y >> 11;
        y ^= y << 7 & 0x9d2c_5680;
        y ^= y << 15 & 0xefc6_0000;
        y ^ y >> 18
    }
    /// A number from zero up to, but not including, one.
    pub fn unit(&mut self) -> f64 {
        f64::from(self.next()) * 2.328_306_437_080_797_4e-10
    }
    /// A number from zero up to, but not including, `n`.
    pub fn below(&mut self, n: i32) -> i32 {
        (self.unit() * f64::from(n)) as i32
    }
}

const SEEN_BITS: u32 = 1_355_477;
const SEEN_HASHES: u32 = 8;

/// Skipping of messages that were read before.
pub(crate) struct Skip {
    seen: Vec<u8>,
    by_message: bool,
    bits: u32,
    dirty: bool,
    saved_at: u64,
    key_was_down: bool,
    pub enabled: bool,
    pub active: bool,
    pub paused: bool,
    pub skip_unseen: bool,
    pub stop_on_unseen: bool,
    pub stop_on_menu: bool,
    pub stop_on_click: bool,
}

impl Default for Skip {
    fn default() -> Self {
        Self {
            seen: Vec::new(),
            by_message: false,
            bits: 0,
            dirty: false,
            saved_at: 0,
            key_was_down: false,
            enabled: true,
            active: false,
            paused: false,
            skip_unseen: false,
            stop_on_unseen: true,
            stop_on_menu: true,
            stop_on_click: true,
        }
    }
}

impl Skip {
    fn mark(&mut self, bit: u32) -> bool {
        let Some(b) = self.seen.get_mut(bit as usize >> 3) else {
            return false;
        };
        let mask = 1 << (bit & 7);
        let new = *b & mask == 0;
        *b |= mask;
        self.dirty |= new;
        new
    }
    fn after(&mut self, unseen: bool) {
        if unseen && !self.skip_unseen {
            if self.stop_on_unseen {
                self.active = false;
            }
            self.enabled = false;
        } else {
            self.enabled = true;
        }
    }
}

pub(crate) struct Misc {
    pub random: Random,
    pub skip: Skip,
    /// Start and divisor. The first belongs to ZT 1 to 5.
    timers: Vec<(u64, u32)>,
    pub patch_ec: bool,
    pub patch_em: bool,
    pub patch_g0: bool,
    pub result: i32,
    pub areas: Vec<(Rect, i32)>,
    pub clip: Rect,
    pub functions: Vec<(u16, u32)>,
    pub columns: Vec<crate::vars::Slot>,
    pub number_title: String,
    pub registered: i32,
    pub version: i32,
    pub title: String,
}

impl Misc {
    pub fn new(seed: u32) -> Self {
        Self {
            random: Random::new(seed),
            skip: Skip::default(),
            timers: vec![(0, 0); 257],
            patch_ec: true,
            patch_em: false,
            patch_g0: false,
            result: 0,
            areas: vec![(Rect::default(), 0); 256],
            clip: Rect::default(),
            functions: vec![(0, 0); 1024],
            columns: vec![crate::vars::Slot::NONE; 256],
            number_title: String::new(),
            registered: -1,
            version: 0,
            title: String::new(),
        }
    }
    pub fn reset(&mut self) {
        let random = std::mem::replace(&mut self.random, Random::new(1));
        let skip = std::mem::take(&mut self.skip);
        *self = Self {
            random,
            skip,
            ..Self::new(1)
        };
    }
}

const SEEN_FILE: &str = "system35.msgskip";

impl Engine {
    pub(crate) fn random_up_to(&mut self, n: i32) -> i32 {
        if n < 2 {
            n
        } else {
            self.misc.random.below(n) + 1
        }
    }

    // Timers.

    pub(crate) fn set_timer(&mut self, no: usize, divisor: i32, value: i32) {
        let now = self.now();
        if let Some(t) = self.misc.timers.get_mut(no) {
            // Times may begin before the host clock did.
            *t = (now.wrapping_sub(value as u64), divisor as u32);
        }
    }
    pub(crate) fn timer(&mut self, no: usize) -> (u64, u32) {
        self.clock_checked();
        let (base, divisor) = self.misc.timers.get(no).copied().unwrap_or_default();
        (self.now().wrapping_sub(base), divisor.max(1))
    }

    pub(crate) fn cmd_zt(&mut self) -> R {
        let n = self.byte()?;
        match n {
            0 => {
                if self.sc.code.get(self.sc.index..self.sc.index + 2) == Some(&[0x41, 0x7f]) {
                    self.sc.index += 2;
                    self.set_timer(0, 1, 0);
                    return Ok(());
                }
                let to = self.var()?;
                let t = self.io.borrow().civil.unwrap_or_default();
                self.put_time(to, t);
                self.put(to.at(6), i32::from(t.weekday) + 1);
            }
            1 => {
                let v = self.value()?;
                self.set_timer(0, 1, v);
            }
            2..=5 => {
                let to = self.var()?;
                let (ms, _) = self.timer(0);
                let v = match n {
                    2 => ms / 100,
                    3 => ms * 3 / 100,
                    4 => ms * 3 / 50,
                    _ => ms / 10,
                };
                self.put(to, v as i32);
            }
            10 => {
                let [no, base, count] = self.values()?;
                match no {
                    0 => (1..=256).for_each(|i| self.set_timer(i, base, count)),
                    1..=256 => self.set_timer(no as usize, base, count),
                    _ => self.warn("timer number is out of range"),
                }
            }
            11 => {
                let no = self.value()?;
                let to = self.var()?;
                if no <= 256 {
                    let (ms, divisor) = self.timer(no as usize);
                    self.put(to, (ms / u64::from(divisor)) as i32);
                }
            }
            _ => return self.fault(format!("unknown command ZT{n}")),
        }
        Ok(())
    }
    pub(crate) fn put_time(&mut self, to: crate::vars::Slot, t: Civil) {
        let values = [t.year, t.month, t.day, t.hour, t.minute, t.second];
        self.v.copy_in(to, &values);
    }

    // Skipping.

    pub(crate) fn is_skipping(&self) -> bool {
        self.misc.skip.enabled && self.misc.skip.active
    }
    pub(crate) fn skip_init(&mut self) {
        let s = &mut self.misc.skip;
        if !s.seen.is_empty() {
            return;
        }
        s.by_message = self.ain.message_count() > 0;
        s.bits = if s.by_message {
            self.ain.message_count() as u32
        } else {
            SEEN_BITS
        };
        let bytes = s.bits.div_ceil(8) as usize;
        s.seen = match self.store.load(SEEN_FILE) {
            Some(d) if d.len() == bytes + 4 && d[..4] == s.bits.to_le_bytes() => d[4..].to_vec(),
            _ => vec![0; bytes],
        };
    }
    /// Toggle on F1, and keep the record of read messages on disk.
    pub(crate) fn skip_tick(&mut self) {
        let down = self.is_down(vk::F1);
        let now = self.now();
        let s = &mut self.misc.skip;
        if s.key_was_down && !down {
            s.active = !s.active;
        }
        s.key_was_down = down;
        if s.dirty && now >= s.saved_at + 5000 {
            s.dirty = false;
            s.saved_at = now;
            let mut d = s.bits.to_le_bytes().to_vec();
            d.extend_from_slice(&s.seen);
            self.store.save(SEEN_FILE, &d);
        }
    }
    pub(crate) fn saw_message(&mut self) {
        let (page, index) = (self.sc.page as u32, self.sc.index as u32);
        let s = &mut self.misc.skip;
        if s.by_message {
            return;
        }
        let hash = |x: u32, s: u32| x.wrapping_mul(2_654_435_761) >> s;
        let (h1, h2) = (hash(page, 7), hash(index, 15));
        let mut unseen = false;
        for i in 0..SEEN_HASHES {
            unseen |= s.mark(h1.wrapping_add(i.wrapping_mul(h2)) % SEEN_BITS);
        }
        s.after(unseen);
    }
    pub(crate) fn saw_numbered(&mut self, no: u32) {
        let s = &mut self.misc.skip;
        if !s.paused && s.by_message && no < s.bits {
            let unseen = s.mark(no);
            s.after(unseen);
        }
    }
}
