// SPDX-License-Identifier: MPL-2.0
//! Directory searches enumerate direct children on the guest mount. Search
//! handles own a snapshot, never a host directory descriptor.
use super::*;

pub(super) fn matches(pattern: &str, name: &str, sensitive: bool) -> bool {
    let units = |s: &str| {
        if sensitive {
            s.encode_utf16().collect::<Vec<_>>()
        } else {
            s.to_uppercase().encode_utf16().collect()
        }
    };
    let name = units(name);
    let mut pat = units(pattern);
    if pat.ends_with(&[46, 42]) && !name.contains(&46) {
        pat.truncate(pat.len() - 2);
    }
    let (mut p, mut n, mut star) = (0, 0, None);
    while n < name.len() {
        match pat.get(p).copied() {
            Some(42) => {
                p += 1;
                star = Some((p, n));
            }
            Some(t) if t == 63 || t == name[n] => {
                p += 1;
                n += 1;
            }
            _ => {
                if let Some((retry, i)) = star {
                    p = retry;
                    n = i + 1;
                    star = Some((p, n));
                } else {
                    return false;
                }
            }
        }
    }
    pat[p..].iter().all(|&v| v == 42)
}

fn write_entry(m: &mut Machine, dst: u64, name: &str, stat: Stat) -> Res<()> {
    // WIN32_FIND_DATAW, no DOS aliases or fabricated timestamps.
    let mut bytes = [0u8; 592];
    let (flags, n) = match stat {
        Stat::Directory => (0x10u32, 0),
        Stat::File(n) => (0x80, n),
    };
    bytes[0..4].copy_from_slice(&flags.to_le_bytes());
    bytes[28..32].copy_from_slice(&((n >> 32) as u32).to_le_bytes());
    bytes[32..36].copy_from_slice(&(n as u32).to_le_bytes());
    for (dst, unit) in bytes[44..564].chunks_exact_mut(2).zip(name.encode_utf16()) {
        dst.copy_from_slice(&unit.to_le_bytes());
    }
    m.write(dst, &bytes)
}

pub(super) fn first(m: &mut Machine, p: u64, out: u64, info: u32, op: u32, flags: u32) -> Res<Out> {
    if info > 1 || op > 1 || flags & !7 != 0 || p == 0 || out == 0 {
        return err(m, 87, u64::MAX);
    }
    let query = m.wstr(p)?;
    if query.is_empty() || query.ends_with(['\\', '/']) {
        return err(m, 2, u64::MAX);
    }
    let Some(rel) = local(&query) else {
        return err(m, 3, u64::MAX);
    };
    let (dir, pat) = rel.rsplit_once('/').unwrap_or(("", &rel));
    if !dir.is_empty() && !matches!(m.files.stat(dir), Some(Stat::Directory)) {
        return err(m, 3, u64::MAX);
    }
    let mut entries = Vec::new();
    for name in m.files.list(dir) {
        if name.is_empty()
            || name == "."
            || name == ".."
            || name.contains(['\\', '/', ':', '\0'])
            || !matches(pat, &name, flags & 1 != 0)
        {
            continue;
        }
        if name.encode_utf16().count() >= 260 {
            return err(m, 206, u64::MAX);
        }
        let path = if dir.is_empty() {
            name.clone()
        } else {
            format!("{dir}/{name}")
        };
        let Some(stat) = m.files.stat(&path) else {
            continue;
        };
        if op == 0 || stat == Stat::Directory {
            entries.push((name, stat));
        }
    }
    let mut iter = entries.into_iter();
    let Some((name, stat)) = iter.next() else {
        return err(m, 2, u64::MAX);
    };
    write_entry(m, out, &name, stat)?;
    Ok(Out::Ret(m.handle(Object::Search(iter))))
}
pub(super) fn next(m: &mut Machine, h: u64, dst: u64) -> Res<Out> {
    let Some(Object::Search(iter)) = m.objects.get_mut(&h) else {
        return err(m, 6, 0);
    };
    let Some((name, stat)) = iter.next() else {
        return err(m, 18, 0);
    };
    write_entry(m, dst, &name, stat)?;
    Ok(Out::Ret(1))
}
