// SPDX-License-Identifier: MPL-2.0
//! Player controls from Harmonia FHD MANUAL 11–12. Mixer gain belongs
//! to the player. The script's channel gain is part of the saved scene.
use super::*;
use crate::save::options::{Options, Profile};
use crysirror_core::service::{AudioMixGroupSettings, AudioRequest, ClientStorage};

#[derive(Clone, Copy)]
#[repr(usize)]
pub(super) enum Group {
    Master,
    Music,
    Effects,
    Dialogue,
    System,
}
impl Group {
    pub(super) const ALL: [Self; 5] = [
        Self::Master,
        Self::Music,
        Self::Effects,
        Self::Dialogue,
        Self::System,
    ];

    pub(super) fn gain(self, level: u8) -> f32 {
        Options::group_gain(self as usize, level)
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Master => "luca.master",
            Self::Music => "luca.music",
            Self::Effects => "luca.effects",
            Self::Dialogue => "luca.dialogue",
            Self::System => "luca.system",
        }
    }
}

// Win64 0x2F07C3..0x2F0DA6. The host uses linear gain.
pub(super) const STEPS: u8 = 16;
pub(super) const DEFAULT_LEVELS: [u8; 5] = [13, 7, 5, 14, 6];

// Win64 0x5BE40 writes factory trims independently of the editable
// levels at +0x17C. 0x152D17 multiplies both. Misc is the parent of
// roles 5..26, whose individual factory trims are unity.
fn speaker_gain(index: usize, level: u8) -> f32 {
    let trim = [0x7000, 0x8000, 0x7800, 0x8000, 0x8000][index];
    f32::from(level) / f32::from(STEPS) * trim as f32 / 32768.
}

#[derive(Clone)]
pub(super) struct Settings {
    pub config: Config,
    pub profile: Option<Profile>,
    pub levels: [u8; Group::ALL.len()],
    pub speakers: [u8; speakers::GROUPS.len()],
    pub fonts: Option<font::Source>,
    pub styles: [u8; 2],
    pub text: TextOptions,
    pub keep_voice: bool,
    pub skip_read_only: bool,
}

impl Settings {
    pub(super) fn new(config: Config) -> Self {
        Self {
            profile: None,
            fonts: None,
            styles: [0; 2],
            // Direct-entry projects have no native option file or UI.
            // Preserve instant publication for these existing callers.
            text: if config.title {
                TextOptions::default()
            } else {
                TextOptions {
                    speed: 0,
                    ..Default::default()
                }
            },
            skip_read_only: config.title,
            levels: if config.title {
                DEFAULT_LEVELS
            } else {
                [STEPS; Group::ALL.len()]
            },
            config,
            speakers: [STEPS; speakers::GROUPS.len()],
            keep_voice: false,
        }
    }

    pub(super) fn style_index(&self) -> usize {
        usize::from(self.config.language == Language::SimplifiedChinese)
    }

    pub(super) fn style(&self) -> u8 {
        self.styles[self.style_index()]
    }

    pub(super) fn set_style(&mut self, value: u8) {
        self.styles[self.style_index()] = value;
    }

    fn options(&self) -> Options {
        Options {
            styles: self.styles,
            text: self.text,
            levels: self.levels,
            speakers: self.speakers,
            base: self.config.auto_timing.base,
            per_unit: self.config.auto_timing.per_unit,
            keep_voice: self.keep_voice,
            skip_read_only: self.skip_read_only,
        }
    }

    pub(super) fn load(&mut self, storage: &dyn ClientStorage) -> Result<()> {
        if self.config.title {
            let profile = Profile::open(storage, self.options())?;
            let v = profile.options;
            self.styles = v.styles;
            self.text = v.text;
            self.levels = v.levels;
            self.speakers = v.speakers;
            self.config.auto_timing = AutoTiming {
                base: v.base,
                per_unit: v.per_unit,
            };
            self.keep_voice = v.keep_voice;
            self.skip_read_only = v.skip_read_only;
            self.profile = Some(profile);
        }
        Ok(())
    }

    pub(super) fn save(
        &self,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
    ) -> Result<Option<Task<Profile>>> {
        let Some(profile) = &self.profile else {
            return Ok(None);
        };
        let options = self.options();
        if options == profile.options {
            return Ok(None);
        }
        let profile = profile.clone();
        let language = self.config.language;
        let storage = host.storage(client)?;
        Ok(Some(pool.spawn(move |cancel| {
            DecodeContext::new(client)
                .with_cancellation(cancel)
                .check_cancelled()?;
            profile.write(storage.as_ref(), options, language)
        })?))
    }

    pub(super) fn install(&self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        // Register parents before children, once at boot. The host keeps
        // this graph across channel replacement during a staged restore.
        let base = Group::ALL.map(|g| {
            (
                g.name(),
                (!matches!(g, Group::Master)).then_some(Group::Master.name()),
                g.gain(self.levels[g as usize]),
            )
        });
        let speakers = speakers::GROUPS
            .into_iter()
            .zip(self.speakers)
            .enumerate()
            .map(|(i, (name, level))| (name, Some(Group::Dialogue.name()), speaker_gain(i, level)));
        for (name, parent, gain) in base.into_iter().chain(speakers) {
            host.submit_audio(
                client,
                AudioRequest::SetMixGroup {
                    name: name.into(),
                    settings: AudioMixGroupSettings {
                        parent: parent.map(str::to_owned),
                        gain,
                        muted: false,
                    },
                    fade_ms: 0.,
                },
            )?;
        }
        Ok(())
    }

    pub(super) fn set_level(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        group: Group,
        level: u8,
    ) -> Result<()> {
        Self::adjust(
            host,
            client,
            group.name(),
            &mut self.levels[group as usize],
            level,
            group.gain(level),
        )
    }

    pub(super) fn set_speaker(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        i: usize,
        level: u8,
    ) -> Result<()> {
        Self::adjust(
            host,
            client,
            speakers::GROUPS[i],
            &mut self.speakers[i],
            level,
            speaker_gain(i, level),
        )
    }

    fn adjust(
        host: &mut dyn HostServices,
        client: ClientId,
        name: &str,
        current: &mut u8,
        level: u8,
        gain: f32,
    ) -> Result<()> {
        ensure!(level <= STEPS, "invalid LUCA volume level");
        if *current != level {
            host.submit_audio(
                client,
                AudioRequest::SetMixGroupGain {
                    name: name.into(),
                    gain,
                    fade_ms: 20.,
                },
            )?;
            *current = level;
        }
        Ok(())
    }
}

// Win64 0x2D4732 initializes the same 20 packed colors for all
// three languages. RGB values after interpolation and normalization.
pub(super) const READ_PALETTE: [[u8; 3]; 20] = [
    [255, 255, 70],
    [212, 255, 88],
    [169, 255, 106],
    [125, 255, 124],
    [82, 255, 142],
    [94, 252, 186],
    [98, 235, 220],
    [103, 216, 250],
    [98, 188, 255],
    [129, 177, 255],
    [157, 168, 255],
    [185, 159, 255],
    [213, 150, 255],
    [255, 144, 246],
    [255, 143, 209],
    [255, 141, 173],
    [255, 142, 142],
    [255, 170, 124],
    [255, 199, 106],
    [255, 227, 88],
];

impl TextOptions {
    pub(super) fn ink(self, read: bool) -> [u8; 4] {
        if read && self.mark_read {
            let [r, g, b] = READ_PALETTE[self.color as usize];
            [r, g, b, 255]
        } else {
            [255; 4]
        }
    }
}
