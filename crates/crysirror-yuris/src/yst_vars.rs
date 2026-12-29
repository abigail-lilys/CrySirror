// SPDX-License-Identifier: MPL-2.0
//! Variable commands `VARACT[]` and `VARINFO[]` (0.495 manual pages
//! `variable/varact.html`, `variable/varinfo.html`, plus the 0.555
//! queries `SJISCODE`, `STRFIRST` and `STRTYPE`). Character positions
//! count characters (a CP932 double-byte character is one) from 1.
use super::{NumericArray, Runtime, ScriptString, StringArray, syn};
use anyhow::{Context, Result, bail, ensure};

fn cp932(s: &str) -> Vec<u8> {
    super::source::encode_text(s)
}

/// `@A()` / `$A()`: a whole-array operand.
fn whole_array(raw: &str) -> Option<(char, String)> {
    let raw = raw.trim();
    let sigil = raw.chars().next().filter(|c| matches!(c, '@' | '$'))?;
    let name = raw[1..].strip_suffix("()")?;
    (!name.is_empty() && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'.'))
        .then(|| (sigil, name.to_ascii_uppercase()))
}

/// Half-width to full-width: ASCII 0x21–0x7E, the space and half-width
/// katakana (voiced marks join the preceding kana).
fn han_to_zen(s: &str) -> String {
    const KANA: &str = "。「」、・ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン゛゜";
    let kana: Vec<char> = KANA.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(s.len());
    for c in s.chars() {
        match c {
            ' ' => out.push('\u{3000}'),
            '\u{21}'..='\u{7e}' => out.push(char::from_u32(c as u32 - 0x21 + 0xff01).unwrap()),
            '\u{ff61}'..='\u{ff9f}' => {
                let full = kana[(c as u32 - 0xff61) as usize];
                let voiced = |base: char, mark: u32| -> Option<char> {
                    let b = base as u32;
                    let ok = match mark {
                        1 => "カキクケコサシスセソタチツテトハヒフヘホウ".contains(base),
                        _ => "ハヒフヘホ".contains(base),
                    };
                    ok.then(|| if base == 'ウ' { 'ヴ' } else { char::from_u32(b + mark).unwrap() })
                };
                match (full, out.last().copied()) {
                    ('゛', Some(prev)) if voiced(prev, 1).is_some() => *out.last_mut().unwrap() = voiced(prev, 1).unwrap(),
                    ('゜', Some(prev)) if voiced(prev, 2).is_some() => *out.last_mut().unwrap() = voiced(prev, 2).unwrap(),
                    _ => out.push(full),
                }
            }
            c => out.push(c),
        }
    }
    out.into_iter().collect()
}

/// Full-width ASCII and the ideographic space to half-width; kana stay.
fn zen_to_han(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\u{3000}' => ' ',
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xff01 + 0x21).unwrap(),
            c => c,
        })
        .collect()
}

fn fold(s: &str, upper: bool, wide: bool) -> String {
    s.chars()
        .map(|c| match (upper, c) {
            (true, 'a'..='z') => c.to_ascii_uppercase(),
            (false, 'A'..='Z') => c.to_ascii_lowercase(),
            (true, '\u{ff41}'..='\u{ff5a}') if wide => char::from_u32(c as u32 - 0x20).unwrap(),
            (false, '\u{ff21}'..='\u{ff3a}') if wide => char::from_u32(c as u32 + 0x20).unwrap(),
            _ => c,
        })
        .collect()
}

/// Decimal form of a number as YU-RIS converts it to text.
pub(super) fn number_text(v: syn::Value) -> String {
    match v {
        syn::Value::Int(i) => i.to_string(),
        v => {
            let f = v.f64();
            if f.fract() == 0. && f.abs() < 1e15 { format!("{f:.0}") } else { format!("{f}") }
        }
    }
}

impl Runtime {
    fn flag(&self, a: &syn::Args, key: &str) -> Result<bool> {
        a.get(key).map(|v| self.n(v).map(|n| n != 0.)).transpose().map(|v| v.unwrap_or(false))
    }

    /// Store a number in `@X` or `@A(i…)`.
    pub(super) fn store_number(&mut self, target: &str, value: syn::Value) -> Result<()> {
        let target = target.trim();
        if target.contains('(') {
            let (name, index) = self.array_target(target)?;
            return self.write_array_num(name, index, value, None, false);
        }
        self.write_num(Self::variable(target)?, value, None, false)
    }

    pub(super) fn numeric_array_mut(&mut self, name: &str) -> Option<&mut NumericArray> {
        if self.current.arrays.contains_key(name) {
            self.current.arrays.get_mut(name)
        } else {
            self.global_arrays.get_mut(name)
        }
    }
    pub(super) fn numeric_array(&self, name: &str) -> Option<&NumericArray> {
        self.current.arrays.get(name).or_else(|| self.global_arrays.get(name))
    }
    pub(super) fn string_array_mut(&mut self, name: &str) -> Option<(&mut StringArray, &mut Vec<usize>)> {
        let in_current = matches!(self.current.strings.get(name), Some(ScriptString::Array(..)));
        let slot = if in_current { self.current.strings.get_mut(name) } else { self.shared_strings.get_mut(name) };
        match slot {
            Some(ScriptString::Array(a, dims)) => Some((a, dims)),
            _ => None,
        }
    }
    pub(super) fn string_array(&self, name: &str) -> Option<(&StringArray, &Vec<usize>)> {
        match self.current.strings.get(name).filter(|v| matches!(v, ScriptString::Array(..))).or_else(|| self.shared_strings.get(name)) {
            Some(ScriptString::Array(a, dims)) => Some((a, dims)),
            _ => None,
        }
    }

    pub(super) fn var_act(&mut self, raw: &str) -> Result<()> {
        let a = syn::args(raw)?;
        if a.contains_key("INIT") && !a.contains_key("SET") {
            return self.var_init(&a);
        }
        let set = a.get("SET").context("VARACT needs SET")?.clone();
        let out = a.get("LET").cloned();
        // 0.2xx declares REDIM and DIMSIZE…DIMSIZE8, but the 0.292 handler
        // (`0x439e80`) never reads them: they are evaluated and ignored.
        let mut a = a;
        if self.release() > 0 && self.release() < 300 {
            let unread: Vec<String> = a.keys().filter(|k| *k == "REDIM" || k.starts_with("DIMSIZE")).cloned().collect();
            for k in unread {
                let v = a.remove(&k).unwrap();
                self.value(&v)?;
            }
            if a.keys().all(|k| k == "SET" || k == "LET") {
                return Ok(());
            }
        }
        // Resizing and shifting one-dimensional arrays.
        let dim_key = ["DIMSIZE", "DIMSIZE+", "DIMSIZE-"].into_iter().find(|k| a.contains_key(*k));
        if dim_key.is_some() || a.contains_key("PUSH") || a.contains_key("POP") {
            let (sigil, name) = whole_array(&set).context("VARACT array operations need SET=@A() or $A()")?;
            let n = |key: &str| -> Result<Option<i64>> { a.get(key).map(|v| self.value(v).map(|v| v.int())).transpose() };
            let (dim, push, pop) = (dim_key.map(|k| n(k)).transpose()?.flatten(), n("PUSH")?, n("POP")?);
            let resize = |len: usize, dims: &[usize]| -> Result<usize> {
                ensure!(dims.len() == 1, "VARACT DIMSIZE/PUSH/POP need a one-dimensional array");
                let next = match (dim_key, dim) {
                    (Some("DIMSIZE+"), Some(d)) => len as i64 + d,
                    (Some("DIMSIZE-"), Some(d)) => len as i64 - d,
                    (Some(_), Some(d)) => d,
                    _ => len as i64,
                };
                ensure!((1..=super::STRING_ARRAY_EXTENT as i64).contains(&next), "VARACT array size {next}");
                Ok(next as usize)
            };
            if sigil == '@' {
                let array = self.numeric_array_mut(&name).with_context(|| format!("unbound YST array @{name}"))?;
                let len = resize(array.len, &array.dims)?;
                array.written.retain(|i, _| *i < len);
                array.len = len;
                array.dims = vec![len];
                if let Some(at) = push {
                    let at = usize::try_from(at).ok().filter(|i| *i < len).context("VARACT PUSH index")?;
                    let moved: Vec<_> = array.written.range(at..).map(|(i, v)| (*i + 1, *v)).filter(|(i, _)| *i < len).collect();
                    array.written.retain(|i, _| *i < at);
                    array.written.extend(moved);
                }
                if let Some(at) = pop {
                    let at = usize::try_from(at).ok().filter(|i| *i < len).context("VARACT POP index")?;
                    let moved: Vec<_> = array.written.range(at + 1..).map(|(i, v)| (*i - 1, *v)).collect();
                    array.written.retain(|i, _| *i < at);
                    array.written.extend(moved);
                }
            } else {
                let (array, dims) = self.string_array_mut(&name).with_context(|| format!("unbound YST string array ${name}"))?;
                let len = resize(array.len, dims)?;
                array.written.retain(|i, _| *i < len);
                array.len = len;
                *dims = vec![len];
                if let Some(at) = push {
                    let at = usize::try_from(at).ok().filter(|i| *i < len).context("VARACT PUSH index")?;
                    let moved: Vec<_> = array.written.range(at..).map(|(i, v)| (*i + 1, v.clone())).filter(|(i, _)| *i < len).collect();
                    array.written.retain(|i, _| *i < at);
                    array.written.extend(moved);
                }
                if let Some(at) = pop {
                    let at = usize::try_from(at).ok().filter(|i| *i < len).context("VARACT POP index")?;
                    let moved: Vec<_> = array.written.range(at + 1..).map(|(i, v)| (*i - 1, v.clone())).collect();
                    array.written.retain(|i, _| *i < at);
                    array.written.extend(moved);
                }
                array.bytes = array.default.len() + array.written.values().map(String::len).sum::<usize>();
            }
            return Ok(());
        }
        let target = out.unwrap_or_else(|| set.clone());
        if self.flag(&a, "TYPE")? {
            if set.trim_start().starts_with('@') {
                let text = number_text(self.value(&set)?);
                return self.store_string(&target, text, false, false);
            }
            let text = self.string_expr(&set)?;
            let t = text.trim();
            let value = match t.parse::<i64>() {
                Ok(i) => syn::Value::Int(i),
                Err(_) => t.parse::<f64>().map(syn::Value::Flt).unwrap_or(syn::Value::Int(0)),
            };
            return self.store_number(&target, value);
        }
        let text = self.string_expr(&set)?;
        let chars: Vec<char> = text.chars().collect();
        let range = || -> Result<(usize, usize)> {
            let pos = a.get("POS").map(|v| self.value(v).map(|v| v.int())).transpose()?.unwrap_or(1);
            let start = usize::try_from(pos.max(1) - 1).unwrap_or(0).min(chars.len());
            let length = a.get("LENGTH").map(|v| self.value(v).map(|v| v.int())).transpose()?;
            let end = length.map_or(chars.len(), |l| start.saturating_add(usize::try_from(l.max(0)).unwrap_or(0)).min(chars.len()));
            Ok((start, end))
        };
        let result: String = if self.flag(&a, "COPY")? {
            let (s, e) = range()?;
            chars[s..e].iter().collect()
        } else if self.flag(&a, "CUT")? {
            let (s, e) = range()?;
            chars[..s].iter().chain(&chars[e..]).collect()
        } else if self.flag(&a, "UPPER")? {
            fold(&text, true, false)
        } else if self.flag(&a, "UPPER2")? {
            fold(&text, true, true)
        } else if self.flag(&a, "LOWER")? {
            fold(&text, false, false)
        } else if self.flag(&a, "LOWER2")? {
            fold(&text, false, true)
        } else if self.flag(&a, "HANTOZEN")? {
            han_to_zen(&text)
        } else if self.flag(&a, "ZENTOHAN")? {
            zen_to_han(&text)
        } else {
            bail!("VARACT without an operation: {raw}")
        };
        self.store_string(&target, result, false, false)
    }

    pub(super) fn var_info(&mut self, raw: &str) -> Result<()> {
        let a = syn::args(raw)?;
        let set = a.get("SET").context("VARINFO needs SET")?.trim().to_owned();
        let out = a.get("LET").context("VARINFO needs LET")?.clone();
        let whole = whole_array(&set);
        let index = |key: &str, default: i64| -> Result<i64> {
            a.get(key).map(|v| self.value(v).map(|v| v.int())).transpose().map(|v| v.unwrap_or(default))
        };
        let result: i64 = if self.flag(&a, "TYPE")? {
            if set.starts_with('$') {
                3
            } else if let Some((_, name)) = &whole {
                i64::from(self.numeric_array(name).context("unbound YST array")?.float) + 1
            } else {
                i64::from(self.value(&set)?.is_float()) + 1
            }
        } else if self.flag(&a, "LENGTH")? {
            self.string_expr(&set)?.chars().count() as i64
        } else if self.flag(&a, "DIMNUM")? {
            let (sigil, name) = whole.context("VARINFO DIMNUM needs SET=@A()")?;
            if sigil == '@' {
                self.numeric_array(&name).context("unbound YST array")?.dims.len() as i64
            } else {
                self.string_array(&name).context("unbound YST string array")?.1.len() as i64
            }
        } else if let Some(k) = (1..=8usize).find(|k| {
            let key = if *k == 1 { "DIMSIZE".to_owned() } else { format!("DIMSIZE{k}") };
            a.contains_key(&key)
        }) {
            let (sigil, name) = whole.context("VARINFO DIMSIZE needs SET=@A()")?;
            let dims = if sigil == '@' {
                self.numeric_array(&name).context("unbound YST array")?.dims.clone()
            } else {
                self.string_array(&name).context("unbound YST string array")?.1.clone()
            };
            dims.get(k - 1).map_or(0, |d| *d as i64)
        } else if self.flag(&a, "SEARCH")? {
            let (sigil, name) = whole.context("VARINFO SEARCH needs SET=@A()")?;
            let from = usize::try_from(index("NO", 0)?.max(0)).unwrap_or(0);
            if sigil == '$' {
                let needle = self.string_expr(a.get("STR").context("VARINFO SEARCH needs STR")?)?;
                let (array, _) = self.string_array(&name).context("unbound YST string array")?;
                (from..array.len).find(|i| array.get(*i).is_some_and(|v| *v == needle)).map_or(-1, |i| i as i64)
            } else {
                let needle = if let Some(v) = a.get("INT") { self.value(v)? } else { self.value(a.get("FLT").context("VARINFO SEARCH needs INT or FLT")?)? };
                let array = self.numeric_array(&name).context("unbound YST array")?;
                (from..array.len).find(|i| array.get(*i).is_some_and(|v| v.f64() == needle.f64())).map_or(-1, |i| i as i64)
            }
        } else if self.flag(&a, "SJISCODE")? {
            // Code of the first character: a byte, or lead << 8 | trail.
            let bytes = cp932(&self.string_expr(&set)?);
            match bytes.as_slice() {
                [] => 0,
                [lead @ (0x81..=0x9f | 0xe0..=0xfc), trail, ..] => i64::from(*lead) << 8 | i64::from(*trail),
                [b, ..] => i64::from(*b),
            }
        } else if self.flag(&a, "UTF8CODE")? {
            // 0.495 only: the first character's UTF-8 bytes, big-endian, by
            // analogy with SJISCODE (no 0.495 program is available to check).
            let text = self.string_expr(&set)?;
            text.chars().next().map_or(0, |c| {
                let mut buf = [0u8; 4];
                c.encode_utf8(&mut buf).bytes().fold(0i64, |acc, b| acc << 8 | i64::from(b))
            })
        } else if self.flag(&a, "STRTYPE")? {
            // Width of the first character: 1 single-byte, 2 double-byte.
            let bytes = cp932(&self.string_expr(&set)?);
            match bytes.first() {
                None => bail!("VARINFO STRTYPE of an empty string"),
                Some(0x81..=0x9f | 0xe0..=0xfc) => 2,
                Some(_) => 1,
            }
        } else if self.flag(&a, "STRFIRST")? {
            // Lowest element of [NO, NO2] by ASCII-case-folded CP932 bytes.
            let (_, name) = whole.filter(|(s, _)| *s == '$').context("VARINFO STRFIRST needs SET=$A()")?;
            let (array, _) = self.string_array(&name).context("unbound YST string array")?;
            let (lo, hi) = (index("NO", 0)?, index("NO2", array.len as i64 - 1)?);
            ensure!(0 <= lo && lo <= hi && (hi as usize) < array.len, "VARINFO STRFIRST range {lo}..{hi}");
            let key = |i: i64| cp932(array.get(i as usize).unwrap()).to_ascii_lowercase();
            (lo..=hi).fold(lo, |best, i| if key(i) < key(best) { i } else { best })
        } else {
            bail!("VARINFO without a query: {raw}")
        };
        self.store_number(&out, syn::Value::Int(result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn width_conversions_follow_the_manual() {
        assert_eq!(han_to_zen("Ab 1ｶﾞﾊﾟ"), "Ａｂ\u{3000}１ガパ");
        assert_eq!(zen_to_han("Ａｂ\u{3000}１ガ"), "Ab 1ガ");
        assert_eq!(fold("aＡｂz", true, false), "AＡｂZ");
        assert_eq!(fold("aＡｂz", true, true), "AＡＢZ");
    }
}

impl Runtime {
    /// `VARACT[INIT G_INT… G_FLT… G_STR…]` (`0x454c78`): reset the globals of
    /// the selected save groups and types to their declared values.
    fn var_init(&mut self, a: &syn::Args) -> Result<()> {
        let mut masks = [0u8; 3];
        for (t, prefix) in ["G_INT", "G_FLT", "G_STR"].iter().enumerate() {
            for (g, suffix) in ["", "2", "3", "4"].iter().enumerate() {
                if a.get(&format!("{prefix}{suffix}")).map(|v| self.value(v).map(|v| v.int() != 0)).transpose()?.unwrap_or(false) {
                    masks[t] |= 1 << g;
                }
            }
        }
        let program = self.program.as_ref().context("no program")?;
        let lines: Vec<String> = program
            .globals
            .iter()
            .filter_map(|l| match &l.op {
                super::Op::Native(name, raw) if name.starts_with("G_") => Some(format!("{name}\u{0}{raw}")),
                _ => None,
            })
            .collect();
        for line in lines {
            let (name, raw) = line.split_once('\u{0}').unwrap();
            let var = raw.split(['=', '(', '[']).next().unwrap_or("").trim().trim_start_matches(['@', '$']).to_ascii_uppercase();
            let Some(&(group, kind)) = self.program.as_ref().unwrap().groups.get(&var) else { continue };
            if !(1..=4).contains(&group) || !(1..=3).contains(&kind) || masks[usize::from(kind - 1)] & (1 << (group - 1)) == 0 {
                continue;
            }
            match name {
                "G_INT" => self.assign(raw, Some(false), true)?,
                "G_FLT" => self.assign(raw, Some(true), true)?,
                "G_STR" => self.assign_string(raw, true, true)?,
                _ => {}
            }
        }
        Ok(())
    }
}
