// SPDX-License-Identifier: MPL-2.0
//! Original story loads use the runtime's scoped, two-phase replacement.
//! Never run a script batch or close a live panel in the preparation.
use super::*;
use crate::{
    save::{Backing, StoryData, SystemData},
    stage::restore::SavedScene,
};
use crysirror_core::{
    native_restore::*,
    service::{AudioReplacementJob, AudioReplacementState, AudioRequest},
};
use serde_json::Value;

pub(super) fn failure(error: anyhow::Error) -> crysirror_core::Error {
    crysirror_core::Error::Io(format!("LUCA restore: {error:#}"))
}

struct Input {
    rewound: bool,
    text: TextOptions,
    faces: Option<Arc<font::Faces>>,
    game: Harmonia,
    bytes: Arc<[u8]>,
    banks: Arc<Banks>,
    backing: Backing,
    system: Option<SystemData>,
    config: Config,
}

struct Candidate {
    machine: Machine,
    output: Output,
    pictures: SavedScene,
    audio: Vec<AudioRequest>,
}

impl Input {
    fn prepare(self, cx: &DecodeContext) -> Result<Candidate> {
        let story = StoryData::parse(&self.game, cx, &self.bytes)?;
        let frame = story.current();
        ensure!(
            story.extensions().is_empty(),
            "unsupported saved LUCA task extension"
        );
        let mut vm = story.prepare_scenario(cx)?;
        if let Some(system) = self.system {
            vm.import_system(system)?;
        }
        let event = vm.restored_message()?;
        let machine = Machine {
            preloads: Default::default(),
            vm,
            banks: self.banks,
            game: self.game,
            backing: self.backing,
            language: self.config.language,
        };

        let mut output = Output::new(&machine, self.text);
        output.window.faces = self.faces;
        output.skip_inhibited = true;
        let mut audio = vec![];
        output
            .window
            .restore(&machine.vm, event, cx, &self.config, &story, &mut audio)?;
        output
            .window
            .restore_history(&story, self.config.language, cx, self.rewound)?;
        let pictures =
            machine
                .banks
                .pictures()?
                .saved(&machine.game, frame, self.config.language, cx)?;
        output.horror = output
            .mixer
            .restore(
                &frame.audio,
                &machine.banks,
                cx,
                &mut audio,
                pictures.task == crate::save::SceneTask::Horror,
            )?
            .map(horror::Horror::new);
        cx.check_cancelled()?;
        Ok(Candidate {
            machine,
            output,
            pictures,
            audio,
        })
    }
}

struct Preparation {
    vm: LucaVm,
    input: Option<Input>,
    worker: Option<Task<Candidate>>,
    audio: Option<AudioReplacementJob>,
    ready: Option<Arc<dyn crysirror_core::service::AudioReplacementResource>>,
    layers: Vec<Value>,
    release: Vec<String>,
}

pub(super) fn begin(
    live: &LucaVm,
    bytes: Arc<[u8]>,
) -> Result<Box<dyn OriginalRestorePreparation>> {
    ensure!(
        live.settings.config.scenario.is_none(),
        "no original save layout for LUCA direct scripts"
    );
    let machine = live.machine.as_ref().context("LUCA worker busy")?;
    let output = live.output.as_ref().context("LUCA output not ready")?;
    ensure!(
        output.menu.as_ref().map_or_else(
            || output.window.input(),
            |menu| menu.can_restore()
                && (!menu.in_story() || matches!(output.panel, Some(Panel::Slots(_)))),
        ) && output.window.accepts_restore(&bytes)
            && !output.window.auto.enabled
            && output.credits.is_none()
            && !output.startup
            && output.voice.idle(),
        "LUCA restore requires the title menu or a manual dialogue wait"
    );
    let mut layers = vec![];
    let mut release = vec![];
    output.stage.retirement(&mut layers, &mut release)?;
    output.window.review_retirement(&mut layers);
    output.window.retire_backgrounds(&mut release);
    if let Some(horror) = &output.horror {
        horror.retirement(&mut layers);
    }
    if let Some(menu) = &output.menu {
        menu.retirement(&mut layers, &mut release);
    }
    match &output.panel {
        Some(Panel::Slots(browser)) => browser.retirement(&mut layers, &mut release),
        Some(Panel::Album(_)) => bail!("close the LUCA gallery before loading"),
        None => {}
    }
    let input = Input {
        rewound: output.window.reviewing(),
        text: live.settings.text,
        faces: output.window.faces.clone(),
        game: machine.game.clone(),
        banks: machine.banks.clone(),
        backing: machine.backing.clone(),
        system: machine.vm.system.clone(),
        config: live.settings.config.clone(),
        bytes,
    };
    let vm = LucaVm {
        client: live.client,
        settings: live.settings.clone(),
        pool: live.pool.clone(),
        boot: None,
        registering: None,
        first_save: None,
        machine: None,
        job: None,
        output: None,
        location: None,
        halted: false,
        error: None,
    };
    Ok(Box::new(Preparation {
        vm,
        input: Some(input),
        worker: None,
        audio: None,
        ready: None,
        layers,
        release,
    }))
}

impl Preparation {
    fn advance(&mut self, host: &mut dyn HostServices) -> Result<OriginalRestoreProgress> {
        let client = self.vm.client;
        if let Some(input) = self.input.take() {
            self.worker = Some(self.vm.pool.spawn(move |cancel| {
                input.prepare(&DecodeContext::new(client).with_cancellation(cancel))
            })?);
            return Ok(OriginalRestoreProgress::Pending);
        }
        if let Some(worker) = &mut self.worker {
            let Some(mut candidate) = worker.poll_owner()? else {
                return Ok(OriginalRestoreProgress::Pending);
            };
            self.worker = None;
            candidate.output.stage.restore_scene(
                host,
                &candidate.machine.vm,
                candidate.pictures,
                &mut self.layers,
            )?;
            let window = &mut candidate.output.window;
            self.layers.extend(window.message_layers(
                host,
                client,
                &self.vm.settings.config,
                None,
                self.vm.settings.text,
                None,
            )?);
            self.audio = Some(host.begin_audio_replacement(client, candidate.audio)?);
            self.vm.location = Some(candidate.machine.vm.location());
            self.vm.machine = Some(candidate.machine);
            self.vm.output = Some(candidate.output);
        }
        if let Some(job) = &mut self.audio {
            match job.poll()? {
                AudioReplacementState::Pending => return Ok(OriginalRestoreProgress::Pending),
                AudioReplacementState::Failed(error) => return Err(error.into()),
                AudioReplacementState::Ready(resource) => {
                    self.ready = Some(resource);
                    self.audio = None;
                }
            }
        }
        Ok(OriginalRestoreProgress::Ready)
    }
}
impl OriginalRestorePreparation for Preparation {
    fn client(&self) -> ClientId {
        self.vm.client
    }
    fn poll(
        &mut self,
        host: &mut dyn HostServices,
    ) -> crysirror_core::Result<OriginalRestoreProgress> {
        self.advance(host).map_err(failure)
    }
    fn finish(self: Box<Self>) -> crysirror_core::Result<OriginalRestoreCommit> {
        let prepared_audio = self
            .ready
            .ok_or(crysirror_core::Error::Invalid("LUCA restore is not ready"))?;
        let bytes =
            serde_json::to_vec(&json!({"layers":self.layers})).map_err(|e| failure(e.into()))?;
        Ok(OriginalRestoreCommit {
            vm: Box::new(self.vm),
            commands: vec![],
            engine_batches: vec![OriginalRestoreBatch {
                schema: 1,
                bytes: bytes.into(),
            }],
            audio: vec![],
            prepared_audio: Some(prepared_audio),
            release_images: self.release,
        })
    }
}
