// SPDX-License-Identifier: MPL-2.0
//! Decode an RT_DIALOG payload as data, in standard or extended form.
//! Coordinates remain signed dialog units. Ordinals are kept distinct from
//! strings because a static image can refer to an integer resource.
use anyhow::{Context, Result, ensure};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Field {
    Ordinal(u16),
    Text(String),
}
#[derive(Debug)]
pub struct Part {
    pub style: u32,
    pub extended_style: u32,
    pub rect: [i16; 4],
    pub id: u32,
    pub class: Field,
    pub title: Field,
}
#[derive(Debug)]
pub struct Template {
    pub header: Part,
    pub menu: Field,
    pub font: Option<(u16, String)>,
    pub items: Vec<Part>,
}
struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}
impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8]> {
        let end = self.pos.checked_add(n).context("dialog offset overflow")?;
        let data = self
            .data
            .get(self.pos..end)
            .context("short dialog resource")?;
        self.pos = end;
        Ok(data)
    }
    fn word(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into()?))
    }
    fn dword(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
    }
    fn field(&mut self) -> Result<Field> {
        let mut n = self.word()?;
        if n == 0xffff {
            return Ok(Field::Ordinal(self.word()?));
        }
        let mut units = vec![];
        while n != 0 {
            ensure!(units.len() < 8192, "dialog string limit");
            units.push(n);
            n = self.word()?
        }
        Ok(Field::Text(String::from_utf16(&units)?))
    }
    fn styles(&mut self, extended: bool) -> Result<(u32, u32)> {
        if extended {
            self.dword()?;
            let ex = self.dword()?;
            Ok((self.dword()?, ex))
        } else {
            Ok((self.dword()?, self.dword()?))
        }
    }
    fn rect(&mut self) -> Result<[i16; 4]> {
        let mut rect = [0; 4];
        for x in &mut rect {
            *x = self.word()? as i16
        }
        Ok(rect)
    }
}
impl Template {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() <= 2 << 20, "dialog byte limit");
        let extended = bytes.starts_with(&[1, 0, 255, 255]);
        let mut r = Reader {
            data: bytes,
            pos: if extended { 4 } else { 0 },
        };
        let (style, extended_style) = r.styles(extended)?;
        let count = r.word()? as usize;
        ensure!(count <= 256, "dialog control limit");
        let rect = r.rect()?;
        let menu = r.field()?;
        let header = Part {
            style,
            extended_style,
            rect,
            id: 0,
            class: r.field()?,
            title: r.field()?,
        };
        let font = if style & 0x40 != 0 {
            let size = r.word()?;
            if extended {
                r.take(4)?;
            }
            let Field::Text(face) = r.field()? else {
                anyhow::bail!("invalid dialog font")
            };
            Some((size, face))
        } else {
            None
        };
        let mut items = Vec::with_capacity(count);
        for _ in 0..count {
            r.take((4 - r.pos % 4) % 4)?;
            let (style, extended_style) = r.styles(extended)?;
            let rect = r.rect()?;
            let id = if extended {
                r.dword()?
            } else {
                r.word()? as u32
            };
            items.push(Part {
                style,
                extended_style,
                rect,
                id,
                class: r.field()?,
                title: r.field()?,
            });
            let size = r.word()? as usize;
            if size > 0 {
                // The original format includes its size word. DLGTEMPLATEEX
                // counts only the creation payload.
                r.take(if extended {
                    size
                } else {
                    size.checked_sub(2).context("invalid creation data")?
                })?;
            }
        }
        Ok(Self {
            header,
            menu,
            font,
            items,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dialog_formats_and_truncation() -> Result<()> {
        for extended in [false, true] {
            let mut words = if extended {
                vec![1u16, 65535, 0, 0, 2, 0, 0x40, 0]
            } else {
                vec![0x40u16, 0, 2, 0]
            };
            words.extend([1, 65534, 3, 180, 60, 0, 0, 65, 0, 10]);
            if extended {
                words.extend([400, 1])
            }
            words.extend([88, 0]);
            if words.len() % 2 != 0 {
                words.push(0)
            }
            if extended {
                words.extend([0, 0])
            }
            words.extend([0, 0, 0, 0x5000, 3, 4, 52, 12, 7]);
            if extended {
                words.push(1)
            }
            words.extend([65535, 129, 65, 0, 0]);
            let data: Vec<_> = words.into_iter().flat_map(u16::to_le_bytes).collect();
            let t = Template::parse(&data)?;
            assert_eq!(t.header.rect[0], -2);
            assert_eq!(t.font, Some((10, "X".into())));
            assert_eq!(t.items[0].id, if extended { 65543 } else { 7 });
            assert_eq!(t.items[0].class, Field::Ordinal(129));
            for end in 0..data.len() {
                assert!(Template::parse(&data[..end]).is_err());
            }
        }
        Ok(())
    }
}
