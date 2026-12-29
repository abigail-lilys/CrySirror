//! `vmData` and `vmFile`: values one after the other in a file.
use super::super::{Answer, Desk, Outcome, int, truth};
use crate::vm::heap::{Object, PageKind, element_kind};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
};
use std::{collections::BTreeSet, sync::Arc};

const MAX_DEPTH: usize = 16;

pub(super) struct Stream {
    pub(super) bytes: Vec<u8>,
    pub(super) at: usize,
}
pub(super) struct File {
    pub(super) stream: Stream,
    /// The name of a file that is written when it is closed.
    pub(super) name: Option<Vec<u8>>,
}
/// How one value is turned into the next key; the same both ways.
fn next_mask(written: i32, seed: i32, i: usize, sum: &mut i32) -> i32 {
    let mut mask = written ^ seed;
    *sum ^= mask;
    let n = i as i32;
    if i & 2 != 0 {
        mask ^= n.wrapping_mul(-3) ^ 0xf7fe_f7fe_u32 as i32;
    }
    if i & 4 != 0 {
        mask = mask << (3i32.wrapping_sub(n) & 15) | mask >> (n.wrapping_sub(3) & 15);
    }
    mask
}
fn numbers(bytes: &[u8]) -> impl Iterator<Item = i32> {
    bytes
        .chunks_exact(4)
        .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

impl Stream {
    pub(super) fn new(bytes: Vec<u8>) -> Self {
        Self { bytes, at: 0 }
    }
    fn take(&mut self, count: usize) -> Option<&[u8]> {
        let end = self.at.checked_add(count)?;
        let out = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(out)
    }
    fn text(&mut self) -> Option<Vec<u8>> {
        let length = self.bytes.get(self.at..)?.iter().position(|b| *b == 0)?;
        self.take(length + 1).map(|t| t[..length].to_vec())
    }
    fn put(&mut self, bytes: &[u8]) {
        let end = self.at + bytes.len();
        self.bytes.resize(self.bytes.len().max(end), 0);
        self.bytes[self.at..end].copy_from_slice(bytes);
        self.at = end;
    }
    /// Locks what was written, with the key and a sum in front.
    pub(super) fn lock(&mut self, seed: i32, random: i32) {
        self.bytes.truncate(self.at);
        let start = random
            ^ if random & 1 != 0 {
                0xdf3d_1b79_u32 as i32
            } else {
                0x3ddf_791b
            };
        let (mut mask, mut sum) = (start, 0);
        for (i, value) in self.bytes.chunks_exact_mut(4).enumerate() {
            let written = i32::from_le_bytes([value[0], value[1], value[2], value[3]]) ^ mask;
            value.copy_from_slice(&written.to_le_bytes());
            mask = next_mask(written, seed, i, &mut sum);
        }
        self.bytes
            .splice(0..0, [start, sum].into_iter().flat_map(i32::to_le_bytes));
        self.at = self.bytes.len();
    }
    /// Opens it again; false when the sum is another.
    pub(super) fn unlock(&mut self, seed: i32) -> bool {
        let head = self.take(8).map(|b| numbers(b).collect::<Vec<_>>());
        let Some(&[mut mask, wanted]) = head.as_deref() else {
            return false;
        };
        let mut sum = 0;
        for (i, value) in self.bytes[self.at..].chunks_exact_mut(4).enumerate() {
            let written = i32::from_le_bytes([value[0], value[1], value[2], value[3]]);
            value.copy_from_slice(&(written ^ mask).to_le_bytes());
            mask = next_mask(written, seed, i, &mut sum);
        }
        sum == wanted
    }

    pub(super) fn call(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        if let Some(what) = name.strip_prefix("Seek") {
            let (count, absolute) = (desk.int(1)?, desk.flag(2)?);
            let size = match what {
                "Char" => 1,
                "Short" => 2,
                "Int" | "Float" => 4,
                "String" => {
                    self.at = if absolute { 0 } else { self.at };
                    for _ in 0..count {
                        self.text();
                    }
                    return int(1);
                }
                _ => return Ok(None),
            };
            let from = if absolute { 0 } else { self.at as i64 };
            self.at = (from + i64::from(count) * size).max(0) as usize;
            return int(1);
        }
        if name == "Encode" {
            let [_, seed, random] = desk.ints(0)?;
            self.lock(seed, random);
            return int(1);
        }
        if name == "Decode" {
            let done = self.unlock(desk.int(1)?);
            if !done {
                log::warn!("System4 vmFile: a file has another sum than it should");
            }
            return truth(done);
        }
        let (read, what) = match (name.strip_prefix("Read"), name.strip_prefix("Write")) {
            (Some(what), _) => (true, what),
            (_, Some(what)) => (false, what),
            _ => return Ok(None),
        };
        let size = match what {
            "ArrayChar" => 1,
            "ArrayShort" => 2,
            "ArrayInt" | "ArrayFloat" | "ArrayString" | "ArrayStruct" | "Struct" => 0,
            _ => return Ok(None),
        };
        let page = desk.page(1)?;
        match (size, read) {
            (0, true) => self.read(desk, page, 0)?,
            (0, false) => self.write(desk, page, 0)?,
            (_, true) => {
                let count = desk
                    .machine
                    .heap
                    .page_opt(page)?
                    .map_or(0, |p| p.values.len());
                let Some(bytes) = self.take(count * size) else {
                    log::warn!("System4 {name}: the file ends early");
                    return int(0);
                };
                let value = |b: &[u8]| {
                    if size == 1 {
                        i32::from(b[0] as i8)
                    } else {
                        i32::from(i16::from_le_bytes([b[0], b[1]]))
                    }
                };
                let values = bytes.chunks_exact(size).map(value).collect::<Vec<_>>();
                desk.set_array(1, &values)?;
            }
            (_, false) => {
                for value in desk.array(1)? {
                    self.put(&value.to_le_bytes()[..size]);
                }
            }
        }
        int(1)
    }
    /// The kinds of the values in a page.
    fn kinds(desk: &Desk<'_>, page: i32, depth: usize) -> Result<Vec<i32>> {
        ensure!(depth < MAX_DEPTH, "values nest too deeply");
        let Some(page) = desk.machine.heap.page_opt(page)? else {
            return Ok(Vec::new());
        };
        Ok(match page.kind {
            PageKind::Structure(number) => desk.machine.program.structures[number]
                .members
                .iter()
                .map(|m| m.kind)
                .collect(),
            PageKind::Array { kind, rank, .. } => {
                let kind = if rank > 1 { kind } else { element_kind(kind)? };
                vec![kind; page.values.len()]
            }
            _ => bail!("the page is neither a structure nor an array"),
        })
    }
    /// Overwrites the values of a page, which keeps its form.
    fn read(&mut self, desk: &mut Desk<'_>, page: i32, depth: usize) -> Result<()> {
        const CUT: &str = "the file ends early";
        for (i, kind) in (0..).zip(Self::kinds(desk, page, depth)?) {
            match kind {
                10 | 11 | 47 => {
                    let value = numbers(self.take(4).context(CUT)?).next().context(CUT)?;
                    desk.machine.heap.set(page, i, value)?;
                }
                12 => {
                    let new = desk
                        .machine
                        .heap
                        .alloc(Object::String(Arc::new(self.text().context(CUT)?)))?;
                    let old = desk.machine.heap.get(page, i)?;
                    desk.machine.heap.set(page, i, new)?;
                    desk.machine.release_text(old)?;
                }
                13..=17 | 50 => self.read(desk, desk.machine.heap.get(page, i)?, depth + 1)?,
                kind => bail!("a value of type {kind} cannot be read"),
            }
        }
        Ok(())
    }
    fn write(&mut self, desk: &Desk<'_>, page: i32, depth: usize) -> Result<()> {
        for (i, kind) in (0..).zip(Self::kinds(desk, page, depth)?) {
            let value = desk.machine.heap.get(page, i)?;
            match kind {
                10 | 11 | 47 => self.put(&value.to_le_bytes()),
                12 => {
                    let text = desk.machine.heap.string(value)?;
                    self.put(text.split(|b| *b == 0).next().unwrap_or(&[]));
                    self.put(&[0]);
                }
                13..=17 | 50 => self.write(desk, value, depth + 1)?,
                kind => bail!("a value of type {kind} cannot be written"),
            }
        }
        Ok(())
    }
}

/// Reads a file by its name inside the save folder.
pub(super) fn saved_file(desk: &mut Desk<'_>, name: &[u8]) -> Outcome<Option<Arc<Vec<u8>>>> {
    let folder = desk
        .code_page()
        .encode(desk.files.folder())
        .unwrap_or_default();
    desk.named_file(&[&folder[..], b"\\", name].concat())
}
fn matches(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern.eq_ignore_ascii_case(name),
        Some((start, end)) => {
            let (name, start, end) = (
                name.to_ascii_lowercase(),
                start.to_ascii_lowercase(),
                end.to_ascii_lowercase(),
            );
            name.len() >= start.len() + end.len()
                && name.starts_with(&start)
                && name.ends_with(&end)
        }
    }
}
/// `Find`: the next file of the save folder that fits a name with a star, from
/// a number on that the script counts up.
pub(super) fn find(desk: &mut Desk<'_>) -> Answer {
    let wanted = desk.unicode(0)?.replace('\\', "/");
    let (inside, pattern) = wanted
        .rsplit_once('/')
        .map_or((String::new(), wanted.clone()), |(a, b)| {
            (a.to_owned(), b.to_owned())
        });
    let folder = desk.files.folder().to_owned();
    let storage = desk.host.storage(desk.owner)?;
    let names = desk.work(move |_| {
        let mut names = BTreeSet::new();
        let original = if inside.is_empty() {
            folder
        } else {
            format!("{folder}/{inside}")
        };
        for (mount, folder) in [(Mount::Save, inside), (Mount::Asset, original)] {
            if !folder.is_empty() {
                VfsPath::new(mount, &folder)?;
            }
            match storage.list(mount, &folder) {
                Ok(found) => names.extend(found.into_iter().filter(|name| !name.starts_with('.'))),
                Err(Error::NotFound | Error::Io(_)) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(names.into_iter().collect::<Vec<_>>())
    })?;
    let from = usize::try_from(desk.now(2)?).unwrap_or(0);
    let found = names
        .iter()
        .enumerate()
        .skip(from)
        .find(|(_, name)| matches(&pattern, name));
    // The count moves on also when nothing is found.
    desk.set(
        2,
        found.map_or(names.len().saturating_sub(1).max(from), |(i, _)| i) as i32,
    )?;
    if let Some((_, name)) = found {
        desk.set_text(1, desk.code_page().encode(name).unwrap_or_default())?;
    }
    truth(found.is_some())
}
