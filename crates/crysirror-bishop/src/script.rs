// SPDX-License-Identifier: MIT
//! Bishop `BSXScript` containers (`bishop-bsx-3.3`).
//!
//! `data/bsxx.dat` (4,573,162 B in the sample, SHA-256 `2693ce50…`) is the
//! compiled script container the engine loads. It is **not** a Lua chunk: the
//! file carries no `\x1bLua\x51`/`\x1bLua\x53`/`\x1bLJ` signature and no plain
//! `function`/`local` text, and every Lua front end rejects it. `boot.lua` is
//! the only Lua source in the engine; it lives in `data/embed.bsa` and runs on
//! the shared `crysirror_lua` VM (see [`crate::vm`]).
//!
//! ## Layout (design §02.10.6, byte-level ✅)
//!
//! | Offset | Content |
//! | --- | --- |
//! | 0x00 | `BSXScript 3.3\0` (NUL-padded to 0x10) |
//! | 0x10 | `0x400`; meaning unassigned ❓ |
//! | 0x14 `3`, 0x18 `0x56`, 0x1C `1`, 0x24 `0` | measured; meaning unassigned |
//! | 0x20 | script-variable count (`0xA8` = 168 in the 3.3 sample, `0x41` = 65 in 3.1 installs, matching descriptor 6/7) |
//! | 0x28 | alias-table entry count (`0xA` = 10 in the 3.3 sample, `8` in 3.1 installs; the table itself starts immediately after the 14 descriptors at `HEADER_END = 0xA8`, with 8-byte entries `{u16 id, u16 kind, u32 slot}`) |
//! | 0x2C | code offset (`0x100` in the sample) |
//! | 0x30 | code length (`0x169369` in the sample) |
//! | 0x34 | `0x90DE` = 37,086; the text-string count (⚠️ by position) |
//! | 0x38..0xA8 | 14 × (u32 offset, u32 size) descriptors |
//!
//! Descriptor 0 is the 2,010-entry label index (`0x169470`, `0x3ED0` = 2,010 ×
//! 8) and descriptor 1 the UTF-16LE name area (`0x16D340`, `0xF934`). A label
//! entry is `(u32 code offset, u32 name offset)`; the name offset counts UTF-16
//! **code units** from the name-area start. Descriptors 2/3 are the same
//! `(u32 index, UTF-16LE blob)` pair for the 18,209-name object table
//! (`0x17CC80`/`0x18E910`), and 6/7 for the 168-name script-variable table
//! (`0x2043B0`/`0x204650`): the two operand tables the `0x12` name and
//! variable forms index (see [`crate::vm`]). Descriptor 13's recorded size
//! (`0x2E73E6`) leaves the sample file and its meaning is unassigned ❓, so its
//! span is not enforced here.
//!
//! The code block is a **single-byte-opcode bytecode** stream, not the 0x48-byte
//! record program: in the sample a linear decode of `[0x100, 0x169469)` yields
//! 128,338 instructions over 46 opcode values with no unknown value, ending
//! exactly at the block end. The 0x48-byte records belong to the Enigma
//! protection-shell VM (design §02.10.6; [`crate::vm`] keeps that record seam).
//!
//! ## Instruction lengths (design §02.10.6, cross-checked with BSXScript_Tool)
//!
//! Fixed: `0x00`/`0x01`/`0x02`/`0x0A`/`0x0B` 1 byte; `0x03`–`0x09` 5 (the
//! label/offset family); `0x0C`–`0x19` 18 (the operator family incl. `0x12`
//! mov); `0x1A`–`0x1C`/`0x3D` 12; `0x33` 13; `0x34`/`0x36`/`0x38` 5;
//! `0x35`/`0x37`/`0x39` 1; `0x3A`–`0x3C` 18; `0x1E`–`0x32`/`0x3F`–`0x41` 1.
//! Variable: `0x1D` is `4×v2 + v1 + 6` with `v2 = code[+1] ∈ {0,1,2}` and
//! `v1 = 4 × u32(code+10)` only when `v2 > 1`; `0x3E` is `5 + 4 × u32(code+1)`.
//! Any other byte fails by name.
//!
//! ## Label mapping (interface constant, design §02.10.6)
//!
//! `label id i → label_index[i].0 → code-block offset`; the target must be an
//! instruction boundary whose first instruction is `0x38 <i>` (identity in the
//! sample: 2,010/2,010). Label operands (`0x03`/`0x07`/`0x08`/`0x09`) must stay
//! under the label count; code-offset operands (`0x04`/`0x05`/`0x06`) must lie
//! on an instruction boundary. Every violation fails by name.
//!
//! Only the versions in [`SUPPORTED_PROFILES`] are accepted. Any other header
//! version fails by name so an unclassified container never reaches the machine.

use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeSet;

/// The container profile of this crate's own sample.
pub const PROFILE: &str = "bishop-bsx-3.3";
/// Name of the executable region inside [`ScriptPack::chunks`].
pub const CODE_CHUNK: &str = "code";

const MAGIC: &[u8] = b"BSXScript ";
const HEADER_LEN: usize = 0x10;
/// The accepted container versions and their profile ids.
///
/// 3.1 and 3.2 share the header, table and instruction layout of 3.3: the
/// opcode byte tables of five programs from 2014 to 2020 equal the 2023 one's
/// byte for byte, and bsxx-rs walks the scripts of eleven 3.1/3.2 games with
/// no gap. Nothing older was checked, so everything else is refused.
pub const SUPPORTED_PROFILES: [(&str, &str); 3] = [
    ("3.1", "bishop-bsx-3.1"),
    ("3.2", "bishop-bsx-3.2"),
    ("3.3", PROFILE),
];
/// End of the fixed header, the 14 descriptors included (design §02.10.6).
pub const HEADER_END: usize = 0xA8;
/// Header @0x20 carries the script-variable count (168 == 0xA8 in the 3.3
/// sample, 65 == 0x41 in 3.1 installs). The API-variable alias table always
/// starts directly after the 14 descriptors at [`HEADER_END`] (`0xA8`), with
/// `@0x28` giving its count of 8-byte entries `{u16 id, u16 kind, u32 slot}`.
/// The runtime CScript object keeps the table pointer and count at +0x50/+0x54
/// and resolves an API id through it (`0x44B7A0`: kind 0x102 → the engine cell
/// array at +0x38, kind 0x103 → the script-variable array at +0x40). The 0x34
/// selection write-back names API id 1000, which the sample maps to
/// script-variable slot 4 (`#select_type`).
const ALIAS_COUNT_FIELD: usize = 0x28;
const ALIAS_ENTRY_LEN: usize = 8;
const ALIAS_KIND_ENGINE: u16 = 0x102;
const ALIAS_KIND_VARIABLE: u16 = 0x103;
const CODE_OFFSET_FIELD: usize = 0x2C;
const CODE_LENGTH_FIELD: usize = 0x30;
const DESCRIPTOR_START: usize = 0x38;
const DESCRIPTOR_COUNT: usize = 14;
const DESCRIPTOR_LEN: usize = 8;
const LABEL_INDEX_DESCRIPTOR: usize = 0;
const LABEL_NAMES_DESCRIPTOR: usize = 1;
/// Object/name table: a `u32` index of UTF-16 code-unit offsets into
/// [`OBJECT_NAMES_DESCRIPTOR`]. The sample carries 18,209 names; the `0x12`
/// operand's name-reference form indexes 0..=18,208, exactly this table
/// (design §02.7 called it the object-name table).
const OBJECT_INDEX_DESCRIPTOR: usize = 2;
const OBJECT_NAMES_DESCRIPTOR: usize = 3;
/// Script-variable table: a `u32` index of UTF-16 code-unit offsets into
/// [`VARIABLE_NAMES_DESCRIPTOR`]. The sample carries 168 names (`#day` …
/// `#x_count`), and the `0x12` operand's variable form indexes 0..=167,
/// exactly this table.
const VARIABLE_INDEX_DESCRIPTOR: usize = 6;
const VARIABLE_NAMES_DESCRIPTOR: usize = 7;
/// Speaker-name table: a `u32` index of UTF-16 code-unit offsets into
/// [`SPEAKER_NAMES_DESCRIPTOR`]. The sample carries 43 names (`？？？`,
/// `日本史教師`, …), and every `0x1D` variant `>= 1` speaker id indexes this
/// table.
const SPEAKER_INDEX_DESCRIPTOR: usize = 10;
const SPEAKER_NAMES_DESCRIPTOR: usize = 11;
/// Message table: a `u32` index of UTF-16 code-unit offsets into
/// [`MESSAGE_BLOCK_DESCRIPTOR`]. The sample carries 37,086 entries (`@0x34` =
/// 0x90DE records the same count) and the 37,000 `0x1D` sites index it
/// (design §02.7/§02.10.6, 09.1e).
const MESSAGE_INDEX_DESCRIPTOR: usize = 12;
const MESSAGE_BLOCK_DESCRIPTOR: usize = 13;
/// The last descriptor's recorded size leaves the sample file (❓ design
/// §02.10.6); it is the only descriptor whose span is not enforced.
const UNASSIGNED_DESCRIPTOR: usize = 13;
const LABEL_ENTRY_LEN: usize = 8;

/// The label-marker opcode: its `u32` operand is the label id.
pub const MARKER: u8 = 0x38;
/// Label-edge opcodes: the `u32` operand is a label id.
pub const LABEL_EDGE_OPS: [u8; 4] = [0x03, 0x07, 0x08, 0x09];
/// Code-offset opcodes: the `u32` operand is a code-block offset.
pub const OFFSET_OPS: [u8; 3] = [0x04, 0x05, 0x06];
/// The select-option opcode (`0x33`, 13 bytes): one option of a pending menu.
pub const SELECT_OPTION: u8 = 0x33;
/// Message opcode (`0x1D`), the nested variable-length form.
pub const MESSAGE: u8 = 0x1D;
/// List opcode (`0x3E`), `5 + 4 × n`.
pub const LIST: u8 = 0x3E;

/// One named region of a script container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptChunk {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// An opened `BSXScript` container. `profile` is the canonical profile id, not
/// the header text: see [`SUPPORTED_PROFILES`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptPack {
    pub profile: &'static str,
    pub chunks: Vec<ScriptChunk>,
}

impl ScriptPack {
    /// The named region, if this pack carries it.
    pub fn chunk(&self, name: &str) -> Option<&[u8]> {
        self.chunks
            .iter()
            .find(|chunk| chunk.name == name)
            .map(|chunk| chunk.bytes.as_slice())
    }
}

/// One label of the decode table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BsxLabel {
    /// The label id (the entry's index in the label table).
    pub id: u32,
    /// The NUL-terminated UTF-16LE name.
    pub name: String,
    /// The entry instruction's byte offset inside the code block.
    pub code_offset: u32,
}

/// One decoded instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BsxInstruction {
    /// Byte offset inside the code block.
    pub offset: u32,
    /// The single-byte opcode.
    pub op: u8,
    /// The instruction's full length in bytes.
    pub length: u32,
}

/// The operands of one `0x1D` display-message instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MessageOperands {
    /// The variant byte at +1 (`0..=2` in the sample); the message index is
    /// the same field for every variant.
    pub variant: u8,
    /// The message-table index (the localization key's `<index>`).
    pub message: u32,
    /// The speaker-name index (descriptor 10/11) a variant `>= 1` site carries.
    pub character: Option<u32>,
}

/// The measured operand of the 12-byte unary family (`0x1A`–`0x1C`/`0x3D`),
/// the `0x12` destination field; the effect is recovered by [`crate::vm`]
/// under the Game-scene execution policy (design §02.10.9.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnaryOperand {
    pub op: u8,
    /// Destination kind at +6 (3 = script variable at every sample site).
    pub kind: u8,
    /// The kind's high byte at +7 (1 at every sample site; the `u16` kind is
    /// 0x0103).
    pub width: u8,
    /// Destination id at +8 (inside descriptor 6/7 at every sample site).
    pub id: u32,
}

/// One label's own body: the span the label entry opens and the instructions
/// it carries.
///
/// `options`/`messages` are the two opcode families that put something in
/// front of the player ([`SELECT_OPTION`] `0x33`, [`MESSAGE`] `0x1D`), counted
/// inside the span. The adapter reads them to decide whether a body carries a
/// menu of its own; a body with neither is measured, not assumed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LabelBody {
    /// The label id the entry's `0x38` marker carries.
    pub label: u32,
    /// The entry instruction's byte offset (the marker).
    pub entry: u32,
    /// One past the body's last instruction: the next label entry in code
    /// order, or the code-block end.
    pub end: u32,
    /// Instructions inside the span.
    pub instructions: usize,
    /// `0x33` select-option sites inside the span.
    pub options: usize,
    /// `0x1D` display-message sites inside the span.
    pub messages: usize,
}

/// One label-graph edge planted by `0x03`/`0x07`/`0x08`/`0x09`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BsxEdge {
    /// The opcode that plants the edge.
    pub op: u8,
    /// The instruction's byte offset inside the code block.
    pub at: u32,
    /// The target label id.
    pub target: u32,
}

/// One entry of the container's API-variable alias table (header @0x20/@0x28).
///
/// The engine resolves an API variable id through this table
/// (`0x44B7A0`, 8-byte entries): kind 0x102 addresses the engine cell array,
/// kind 0x103 the descriptor 6/7 script-variable array. The sample carries ten
/// entries, all kind 0x103 (`0 → 0`, `1 → 1`, `2 → 2`, `10 → 3`, `1000 → 4`,
/// `100 → 5` … `104 → 9`); the 0x34 select handler writes its result through
/// id 1000 (record field write at 0x44B404/0x44B41D).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BsxVariableAlias {
    /// The API variable id the native surface names.
    pub id: u16,
    /// 0x102 engine cell, 0x103 script variable.
    pub kind: u16,
    /// The cell/variable slot inside the kind's array.
    pub slot: u32,
}

/// A decoded `bishop-bsx-3.3` program (design §02.10.6).
///
/// Opening decodes the whole code block and validates the label mapping, so an
/// instruction boundary, a label entry and any label/offset operand are known
/// before the machine runs. Operand *semantics* beyond those shapes are not
/// claimed here: the interpreter lives in [`crate::vm`] and refuses every
/// unproven opcode by name.
#[derive(Clone, Debug)]
pub struct BsxProgram {
    profile: &'static str,
    code: Vec<u8>,
    code_offset: u32,
    descriptors: Vec<(u32, u32)>,
    labels: Vec<BsxLabel>,
    instructions: Vec<BsxInstruction>,
    edges: Vec<BsxEdge>,
    /// Per label: the target ids of the edges planted inside that label's span.
    edges_from: Vec<Vec<u32>>,
    /// Descriptor 2/3 names, the operands the `0x12` name-reference form
    /// indexes.
    names: Vec<String>,
    /// Descriptor 6/7 names, the operands the `0x12` variable form indexes.
    variables: Vec<String>,
    /// Descriptor 10/11 speaker names, the operands `0x1D` variant `>= 1`
    /// sites index.
    speakers: Vec<String>,
    /// The header's API-variable alias table (`HEADER_END`, count @0x28), in file order.
    aliases: Vec<BsxVariableAlias>,
    /// Descriptor 12 message offsets (UTF-16 code units).
    message_offsets: Vec<u32>,
    /// Descriptor 13 message block, sliced from its offset to the container
    /// end (the recorded size leaves the sample file, design §02.10.6 ❓).
    message_block: Vec<u8>,
}

impl BsxProgram {
    /// Opens a supported `BSXScript` container and decodes its program.
    pub fn open(bytes: &[u8]) -> Result<Self> {
        let version = profile(bytes)?;
        let profile = profile_id(version)?;
        ensure!(
            bytes.len() >= HEADER_END,
            "BSXScript table header is truncated"
        );
        let code_offset = field(bytes, CODE_OFFSET_FIELD);
        let code_length = field(bytes, CODE_LENGTH_FIELD) as usize;
        let code_start = code_offset as usize;
        ensure!(
            code_start >= HEADER_END,
            "BSXScript code offset 0x{code_offset:x} overlaps the {HEADER_END:#x}-byte table header"
        );
        let code_end = code_start
            .checked_add(code_length)
            .context("BSXScript code extent overflows")?;
        ensure!(
            code_end <= bytes.len(),
            "BSXScript code block 0x{code_start:x}..0x{code_end:x} leaves the {}-byte container",
            bytes.len()
        );

        let mut descriptors = Vec::with_capacity(DESCRIPTOR_COUNT);
        for index in 0..DESCRIPTOR_COUNT {
            let at = DESCRIPTOR_START + index * DESCRIPTOR_LEN;
            let offset = field(bytes, at) as usize;
            let size = field(bytes, at + 4) as usize;
            ensure!(
                offset <= bytes.len(),
                "BSXScript descriptor {index} offset 0x{offset:x} leaves the {}-byte container",
                bytes.len()
            );
            if index != UNASSIGNED_DESCRIPTOR {
                let end = offset
                    .checked_add(size)
                    .with_context(|| format!("BSXScript descriptor {index} span overflows"))?;
                ensure!(
                    end <= bytes.len(),
                    "BSXScript descriptor {index} span 0x{offset:x}..0x{end:x} leaves the {}-byte container",
                    bytes.len()
                );
            }
            descriptors.push((offset as u32, size as u32));
        }

        let (label_offset, label_size) = descriptors[LABEL_INDEX_DESCRIPTOR];
        ensure!(
            label_size as usize % LABEL_ENTRY_LEN == 0,
            "BSXScript label table 0x{label_size:x} is not a whole number of {LABEL_ENTRY_LEN}-byte entries"
        );
        let label_count = label_size as usize / LABEL_ENTRY_LEN;
        let (names_offset, names_size) = descriptors[LABEL_NAMES_DESCRIPTOR];
        let names_start = names_offset as usize;
        let names_end = names_start + names_size as usize;

        let code = bytes[code_start..code_end].to_vec();
        let (instructions, boundaries) = decode_instructions(&code)?;

        let mut labels = Vec::with_capacity(label_count);
        for id in 0..label_count {
            let entry = label_offset as usize + id * LABEL_ENTRY_LEN;
            let code_off = field(bytes, entry);
            let name_off = field(bytes, entry + 4);
            let name = label_name(bytes, names_start, names_end, name_off)
                .with_context(|| format!("BSXScript label {id} name"))?;
            labels.push(BsxLabel {
                id: id as u32,
                name,
                code_offset: code_off,
            });
        }
        validate_labels(&code, &labels, &instructions, &boundaries)?;
        let edges = collect_edges(&code, &instructions, &boundaries, labels.len())?;
        let edges_from = edges_from_labels(&labels, &edges);

        let names = name_table(
            bytes,
            descriptors[OBJECT_INDEX_DESCRIPTOR],
            descriptors[OBJECT_NAMES_DESCRIPTOR],
            "object",
        )?;
        let variables = name_table(
            bytes,
            descriptors[VARIABLE_INDEX_DESCRIPTOR],
            descriptors[VARIABLE_NAMES_DESCRIPTOR],
            "variable",
        )?;
        let speakers = name_table(
            bytes,
            descriptors[SPEAKER_INDEX_DESCRIPTOR],
            descriptors[SPEAKER_NAMES_DESCRIPTOR],
            "speaker",
        )?;

        // The API-variable alias table the engine resolves ids through
        // (`0x44B7A0`) starts immediately after the 14 descriptors at
        // `HEADER_END` (`0xA8`), with `@0x28` giving its entry count (header
        // `@0x20` stores the variable count, which happens to equal `0xA8` in
        // the 168-variable 3.3 sample).
        let alias_offset = HEADER_END;
        let alias_count = field(bytes, ALIAS_COUNT_FIELD) as usize;
        let alias_span = alias_count
            .checked_mul(ALIAS_ENTRY_LEN)
            .context("BSXScript alias table span overflows")?;
        let alias_end = alias_offset
            .checked_add(alias_span)
            .context("BSXScript alias table span overflows")?;
        ensure!(
            alias_end <= code_start,
            "BSXScript alias table 0x{alias_offset:x}..0x{alias_end:x} leaves the header \
             (0x{HEADER_END:x}..0x{code_start:x})"
        );
        let mut aliases = Vec::with_capacity(alias_count);
        for index in 0..alias_count {
            let at = alias_offset + index * ALIAS_ENTRY_LEN;
            let id = u16::from_le_bytes([bytes[at], bytes[at + 1]]);
            let kind = u16::from_le_bytes([bytes[at + 2], bytes[at + 3]]);
            let slot = field(bytes, at + 4);
            ensure!(
                kind == ALIAS_KIND_ENGINE || kind == ALIAS_KIND_VARIABLE,
                "BSXScript alias {index} (id {id}) carries kind 0x{kind:04x}, not the measured \
                 engine-cell 0x102 / script-variable 0x103 forms"
            );
            if kind == ALIAS_KIND_VARIABLE {
                ensure!(
                    (slot as usize) < variables.len(),
                    "BSXScript alias {index} (id {id}) names script variable {slot}, outside the \
                     {}-entry descriptor 6/7 table",
                    variables.len()
                );
            }
            aliases.push(BsxVariableAlias { id, kind, slot });
        }

        let (message_index_offset, message_index_size) = descriptors[MESSAGE_INDEX_DESCRIPTOR];
        ensure!(
            message_index_size as usize % 4 == 0,
            "BSXScript message index 0x{message_index_size:x} is not a whole number of u32 entries"
        );
        let message_count = message_index_size as usize / 4;
        let (message_block_offset, _recorded) = descriptors[MESSAGE_BLOCK_DESCRIPTOR];
        ensure!(
            message_block_offset as usize <= bytes.len(),
            "BSXScript message block 0x{message_block_offset:x} leaves the {}-byte container",
            bytes.len()
        );
        let mut message_offsets = Vec::with_capacity(message_count);
        for index in 0..message_count {
            message_offsets.push(field(bytes, message_index_offset as usize + index * 4));
        }
        let message_block = bytes[message_block_offset as usize..].to_vec();

        Ok(Self {
            profile,
            code,
            code_offset,
            descriptors,
            labels,
            instructions,
            edges,
            edges_from,
            names,
            variables,
            speakers,
            aliases,
            message_offsets,
            message_block,
        })
    }

    /// The container profile id (`bishop-bsx-3.1`, `3.2`, or `3.3`).
    pub fn profile(&self) -> &'static str {
        self.profile
    }

    /// The container's `@0x2C` code offset (the sample's `0x100`).
    pub fn code_offset(&self) -> u32 {
        self.code_offset
    }

    /// The decoded code block.
    pub fn code(&self) -> &[u8] {
        &self.code
    }

    /// The 14 `(offset, size)` descriptors, in header order.
    pub fn descriptors(&self) -> &[(u32, u32)] {
        &self.descriptors
    }

    /// The label table, in id order.
    pub fn labels(&self) -> &[BsxLabel] {
        &self.labels
    }

    /// The label with this id, if the table carries it.
    pub fn label(&self, id: u32) -> Option<&BsxLabel> {
        self.labels.get(id as usize)
    }

    /// The label with this exact name, if the table carries it.
    pub fn label_named(&self, name: &str) -> Option<&BsxLabel> {
        self.labels.iter().find(|label| label.name == name)
    }

    /// The label whose body contains `offset`: the greatest label entry at or
    /// before it (`None` before the first entry).
    ///
    /// The engine tracks only the last `0x38` marker it executed
    /// (`CScript+0x1B0`), so a site reached by a direct `0x04` jump can sit
    /// inside a body whose marker never ran; this lookup answers "which body
    /// is the site in", not "which marker ran last".
    pub fn label_at(&self, offset: u32) -> Option<&BsxLabel> {
        self.labels
            .iter()
            .filter(|label| label.code_offset <= offset)
            .max_by_key(|label| label.code_offset)
    }

    /// One label's own body, measured from the decode tables.
    ///
    /// The span is the label entry up to the next label entry in code order
    /// (the last body ends at the code-block end), so the counts describe the
    /// instructions the body carries before control reaches another marker.
    /// A label the table does not carry fails by name: the caller asked for a
    /// body the container does not define.
    pub fn label_body(&self, name: &str) -> Result<LabelBody> {
        let label = self.label_named(name).with_context(|| {
            format!(
                "Bishop BSXScript program has no label `{name}`; the {}-entry label table defines the bodies the adapter may run",
                self.labels.len()
            )
        })?;
        let end = self
            .labels
            .iter()
            .filter(|other| other.code_offset > label.code_offset)
            .map(|other| other.code_offset)
            .min()
            .unwrap_or(self.code.len() as u32);
        let mut instructions = 0usize;
        let mut options = 0usize;
        let mut messages = 0usize;
        let mut at = label.code_offset;
        while at < end {
            let Some(instruction) = self.instruction_at(at) else {
                break;
            };
            instructions += 1;
            match instruction.op {
                SELECT_OPTION => options += 1,
                MESSAGE => messages += 1,
                _ => {}
            }
            at += instruction.length;
        }
        Ok(LabelBody {
            label: label.id,
            entry: label.code_offset,
            end,
            instructions,
            options,
            messages,
        })
    }

    /// Descriptor 2/3 names, in id order: the operands the `0x12`
    /// name-reference form indexes (18,209 in the sample).
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// The header's API-variable alias table, in file order (0x20/0x28; ten
    /// entries in the sample).
    pub fn aliases(&self) -> &[BsxVariableAlias] {
        &self.aliases
    }

    /// The alias carried for one API variable id, if the table maps it.
    pub fn alias(&self, id: u32) -> Option<&BsxVariableAlias> {
        self.aliases.iter().find(|alias| u32::from(alias.id) == id)
    }

    /// One descriptor 2/3 name by id.
    pub fn name(&self, id: u32) -> Option<&str> {
        self.names.get(id as usize).map(String::as_str)
    }

    /// Descriptor 6/7 names, in id order: the operands the `0x12` variable
    /// form indexes (168 in the sample, `#day` … `#x_count`).
    pub fn variables(&self) -> &[String] {
        &self.variables
    }

    /// One descriptor 6/7 variable name by id.
    pub fn variable(&self, id: u32) -> Option<&str> {
        self.variables.get(id as usize).map(String::as_str)
    }

    /// Descriptor 10/11 speaker names, in id order: the operands `0x1D` variant
    /// `>= 1` sites index (43 in the sample).
    pub fn speakers(&self) -> &[String] {
        &self.speakers
    }

    /// One descriptor 10/11 speaker name by id.
    pub fn speaker(&self, id: u32) -> Option<&str> {
        self.speakers.get(id as usize).map(String::as_str)
    }

    /// The decoded instruction list, in stream order.
    pub fn instructions(&self) -> &[BsxInstruction] {
        &self.instructions
    }

    /// The message-table entry count (descriptor 12; 37,086 in the sample).
    pub fn messages(&self) -> usize {
        self.message_offsets.len()
    }

    /// One message-table entry, decoded from the UTF-16LE block.
    ///
    /// The index is the `0x1D` operand and the localization key is
    /// `bishop:bsxx.dat#msg:<index>` (09.1e), so this is the text the retail
    /// script displays. An index outside the table, an offset that leaves the
    /// block, a body without its NUL terminator or a body that is not decodable
    /// UTF-16LE fails by name: the sample's 37,086 entries are the only
    /// admissible text source, and a guessed empty string would hide a real
    /// miss.
    pub fn message(&self, index: u32) -> Result<String> {
        let offset = *self.message_offsets.get(index as usize).ok_or_else(|| {
            anyhow::anyhow!(
                "Bishop BSXScript message {index} is outside the {}-entry message table (bishop:bsxx.dat#msg:{index})",
                self.message_offsets.len()
            )
        })? as usize;
        let start = offset.checked_mul(2).ok_or_else(|| {
            anyhow::anyhow!("Bishop BSXScript message {index} offset 0x{offset:x} overflows")
        })?;
        ensure!(
            start < self.message_block.len(),
            "Bishop BSXScript message {index} offset 0x{offset:x} leaves the 0x{:x}-byte message block",
            self.message_block.len()
        );
        let mut end = start;
        loop {
            ensure!(
                end + 1 < self.message_block.len(),
                "Bishop BSXScript message {index} at 0x{start:x} is not NUL-terminated inside the message block"
            );
            if self.message_block[end] == 0 && self.message_block[end + 1] == 0 {
                break;
            }
            end += 2;
        }
        let units: Vec<u16> = self.message_block[start..end]
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        String::from_utf16(&units).map_err(|_| {
            anyhow::anyhow!(
                "Bishop BSXScript message {index} at 0x{start:x} is not decodable UTF-16LE (bishop:bsxx.dat#msg:{index})"
            )
        })
    }

    /// The operands of one `0x1D` display-message instruction.
    ///
    /// The measured layout (design §02.10.6, cross-checked with
    /// `crskycode/BSXScript_Tool`'s `OpcodeDisplayMessage` ⚠️): variant byte at
    /// +1 in `0..=2`; message index `u32` at +2; a variant `>= 1` site carries a
    /// speaker-name index `u32` at +6. The 37,000 sample sites index the
    /// 37,086-entry message table and the descriptor 10/11 speaker table
    /// respectively.
    pub fn message_operands(&self, instruction: &BsxInstruction) -> Result<MessageOperands> {
        ensure!(
            instruction.op == MESSAGE,
            "Bishop BSXScript instruction 0x{:02x} at 0x{:x} is not the 0x1d display-message form",
            instruction.op,
            instruction.offset
        );
        let at = instruction.offset as usize;
        ensure!(
            instruction.length >= 6,
            "Bishop BSXScript message at 0x{at:x} is {} bytes, shorter than its 6-byte head",
            instruction.length
        );
        let variant = self.code[at + 1];
        ensure!(
            variant <= 2,
            "Bishop BSXScript message variant {variant} at 0x{at:x} is outside 0..=2 (design §02.10.6)"
        );
        let message = read_u32(&self.code, at + 2);
        let character = if variant >= 1 {
            ensure!(
                instruction.length >= 10,
                "Bishop BSXScript message variant {variant} at 0x{at:x} is {} bytes, shorter than its speaker field at +6",
                instruction.length
            );
            Some(read_u32(&self.code, at + 6))
        } else {
            None
        };
        Ok(MessageOperands {
            variant,
            message,
            character,
        })
    }

    /// The first `0x1D` display-message instruction of the program, in code
    /// order.
    ///
    /// The retail scene selection is unreadable,
    /// so the adapter's declared game-text start needs a measured anchor rather
    /// than a guessed flow: this is the first site in the block, the same site
    /// the message pool's entry 0 belongs to (measured on the sample: pc
    /// 0x37b35 in `L00_001_replay_begin`, `bishop:bsxx.dat#msg:0`).
    pub fn first_message_site(&self) -> Option<u32> {
        self.instructions
            .iter()
            .find(|instruction| instruction.op == MESSAGE)
            .map(|instruction| instruction.offset)
    }

    /// The operand of the 12-byte unary family (`0x1A`–`0x1C`, `0x3D`).
    ///
    /// Measured over the sample's 219 sites (218 `0x1B`, 1 `0x1C`, none of
    /// `0x1A`/`0x3D`): the field layout matches the `0x12` destination
    /// field — kind at +6 (always 3, the script-variable kind), the kind's
    /// high byte at +7 (always 1: the `u16` kind is 0x0103) and the id `u32`
    /// at +8, always inside the 168-entry descriptor 6/7 table. The effect is
    /// recovered from the runtime interpreter (`CScript::Fetch` 0x44A090;
    /// step handler 0x44A513, neg/not 0x44A451/0x44A5BE) and runs under the
    /// Game-scene execution policy (design §02.10.9.6; `crate::vm`).
    pub fn unary_operand(&self, instruction: &BsxInstruction) -> UnaryOperand {
        let at = instruction.offset as usize;
        UnaryOperand {
            op: instruction.op,
            kind: self.code.get(at + 6).copied().unwrap_or_default(),
            width: self.code.get(at + 7).copied().unwrap_or_default(),
            id: if instruction.length >= 12 {
                read_u32(&self.code, at + 8)
            } else {
                0
            },
        }
    }

    /// The instruction at a code-block offset, if one starts there.
    pub fn instruction_at(&self, offset: u32) -> Option<&BsxInstruction> {
        self.instructions
            .binary_search_by_key(&offset, |instruction| instruction.offset)
            .ok()
            .map(|index| &self.instructions[index])
    }

    /// The instruction's `u32` operand (the 5-byte label/offset forms).
    pub fn instruction_operand(&self, instruction: &BsxInstruction) -> Option<u32> {
        (instruction.length >= 5).then(|| read_u32(&self.code, instruction.offset as usize + 1))
    }

    /// The label-graph edges, in stream order.
    pub fn label_edges(&self) -> &[BsxEdge] {
        &self.edges
    }

    /// The labels reachable from `id` by following label-graph edges
    /// (`0x03`/`0x07`/`0x08`/`0x09`) inside label spans, `id` included.
    ///
    /// This is a *may-reach* closure over the decoded label operands, not an
    /// execution: the four opcodes' transfer semantics and the `0x04`–`0x06`
    /// offset branches stay undecoded (design §02.10.6 ❓,
    /// `BSX semantics`), so the closure follows label operands only
    /// and never offset operands.
    pub fn label_closure(&self, id: u32) -> Result<BTreeSet<u32>> {
        ensure!(
            (id as usize) < self.labels.len(),
            "Bishop BSXScript label {id} is outside the {}-label table",
            self.labels.len()
        );
        let mut seen = BTreeSet::new();
        let mut stack = vec![id];
        while let Some(current) = stack.pop() {
            if !seen.insert(current) {
                continue;
            }
            for &target in &self.edges_from[current as usize] {
                if !seen.contains(&target) {
                    stack.push(target);
                }
            }
        }
        Ok(seen)
    }
}

/// Opens a `BSXScript` container and exposes the executable region.
///
/// For each entry in [`SUPPORTED_PROFILES`], the fields at 0x2C and 0x30
/// give the code offset and length. [`BsxProgram::open`] decodes the block.
pub fn open_script_pack(bytes: &[u8]) -> Result<ScriptPack> {
    let version = profile(bytes)?;
    let profile = profile_id(version)?;
    ensure!(
        bytes.len() >= HEADER_END,
        "BSXScript table header is truncated"
    );
    let code_offset = field(bytes, CODE_OFFSET_FIELD) as usize;
    let code_length = field(bytes, CODE_LENGTH_FIELD) as usize;
    ensure!(
        code_offset >= HEADER_END,
        "BSXScript code offset 0x{code_offset:x} overlaps the {HEADER_END:#x}-byte table header"
    );
    let code_end = code_offset
        .checked_add(code_length)
        .context("BSXScript code extent overflows")?;
    ensure!(
        code_end <= bytes.len(),
        "BSXScript code block 0x{code_offset:x}..0x{code_end:x} leaves the {}-byte container",
        bytes.len()
    );
    let code = bytes[code_offset..code_end].to_vec();
    Ok(ScriptPack {
        profile,
        chunks: vec![ScriptChunk {
            name: CODE_CHUNK.to_string(),
            bytes: code,
        }],
    })
}

/// The header version text, checked for the signature and the NUL framing.
fn profile_id(version: &str) -> Result<&'static str> {
    SUPPORTED_PROFILES
        .iter()
        .find(|(supported, _)| *supported == version)
        .map(|(_, id)| *id)
        .with_context(|| format!("unsupported BSXScript profile {version}"))
}

fn profile(bytes: &[u8]) -> Result<&str> {
    ensure!(bytes.len() >= HEADER_LEN, "BSXScript header is truncated");
    ensure!(
        bytes.starts_with(MAGIC),
        "BSXScript signature mismatch: {:?}",
        &bytes[..MAGIC.len().min(bytes.len())]
    );
    let version = &bytes[MAGIC.len()..HEADER_LEN];
    let end = version
        .iter()
        .position(|&byte| byte == 0)
        .context("BSXScript version field is not NUL-terminated")?;
    std::str::from_utf8(&version[..end]).context("BSXScript version is not ASCII")
}

/// Decodes the whole code block into instruction lengths.
fn decode_instructions(code: &[u8]) -> Result<(Vec<BsxInstruction>, BTreeSet<u32>)> {
    let mut instructions = Vec::new();
    let mut boundaries = BTreeSet::new();
    let mut at = 0usize;
    while at < code.len() {
        let op = code[at];
        let length = instruction_length(code, at)?;
        boundaries.insert(at as u32);
        instructions.push(BsxInstruction {
            offset: at as u32,
            op,
            length: length as u32,
        });
        at += length;
    }
    Ok((instructions, boundaries))
}

/// One instruction's length, or a named refusal.
fn instruction_length(code: &[u8], at: usize) -> Result<usize> {
    let op = code[at];
    let rest = code.len() - at;
    let length = match op {
        MESSAGE => {
            ensure!(
                rest >= 2,
                "Bishop BSXScript message 0x1d at code offset 0x{at:x} is truncated (variant byte)"
            );
            let variant = code[at + 1];
            ensure!(
                variant <= 2,
                "Bishop BSXScript message variant {variant} at code offset 0x{at:x} is outside 0..=2 (design §02.10.6)"
            );
            let payload = if variant > 1 {
                ensure!(
                    rest >= 14,
                    "Bishop BSXScript message 0x1d variant {variant} at code offset 0x{at:x} is truncated (count at +10)"
                );
                usize::try_from(read_u32(code, at + 10))
                    .ok()
                    .and_then(|count| count.checked_mul(4))
                    .context("Bishop BSXScript message payload overflows")?
            } else {
                0
            };
            4 * usize::from(variant) + payload + 6
        }
        LIST => {
            ensure!(
                rest >= 5,
                "Bishop BSXScript list 0x3e at code offset 0x{at:x} is truncated (count)"
            );
            usize::try_from(read_u32(code, at + 1))
                .ok()
                .and_then(|count| count.checked_mul(4))
                .and_then(|payload| payload.checked_add(5))
                .context("Bishop BSXScript list payload overflows")?
        }
        0x1E..=0x32 | 0x3F..=0x41 => 1,
        _ => match fixed_length(op) {
            Some(length) => length,
            None => bail!(
                "Bishop BSXScript opcode 0x{op:02x} at code offset 0x{at:x} is not in the length table (design §02.10.6)"
            ),
        },
    };
    ensure!(
        length <= rest,
        "Bishop BSXScript instruction 0x{op:02x} at code offset 0x{at:x} needs 0x{length:x} bytes, 0x{rest:x} remain"
    );
    Ok(length)
}

/// The fixed length table of design §02.10.6.
fn fixed_length(op: u8) -> Option<usize> {
    Some(match op {
        0x00 | 0x01 | 0x02 | 0x0A | 0x0B => 1,
        0x03..=0x09 => 5,
        0x0C..=0x19 => 18,
        0x1A..=0x1C => 12,
        0x33 => 13,
        0x34 | 0x36 | 0x38 => 5,
        0x35 | 0x37 | 0x39 => 1,
        0x3A..=0x3C => 18,
        0x3D => 12,
        _ => return None,
    })
}

/// Validates the label mapping rule (design §02.10.6, interface constant).
fn validate_labels(
    code: &[u8],
    labels: &[BsxLabel],
    instructions: &[BsxInstruction],
    boundaries: &BTreeSet<u32>,
) -> Result<()> {
    for label in labels {
        ensure!(
            (label.code_offset as usize) < code.len(),
            "Bishop BSXScript label {} `{}` entry 0x{:x} leaves the 0x{:x}-byte code block",
            label.id,
            label.name,
            label.code_offset,
            code.len()
        );
        ensure!(
            boundaries.contains(&label.code_offset),
            "Bishop BSXScript label {} `{}` entry 0x{:x} is not an instruction boundary",
            label.id,
            label.name,
            label.code_offset
        );
        let at = label.code_offset as usize;
        ensure!(
            code[at] == MARKER,
            "Bishop BSXScript label {} `{}` entry 0x{:x} is opcode 0x{:02x}, not the 0x38 marker",
            label.id,
            label.name,
            label.code_offset,
            code[at]
        );
        let marker = read_u32(code, at + 1);
        ensure!(
            marker == label.id,
            "Bishop BSXScript label {} `{}` marker at 0x{:x} carries label {marker}, not {}",
            label.id,
            label.name,
            label.code_offset,
            label.id
        );
    }
    for instruction in instructions.iter().filter(|instruction| instruction.op == MARKER) {
        let marker = read_u32(code, instruction.offset as usize + 1);
        ensure!(
            (marker as usize) < labels.len()
                && labels[marker as usize].code_offset == instruction.offset,
            "Bishop BSXScript label marker 0x38 {marker} at code offset 0x{:x} does not match the label table (design §02.10.6)",
            instruction.offset
        );
    }
    Ok(())
}

/// Collects the label-graph edges and validates the label/offset operands.
fn collect_edges(
    code: &[u8],
    instructions: &[BsxInstruction],
    boundaries: &BTreeSet<u32>,
    label_count: usize,
) -> Result<Vec<BsxEdge>> {
    let mut edges = Vec::new();
    for instruction in instructions {
        if LABEL_EDGE_OPS.contains(&instruction.op) {
            let target = read_u32(code, instruction.offset as usize + 1);
            ensure!(
                (target as usize) < label_count,
                "Bishop BSXScript opcode 0x{:02x} at code offset 0x{:x} targets label {target}, outside the {label_count}-label table",
                instruction.op,
                instruction.offset
            );
            edges.push(BsxEdge {
                op: instruction.op,
                at: instruction.offset,
                target,
            });
        } else if OFFSET_OPS.contains(&instruction.op) {
            let target = read_u32(code, instruction.offset as usize + 1);
            ensure!(
                boundaries.contains(&target),
                "Bishop BSXScript opcode 0x{:02x} at code offset 0x{:x} targets 0x{target:x}, not an instruction boundary",
                instruction.op,
                instruction.offset
            );
        }
    }
    Ok(edges)
}

/// Groups the edges by the label whose span contains them.
fn edges_from_labels(labels: &[BsxLabel], edges: &[BsxEdge]) -> Vec<Vec<u32>> {
    let mut ordered: Vec<(u32, usize)> = labels
        .iter()
        .map(|label| (label.code_offset, label.id as usize))
        .collect();
    ordered.sort_unstable();
    let mut per_label = vec![Vec::new(); labels.len()];
    for edge in edges {
        let position = ordered.partition_point(|&(offset, _)| offset <= edge.at);
        if position == 0 {
            continue;
        }
        let id = ordered[position - 1].1;
        per_label[id].push(edge.target);
    }
    per_label
}

/// One NUL-terminated UTF-16LE label name at a code-unit offset.
fn label_name(bytes: &[u8], start: usize, end: usize, unit_offset: u32) -> Result<String> {
    let offset = usize::try_from(unit_offset)
        .ok()
        .and_then(|units| units.checked_mul(2))
        .context("Bishop BSXScript name offset overflows")?;
    let mut at = start
        .checked_add(offset)
        .context("Bishop BSXScript name offset overflows")?;
    let mut units = Vec::new();
    loop {
        ensure!(
            at + 2 <= end,
            "Bishop BSXScript name at code unit {unit_offset:#x} leaves the {}-byte name area",
            end - start
        );
        let unit = u16::from_le_bytes([bytes[at], bytes[at + 1]]);
        at += 2;
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    String::from_utf16(&units)
        .with_context(|| format!("Bishop BSXScript name at code unit {unit_offset:#x} is not valid UTF-16"))
}

/// A `(u32 index, UTF-16LE blob)` descriptor pair decoded into names.
///
/// Empty descriptors (both sizes zero) decode to an empty table, so a
/// synthetic container without symbol tables still opens; every index entry
/// of a non-empty table must name a NUL-terminated string inside the blob.
fn name_table(
    bytes: &[u8],
    index: (u32, u32),
    blob: (u32, u32),
    what: &str,
) -> Result<Vec<String>> {
    let (index_offset, index_size) = index;
    let (blob_offset, blob_size) = blob;
    ensure!(
        index_size as usize % 4 == 0,
        "Bishop BSXScript {what} index is 0x{index_size:x} bytes, not a whole number of u32 entries"
    );
    ensure!(
        blob_size as usize % 2 == 0,
        "Bishop BSXScript {what} name area is 0x{blob_size:x} bytes, not a whole number of UTF-16 units"
    );
    let blob_start = blob_offset as usize;
    let units: Vec<u16> = bytes[blob_start..blob_start + blob_size as usize]
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let mut names = Vec::with_capacity(index_size as usize / 4);
    for entry in 0..index_size as usize / 4 {
        let offset = field(bytes, index_offset as usize + entry * 4);
        let at = offset as usize;
        ensure!(
            at < units.len(),
            "Bishop BSXScript {what} {entry} names code unit 0x{offset:x}, outside the {}-unit name area",
            units.len()
        );
        let end = units[at..]
            .iter()
            .position(|&unit| unit == 0)
            .map(|position| at + position)
            .with_context(|| {
                format!(
                    "Bishop BSXScript {what} {entry} at code unit 0x{offset:x} is not NUL-terminated inside the name area"
                )
            })?;
        names.push(String::from_utf16(&units[at..end]).with_context(|| {
            format!("Bishop BSXScript {what} {entry} at code unit 0x{offset:x} is not valid UTF-16")
        })?);
    }
    Ok(names)
}

fn field(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn read_u32(code: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([code[at], code[at + 1], code[at + 2], code[at + 3]])
}
