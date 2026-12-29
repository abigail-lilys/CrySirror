//! Disc tracks, archived music, MIDI and effect slots.

use std::collections::HashMap;
use std::sync::Arc;

use crate::engine::{Engine, Quirk, R};
use crate::io::{Kind, Play, Side, SoundCommand, SoundSource, Voice, VoiceState};
use crate::midi::{self, Flags, Player, Tune};
use crate::script::le32;

/// Effect slot of the plain S commands. Slots of the later commands follow.
const PLAIN: u16 = 0;
pub(crate) const SLOTS: usize = 130;

/// Slot of a channel of the later commands and modules.
pub(crate) fn wave_slot(channel: i32) -> u16 {
    match usize::try_from(channel) {
        Ok(n) if n < SLOTS - 1 => n as u16 + 1,
        _ => u16::MAX,
    }
}

#[derive(Clone, Copy)]
struct Fade {
    from: i32,
    to: i32,
    start: u64,
    ms: u32,
    stop: bool,
}

#[derive(Clone, Copy)]
struct Level {
    volume: i32,
    fade: Option<Fade>,
}

impl Default for Level {
    fn default() -> Self {
        Self {
            volume: 100,
            fade: None,
        }
    }
}

#[derive(Clone, Default)]
struct Wave {
    data: Option<Arc<[u8]>>,
    right: Option<Arc<[u8]>>,
    music: Option<i32>,
    swapped: bool,
    endless: bool,
}

/// One line of the loop table beside a music archive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Loop {
    no: i32,
    repeat: i32,
    start: u64,
    end: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tracks {
    None,
    Files,
    /// Archive and the offset of its first track.
    Archive(Kind, i32),
}

pub(crate) struct Sound {
    waves: Vec<Wave>,
    levels: HashMap<Voice, Level>,
    tracks: Tracks,
    loops: Vec<Loop>,
    // SS remembers its own CD selection even when a module takes the BGM voice.
    cd_track: i32,
    track: i32,
    track_endless: bool,
    next_passes: i32,
    /// Stands in for the state some scripts poll before a sound could start.
    pretend: bool,
    midi: Option<Player>,
    midi_no: i32,
    midi_started: u64,
    midi_passes: i32,
    midi_flags: Flags,
    /// Music number that the module interface prepared.
    pub prepared: i32,
}

impl Default for Sound {
    fn default() -> Self {
        Self {
            waves: vec![Wave::default(); SLOTS],
            levels: HashMap::new(),
            tracks: Tracks::None,
            loops: Vec::new(),
            cd_track: 0,
            track: 0,
            track_endless: false,
            next_passes: 0,
            pretend: false,
            midi: None,
            midi_no: 0,
            midi_started: 0,
            midi_passes: 0,
            midi_flags: Flags::default(),
            prepared: 0,
        }
    }
}

fn passes(n: i32) -> Option<u32> {
    (n > 0).then_some(n as u32)
}

/// Playing time of a wave or Ogg file, without decoding it.
pub(crate) fn duration_ms(d: &[u8]) -> u32 {
    let ms = |frames: u64, rate: u32| {
        if rate == 0 || frames > i64::MAX as u64 {
            return 0;
        }
        (frames.saturating_mul(1000) / u64::from(rate)).min(u32::MAX.into()) as u32
    };
    if d.starts_with(b"RIFF") && d.get(8..12) == Some(b"WAVE") {
        let (mut at, mut rate) = (12, 0);
        while at + 8 <= d.len() {
            let n = le32(d, at + 4) as usize;
            match &d[at..at + 4] {
                b"fmt " if n >= 12 => rate = le32(d, at + 16),
                b"data" => return ms(n.min(d.len() - at - 8) as u64, rate),
                _ => {}
            }
            at += 8 + n + (n & 1);
        }
    } else if d.starts_with(b"OggS") {
        let rate = d
            .windows(7)
            .position(|w| w == b"\x01vorbis")
            .map_or(0, |i| le32(d, i + 12));
        if let Some(i) = d.windows(4).rposition(|w| w == b"OggS") {
            let granule = u64::from(le32(d, i + 6)) | u64::from(le32(d, i + 10)) << 32;
            return ms(granule, rate);
        }
    }
    0
}

/// The loop table is text with swapped nibbles: number, repeats, start, end, -1.
fn read_loops(d: &[u8]) -> Vec<Loop> {
    let text: Vec<u8> = d.iter().map(|c| c.rotate_left(4)).collect();
    text.split(|&c| c == b'\n')
        .filter_map(|line| {
            let line = String::from_utf8_lossy(line);
            let v: Vec<i64> = line
                .trim()
                .split(',')
                .map(|s| s.trim().parse())
                .collect::<Result<_, _>>()
                .ok()?;
            match v[..] {
                [no, repeat, start, end, -1] => Some(Loop {
                    no: no as i32,
                    repeat: repeat as i32,
                    start: start.max(0) as u64,
                    end: end.max(0) as u64,
                }),
                _ => None,
            }
        })
        .collect()
}

impl Engine {
    pub(crate) fn sound_init(&mut self) {
        self.snd.tracks = if self.options.music_in_waves {
            Tracks::Archive(Kind::Wave, 999)
        } else if self.files.count(Kind::Music) > 0 {
            Tracks::Archive(Kind::Music, 0)
        } else if self.options.playlist.iter().any(|t| !t.is_empty()) {
            Tracks::Files
        } else {
            Tracks::None
        };
        if let Some(d) = self
            .options
            .loop_table
            .as_ref()
            .and_then(|n| self.files.loose(n))
        {
            self.snd.loops = read_loops(&d);
        }
    }
    pub(crate) fn sound_reset(&mut self) {
        self.stop_track(0);
        self.stop_midi();
        for n in 0..SLOTS as u16 {
            self.stop_wave(n, 0);
        }
        self.snd = Sound::default();
    }
    pub(crate) fn music_from_waves(&mut self) {
        self.stop_track(0);
        self.snd.cd_track = 0;
        self.snd.tracks = Tracks::Archive(Kind::Wave, 999);
    }

    // Voices.

    fn send(&self, command: SoundCommand) {
        self.io.borrow_mut().sound.push_back(command);
    }
    fn state(&self, voice: Voice) -> VoiceState {
        self.io
            .borrow()
            .voices
            .get(&voice)
            .copied()
            .unwrap_or_default()
    }
    fn begin(&self, play: Play) {
        let mut io = self.io.borrow_mut();
        // The host answers later; until then the voice counts as playing.
        io.voices.insert(
            play.voice,
            VoiceState {
                playing: true,
                fading: play.fade_in_ms > 0,
                ..Default::default()
            },
        );
        io.sound.push_back(SoundCommand::Play(play));
    }
    fn end(&self, voice: Voice, fade_ms: u32) {
        let mut io = self.io.borrow_mut();
        if io.voices.contains_key(&voice) {
            if fade_ms == 0 {
                io.voices.remove(&voice);
            } else if let Some(state) = io.voices.get_mut(&voice) {
                state.fading = true;
            }
            io.sound.push_back(SoundCommand::Stop { voice, fade_ms });
        }
    }
    fn volume_now(&self, voice: Voice) -> i32 {
        let l = self.snd.levels.get(&voice).copied().unwrap_or_default();
        match l.fade {
            Some(f) if f.ms > 0 => {
                let t = (self.now() - f.start).min(f.ms.into()) as i64;
                (i64::from(f.from) + i64::from(f.to - f.from) * t / i64::from(f.ms)) as i32
            }
            Some(f) => f.to,
            None => l.volume,
        }
    }
    fn gain(&self, voice: Voice) -> f32 {
        self.volume_now(voice).clamp(0, 100) as f32 / 100.
    }
    pub(crate) fn set_volume(&mut self, voice: Voice, volume: i32, ms: i32, stop: bool) {
        let from = self.volume_now(voice);
        let volume = volume.clamp(0, 100);
        let ms = ms.max(0) as u32;
        let fade = (ms > 0).then_some(Fade {
            from,
            to: volume,
            start: self.now(),
            ms,
            stop,
        });
        self.snd.levels.insert(voice, Level { volume, fade });
        let gain = volume as f32 / 100.;
        for v in Self::both(voice) {
            let mut io = self.io.borrow_mut();
            if let Some(state) = io.voices.get_mut(&v) {
                // A script may query IsFade in the same step as FadeVolume.
                state.fading = ms > 0;
                io.sound.push_back(SoundCommand::Gain {
                    voice: v,
                    gain,
                    over_ms: ms,
                });
            }
        }
        if ms == 0 && stop {
            self.stop_voice(voice);
        }
    }
    fn both(voice: Voice) -> impl Iterator<Item = Voice> {
        std::iter::once(voice).chain(match voice {
            Voice::Wave(n) => Some(Voice::WaveRight(n)),
            _ => None,
        })
    }
    fn is_fading(&self, voice: Voice) -> bool {
        self.snd
            .levels
            .get(&voice)
            .and_then(|l| l.fade)
            .is_some_and(|f| self.now() < f.start + u64::from(f.ms))
    }
    fn stop_fade(&mut self, voice: Voice) {
        if self.is_fading(voice) {
            let now = self.volume_now(voice);
            self.set_volume(voice, now, 0, false);
        }
    }
    fn stop_voice(&mut self, voice: Voice) {
        match voice {
            Voice::Music => self.stop_track(0),
            Voice::Midi => self.stop_midi(),
            Voice::Wave(n) | Voice::WaveRight(n) => self.stop_wave(n, 0),
        }
        self.snd.levels.insert(voice, Level::default());
    }

    /// Work that follows the clock: tunes, and fades that end in a stop.
    pub(crate) fn sound_tick(&mut self) {
        let now = self.now();
        let over: Vec<Voice> = self
            .snd
            .levels
            .iter()
            .filter(|(_, l)| {
                l.fade
                    .is_some_and(|f| f.stop && now >= f.start + u64::from(f.ms))
            })
            .map(|(&v, _)| v)
            .collect();
        for voice in over {
            self.stop_voice(voice);
        }
        if let Some(player) = self.snd.midi.as_mut().filter(|p| p.paused_at.is_none()) {
            let mut out = Vec::new();
            let on = player.advance(now, &mut self.snd.midi_flags, &mut out);
            if !out.is_empty() {
                self.send(SoundCommand::MidiSend(out));
            }
            if !on {
                self.stop_midi();
            }
        }
    }

    // Music tracks.

    /// Track numbers count from one; the first disc track holds data.
    pub(crate) fn play_track(
        &mut self,
        track: i32,
        repeat: i32,
        volume: i32,
        fade_ms: i32,
    ) -> bool {
        let voice = Voice::Music;
        let mut window = (0, None);
        let source = match self.snd.tracks {
            Tracks::None => None,
            Tracks::Files => self
                .options
                .playlist
                .get(track as usize)
                .filter(|t| !t.is_empty())
                .map(|t| SoundSource::File(t.clone())),
            Tracks::Archive(kind, base) => {
                if kind == Kind::Music {
                    window = self.music_loop(track);
                }
                usize::try_from(track + base - 1)
                    .ok()
                    .and_then(|n| self.files.read(kind, n))
                    .map(SoundSource::Encoded)
            }
        };
        self.stop_track(0);
        let Some(source) = source else {
            if self.snd.tracks != Tracks::None {
                self.warn(format!("music track {track} is missing"));
            }
            return false;
        };
        let passes = passes(repeat);
        self.snd.track = track;
        self.snd.track_endless = passes.is_none();
        self.snd.levels.insert(voice, Level { volume, fade: None });
        self.begin(Play {
            voice,
            source,
            passes,
            loop_start: window.0,
            loop_end: window.1,
            start_ms: 0,
            gain: self.gain(voice),
            swap_channels: false,
            side: Side::Both,
            fade_in_ms: fade_ms.max(0) as u32,
        });
        true
    }
    pub(crate) fn stop_track(&mut self, fade_ms: i32) {
        self.end(Voice::Music, fade_ms.max(0) as u32);
        // A stop fade gives even an endless loop a definite end.
        self.snd.track_endless = false;
        // A fading voice still belongs to this number. MusicWait observes
        // the host's final sample, or its own timeout, whichever comes first.
        if fade_ms <= 0 {
            self.snd.track = 0;
        }
    }
    pub(crate) fn stop_number(&mut self, track: i32, fade_ms: i32) {
        if track != 0 && track == self.snd.track {
            self.stop_track(fade_ms);
        }
    }
    pub(crate) fn track_playing(&self, track: i32) -> bool {
        track != 0 && track == self.snd.track && self.state(Voice::Music).playing
    }
    fn music_loop(&self, track: i32) -> (u64, Option<u64>) {
        self.snd
            .loops
            .iter()
            .find(|l| l.no == track)
            .map_or((0, None), |l| (l.start, (l.end > l.start).then_some(l.end)))
    }
    /// Passes the loop table gives a track. Zero is for ever.
    pub(crate) fn track_repeat(&self, track: i32) -> i32 {
        self.snd
            .loops
            .iter()
            .find(|l| l.no == track)
            .map_or(0, |l| l.repeat)
    }
    /// musbgm_getpos and musbgm_getlen use hundredths of a second.
    pub(crate) fn music_ticks(&mut self, track: i32) -> u64 {
        self.clock_checked();
        if self.track_playing(track) {
            self.state(Voice::Music).elapsed_ms / 10
        } else {
            0
        }
    }

    pub(crate) fn music_length_ticks(&self, track: i32) -> u64 {
        // The reference uses the named BGI entry at 44.1 kHz, even if
        // the mixer is currently playing a different number.
        self.snd
            .loops
            .iter()
            .find(|l| l.no == track)
            .map_or(0, |l| l.end / 441)
    }

    fn cd_position_ms(&mut self) -> Option<u64> {
        let track = self.snd.cd_track;
        match self.snd.tracks {
            Tracks::Archive(..) => {
                // cdrom.bgm.c treats the first, incomplete tick as silence.
                let ticks = self.music_ticks(track);
                (ticks != 0).then_some(ticks * 10)
            }
            Tracks::Files | Tracks::None => {
                self.clock_checked();
                self.track_playing(track)
                    .then(|| self.state(Voice::Music).elapsed_ms)
            }
        }
    }

    // MIDI.

    fn play_midi(&mut self, no: i32, repeat: i32) {
        if self.snd.midi_no == no && self.snd.midi.is_some() {
            return;
        }
        let Some(data) = self.files.read(Kind::Midi, no as usize - 1) else {
            return self.warn(format!("tune {no} is missing"));
        };
        self.stop_midi();
        let Some(tune) = Tune::parse(&data) else {
            return self.warn(format!("tune {no} is not a MIDI file"));
        };
        let now = self.now();
        self.send(SoundCommand::MidiOpen {
            gain: self.gain(Voice::Midi),
        });
        self.send(SoundCommand::MidiSend(midi::reset()));
        self.io.borrow_mut().voices.insert(
            Voice::Midi,
            VoiceState {
                playing: true,
                ..Default::default()
            },
        );
        self.snd.midi = Some(Player::new(tune, passes(repeat), now));
        self.snd.midi_no = no;
        self.snd.midi_started = now;
    }
    fn stop_midi(&mut self) {
        if self.snd.midi.take().is_some() {
            self.send(SoundCommand::MidiSend(midi::silence()));
            self.end(Voice::Midi, 0);
        }
        self.snd.midi_no = 0;
    }

    // Effect slots.

    pub(crate) fn load_wave(&mut self, slot: u16, no: i32) -> bool {
        let data = usize::try_from(no - 1)
            .ok()
            .and_then(|n| self.files.read(Kind::Wave, n));
        if data.is_none() {
            self.warn(format!("sound {no} is missing"));
        }
        self.load_wave_data(slot, data)
    }
    pub(crate) fn load_wave_data(&mut self, slot: u16, data: Option<Arc<[u8]>>) -> bool {
        if usize::from(slot) >= SLOTS || data.is_none() {
            return false;
        }
        self.unload_wave(slot);
        self.snd.waves[usize::from(slot)] = Wave {
            data,
            ..Wave::default()
        };
        true
    }
    // Native S3xMusic uses PCM slot 128, but its source is the BGM archive.
    // Keep the role on the loaded asset so ordinary waves reusing the slot
    // continue to use the effects bus.
    pub(crate) fn load_music_wave(&mut self, slot: u16, no: i32) -> bool {
        let data = usize::try_from(no - 1)
            .ok()
            .and_then(|n| self.files.read(Kind::Music, n));
        if !self.load_wave_data(slot, data) {
            return false;
        }
        self.snd.waves[usize::from(slot)].music = Some(no);
        true
    }
    pub(crate) fn swap_wave(&mut self, slot: u16) {
        if let Some(w) = self.snd.waves.get_mut(usize::from(slot)) {
            w.swapped = true;
        }
    }
    pub(crate) fn unload_wave(&mut self, slot: u16) {
        if usize::from(slot) < SLOTS {
            self.stop_wave(slot, 0);
            self.snd.waves[usize::from(slot)] = Wave::default();
        }
    }
    pub(crate) fn play_wave(&mut self, slot: u16, repeat: i32) -> bool {
        self.play_wave_faded(slot, repeat, None)
    }
    pub(crate) fn play_wave_faded(
        &mut self,
        slot: u16,
        repeat: i32,
        fade: Option<(i32, i32)>,
    ) -> bool {
        let Some(w) = self.snd.waves.get(usize::from(slot)).cloned() else {
            return false;
        };
        let Some(data) = w.data else { return false };
        self.stop_wave(slot, 0);
        let voice = Voice::Wave(slot);
        let fade_in_ms = if let Some((volume, ms)) = fade {
            self.snd.levels.insert(
                voice,
                Level {
                    volume: volume.clamp(0, 100),
                    fade: None,
                },
            );
            ms.max(0) as u32
        } else {
            0
        };
        let (source, (loop_start, loop_end)) = match w.music {
            Some(no) => (SoundSource::Music(data), self.music_loop(no)),
            None => (SoundSource::Encoded(data), (0, None)),
        };
        let play = Play {
            voice,
            source,
            passes: passes(repeat),
            loop_start,
            loop_end,
            start_ms: 0,
            gain: self.gain(voice),
            swap_channels: w.swapped,
            side: if w.right.is_some() {
                Side::Left
            } else {
                Side::Both
            },
            fade_in_ms,
        };
        if let Some(right) = w.right {
            self.begin(Play {
                voice: Voice::WaveRight(slot),
                source: SoundSource::Encoded(right),
                side: Side::Right,
                ..play.clone()
            });
        }
        self.snd.waves[usize::from(slot)].endless = play.passes.is_none();
        self.begin(play);
        true
    }
    pub(crate) fn stop_wave(&mut self, slot: u16, fade_ms: i32) {
        if let Some(wave) = self.snd.waves.get_mut(usize::from(slot)) {
            wave.endless = false;
        }
        for v in Self::both(Voice::Wave(slot)) {
            self.end(v, fade_ms.max(0) as u32);
        }
    }
    fn wave_states(&self, slot: u16) -> impl Iterator<Item = VoiceState> + '_ {
        Self::both(Voice::Wave(slot)).map(|v| self.state(v))
    }
    pub(crate) fn wave_playing(&self, slot: u16) -> bool {
        self.wave_states(slot).any(|v| v.playing)
    }
    pub(crate) fn music_fading(&mut self, voice: Voice) -> bool {
        self.clock_checked();
        let state = self.state(voice);
        state.playing
            && state.fading
            && (voice != Voice::Music || self.track_playing(self.snd.prepared))
    }
    /// S3xMusic returns four time components, unlike the short PCM counter.
    pub(crate) fn music_wave_ms(&mut self, slot: u16) -> u64 {
        self.clock_checked();
        let state = self.state(Voice::Wave(slot));
        if state.playing { state.elapsed_ms } else { 0 }
    }
    /// Milliseconds since the slot started, zero when it is silent.
    pub(crate) fn wave_position(&mut self, slot: u16) -> i32 {
        self.clock_checked();
        self.wave_states(slot)
            .filter(|v| v.playing)
            .map(|v| v.elapsed_ms.clamp(1, 65535) as i32)
            .max()
            .unwrap_or(0)
    }
    pub(crate) fn wave_length(&self, slot: u16) -> i32 {
        let data = self
            .snd
            .waves
            .get(usize::from(slot))
            .and_then(|w| w.data.as_ref());
        data.map_or(0, |d| duration_ms(d).min(65535) as i32)
    }
    pub(crate) async fn wait_prepared_track(&mut self) -> R {
        if self.track_playing(self.snd.prepared) {
            self.wait_playback(Voice::Music, self.snd.track_endless)
                .await?;
        }
        Ok(())
    }
    pub(crate) async fn wait_wave(&mut self, slot: u16) -> R {
        if let Some(wave) = self.snd.waves.get(usize::from(slot)) {
            self.wait_playback(Voice::Wave(slot), wave.endless).await?;
        }
        Ok(())
    }
    async fn wait_playback(&mut self, voice: Voice, endless: bool) -> R {
        // Extend the PCM first-pass rule to S3xMusic's two channels.
        while Self::both(voice).any(|v| {
            let state = self.state(v);
            state.playing && !(endless && state.first_pass_complete)
        }) {
            self.frame().await?;
            self.background();
        }
        Ok(())
    }

    // Commands.

    fn device(n: i32) -> Option<Voice> {
        Some(match n {
            1 => Voice::Music,
            2 => Voice::Midi,
            3 => Voice::Wave(PLAIN),
            _ => return None,
        })
    }

    pub(crate) fn cmd_s(&mut self) -> R {
        match self.byte()? {
            b'S' => {
                let no = self.value()?;
                let repeat = std::mem::take(&mut self.snd.next_passes);
                if no == 0 {
                    self.stop_number(self.snd.cd_track, 0);
                    self.snd.cd_track = 0;
                } else if self.snd.cd_track != no + 1 {
                    self.snd.cd_track = no + 1;
                    self.play_track(no + 1, repeat, 100, 0);
                }
            }
            b'C' => {
                let to = self.var()?;
                let v = if let Some(ms) = self.cd_position_ms() {
                    [
                        self.snd.cd_track - 1,
                        (ms / 60000) as i32,
                        (ms / 1000 % 60) as i32,
                        (ms % 1000 * 75 / 1000) as i32,
                    ]
                } else {
                    [999; 4]
                };
                for (i, v) in v.into_iter().enumerate() {
                    self.put(to.at(i), v);
                }
            }
            b'D' => {
                let [_, _] = self.values()?;
                self.missing("SD");
            }
            b'R' => {
                let device = if self.peek() < 0x40 {
                    i32::from(self.byte()?)
                } else {
                    self.value()?
                };
                let to = self.var()?;
                let v = if device == 0 {
                    let playing = self.cd_position_ms().is_some();
                    let from_zero = i32::from(self.sc.code.starts_with(b"S350"));
                    if playing {
                        self.snd.cd_track - from_zero
                    } else {
                        0
                    }
                } else {
                    self.clock_checked();
                    self.snd.midi_no
                };
                self.put(to, v);
            }
            b'L' => self.snd.next_passes = self.value()?,
            b'I' => {
                let what = self.byte()?;
                let to = self.var()?;
                let v = match what {
                    0 | 1 => true,
                    _ => self.snd.tracks != Tracks::None,
                };
                self.put(to, v.into());
            }
            b'G' => self.cmd_sg()?,
            b'P' => {
                let [no, repeat] = self.values()?;
                if no == 0 {
                    self.stop_wave(PLAIN, 0);
                } else if self.load_wave(PLAIN, no) {
                    self.play_wave(PLAIN, repeat);
                }
            }
            b'T' => {
                let ms = self.value()?;
                self.stop_wave(PLAIN, ms);
            }
            b'U' => {
                let [on, at] = self.vars()?;
                let ms = self.wave_position(PLAIN);
                let playing = if ms == 0 {
                    // Scripts that start a missing sound wait to see it both
                    // on and off.
                    self.snd.pretend = !self.snd.pretend;
                    !self.snd.pretend
                } else {
                    true
                };
                let quiet = self.quirk == Quirk::Toushin2;
                self.put(on, i32::from(playing && !quiet));
                self.put(at, if quiet { 0 } else { ms });
            }
            b'V' => {
                let [device, volume] = self.values()?;
                if let Some(v) = Self::device(device) {
                    self.set_volume(v, volume, 0, false);
                }
            }
            b'Q' => {
                let [left, right, repeat] = self.values()?;
                if left < 1 || right < 1 {
                    self.stop_wave(PLAIN, 0);
                } else if self.load_wave(PLAIN, left) {
                    self.snd.waves[usize::from(PLAIN)].right =
                        self.files.read(Kind::Wave, right as usize - 1);
                    self.play_wave(PLAIN, repeat);
                }
            }
            b'O' => {
                self.var()?;
                self.missing("SO");
            }
            b'W' => {
                let to = self.var()?;
                let [_, _, _] = self.values()?;
                self.put(to, 2);
            }
            b'M' => {
                let no = self.value()?;
                self.load_wave(PLAIN, no);
            }
            b'X' => {
                let device = i32::from(self.byte()?);
                let voice = Self::device(device);
                match self.byte()? {
                    1 => {
                        let [ms, volume, stop] = self.values()?;
                        if let Some(v) = voice {
                            self.set_volume(v, volume, ms, stop != 0);
                        }
                    }
                    2 => {
                        let to = self.var()?;
                        self.clock_checked();
                        let done = !voice.is_some_and(|v| self.is_fading(v));
                        self.put(to, done.into());
                    }
                    3 => {
                        if let Some(v) = voice {
                            self.stop_fade(v);
                        }
                    }
                    4 => {
                        let to = self.var()?;
                        let v = voice.map_or(100, |v| self.volume_now(v));
                        self.put(to, v);
                    }
                    c => return self.fault(format!("unknown command SX{device},{c}")),
                }
            }
            c => return self.fault(format!("unknown command S{c:02x}")),
        }
        Ok(())
    }

    fn cmd_sg(&mut self) -> R {
        let what = self.byte()?;
        match what {
            0 => {
                self.value()?;
                self.stop_midi();
            }
            1 => {
                let no = self.value()?;
                if no == 0 {
                    self.stop_midi();
                } else {
                    self.play_midi(no, self.snd.midi_passes);
                }
            }
            2 => {
                let to = self.var()?;
                self.clock_checked();
                let on = self.snd.midi.is_some();
                let at = if on {
                    (self.now() - self.snd.midi_started) / 10
                } else {
                    0
                };
                self.put(to, at as i32);
            }
            3 => {
                let on = self.value()?;
                let now = self.now();
                let mut quiet = false;
                if let Some(p) = &mut self.snd.midi {
                    if on == 0 {
                        p.pause(now);
                        quiet = true;
                    } else {
                        self.snd.midi_started += p.resume(now);
                    }
                }
                if quiet {
                    self.send(SoundCommand::MidiSend(midi::silence()));
                }
            }
            4 => self.snd.midi_passes = self.value()?,
            5 | 6 => {
                let [index, v] = self.values()?;
                let f = &mut self.snd.midi_flags;
                let list = if what == 5 {
                    &mut f.flags
                } else {
                    &mut f.values
                };
                list[index as usize & 127] = v as u8;
            }
            7 | 8 => {
                let index = self.value()?;
                let to = self.var()?;
                let f = &self.snd.midi_flags;
                let v = if what == 7 { f.flags } else { f.values }[index as usize & 127];
                self.put(to, v.into());
                self.clock_checked();
            }
            _ => return self.fault(format!("unknown command SG{what}")),
        }
        Ok(())
    }

    /// The wav commands behind `2F`.
    pub(crate) async fn cmd_wave(&mut self, what: u8) -> R {
        let missing_3d = |e: &Self| e.missing("wav3D");
        match what {
            0x0a => {
                let [ch, no] = self.values()?;
                self.load_wave(wave_slot(ch), no);
            }
            0x0b => {
                let [ch, repeat] = self.values()?;
                self.play_wave(wave_slot(ch), repeat);
            }
            0x0c => {
                let ch = self.value()?;
                self.stop_wave(wave_slot(ch), 0);
            }
            0x0d => {
                let ch = self.value()?;
                self.unload_wave(wave_slot(ch));
            }
            0x0e => {
                let ch = self.value()?;
                let to = self.var()?;
                let on = !matches!(self.wave_position(wave_slot(ch)), 0 | 65535);
                self.put(to, on.into());
            }
            0x0f | 0x6f => {
                let [ch, ms, volume, stop] = self.values()?;
                self.set_volume(Voice::Wave(wave_slot(ch)), volume, ms, stop != 0);
            }
            0x10 => {
                let ch = self.value()?;
                let to = self.var()?;
                self.clock_checked();
                let on = self.is_fading(Voice::Wave(wave_slot(ch)));
                self.put(to, on.into());
            }
            0x11 => {
                let ch = self.value()?;
                self.stop_fade(Voice::Wave(wave_slot(ch)));
            }
            0x13 => {
                let [_, _, _, _] = self.values()?;
                missing_3d(self);
            }
            0x14 | 0x1d => missing_3d(self),
            0x15 => {
                self.value()?;
                for v in self.vars::<3>()? {
                    self.put(v, 0);
                }
                missing_3d(self);
            }
            0x16 => {
                let [_, _, _] = self.values()?;
                missing_3d(self);
            }
            0x17 => {
                for v in self.vars::<3>()? {
                    self.put(v, 0);
                }
                missing_3d(self);
            }
            0x18 => {
                let [_, _, _, _, _] = self.values()?;
                missing_3d(self);
            }
            0x19 => {
                self.value()?;
                let v = self.var()?;
                self.put(v, 0);
                missing_3d(self);
            }
            0x1a | 0x6e => {
                self.value()?;
                missing_3d(self);
            }
            0x1b => {
                let [_, _, _, _] = self.values()?;
                missing_3d(self);
            }
            0x1c => {
                let v = self.var()?;
                self.put(v, 0);
                missing_3d(self);
            }
            0x35 => {
                let [_, _] = self.values()?;
                missing_3d(self);
            }
            0x1e => {
                let [no, repeat] = self.values()?;
                if no > 0 && self.load_wave(PLAIN, no) {
                    self.play_wave(PLAIN, repeat);
                }
            }
            0x1f => self.stop_wave(PLAIN, 0),
            0x20 => {
                let to = self.var()?;
                let v = self.wave_position(PLAIN);
                self.put(to, v);
            }
            0x2d => {
                let [ch, ms] = self.values()?;
                if self.wave_playing(wave_slot(ch)) {
                    self.sleep(ms.into()).await?;
                }
            }
            0x2e => {
                let ch = self.value()?;
                let to = self.var()?;
                let v = self.wave_position(wave_slot(ch));
                self.put(to, v);
            }
            0x2f => {
                let ch = self.value()?;
                self.wait_wave(wave_slot(ch)).await?;
            }
            0x30 => {
                let ch = self.value()?;
                let to = self.var()?;
                let v = self.wave_length(wave_slot(ch));
                self.put(to, v);
            }
            0x73 => {
                let to = self.var()?;
                let v = match self.snd.tracks {
                    Tracks::None => 0,
                    Tracks::Files => self.options.playlist.len() as i32 - 1,
                    Tracks::Archive(kind, base) => self.files.count(kind) as i32 - base + 1,
                };
                self.put(to, v);
            }
            _ => return self.fault(format!("unknown command 2F{what:02x}")),
        }
        Ok(())
    }
}
