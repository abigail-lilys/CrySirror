// SPDX-License-Identifier: MPL-2.0
//! Per-client ownership of asynchronous channel playback.
use super::{AudioPreparation, AudioPreparePhase, AudioRequest, HostServices};
use crate::{Error, Result, state::ClientId};
use alloc::{collections::BTreeMap, vec::Vec};

/// Tracks the channels exclusively owned by a session, including any open
/// preparation receipts. Poll once per step and shut down on exit or fault.
/// Only the mixer decides when a published source has finished playing.
pub struct PreparedAudioChannels {
    client: ClientId,
    channels: BTreeMap<u32, Option<Pending>>,
}

#[derive(Default)]
struct Pending {
    ticket: u64,
    gain: Option<(f32, f32)>,
    pause: Option<(bool, f32)>,
}

impl PreparedAudioChannels {
    pub fn new(client: ClientId) -> Self {
        Self {
            client,
            channels: BTreeMap::new(),
        }
    }

    /// Record ownership for a detached VM whose channels will be installed
    /// by the host's atomic replacement. This creates no playback or tickets.
    /// Only use the returned tracker after the replacement has committed.
    pub fn from_replacement(client: ClientId, channels: impl IntoIterator<Item = u32>) -> Self {
        Self {
            client,
            channels: channels
                .into_iter()
                .map(|channel| (channel, None))
                .collect(),
        }
    }

    pub fn is_pending(&self, channel: u32) -> bool {
        matches!(self.channels.get(&channel), Some(Some(_)))
    }

    /// Forget a source the mixer has already retired. A pending replacement
    /// still owns its receipt and must be stopped or polled separately.
    pub fn finished(&mut self, channel: u32) {
        if matches!(self.channels.get(&channel), Some(None)) {
            self.channels.remove(&channel);
        }
    }

    fn cancel(&mut self, host: &mut dyn HostServices, channel: u32) -> Result<()> {
        if let Some(receipt) = self.channels.get_mut(&channel)
            && let Some(pending) = receipt.as_ref()
        {
            host.release_audio(self.client, pending.ticket)?;
            *receipt = None;
        }
        Ok(())
    }

    /// Replace any outstanding preparation on the same channel.
    pub fn begin(&mut self, host: &mut dyn HostServices, request: AudioRequest) -> Result<()> {
        let channel = match request {
            AudioRequest::Play { channel, .. }
            | AudioRequest::PlayResident { channel, .. }
            | AudioRequest::PlayPlaylist { channel, .. }
            | AudioRequest::PlayMidiStream { channel, .. } => channel,
            _ => return Err(Error::Invalid("expected preparable audio playback")),
        };
        self.cancel(host, channel)?;
        let ticket = host.begin_audio(self.client, request)?;
        self.channels.insert(
            channel,
            Some(Pending {
                ticket,
                ..Default::default()
            }),
        );
        Ok(())
    }

    /// Change gain on the current preparation or live channel. Keep only
    /// the latest target while the new source is pending.
    pub fn gain(
        &mut self,
        host: &mut dyn HostServices,
        channel: u32,
        gain: f32,
        fade_ms: f32,
    ) -> Result<()> {
        if let Some(Some(pending)) = self.channels.get_mut(&channel) {
            pending.gain = Some((gain, fade_ms));
            return Ok(());
        }
        host.submit_audio(
            self.client,
            AudioRequest::SetGain {
                channel,
                gain,
                fade_ms,
            },
        )
    }

    /// Pause or resume the requested source, including one not yet ready.
    /// Stops and replacements discard controls bound to an old ticket.
    pub fn pause(
        &mut self,
        host: &mut dyn HostServices,
        channel: u32,
        paused: bool,
        fade_ms: f32,
    ) -> Result<()> {
        if let Some(Some(pending)) = self.channels.get_mut(&channel) {
            pending.pause = Some((paused, fade_ms));
            return Ok(());
        }
        host.submit_audio(
            self.client,
            AudioRequest::Pause {
                channel,
                paused,
                fade_ms,
            },
        )
    }

    /// Release completed receipts. The caller decides whether decoder failures
    /// stop the VM. A service error leaves all unconsumed tickets reachable.
    pub fn poll(&mut self, host: &mut dyn HostServices) -> Result<Vec<AudioPreparation>> {
        let mut failures = Vec::new();
        for (&channel, receipt) in &mut self.channels {
            let Some(pending) = receipt.as_ref() else {
                continue;
            };
            let ticket = pending.ticket;
            let status = host.audio_preparation(self.client, ticket)?;
            if status.channel != channel {
                return Err(Error::Invalid("audio preparation channel mismatch"));
            }
            if status.phase == AudioPreparePhase::Pending {
                continue;
            }
            host.release_audio(self.client, ticket)?;
            let (gain, pause) = (pending.gain, pending.pause);
            *receipt = None;
            if status.phase == AudioPreparePhase::Failed {
                failures.push(status);
                continue;
            }
            if let Some((gain, fade_ms)) = gain {
                host.submit_audio(
                    self.client,
                    AudioRequest::SetGain {
                        channel,
                        gain,
                        fade_ms,
                    },
                )?;
            }
            if let Some((paused, fade_ms)) = pause {
                host.submit_audio(
                    self.client,
                    AudioRequest::Pause {
                        channel,
                        paused,
                        fade_ms,
                    },
                )?;
            }
        }
        Ok(failures)
    }

    pub fn stop(&mut self, host: &mut dyn HostServices, channel: u32, fade_ms: f32) -> Result<()> {
        self.cancel(host, channel)?;
        host.submit_audio(self.client, AudioRequest::Stop { channel, fade_ms })?;
        if fade_ms == 0. {
            self.channels.remove(&channel);
        }
        Ok(())
    }

    /// Cancel preparations and stop published or fading voices. Attempt all
    /// channels even when a service fails, returning the first error.
    pub fn shutdown(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let mut result = Ok(());
        for (channel, receipt) in core::mem::take(&mut self.channels) {
            if let Some(pending) = receipt {
                result = result.and(host.release_audio(self.client, pending.ticket));
            }
            result = result.and(host.submit_audio(
                self.client,
                AudioRequest::Stop {
                    channel,
                    fade_ms: 0.,
                },
            ));
        }
        result
    }
}
