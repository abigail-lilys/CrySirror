// SPDX-License-Identifier: MPL-2.0
//! Per-client ICU common data. Read the offset directory and execute the
//! forward Unicode break automata without installing data process-wide.
//! Binary formats: ICU 73 common/ucmndata.cpp, rbbidata.h and ucptrie_impl.h.
use super::{utf16_grapheme_boundaries, utf16_line_boundaries, utf16_word_boundaries};
use anyhow::{Context, Result, ensure};

fn short(data: &[u8], i: usize) -> Result<usize> {
    Ok(u16::from_le_bytes(
        data.get(i..)
            .and_then(|s| s.get(..2))
            .context("short ICU u16")?
            .try_into()?,
    ) as usize)
}
fn word(data: &[u8], i: usize) -> Result<usize> {
    Ok(u32::from_le_bytes(
        data.get(i..)
            .and_then(|s| s.get(..4))
            .context("short ICU u32")?
            .try_into()?,
    ) as usize)
}
fn part(data: &[u8], i: usize) -> Result<&[u8]> {
    data.get(word(data, i)?..)
        .and_then(|tail| tail.get(..word(data, i + 4).ok()?))
        .context("invalid ICU section")
}
fn payload<'a>(data: &'a [u8], format: &[u8; 4], major: u8) -> Result<&'a [u8]> {
    let n = short(data, 0)?;
    ensure!(
        n >= 24
            && n <= data.len()
            && data[2..4] == [0xda, 0x27]
            && data[8..10] == [0, 0]
            && &data[12..16] == format
            && data[16] == major,
        "invalid ICU data header"
    );
    Ok(&data[n..])
}

/// Immutable snapshot. Keep only the executable break tables, not the whole
/// caller-owned data file (which can also contain locale strings and images).
#[derive(Default, Debug)]
pub struct BreakData {
    graphemes: Option<Rules>,
    words: Option<Rules>,
    lines: Option<Rules>,
}
impl BreakData {
    pub fn load(bytes: &[u8]) -> Result<Self> {
        let data = if bytes.get(2..4) == Some(&[0xda, 0x27]) {
            bytes
        } else {
            bytes.get(8..).context("missing ICU prefix")?
        };
        let body = payload(data, b"CmnD", 1)?;
        let count = word(body, 0)?;
        ensure!(count <= (body.len() - 4) / 8, "invalid ICU directory");
        let end = 4 + 8 * count;
        let mut result = Self::default();
        let mut prior = b"".as_slice();
        let mut previous = end;
        let mut names_end = end;
        for i in 0..count {
            let name_at = word(body, 4 + 8 * i)?;
            let offset = word(body, 8 + 8 * i)?;
            if i == 0 {
                names_end = offset;
            }
            ensure!(
                offset >= previous && offset < body.len() && name_at >= end && name_at < names_end,
                "bad ICU entry"
            );
            previous = offset;
            let raw = &body[name_at..names_end];
            let name = &raw[..raw
                .iter()
                .take(1024)
                .position(|&b| b == 0)
                .context("invalid ICU entry name")?];
            ensure!(name > prior, "unordered ICU entries");
            prior = name;
            let Some(sep) = name.iter().position(|&c| c == b'/') else {
                continue;
            };
            let path = &name[sep + 1..];
            let slot = match path {
                b"brkitr/char.brk" => &mut result.graphemes,
                b"brkitr/word.brk" => &mut result.words,
                b"brkitr/line.brk" => &mut result.lines,
                _ => continue,
            };
            let limit = if i + 1 < count {
                word(body, 16 + 8 * i)?
            } else {
                body.len()
            };
            let blob = body.get(offset..limit).context("bad ICU record length")?;
            ensure!(slot.is_none(), "ambiguous ICU rule");
            *slot = Some(Rules::load(payload(blob, b"Brk ", 6)?)?);
        }
        Ok(result)
    }
    pub fn graphemes(&self, text: &[u16]) -> Vec<bool> {
        self.graphemes.as_ref().map_or_else(
            || utf16_grapheme_boundaries(text),
            |r| r.run(text, utf16_grapheme_boundaries),
        )
    }
    pub fn words(&self, text: &[u16]) -> Vec<bool> {
        self.words.as_ref().map_or_else(
            || utf16_word_boundaries(text),
            |r| r.run(text, utf16_word_boundaries),
        )
    }
    pub fn lines(&self, text: &[u16]) -> Vec<bool> {
        self.lines.as_ref().map_or_else(
            || utf16_line_boundaries(text),
            |r| r.run(text, utf16_line_boundaries),
        )
    }
}

// Prevalidate the trie once. Retain the shared data blocks and flatten
// the multistage indices into one offset per block of 16 code points.
#[derive(Debug)]
struct Classes {
    blocks: Vec<u32>,
    values: Vec<u16>,
    high: u16,
}
impl Classes {
    fn load(data: &[u8], categories: usize) -> Result<Self> {
        ensure!(word(data, 0)? == 0x54726933, "invalid ICU code point trie");
        let options = short(data, 4)?;
        let size = short(data, 6)?;
        let length = short(data, 8)? | ((options & 0xf000) << 4);
        let limit = short(data, 14)? << 9;
        ensure!(
            options & 0xf8 == 0 && matches!(options & 7, 0 | 2) && length >= 2 && limit <= 0x110000,
            "unsupported break trie"
        );
        let idx = data.get(16..16 + size * 2).context("truncated ICU index")?;
        let lookup = |k| short(idx, k * 2);
        let raw = &data[16 + size * 2..];
        let mut values = Vec::with_capacity(length);
        for i in 0..length {
            let v = if options & 7 == 2 {
                *raw.get(i).context("truncated ICU bytes")? as usize
            } else {
                short(raw, i * 2)?
            };
            ensure!(v < categories, "invalid ICU category");
            values.push(v as u16);
        }
        let mut blocks = Vec::with_capacity(limit / 16);
        for cp in (0..limit).step_by(16) {
            let block = if cp < 65536 {
                lookup(cp >> 6)? + (cp & 63)
            } else {
                let mid = lookup(1020 + (cp >> 14))?;
                let leaf = lookup(mid + ((cp >> 9) & 31))?;
                let pos = (cp >> 4) & 31;
                if leaf < 0x8000 {
                    lookup(leaf + pos)?
                } else {
                    let slot = (leaf & 0x7fff) + 9 * (pos >> 3);
                    let top = (lookup(slot)? << (2 + 2 * (pos & 7))) & 0x30000;
                    top | lookup(slot + 1 + (pos & 7))?
                }
            };
            ensure!(block + 16 <= length, "bad ICU trie block");
            blocks.push(block as u32);
        }
        Ok(Self {
            blocks,
            high: values[length - 2],
            values,
        })
    }
    fn get(&self, c: usize) -> usize {
        self.blocks
            .get(c >> 4)
            .map_or(self.high, |&b| self.values[b as usize + (c & 15)]) as usize
    }
}

#[derive(Debug)]
struct Rules {
    classes: Classes,
    stride: usize,
    rows: Vec<u16>,
    dictionary: usize,
    marks: usize,
    bof: bool,
}
fn codepoint(input: &[u16], pos: usize) -> (usize, usize) {
    let unit = input[pos] as usize;
    if (0xd800..=0xdbff).contains(&unit)
        && let Some(&trail @ 0xdc00..=0xdfff) = input.get(pos + 1)
    {
        return (
            0x10000 + ((unit - 0xd800) << 10) + trail as usize - 0xdc00,
            pos + 2,
        );
    }
    (unit, pos + 1)
}
impl Rules {
    fn load(bytes: &[u8]) -> Result<Self> {
        ensure!(
            word(bytes, 0)? == 0xb1a0 && word(bytes, 4)? == 6,
            "unsupported ICU rule version"
        );
        let bytes = bytes
            .get(..word(bytes, 8)?)
            .context("truncated break rules")?;
        let cats = word(bytes, 12)?;
        let table = part(bytes, 16)?;
        let states = word(table, 0)?;
        let row_bytes = word(table, 4)?;
        let dictionary = word(table, 8)?;
        let marks = word(table, 12)?;
        let flags = word(table, 16)?;
        let width = if flags & 4 == 0 { 2 } else { 1 };
        ensure!(
            (3..=65536).contains(&cats)
                && (2..=65536).contains(&states)
                && marks <= states
                && dictionary <= cats
                && row_bytes == (3 + cats) * width
                && states <= (table.len() - 20) / row_bytes,
            "invalid ICU state table"
        );
        let stride = 3 + cats;
        let table = &table[20..];
        let mut rows = Vec::with_capacity(states * stride);
        for i in 0..states * stride {
            let x = if width == 1 {
                table[i] as usize
            } else {
                short(table, i * 2)?
            };
            match i % stride {
                0 | 1 => ensure!(x <= 1 || x < marks, "invalid ICU lookahead"),
                2 => {}
                _ => ensure!(x < states, "invalid ICU transition"),
            }
            rows.push(x as u16);
        }
        let classes = Classes::load(part(bytes, 32)?, cats)?;
        Ok(Self {
            classes,
            stride,
            rows,
            dictionary,
            marks,
            bof: flags & 2 != 0,
        })
    }

    fn run(&self, input: &[u16], dictionary: fn(&[u16]) -> Vec<bool>) -> Vec<bool> {
        let mut breaks = vec![false; input.len() + 1];
        breaks[0] = true;
        let mut start = 0;
        let mut marks = vec![None; self.marks];
        let mut dict_breaks = None;
        // A stream of non-accepting transitions in a malformed table
        // must not turn repeated one-character recovery into quadratic work.
        let mut fuel = input.len().saturating_mul(64).saturating_add(128);
        while start < input.len() {
            let mut end = start;
            let mut pos = start;
            let mut state = 1;
            let mut initial = self.bof;
            let mut first_dict = None;
            loop {
                if fuel == 0 {
                    return dictionary(input);
                }
                fuel -= 1;
                let eof = pos == input.len();
                let cat = if initial {
                    2
                } else if eof {
                    1
                } else {
                    let (cp, next) = codepoint(input, pos);
                    let k = self.classes.get(cp);
                    if k >= self.dictionary {
                        first_dict.get_or_insert(pos);
                    }
                    pos = next;
                    k
                };
                state = self.rows[state * self.stride + 3 + cat] as usize;
                let slot = state * self.stride;
                let accept = self.rows[slot] as usize;
                if accept == 1 && !initial {
                    end = pos;
                } else if accept > 1
                    && let Some((from, to)) = marks[accept]
                    && from == start
                {
                    end = to;
                    break;
                }
                let remember = self.rows[slot + 1] as usize;
                if remember > 1 {
                    marks[remember] = Some((start, pos));
                }
                if eof || state == 0 {
                    break;
                }
                initial = false;
            }
            if end <= start {
                end = codepoint(input, start).1;
            }
            // Dictionary engines refine a single matching token, never merge
            // two boundaries emitted by the supplied forward automaton.
            if first_dict.is_some_and(|index| index < end) && end - start > 1 {
                let bits = dict_breaks.get_or_insert_with(|| dictionary(input));
                breaks[start + 1..end].copy_from_slice(&bits[start + 1..end]);
            }
            breaks[end] = true;
            start = end;
        }
        breaks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn boundaries(bits: Vec<bool>) -> Vec<usize> {
        bits.into_iter()
            .enumerate()
            .filter_map(|(k, yes)| yes.then_some(k))
            .collect()
    }

    #[test]
    fn common_data_checks_offsets_and_signature() {
        let mut data = [0u8; 48];
        data[..4].copy_from_slice(&[32, 0, 0xda, 0x27]);
        data[12..17].copy_from_slice(b"CmnD\x01");
        assert!(BreakData::load(&data).is_ok());
        for end in 0..36 {
            assert!(BreakData::load(&data[..end]).is_err());
        }
        data[32] = 1;
        assert!(BreakData::load(&data).is_err());
        data[36] = 12;
        data[40] = 15;
        data[44] = b'x';
        assert!(BreakData::load(&data).is_ok());
        data[40] = 49;
        assert!(BreakData::load(&data).is_err());
    }

    #[test]
    #[ignore = "requires ICU_PACKAGE pointing to Unicode ICU 73.2 little-endian common data"]
    fn original_icu_breaks() -> Result<()> {
        let bytes = std::fs::read(std::env::var("ICU_PACKAGE")?)?;
        let b = BreakData::load(&bytes)?;
        assert!(b.words.is_some() && b.lines.is_some() && b.graphemes.is_some());
        let text = |t: &str| t.encode_utf16().collect::<Vec<_>>();
        assert_eq!(boundaries(b.words(&text("a@example.net"))), [0, 1, 2, 13]);
        assert_eq!(
            boundaries(b.graphemes(&text("a\u{301}\r\n🇯🇵"))),
            [0, 2, 4, 8]
        );
        assert_eq!(boundaries(b.lines(&text("a b\r\nc"))), [0, 2, 5, 6]);
        assert_eq!(boundaries(b.words(&text("1,234.56"))), [0, 8]);
        Ok(())
    }

    #[test]
    #[ignore = "requires ICU_BREAK_CASES with tab-separated iterator, UTF-16LE hex and boundary positions"]
    fn reference_break_vectors() -> Result<()> {
        let bytes = std::fs::read(std::env::var("ICU_PACKAGE")?)?;
        let b = BreakData::load(&bytes)?;
        let cases = std::fs::read_to_string(std::env::var("ICU_BREAK_CASES")?)?;
        let mut failed = 0;
        for (i, case) in cases.lines().enumerate() {
            let mut parts = case.split('\t');
            let kind = parts.next().unwrap();
            let units = parts
                .next()
                .unwrap()
                .as_bytes()
                .chunks_exact(4)
                .map(|hex| {
                    u16::from_str_radix(std::str::from_utf8(hex).unwrap(), 16)
                        .unwrap()
                        .swap_bytes()
                })
                .collect::<Vec<_>>();
            let expected = parts
                .next()
                .unwrap()
                .split(',')
                .map(|n| n.parse::<usize>().unwrap())
                .collect::<Vec<_>>();
            let got = boundaries(match kind {
                "char" => b.graphemes(&units),
                "line" => b.lines(&units),
                "word" => b.words(&units),
                _ => panic!("unexpected break type"),
            });
            if got != expected {
                failed += 1;
                eprintln!(
                    "{i} {kind} {:?} {got:?} expected {expected:?}",
                    String::from_utf16_lossy(&units)
                );
            }
        }
        eprintln!("{} cases; {failed} failures", cases.lines().count());
        assert!(!cases.is_empty());
        assert_eq!(failed, 0);
        Ok(())
    }
}
