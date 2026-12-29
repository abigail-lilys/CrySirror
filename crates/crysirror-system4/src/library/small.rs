//! Libraries of a few functions each.
use super::{Answer, Desk, Reader, Stop, inflate, int, nothing, truth, word};
use anyhow::Result;
use std::{collections::BTreeMap, sync::Arc};

#[derive(Default)]
pub(super) struct Small {
    menu: (i32, bool),
    system: BTreeMap<Vec<u8>, Stored>,
    acx: Option<Arc<Acx>>,
    replacements: BTreeMap<Vec<u8>, Vec<u8>>,
    wait: Option<(u32, u64)>,
    polls: u32,
    frame: u64,
    window: [Option<i32>; 7],
}
#[derive(Clone)]
enum Stored {
    Number(i32),
    Text(Vec<u8>),
}

/// A table whose columns are numbers or texts.
struct Acx {
    columns: Vec<bool>,
    lines: Vec<Vec<Stored>>,
}
impl Acx {
    fn read(file: &[u8]) -> Option<Self> {
        if file.get(..8)? != b"ACX\0\0\0\0\0" {
            return None;
        }
        let packed = file.get(16..)?.get(..word(file, 8)? as usize)?;
        let raw = inflate(packed, word(file, 12)? as usize)?;
        let mut r = Reader::new(&raw);
        let mut columns = Vec::new();
        for _ in 0..r.items(4)? {
            columns.push(r.int()? == 2);
        }
        let mut lines = Vec::new();
        for _ in 0..r.items(1)? {
            let mut line = Vec::with_capacity(columns.len());
            for text in &columns {
                line.push(if *text {
                    Stored::Text(r.text()?)
                } else {
                    Stored::Number(r.int()?)
                });
            }
            lines.push(line);
        }
        Some(Self { columns, lines })
    }
    fn cell(&self, line: i32, column: i32) -> Option<&Stored> {
        self.lines
            .get(usize::try_from(line).ok()?)?
            .get(usize::try_from(column).ok()?)
    }
    fn line_of(&self, key: i32) -> i32 {
        let found = self
            .lines
            .iter()
            .position(|l| matches!(l.first(), Some(Stored::Number(n)) if *n == key));
        found.map_or(-1, |n| n as i32)
    }
}
fn give(desk: &mut Desk<'_>, i: usize, value: Option<&Stored>) -> Result<bool> {
    match value {
        Some(Stored::Number(n)) => desk.set(i, *n)?,
        Some(Stored::Text(t)) => desk.set_text(i, t.clone())?,
        None => return Ok(false),
    }
    Ok(true)
}

impl Small {
    pub(super) fn call(&mut self, library: &[u8], name: &str, desk: &mut Desk<'_>) -> Answer {
        match (library, name) {
            // The argument is a pointer into the original program.
            (
                b"Timer" | b"MenuMsg" | b"Confirm" | b"Confirm3" | b"InputDevice" | b"PlayDemo"
                | b"Cursor",
                "Init",
            ) => int(0),
            (b"Timer", "Get") => int(desk.host.now_ms() as u32 as i32),
            (b"Timer", "Wait") => {
                let time = desk.int(0)?.max(0) as u64;
                self.pause(desk, time)?;
                nothing()
            }
            // Frames come no faster than this.
            (b"SACT2", "Sleep") => {
                let now = desk.host.now_ms();
                let rest = self.frame.saturating_add(12).saturating_sub(now);
                self.pause(desk, rest.min(12))?;
                self.frame = desk.host.now_ms();
                nothing()
            }
            (b"Timer", "GetDayTime") => self.day_time(desk),
            (b"MenuMsg", "SetState") => {
                self.menu.0 = desk.int(0)?;
                nothing()
            }
            (b"MenuMsg", "SetEnable") => {
                self.menu.1 = desk.flag(0)?;
                nothing()
            }
            (b"MenuMsg", "GetState") => int(self.menu.0),
            (b"MenuMsg", "GetEnable") => truth(self.menu.1),
            (b"SystemServiceEx", "GetOverlayPresent" | "GetOverlayActive") => int(0),
            (b"SystemServiceEx", "SetWaitVSync") | (b"StretchHelper", "SetInternalResolution") => {
                nothing()
            }
            (b"ValueEncryption", "Get") => int(desk.int(0)?),
            (b"ValueEncryption", "Set") => {
                let value = desk.int(0)?;
                desk.set(1, value)?;
                desk.set(2, value)?;
                nothing()
            }
            // Checks for the original medium. As with Confirm2, where there is
            // nothing the player can look at, play goes on.
            (b"Confirm", "ExistKeyFile") => int(1),
            (b"Confirm3", "Initialize" | "GetHDDVolumeNumber" | "GetRandom") => int(0),
            (b"Confirm3", "GetDrive") => int(5),
            (
                b"Confirm3",
                "File_Open" | "File_Create" | "File_SetPos" | "File_WriteInt" | "File_Close",
            ) => truth(true),
            (b"Confirm3", "File_ReadByte" | "File_ReadInt") => {
                desk.set(0, 0)?;
                truth(true)
            }
            (b"SystemService", _) => self.service(name, desk),
            (b"PixelRestore", "Init" | "Draw") => truth(false),
            (b"PixelRestore", "Set" | "Delete") | (b"Sound2ex", "PreloadSound") => nothing(),
            (b"Cursor", "Load") => int(1),
            (b"Cursor", "Set") => nothing(),
            (b"CommonSystemData", _) => self.common(name, desk),
            (b"ACXLoader" | b"ACXLoaderP2", _) => self.table(name, desk),
            (b"ReplaceText", _) => self.replace(name, desk),
            (b"InputDevice", _) => self.input(name, desk),
            _ => Ok(None),
        }
    }
    /// Lets time pass within a call. The end is set when the call first comes.
    fn pause(&mut self, desk: &mut Desk<'_>, time: u64) -> std::result::Result<(), Stop> {
        let now = desk.host.now_ms();
        let place = desk.machine.pc;
        let end = match self.wait {
            Some((at, end)) if at == place => end,
            _ => now.saturating_add(time),
        };
        self.wait = (now < end).then_some((place, end));
        if now < end { Err(Stop::Wait) } else { Ok(()) }
    }
    fn day_time(&mut self, desk: &mut Desk<'_>) -> Answer {
        let time = desk.civil_time()?;
        for (i, value) in time.into_iter().enumerate() {
            desk.set(i, value)?;
        }
        nothing()
    }

    /// The part of `SystemService` that is about the machine and the window.
    fn service(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            // Shape, scaling, waiting for the screen, keeping the place, going
            // down when inactive, two questions before leaving.
            "SetWindowSetting" => {
                let [which, value] = desk.ints(0)?;
                let slot = usize::try_from(which)
                    .ok()
                    .and_then(|i| self.window.get_mut(i));
                let known = slot.is_some();
                if let Some(slot) = slot {
                    *slot = Some(value);
                }
                truth(known)
            }
            "GetWindowSetting" => {
                const FIRST: [i32; 7] = [0, 0, 0, 0, 1, 1, 1];
                let which = usize::try_from(desk.int(0)?).unwrap_or(usize::MAX);
                let Some(first) = FIRST.get(which) else {
                    return truth(false);
                };
                desk.set(1, self.window[which].unwrap_or(*first))?;
                truth(true)
            }
            "InitMainWindowPosAndSize"
            | "UpdateView"
            | "SetUsePower2Texture"
            | "IsExistSystemMessage" => truth(false),
            "SetAntiAliasingMode" => truth(true),
            // What is written next to it goes to the save folder.
            "GetGameFolderPath" => {
                desk.set_text(0, b".".to_vec())?;
                nothing()
            }
            // Shown to the player only. The machine stays private.
            "GetCPUInfo" => {
                desk.set_text(0, Vec::new())?;
                desk.set(1, 0)?;
                desk.set(2, 0)?;
                desk.set_text(3, Vec::new())?;
                nothing()
            }
            "GetMemoryInfo" => {
                desk.set(0, 4096)?;
                desk.set(1, 1024)?;
                nothing()
            }
            "GetOSInfo" | "GetScreenInfo" => {
                desk.set_text(0, b"CrySirror".to_vec())?;
                nothing()
            }
            _ => Ok(None),
        }
    }

    /// Values one part of a game leaves for another. The original also keeps
    /// them in a file; as in the open source player they last until the end.
    fn common(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "SetFullPathSaveFileName" => nothing(),
            "LoadAtStartup" => truth(false),
            "SetDataInt" | "SetDataFloat" | "SetDataBool" => {
                self.system
                    .insert(desk.text(0)?, Stored::Number(desk.int(1)?));
                truth(true)
            }
            "SetDataString" => {
                self.system
                    .insert(desk.text(0)?, Stored::Text(desk.text(1)?));
                truth(true)
            }
            "GetDataInt" | "GetDataFloat" | "GetDataBool" | "GetDataString" => {
                let text = name == "GetDataString";
                let key = desk.text(0)?;
                let value = self
                    .system
                    .get(&key)
                    .filter(|v| matches!(v, Stored::Text(_)) == text);
                truth(give(desk, 1, value)?)
            }
            _ => Ok(None),
        }
    }

    fn table(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        if name == "Load" {
            let file = desk.unicode(0)?;
            let Some(bytes) = desk.asset_file(&file)? else {
                log::warn!("System4 ACXLoader: no file {file}");
                return truth(false);
            };
            let table = desk.work(move |_| Ok(Acx::read(&bytes).map(Arc::new)))?;
            self.acx = table.as_ref().clone();
            return truth(self.acx.is_some());
        }
        let Some(table) = self.acx.clone() else {
            return match name {
                "Release" | "GetError" => nothing(),
                "GetNumofLine" | "GetNumofColumn" => int(0),
                _ => truth(false),
            };
        };
        match name {
            "Release" => {
                self.acx = None;
                nothing()
            }
            "GetError" => nothing(),
            "GetNumofLine" => int(table.lines.len() as i32),
            "GetNumofColumn" => int(table.columns.len() as i32),
            "GetDataInt" | "GetDataString" | "GetDataIntByKey" | "GetDataStringByKey" => {
                let [mut line, column] = desk.ints(0)?;
                if name.ends_with("ByKey") {
                    line = table.line_of(line);
                }
                let text = name.contains("String");
                let value = table
                    .cell(line, column)
                    .filter(|v| matches!(v, Stored::Text(_)) == text);
                truth(give(desk, 2, value)?)
            }
            "GetDataStruct" => {
                let line = desk.int(0)?;
                let Some(values) = usize::try_from(line).ok().and_then(|l| table.lines.get(l))
                else {
                    return truth(false);
                };
                let slot = desk.page(1)?;
                for (i, value) in values.iter().enumerate() {
                    match value {
                        Stored::Number(n) => desk.machine.heap.set(slot, i as i32, *n)?,
                        Stored::Text(t) => {
                            let text = desk.machine.heap.get(slot, i as i32)?;
                            desk.machine.heap.set_string(text, Arc::new(t.clone()))?;
                        }
                    }
                }
                truth(true)
            }
            _ => Ok(None),
        }
    }

    /// Text replacement of an English version: the longest entry that begins at
    /// a place wins, and what was put in is not looked at again.
    fn replace(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "AddReplacement" => {
                let from = desk.text(0)?;
                if !from.is_empty() {
                    self.replacements.insert(from, desk.text(1)?);
                }
                nothing()
            }
            "ReplaceText" => {
                let text = desk.text(0)?;
                desk.set_text(0, replaced(&self.replacements, &text))?;
                nothing()
            }
            "ReplaceTextExact" => {
                let text = desk.text(0)?;
                if let Some((_, with)) = longest(&self.replacements, &text) {
                    desk.set_text(0, with.clone())?;
                }
                nothing()
            }
            "WordExists" => truth(self.replacements.contains_key(&desk.text(0)?)),
            _ => Ok(None),
        }
    }

    fn input(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        if name != "ClearKeyDownFlag" && name != "ClearWheelCount" {
            // Scripts ask in tight loops, without giving the player any time.
            self.polls += 1;
            if self.polls >= 30 {
                self.pause(desk, 10)?;
                self.polls = 0;
            }
        }
        match name {
            "ClearKeyDownFlag" => {
                desk.bridge.input.clear(false);
                nothing()
            }
            "IsKeyDown" => int(desk.bridge.input.key(desk.int(0)?)?),
            "GetCsrPos" => {
                let observation = desk.host.input_observation(desk.owner)?;
                crate::input::Input::validate_scope(observation, desk.owner)?;
                let (at, focused) = crate::input::Input::pointer(observation)?;
                desk.set(0, at[0])?;
                desk.set(1, at[1])?;
                int(focused)
            }
            // The player does not move the pointer for a script.
            "SetCsrPos" => int(1),
            "ClearWheelCount" => {
                desk.bridge.input.clear_wheel();
                nothing()
            }
            "GetWheelCountForward" => int(desk.bridge.input.wheel()[0]),
            "GetWheelCountBack" => int(desk.bridge.input.wheel()[1]),
            _ => Ok(None),
        }
    }
}
fn longest<'a>(table: &'a BTreeMap<Vec<u8>, Vec<u8>>, text: &[u8]) -> Option<(usize, &'a Vec<u8>)> {
    let most = table.keys().map(Vec::len).max()?.min(text.len());
    (1..=most)
        .rev()
        .find_map(|n| Some((n, table.get(&text[..n])?)))
}
fn replaced(table: &BTreeMap<Vec<u8>, Vec<u8>>, text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        match longest(table, &text[at..]) {
            Some((n, with)) => {
                out.extend(with);
                at += n;
            }
            None => {
                out.push(text[at]);
                at += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn tables_of_numbers_and_texts() {
        let mut raw = Vec::new();
        for v in [2, 0, 2, 2] {
            raw.extend(i32::to_le_bytes(v));
        }
        for (n, t) in [(5, "five"), (9, "nine")] {
            raw.extend(i32::to_le_bytes(n));
            raw.extend(t.as_bytes());
            raw.push(0);
        }
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(&raw).unwrap();
        let packed = z.finish().unwrap();
        let mut file = b"ACX\0\0\0\0\0".to_vec();
        file.extend((packed.len() as u32).to_le_bytes());
        file.extend((raw.len() as u32).to_le_bytes());
        file.extend(packed);
        let table = Acx::read(&file).unwrap();
        assert_eq!(table.line_of(9), 1);
        assert!(matches!(table.cell(1, 1), Some(Stored::Text(t)) if t == b"nine"));
        assert!(table.cell(2, 0).is_none() && table.cell(-1, 0).is_none());
        assert!(Acx::read(&file[..20]).is_none());
    }
    #[test]
    fn the_longest_entry_is_replaced_once() {
        let table = [("a", "b"), ("ab", "a"), ("x", "")].map(|(k, v)| (k.into(), v.into()));
        let table = BTreeMap::from(table);
        assert_eq!(replaced(&table, b"abaxb"), b"abb");
        assert_eq!(replaced(&BTreeMap::new(), b"ab"), b"ab");
    }
}
