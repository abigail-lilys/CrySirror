//! The installed game: its archives and the loose files beside them.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use crate::formats::archive::{Data, Entry, Index, Source};
use crate::formats::lzss;
use crate::ini::Ini;

/// Read-only access to the folder of the game. Names are found without regard
/// to letter case, and may have a folder in front.
pub trait Folder {
    fn open(&self, name: &str) -> Option<Rc<dyn Source>>;
    /// Names in the resource catalog, including DATA/ entries for loose AI5 games.
    fn names(&self) -> Vec<String>;
    /// A text of the game in the encoding that it has.
    fn decode(&self, text: &[u8]) -> String;
}

/// Largest file that is read at once.
const LIMIT: u64 = 64 * 1024 * 1024;

pub fn read_all(source: &dyn Source) -> Option<Arc<[u8]>> {
    let size = source.len();
    if size > LIMIT {
        return None;
    }
    let mut out = vec![0; size as usize];
    source.read_at(0, &mut out).then(|| out.into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Script,
    Picture,
    Data,
    Music,
    Effect,
    /// Sounds of the interface.
    Interface,
    /// All voice archives, one after the other.
    Voice,
    /// Voices of the second channel.
    Second,
    Movie,
    Private,
}

impl Kind {
    pub const ALL: [Self; 10] = [
        Self::Script,
        Self::Picture,
        Self::Data,
        Self::Music,
        Self::Effect,
        Self::Interface,
        Self::Voice,
        Self::Second,
        Self::Movie,
        Self::Private,
    ];
}

pub struct Archive {
    pub name: String,
    file: Rc<dyn Source>,
    pub index: Index,
}

impl Archive {
    pub fn open(folder: &dyn Folder, name: &str) -> Option<Self> {
        let file = folder.open(name)?;
        Some(Self {
            name: name.into(),
            index: Index::read(name, file.as_ref())?,
            file,
        })
    }
    pub fn read(&self, e: &Entry) -> Option<Vec<u8>> {
        if u64::from(e.size) > LIMIT {
            return None;
        }
        let mut out = vec![0; e.size as usize];
        self.file.read_at(e.at.into(), &mut out).then_some(out)
    }
}

/// A sound with the loop that its archive gives it.
#[derive(Clone, Debug)]
pub struct Sound {
    pub data: Arc<[u8]>,
    /// First sample of an endless loop, and the one behind it.
    pub repeat: Option<(u64, u64)>,
}

/// How data of an archive is packed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Packing {
    pub scripts: bool,
    pub data: bool,
    /// AIWIN packs by bits.
    pub by_bits: bool,
    /// Scripts are hidden behind one byte.
    pub key: u8,
}

pub struct Files {
    folder: Rc<dyn Folder>,
    archives: HashMap<Kind, Vec<Archive>>,
    pub packing: Packing,
    /// Archive names that were asked for and that are not there.
    pub absent: Vec<String>,
    /// Scripts begin with a table of places.
    pub tables: bool,
    /// Effects are in the music archive.
    pub effects_in_music: bool,
    /// Endings that a picture may have when its name has none.
    pub picture_endings: &'static [&'static str],
    last: RefCell<HashMap<Kind, String>>,
}

/// Where the archives are when the settings do not say it.
const DEFAULTS: [(Kind, &[&str]); 9] = [
    (
        Kind::Script,
        &[
            "MES_CHS.ARC",
            "MES_CN.ARC",
            "MESCHN.ARC",
            "MES.CHS",
            "SCRIPH.ARC",
            "MES.ARC",
            "MES.DAT",
            "SCRIPT.ARC",
        ],
    ),
    (
        Kind::Picture,
        &[
            "BG.ARC",
            "PIC.DAT",
            "BITMAP.ARC",
            "GCC.ARC",
            "MMO.ARC",
            "GRP.ARC",
            "CG.ARC",
            "BG.DAT",
        ],
    ),
    (
        Kind::Data,
        &["DATA.ARC", "DATA.DAT", "SEQUENCE.ARC", "SEQ.DAT"],
    ),
    (
        Kind::Music,
        &["BGM.ARC", "BGM.AWD", "BGM.AWF", "MUSIC.ARC", "SOUND.ARC"],
    ),
    (Kind::Effect, &["SE.ARC", "SE.AWD", "SE.AWF", "EFFECT.ARC"]),
    (Kind::Interface, &["SYSSE.ARC", "SYSSE.AWD", "SYSSE.AWF"]),
    (Kind::Second, &["VOICESUB.ARC"]),
    (Kind::Movie, &["MOVIE.DAT", "MOVIE.ARC"]),
    (Kind::Private, &["PRIV.ARC"]),
];
const VOICES: [&[&str]; 3] = [
    &[
        "VOICEMEN.ARC",
        "VOICE3.ARC",
        "VOICE.ARC",
        "VOICE_A.ARC",
        "VOICE.AWD",
        "VOICE.AWF",
        "EVENT.ARC",
    ],
    &["VOICEGIRLS.ARC", "VOICE1.ARC", "EVERY.ARC"],
    &["VOICEOTHER.ARC", "VOICE2.ARC"],
];

/// Settings that name an archive, and those that switch it off.
type Keys = (
    &'static [(&'static str, &'static str)],
    &'static [(&'static str, &'static str)],
);

fn keys(kind: Kind) -> Keys {
    match kind {
        Kind::Script => (
            &[
                ("FILE", "ARCMESNAME"),
                ("FILE", "MES"),
                ("FILES", "MESARCNAME"),
                ("ARC", "ARCMESNAME"),
            ],
            &[
                ("FILE", "BARCMES"),
                ("FILES", "BARCMES"),
                ("ARC", "ISARCMES"),
            ],
        ),
        Kind::Picture => (
            &[
                ("FILE", "ARCBGNAME"),
                ("FILE", "PIC"),
                ("FILES", "PICARCNAME"),
                ("FILES", "BGARCNAME"),
                ("ARC", "ARCBGNAME"),
            ],
            &[
                ("FILE", "BARCBG"),
                ("FILES", "BARCPIC"),
                ("FILES", "BARCBG"),
                ("ARC", "ISARCBG"),
            ],
        ),
        Kind::Data => (
            &[
                ("FILE", "ARCDATANAME"),
                ("FILE", "SEQ"),
                ("FILES", "DATARCNAME"),
                ("FILES", "DATAARCNAME"),
                ("ARC", "ARCDATANAME"),
            ],
            &[
                ("FILE", "BARCDATA"),
                ("FILES", "BARCDAT"),
                ("FILES", "BARCDATA"),
                ("ARC", "ISARCDATA"),
            ],
        ),
        Kind::Music => (
            &[
                ("FILE", "ARCBGMNAME"),
                ("FILE", "BGM"),
                ("FILES", "BGMARCNAME"),
                ("ARC", "ARCMUSICNAME"),
                ("ARC", "ARCBGMNAME"),
            ],
            &[
                ("FILE", "BARCBGM"),
                ("FILES", "BARCBGM"),
                ("ARC", "ISARCMUSIC"),
                ("ARC", "ISARCBGM"),
            ],
        ),
        Kind::Effect => (
            &[
                ("FILE", "ARCEFFECTNAME"),
                ("FILE", "SE"),
                ("ARC", "ARCEFFECTNAME"),
            ],
            &[("FILE", "BARCEFFECT"), ("ARC", "ISARCEFFECT")],
        ),
        Kind::Interface => (&[("FILE", "SYSSE")], &[]),
        Kind::Voice => (
            &[
                ("FILE", "ARCVOICENAME"),
                ("FILE", "ARCVOICENAME0"),
                ("FILE", "ARCVOICENAME1"),
                ("FILE", "VOICE"),
                ("FILES", "VOCARCNAME"),
                ("ARC", "ARCVOICENAME"),
            ],
            &[
                ("FILE", "BARCVOICE"),
                ("FILES", "BARCVOC"),
                ("FILES", "BARCVOICE"),
                ("ARC", "ISARCVOICE"),
            ],
        ),
        Kind::Second => (&[("FILE", "ARCVOICESUBNAME")], &[("FILE", "BARCVOICESUB")]),
        Kind::Movie => (&[("FILE", "MOVIE")], &[]),
        Kind::Private => (&[("FILE", "ARCSPECIALNAME")], &[("FILE", "BARCPRIV")]),
    }
}

impl Files {
    pub fn open(folder: Rc<dyn Folder>, ini: &Ini) -> Self {
        let mut f = Self {
            folder,
            archives: HashMap::new(),
            packing: Packing::default(),
            absent: Vec::new(),
            tables: false,
            effects_in_music: true,
            picture_endings: &[],
            last: RefCell::default(),
        };
        for kind in Kind::ALL {
            let (names, switches) = keys(kind);
            if ini.first_number(switches) == Some(0) {
                continue;
            }
            let mut named: Vec<String> = Vec::new();
            for (s, k) in names {
                named.extend(ini.all(s, k).into_iter().map(|n| f.folder.decode(n)));
            }
            if kind == Kind::Voice {
                for no in 2..=8 {
                    for key in [format!("ARCVOICENAME{no}"), format!("ARCVOICE{no}NAME")] {
                        named.extend(
                            ini.all("FILE", &key)
                                .into_iter()
                                .map(|n| f.folder.decode(n)),
                        );
                    }
                }
            } else if named.len() > 1 {
                named.drain(..named.len() - 1);
            }
            let list: Vec<Archive> = named.iter().filter_map(|n| f.archive(n)).collect();
            f.absent.extend(
                named
                    .into_iter()
                    .filter(|n| !list.iter().any(|a| a.name == *n)),
            );
            f.archives.insert(kind, list);
        }
        for (kind, names) in DEFAULTS {
            f.fill(kind, names, ini);
        }
        if f.archives.get(&Kind::Voice).is_some_and(Vec::is_empty) {
            for names in VOICES {
                f.fill_more(Kind::Voice, names);
            }
        }
        // One archive per part of the cast.
        let split = |a: &Archive| a.name.to_ascii_lowercase().ends_with("voice_a.arc");
        if f.archives
            .get(&Kind::Voice)
            .is_some_and(|v| v.iter().any(split))
        {
            for part in 'b'..='h' {
                let a = f.archive(&format!("voice_{part}.arc"));
                f.archives.entry(Kind::Voice).or_default().extend(a);
            }
        }
        f
    }
    fn fill(&mut self, kind: Kind, names: &[&str], ini: &Ini) {
        let off = ini.first_number(keys(kind).1) == Some(0);
        if !off && self.archives.get(&kind).is_none_or(Vec::is_empty) {
            self.fill_more(kind, names);
        }
    }
    fn fill_more(&mut self, kind: Kind, names: &[&str]) {
        let found = names.iter().find_map(|n| self.archive(n));
        self.archives.entry(kind).or_default().extend(found);
    }
    fn archive(&self, name: &str) -> Option<Archive> {
        Self::paths(name).find_map(|n| Archive::open(self.folder.as_ref(), &n))
    }
    /// A name in the settings can be a whole path of the disc.
    fn paths(name: &str) -> impl Iterator<Item = String> {
        let name = name.trim().replace('\\', "/");
        let name = name.trim_start_matches("./").to_owned();
        let own = match name.split_once(":/") {
            Some((drive, rest)) if drive.len() == 1 => rest.to_owned(),
            _ => name,
        };
        let last = own.rsplit('/').next().unwrap_or(&own).to_owned();
        let more = (last != own).then_some(last);
        std::iter::once(own).chain(more).filter(|n| !n.is_empty())
    }

    pub fn archives(&self, kind: Kind) -> &[Archive] {
        self.archives.get(&kind).map_or(&[], |a| a)
    }
    /// Use another archive from now on. False when it is not there.
    pub fn replace(&mut self, kind: Kind, slot: usize, name: &str) -> bool {
        let list = self.archives.get(&kind).map_or(&[][..], |l| l);
        if list
            .get(slot)
            .is_some_and(|a| a.name.eq_ignore_ascii_case(name))
        {
            return true;
        }
        let Some(a) = self.archive(name) else {
            return false;
        };
        let list = self.archives.entry(kind).or_default();
        if slot < list.len() {
            list[slot] = a;
        } else {
            list.push(a);
        }
        true
    }

    pub fn source(&self, name: &str) -> Option<Rc<dyn Source>> {
        Self::paths(name).find_map(|n| self.folder.open(&n))
    }
    pub fn loose(&self, name: &str) -> Option<Arc<[u8]>> {
        read_all(self.source(name)?.as_ref())
    }
    pub fn names(&self) -> Vec<String> {
        self.folder.names()
    }
    pub fn decode(&self, text: &[u8]) -> String {
        self.folder.decode(text)
    }
    /// The last file that was read of a kind.
    pub fn last(&self, kind: Kind) -> String {
        self.last.borrow().get(&kind).cloned().unwrap_or_default()
    }

    fn entry(&self, kind: Kind, name: &[u8]) -> Option<(&Archive, &Entry)> {
        let mut all = self.archives(kind).iter();
        all.find_map(|a| Some((a, a.index.find(name)?)))
    }
    fn unpack(&self, data: Vec<u8>) -> Vec<u8> {
        if self.packing.by_bits {
            lzss::unpack_bits(&data, LIMIT as usize)
        } else {
            lzss::unpack(&data, LIMIT as usize).0
        }
    }

    pub fn has_script(&self, name: &[u8]) -> bool {
        !name.is_empty()
            && (self.entry(Kind::Script, name).is_some()
                || self.source(&self.decode(name)).is_some())
    }
    /// The number of a script, for reports.
    pub fn script_no(&self, name: &[u8]) -> usize {
        let place = |a: &Archive, e: &Entry| a.index.entries.iter().position(|o| o.name == e.name);
        self.entry(Kind::Script, name)
            .and_then(|(a, e)| place(a, e))
            .unwrap_or(0)
    }
    pub fn script(&self, name: &[u8]) -> Option<Vec<u8>> {
        let mut data = match self.entry(Kind::Script, name) {
            Some((a, e)) if self.packing.scripts => self.unpack(a.read(e)?),
            Some((a, e)) => a.read(e)?,
            None => {
                let d = self.loose(&self.decode(name))?.to_vec();
                let packed = self.packing.scripts && !self.packing.by_bits && !self.is_plain(&d);
                if packed { self.unpack(d) } else { d }
            }
        };
        let key = self.packing.key;
        data.iter_mut().for_each(|b| *b ^= key);
        Some(data)
    }
    /// Loose scripts may be packed or not. The first statement tells.
    fn is_plain(&self, data: &[u8]) -> bool {
        if self.tables {
            return places(data).is_some_and(|n| data.get(n).is_some_and(|&b| b <= 0x1f));
        }
        data.first().is_none_or(|&b| b <= 0x1f)
    }
    pub fn has_data(&self, name: &[u8]) -> bool {
        self.entry(Kind::Data, name).is_some() || self.source(&self.decode(name)).is_some()
    }
    pub fn data(&self, name: &[u8]) -> Option<Vec<u8>> {
        self.note(Kind::Data, name);
        match self.entry(Kind::Data, name) {
            Some((a, e)) if self.packing.data => Some(self.unpack(a.read(e)?)),
            Some((a, e)) => a.read(e),
            None => Some(self.loose(&self.decode(name))?.to_vec()),
        }
    }
    fn note(&self, kind: Kind, name: &[u8]) {
        let name = self.decode(name);
        self.last.borrow_mut().insert(kind, name);
    }
    pub(crate) fn raw(&self, kind: Kind, name: &[u8]) -> Option<Vec<u8>> {
        match self.entry(kind, name) {
            Some((a, e)) => a.read(e),
            None => Some(self.loose(&self.decode(name))?.to_vec()),
        }
    }
    /// A picture as stored, and the name that it was found under.
    pub fn picture(&self, name: &[u8]) -> Option<(String, Vec<u8>)> {
        let dot = name.iter().rposition(|&b| b == b'.');
        let end = dot.map(|d| name[d + 1..].to_ascii_lowercase());
        let endings: &[&str] = match end.as_deref() {
            Some(b"bmp") if self.picture_endings.is_empty() => &["mmo", "gcc", "g24", "gpr"],
            None | Some(b"bmp") => self.picture_endings,
            _ => &[],
        };
        let others = endings.iter().map(|e| {
            let mut n = name[..dot.unwrap_or(name.len())].to_vec();
            n.push(b'.');
            n.extend(e.bytes());
            n
        });
        let all: Vec<Vec<u8>> = std::iter::once(name.to_vec()).chain(others).collect();
        let packed = all
            .iter()
            .find_map(|n| Some((n, self.entry(Kind::Picture, n)?)))
            .and_then(|(n, (a, e))| Some((self.decode(n), a.read(e)?)));
        let found = packed.or_else(|| {
            all.iter().find_map(|n| {
                let n = self.decode(n);
                let d = self.loose(&n)?.to_vec();
                Some((n, d))
            })
        });
        if found.is_some() {
            self.note(Kind::Picture, name);
        }
        found
    }
    pub fn private(&self, name: &[u8]) -> Option<Vec<u8>> {
        self.raw(Kind::Private, name)
    }
    #[cfg(feature = "runtime")]
    pub(crate) fn movie_reader(
        &self,
        name: &[u8],
    ) -> Option<Arc<dyn crysirror_core::service::AssetReader>> {
        if let Some((a, entry)) = self.entry(Kind::Movie, name) {
            crysirror_resource::subrange(a.file.asset()?, entry.at.into(), entry.size.into()).ok()
        } else {
            self.source(&self.decode(name))?.asset()
        }
    }
    pub fn movie(&self, name: &[u8]) -> Option<Vec<u8>> {
        self.raw(Kind::Movie, name)
    }

    pub fn sound(&self, kind: Kind, name: &[u8]) -> Option<Sound> {
        let kind = match kind {
            Kind::Effect if self.effects_in_music => Kind::Music,
            k => k,
        };
        // Some releases have the same sound in another format.
        let other = name.len().checked_sub(4).and_then(|at| {
            let (stem, end) = name.split_at(at);
            let end: &[u8] = match end.to_ascii_lowercase().as_slice() {
                b".wav" => b".ogg",
                b".ogg" => b".wav",
                _ => return None,
            };
            Some([stem, end].concat())
        });
        let names = [Some(name.to_vec()), other];
        let made = names.iter().flatten().find_map(|n| {
            let (a, e) = self.entry(kind, n)?;
            let data = a.read(e)?;
            Some(match e.data {
                Data::Pcm => Sound {
                    data: wave(&data).into(),
                    repeat: e.repeat.map(|(a, b)| (a.into(), b.into())),
                },
                Data::Mp3 => Sound {
                    data: data.into(),
                    repeat: e.repeat.map(|(a, b)| (a.into(), b.into())),
                },
                Data::File => loops(data.into()),
            })
        });
        let made = made.or_else(|| {
            let mut all = names.iter().flatten();
            all.find_map(|n| Some(loops(self.loose(&self.decode(n))?)))
        });
        if made.is_some() {
            self.note(kind, name);
        }
        made
    }
}

/// Samples of one channel with a header in front.
fn wave(samples: &[u8]) -> Vec<u8> {
    let mut out = b"RIFF".to_vec();
    let size = samples.len() as u32;
    out.extend((36 + size).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    out.extend(44_100u32.to_le_bytes());
    out.extend(88_200u32.to_le_bytes());
    out.extend(b"\x02\0\x10\0data");
    out.extend(size.to_le_bytes());
    out.extend_from_slice(samples);
    out
}
/// The loop that a WAVE file carries itself.
pub fn loops(data: Arc<[u8]>) -> Sound {
    let repeat = (data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WAVE"))
        .then(|| {
            let word = |at: usize| {
                let b = data.get(at..at + 4)?;
                Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            };
            let mut at = 12;
            while let Some(size) = word(at + 4) {
                if &data[at..at + 4] == b"smpl" {
                    let (start, end) = (word(at + 52)?, word(at + 56)?);
                    let some = word(at + 36)? > 0 && end > start;
                    return some.then(|| (u64::from(start), u64::from(end) + 1));
                }
                at = at.checked_add(8 + size as usize + size as usize % 2)?;
            }
            None
        })
        .flatten();
    Sound { data, repeat }
}

/// Size of the table of places in front of a script: a count, then the places.
pub fn places(data: &[u8]) -> Option<usize> {
    let word = |at: usize| {
        let b = data.get(at..at + 4)?;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let count = word(0)?;
    let size = count.checked_mul(4)?.checked_add(4)?;
    let inside = (0..count).all(|i| word(4 + i * 4).is_some_and(|p| p < data.len()));
    (size <= data.len() && inside).then_some(size)
}
