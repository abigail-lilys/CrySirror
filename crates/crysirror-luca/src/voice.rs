// SPDX-License-Identifier: MPL-2.0
//! The voiced LOG path at Harmonia FHD RVA 0x189E40, cases 17 and 19,
//! with system variable 26021 nonzero. Normal text mode has different
//! timing and must use a separate handler.
use crate::{
    clip::Clip,
    script::Kind,
    vm::{Event, Operation, Scenario},
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    service::{AudioParameters, AudioPreparePhase, AudioRequest, HostServices, PcmBus},
    state::ClientId,
};
use crysirror_resource::{Archive, DecodeContext};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub(crate) struct VoiceLevel {
    pub group: usize,
    pub steps: i8,
    pub gain: f32,
}

/// Worker result for a voiced LOG_BEGIN. Retains the scenario receipt
/// until the shared decoder has published the new voice.
pub struct LogVoice {
    client: ClientId,
    event: Event,
    clip: Clip,
    id: u16,
}

impl LogVoice {
    pub(crate) fn event(&self) -> &Event {
        &self.event
    }

    pub(crate) fn id(&self) -> u16 {
        self.id
    }

    pub fn prepare(event: Event, voices: &dyn Archive, cx: &DecodeContext) -> Result<Self> {
        Self::prepare_with_levels(event, voices, cx, &[])
    }

    pub(crate) fn prepare_with_levels(
        event: Event,
        voices: &dyn Archive,
        cx: &DecodeContext,
        levels: &[Option<VoiceLevel>],
    ) -> Result<Self> {
        let Operation::Text(line) = &event.operation else {
            bail!("expected LUCA LOG_BEGIN")
        };
        ensure!(
            matches!(line.kind, Kind::Log(0)) && line.voice != 0,
            "expected a voiced LUCA log"
        );
        let clip = source(voices, line.voice, cx, levels)?;
        Ok(Self {
            client: cx.client,
            id: line.voice,
            event,
            clip,
        })
    }
}

pub(crate) fn source(
    voices: &dyn Archive,
    id: u16,
    cx: &DecodeContext,
    levels: &[Option<VoiceLevel>],
) -> Result<Clip> {
    if levels.is_empty() {
        return Clip::load(voices, u32::from(id), cx, 16 << 20);
    }
    let level = id
        .checked_sub(1)
        .and_then(|index| levels.get(usize::from(index)))
        .and_then(Option::as_ref)
        .context("missing LUCA voice level")?;
    let mut clip = Clip::load_with_steps(voices, u32::from(id), cx, 16 << 20, Some(level.steps))?;
    clip.gain *= level.gain;
    Ok(clip)
}

enum State {
    Idle,
    Publishing(Event, u64),
    Playing,
    Silent,
    AwaitingEnd(Event),
}

/// Bind one exclusive voice channel per scenario. Publication completes
/// LOG_BEGIN. LOG_END waits for actual playback or an explicit skip.
pub struct VoiceChannel {
    session: Arc<()>,
    client: ClientId,
    channel: u32,
    state: State,
    already_read: bool,
}

impl VoiceChannel {
    pub fn new(vm: &Scenario, channel: u32) -> Self {
        Self {
            session: vm.session.clone(),
            client: vm.client,
            channel,
            state: State::Idle,
            already_read: false,
        }
    }

    pub fn begin(
        &mut self,
        vm: &Scenario,
        host: &mut dyn HostServices,
        voice: LogVoice,
    ) -> Result<()> {
        self.begin_grouped(vm, host, voice, None)
    }

    pub(crate) fn begin_grouped(
        &mut self,
        vm: &Scenario,
        host: &mut dyn HostServices,
        voice: LogVoice,
        group: Option<&str>,
    ) -> Result<()> {
        ensure!(
            self.accepts_log(vm)
                && self.client == voice.client
                && Arc::ptr_eq(&self.session, &vm.session)
                && vm.owns(&voice.event),
            "unexpected LUCA log voice"
        );
        // LOG_BEGIN marks the point when published. LOG_END still needs
        // the state from before publication to decide whether to skip.
        self.already_read = vm.current_read()?;
        let ticket = host.begin_audio(
            self.client,
            AudioRequest::Play {
                channel: self.channel,
                source: voice.clip.source,
                intro: None,
                parameters: AudioParameters {
                    bus: PcmBus::Voice,
                    decode_gain: voice.clip.gain,
                    mix_group: group.map(str::to_owned),
                    ..Default::default()
                },
            },
        )?;
        self.state = State::Publishing(voice.event, ticket);
        Ok(())
    }

    // 0x189E40 case 17 with #26021 enabled returns without starting
    // a voice when the log has no ID. Case 19 still checks the channel.
    pub(crate) fn begin_silent(&mut self, vm: &mut Scenario, event: Event) -> Result<()> {
        ensure!(
            self.accepts_log(vm) && Arc::ptr_eq(&self.session, &vm.session) && vm.owns(&event),
            "unexpected silent LUCA log"
        );
        vm.complete(event)?;
        self.already_read = true;
        self.state = State::Silent;
        Ok(())
    }
    pub fn end(&mut self, vm: &Scenario, event: Event) -> Result<()> {
        ensure!(
            Arc::ptr_eq(&self.session, &vm.session)
                && vm.owns(&event)
                && (vm.lb_en()
                    && matches!(self.state, State::Idle | State::Playing | State::Silent)
                    && matches!(
                        event.operation,
                        Operation::LogEnd {
                            timing_ms: [0, 0, 0],
                            ..
                        }
                    )
                    || matches!(
                        (&self.state, &event.operation),
                        (State::Playing, Operation::LogEnd { mode: 1, .. })
                            | (
                                State::Silent,
                                Operation::LogEnd {
                                    mode: 0,
                                    timing_ms: [0, 0, 0]
                                }
                            )
                    )),
            "unexpected LUCA voice end"
        );
        self.state = State::AwaitingEnd(event);
        Ok(())
    }

    // Win32 can publish consecutive LOG records before one LOG_END.
    fn accepts_log(&self, vm: &Scenario) -> bool {
        self.idle() || vm.lb_en() && matches!(self.state, State::Playing | State::Silent)
    }

    pub(crate) fn unread(&self) -> bool {
        !self.idle() && !self.already_read
    }

    pub(crate) fn idle(&self) -> bool {
        matches!(self.state, State::Idle)
    }

    pub fn waiting(&self) -> bool {
        matches!(self.state, State::Publishing(..) | State::AwaitingEnd(_))
    }

    pub fn poll(
        &mut self,
        vm: &mut Scenario,
        host: &mut dyn HostServices,
        skip: bool,
    ) -> Result<()> {
        let next = match &self.state {
            State::Publishing(event, ticket) => {
                ensure!(vm.owns(event), "stale LUCA voice publication");
                let info = host.audio_preparation(self.client, *ticket)?;
                ensure!(info.channel == self.channel, "LUCA voice channel mismatch");
                match info.phase {
                    AudioPreparePhase::Pending => return Ok(()),
                    AudioPreparePhase::Failed => {
                        host.release_audio(self.client, *ticket)?;
                        self.state = State::Idle;
                        bail!("LUCA voice publication failed: {:?}", info.error)
                    }
                    AudioPreparePhase::Ready => host.release_audio(self.client, *ticket)?,
                }
                State::Playing
            }
            State::AwaitingEnd(event) => {
                ensure!(vm.owns(event), "stale LUCA voice end");
                if host.audio_playing(self.client, self.channel)? {
                    if !skip {
                        return Ok(());
                    }
                    self.stop(host)?;
                }
                State::Idle
            }
            _ => return Ok(()),
        };
        match std::mem::replace(&mut self.state, next) {
            State::Publishing(event, _) | State::AwaitingEnd(event) => vm.complete(event),
            _ => unreachable!(),
        }
    }

    pub(crate) fn stop(&self, host: &mut dyn HostServices) -> Result<()> {
        Ok(host.submit_audio(
            self.client,
            AudioRequest::Stop {
                channel: self.channel,
                fade_ms: 0.,
            },
        )?)
    }

    /// Cancel publication and stop any already published sound on shutdown.
    pub fn close(self, host: &mut dyn HostServices) -> Result<()> {
        if let State::Publishing(_, ticket) = self.state {
            host.release_audio(self.client, ticket)?;
        }
        if !matches!(self.state, State::Idle) {
            self.stop(host)?;
        }
        Ok(())
    }
}
