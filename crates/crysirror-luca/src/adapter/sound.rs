// SPDX-License-Identifier: MPL-2.0
//! Harmonia Win64 presentation cases 81 and 87. Only accept observed
//! unit-gain layouts. Other gain/position controls need explicit handling.
use super::*;
use crysirror_core::service::{
    AudioParameters, AudioRequest, EncodedAudio, PcmBus, PreparedAudioChannels,
};
use std::ops::Range;
const MUSIC: u32 = 1;
pub(super) const BATTLE_VOICE: u32 = FX + 15;
const FX: u32 = 2;
const COUNT: u32 = 24;
// The Win64 music owner has sixteen voices. Channels 26 and 27
// belong to the menu. Only channel 1 participates in script saves.
const OUTGOING: Range<u32> = 28..43;

const SAVED_FX: u32 = 16;

pub(super) enum Wait {
    Start(u32),
    MusicSwap(u32, f32),
    Effect {
        channels: Range<u32>,
        source: Option<u32>,
    },
    Count {
        channels: Range<u32>,
        end_ms: u64,
    },
    Fade(Range<u32>),
}

// Keep the script's correction selector separate from mixer gain so
// saves never bake in the PAK level or the user's volume settings.
pub(super) struct Track {
    id: u32,
    secondary_gain: f32,
}

impl Track {
    fn new(id: u32) -> Self {
        Self {
            id,
            secondary_gain: 0.,
        }
    }
}

pub(super) enum Sound {
    EndMusicFades,
    Gain {
        channels: Range<u32>,
        gain: f32,
        fade_ms: f32,
    },
    Wait(Wait),
    Count {
        channels: Range<u32>,
        ticks: i16,
    },
    Play {
        // A negative SE index asks the owner for a free temporary slot.
        channel: Option<u32>,
        track: Track,
        source: EncodedAudio,
        parameters: AudioParameters,
    },
    Stop {
        channels: Range<u32>,
        source: Option<u32>,
        fade_ms: f32,
    },
}

// 0x189E40 cases 89 and 91 read a signed byte defaulting to zero.
// Out-of-bank positive indices fall through without holding the PC.
fn effect_range(index: i8, count: u32) -> Range<u32> {
    if index < 0 {
        FX..FX + count
    } else {
        let at = FX + index as u32;
        at..at + u32::from((index as u32) < count)
    }
}

fn fade(n: i16) -> Result<f32> {
    ensure!(n >= 0, "unsupported LUCA audio wait {n}");
    Ok(f32::from(n) * 1000. / 60.)
}

impl Sound {
    pub(super) fn battle_voice(clip: Clip) -> Self {
        Self::Play {
            channel: Some(BATTLE_VOICE),
            track: Track::new(0),
            source: clip.source,
            parameters: AudioParameters {
                bus: PcmBus::Voice,
                mix_group: Some(Group::Dialogue.name().into()),
                decode_gain: clip.gain,
                ..Default::default()
            },
        }
    }
    // LITBUS_WIN32 0x5164A0 case 5D. The VM resolves negative
    // selectors via their variable before applying the three-bit mask.
    pub(super) fn koep(
        mut args: &[u8],
        voices: &dyn crysirror_resource::Archive,
        effects: &dyn crysirror_resource::Archive,
        cx: &DecodeContext,
    ) -> Result<Self> {
        let slot = crate::script::word(&mut args)?;
        let id = i32::from_le_bytes(args.split_off(..4).context("short KOEP")?.try_into()?);
        let ch = FX + u32::from(slot & 7);
        if id == 0 {
            let ms = if args.is_empty() {
                0
            } else {
                crate::script::word(&mut args)?
            };
            ensure!(args.is_empty(), "trailing KOEP stop operands");
            return Ok(Self::Stop {
                channels: ch..ch + 1,
                source: None,
                fade_ms: fade((u32::from(ms) * 60 / 1000) as i16)?,
            });
        }
        ensure!(args.is_empty(), "trailing KOEP operands");
        if id < 0 {
            return Ok(Self::Wait(Wait::Effect {
                channels: ch..ch + 1,
                source: None,
            }));
        }
        let id = id as u32;
        let voice = id < 100000;
        let clip = Clip::load(if voice { voices } else { effects }, id, cx, 64 << 20)?;
        Ok(Self::Play {
            channel: (slot != 0).then_some(ch),
            track: Track::new(id),
            source: clip.source,
            parameters: AudioParameters {
                bus: if voice { PcmBus::Voice } else { PcmBus::Sfx },
                mix_group: Some(
                    if voice {
                        Group::Dialogue
                    } else {
                        Group::Effects
                    }
                    .name()
                    .into(),
                ),
                decode_gain: clip.gain,
                ..Default::default()
            },
        })
    }

    pub(super) fn control(opcode: u8, args: &[u8]) -> Result<Self> {
        match opcode {
            // Case 82 observes startup only. A gain or stop fade is
            // handled separately by the next opcode.
            0x6c if args.is_empty() => Ok(Self::Wait(Wait::Start(MUSIC))),
            0x6d if args.is_empty() => Ok(Self::Wait(Wait::Fade(MUSIC..MUSIC + 1))),
            0x70 if args.is_empty() => Ok(Self::EndMusicFades),
            0x72 => {
                // Case 88 uses signed words, unlike SE_WAIT's 32-bit filter.
                let (selector, ticks) = match args {
                    [] => (-1, 0),
                    &[a, b] => (i16::from_le_bytes([a, b]), 0),
                    &[a, b, c, d] => (i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d])),
                    _ => bail!("invalid LUCA SE stop operands"),
                };
                let (channels, source) = match selector {
                    ..=-1 => (FX + SAVED_FX..FX + COUNT, None),
                    0..=23 => (effect_range(selector as i8, COUNT), None),
                    24..=999 => (FX..FX, None),
                    _ => (FX..FX + COUNT, Some(selector as u32)),
                };
                Ok(Self::Stop {
                    channels,
                    source,
                    fade_ms: fade(ticks)?,
                })
            }
            0x73 => {
                let (index, id) = match args {
                    [] => (0, u32::MAX),
                    &[ch] => (ch, u32::MAX),
                    &[ch, a, b, c, d] => (ch, u32::from_le_bytes([a, b, c, d])),
                    _ => bail!("invalid LUCA SE_WAIT operands"),
                };
                Ok(Self::Wait(Wait::Effect {
                    channels: effect_range(index as i8, COUNT),
                    source: (id != u32::MAX).then_some(id),
                }))
            }
            0x74 => {
                let (index, ticks) = match args {
                    [] => (0, 0),
                    &[ch] => (ch, 0),
                    &[ch, a, b] => (ch, i16::from_le_bytes([a, b])),
                    _ => bail!("invalid LUCA SE_WAIT_COUNT operands"),
                };
                Ok(Self::Count {
                    channels: effect_range(index as i8, COUNT),
                    ticks,
                })
            }
            0x76 => {
                // 0x1911F4 passes a binary16 gain and an unsigned
                // duration to the music or persistent effect envelope.
                ensure!(
                    matches!(args.len(), 0..=2 | 4 | 6 | 8),
                    "invalid LUCA VOLUME length"
                );
                let mut fields = [0; 8];
                fields[..args.len()].copy_from_slice(args);
                let [bank, index, lo, hi, a, b, c, d] = fields;
                let gain = half::f16::from_le_bytes([lo, hi]).to_f32();
                let frames = u16::from_le_bytes([a, b]);
                ensure!(
                    (0.0..=1.).contains(&gain) && [c, d] == [0, 0],
                    "unsupported LUCA VOLUME control"
                );
                let channels = match bank {
                    0 => MUSIC..MUSIC + 1,
                    1 => effect_range(index as i8, SAVED_FX),
                    _ => bail!("unsupported LUCA VOLUME bank {bank}"),
                };
                Ok(Self::Gain {
                    channels,
                    gain,
                    fade_ms: f32::from(frames) * 1000. / 60.,
                })
            }
            0x75 if args.len() <= 1 => Ok(Self::Wait(Wait::Fade(effect_range(
                args.first().copied().unwrap_or(0) as i8,
                SAVED_FX,
            )))),
            _ => bail!("invalid LUCA audio control {opcode:#x}"),
        }
    }
    pub(super) fn prepare(op: &Media, banks: &Banks, cx: &DecodeContext) -> Result<Self> {
        let mut replace_fade_ms = 0.;
        let mut secondary_gain = 0.;
        let (bank, id, channel, bus, looping, fade_ms) = match op {
            Media::Music {
                id: 0,
                fade: n,
                options,
            } if matches!(options.as_slice(), [] | [0]) => {
                return Ok(Self::Stop {
                    channels: MUSIC..MUSIC + 1,
                    source: None,
                    fade_ms: fade(*n)?,
                });
            }
            Media::Music {
                id,
                fade: n,
                options,
            } if *id > 0 && matches!(options.as_slice(), [] | [2, 0, 0x3c, 1]) => {
                // 0x9A150 and 0x1519A0 request a 60-frame fade on
                // outgoing voices while the replacement ramps independently.
                if !options.is_empty() {
                    replace_fade_ms = fade(60)?;
                }
                (
                    &banks.music,
                    *id,
                    Some(MUSIC),
                    PcmBus::Music,
                    true,
                    fade(*n)?,
                )
            }
            // Mode 4 reaches 0x151420 directly through 0x99FD0 and
            // 0xA6CC0. Only mode 2 sets the source loop bit.
            Media::Music {
                id,
                fade: 0,
                options,
            } if *id > 0 && options.as_slice() == [4] => {
                (&banks.music, *id, Some(MUSIC), PcmBus::Music, false, 0.)
            }
            Media::Effect {
                channel,
                id: 0,
                options,
            } => {
                let channels = match *channel {
                    ..=-1 => FX..FX + COUNT,
                    0..=23 => {
                        let ch = FX + *channel as u32;
                        ch..ch + 1
                    }
                    _ => bail!("invalid LUCA stop channel {channel}"),
                };
                let frames = match options.as_slice() {
                    [] => 0,
                    &[a, b] => i16::from_le_bytes([a, b]),
                    _ => bail!("unsupported LUCA SE stop options"),
                };
                return Ok(Self::Stop {
                    channels,
                    source: None,
                    fade_ms: fade(frames)?,
                });
            }
            Media::Effect {
                channel,
                id,
                options,
            } if *channel < 24 => {
                let (looping, frames) = match options.as_slice() {
                    [] => (false, 0),
                    [2] => (true, 0),
                    // 0x19077A reads the second binary16 with a zero default.
                    &[
                        mode @ (0 | 2),
                        0,
                        0x3c,
                        0,
                        0,
                        0,
                        0,
                        hi @ (0x3c | 0xba | 0xbc),
                    ] => {
                        secondary_gain = half::f16::from_le_bytes([0, hi]).to_f32();
                        (mode == 2, 0)
                    }
                    &[mode @ (0 | 2), 0, 0x3c, 0, a, b] => (mode == 2, i16::from_le_bytes([a, b])),
                    _ => bail!("unsupported LUCA SE playback options"),
                };
                (
                    &banks.effects,
                    *id,
                    u32::try_from(*channel).ok().map(|n| FX + n),
                    PcmBus::Sfx,
                    looping,
                    fade(frames)?,
                )
            }
            _ => bail!("unsupported LUCA audio layout"),
        };
        let clip = Clip::load(&**bank, id, cx, 64 << 20)?;
        let mut parameters = AudioParameters {
            bus,
            mix_group: Some(
                if channel == Some(MUSIC) {
                    Group::Music
                } else {
                    Group::Effects
                }
                .name()
                .into(),
            ),
            looping,
            fade_ms,
            replace_fade_ms,
            decode_gain: if secondary_gain < 0. { 1. } else { clip.gain },
            ..Default::default()
        };
        if looping && let Some(range) = crysirror_audio::vorbis_loop::read(&clip.source.bytes)? {
            parameters.loop_start = range.start_frame;
            parameters.loop_end = range.end_frame;
        }
        cx.check_cancelled()?;
        Ok(Self::Play {
            channel,
            track: Track { id, secondary_gain },
            source: clip.source,
            parameters,
        })
    }
}

pub(super) struct Mixer {
    channels: PreparedAudioChannels,
    current: std::collections::BTreeMap<u32, Track>,
    pending: Option<(Wait, Event)>,
}
impl Mixer {
    pub(super) fn new(client: ClientId) -> Self {
        Self {
            channels: PreparedAudioChannels::new(client),
            current: Default::default(),
            pending: None,
        }
    }
    pub(super) fn begin_roll(&mut self, host: &mut dyn HostServices, clip: Clip) -> Result<()> {
        self.channels.begin(
            host,
            AudioRequest::Play {
                channel: MUSIC,
                source: clip.source,
                intro: None,
                parameters: AudioParameters {
                    bus: PcmBus::Music,
                    mix_group: Some(Group::Music.name().into()),
                    // 0x34201B..0x34208C scales the current music level
                    // against the FHD default. Keep the live mix group intact.
                    gain: 0.6875
                        / Group::Music.gain(settings::DEFAULT_LEVELS[Group::Music as usize]),
                    decode_gain: clip.gain,
                    ..Default::default()
                },
            },
        )?;
        self.current.insert(MUSIC, Track::new(100024));
        Ok(())
    }

    pub(super) fn waiting(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn roll_pending(&self) -> bool {
        self.channels.is_pending(MUSIC)
    }

    // A named scene owns its VM receipt for the duration of the image.
    // Publish its spoken line on the task voice channel without creating
    // a second event that could advance the same instruction twice.
    pub(super) fn task_voice(&mut self, host: &mut dyn HostServices, clip: Clip) -> Result<()> {
        let Sound::Play {
            channel: Some(channel),
            track,
            source,
            parameters,
        } = Sound::battle_voice(clip)
        else {
            bail!("invalid LUCA task voice")
        };
        self.channels.begin(
            host,
            AudioRequest::Play {
                channel,
                source,
                intro: None,
                parameters,
            },
        )?;
        self.current.insert(channel, track);
        Ok(())
    }

    pub(super) fn poll_sources(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if let Some(err) = self.channels.poll(host)?.first() {
            bail!("LUCA sound {} failed: {:?}", err.channel, err.error);
        }
        Ok(())
    }

    pub(super) fn task_effect(
        &mut self,
        host: &mut dyn HostServices,
        id: u32,
        slot: u8,
        clip: Clip,
        gain: f32,
    ) -> Result<()> {
        let channel = FX + u32::from(slot);
        self.channels.begin(
            host,
            AudioRequest::Play {
                channel,
                source: clip.source,
                intro: None,
                parameters: AudioParameters {
                    gain,
                    decode_gain: clip.gain,
                    bus: PcmBus::Sfx,
                    mix_group: Some(Group::Effects.name().into()),
                    ..Default::default()
                },
            },
        )?;
        self.current.insert(channel, Track::new(id));
        Ok(())
    }
    pub(super) fn stop_task_effect(
        &mut self,
        host: &mut dyn HostServices,
        slot: u8,
        id: u32,
    ) -> Result<()> {
        let channel = FX + u32::from(slot);
        if self.matches(channel, Some(id)) {
            self.channels.stop(host, channel, 0.)?;
            self.current.remove(&channel);
        }
        Ok(())
    }
    // 0x353090 releases the two dedicated sources on task exit.
    pub(super) fn stop_thunder(&mut self, host: &mut dyn HostServices) -> Result<()> {
        for slot in [7, 8] {
            self.stop_task_effect(host, slot, horror::THUNDER)?;
        }
        Ok(())
    }
    fn matches(&self, channel: u32, filter: Option<u32>) -> bool {
        self.current
            .get(&channel)
            .is_some_and(|track| filter.is_none_or(|wanted| track.id == wanted))
    }
    pub(super) fn admit(
        &mut self,
        host: &mut dyn HostServices,
        vm: &mut Scenario,
        event: Event,
        sound: Sound,
        skipping: bool,
    ) -> Result<()> {
        ensure!(
            vm.owns(&event) && self.pending.is_none(),
            "stale LUCA sound"
        );
        match sound {
            Sound::EndMusicFades => {
                // 0x1521D0 -> cSoundCodec vtable +120 (0x155480):
                // shorten only a stop envelope, never the incoming ramp.
                for ch in std::iter::once(MUSIC).chain(OUTGOING) {
                    if host
                        .audio_info(vm.client, ch)?
                        .is_some_and(|info| info.stopping)
                    {
                        self.channels.stop(host, ch, 0.)?;
                        self.current.remove(&ch);
                    }
                }
            }
            Sound::Gain {
                channels,
                gain,
                fade_ms,
            } => {
                for channel in channels {
                    if host.audio_playing(vm.client, channel)? {
                        host.submit_audio(
                            vm.client,
                            AudioRequest::SetGain {
                                channel,
                                gain,
                                fade_ms: if skipping { 0. } else { fade_ms },
                            },
                        )?;
                    }
                }
            }
            Sound::Count { channels, ticks } => {
                let duration_ms = (ticks.max(0) as u64 * 1000).div_ceil(60);
                let end_ms = host.now_ms().saturating_add(duration_ms);
                self.pending = Some((Wait::Count { channels, end_ms }, event));
                return Ok(());
            }
            Sound::Wait(wait) => {
                self.pending = Some((wait, event));
                return Ok(());
            }
            Sound::Stop {
                channels,
                source,
                fade_ms,
            } => {
                let duration = if skipping { 0. } else { fade_ms };
                for channel in channels {
                    if self.matches(channel, source) {
                        self.channels.stop(host, channel, duration)?;
                        // A filtered SE_WAIT can still see a fading source.
                        if duration == 0. {
                            self.current.remove(&channel);
                        }
                    }
                }
            }
            Sound::Play {
                channel,
                track,
                source,
                mut parameters,
            } => {
                let channel = if let Some(channel) = channel {
                    channel
                } else {
                    // 0x1875D0 scans only temporary SE slots and never steals.
                    let mut free = None;
                    for ch in FX + SAVED_FX..FX + COUNT {
                        if !self.channels.is_pending(ch) && !host.audio_playing(vm.client, ch)? {
                            free = Some(ch);
                            break;
                        }
                    }
                    let Some(ch) = free else {
                        return vm.complete(event);
                    };
                    ch
                };
                if !parameters.looping
                    || !self.matches(channel, Some(track.id))
                    || !host
                        .audio_info(vm.client, channel)?
                        .is_some_and(|v| v.source_playing && v.looping && !v.stopping)
                {
                    let (play_channel, wait) = if channel == MUSIC
                        && parameters.replace_fade_ms > 0.
                        && self.current.contains_key(&MUSIC)
                        && host.audio_playing(vm.client, MUSIC)?
                    {
                        // Prepare on a free channel so decode failure leaves the old
                        // music live. Exchange the two voices only after publication.
                        let mut free = None;
                        for ch in OUTGOING {
                            if !host.audio_playing(vm.client, ch)? {
                                free = Some(ch);
                                break;
                            }
                        }
                        let target = free.context("LUCA music voice bank full")?;
                        let duration = std::mem::take(&mut parameters.replace_fade_ms);
                        (target, Wait::MusicSwap(target, duration))
                    } else {
                        (channel, Wait::Start(channel))
                    };
                    self.channels.begin(
                        host,
                        AudioRequest::Play {
                            channel: play_channel,
                            source,
                            intro: None,
                            parameters,
                        },
                    )?;
                    self.current.insert(channel, track);
                    self.pending = Some((wait, event));
                    return Ok(());
                }
            }
        }
        vm.complete(event)
    }
    pub(super) fn poll(
        &mut self,
        host: &mut dyn HostServices,
        vm: &mut Scenario,
        advance: bool,
        skipping: bool,
    ) -> Result<bool> {
        self.poll_sources(host)?;
        if let Some((wait, _)) = &self.pending {
            match wait {
                Wait::MusicSwap(ch, duration) => {
                    if self.channels.is_pending(*ch) {
                        return Ok(false);
                    }
                    host.submit_audio(
                        vm.client,
                        AudioRequest::ExchangeChannels {
                            left: MUSIC,
                            right: *ch,
                        },
                    )?;
                    self.channels.stop(host, *ch, *duration)?;
                }
                Wait::Start(channel) => {
                    if self.channels.is_pending(*channel) {
                        return Ok(false);
                    }
                }
                Wait::Effect { channels, source } => {
                    // Case 89 tests active, non-looping playback before
                    // comparing the optional native resource ID.
                    for channel in channels.clone() {
                        if !self.matches(channel, *source) {
                            continue;
                        }
                        if self.channels.is_pending(channel) {
                            return Ok(false);
                        }
                        if host
                            .audio_info(vm.client, channel)?
                            .is_some_and(|v| v.source_playing && !v.looping)
                        {
                            if !advance {
                                return Ok(false);
                            }
                            self.channels.stop(host, channel, 0.)?;
                            self.current.remove(&channel);
                        }
                    }
                }
                Wait::Count { channels, end_ms } => {
                    // 0x1F4A42 observes looping sources too. Releasing
                    // this wait leaves the selected channels playing.
                    if !advance && host.now_ms() < *end_ms && vm.assigned(26013).unwrap_or(0) == 0 {
                        for channel in channels.clone() {
                            if self.channels.is_pending(channel)
                                || host.audio_playing(vm.client, channel)?
                            {
                                return Ok(false);
                            }
                        }
                    }
                }
                Wait::Fade(channels) => {
                    for channel in channels.clone() {
                        if skipping {
                            // Cases 83/91 stop each active selected source.
                            if self.channels.is_pending(channel)
                                || host.audio_playing(vm.client, channel)?
                            {
                                self.channels.stop(host, channel, 0.)?;
                                self.current.remove(&channel);
                            }
                        } else if self.channels.is_pending(channel)
                            || host.audio_info(vm.client, channel)?.is_some_and(|v| {
                                v.stopping || v.fade_out_frames > 0 || v.gain_fade_frames > 0
                            })
                            || host
                                .audio_fade_in_frames(vm.client, channel)?
                                .is_some_and(|n| n > 0)
                        {
                            return Ok(false);
                        }
                    }
                }
            }
        }
        if let Some((_, event)) = self.pending.take() {
            vm.complete(event)?;
        }
        Ok(true)
    }
    pub(super) fn close(mut self, host: &mut dyn HostServices) -> Result<()> {
        self.channels.shutdown(host)?;
        Ok(())
    }
}

// 0x352D00 submits a positive dB offset to 0x9A400. Allow the
// original float and its binary16 round trip only on the two thunder slots.
fn valid_gain(channel: u32, id: u32, looping: bool, gain: f32) -> bool {
    if (0.0..=1.).contains(&gain) {
        return true;
    }
    if id != horror::THUNDER || ![FX + 7, FX + 8].contains(&channel) || looping {
        return false;
    }
    let max = horror::gain(190);
    (1.0..=max.max(half::f16::from_f32(max).to_f32())).contains(&gain)
}

#[test]
fn boosted_thunder_gain_is_limited_to_its_two_one_shot_channels() {
    for slot in [FX + 7, FX + 8] {
        for v in 0..=190 {
            let gain = horror::gain(v);
            assert!(valid_gain(slot, horror::THUNDER, false, gain));
            assert!(valid_gain(
                slot,
                horror::THUNDER,
                false,
                half::f16::from_f32(gain).to_f32()
            ));
        }
        assert!(!valid_gain(slot, horror::THUNDER, true, 1.05));
        assert!(!valid_gain(slot, horror::THUNDER, false, 1.2));
        assert!(!valid_gain(slot, horror::THUNDER, false, f32::NAN));
        assert!(!valid_gain(slot, 200051, false, 1.05));
    }
    assert!(!valid_gain(FX + 6, horror::THUNDER, false, 1.05));
}

impl Mixer {
    // The save carries source IDs and gains but no sample cursors.
    // Reuse the normal bank reads, bus selection and Vorbis loop metadata.
    pub(super) fn restore(
        &mut self,
        state: &crate::save::StoryAudio,
        banks: &Banks,
        cx: &DecodeContext,
        requests: &mut Vec<AudioRequest>,
        horror_live: bool,
    ) -> Result<Option<Clip>> {
        let mut bytes = 0usize;
        let mut thunder = None;
        let mut add = |op: Media, gain: f32, secondary_gain: f32| -> Result<()> {
            let Sound::Play {
                channel: Some(channel),
                mut track,
                source,
                mut parameters,
            } = Sound::prepare(&op, banks, cx)?
            else {
                bail!("expected LUCA playback")
            };
            ensure!(
                valid_gain(channel, track.id, parameters.looping, gain),
                "unsupported saved LUCA gain"
            );
            if horror_live && track.id == horror::THUNDER && thunder.is_none() {
                thunder = Some(Clip {
                    source: source.clone(),
                    gain: parameters.decode_gain,
                });
            }
            bytes += source.bytes.len();
            ensure!(bytes <= 96 << 20, "LUCA restored audio exceeds budget");
            parameters.gain = gain;
            track.secondary_gain = secondary_gain;
            if secondary_gain < 0. {
                parameters.decode_gain = 1.;
            }
            self.current.insert(channel, track);
            requests.push(AudioRequest::Play {
                channel,
                source,
                intro: None,
                parameters,
            });
            Ok(())
        };
        if let Some(id) = state.music {
            let options = match state.mode {
                2 => vec![],
                4 => vec![4],
                mode => bail!("unsupported saved LUCA music mode {mode}"),
            };
            add(
                Media::Music {
                    id,
                    fade: 0,
                    options,
                },
                state.gain,
                0.,
            )?;
        }
        for (index, effect) in state.effects.iter().enumerate() {
            if effect.id == 0 {
                continue;
            }
            ensure!(
                effect.secondary_mode == 0
                    && (effect.secondary_gain <= 0. || effect.secondary_gain == 1.),
                "unsupported saved LUCA SE controls"
            );
            let options = match effect.mode {
                0 => vec![],
                2 => vec![2],
                mode => bail!("unsupported saved LUCA effect mode {mode}"),
            };
            add(
                Media::Effect {
                    id: effect.id,
                    channel: index as i8,
                    options,
                },
                effect.gain,
                effect.secondary_gain,
            )?;
        }
        if horror_live && thunder.is_none() {
            let remaining = (96usize << 20) - bytes;
            thunder = Some(Clip::load(
                &*banks.effects,
                horror::THUNDER,
                cx,
                remaining.min(64 << 20) as u64,
            )?);
        }
        self.channels =
            PreparedAudioChannels::from_replacement(cx.client, self.current.keys().copied());
        Ok(thunder)
    }
}

impl Mixer {
    pub(super) fn snapshot(
        &self,
        host: &dyn HostServices,
        client: ClientId,
    ) -> Result<crate::save::StoryAudio> {
        use crate::save::{StoryAudio, StoryEffect};
        let mut state = StoryAudio {
            music: None,
            mode: 0,
            gain: 1.,
            effects: vec![],
        };
        for (&channel, track) in &self.current {
            // 0x17D9A0 scans only the first sixteen SE records. The
            // temporary bank is never restored, even if it is still live.
            if (FX + SAVED_FX..FX + COUNT).contains(&channel) {
                continue;
            }
            let Some(info) = host.audio_info(client, channel)? else {
                continue;
            };
            if !info.source_playing || info.stopping {
                continue;
            }
            let gain = info.gain_target;
            ensure!(
                valid_gain(channel, track.id, info.looping, gain),
                "unsupported LUCA channel gain"
            );
            if channel == MUSIC {
                state.music = Some(track.id);
                state.mode = if info.looping { 2 } else { 4 };
                state.gain = gain;
            } else {
                ensure!(
                    (FX..FX + SAVED_FX).contains(&channel),
                    "LUCA effect channel outside disk bank"
                );
                let index = (channel - FX) as usize;
                state.effects.resize(
                    index + 1,
                    StoryEffect {
                        id: 0,
                        mode: 0,
                        gain: 1.,
                        secondary_mode: 0,
                        secondary_gain: 1.,
                    },
                );
                let effect = &mut state.effects[index];
                effect.id = track.id;
                effect.secondary_gain = track.secondary_gain;
                effect.mode = if info.looping { 2 } else { 0 };
                effect.gain = gain;
            }
        }
        Ok(state)
    }
}
