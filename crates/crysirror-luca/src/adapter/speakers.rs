// SPDX-License-Identifier: MPL-2.0
//! Harmonia FHD PARAM 991. The name and sample orders differ for Rei and Madd.
use super::*;
use crate::voice::VoiceLevel;
use crysirror_resource::{Archive, read_all};

pub(super) const GROUPS: [&str; 5] = [
    "luca.voice.shiona",
    "luca.voice.tipi",
    "luca.voice.rei",
    "luca.voice.madd",
    "luca.voice.misc",
];
const SAMPLES: [&str; 6] = [
    "SI_Sample",
    "TP_Sample",
    "RE_Sample",
    "MD_Sample",
    "ETC_Sample1",
    "ETC_Sample2",
];

pub(super) struct Speakers {
    pub labels: [String; 5],
    levels: Vec<Option<VoiceLevel>>,
    sample_steps: Vec<i8>,
    pub samples: Vec<Clip>,
}

pub(super) fn levels(profile: &Option<Arc<Speakers>>) -> &[Option<VoiceLevel>] {
    profile.as_ref().map_or(&[], |p| &p.levels)
}

fn take<'a>(data: &mut &'a [u8], size: usize) -> Result<&'a [u8]> {
    data.split_off(..size)
        .context("truncated LUCA voice parameters")
}

fn word(data: &mut &[u8]) -> Result<u32> {
    Ok(u32::from_le_bytes(take(data, 4)?.try_into()?))
}

// Two consecutive banks. Each has a byte array followed by two
// length-prefixed arrays. No alignment padding before the lengths.
fn bank<'a>(data: &mut &'a [u8], first: u32, count: usize) -> Result<(Vec<i8>, &'a [u8])> {
    ensure!(
        count > 0
            && count <= u16::MAX as usize
            && word(data)? == first
            && word(data)? as usize == count,
        "LUCA voice parameter bank mismatch"
    );
    // 0x9AB70 installs these signed quarter-dB values as attribute 2.
    let steps = take(data, count)?.iter().map(|&b| b as i8).collect();
    ensure!(word(data)? as usize == 4 * count, "LUCA voice mask size");
    let masks = take(data, 4 * count)?;
    ensure!(
        word(data)? as usize == 2 * count,
        "LUCA voice auxiliary size"
    );
    take(data, 2 * count)?;
    Ok((steps, masks))
}

impl Speakers {
    pub(super) fn load(
        game: &Harmonia,
        voices: &dyn Archive,
        samples: Option<&dyn Archive>,
        settings: &Settings,
        cx: &DecodeContext,
    ) -> Result<Option<Arc<Self>>> {
        let Some(id) = game.params.resolve("_voice_param") else {
            // Script-only fixtures can omit this optional table.
            return Ok(None);
        };
        ensure!(id == 991, "unexpected LUCA voice parameter entry");
        let reader = game.params.open(id, cx)?;
        let bytes = read_all(&*reader, cx.limits.max_entry_size.min(1 << 20))?;
        let entries = voices.entries();
        ensure!(
            entries.first().is_some_and(|e| e.id == 1),
            "LUCA VOICE base ID"
        );
        let children = settings
            .profile
            .as_ref()
            .map_or(Ok([1.; 22]), |p| p.child_gains())?;
        let mut profile = Self::parse(&bytes, entries.len(), settings.config.language, &children)?;
        if let Some(samples) = samples {
            for name in SAMPLES {
                cx.check_cancelled()?;
                let id = samples
                    .resolve(name)
                    .with_context(|| format!("missing LUCA sample {name}"))?;
                let steps = id
                    .checked_sub(65000)
                    .and_then(|index| profile.sample_steps.get(index as usize))
                    .context("LUCA sample outside voice parameters")?;
                profile.samples.push(Clip::load_with_steps(
                    samples,
                    id,
                    cx,
                    1 << 20,
                    Some(*steps),
                )?);
            }
        }
        Ok(Some(Arc::new(profile)))
    }

    fn parse(
        mut data: &[u8],
        count: usize,
        language: Language,
        children: &[f32; 22],
    ) -> Result<Self> {
        ensure!(
            word(&mut data)? == 27 && word(&mut data)? == 3,
            "unsupported LUCA speaker table"
        );
        let mut labels = std::array::from_fn(|_| String::new());
        let mut misc = "";
        for index in 0..27 {
            for lang in [
                Language::Japanese,
                Language::English,
                Language::SimplifiedChinese,
            ] {
                let end = data
                    .iter()
                    .take(256)
                    .position(|&v| v == 0)
                    .context("LUCA speaker name")?;
                let label = std::str::from_utf8(&take(&mut data, end + 1)?[..end])?;
                ensure!(
                    // The 22 incidental roles lack individual Chinese labels.
                    (index >= labels.len() || !label.is_empty())
                        && !label.chars().any(char::is_control),
                    "invalid LUCA speaker name"
                );
                // 0x9B0CF..0x9B2E1 uses the first language to bind a
                // child's prefix to a previously declared root. All 22
                // FHD children belong to root 4, even in Chinese mode.
                if lang == Language::Japanese {
                    if index == 4 {
                        misc = label;
                    } else if index > 4 {
                        ensure!(
                            label.split_once('\\').is_some_and(|(parent, name)| {
                                parent == misc && !name.is_empty() && !name.contains('\\')
                            }),
                            "unsupported LUCA voice parent for role {index}"
                        );
                    }
                }
                if lang == language
                    && let Some(slot) = labels.get_mut(index)
                {
                    *slot = label.to_owned();
                }
            }
        }
        let (sample_steps, _) = bank(&mut data, 65000, 6)?;
        let (steps, masks) = bank(&mut data, 1, count)?;
        let mut levels = Vec::with_capacity(count);
        for (raw, steps) in masks.chunks_exact(4).zip(steps) {
            let mask = u32::from_le_bytes(raw.try_into()?);
            // An unused slot in FHD has no assigned speaker.
            levels.push(if mask == u32::MAX {
                None
            } else {
                ensure!(
                    mask.is_power_of_two() && mask < 1 << 27,
                    "unsupported LUCA speaker mask"
                );
                let role = mask.trailing_zeros() as usize;
                let gain = match role {
                    0..=3 => 1., // factory trims live on the speaker groups
                    4 => 0x7800 as f32 / 32768.,
                    _ => children[role - 5],
                };
                Some(VoiceLevel {
                    group: role.min(4),
                    gain,
                    steps,
                })
            });
        }
        Ok(Self {
            labels,
            levels,
            sample_steps,
            samples: Vec::new(),
        })
    }
    pub(super) fn speaker(&self, voice: u16) -> Result<usize> {
        voice
            .checked_sub(1)
            .and_then(|i| self.levels.get(usize::from(i)).copied().flatten())
            .map(|level| level.group)
            .with_context(|| format!("LUCA voice {voice} has no speaker"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(masks: &[u32]) -> Vec<u8> {
        let mut data = vec![];
        data.extend(27u32.to_le_bytes());
        data.extend(3u32.to_le_bytes());
        for i in 0..27 {
            data.extend(if i < 5 {
                &b"ja\0en\0zh\0"[..]
            } else {
                &b"ja\\child\0en\0\0"[..]
            });
        }
        for (base, words) in [(65000u32, &[0u32; 6][..]), (1, masks)] {
            let count = words.len() as u32;
            data.extend(base.to_le_bytes());
            data.extend(count.to_le_bytes());
            data.extend(vec![0; words.len()]);
            data.extend((4 * count).to_le_bytes());
            for mask in words {
                data.extend(mask.to_le_bytes());
            }
            data.extend((2 * count).to_le_bytes());
            data.extend(vec![0; words.len() * 2]);
        }
        data
    }

    #[test]
    fn child_ids_retain_their_own_gain_inside_misc() {
        let mut children = [1.; 22];
        children[0] = 0.25;
        children[21] = 0.5;
        let mut raw = table(&[1 << 5, 1 << 26]);
        let profile = Speakers::parse(&raw, 2, Language::English, &children).unwrap();
        for (i, gain) in [0.25, 0.5].into_iter().enumerate() {
            let level = profile.levels[i].unwrap();
            assert_eq!((level.group, level.gain), (4, gain));
        }
        let split = raw.iter().position(|&b| b == b'\\').unwrap();
        raw[split - 1] = b'x';
        assert!(Speakers::parse(&raw, 2, Language::English, &children).is_err());
    }

    #[test]
    fn speaker_names_and_masks_require_the_exact_voice_directory() {
        let raw = table(&[1, 2, 4, 8, 32, 1 << 26, u32::MAX]);
        for (language, label) in [
            (Language::English, "en"),
            (Language::Japanese, "ja"),
            (Language::SimplifiedChinese, "zh"),
        ] {
            let profile = Speakers::parse(&raw, 7, language, &[1.; 22]).unwrap();
            assert!(profile.labels.iter().all(|n| n == label));
            for (i, speaker) in [0, 1, 2, 3, 4, 4].into_iter().enumerate() {
                assert_eq!(profile.speaker(i as u16 + 1).unwrap(), speaker);
            }
            for id in [0, 7, 8] {
                assert!(profile.speaker(id).is_err());
            }
        }
        for len in 0..raw.len() {
            assert!(Speakers::parse(&raw[..len], 7, Language::English, &[1.; 22]).is_err());
        }
        for mask in [0, 3, 1 << 27] {
            assert!(Speakers::parse(&table(&[mask]), 1, Language::English, &[1.; 22]).is_err());
        }
        assert!(Speakers::parse(&raw, 6, Language::English, &[1.; 22]).is_err());
    }
}
