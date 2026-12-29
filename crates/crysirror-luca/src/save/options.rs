// SPDX-License-Identifier: MPL-2.0
//! Harmonia FHD config.dat. Win64 0x2B001B/0x2B0AB0 frame the config
//! separately from any following task records. 0x8F930 hashes only its body.
use super::{ClientStorage, Mount, VfsPath, create_files, read};
use crate::Language;
use anyhow::{Result, ensure};
use std::sync::Arc;
use xxhash_rust::xxh64::xxh64;

const NAME: &str = "config.dat";
const HEADER: usize = 4 + b"config\0".len();
const BODY: usize = HEADER + 8;
const SIZE: usize = 198;
const END: usize = BODY + SIZE;
const ROLES: usize = 38;
const CONTROLS: usize = 148;
// (Offset in body, amount per step), in adapter group order.
// 0x8FA70 serializes SFX, music, system, speech, another gain and master.
const GROUPS: [(usize, u32); 5] = [(30, 2048), (14, 1024), (10, 2048), (22, 2048), (18, 1024)];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TextOptions {
    pub speed: u8,
    pub window_alpha: u16,
    pub mark_read: bool,
    pub color: u8,
}

impl Default for TextOptions {
    fn default() -> Self {
        Self {
            speed: 6,
            window_alpha: 160,
            mark_read: false,
            color: 8,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Options {
    pub levels: [u8; 5],
    pub speakers: [u8; 5],
    pub styles: [u8; 2],
    pub text: TextOptions,
    pub base: u8,
    pub per_unit: u8,
    pub keep_voice: bool,
    pub skip_read_only: bool,
}

fn checksum(bytes: &mut [u8]) {
    let hash = xxh64(&bytes[BODY..END], 0);
    bytes[HEADER..BODY].copy_from_slice(&hash.to_le_bytes());
}

// 0x8F2A0 and 0x5BE30 initialize the base and title-specific fields.
// Only build a new record when no original exists.
fn fresh(language: Language) -> Vec<u8> {
    let lang = match language {
        Language::Japanese => 0,
        Language::English => 1,
        Language::SimplifiedChinese => 2,
    };
    let mut bytes = vec![0; END];
    bytes[..4].copy_from_slice(&((SIZE + 8) as u32).to_le_bytes());
    bytes[4..HEADER].copy_from_slice(b"config\0");
    let b = &mut bytes[BODY..];
    b[..4].copy_from_slice(&(SIZE as u32).to_le_bytes());
    b[8] = 24;
    b[26..30].copy_from_slice(&0x4800u32.to_le_bytes());
    b[34] = 110;
    b[36] = 27;
    for role in b[ROLES..146].chunks_exact_mut(4) {
        role.copy_from_slice(&0x8000u32.to_le_bytes());
    }
    b[146] = 24;
    b[CONTROLS..172].copy_from_slice(&[
        0, 0, 0, 6, 1, 8, 0, 0, 4, 4, 0, 0, 0, 1, 0xa0, 0, 0, 0, 2, 0, lang, lang, 1, 0xff,
    ]);
    b[172..177].copy_from_slice(&[3, 0, 1, 1, 1]);
    b[177..193].copy_from_slice(&[14, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 1, 0, 1, 2, 0]);
    // Two empty sections and the FHD extension byte (0x5BF40).
    bytes
}

impl Options {
    // 0x152C17 copies the stored group value directly into the gain
    // track. 0x152EDF applies the master on the same Q15 scale.
    pub(crate) fn group_gain(index: usize, level: u8) -> f32 {
        (u32::from(level) * GROUPS[index].1) as f32 / 32768.
    }

    fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() >= END
                && bytes[..4] == ((SIZE + 8) as u32).to_le_bytes()
                && &bytes[4..HEADER] == b"config\0",
            "unsupported LUCA config.dat header"
        );
        let b = &bytes[BODY..END];
        ensure!(
            bytes[HEADER..BODY] == xxh64(b, 0).to_le_bytes(),
            "LUCA config.dat checksum"
        );
        ensure!(
            b[..4] == (SIZE as u32).to_le_bytes()
                && b[4..8] == [0; 4]
                && b[8..10] == [24, 0]
                && b[34..38] == [110, 0, 27, 0]
                && b[146..148] == [24, 0]
                && b[172..174] == [3, 0]
                && b[177..179] == [14, 0]
                && b[193..197] == [0; 4],
            "unsupported LUCA config.dat sections"
        );
        let level = |at: usize, step: u32| -> Result<u8> {
            let raw = u32::from_le_bytes(b[at..at + 4].try_into()?);
            ensure!(
                raw <= step * 16 && raw % step == 0,
                "unsupported LUCA config.dat gain at {at}"
            );
            Ok((raw / step) as u8)
        };
        let mut levels = [0; 5];
        for (out, (at, step)) in levels.iter_mut().zip(GROUPS) {
            *out = level(at, step)?;
        }
        let mut speakers = [0; 5];
        for (i, out) in speakers.iter_mut().enumerate() {
            *out = level(ROLES + i * 4, 2048)?;
        }
        let c = &b[CONTROLS..172];
        ensure!(
            c[0] <= 1 && c[3] <= 17 && c[8] <= 15 && c[9] <= 12 && c[10] <= 1,
            "unsupported LUCA config.dat controls"
        );
        // Win64 0x90076/0x9012A write the two independent style bytes.
        // 0x90742 writes the S binding before the window's u16 alpha.
        let styles = [c[1], c[2]];
        let window_alpha = u16::from_le_bytes([c[14], c[15]]);
        ensure!(
            styles[0] < 5 && styles[1] < 3,
            "unsupported LUCA config.dat font"
        );
        ensure!(
            window_alpha <= 256,
            "unsupported LUCA config.dat window alpha"
        );
        ensure!(
            c[4] <= 1 && c[5] < 20,
            "unsupported LUCA config.dat read color"
        );
        Ok(Self {
            styles,
            text: TextOptions {
                speed: c[3],
                window_alpha,
                mark_read: c[4] == 0,
                color: c[5],
            },
            levels,
            speakers,
            base: c[9],
            per_unit: c[8],
            keep_voice: c[10] != 0,
            skip_read_only: c[0] == 0,
        })
    }

    fn encode(self, mut bytes: Vec<u8>) -> Vec<u8> {
        let b = &mut bytes[BODY..END];
        for ((at, step), v) in GROUPS.into_iter().zip(self.levels) {
            b[at..at + 4].copy_from_slice(&(u32::from(v) * step).to_le_bytes());
        }
        for (role, v) in b[ROLES..146].chunks_exact_mut(4).zip(self.speakers) {
            role.copy_from_slice(&(u32::from(v) * 2048).to_le_bytes());
        }
        let c = &mut b[CONTROLS..172];
        c[0] = u8::from(!self.skip_read_only);
        c[1..3].copy_from_slice(&self.styles);
        c[3] = self.text.speed;
        c[4] = u8::from(!self.text.mark_read);
        c[5] = self.text.color;
        c[14..16].copy_from_slice(&self.text.window_alpha.to_le_bytes());
        c[8] = self.per_unit;
        c[9] = self.base;
        c[10] = u8::from(self.keep_voice);
        checksum(&mut bytes);
        bytes
    }
}

#[derive(Clone)]
pub(crate) struct Profile {
    original: Option<(String, Arc<[u8]>)>,
    pub options: Options,
}

fn current(storage: &dyn ClientStorage) -> Result<Option<(String, Arc<[u8]>)>> {
    let mut names = storage
        .list(Mount::Save, "")?
        .into_iter()
        .filter(|s| s.eq_ignore_ascii_case(NAME));
    let Some(name) = names.next() else {
        return Ok(None);
    };
    ensure!(names.next().is_none(), "ambiguous LUCA config.dat");
    let bytes = read(storage, &name, 1024 * 1024)?;
    Ok(Some((name, bytes.into())))
}

impl Profile {
    // 0x8FA70 stores +192 after the two bytes following window alpha.
    pub(crate) fn vibration(&self) -> u8 {
        self.original
            .as_ref()
            .map_or(2, |(_, bytes)| bytes[BODY + CONTROLS + 18])
    }

    // The character panel edits the five root controls only. Child
    // values in imported files still contribute to their voices.
    pub(crate) fn child_gains(&self) -> Result<[f32; 22]> {
        let mut gains = [1.; 22];
        if let Some((_, bytes)) = &self.original {
            let start = BODY + ROLES + 5 * 4;
            for (gain, raw) in gains
                .iter_mut()
                .zip(bytes[start..BODY + 146].chunks_exact(4))
            {
                let value = u32::from_le_bytes(raw.try_into()?);
                ensure!(value <= 0x8000, "unsupported LUCA child voice level");
                *gain = value as f32 / 32768.;
            }
        }
        Ok(gains)
    }

    pub(crate) fn open(storage: &dyn ClientStorage, defaults: Options) -> Result<Self> {
        let original = current(storage)?;
        let options = match &original {
            Some((_, bytes)) => Options::decode(bytes)?,
            None => defaults,
        };
        Ok(Self { original, options })
    }

    pub(crate) fn write(
        self,
        storage: &dyn ClientStorage,
        options: Options,
        language: Language,
    ) -> Result<Self> {
        ensure!(
            current(storage)? == self.original,
            "LUCA config.dat changed during play"
        );
        let (name, bytes) = if let Some((name, bytes)) = self.original {
            let data = options.encode(bytes.to_vec());
            storage.write_atomic(&VfsPath::new(Mount::Save, &name)?, &data)?;
            (name, data)
        } else {
            let data = options.encode(fresh(language));
            create_files(storage, &[(NAME, &data)])?;
            (NAME.to_owned(), data)
        };
        Ok(Self {
            original: Some((name, bytes.into())),
            options,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const VALUES: Options = Options {
        levels: [13, 7, 5, 14, 6],
        speakers: [16, 0, 1, 2, 3],
        styles: [4, 2],
        text: TextOptions {
            speed: 17,
            window_alpha: 256,
            mark_read: true,
            color: 19,
        },
        base: 12,
        per_unit: 15,
        keep_voice: true,
        skip_read_only: false,
    };

    #[test]
    fn native_fields_preserve_opaque_bytes() -> Result<()> {
        let mut file = VALUES.encode(fresh(Language::SimplifiedChinese));
        assert_eq!(&file[..11], b"\xce\0\0\0config\0");
        let gains: Vec<_> = file[29..53]
            .chunks_exact(4)
            .map(|v| u32::from_le_bytes(v.try_into().unwrap()))
            .collect();
        assert_eq!(gains, [0x2800, 0x1c00, 0x1800, 0x7000, 0x4800, 0x6800]);
        assert_eq!(&file[171..173], &[0, 19]);
        assert_eq!(file[180], 1);
        assert_eq!(&file[168..171], &[4, 2, 17]);
        assert_eq!(&file[181..183], &[0, 1]);
        assert_eq!(&file[175..178], &[15, 12, 1]);
        assert_eq!(&file[187..189], &[2, 2]);
        for at in [45, 77, 164, 174, 216] {
            file[at] = 0x70;
        }
        file.extend_from_slice(b"another task");
        checksum(&mut file);
        let mut changed = Options::decode(&file)?;
        assert_eq!(changed, VALUES);
        changed.levels[1] = 16;
        let updated = changed.encode(file.clone());
        assert_eq!(Options::decode(&updated)?, changed);
        file[33..37].copy_from_slice(&0x4000u32.to_le_bytes());
        checksum(&mut file);
        assert_eq!(updated, file);
        Ok(())
    }

    #[test]
    fn imported_child_levels_survive_changes_to_the_parent() -> Result<()> {
        let mut file = VALUES.encode(fresh(Language::English));
        let at = BODY + ROLES + 26 * 4;
        file[at..at + 4].copy_from_slice(&8192u32.to_le_bytes());
        checksum(&mut file);
        let mut options = Options::decode(&file)?;
        options.speakers[4] = 8;
        let profile = Profile {
            options,
            original: Some((NAME.into(), options.encode(file).into())),
        };
        let gains = profile.child_gains()?;
        assert_eq!(gains[0], 1.);
        assert_eq!(gains[21], 0.25);
        Ok(())
    }

    #[test]
    fn native_speed_uses_one_byte_and_zero_means_instant() -> Result<()> {
        let mut file = fresh(Language::English);
        checksum(&mut file);
        assert_eq!(Options::decode(&file)?.text.speed, 6);
        for speed in 0..=17 {
            let mut options = VALUES;
            options.text.speed = speed;
            let data = options.encode(file.clone());
            assert_eq!(data[170], speed);
            assert_eq!(Options::decode(&data)?, options);
        }
        let mut bad = file;
        bad[170] = 18;
        checksum(&mut bad);
        assert!(Options::decode(&bad).is_err());
        Ok(())
    }

    #[test]
    fn reject_truncated_corrupt_or_unknown_config() {
        let file = VALUES.encode(fresh(Language::Japanese));
        for end in 0..file.len() {
            assert!(Options::decode(&file[..end]).is_err());
        }
        let mut corrupt = file.clone();
        corrupt[HEADER] ^= 1;
        assert!(Options::decode(&corrupt).is_err());
        for at in [
            0, 4, 19, 23, 27, 29, 53, 55, 165, 167, 168, 169, 170, 171, 172, 182, 175, 176, 177,
            191, 196, 212,
        ] {
            let mut invalid = file.clone();
            invalid[at] = 0xff;
            checksum(&mut invalid);
            assert!(Options::decode(&invalid).is_err(), "offset {at}");
        }
    }
}
