// SPDX-License-Identifier: MPL-2.0
//! Synchronous directory I/O used by System.IO on Win64. All addresses
//! belong to the guest. Directory handles retain names, never host handles.
use super::*;

const INVALID: u32 = 0xc000000d;
const NOT_SUPPORTED: u32 = 0xc00000bb;
const BAD_HANDLE: u32 = 0xc0000008;
const NO_MORE: u32 = 0x80000006;
const MISSING: u32 = 0xc0000034;
const NOT_DIRECTORY: u32 = 0xc0000103;

pub(super) fn dos(status: u32) -> u32 {
    match status {
        0 => 0,
        0xc0000003 => 87,
        0xc0000004 => 24,
        BAD_HANDLE => 6,
        INVALID => 87,
        0xc000000f | MISSING => 2,
        0xc000003a => 3,
        0xc0000022 => 5,
        NOT_SUPPORTED => 50,
        NOT_DIRECTORY => 267,
        NO_MORE => 18,
        0x80000005 => 234,
        // ERROR_MR_MID_NOT_FOUND for an unmapped status.
        _ => 317,
    }
}

fn complete(m: &mut Machine, io: u64, status: u32, count: usize) -> Res<Out> {
    if io != 0 {
        m.w64(io, status as u64)?;
        m.w64(io + 8, count as u64)?;
    }
    Ok(Out::Ret(status as u64))
}

fn unicode(m: &mut Machine, p: u64) -> Res<Option<String>> {
    if p == 0 {
        return Ok(None);
    }
    let n = m.r16(p)?;
    if n % 2 != 0 || n > m.r16(p + 2)? {
        return Ok(None);
    }
    let buf = m.r64(p + 8)?;
    if buf == 0 {
        return Ok(None);
    }
    let bytes = m.read(buf, n as usize)?;
    let s = String::from_utf16(
        &bytes
            .chunks_exact(2)
            .map(|v| u16::from_le_bytes([v[0], v[1]]))
            .collect::<Vec<_>>(),
    )
    .ok();
    Ok(s.filter(|s| !s.contains('\0')))
}

pub(super) fn open(m: &mut Machine, out: u64, access: u32, attrs: u64, io: u64) -> Res<Out> {
    if out == 0 || io == 0 || attrs == 0 || m.r32(attrs)? != 48 {
        return complete(m, io, INVALID, 0);
    }
    let share = m.arg(6)? as u32;
    let disposition = m.arg(7)? as u32;
    let options = m.arg(8)? as u32;
    // FILE_OPEN, no mutation, extended attributes or delete-on-close.
    if share & !7 != 0 || disposition != 1 || options & !0x20_4031 != 0 || m.arg(10)? as u32 != 0 {
        return complete(m, io, NOT_SUPPORTED, 0);
    }
    if access & !0x8012_00a9 != 0 {
        return complete(m, io, 0xc0000022, 0);
    }
    let root = m.r64(attrs + 8)?;
    let name = m.r64(attrs + 16)?;
    let Some(raw) = unicode(m, name)? else {
        return complete(m, io, INVALID, 0);
    };
    let path = if root == 0 {
        local(raw.strip_prefix(r"\??\").unwrap_or(&raw))
    } else {
        let Some(Object::Directory { path, .. }) = m.objects.get(&root) else {
            return complete(m, io, BAD_HANDLE, 0);
        };
        if raw.starts_with(['/', '\\']) || raw.contains(':') {
            None
        } else if path.is_empty() {
            local(&raw)
        } else {
            local(&format!("{path}/{raw}"))
        }
    };
    let Some(path) = path else {
        return complete(m, io, 0xc000003a, 0);
    };
    if !path.is_empty() {
        match m.files.stat(&path) {
            Some(Stat::Directory) => (),
            Some(Stat::File(_)) => return complete(m, io, NOT_DIRECTORY, 0),
            None => return complete(m, io, MISSING, 0),
        }
    }
    let h = m.handle(Object::Directory { path, scan: None });
    m.w64(out, h)?;
    complete(m, io, 0, 1)
}

pub(super) fn query(m: &mut Machine, h: u64, event: u64, apc: u64, ctx: u64) -> Res<Out> {
    let io = m.arg(4)?;
    let out = m.arg(5)?;
    let cap = m.arg(6)? as u32 as usize;
    let class = m.arg(7)? as u32;
    let single = m.arg(8)? as u8 != 0;
    let pattern = m.arg(9)?;
    let restart = m.arg(10)? as u8 != 0;
    if io == 0 || out == 0 {
        return complete(m, io, INVALID, 0);
    }
    if event != 0 || apc != 0 || ctx != 0 {
        return complete(m, io, NOT_SUPPORTED, 0);
    }
    // FileDirectory, FileFullDirectory, FileBothDirectory, FileNames.
    let base = match class {
        1 => 64,
        2 => 68,
        3 => 94,
        12 => 12,
        _ => return complete(m, io, 0xc0000003, 0),
    };
    if cap < base {
        return complete(m, io, 0xc0000004, 0);
    }
    let (dir, first) = match m.objects.get(&h) {
        Some(Object::Directory { path, scan }) => (path.clone(), scan.is_none()),
        Some(Object::File { .. }) => return complete(m, io, NOT_DIRECTORY, 0),
        _ => return complete(m, io, BAD_HANDLE, 0),
    };
    let mask = if first && pattern != 0 {
        let Some(mask) = unicode(m, pattern)? else {
            return complete(m, io, INVALID, 0);
        };
        if mask.contains(['/', '\\', ':']) {
            return complete(m, io, INVALID, 0);
        }
        mask
    } else {
        "*".to_owned()
    };
    let Some(Object::Directory { scan, .. }) = m.objects.get_mut(&h) else {
        unreachable!()
    };
    let scan = scan.get_or_insert_with(|| {
        Box::new(DirectoryScan {
            mask,
            names: Vec::new(),
            next: 0,
        })
    });
    if first || restart {
        // System.IO consumes the two directory entries before requesting the
        // next batch. Without them an empty subdirectory reports NO_SUCH_FILE.
        let dots = [".", ".."]
            .into_iter()
            .filter(|n| !dir.is_empty() && find::matches(&scan.mask, n, false))
            .map(str::to_owned);
        let children = m.files.list(&dir).into_iter().filter(|n| {
            !n.is_empty()
                && n != "."
                && n != ".."
                && !n.contains(['\\', '/', ':', '\0'])
                && find::matches(&scan.mask, n, false)
        });
        scan.names = dots.chain(children).collect();
        scan.next = 0;
    }
    let mut next = scan.next;
    let mut bytes = Vec::<u8>::new();
    let mut previous: Option<usize> = None;
    let mut status = 0;
    while let Some(name) = scan.names.get(next) {
        // Dot entries are metadata only. Never resolve them in host storage.
        let dot = matches!(name.as_str(), "." | "..");
        let path = if dot {
            dir.clone()
        } else if dir.is_empty() {
            name.clone()
        } else {
            format!("{dir}/{name}")
        };
        let stat = if dot {
            Some(Stat::Directory)
        } else {
            m.files.stat(&path)
        };
        let (attr, size) = match stat {
            Some(Stat::Directory) => (0x10u32, 0u64),
            Some(Stat::File(size)) => (0x80, size),
            None => {
                next += 1;
                continue;
            }
        };
        let size_name = name.encode_utf16().count() * 2;
        let at = bytes.len().next_multiple_of(8);
        let end = at + base + size_name;
        if end > cap {
            if !bytes.is_empty() {
                break;
            }
            if !first {
                return complete(m, io, 0, 0);
            }
            status = 0x80000005;
        }
        if let Some(i) = previous {
            bytes[i..i + 4].copy_from_slice(&((at - i) as u32).to_le_bytes());
        }
        previous = Some(at);
        bytes.resize(end, 0);
        let entry = &mut bytes[at..];
        let name_offset = if class == 12 {
            8
        } else {
            let stamp = files::file_stamp(m.files.as_ref(), &path).to_le_bytes();
            entry[24..32].copy_from_slice(&stamp);
            entry[32..40].copy_from_slice(&stamp);
            entry[40..48].copy_from_slice(&size.to_le_bytes());
            entry[48..56].copy_from_slice(&size.div_ceil(4096).saturating_mul(4096).to_le_bytes());
            entry[56..60].copy_from_slice(&attr.to_le_bytes());
            60
        };
        entry[name_offset..name_offset + 4].copy_from_slice(&(size_name as u32).to_le_bytes());
        for (dst, unit) in entry[base..].chunks_exact_mut(2).zip(name.encode_utf16()) {
            dst.copy_from_slice(&unit.to_le_bytes());
        }
        if status != 0 {
            bytes.truncate(cap);
            break;
        }
        next += 1;
        if single {
            break;
        }
    }
    if bytes.is_empty() {
        return complete(m, io, if first { 0xc000000f } else { NO_MORE }, 0);
    }
    m.write(out, &bytes)?;
    if let Some(Object::Directory {
        scan: Some(scan), ..
    }) = m.objects.get_mut(&h)
    {
        scan.next = next;
    }
    complete(m, io, status, bytes.len())
}
