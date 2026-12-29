// SPDX-License-Identifier: MPL-2.0
//! Synchronous files on the caller's scoped mount. Positions and sharing
//! belong to the handle. All open handles observe committed writes.
use super::*;
use std::sync::Arc;

fn code(e: std::io::Error) -> u32 {
    use std::io::ErrorKind::*;
    match e.kind() {
        AlreadyExists => 183,
        NotFound => 3,
        StorageFull => 112,
        InvalidInput => 87,
        _ => 5,
    }
}

fn parent_exists(m: &Machine, path: &str) -> bool {
    path.rsplit_once('/')
        .is_none_or(|(p, _)| m.files.stat(p) == Some(Stat::Directory))
}

pub(super) fn create_directory(m: &mut Machine, raw: &str) -> Res<Out> {
    let Some(path) = local(raw) else {
        return err(m, 3, 0);
    };
    if path.is_empty() || m.files.stat(&path).is_some() {
        return err(m, 183, 0);
    }
    if !parent_exists(m, &path) {
        return err(m, 3, 0);
    }
    if !m.files.writable(&path) {
        return err(m, 5, 0);
    }
    match m.files.create_dir(&path) {
        Ok(()) => Ok(Out::Ret(1)),
        Err(e) => err(m, code(e), 0),
    }
}

fn publish(m: &mut Machine, path: &str, data: &Arc<Vec<u8>>) -> Result<(), u32> {
    m.files.write(path, data).map_err(code)?;
    for item in m.objects.values_mut() {
        if let Object::File {
            path: other,
            data: current,
            ..
        } = item
            && other.eq_ignore_ascii_case(path)
        {
            *current = data.clone();
        }
    }
    Ok(())
}

pub(super) fn open(
    m: &mut Machine,
    raw: &str,
    desired: u32,
    share: u32,
    mode: u32,
    flags: u32,
) -> Res<Out> {
    const BAD: u64 = u64::MAX;
    let Some(path) = local(raw) else {
        return err(m, 3, BAD);
    };
    if !(1..=5).contains(&mode) || share & !7 != 0 {
        return err(m, 87, BAD);
    }
    // Overlapped and delete-on-close require a different handle lifetime.
    if flags & 0x4400_0000 != 0 {
        return err(m, 50, BAD);
    }
    let access =
        u32::from(desired & 0x9000_0001 != 0) | (u32::from(desired & 0x5000_0006 != 0) << 1);
    let write = access & 2 != 0;
    let meta = m.files.stat(&path);
    if path.is_empty() || meta == Some(Stat::Directory) {
        // FILE_FLAG_BACKUP_SEMANTICS allows directory metadata queries,
        // but never grants mutation rights on the installation mount.
        if mode == 3 && flags & 0x0200_0000 != 0 && !write {
            m.threads[m.current].error = 0;
            return Ok(Out::Ret(m.handle(Object::Directory { path, scan: None })));
        }
        return err(m, 5, BAD);
    }
    if mode == 5 && !write {
        return err(m, 87, BAD);
    }
    if write && !m.files.writable(&path) {
        return err(m, 5, BAD);
    }
    for item in m.objects.values() {
        if let Object::File {
            path: other,
            access: existing,
            share: permit,
            ..
        } = item
            && path.eq_ignore_ascii_case(other)
            && (*existing & !share != 0 || access & !*permit != 0)
        {
            return err(m, 32, BAD);
        }
    }
    // Metadata may not be available on a read-only streaming mount.
    let old = if meta.is_none() || matches!(mode, 3 | 4) {
        m.files.read(&path)
    } else {
        None
    };
    let exists = old.is_some() || meta.is_some();
    if exists && mode == 1 {
        return err(m, 80, BAD);
    }
    if !exists && matches!(mode, 3 | 5) {
        return err(m, if parent_exists(m, &path) { 2 } else { 3 }, BAD);
    }
    let data = if !exists || matches!(mode, 2 | 5) {
        if !m.files.writable(&path) {
            return err(m, 5, BAD);
        }
        if !parent_exists(m, &path) {
            return err(m, 3, BAD);
        }
        let empty = Arc::new(vec![]);
        if let Err(e) = publish(m, &path, &empty) {
            return err(m, e, BAD);
        }
        empty
    } else if let Some(data) = old {
        data
    } else {
        return err(m, 5, BAD);
    };
    m.threads[m.current].error = if exists && matches!(mode, 2 | 4) {
        183
    } else {
        0
    };
    Ok(Out::Ret(m.handle(Object::File {
        data,
        pos: 0,
        path,
        access,
        share,
    })))
}

pub(super) fn store(m: &mut Machine, handle: u64, write: Option<(u64, u32, u64)>) -> Res<Out> {
    let Some(Object::File {
        data,
        path,
        pos,
        access,
        ..
    }) = m.objects.get(&handle)
    else {
        return err(m, 6, 0);
    };
    if *access & 2 == 0 {
        return err(m, 5, 0);
    }
    let n = write.map_or(0, |(_, n, _)| n);
    if write.is_some() && n == 0 {
        return Ok(Out::Ret(1));
    }
    let Some(end) = pos.checked_add(n as u64).filter(|end| *end <= 512 << 20) else {
        return err(m, 112, 0);
    };
    let path = path.clone();
    let mut next = data.as_ref().clone();
    if write.is_none() || next.len() < end as usize {
        next.resize(end as usize, 0)
    }
    if let Some((src, _, _)) = write {
        let bytes = m.read(src, n as usize)?;
        next[end as usize - n as usize..end as usize].copy_from_slice(&bytes);
    }
    if let Err(e) = publish(m, &path, &Arc::new(next)) {
        return err(m, e, 0);
    }
    if let Some(Object::File { pos, .. }) = m.objects.get_mut(&handle) {
        *pos = end;
    }
    if let Some((_, _, out)) = write
        && out != 0
    {
        m.w32(out, n)?;
    }
    Ok(Out::Ret(1))
}

pub(super) fn modified(m: &Machine, path: &str) -> u64 {
    file_stamp(m.files.as_ref(), path)
}

pub(super) fn file_stamp(fs: &dyn Files, path: &str) -> u64 {
    let Some(time) = fs.modified(path) else {
        return 0;
    };
    let ns = match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(duration) => duration.as_nanos() as i128,
        Err(back) => -(back.duration().as_nanos() as i128),
    };
    u64::try_from(116_444_736_000_000_000_i128 + ns.div_euclid(100)).unwrap_or(0)
}

pub(super) fn info(m: &mut Machine, handle: u64, class: u32, out: u64, size: u32) -> Res<Out> {
    let (path, n, dir) = match m.objects.get(&handle) {
        Some(Object::Directory { path, .. }) => (path, 0, true),
        Some(Object::File { path, data, .. }) => (path, data.len() as u64, false),
        _ => return err(m, 6, 0),
    };
    let attr = if dir { 0x10 } else { 0x80 };
    let expected = match class {
        0 => 40, // FILE_BASIC_INFO
        1 => 24, // FILE_STANDARD_INFO
        9 => 8,  // FILE_ATTRIBUTE_TAG_INFO
        _ => return err(m, 87, 0),
    };
    if size < expected || out == 0 {
        return err(m, if size < expected { 24 } else { 87 }, 0);
    }
    let mut image = [0; 40];
    match class {
        0 => {
            let write = modified(m, path);
            image[16..24].copy_from_slice(&write.to_le_bytes());
            image[32..36].copy_from_slice(&u32::to_le_bytes(attr));
        }
        1 => {
            image[..8].copy_from_slice(&((n + 4095) & !4095).to_le_bytes());
            image[8..16].copy_from_slice(&n.to_le_bytes());
            image[16] = 1;
            image[21] = u8::from(dir);
        }
        9 => image[..4].copy_from_slice(&u32::to_le_bytes(attr)),
        _ => unreachable!(),
    }
    m.write(out, &image[..expected as usize])?;
    Ok(Out::Ret(1))
}
