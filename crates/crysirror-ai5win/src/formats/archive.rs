//! Indexes of ARC, DAT, AWD and AWF archives.
//!
//! Most ARC files hide names, sizes and places behind three constant keys that
//! differ from file to file. The entries are stored one after the other right
//! behind the index, which is enough to find the keys. Some titles have an
//! index of their own; each of those is tried by what it holds, so the title
//! need not be known.

use std::collections::HashMap;

use super::boxes::{BOX_39, BOX_40};
use super::{u16_at, u32_at};

/// Reads the archive file.
pub trait Source {
    /// Share a range-capable host reader with the media worker.
    #[cfg(feature = "runtime")]
    fn asset(&self) -> Option<std::sync::Arc<dyn crysirror_core::service::AssetReader>> {
        None
    }
    fn len(&self) -> u64;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Fill `out` from `at`. False when the file is shorter.
    fn read_at(&self, at: u64, out: &mut [u8]) -> bool;
}

impl Source for [u8] {
    fn len(&self) -> u64 {
        <[u8]>::len(self) as u64
    }
    fn read_at(&self, at: u64, out: &mut [u8]) -> bool {
        let from = usize::try_from(at).ok().and_then(|at| self.get(at..));
        from.and_then(|d| d.get(..out.len()))
            .map(|d| out.copy_from_slice(d))
            .is_some()
    }
}

/// How the data of an entry is stored, as far as the index tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Data {
    /// By the ending of its name.
    File,
    /// Samples without a header: signed 16 bit at 44.1 kHz.
    Pcm,
    Mp3,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Name as stored, with ASCII letters in capitals.
    pub name: Vec<u8>,
    pub at: u32,
    pub size: u32,
    /// Size when it is unpacked, where the index tells it. The same as `size`
    /// elsewhere.
    pub full: u32,
    pub data: Data,
    /// First sample of the loop and the one behind it. None means no loop.
    pub repeat: Option<(u32, u32)>,
}

/// Which index an archive has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    /// Constant keys, with names of this length.
    Keys(u16),
    /// The same with the count hidden too, as AIWIN has it.
    Dat,
    /// Entries of 20 bytes in a shuffled order: 下級生.
    Shuffled,
    /// A substitution table over 39 bytes: 同級生2, download edition.
    Box39,
    /// A substitution table over 40 bytes: 脱衣雀2.
    Box40,
    /// A repeating key of eight bytes: あしたの雪之丞2.
    Repeating,
    /// Entries of 272 bytes with big numbers first, as AI6WIN and the animated
    /// 鬼作 have it.
    Counted,
    Awd,
    Awf,
}

pub struct Index {
    pub scheme: Scheme,
    pub entries: Vec<Entry>,
    names: HashMap<Vec<u8>, usize>,
}

/// Largest number of entries that is believed.
const MOST: u32 = 100_000;

/// A name as the index keeps it.
pub fn fold(name: &[u8]) -> Vec<u8> {
    name.to_ascii_uppercase()
}

impl Index {
    /// Read the index of `file`, whose name tells the kinds that hold sound.
    pub fn read(name: &str, file: &(impl Source + ?Sized)) -> Option<Self> {
        let end = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        let found = match end.as_str() {
            "awd" => awd(file).map(|e| (Scheme::Awd, e)),
            "awf" => awf(file).map(|e| (Scheme::Awf, e)),
            "dat" => dat(file).map(|e| (Scheme::Dat, e)).or_else(|| arc(file)),
            _ => arc(file).or_else(|| dat(file).map(|e| (Scheme::Dat, e))),
        };
        let (scheme, entries) = found?;
        let mut names = HashMap::new();
        for (i, e) in entries.iter().enumerate() {
            names.entry(e.name.clone()).or_insert(i);
        }
        Some(Self {
            scheme,
            entries,
            names,
        })
    }
    pub fn find(&self, name: &[u8]) -> Option<&Entry> {
        self.names.get(&fold(name)).map(|&i| &self.entries[i])
    }
}

/// The bytes of `count` entries behind a head of `head` bytes.
fn table(file: &(impl Source + ?Sized), head: u64, count: u32, each: usize) -> Option<Vec<u8>> {
    if count == 0 || count > MOST {
        return None;
    }
    let size = count as usize * each;
    if head + size as u64 > file.len() {
        return None;
    }
    let mut out = vec![0; size];
    file.read_at(head, &mut out).then_some(out)
}
fn count(file: &(impl Source + ?Sized)) -> Option<u32> {
    let mut n = [0; 4];
    file.read_at(0, &mut n).then(|| u32::from_le_bytes(n))
}

/// An entry that lies behind the index and in the file, with a usable name.
fn entry(name: &[u8], at: u32, size: u32, head: u64, end: u64) -> Option<Entry> {
    let name = name.split(|&b| b == 0).next()?;
    let usable = !name.is_empty() && name.iter().all(|&b| b >= 0x20 && b != 0x7f);
    let inside = (size == 0 || u64::from(at) >= head) && u64::from(at) + u64::from(size) <= end;
    (usable && inside).then(|| Entry {
        name: fold(name),
        at,
        size,
        full: size,
        data: Data::File,
        repeat: None,
    })
}

type Found = Option<Vec<Entry>>;

fn arc(file: &(impl Source + ?Sized)) -> Option<(Scheme, Vec<Entry>)> {
    let n = count(file)?;
    let own: [(Scheme, usize, fn(&[u8], u64, u64) -> Found); 5] = [
        (Scheme::Shuffled, 20, shuffled),
        (Scheme::Box39, 39, |d, h, e| boxed(d, 39, 41, &BOX_39, h, e)),
        (Scheme::Box40, 40, |d, h, e| {
            boxed(d, 40, 0x22, &BOX_40, h, e)
        }),
        (Scheme::Repeating, 32, repeating),
        (Scheme::Counted, 272, counted),
    ];
    // Keys always fit a single entry, so plain numbers come before them.
    let plain = || {
        let d = table(file, 4, n, 272)?;
        let head = 4 + d.len() as u64;
        let entries = counted(&d, head, file.len())?;
        (u64::from(entries.first()?.at) == head).then_some((Scheme::Counted, entries))
    };
    plain().or_else(|| keyed(file, n)).or_else(|| {
        own.into_iter().find_map(|(scheme, each, read)| {
            let d = table(file, 4, n, each)?;
            let entries = read(&d, 4 + d.len() as u64, file.len())?;
            Some((scheme, entries))
        })
    })
}

/// Lengths of names in archives with constant keys.
const NAMES: [usize; 7] = [0x0c, 0x10, 0x14, 0x18, 0x1e, 0x20, 0x100];

/// Keys that fit: the first entry begins behind the index, and each other one
/// where the one before it ends.
fn keyed(file: &(impl Source + ?Sized), n: u32) -> Option<(Scheme, Vec<Entry>)> {
    NAMES.into_iter().find_map(|len| {
        let each = len + 8;
        let d = table(file, 4, n, each)?;
        let head = 4 + d.len() as u64;
        // Names are filled up with zeros, which show the key.
        let key = d[len - 1];
        let read = |size_at: usize, place_at: usize, size_key: u32, place_key: u32| -> Found {
            d.chunks_exact(each)
                .map(|e| {
                    let name: Vec<u8> = e[..len].iter().map(|b| b ^ key).collect();
                    let place = u32_at(e, place_at)? ^ place_key;
                    let size = u32_at(e, size_at)? ^ size_key;
                    entry(&name, place, size, head, file.len())
                })
                .collect()
        };
        let chained = |list: &Vec<Entry>| {
            let ends = list.iter().map(|e| u64::from(e.at) + u64::from(e.size));
            let mut next = list.iter().skip(1).map(|e| u64::from(e.at));
            // Two entries are too few to be sure without the end of the file.
            let all = list.len() > 2;
            ends.clone().take(3).all(|end| match next.next() {
                Some(at) => at == end,
                None => all || end == file.len(),
            }) && list.iter().any(|e| e.size > 0)
        };
        let orders = [(len, len + 4), (len + 4, len)];
        let entries = orders.into_iter().find_map(|(size_at, place_at)| {
            let first = &d[..each];
            let place_key = u32_at(first, place_at)? ^ head as u32;
            let size_key = match d.get(each..) {
                Some(second) if !second.is_empty() => {
                    let next = u32_at(second, place_at)? ^ place_key;
                    u32_at(first, size_at)? ^ next.checked_sub(head as u32)?
                }
                // A single entry has no neighbour to compare with.
                _ => u32_at(first, size_at)? ^ (file.len() - head) as u32,
            };
            read(size_at, place_at, size_key, place_key).filter(chained)
        });
        // One title changed the first place, so that nothing fits.
        let fixed = || {
            (len == 0x14)
                .then(|| read(len, len + 4, 0xaa55_aa55, 0x55aa_55aa))
                .flatten()
        };
        Some((Scheme::Keys(len as u16), entries.or_else(fixed)?))
    })
}

fn shuffled(d: &[u8], head: u64, end: u64) -> Found {
    const ORDER: [usize; 20] = [
        17, 2, 8, 19, 0, 5, 10, 13, 1, 15, 6, 4, 11, 16, 3, 9, 18, 12, 7, 14,
    ];
    let mut key = (d.len() / 20) as u8;
    d.chunks_exact(20)
        .map(|e| {
            let mut plain = [0; 20];
            for (&to, b) in ORDER.iter().zip(e) {
                plain[to] = b ^ key;
                key = key.wrapping_mul(3).wrapping_add(1);
            }
            entry(
                &plain[..12],
                u32_at(&plain, 16)?,
                u32_at(&plain, 12)?,
                head,
                end,
            )
        })
        .collect()
}

fn boxed(d: &[u8], each: usize, from: u8, table: &[u8; 256], head: u64, end: u64) -> Found {
    d.chunks_exact(each)
        .map(|e| {
            let plain: Vec<u8> = e
                .iter()
                .map(|&b| table[usize::from(from.wrapping_sub(b))])
                .collect();
            if plain[each - 1] != 0 {
                return None;
            }
            entry(
                &plain[8..],
                u32_at(&plain, 0)?,
                u32_at(&plain, 4)?,
                head,
                end,
            )
        })
        .collect()
}

fn repeating(d: &[u8], head: u64, end: u64) -> Found {
    const KEY: [u8; 8] = [0x51, 0x92, 0xab, 0xf1, 0x6e, 0x30, 0x7d, 0x48];
    let swap = |v: u32| v.rotate_left(16).swap_bytes();
    d.chunks_exact(32)
        .map(|e| {
            let name: Vec<u8> = e[..24]
                .iter()
                .zip(KEY.iter().cycle())
                .map(|(b, k)| b ^ k)
                .collect();
            entry(
                &name,
                swap(u32_at(e, 28)? ^ 0x6ef1_ab92),
                swap(u32_at(e, 24)? ^ 0x7d30_6ef1),
                head,
                end,
            )
        })
        .collect()
}

/// The first letter is raised by the length of the name, the last one by 2.
fn counted(d: &[u8], head: u64, end: u64) -> Found {
    d.chunks_exact(272)
        .map(|e| {
            let len = e[..260].iter().position(|&b| b == 0).unwrap_or(260);
            let name: Vec<u8> = e[..len]
                .iter()
                .enumerate()
                .map(|(i, b)| b.wrapping_sub((len + 1 - i) as u8))
                .collect();
            let be = |at: usize| Some(u32_at(e, at)?.swap_bytes());
            let full = be(264)?;
            entry(&name, be(268)?, be(260)?, head, end).map(|e| Entry { full, ..e })
        })
        .collect()
}

fn dat(file: &(impl Source + ?Sized)) -> Found {
    let mut head = [0; 0x24];
    if !file.read_at(0, &mut head) {
        return None;
    }
    let key = u32_at(&head, 4)?;
    let d = table(file, 8, u32_at(&head, 0)? ^ key, 28)?;
    let start = 8 + d.len() as u64;
    let hide = head[0x23];
    d.chunks_exact(28)
        .map(|e| {
            let name: Vec<u8> = e[8..].iter().map(|b| b ^ hide).collect();
            entry(
                &name,
                u32_at(e, 4)? ^ key,
                u32_at(e, 0)? ^ key,
                start,
                file.len(),
            )
        })
        .collect()
}

/// Loop bounds count pairs of samples. A start with all bits set, or an end
/// that is not behind it, means that there is no loop.
fn repeat(start: u32, end: u32) -> Option<(u32, u32)> {
    let twice = |v: u32| v.saturating_mul(2);
    (start != u32::MAX && end > start).then(|| (twice(start), twice(end)))
}

fn awd(file: &(impl Source + ?Sized)) -> Found {
    let n = count(file)?;
    let mut mark = [0; 2];
    // The first edition has two more bytes in front of the place.
    let more = if file.read_at(22, &mut mark) && mark == [0; 2] {
        2
    } else {
        0
    };
    let d = table(file, 4, n, 38 + more)?;
    let head = 4 + d.len() as u64;
    d.chunks_exact(38 + more)
        .map(|e| {
            let v = |at: usize| u32_at(e, at + more);
            Some(Entry {
                data: match u16_at(e, 16)? {
                    85 => Data::Mp3,
                    _ => Data::Pcm,
                },
                repeat: repeat(v(26)?, v(30)?),
                ..entry(&e[..16], v(18)?, v(22)?, head, file.len())?
            })
        })
        .collect()
}

fn awf(file: &(impl Source + ?Sized)) -> Found {
    let d = table(file, 4, count(file)?, 52)?;
    let head = 4 + d.len() as u64;
    d.chunks_exact(52)
        .map(|e| {
            let v = |at: usize| u32_at(e, at);
            Some(Entry {
                data: Data::Pcm,
                repeat: repeat(v(40)?, v(44)?),
                ..entry(&e[..32], v(32)?, v(36)?, head, file.len())?
            })
        })
        .collect()
}
