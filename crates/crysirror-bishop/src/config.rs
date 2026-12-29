// SPDX-License-Identifier: MIT
//! The adapter's configuration face (07.4): BGM/SE/voice gain and text speed.
//!
//! **Declared rewrite — not a restoration.** The retail title body carries no
//! option site and the label table names no `config` label
//! ([`crate::title_scene`] module docs), so no script-provided configuration
//! screen exists. The engine's own settings UI is inside the packed image and
//! not readable (`system_config_ex.layout` is layout text, not the title), so
//! the fields below are the adapter's own declared state and the persisted
//! file is the adapter's own format. The three gains map onto the shared
//! `Command::SetAudioGain` surface on the BGM/SE/voice channels
//! ([`crate::audio`]); the text-speed value is carried and displayed but the
//! native effect of a speed setting is unobserved, so it is not claimed as a
//! timing contract.
//!
//! Storage: `bishop/config/settings.json` on the client Save mount, written
//! through the shared `ClientStorage::write_atomic` (temporary file, fsync,
//! rename). A missing file is the default settings; an unreadable or invalid
//! file is a named diagnostic and the caller keeps the defaults rather than
//! silently accepting a corrupt configuration.

use anyhow::{Context, Result, ensure};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::HostServices;
use crysirror_core::state::ClientId;
use serde::{Deserialize, Serialize};

/// The adapter's settings path on the client Save mount.
pub const CONFIG_PATH: &str = "bishop/config/settings.json";
/// The BGM-gain row of the settings screen.
pub const ROW_BGM: usize = 0;
/// The SE-gain row of the settings screen.
pub const ROW_SE: usize = 1;
/// The voice-gain row of the settings screen.
pub const ROW_VOICE: usize = 2;
/// The text-speed row of the settings screen.
pub const ROW_TEXT_SPEED: usize = 3;
/// Number of settings rows, in display order.
pub const ROWS: usize = 4;
/// Lowest accepted gain (silence).
pub const GAIN_MIN: u8 = 0;
/// Highest accepted gain (full volume).
pub const GAIN_MAX: u8 = 100;
/// One direction-key step on a gain row.
pub const GAIN_STEP: u8 = 5;
/// Lowest accepted text-speed value.
pub const TEXT_SPEED_MIN: u8 = 0;
/// Highest accepted text-speed value.
pub const TEXT_SPEED_MAX: u8 = 100;
/// One direction-key step on the text-speed row.
pub const TEXT_SPEED_STEP: u8 = 5;
/// Text speed a fresh profile starts with (mid-scale).
pub const DEFAULT_TEXT_SPEED: u8 = 50;

/// One settings row's display caption (adapter string table, like the title
/// captions; not script text).
pub fn row_caption(row: usize) -> &'static str {
    match row {
        ROW_BGM => "BGM 音量",
        ROW_SE => "SE 音量",
        ROW_VOICE => "语音音量",
        ROW_TEXT_SPEED => "文本速度",
        _ => "?",
    }
}

/// The shared audio channel a gain row addresses, if the row is a gain row.
pub fn row_channel(row: usize) -> Option<u32> {
    match row {
        ROW_BGM => Some(crate::audio::BGM_CHANNEL),
        ROW_SE => Some(crate::audio::SE_CHANNEL),
        ROW_VOICE => Some(crate::audio::VOICE_CHANNEL),
        _ => None,
    }
}

/// The adapter's persisted settings (schema 1, JSON).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub bgm_gain: u8,
    pub se_gain: u8,
    pub voice_gain: u8,
    pub text_speed: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            bgm_gain: GAIN_MAX,
            se_gain: GAIN_MAX,
            voice_gain: GAIN_MAX,
            text_speed: DEFAULT_TEXT_SPEED,
        }
    }
}

impl Settings {
    /// Rejects a value outside the declared ranges. The persisted file is
    /// untrusted input, so every field is checked before it reaches the
    /// shared mixer.
    pub fn validate(&self) -> Result<()> {
        for (name, value) in [
            ("bgm_gain", self.bgm_gain),
            ("se_gain", self.se_gain),
            ("voice_gain", self.voice_gain),
        ] {
            ensure!(
                (GAIN_MIN..=GAIN_MAX).contains(&value),
                "Bishop settings `{name}` is {value}, outside {GAIN_MIN}..={GAIN_MAX}"
            );
        }
        ensure!(
            (TEXT_SPEED_MIN..=TEXT_SPEED_MAX).contains(&self.text_speed),
            "Bishop settings `text_speed` is {}, outside {TEXT_SPEED_MIN}..={TEXT_SPEED_MAX}",
            self.text_speed
        );
        Ok(())
    }

    /// One row's value.
    pub fn value(&self, row: usize) -> Option<u8> {
        match row {
            ROW_BGM => Some(self.bgm_gain),
            ROW_SE => Some(self.se_gain),
            ROW_VOICE => Some(self.voice_gain),
            ROW_TEXT_SPEED => Some(self.text_speed),
            _ => None,
        }
    }

    /// Writes one row's value, clamped to the row's declared range.
    pub fn set_value(&mut self, row: usize, value: u8) -> Result<()> {
        match row {
            ROW_BGM => self.bgm_gain = value.min(GAIN_MAX),
            ROW_SE => self.se_gain = value.min(GAIN_MAX),
            ROW_VOICE => self.voice_gain = value.min(GAIN_MAX),
            ROW_TEXT_SPEED => self.text_speed = value.min(TEXT_SPEED_MAX),
            _ => anyhow::bail!(
                "Bishop settings row {row} is outside the {ROWS} declared rows"
            ),
        }
        Ok(())
    }

    /// One row's step for a direction key.
    pub fn step(row: usize) -> u8 {
        if row == ROW_TEXT_SPEED {
            TEXT_SPEED_STEP
        } else {
            GAIN_STEP
        }
    }

    /// A gain value as the shared mixer's milli-gain (`0..=1000`).
    pub fn gain_milli(value: u8) -> u16 {
        u16::from(value.min(GAIN_MAX)) * 10
    }
}

/// The settings file path on the client Save mount.
pub fn settings_path() -> Result<VfsPath> {
    Ok(VfsPath::new(Mount::Save, CONFIG_PATH)?)
}

/// Reads the persisted settings. A missing file is the default profile (the
/// first run writes it on close); an unreadable, over-sized, malformed or
/// out-of-range file fails by name.
pub fn load(host: &mut dyn HostServices, client: ClientId) -> Result<Settings> {
    let path = settings_path()?;
    let storage = host.storage(client)?;
    match storage.read(&path) {
        Ok(bytes) => {
            ensure!(
                bytes.len() <= 64 << 10,
                "Bishop settings file is {} B, over the 64 KiB limit",
                bytes.len()
            );
            let settings: Settings = serde_json::from_slice(&bytes)
                .context("Bishop settings file is not a schema-1 settings document")?;
            settings.validate()?;
            Ok(settings)
        }
        Err(crysirror_core::Error::NotFound) => Ok(Settings::default()),
        Err(error) => Err(error.into()),
    }
}

/// Writes the settings through the shared atomic commit.
pub fn store(host: &mut dyn HostServices, client: ClientId, settings: &Settings) -> Result<()> {
    settings.validate()?;
    let path = settings_path()?;
    let bytes = serde_json::to_vec(settings).context("Bishop settings payload")?;
    let storage = host.storage(client)?;
    storage.write_atomic(&path, &bytes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_clamp_and_map_to_milli_gain() {
        let mut settings = Settings::default();
        assert_eq!(settings.value(ROW_BGM), Some(100));
        settings.set_value(ROW_BGM, 200).unwrap();
        assert_eq!(settings.bgm_gain, GAIN_MAX, "the row clamps to 100");
        assert_eq!(Settings::gain_milli(0), 0);
        assert_eq!(Settings::gain_milli(100), 1000);
        assert_eq!(Settings::gain_milli(255), 1000, "out-of-range clamps");
        assert_eq!(Settings::step(ROW_TEXT_SPEED), TEXT_SPEED_STEP);
        assert_eq!(Settings::step(ROW_SE), GAIN_STEP);
        assert!(settings.validate().is_ok());
    }

    #[test]
    fn settings_path_is_the_adapter_namespace() {
        let path = settings_path().unwrap();
        assert_eq!(path.mount(), Mount::Save);
        assert_eq!(path.relative(), CONFIG_PATH);
    }

    #[test]
    fn invalid_rows_fail_by_name() {
        let mut settings = Settings::default();
        let error = settings.set_value(ROWS, 1).unwrap_err();
        assert!(
            error.to_string().contains("outside the 4 declared rows"),
            "{error}"
        );
        let corrupt = Settings {
            bgm_gain: GAIN_MAX + 1,
            ..Settings::default()
        };
        let error = corrupt.validate().unwrap_err();
        assert!(error.to_string().contains("bgm_gain"), "{error}");
        let corrupt = Settings {
            text_speed: TEXT_SPEED_MAX + 1,
            ..Settings::default()
        };
        assert!(corrupt.validate().is_err());
        settings
            .set_value(ROW_BGM, 1)
            .expect("a declared row accepts an in-range value");
        assert!(settings.validate().is_ok());
    }
}
