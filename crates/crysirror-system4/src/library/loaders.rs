//! Containers of a single game: `MADLoader` (strips of animation frames),
//! `ChrLoader` (characters) and `MapLoader` (battle maps).
use super::{Answer, Canvas, Desk, Outcome, Reader, canvas::Mode, int, nothing, read, truth, word};
use crate::native_audio::Loose;
use crysirror_core::path::{Mount, VfsPath};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq)]
struct MadHeader {
    size: [i32; 2],
    time: i32,
    frames: i32,
    method: i32,
    looped: i32,
    keep_last: i32,
}
impl MadHeader {
    const LENGTH: usize = 48;
    fn read(file: &[u8]) -> Option<Self> {
        if file.get(..4)? != b"MAD\0" || file.len() < Self::LENGTH {
            return None;
        }
        let at = |n| word(file, n).map(|v| v as i32);
        Some(Self {
            size: [at(12)?, at(16)?],
            time: at(20)?,
            frames: at(24)?,
            method: at(28)?,
            looped: at(32)?,
            keep_last: at(44)?,
        })
    }
}
/// The encoded pictures behind the header.
fn mad_frames(file: &[u8], count: i32) -> Option<Vec<Vec<u8>>> {
    let mut r = Reader {
        bytes: file,
        at: MadHeader::LENGTH,
    };
    (0..count)
        .map(|_| {
            let size = usize::try_from(r.int()?).ok()?;
            Some(r.take(size)?.to_vec())
        })
        .collect()
}
struct Mad {
    header: MadHeader,
    frames: Vec<Canvas>,
}

#[derive(Default)]
pub(super) struct Loaders {
    mads: Vec<Option<Mad>>,
    characters: BTreeMap<i32, File>,
    map: File,
}
/// A file, or nothing where there is none.
pub(super) type File = Arc<Option<Vec<u8>>>;
/// Reads a file whose bytes after the first four are encrypted.
pub(super) fn encrypted(
    desk: &mut Desk<'_>,
    kept: Option<File>,
    name: String,
    magic: &'static [u8],
) -> Outcome<File> {
    let storage = desk.host.storage(desk.owner)?;
    let path = VfsPath::new(Mount::Asset, &name)?;
    desk.work_once(kept, move |_| {
        let Some(file) = read(storage.as_ref(), &path)? else {
            return Ok(None);
        };
        if !file.starts_with(magic) {
            log::warn!("System4: {name} is not of the kind that was expected");
            return Ok(None);
        }
        let mut file = file.to_vec();
        crysirror_resource::legacy_stream::mt19937_1998_xor(&mut file[4..], 12753);
        Ok(Some(file))
    })
}
/// The part of a file that two of its words describe.
pub(super) fn part(file: &[u8], offset: usize, length: usize) -> Option<&[u8]> {
    let (at, length) = (word(file, offset)? as usize, word(file, length)? as usize);
    file.get(at..at.checked_add(length)?)
}
fn string(file: &[u8], at: usize) -> Option<Vec<u8>> {
    Reader {
        bytes: file,
        at: (at < file.len()).then_some(at)?,
    }
    .text()
}

impl Loaders {
    pub(super) fn mad(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        if name == "Delete" {
            self.mads.clear();
            return nothing();
        }
        if let Some(question) = name.strip_suffix("FromFile") {
            let file = desk.unicode(0)?;
            let header = desk.asset_file(&file)?.and_then(|f| MadHeader::read(&f));
            return mad_question(question, header, desk);
        }
        if name == "Open" {
            let file = desk.unicode(0)?;
            let Some(bytes) = desk.asset_file(&file)? else {
                return int(-1);
            };
            let Some((header, images)) =
                MadHeader::read(&bytes).and_then(|h| Some((h, mad_frames(&bytes, h.frames)?)))
            else {
                log::warn!("System4 MADLoader: {file} is damaged");
                return int(-1);
            };
            let mut frames = Vec::with_capacity(images.len());
            for image in images {
                let Some(frame) = desk.decode(&image)? else {
                    return int(-1);
                };
                frames.push(frame);
            }
            let at = self
                .mads
                .iter()
                .position(Option::is_none)
                .unwrap_or_else(|| {
                    self.mads.push(None);
                    self.mads.len() - 1
                });
            self.mads[at] = Some(Mad { header, frames });
            return int(at as i32);
        }
        let handle = desk.int(0)?;
        let mad = usize::try_from(handle)
            .ok()
            .and_then(|h| self.mads.get(h))
            .and_then(Option::as_ref);
        match name {
            "Close" => {
                if mad.is_some() {
                    self.mads[handle as usize] = None;
                }
                nothing()
            }
            "IsLoading" => truth(false),
            "GetLoadNumof" => int(mad.map_or(0, |m| m.header.frames)),
            "Copy" | "CopyReverseLR" | "CopyGrayscale" | "CopyGrayscaleReverseLR" => {
                let [_, number, index] = desk.ints(0)?;
                let frame = mad.and_then(|m| m.frames.get(usize::try_from(index).ok()?));
                let (Some(frame), Some(mut canvas)) = (frame, desk.sprite(number)?) else {
                    return truth(false);
                };
                let mode = if name.contains("Gray") {
                    Mode::Gray { alpha: true }
                } else {
                    Mode::Both
                };
                canvas.copy_turned(
                    [0, 0],
                    frame,
                    frame.bounds(),
                    [name.ends_with("LR"), false],
                    mode,
                );
                desk.set_sprite(number, canvas)?;
                truth(true)
            }
            _ => mad_question(name, mad.map(|m| m.header), desk),
        }
    }

    pub(super) fn character(&mut self, desk: &mut Desk<'_>, id: i32) -> Outcome<File> {
        let kept = self.characters.get(&id).cloned();
        let found = encrypted(desk, kept, format!("CHR/{id}.chr"), b"CHR\0")?;
        self.characters.insert(id, found.clone());
        Ok(found)
    }
    pub(super) fn chr(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        let (id, extra) = match name {
            "Init" => return truth(true),
            "LoadCG" => (desk.int(3)?, desk.int(4)?),
            "LoadWavFile" => (desk.int(1)?, 0),
            "LoadSentence" | "GetStatus" => (desk.int(0)?, desk.int(1)?),
            "GetName" | "IsExist" => (desk.int(0)?, 0),
            _ => return Ok(None),
        };
        let file = self.character(desk, id)?;
        let Some(file) = file.as_deref() else {
            return truth(false);
        };
        let enemy = file.get(4..8) == Some(b"Enmy");
        let info = word(file, 8).unwrap_or(u32::MAX) as usize;
        match name {
            "IsExist" => truth(true),
            "GetName" => {
                let Some(text) = info
                    .checked_add(if enemy { 88 } else { 120 })
                    .and_then(|at| string(file, at))
                else {
                    return truth(false);
                };
                desk.set_text(1, text)?;
                truth(true)
            }
            "LoadSentence" => {
                let Some(text) = sentence(file, extra) else {
                    return truth(false);
                };
                desk.set_text(2, text)?;
                truth(true)
            }
            "GetStatus" => character_question(name, file, desk),
            "LoadCG" => {
                let number = desk.int(0)?;
                // Unit, attack, damage, face.
                let index = match (extra, enemy) {
                    (0..=2, true) => extra,
                    (0..=2, false) => extra + 1,
                    (3, false) => 0,
                    _ => return truth(false),
                } as usize;
                let sizes = if enemy { 24 } else { 28 };
                let Some(image) = part(file, 12 + index * 4, sizes + index * 4) else {
                    return truth(false);
                };
                let Some(canvas) = desk.decode(image)? else {
                    return truth(false);
                };
                desk.set_picture(number, canvas)?;
                truth(true)
            }
            // The voice of a character is a sound inside its file.
            _ => {
                let (from, size) = if enemy { (36, 40) } else { (44, 48) };
                let Some(voice) = part(file, from, size) else {
                    return truth(false);
                };
                let voice = Loose {
                    bytes: voice.into(),
                    group: 1,
                    times: 1,
                    range: None,
                };
                truth(desk.loose_sound(desk.int(0)?, voice)? != 0)
            }
        }
    }

    pub(super) fn map(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        const WIDTH: i32 = 20;
        const HEIGHT: i32 = 9;
        match name {
            "Load" | "IsExist" => {
                let file = format!("Map/{:04}.map", desk.int(0)?);
                if name == "IsExist" {
                    return truth(desk.asset_file(&file)?.is_some());
                }
                self.map = encrypted(desk, None, file, b"MAP\0")?;
                return truth(self.map.is_some());
            }
            "Release" => {
                self.map = File::default();
                return nothing();
            }
            _ => {}
        }
        let empty = Vec::new();
        let map = self.map.as_ref().as_ref().unwrap_or(&empty);
        match name {
            "LoadCG" | "LoadUnitBackCG" => {
                let number = desk.int(0)?;
                let at = if name == "LoadCG" { 8 } else { 16 };
                let Some(image) = part(map, at, at + 4) else {
                    return truth(false);
                };
                let Some(canvas) = desk.decode(image)? else {
                    return truth(false);
                };
                desk.set_picture(number, canvas)?;
                truth(true)
            }
            "IsMove" => {
                let [x, y] = desk.ints(0)?;
                let inside = (0..WIDTH).contains(&x) && (0..HEIGHT).contains(&y);
                let field = part(map, 24, 28)
                    .filter(|_| inside)
                    .and_then(|t| t.get((y * WIDTH + x) as usize));
                truth(field.is_some_and(|v| *v != 0))
            }
            "GetFigure" => {
                let wanted: [i32; 2] = desk.ints(0)?;
                let figures = part(map, 32, 36).unwrap_or(&[]);
                let found = figures
                    .chunks_exact(12)
                    .find(|f| [0, 4].map(|n| word(f, n).unwrap_or(0) as i32) == wanted);
                int(found.and_then(|f| word(f, 8)).unwrap_or(0) as i32)
            }
            "GetLevel" => int(word(map, 40).map_or(-1, |v| v as i32)),
            "GetTurn" => int(word(map, 44).map_or(-1, |v| v as i32)),
            _ => Ok(None),
        }
    }
}
/// What the scripts of both games ask of a character's file.
pub(super) fn character_question(name: &str, file: &[u8], desk: &Desk<'_>) -> Answer {
    let enemy = file.get(4..8) == Some(b"Enmy");
    let info = word(file, 8).unwrap_or(u32::MAX) as usize;
    let index = if name == "GetName" { 0 } else { desk.int(1)? };
    match name {
        "GetName" => {
            let at = info.checked_add(if enemy { 88 } else { 120 });
            super::text(at.and_then(|at| string(file, at)).unwrap_or_default())
        }
        "GetMsg" => super::text(sentence(file, index).unwrap_or_default()),
        "GetStatus" => {
            // Where each kind of status stands in the two kinds of files.
            const OWN: [i32; 26] = [
                6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 23, 24, 21, 22, -1, -1, 25,
                26, 27, 28, 29,
            ];
            const ENEMY: [i32; 26] = [
                5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, -1, -1, -1, -1, -1, -1, -1, -1, -1, 17,
                18, 19, 20, 21,
            ];
            let table = if enemy { ENEMY } else { OWN };
            let index = usize::try_from(index)
                .ok()
                .and_then(|i| table.get(i))
                .filter(|i| **i >= 0);
            let value = index.and_then(|i| word(file, info.checked_add(*i as usize * 4)?));
            int(value.unwrap_or(0) as i32)
        }
        _ => Ok(None),
    }
}
/// One of the 48 things a character of the player's own says.
fn sentence(file: &[u8], index: i32) -> Option<Vec<u8>> {
    let own = file.get(4..8) != Some(b"Enmy");
    let at = usize::try_from(index).ok().filter(|i| own && *i < 48)?;
    let at = word(file, 52 + at * 4).filter(|at| *at != 0)?;
    string(file, at as usize)
}
fn mad_question(name: &str, header: Option<MadHeader>, desk: &mut Desk<'_>) -> Answer {
    match name {
        "GetSize" => {
            if let Some(h) = header {
                desk.set(1, h.size[0])?;
                desk.set(2, h.size[1])?;
            }
            truth(header.is_some())
        }
        "GetNumof" => int(header.map_or(-1, |h| h.frames)),
        "GetTotalTime" => int(header.map_or(-1, |h| h.time)),
        "GetDrawMethod" => int(header.map_or(-1, |h| h.method)),
        "IsLoop" => truth(header.is_some_and(|h| h.looped == 1)),
        "IsKeepLastFrame" => truth(header.is_some_and(|h| h.keep_last == 1)),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strip_of_frames() {
        let mut file = b"MAD\0".to_vec();
        file.extend([0; 8]);
        for v in [32u32, 16, 900, 2, 1, 1, 0, 0, 1] {
            file.extend(v.to_le_bytes());
        }
        for frame in [&b"one"[..], b"three"] {
            file.extend((frame.len() as u32).to_le_bytes());
            file.extend(frame);
        }
        let header = MadHeader::read(&file).unwrap();
        assert_eq!(
            header,
            MadHeader {
                size: [32, 16],
                time: 900,
                frames: 2,
                method: 1,
                looped: 1,
                keep_last: 1
            }
        );
        assert_eq!(
            mad_frames(&file, 2).unwrap(),
            [b"one".to_vec(), b"three".to_vec()]
        );
        assert!(mad_frames(&file[..file.len() - 1], 2).is_none());
        assert!(MadHeader::read(&file[..40]).is_none());
    }
    #[test]
    fn parts_outside_a_file_are_not_read() {
        let mut file = vec![0; 16];
        file[0] = 8;
        file[4] = 4;
        assert_eq!(part(&file, 0, 4), Some(&[0u8; 4][..]));
        file[4] = 9;
        assert!(part(&file, 0, 4).is_none());
        assert!(string(&file, 99).is_none());
    }
}
