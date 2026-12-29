// SPDX-License-Identifier: MPL-2.0
//! Harmonia FHD Win64 dispatch RVA 0x189E40, cases 29, 81 and 87.
//! Numeric IDs overlap across different PAK families. Keep omitted channel
//! and stop operands distinct from file numbers. Preserve native option bytes.
use crate::{Language, script::Record};
use anyhow::{Context, Result, bail, ensure};
use crysirror_resource::Archive;

#[derive(Debug, PartialEq)]
pub struct ImageLoad {
    pub slot: i8,
    pub mode: i8,
    pub id: u16,
    pub options: Vec<u8>,
}

/// Title dispatcher at RVA 0x2D9AD0. Both pictures must be available
/// before the owner applies either load or completes the single event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opening(u8);

impl Opening {
    pub fn images(self, other_cg: &dyn Archive, language: Language) -> Result<[ImageLoad; 2]> {
        let suffix = match language {
            Language::Japanese => "",
            Language::English => "_en",
            Language::SimplifiedChinese => "_zc",
        };
        let image = |mode, variant| -> Result<ImageLoad> {
            let name = format!("EF_001010_{:02}{variant}{suffix}", self.0);
            let id = other_cg
                .resolve(&name)
                .with_context(|| format!("missing LUCA image {name}"))?;
            Ok(ImageLoad {
                slot: 3,
                mode,
                id: id.try_into()?,
                options: Vec::new(),
            })
        };
        Ok([image(0, "b")?, image(1, "")?])
    }
}

#[derive(Debug, PartialEq)]
pub enum Media {
    Opening(Opening),
    Image(ImageLoad),
    Update(ImageLoad),
    Music {
        id: u32,
        fade: i16,
        options: Vec<u8>,
    },
    Effect {
        channel: i8,
        id: u32,
        options: Vec<u8>,
    },
}

impl Record<'_> {
    pub fn media(&self) -> Result<Media> {
        let d = self.operands;
        match self.opcode {
            0x37 => {
                ensure!(
                    matches!(d.len(), 4 | 5 | 14),
                    "unsupported LUCA IMAGELOAD operands"
                );
                Ok(Media::Image(ImageLoad {
                    slot: d[0] as i8,
                    mode: d[1] as i8,
                    id: u16::from_le_bytes(d[2..4].try_into()?),
                    options: d[4..].to_vec(),
                }))
            }
            0x38 => {
                ensure!(
                    matches!(d.len(), 4 | 17),
                    "unsupported LUCA IMAGEUPDATE operands"
                );
                Ok(Media::Update(ImageLoad {
                    slot: d[0] as i8,
                    mode: d[1] as i8,
                    id: u16::from_le_bytes([d[2], d[3]]),
                    options: d[4..].to_vec(),
                }))
            }
            0x6b => {
                ensure!(
                    matches!(d.len(), 0 | 4 | 6 | 7 | 10),
                    "unsupported LUCA BGM operands"
                );
                let id = if d.is_empty() {
                    0
                } else {
                    u32::from_le_bytes(d[..4].try_into()?)
                };
                let fade = if d.len() < 6 {
                    0
                } else {
                    i16::from_le_bytes(d[4..6].try_into()?)
                };
                Ok(Media::Music {
                    id,
                    fade,
                    options: d.get(6..).unwrap_or_default().to_vec(),
                })
            }
            0x71 => {
                ensure!(
                    matches!(d.len(), 0 | 1 | 5 | 6 | 7 | 11 | 13),
                    "unsupported LUCA SE operands"
                );
                let channel = d.first().copied().unwrap_or(255) as i8;
                let id = if d.len() < 5 {
                    0
                } else {
                    u32::from_le_bytes(d[1..5].try_into()?)
                };
                Ok(Media::Effect {
                    channel,
                    id,
                    options: d.get(5..).unwrap_or_default().to_vec(),
                })
            }
            0x87 => {
                let index = i16::from_le_bytes(d.try_into().context("LUCA EF_001010 operand")?);
                ensure!((0..=14).contains(&index), "LUCA EF_001010 index {index}");
                Ok(Media::Opening(Opening(index as u8)))
            }
            _ => bail!("not a LUCA media command at {}", self.pc),
        }
    }
}
