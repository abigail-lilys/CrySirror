//! `PassRegister`: sets of numbers and texts in small files, used for what a
//! player has seen.
use super::{Answer, Desk, Reader, inflate, truth, word};
use anyhow::Result;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
};

#[derive(Clone, Default, Debug, PartialEq)]
struct Register {
    file: Vec<u8>,
    numbers: BTreeSet<i32>,
    texts: BTreeSet<Vec<u8>>,
}
impl Register {
    fn read(file: &[u8]) -> Option<Self> {
        if file.first() == Some(&b'{') {
            // Earlier versions of the open source player wrote JSON.
            let value: serde_json::Value = serde_json::from_slice(file).ok()?;
            let numbers = value["integers"]
                .as_array()?
                .iter()
                .map(|v| v.as_i64().map(|v| v as i32));
            let texts = value["strings"]
                .as_array()?
                .iter()
                .map(|v| Some(v.as_str()?.as_bytes().to_vec()));
            return Some(Self {
                file: Vec::new(),
                numbers: numbers.collect::<Option<_>>()?,
                texts: texts.collect::<Option<_>>()?,
            });
        }
        if file.get(..8) != Some(b"PSR\0\0\0\0\0") {
            return None;
        }
        let raw = inflate(file.get(16..)?, word(file, 8)? as usize)?;
        let mut r = Reader::new(&raw);
        let mut out = Self::default();
        for _ in 0..r.items(4)? {
            out.numbers.insert(r.int()?);
        }
        for _ in 0..r.items(1)? {
            out.texts.insert(r.text()?);
        }
        Some(out)
    }
    fn write(&self) -> Result<Vec<u8>> {
        let mut raw = (self.numbers.len() as u32).to_le_bytes().to_vec();
        for n in &self.numbers {
            raw.extend(n.to_le_bytes());
        }
        raw.extend((self.texts.len() as u32).to_le_bytes());
        for t in &self.texts {
            raw.extend(t);
            raw.push(0);
        }
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        z.write_all(&raw)?;
        let packed = z.finish()?;
        let mut out = b"PSR\0\0\0\0\0".to_vec();
        out.extend((raw.len() as u32).to_le_bytes());
        out.extend((packed.len() as u32).to_le_bytes());
        out.extend(packed);
        Ok(out)
    }
}

#[derive(Default)]
pub(super) struct Registers(BTreeMap<i32, Register>);
impl Registers {
    pub(super) fn call(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        if !matches!(
            name,
            "SetFileName"
                | "RegistNumber"
                | "RegistText"
                | "UnregistNumber"
                | "UnregistText"
                | "UnregistAll"
                | "ExistNumber"
                | "ExistText"
        ) {
            return Ok(None);
        }
        let handle = desk.int(0)?;
        if handle < 0 {
            return truth(false);
        }
        if name == "SetFileName" {
            let name = desk.text(1)?;
            // The name is relative to the save folder.
            let mut file = desk
                .code_page()
                .encode(desk.files.folder())
                .unwrap_or_default();
            file.push(b'/');
            file.extend(&name);
            let mut register = match desk.named_file(&file)? {
                Some(bytes) => Register::read(&bytes).unwrap_or_else(|| {
                    log::warn!(
                        "System4 PassRegister: register {handle} is damaged and starts empty"
                    );
                    Register::default()
                }),
                None => Register::default(),
            };
            register.file = file;
            self.0.insert(handle, register);
            return truth(true);
        }
        let Some(register) = self.0.get_mut(&handle) else {
            return truth(false);
        };
        let mut next = register.clone();
        match name {
            "ExistNumber" => return truth(register.numbers.contains(&desk.int(1)?)),
            "ExistText" => return truth(register.texts.contains(&desk.text(1)?)),
            "RegistNumber" => drop(next.numbers.insert(desk.int(1)?)),
            "RegistText" => drop(next.texts.insert(desk.text(1)?)),
            "UnregistNumber" => drop(next.numbers.remove(&desk.int(1)?)),
            "UnregistText" => drop(next.texts.remove(&desk.text(1)?)),
            _ => {
                next.numbers.clear();
                next.texts.clear();
            }
        }
        if next != *register {
            if !desk.write_file(&next.file, next.write()?)? {
                log::warn!("System4 PassRegister: register {handle} could not be written");
            }
            *register = next;
        }
        truth(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_survive_their_file() {
        let mut one = Register::default();
        one.numbers.extend([5, -1, 3]);
        one.texts.extend([b"b".to_vec(), b"a".to_vec()]);
        let file = one.write().unwrap();
        assert_eq!(Register::read(&file).unwrap(), one);
        assert!(Register::read(&file[..20]).is_none());
        assert!(Register::read(b"none").is_none());
    }
}
