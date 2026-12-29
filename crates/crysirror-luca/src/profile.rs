// SPDX-License-Identifier: MPL-2.0
//! Per-release LUCA bytecode layouts. Native PCs and opcode bytes remain
//! unchanged until the VM dispatches a record. See profile/README.md.
mod operands;
use crate::script::{Record, word};
use anyhow::{Context, Result, bail, ensure};
pub(crate) use operands::put as put_string;
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, collections::BTreeMap};

const CATALOG: &str = include_str!("profile/opcodes.txt");

/// Explicit script entry for the direct player. The directory entry is a
/// native PAK name, not a host filesystem path. An absent override uses
/// the built-in opcode table in its entirety.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptConfig {
    pub dialect: String,
    pub entry: String,
    #[serde(default = "default_archive")]
    pub archive: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opcodes: Vec<String>,
}

fn default_archive() -> String {
    "SCRIPT.PAK".into()
}

impl ScriptConfig {
    pub fn compile(&self) -> Result<Dialect> {
        ensure!(
            !self.entry.is_empty() && !self.entry.contains('\0'),
            "invalid LUCA entry"
        );
        ensure!(
            !matches!(self.archive.as_str(), "" | "." | "..")
                && !self.archive.contains(['/', '\\', '\0']),
            "expected one LUCA script archive name"
        );
        let mut d = Dialect::named(&self.dialect)?;
        if !self.opcodes.is_empty() {
            ensure!(
                self.opcodes.len() <= 256
                    && self.opcodes.iter().all(|s| (1..=64).contains(&s.len())
                        && s.bytes()
                            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')),
                "invalid LUCA opcode table"
            );
            d.bind(self.opcodes.iter().map(|n| Cow::Owned(n.clone())));
        }
        Ok(d)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Header {
    Words,
    Count,
    Fixed,
    Flags,
}

/// One opcode dictionary and operand layout. A known mnemonic is not
/// sufficient evidence to execute a game-specific command.
pub struct Dialect {
    pub(crate) name: &'static str,
    header: Header,
    table: Vec<(Cow<'static, str>, Option<u8>)>,
}

fn tables() -> impl Iterator<Item = (&'static str, &'static str)> {
    CATALOG.lines().filter_map(|l| l.split_once(' '))
}

impl Dialect {
    pub fn names() -> impl Iterator<Item = &'static str> {
        tables().map(|(name, _)| name)
    }
    pub fn named(key: &str) -> Result<Self> {
        let (name, row) = tables()
            .find(|(id, _)| id.eq_ignore_ascii_case(key))
            .with_context(|| format!("unknown LUCA dialect {key:?}"))?;
        let header = match name {
            "flowers_psv" | "flowers2_psv" | "flowers3_psv" | "island" => Header::Words,
            "cl" | "flowers" | "flowers4_psv" | "tawl" => Header::Count,
            "sp" | "lb_en" => Header::Fixed,
            _ => Header::Flags,
        };
        let mut d = Self {
            name,
            header,
            table: Vec::new(),
        };
        d.bind(row.split_ascii_whitespace().map(Cow::Borrowed));
        Ok(d)
    }
    fn bind(&mut self, names: impl Iterator<Item = Cow<'static, str>>) {
        let base = tables().find(|(id, _)| *id == "harmonia").unwrap().1;
        let canonical: BTreeMap<_, _> = base
            .split_ascii_whitespace()
            .take(0x89)
            .zip(0u8..)
            .collect();
        self.table = names
            .enumerate()
            .map(|(index, name)| {
                let alias = match name.as_ref() {
                    "IMAGEUPADTE" => "IMAGEUPDATE",
                    "BGM_WAITSTART" => "BGM_WAIT_START",
                    "BGM_WAITFADE" => "BGM_WAIT_FADE",
                    "LOG" => "LOG_BEGIN",
                    "TALK" | "TALK2" if self.name == "flowers_psv" => "MESSAGE",
                    "LOG_PAUSE" => "LOG_BREAK",
                    "STARTUP_BEGIN" => "STARTUP_BETGIN",
                    other => other,
                };
                // Win64 task and inert branches are specific to that build.
                // A matching mnemonic is insufficient for other dialects.
                let fhd_only = matches!(
                    alias,
                    "EQUV"
                        | "TASKSCRVAR"
                        | "FRAMEON"
                        | "FRAMEOFF"
                        | "FW"
                        | "ADDCOLOR"
                        | "SUBCOLOR"
                        | "BGM_PUSH"
                        | "BGM_POP"
                        | "EX"
                        | "TASK"
                        | "VIB_FILE"
                        | "CHAR_VOLUME"
                        | "SCENE_REPLAY_END"
                        | "SAVE_THUMBNAIL"
                        | "EF_001010"
                );
                let code = match alias {
                    // LITBUS_WIN32 0x48A270, 0x4894A0, 0x515190 and 0x5164A0.
                    // Only the original dictionary's final reserved entry is inert.
                    "UNKNOWN"
                        if self.name == "lb_en"
                            && index == 0x6a
                            && matches!(name, Cow::Borrowed(_)) =>
                    {
                        Some(LB_EMPTY)
                    }
                    "EQUV" | "FRAMEON" | "FRAMEOFF" | "GM" if self.name == "lb_en" => {
                        Some(LB_EMPTY)
                    }
                    "EX" if self.name == "lb_en" => Some(LB_EX),
                    "TALKNAME_SET" if self.name == "lb_en" => Some(LB_NAME),
                    "SAYAVOICETEXT" if self.name == "lb_en" => Some(LB_SAYA),
                    "LOG_BEGIN" if self.name == "lb_en" => Some(0x2b),
                    "MOVE2" if self.name == "lb_en" => Some(LB_MOVE2),
                    "FW" if self.name == "lb_en" => Some(LB_FW),
                    "UNDO_CLEAR" if self.name == "lb_en" => Some(LB_UNDO),
                    "DEL_CALLSTACK" => Some(CLEAR_CALLS),
                    "BT_ACCESSORY_SELECT" if self.name == "lb_en" => Some(LB_ACCESSORY),
                    "BATTLE" if self.name == "lb_en" => Some(LB_BATTLE),
                    "SG_QUAKE" if self.name == "lb_en" => Some(LB_QUAKE),
                    "KOEP" if self.name == "lb_en" => Some(LB_KOEP),
                    "PT" if self.name == "lb_en" => Some(LB_PT),
                    "PTFUNC" if self.name == "lb_en" => Some(LB_PTFUNC),
                    "GMFUNC" if self.name == "lb_en" => Some(LB_GMFUNC),
                    "LBFUNC" if self.name == "lb_en" => Some(LB_LBFUNC),
                    "BTFUNC" if self.name == "lb_en" => Some(LB_BTFUNC),
                    "TASK" if self.name == "lb_en" => Some(LB_TASK),
                    "LBBG" if self.name == "lb_en" => Some(LB_BG),
                    "HAIKEI_SET" if self.name == "lb_en" => Some(LB_RESTORE_BG),
                    "LOG_BEGIN" if self.header != Header::Flags => None,
                    "MESSAGE" | "SELECT" if self.name == "cl" => None,
                    _ if fhd_only && self.name != "harmonia" => None,
                    _ => canonical.get(alias).copied(),
                };
                (name, code)
            })
            .collect();
    }

    /// Dictionary entries with no VM binding. A bound mnemonic may still
    /// have unsupported operands or require unavailable resources.
    pub fn unmapped(&self) -> impl Iterator<Item = (u8, &str)> {
        self.table
            .iter()
            .enumerate()
            .filter(|(_, (_, id))| id.is_none())
            .map(|(i, (name, _))| (i as u8, name.as_ref()))
    }

    /// Open the release's named sector directory with its native encoding.
    pub fn open_archive(
        &self,
        source: std::sync::Arc<dyn crysirror_core::service::AssetReader>,
        cx: &crysirror_resource::DecodeContext,
    ) -> Result<Box<dyn crysirror_resource::Archive>> {
        use crysirror_resource::{ArchiveFormat, luca_pak::LucaPak};
        if self.header != Header::Flags && self.name != "tawl" {
            LucaPak::open_classic(source, cx)
        } else {
            LucaPak.open(source, cx)
        }
    }

    /// Native table lookup, including names for unsupported extensions.
    pub fn mnemonic(&self, opcode: u8) -> Option<&str> {
        self.table.get(usize::from(opcode)).map(|t| t.0.as_ref())
    }

    /// Decode a single record with its original byte address and opcode.
    pub fn record<'a>(&self, bytes: &'a [u8], pc: usize) -> Result<Record<'a>> {
        if self.header == Header::Flags {
            return Record::at(bytes, pc);
        }
        ensure!(pc % 2 == 0, "unaligned LUCA PC {pc}");
        let rest = bytes.get(pc..).context("LUCA PC outside script")?;
        let &[a, b, c, d, ..] = rest else {
            bail!("short LUCA record at {pc}")
        };
        let (size, opcode, flags, words) = if self.header == Header::Words {
            (usize::from(b) * 2, a, 0, 1usize)
        } else {
            let mut size = usize::from(u16::from_le_bytes([a, b]));
            // SEEN8500/8501 start with a lengthless BTFUNC. The count
            // belongs to its selector. Never scan for a putative next opcode.
            if size == 0
                && pc == 0
                && self.name == "lb_en"
                && self.mnemonic(c) == Some("BTFUNC")
                && d == 1
            {
                let mut data = rest.get(8..).context("short BTFUNC header")?;
                let selector = word(&mut data)?;
                battle_rows(selector, &mut data, |_, _| Ok(()))?;
                size = rest.len() - data.len();
            }
            let words = match (self.mnemonic(c), d) {
                _ if self.header == Header::Fixed => d.min(2),
                (Some("END"), n @ 0..=4) => n.saturating_sub(1),
                (Some("LOG"), 7) => 3,
                (_, 0..=3) => d,
                _ => bail!("unsupported LUCA {} fixed header {d} at {pc}", self.name),
            };
            (size, c, d, usize::from(words))
        };
        ensure!(
            (4..=rest.len()).contains(&size) && size.next_multiple_of(2) <= rest.len(),
            "invalid LUCA {} record length at {pc}",
            self.name
        );
        let start = if self.header == Header::Words { 2 } else { 4 };
        let mut body = &rest[start..size];
        let line = (words >= 1)
            .then(|| word(&mut body))
            .transpose()?
            .map(|n| n as i16);
        let point = (words >= 2).then(|| word(&mut body)).transpose()?;
        if words == 3 {
            word(&mut body)?;
        }
        Ok(Record {
            pc,
            next: pc + size.next_multiple_of(2),
            opcode,
            flags,
            line,
            point,
            operands: body,
        })
    }

    /// Resolve one instruction to the common VM dispatch ID and operands.
    /// This checks format conversion only. Device and native operation
    /// handlers still validate their own operands during execution.
    pub fn decode<'a>(
        &self,
        bytes: &'a [u8],
        pc: usize,
        scratch: &'a mut Vec<u8>,
    ) -> Result<Record<'a>> {
        let mut r = self.record(bytes, pc)?;
        let native = r.opcode;
        r.opcode = self.dispatch(&r)?;
        r.operands = self
            .operands(native, r.opcode, r.operands, scratch)
            .with_context(|| {
                format!(
                    "LUCA {} {} ({native:#04x}) at PC {pc}",
                    self.name,
                    self.mnemonic(native).unwrap_or("?")
                )
            })?;
        Ok(r)
    }

    /// Check statically identifiable player bindings after [Self::decode].
    /// Pass the release's raw _TASK table for named LB_EN calls. A success
    /// does not check dynamic expressions, assets, branches or host services.
    pub fn check_native_binding(&self, decoded: &Record<'_>, tasks: Option<&[u8]>) -> Result<()> {
        if self.name != "lb_en" {
            return Ok(());
        }
        match decoded.opcode {
            LB_TASK => {
                crate::vm::LbTask::resolve(tasks, decoded.operands, decoded.pc)?;
            }
            LB_BTFUNC => {
                let (_, selector, mut args) = battle_function(decoded.operands)?;
                if selector <= 1 {
                    battle_rows(selector, &mut args, |_, _| Ok(()))?;
                    ensure!(args.is_empty(), "extra BTFUNC table bytes");
                }
            }
            LB_GMFUNC if !matches!(decoded.operands, [1..=4 | 8..=30 | 100, 0, ..]) => {
                return Err(missing_game_owner(decoded.opcode, decoded.operands));
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn dispatch(&self, raw: &Record<'_>) -> Result<u8> {
        let op = raw.opcode;
        let Some((name, code)) = self.table.get(usize::from(op)) else {
            bail!(
                "unknown LUCA {} opcode {op:#04x} at PC {}",
                self.name,
                raw.pc
            )
        };
        match code {
            Some(id)
                if *id != CLEAR_CALLS
                    || raw.operands.is_empty()
                    || (self.name == "lb_en" && raw.operands.len() == 2) =>
            {
                Ok(*id)
            }
            _ => bail!(
                "unsupported LUCA {} {name} ({op:#04x}) at PC {}",
                self.name,
                raw.pc
            ),
        }
    }
}

// Internal dispatch key, never a native opcode.
pub(crate) const CLEAR_CALLS: u8 = 0xfe;
pub(crate) const LB_EMPTY: u8 = 0xeb;
pub(crate) const LB_EX: u8 = 0xec;
pub(crate) const LB_NAME: u8 = 0xed;
pub(crate) const LB_SAYA: u8 = 0xee;
pub(crate) const LB_MOVE2: u8 = 0xef;
pub(crate) const LB_FW: u8 = 0xf0;
pub(crate) const LB_UNDO: u8 = 0xf1;
pub(crate) const LB_BATTLE: u8 = 0xf9;
pub(crate) const LB_ACCESSORY: u8 = 0xf2;
pub(crate) const LB_PT: u8 = 0xf3;
pub(crate) const LB_PTFUNC: u8 = 0xf4;
pub(crate) const LB_GMFUNC: u8 = 0xf5;
pub(crate) const LB_LBFUNC: u8 = 0xf6;
pub(crate) const LB_QUAKE: u8 = 0xf7;
pub(crate) const LB_KOEP: u8 = 0xf8;
pub(crate) const LB_BTFUNC: u8 = 0xfa;
pub(crate) const LB_TASK: u8 = 0xfb;
pub(crate) const LB_BG: u8 = 0xfd;
pub(crate) const LB_RESTORE_BG: u8 = 0xfc;

/// Win32 0x515190. The first table has three bytes before each pair
/// of NUL-terminated UTF-16 strings, so alignment alternates by row.
pub(crate) fn battle_rows(
    selector: u16,
    data: &mut &[u8],
    mut row: impl FnMut(Option<[u8; 3]>, &[u8]) -> Result<()>,
) -> Result<()> {
    let count = match selector {
        0 => 142,
        1 => 746,
        _ => bail!("unknown BTFUNC table {selector}"),
    };
    for _ in 0..count {
        let fields = if selector == 0 {
            let (fields, rest) = data.split_first_chunk::<3>().context("short BTFUNC row")?;
            *data = rest;
            Some(*fields)
        } else {
            None
        };
        let start = *data;
        for _ in 0..2 {
            while word(data)? != 0 {}
        }
        row(fields, &start[..start.len() - data.len()])?;
    }
    Ok(())
}

pub(crate) fn battle_function(mut data: &[u8]) -> Result<(u16, u16, &[u8])> {
    let dest = word(&mut data)?;
    let selector = word(&mut data)?;
    let expected = match selector {
        0 | 1 => return Ok((dest, selector, data)),
        100 | 101 | 103 | 300 => 2,
        102 | 201 => 6,
        104..=108 | 200 => 0,
        _ => bail!("unsupported LUCA lb_en BTFUNC selector {selector}"),
    };
    ensure!(data.len() == expected, "invalid BTFUNC {selector} operands");
    if selector == 300 {
        ensure!(
            matches!(
                u16::from_le_bytes(data.try_into()?),
                0..=13 | 6168 | 6197 | 6199
            ),
            "invalid BTFUNC class index"
        );
    }
    Ok((dest, selector, data))
}

// Keep calls decoded by the VM visible until the player has a verified owner.
pub(crate) fn missing_game_owner(op: u8, data: &[u8]) -> anyhow::Error {
    let name = match op {
        LB_GMFUNC => "GMFUNC",
        _ => return anyhow::anyhow!("invalid LB_EN game call"),
    };
    let Some(bytes) = data.first_chunk::<2>() else {
        return anyhow::anyhow!("missing LUCA lb_en {name} selector");
    };
    let selector = u16::from_le_bytes(*bytes);
    anyhow::anyhow!("unsupported LUCA lb_en {name} selector {selector}")
}
