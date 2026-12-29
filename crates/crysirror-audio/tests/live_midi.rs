// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Live MIDI channels with the bundled bank and no host MIDI service.
use crysirror_audio::channels::ChannelAudio;
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{AudioAsset, AudioParameters, AudioPreparePhase, AudioRequest, ClientStorage},
};
use crysirror_tasks::TaskPool;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use std::sync::atomic::{AtomicUsize, Ordering};
const BUILTIN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/gm.sf2"));
#[derive(Default)]
struct Bank {
    reads: AtomicUsize,
    override_bytes: Option<&'static [u8]>,
}
impl ClientStorage for Bank {
    fn read(&self, p: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        if p.relative() == "tone.mid" {
            // A single, half-second A4 test note.
            return Ok(b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk\0\0\0\x0d\0\x90\x45\x64\x83\x60\x80\x45\0\0\xff\x2f\0".to_vec());
        }
        assert_eq!(p.relative(), "__midi/GeneralMidi.sf2");
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.override_bytes
            .map(<[u8]>::to_vec)
            .ok_or(crysirror_core::Error::NotFound)
    }
    fn write_atomic(&self, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
    fn remove(&self, _: &VfsPath) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
    fn list(&self, _: Mount, _: &str) -> crysirror_core::Result<Vec<String>> {
        Ok(vec![])
    }
}

fn energy(a: &mut ChannelAudio, ms: u64) -> f32 {
    a.render(ms).unwrap();
    a.take_output().iter().map(|[l, r]| l * l + r * r).sum()
}

#[test]
fn live_channel_plays_queued_and_later_messages() {
    let storage = Arc::new(Bank::default());
    let pool = TaskPool::new("live-midi", 1, 8).unwrap();
    let mut a = ChannelAudio::default();
    a.configure_preparation(pool, true);
    let play = AudioRequest::PlayMidiStream {
        channel: 5,
        parameters: AudioParameters {
            gain: 1.,
            ..Default::default()
        },
    };
    assert!(
        a.submit(1, play.clone()).is_err(),
        "live channels open through preparation"
    );
    let ticket = a.begin_preparation(1, play, storage).unwrap();
    // Messages sent while the SoundFont loads wait in the channel's queue.
    a.submit(
        1,
        AudioRequest::MidiMessages {
            channel: 5,
            messages: vec![vec![0xc0, 0], vec![0x90, 60, 110]],
        },
    )
    .unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while a.preparation(1, ticket).unwrap().phase == AudioPreparePhase::Pending {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(
        a.preparation(1, ticket).unwrap().phase,
        AudioPreparePhase::Ready
    );
    a.release_preparation(1, ticket).unwrap();
    assert!(a.is_playing(1, 5));
    let on = energy(&mut a, 200);
    assert!(on > 1.0, "note on is audible ({on})");
    eprintln!("live MIDI energy: note on {on}");
    // Note off (running status: 0x90 with velocity 0) and the release tail.
    a.submit(
        1,
        AudioRequest::MidiMessages {
            channel: 5,
            messages: vec![vec![60, 0]],
        },
    )
    .unwrap();
    energy(&mut a, 2000);
    let off = energy(&mut a, 200);
    assert!(off < on * 0.01, "released note decays ({off} vs {on})");
    // A GM System On reset keeps the channel live; new notes still sound.
    a.submit(
        1,
        AudioRequest::MidiMessages {
            channel: 5,
            messages: vec![
                vec![0xf0, 0x7e, 0x7f, 0x09, 0x01, 0xf7],
                vec![0x99, 38, 120],
            ],
        },
    )
    .unwrap();
    assert!(energy(&mut a, 200) > 1.0, "drum after reset");
    a.submit(
        1,
        AudioRequest::Stop {
            channel: 5,
            fade_ms: 0.,
        },
    )
    .unwrap();
    assert!(
        a.submit(
            1,
            AudioRequest::MidiMessages {
                channel: 5,
                messages: vec![vec![0x90, 60, 1]]
            }
        )
        .is_err()
    );
}

#[test]
fn all_gm_programs_and_standard_drums_render() {
    use rustysynth::{SoundFont, Synthesizer, SynthesizerSettings};
    let font = Arc::new(SoundFont::new(&mut &BUILTIN[..]).unwrap());
    let mut synth = Synthesizer::new(&font, &SynthesizerSettings::new(44100)).unwrap();
    let (mut l, mut r) = ([0.; 4096], [0.; 4096]);
    for (bank, program, channel, key) in (0..128)
        .map(|p| (0, p, 0, 60))
        .chain((35..=81).map(|k| (128, 0, 9, k)))
    {
        assert!(
            font.get_presets()
                .iter()
                .any(|p| p.get_patch_number() == program && p.get_bank_number() == bank)
        );
        synth.reset();
        synth.process_midi_message(channel, 0xc0, program, 0);
        synth.note_on(channel, key, 100);
        synth.render(&mut l, &mut r);
        assert!(l.iter().chain(&r).all(|x| x.is_finite()));
        assert!(
            l.iter().any(|x| x.abs() > 0.001),
            "bank {bank}, program {program}, key {key}"
        );
    }
}

#[test]
fn score_and_live_channels_reuse_only_the_current_clients_bank() {
    let mut audio = ChannelAudio::default();
    let play = AudioRequest::PlayAsset {
        channel: 1,
        intro: None,
        parameters: AudioParameters::default(),
        source: AudioAsset {
            path: VfsPath::new(Mount::Asset, "tone.mid").unwrap(),
            frame_limit: None,
        },
    };
    let live = AudioRequest::PlayMidiStream {
        channel: 2,
        parameters: AudioParameters::default(),
    };
    let storage = Arc::new(Bank {
        override_bytes: Some(BUILTIN),
        ..Default::default()
    });
    let corrupt = Arc::new(Bank {
        override_bytes: Some(b"invalid"),
        ..Default::default()
    });
    assert_eq!(storage.reads.load(Ordering::SeqCst), 0);
    for request in [play.clone(), live, play.clone()] {
        let t = audio
            .begin_preparation(1, request, storage.clone())
            .unwrap();
        assert_eq!(
            audio.preparation(1, t).unwrap().phase,
            AudioPreparePhase::Ready
        );
        audio.release_preparation(1, t).unwrap();
        assert!(energy(&mut audio, 80) > 0.01);
    }
    audio.midi_bank(1, storage.clone()).prepare().unwrap();
    assert_eq!(storage.reads.load(Ordering::SeqCst), 1);
    assert!(
        audio
            .begin_preparation(2, play.clone(), corrupt.clone())
            .is_err()
    );
    audio.reset();
    assert!(
        audio
            .begin_preparation(1, play.clone(), corrupt.clone())
            .is_err()
    );
    assert_eq!(corrupt.reads.load(Ordering::SeqCst), 2);
    let default = Arc::new(Bank::default());
    let t = audio.begin_preparation(3, play, default.clone()).unwrap();
    audio.release_preparation(3, t).unwrap();
    assert!(energy(&mut audio, 80) > 0.01);
    assert_eq!(default.reads.load(Ordering::SeqCst), 1);
}
