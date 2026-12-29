//! The installed game behind the VM's own traits.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use crysirror_core::path::Mount;
use crysirror_core::service::{AssetReader, ClientStorage};
use crysirror_resource::{read_all, read_exact_at};
use crysirror_system35::io::{Codecs, Encoding};
use crysirror_system35::layout;
use crysirror_system35::services::{Shared, find};

use crate::script::read_through;
use crate::title::{CHECKED, SCENARIOS, Title, crc32};
use crate::{Files, Options};

/// Largest page or loose file that is read at once.
const LIMIT: u64 = 32 * 1024 * 1024;
const SECTOR: u64 = 256;
/// Pages that are read to judge the version of a game that is not listed.
const SAMPLED: usize = 40;

/// Reads a file of the game folder.
pub type Source = Arc<dyn AssetReader>;

fn word(source: &Source, at: u64) -> Result<u64> {
    let mut b = [0; 2];
    read_exact_at(source.as_ref(), at, &mut b)?;
    Ok(u16::from_le_bytes(b).into())
}

/// Volumes `ADISK.DAT`, `BDISK.DAT` and so on. The first one links page
/// numbers to a volume and a place in it. Each volume starts with the sectors
/// of its entries.
pub struct Volumes {
    links: Vec<[u8; 2]>,
    sources: HashMap<u8, Source>,
}

impl Volumes {
    /// The volumes of the one that is named. Their names begin with their
    /// letters.
    pub fn open(name: &str, open: impl Fn(&str) -> Option<Source>) -> Result<Self> {
        ensure!(
            name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic),
            "{name} has no volume letter"
        );
        let first = open(name).with_context(|| format!("{name} is missing"))?;
        let (from, to) = (word(&first, 0)?, word(&first, 2)?);
        ensure!(from > 0 && from < to, "{name} has no link table");
        let mut table = vec![0; ((to - from) * SECTOR) as usize];
        read_exact_at(first.as_ref(), (from - 1) * SECTOR, &mut table)?;
        let links: Vec<[u8; 2]> = table.chunks_exact(2).map(|l| [l[0], l[1]]).collect();
        let mut sources = HashMap::new();
        for &[volume, _] in &links {
            if (1..26).contains(&volume) && !sources.contains_key(&volume) {
                let name = format!("{}{}", (b'@' + volume) as char, &name[1..]);
                if let Some(s) = open(&name) {
                    sources.insert(volume, s);
                }
            }
        }
        Ok(Self { links, sources })
    }
    fn link(&self, page: usize) -> Option<[u8; 2]> {
        // Volume 26 stands for an unused number.
        let link = *self.links.get(page.checked_sub(1)?)?;
        (!matches!(link[0], 0 | 26)).then_some(link)
    }
    /// Linked page numbers, counted from one.
    pub fn pages(&self) -> impl Iterator<Item = usize> + '_ {
        (1..=self.links.len()).filter(|&p| self.link(p).is_some())
    }
    /// Letters of the installed volumes, and of those that are linked but not
    /// there.
    pub fn letters(&self) -> [String; 2] {
        let linked = self.pages().filter_map(|p| Some(self.link(p)?[0]));
        let linked: BTreeSet<u8> = linked.collect();
        [true, false].map(|there| {
            linked
                .iter()
                .filter(|v| self.sources.contains_key(v) == there)
                .map(|&v| if v < 26 { (b'@' + v) as char } else { '?' })
                .collect()
        })
    }
    pub fn read(&self, page: usize) -> Option<Arc<[u8]>> {
        let [volume, entry] = self.link(page)?;
        let source = self.sources.get(&volume)?;
        let at = u64::from(entry) * 2;
        let (from, to) = (word(source, at).ok()?, word(source, at + 2).ok()?);
        if from == 0 || to <= from {
            return None;
        }
        // The last sector may be cut short.
        let end = ((to - 1) * SECTOR).min(source.len().ok()?);
        let from = (from - 1) * SECTOR;
        let mut data = vec![0; usize::try_from(end.checked_sub(from)?).ok()?];
        read_exact_at(source.as_ref(), from, &mut data).ok()?;
        Some(data.into())
    }
}

/// What a folder holds, by its scenario volumes.
pub struct Found {
    pub title: &'static Title,
    /// The checksums name the title. Without them the version is a guess, for
    /// a changed or translated game.
    pub listed: bool,
    /// Pages that read to their end as each version, of those that were tried.
    pub fits: ([usize; 3], usize),
}

/// Look at the scenario volumes of a folder. The version whose commands fit
/// best wins, and the newest one of equals.
pub fn identify(encoding: Encoding, open: impl Fn(&str) -> Option<Source>) -> Option<Found> {
    let checksum = |name: &str| {
        let mut head = [0; CHECKED];
        let read = open(name).map(|s| read_exact_at(s.as_ref(), 0, &mut head));
        matches!(read, Some(Ok(())))
            .then(|| crc32(&head))
            .unwrap_or(0)
    };
    let listed = SCENARIOS.iter().find_map(|name| {
        let second = format!("B{}", &name[1..]);
        let t = Title::by_checksum(checksum(name), checksum(&second))?;
        (t.scenario() == *name).then_some(t)
    });
    let names = listed.map_or(&SCENARIOS[..1], |t| {
        let at = SCENARIOS.iter().position(|n| *n == t.scenario());
        at.map_or(&[][..], |i| &SCENARIOS[i..=i])
    });
    let volumes = Volumes::open(names.first()?, &open).ok()?;
    let pages = volumes.pages().filter_map(|p| volumes.read(p));
    let pages: Vec<_> = pages.take(SAMPLED).collect();
    let fits = [1, 2, 3].map(|version| {
        let t = listed
            .filter(|t| t.version == version)
            .unwrap_or_else(|| Title::unknown(version));
        let read = pages.iter().filter(|p| read_through(t, encoding, p).1);
        read.count()
    });
    let best = (1..=3u8).max_by_key(|&v| fits[usize::from(v) - 1])?;
    let guess = || {
        // Other engines have files of this name too.
        let sure = fits[usize::from(best) - 1] * 2 > pages.len();
        sure.then(|| Title::unknown(best))
    };
    Some(Found {
        title: listed.or_else(guess)?,
        listed: listed.is_some(),
        fits: (fits, pages.len()),
    })
}

pub struct Assets {
    storage: Arc<dyn ClientStorage>,
    root: String,
    names: Vec<String>,
    volumes: RefCell<HashMap<String, Option<Arc<Volumes>>>>,
}

impl Assets {
    pub fn open(storage: Arc<dyn ClientStorage>, root: &str) -> Result<Self> {
        let root = root.trim_matches('/').to_owned();
        let names = storage.list(Mount::Asset, &root)?;
        Ok(Self {
            storage,
            root,
            names,
            volumes: RefCell::default(),
        })
    }
    fn source(&self, name: &str) -> Option<Source> {
        let path = find(self.storage.as_ref(), &self.root, &self.names, name)?;
        self.storage.open_read(&path).ok()
    }
    pub fn volumes(&self, name: &str) -> Option<Arc<Volumes>> {
        let key = name.to_ascii_uppercase();
        if !key.is_ascii() || key.is_empty() {
            return None;
        }
        if let Some(v) = self.volumes.borrow().get(&key) {
            return v.clone();
        }
        let v = Volumes::open(&key, |n| self.source(n)).ok().map(Arc::new);
        self.volumes.borrow_mut().insert(key, v.clone());
        v
    }
    pub fn identify(&self, encoding: Encoding) -> Result<Found> {
        identify(encoding, |n| self.source(n))
            .context("the folder has no System 1 to 3.0 scenario (ADISK.DAT)")
    }
    pub fn options(&self, title: &'static Title, encoding: Encoding, seed: u32) -> Options {
        let list = ["playlist.txt", "_inmm.ini"]
            .iter()
            .find_map(|n| self.loose(n));
        Options {
            encoding,
            playlist: list
                .map(|d| layout::playlist(&Shared.decode_text(encoding, &d)))
                .unwrap_or_default(),
            seed,
            ..Options::new(title)
        }
    }
}

impl Files for Assets {
    fn page(&self, name: &str, no: usize) -> Option<Arc<[u8]>> {
        self.volumes(name)?.read(no)
    }
    fn loose(&self, name: &str) -> Option<Arc<[u8]>> {
        read_all(self.source(name)?.as_ref(), LIMIT)
            .ok()
            .map(Arc::from)
    }
}
