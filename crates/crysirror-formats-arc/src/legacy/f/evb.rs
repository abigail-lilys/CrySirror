// SPDX-License-Identifier: MPL-2.0
//! Read-only zero-copy parser for unencrypted Enigma Virtual Box (`EVB\0`)
//! containers (standalone `.evb` files, PE overlays, or `.enigma1` sections).
use super::*;

const EVB_MAGIC: &[u8] = b"EVB\0";
const SCAN_LIMIT: u64 = 8192;

fn find_evb_magic(
    s: &dyn AssetReader,
    start: u64,
    avail: u64,
) -> Result<Option<u64>> {
    if avail < 64 {
        return Ok(None);
    }
    let probe_len = avail.min(SCAN_LIMIT);
    let buf = bytes(s, start, probe_len, SCAN_LIMIT)?;
    Ok(buf
        .windows(EVB_MAGIC.len())
        .position(|w| w == EVB_MAGIC)
        .map(|pos| start + pos as u64))
}

fn locate_evb(s: &dyn AssetReader) -> Result<Option<(u64, u64)>> {
    let file_len = length(s)?;
    if file_len < 64 {
        return Ok(None);
    }
    if bytes(s, 0, 4, 4)? == EVB_MAGIC {
        return Ok(Some((0, file_len)));
    }
    if bytes(s, 0, 2, 2)? != b"MZ" {
        return Ok(None);
    }
    let e_lfanew = u64::from(u32_at(s, 0x3c)?);
    if e_lfanew.checked_add(24).is_none_or(|end| end > file_len) {
        return Ok(None);
    }
    if bytes(s, e_lfanew, 4, 4)? != b"PE\0\0" {
        return Ok(None);
    }
    let nsec = u16_at(s, e_lfanew + 6)? as usize;
    let opt_hdr = u64::from(u16_at(s, e_lfanew + 20)?);
    if nsec == 0 || nsec > 128 {
        return Ok(None);
    }
    let sec_table_off = match e_lfanew.checked_add(24).and_then(|v| v.checked_add(opt_hdr)) {
        Some(v) => v,
        None => return Ok(None),
    };
    let sec_table_len = (nsec as u64) * 40;
    if sec_table_off
        .checked_add(sec_table_len)
        .is_none_or(|end| end > file_len)
    {
        return Ok(None);
    }
    let table = bytes(s, sec_table_off, sec_table_len, 128 * 40)?;
    let mut enigma1: Option<(u64, u64)> = None;
    let mut max_raw_end = 0u64;
    for sec in table.chunks_exact(40) {
        let name_raw = &sec[..8];
        let name_end = name_raw.iter().position(|&b| b == 0).unwrap_or(8);
        let raw_size = u64::from(le32(sec, 16)?);
        let raw_off = u64::from(le32(sec, 20)?);
        if raw_size > 0 {
            if let Some(end) = raw_off.checked_add(raw_size) {
                max_raw_end = max_raw_end.max(end);
                if end <= file_len
                    && name_raw[..name_end].eq_ignore_ascii_case(b".enigma1")
                    && enigma1.is_none()
                {
                    enigma1 = Some((raw_off, end));
                }
            }
        }
    }
    if let Some((sec_start, sec_end)) = enigma1 {
        if let Some(found) = find_evb_magic(s, sec_start, sec_end - sec_start)? {
            return Ok(Some((found, sec_end)));
        }
    }
    if max_raw_end > 0 && max_raw_end < file_len {
        if let Some(found) = find_evb_magic(s, max_raw_end, file_len - max_raw_end)? {
            return Ok(Some((found, file_len)));
        }
    }
    Ok(None)
}

pub(super) fn probe(s: &dyn AssetReader) -> Result<bool> {
    Ok(locate_evb(s)?.is_some())
}

fn child_path(prefix: String, name: String) -> Result<String> {
    ensure!(
        !name.is_empty()
            && name != "."
            && name != ".."
            && !name.contains(['/', '\\', ':', '\0']),
        "invalid EVB entry path component"
    );
    let path = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
    crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset, &path)?;
    Ok(path)
}

struct PendingFile {
    path: Option<String>,
    offset: u64,
    stored: u64,
    size: u64,
}

fn walk_nodes(
    s: &dyn AssetReader,
    cx: &DecodeContext,
    nodes_start: u64,
    evb_limit: u64,
    root_objs: usize,
    legacy_interleaved: bool,
) -> Result<Vec<Row>> {
    let mut stack: Vec<(usize, Option<String>)> = Vec::new();
    if root_objs > 0 {
        stack.push((root_objs, Some(String::new())));
    }
    let max_nodes = cx.limits.max_entries.saturating_mul(2).max(16384);
    let mut visited = 0usize;
    let mut metadata_bytes = 0u64;
    let mut name_bytes = 0u64;
    let mut cur = nodes_start;
    let mut recorded: Vec<PendingFile> = Vec::new();

    while let Some(top) = stack.last_mut() {
        if top.0 == 0 {
            stack.pop();
            continue;
        }
        top.0 -= 1;
        let parent_prefix = top.1.clone();
        let is_root_child = stack.len() == 1;

        visited += 1;
        ensure!(visited <= max_nodes, "EVB node count budget");
        ensure!(
            cur.checked_add(4).is_some_and(|e| e <= evb_limit),
            "truncated EVB node size"
        );
        let node_sz = u32_at(s, cur)? as usize;
        ensure!((16..=65536).contains(&node_sz), "EVB node size budget");
        let node_end = cur
            .checked_add(4 + node_sz as u64)
            .filter(|&e| e <= evb_limit)
            .context("truncated EVB node body")?;
        metadata_bytes += 4 + node_sz as u64;
        ensure!(metadata_bytes <= cx.limits.max_index_size, "EVB metadata budget");
        let node_buf = bytes(s, cur + 4, node_sz as u64, 65536)?;
        let objs = le32(&node_buf, 8)? as usize;

        let name_slice = node_buf.get(12..).context("truncated EVB node name")?;
        let nul_idx = name_slice
            .chunks_exact(2)
            .position(|c| c == [0, 0])
            .context("unterminated EVB node name")?;
        let name_end = 12 + nul_idx * 2;
        let name = utf16(&node_buf[12..name_end])?;
        let type_pos = name_end + 2;
        ensure!(type_pos < node_buf.len(), "truncated EVB node type");
        let node_type = node_buf[type_pos];
        let meta = &node_buf[type_pos + 1..];
        cur = node_end;

        match node_type {
            3 => {
                let child_prefix = if is_root_child && name.starts_with('%') && name.ends_with('%')
                {
                    if name.eq_ignore_ascii_case("%DEFAULT FOLDER%") {
                        Some(String::new())
                    } else {
                        None
                    }
                } else if let Some(prefix) = parent_prefix {
                    Some(child_path(prefix, name)?)
                } else {
                    None
                };
                if objs > 0 {
                    ensure!(stack.len() < 64, "EVB directory depth limit");
                    stack.push((objs, child_prefix));
                }
            }
            2 => {
                ensure!(objs == 0, "EVB file node has unexpected children");
                ensure!(meta.len() >= 46, "truncated EVB file metadata");
                let size = u64::from_le_bytes(meta[2..10].try_into().unwrap());
                let stored = u64::from_le_bytes(meta[meta.len() - 8..].try_into().unwrap());
                let path = if let Some(prefix) = parent_prefix {
                    Some(child_path(prefix, name)?)
                } else {
                    None
                };
                let offset = if legacy_interleaved {
                    ensure!(
                        cur.checked_add(stored).is_some_and(|e| e <= evb_limit),
                        "EVB legacy payload out of bounds"
                    );
                    let off = cur;
                    cur += stored;
                    off
                } else {
                    0
                };
                if let Some(path) = &path {
                    name_bytes += path.len() as u64;
                    ensure!(name_bytes <= cx.limits.max_index_size, "EVB path budget");
                }
                ensure!(recorded.len() < cx.limits.max_entries, "EVB entry budget");
                recorded.push(PendingFile {
                    path,
                    offset,
                    stored,
                    size,
                });
            }
            _ => anyhow::bail!("unsupported EVB node type {node_type}"),
        }
    }

    let mut data_cur = cur;
    let mut rows = Vec::new();
    for entry in recorded {
        let offset = if legacy_interleaved {
            entry.offset
        } else {
            ensure!(
                data_cur
                    .checked_add(entry.stored)
                    .is_some_and(|e| e <= evb_limit),
                "EVB modern payload out of bounds"
            );
            let off = data_cur;
            data_cur += entry.stored;
            off
        };
        let Some(path) = entry.path else {
            continue;
        };
        if entry.stored == entry.size {
            rows.push(Row::raw(path, offset, entry.size));
        } else {
            rows.push(Row::packed(
                path,
                offset,
                entry.stored,
                entry.size,
                Plan::Unsupported("compressed EVB entry is not supported"),
            ));
        }
    }
    limits(cx, rows.len())?;
    Ok(rows)
}

pub(super) fn open(s: &dyn AssetReader, cx: &DecodeContext) -> Result<Vec<Row>> {
    let (evb_offset, evb_limit) = locate_evb(s)?.context("EVB container header not found")?;
    let hdr_size = u64::from(u32_at(s, evb_offset + 4)?);
    ensure!(
        (16..=4096).contains(&hdr_size)
            && evb_offset
                .checked_add(hdr_size)
                .and_then(|v| v.checked_add(16))
                .is_some_and(|end| end <= evb_limit),
        "invalid EVB header size"
    );
    let main_pos = evb_offset + hdr_size;
    let main_sz = u64::from(u32_at(s, main_pos)?);
    ensure!(
        (12..=1024).contains(&main_sz)
            && main_pos
                .checked_add(4 + main_sz)
                .is_some_and(|end| end <= evb_limit),
        "invalid EVB main node size"
    );
    let root_objs = u32_at(s, main_pos + 12)? as usize;
    ensure!(root_objs <= 4096, "EVB root entry budget");
    let nodes_start = main_pos + 4 + main_sz;

    match walk_nodes(s, cx, nodes_start, evb_limit, root_objs, true) {
        Ok(rows) => Ok(rows),
        Err(legacy_err) => walk_nodes(s, cx, nodes_start, evb_limit, root_objs, false)
            .with_context(|| format!("EVB container parse failed (legacy: {legacy_err:#})")),
    }
}
