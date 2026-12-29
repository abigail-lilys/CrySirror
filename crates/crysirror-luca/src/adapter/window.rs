// SPDX-License-Identifier: MPL-2.0
//! Held MESSAGE pages. The host lays out localized text using
//! the game's fixed-size faces or the project's explicit alias.
use super::*;
pub(super) mod dialog;
mod rewind;
use crate::save::{
    BACKLOG_LIMIT, PAGE_BYTES,
    write::{Backlog, Bookmark, Snapshot},
};
use crysirror_core::service::{
    AudioParameters, AudioPlaylist, AudioPlaylistNode, AudioRequest, PcmBus, PreparedAudioChannels,
};
use crysirror_scene::layer::{GlyphFade, Paint};
use rewind::Rewind;

struct Reveal {
    fade: GlyphFade,
    start: u64,
    last: u64,
    complete: serde_json::Value,
}

// 0x240340 and 0x2411C0. The English factor truncates before
// converting from sixteenths of a 60 Hz tick.
fn glyph_interval(speed: u8, language: Language) -> u32 {
    let n = u32::from(speed) * 8;
    if language == Language::English {
        n * 65 / 100
    } else {
        n
    }
}

const FACE: u32 = 0x4c55_010d;
const PANEL: u32 = 0x4c55_0100;
const TEXT: u32 = PANEL + 1;
const AUTO: u32 = PANEL + 5;
const REVIEW: [u32; 4] = [PANEL + 2, PANEL + 3, PANEL + 4, PANEL + 6];
const IDS: [u32; 2] = [PANEL, TEXT];

mod background;
use background::Mode;
pub(super) use background::{Backgrounds, backgrounds};

enum Speech {
    Publishing(Event),
    Waiting(Event),
}

struct ReviewPage {
    voices: Box<[u16]>,
    bookmark: Bookmark,
}

pub(super) struct Window {
    game: Harmonia,
    language: Language,
    rewind: Rewind,
    pub(super) faces: Option<Arc<font::Faces>>,
    pub(super) auto: auto::AutoRead,
    pub(super) keep_voice: bool,
    voice: PreparedAudioChannels,
    speech: Option<Speech>,
    closing: Option<u64>,
    portrait: Option<String>,
    visible: bool,
    shifted: bool,
    mode: Mode,
    backgrounds: Option<Backgrounds>,
    paths: [Option<String>; 2],
    appearance: TextOptions,
    read: Vec<bool>,
    reveal: Option<Reveal>,
    page: String,
    captions: Vec<crate::save::StoryCaption>,
    finished: Option<String>,
    pub(super) backlog: Backlog,
    history: crysirror_text::page_history::PageHistory<ReviewPage>,
    page_voices: Vec<u16>,
    voices: Arc<dyn crysirror_resource::Archive>,
    speakers: Option<Arc<speakers::Speakers>>,
    replay_read: Option<Task<(AudioPlaylist, f32)>>,
    replay: PreparedAudioChannels,
    continuation: Option<u32>,
    held: Option<(Event, Option<u64>)>,
}

fn submit(host: &mut dyn HostServices, client: ClientId, layers: serde_json::Value) -> Result<()> {
    Ok(host.submit_engine(client, 1, &serde_json::to_vec(&json!({"layers":layers}))?)?)
}

impl Window {
    pub(super) fn record_log(&mut self, event: &Event, language: Language) -> Result<()> {
        let Operation::Text(line) = &event.operation else {
            bail!("invalid LUCA log receipt")
        };
        let page = line.localized(language);
        if !page.is_empty() {
            let voices = if line.voice == 0 {
                vec![]
            } else {
                vec![line.voice]
            };
            ensure!(
                self.history.record_with(
                    page.to_owned(),
                    ReviewPage {
                        voices: voices.into_boxed_slice(),
                        bookmark: self.backlog.finished(None)
                    }
                ),
                "LUCA history page outside budget"
            );
        }
        Ok(())
    }

    pub(super) fn new(machine: &Machine, appearance: TextOptions) -> Self {
        let client = machine.vm.client;
        Self {
            game: machine.game.clone(),
            language: machine.language,
            rewind: Rewind::Idle,
            faces: None,
            auto: Default::default(),
            keep_voice: false,
            voice: PreparedAudioChannels::new(client),
            speech: None,
            closing: None,
            portrait: None,
            visible: false,
            shifted: false,
            mode: Mode::Dialogue,
            backgrounds: machine.banks.windows.clone(),
            paths: [None, None],
            appearance,
            read: Vec::new(),
            reveal: None,
            page: String::new(),
            captions: Vec::new(),
            finished: None,
            backlog: Backlog::default(),
            history: crysirror_text::page_history::PageHistory::with_metadata(
                BACKLOG_LIMIT,
                BACKLOG_LIMIT * PAGE_BYTES,
            ),
            page_voices: Vec::new(),
            voices: machine.voices(),
            speakers: machine.banks.speakers.clone(),
            replay_read: None,
            replay: PreparedAudioChannels::new(client),
            continuation: None,
            held: None,
        }
    }

    pub(super) fn voice_group(&self, id: u16) -> Result<&'static str> {
        Ok(match &self.speakers {
            Some(s) => speakers::GROUPS[s.speaker(id)?],
            None => Group::Dialogue.name(),
        })
    }

    fn voice_request(&self, id: u16, clip: Clip) -> Result<AudioRequest> {
        Ok(AudioRequest::Play {
            channel: 0,
            source: clip.source,
            intro: None,
            parameters: AudioParameters {
                bus: PcmBus::Voice,
                decode_gain: clip.gain,
                mix_group: Some(self.voice_group(id)?.into()),
                ..Default::default()
            },
        })
    }

    pub(super) fn speech(
        &mut self,
        host: &mut dyn HostServices,
        vm: &Scenario,
        event: Event,
        id: u16,
        clip: Clip,
    ) -> Result<()> {
        ensure!(
            vm.owns(&event) && self.speech.is_none(),
            "stale LUCA speech"
        );
        let request = self.voice_request(id, clip)?;
        self.stop_voice(host)?;
        self.voice.begin(host, request)?;
        self.speech = Some(Speech::Publishing(event));
        Ok(())
    }

    pub(super) fn wait_speech(&mut self, vm: &Scenario, event: Event) -> Result<()> {
        ensure!(
            vm.owns(&event) && self.speech.is_none(),
            "stale LUCA speech wait"
        );
        self.speech = Some(Speech::Waiting(event));
        Ok(())
    }

    pub(super) fn speech_waiting(&self) -> bool {
        matches!(self.speech, Some(Speech::Waiting(_)))
    }

    pub(super) fn show(
        &mut self,
        host: &mut dyn HostServices,
        vm: &Scenario,
        event: Event,
        config: &Config,
        source: Option<Clip>,
    ) -> Result<()> {
        let caption = vm.saved_caption(&event)?;
        let continuation = self.continuation.is_some();
        let read = !continuation && vm.tint_read(&caption)?;
        let initial = self.page.chars().filter(|c| !c.is_control()).count();
        let request = self.compose(vm, event, config, source, None, read)?;
        if continuation {
            return Ok(());
        }
        self.captions.push(caption);
        let layers = self.message_layers(
            host,
            vm.client,
            config,
            None,
            self.appearance,
            Some(initial),
        )?;
        if let Some(request) = request {
            self.stop_voice(host)?;
            self.voice.begin(host, request)?;
        }
        submit(host, vm.client, json!(layers))
    }

    fn save_page(&self, vm: &Scenario) -> Result<(&Event, &[crate::save::StoryCaption])> {
        ensure!(self.portrait.is_none(), "unsupported LUCA save with FACE");
        let (event, None) = self.held.as_ref().context("LUCA save outside dialogue")? else {
            bail!("LUCA save during window close")
        };
        // A split wait holds the empty finish receipt. The sole caption
        // still refers to the voiced MESSAGE before the intervening cues.
        let current = vm.saved_caption(event)?;
        let split = matches!(&event.operation, Operation::Text(row) if row.empty_finish());
        ensure!(
            self.input()
                && (1..=16).contains(&self.captions.len())
                && if split {
                    self.captions.len() == 1 && self.finished.is_some()
                } else {
                    self.captions.last() == Some(&current)
                },
            "unsupported LUCA caption or page length"
        );
        Ok((event, &self.captions))
    }

    pub(super) fn snapshot(
        &self,
        vm: &Scenario,
        host: &mut dyn HostServices,
        stage: &Stage,
        mixer: &Mixer,
    ) -> Result<Snapshot> {
        let (event, captions) = self.save_page(vm)?;
        Snapshot::capture(
            vm,
            event,
            captions,
            stage.snapshot(host)?,
            mixer.snapshot(host, vm.client)?,
            &self.backlog,
        )
    }

    pub(super) fn checkpoint(
        &mut self,
        vm: &Scenario,
        event: &Event,
        host: &mut dyn HostServices,
        stage: &Stage,
        mixer: &Mixer,
    ) {
        // Recording an optional jump point must never block scenario
        // execution on a scene that lacks a native disk representation.
        let frame = stage.snapshot(host).and_then(|scene| {
            Snapshot::capture(
                vm,
                event,
                &[],
                scene,
                mixer.snapshot(host, vm.client)?,
                &self.backlog,
            )
        });
        if let Ok(frame) = frame {
            self.backlog.checkpoint(frame);
        }
    }
    pub(super) fn restore_history(
        &mut self,
        story: &crate::save::StoryData,
        language: Language,
        cx: &DecodeContext,
        rewound: bool,
    ) -> Result<()> {
        // A rewind has already removed the held row. Even an identical
        // predecessor is a separate visit to the same instruction.
        let recorded = !rewound && self.finished.is_some() && story.current_in_backlog();
        self.backlog = Backlog::from_story(story, recorded);
        for page in story.history(language, cx, recorded)? {
            ensure!(
                self.history.record_with(
                    page.text,
                    ReviewPage {
                        voices: page.voices,
                        bookmark: page
                            .destination
                            .map(|i| self.backlog.bookmark(i))
                            .unwrap_or_default(),
                    }
                ),
                "LUCA history page outside budget"
            );
        }
        Ok(())
    }

    pub(super) fn restore(
        &mut self,
        vm: &Scenario,
        event: Event,
        cx: &DecodeContext,
        config: &Config,
        story: &crate::save::StoryData,
        requests: &mut Vec<AudioRequest>,
    ) -> Result<()> {
        let Operation::Text(wait) = &event.operation else {
            bail!("missing LUCA saved message")
        };
        let split = story.split_caption();
        ensure!(
            wait.empty_finish() == split.is_some(),
            "missing LUCA split caption"
        );
        let voice = split.unwrap_or(wait).voice;
        let source = (voice != 0)
            .then(|| {
                crate::voice::source(&*self.voices, voice, cx, speakers::levels(&self.speakers))
            })
            .transpose()?;
        // Earlier rows on a spread are complete text, never voice restarts.
        let captions = story.previous_lines()?;
        self.captions
            .extend_from_slice(&story.current().captions[..captions.len()]);
        self.captions.push(if split.is_some() {
            story.current().captions[0]
        } else {
            vm.saved_caption(&event)?
        });
        for row in captions {
            let text = row.localized(config.language);
            ensure!(
                row.kind == Kind::Message
                    && row.control == 3
                    && text.ends_with('\n')
                    && !text[..text.len() - 1].chars().any(char::is_control)
                    && self.page.len() + text.len() <= PAGE_BYTES,
                "inconsistent saved LUCA message page"
            );
            self.page.push_str(text);
            if row.voice != 0 {
                self.page_voices.push(row.voice);
            }
        }
        for caption in &self.captions[..captions.len()] {
            self.read.push(vm.tint_read(caption)?);
        }
        let read = vm.tint_read(&self.captions[captions.len()])?;
        let request = self.compose(vm, event, config, source, split, read)?;
        if let Some(request) = request {
            self.voice = PreparedAudioChannels::from_replacement(vm.client, [0]);
            requests.push(request);
        }
        Ok(())
    }

    fn compose(
        &mut self,
        vm: &Scenario,
        event: Event,
        config: &Config,
        source: Option<Clip>,
        restored_split: Option<&crate::script::Dialogue>,
        read: bool,
    ) -> Result<Option<AudioRequest>> {
        let Operation::Text(line) = &event.operation else {
            bail!("expected LUCA MESSAGE")
        };
        // Restoring uses the original text and voice with the *finish*
        // event. The VM never replays the intervening operations.
        let line = restored_split.unwrap_or(line);
        ensure!(
            matches!(line.kind, Kind::Message)
                && (line.voice != 0) == source.is_some()
                && (matches!(line.control, 0x03 | 0x05 | 0x0b)
                    || vm.lb_en() && matches!(line.control, 1 | 2 | 4)),
            "unsupported LUCA message voice or controls"
        );
        // Win64 0x1AB9D0 calls bit 1 "wait" and bit 3 "finish".
        // Unfinished pages retain their explicit trailing line break.
        let text = line.localized(config.language);
        // An empty finish with the same suffix resumes the displayed
        // caption after a timed pose change. It does not replay the voice.
        if let Some(id) = self.continuation {
            ensure!(
                line.value == Some(id) && line.empty_finish(),
                "unmatched LUCA message continuation"
            );
            self.continuation = None;
            self.held = Some((event, None));
            return Ok(None);
        }
        // LB_EN 0x491DB0 stores wait, continue and finish in bits 0..2.
        // Control 5 completes a manual page without a split receipt.
        if line.control == 0x05 && !vm.lb_en() && restored_split.is_none() {
            ensure!(
                source.is_some() && self.page.is_empty(),
                "unsupported LUCA continued message"
            );
            self.continuation = Some(line.value.context("LUCA continuation ID")?);
        }
        let finish = if vm.lb_en() {
            line.control & 4 != 0 || line.control == 11
        } else {
            line.control & 8 != 0 || line.control == 0x05
        };
        let body = if finish || vm.lb_en() {
            text
        } else {
            text.strip_suffix('\n').context("LUCA page break")?
        };
        ensure!(
            (!body.is_empty() || vm.lb_en() && !self.page.is_empty())
                && !body
                    .chars()
                    .any(|ch| ch.is_control() && !(vm.lb_en() && ch == '\n'))
                && self.page.len() + text.len() <= PAGE_BYTES,
            "unsupported LUCA formatted message"
        );
        self.auto.caption(body, config.language, config.auto_timing);
        // 0x1D523D reads the scenario word even for a single MESSAGE.
        // Reduced scripts can also open pages with explicit row breaks.
        self.mode = match vm.assigned(30009).unwrap_or(0) {
            0 if vm.lb_en() => Mode::Dialogue,
            0 if finish && self.page.is_empty() => Mode::Dialogue,
            0 | 1 => Mode::Page,
            2 => Mode::Intertitle,
            n => bail!("unsupported LUCA message window {n}"),
        };
        // Ordinary MESSAGE uses the same numbered VOICE bank as LOG_BEGIN.
        // Wait for publication, then hold the text independently of voice EOF.
        let request = if let Some(clip) = source {
            ensure!(self.page_voices.len() < 64, "LUCA page voice count");
            self.page_voices.push(line.voice);
            Some(self.voice_request(line.voice, clip)?)
        } else {
            None
        };
        self.page.push_str(text);
        // Completion may mark this record read before the next row arrives.
        // Freeze each row's ink decision for the lifetime of this page.
        if vm.lb_en() {
            // A fragment can append to the last row or open several rows.
            self.read
                .resize(self.page.split_inclusive('\n').count(), read);
        } else {
            self.read.push(read);
        }
        if finish {
            // A split caption is committed only at its empty finish wait.
            self.finished = Some(std::mem::take(&mut self.page));
        }
        self.closing = None;
        self.visible = true;
        self.held = Some((event, None));
        Ok(request)
    }

    pub(super) fn message_layers(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        config: &Config,
        faces: Option<&font::Faces>,
        appearance: TextOptions,
        initial: Option<usize>,
    ) -> Result<[serde_json::Value; 2]> {
        let background = self.background(host, client, config.title, appearance)?;
        let faces = faces.or(self.faces.as_deref());
        let spread = self.mode != Mode::Dialogue;
        let text = self.finished.as_deref().unwrap_or(&self.page);
        let first = *self.read.first().context("missing LUCA message ink")?;
        let (panel, area, size) = self.bounds();
        let (font, size) = faces.map_or((config.font.as_str(), size), |faces| faces.select(spread));
        let mixed = appearance.mark_read && self.read.iter().any(|&read| read != first);
        let interval = glyph_interval(appearance.speed, config.language);
        let animate = initial.filter(|_| interval > 0);
        // 0x339C70 selects a 46 + 19 or 44 + 21 pixel row. Retain
        // the same positions through reveal, restyle and restoration.
        let pitched = spread && faces.is_some() && self.backgrounds.is_some();
        let run = if pitched || mixed || animate.is_some() {
            let spans = text
                .split_inclusive('\n')
                .zip(&self.read)
                .map(|(part, &read)| (part, appearance.ink(read)))
                .collect::<Vec<_>>();
            ensure!(
                spans.len() == self.read.len()
                    && spans.iter().map(|(s, _)| s.len()).sum::<usize>() == text.len(),
                "LUCA caption ink mismatch"
            );
            let layout = host.text_measurement(client)?;
            let bounds = [area[2], area[3]];
            Some(if pitched {
                Paint::wrapped_spans_with_pitch(layout.as_ref(), font, size, bounds, &spans, 65)?
            } else {
                Paint::wrapped_spans(layout.as_ref(), font, size, bounds, &spans)?
            })
        } else {
            None
        };
        let mut paint = if pitched || mixed {
            serde_json::to_value(run.as_ref().context("missing positioned LUCA text")?)?
        } else {
            json!({"kind":"text","text":text,"color":appearance.ink(first),"font":font,"size":size})
        };
        // Restores and restyling present a completed wait. Only a live
        // MESSAGE starts a new reveal, including the voiced half of a split.
        if let (Some(prefix), Some(run @ Paint::GlyphRun { .. })) = (animate, run) {
            let fade = GlyphFade::new(run, prefix, interval, 16, |c| {
                matches!(c, ' ' | '\u{3000}' | '\u{ff3f}')
            })?;
            if let Some(frame) = fade.sample(0) {
                let complete = std::mem::replace(&mut paint, serde_json::to_value(frame)?);
                self.reveal = Some(Reveal {
                    fade,
                    start: host.now_ms(),
                    last: 0,
                    complete,
                });
            }
        }
        Ok([
            json!({"op":"put","layer":{"id":PANEL,"rect":panel,"order":[8,0],"paint":background}}),
            json!({"op":"put","layer":{"id":TEXT,"rect":area,"order":[8,1],"paint":paint}}),
        ])
    }

    // Repaint the held caption without committing the wait, appending
    // to history, restarting its voice or re-running script operations.
    pub(super) fn restyle(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        settings: &Settings,
        replacement: Option<Arc<font::Faces>>,
    ) -> Result<()> {
        if self.visible && (replacement.is_some() || self.appearance != settings.text) {
            let faces = replacement.as_deref();
            let layers =
                self.message_layers(host, client, &settings.config, faces, settings.text, None)?;
            submit(host, client, json!(layers))?;
        }
        if let Some(faces) = replacement {
            self.faces = Some(faces);
        }
        self.appearance = settings.text;
        Ok(())
    }

    // 0x18DA90 dispatches to cFadeCore<int> + 64 (0x253B0). This changes the
    // current opacity without retiring the caption or holding the script.
    pub(super) fn fade(
        &self,
        host: &mut dyn HostServices,
        client: ClientId,
        alpha: u8,
        frames: u16,
    ) -> Result<()> {
        ensure!(
            self.visible && self.closing.is_none(),
            "LUCA fade requires an open window"
        );
        self.animate_opacity(host, client, alpha, frames)?;
        Ok(())
    }

    fn animate_opacity(
        &self,
        host: &mut dyn HostServices,
        client: ClientId,
        alpha: u8,
        frames: u16,
    ) -> Result<u64> {
        let duration = (u64::from(frames) * 1000).div_ceil(60);
        let commands: Vec<_> = IDS
            .into_iter()
            .chain(self.portrait.as_ref().map(|_| FACE))
            .map(|id| {
                json!({
                    "op":"begin_motion", "id":id,
                    "track":{"property":"opacity","to":alpha,"duration":duration}
                })
            })
            .collect();
        submit(host, client, json!(commands))?;
        Ok(host.now_ms().saturating_add(duration))
    }

    pub(super) fn hide(
        &mut self,
        host: &mut dyn HostServices,
        vm: &mut Scenario,
        event: Event,
        frames: u16,
        overlap: bool,
    ) -> Result<()> {
        ensure!(
            self.continuation.is_none(),
            "LUCA close during continuation"
        );
        if !self.visible || frames == 0 {
            self.clear(host, vm.client)?;
            return vm.complete(event);
        }
        let until = self.animate_opacity(host, vm.client, 0, frames)?;
        if overlap {
            self.closing = Some(until);
            return vm.complete(event);
        }
        self.held = Some((event, Some(until)));
        Ok(())
    }
    pub(super) fn revealing(&self) -> bool {
        self.reveal.is_some()
    }

    fn update_reveal(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        finish: bool,
    ) -> Result<()> {
        let Some(reveal) = &mut self.reveal else {
            return Ok(());
        };
        let elapsed = host
            .now_ms()
            .saturating_sub(reveal.start)
            .saturating_mul(960)
            / 1000;
        if !finish && elapsed == reveal.last {
            return Ok(());
        }
        let frame = if finish {
            None
        } else {
            reveal.fade.sample(elapsed)
        };
        let done = frame.is_none();
        let paint = match frame {
            Some(frame) => serde_json::to_value(frame)?,
            None => reveal.complete.take(),
        };
        submit(
            host,
            client,
            json!([{"op":"set_paint","id":TEXT,"paint":paint}]),
        )?;
        reveal.last = elapsed;
        if done {
            self.reveal = None;
        }
        Ok(())
    }

    // Approximate Win32 screen 9 with the two caption layers. Always
    // derive geometry from the resting bounds so repeated ticks cannot drift.
    pub(super) fn shift(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        offset: Option<[f32; 2]>,
    ) -> Result<()> {
        if !self.visible || (offset.is_none() && !self.shifted) {
            return Ok(());
        }
        let [x, y] = offset.unwrap_or_default();
        let (panel, text, _) = self.bounds();
        let move_layer = |id, rect: [u32; 4]| {
            let [left, top, w, h] = rect;
            json!({"op":"set_rect","id":id,"rect":[left as f32+x,top as f32+y,w,h]})
        };
        submit(
            host,
            client,
            json!([move_layer(PANEL, panel), move_layer(TEXT, text)]),
        )?;
        self.shifted = offset.is_some();
        Ok(())
    }

    pub(super) fn advance(&mut self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        if self.closing.is_some_and(|end| host.now_ms() >= end) {
            self.clear(host, client)?;
        }
        self.update_reveal(host, client, false)
    }
    fn disarm(&mut self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        if self.auto.armed() {
            submit(host, client, json!([{"op":"remove","id":AUTO}]))?;
            self.auto.disarm();
        }
        Ok(())
    }

    pub(super) fn cancel_auto(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
    ) -> Result<()> {
        self.auto.enabled = false;
        self.disarm(host, client)
    }

    pub(super) fn poll(
        &mut self,
        host: &mut dyn HostServices,
        vm: &mut Scenario,
        advance: bool,
        font: &str,
        stage: &Stage,
        mixer: &Mixer,
    ) -> Result<bool> {
        // Consume a manual edge on the last displayed (partial) frame,
        // even when this tick's clock would otherwise finish the text.
        let completed_by_click = advance && self.revealing() && !stage.fast_forward;
        if advance {
            self.update_reveal(host, vm.client, true)?;
        }
        self.advance(host, vm.client)?;
        if self.held.is_none() && self.speech.is_none() {
            return Ok(true);
        }
        if let Some(failure) = self.voice.poll(host)?.first() {
            bail!("LUCA message voice failed: {:?}", failure.error)
        }
        if self.voice.is_pending(0) {
            return Ok(false);
        }
        // VOICE with ID zero re-enters until playback ends or is skipped.
        // A nonzero ID releases the script as soon as the clip is published.
        if self.speech_waiting() && host.audio_playing(vm.client, 0)? {
            if !advance {
                return Ok(false);
            }
            if !self.keep_voice {
                self.stop_voice(host)?;
            }
        }
        if let Some(Speech::Publishing(event) | Speech::Waiting(event)) = self.speech.take() {
            vm.complete(event)?;
            return Ok(true);
        }
        let (_, deadline) = self.held.as_ref().context("missing LUCA message")?;
        if self.continuation.is_some() {
            let (event, _) = self.held.take().context("missing LUCA continued message")?;
            vm.complete(event)?;
            return Ok(true);
        }
        if self.revealing() || completed_by_click {
            return Ok(false);
        }
        if let Some(until) = deadline {
            if host.now_ms() < *until {
                return Ok(false);
            }
            self.clear(host, vm.client)?;
        } else if vm.lb_en()
            && matches!(&self.held,Some((Event{operation:Operation::Text(line),..},_)) if line.control&1==0)
        {
            // A non-waiting fragment proceeds after its reveal.
        } else if self.auto.enabled {
            let playing = host.audio_playing(vm.client, 0)?;
            if !self.auto.armed() {
                submit(
                    host,
                    vm.client,
                    json!([
                        {"op":"put","layer":{"id":AUTO,"rect":[1690,24,178,48],"order":[9,3],"paint":{"kind":"text","text":"AUTO","font":font,"size":30}}}
                    ]),
                )?;
            }
            if !self.auto.due(host.now_ms(), playing) {
                return Ok(false);
            }
            self.disarm(host, vm.client)?;
        } else if !advance {
            return Ok(false);
        }
        // Keep unsupported pages readable, without a jump target.
        let bookmark = self.finished.is_some().then(|| {
            let frame = if vm.system.is_some() {
                self.snapshot(vm, host, stage, mixer).ok()
            } else {
                None
            };
            self.backlog.finished(frame)
        });
        if !self.keep_voice {
            self.stop_voice(host)?;
        }
        let (event, _) = self.held.take().context("missing LUCA message")?;
        vm.complete(event)?;
        if let Some(page) = self.finished.take() {
            self.captions.clear();
            self.read.clear();
            ensure!(
                self.history.record_with(
                    page,
                    ReviewPage {
                        voices: std::mem::take(&mut self.page_voices).into_boxed_slice(),
                        bookmark: bookmark.context("missing LUCA page bookmark")?,
                    }
                ),
                "LUCA history page outside budget"
            );
        }
        Ok(true)
    }
    pub(super) fn unread(&self, vm: &Scenario) -> Result<bool> {
        Ok(matches!(self.held, Some((_, None))) && !vm.current_read()?)
    }

    pub(super) fn reviewing(&self) -> bool {
        self.history.selected().is_some()
    }

    pub(super) fn review_voices(&self) -> Option<&[u16]> {
        self.history
            .selected_metadata()
            .map(|row| row.voices.as_ref())
    }

    pub(super) fn loading_review(&self) -> bool {
        self.replay_read.is_some() || self.replay.is_pending(0) || self.rewind.loading()
    }

    fn stop_replay(&mut self, host: &mut dyn HostServices) -> Result<()> {
        self.replay_read = None;
        self.replay.shutdown(host)?;
        Ok(())
    }

    fn replay_page(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
    ) -> Result<()> {
        let Some(ids) = self
            .review_voices()
            .filter(|ids| !ids.is_empty())
            .map(Box::<[u16]>::from)
        else {
            return Ok(());
        };
        // Reading the overlay alone preserves the live voice. Explicit
        // replay takes over channel zero without releasing the live receipt.
        self.voice.shutdown(host)?;
        self.stop_replay(host)?;
        // A single page can contain several speakers. The playlist owns
        // one transport and passes through the dialogue group once.
        let mut gains = Vec::with_capacity(ids.len());
        for &id in &ids {
            let group = self.voice_group(id)?;
            gains.push(if group == Group::Dialogue.name() {
                1.
            } else {
                host.audio_mix_group(client, group)?
                    .context("missing LUCA speaker mix group")?
                    .settings
                    .gain
            });
        }
        let voices = self.voices.clone();
        let speakers = self.speakers.clone();
        self.replay_read = Some(pool.spawn(move |cancel| {
            let cx = DecodeContext::new(client).with_cancellation(cancel);
            let mut clips = Vec::with_capacity(ids.len());
            let mut remaining = 16 * 1024 * 1024usize;
            let mut scale = 1f32;
            for (&id, gain) in ids.iter().zip(&mut gains) {
                cx.check_cancelled()?;
                let clip = crate::voice::source(&*voices, id, &cx, speakers::levels(&speakers))?;
                remaining = remaining
                    .checked_sub(clip.source.bytes.len())
                    .context("LUCA page voice byte limit")?;
                *gain *= clip.gain;
                scale = scale.max(*gain);
                clips.push(clip.source);
            }
            // Node gains are attenuations. Carry any boost on the shared
            // decode stage so each clip retains its own effective gain.
            let sequence = gains
                .into_iter()
                .enumerate()
                .map(|(i, gain)| AudioPlaylistNode::ClipWithGain {
                    index: i as u16,
                    gain: gain / scale,
                })
                .collect();
            Ok((
                AudioPlaylist {
                    clips,
                    program: AudioPlaylistNode::Sequence(sequence),
                },
                scale,
            ))
        })?);
        Ok(())
    }

    fn poll_replay(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if let Some(task) = &mut self.replay_read
            && let Some((source, decode_gain)) = task.poll_owner()?
        {
            self.replay_read = None;
            self.replay.begin(
                host,
                AudioRequest::PlayPlaylist {
                    channel: 0,
                    source,
                    parameters: AudioParameters {
                        bus: PcmBus::Voice,
                        decode_gain,
                        mix_group: Some(Group::Dialogue.name().into()),
                        ..Default::default()
                    },
                },
            )?;
        }
        if let Some(failure) = self.replay.poll(host)?.first() {
            bail!("LUCA history voice failed: {:?}", failure.error);
        }
        Ok(())
    }

    fn close_review(&mut self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        self.stop_replay(host)?;
        self.cancel_rewind(host, client)?;
        submit(
            host,
            client,
            json!(REVIEW.map(|id| json!({"op":"remove","id":id}))),
        )?;
        self.history.close();
        Ok(())
    }

    // This host overlay never replaces the MESSAGE layers or consumes a VM
    // receipt. In particular the key closing history cannot advance the page.
    pub(super) fn review(
        &mut self,
        host: &mut dyn HostServices,
        vm: &Scenario,
        pressed: u64,
        font: &str,
        pool: &TaskPool,
        stage: &mut Stage,
    ) -> Result<bool> {
        let client = vm.client;
        let active = self.reviewing();
        if active && self.rewind_input(host, vm, pressed, font, pool, stage)? {
            return Ok(true);
        }
        if active
            && pressed
                & (buttons::ESCAPE
                    | buttons::MOUSE_RIGHT
                    | buttons::MOUSE_LEFT
                    | buttons::ENTER
                    | buttons::SPACE)
                != 0
        {
            self.close_review(host, client)?;
            return Ok(true);
        }
        let changed = if pressed & (buttons::PAGE_UP | buttons::WHEEL_UP | buttons::UP) != 0
            || !active && pressed & buttons::KEY_M != 0
        {
            self.history.older()
        } else if active
            && pressed & (buttons::PAGE_DOWN | buttons::WHEEL_DOWN | buttons::DOWN) != 0
        {
            self.history.newer()
        } else {
            false
        };
        if !changed {
            if active {
                if pressed & buttons::KEY_V != 0 {
                    self.replay_page(host, client, pool)?;
                }
                self.poll_replay(host)?;
            }
            return Ok(active);
        }
        self.stop_replay(host)?;
        if let Some((page, index, count)) = self.history.selected() {
            let (page_font, size) = self
                .faces
                .as_ref()
                .map_or((font, 36), |faces| faces.history());
            let hint = if self.review_voices().is_some_and(|ids| !ids.is_empty()) {
                "    [V] ▶"
            } else {
                ""
            };
            submit(
                host,
                client,
                json!([
                    {"op":"put","layer":{"id":REVIEW[0],"rect":[0,0,1920,1080],"order":[9,0],"paint":{"kind":"solid","color":[10,16,28,242]}}},
                    {"op":"put","layer":{"id":REVIEW[1],"rect":[120,100,1680,920],"order":[9,1],"paint":{"kind":"text","text":page,"font":page_font,"size":size}}},
                    {"op":"put","layer":{"id":REVIEW[2],"rect":[120,32,420,50],"order":[9,2],"paint":{"kind":"text","text":format!("{index} / {count}{hint}"),"font":font,"size":28}}},
                    self.rewind_hint(vm, font)
                ]),
            )?;
        } else {
            self.close_review(host, client)?;
        }
        Ok(true)
    }

    pub(super) fn input(&self) -> bool {
        self.continuation.is_none()
            && !self.revealing()
            && !self.voice.is_pending(0)
            && matches!(self.held, Some((_, None)))
            && !matches!(&self.held,Some((Event{operation:Operation::Text(line),..},_)) if matches!(line.control,2|4))
    }
    pub(super) fn stop_voice(&mut self, host: &mut dyn HostServices) -> Result<()> {
        self.voice.shutdown(host)?;
        Ok(())
    }
    pub(super) fn retire_backgrounds(&self, paths: &mut Vec<String>) {
        paths.extend(self.paths.iter().flatten().cloned());
    }

    pub(super) fn close(&mut self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        let mut result = self.clear(host, client);
        for path in self.paths.iter().flatten() {
            result = result.and(
                host.release_image_resource(client, path)
                    .map_err(Into::into),
            );
        }
        result
    }

    pub(super) fn clear(&mut self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        if !self.keep_voice {
            self.stop_voice(host)?;
        }
        self.clear_text(host, client)
    }

    // FACE uses group 8, slot 0. The message window commits it
    // immediately (0x1D6F00), independent of a pending scene DRAW.
    pub(super) fn set_face(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        picture: Option<crate::stage::Bitmap>,
    ) -> Result<()> {
        let next = if let Some(p) = picture {
            let upload = host.publish_image_resource(client, FACE, p.image)?;
            let path = upload.path.relative().to_owned();
            if let Err(e) = submit(
                host,
                client,
                json!([{"op":"put","layer":{"id":FACE,"order":[8,0],"rect":p.rect,"paint":{"kind":"image","asset":path}}}]),
            ) {
                host.release_image_resource(client, &path)?;
                return Err(e);
            }
            Some(path)
        } else {
            if self.portrait.is_some() {
                submit(host, client, json!([{"op":"remove","id":FACE}]))?;
            }
            None
        };
        if let Some(old) = std::mem::replace(&mut self.portrait, next) {
            host.release_image_resource(client, &old)?;
        }
        Ok(())
    }

    // MESSAGE_CLEAR erases the page independently of the voice channel.
    pub(super) fn clear_text(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
    ) -> Result<()> {
        self.disarm(host, client)?;
        self.set_face(host, client, None)?;
        self.closing = None;
        self.continuation = None;
        self.reveal = None;
        self.page.clear();
        self.captions.clear();
        self.read.clear();
        self.page_voices.clear();
        self.finished = None;
        if self.reviewing() {
            self.close_review(host, client)?;
        }
        if self.visible {
            submit(
                host,
                client,
                json!(IDS.map(|id| json!({"op":"remove","id":id}))),
            )?;
            self.visible = false;
        }
        Ok(())
    }
}
