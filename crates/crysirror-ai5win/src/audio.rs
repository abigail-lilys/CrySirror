//! Music, effects and voices.
//!
//! Volumes are hundredths of a decibel from -5000 to 0. Each kind has a level
//! of its own, and each sound that plays has another one for fades.

use std::sync::Arc;

use crysirror_system35::io::{Play, Side, SoundCommand, SoundSource, Voice, VoiceState};

use crate::engine::{Engine, R};
use crate::files::{Kind, Sound};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Channel {
    Music,
    Effect(usize),
    Voice(usize),
}

const CHANNELS: usize = 6;

impl Channel {
    fn index(self) -> usize {
        match self {
            Self::Music => 0,
            Self::Effect(i) => 1 + i.min(2),
            Self::Voice(i) => 4 + i.min(1),
        }
    }
    fn group(self) -> usize {
        match self {
            Self::Music => 0,
            Self::Effect(_) => 1,
            Self::Voice(_) => 2,
        }
    }
    fn all() -> [Self; CHANNELS] {
        [
            Self::Music,
            Self::Effect(0),
            Self::Effect(1),
            Self::Effect(2),
            Self::Voice(0),
            Self::Voice(1),
        ]
    }
    fn output(self) -> Voice {
        match self {
            Self::Music => Voice::Music,
            c => Voice::Wave(c.index() as u16 - 1),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Fade {
    from: f32,
    to: f32,
    since: u64,
    ms: u64,
    stop: bool,
}

/// A level that can move.
#[derive(Clone, Copy, Debug)]
struct Level {
    now: f32,
    fade: Option<Fade>,
}

impl Default for Level {
    fn default() -> Self {
        Self {
            now: 1.,
            fade: None,
        }
    }
}

impl Level {
    /// Let time pass. True when a fade that ends the sound is over.
    fn run(&mut self, now: u64) -> bool {
        let Some(f) = self.fade else { return false };
        let t = now.saturating_sub(f.since);
        if t < f.ms {
            self.now = f.from + (f.to - f.from) * t as f32 / f.ms as f32;
            return false;
        }
        (self.now, self.fade) = (f.to, None);
        f.stop
    }
}

#[derive(Default)]
pub(crate) struct Audio {
    names: [Option<String>; CHANNELS],
    own: [Level; CHANNELS],
    group: [Level; 3],
}

/// Hundredths of a decibel as a factor in whole percents.
fn linear(volume: i32) -> f32 {
    let v = volume.clamp(-5000, 0) as f32;
    (10f32.powf(v / 2000.) * 100. + 0.5).floor() / 100.
}

impl Engine {
    fn send(&self, c: SoundCommand) {
        self.io.borrow_mut().sound.push_back(c);
    }
    fn gain(&self, c: Channel) -> f32 {
        self.audio.own[c.index()].now * self.audio.group[c.group()].now
    }
    fn send_gain(&self, c: Channel) {
        if self.audio.names[c.index()].is_some() {
            self.send(SoundCommand::Gain {
                voice: c.output(),
                gain: self.gain(c),
                over_ms: 0,
            });
        }
    }
    pub(crate) fn playing(&self, c: Channel) -> bool {
        let io = self.io.borrow();
        self.audio.names[c.index()].is_some()
            && io.voices.get(&c.output()).is_some_and(|v| v.playing)
    }
    pub(crate) fn fading(&self, c: Channel) -> bool {
        self.audio.own[c.index()].fade.is_some()
    }
    pub(crate) fn stop_sound(&mut self, c: Channel) {
        if self.audio.names[c.index()].take().is_some() {
            self.io.borrow_mut().voices.remove(&c.output());
            self.send(SoundCommand::Stop {
                voice: c.output(),
                fade_ms: 0,
            });
        }
    }
    /// Start a sound file. One that plays already goes on when `keep` is set.
    pub(crate) fn play(&mut self, c: Channel, kind: Kind, name: &[u8], keep: bool) {
        let shown = self.files.decode(name).to_ascii_uppercase();
        if keep && self.audio.names[c.index()].as_ref() == Some(&shown) && self.playing(c) {
            return;
        }
        match self.files.sound(kind, name) {
            Some(s) => self.play_sound(c, s, shown),
            None => self.note(format!("the sound {shown} is missing")),
        }
    }
    pub(crate) fn play_sound(&mut self, c: Channel, sound: Sound, name: String) {
        self.play_with_repeat(c, sound, name, false);
    }
    /// A VM may request looping the whole file even without embedded loop points.
    pub(crate) fn play_with_repeat(
        &mut self,
        c: Channel,
        sound: Sound,
        name: String,
        repeat: bool,
    ) {
        self.stop_sound(c);
        self.audio.own[c.index()] = Level::default();
        self.audio.names[c.index()] = Some(name);
        let state = VoiceState {
            playing: true,
            ..VoiceState::default()
        };
        self.io.borrow_mut().voices.insert(c.output(), state);
        self.send(SoundCommand::Play(Play {
            voice: c.output(),
            source: SoundSource::Encoded(Arc::clone(&sound.data)),
            passes: if repeat || sound.repeat.is_some() {
                None
            } else {
                Some(1)
            },
            loop_start: sound.repeat.map_or(0, |r| r.0),
            loop_end: sound.repeat.map(|r| r.1),
            start_ms: 0,
            gain: self.gain(c),
            swap_channels: false,
            side: Side::Both,
            fade_in_ms: 0,
        }));
    }
    pub(crate) fn play_music(&mut self, name: &[u8]) {
        self.play(Channel::Music, Kind::Music, name, true);
    }
    pub(crate) fn play_effect(&mut self, name: &[u8], i: usize) {
        self.play(Channel::Effect(i), Kind::Effect, name, false);
    }
    pub(crate) fn play_voice(&mut self, name: &[u8], i: usize) {
        self.play(Channel::Voice(i), Kind::Voice, name, false);
    }

    pub(crate) async fn wait_sound(&mut self, c: Channel) -> R {
        while self.playing(c) {
            self.peek().await?;
        }
        Ok(())
    }

    /// Level of all sounds of a kind.
    pub(crate) fn set_volume(&mut self, c: Channel, volume: i32) {
        self.audio.group[c.group()] = Level {
            now: linear(volume),
            fade: None,
        };
        for c in Channel::all()
            .into_iter()
            .filter(|o| o.group() == c.group())
        {
            self.send_gain(c);
        }
    }
    /// Move the level of the sound that plays, and maybe end it then.
    pub(crate) fn start_fade(&mut self, c: Channel, volume: i32, ms: u32, stop: bool) {
        if self.audio.names[c.index()].is_none() {
            return;
        }
        let to = linear(volume);
        let since = self.now();
        let level = &mut self.audio.own[c.index()];
        if level.now == to {
            if stop {
                self.stop_sound(c);
            }
            return;
        }
        level.fade = Some(Fade {
            from: level.now,
            to,
            since,
            ms: ms.into(),
            stop,
        });
    }
    pub(crate) async fn fade(
        &mut self,
        c: Channel,
        volume: i32,
        ms: u32,
        stop: bool,
        wait: bool,
    ) -> R {
        self.start_fade(c, volume, ms, stop);
        while wait && self.fading(c) && self.audio.names[c.index()].is_some() {
            self.peek().await?;
        }
        Ok(())
    }
    /// The same for the level of the whole kind.
    pub(crate) async fn fade_all(
        &mut self,
        c: Channel,
        volume: i32,
        ms: u32,
        stop: bool,
        wait: bool,
    ) -> R {
        let to = linear(volume);
        let since = self.now();
        let level = &mut self.audio.group[c.group()];
        if level.now == to {
            if stop {
                self.stop_kind(c);
            }
            return Ok(());
        }
        level.fade = Some(Fade {
            from: level.now,
            to,
            since,
            ms: ms.into(),
            stop,
        });
        while wait && self.audio.group[c.group()].fade.is_some() {
            self.peek().await?;
        }
        Ok(())
    }
    fn stop_kind(&mut self, c: Channel) {
        for o in Channel::all()
            .into_iter()
            .filter(|o| o.group() == c.group())
        {
            self.stop_sound(o);
        }
    }

    /// Called once per host step.
    pub(crate) fn run_audio(&mut self) {
        let now = self.now();
        for c in [Channel::Music, Channel::Effect(0), Channel::Voice(0)] {
            let level = &mut self.audio.group[c.group()];
            if level.fade.is_none() {
                continue;
            }
            if level.run(now) {
                self.stop_kind(c);
            }
            for o in Channel::all()
                .into_iter()
                .filter(|o| o.group() == c.group())
            {
                self.send_gain(o);
            }
        }
        for c in Channel::all() {
            let level = &mut self.audio.own[c.index()];
            if level.fade.is_none() {
                continue;
            }
            if level.run(now) {
                self.stop_sound(c);
            } else {
                self.send_gain(c);
            }
        }
    }
}
