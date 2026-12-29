//! MES library 13 and audio syscalls 15 / 16 / 18 / 29-961 use separate native channels.
mod background_voice;
mod stream_voice;

use anyhow::{Result, bail};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{AudioAsset, AudioGainEnvelopeSpec, AudioParameters, AudioPlaybackInfo, AudioPreparePhase, AudioRequest, HostServices},
    state::ClientId,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SpeechStart {
    Normal,
    Restored,
    Skipped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MusicCommand {
    Play(u8),
    FadeOut(u32),
    FadeIn { staged: Option<u8>, steps: u32 },
}

fn db100(gain: f32) -> i32 {
    if gain <= 0. { -10000 } else { (2000. * gain.log10()).round() as i32 }
}

fn music_envelope(start: i32, end: i32, divisions: u32) -> AudioGainEnvelopeSpec {
    // The native worker divides the distance once, then adds that integer
    // every tick. It reaches a non-divisible endpoint on an additional tick.
    let distance = start.abs_diff(end);
    let increment = distance / divisions;
    AudioGainEnvelopeSpec {
        interval_ms: 15,
        steps: if increment == 0 { 1 } else { distance.div_ceil(increment) },
        start_db100: start,
        end_db100: if increment == 0 { start } else { end },
        increment_db100: (increment > 0).then_some(increment),
        elapsed_steps: 0,
        phase_ms: 0,
        apply_initial: true,
        stop_at_end: false,
    }
}

// Music, primary voice, five effect lanes and the quick-save/load cue.
const FIRST_BACKGROUND: usize = 8;
const CHANNELS: usize = FIRST_BACKGROUND + 2;

#[derive(Default)]
pub struct Sound {
    pending: [Option<(u64, String)>; CHANNELS],
    pub music: Option<u8>,
    pub(crate) music_loops: std::collections::BTreeMap<String, crysirror_resource::WaveLoop>,
    gain: [Option<f32>; CHANNELS],
    actor: usize,
    primary_key: Option<u8>,
    background: [background_voice::Background; 2],
    stream: Option<stream_voice::StreamVoice>,
    pub prepared: [u64; 3],
}

fn voice_key(path: &str) -> Option<u8> {
    path.rsplit('/').next()?.as_bytes().get(3).map(u8::to_ascii_uppercase)
}

fn voice_actor(key: u8) -> usize {
    // 0x49e570 and 0x49e470 share this order, including E before D.
    match key {
        b'A' => 0,
        b'B' => 1,
        b'C' => 2,
        b'E' => 3,
        b'D' => 4,
        b'F' | b'G' => 5,
        _ => 6,
    }
}
pub(crate) fn music_loops(storage: &dyn crysirror_core::service::ClientStorage)
    -> Result<std::collections::BTreeMap<String, crysirror_resource::WaveLoop>>
{
    member_loops(storage, "KIMA_")
}

pub(crate) fn member_loops(storage: &dyn crysirror_core::service::ClientStorage, prefix: &str)
    -> Result<std::collections::BTreeMap<String, crysirror_resource::WaveLoop>>
{
    let mut loops = std::collections::BTreeMap::new();
    let members = match storage.list(Mount::Asset, "silky/music") {
        Ok(members) => members,
        Err(crysirror_core::Error::NotFound) => return Ok(loops),
        Err(error) => return Err(error.into()),
    };
    for name in members {
        let member = name.to_ascii_uppercase();
        if !member.starts_with(prefix) || !member.ends_with(".WAV") { continue; }
        let path = VfsPath::new(Mount::Asset, &format!("silky/music/{name}"))?;
        let reader = storage.open_asset(&path)?;
        if let Some(range) = crysirror_resource::wave_forward_loop(reader.as_ref())? {
            loops.insert(format!("silky/music/{member}"), range);
        }
    }
    Ok(loops)
}

impl Sound {
    pub(crate) fn play_music_member(&mut self, host: &mut dyn HostServices, client: ClientId, member: &str) -> Result<()> {
        crate::profile::check_asset(member, "music", ".WAV")?;
        self.start(host, client, 0, member, true, None)
    }
    fn retire(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        channel: usize,
    ) -> Result<()> {
        if let Some((ticket, _)) = self.pending[channel].take() {
            host.release_audio(client, ticket)?;
        }
        Ok(())
    }
    fn stop(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        channel: usize,
    ) -> Result<()> {
        if channel == 1 {
            self.cancel_stream(host, client)?;
            self.primary_key = None;
        } else if channel >= FIRST_BACKGROUND {
            self.background[channel - FIRST_BACKGROUND] = Default::default();
        }
        self.retire(host, client, channel)?;
        host.submit_audio(
            client,
            AudioRequest::Stop {
                channel: channel as u32,
                fade_ms: 0.,
            },
        )?;
        Ok(())
    }
    fn start(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        channel: usize,
        path: &str,
        looping: bool,
        gain_envelope: Option<AudioGainEnvelopeSpec>,
    ) -> Result<()> {
        self.start_at(host, client, channel, path, looping, gain_envelope, None)
    }
    fn start_at(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        channel: usize,
        path: &str,
        looping: bool,
        gain_envelope: Option<AudioGainEnvelopeSpec>,
        start_frame: Option<u64>,
    ) -> Result<()> {
        self.retire(host, client, channel)?;
        let streamed_voice = channel == 1 && !looping && path.rsplit_once('.')
            .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("ogg"));
        let region = self.music_loops.get(path).filter(|_| channel == 0 && looping);
        let ticket = host.begin_audio(
            client,
            AudioRequest::PlayAsset {
                channel: channel as u32,
                source: AudioAsset {
                    path: VfsPath::new(Mount::Asset, path)?,
                    frame_limit: None,
                },
                intro: None,
                parameters: AudioParameters {
                    start_frame,
                    gain_envelope,
                    looping,
                    retain_on_finish: streamed_voice,
                    loop_start: region.map_or(0, |r| u64::from(r.start)),
                    loop_end: region.map(|r| u64::from(r.end) + 1),
                    loop_passes: region.map(|r| r.play_count).filter(|&n| n != 0),
                    gain: self.gain[channel].unwrap_or(1.),
                    ..Default::default()
                },
            },
        )?;
        if streamed_voice { self.stream = Some(Default::default()); }
        self.pending[channel] = Some((ticket, path.into()));
        Ok(())
    }
    pub fn bgm(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        track: Option<u8>,
    ) -> Result<()> {
        if self.music != track {
            match track {
                Some(n) => self.start(
                    host,
                    client,
                    0,
                    &format!("silky/music/KIMA_{n:02}.WAV"),
                    true,
                    None,
                )?,
                None => self.stop(host, client, 0)?,
            }
            self.music = track;
        }
        Ok(())
    }
    pub(super) fn speech(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        page: &super::story::Page,
        start: SpeechStart,
        settings: &super::settings::Settings,
    ) -> Result<()> {
        self.bgm(host, client, page.scene.music)?;
        let voice = page.voice.as_deref().filter(|_| start != SpeechStart::Skipped);
        if settings.stop_voice || start == SpeechStart::Restored || voice.is_some() {
            self.voice(host, client, voice, settings)?;
        }
        if start == SpeechStart::Restored || page.stop_effect {
            self.stop(host, client, 2)?;
        }
        if start != SpeechStart::Restored && let Some(path) = &page.effect {
            self.start(host, client, 2, path, false, None)?;
        }
        Ok(())
    }
    pub fn silence_speech(&mut self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        self.stop(host, client, 1)?;
        for channel in 2..self.pending.len() {
            self.stop(host, client, channel)?;
        }
        Ok(())
    }
    pub(super) fn music_busy(&self, host: &mut dyn HostServices, client: ClientId) -> Result<bool> {
        self.channel_busy(host, client, 0)
    }
    pub(super) fn quick_effect(
        &mut self, host: &mut dyn HostServices, client: ClientId, loading: bool,
    ) -> Result<()> {
        // Keep the system cue separate from the five scripted effect lanes.
        let path = if loading { "silky/effect/SES_004.WAV" } else { "silky/effect/SES_003.WAV" };
        self.start(host, client, 7, path, false, None)
    }
    pub(super) fn room_effect(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        lane: u8,
        path: &str,
    ) -> Result<()> {
        self.start(host, client, 2 + usize::from(lane), path, false, None)
    }
    pub(super) fn stop_room_effect(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        lane: u8,
        steps: u32,
    ) -> Result<()> {
        self.fade_channel(host, client, 2 + usize::from(lane), steps)
    }

    pub(super) fn room_music(
        &mut self, host: &mut dyn HostServices, client: ClientId, command: MusicCommand,
    ) -> Result<()> {
        match command {
            MusicCommand::Play(track) => self.bgm(host, client, Some(track))?,
            MusicCommand::FadeOut(steps) => {
                self.fade_channel(host, client, 0, steps)?;
                self.music = None;
            }
            MusicCommand::FadeIn { staged, steps } => {
                let gain = self.gain[0].unwrap_or(1.);
                let end = db100(gain);
                if let Some(track) = staged {
                    let envelope = (gain > 0.).then(|| music_envelope(-5000, end, steps));
                    self.start(host, client, 0, &format!("silky/music/KIMA_{track:02}.WAV"),
                        true, envelope)?;
                    self.music = Some(track);
                } else if let Some(info) = host.audio_info(client, 0)? {
                    let start = db100(info.gain);
                    if gain > 0. && start != end {
                        host.set_audio_gain_envelope(client, 0, Some(music_envelope(start, end, steps)))?;
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn fade_channel(
        &mut self, host: &mut dyn HostServices, client: ClientId, channel: usize, steps: u32,
    ) -> Result<()> {
        self.retire(host, client, channel)?;
        // The original effect channel's DirectSound fade worker divides its
        // gain delta by the script count and polls it every 15 milliseconds.
        host.submit_audio(
            client,
            AudioRequest::Stop {
                channel: channel as u32,
                fade_ms: steps as f32 * 15.,
            },
        )?;
        Ok(())
    }
    pub fn voice(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        path: Option<&str>,
        settings: &super::settings::Settings,
    ) -> Result<()> {
        self.voice_at(host, client, path, settings, None)
    }
    pub(crate) fn voice_at(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        path: Option<&str>,
        settings: &super::settings::Settings,
        frame: Option<u64>,
    ) -> Result<()> {
        self.stop(host, client, 1)?;
        if let Some(path) = path {
            self.primary_key = voice_key(path);
            self.actor = self.primary_key.map_or(6, voice_actor);
            self.gain[1] = Some(settings.gain(1, self.actor));
            self.start_at(host, client, 1, path, false, None, frame)?;
        }
        Ok(())
    }
    pub(super) fn room_effect_busy(&self, host: &mut dyn HostServices, client: ClientId, lane: u8) -> Result<bool> {
        self.channel_busy(host, client, 2 + usize::from(lane))
    }
    pub(crate) fn channel_busy(&self, host: &mut dyn HostServices, client: ClientId, channel: usize) -> Result<bool> {
        Ok(self.pending[channel].is_some()
            || host
                .audio_info(client, channel as u32)?
                .is_some_and(|s| s.source_playing))
    }
    pub fn update_gains(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        settings: &super::settings::Settings,
    ) -> Result<()> {
        for channel in 0..self.gain.len() {
            let gain = if channel >= FIRST_BACKGROUND {
                let Some(actor) = self.background[channel - FIRST_BACKGROUND].actor else { continue };
                settings.gain(1, actor)
            } else {
                settings.gain(channel, self.actor)
            };
            if self.gain[channel] != Some(gain) && self.pending[channel].is_none() {
                host.submit_audio(
                    client,
                    AudioRequest::SetGain {
                        channel: channel as u32,
                        gain,
                        fade_ms: 0.,
                    },
                )?;
                self.gain[channel] = Some(gain);
            }
        }
        Ok(())
    }
    pub fn poll(&mut self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        for channel in 0..self.pending.len() {
            let Some((id, path)) = &self.pending[channel] else {
                continue;
            };
            let receipt = host.audio_preparation(client, *id)?;
            match receipt.phase {
                AudioPreparePhase::Pending => continue,
                AudioPreparePhase::Failed => {
                    let path = path.clone();
                    self.retire(host, client, channel)?;
                    bail!("Silky audio {path}: {}", receipt.error.unwrap_or_default())
                }
                AudioPreparePhase::Ready => {
                    let bus = if channel >= FIRST_BACKGROUND { 1 } else { channel.min(2) };
                    self.prepared[bus] += 1;
                    self.retire(host, client, channel)?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::settings::Settings;
    use crysirror_core::{Result as HostResult, service::FileSystem, state::Command};

    #[derive(Default)]
    pub(crate) struct AudioHost {
        starts: Vec<f32>,
        positions: Vec<Option<u64>>,
        pub(crate) music: Vec<AudioParameters>,
        effects: Vec<String>,
        background: Vec<(u32, String, AudioParameters)>,
        stops: Vec<(u32, f32)>,
        released: Vec<u64>,
    }

    #[test]
    fn staged_music_restarts_the_selected_loop_at_native_gain_and_schedules_its_integer_ramp() -> Result<()> {
        let mut host = AudioHost::default();
        let mut sound = Sound::default();
        let client = ClientId(1);
        sound.update_gains(&mut host, client, &Settings::default())?;
        sound.bgm(&mut host, client, Some(15))?;
        sound.room_music(&mut host, client, MusicCommand::FadeIn { staged: Some(15), steps: 64 })?;
        sound.bgm(&mut host, client, Some(15))?;
        assert_eq!(host.music.len(), 2);
        assert!(host.music[0].gain_envelope.is_none());
        let fade = host.music[1].gain_envelope.unwrap();
        assert!(host.music[1].looping && fade.validate().is_ok());
        assert_eq!((fade.start_db100, fade.end_db100, fade.increment_db100), (-5000, -1750, Some(50)));
        assert_eq!((fade.interval_ms, fade.steps, fade.db100_at(32)), (15, 65, -3400));
        assert_eq!(host.released, [1]);
        Ok(())
    }

    impl FileSystem for AudioHost {
        fn read(&mut self, _: ClientId, _: &VfsPath) -> HostResult<Vec<u8>> {
            unreachable!()
        }
        fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> HostResult<()> {
            unreachable!()
        }
    }

    impl HostServices for AudioHost {
        fn now_ms(&self) -> u64 { 0 }
        fn submit(&mut self, _: ClientId, _: &[Command]) -> HostResult<()> { unreachable!() }
        fn submit_audio(&mut self, _: ClientId, request: AudioRequest) -> HostResult<()> {
            if let AudioRequest::Stop { channel, fade_ms } = request {
                self.stops.push((channel, fade_ms));
            }
            Ok(())
        }
        fn begin_audio(&mut self, _: ClientId, request: AudioRequest) -> HostResult<u64> {
            let AudioRequest::PlayAsset { channel, source, parameters, .. } = request else {
                panic!("expected asset playback");
            };
            if channel == 0 {
                self.music.push(parameters);
                return Ok(self.music.len() as u64);
            }
            if channel == 2 {
                self.effects.push(source.path.relative().to_owned());
                return Ok(self.effects.len() as u64);
            }
            if matches!(channel, 8 | 9) {
                self.background.push((channel, source.path.relative().to_owned(), parameters));
                return Ok(100 + self.background.len() as u64);
            }
            assert_eq!(channel, 1);
            self.starts.push(parameters.gain);
            self.positions.push(parameters.start_frame);
            Ok(self.starts.len() as u64)
        }
        fn audio_info(&self, _: ClientId, _: u32) -> HostResult<Option<AudioPlaybackInfo>> {
            Ok(None)
        }
        fn release_audio(&mut self, _: ClientId, ticket: u64) -> HostResult<()> {
            self.released.push(ticket);
            Ok(())
        }
    }

    #[test]
    fn bgm_repeats_the_authored_inclusive_region_and_leaves_unmarked_tracks_whole() -> Result<()> {
        let mut host = AudioHost::default();
        let mut sound = Sound::default();
        let client = ClientId(1);
        sound.music_loops.insert("silky/music/KIMA_01.WAV".into(),
            crysirror_resource::WaveLoop { start: 3, end: 8, play_count: 0 });
        sound.bgm(&mut host, client, Some(1))?;
        sound.bgm(&mut host, client, Some(1))?;
        sound.bgm(&mut host, client, Some(2))?;
        assert_eq!(host.music.len(), 2);
        let [marked, whole] = &host.music[..] else { unreachable!() };
        assert!(marked.looping && whole.looping);
        assert_eq!((marked.loop_start, marked.loop_end, marked.loop_passes), (3, Some(9), None));
        assert_eq!((whole.loop_start, whole.loop_end, whole.loop_passes), (0, None, None));
        Ok(())
    }
    #[test]
    fn restored_voice_uses_source_position_only_on_the_requested_play() -> Result<()> {
        let mut host = AudioHost::default();
        let mut sound = Sound::default();
        let path = Some("silky/voice/TEST.OGG");
        sound.voice_at(
            &mut host,
            ClientId(1),
            path,
            &Settings::default(),
            Some(4567),
        )?;
        sound.voice(&mut host, ClientId(1), path, &Settings::default())?;
        assert_eq!(host.positions, [Some(4567), None]);
        Ok(())
    }
    #[test]
    fn a_voice_offset_never_leaks_into_music_background_or_the_next_speaker() -> Result<()> {
        let mut host = AudioHost::default();
        let mut sound = Sound::default();
        let settings = Settings::default();
        let client = ClientId(1);
        sound.voice_at(
            &mut host,
            client,
            Some("silky/voice/KT_A0001.OGG"),
            &settings,
            Some(4567),
        )?;
        sound.bgm(&mut host, client, Some(21))?;
        sound.background_voices(
            &mut host,
            client,
            [(0, Some("silky/voice/KT_B0001.OGG".into()))],
            &settings,
        )?;
        sound.voice(
            &mut host,
            client,
            Some("silky/voice/KT_C0001.OGG"),
            &settings,
        )?;
        assert_eq!(host.positions, [Some(4567), None]);
        assert_eq!(host.music.len(), 1);
        assert_eq!(host.music[0].start_frame, None);
        assert_eq!(host.background.len(), 1);
        assert_eq!(host.background[0].2.start_frame, None);
        assert_eq!(host.released, [1]);
        Ok(())
    }

    #[test]
    fn story_replay_arms_one_retained_voice_without_restarting_it_on_each_poll() -> Result<()> {
        use crate::play::{Play, Screen};
        let mut host = AudioHost::default();
        let mut play = Play::default();
        play.screen = Screen::Story;
        play.voice_repeat = true;
        let pages = [crate::story::Page {
            scene: Default::default(), voice: Some("silky/voice/test.ogg".into()),
            effect: None, stop_effect: false, lip_curve: None, mouth: Vec::new(),
            pc: 0, text: String::new(), speaker: None,
        }];
        play.update_dialogue_voice(&mut host, ClientId(1), &pages)?;
        play.update_dialogue_voice(&mut host, ClientId(1), &pages)?;
        assert!(play.sound.stream.is_some());
        assert_eq!(host.starts.len(), 1);
        assert!(host.released.is_empty());
        Ok(())
    }

    #[test]
    fn skipped_recall_dialogue_preserves_music_effects_and_the_click_end_voice_policy() -> Result<()> {
        let mut host = AudioHost::default();
        let mut sound = Sound::default();
        let client = ClientId(1);
        let mut settings = Settings { stop_voice: false, ..Settings::default() };
        let page = super::super::story::Page {
            scene: super::super::story::Scene { music: Some(1), ..Default::default() },
            voice: Some("silky/voice/test.ogg".into()), effect: Some("silky/se/test.wav".into()),
            stop_effect: false, lip_curve: None, mouth: Vec::new(), pc: 0, text: String::new(), speaker: None,
        };
        sound.speech(&mut host, client, &page, SpeechStart::Normal, &settings)?;
        sound.speech(&mut host, client, &page, SpeechStart::Skipped, &settings)?;
        assert!(sound.pending[1].is_some() && sound.stream.is_some());
        assert_eq!(host.starts.len(), 1);
        assert_eq!(host.music.len(), 1);
        assert_eq!(host.effects, ["silky/se/test.wav", "silky/se/test.wav"]);

        settings.stop_voice = true;
        sound.speech(&mut host, client, &page, SpeechStart::Skipped, &settings)?;
        assert!(sound.pending[1].is_none() && sound.stream.is_none());
        assert_eq!(host.starts.len(), 1);
        sound.speech(&mut host, client, &page, SpeechStart::Normal, &settings)?;
        assert_eq!(host.starts.len(), 2);
        Ok(())
    }

    #[test]
    fn library_voice_and_effect_fades_never_alias_the_quick_save_cue() -> Result<()> {
        let mut sound = Sound::default();
        let mut host = AudioHost::default();
        let client = ClientId(1);
        let settings = Settings::default();
        sound.voice(&mut host, client, Some("silky/voice/KT_A0001.OGG"), &settings)?;
        assert!(sound.primary_voice_attached());
        for steps in [300, 32, 0] {
            host.stops.clear();
            for lane in 0..5 { sound.stop_room_effect(&mut host, client, lane, steps)?; }
            for lane in 0..3 { sound.stop_room_voice(&mut host, client, lane, steps)?; }
            assert_eq!(host.stops, [2,3,4,5,6,1,8,9].map(|channel| (channel, steps as f32 * 15.)));
            assert!(!sound.primary_voice_attached());
        }
        assert_eq!(host.released, [1]);
        assert!(sound.stop_room_voice(&mut host, client, 3, 32).is_err());
        Ok(())
    }

    #[test]
    fn background_recording_has_independent_gain_and_survives_primary_replay() -> Result<()> {
        let mut host = AudioHost::default();
        let mut sound = Sound::default();
        let client = ClientId(1);
        let mut settings = Settings::default();
        settings.volume[3] = 65;
        settings.audible[2] = false; // not on the effects bus
        settings.audible[9] = false; // not the last speaker's volume
        let primary = Some("silky/voice/KT_B0002.OGG");
        let recording = "silky/voice/KT_X0001_BC.OGG";
        sound.voice(&mut host, client, primary, &settings)?;
        sound.background_voices(&mut host, client, [(0, Some(recording.into()))], &settings)?;
        let (channel, path, parameters) = &host.background[0];
        assert_eq!((*channel, path.as_str()), (8, recording));
        assert!(!parameters.looping && !parameters.retain_on_finish);
        let fade = parameters.gain_envelope.unwrap();
        assert_eq!((fade.start_db100, fade.end_db100, fade.increment_db100), (-5000, -1750, Some(46)));
        assert_eq!((fade.interval_ms, fade.steps), (15, 71));
        sound.voice(&mut host, client, primary, &settings)?;
        sound.background_voices(&mut host, client, [], &settings)?;
        assert_eq!(host.background.len(), 1);
        assert_eq!(host.released, [1]);
        sound.background_voices(&mut host, client, [(0, None)], &settings)?;
        assert_eq!(host.released, [1, 101]);
        assert!(sound.voice_busy(&mut host, client)?);
        Ok(())
    }

    #[test]
    fn same_speaker_waits_for_main_voice_and_can_be_cancelled_before_start() -> Result<()> {
        let mut host = AudioHost::default();
        let mut sound = Sound::default();
        let client = ClientId(1);
        let settings = Settings::default();
        let member = "silky/voice/KT_B0123.OGG";
        sound.voice(&mut host, client, Some(member), &settings)?;
        sound.background_voices(&mut host, client, [(0, Some(member.into())), (1, Some(member.into()))], &settings)?;
        sound.background_voices(&mut host, client, [(0, None)], &settings)?;
        assert!(host.background.is_empty());
        sound.voice(&mut host, client, None, &settings)?;
        sound.background_voices(&mut host, client, [], &settings)?;
        assert_eq!(host.background.len(), 1);
        assert_eq!(host.background[0].0, 9);
        assert!(!sound.voice_busy(&mut host, client)?);
        sound.silence_speech(&mut host, client)?;
        assert_eq!(host.released, [1, 101]);
        Ok(())
    }

    #[test]
    fn immediate_voice_uses_the_new_speakers_gain_from_the_first_sample() -> Result<()> {
        let mut host = AudioHost::default();
        let mut sound = Sound::default();
        let client = ClientId(1);
        let mut settings = Settings::default();
        settings.audible[5] = false;
        sound.update_gains(&mut host, client, &settings)?;
        for path in ["silky/voice/KT_B0000.OGG", "silky/voice/KT_A0000.OGG"] {
            sound.voice(&mut host, client, Some(path), &settings)?;
            sound.update_gains(&mut host, client, &settings)?;
        }
        assert_eq!(host.released, [1]);
        assert_eq!(host.starts, [0., settings.gain(1, 0)]);
        Ok(())
    }
}
