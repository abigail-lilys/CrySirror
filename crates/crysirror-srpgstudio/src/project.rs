// SPDX-License-Identifier: MPL-2.0
//! The project-config block of the `data.dts` data section (06.11a).
//!
//! `root.getConfigInfo()` and `root.getUserExtension()` answer from the project
//! record `[0x503270]`, which the loaders after `0x45CE5A` fill from the data
//! section. This module decodes the one part of that record the two interfaces
//! read: the six window/title texts, the `ConfigInfo` numeric block, and the
//! `UserExtension` block. Every field states its write point and its project
//! offset; the loader functions are `game.exe` 1.316 (PE32, image base
//! `0x400000`), read statically.
//!
//! # Write points
//!
//! | Project offset | Section read | Write point |
//! | --- | --- | --- |
//! | `+0x2D8..+0x2EC` | six texts | `0x49437E..0x4943B0`, six `call 0x48EFD0` (`u32` byte length, then that many UTF-16LE bytes) into `project+0x2D8..+0x2EC` |
//! | `+0x2F0..+0x30F` | 8 `u32` | `0x4943C2..0x4943D1`: two `movups` copies, `0x20` bytes, unconditionally |
//! | `+0x310..+0x32B` | 7 `u32` | `0x4943D5..0x4943F1`: `movups`/`movq`/`mov`, `0x1C` bytes, unconditionally |
//! | `+0x32C..+0x357` | 11 `u32` | `0x4943F5` → `0x474860`: with `[0x503268] >= 0x418` eleven words; otherwise nine words and `+0x350`/`+0x354` default to `0x1E` |
//! | `+0x368` | 1 `u32` | `0x494403..0x494412`: one word, unconditionally (read before the battle block) |
//! | `+0x358..+0x367` | 4 `u32` | `0x494416..0x494425`: one `movups`, `0x10` bytes, unconditionally |
//! | `+0x36C..+0x380` | 4 `u32`, one gated | `0x494429` → `0x4834B0`: four words; one more when `[0x503268] >= 0x43D` (else `0`); then the `0x195` list |
//! | `+0x384` | `0x9C4` list | `0x49443B`: `loadDataList(0x9C4)` (`0x47DDF0`: one `u32` per record) |
//! | `+0x388..+0x42C` | voice text, gated `u32` run | `0x49444A` → `0x483540`: the voice-category text and the gated words below |
//!
//! The `ConfigInfo` numeric block was the open item of the design gate (❓1):
//! the writes are 128-bit `movups` copies and the `0x474860` call, not
//! `mov [mem+disp32]` scalar stores, which is why the earlier byte-level scan of
//! `89/c7 <modrm> disp32`, `8d <modrm> disp32` and `f3 a5` did not find them.
//! The reader side ([`ProjectConfig::game_options`] etc.) matches this layout
//! one word at a time: `isGameOptionOn` tests `+0x2F0 + idx*4` nonzero
//! (`0x429280`), `getMaxValue` reads `+0x310 + idx*4` (`0x4291A0`),
//! `getMaxParameter` reads `+0x32C + idx*4` with the unwritten `[0x503080]`
//! override (`0x4291E0`), `getBattleValue` reads `+0x358 + idx*4` (`0x429240`)
//! and `getResolutionIndex` reads `+0x368` (`0x4292B0`).
//!
//! # The gate
//!
//! `[0x503268]` is the SDTS header word at `0x08` (written by `0x45C86B`; this
//! copy has `0x524`). It selects which fields exist in the section. A closed
//! gate either leaves the field out (the record keeps the constructor's zero) or
//! writes the native default stated in [`EXTENSION_GATES`]. `DataSection` does
//! not carry the header word, so the caller passes it; `SrpgVm::read_data` has
//! the parsed header at hand.
//!
//! # Addressing the segment
//!
//! The native walk starts at the section's first byte and runs the whole
//! 0x45CE5A chain: maps, units, classes and tables first (the retail copy is
//! 21.9 MB), and the project block sits at the end of that run. Those preceding
//! data classes are not decoded by this port, so the block is addressed by its
//! own grammar, the same way the page list and the command-layout tables are
//! addressed. Once addressed, the decode follows the loader's cursor order
//! exactly: every read is the next write point of the table above, and a
//! mismatch (odd text length, short section, missing list word) fails by name.
//! Two structurally complete segments are refused instead of silently picking
//! one. The residual is registered as [`GAP_PROJECT_CONFIG`].

use anyhow::{Result, bail};

use crate::event::DataSection;

/// Gap: the undecoded class lists before the project block, the unnamed
/// extension words and the structures walked only to advance the cursor.
pub const GAP_PROJECT_CONFIG: &str = "project config";
/// Gap: the project UI/text-UI records whose picture (graphics list) and
/// font references are not decoded yet.
pub const GAP_PROJECT_UI: &str = "project UI";

/// Upper bound on one text field, matching [`crate::event`]'s bound.
const MAX_TEXT_BYTES: u32 = 1 << 20;
/// Upper bound on one list count, so a corrupt count fails by name.
const MAX_RECORDS: u32 = 1 << 20;
/// Upper bound on one list count while scanning for the block: the retail
/// lists carry a handful of records, so a larger look-alike count is rejected
/// before it is walked.
const SCAN_MAX_RECORDS: u32 = 4096;
/// Upper bound on one text while scanning for the block. The six texts this
/// block carries are short display strings; a longer look-alike run is skipped
/// without decoding it.
const SCAN_MAX_TEXT_BYTES: u32 = 0x4000;

/// First project offset of the `UserExtension` word run (`+0x38C`).
pub const EXTENSION_FIRST_OFFSET: u32 = 0x38C;
/// Number of `u32` words in the run: `+0x38C..=+0x42C`.
pub const EXTENSION_WORD_COUNT: usize = 41;

/// `isUserOptionOn`'s 27-slot pointer table (`0x4293F0`), as project offsets in
/// table order. Ten of them carry no named getter (❓7); they are answered by
/// index only.
pub const USER_OPTION_OFFSETS: [u32; USER_OPTION_SLOTS] = [
    0x390, 0x394, 0x39C, 0x3A8, 0x3B4, 0x3B8, 0x3BC, 0x3C0, 0x3C4, 0x3C8, 0x3CC, 0x3DC, 0x3E0,
    0x3E4, 0x3E8, 0x3F0, 0x3F4, 0x3F8, 0x404, 0x408, 0x40C, 0x410, 0x414, 0x41C, 0x420, 0x3EC,
    0x428,
];

/// Slots of [`USER_OPTION_OFFSETS`] (`isUserOptionOn`'s `idx <= 0x1A` bound).
pub const USER_OPTION_SLOTS: usize = 27;

/// One gated word group of `0x483540`, in cursor order.
///
/// `defaults` is what the native closed-gate branch writes (an empty default
/// means the branch writes nothing and the constructor's zero stands).
struct ExtensionGate {
    /// `[0x503268]` value from which the group is read.
    tag: u32,
    /// Project offset of the group's first word.
    offset: u32,
    /// Per-word defaults for the closed branch.
    defaults: &'static [u32],
}

/// The gate order of `0x483540` (`0x483554..0x4839c7`), after the voice text.
///
/// The group sizes match the method bodies: e.g. word 25..27 are `+0x3F0`,
/// `+0x3F4`, `+0x3F8` (`full doping`, `weapon level`, `build`).
const EXTENSION_GATES: &[ExtensionGate] = &[
    // `0x48355C..0x48359C`: four words into `+0x38C..+0x398`, no default.
    ExtensionGate {
        tag: 0x3EA,
        offset: 0x38C,
        defaults: &[0, 0, 0, 0],
    },
    // `0x4835A7..0x4835D1`: three words into `+0x39C..+0x3A4`.
    ExtensionGate {
        tag: 0x3EE,
        offset: 0x39C,
        defaults: &[0, 0, 0],
    },
    // `0x4835E1..0x4835EB`: one word into `+0x3A8`.
    ExtensionGate {
        tag: 0x3EF,
        offset: 0x3A8,
        defaults: &[0],
    },
    // `0x4835FB..0x483608`: one word into `+0x3AC`.
    ExtensionGate {
        tag: 0x3F0,
        offset: 0x3AC,
        defaults: &[0],
    },
    // `0x483621..0x483638`: two words into `+0x3B0`, `+0x3B4`.
    ExtensionGate {
        tag: 0x3F1,
        offset: 0x3B0,
        defaults: &[0, 0],
    },
    // `0x483648..0x483658`: one word into `+0x3B8`.
    ExtensionGate {
        tag: 0x3F3,
        offset: 0x3B8,
        defaults: &[0],
    },
    // `0x48366E..0x483678`: one word into `+0x3BC`.
    ExtensionGate {
        tag: 0x3F9,
        offset: 0x3BC,
        defaults: &[0],
    },
    // `0x48368D..0x48369A`: one word into `+0x3C0`.
    ExtensionGate {
        tag: 0x3FB,
        offset: 0x3C0,
        defaults: &[0],
    },
    // `0x4836AC..0x4836D9`: three words into `+0x3C4..+0x3CC`.
    ExtensionGate {
        tag: 0x3FE,
        offset: 0x3C4,
        defaults: &[0, 0, 0],
    },
    // `0x4836E8..0x483712`: three words into `+0x3D0..+0x3D8`.
    ExtensionGate {
        tag: 0x401,
        offset: 0x3D0,
        defaults: &[0, 0, 0],
    },
    // `0x483722..0x48372C`: one word into `+0x3DC`.
    ExtensionGate {
        tag: 0x404,
        offset: 0x3DC,
        defaults: &[0],
    },
    // `0x48373C..0x48374C`: one word into `+0x3E0`; the closed branch writes 0.
    ExtensionGate {
        tag: 0x409,
        offset: 0x3E0,
        defaults: &[0],
    },
    // `0x483760..0x48376A`: one word into `+0x3E4`; the closed branch writes 0.
    ExtensionGate {
        tag: 0x40F,
        offset: 0x3E4,
        defaults: &[0],
    },
    // `0x48377E..0x483788`: one word into `+0x3E8`; the closed branch writes 1.
    ExtensionGate {
        tag: 0x413,
        offset: 0x3E8,
        defaults: &[1],
    },
    // `0x48379C..0x4837A7`: one word into `+0x3EC`. The closed branch does not
    // touch `+0x3EC`: it writes `[edi+0x60]` (i.e. `+0x3E8`) again, forcing the
    // ally-battle flag to 1; see `EXTENSION_ALLY_BATTLE_WORD` below.
    ExtensionGate {
        tag: 0x415,
        offset: 0x3EC,
        defaults: &[0],
    },
    // `0x4837BC..0x4837E5`: three words into `+0x3F0..+0x3F8`, defaults 1,0,0.
    ExtensionGate {
        tag: 0x418,
        offset: 0x3F0,
        defaults: &[1, 0, 0],
    },
    // `0x483808..0x483822`: two words into `+0x3FC`, `+0x400`, defaults 100.
    ExtensionGate {
        tag: 0x42B,
        offset: 0x3FC,
        defaults: &[100, 100],
    },
    // `0x48383E..0x48386D`: three words into `+0x404..+0x40C`, defaults 1.
    ExtensionGate {
        tag: 0x431,
        offset: 0x404,
        defaults: &[1, 1, 1],
    },
    // `0x483896..0x4838A4`: one word into `+0x410`, default 1.
    ExtensionGate {
        tag: 0x437,
        offset: 0x410,
        defaults: &[1],
    },
    // `0x4838BC..0x4838CA`: one word into `+0x414`, default 1.
    ExtensionGate {
        tag: 0x43D,
        offset: 0x414,
        defaults: &[1],
    },
    // `0x4838E2..0x4838F0`: one word into `+0x418`, default 0.
    ExtensionGate {
        tag: 0x441,
        offset: 0x418,
        defaults: &[0],
    },
    // `0x483908..0x483916`: one word into `+0x41C`, default 0.
    ExtensionGate {
        tag: 0x446,
        offset: 0x41C,
        defaults: &[0],
    },
    // `0x48392E..0x48393C`: one word into `+0x420`, default 0.
    ExtensionGate {
        tag: 0x477,
        offset: 0x420,
        defaults: &[0],
    },
    // `0x483954..0x483962`: one word into `+0x424`, default 0.
    ExtensionGate {
        tag: 0x489,
        offset: 0x424,
        defaults: &[0],
    },
    // `0x48397A..0x483988`: one word into `+0x42C`, default 1.
    ExtensionGate {
        tag: 0x4A6,
        offset: 0x42C,
        defaults: &[1],
    },
    // `0x4839A0..0x4839AE`: one word into `+0x428`, default 0.
    ExtensionGate {
        tag: 0x4D2,
        offset: 0x428,
        defaults: &[0],
    },
];

/// Index in [`UserExtension::words`] of the `+0x3E8` word (`allyBattleFixed`).
const EXTENSION_ALLY_BATTLE_WORD: usize = (0x3E8u32 - EXTENSION_FIRST_OFFSET) as usize / 4;

/// The `UserExtension` block: the voice-category text and the word run.
///
/// The words are kept in write order, one per project offset:
/// `words[i] = project[+0x38C + 4*i]`. The named members the 06.11 method table
/// reads are:
///
/// ```text
/// +0x38C getVoiceExtIndex          +0x3DC isAggregationVisible
/// +0x390 isMotionGraphicsEnabled   +0x3E0 isSkillAnimeEnabled
/// +0x394 isWeaponInfinity          +0x3E4 isMessageUnitNameDisplayable
/// +0x39C isGuestTradeEnabled       +0x3E8 isAllyBattleFixed
/// +0x3A0 getCriticalFactor         +0x3F0 isFullDopingEnabled
/// +0x3A4 getEffectiveFactor        +0x3F4 isWeaponLevelDisplayable
/// +0x3A8 isFullItemTransportable   +0x3F8 isBuildDisplayable
/// +0x3AC getSupportRange           +0x3FC getLowExperienceFactor
/// +0x3B0 isDemoMapSoundEnabled     +0x400 getHighExperienceFactor
/// +0x3B4 isFixedExperience         +0x404 isAIDamageZeroAllowed
/// +0x3B8 isClassLimitEnabled       +0x408 isAIHitZeroAllowed
/// +0x3BC isSkillInvocationBonus    +0x40C isTurnDamageFinishAllowed
/// +0x3C4 isLeaderGameOver          +0x410, +0x414 unnamed
/// +0x3C8 isWeaponLostDisplayable   +0x418, +0x41C, +0x420 unnamed
/// +0x3CC isDropTrophyLinked        +0x424 unnamed
/// +0x3D0 getDemoMapId              +0x428 unnamed (user option 26)
/// +0x3D4, +0x3D8 unnamed           +0x42C getExperienceRate
/// ```
///
/// `+0x398`, `+0x3C0`, `+0x3EC`, `+0x410`, `+0x414`, `+0x418`, `+0x41C`,
/// `+0x420`, `+0x424` and `+0x428` have no named getter; they are reachable
/// only through [`Self::user_options`] (❓7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserExtension {
    /// `getVoiceCategoryName` (`0x429000`, `+0x388`), decoded verbatim.
    pub voice_category_name: String,
    /// `+0x38C..=+0x42C` in write order.
    pub words: [u32; EXTENSION_WORD_COUNT],
}

impl UserExtension {
    /// One word by project offset (`0x38C..=0x42C`, four-byte aligned).
    pub fn word(&self, project_offset: u32) -> Result<u32> {
        if !(EXTENSION_FIRST_OFFSET..EXTENSION_FIRST_OFFSET + EXTENSION_WORD_COUNT as u32 * 4)
            .contains(&project_offset)
            || (project_offset - EXTENSION_FIRST_OFFSET) % 4 != 0
        {
            bail!(
                "srpgstudio project: {project_offset:#x} is not a UserExtension word offset \
                 ({EXTENSION_FIRST_OFFSET:#x}..={:#x})",
                EXTENSION_FIRST_OFFSET + (EXTENSION_WORD_COUNT as u32 - 1) * 4
            );
        }
        Ok(self.words[((project_offset - EXTENSION_FIRST_OFFSET) / 4) as usize])
    }

    /// `isUserOptionOn(idx)`'s 27 answers (`0x4293F0`), in table order.
    pub fn user_options(&self) -> [u32; USER_OPTION_SLOTS] {
        USER_OPTION_OFFSETS.map(|offset| self.words[((offset - EXTENSION_FIRST_OFFSET) / 4) as usize])
    }
}

/// The decoded project-config block.
///
/// One value per field the two interfaces read; every field names its project
/// offset and write point in [`self`]'s documentation table. Texts are decoded
/// verbatim (the stored byte length may include a trailing NUL, as the retail
/// titles do).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectConfig {
    /// Offset of the segment's first text-length word inside the section.
    pub structure_offset: usize,
    /// `getWindowTitle` (`0x428EA0`, `+0x2D8`).
    pub window_title: String,
    /// `getGameTitle` (`0x428F50`, `+0x2DC`).
    pub game_title: String,
    /// `getStaffRollString` (`0x4290B0`, `+0x2E0`).
    pub staff_roll_string: String,
    /// The three further text fields (`+0x2E4..+0x2EC`); no getter was read.
    pub other_texts: [String; 3],
    /// `isGameOptionOn` (`0x429280`, `+0x2F0 + idx*4`): eight option words.
    pub game_options: [u32; 8],
    /// `getMaxValue` (`0x4291A0`, `+0x310 + idx*4`): seven words.
    pub max_values: [u32; 7],
    /// `getMaxParameter` (`0x4291E0`, `+0x32C + idx*4`): eleven words; the
    /// last two default to `0x1E` below the `0x418` gate.
    pub max_parameters: [u32; 11],
    /// `getBattleValue` (`0x429240`, `+0x358 + idx*4`): four words.
    pub battle_values: [u32; 4],
    /// `getResolutionIndex` (`0x4292B0`, `+0x368`).
    pub resolution_index: u32,
    /// The `+0x36C..+0x37C` structure (`0x4834B0`): four words, then the
    /// gated fifth (`0x37C` present at tag >= `0x43D`, `0` below). No
    /// `IScriptConfigInfo` getter reads them; `SceneController.newGame`
    /// (`0x416530`) reads `+0x374` as the map it prepares and branches to the
    /// rest scene when `+0x37C` is non-zero.
    pub tail_words: [u32; 5],
    /// `getUserExtension`'s block (`+0x388..+0x42C`).
    pub user_extension: UserExtension,
}

impl ProjectConfig {
    /// The six texts in storage order.
    pub fn texts(&self) -> [&str; 6] {
        [
            &self.window_title,
            &self.game_title,
            &self.staff_roll_string,
            &self.other_texts[0],
            &self.other_texts[1],
            &self.other_texts[2],
        ]
    }
}

/// Decode the project-config block of `section` under the header word `tag`.
///
/// `tag` is `[0x503268]`, the SDTS header word at `0x08`. The decode starts at
/// the section cursor; when that position does not carry the block (the retail
/// section runs its 21.9 MB of undecoded class lists first), the block is
/// addressed by its own grammar: a candidate is accepted only when the six
/// texts, the numeric block, the `0x195`/`0x9C4` lists and the gated extension
/// run all decode. Exactly one candidate must remain; none or several fail by
/// name.
pub fn decode_project_config(section: &DataSection, tag: u32) -> Result<ProjectConfig> {
    let bytes = section.bytes();
    let start = section.cursor();

    // The loader's own cursor is the first address to try: a section that
    // starts at the block (the fixtures) is walked exactly.
    let at_cursor = decode_at(bytes, start, tag, false);
    if let Ok((config, _end)) = &at_cursor {
        return Ok(config.clone());
    }

    let mut found: Vec<ProjectConfig> = Vec::new();
    let mut at = start;
    while at + 4 <= bytes.len() {
        // Quick reject: a candidate starts with a plausible six-text chain and
        // a display-like first text.
        if text_chain_precheck(bytes, at) {
            if let Ok((config, _end)) = decode_at(bytes, at, tag, true) {
                if plausible_segment(&config) {
                    found.push(config);
                }
            }
        }
        at += 2;
    }

    match found.len() {
        1 => Ok(found.pop().expect("one candidate")),
        0 => {
            let first = at_cursor.expect_err("the cursor attempt failed");
            bail!(
                "srpgstudio project: no complete project config segment in the {}-byte data \
                 section (the scan starts at {start:#x}); the class lists before the segment \
                 are not decoded, so the segment must match the loader grammar exactly \
                 ({GAP_PROJECT_CONFIG}). The cursor attempt failed with: {first:#}",
                bytes.len()
            )
        }
        _ => {
            let offsets: Vec<String> = found
                .iter()
                .map(|config| format!("{:#x}", config.structure_offset))
                .collect();
            bail!(
                "srpgstudio project: {} structurally complete project config segments at {}; \
                 the port refuses to pick one ({GAP_PROJECT_CONFIG})",
                found.len(),
                offsets.join(", ")
            )
        }
    }
}

/// The locator's disambiguation: value domains the retail copy and the editor
/// obey, used only to reject look-alike byte runs. Structural candidates
/// outside these bounds still decode through the exact cursor walk; they are
/// only not accepted from a scan.
fn plausible_segment(config: &ProjectConfig) -> bool {
    config.game_options.iter().all(|&word| word <= 1)
        && config
            .max_values
            .iter()
            .all(|&word| word != 0 && word <= 10_000_000)
        && config
            .max_parameters
            .iter()
            .all(|&word| word != 0 && word <= 1_000_000)
        && config.resolution_index <= 63
        && config.battle_values.iter().all(|&word| word <= 1_000_000)
        && display_text(&config.window_title, true)
        && display_text(&config.game_title, false)
        && display_text(&config.staff_roll_string, false)
        && config
            .other_texts
            .iter()
            .all(|text| display_text(text, false))
        && display_text(&config.user_extension.voice_category_name, false)
}

/// Whether `at` starts with six bound-respecting text fields and a display-like
/// first text. This is the scan's cheap filter: it decodes one text only.
fn text_chain_precheck(bytes: &[u8], at: usize) -> bool {
    let mut cursor = at;
    for index in 0..6 {
        let Some(head) = bytes.get(cursor..cursor + 4) else {
            return false;
        };
        let len = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
        if len % 2 != 0 || len > SCAN_MAX_TEXT_BYTES || (index == 0 && len == 0) {
            return false;
        }
        let start = cursor + 4;
        let Some(slice) = bytes.get(start..start + len as usize) else {
            return false;
        };
        if index == 0 {
            let units: Vec<u16> = slice
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect();
            let Ok(text) = String::from_utf16(&units) else {
                return false;
            };
            if !display_text(&text, true) {
                return false;
            }
        }
        cursor = start + len as usize;
    }
    true
}

/// Whether `text` reads as a stored display text.
///
/// The stored byte length may include trailing NULs (the retail titles do); a
/// NUL inside the text or any other control character except CR/LF/TAB is not
/// a display string. `required` additionally demands some content.
fn display_text(text: &str, required: bool) -> bool {
    let core = text.trim_end_matches('\0');
    if core.contains('\0') {
        return false;
    }
    if required && core.is_empty() {
        return false;
    }
    core.chars()
        .all(|c| matches!(c, '\r' | '\n' | '\t') || !c.is_control())
}

/// Decode one block at `start`; answers the config and the offset one past the
/// extension's last word.
///
/// `scan` bounds the reads and applies the value domains while decoding, so a
/// look-alike byte run fails fast instead of walking a corrupt count through a
/// million records. The exact cursor walk does not bound anything beyond the
/// section itself: it must read what the loader reads.
fn decode_at(bytes: &[u8], start: usize, tag: u32, scan: bool) -> Result<(ProjectConfig, usize)> {
    let mut cursor = Cursor::new(bytes, start, scan);
    let count_limit = if scan { SCAN_MAX_RECORDS } else { MAX_RECORDS };

    // `0x49437E..0x4943B0`: six `0x48EFD0` texts into `+0x2D8..+0x2EC`.
    let window_title = cursor.text("window title (+0x2D8)", true)?;
    let game_title = cursor.text("game title (+0x2DC)", false)?;
    let staff_roll_string = cursor.text("staff-roll string (+0x2E0)", false)?;
    let other_texts = [
        cursor.text("project text (+0x2E4)", false)?,
        cursor.text("project text (+0x2E8)", false)?,
        cursor.text("project text (+0x2EC)", false)?,
    ];

    // `0x4943C2..0x4943D1`: eight game-option words into `+0x2F0`.
    let game_options = cursor.words::<8>("game option word (+0x2F0)")?;
    if scan && game_options.iter().any(|&word| word > 1) {
        bail!("srpgstudio project: scan: game option outside the boolean domain");
    }
    // `0x4943D5..0x4943F1`: seven max values into `+0x310`.
    let max_values = cursor.words::<7>("max value word (+0x310)")?;
    if scan
        && max_values
            .iter()
            .any(|&word| word == 0 || word > 10_000_000)
    {
        bail!("srpgstudio project: scan: max value outside the editor domain");
    }
    // `0x4943F5` → `0x474860`: eleven max parameters into `+0x32C` when the
    // tag reaches `0x418`, nine plus two defaults of `0x1E` below it.
    let mut max_parameters = [0u32; 11];
    if tag >= 0x418 {
        max_parameters = cursor.words::<11>("max parameter word (+0x32C)")?;
    } else {
        let read = cursor.words::<9>("max parameter word (+0x32C)")?;
        max_parameters[..9].copy_from_slice(&read);
        max_parameters[9] = 0x1E;
        max_parameters[10] = 0x1E;
    }
    if scan
        && max_parameters
            .iter()
            .any(|&word| word == 0 || word > 1_000_000)
    {
        bail!("srpgstudio project: scan: max parameter outside the editor domain");
    }
    // `0x494403..0x494412`: the resolution word into `+0x368`, read before the
    // battle block.
    let resolution_index = cursor.word("resolution index (+0x368)")?;
    if scan && resolution_index > 63 {
        bail!("srpgstudio project: scan: resolution index outside the mode domain");
    }
    // `0x494416..0x494425`: four battle words into `+0x358`.
    let battle_values = cursor.words::<4>("battle value word (+0x358)")?;
    if scan && battle_values.iter().any(|&word| word > 1_000_000) {
        bail!("srpgstudio project: scan: battle value outside the editor domain");
    }

    // `0x494429` → `0x4834B0`: the `+0x36C` structure, four words, one more
    // when the tag reaches `0x43D` (the closed branch writes 0), then the
    // `0x195` list at `+0x380`.
    let mut tail_words = [0u32; 5];
    tail_words[..4].copy_from_slice(&cursor.words::<4>("project tail word (+0x36C)")?);
    if tag >= 0x43D {
        tail_words[4] = cursor.word("project tail word (+0x37C)")?;
    }
    let units = cursor.count("unit-command list count (+0x380)", count_limit)?;
    for _ in 0..units {
        // `0x482120` (`0x195`): two words, one more when the tag reaches
        // `0x43D`, then a `0x1FE` list when the tag reaches `0x4F3`.
        cursor.words::<2>("unit-command record word")?;
        if tag >= 0x43D {
            cursor.word("unit-command record word")?;
        }
        if tag >= 0x4F3 {
            let commands = cursor.count("unit-command entry list count", count_limit)?;
            for _ in 0..commands {
                // `0x4828C0` (`0x1FE`): 13 words, one more when the tag
                // reaches `0x4D5`.
                cursor.words::<13>("unit-command entry word")?;
                if tag >= 0x4D5 {
                    cursor.word("unit-command entry word")?;
                }
            }
        }
    }
    // `0x49443B`: `loadDataList(0x9C4)` at `+0x384`, one `u32` per record.
    let skips = cursor.count("project skip-list count (+0x384)", count_limit)?;
    cursor.words_dyn(skips as usize, "project skip-list word (+0x384)")?;

    // `0x49444A` → `0x483540`: the voice-category text and the gated words.
    let mut user_extension = UserExtension {
        voice_category_name: String::new(),
        words: [0u32; EXTENSION_WORD_COUNT],
    };
    if tag >= 0x3EA {
        user_extension.voice_category_name = cursor.text("voice category name (+0x388)", false)?;
    }
    for gate in EXTENSION_GATES {
        let index = ((gate.offset - EXTENSION_FIRST_OFFSET) / 4) as usize;
        let words = gate.defaults.len();
        if tag >= gate.tag {
            for slot in &mut user_extension.words[index..index + words] {
                *slot = cursor.word("user-extension word")?;
            }
        } else {
            user_extension.words[index..index + words].copy_from_slice(gate.defaults);
        }
    }
    // The closed `0x415` branch writes `[edi+0x60]` (`+0x3E8`) again, forcing
    // the ally-battle flag to 1 even when the `0x413` gate had read it.
    if tag < 0x415 {
        user_extension.words[EXTENSION_ALLY_BATTLE_WORD] = 1;
    }

    Ok((
        ProjectConfig {
            structure_offset: start,
            window_title,
            game_title,
            staff_roll_string,
            other_texts,
            game_options,
            max_values,
            max_parameters,
            battle_values,
            resolution_index,
            tail_words,
            user_extension,
        },
        cursor.at,
    ))
}

/// A sequential reader over the section bytes with named failures.
struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
    /// Enforce the display-text rule while reading (scan mode only).
    scan: bool,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8], at: usize, scan: bool) -> Self {
        Self { bytes, at, scan }
    }

    fn word(&mut self, what: &str) -> Result<u32> {
        let at = self.at;
        let Some(slice) = self.bytes.get(at..at + 4) else {
            bail!(
                "srpgstudio project: {what} at {at:#x} runs past the section's {} bytes",
                self.bytes.len()
            );
        };
        self.at = at + 4;
        Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
    }

    fn words<const N: usize>(&mut self, what: &str) -> Result<[u32; N]> {
        let mut words = [0u32; N];
        for word in &mut words {
            *word = self.word(what)?;
        }
        Ok(words)
    }

    fn words_dyn(&mut self, count: usize, what: &str) -> Result<()> {
        for _ in 0..count {
            self.word(what)?;
        }
        Ok(())
    }

    fn count(&mut self, what: &str, limit: u32) -> Result<u32> {
        let count = self.word(what)?;
        if count > limit {
            bail!("srpgstudio project: {what} declares {count} records (limit {limit})");
        }
        Ok(count)
    }

    /// A text field: `u32` byte length, then that many UTF-16LE bytes.
    ///
    /// In scan mode the decoded text must read as a display string;
    /// `required` additionally demands some content (`window title`).
    fn text(&mut self, what: &str, required: bool) -> Result<String> {
        let at = self.at;
        let len = self.word(what)?;
        if len % 2 != 0 {
            bail!(
                "srpgstudio project: {what} at {at:#x} declares {len} bytes, not a UTF-16LE \
                 length"
            );
        }
        let limit = if self.scan {
            SCAN_MAX_TEXT_BYTES
        } else {
            MAX_TEXT_BYTES
        };
        if len > limit {
            bail!(
                "srpgstudio project: {what} at {at:#x} declares {len} bytes (limit {limit})"
            );
        }
        let start = at + 4;
        let Some(slice) = self.bytes.get(start..start + len as usize) else {
            bail!(
                "srpgstudio project: {what} text at {start:#x} ({len} bytes) runs past the \
                 section's {} bytes",
                self.bytes.len()
            );
        };
        let units: Vec<u16> = slice
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        let text = String::from_utf16(&units).map_err(|_| {
            anyhow::anyhow!("srpgstudio project: {what} at {at:#x} is not valid UTF-16LE")
        })?;
        if self.scan && !display_text(&text, required) {
            bail!("srpgstudio project: scan: {what} at {at:#x} is not a display text");
        }
        self.at = start + len as usize;
        Ok(text)
    }
}

/// One record of the project UI table (`project+0x450`, class `0x2BF`).
///
/// The record load `0x481620` reads the section in this order: the generic list
/// loader (`0x48F120`, `0x48C6A0`) consumes the record id, then the load reads
/// two words into `+0x18`/`+0x1C`, one word into `+0x20`, and two texts into
/// `+0x0C` (display name) and `+0x10` (key). The key is the display-facing
/// string `root.queryUI` resolves; the vtable of the class is `0x4E1458`.
///
/// `root.queryUI` (`0x4272D0`) resolves the key through `0x427140` and passes
/// `+0x18` as `arg1`, `+0x1C` as `arg2` and `+0x20` as the list group to
/// `0x423CB0`; `0x48E740` selects `project + group*4 + 0x520` for
/// `arg2 >> 16 == 0` and `+0x55C` for `1`, and returns null for any other
/// selector. `arg2 & 0xFFFF` indexes the list; `arg1 >> 16` selects the
/// picture inside the graphics record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiRecord {
    /// Record id the list loader stores at `+0x8`.
    pub id: u32,
    /// `+0x18`: picture selector in the high word (low word is zero in this
    /// copy's records).
    pub image: u32,
    /// `+0x1C`: graphics-list selector in the high word, record index in the
    /// low word.
    pub graphics: u32,
    /// `+0x20`: graphics-list group (0..=14).
    pub group: u32,
    /// `+0x0C`, decoded verbatim (the stored length may include a NUL).
    pub display: String,
    /// `+0x10`, the name `root.queryUI` resolves.
    pub key: String,
}

impl UiRecord {
    /// `arg1 >> 16`: the picture selector `0x48E740` asks the graphics record.
    pub fn image_selector(&self) -> u32 {
        self.image >> 16
    }

    /// `arg2 >> 16`: `0` selects `project+0x520`, `1` selects `project+0x55C`;
    /// any other value makes `0x48E740` answer null.
    pub fn graphics_selector(&self) -> u32 {
        self.graphics >> 16
    }

    /// `arg2 & 0xFFFF`: the index `0x48E740` searches in the graphics list.
    pub fn graphics_index(&self) -> u32 {
        self.graphics & 0xFFFF
    }
}

/// One record of the project text-UI table (`project+0x454`, class `0x2C0`).
///
/// The load `0x4816C0` reads one word into `+0x14`, one word into `+0x18`,
/// two words into `+0x20`/`+0x24`, one word into `+0x28`, and two texts into
/// `+0x0C` (display name) and `+0x10` (key). The `+0x18` word is byte-swapped
/// by the loader before it is stored (the low three bytes become R, G, B), so
/// [`Self::color_rgb`] is the value the object's `getColor` answers.
/// `root.queryTextUI` (`0x427320`) answers the interface stored at record
/// `+0x2C` (type library `IScriptInteropTextUI`: `getFont`, `getColor`,
/// `getUIImage`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextUiRecord {
    pub id: u32,
    /// `+0x14`, meaning not established (the `getFont` handler is unread).
    pub font: u32,
    /// `+0x18`, the loader byte-swapped colour.
    pub color: u32,
    /// `+0x20`, meaning not established (the `getUIImage` handler is unread).
    pub image_group: u32,
    /// `+0x24`, meaning not established (the `getUIImage` handler is unread).
    pub image: u32,
    /// `+0x28`, meaning not established.
    pub option: u32,
    /// `+0x0C`, decoded verbatim.
    pub display: String,
    /// `+0x10`, the name `root.queryTextUI` resolves.
    pub key: String,
}

impl TextUiRecord {
    /// The post-swap colour `getColor` answers.
    pub fn color_rgb(&self) -> u32 {
        let value = self.color;
        ((value & 0xFF) << 16) | (value & 0xFF00) | ((value >> 16) & 0xFF)
    }
}

/// The two project drawing tables the title's draw layer reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectUi {
    /// Offset of the UI table's count word inside the section.
    pub ui_offset: usize,
    /// UI records in storage order (the trailing empty-key sentinel included).
    pub ui: Vec<UiRecord>,
    /// Offset of the text-UI table's count word inside the section.
    pub text_ui_offset: usize,
    pub text_ui: Vec<TextUiRecord>,
}

impl ProjectUi {
    /// The UI record `root.queryUI(key)` resolves, if this copy stores one.
    pub fn ui_record(&self, key: &str) -> Option<&UiRecord> {
        self.ui.iter().find(|record| record.key == key)
    }

    /// The text-UI record `root.queryTextUI(key)` resolves.
    pub fn text_ui_record(&self, key: &str) -> Option<&TextUiRecord> {
        self.text_ui.iter().find(|record| record.key == key)
    }
}

/// Decode the project UI and text-UI tables of `section`.
///
/// Each record's id equals its index in the table (the loader stores the record
/// index as the id), and the two tables are adjacent: the UI table's count, its
/// records, then the text-UI count and its records. The decode scans every
/// two-byte offset and accepts exactly one structurally complete pair; none or
/// several fail by name.
pub fn decode_project_ui(section: &DataSection) -> Result<ProjectUi> {
    let bytes = section.bytes();
    let mut found: Vec<ProjectUi> = Vec::new();
    let mut at = 0;
    while at + 8 <= bytes.len() {
        if let Ok(candidate) = decode_ui_pair(bytes, at) {
            if found
                .last()
                .is_none_or(|previous| previous.ui_offset != candidate.ui_offset)
            {
                found.push(candidate);
            }
            if found.len() > 1 {
                break;
            }
        }
        at += 2;
    }
    match found.len() {
        1 => Ok(found.pop().expect("one candidate")),
        0 => bail!(
            "srpgstudio project: no complete UI/text-UI table pair in the {}-byte data \
             section; the records are addressed by the class-0x2BF/0x2C0 loaders' grammar \
             ({GAP_PROJECT_UI})",
            bytes.len()
        ),
        _ => {
            let offsets: Vec<String> = found
                .iter()
                .map(|candidate| format!("{:#x}", candidate.ui_offset))
                .collect();
            bail!(
                "srpgstudio project: {} structurally complete UI/text-UI table pairs at {}; \
                 the port refuses to pick one ({GAP_PROJECT_UI})",
                found.len(),
                offsets.join(", ")
            )
        }
    }
}

/// Upper bound on one UI/text-UI table count.
const MAX_UI_RECORDS: u32 = 4096;

fn decode_ui_pair(bytes: &[u8], start: usize) -> Result<ProjectUi> {
    let mut cursor = Cursor::new(bytes, start, true);
    let ui_count = cursor.count("UI table count", MAX_UI_RECORDS)?;
    if ui_count == 0 {
        bail!("srpgstudio project: UI table at {start:#x} is empty");
    }
    let mut ui = Vec::new();
    for index in 0..ui_count {
        let id = cursor.word("UI record id")?;
        let image = cursor.word("UI record image")?;
        let graphics = cursor.word("UI record graphics")?;
        let group = cursor.word("UI record group")?;
        let display = cursor.text("UI record display name", false)?;
        let key = cursor
            .text("UI record key", false)?
            .trim_end_matches('\0')
            .to_string();
        if id != index {
            bail!(
                "srpgstudio project: UI record {index} carries id {id}; the loader stores the \
                 record index as the id"
            );
        }
        if graphics >> 16 > 2 {
            bail!(
                "srpgstudio project: UI record {index} selects graphics {graphics:#x}, \
                 outside the resolver's branches"
            );
        }
        if group > 14 {
            bail!(
                "srpgstudio project: UI record {index} carries group {group}; the resolver \
                 indexes 15 graphics lists"
            );
        }
        if !ui_key(&key) {
            bail!("srpgstudio project: UI record {index} key {key:?} is not an identifier");
        }
        if ui.iter().any(|record: &UiRecord| record.key == key) {
            bail!("srpgstudio project: UI record {index} repeats key {key:?}");
        }
        ui.push(UiRecord {
            id,
            image,
            graphics,
            group,
            display,
            key,
        });
    }

    let text_ui_offset = cursor.at;
    let text_count = cursor.count("text-UI table count", MAX_UI_RECORDS)?;
    if text_count == 0 {
        bail!("srpgstudio project: text-UI table at {text_ui_offset:#x} is empty");
    }
    let mut text_ui = Vec::new();
    for index in 0..text_count {
        let id = cursor.word("text-UI record id")?;
        let font = cursor.word("text-UI record font")?;
        let color = cursor.word("text-UI record color")?;
        let image_group = cursor.word("text-UI record image group")?;
        let image = cursor.word("text-UI record image")?;
        let option = cursor.word("text-UI record option")?;
        let display = cursor.text("text-UI record display name", false)?;
        let key = cursor
            .text("text-UI record key", false)?
            .trim_end_matches('\0')
            .to_string();
        if id != index {
            bail!(
                "srpgstudio project: text-UI record {index} carries id {id}; the loader stores \
                 the record index as the id"
            );
        }
        if color > 0x00FF_FFFF || image >> 16 > 2 {
            bail!(
                "srpgstudio project: text-UI record {index} carries color {color:#x} / image \
                 {image:#x}, outside the record's domain"
            );
        }
        if !ui_key(&key) {
            bail!("srpgstudio project: text-UI record {index} key {key:?} is not an identifier");
        }
        if text_ui
            .iter()
            .any(|record: &TextUiRecord| record.key == key)
        {
            bail!("srpgstudio project: text-UI record {index} repeats key {key:?}");
        }
        text_ui.push(TextUiRecord {
            id,
            font,
            color,
            image_group,
            image,
            option,
            display,
            key,
        });
    }

    Ok(ProjectUi {
        ui_offset: start,
        ui,
        text_ui_offset,
        text_ui,
    })
}

/// Whether `key` reads as a UI key: an ASCII identifier, no NUL.
fn ui_key(key: &str) -> bool {
    let mut units = key.chars();
    match units.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    key.len() <= 128 && units.all(|unit| unit.is_ascii_alphanumeric() || unit == '_')
}

/// Gap: the project graphics-list records whose picture measures and
/// `runtime.rts` division addressing are not established.
pub const GAP_PROJECT_GRAPHICS: &str = "project graphics";

/// One record of a project graphics list (`project+0x520`/`+0x55C`, class
/// `0x12E`).
///
/// The class factory `0x48D731` allocates `0x28` bytes (`0x47DEA0`, vtable
/// `0x4E19BC`); the load `0x47EB80` reads one word into `+0x10`, a text into
/// `+0x0C` and one more word into `+0x24`. The generic list loader `0x48F120`
/// stores the record id at `+0x8` and appends the record in section order.
///
/// `+0x24` (`0x4722D0`) is the graphics type: `0x430CF0` indexes
/// `[0x5030B0 + type*4]`, the sixteen `runtime.rts` set-A name lists (the set's
/// sixteen pool slots), and compares the record name (`+0xC`) against a list
/// record's name. `+0x10` selects the file extension the loader appends
/// (`0x4E0D60..0x4E0D78`: `png`, `jpg`, `bmp`, `mas`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphicsRecord {
    /// `+0x8`, the section word the generic list loader stores as the id.
    pub id: u32,
    /// `+0x10`: image kind (`0` png, `1` jpg, `2` bmp, `3` mas).
    pub kind: u32,
    /// `+0xC`, decoded verbatim (the stored length may include a NUL).
    pub name: String,
    /// `+0x24`: graphics type `0..=15`, the `runtime.rts` set-A pool slot.
    pub category: u32,
}

impl GraphicsRecord {
    /// The extension `0x430CF0` appends for [`Self::kind`].
    pub fn kind_label(&self) -> &'static str {
        match self.kind {
            0 => "png",
            1 => "jpg",
            2 => "bmp",
            3 => "mas",
            _ => "unknown",
        }
    }
}

/// The project graphics lists `root.queryUI` addresses.
///
/// The native project constructor (`0x45E140`) creates fifteen class-`0x12E`
/// lists for each selector: `+0x520` (selector 0) and `+0x55C` (selector 1).
/// The section loader (`0x495250`, also the older chain at `0x45CF90`) fills
/// the selector-0 lists when the header gate allows it; the selector-1 lists
/// have no writer (no section loader, no store beyond the constructor's zero
/// loop at `0x492048`), so `0x48E740` searches an empty list for every
/// selector-1 record — including `menu_selectCursor` — and answers null.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectGraphics {
    /// Offset of the first list's count word, when the section stores a
    /// complete fifteen-list run.
    pub structure_offset: Option<usize>,
    /// Selector 0's fifteen lists (`project+0x520`).
    pub type0: Vec<Vec<GraphicsRecord>>,
    /// Selector 1's fifteen lists (`project+0x55C`); constructor-created, and
    /// this engine writes no records into them.
    pub type1: Vec<Vec<GraphicsRecord>>,
}

impl ProjectGraphics {
    /// The graphics record `0x48E740` answers for `selector`, `group` and
    /// `index`, when one exists.
    ///
    /// The handler reads the index word with `movsx` (`0x48E786`), so an index
    /// with bit 15 set is negative and matches no record.
    pub fn record(&self, selector: u32, group: u32, index: u32) -> Option<&GraphicsRecord> {
        let lists = match selector {
            0 => &self.type0,
            1 => &self.type1,
            _ => return None,
        };
        let list = lists.get(group as usize)?;
        let index = index as u16 as i16;
        if index < 0 {
            return None;
        }
        list.iter().find(|record| record.id == index as u32)
    }

    /// Records over both selector arrays.
    pub fn records(&self) -> usize {
        self.type0
            .iter()
            .chain(self.type1.iter())
            .map(Vec::len)
            .sum()
    }

    fn empty() -> Self {
        Self {
            structure_offset: None,
            type0: vec![Vec::new(); GRAPHICS_LISTS],
            type1: vec![Vec::new(); GRAPHICS_LISTS],
        }
    }
}

/// Lists in each selector array (`0x45E1C1`: `edi = 0xF`).
pub const GRAPHICS_LISTS: usize = 15;
/// Upper bound on one graphics list count.
const MAX_GRAPHICS_RECORDS: u32 = 4096;

/// Decode the project graphics lists of `section`.
///
/// The section carries the selector-0 array as fifteen consecutive
/// class-`0x12E` lists (`count`, then `{id, kind, name, category}` per
/// record). A copy whose section stores no such run answers the shape the
/// native constructor builds: fifteen empty lists per selector. The
/// constructor creates the selector-1 lists empty and no engine writer fills
/// them, so [`ProjectGraphics::type1`] is always empty here.
pub fn decode_project_graphics(section: &DataSection) -> Result<ProjectGraphics> {
    let bytes = section.bytes();
    let mut at = 0;
    while at + 8 <= bytes.len() {
        if let Some(lists) = decode_graphics_run(bytes, at) {
            let total: usize = lists.iter().map(Vec::len).sum();
            let distinct = distinct_names(&lists);
            // A complete run of fifteen named lists is the loader's own read.
            // The retail copy's section stores no such run (its class lists
            // live elsewhere or the gate is closed), so an empty answer is the
            // native constructor's shape rather than a guess.
            if total >= 8 && distinct == total {
                return Ok(ProjectGraphics {
                    structure_offset: Some(at),
                    type0: lists,
                    type1: vec![Vec::new(); GRAPHICS_LISTS],
                });
            }
        }
        at += 2;
    }
    Ok(ProjectGraphics::empty())
}

fn distinct_names(lists: &[Vec<GraphicsRecord>]) -> usize {
    let mut names: Vec<&str> = lists
        .iter()
        .flatten()
        .map(|record| record.name.as_str())
        .collect();
    names.sort_unstable();
    names.dedup();
    names.len()
}

/// Decode fifteen consecutive class-`0x12E` lists at `start`, or answer `None`.
fn decode_graphics_run(bytes: &[u8], start: usize) -> Option<Vec<Vec<GraphicsRecord>>> {
    let mut cursor = Cursor::new(bytes, start, true);
    let mut lists = Vec::with_capacity(GRAPHICS_LISTS);
    for _ in 0..GRAPHICS_LISTS {
        let count = cursor.count("graphics list count", MAX_GRAPHICS_RECORDS).ok()?;
        if count == 0 {
            return None;
        }
        let mut records = Vec::with_capacity(count as usize);
        for index in 0..count {
            let id = cursor.word("graphics record id").ok()?;
            if id != index {
                return None;
            }
            let kind = cursor.word("graphics record image kind").ok()?;
            if kind > 3 {
                return None;
            }
            let name = cursor
                .text("graphics record name", true)
                .ok()?
                .trim_end_matches('\0')
                .to_string();
            if name.is_empty() {
                return None;
            }
            let category = cursor.word("graphics record type").ok()?;
            if category > 15 {
                return None;
            }
            records.push(GraphicsRecord {
                id,
                kind,
                name,
                category,
            });
        }
        lists.push(records);
    }
    Some(lists)
}
