// yuris/ypf, yuka-script/ykc, triangle/med, kiss/{arc,plg},
// liar-soft/{xfl,lwg}, nsystem/fjsys, propeller/mpk, silky/arc.
use super::*;
use anyhow::bail;

pub(crate) static FORMATS: &[Legacy] = &[
    Legacy {
        id: "yuris/ypf",
        probe: Some(|s| magic(s, 0, b"YPF\0")),
        open: ypf,
    },
    // Self-contained executables append YPF to the PE overlay. Selected
    // explicitly; ordinary executables are not scanned by auto-detection.
    Legacy {
        id: "yuris/ypf-exe",
        probe: None,
        open: ypf_exe,
    },
    Legacy {
        id: "yuka-script/ykc",
        probe: Some(|s| magic(s, 0, b"YKC001")),
        open: ykc,
    },
    Legacy {
        id: "triangle/med",
        probe: Some(|s| Ok(magic(s, 0, b"MD")? && !med(s, &super::a::probe_context())?.is_empty())),
        open: med,
    },
    Legacy {
        id: "kiss/arc",
        probe: None,
        open: kiss_arc,
    },
    Legacy {
        id: "kiss/plg",
        probe: Some(|s| magic(s, 0, b"LIB\0\0\0\x01\0")),
        open: plg,
    },
    Legacy {
        id: "liar-soft/xfl",
        probe: Some(|s| magic(s, 0, b"LB\x01\0")),
        open: xfl,
    },
    Legacy {
        id: "liar-soft/lwg",
        probe: Some(|s| magic(s, 0, b"LG\x01\0")),
        open: lwg,
    },
    Legacy {
        id: "nsystem/fjsys",
        probe: Some(|s| magic(s, 0, b"FJSYS\0\0\0")),
        open: fjsys,
    },
    Legacy {
        id: "propeller/mpk",
        probe: None,
        open: propeller_mpk,
    },
    Legacy {
        id: "silky/arc",
        probe: None,
        open: silky_arc,
    },
];

fn swap_table(swaps: &[(u8, u8)]) -> [u8; 256] {
    let mut t = [0u8; 256];
    for (i, v) in t.iter_mut().enumerate() {
        *v = i as u8;
    }
    for (a, b) in swaps {
        t[*a as usize] = *b;
        t[*b as usize] = *a;
    }
    t
}
const YPF_COMMON: &[(u8, u8)] = &[
    (0x09, 0x0B),
    (0x0D, 0x13),
    (0x15, 0x1B),
    (0x20, 0x23),
    (0x26, 0x29),
    (0x2C, 0x2F),
    (0x2E, 0x32),
];
/// Name-length decoders applied to `!encoded`. From 0.500 on the table
/// swaps 3↔0x0A, 0x11↔0x18 and 0x2E↔0x14 instead of 3↔0x48, 0x11↔0x19
/// and 0x2E↔0x32 (Whirlpool 2025 `sc.ypf`: 0x18 → 17, 0x0D → 19).
fn ypf_tables() -> [[u8; 256]; 4] {
    let with = |extra: &[(u8, u8)]| {
        let mut all = extra.to_vec();
        all.extend_from_slice(YPF_COMMON);
        swap_table(&all)
    };
    [
        with(&[(0x03, 0x48), (0x06, 0x35), (0x0C, 0x10), (0x11, 0x19), (0x1C, 0x1E)]),
        with(&[(0x0C, 0x10), (0x11, 0x19), (0x1C, 0x1E)]),
        with(&[]),
        swap_table(&[
            (0x03, 0x0A), (0x06, 0x35), (0x09, 0x0B), (0x0C, 0x10), (0x0D, 0x13), (0x11, 0x18),
            (0x15, 0x1B), (0x1C, 0x1E), (0x20, 0x23), (0x26, 0x29), (0x2C, 0x2F), (0x2E, 0x14),
        ]),
    ]
}
// YU-RIS scripts can use a different ASCII case from the packed
// filenames (e.g. upper-case base names for lower-case BMP and Ogg
// entries in 0.238). ArchiveMount tries the original spelling first.
// Keep the directory intact and decline ambiguous alternate spellings.
struct YpfNames {
    inner: Box<dyn Archive>,
    aliases: std::collections::HashMap<String, Option<u32>>,
}

pub(super) fn ypf_names(inner: Box<dyn Archive>) -> Box<dyn Archive> {
    let mut aliases = std::collections::HashMap::with_capacity(inner.entries().len());
    for entry in inner.entries() {
        aliases
            .entry(entry.path.to_ascii_lowercase())
            .and_modify(|id| *id = None)
            .or_insert(Some(entry.id));
    }
    Box::new(YpfNames { inner, aliases })
}

impl Archive for YpfNames {
    fn entries(&self) -> &[ArchiveEntry] {
        self.inner.entries()
    }

    fn resolve(&self, path: &str) -> Option<u32> {
        self.aliases.get(&path.to_ascii_lowercase()).copied().flatten()
    }

    fn open(&self, id: u32, cx: &DecodeContext) -> Result<Arc<dyn AssetReader>> {
        self.inner.open(id, cx)
    }

    fn entry_metadata(&self, id: u32) -> serde_json::Value {
        self.inner.entry_metadata(id)
    }
}

/// YU-RIS YPF: name lengths are permuted through one of four known swap
/// tables and name bytes are XORed by a key recovered from known extensions.
fn ypf(s: &dyn AssetReader, cx: &DecodeContext) -> Result<Vec<Row>> {
    ypf_at(s, cx, 0)
}

/// The overlay begins after the furthest PE section; a 16-byte aligned
/// `YSER` block there gives the YPF offset in its second dword.
fn ypf_exe(s: &dyn AssetReader, cx: &DecodeContext) -> Result<Vec<Row>> {
    let dos = bytes(s, 0, 0x40, 0x40)?;
    ensure!(dos.starts_with(b"MZ"), "YPF executable lacks an MZ header");
    let pe = u64::from(le32(&dos, 0x3c)?);
    let file = bytes(s, pe, 24, 24)?;
    ensure!(file.starts_with(b"PE\0\0"), "YPF executable lacks a PE header");
    let sections = u64::from(u16::from_le_bytes([file[6], file[7]]));
    let optional = u64::from(u16::from_le_bytes([file[20], file[21]]));
    ensure!(sections <= 96, "PE section count");
    let table = bytes(s, pe + 24 + optional, sections * 40, 96 * 40)?;
    let overlay = table
        .chunks_exact(40)
        .map(|r| Ok(u64::from(le32(r, 20)?) + u64::from(le32(r, 16)?)))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .max()
        .unwrap_or(0)
        .next_multiple_of(16);
    let len = s.len()?;
    let window = (len.saturating_sub(overlay)).min(64 * 1024 * 1024);
    let chunk = bytes(s, overlay, window, 64 * 1024 * 1024)?;
    let at = (0..chunk.len().saturating_sub(8))
        .step_by(16)
        .find(|&i| &chunk[i..i + 4] == b"YSER")
        .context("YSER block not found in executable overlay")?;
    let base = overlay + at as u64 + u64::from(le32(&chunk, at + 4)?);
    ensure!(magic(s, base, b"YPF\0")?, "YSER block does not lead to YPF");
    ypf_at(s, cx, base)
}

fn ypf_at(s: &dyn AssetReader, cx: &DecodeContext, base: u64) -> Result<Vec<Row>> {
    let h = bytes(s, base, 16, 16)?;
    let version = le32(&h, 4)?;
    let count = le32(&h, 8)? as usize;
    limits(cx, count)?;
    if version == 118 {
        return ypf_118(s, cx, base, count);
    }
    let table = index(s, cx, base + 0x20, u64::from(le32(&h, 12)?))?;
    // Trailing record bytes: 12 for the 0.2xx packages (versions 220 and 222
    // witnessed). The 0.238 retail archives already use four bytes.
    // Keep the existing policy for releases without a witness.
    let extra = if version < 0xFF && version != 238 {
        12
    } else if version >= 0x1D9 {
        8
    } else {
        4
    };
    let file_len = s.len()?;
    let parse = |sizes: &[u8; 256]| -> Result<Vec<(Vec<u8>, bool, u64, u64, u64)>> {
        let mut c = Cursor::new(&table);
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            c.take(4)?;
            let n = sizes[usize::from(c.u8()? ^ 0xFF)] as usize;
            let name = c.take(n)?.to_vec();
            let _kind = c.u8()?;
            let compressed = c.u8()? == 1;
            let size = u64::from(c.le32()?);
            let stored = u64::from(c.le32()?);
            let offset = base + u64::from(c.le32()?);
            c.take(extra)?;
            ensure!(offset.checked_add(stored).is_some_and(|end| end <= file_len), "YPF entry outside the file");
            out.push((name, compressed, size, stored, offset));
        }
        Ok(out)
    };
    let tables = ypf_tables();
    let records = match tables.iter().find_map(|t| parse(t).ok()) {
        Some(records) => records,
        None => {
            let sizes = infer_ypf_lengths(&table, count, extra, base, file_len, &tables)
                .context("Failed to guess name size permutation table")?;
            parse(&sizes)?
        }
    };
    // The key puts a '.' before a 3- or 4-letter ASCII extension;
    // vote over all names (packed font/system names are often non-ASCII).
    let mut votes = [0usize; 256];
    for (name, ..) in &records {
        for ext in [3, 4] {
            if name.len() <= ext + 1 { continue; }
            let key = name[name.len() - ext - 1] ^ b'.';
            if name[name.len() - ext..].iter().all(|b| (b ^ key).is_ascii_alphanumeric()) {
                votes[usize::from(key)] += 1;
            }
        }
    }
    let (key, count) = votes.iter().enumerate().max_by_key(|(_, v)| **v).map(|(k, v)| (k as u8, *v)).unwrap_or((0, 0));
    ensure!(count * 2 > records.len() || records.is_empty(), "Failed to guess the key");
    records
        .into_iter()
        .map(|(name, compressed, size, stored, offset)| {
            let name: Vec<u8> = name.iter().map(|b| b ^ key).collect();
            // Packed names keep the Windows separator, e.g. ysbin\\yst00000.ybn.
            let path = sjis(&name)?.replace('\\', "/");
            Ok(if compressed {
                Row::packed(path, offset, stored, size, Plan::Zlib)
            } else {
                Row::raw(path, offset, stored)
            }
            .meta(serde_json::json!({"version": version, "name_key": key})))
        })
        .collect()
}

/// Recovers a title-specific name-length table from the index structure.
/// The table is a bijection on `!encoded`; a candidate length must leave a
/// record whose compression flag is 0/1 and whose stored bytes lie after the
/// records and inside the file (equal sizes when stored raw). The records
/// must end at the declared index size, which 0.500 titles count from the
/// file start (header included) and older fixtures from 0x20. Lengths already fixed by earlier records are reused;
/// otherwise identity and the stock tables' choices are tried first, then the
/// rest, backtracking within a step budget.
fn infer_ypf_lengths(
    table: &[u8],
    count: usize,
    extra: usize,
    base: u64,
    file_len: u64,
    stock: &[[u8; 256]],
) -> Option<[u8; 256]> {
    const UNSET: u16 = 0x100;
    let fixed = 4 + 1 + 2 + 12 + extra;
    let fits = |pos: usize, len: usize| -> Option<(usize, u64)> {
        let at = pos + 5 + len;
        let end = pos + fixed + len;
        if end > table.len() || table[at + 1] > 1 {
            return None;
        }
        let word = |o: usize| u64::from(u32::from_le_bytes(table[at + o..at + o + 4].try_into().unwrap()));
        let (size, stored, offset) = (word(2), word(6), base + word(10));
        let raw_ok = table[at + 1] == 1 || size == stored;
        (raw_ok && offset >= base + 0x20 + end as u64 && offset + stored <= file_len).then_some((end, offset))
    };
    let order = |e: u8| -> Vec<u8> {
        let mut v = vec![e];
        v.extend(stock.iter().map(|t| t[usize::from(e)]));
        v.extend(0..=255u8);
        let mut seen = [false; 256];
        v.retain(|&l| !std::mem::replace(&mut seen[usize::from(l)], true));
        v
    };
    let mut map = [UNSET; 256];
    let mut used = [false; 256];
    // (record start, encoded byte, candidates, next candidate, assigned here)
    let mut stack: Vec<(usize, u8, Vec<u8>, usize, bool)> = Vec::with_capacity(count);
    let mut pos = 0usize;
    let mut budget = 2_000_000u32;
    loop {
        if stack.len() == count {
            let ends = pos == table.len() || pos + 0x20 == table.len();
            let data = base + 0x20 + pos as u64;
            if ends && stack.iter().all(|f| fits(f.0, usize::from(map[usize::from(f.1)] as u8)).is_some_and(|(_, o)| o >= data)) {
                break;
            }
        } else if pos + fixed <= table.len() {
            let e = table[pos + 4] ^ 0xFF;
            let cands = match map[usize::from(e)] {
                UNSET => order(e),
                l => vec![l as u8],
            };
            stack.push((pos, e, cands, 0, false));
        }
        // Advance the top frame to its next viable candidate, backtracking.
        loop {
            budget = budget.checked_sub(1)?;
            let (start, e, cands, next, assigned) = stack.last_mut()?;
            if *assigned {
                used[usize::from(map[usize::from(*e)] as u8)] = false;
                map[usize::from(*e)] = UNSET;
                *assigned = false;
            }
            let fresh = map[usize::from(*e)] == UNSET;
            let found = cands[*next..].iter().position(|&l| (!fresh || !used[usize::from(l)]) && fits(*start, usize::from(l)).is_some());
            match found {
                Some(i) => {
                    let l = cands[*next + i];
                    *next += i + 1;
                    if fresh {
                        map[usize::from(*e)] = u16::from(l);
                        used[usize::from(l)] = true;
                        *assigned = true;
                    }
                    pos = fits(*start, usize::from(l))?.0;
                    break;
                }
                None => {
                    stack.pop();
                }
            }
        }
    }
    // Unseen codes keep a bijection: fill them with the unused lengths.
    let mut free = (0..=255u8).filter(|&l| !used[usize::from(l)]);
    let mut out = [0u8; 256];
    for (e, slot) in out.iter_mut().enumerate() {
        *slot = match map[e] {
            UNSET => free.next().unwrap_or(0),
            l => l as u8,
        };
    }
    // `parse` indexes the table by `!encoded`.
    Some(out)
}

/// The 2003 layout (version 118): fixed 288-byte records holding a plain
/// 256-byte name, then u32 zlib flag, size, stored size and offset.
fn ypf_118(s: &dyn AssetReader, cx: &DecodeContext, base: u64, count: usize) -> Result<Vec<Row>> {
    let table = index(s, cx, base + 0x20, count as u64 * 288)?;
    table
        .chunks_exact(288)
        .map(|r| {
            let path = sjis(zstr(&r[..256]))?.replace('\\', "/");
            let (size, stored) = (u64::from(le32(r, 272)?), u64::from(le32(r, 276)?));
            let offset = base + u64::from(le32(r, 280)?);
            Ok(match le32(r, 268)? {
                0 => Row::raw(path, offset, stored),
                1 => Row::packed(path, offset, stored, size, Plan::Zlib),
                other => bail!("YPF 118 entry compression {other}"),
            }
            .meta(serde_json::json!({"version": 118})))
        })
        .collect()
}

fn ykc(s: &dyn AssetReader, cx: &DecodeContext) -> Result<Vec<Row>> {
    let h = bytes(s, 16, 8, 8)?;
    let (at, size) = (u64::from(le32(&h, 0)?), u64::from(le32(&h, 4)?));
    limits(cx, (size / 20) as usize)?;
    let table = index(s, cx, at, size / 20 * 20)?;
    table
        .chunks_exact(20)
        .map(|r| {
            let name = index(s, cx, u64::from(le32(r, 0)?), u64::from(le32(r, 4)?))?;
            Ok(Row::raw(
                sjis(zstr(&name))?,
                u64::from(le32(r, 8)?),
                u64::from(le32(r, 12)?),
            ))
        })
        .collect()
}

fn med(s: &dyn AssetReader, cx: &DecodeContext) -> Result<Vec<Row>> {
    let h = bytes(s, 0, 8, 8)?;
    ensure!(&h[..2] == b"MD", "Triangle MED magic");
    let entry_size = usize::from(u16::from_le_bytes([h[4], h[5]]));
    let count = usize::from(u16::from_le_bytes([h[6], h[7]]));
    ensure!(entry_size >= 8, "MED entry size");
    let table = index(s, cx, 16, (count * entry_size) as u64)?;
    table
        .chunks_exact(entry_size)
        .map(|r| {
            let n = entry_size - 8;
            Ok(Row::raw(
                sjis(zstr(&r[..n]))?,
                u64::from(le32(r, n + 4)?),
                u64::from(le32(r, n)?),
            ))
        })
        .collect()
}

fn kiss_arc(s: &dyn AssetReader, cx: &DecodeContext) -> Result<Vec<Row>> {
    let size = length(s)?;
    let table = index(s, cx, 0, size.min(cx.limits.max_index_size))?;
    let mut c = Cursor::new(&table);
    let count = c.le32()? as usize;
    limits(cx, count)?;
    let mut items: Vec<(String, u64)> = Vec::with_capacity(count);
    for _ in 0..count {
        let path = sjis(c.zero()?)?;
        let offset = u64::from(c.le32()?);
        ensure!(c.le32()? == 0, "Expected '0'");
        ensure!(
            items.last().is_none_or(|l| offset >= l.1),
            "KISS ARC offsets out of order"
        );
        items.push((path, offset));
    }
    let ends: Vec<u64> = items.iter().skip(1).map(|i| i.1).chain([size]).collect();
    Ok(items
        .into_iter()
        .zip(ends)
        .map(|((path, offset), end)| Row::raw(path, offset, end.saturating_sub(offset)))
        .collect())
}

fn plg(s: &dyn AssetReader, cx: &DecodeContext) -> Result<Vec<Row>> {
    let count = u64::from(le32(&bytes(s, 8, 4, 4)?, 0)?);
    limits(cx, count as usize)?;
    let table = index(s, cx, 16, count * 0x30)?;
    table
        .chunks_exact(0x30)
        .enumerate()
        .map(|(i, r)| {
            ensure!(le32(r, 0x20)? as usize == i, "Unexpected entry index");
            ensure!(le32(r, 0x2C)? == 0, "Expected '0'");
            Ok(Row::raw(
                sjis(zstr(&r[..0x20]))?,
                u64::from(le32(r, 0x28)?),
                u64::from(le32(r, 0x24)?),
            ))
        })
        .collect()
}

fn xfl(s: &dyn AssetReader, cx: &DecodeContext) -> Result<Vec<Row>> {
    let h = bytes(s, 4, 8, 8)?;
    let (table_size, count) = (u64::from(le32(&h, 0)?), u64::from(le32(&h, 4)?));
    limits(cx, count as usize)?;
    let start = 12 + table_size;
    let table = index(s, cx, 12, count * 0x28)?;
    table
        .chunks_exact(0x28)
        .map(|r| {
            Ok(Row::raw(
                sjis(zstr(&r[..0x20]))?,
                start + u64::from(le32(r, 0x20)?),
                u64::from(le32(r, 0x24)?),
            ))
        })
        .collect()
}

fn lwg(s: &dyn AssetReader, cx: &DecodeContext) -> Result<Vec<Row>> {
    // codeX RScript reader (0x4392F0 in the verified 1.11.0.3 build): the
    // header holds the canvas height (+4), width (+8) and a 16-bit count
    // (+12); entries carry a signed position, a format byte, the data
    // offset/size and a length-prefixed Shift-JIS name.
    let h = bytes(s, 0, 24, 24)?;
    let (height, width) = (le32(&h, 4)?, le32(&h, 8)?);
    let count = usize::from(u16::from_le_bytes([h[12], h[13]]));
    let table_size = u64::from(le32(&h, 20)?);
    limits(cx, count)?;
    let start = 24 + table_size + 4;
    let table = index(s, cx, 24, table_size)?;
    let mut c = Cursor::new(&table);
    let mut rows = Vec::with_capacity(count);
    for _ in 0..count {
        let x = c.le32()? as i32;
        let y = c.le32()? as i32;
        let format = c.u8()?;
        let offset = start + u64::from(c.le32()?);
        let size = u64::from(c.le32()?);
        let n = c.u8()? as usize;
        rows.push(
            Row::raw(sjis(c.take(n)?)?, offset, size)
                .meta(serde_json::json!({"canvas": [width, height], "x": x, "y": y, "format": format})),
        );
    }
    Ok(rows)
}

fn fjsys(s: &dyn AssetReader, cx: &DecodeContext) -> Result<Vec<Row>> {
    let h = bytes(s, 8, 12, 12)?;
    let header_size = u64::from(le32(&h, 0)?);
    let names_size = u64::from(le32(&h, 4)?);
    let count = u64::from(le32(&h, 8)?);
    limits(cx, count as usize)?;
    let names_at = header_size
        .checked_sub(names_size)
        .context("FJSYS names offset")?;
    let names = index(s, cx, names_at, names_size)?;
    let table = index(s, cx, 84, count * 16)?;
    table
        .chunks_exact(16)
        .map(|r| {
            let name = names
                .get(le32(r, 0)? as usize..)
                .context("FJSYS name offset")?;
            ensure!(name.contains(&0), "unterminated FJSYS name");
            let offset = u64::from_le_bytes(r[8..16].try_into().unwrap());
            Ok(Row::raw(sjis(zstr(name))?, offset, u64::from(le32(r, 4)?)))
        })
        .collect()
}

fn propeller_mpk(s: &dyn AssetReader, cx: &DecodeContext) -> Result<Vec<Row>> {
    let h = bytes(s, 0, 8, 8)?;
    let count = u64::from(le32(&h, 4)?);
    limits(cx, count as usize)?;
    let table = index(s, cx, u64::from(le32(&h, 0)?), count * 40)?;
    table
        .chunks_exact(40)
        .map(|r| {
            let key = r[31];
            let key32 = u32::from_le_bytes([key; 4]);
            let name: Vec<u8> = r[..32].iter().map(|b| b ^ key).collect();
            let name = sjis(zstr(&name))?.replace('\\', "/");
            let path = name.strip_prefix('/').unwrap_or(&name).to_string();
            Ok(Row::raw(
                path,
                u64::from(le32(r, 32)? ^ key32),
                u64::from(le32(r, 36)? ^ key32),
            ))
        })
        .collect()
}

/// Silky ARC: name bytes shifted by their distance from the name end;
/// big-endian sizes; bytewise LZSS when stored and decoded sizes differ.
fn silky_arc(s: &dyn AssetReader, cx: &DecodeContext) -> Result<Vec<Row>> {
    let table_size = u64::from(le32(&bytes(s, 0, 4, 4)?, 0)?);
    let table = index(s, cx, 4, table_size)?;
    let mut c = Cursor::new(&table);
    let mut rows = Vec::new();
    while c.left() > 0 {
        limits(cx, rows.len() + 1)?;
        let n = c.u8()? as usize;
        let name: Vec<u8> = c
            .take(n)?
            .iter()
            .enumerate()
            .map(|(j, b)| b.wrapping_add((n - j) as u8))
            .collect();
        let stored = u64::from(c.be32()?);
        let size = u64::from(c.be32()?);
        let offset = u64::from(c.be32()?);
        let path = sjis(&name)?;
        rows.push(if stored == size {
            Row::raw(path, offset, size)
        } else {
            Row::packed(
                path,
                offset,
                stored,
                size,
                Plan::Lzss(serde_json::Value::Null),
            )
        });
    }
    if rows.is_empty() {
        bail!("empty Silky ARC table");
    }
    Ok(rows)
}
