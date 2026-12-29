//! `.red` files: archives of the 3D games, whose members have names and may be
//! links to other members.
use super::{Desk, Outcome, inflate, word};
use crate::code_page::CodePage;
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::AssetReader,
};
use std::{collections::HashMap, sync::Arc};

const MAX_INDEX: u32 = 64 << 20;

#[derive(Debug, PartialEq)]
enum Member {
    Plain([u32; 2]),
    Packed([u32; 2]),
    Link(String),
}
pub(crate) struct Aar {
    file: Arc<dyn AssetReader>,
    members: HashMap<String, Member>,
}
/// Names are the same in capitals and small letters and with either slash.
fn key(name: &str) -> String {
    name.replace('/', "\\").to_lowercase()
}
fn index(head: &[u8], page: CodePage) -> Option<HashMap<String, Member>> {
    let count = word(head, 8)?;
    // The names of version 2 are moved by a constant.
    let shift = if word(head, 4)? >= 2 { 0x60 } else { 0 };
    let (mut at, mut out) = (12, HashMap::new());
    for _ in 0..count {
        let [from, size, kind] = [word(head, at)?, word(head, at + 4)?, word(head, at + 8)?];
        at += 12;
        let mut text = || {
            let length = head.get(at..)?.iter().position(|b| *b == 0)?;
            let raw = head[at..at + length]
                .iter()
                .map(|b| b.wrapping_sub(shift))
                .collect::<Vec<_>>();
            at += length + 1;
            Some(page.readable(&raw).into_owned())
        };
        let name = text()?;
        let link = if shift != 0 { text()? } else { String::new() };
        out.insert(
            key(&name),
            match kind {
                0 => Member::Packed([from, size]),
                1 => Member::Plain([from, size]),
                u32::MAX => Member::Link(key(&link)),
                _ => return None,
            },
        );
    }
    Some(out)
}
impl Aar {
    pub(crate) fn open(file: Arc<dyn AssetReader>, page: CodePage) -> Result<Self> {
        let mut head = [0; 16];
        crysirror_resource::read_exact_at(file.as_ref(), 0, &mut head)?;
        ensure!(head.starts_with(b"AAR\0"), "this is no AAR archive");
        let version = word(&head, 4).unwrap_or(0);
        ensure!(
            matches!(version, 0 | 2),
            "AAR version {version} is not known"
        );
        let length = word(&head, 12).unwrap_or(0);
        ensure!(
            (16..=MAX_INDEX).contains(&length),
            "an AAR index of {length} bytes"
        );
        let mut whole = vec![0; length as usize];
        crysirror_resource::read_exact_at(file.as_ref(), 0, &mut whole)?;
        let members = index(&whole, page).context("the index of an AAR archive is broken")?;
        Ok(Self { file, members })
    }
    pub(crate) fn has(&self, name: &str) -> bool {
        self.members.contains_key(&key(name))
    }
    /// Reads a member; `None` when there is none.
    pub(crate) fn read(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let mut name = key(name);
        for _ in 0..8 {
            let (from, size, packed) = match self.members.get(&name) {
                None => return Ok(None),
                Some(Member::Link(to)) => {
                    name.clone_from(to);
                    continue;
                }
                Some(Member::Plain([from, size])) => (*from, *size, false),
                Some(Member::Packed([from, size])) => (*from, *size, true),
            };
            ensure!(u64::from(size) <= super::FILE_LIMIT, "{name} is too large");
            let mut bytes = vec![0; size as usize];
            crysirror_resource::read_exact_at(self.file.as_ref(), from.into(), &mut bytes)?;
            if !packed {
                return Ok(Some(bytes));
            }
            let raw = (|| {
                ensure!(
                    bytes.starts_with(b"ZLB\0") && word(&bytes, 4) == Some(0),
                    "a packed file of an unknown kind"
                );
                let body = bytes
                    .get(16..)
                    .and_then(|b| b.get(..word(&bytes, 12)? as usize));
                inflate(
                    body.context("it is cut off")?,
                    word(&bytes, 8).unwrap_or(0) as usize,
                )
                .context("it does not unpack")
            })();
            return raw
                .map(Some)
                .with_context(|| format!("{name} in an AAR archive"));
        }
        anyhow::bail!("{name} in an AAR archive is a link without an end")
    }
}
impl Desk<'_> {
    /// Opens a `.red` file, unless it is `kept` already.
    pub(crate) fn red(
        &mut self,
        kept: Option<Arc<Option<Aar>>>,
        name: &'static str,
    ) -> Outcome<Arc<Option<Aar>>> {
        let storage = self.host.storage(self.owner)?;
        let page = self.code_page();
        self.work_once(kept, move |_| {
            let path = VfsPath::new(Mount::Asset, name)?;
            let Some(path) = super::existing(storage.as_ref(), &path)? else {
                log::warn!("System4: there is no {name}");
                return Ok(None);
            };
            Ok(match Aar::open(storage.open_asset(&path)?, page) {
                Ok(archive) => Some(archive),
                Err(error) => {
                    log::warn!("System4: {name}: {error:#}");
                    None
                }
            })
        })
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::io::Write;

    /// An archive of version 2; a member whose content begins with `->` is a link.
    pub(crate) fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let names = |name: &str| {
            name.bytes()
                .map(|b| b.wrapping_add(0x60))
                .chain([0])
                .collect::<Vec<_>>()
        };
        let link = |body: &[u8]| {
            body.strip_prefix(b"->")
                .map(|b| String::from_utf8(b.to_vec()).unwrap())
        };
        let size =
            |(name, body): &(&str, &[u8])| 14 + name.len() + link(body).map_or(0, |l| l.len());
        let mut at = 12 + files.iter().map(size).sum::<usize>();
        let start = at;
        let mut out = b"AAR\0".to_vec();
        out.extend(
            [2u32, files.len() as u32]
                .into_iter()
                .flat_map(u32::to_le_bytes),
        );
        let mut bodies = Vec::new();
        for (i, (name, body)) in files.iter().enumerate() {
            let link = link(body);
            // Every second one is packed.
            let packed = link.is_none() && i % 2 == 1;
            let stored = if packed {
                let mut z =
                    flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
                z.write_all(body).unwrap();
                let z = z.finish().unwrap();
                let head = [0, body.len() as u32, z.len() as u32]
                    .into_iter()
                    .flat_map(u32::to_le_bytes);
                b"ZLB\0".iter().copied().chain(head).chain(z).collect()
            } else {
                body.to_vec()
            };
            let kind = if link.is_some() {
                u32::MAX
            } else {
                u32::from(!packed)
            };
            out.extend(
                [at as u32, stored.len() as u32, kind]
                    .into_iter()
                    .flat_map(u32::to_le_bytes),
            );
            out.extend(names(name));
            out.extend(names(&link.unwrap_or_default()));
            at += stored.len();
            bodies.extend(stored);
        }
        assert_eq!(out.len(), start);
        out.extend(bodies);
        out
    }
    #[test]
    fn members_are_found_by_name_and_through_links() {
        let file = archive(&[
            ("Data\\A.txt", b"plain"),
            ("b", b"packed text"),
            ("c", b"->DATA/a.TXT"),
            ("d", b"->d"),
        ]);
        let archive = Aar::open(
            Arc::new(crysirror_core::service::MemoryAssetReader(file.into())),
            CodePage::default(),
        )
        .unwrap();
        assert_eq!(archive.read("data/a.txt").unwrap().unwrap(), b"plain");
        assert_eq!(archive.read("B").unwrap().unwrap(), b"packed text");
        assert_eq!(archive.read("c").unwrap().unwrap(), b"plain");
        assert!(archive.read("d").is_err());
        assert!(archive.read("e").unwrap().is_none() && archive.has("C") && !archive.has("e"));
    }
}
