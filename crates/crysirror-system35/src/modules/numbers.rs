//! Array and number helpers: ShArray, ShCalc, Math and RandMT.

use crate::engine::{Engine, R};
use crate::vars::Slot;

const FULL: i32 = 65535;

pub(super) struct Numbers {
    keys: [u16; 4],
    scale: i64,
    total: i64,
    table: i32,
}

impl Default for Numbers {
    fn default() -> Self {
        Self {
            keys: [0x7a7a, 0xadad, 0xbcbc, 0xcece],
            scale: 1,
            total: 0,
            table: 0,
        }
    }
}

/// What an array function compares an element with.
enum Test {
    Equal(u16),
    Unequal(u16),
    Below(u16),
    Above(u16),
    /// Strictly between two values.
    Between(u16, u16),
    Masked(u16, u16),
}

impl Test {
    fn holds(&self, v: u16) -> bool {
        match *self {
            Test::Equal(n) => v == n,
            Test::Unequal(n) => v != n,
            Test::Below(n) => v < n,
            Test::Above(n) => v > n,
            Test::Between(low, high) => v > low && v < high,
            Test::Masked(mask, n) => v & mask == n,
        }
    }
}

impl Engine {
    fn array(&mut self) -> R<Slot> {
        self.var()
    }
    fn count(&mut self) -> R<usize> {
        Ok(self.value()? as usize)
    }

    /// `ShArray`. Most names are a verb, a test and the word "Array". The
    /// published sources leave some combinations out. Those follow the pattern
    /// of their siblings, with the argument count the sources give.
    pub(super) fn call_arrays(&mut self, name: &str) -> R<bool> {
        match name {
            "GetAtArray" => {
                let from = self.array()?;
                let (count, how) = (self.count()?, self.value()?);
                let to = self.var()?;
                let all = self.v.copy_out(from, count.max(1));
                let total = all[1..].iter().fold(i32::from(all[0]), |sum, &v| {
                    let v = i32::from(v);
                    match how {
                        1 => sum.saturating_add(v),
                        2 => sum.saturating_mul(v),
                        3 => sum & v,
                        4 => sum | v,
                        5 => sum ^ v,
                        _ => sum,
                    }
                });
                self.put(to, total.min(FULL));
            }
            "AddAtArray" | "SubAtArray" | "MulAtArray" | "DivAtArray" | "MinAtArray"
            | "MaxAtArray" => {
                let [a, b] = self.vars()?;
                let count = self.count()?;
                let with = self.v.copy_out(b, count);
                for (t, &v) in self.v.tail_mut(a).iter_mut().zip(&with) {
                    *t = match &name[..3] {
                        "Add" => t.saturating_add(v),
                        "Sub" => t.saturating_sub(v),
                        "Mul" => t.saturating_mul(v),
                        "Div" => t.checked_div(v).unwrap_or(0),
                        "Min" => (*t).max(v),
                        _ => (*t).min(v),
                    };
                }
            }
            "AndNumArray" | "OrNumArray" | "XorNumArray" => {
                let a = self.array()?;
                let (count, with) = (self.count()?, self.value()? as u16);
                for t in self.v.tail_mut(a).iter_mut().take(count) {
                    match &name[..2] {
                        "An" => *t &= with,
                        "Or" => *t |= with,
                        _ => *t ^= with,
                    }
                }
            }
            "GrepLowOrderArray" | "GrepHighOrderArray" => {
                self.next_in_order(name.starts_with("GrepLow"))?
            }
            "CopyArrayToRect" => {
                let from = self.array()?;
                let [w, _h, x, y] = self.values()?;
                let to = self.array()?;
                let [dw, dh] = self.values()?;
                self.copy_cells(from.at((y * w + x) as usize), w, to, dw, (dw, dh));
            }
            "CopyRectToArray" => {
                let from = self.array()?;
                let [w, h] = self.values()?;
                let to = self.array()?;
                let [dw, _dh, x, y] = self.values()?;
                self.copy_cells(from, w, to.at((y * dw + x) as usize), dw, (w, h));
            }
            "ChangeSecretArray" => self.secret_array()?,
            _ => return self.tested_array(name),
        }
        Ok(true)
    }

    fn copy_cells(&mut self, from: Slot, stride: i32, to: Slot, to_stride: i32, size: (i32, i32)) {
        for y in 0..size.1.max(0) {
            let row = self
                .v
                .copy_out(from.at((y * stride) as usize), size.0.max(0) as usize);
            self.v.copy_in(to.at((y * to_stride) as usize), &row);
        }
    }

    fn tested_array(&mut self, name: &str) -> R<bool> {
        let Some(verb) = ["Set", "And", "Or", "Enum", "Grep", "Change"]
            .into_iter()
            .find(|v| name.starts_with(v))
        else {
            return Ok(false);
        };
        let rest = &name[verb.len()..];
        let (test, pair) = match (rest.strip_suffix("Array"), rest.strip_suffix("Array2")) {
            (Some(t), _) => (t, false),
            (_, Some(t)) if matches!(verb, "Enum" | "Grep") => (t, true),
            _ => return Ok(false),
        };
        let known: &[&str] = if pair {
            &["Equ", "Not", "EquNot"]
        } else {
            &["Equ", "Not", "Low", "High", "Range", "AndEqu"]
        };
        if !known.contains(&test) {
            return Ok(false);
        }

        let a = self.array()?;
        let second = if pair { Some(self.array()?) } else { None };
        let mask = if test == "AndEqu" {
            self.value()? as u16
        } else {
            0
        };
        let count = self.count()?;
        let first = self.value()? as u16;
        let make = |test: &str, n: u16| {
            if test == "Not" {
                Test::Unequal(n)
            } else {
                Test::Equal(n)
            }
        };
        let mut other = None;
        let check = match test {
            "Low" => Test::Below(first),
            "High" => Test::Above(first),
            "Range" => Test::Between(first, self.value()? as u16),
            "AndEqu" => Test::Masked(mask, first),
            _ if pair => {
                let n = self.value()? as u16;
                other = Some(make(if test == "EquNot" { "Not" } else { test }, n));
                make(if test == "EquNot" { "Equ" } else { test }, first)
            }
            _ => make(test, first),
        };
        let mut hits: Vec<bool> = self
            .v
            .copy_out(a, count)
            .into_iter()
            .map(|v| check.holds(v))
            .collect();
        if let (Some(b), Some(check)) = (second, other) {
            let b = self.v.copy_out(b, count);
            hits.iter_mut()
                .zip(b)
                .for_each(|(h, v)| *h &= check.holds(v));
        }

        match verb {
            "Enum" => {
                let to = self.var()?;
                self.put(to, hits.iter().filter(|&&h| h).count() as i32);
            }
            "Grep" => {
                let [place, found] = self.vars()?;
                let at = hits.iter().position(|&h| h);
                self.put(found, at.is_some().into());
                if let Some(at) = at {
                    self.put(place, at as i32);
                }
            }
            "Change" => {
                let to = self.value()? as u16;
                for (t, _) in self.v.tail_mut(a).iter_mut().zip(hits).filter(|(_, h)| *h) {
                    *t = to;
                }
            }
            _ => {
                let to = self.array()?;
                for (t, h) in self.v.tail_mut(to).iter_mut().zip(hits) {
                    let h = u16::from(h);
                    match verb {
                        "Set" => *t = h,
                        "And" => *t &= h,
                        _ => *t |= h,
                    }
                }
            }
        }
        Ok(true)
    }

    /// Find the next smallest (or largest) element that is not marked yet.
    fn next_in_order(&mut self, rising: bool) -> R {
        let a = self.array()?;
        let count = self.count()?;
        let [low, high] = self.values()?;
        let [marks, place, found] = self.vars()?;
        let all = self.v.copy_out(a, count);
        let used = self.v.copy_out(marks, count);
        let free = || {
            all.iter()
                .zip(&used)
                .enumerate()
                .filter(|(_, (_, u))| **u == 0)
                .map(|(i, (v, _))| (i, i32::from(*v)))
        };
        let exact = if rising { low } else { high };
        let best = free().find(|&(_, v)| v == exact).or_else(|| {
            if rising {
                free()
                    .filter(|&(_, v)| v > low && v < high)
                    .min_by_key(|&(i, v)| (v, i))
            } else {
                free()
                    .filter(|&(_, v)| v >= low && v < high)
                    .min_by_key(|&(i, v)| (-v, i))
            }
        });
        self.put(found, best.is_some().into());
        if let Some((i, _)) = best {
            self.put(place, i as i32);
            self.put(marks.at(i), 1);
        }
        Ok(())
    }

    fn secret_array(&mut self) -> R {
        let a = self.array()?;
        let (count, what) = (self.count()?, self.value()?);
        let to = self.var()?;
        let mut result = 0;
        match what {
            0 | 1 if (1..=4).contains(&count) => {
                if what == 0 {
                    self.v.set(a, self.dll.numbers.keys[count - 1]);
                } else {
                    self.dll.numbers.keys[count - 1] = self.v.get(a);
                }
                result = 1;
            }
            2 | 3 => {
                let keys = self.dll.numbers.keys;
                let mut pad = keys[3] ^ 0x5a5a;
                for (i, t) in self.v.tail_mut(a).iter_mut().take(count).enumerate() {
                    let before = *t;
                    *t ^= pad;
                    pad = keys[i & 3] ^ if what == 2 { *t } else { before };
                    result ^= pad;
                    if i & 2 != 0 {
                        pad = !pad ^ (i * 3) as u16;
                    }
                    if i & 4 != 0 {
                        pad = pad.rotate_right(4);
                    }
                }
            }
            _ => {}
        }
        self.v.set(to, result);
        Ok(())
    }

    // Wide numbers.

    fn number(&mut self, wide: bool) -> R<i64> {
        let from = self.var()?;
        let low = i64::from(self.v.get(from));
        Ok(if wide {
            low + (i64::from(self.v.get(from.at(1))) << 16)
        } else {
            low
        })
    }
    fn put_wide(&mut self, to: Slot, n: i64) {
        self.v.set(to, n as u16);
        self.put(to.at(1), (n >> 16).min(0xffff) as i32);
    }

    /// `ShCalc`: one wide accumulator, scaled by a chosen base. The 16 and 32
    /// bit forms the sources leave out work like their siblings.
    pub(super) fn call_calc(&mut self, name: &str) -> R<bool> {
        let wide = name.ends_with("32");
        match name {
            "SetIntNumBase" => self.dll.numbers.scale = self.value()?.into(),
            "GetIntNum16" | "GetIntNum32" => {
                let to = self.var()?;
                let n = self
                    .dll
                    .numbers
                    .total
                    .checked_div(self.dll.numbers.scale)
                    .unwrap_or(0);
                if wide {
                    self.put_wide(to, n);
                } else {
                    self.put(to, n.min(FULL.into()) as i32);
                }
            }
            "SetIntNum16" | "SetIntNum32" | "AddIntNum16" | "AddIntNum32" | "SubIntNum16"
            | "SubIntNum32" | "MulIntNum16" | "MulIntNum32" | "DivIntNum16" | "DivIntNum32" => {
                let n = self.number(wide)?;
                let c = &mut self.dll.numbers;
                let n = n.wrapping_mul(c.scale);
                c.total = match &name[..3] {
                    "Set" => n,
                    "Add" => c.total.wrapping_add(n),
                    "Sub" => c.total.wrapping_sub(n),
                    "Mul" => c.total.wrapping_mul(n),
                    _ => c.total.checked_div(n).unwrap_or(0),
                };
            }
            "CmpIntNum16" | "CmpIntNum32" => {
                let n = self.number(wide)?.wrapping_mul(self.dll.numbers.scale);
                let how = self.value()?;
                let to = self.var()?;
                let total = self.dll.numbers.total;
                let hit = match how {
                    1 => n == total,
                    2 => n > total,
                    3 => n < total,
                    4 => n >= total,
                    5 => n <= total,
                    _ => {
                        self.warn(format!("ShCalc.{name} has no comparison {how}"));
                        return Ok(true);
                    }
                };
                self.put(to, hit.into());
            }
            "GetLengthNum16" | "GetLengthNum32" => {
                let n = self.number(wide)?;
                let to = self.var()?;
                self.put(to, n.to_string().len() as i32);
            }
            "NumToRate" | "NumToRateNum" => {
                let [n, b, c, up] = self.values()?;
                let to = self.var()?;
                let (by, over) = if name == "NumToRate" { (c, b) } else { (b, c) };
                let product = i64::from(n) * i64::from(by);
                let over = i64::from(over.max(1));
                self.put(
                    to,
                    (product / over + i64::from(up != 0 && product % over != 0)) as i32,
                );
            }
            "SetRandomSeed" => {
                let seed = self.value()?;
                self.misc.random = crate::misc::Random::new(seed as u32);
            }
            "GetRandomNumA" => self.random_to_var()?,
            "NumToBit" => {
                let n = self.value()?;
                let to = self.var()?;
                self.put(to, if n < 17 { 1 << (n - 1).max(0) } else { 0 });
            }
            "BitToNum" => {
                let n = self.value()? as u32;
                let to = self.var()?;
                self.put(
                    to,
                    if n.is_power_of_two() {
                        n.trailing_zeros() as i32 + 1
                    } else {
                        0
                    },
                );
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// One to `n`. Zero and one stand for themselves.
    fn random_to_var(&mut self) -> R {
        let n = self.value()?;
        let to = self.var()?;
        let got = if n < 2 {
            n
        } else {
            (self.misc.random.unit() * f64::from(n)) as i32 + 1
        };
        self.put(to, got);
        Ok(())
    }
    pub(super) fn call_random(&mut self, name: &str) -> R<bool> {
        match name {
            "Init" | "RandMTInit" => {
                self.value()?;
            }
            "Get" | "RandMTGet" => self.random_to_var()?,
            "GetNoOverlap" => {
                let [low, n] = self.values()?;
                let to = self.var()?;
                let got = (self.misc.random.unit() * f64::from(n)) as i32 + low;
                self.put(to, got);
            }
            "RandMTMakeNumTable" => self.dll.numbers.table = self.value()?,
            "RandMTGetNumTable" => {
                let to = self.var()?;
                let got = (self.misc.random.unit() * f64::from(self.dll.numbers.table)) as i32 + 1;
                self.put(to, got);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}
