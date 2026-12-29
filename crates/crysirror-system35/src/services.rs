//! Shared archive, storage and codec services behind the VM's own traits.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{CivilTime, CivilTimeZoneProfile, ClientStorage};
use crysirror_core::state::ClientId;
use crysirror_formats_arc::ald_catalog::{AldCatalog, AldVolume};
use crysirror_formats_arc::alk::AlkCatalog;
use crysirror_formats_arc::images_a::alice_planes::{self, PlaneFormat, Samples};
use crysirror_resource::{Archive, DecodeContext, read_all};

use crate::io::{
    Civil, Codecs, DemoFrames, Encoding, GameFiles, Kind, Picture, PictureKind, Pixels, SaveStore,
};
use crate::layout::{self, Layout};
use crate::{Options, Quirk};

/// Largest single entry or loose file that is read at once.
const ENTRY_LIMIT: u64 = 256 * 1024 * 1024;

/// Scenario pages that are read to judge the encoding.
const SAMPLED_PAGES: usize = 200;

/// Characters in runs of at least four of one encoding: Shift-JIS hiragana,
/// GBK level one and two, UTF-8 kana and ideographs.
fn text_runs(data: &[u8]) -> [usize; 3] {
    fn count(data: &[u8], width: usize, fits: impl Fn(&[u8]) -> bool) -> usize {
        let (mut at, mut total) = (0, 0);
        while at + width <= data.len() {
            let run = data[at..]
                .chunks_exact(width)
                .take_while(|c| fits(c))
                .count();
            total += if run >= 4 { run } else { 0 };
            at += (run * width).max(1);
        }
        total
    }
    [
        count(data, 2, |c| c[0] == 0x82 && (0x9f..=0xf1).contains(&c[1])),
        count(data, 2, |c| (0xb0..=0xf7).contains(&c[0]) && c[1] >= 0xa1),
        count(data, 3, |c| {
            (0xe3..=0xe9).contains(&c[0]) && c[1..].iter().all(|b| (0x80..=0xbf).contains(b))
        }),
    ]
}

/// The installed game: its volumes through the shared ALD catalogue, and its
/// loose files.
pub struct Assets {
    storage: Arc<dyn ClientStorage>,
    root: String,
    names: Vec<String>,
    pub layout: Layout,
    archives: HashMap<Kind, AldCatalog>,
    context: DecodeContext,
}

impl Assets {
    pub fn open(storage: Arc<dyn ClientStorage>, root: &str, client: ClientId) -> Result<Self> {
        let root = root.trim_matches('/').to_owned();
        let names = storage.list(Mount::Asset, &root)?;
        let layout = Layout::scan(names.iter().map(String::as_str))
            .context("the folder has no System 3.5 to 3.9 scenario archive (*SA.ALD)")?;
        let mut context = DecodeContext::new(client);
        context.limits.max_entry_size = ENTRY_LIMIT;
        let mut volumes: HashMap<Kind, Vec<AldVolume>> = HashMap::new();
        for v in &layout.volumes {
            let source = storage.open_read(&Self::path(&root, &v.name)?)?;
            volumes.entry(v.kind).or_default().push(AldVolume {
                number: v.number,
                source,
            });
        }
        let archives = volumes
            .into_iter()
            .map(|(kind, v)| {
                let catalog = AldCatalog::load(v, &context)
                    .with_context(|| format!("open the {kind:?} archive"))?;
                Ok((kind, catalog))
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            storage,
            root,
            names,
            layout,
            archives,
            context,
        })
    }
    fn path(root: &str, name: &str) -> Result<VfsPath> {
        let name = if root.is_empty() {
            name.to_owned()
        } else {
            format!("{root}/{name}")
        };
        Ok(VfsPath::new(Mount::Asset, &name)?)
    }
    /// The path of a loose file, each part found without regard to case.
    fn find(&self, name: &str) -> Option<VfsPath> {
        find(self.storage.as_ref(), &self.root, &self.names, name)
    }
    /// Judge the text encoding by runs of characters: kana for Shift-JIS,
    /// common Chinese characters for GBK and three-byte sequences for UTF-8.
    pub fn guess_encoding(&self) -> Encoding {
        let mut runs = [0usize; 3];
        for (no, _) in self.entries(Kind::Scenario).take(SAMPLED_PAGES) {
            for (n, more) in runs.iter_mut().zip(
                self.read(Kind::Scenario, no)
                    .map_or([0; 3], |d| text_runs(&d)),
            ) {
                *n += more;
            }
        }
        let [sjis, gbk, utf8] = runs;
        if utf8 > sjis.max(gbk) {
            Encoding::Utf8
        } else if gbk > sjis {
            Encoding::Gbk
        } else {
            Encoding::Sjis
        }
    }
    /// Settings that the files of the game decide. The encoding is guessed
    /// when none is given.
    pub fn options(&self, encoding: Option<Encoding>, quirk: Quirk, seed: u32) -> Options {
        let encoding = encoding.unwrap_or_else(|| self.guess_encoding());
        let list = self.layout.playlist.as_ref().and_then(|n| self.loose(n));
        Options {
            encoding,
            quirk,
            save_names: self.layout.save_names.clone(),
            playlist: list
                .map(|d| layout::playlist(&Shared.decode_text(encoding, &d)))
                .unwrap_or_default(),
            loop_table: self.layout.loop_table.clone(),
            seed,
            ..Options::default()
        }
    }
    pub fn symbols(&self) -> Option<Arc<[u8]>> {
        self.layout.symbols.as_ref().and_then(|n| self.loose(n))
    }
    /// Numbers and sizes of the entries of a family, in link order.
    pub fn entries(&self, kind: Kind) -> impl Iterator<Item = (usize, u64)> + '_ {
        self.archives
            .get(&kind)
            .into_iter()
            .flat_map(|a| a.entries().iter().map(|e| (e.id as usize, e.size)))
    }
}

/// The path of a loose file under `root`, whose names are known. Each part is
/// found without regard to case.
pub fn find(
    storage: &dyn ClientStorage,
    root: &str,
    names: &[String],
    name: &str,
) -> Option<VfsPath> {
    find_checked(storage, root, names, name).ok().flatten()
}

// An unreadable directory must not look like an absent data file to QE.
fn find_checked(
    storage: &dyn ClientStorage,
    root: &str,
    names: &[String],
    name: &str,
) -> crysirror_core::Result<Option<VfsPath>> {
    let mut dir = root.to_owned();
    for part in name
        .replace('\\', "/")
        .split('/')
        .filter(|p| !matches!(*p, "" | "."))
    {
        let listed;
        let names = if dir == root {
            names
        } else {
            listed = storage.list(Mount::Asset, &dir)?;
            &listed
        };
        let Some(real) = names.iter().find(|n| n.eq_ignore_ascii_case(part)) else {
            return Ok(None);
        };
        dir = if dir.is_empty() {
            real.clone()
        } else {
            format!("{dir}/{real}")
        };
    }
    VfsPath::new(Mount::Asset, &dir).map(Some)
}

struct DemoArchive {
    catalog: AlkCatalog,
    context: DecodeContext,
}

impl DemoFrames for DemoArchive {
    fn slot_count(&self) -> usize {
        self.catalog.slot_count()
    }

    fn frame(&self, no: usize) -> Option<Vec<u8>> {
        let reader = self.catalog.open(no.try_into().ok()?, &self.context).ok()?;
        read_all(reader.as_ref(), self.context.limits.max_entry_size).ok()
    }
}

impl GameFiles for Assets {
    fn read(&self, kind: Kind, no: usize) -> Option<Arc<[u8]>> {
        let archive = self.archives.get(&kind)?;
        let id = u32::try_from(no).ok()?;
        archive.entry(id).ok()??;
        let reader = archive.open(id, &self.context).ok()?;
        read_all(reader.as_ref(), ENTRY_LIMIT).ok().map(Arc::from)
    }
    fn linked(&self, kind: Kind, no: usize) -> bool {
        // An error stands for an entry whose volume is not installed.
        self.archives
            .get(&kind)
            .zip(u32::try_from(no).ok())
            .is_some_and(|(a, id)| !matches!(a.entry(id), Ok(None)))
    }
    fn exists(&self, kind: Kind, no: usize) -> bool {
        self.archives
            .get(&kind)
            .zip(u32::try_from(no).ok())
            .is_some_and(|(a, id)| matches!(a.entry(id), Ok(Some(_))))
    }
    fn count(&self, kind: Kind) -> usize {
        self.entries(kind).map(|(no, _)| no + 1).max().unwrap_or(0)
    }
    fn loose(&self, name: &str) -> Option<Arc<[u8]>> {
        let reader = self.storage.open_read(&self.find(name)?).ok()?;
        read_all(reader.as_ref(), ENTRY_LIMIT).ok().map(Arc::from)
    }
    fn loose_for_update(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        let Some(path) = find_checked(self.storage.as_ref(), &self.root, &self.names, name)
            .map_err(|e| e.to_string())?
        else {
            return Ok(None);
        };
        let reader = self.storage.open_read(&path).map_err(|e| e.to_string())?;
        read_all(reader.as_ref(), ENTRY_LIMIT)
            .map(Some)
            .map_err(|e| e.to_string())
    }
    fn demo_frames(&self, name: &str) -> Result<Rc<dyn DemoFrames>, String> {
        let path = self.find(name).ok_or_else(|| format!("missing {name}"))?;
        let source = self.storage.open_read(&path).map_err(|e| e.to_string())?;
        let catalog = AlkCatalog::load(source, &self.context).map_err(|e| e.to_string())?;
        Ok(Rc::new(DemoArchive {
            catalog,
            context: self.context.clone(),
        }))
    }
    fn names(&self) -> Vec<String> {
        self.names.clone()
    }
}

/// Saves in the client's save mount.
pub struct Saves {
    /// Folder of the engine in the save mount.
    pub folder: &'static str,
    pub storage: Arc<dyn ClientStorage>,
    pub client: ClientId,
    /// Rules for the local time of a save, once the host has answered.
    pub zone: Rc<RefCell<Option<CivilTimeZoneProfile>>>,
}

impl Saves {
    fn path(&self, name: &str) -> Option<VfsPath> {
        let name = format!("{}/{}", self.folder, name.replace('\\', "/"));
        VfsPath::new(Mount::Save, &name).ok()
    }
}

impl SaveStore for Saves {
    fn load(&self, name: &str) -> Option<Vec<u8>> {
        self.storage.read(&self.path(name)?).ok()
    }
    fn load_for_update(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        let path = self.path(name).ok_or("invalid save path")?;
        match self.storage.open_read(&path) {
            Ok(reader) => read_all(reader.as_ref(), ENTRY_LIMIT)
                .map(Some)
                .map_err(|e| e.to_string()),
            Err(crysirror_core::Error::NotFound) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }
    fn save(&self, name: &str, data: &[u8]) -> bool {
        self.path(name)
            .is_some_and(|p| self.storage.write_atomic(&p, data).is_ok())
    }
    fn remove(&self, name: &str) -> bool {
        self.path(name)
            .is_some_and(|p| self.storage.remove(&p).is_ok())
    }
    fn modified(&self, name: &str) -> Option<Civil> {
        let path = self.path(name)?;
        let ms = self
            .storage
            .metadata(Mount::Save, path.relative())
            .ok()??
            .modified_ms?;
        let zone = self.zone.borrow();
        let time = match zone.as_ref() {
            Some(z) => z.crt_local_time(self.client, ms.div_euclid(1000)),
            None => CivilTime::from_unix_ms(self.client, ms, 0),
        };
        time.map(|t| civil(&t))
    }
}

pub fn civil(t: &CivilTime) -> Civil {
    Civil {
        year: t.year as u16,
        month: t.month.into(),
        day: t.day.into(),
        hour: t.hour.into(),
        minute: t.minute.into(),
        second: t.second.into(),
        weekday: t.weekday().unwrap_or(0).into(),
    }
}

/// Picture, text and compression code shared with the other engines.
pub struct Shared;

impl Shared {
    fn decode(data: &[u8]) -> Result<Picture> {
        if let Some(p) = alice_planes::decode(data)? {
            let palette = p.palette.map(|colors| {
                let mut all = Box::new([[0; 3]; 256]);
                all.iter_mut().zip(colors).for_each(|(t, c)| *t = c);
                all
            });
            return Ok(Picture {
                kind: match p.format {
                    PlaneFormat::Vsp => PictureKind::Vsp,
                    PlaneFormat::Pms8 => PictureKind::Pms8,
                    PlaneFormat::Pms16 => PictureKind::Pms16,
                    PlaneFormat::Bmp8 => PictureKind::Bmp8,
                    PlaneFormat::Qnt => PictureKind::Qnt,
                },
                x: p.origin[0],
                y: p.origin[1],
                width: p.size[0] as i32,
                height: p.size[1] as i32,
                pixels: match p.samples {
                    Samples::Indexed(v) => Pixels::Indexed(v),
                    Samples::High(v) => Pixels::High(v),
                    Samples::True(v) => Pixels::True(v),
                },
                palette,
                bank: p.bank,
                alpha: p.alpha,
            });
        }
        let kind = match data {
            [b'B', b'M', ..] => PictureKind::Bmp24,
            [0xff, 0xd8, ..] => PictureKind::Jpeg,
            _ => PictureKind::Webp,
        };
        ensure!(
            kind != PictureKind::Webp || data.starts_with(b"RIFF"),
            "unknown picture format"
        );
        let image = crysirror_image::decode_standard(data)?;
        let clear = image.rgba.chunks_exact(4).any(|p| p[3] != 255);
        Ok(Picture {
            kind,
            x: 0,
            y: 0,
            width: image.width as i32,
            height: image.height as i32,
            pixels: Pixels::True(
                image
                    .rgba
                    .chunks_exact(4)
                    .flat_map(|p| [p[0], p[1], p[2]])
                    .collect(),
            ),
            palette: None,
            bank: 0,
            alpha: clear.then(|| image.rgba.chunks_exact(4).map(|p| p[3]).collect()),
        })
    }
    fn table(encoding: Encoding) -> &'static encoding_rs::Encoding {
        match encoding {
            Encoding::Sjis => encoding_rs::SHIFT_JIS,
            Encoding::Utf8 => encoding_rs::UTF_8,
            Encoding::Gbk => encoding_rs::GBK,
        }
    }
}

impl Codecs for Shared {
    fn picture(&self, data: &[u8]) -> Result<Picture, String> {
        Self::decode(data).map_err(|e| format!("{e:#}"))
    }
    fn decode_text(&self, encoding: Encoding, bytes: &[u8]) -> String {
        Self::table(encoding)
            .decode_without_bom_handling(bytes)
            .0
            .into_owned()
    }
    fn encode_text(&self, encoding: Encoding, text: &str) -> Vec<u8> {
        Self::table(encoding).encode(text).0.into_owned()
    }
    fn inflate(&self, data: &[u8], limit: usize) -> Option<Vec<u8>> {
        let mut out = vec![0; limit];
        let mut z = flate2::Decompress::new(true);
        let end = z
            .decompress(data, &mut out, flate2::FlushDecompress::Finish)
            .ok()?;
        out.truncate(z.total_out() as usize);
        (end == flate2::Status::StreamEnd).then_some(out)
    }
    fn deflate(&self, data: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        // Writing to memory does not fail.
        z.write_all(data)
            .and_then(|()| z.finish())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodings_differ_in_their_runs() {
        let runs = |e, t: &str| text_runs(&Shared.encode_text(e, t));
        assert_eq!(runs(Encoding::Sjis, "これはためしです。"), [8, 0, 0]);
        assert_eq!(runs(Encoding::Gbk, "这是一个测试"), [0, 6, 0]);
        assert_eq!(runs(Encoding::Utf8, "这是一个测试"), [0, 0, 6]);
        assert_eq!(text_runs(b"plain text, no runs"), [0; 3]);
    }
    #[test]
    fn demo_reads_only_the_requested_picture_beyond_the_loose_file_budget() {
        use crysirror_core::service::AssetReader;
        const FAR: u64 = ENTRY_LIMIT + 65536;
        struct LargeFilm;
        impl AssetReader for LargeFilm {
            fn len(&self) -> crysirror_core::Result<u64> {
                Ok(FAR + 3)
            }

            fn read_at(&self, offset: u64, out: &mut [u8]) -> crysirror_core::Result<usize> {
                match (offset, out.len()) {
                    (0, 8) => out.copy_from_slice(b"ALK0\x03\0\0\0"),
                    (8, 24) => {
                        out.fill(0);
                        out[..4].copy_from_slice(&32u32.to_le_bytes());
                        out[4..8].copy_from_slice(&2u32.to_le_bytes());
                        out[16..20].copy_from_slice(&(FAR as u32).to_le_bytes());
                        out[20..].copy_from_slice(&3u32.to_le_bytes());
                    }
                    (FAR, 3) => out.copy_from_slice(b"end"),
                    _ => panic!("unexpected read of {} bytes from {offset}", out.len()),
                }
                Ok(out.len())
            }
        }
        let context = DecodeContext::new(ClientId(7));
        let catalog = AlkCatalog::load(Arc::new(LargeFilm), &context).unwrap();
        let demo = DemoArchive { catalog, context };
        assert_eq!(demo.slot_count(), 3);
        assert!(demo.frame(1).is_none());
        assert_eq!(demo.frame(2).unwrap(), b"end");
        assert!(demo.frame(3).is_none());
    }
}
