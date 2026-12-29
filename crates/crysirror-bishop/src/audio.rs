// SPDX-License-Identifier: MIT
//! Bishop audio: the BGM/SE/voice volumes, their entry names and the shared
//! `Command::PlayAudio`/`StopAudio`/`SetAudioGain` surface.
//!
//! ## Measured facts
//!
//! The shipped `data/` volumes carry the audio assets as Ogg Vorbis entries:
//!
//! | Volume | Entries | Names |
//! | --- | ---: | --- |
//! | `data/bgm.bsa` | 17 | `bgm01.ogg` … `bgm17.ogg` at the root |
//! | `data/sesys.bsa` | 4 | `achievement.ogg`, `cancel.ogg`, `check.ogg`, `done.ogg` |
//! | `data/Voice01.bsa` … `Voice05.bsa` | 2,560–3,327 | `<second field>/<stem>.ogg`, e.g. `03999/03_03999_008.ogg` |
//! | `data/VoiceETC.bsa` | 544 | one extra leading group directory, e.g. `06/00002/06_00002_001.ogg` |
//!
//! The script stages the *stem* (descriptor 2/3 name) as the command argument:
//! `0x2C` = BGM names (`bgm04`), `0x2E` = SE names (`se09232`), `0x30` = voice
//! names (`03_03999_008`). Measured over the whole `bsxx.dat` sample: 452 BGM
//! sites, 811 SE sites, 1,432 voice sites. The SE names are not in the shipped
//! `sesys.bsa` (only the four system sounds are), so a name that does not
//! resolve is a recorded, visible miss rather than a fatal session stop.
//!
//! ## Mounting
//!
//! Every configured `*.bsa` whose file name is one of the audio volumes is
//! opened through the shared [`FormatRegistry`] (`bishop/bsa`) and published as
//! an [`ArchiveMount`] at the asset-root mount point, so an entry is addressable
//! as an ordinary `Mount::Asset` path. The mount is what the host mixer reads
//! when it decodes a `PlayAudio` asset; nothing is extracted to disk. All
//! volumes mount at the root because the native indexes already namespace their
//! entries (`bgm*.ogg`, the four system sounds, and the `<group>/<stem>.ogg`
//! voice directories), and the newest mount never hides another volume's
//! entries.
//!
//! ## Channel family
//!
//! One shared mixer channel per family: BGM channel 0, SE channel 1, voice
//! channel 2. This is a port decision, not a native measurement (the engine's
//! own channel count is not in the readable image); it matches the shared
//! convention other adapters use ([`crate::audio::AudioRole::channel`]).
//!
//! The opcodes that reach these channels are `0x2C`/`0x2D` (BGM play/stop),
//! `0x2E`/`0x2F` (looping SE start/stop) and `0x30`/`0x31` (looping voice
//! start/stop); the one-shot effect is `0x32`, and message voices start from
//! `0x1D`. The
//! per-opcode argument evidence and the declared parts of the mapping live in
//! [`crate::vm`] ("Compact command mapping"). `audio` records what
//! stays declared.

use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{AssetReader, HostServices, MemoryAssetReader},
    state::{AudioVoice, ClientId, Command},
};
use crysirror_resource::{ArchiveMount, DecodeContext, FormatRegistry};
use std::{
    collections::BTreeMap,
    sync::Arc,
};

/// Shared mixer channel of the BGM family.
pub const BGM_CHANNEL: u32 = 0;
/// Shared mixer channel of the SE family.
pub const SE_CHANNEL: u32 = 1;
/// Shared mixer channel of the voice family.
pub const VOICE_CHANNEL: u32 = 2;
/// Channel count the machine tracks for the fade-target guard.
pub const AUDIO_CHANNELS: usize = 3;
/// Bound on the recorded resolution misses (one entry per distinct miss).
pub const MISS_LIMIT: usize = 64;
/// Full gain the adapter submits for a native play; the native fade is a
/// channel-ramp policy the shared command surface does not carry.
pub const FULL_GAIN: u16 = 1000;

/// The three audio families and their shared channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AudioRole {
    Bgm,
    Se,
    Voice,
}

impl AudioRole {
    /// Every role, in channel order.
    pub const ALL: [Self; AUDIO_CHANNELS] = [Self::Bgm, Self::Se, Self::Voice];

    /// The shared mixer channel this family owns (port policy, not a native
    /// measurement; see the module docs).
    pub fn channel(self) -> u32 {
        match self {
            Self::Bgm => BGM_CHANNEL,
            Self::Se => SE_CHANNEL,
            Self::Voice => VOICE_CHANNEL,
        }
    }

    /// Diagnostic label used by the miss/error text.
    pub fn label(self) -> &'static str {
        match self {
            Self::Bgm => "BGM",
            Self::Se => "SE",
            Self::Voice => "voice",
        }
    }
}

/// Whether one audio opcode plays a family or stops it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioAction {
    Play,
    Stop,
}

/// The six audio opcodes, in family order. Adjacent pairs are play/stop: the
/// stop handlers clear the family's current entry and take a fade/argument the
/// play handler does not (`0x2D` sets the BGM entry word to -1).
pub const AUDIO_COMMANDS: [(u8, AudioRole, AudioAction); 6] = [
    (0x2C, AudioRole::Bgm, AudioAction::Play),
    (0x2D, AudioRole::Bgm, AudioAction::Stop),
    (0x2E, AudioRole::Se, AudioAction::Play),
    (0x2F, AudioRole::Se, AudioAction::Stop),
    (0x30, AudioRole::Voice, AudioAction::Play),
    (0x31, AudioRole::Voice, AudioAction::Stop),
];

/// The family/action an opcode names, if it is one of the six audio commands.
pub fn audio_command(op: u8) -> Option<(AudioRole, AudioAction)> {
    AUDIO_COMMANDS
        .iter()
        .find(|(code, _, _)| *code == op)
        .map(|(_, role, action)| (*role, *action))
}

/// One mounted audio volume, for diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioArchive {
    pub source: String,
    pub role: AudioRole,
    pub entries: usize,
}

/// The audio entry index of one session.
///
/// Keys are the lower-cased entry stems (`bgm04`, `se09232`,
/// `03_03999_008`); the values are the canonical `Mount::Asset` paths of the
/// mounted archive entries. A lookup strips an optional `.ogg`/`.wav` suffix
/// and ignores the case of the stem, so a native name written in another case
/// still resolves.
#[derive(Clone, Debug, Default)]
pub struct AudioCatalog {
    assets: BTreeMap<String, VfsPath>,
    archives: Vec<AudioArchive>,
    diagnostics: Vec<String>,
    misses: Vec<String>,
}

impl AudioCatalog {
    /// Opens every audio volume named by `archives` and publishes it at the
    /// asset root. Non-audio volumes are skipped; an audio volume that fails
    /// to open or mount fails the call by name, because the declared volume is
    /// present in the install and a session without it would be silent.
    pub fn mount(
        client: ClientId,
        host: &mut dyn HostServices,
        archives: &[String],
    ) -> Result<Self> {
        let mut catalog = Self::default();
        let mut registry = FormatRegistry::default();
        crate::archive::register_formats(&mut registry)?;
        let context = DecodeContext::new(client);
        for source in archives {
            let Some(role) = role_of_volume(source) else {
                continue;
            };
            let path = VfsPath::new(Mount::Asset, source)?;
            // Prefer the capability stream (`open_read`); a host without one
            // falls back to the bounded in-memory asset stream. Neither path
            // materialises a whole voice volume when streaming storage exists.
            let reader: Arc<dyn AssetReader> = match host.storage(client) {
                Ok(storage) => storage
                    .open_read(&path)
                    .or_else(|error| match error {
                        crysirror_core::Error::Unsupported(_) => storage.open_asset(&path),
                        other => Err(other),
                    })
                    .with_context(|| format!("Bishop audio volume `{source}`"))?,
                Err(crysirror_core::Error::Unsupported(_)) => {
                    let bytes = host
                        .read(client, &path)
                        .with_context(|| format!("Bishop audio volume `{source}`"))?;
                    Arc::new(MemoryAssetReader(Arc::from(bytes)))
                }
                Err(other) => {
                    return Err(other).with_context(|| format!("Bishop audio volume `{source}`"));
                }
            };
            let (_, archive) = registry
                .open(reader, Some(crate::archive::FORMAT_ID), &context)
                .with_context(|| format!("Bishop audio volume `{source}` index"))?;
            let entries = archive.entries().len();
            for entry in archive.entries() {
                let Some(key) = entry_key(&entry.path) else {
                    catalog.diagnostics.push(format!(
                        "audio volume `{source}` entry {:?} has no Ogg/WAV suffix; it is not an \
                         audio name",
                        entry.path
                    ));
                    continue;
                };
                let asset = VfsPath::new(Mount::Asset, &entry.path)
                    .with_context(|| format!("audio entry {:?}", entry.path))?;
                if let Some(previous) = catalog.assets.insert(key.clone(), asset) {
                    catalog.diagnostics.push(format!(
                        "audio volumes carry two entries for stem `{key}`; `{}` stays first and \
                         `{}` is shadowed",
                        previous.relative(),
                        entry.path
                    ));
                }
            }
            catalog.archives.push(AudioArchive {
                source: source.clone(),
                role,
                entries,
            });
            let mount = ArchiveMount::new(archive, context.clone())
                .with_context(|| format!("Bishop audio volume `{source}` mount"))?;
            host.mount_asset_provider(client, "", Arc::new(mount))
                .with_context(|| format!("Bishop audio volume `{source}` publication"))?;
        }
        Ok(catalog)
    }

    /// The mounted audio volumes, in mount order.
    pub fn archives(&self) -> &[AudioArchive] {
        &self.archives
    }

    /// Mount-time diagnostics (non-audio entries, duplicate stems).
    pub fn diagnostics(&self) -> &[String] {
        &self.diagnostics
    }

    /// The recorded resolution misses, one per distinct name.
    pub fn misses(&self) -> &[String] {
        &self.misses
    }

    /// Whether any audio volume is mounted.
    pub fn is_empty(&self) -> bool {
        self.archives.is_empty()
    }

    /// Resolves one native name to its mounted asset path.
    ///
    /// The native name is a bare stem (`bgm04`); an optional `.ogg`/`.wav`
    /// suffix and any path prefix are accepted and stripped. The lookup is
    /// case-insensitive over the lower-cased stems. A miss is recorded once in
    /// [`misses`](Self::misses) and fails by name; the caller decides whether a
    /// miss is fatal (it is not for a script audio command: the flow keeps
    /// running and the miss stays visible).
    pub fn resolve(&mut self, role: AudioRole, name: &str) -> Result<VfsPath> {
        let Some(key) = lookup_key(name) else {
            let message = format!(
                "Bishop {} name {name:?} is empty or carries no stem; no audio entry can match \
                 it",
                role.label()
            );
            self.record_miss(&message);
            bail!("{message}");
        };
        if let Some(asset) = self.assets.get(&key) {
            return Ok(asset.clone());
        }
        let mounted = if self.archives.is_empty() {
            "no audio volume is declared or mounted".to_string()
        } else {
            self.archives
                .iter()
                .map(|archive| archive.source.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let message = format!(
            "Bishop {} name `{name}` (stem `{key}`) does not resolve to any mounted audio entry; \
             mounted volumes: {mounted}",
            role.label()
        );
        self.record_miss(&message);
        bail!("{message}");
    }

    /// Resolves one name and builds its `PlayAudio` command at full gain.
    pub fn play_command(&mut self, role: AudioRole, name: &str, looping: bool) -> Result<Command> {
        let asset = self.resolve(role, name)?;
        Ok(Command::PlayAudio {
            channel: role.channel(),
            voice: AudioVoice {
                asset,
                looping,
                gain_milli: FULL_GAIN,
            },
        })
    }

    /// The shared stop command of one family.
    pub fn stop_command(role: AudioRole) -> Command {
        Command::StopAudio {
            channel: role.channel(),
        }
    }

    /// The shared gain command of one family. The shared model rejects gains
    /// above 1000, so the value is validated here instead of failing a batch.
    pub fn gain_command(role: AudioRole, gain_milli: u16) -> Result<Command> {
        ensure!(
            gain_milli <= FULL_GAIN,
            "Bishop {} gain {gain_milli} is outside the shared 0..={FULL_GAIN} per-mille range",
            role.label()
        );
        Ok(Command::SetAudioGain {
            channel: role.channel(),
            gain_milli,
        })
    }

    fn record_miss(&mut self, message: &str) {
        if self.misses.iter().any(|known| known == message) {
            return;
        }
        if self.misses.len() >= MISS_LIMIT {
            return;
        }
        self.misses.push(message.to_owned());
    }
}

/// The audio family one configured volume serves, decided by its file name.
///
/// `data/bgm.bsa` is BGM, `data/sesys.bsa` the system SE bank and every
/// `Voice<NN>.bsa`/`VoiceETC.bsa` the voice bank. Anything else (graphics,
/// `define.bsa`, `embed.bsa`) is not an audio volume and is skipped.
pub fn role_of_volume(source: &str) -> Option<AudioRole> {
    let name = source
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or(source)
        .to_ascii_lowercase();
    match name.as_str() {
        "bgm.bsa" => Some(AudioRole::Bgm),
        "sesys.bsa" => Some(AudioRole::Se),
        _ => {
            let stem = name.strip_suffix(".bsa")?;
            let voice = stem.strip_prefix("voice")?;
            (!voice.is_empty()
                && (voice == "etc" || voice.chars().all(|c| c.is_ascii_digit())))
                .then_some(AudioRole::Voice)
        }
    }
}

/// The lower-cased stem of one archive entry when it is an Ogg/WAV entry.
///
/// Unlike a native name, an archive entry must carry the audio extension: the
/// catalog never indexes a non-audio file as playable.
fn entry_key(path: &str) -> Option<String> {
    let name = path.rsplit('/').next()?;
    let (stem, extension) = name.rsplit_once('.')?;
    (extension.eq_ignore_ascii_case("ogg") || extension.eq_ignore_ascii_case("wav"))
        .then_some(stem)
        .filter(|stem| !stem.is_empty())
        .map(str::to_ascii_lowercase)
}

/// The stem of a native/entry name, with an optional `.ogg`/`.wav` suffix and
/// any path prefix stripped.
fn audio_stem(name: &str) -> Option<&str> {
    let stem = match name.rsplit_once('.') {
        Some((stem, extension))
            if extension.eq_ignore_ascii_case("ogg") || extension.eq_ignore_ascii_case("wav") =>
        {
            stem
        }
        Some(_) => return None,
        None => name,
    };
    (!stem.is_empty()).then_some(stem)
}

/// The case-insensitive lookup key of one native name.
fn lookup_key(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let base = name
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or(name);
    audio_stem(base).map(str::to_ascii_lowercase)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_names_select_the_audio_families() {
        assert_eq!(role_of_volume("data/bgm.bsa"), Some(AudioRole::Bgm));
        assert_eq!(role_of_volume("data/sesys.bsa"), Some(AudioRole::Se));
        assert_eq!(role_of_volume("data/Voice01.bsa"), Some(AudioRole::Voice));
        assert_eq!(role_of_volume("data/VoiceETC.bsa"), Some(AudioRole::Voice));
        assert_eq!(role_of_volume("data/Graphics.bsa"), None);
        assert_eq!(role_of_volume("data/define.bsa"), None);
        assert_eq!(role_of_volume("data/embed.bsa"), None);
    }

    #[test]
    fn stems_strip_extensions_and_paths_case_insensitively() {
        assert_eq!(lookup_key("bgm04").as_deref(), Some("bgm04"));
        assert_eq!(lookup_key("BGM04.OGG").as_deref(), Some("bgm04"));
        assert_eq!(lookup_key("se09232.wav").as_deref(), Some("se09232"));
        assert_eq!(
            lookup_key("sound\\voice\\03_03999_008").as_deref(),
            Some("03_03999_008")
        );
        assert_eq!(lookup_key("   ").as_deref(), None);
        assert_eq!(entry_key("03999/03_03999_008.ogg").as_deref(), Some("03_03999_008"));
        assert_eq!(entry_key("readme.txt").as_deref(), None);
    }

    #[test]
    fn a_miss_is_named_and_bounded() {
        let mut catalog = AudioCatalog::default();
        let error = catalog
            .resolve(AudioRole::Bgm, "bgm99")
            .expect_err("no volume is mounted");
        assert!(format!("{error:#}").contains("bgm99"), "{error:#}");
        assert!(format!("{error:#}").contains("audio"));
        assert_eq!(catalog.misses().len(), 1);
        // A repeat of the same miss is not recorded twice.
        let _ = catalog.resolve(AudioRole::Bgm, "bgm99");
        assert_eq!(catalog.misses().len(), 1);
    }

    #[test]
    fn stop_and_gain_commands_hold_the_channel_family() {
        assert_eq!(
            AudioCatalog::stop_command(AudioRole::Bgm),
            Command::StopAudio {
                channel: BGM_CHANNEL
            }
        );
        assert_eq!(
            AudioCatalog::stop_command(AudioRole::Se),
            Command::StopAudio {
                channel: SE_CHANNEL
            }
        );
        assert_eq!(
            AudioCatalog::stop_command(AudioRole::Voice),
            Command::StopAudio {
                channel: VOICE_CHANNEL
            }
        );
        assert_eq!(
            AudioCatalog::gain_command(AudioRole::Se, 250).expect("a legal gain"),
            Command::SetAudioGain {
                channel: SE_CHANNEL,
                gain_milli: 250
            }
        );
        assert!(AudioCatalog::gain_command(AudioRole::Voice, 1001).is_err());
    }
}
