// SPDX-License-Identifier: MPL-2.0
//! Bounded data-only codecs for ICO/CUR, PE icon directories and VERSIONINFO.
//! No loading of executable modules or host file access.
use anyhow::{Context, Result, ensure};
const LIMIT: usize = 32 * 1024 * 1024;
fn word(b: &[u8], i: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(
        b.get(i..i + 2).context("truncated word")?.try_into()?,
    ))
}
fn dword(b: &[u8], i: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        b.get(i..i + 4).context("truncated dword")?.try_into()?,
    ))
}
#[derive(Default, Clone)]
pub struct IconDirectory {
    cursor: bool,
    entries: Vec<Entry>,
}
#[derive(Clone)]
struct Entry {
    header: [u8; 8],
    size: u32,
    id: i32,
    data: Vec<u8>,
}
impl IconDirectory {
    pub fn parse(bytes: &[u8], group: bool) -> Result<Self> {
        ensure!(
            word(bytes, 0)? == 0 && matches!(word(bytes, 2)?, 1 | 2),
            "icon header"
        );
        let n = word(bytes, 4)? as usize;
        let stride = if group { 14 } else { 16 };
        let base = 6 + n * stride;
        ensure!(
            (1..=4096).contains(&n) && bytes.len() >= base,
            "icon directory"
        );
        let mut result = Self {
            cursor: word(bytes, 2)? == 2,
            entries: Vec::with_capacity(n),
        };
        let mut total = 0;
        for row in bytes[6..base].chunks_exact(stride) {
            let size = dword(row, 8)?;
            let (id, data) = if group {
                (word(row, 12)? as i32, vec![])
            } else {
                let start = dword(row, 12)? as usize;
                ensure!(
                    start >= base && (size as usize) <= LIMIT - total,
                    "icon payload budget"
                );
                total += size as usize;
                (
                    -1,
                    bytes
                        .get(start..start.checked_add(size as usize).context("offset")?)
                        .context("icon payload")?
                        .to_vec(),
                )
            };
            result.entries.push(Entry {
                header: row[..8].try_into()?,
                size,
                id,
                data,
            });
        }
        Ok(result)
    }
    pub fn count(&self) -> usize {
        self.entries.len()
    }
    pub fn data_len(&self) -> usize {
        self.entries.iter().map(|e| e.data.len()).sum()
    }
    pub fn is_cursor(&self) -> bool {
        self.cursor
    }
    pub fn set_cursor(&mut self, cursor: bool) {
        if cursor != self.cursor {
            self.cursor = cursor;
            for e in &mut self.entries {
                e.header[4..].fill(0);
            }
        }
    }
    pub fn hotspot(&self, i: usize) -> Option<[u16; 2]> {
        if !self.cursor {
            return None;
        }
        let h = &self.entries.get(i)?.header;
        Some([word(h, 4).ok()?, word(h, 6).ok()?])
    }
    pub fn set_hotspot(&mut self, i: usize, x: u16, y: u16) -> bool {
        if i >= self.count() {
            return false;
        }
        self.set_cursor(true);
        let e = &mut self.entries[i];
        e.header[4..6].copy_from_slice(&x.to_le_bytes());
        e.header[6..].copy_from_slice(&y.to_le_bytes());
        true
    }
    pub fn id(&self, i: usize) -> Option<i32> {
        Some(self.entries.get(i)?.id)
    }
    pub fn set_id(&mut self, i: usize, id: i32) -> bool {
        let Some(e) = self.entries.get_mut(i) else {
            return false;
        };
        e.id = id;
        true
    }
    pub fn image(&self, i: usize) -> Option<&[u8]> {
        Some(&self.entries.get(i)?.data)
    }
    pub fn set_image(&mut self, i: usize, data: Vec<u8>) -> Result<bool> {
        let Some(old) = self.image(i) else {
            return Ok(false);
        };
        ensure!(
            data.len() <= LIMIT - (self.data_len() - old.len()),
            "icon byte limit"
        );
        self.entries[i].size = data.len() as u32;
        self.entries[i].data = data;
        Ok(true)
    }
    /// Group resources reference separate images. Extraction yields slots
    /// with IDs for callers to fill from RT_ICON/RT_CURSOR.
    pub fn directory_only(&self, group: bool) -> Self {
        Self {
            cursor: self.cursor,
            entries: self
                .entries
                .iter()
                .map(|e| Entry {
                    header: if group {
                        e.group_header(self.cursor)
                    } else {
                        e.header
                    },
                    size: if group { e.size } else { 0 },
                    id: i32::from(e.id as u16),
                    data: vec![],
                })
                .collect(),
        }
    }
    pub fn encode(&self, group: bool) -> Vec<u8> {
        let mut b = vec![0, 0, if self.cursor { 2 } else { 1 }, 0];
        b.extend((self.count() as u16).to_le_bytes());
        let mut offset = 6 + self.count() * 16;
        for e in &self.entries {
            if group {
                b.extend(e.group_header(self.cursor));
                b.extend(e.size.to_le_bytes());
                b.extend((e.id as u16).to_le_bytes());
            } else {
                b.extend(e.header);
                b.extend((e.data.len() as u32).to_le_bytes());
                b.extend((offset as u32).to_le_bytes());
                offset += e.data.len();
            }
        }
        if !group {
            for e in &self.entries {
                b.extend(&e.data);
            }
        }
        b
    }
}
impl Entry {
    fn group_header(&self, cursor: bool) -> [u8; 8] {
        let mut h = self.header;
        let b = &self.data;
        let (w, height, planes, bits) =
            if b.len() >= 26 && b.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
                h[..4].fill(0);
                (
                    u32::from_be_bytes(b[16..20].try_into().unwrap()),
                    u32::from_be_bytes(b[20..24].try_into().unwrap()),
                    1,
                    if b[25] & 4 != 0 {
                        32
                    } else if b[25] & 2 != 0 {
                        24
                    } else {
                        u16::from(b[24])
                    },
                )
            } else if b.len() >= 12 && dword(b, 0).ok() == Some(12) {
                (
                    word(b, 4).unwrap() as u32,
                    word(b, 6).unwrap() as u32,
                    word(b, 8).unwrap(),
                    word(b, 10).unwrap(),
                )
            } else if b.len() >= 40 && dword(b, 0).is_ok_and(|n| n >= 40) {
                (
                    dword(b, 4).unwrap(),
                    dword(b, 8).unwrap(),
                    word(b, 12).unwrap(),
                    word(b, 14).unwrap(),
                )
            } else {
                return h;
            };
        if w < 256 && height < 256 {
            h[0] = w as u8;
            h[1] = height as u8;
        }
        if !cursor {
            h[4..6].copy_from_slice(&planes.to_le_bytes());
            h[6..].copy_from_slice(&bits.to_le_bytes());
        }
        h
    }
}

#[derive(Clone)]
struct Block {
    key: String,
    text: bool,
    value: Vec<u8>,
    children: Vec<Block>,
}
fn wide(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}
impl Block {
    fn new(key: &str, text: bool, value: Vec<u8>) -> Self {
        Self {
            key: key.into(),
            text,
            value,
            children: vec![],
        }
    }
    fn read(b: &[u8], depth: u8) -> Result<Self> {
        ensure!(
            depth <= 4 && word(b, 0)? as usize == b.len(),
            "version block size"
        );
        let text = match word(b, 4)? {
            0 => false,
            1 => true,
            _ => anyhow::bail!("version type"),
        };
        let len = word(b, 2)? as usize * if text { 2 } else { 1 };
        let mut p = 6;
        let mut key = vec![];
        loop {
            let c = word(b, p)?;
            p += 2;
            if c == 0 {
                break;
            }
            key.push(c);
        }
        let mut result = Self::new(&String::from_utf16(&key)?, text, vec![]);
        p = p.next_multiple_of(4);
        if len > 0 {
            result.value = b.get(p..p + len).context("version value")?.to_vec();
            p += len;
        }
        p = p.next_multiple_of(4);
        while p < b.len() {
            let n = word(b, p)? as usize;
            ensure!(n >= 8, "empty version block");
            result.children.push(Self::read(
                b.get(p..p + n).context("version child")?,
                depth + 1,
            )?);
            p = (p + n).next_multiple_of(4);
        }
        Ok(result)
    }
    fn write(&self, b: &mut Vec<u8>) -> Result<()> {
        b.resize(b.len().next_multiple_of(4), 0);
        let start = b.len();
        b.extend([0, 0]);
        b.extend(u16::try_from(self.value.len() / if self.text { 2 } else { 1 })?.to_le_bytes());
        b.extend((self.text as u16).to_le_bytes());
        b.extend(wide(&self.key));
        b.resize(b.len().next_multiple_of(4), 0);
        b.extend(&self.value);
        for child in &self.children {
            child.write(b)?;
        }
        let len = u16::try_from(b.len() - start)?;
        b[start..start + 2].copy_from_slice(&len.to_le_bytes());
        Ok(())
    }
    fn find(&mut self, key: &str) -> Option<&mut Self> {
        self.children
            .iter_mut()
            .find(|v| v.key.eq_ignore_ascii_case(key))
    }
}
#[derive(Clone)]
pub struct VersionInfo(Block);
impl VersionInfo {
    pub fn new(lang: u32) -> Self {
        let mut root = Block::new("VS_VERSION_INFO", false, vec![0; 52]);
        for (i, n) in [(0, 0xfeef04bdu32), (6, 63), (7, 16), (8, 0x40004)] {
            root.value[i * 4..i * 4 + 4].copy_from_slice(&n.to_le_bytes());
        }
        let mut strings = Block::new("StringFileInfo", true, vec![]);
        strings
            .children
            .push(Block::new(&format!("{lang:08x}"), true, vec![]));
        let mut vars = Block::new("VarFileInfo", true, vec![]);
        vars.children.push(Block::new(
            "Translation",
            false,
            lang.rotate_left(16).to_le_bytes().to_vec(),
        ));
        root.children = vec![strings, vars];
        Self(root)
    }
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let root = Block::read(bytes, 0)?;
        ensure!(
            root.key == "VS_VERSION_INFO" && !root.text && root.value.len() == 52,
            "fixed version record"
        );
        Ok(Self(root))
    }
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut b = vec![];
        self.0.write(&mut b)?;
        Ok(b)
    }
    pub fn languages(&self) -> Vec<u32> {
        self.0
            .children
            .iter()
            .find(|v| v.key == "VarFileInfo")
            .and_then(|v| v.children.iter().find(|v| v.key == "Translation"))
            .map(|v| {
                v.value
                    .chunks_exact(4)
                    .map(|w| u32::from_le_bytes(w.try_into().unwrap()).rotate_left(16))
                    .collect()
            })
            .unwrap_or_default()
    }
    pub fn change_language(&mut self, from: Option<u32>, to: Option<u32>) -> bool {
        if self
            .0
            .find("VarFileInfo")
            .and_then(|v| v.find("Translation"))
            .is_none()
        {
            return false;
        }
        let mut langs = self.languages();
        if from.is_some_and(|v| !langs.contains(&v))
            || to.is_some_and(|v| langs.contains(&v))
            || (from.is_none() && to.is_none())
        {
            return false;
        }
        let Some(strings) = self.0.find("StringFileInfo") else {
            return false;
        };
        let mut item = if let Some(id) = from {
            let Some(s) = strings.find(&format!("{id:08x}")) else {
                return false;
            };
            s.clone()
        } else {
            Block::new("", true, vec![])
        };
        if let Some(id) = to {
            item.key = format!("{id:08x}");
            if strings.find(&item.key).is_some() {
                return false;
            }
            strings.children.push(item);
            langs.push(id);
        } else {
            strings.children.retain(|s| s.key != item.key);
            langs.retain(|x| Some(*x) != from);
        }
        let Some(var) = self
            .0
            .find("VarFileInfo")
            .and_then(|v| v.find("Translation"))
        else {
            return false;
        };
        var.value = langs
            .into_iter()
            .flat_map(|x| x.rotate_left(16).to_le_bytes())
            .collect();
        if from.is_none() {
            self.0.value[24] |= 16;
            self.0.value[28] |= 16;
        }
        true
    }
    pub fn change_string(&mut self, key: &str, val: &str, lang: u32) -> bool {
        if key.contains('\0') || val.contains('\0') || key.len() + val.len() > 65535 {
            return false;
        }
        let Some(t) = self
            .0
            .find("StringFileInfo")
            .and_then(|s| s.find(&format!("{lang:08x}")))
        else {
            return false;
        };
        if let Some(v) = t.find(key) {
            v.value = wide(val);
        } else {
            t.children.push(Block::new(key, true, wide(val)));
        }
        true
    }
    pub fn change_info(&mut self, key: &str, val: u64) -> bool {
        let (i, pair) = match key {
            "Signature" => (0, false),
            "StrucVersion" => (1, false),
            "FileVersion" => (2, true),
            "ProductVersion" => (4, true),
            "FileFlagsMask" => (6, false),
            "FileFlags" => (7, false),
            "FileOS" => (8, false),
            "FileType" => (9, false),
            "FileSubtype" => (10, false),
            "FileDate" => (11, true),
            _ => return false,
        };
        let dst = &mut self.0.value[4 * i..];
        if pair {
            dst[..8].copy_from_slice(&val.rotate_left(32).to_le_bytes())
        } else {
            dst[..4].copy_from_slice(&(val as u32).to_le_bytes())
        }
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_translation_round_trip() {
        let mut v = VersionInfo::new(0x41104b0);
        assert!(v.change_string("ProductName", "テスト", 0x41104b0));
        assert!(v.change_info("FileVersion", 0x1000200030004));
        assert!(v.change_language(Some(0x41104b0), Some(0x40904b0)));
        let data = v.encode().unwrap();
        assert_eq!(&data[48..56], &[2, 0, 1, 0, 4, 0, 3, 0]);
        let mut loaded = VersionInfo::parse(&data).unwrap();
        assert_eq!(loaded.languages(), [0x41104b0, 0x40904b0]);
        assert!(loaded.change_language(Some(0x41104b0), None));
        assert_eq!(loaded.languages(), [0x40904b0]);
        assert!(VersionInfo::parse(&data[..data.len() - 1]).is_err());
    }
    #[test]
    fn group_does_not_embed_payload() {
        let ico = [
            0, 0, 1, 0, 1, 0, 16, 16, 0, 0, 1, 0, 32, 0, 1, 0, 0, 0, 22, 0, 0, 0, 99,
        ];
        let mut icon = IconDirectory::parse(&ico, false).unwrap();
        assert_eq!(icon.encode(false), ico);
        icon.set_id(0, 7);
        icon.set_hotspot(0, 9, 4);
        let g = IconDirectory::parse(&icon.encode(true), true)
            .unwrap()
            .directory_only(false);
        assert_eq!(g.id(0), Some(7));
        assert_eq!(g.hotspot(0), Some([9, 4]));
        assert_eq!(g.data_len(), 0);
        assert!(IconDirectory::parse(&ico[..22], false).is_err());
    }
}
