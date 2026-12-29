// SPDX-License-Identifier: MPL-2.0
use crysirror_core::{
    Error, Result,
    path::VfsPath,
    service::{
        AudioPreparation, AudioPreparePhase, AudioRequest, EncodedAudio, FileSystem, HostServices,
        PreparedAudioChannels,
    },
    state::{ClientId, Command},
};
use std::collections::BTreeMap;

#[derive(Default)]
struct Host {
    tickets: BTreeMap<(ClientId, u64), AudioPreparation>,
    released: Vec<(ClientId, u64)>,
    stops: Vec<(ClientId, u32, f32)>,
    gains: Vec<(ClientId, u32, f32, f32)>,
    pauses: Vec<(ClientId, u32, bool, f32)>,
}
impl FileSystem for Host {
    fn read(&mut self, _: ClientId, _: &VfsPath) -> Result<Vec<u8>> {
        unreachable!()
    }
    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> Result<()> {
        unreachable!()
    }
}
impl HostServices for Host {
    fn now_ms(&self) -> u64 {
        0
    }
    fn submit(&mut self, _: ClientId, _: &[Command]) -> Result<()> {
        unreachable!()
    }
    fn begin_audio(&mut self, client: ClientId, request: AudioRequest) -> Result<u64> {
        let (AudioRequest::PlayResident { channel, .. }
        | AudioRequest::PlayMidiStream { channel, .. }) = request
        else {
            unreachable!()
        };
        let ticket = self
            .tickets
            .keys()
            .filter(|k| k.0 == client)
            .map(|k| k.1)
            .max()
            .unwrap_or(0)
            + 1;
        self.tickets.insert(
            (client, ticket),
            AudioPreparation {
                channel,
                phase: AudioPreparePhase::Pending,
                error: None,
            },
        );
        Ok(ticket)
    }
    fn audio_preparation(&mut self, client: ClientId, ticket: u64) -> Result<AudioPreparation> {
        Ok(self.tickets[&(client, ticket)].clone())
    }
    fn release_audio(&mut self, client: ClientId, ticket: u64) -> Result<()> {
        self.tickets
            .remove(&(client, ticket))
            .ok_or(Error::NotFound)?;
        self.released.push((client, ticket));
        Ok(())
    }
    fn submit_audio(&mut self, client: ClientId, request: AudioRequest) -> Result<()> {
        let (channel, fade_ms) = match request {
            AudioRequest::Stop { channel, fade_ms } => (channel, fade_ms),
            AudioRequest::SetGain {
                channel,
                gain,
                fade_ms,
            } => {
                self.gains.push((client, channel, gain, fade_ms));
                return Ok(());
            }
            AudioRequest::Pause {
                channel,
                paused,
                fade_ms,
            } => {
                self.pauses.push((client, channel, paused, fade_ms));
                return Ok(());
            }
            _ => unreachable!(),
        };
        self.stops.push((client, channel, fade_ms));
        if channel == 3 {
            return Err(Error::NotFound);
        }
        Ok(())
    }
}

fn play(channel: u32) -> AudioRequest {
    AudioRequest::PlayResident {
        channel,
        source: EncodedAudio {
            bytes: vec![0].into(),
            frame_limit: None,
        },
        intro: None,
        parameters: Default::default(),
    }
}

#[test]
fn replacement_and_fading_are_scoped_even_when_ticket_numbers_coincide() -> Result<()> {
    let mut host = Host::default();
    let (a, b) = (ClientId(4), ClientId(8));
    let mut left = PreparedAudioChannels::new(a);
    let mut right = PreparedAudioChannels::new(b);
    left.begin(&mut host, play(5))?;
    right.begin(&mut host, play(5))?;
    left.begin(&mut host, play(5))?;
    assert_eq!(host.released, [(a, 1)]);
    host.tickets.get_mut(&(a, 1)).unwrap().phase = AudioPreparePhase::Ready;
    assert!(left.poll(&mut host)?.is_empty());
    assert!(right.poll(&mut host)?.is_empty());
    assert!(!left.is_pending(5) && right.is_pending(5));
    left.stop(&mut host, 5, 30.)?;
    left.shutdown(&mut host)?;
    left.shutdown(&mut host)?;
    assert_eq!(host.stops, [(a, 5, 30.), (a, 5, 0.)]);
    assert_eq!(host.tickets.len(), 1);
    right.stop(&mut host, 5, 0.)?;
    right.shutdown(&mut host)?;
    assert!(host.tickets.is_empty());
    assert_eq!(host.stops.len(), 3);
    Ok(())
}

#[test]
fn decoder_and_shutdown_errors_do_not_orphan_other_receipts() -> Result<()> {
    let mut host = Host::default();
    let client = ClientId(6);
    let mut voices = PreparedAudioChannels::new(client);
    for channel in 2..=4 {
        voices.begin(&mut host, play(channel))?;
    }
    host.tickets.get_mut(&(client, 2)).unwrap().phase = AudioPreparePhase::Failed;
    let failures = voices.poll(&mut host)?;
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].channel, 3);
    assert!(voices.is_pending(2) && voices.is_pending(4));
    assert!(voices.shutdown(&mut host).is_err());
    assert!(host.tickets.is_empty());
    assert_eq!(host.released.len(), 3);
    assert_eq!(host.stops.len(), 3);
    Ok(())
}

#[test]
fn only_ready_playback_receives_the_final_controls_for_its_ticket() -> Result<()> {
    let mut host = Host::default();
    let a = ClientId(1);
    let b = ClientId(2);
    let mut left = PreparedAudioChannels::new(a);
    let mut right = PreparedAudioChannels::new(b);
    for channels in [&mut left, &mut right] {
        for ch in 4..8 {
            channels.begin(&mut host, play(ch))?;
            channels.gain(&mut host, ch, 0.8, 200.)?;
            channels.gain(&mut host, ch, 0.4, 10.)?;
            channels.pause(&mut host, ch, true, 0.)?;
            channels.pause(&mut host, ch, false, 20.)?;
        }
        assert!(channels.poll(&mut host)?.is_empty());
    }
    left.stop(&mut host, 5, 0.)?;
    left.begin(&mut host, play(6))?;
    assert!(host.pauses.is_empty() && host.gains.is_empty());
    for ((id, _), state) in &mut host.tickets {
        if *id == a {
            state.phase = if state.channel == 7 {
                AudioPreparePhase::Failed
            } else {
                AudioPreparePhase::Ready
            };
        }
    }
    assert_eq!(left.poll(&mut host)?[0].channel, 7);
    assert!(left.poll(&mut host)?.is_empty());
    assert_eq!(host.gains, [(a, 4, 0.4, 10.)]);
    assert_eq!(host.pauses, [(a, 4, false, 20.)]);
    assert!(right.is_pending(4));
    right.shutdown(&mut host)?;
    left.gain(&mut host, 4, 1., 30.)?;
    assert_eq!(host.gains.last(), Some(&(a, 4, 1., 30.)));
    left.shutdown(&mut host)?;
    assert_eq!(host.pauses.len(), 1);
    assert!(host.tickets.is_empty());
    Ok(())
}

#[test]
fn mixer_retirement_keeps_pending_replacements_and_forgets_finished_streams() -> Result<()> {
    let client = ClientId(9);
    let mut host = Host::default();
    let mut tracks = PreparedAudioChannels::from_replacement(client, [1, 2]);
    tracks.begin(
        &mut host,
        AudioRequest::PlayMidiStream {
            channel: 1,
            parameters: Default::default(),
        },
    )?;
    tracks.finished(1);
    assert!(tracks.is_pending(1));
    host.tickets.get_mut(&(client, 1)).unwrap().phase = AudioPreparePhase::Ready;
    assert!(tracks.poll(&mut host)?.is_empty());
    tracks.finished(1);
    tracks.shutdown(&mut host)?;
    assert_eq!(host.released, [(client, 1)]);
    assert_eq!(host.stops, [(client, 2, 0.)]);
    Ok(())
}
