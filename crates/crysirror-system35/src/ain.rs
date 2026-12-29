//! The symbol file of System 3.9: modules, function addresses and messages.

use crate::script::{le16, le32};

pub(crate) struct Function {
    pub name: String,
    pub args: Vec<u32>,
}

pub(crate) struct Module {
    pub name: String,
    pub functions: Vec<Function>,
}

pub(crate) struct Address {
    pub name: Vec<u8>,
    pub page: u16,
    pub index: u32,
}

#[derive(Default)]
pub(crate) struct Ain {
    pub present: bool,
    pub modules: Vec<Module>,
    pub functions: Vec<Address>,
    pub variables: usize,
    data: Vec<u8>,
    /// Start and end of every message.
    messages: Vec<(u32, u32)>,
}

struct Reader<'a>(&'a [u8], usize);

impl<'a> Reader<'a> {
    fn dword(&mut self) -> Result<u32, String> {
        let v = self
            .0
            .get(self.1..self.1 + 4)
            .ok_or("the symbol file is cut short")?;
        self.1 += 4;
        Ok(u32::from_le_bytes([v[0], v[1], v[2], v[3]]))
    }
    fn count(&mut self) -> Result<usize, String> {
        let n = self.dword()? as usize;
        if n > self.0.len() {
            Err("the symbol file has an impossible count".into())
        } else {
            Ok(n)
        }
    }
    fn range(&mut self) -> Result<(usize, usize), String> {
        let rest = self.0.get(self.1..).unwrap_or(&[]);
        let n = rest
            .iter()
            .position(|&c| c == 0)
            .ok_or("the symbol file is cut short")?;
        let start = self.1;
        self.1 += n + 1;
        Ok((start, start + n))
    }
    fn name(&mut self) -> Result<&'a [u8], String> {
        let (a, b) = self.range()?;
        Ok(&self.0[a..b])
    }
    fn section(&mut self, tag: &[u8; 4]) -> Result<Option<usize>, String> {
        if self.0.get(self.1..self.1 + 4) != Some(tag) {
            return Ok(None);
        }
        self.1 += 8;
        self.count().map(Some)
    }
}

impl Ain {
    pub fn parse(raw: &[u8]) -> Result<Self, String> {
        if !raw.starts_with(b"AIN") {
            return Err("System39.ain has no AIN header".into());
        }
        let mut data = raw.to_vec();
        data.iter_mut().skip(4).for_each(|b| *b = b.rotate_left(2));
        if data.get(8..12) != Some(b"HEL0") {
            return Err("System39.ain has an unknown layout".into());
        }
        let ascii = |s: &[u8]| String::from_utf8_lossy(s).into_owned();
        let mut out = Self {
            present: true,
            ..Self::default()
        };
        let mut r = Reader(&data, 16);
        for _ in 0..r.count()? {
            let name = ascii(r.name()?);
            let mut functions = Vec::new();
            for _ in 0..r.count()? {
                let name = ascii(r.name()?);
                let args = (0..r.count()?)
                    .map(|_| r.dword())
                    .collect::<Result<_, _>>()?;
                functions.push(Function { name, args });
            }
            out.modules.push(Module { name, functions });
        }
        if let Some(n) = r.section(b"FUNC")? {
            for _ in 0..n {
                let name = r.name()?.to_vec();
                out.functions.push(Address {
                    name,
                    page: le16(&data, r.1),
                    index: le32(&data, r.1 + 2),
                });
                r.1 += 6;
            }
        }
        if let Some(n) = r.section(b"VARI")? {
            out.variables = n;
            for _ in 0..n {
                r.name()?;
            }
        }
        if let Some(n) = r.section(b"MSGI")? {
            for _ in 0..n {
                let (a, b) = r.range()?;
                out.messages.push((a as u32, b as u32));
            }
        }
        out.data = data;
        Ok(out)
    }
    pub fn message(&self, index: usize) -> Option<&[u8]> {
        let &(a, b) = self.messages.get(index)?;
        self.data.get(a as usize..b as usize)
    }
    pub fn message_count(&self) -> usize {
        self.messages.len()
    }
}
