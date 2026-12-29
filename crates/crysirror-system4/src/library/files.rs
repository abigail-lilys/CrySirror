//! `File2` and `VSFile`, one open file each, and `FileOperation`.
use super::{Answer, Desk, Outcome, Reader, existing, truth, word};
use anyhow::{Result, anyhow};
use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
    service::ClientStorage,
};
use std::sync::Arc;

enum Open {
    Read {
        bytes: Arc<Vec<u8>>,
        at: usize,
    },
    /// Written when the script closes it.
    Write {
        name: Vec<u8>,
        bytes: Vec<u8>,
    },
}
#[derive(Default)]
pub(super) struct Files {
    file2: Option<Open>,
    vsfile: Option<Open>,
}
const VSF: &[u8; 8] = b"VSF\0\0\0\0\0";

/// The members of a `.rea` archive, looked up by name.
fn archive_member(file: &[u8], wanted: &[u8]) -> Option<Vec<u8>> {
    if file.get(..4) != Some(b"R8HF") || file.get(24..28) != Some(b"MDLF") {
        return None;
    }
    let size = word(file, 28)? as usize;
    let index = unpack(file.get(32..)?.get(..size)?)?;
    let data = file.get(32 + size..)?;
    let data = (data.get(..4)? == b"MDCD").then_some(data.get(8..)?)?;
    let mut r = Reader::new(&index);
    loop {
        let n = usize::try_from(r.int()?).ok().filter(|n| *n < 256)?;
        let name = r.take(n)?.split(|b| *b == 0).next()?;
        let (offset, length) = (r.int()? as u32 as usize, r.int()? as u32 as usize);
        if name == wanted {
            return unpack(data.get(offset..)?.get(..length)?);
        }
    }
}
/// Unpacks a zlib stream whose size is not told.
fn unpack(bytes: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(bytes)
        .take(super::FILE_LIMIT)
        .read_to_end(&mut out)
        .ok()?;
    Some(out)
}

/// Ends the open file: what was written goes to the disk.
fn close(open: &mut Option<Open>, desk: &mut Desk<'_>) -> Outcome<bool> {
    let ok = match open {
        Some(Open::Write { name, bytes }) => desk.write_file(name, bytes.clone())?,
        Some(Open::Read { .. }) => true,
        None => false,
    };
    *open = None;
    Ok(ok)
}
fn read<'a>(open: &'a mut Option<Open>, n: usize) -> Option<&'a [u8]> {
    let Some(Open::Read { bytes, at }) = open else {
        return None;
    };
    let out = bytes.get(*at..at.checked_add(n)?)?;
    *at += n;
    Some(out)
}
fn read_text(open: &mut Option<Open>) -> Option<Vec<u8>> {
    let Some(Open::Read { bytes, at }) = open else {
        return None;
    };
    let rest = &bytes[*at..];
    let end = rest.iter().position(|b| *b == 0)?;
    *at += end + 1;
    Some(rest[..end].to_vec())
}
/// `ReadInt`, `WriteString` and so on. `tagged` files have a byte for the type
/// before each value.
fn value(open: &mut Option<Open>, name: &str, desk: &mut Desk<'_>, tagged: bool) -> Answer {
    let (reads, kind) = match (name.strip_prefix("Read"), name.strip_prefix("Write")) {
        (Some(kind), _) => (true, kind),
        (_, Some(kind)) => (false, kind),
        _ => return Ok(None),
    };
    let tag = match kind {
        "Byte" => 0,
        "Int" => 1,
        "Float" => 2,
        "String" => 3,
        _ => return Ok(None),
    };
    if reads {
        if tagged {
            if let Some(Open::Read { bytes, at }) = open {
                // A wrong type is left where it is, as in the original.
                *at += usize::from(bytes.get(*at) == Some(&tag));
            }
        }
        match tag {
            3 => match read_text(open) {
                Some(text) => desk.set_text(0, text)?,
                None => return truth(false),
            },
            0 => match read(open, 1) {
                Some(byte) => {
                    let byte = byte[0];
                    desk.set(0, byte.into())?;
                }
                None => return truth(false),
            },
            _ => match read(open, 4).and_then(|b| word(b, 0)) {
                Some(v) => desk.set(0, v as i32)?,
                None => return truth(false),
            },
        }
        return truth(true);
    }
    let Some(Open::Write { bytes, .. }) = open else {
        log::warn!("System4 {name}: no file is open for writing");
        return truth(false);
    };
    if bytes.len() as u64 > super::FILE_LIMIT {
        return Err(anyhow!("a script writes a file without end").into());
    }
    if tagged {
        bytes.push(tag);
    }
    match tag {
        0 => bytes.push(desk.int(0)? as u8),
        3 => {
            bytes.extend(desk.text(0)?);
            bytes.push(0);
        }
        _ => bytes.extend(desk.int(0)?.to_le_bytes()),
    }
    truth(true)
}

impl Files {
    pub(super) fn file2(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "OpenForWrite" => {
                let file = desk.text(0)?;
                close(&mut self.file2, desk)?;
                self.file2 = Some(Open::Write {
                    name: file,
                    bytes: Vec::new(),
                });
                truth(true)
            }
            "OpenForRead" => {
                let file = desk.text(0)?;
                if matches!(self.file2, Some(Open::Write { .. })) {
                    close(&mut self.file2, desk)?;
                    // It is closed now, so a restarted call does not come here.
                    desk.over_again();
                    return self.file2(name, &mut *desk);
                }
                let bytes = desk.named_file(&file)?;
                self.file2 = bytes.map(|bytes| Open::Read { bytes, at: 0 });
                truth(self.file2.is_some())
            }
            "OpenArchiveForRead" => {
                let (archive, member) = (desk.unicode(0)?, desk.text(1)?);
                let Some(file) = desk.asset_file(&format!("{archive}.rea"))? else {
                    return truth(false);
                };
                let found = desk.work(move |_| Ok(archive_member(&file, &member).map(Arc::new)))?;
                close(&mut self.file2, desk)?;
                self.file2 = found
                    .as_ref()
                    .clone()
                    .map(|bytes| Open::Read { bytes, at: 0 });
                truth(self.file2.is_some())
            }
            "Close" => {
                let ok = close(&mut self.file2, desk)?;
                truth(ok)
            }
            _ => value(&mut self.file2, name, desk, false),
        }
    }
    pub(super) fn vsfile(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "OpenForWrite" => {
                let file = desk.text(0)?;
                close(&mut self.vsfile, desk)?;
                self.vsfile = Some(Open::Write {
                    name: file,
                    bytes: VSF.to_vec(),
                });
                truth(true)
            }
            "OpenForRead" => {
                let file = desk.text(0)?;
                if matches!(self.vsfile, Some(Open::Write { .. })) {
                    close(&mut self.vsfile, desk)?;
                    desk.over_again();
                    return self.vsfile(name, &mut *desk);
                }
                let bytes = desk.named_file(&file)?;
                self.vsfile = bytes
                    .filter(|b| b.starts_with(VSF))
                    .map(|bytes| Open::Read { bytes, at: 8 });
                truth(self.vsfile.is_some())
            }
            "Close" => {
                close(&mut self.vsfile, desk)?;
                truth(true)
            }
            _ => value(&mut self.vsfile, name, desk, true),
        }
    }
}

/// Where a name can be: in the save folder and in the game.
fn places(desk: &Desk<'_>, i: usize) -> Result<[(Mount, String); 2]> {
    let mut name = desk.text(i)?;
    while name.len() > 1 && matches!(name.last(), Some(b'/' | b'\\')) {
        name.pop();
    }
    let (mount, relative) = desk.files.hll_path(&name, Mount::Asset)?;
    let original = match (mount, relative.is_empty()) {
        (Mount::Save, true) => desk.files.folder().to_owned(),
        (Mount::Save, false) => format!("{}/{relative}", desk.files.folder()),
        _ => relative.clone(),
    };
    Ok([(Mount::Save, relative), (Mount::Asset, original)])
}
/// What is at a place: `Some(true)` for a folder, `Some(false)` for a file.
fn kind(
    storage: &dyn ClientStorage,
    (mount, name): &(Mount, String),
) -> Result<Option<(bool, Option<u64>, String)>> {
    let name = if name.is_empty() {
        String::new()
    } else {
        match existing(storage, &VfsPath::new(*mount, name)?)? {
            Some(path) => path.relative().to_owned(),
            None => return Ok(None),
        }
    };
    match storage.metadata(*mount, &name) {
        Ok(found) => Ok(found.map(|m| (m.is_directory, m.size, name))),
        Err(Error::NotFound) => Ok(None),
        Err(error) => Err(error.into()),
    }
}
fn done(result: crysirror_core::Result<()>) -> Result<bool> {
    match result {
        Ok(()) => Ok(true),
        Err(Error::NotFound | Error::ReadOnly | Error::Io(_)) => Ok(false),
        Err(error) => Err(error.into()),
    }
}
fn remove_tree(storage: &dyn ClientStorage, name: &str, depth: usize) -> Result<bool> {
    anyhow::ensure!(
        depth < 32 && !name.is_empty(),
        "a script removes too large a folder"
    );
    let mut ok = true;
    for child in storage.list(Mount::Save, name)? {
        let path = format!("{name}/{child}");
        ok &= match kind(storage, &(Mount::Save, path.clone()))? {
            Some((true, ..)) => remove_tree(storage, &path, depth + 1)?,
            Some(_) => done(storage.remove(&VfsPath::new(Mount::Save, &path)?))?,
            None => true,
        };
    }
    Ok(ok && done(storage.remove_directory(&VfsPath::new(Mount::Save, name)?))?)
}
/// `FileOperation`. Files and folders are made and removed only in the save
/// folder; the game's own files can be read and copied.
pub(super) fn operation(name: &str, desk: &mut Desk<'_>) -> Answer {
    let storage = desk.host.storage(desk.owner)?;
    match name {
        "ExistFile" | "ExistFolder" | "GetFileSize" => {
            let folder = name == "ExistFolder";
            let at = places(desk, 0)?;
            let found = desk.work(move |_| {
                for place in &at {
                    if let Some((is_folder, size, _)) = kind(storage.as_ref(), place)? {
                        if is_folder == folder {
                            return Ok(Some(size.unwrap_or(0)));
                        }
                    }
                }
                Ok(None)
            })?;
            if let (Some(size), true) = (*found, name == "GetFileSize") {
                desk.set(1, i32::try_from(size).unwrap_or(i32::MAX))?;
            }
            truth(found.is_some())
        }
        "CopyFile" => {
            let (to, from) = (desk.text(0)?, desk.text(1)?);
            let Some(bytes) = desk.named_file(&from)? else {
                return truth(false);
            };
            let ok = desk.write_file(&to, bytes.to_vec())?;
            truth(ok)
        }
        "DeleteFile" | "CreateFolder" | "DeleteFolder" => {
            let [place, _] = places(desk, 0)?;
            let what = name.to_owned();
            let ok = desk.work(move |_| {
                if place.1.is_empty() {
                    // The save folder itself is there and stays.
                    return Ok(what == "CreateFolder");
                }
                let found = kind(storage.as_ref(), &place)?;
                match (what.as_str(), found) {
                    ("CreateFolder", Some((is_folder, ..))) => Ok(is_folder),
                    ("CreateFolder", None) => {
                        let path = VfsPath::new(Mount::Save, &place.1)?;
                        let mut made = true;
                        for (at, _) in path
                            .relative()
                            .match_indices('/')
                            .chain([(path.relative().len(), "")])
                        {
                            let part = path.relative()[..at].to_owned();
                            if kind(storage.as_ref(), &(Mount::Save, part.clone()))?.is_none() {
                                made = done(
                                    storage.create_directory(&VfsPath::new(Mount::Save, &part)?),
                                )?;
                            }
                        }
                        Ok(made)
                    }
                    ("DeleteFolder", Some((true, _, name))) => {
                        remove_tree(storage.as_ref(), &name, 0)
                    }
                    ("DeleteFile", Some((false, _, name))) => {
                        done(storage.remove(&VfsPath::new(Mount::Save, &name)?))
                    }
                    _ => Ok(false),
                }
            })?;
            truth(*ok)
        }
        "GetFileList" | "GetFolderList" => {
            let folders = name == "GetFolderList";
            let at = places(desk, 0)?;
            let found = desk.work(move |_| {
                let mut names = std::collections::BTreeSet::new();
                let mut any = false;
                for place in &at {
                    let Some((true, _, folder)) = kind(storage.as_ref(), place)? else {
                        continue;
                    };
                    any = true;
                    for child in storage.list(place.0, &folder)? {
                        let path = if folder.is_empty() {
                            child.clone()
                        } else {
                            format!("{folder}/{child}")
                        };
                        let is_folder =
                            kind(storage.as_ref(), &(place.0, path))?.is_some_and(|k| k.0);
                        if !child.starts_with('.') && is_folder == folders {
                            names.insert(child);
                        }
                    }
                }
                Ok(any.then_some(names))
            })?;
            let Some(names) = found.as_ref() else {
                return truth(false);
            };
            let texts = names
                .iter()
                .filter_map(|n| desk.code_page().encode(n))
                .collect();
            desk.set_texts(1, texts)?;
            truth(true)
        }
        // Dates of files go into a structure whose fields are not known.
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn pack(bytes: &[u8]) -> Vec<u8> {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(bytes).unwrap();
        z.finish().unwrap()
    }
    #[test]
    fn archives_give_the_member_that_is_asked_for() {
        let (one, two) = (pack(b"first"), pack(b"second"));
        let mut index = Vec::new();
        for (name, at, n) in [("a", 0, one.len()), ("bb", one.len(), two.len())] {
            for v in [name.len()] {
                index.extend((v as u32).to_le_bytes());
            }
            index.extend(name.as_bytes());
            index.extend((at as u32).to_le_bytes());
            index.extend((n as u32).to_le_bytes());
        }
        let index = pack(&index);
        let mut file = b"R8HF".to_vec();
        file.extend([0; 20]);
        file.extend(b"MDLF");
        file.extend((index.len() as u32).to_le_bytes());
        file.extend(index);
        file.extend(b"MDCD");
        file.extend(((one.len() + two.len()) as u32).to_le_bytes());
        file.extend(one);
        file.extend(two);
        assert_eq!(archive_member(&file, b"bb").unwrap(), b"second");
        assert_eq!(archive_member(&file, b"a").unwrap(), b"first");
        assert!(archive_member(&file, b"c").is_none());
        assert!(archive_member(&file[..40], b"a").is_none());
    }
}
