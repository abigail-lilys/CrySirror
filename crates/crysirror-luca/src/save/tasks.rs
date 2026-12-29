// SPDX-License-Identifier: MPL-2.0
//! Harmonia FHD Win64 task tail. The registration list (0x2D7860)
//! supplies flag order. The script table (0x17CC50) orders payloads.
//! The orders coincide only for this profile.
use super::{DecodeContext, Harmonia, Reader, read_all};
use anyhow::{Result, bail, ensure};

pub(crate) const NAMES: &[u8] = b"task::AllOut\0task::SandStorm\0task::SionaHorrorFlash\0task::CollapseNoise\0task::SoftFilter\0task::EndRoll\0";

// The first bit belongs to the scenario. The first of the next four
// bits per task indicates activation. Other flags require host state.
const fn active(index: u32) -> u32 {
    1 << (1 + 4 * (index - 1))
}
const STORM: u32 = active(2);
const HORROR: u32 = active(3);
const NOISE: u32 = active(4);
const SOFT: u32 = active(5);
// 0x209A80 maps an omitted word (-1) to the runtime sentinel.
// 0x18173E writes that sentinel as -2, not the script operand.
const UNSET: [u8; 4] = [0xfe, 0xfe, 0xfe, 0xff];

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum SceneTask {
    #[default]
    Idle,
    Storm,
    Horror,
    Soft,
    Noise {
        slot: u8,
        mode: u8,
    },
}

pub(super) fn profile(game: &Harmonia, cx: &DecodeContext) -> Result<()> {
    ensure!(
        read_all(&*game.scripts.open(18, cx)?, 4096)? == NAMES,
        "unsupported LUCA task table"
    );
    Ok(())
}

impl SceneTask {
    pub(crate) fn owner(self) -> Option<[u8; 2]> {
        match self {
            Self::Idle => None,
            Self::Storm => Some([0, 2]),
            Self::Horror => Some([5, 0]),
            Self::Soft => Some([0, 0]),
            Self::Noise { slot, .. } => Some([0, slot]),
        }
    }

    // 0x184FF7 walks all six entries. Four constructors set +3522,
    // adding a signed group, slot and word before their payload length.
    pub(crate) fn parse(game: &Harmonia, cx: &DecodeContext, bytes: &[u8]) -> Result<Self> {
        // Early CrySirror slots used an empty table.
        if bytes == [0; 3] {
            return Ok(Self::Idle);
        }
        profile(game, cx)?;
        Self::decode(bytes)
    }

    fn decode(bytes: &[u8]) -> Result<Self> {
        let mut r = Reader(bytes);
        ensure!(r.word()? == 6, "unsupported LUCA task count");
        let flags = u32::from_le_bytes(r.take(4)?.try_into()?);
        ensure!(
            matches!(flags, 0 | STORM | HORROR | NOISE | SOFT),
            "unsupported LUCA task flags"
        );
        ensure!(r.word()? == 0, "unexpected LUCA AllOut state");
        let mut task = Self::Idle;
        for index in 2..=5 {
            let group = r.byte()? as i8;
            let slot = r.byte()? as i8;
            let parameter = r.word()? as i16;
            // The normal writer at 0x18167C can truncate an inactive
            // slot's 0xCCCCCCCC sentinel to 0xCC. Never index with it.
            ensure!(
                (group == -2 || (0..8).contains(&group))
                    && (matches!(slot, -52 | -2) || (0..10).contains(&slot)),
                "invalid LUCA task attachment"
            );
            let size = r.word()?;
            ensure!(
                size == u16::from(index == 4),
                "unexpected LUCA task {index} payload"
            );
            let mode = if index == 4 { r.byte()? } else { 0 };
            if flags & active(index) == 0 {
                continue;
            }
            task = match (index, group, slot, parameter, mode) {
                (2, 0, 2, -2, 0) => Self::Storm,
                (3, 5, 0, -2, 0) => Self::Horror,
                (5, 0, 0, -2, 0) => Self::Soft,
                (4, 0, 2, -2, 1 | 2 | 4) | (4, 0, 3, -2, 10) => Self::Noise {
                    slot: slot as u8,
                    mode,
                },
                _ => bail!("unsupported LUCA task {index} attachment or mode"),
            };
        }
        ensure!(
            r.word()? == 0 && r.0.is_empty(),
            "unexpected LUCA EndRoll state"
        );
        Ok(task)
    }

    // 0x1815C0, virtual +384. Only CollapseNoise (0x340250) writes
    // a private byte, including when inactive. No particle timers.
    pub(super) fn append(self, out: &mut Vec<u8>) {
        let (flags, mode) = match self {
            Self::Idle => (0, 0),
            Self::Storm => (STORM, 0),
            Self::Horror => (HORROR, 0),
            Self::Soft => (SOFT, 0),
            Self::Noise { mode, .. } => (NOISE, mode),
        };
        out.extend(6u16.to_le_bytes());
        out.extend(flags.to_le_bytes());
        out.extend([0; 2]); // AllOut
        for index in 2..=5 {
            let mut target = UNSET;
            if flags & active(index) != 0
                && let Some(owner) = self.owner()
            {
                target[..2].copy_from_slice(&owner);
            }
            out.extend(target);
            out.extend(u16::from(index == 4).to_le_bytes());
            if index == 4 {
                out.push(mode);
            }
        }
        out.extend([0; 2]); // EndRoll
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Independently assembled using the Win64 field widths.
    const IDLE: [u8; 35] = [
        6, 0, 0, 0, 0, 0, // count and flags
        0, 0, // AllOut
        254, 254, 254, 255, 0, 0, // SandStorm
        254, 254, 254, 255, 0, 0, // SionaHorrorFlash
        254, 254, 254, 255, 1, 0, 0, // CollapseNoise
        254, 254, 254, 255, 0, 0, // SoftFilter
        0, 0, // EndRoll
    ];

    #[test]
    fn empty_table_includes_the_inactive_noise_payload() -> Result<()> {
        let mut bytes = Vec::new();
        SceneTask::Idle.append(&mut bytes);
        assert_eq!(bytes, IDLE);
        for slot in [9, 15, 21, 28] {
            bytes[slot] = 0xcc;
        }
        assert_eq!(SceneTask::decode(&bytes)?, SceneTask::Idle);
        Ok(())
    }

    #[test]
    fn picture_tasks_have_an_attachment_but_no_private_state() -> Result<()> {
        for (task, flag, offset, owner) in [
            (SceneTask::Horror, 3, 14, [5, 0]),
            (SceneTask::Soft, 4, 27, [0, 0]),
        ] {
            let mut expected = IDLE;
            expected[flag] = 2;
            expected[offset..offset + 2].copy_from_slice(&owner);
            let mut bytes = vec![];
            task.append(&mut bytes);
            assert_eq!(bytes, expected);
            assert_eq!(SceneTask::decode(&expected)?, task);
            for field in [offset, offset + 1, offset + 2, offset + 4] {
                let mut bad = expected;
                bad[field] ^= 1;
                assert!(SceneTask::decode(&bad).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn reject_truncation_unhandled_tasks_and_mismatched_attachments() -> Result<()> {
        let mut noise = IDLE;
        noise[3] = 32;
        noise[20..22].copy_from_slice(&[0, 3]);
        noise[26] = 10;
        assert_eq!(
            SceneTask::decode(&noise)?,
            SceneTask::Noise { slot: 3, mode: 10 }
        );
        for i in 0..noise.len() {
            assert!(SceneTask::decode(&noise[..i]).is_err());
        }
        for (offset, value) in [
            (0, 5),
            (2, 32),
            (3, 2),
            (12, 1),
            (20, 1),
            (21, 2),
            (22, 255),
            (24, 0),
            (26, 11),
            (33, 1),
        ] {
            let mut broken = noise;
            broken[offset] = value;
            assert!(SceneTask::decode(&broken).is_err(), "field {offset}");
        }
        Ok(())
    }
}
