// SPDX-License-Identifier: MPL-2.0
//! Installed Harmonia Full HD client. A single cancellable job owns
//! chapter execution and asset reads. Only the owner commits side effects.
mod album;
mod anime;
mod auto;
mod battle;
mod credits;
mod densen;
mod film;
mod font;
mod horror;
mod interlude;
mod moji;
mod panel;
mod restore;
mod scene;
mod settings;
mod slots;
mod speakers;
use crate::save::options::TextOptions;
use panel::Panel;
use settings::{Group, Settings};
mod sound;
mod timing;
mod title;
mod vibration;
mod window;
mod worker;

use crate::{
    Harmonia, Language,
    clip::Clip,
    media::Media,
    script::Kind,
    stage::{Pictures, Prepared, Stage},
    vm::{Event, Location, Operation, Scenario},
    voice::{LogVoice, VoiceChannel},
};
use anyhow::{Context, Result, bail, ensure};
pub use auto::AutoTiming;
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{CivilTimeQuery, CivilTimeState, HostServices, InputFrame, buttons},
    state::ClientId,
    vm::{VmAdapter, VmYield},
};
use crysirror_resource::DecodeContext;
use crysirror_tasks::{Task, TaskPool};
use serde_json::json;
use sound::{Mixer, Sound};
use std::sync::Arc;
use window::Window;
use worker::{Banks, Command, Machine};

const ADVANCE: u64 = buttons::MOUSE_LEFT | buttons::ENTER | buttons::SPACE;

pub const ENGINE_ID: &str = "luca";
pub const CANVAS: [u32; 2] = [1920, 1080];

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Asset directory containing files/ or the configured direct script archive.
    #[serde(default)]
    pub root: String,
    /// Select both pictures and dialogue with ja, en or zh-CN.
    pub language: Language,
    /// Project font alias for the plain text window.
    pub font: String,
    /// Direct LUCA script player. Omit for the native Harmonia FHD profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scenario: Option<crate::profile::ScriptConfig>,
    /// Show the Harmonia title menu before entering the story.
    #[serde(default)]
    pub title: bool,
    /// Play the localized warning and studio cards once on a cold title boot.
    #[serde(default)]
    pub intro: bool,
    /// Timing sliders for MESSAGE auto playback. Press A to activate.
    #[serde(default)]
    pub auto_timing: AutoTiming,
}
impl Config {
    pub fn validate(&self) -> Result<()> {
        if let Some(scenario) = &self.scenario {
            ensure!(
                !self.title && !self.intro,
                "LUCA direct scripts have no Harmonia title"
            );
            scenario.compile()?;
        }
        ensure!(!self.intro || self.title, "LUCA intro requires title mode");
        if !self.root.is_empty() {
            VfsPath::new(Mount::Asset, &self.root)?;
        }
        ensure!(
            self.auto_timing.base <= 12 && self.auto_timing.per_unit <= 15,
            "LUCA auto timing outside native slider range"
        );
        ensure!(!self.font.trim().is_empty(), "missing LUCA font alias");
        Ok(())
    }
}

struct Output {
    menu: Option<title::Menu>,
    panel: Option<Panel>,
    stage: Stage,
    battle: battle::Scene,
    anime: anime::Track,
    densen: densen::Track,
    moji: moji::Track,
    scenes: scene::Director,
    interlude: Option<interlude::Task>,
    frozen: Option<interlude::Frozen>,
    credits: Option<credits::Roll>,
    horror: Option<horror::Horror>,
    voice: VoiceChannel,
    mixer: Mixer,
    timing: timing::Timing,
    movie: Option<film::Playback>,
    dialog: Option<window::dialog::Dialog>,
    pulse: Option<vibration::Pulse>,
    window: Window,
    startup: bool,
    skip_inhibited: bool,
    jump_point: Option<Location>,
    trophy: Option<u16>,
    undispatched: Option<(&'static str, Location)>,
    gallery: std::collections::BTreeSet<u16>,
}
impl Output {
    fn new(machine: &Machine, text: TextOptions) -> Self {
        let vm = &machine.vm;
        Self {
            panel: None,
            menu: None,
            stage: Stage::new(vm),
            battle: Default::default(),
            anime: Default::default(),
            densen: Default::default(),
            moji: Default::default(),
            scenes: Default::default(),
            interlude: None,
            frozen: None,
            credits: None,
            horror: None,
            voice: VoiceChannel::new(vm, 0),
            mixer: Mixer::new(vm.client),
            timing: Default::default(),
            movie: None,
            dialog: None,
            pulse: None,
            window: Window::new(machine, text),
            startup: false,
            skip_inhibited: false,
            jump_point: None,
            trophy: None,
            undispatched: None,
            gallery: Default::default(),
        }
    }
    fn admit(
        &mut self,
        vm: &mut Scenario,
        host: &mut dyn HostServices,
        config: &Config,
        command: Command,
        held: bool,
    ) -> Result<()> {
        let now = host.now_ms();
        match command {
            Command::Moji(event, sheet) => self.moji.admit(vm, host, event, sheet),
            Command::Scene(event, mut plan) => {
                let voice = plan.voice.take();
                self.scenes.admit(vm, host, event, *plan, &config.font)?;
                if !self.stage.fast_forward
                    && let Some(clip) = voice
                {
                    self.mixer.task_voice(host, clip)?;
                }
                Ok(())
            }
            Command::Densen(event, frames) => {
                ensure!(vm.owns(&event), "stale Densen event");
                self.densen.start(host, vm.client, frames)?;
                vm.complete(event)
            }
            Command::Anime(event, frames) => self.anime.admit(vm, host, event, frames),
            Command::Credits(event, assets) => {
                ensure!(
                    vm.owns(&event) && self.credits.is_none() && !self.stage.waiting(),
                    "unexpected LUCA EndRoll"
                );
                std::mem::replace(&mut self.stage, Stage::new(vm)).close(host)?;
                self.credits.insert(credits::Roll::new(event)).begin(
                    assets,
                    host,
                    vm.client,
                    &mut self.mixer,
                )
            }
            Command::Battle(event, action) => {
                self.battle
                    .admit(host, vm, event, action, &config.font, &mut self.mixer)
            }
            Command::Interlude(event, assets) => {
                ensure!(
                    vm.owns(&event) && self.interlude.is_none() && !self.stage.waiting(),
                    "unexpected LUCA Interlude"
                );
                self.stage.flush(host)?;
                let result = matches!(event.task, Some(crate::vm::LbTask::Mgna(1)));
                let update = matches!(&event.task,Some(crate::vm::LbTask::Popup(p)) if p.mode==5);
                ensure!(
                    self.frozen.as_ref().map(|s| s.1)
                        == if update || result { Some(update) } else { None },
                    "unpaired MgNA or Popup phase"
                );
                if let Some(scene) = self.frozen.take() {
                    scene.close(host, vm.client)?;
                }
                self.interlude = Some(interlude::Task::begin(host, vm.client, event, *assets)?);
                Ok(())
            }
            Command::Horror(event, source) => {
                ensure!(
                    self.horror.is_none() && vm.owns(&event),
                    "unexpected LUCA flash task"
                );
                self.stage.attach_horror()?;
                self.horror = Some(horror::Horror::new(source));
                vm.complete(event)
            }
            Command::Movie(request) => {
                ensure!(
                    self.movie.is_none() && !self.stage.waiting(),
                    "overlapping LUCA MOVIE"
                );
                self.stage.flush(host)?;
                self.movie = Some(request.begin(host)?);
                Ok(())
            }
            Command::Face(event, picture) => {
                self.window.set_face(host, vm.client, picture)?;
                vm.complete(event)
            }
            Command::Picture(job) => self.stage.submit(vm, host, job, now),
            Command::Sound(event, sound) => {
                self.mixer
                    .admit(host, vm, event, sound, self.stage.fast_forward)
            }
            Command::Voice(line) => {
                self.window.stop_voice(host)?;
                if vm.lb_en() {
                    self.window.record_log(line.event(), config.language)?;
                }
                let group = self.window.voice_group(line.id())?;
                self.voice.begin_grouped(vm, host, line, Some(group))
            }
            Command::Speech(event, id, clip) => {
                ensure!(self.voice.idle(), "LUCA speech during opening log");
                self.window.speech(host, vm, event, id, clip)
            }
            Command::Message(event, source) => {
                ensure!(self.voice.idle(), "LUCA message during opening log");
                self.stage.flush(host)?;
                self.window.show(host, vm, event, config, source)
            }
            Command::PreparedOnly(event) => vm.complete(event),
            Command::Owner(event) => match &event.operation {
                Operation::Text(_) => {
                    if vm.lb_en() {
                        self.window.record_log(&event, config.language)?;
                    }
                    self.voice.begin_silent(vm, event)
                }
                Operation::Native {
                    opcode: crate::profile::LB_UNDO,
                    ..
                } if vm.lb_en() => {
                    // 0x5164A0 drops rollback references without erasing the readable log.
                    self.window.backlog = Default::default();
                    self.skip_inhibited |= self.stage.fast_forward;
                    self.stage.fast_forward = false;
                    vm.complete(event)
                }
                Operation::LogEnd { .. } => self.voice.end(vm, event),
                Operation::Native {
                    opcode: 0x2e,
                    operands,
                } if matches!(operands.as_slice(), [] | [0, 0] | [0, 0, 0, 0]) => {
                    self.window.wait_speech(vm, event)
                }
                Operation::Native {
                    opcode: 0x28 | 0x7e | crate::profile::LB_ACCESSORY,
                    ..
                } => {
                    self.window.cancel_auto(host, vm.client)?;
                    self.dialog = Some(window::dialog::Dialog::open(host, vm, config, event)?);
                    Ok(())
                }
                Operation::Native {
                    opcode: 0x2a,
                    operands,
                } => {
                    let (alpha, frames) = match operands.as_slice() {
                        [] => (0, 0),
                        &[a, b] => (i16::from_le_bytes([a, b]), 0),
                        &[a, b, c, d] => (i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d])),
                        _ => bail!("invalid LUCA FADE_WINDOW operands"),
                    };
                    ensure!(frames >= 0, "unsupported LUCA FADE_WINDOW duration");
                    self.window.fade(
                        host,
                        vm.client,
                        alpha.clamp(0, 255) as u8,
                        if self.stage.fast_forward {
                            0
                        } else {
                            frames as u16
                        },
                    )?;
                    vm.complete(event)
                }
                Operation::Native {
                    opcode: 0x29,
                    operands,
                } => {
                    let (frames, overlap) = match operands.as_slice() {
                        &[lo, hi] | &[lo, hi, 0] => (u16::from_le_bytes([lo, hi]), false),
                        &[lo, hi, 1] => (u16::from_le_bytes([lo, hi]), true),
                        _ => bail!("unsupported LUCA CLOSE_WINDOW options"),
                    };
                    ensure!(
                        frames < i16::MAX as u16,
                        "unsupported LUCA CLOSE_WINDOW duration"
                    );
                    self.window.hide(host, vm, event, frames, overlap)
                }
                Operation::Native {
                    opcode: 0x26 | 0x30..=0x33 | 0x49 | 0x68 | 0x69,
                    ..
                } => {
                    let ending = matches!(event.operation, Operation::Native { opcode: 0x69, .. });
                    self.timing.begin(vm, event, now, self.stage.fast_forward)?;
                    if self.timing.forced() {
                        self.skip_inhibited = true;
                        self.stage.fast_forward = false;
                    } else if ending {
                        self.stage.fast_forward = held && !self.skip_inhibited;
                    }
                    Ok(())
                }
                Operation::Native { opcode, operands } => {
                    // Ordinary play. Save/restore and backlog replay have their
                    // own startup and JUMPPOINT branches in the original.
                    match opcode {
                        // 0x2D9AD0 handles EX 998 only in the unattended
                        // demo loop. Ordinary scenario playback just consumes it.
                        0x79 if operands.as_slice() == 998i16.to_le_bytes() => {}
                        id @ (0x02 | 0x4c..=0x4e) => {
                            let name = match id {
                                0x02 => "EQUV",
                                0x4c => "FRAMEON",
                                0x4d => "FRAMEOFF",
                                _ => "FW",
                            };
                            // 0x17D5D0 has set the next PC before dispatch. In
                            // 0x1F4E10 both return paths continue at that PC.
                            // Only admit the four known empty FHD records.
                            ensure!(
                                operands.is_empty(),
                                "unsupported LUCA operands for {name} ({id:#04x})"
                            );
                            self.undispatched = Some((name, event.location));
                        }
                        0x1a if !self.startup && operands.is_empty() => self.startup = true,
                        0x1b if self.startup && operands.is_empty() => self.startup = false,
                        0x18 if !self.startup && operands.is_empty() => {
                            self.jump_point = Some(event.location);
                            if config.scenario.is_none() {
                                self.window
                                    .checkpoint(vm, &event, host, &self.stage, &self.mixer);
                            }
                        }
                        // FFSTOP clears active fast-forward. A held key
                        // cannot start another skip until it is released.
                        // LB_EN 0x48A270 case 41 also stops fast-forward for mode 4.
                        0x34 if matches!(operands.as_slice(), [] | [0xff | 0 | 1 | 3])
                            || (vm.lb_en() && operands.as_slice() == [4]) =>
                        {
                            self.skip_inhibited = true;
                            self.stage.fast_forward = false;
                        }
                        0x2c if operands.is_empty() => {
                            if self.stage.fast_forward {
                                self.skip_inhibited = true;
                                self.stage.fast_forward = false;
                            }
                        }
                        0x25 if operands.is_empty() => {
                            self.window.clear_text(host, vm.client)?;
                        }
                        0x2f if operands.is_empty() && self.voice.idle() => {
                            self.window.stop_voice(host)?;
                            self.voice.stop(host)?
                        }
                        // Keep explicit SETCGFLAG diagnostics distinct from the
                        // full native bitmap updated on successful completion.
                        0x78 if matches!(operands.len(), 2 | 3) => {
                            if vm.assigned(30022).unwrap_or(0) == 0 {
                                let id = u16::from_le_bytes([operands[0], operands[1]]);
                                if operands.get(2) == Some(&0) {
                                    self.gallery.remove(&id);
                                } else {
                                    self.gallery.insert(id);
                                }
                            }
                        }
                        // Commit the flag with the event's point in Scenario::complete.
                        0x7b if matches!(operands.len(), 4 | 5) => {}
                        0x7f => {
                            let next = vibration::Pulse::parse(operands, now)?;
                            self.pulse = if self.stage.fast_forward { None } else { next };
                            if self.pulse.is_none() {
                                host.set_controller_rumble(vm.client, &[]);
                            }
                        }
                        0x81 if operands.is_empty() => {
                            self.pulse = None;
                            host.set_controller_rumble(vm.client, &[]);
                        }
                        // 0x2B6400 returns without publishing if Steam is unavailable.
                        0x7a if operands.len() == 2 => {
                            self.trophy = Some(u16::from_le_bytes([operands[0], operands[1]]))
                        }
                        _ => bail!(
                            "unsupported LUCA opcode {opcode:#04x} ({} bytes)",
                            operands.len()
                        ),
                    }
                    vm.complete(event)
                }
                _ => bail!("unexpected LUCA operation"),
            },
            Command::End => bail!("unexpected LUCA completion"),
        }
    }

    fn flash(&mut self, host: &mut dyn HostServices, client: ClientId, live: bool) -> Result<()> {
        if let Some(task) = &mut self.horror
            && !task.poll(host, client, &mut self.mixer, live)?
        {
            self.horror = None;
        }
        Ok(())
    }
    fn poll(
        &mut self,
        vm: &mut Scenario,
        host: &mut dyn HostServices,
        input: InputFrame,
        font: &str,
        pool: &TaskPool,
    ) -> Result<bool> {
        let now = host.now_ms();
        self.stage.poll(vm, host, now)?;
        self.densen
            .advance(host, vm.client, self.stage.fast_forward)?;
        let scenes = self.scenes.poll(
            vm,
            host,
            input,
            &mut self.mixer,
            font,
            self.stage.fast_forward,
        )?;
        let moji = self.moji.poll(vm, host, self.stage.fast_forward)?;
        let anime = self.anime.poll(vm, host, self.stage.fast_forward)?;
        if !(scenes && moji && anime) {
            self.mixer.poll_sources(host)?;
            return Ok(false);
        }
        self.window
            .shift(host, vm.client, self.stage.caption_offset()?)?;
        self.flash(host, vm.client, self.stage.horror_live())?;

        if let Some(movie) = &mut self.movie {
            let skip = self.stage.fast_forward || input.buttons_pressed & ADVANCE != 0;
            if !movie.poll(host, vm.client, skip)? {
                return Ok(false);
            }
            let next = self
                .movie
                .take()
                .context("missing LUCA MOVIE")?
                .close(host, vm.client)?;
            let skip = self.stage.fast_forward;
            std::mem::replace(&mut self.stage, Stage::new(vm)).close(host)?;
            self.stage.fast_forward = skip;
            self.window.clear_text(host, vm.client)?;
            self.stage.submit(vm, host, next, now)?;
            self.stage.flush(host)?;
            return Ok(true);
        }
        if let Some(dialog) = &mut self.dialog {
            self.stage.fast_forward = false;
            self.skip_inhibited = input.buttons_down & buttons::CTRL != 0;
            if !dialog.poll(host, vm, input, font)? {
                return Ok(false);
            }
            self.dialog
                .take()
                .context("missing LUCA dialog")?
                .finish(vm)?;
            return Ok(true);
        }
        if self.window.input()
            && self
                .window
                .review(host, vm, input.buttons_pressed, font, pool, &mut self.stage)?
        {
            self.window.cancel_auto(host, vm.client)?;
            self.skip_inhibited = input.buttons_down & buttons::CTRL != 0;
            return Ok(false);
        }
        let activate = (self.window.input() || self.window.revealing())
            && input.buttons_pressed & buttons::KEY_A != 0;
        if activate && !self.stage.fast_forward {
            self.window.auto.enabled = true;
        }
        let advance = input.buttons_pressed & ADVANCE != 0 || self.stage.fast_forward;
        self.voice.poll(vm, host, advance)?;
        if !self
            .mixer
            .poll(host, vm, advance, self.stage.fast_forward)?
        {
            return Ok(false);
        }
        if !self
            .battle
            .poll(host, vm, advance, self.stage.fast_forward)?
        {
            return Ok(false);
        }
        if let Some(task) = &mut self.interlude {
            if !task.poll(
                host,
                vm,
                &mut self.mixer,
                font,
                input,
                advance,
                self.stage.fast_forward,
            )? {
                return Ok(false);
            }
            if task.holds_scene() {
                let (event, scene) = self.interlude.take().context("missing interlude")?.freeze();
                self.frozen = Some(scene);
                vm.complete(event)?;
                return Ok(true);
            }
            let overlay = task.overlay();
            let event = self
                .interlude
                .take()
                .context("missing Interlude")?
                .close(host, vm.client)?;
            if overlay {
                vm.complete(event)?;
                return Ok(true);
            }
            let skip = self.stage.fast_forward;
            std::mem::replace(&mut self.stage, Stage::new(vm)).close(host)?;
            self.stage.fast_forward = skip;
            self.stage
                .submit(vm, host, Prepared::interlude_exit(event, vm.client)?, now)?;
            self.stage.flush(host)?;
            return Ok(true);
        }
        if let Some(roll) = &mut self.credits {
            if !roll.done(host, vm, &self.mixer)? {
                return Ok(false);
            }
            let event = self.credits.take().unwrap().close(host, vm.client)?;
            vm.finish_roll(event)?;
        }
        Ok(!self.stage.waiting()
            && !self.voice.waiting()
            && self
                .window
                .poll(host, vm, advance, font, &self.stage, &self.mixer)?
            && self.timing.poll(
                vm,
                now,
                advance,
                self.stage.fast_forward,
                self.window.revealing(),
            )?)
    }

    fn close(mut self, client: ClientId, host: &mut dyn HostServices) -> Result<()> {
        if self.pulse.take().is_some() {
            host.set_controller_rumble(client, &[]);
        }
        let credits = self
            .credits
            .take()
            .map(|roll| roll.close(host, client))
            .transpose();
        let panel = self.panel.take().map(|a| a.close(host)).transpose();
        credits
            .and(
                self.interlude
                    .take()
                    .map(|t| t.close(host, client))
                    .transpose(),
            )
            .and(
                self.frozen
                    .take()
                    .map(|s| s.close(host, client))
                    .transpose(),
            )
            .and(self.anime.close(host, client))
            .and(self.densen.close(host, client))
            .and(self.moji.close(host, client))
            .and(self.scenes.close(host, client))
            .and(self.battle.close(host, client))
            .and(panel)
            .and(self.movie.take().map(|p| p.close(host, client)).transpose())
            .and(
                self.dialog
                    .take()
                    .map(|dialog| dialog.close(host, client))
                    .transpose(),
            )
            .and(self.menu.take().map(|t| t.close(host)).transpose())
            .and(self.flash(host, client, false))
            .and(self.window.stop_voice(host))
            .and(self.window.close(host, client))
            .and(self.voice.close(host))
            .and(self.mixer.close(host))
            .and(self.stage.close(host))
    }
}

// Keep the command, including END, suspended until first publication.
struct FirstSave {
    clock: Box<dyn CivilTimeQuery>,
    machine: Machine,
    command: Command,
}

pub struct LucaVm {
    first_save: Option<Box<FirstSave>>,
    client: ClientId,
    settings: Settings,
    pool: TaskPool,
    boot: Option<Task<(Machine, Option<font::Encoded>, Settings)>>,
    registering: Option<font::Registration>,
    machine: Option<Machine>,
    job: Option<Task<(Machine, Command)>>,
    output: Option<Output>,
    location: Option<Location>,
    halted: bool,
    error: Option<String>,
}
impl LucaVm {
    pub fn new(client: ClientId, config: Config) -> Result<Self> {
        config.validate()?;
        Ok(Self {
            client,
            settings: Settings::new(config),
            pool: TaskPool::new("luca", 1, 2)?,
            boot: None,
            registering: None,
            machine: None,
            job: None,
            first_save: None,
            output: None,
            location: None,
            halted: false,
            error: None,
        })
    }
    fn run(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> Result<VmYield> {
        let wake = VmYield::WaitUntil(host.now_ms().saturating_add(1));
        if self.halted {
            return Ok(VmYield::Halted);
        }
        if self.output.is_none() {
            if let Some(boot) = &mut self.boot {
                if let Some((machine, strikes, settings)) = boot.poll_owner()? {
                    if let Some(strikes) = strikes {
                        self.registering = Some(font::Registration::begin(
                            host.font_library(self.client)?,
                            strikes,
                        )?);
                    }
                    self.settings = settings;
                    self.settings.install(host, self.client)?;
                    self.boot = None;
                    let mut output = Output::new(&machine, self.settings.text);
                    if self.settings.config.title {
                        output.menu = Some(title::Menu::boot(
                            &machine,
                            &self.pool,
                            self.settings.config.intro,
                        )?);
                    }
                    self.output = Some(output);
                    self.location = Some(machine.vm.location());
                    self.machine = Some(machine);
                }
            } else {
                let storage = host.storage(self.client)?;
                let config = self.settings.config.clone();
                let client = self.client;
                self.boot = Some(
                    self.pool
                        .spawn(move |cancel| Machine::open(storage, client, config, cancel))?,
                );
            }
            return Ok(wake);
        }
        let output = self.output.as_mut().context("missing LUCA output")?;
        if let Some(pending) = &mut self.registering {
            if let Some(faces) = pending.poll()? {
                output.window.faces = Some(faces);
                self.registering = None;
            }
            return Ok(wake);
        }
        let held = input.buttons_down & buttons::CTRL != 0;
        // A dropped panel task may still be leaving the worker. Do not
        // admit a third request while both cancelled jobs are draining.
        if self.job.is_none()
            && output.panel.as_ref().is_none_or(|a| !a.loading())
            && output.menu.as_ref().is_none_or(|m| !m.loading())
        {
            let stats = self.pool.stats();
            if stats.outstanding >= stats.capacity {
                return Ok(wake);
            }
        }
        if let Some(menu) = &mut output.menu {
            menu.poll_audio(host)?;
            // The replacement must own every channel. Drain menu receipts
            // before handing an active slot browser to the restore service.
            if menu.loading() && matches!(output.panel, Some(Panel::Slots(_))) {
                return Ok(wake);
            }
        }
        if let Some(panel) = &mut output.panel {
            output.skip_inhibited = held;
            if let Panel::Slots(browser) = panel
                && browser.capture_requested(input)
            {
                let machine = self
                    .machine
                    .as_ref()
                    .context("LUCA save without scenario")?;
                browser.begin_save(
                    host,
                    machine,
                    &output.window,
                    &mut output.stage,
                    &output.mixer,
                    &self.settings.config.font,
                )?;
            } else if panel.step(
                host,
                &self.pool,
                input,
                &self.settings.config.font,
                &mut output.stage,
            )? {
                output
                    .panel
                    .take()
                    .context("missing LUCA panel")?
                    .close(host)?;
                return Ok(wake);
            }
            return Ok(
                if panel.loading() || output.menu.as_ref().is_some_and(title::Menu::loading) {
                    wake
                } else {
                    VmYield::WaitForInput
                },
            );
        }
        if let Some(menu) = &mut output.menu {
            output.skip_inhibited = held;
            let machine = self
                .machine
                .as_ref()
                .context("LUCA title without scenario")?;
            match menu.step(
                host,
                input,
                &self.pool,
                &mut self.settings,
                machine,
                &mut output.window,
            )? {
                title::Action::Wait => {
                    return Ok(if menu.loading() {
                        wake
                    } else {
                        VmYield::WaitForInput
                    });
                }
                title::Action::Exit => return Ok(VmYield::Halted),
                title::Action::Resume => {
                    output.window.auto.retime(self.settings.config.auto_timing);
                    output
                        .menu
                        .take()
                        .context("missing LUCA system menu")?
                        .close(host)?;
                }
                title::Action::Slots(mode) => {
                    output.panel = Some(Panel::Slots(machine.slots(
                        &self.pool,
                        host.storage(self.client)?,
                        mode,
                    )?));
                }
                title::Action::Leave(destination, next) => {
                    if destination == title::Destination::Exit {
                        return Ok(VmYield::Halted);
                    }
                    let mut fresh = Output::new(&next, self.settings.text);
                    fresh.window.faces = output.window.faces.take();
                    fresh.skip_inhibited = held;
                    std::mem::replace(output, fresh).close(self.client, host)?;
                    if destination == title::Destination::Title {
                        output.menu = Some(title::Menu::open(&next, &self.pool)?);
                    }
                    self.location = Some(next.vm.location());
                    self.machine = Some(*next);
                }
                title::Action::Gallery => {
                    output.panel = Some(Panel::Album(machine.album(&self.pool)?))
                }
                title::Action::Start(chapter) => {
                    output
                        .menu
                        .take()
                        .context("missing LUCA title")?
                        .close(host)?;
                    output.skip_inhibited = held;
                    let mut machine = self.machine.take().context("missing LUCA scenario")?;
                    self.job = Some(self.pool.spawn(move |cancel| {
                        let cx =
                            DecodeContext::new(machine.vm.client).with_cancellation(cancel.clone());
                        machine.vm.select_chapter(chapter, &cx)?;
                        machine.next(cancel, false, true)
                    })?);
                }
            }
            return Ok(wake);
        }
        // Esc and right-click first cancel automatic reading. Opening a
        // menu or closing it never supplies an advance to the held MESSAGE.
        let menu_key = input.buttons_pressed & (buttons::KEY_W | buttons::KEY_H) != 0
            || !output.window.auto.enabled
                && input.buttons_pressed & (buttons::ESCAPE | buttons::MOUSE_RIGHT) != 0;
        if self.settings.config.title
            && menu_key
            && output.window.input()
            && !output.window.reviewing()
            && self.job.is_none()
            && self.first_save.is_none()
        {
            output.window.cancel_auto(host, self.client)?;
            output.skip_inhibited = held;
            output.menu = Some(title::Menu::system(
                self.machine
                    .as_ref()
                    .context("LUCA system menu without scenario")?,
                &self.pool,
                input.buttons_pressed & buttons::KEY_H != 0,
            )?);
            return Ok(wake);
        }
        let slot_mode = if input.buttons_pressed & buttons::KEY_L != 0 {
            Some(slots::Mode::Both)
        } else if input.buttons_pressed & buttons::F2 != 0 {
            Some(slots::Mode::QuickLoad)
        } else if input.buttons_pressed & (buttons::KEY_S | buttons::F1) != 0 {
            Some(slots::Mode::QuickSave)
        } else {
            None
        };
        if self.settings.config.scenario.is_none()
            && (slot_mode.is_some() || input.buttons_pressed & buttons::KEY_C != 0)
            && output.window.input()
            && !output.window.reviewing()
            && self.job.is_none()
            && self.first_save.is_none()
        {
            output.window.cancel_auto(host, self.client)?;
            let machine = self
                .machine
                .as_ref()
                .context("LUCA panel without scenario")?;
            output.panel = Some(if let Some(mode) = slot_mode {
                Panel::Slots(machine.slots(&self.pool, host.storage(self.client)?, mode)?)
            } else {
                Panel::Album(machine.album(&self.pool)?)
            });
            return Ok(wake);
        }
        if !held {
            output.skip_inhibited = false;
        }
        output.stage.fast_forward = output
            .timing
            .skipping(held, input.buttons_pressed & ADVANCE != 0)
            && !output.skip_inhibited
            && !output.window.reviewing();
        let mut input = input;
        // 0x1C8830 consumes the manual advance edge when cancelling auto.
        // Route cancellation even while the scenario belongs to the worker.
        let cancel = ADVANCE | buttons::KEY_A | buttons::ESCAPE | buttons::MOUSE_RIGHT;
        if output.window.auto.enabled
            && (input.buttons_pressed & cancel != 0 || output.stage.fast_forward)
        {
            output.window.cancel_auto(host, self.client)?;
            input.buttons_pressed &= !cancel;
        }
        for _ in 0..budget.min(32) {
            if let Some(first) = &mut self.first_save {
                let time = match first.clock.poll()? {
                    CivilTimeState::Pending => return Ok(wake),
                    CivilTimeState::Failed(reason) => bail!("LUCA system save clock: {reason}"),
                    CivilTimeState::Ready(time) => time,
                };
                let FirstSave {
                    mut machine,
                    command,
                    ..
                } = *self.first_save.take().context("missing LUCA first save")?;
                self.job = Some(self.pool.spawn(move |cancel| {
                    let cx = DecodeContext::new(machine.vm.client).with_cancellation(cancel);
                    machine.backing.create(&machine.vm, &cx, time)?;
                    Ok((machine, command))
                })?);
                return Ok(wake);
            }
            if let Some(task) = &mut self.job {
                let now = host.now_ms();
                output.stage.advance(host, now)?;
                output
                    .anime
                    .advance(host, self.client, output.stage.fast_forward)?;
                output
                    .densen
                    .advance(host, self.client, output.stage.fast_forward)?;
                output
                    .moji
                    .advance(host, self.client, output.stage.fast_forward)?;
                output.scenes.advance(
                    host,
                    self.client,
                    &self.settings.config.font,
                    output.stage.fast_forward,
                )?;
                output.flash(host, self.client, output.stage.horror_live())?;
                output.window.advance(host, self.client)?;
                output
                    .window
                    .shift(host, self.client, output.stage.caption_offset()?)?;
                let Some((mut machine, command)) = task.poll_owner()? else {
                    return Ok(wake);
                };
                self.job = None;
                self.location = Some(machine.vm.location());
                if machine.backing.needs_time() {
                    let clock = host.begin_civil_time(self.client)?;
                    ensure!(clock.client() == self.client, "foreign LUCA clock query");
                    self.first_save = Some(Box::new(FirstSave {
                        clock,
                        machine,
                        command,
                    }));
                    return Ok(wake);
                }
                if matches!(command, Command::End) {
                    if !self.settings.config.title {
                        return Ok(VmYield::Halted);
                    }
                    let mut fresh = Output::new(&machine, self.settings.text);
                    fresh.window.faces = output.window.faces.take();
                    std::mem::replace(output, fresh).close(self.client, host)?;
                    output.menu = Some(title::Menu::open(&machine, &self.pool)?);
                    self.machine = Some(machine);
                    return Ok(wake);
                }
                let at = machine.vm.location();
                output
                    .admit(&mut machine.vm, host, &self.settings.config, command, held)
                    .with_context(|| format!("LUCA chapter {} PC {}", at.chapter, at.pc))?;
                self.machine = Some(machine);
                // A press on the previous picture must not acknowledge a
                // message that hasn't reached a presented frame yet.
                input.buttons_pressed = 0;
            }
            let machine = self.machine.as_mut().context("missing LUCA scenario")?;
            if output.stage.fast_forward
                && self.settings.skip_read_only
                && (output.voice.unread() || output.window.unread(&machine.vm)?)
            {
                output.stage.fast_forward = false;
                output.skip_inhibited = true;
            }
            output.window.keep_voice = self.settings.keep_voice && !output.stage.fast_forward;
            if !output.poll(
                &mut machine.vm,
                host,
                input,
                &self.settings.config.font,
                &self.pool,
            )? {
                return Ok(
                    if output.window.input()
                        && !output.anime.running()
                        && !output.densen.running()
                        && !output.moji.running()
                        && !output.scenes.running()
                        && !output.window.auto.enabled
                        && !output.window.loading_review()
                    {
                        VmYield::WaitForInput
                    } else {
                        wake
                    },
                );
            }
            self.location = Some(machine.vm.location());
            let machine = self.machine.take().context("LUCA worker ownership")?;
            let skipping = output.stage.fast_forward;
            let return_to_title = self.settings.config.title;
            self.job = Some(
                self.pool
                    .spawn(move |cancel| machine.next(cancel, skipping, return_to_title))?,
            );
        }
        Ok(VmYield::BudgetExhausted)
    }
}

impl VmAdapter for LucaVm {
    fn engine_id(&self) -> &'static str {
        ENGINE_ID
    }
    fn preparation_pending(&self) -> bool {
        !self.halted
            && (self.output.is_none()
                || self.registering.is_some()
                || self
                    .output
                    .as_ref()
                    .and_then(|o| o.menu.as_ref())
                    .is_some_and(|m| !m.in_story() && m.initializing()))
    }
    fn snapshot_schema(&self) -> u32 {
        1
    }
    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        let mut result = self.run(host, input, budget);
        if let Some(output) = self.output.as_mut()
            && output.pulse.is_some()
            && result.is_ok()
        {
            let setting = self
                .settings
                .profile
                .as_ref()
                .map_or(2, |profile| profile.vibration());
            vibration::Pulse::publish(
                &mut output.pulse,
                host,
                self.client,
                setting,
                output.panel.is_some() || output.menu.is_some() || output.window.reviewing(),
            );
            if output.pulse.is_some() && matches!(result, Ok(VmYield::WaitForInput)) {
                result = Ok(VmYield::WaitUntil(host.now_ms().saturating_add(1)));
            }
        }
        if matches!(result, Ok(VmYield::Halted) | Err(_)) {
            self.halted = true;
            self.boot = None;
            self.registering = None;
            self.job = None;
            self.first_save = None;
            self.machine = None;
            if let Some(output) = self.output.take() {
                let cleanup = output.close(self.client, host);
                result = result.and_then(|value| cleanup.map(|()| value));
            }
        }
        result.map_err(|e| {
            let message = format!("{e:#}");
            self.error = Some(message.clone());
            crysirror_core::Error::Io(message)
        })
    }
    fn begin_original_restore(
        &self,
        bytes: Arc<[u8]>,
    ) -> crysirror_core::Result<Box<dyn crysirror_core::native_restore::OriginalRestorePreparation>>
    {
        restore::begin(self, bytes).map_err(restore::failure)
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::Unsupported("LUCA snapshot"))
    }
    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::Unsupported("LUCA restore"))
    }
    fn diagnostics(&self) -> Vec<u8> {
        serde_json::to_vec(&json!({"adapter":ENGINE_ID,"mode":"adopt","language":self.settings.config.language,
            "dialect":self.settings.config.scenario.as_ref().map_or("harmonia",|cfg|cfg.dialect.as_str()),
            "options":{"text_speed":self.settings.text.speed,"font_style":self.settings.fonts.as_ref().map(|_|self.settings.style()),"window_alpha":self.settings.text.window_alpha,"mark_read":self.settings.text.mark_read,"read_color":self.settings.text.color,"levels":self.settings.levels,"speakers":self.settings.speakers,"keep_voice":self.settings.keep_voice,"skip_read_only":self.settings.skip_read_only,"auto_timing":self.settings.config.auto_timing},
            "chapter":self.location.map(|at|at.chapter),"pc":self.location.map(|at|at.pc),
            "revealing_text": self.output.as_ref().is_some_and(|o|o.window.revealing()),
            "input":self.output.as_ref().is_some_and(|o|o.panel.is_none() && o.menu.is_none() && o.window.input()),
            "title":self.output.as_ref().and_then(|o|o.menu.as_ref()).filter(|m|!m.in_story()).map(title::Menu::diagnostics),
            "system_menu":self.output.as_ref().and_then(|o|o.menu.as_ref()).filter(|m|m.in_story()).map(title::Menu::diagnostics),
            "album":self.output.as_ref().and_then(|o|match &o.panel {Some(Panel::Album(a))=>Some(a.diagnostics()),_=>None}),
            "slots":self.output.as_ref().and_then(|o|match &o.panel {Some(Panel::Slots(s))=>Some(s.diagnostics()),_=>None}),
            "movie_wait":self.output.as_ref().is_some_and(|o|o.movie.is_some()),
            "dialog":self.output.as_ref().is_some_and(|o|o.dialog.is_some()),
            "voice_wait":self.output.as_ref().is_some_and(|o|o.window.speech_waiting()),
            "battle":self.output.as_ref().is_some_and(|o|o.battle.active()),
            "battle_vs":self.output.as_ref().and_then(|o|o.interlude.as_ref()).is_some_and(|task|task.battle_vs()),
            "popup":self.output.as_ref().and_then(|o|o.interlude.as_ref()).is_some_and(|task|task.popup()),
            "training_results":self.output.as_ref().and_then(|o|o.interlude.as_ref()).is_some_and(|task|task.results()),
            "practice":self.output.as_ref().and_then(|o|o.interlude.as_ref()).and_then(|task|task.practice()),
            "mgna":self.output.as_ref().and_then(|o|o.interlude.as_ref()).and_then(|task|task.mgna()),
            "info_select":self.output.as_ref().and_then(|o|o.interlude.as_ref()).and_then(|task|task.selection()),
            "mission":self.output.as_ref().and_then(|o|o.interlude.as_ref()).is_some_and(|task|task.mission()),
            "meigen":self.output.as_ref().and_then(|o|o.interlude.as_ref()).is_some_and(|task|task.meigen()),
            "calendar":self.output.as_ref().and_then(|o|o.interlude.as_ref()).is_some_and(|task|task.calendar()),
            "log_wait":self.output.as_ref().is_some_and(|o|o.voice.waiting()),
            "timer_wait":self.output.as_ref().is_some_and(|o|o.timing.waiting()),
            "audio_wait":self.output.as_ref().is_some_and(|o|o.mixer.waiting()),
            "auto":self.output.as_ref().is_some_and(|o|o.window.auto.enabled),
            "review_voices":self.output.as_ref().and_then(|o|o.window.review_voices()),
            "reviewing":self.output.as_ref().is_some_and(|o|o.window.reviewing()),
            "rewind":self.output.as_ref().and_then(|o|o.window.rewind_status()),
            "gallery_flags":self.output.as_ref().map(|o|&o.gallery),
            "last_undispatched":self.output.as_ref().and_then(|o|o.undispatched).map(|(name,at)| (name,at.chapter,at.pc)),
            "trophy_request":self.output.as_ref().and_then(|o|o.trophy),"jump_point":self.output.as_ref().and_then(|o|o.jump_point).map(|v|[v.chapter as usize,v.pc]),
            "printf":self.machine.as_ref().and_then(|m|m.vm.last_print.as_deref()),
            "error":self.error})).unwrap_or_default()
    }
}

#[cfg(feature = "runtime")]
pub fn register(registry: &mut crysirror_runtime::AdapterRegistry) -> Result<()> {
    struct Factory;
    impl crysirror_runtime::runtime::VmFactory for Factory {
        fn create(
            &self,
            client: ClientId,
            spec: &crysirror_runtime::model::ClientSpec,
        ) -> Result<Box<dyn VmAdapter>> {
            ensure!(spec.program.is_empty(), "LUCA requires native scripts");
            let config = serde_json::from_value(spec.config.clone()).context("LUCA config")?;
            Ok(Box::new(LucaVm::new(client, config)?))
        }
    }
    registry.register(ENGINE_ID, Arc::new(Factory))
}
