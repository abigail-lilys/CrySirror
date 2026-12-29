use super::{
    profile::Title,
    slots::{self, Slot},
    story::MESSAGES,
    sound::SpeechStart,
    ui,
};
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{HostServices, InputFrame, buttons},
    state::ClientId,
};
use crysirror_tasks::{Task, TaskPool};

use serde_json::{Value, json};
use std::collections::BTreeMap;
mod room_history;
mod scenario_reads;
mod postgame;
mod quick;
mod music;
mod action_skip;
pub(crate) use action_skip::ActionSkip;
mod notebook_audio;
use crate::room::progress::{Fact, Progress};
use scenario_reads::ScenarioReads;
mod room_cg;
pub(crate) mod room_input;
pub(crate) mod room_movie;
mod soot_seeds;
mod soot_overlay;
mod room_standing;
mod message_face;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Title,
    Card(usize),
    Story,
    Settings,
    Bonus,
    Music,
    Gallery,
    RecallMenu,
    Recall,
    Viewer,
    ExitPrompt,
    Save,
    Load,
    QuickList,
    Backlog,
    Investigation,
    Notebook,
}
impl Screen {
    fn runs_investigation_events(self, parent: Self) -> bool {
        self == Self::Investigation || parent == Self::Investigation
            && matches!(self, Self::Settings | Self::Notebook | Self::Backlog | Self::Save | Self::Load)
    }
}

#[derive(Default, PartialEq, Eq, Copy, Clone, Debug)]
pub enum Forward {
    #[default]
    Manual,
    Auto,
    Read,
    All,
}

impl Forward {
    fn cancel_on_input(&mut self, activate: bool) -> bool {
        if activate && *self != Self::Manual {
            *self = Self::Manual;
            return true;
        }
        false
    }
}
const COLLECTION_TRACK: u8 = 21;
const READ_FILE: &str = "silky-kimaten-01-read-v1.bits";
type ReadBits = [u8; MESSAGES.div_ceil(8)];
pub struct Library {
    pub(crate) music_loops: BTreeMap<String, crysirror_resource::WaveLoop>,
    pub slots: [Slot; slots::COUNT],
    pub settings: Settings,
    pub quick: Vec<slots::quick::Entry>,
    pub read: ReadBits,
    pub(crate) scenario_reads: ScenarioReads,
    pub(crate) progress: Progress,
}
pub use super::settings::Settings;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn static_recall_outro_restores_collection_music_once() -> Result<()> {
        use crate::{room::recall, sound::tests::AudioHost};
        let (script, library) = recall::tests::fixture()?;
        let mut play = Play::default();
        let mut host = AudioHost::default();
        let id = ClientId(1);
        play.enter_recall(recall::project(&script, &library)?, 1, 0);

        // The final message starts a cover. Its completion happens after input.
        play.next_recall_message(&mut host, id, 100, true)?;
        assert!(play.recall_outro && play.recall_stills.playing());
        assert!(host.music.is_empty());
        play.recall_stills.advance(&mut play.sound, &mut host, id, true)?;
        assert!(!play.recall_stills.playing());
        play.next_recall_message(&mut host, id, 120, true)?;
        assert_eq!(play.screen, Screen::RecallMenu);
        assert_eq!(play.sound.music, Some(21));
        assert_eq!(host.music.len(), 1);
        assert!(host.music[0].looping);
        Ok(())
    }

    #[test]
    fn restoring_a_cursor_does_not_mark_earlier_text_seen() {
        let mut play = Play::default();
        play.restore_quick(82, 0);
        assert!(!play.is_read(81));
        assert!(!play.is_read(82));
        play.advance(10);
        assert!(play.is_read(82));
        assert!(!play.is_read(83));
        assert_eq!(play.history, [82, 83]);
        play.restore_quick(82, 20);
        assert_eq!(play.history, [82, 83, 82]);
        assert!(play.is_read(82));
    }
}
pub fn initial(storage: &dyn crysirror_core::service::ClientStorage) -> Result<Library> {
    let path = VfsPath::new(Mount::Save, "silky-reading-v1.json")?;
    let settings = if storage.metadata(Mount::Save, path.relative())?.is_some() {
        let bytes = crysirror_resource::read_all(storage.open_read(&path)?.as_ref(), 4096)?;
        let s: Settings = serde_json::from_slice(&bytes)?;
        ensure!(s.valid(), "invalid Silky system or audio settings");
        s
    } else {
        Settings::default()
    };
    let mut read = ReadBits::default();
    if storage.metadata(Mount::Save, READ_FILE)?.is_some() {
        let path = VfsPath::new(Mount::Save, READ_FILE)?;
        let bytes =
            crysirror_resource::read_all(storage.open_read(&path)?.as_ref(), read.len() as u64)?;
        ensure!(bytes.len() == read.len(), "invalid Silky read markers");
        read.copy_from_slice(&bytes);
    }
    Ok(Library {
        music_loops: super::sound::music_loops(storage)?,
        slots: slots::catalogue(storage)?,
        settings,
        quick: slots::quick::catalogue(storage)?,
        read,
        scenario_reads: ScenarioReads::load(storage)?,
        progress: Progress::load(storage)?,
    })
}
enum Completion {
    MusicExit(u32),
    Progress(Vec<Fact>),
    ReturnTitle(usize),
    RoomMovie(std::sync::Arc<dyn crysirror_core::service::AssetReader>),
    RoomRule(usize, crate::room::RuleMask, std::sync::Arc<crysirror_core::image_processing::RgbaImage>),
    RoomModule(crate::mes::Module),
    RoomVoice(crate::room::VoiceTrack),
    RoomMouth(Vec<f32>),
    RoomHistory(usize, Box<crate::room::Room>),
    RoomCutInReady(String, [u32; 4]),
    RecallMenu(crate::dynamic_cg::Menu),
    RecallGrants(u8),
    GalleryGrants(Vec<usize>),
    ScenarioLineRead(String, i32),
    RecallPages(crate::dynamic_cg::Segment),
    GalleryOpened(crate::gallery::Seen),
    GalleryReleased(crate::gallery::Seen),
    Saved(usize, Slot),
    Loaded(usize, Slot),
    LoadedRoom(usize, Box<crate::room::Room>),
    SettingsStored(Screen),
    SettingsAction(SystemAction),
    QuickSaved(Result<Vec<slots::quick::Entry>>),
    QuickLoaded(Result<Box<crate::room::Room>>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SystemAction {
    EndRecall,
    ReleaseGallery,
    Title,
    Exit,
    Jump(usize),
    JumpRoom(usize),
}
pub struct Play {
    pub(crate) room: Option<crate::room::Room>,
    pub(crate) room_highlight: Option<crate::room::ActiveHighlight>,
    pub(crate) room_rules: [Option<(crate::room::RuleMask, String)>; 2],
    pub(crate) notebook: crate::room::notebook::Notebook,
    pub(crate) title_notebook: Option<crate::mes::machine::Variables>,
    pub(crate) action_skip: Option<ActionSkip>,
    pub(crate) progress: Progress,
    pub(crate) notebook_hint_step: u8,
    pub(crate) room_notices: Vec<crate::room::notebook::Notice>,
    pub(crate) recall_menu: Option<crate::dynamic_cg::Menu>,
    pub(crate) recall_pages: Vec<super::story::Page>,
    pub(crate) recall_stills: crate::room::recall::Stills,
    recall_outro: bool,
    recall_choices: BTreeMap<usize, String>,
    pub(crate) choice_hovered: bool,
    pub(crate) recall_at: usize,
    recall_boundary: Option<usize>,
    recall_dismissals: BTreeMap<usize, crate::dynamic_cg::Dismissal>,
    pub(crate) recall_ramp: Option<crate::dynamic_cg::OpacityRamp>,
    room_cg: room_cg::Players,
    pub(crate) previous_portrait: super::portrait::Portrait,
    previous_recall_page: Option<usize>,
    room_pair_pc: Option<usize>,
    message_faces: message_face::Players,
    pub(crate) remember_recall_exit: bool,
    pub screen: Screen,
    pub sound: super::sound::Sound,
    pub portrait: super::portrait::Portrait,
    new_speech: Option<SpeechStart>,
    parent: Screen,
    pub page: usize,
    pub visible: usize,
    message_press_pending: bool,
    pub message_hidden: bool,
    entered: u64,
    effect_clock: crate::motion::EffectClock,
    next_skip: u64,
    message_clock: super::settings::MessageClock,
    pub read: ReadBits,
    read_dirty: bool,
    pub(crate) scenario_reads: ScenarioReads,
    saved_recall_grants: u8,
    saved_gallery_grants: crate::gallery::Seen,
    read_task: Option<Task<()>>,
    soot_seeds: soot_seeds::SootSeeds,
    soot_overlay: soot_overlay::SootOverlay,
    pub(crate) movie_surface: Option<String>,
    pub(crate) movie_visible: bool,
    pub forward: Forward,
    pub quick: Vec<slots::quick::Entry>,
    pub history: Vec<usize>,
    room_history: room_history::RoomHistory,
    pub log_end: usize,
    pub collapsed: bool,
    pub voice_repeat: bool,
    pub hover: Option<ui::Button>,
    pub settings: Settings,
    pub sound_tab: bool,
    pub viewer: super::viewer::Viewer,
    pub gallery: crate::gallery::Gallery,
    pub(crate) music: music::Music,
    pub message_offset: i32,
    drag_window: Option<(i32, i32)>,
    pub system_action: Option<SystemAction>,
    confirmed_action: Option<SystemAction>,
    pub exit: bool,
    pub slots: [Slot; slots::COUNT],
    pub confirm: Option<usize>,
    pub note: String,
    io: Option<Task<Completion>>,
    dirty: bool,
    drawn: BTreeMap<u32, Value>,
}
impl Default for Play {
    fn default() -> Self {
        Self {
            room: None,
            room_highlight: None,
            room_rules: [None, None],
            notebook: Default::default(),
            title_notebook: None,
            action_skip: None,
            progress: Progress::default(),
            notebook_hint_step: 0,
            room_notices: Vec::new(),
            recall_menu: None,
            recall_pages: Vec::new(),
            recall_stills: Default::default(),
            recall_outro: false,
            recall_choices: BTreeMap::new(),
            choice_hovered: false,
            recall_at: 0,
            recall_boundary: None,
            recall_dismissals: BTreeMap::new(),
            recall_ramp: None,
            previous_portrait: super::portrait::Portrait::alternate_plane(),
            room_cg: Default::default(),
            room_pair_pc: None,
            message_faces: Default::default(),
            previous_recall_page: None,
            remember_recall_exit: false,
            screen: Screen::Title,
            sound: Default::default(),
            portrait: Default::default(),
            new_speech: None,
            parent: Screen::Title,
            page: 0,
            visible: 0,
            message_press_pending: false,
            message_hidden: false,
            entered: 0,
            effect_clock: Default::default(),
            next_skip: 0,
            message_clock: Default::default(),
            read: Default::default(),
            read_dirty: false,
            scenario_reads: ScenarioReads::default(),
            saved_recall_grants: 0,
            saved_gallery_grants: Default::default(),
            read_task: None,
            soot_seeds: Default::default(),
            soot_overlay: Default::default(),
            movie_surface: None,
            movie_visible: false,
            forward: Forward::Manual,
            quick: Vec::new(),
            history: Vec::new(),
            room_history: Default::default(),
            log_end: 0,
            collapsed: false,
            voice_repeat: false,
            hover: None,
            settings: Settings::default(),
            sound_tab: false,
            viewer: Default::default(),
            gallery: Default::default(),
            music: Default::default(),
            message_offset: 0,
            drag_window: None,
            system_action: None,
            confirmed_action: None,
            exit: false,
            slots: [Slot::Empty; slots::COUNT],
            confirm: None,
            note: String::new(),
            io: None,
            dirty: false,
            drawn: BTreeMap::new(),
        }
    }
}
impl Play {
    pub(crate) fn settings_footer_enabled(&self, id: usize) -> bool {
        match id {
            2..=5 if self.parent == Screen::Investigation => self.room_panel(0xf00 + id as u32).is_some(),
            2 | 3 | 5 => self.parent == Screen::Story,
            4 => self.has_save(),
            _ => true,
        }
    }
    pub(crate) fn enter_recall(&mut self, segment: crate::dynamic_cg::Segment, message: usize, now: u64) {
        self.recall_pages = segment.pages;
        self.recall_stills = segment.stills;
        if message == 0 { self.recall_stills.begin(message); }
        self.recall_choices = segment.choices;
        self.recall_boundary = segment.boundary;
        self.recall_dismissals = segment.dismissals;
        self.recall_ramp = None;
        self.recall_at = message;
        self.visible = self.initial_recall_text();
        self.goto(Screen::Recall, now);
        self.new_speech = Some(SpeechStart::Normal);
    }

    pub(crate) fn recall_choice(&self) -> Option<&str> {
        self.recall_choices.get(&self.recall_at).map(String::as_str)
    }

    fn initial_recall_text(&self) -> usize {
        if self.recall_choice().is_some() { self.recall_pages[self.recall_at].text.chars().count() } else { 0 }
    }

    fn begin_cg_presentation(&mut self, pc: usize) {
        // Group 48/2 presents the current object over the previous one.
        // The native controller uses a 32-update ramp even with no predecessor.
        self.recall_ramp = Some(crate::dynamic_cg::OpacityRamp::present(pc));
    }

    pub(super) fn update_dialogue_voice(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        opening: &[super::story::Page],
    ) -> Result<()> {
        let page = match self.screen {
            Screen::Story => opening.get(self.page),
            Screen::Recall => self.recall_pages.get(self.recall_at),
            Screen::Investigation => self.room.as_ref().and_then(|room| room.page.as_ref()),
            _ => None,
        };
        let repeat = page.filter(|_| self.voice_repeat && self.settings.audible[3])
            .and_then(|page| page.voice.as_deref());
        self.sound.update_voice(host, client, repeat, &self.settings)
    }

    fn finish_recall(&mut self, host: &mut dyn HostServices, client: ClientId, now: u64) -> Result<()> {
        self.sound.silence_speech(host, client)?;
        self.voice_repeat = false;
        // The final still can finish after this tick's screen-change dispatch.
        // Restore OMAKE's Scene loop here, including on that late return.
        self.sound.bgm(host, client, Some(COLLECTION_TRACK))?;
        self.recall_pages.clear();
        self.goto(Screen::RecallMenu, now);
        Ok(())
    }

    fn next_recall_message(&mut self, host: &mut dyn HostServices, client: ClientId, now: u64, skip: bool) -> Result<()> {
        if self.recall_at + 1 == self.recall_pages.len() {
            if self.recall_stills.begin(self.recall_pages.len()) {
                self.recall_outro = true;
                self.dirty = true;
                return Ok(());
            }
            self.finish_recall(host, client, now)?;
            if let Some(pc) = self.recall_boundary.take() {
                self.note = format!("Recall playback reached an unsupported MES branch at {pc:#x}.");
            }
        } else {
            let current = &self.recall_pages[self.recall_at].scene;
            let next = &self.recall_pages[self.recall_at + 1].scene;
            if self.settings.cg_animation && !skip && next.cg_load_pc != current.cg_load_pc
                && let Some(pc) = next.cg_present_pc
            {
                if current.cg_load_pc.is_some() && self.portrait.active().is_some()
                    && !self.recall_dismissals.contains_key(&(self.recall_at + 1))
                {
                    self.portrait.move_behind_incoming(host, client)?;
                    std::mem::swap(&mut self.previous_portrait, &mut self.portrait);
                    self.previous_recall_page = Some(self.recall_at);
                }
                self.begin_cg_presentation(pc);
            }
            self.recall_at += 1;
            self.recall_stills.begin(self.recall_at);
            self.choice_hovered = false;
            self.visible = self.initial_recall_text();
            self.entered = now;
            self.next_skip = now.saturating_add(220 - 2 * u64::from(self.settings.skip_speed));
            self.new_speech = Some(if skip { SpeechStart::Skipped } else { SpeechStart::Normal });
            self.dirty = true;
        }
        Ok(())
    }
    fn store_settings(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
        screen: Screen,
    ) -> Result<()> {
        self.store_then(host, client, pool, Completion::SettingsStored(screen))
    }
    fn store_then(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
        done: Completion,
    ) -> Result<()> {
        let storage = host.storage(client)?;
        let value = self.settings;
        self.io = Some(pool.spawn(move |cancel| {
            cancel.check()?;
            storage.write_atomic(
                &VfsPath::new(Mount::Save, "silky-reading-v1.json")?,
                &serde_json::to_vec(&value)?,
            )?;
            Ok(done)
        })?);
        Ok(())
    }
    fn perform(
        &mut self,
        action: SystemAction,
        now: u64,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
    ) -> Result<()> {
        match action {
            SystemAction::EndRecall => self.finish_recall(host, client, now)?,
            SystemAction::ReleaseGallery => {
                let storage = host.storage(client)?;
                self.io = Some(pool.spawn(move |cancel| {
                    cancel.check()?;
                    Ok(Completion::GalleryReleased(crate::gallery::Seen::release(
                        storage.as_ref(),
                    )?))
                })?);
                self.dirty = true;
            }
            SystemAction::Title => self.goto(Screen::Title, now),
            SystemAction::Exit => self.exit = true,
            SystemAction::Jump(page) => self.restore_quick(page, now),
            SystemAction::JumpRoom(index) => self.restore_log_line(index, host, client, pool)?,
        }
        Ok(())
    }
    pub fn request_exit(&mut self) {
        self.request(SystemAction::Exit, 4)
    }
    fn request(&mut self, action: SystemAction, flag: usize) {
        if self.settings.confirm[flag] {
            self.system_action = Some(action);
            self.dirty = true;
        } else {
            self.confirmed_action = Some(action)
        }
    }
    fn configured_forward(&self) -> Forward {
        if self.settings.auto {
            Forward::Auto
        } else if self.settings.read_only_skip {
            Forward::Read
        } else {
            Forward::Manual
        }
    }
    pub fn has_save(&self) -> bool {
        !self.quick.is_empty() || self.slots.iter().any(|s| matches!(s, Slot::At(_) | Slot::Room(_)))
    }
    fn goto(&mut self, s: Screen, now: u64) {
        if self.screen == Screen::RecallMenu && !matches!(s, Screen::Recall | Screen::RecallMenu) {
            self.recall_menu = None;
        }
        if self.screen == Screen::Gallery && s != Screen::Gallery {
            self.gallery = Default::default();
        }
        self.effect_clock = Default::default();
        self.action_skip = None;
        if self.title_notebook.is_some()
            && !matches!(s, Screen::Notebook | Screen::Settings | Screen::Load | Screen::QuickList)
        {
            self.title_notebook = None;
            self.parent = Screen::Title;
        }
        if !s.runs_investigation_events(self.parent) && let Some(room) = &mut self.room {
            room.suspend_voice_clock();
        }
        if self.screen == Screen::Recall && s != Screen::Recall {
            self.recall_ramp = None;
            self.recall_stills = Default::default();
            self.recall_outro = false;
            self.new_speech = None;
            self.recall_dismissals.clear();
            self.recall_choices.clear();
            self.choice_hovered = false;
        }
        if s != Screen::Story {
            self.forward = Forward::Manual;
        }
        self.message_hidden = false;
        self.message_press_pending = false;
        self.hover = None;
        self.screen = s;
        self.entered = now;
        self.next_skip = now.saturating_add(220 - 2 * u64::from(self.settings.skip_speed));
        self.confirm = None;
        self.note.clear();
        self.dirty = true;
    }
    pub fn start(&mut self, now: u64) {
        self.room = None;
        self.room_notices.clear();
        self.forward = Forward::Manual;
        self.history.clear();
        self.room_history.truncate(0);
        self.page = 0;
        self.visible = 0;
        self.goto(Screen::Card(0), now);
    }
    pub fn menu(&mut self, s: Screen, now: u64) {
        self.parent = self.screen;
        if s == Screen::Settings {
            self.sound_tab = false;
        }
        self.goto(s, now);
    }
    fn message(&mut self, id: usize, now: u64) {
        self.voice_repeat = false;
        if self.history.last() != Some(&id) {
            if self.history.len() == 256 {
                self.history.remove(0);
            }
            self.history.push(id);
        }
        self.new_speech = Some(SpeechStart::Normal);
        self.page = id;
        self.visible = 0;
        self.goto(Screen::Story, now);
    }
    fn advance(&mut self, now: u64) {
        match self.screen {
            Screen::Card(i) if i < 3 => self.goto(Screen::Card(i + 1), now),
            Screen::Card(_) => {
                self.message(0, now);
                self.forward = self.configured_forward();
            }
            Screen::Story => {
                if !self.is_read(self.page) {
                    self.read[self.page / 8] |= 1 << (self.page % 8);
                    self.read_dirty = true;
                }
                if self.page + 1 == MESSAGES {
                    self.goto(Screen::Investigation, now)
                } else {
                    self.message(self.page + 1, now)
                }
            }
            _ => {}
        }
    }
    fn back(&mut self, now: u64) {
        if self.confirm.take().is_some() {
            self.dirty = true;
            self.note.clear();
        } else {
            self.goto(self.parent, now);
        }
    }
    fn storage_complete(
        &mut self,
        now: u64,
        result: Result<Completion>,
        title: &Title,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
    ) -> Result<()> {
        self.dirty = true;
        match result {
            Ok(Completion::MusicExit(destination)) => {
                self.leave_music(title, host, client, pool, destination, now)?;
            }
            Ok(Completion::Progress(facts)) => {
                for fact in facts { self.progress.accept(fact); }
            }
            Ok(Completion::ReturnTitle(article)) => self.finish_ending(host, client, article, now)?,
            Ok(Completion::RoomCutInReady(path, bounds)) => {
                let room = self.room.as_mut().context("missing room after cut-in decode")?;
                ensure!(matches!(&room.wait, crate::room::Wait::LoadCutInSurface(name)
                    | crate::room::Wait::PrepareCutInLayer(name) if name == &path),
                    "cut-in preparation no longer matches the suspended call");
                if matches!(room.wait, crate::room::Wait::LoadCutInSurface(_)) {
                    room.cut_in_surface_bounds = Some(bounds);
                }
                room.reply(&title.opening.script, &title.library, None)?;
                self.room_presentation(host, client, pool, now)?;
            }
            Ok(Completion::RoomRule(slot, rule, image)) => {
                ensure!(self.room.as_ref().and_then(|room| room.requested_rule(slot))
                    .is_some_and(|(requested, _)| requested == rule) && self.room_rules[slot].is_none(),
                    "lost room surface task");
                let uploaded = host.publish_image_resource(client, [0x534b0001, 0x534b0003][slot], image)?;
                self.room_rules[slot] = Some((rule, uploaded.path.relative().to_owned()));
            }
            Ok(Completion::RoomMovie(reader)) => {
                ensure!(self.movie_surface.is_none() && matches!(self.room.as_ref().map(|r| &r.wait),
                    Some(crate::room::Wait::MovieOpen(_))), "lost movie start");
                let surface = host.media_reader(client, room_movie::ID, reader,
                    crysirror_core::service::MediaSourceOptions { looping: false, audio: true,
                        gain: self.settings.gain(0, 0) })?;
                self.movie_surface = Some(surface.relative().to_owned());
                self.movie_visible = false;
                self.room.as_mut().unwrap().reply(&title.opening.script, &title.library, None)?;
                self.room_presentation(host, client, pool, now)?;
            }
            Ok(Completion::RoomModule(module)) => {
                self.room.as_mut().context("lost scenario transfer")?.module_loaded(&title.opening.script, &title.library, module)?;
                self.room_presentation(host, client, pool, now)?;
            }
            Ok(Completion::RoomVoice(track)) => {
                self.room.as_mut().context("lost room VO request")?.voice_loaded(&title.opening.script, &title.library, track)?;
                self.room_presentation(host, client, pool, now)?;
            }
            Ok(Completion::RoomMouth(samples))=>{
                let page=self.room.as_mut().and_then(|r|r.page.as_mut()).context("lost room voice preparation")?;
                page.mouth=samples; self.new_speech=Some(SpeechStart::Normal);
            }
            Ok(Completion::ScenarioLineRead(name, label)) => {
                let room = self.room.as_mut().context("lost story read acknowledgement")?;
                ensure!(room.message_key() == Some((name.as_str(), label)), "stale story read acknowledgement");
                self.scenario_reads.mark(name, label);
                room.reply(&title.opening.script, &title.library, None)?;
                self.room_presentation(host, client, pool, now)?;
            }
            Ok(Completion::GalleryGrants(grants)) => {
                for index in grants { self.saved_gallery_grants.mark(index); }
            }
            Ok(Completion::RecallGrants(grants)) => self.saved_recall_grants |= grants,
            Ok(Completion::RecallMenu(menu)) => {
                self.recall_menu = Some(menu);
                self.goto(Screen::RecallMenu, now);
            }
            Ok(Completion::RecallPages(segment)) => {
                self.enter_recall(segment, 0, now);
                if self.settings.cg_animation && let Some(pc) = self.recall_pages[0].scene.cg_present_pc {
                    self.begin_cg_presentation(pc);
                }
            }
            Ok(Completion::GalleryOpened(seen)) => {
                self.gallery = crate::gallery::Gallery::open(seen);
                self.goto(Screen::Gallery, now);
            }
            Ok(Completion::GalleryReleased(seen)) => self.gallery.seen = seen,
            Ok(Completion::Saved(id, slot)) => {
                self.slots[id] = slot;
                self.note = format!("Saved {:03}", id + 1);
            }
            Ok(Completion::LoadedRoom(id, room)) => {
                if let Err(error) = room.validate(&title.opening.script, &title.library) {
                    self.note = format!("Storage: {error:#}");
                    return Ok(());
                }
                self.install_room_slot(id, *room, now);
            }
            Ok(Completion::RoomHistory(index, room)) => {
                if let Err(error) = room.validate(&title.opening.script, &title.library) {
                    self.note = format!("History: {error:#}");
                    return Ok(());
                }
                self.room_history.truncate(index);
                self.restore_room(*room, now);
            }
            Ok(Completion::Loaded(id, state)) => {
                self.slots[id] = state;
                if let Slot::At(page) = state {
                    self.room_history.truncate(0);
                    self.sound.background_voices(host, client, [(0, None), (1, None)], &self.settings)?;
                    self.room=None;
                    self.forward = Forward::Manual;
                    self.message(page, now);
                    self.new_speech = Some(SpeechStart::Restored);
                } else {
                    self.note = "Slot is empty or outside this opening.".into();
                }
            }
            Ok(Completion::SettingsStored(screen)) => {
                self.goto(screen, now);
                if screen == Screen::Story {
                    self.forward = self.configured_forward();
                }
            }
            Ok(Completion::SettingsAction(action)) => {
                self.perform(action, now, host, client, pool)?
            }
            Ok(Completion::QuickSaved(Ok(pages))) => {
                self.quick = pages;
                self.note = "クイックセーブしました".into();
            }
            Ok(Completion::QuickLoaded(Ok(room))) => {
                if let Err(error) = room.validate(&title.opening.script, &title.library) {
                    self.note = format!("Storage: {error:#}");
                } else {
                    self.history.clear();
                    self.room_history.truncate(0);
                    self.restore_room(*room, now);
                }
            }
            Ok(Completion::QuickSaved(Err(error)) | Completion::QuickLoaded(Err(error))) => {
                self.note = format!("Storage: {error:#}");
            }
            Err(e) if matches!(self.screen, Screen::Investigation | Screen::Notebook) => return Err(e),
            Err(e) => self.note = format!("Storage: {e:#}"),
        }
        Ok(())
    }
    pub fn is_read(&self, page: usize) -> bool {
        self.read[page / 8] & (1 << (page % 8)) != 0
    }

    pub(crate) fn install_room_slot(&mut self, id: usize, room: crate::room::Room, now: u64) {
        self.slots[id] = Slot::Room(room.label().expect("validated room checkpoint") as u32);
        self.history.clear();
        self.room_history.truncate(0);
        self.restore_room(room, now);
    }

    fn restore_room(&mut self, mut room: crate::room::Room, now: u64) {
        self.progress.apply(&mut room);
        // Retire the outgoing recording even when restoring a non-message wait.
        room.background_voices.extend([(0, None), (1, None)]);
        self.message_faces.invalidate();
        self.room_cg.invalidate();
        self.message_hidden = false;
        self.goto(Screen::Investigation, now);
        self.visible = room.page.as_ref().map_or(0, |page| page.text.chars().count());
        self.new_speech = room.page.as_ref().map(|_| SpeechStart::Restored);
        self.voice_repeat = false;
        self.room_notices.clear();
        self.room = Some(room);
    }
    fn persist_read(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
    ) -> Result<()> {
        if let Some(task) = &mut self.read_task {
            if task.try_take()?.is_none() {
                return Ok(());
            }
            self.read_task = None;
        }
        if self.read_dirty {
            let storage = host.storage(client)?;
            let bits = self.read;
            self.read_task = Some(pool.spawn(move |cancel| {
                cancel.check()?;
                storage.write_atomic(&VfsPath::new(Mount::Save, READ_FILE)?, &bits)?;
                Ok(())
            })?);
            self.read_dirty = false;
        }
        Ok(())
    }
    fn choose_slot(
        &mut self,
        id: usize,
        now: u64,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
    ) -> Result<()> {
        let slot = self.slots[id];
        if slot == Slot::Unsupported {
            self.note = "This slot contains a different scene or format.".into();
            self.dirty = true;
            return Ok(());
        }
        if self.screen == Screen::Load && slot == Slot::Empty {
            return Ok(());
        }
        let confirm = if self.screen == Screen::Load {
            2
        } else if slot == Slot::Empty {
            0
        } else {
            1
        };
        if self.settings.confirm[confirm] && self.confirm != Some(id) {
            self.confirm = Some(id);
            self.dirty = true;
            return Ok(());
        }
        let storage = host.storage(client)?;
        let save = self.screen == Screen::Save;
        let page = self.page;
        let room_data = if save && self.parent == Screen::Investigation {
            Some(self.room.as_ref().context("missing investigation state")?.checkpoint()?)
        } else { None };
        self.io = Some(pool.spawn(move |cancel| {
            cancel.check()?;
            if save {
                let slot = if let Some(data) = room_data {
                    slots::save_room(storage.as_ref(), id, &data)?
                } else {
                    slots::save(storage.as_ref(), id, page)?;
                    Slot::At(page)
                };
                Ok(Completion::Saved(id, slot))
            } else {
                match slots::inspect(storage.as_ref(), id)? {
                    Slot::Room(_) => Ok(Completion::LoadedRoom(id,Box::new(slots::load_room(storage.as_ref(),id)?))),
                    slot => Ok(Completion::Loaded(id,slot)),
                }
            }
        })?);
        self.confirm = None;
        self.note = "...".into();
        self.dirty = true;
        self.next_skip = now.saturating_add(220 - 2 * u64::from(self.settings.skip_speed));
        Ok(())
    }
    pub(crate) fn soot_overlay_path(&self) -> Option<&str> {
        self.soot_overlay.path.as_deref()
    }

    fn automatic_message(&self) -> bool {
        self.forward == Forward::Auto && self.confirm.is_none() && !self.message_hidden
            && match self.screen {
                Screen::Story => true,
                Screen::Recall => self.recall_ramp.is_none() && self.recall_choice().is_none() && !self.recall_stills.playing(),
                Screen::Investigation => self.room.as_ref().is_some_and(|r| r.wait == crate::room::Wait::Message),
                _ => false,
            }
    }

    pub(super) fn frame_schedule(&self) -> Option<crysirror_core::vm::FrameSchedule> {
        use crysirror_core::vm::FrameSchedule;
        let message = if self.automatic_message() { self.message_clock.frame_schedule() } else { None };
        if self.screen != Screen::Story && !self.screen.runs_investigation_events(self.parent) {
            return message;
        }
        let deadline = self.room.as_ref().and_then(|room| room.canvas_effect.as_ref())
            .and_then(|effect| effect.deadline());
        let deadline = deadline.into_iter().chain(self.room.as_ref().and_then(|room| room.text_effect.deadline())).min();
        let lights = self.room.as_ref().and_then(|room| room.lights.as_ref());
        let deadline = deadline.into_iter().chain(lights.and_then(|effect| effect.deadline())).min();
        let deadline = deadline.into_iter()
            .chain(self.room.as_ref().and_then(|r| r.burst.as_ref()?.deadline()))
            .chain(self.room.as_ref().and_then(|r| r.shake.as_ref()?.deadline())).min();
        let spin = self.room.as_ref().and_then(|room| room.spin.as_ref());
        let deadline = deadline.into_iter().chain(spin.map(|effect| effect.deadline())).min();
        match (message, deadline) {
            (Some(hint), Some(next)) => Some(FrameSchedule { next_tick_ms: hint.next_tick_ms.min(next), ..hint }),
            (None, Some(next)) => Some(FrameSchedule { next_tick_ms: next, redraw: true }),
            _ => message,
        }
    }

    pub fn tick(
        &mut self,
        title: &Title,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
        input: InputFrame,
    ) -> Result<()> {
        let now = host.now_ms();
        let message = match self.screen {
            Screen::Story => title.opening.pages.get(self.page),
            Screen::Recall => self.recall_pages.get(self.recall_at),
            Screen::Investigation => self.room.as_ref().and_then(|r| r.page.as_ref()),
            _ => None,
        };
        let live = host.task_driven_presentation();
        let active = live && self.automatic_message() && message.is_some();
        let emote = self.portrait.active().is_some() || message.is_some_and(|p| p.scene.portrait.is_some());
        self.portrait.emote_task_due = self.message_clock.begin_live_tasks(
            now, active, emote, message.is_some_and(|p| p.voice.is_some()),
        );
        if self.forward != Forward::Auto {
            self.message_clock.cancel_advance();
        }
        let notices = self.room_notices.len();
        self.room_notices.retain(|notice| notice.until > now);
        self.dirty |= self.room_notices.len() != notices;
        let skip_cg = input.buttons_down & buttons::CTRL != 0 && !self.settings.read_only_skip
            || self.forward == Forward::All;
        if (self.screen == Screen::Story || self.screen.runs_investigation_events(self.parent))
            && let Some(effect) = self.room.as_mut().and_then(|room| room.canvas_effect.as_mut())
        {
            let changed = effect.tick(now);
            self.dirty |= changed && matches!(self.screen, Screen::Investigation | Screen::Story);
        }
        if (self.screen == Screen::Story || self.screen.runs_investigation_events(self.parent))
            && let Some(lights) = self.room.as_mut().and_then(|room| room.lights.as_mut())
        {
            let changed = lights.update(host, client, now)?;
            self.dirty |= changed && matches!(self.screen, Screen::Investigation | Screen::Story);
        }
        if (self.screen == Screen::Story || self.screen.runs_investigation_events(self.parent))
            && let Some(spin) = self.room.as_mut().and_then(|room| room.spin.as_mut())
        {
            let changed = spin.advance(now);
            self.dirty |= changed && matches!(self.screen, Screen::Investigation | Screen::Story);
        }
        if (self.screen == Screen::Story || self.screen.runs_investigation_events(self.parent))
            && let Some(room) = self.room.as_mut()
        {
            if let Some(effect) = &mut room.burst {
                self.dirty |= effect.update(host, client, now)?;
            }
            if let Some(effect) = &mut room.shake {
                self.dirty |= effect.update(now);
            }
        }
        if self.room.as_ref().and_then(|room| room.soot.as_ref()).and_then(|effect| effect.overlay_phases()).is_none() {
            self.dirty |= self.soot_overlay.clear();
        }
        if let Some(effect) = self.room.as_mut().and_then(|room| room.soot.as_mut()) {
            if matches!(self.screen, Screen::Investigation | Screen::Story) {
                let ready = match effect.overlay_phases() {
                    Some(phase) => self.soot_overlay.prepare(host, client, pool, phase)?,
                    None => true,
                };
                if ready { self.dirty |= self.soot_seeds.step(host, client, effect)?; }
            }
        } else {
            self.soot_seeds = Default::default();
        }
        self.persist_read(host, client, pool)?;
        self.sound.poll(host, client)?;
        self.sound.update_gains(host, client, &self.settings)?;
        // The original keeps the waiting message's event controller live behind
        // reading panels. Only the investigation screen presents that scene.
        let voice_changed = if self.new_speech.is_none()
            && self.screen.runs_investigation_events(self.parent)
            && let Some(room) = &mut self.room
            && room.page.is_some()
            && !(self.io.is_some() && room.voice_track.as_ref().is_some_and(|t| t.waiting_for_speech()))
        {
            room.poll_voice_track(now, live)? && self.screen == Screen::Investigation
        } else {
            false
        };
        self.dirty |= voice_changed;
        if let Some(room) = &mut self.room {
            room.alternate_cg_data = title.alternate_cg_data;
            room.display_speed = self.settings.effects;
        }
        // The original sets the first recall flag immediately before the chapter
        // transfer. Publish earned flags before the next host call or menu input.
        if self.io.is_none() && let Some(room) = &self.room {
            let flags = title.recall_flag_ids;
            let grants = room.recall_grants(&flags) & !self.saved_recall_grants;
            if grants != 0 {
                let storage = host.storage(client)?;
                self.io = Some(pool.spawn(move |cancel| {
                    cancel.check()?;
                    crate::dynamic_cg::save_grants(storage.as_ref(), &flags, grants)?;
                    Ok(Completion::RecallGrants(grants))
                })?);
            }
        }
        if self.io.is_none() && let Some(room) = &mut self.room {
            let mut indices = Vec::new();
            for path in room.gallery_requests.drain(..) {
                if let Some(index) = title.gallery.images.iter().position(|image| image == &path)
                    && !self.saved_gallery_grants.has(index) && !indices.contains(&index)
                {
                    indices.push(index);
                }
            }
            if !indices.is_empty() {
                let storage = host.storage(client)?;
                self.io = Some(pool.spawn(move |cancel| {
                    for &index in &indices {
                        cancel.check()?;
                        crate::gallery::Seen::store(storage.as_ref(), index)?;
                    }
                    Ok(Completion::GalleryGrants(indices))
                })?);
            }
        }
        if self.io.is_none() && let Some(room) = &self.room {
            let grants = self.progress.pending(room);
            if !grants.is_empty() {
                self.persist_progress(host, client, pool, grants)?;
            }
        }
        // The opening uses the title's reviewed scene projection before Room
        // starts. Grant only the music from the currently reached page.
        let opening_music = match self.screen {
            Screen::Card(_) => Some(13),
            Screen::Story => title.opening.pages[self.page].scene.music,
            _ => None,
        };
        if self.io.is_none()
            && let Some(track) = opening_music
            && let Some(fact) = self.progress.opening_music(track)
        {
            self.persist_progress(host, client, pool, vec![fact])?;
        }
        let last_screen = self.screen;
        if let Some(io) = self.io.as_mut() {
            let result = match io.try_take() {
                Ok(None) => {
                    // A progress write can outlast an entire VO fade. Its two
                    // prepared message players still owe this tick to the host.
                    if voice_changed && let Some(room) = self.room.as_ref()
                        && room.voice_track.as_ref().is_some_and(|track| track.transfers_speech())
                    {
                        self.portrait.sync_voice_standing(
                            room, self.settings.stand_animation, true, host, client, pool,
                        )?;
                    }
                    if voice_changed && self.room.as_ref().is_some_and(|r| r.message_face.is_some())
                    {
                        self.message_faces.update(
                            self.room.as_ref(),
                            !self.message_hidden,
                            self.settings.stand_animation,
                            true,
                            host,
                            client,
                            pool,
                        )?;
                    }
                    return Ok(());
                }
                Ok(Some(done)) => Ok(done),
                Err(e) => Err(e),
            };
            self.io = None;
            self.storage_complete(now, result, title, host, client, pool)?;
        } else if self.new_speech.is_none() {
            if self.confirmed_action.is_none() {
                self.input(title, host, client, pool, input, now)?;
            }
            if let Some(action) = self.confirmed_action.take() {
                if action == SystemAction::EndRecall && self.remember_recall_exit {
                    self.settings.confirm[7] = false;
                    self.remember_recall_exit = false;
                    self.store_then(host, client, pool, Completion::SettingsAction(action))?;
                } else if self.screen == Screen::Settings {
                    self.store_then(host, client, pool, Completion::SettingsAction(action))?;
                } else {
                    self.perform(action, now, host, client, pool)?;
                }
            }
        }
        match self.screen {
            Screen::Card(_) => self.sound.bgm(host, client, Some(13))?,
            Screen::Investigation => {
                if self.room.is_none() {
                    let mut room = crate::room::Room::enter(&title.opening.script, &title.library, &title.opening.pages[self.page].scene)?;
                    self.progress.apply(&mut room);
                    self.room = Some(room);
                    self.dirty=true;
                }
                let room=self.room.as_mut().unwrap();
                self.sound.background_voices(host, client, room.background_voices.drain(..), &self.settings)?;
                // Do not replace a scripted voice fade with an immediate stop
                // as LIB 11 walks the effect and voice lanes in sequence.
                if room.page.is_none() && (last_screen != self.screen || self.dirty)
                    && self.sound.primary_voice_attached()
                    && !matches!(room.wait, crate::room::Wait::StopEffect { .. }
                        | crate::room::Wait::StopVoice { .. } | crate::room::Wait::VoicePlaying)
                {
                    self.sound.voice(host, client, None, &self.settings)?;
                }
                for command in room.music_commands.drain(..) {
                    self.sound.room_music(host, client, command)?;
                }
                self.sound.bgm(host,client,room.scene.music)?;
            }
            // OMAKE.MES restarts LIB13(21) on both image menus and on return
            // to MAIN. Sound::bgm keeps the current track across sibling tabs.
            Screen::Bonus | Screen::Gallery | Screen::RecallMenu if last_screen != self.screen => {
                self.sound.bgm(host, client, Some(COLLECTION_TRACK))?;
            }
            Screen::Title if last_screen != self.screen => {
                self.sound.silence_speech(host, client)?;
                self.sound.bgm(host, client, Some(21))?;
            }
            _ => {}
        }
        if matches!(last_screen, Screen::Story | Screen::Recall) && self.screen != last_screen && self.voice_repeat {
            self.sound.voice(host, client, None, &self.settings)?;
            self.voice_repeat = false;
        }
        if !self.message_faces.update(
            self.room.as_ref(), self.screen == Screen::Investigation && !self.message_hidden,
            self.settings.stand_animation, self.new_speech.is_none(), host, client, pool,
        )? {
            self.entered = now;
            return Ok(());
        }
        let cg_ready = self.room_cg.update(self.room.as_ref(), self.screen == Screen::Investigation,
            self.settings.cg_animation, host, client, pool)?;
        self.prepare_room_standing(host, client, pool)?;
        let model = if self.screen == Screen::Recall {
            self.recall_pages.get(self.recall_at)
                .filter(|p| p.scene.cg_load_pc.is_none() || self.settings.cg_animation)
        } else if self.screen == Screen::Story {
            Some(&title.opening.pages[self.page])
        } else if self.screen == Screen::Investigation {
            self.room.as_ref().and_then(|room| room.page.as_ref())
        } else {
            None
        };
        let prefetch = model.filter(|_| self.screen == Screen::Story).and_then(|page| {
            title
                .opening
                .pages
                .iter()
                .skip(self.page + 1)
                .take(8)
                .filter_map(|next| next.scene.portrait.as_deref())
                .find(|name| Some(*name) != page.scene.portrait.as_deref())
        });
        let prefetch = if self.screen == Screen::Investigation && model.is_some() {
            self.room
                .as_ref()
                .and_then(|room| room.voice_standing_bank(self.portrait.active()))
                .filter(|bank| {
                    let tasks = pool.stats();
                    Some(*bank) == model.and_then(|p| p.scene.portrait.as_deref())
                        || tasks.outstanding + 1 < tasks.capacity
                })
        } else {
            prefetch
        };
        if let Some(page) = self.previous_recall_page.and_then(|i| self.recall_pages.get(i)) {
            self.previous_portrait.sync(host, client, pool, Some(&page.scene), None, None, true, None, false)?;
        }
        if self.screen == Screen::Investigation && self.room.as_ref().is_some_and(|room| {
            room.holds_voice_standing(self.portrait.active(), self.io.is_some())
        }) {
            self.portrait.hold_for_voice(host.presentation_time_ms());
        } else if self.screen == Screen::Investigation && model.is_some()
            && let Some(room) = self.room.as_ref()
            && room.voice_track.as_ref().is_some_and(|track| track.transfers_speech())
        {
            self.portrait.sync_voice_standing(
                room, self.settings.stand_animation, self.new_speech.is_none(), host, client, pool,
            )?;
        } else {
            self.portrait.sync(
                host,
                client,
                pool,
                model
                    .map(|p| &p.scene)
                    .or_else(|| self.room.as_ref().filter(|_| self.room_pair_pc.is_some()).map(|room| &room.scene))
                    .or_else(|| (self.screen == Screen::Viewer).then_some(&self.viewer.scene)),
                model,
                (self.screen == Screen::Viewer).then_some(&self.viewer),
                model.is_some_and(|p| p.scene.cg_load_pc.is_some()) || self.settings.stand_animation,
                prefetch,
                self.new_speech.is_none(),
            )?;
        }
        let waiting_for_main = model.is_some_and(|p| p.scene.portrait.as_deref() != self.portrait.active());
        let ready = self.present_room_standing(host, client, pool, skip_cg)?;
        if waiting_for_main || !ready || !cg_ready {
            self.entered = now;
            self.next_skip = now.saturating_add(220 - 2 * u64::from(self.settings.skip_speed));
            return Ok(());
        }
        let mut presenting = false;
        if self.screen == Screen::Recall && self.recall_stills.playing() {
            self.recall_stills.advance(&mut self.sound, host, client, skip_cg)?;
            self.entered = now;
            self.dirty = true;
            presenting = self.recall_stills.playing();
            if !presenting && self.recall_outro {
                self.next_recall_message(host, client, now, skip_cg)?;
            }
        }
        if let Some(ramp) = &mut self.recall_ramp && ramp.to == 255 {
            if ramp.step < ramp.steps {
                let opacity = ramp.advance_at(&mut self.effect_clock, host.presentation_time_ms(), skip_cg);
                self.portrait.set_opacity(host, client, opacity)?;
                self.entered = now;
                presenting = true;
            } else {
                self.recall_ramp = None;
                self.dirty = true;
            }
        }
        if !presenting && self.previous_recall_page.take().is_some() {
            self.previous_portrait.sync(host, client, pool, None, None, None, false, None, false)?;
        }
        if !presenting && let Some(start) = self.new_speech.take() {
            self.sound.speech(
                host,
                client,
                if self.screen == Screen::Recall { &self.recall_pages[self.recall_at] }
                else if self.screen == Screen::Investigation { self.room.as_ref().and_then(|room|room.page.as_ref()).context("missing investigation dialogue")? }
                else { &title.opening.pages[self.page] },
                start,
                &self.settings,
            )?;
            if self.screen == Screen::Investigation && let Some(room) = &mut self.room {
                self.room_history.publish(room)?;
                self.dirty |= room.poll_voice_track(now, live)?;
            }
        }
        self.update_dialogue_voice(host, client, &title.opening.pages)?;

        // The investigation can also change independent room layers.
        self.message_clock.finish_live_tasks(self.dirty || self.portrait.layer_changed || self.screen == Screen::Investigation);
        if self.dirty {
            title.room_maps.sync_highlight(&mut self.room_highlight,
                self.room.as_ref().filter(|_|self.screen==Screen::Investigation),host,client)?;
            let next = ui::draw(self, title)?;
            let mut ops = Vec::new();
            for id in self.drawn.keys().filter(|id| !next.contains_key(id)) {
                ops.push(json!({"op":"remove","id":id}));
            }
            for (id, layer) in &next {
                if self.drawn.get(id) != Some(layer) {
                    ops.push(layer.clone());
                }
            }
            if !ops.is_empty() {
                host.submit_engine(client, 1, &serde_json::to_vec(&json!({"layers":ops}))?)?;
            }
            self.drawn = next;
            self.soot_overlay.retire(host, client)?;
            for (slot, loaded) in self.room_rules.iter_mut().enumerate() {
                let requested = self.room.as_ref().and_then(|room| room.requested_rule(slot));
                if let Some((mask, path)) = loaded
                    && requested.map(|(rule, _)| rule) != Some(*mask) {
                    host.release_image_resource(client, path)?;
                    *loaded = None;
                }
            }
            self.dirty = false;
        }
        Ok(())
    }
    fn input(
        &mut self,
        title: &Title,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
        input: InputFrame,
        now: u64,
    ) -> Result<()> {
        let click = input.buttons_pressed & buttons::MOUSE_LEFT != 0;
        let back = input.buttons_pressed & (buttons::ESCAPE | buttons::MOUSE_RIGHT) != 0;
        let enter = input.buttons_pressed & (buttons::ENTER | buttons::SPACE) != 0;
        let ctrl = input.buttons_down & buttons::CTRL != 0;
        let x = input.pointer_x;
        let y = input.pointer_y;
        if self.system_action.is_some() {
            if self.system_action == Some(SystemAction::EndRecall) && click
                && (650..845).contains(&x) && (390..418).contains(&y) {
                self.remember_recall_exit = !self.remember_recall_exit;
                self.dirty = true;
            } else if back || click && (665..820).contains(&x) && (310..410).contains(&y) {
                self.system_action = None;
                self.remember_recall_exit = false;
                self.dirty = true;
            } else if enter || click && (475..625).contains(&x) && (310..410).contains(&y) {
                self.confirmed_action = self.system_action.take();
            }
            return Ok(());
        }
        match self.screen {
            Screen::Card(_) => {
                if enter || click || ctrl && now >= self.next_skip {
                    self.advance(now);
                }
            }
            Screen::Story => {
                if self.message_press_pending
                    && (back || self.message_hidden || self.forward != Forward::Manual
                        || host.window_focused(client)? == Some(false))
                {
                    self.message_press_pending = false;
                }
                if let Some((start, offset)) = self.drag_window {
                    if input.buttons_down & buttons::MOUSE_LEFT == 0 {
                        self.drag_window = None;
                    } else {
                        self.message_offset = (offset + y - start).clamp(-505, 0);
                        self.dirty = true;
                    }
                    return Ok(());
                }
                let my = y - self.message_offset;
                if !self.settings.window_locked
                    && !self.message_hidden
                    && click
                    && (505..535).contains(&my)
                {
                    self.drag_window = Some((y, self.message_offset));
                    return Ok(());
                }
                if click && ui::hide_message_at(x, my) && !self.message_hidden {
                    self.forward = Forward::Manual;
                    self.message_hidden = true;
                    self.dirty = true;
                    return Ok(());
                }
                if input.buttons_pressed & buttons::MOUSE_RIGHT != 0
                    && !self.message_hidden
                    && self.settings.right_click != 0
                {
                    let b = match self.settings.right_click {
                        1 => ui::Button::Auto,
                        2 => ui::Button::Settings,
                        3 => ui::Button::Read,
                        4 => ui::Button::Load,
                        _ => ui::Button::Save,
                    };
                    if b.enabled(self, title) {
                        self.toolbar(b, title, host, client, pool, now)?;
                    }
                    return Ok(());
                }
                if input.buttons_pressed & buttons::MOUSE_RIGHT != 0
                    || self.message_hidden
                        && (click || enter || input.buttons_pressed & buttons::WHEEL_DOWN != 0)
                {
                    if self.forward == Forward::Manual {
                        self.message_hidden = !self.message_hidden;
                    }
                    self.forward = Forward::Manual;
                    self.dirty = true;
                    return Ok(());
                }
                if self.message_hidden {
                    return Ok(());
                }
                let page = &title.opening.pages[self.page];
                let total = page.text.chars().count();
                let count = self.message_clock.reveal(
                    &self.settings, &page.text, self.visible, now,
                );
                if count > self.visible {
                    self.visible = count;
                    self.dirty = true;
                }
                let hover = ui::button_at(x, my, self.collapsed);
                if hover != self.hover {
                    self.hover = hover;
                    self.dirty = true;
                }
                if click && let Some(button) = hover {
                    if button.enabled(self, title) {
                        self.toolbar(button, title, host, client, pool, now)?;
                    }
                } else if input.buttons_pressed & buttons::WHEEL_UP != 0 {
                    self.log_end = self.log_len();
                    self.menu(Screen::Backlog, now);
                } else if back || input.buttons_pressed & buttons::F2 != 0 {
                    self.menu(Screen::Settings, now);
                } else if input.buttons_pressed & buttons::F6 != 0 {
                    self.menu(Screen::Save, now);
                } else if input.buttons_pressed & buttons::F8 != 0 {
                    self.menu(Screen::Load, now);
                } else if self.forward.cancel_on_input(click || enter) {
                    self.dirty = true;
                } else if self.forward == Forward::Read && !self.is_read(self.page) {
                    self.forward = Forward::Manual;
                    self.dirty = true;
                } else if now >= self.next_skip
                    && (ctrl && (!self.settings.read_only_skip || self.is_read(self.page))
                        || matches!(self.forward, Forward::Read | Forward::All))
                {
                    self.advance(now);
                } else if self.forward == Forward::Auto
                    && self.new_speech.is_none()
                    && self.message_clock.advance(self.entered, now, self.settings.auto_message_ready(
                        &page.text, now.saturating_sub(self.entered), self.visible == total,
                        self.sound.page_voice_busy(host, client, page)?,
                    ))
                {
                    self.advance(now);
                } else {
                    let held = input.buttons_down & buttons::MOUSE_LEFT != 0;
                    self.manual_message_input(total, enter, click, held, now);
                }
            }
            Screen::Backlog => {
                if back || click && x >= 1030 && y >= 666 {
                    self.sound.voice(host, client, None, &self.settings)?;
                    self.back(now);
                } else if input.buttons_pressed & (buttons::WHEEL_UP | buttons::UP) != 0
                    || click && (65..190).contains(&x) && y >= 666
                {
                    self.log_end = self
                        .log_end
                        .saturating_sub(1)
                        .max(ui::LOG_ROWS.min(self.log_len()));
                    self.dirty = true;
                } else if input.buttons_pressed & (buttons::WHEEL_DOWN | buttons::DOWN) != 0
                    || click && (190..330).contains(&x) && y >= 666
                {
                    self.log_end = (self.log_end + 1).min(self.log_len());
                    self.dirty = true;
                } else if click && (65..1205).contains(&x) && (84..654).contains(&y) {
                    let start = self.log_end.saturating_sub(ui::LOG_ROWS);
                    let index = start + ((y - 84) / 114) as usize;
                    if index < self.log_end {
                        if x > 1080 {
                            let action = match self.history.get(index) {
                                Some(&page) => SystemAction::Jump(page),
                                None => SystemAction::JumpRoom(index - self.history.len()),
                            };
                            self.request(action, 8);
                        } else if let Some(path) = self.log_line(title, index).and_then(|(_, _, voice)| voice).map(str::to_owned) {
                            self.sound.voice(host, client, Some(&path), &self.settings)?;
                        }
                    }
                }
            }
            Screen::QuickList => {
                if back || click && x >= 1030 && y >= 666 {
                    self.goto(Screen::Load, now);
                } else if click
                    && (65..1205).contains(&x)
                    && (84..644).contains(&y)
                {
                    self.load_quick(((y - 84) / 56) as usize, now, host, client, pool)?;
                }
            }
            Screen::Music => self.music_input(title, host, client, pool, input, now)?,
            Screen::Bonus => {
                if back {
                    self.goto(Screen::Title, now)
                } else if click && let Some(a) = title.bonus_controls.iter().find(|a| a.hit(x, y)) {
                    if matches!(a.id, 256..=258) {
                        self.open_collection(title, host, client, pool, a.id, now)?;
                    } else if a.id == 259 {
                        self.viewer = Default::default();
                        for (id, page) in title.opening.pages.iter().enumerate() {
                            if (self.is_read(id)
                                || self.history.contains(&id)
                                || self.slots.contains(&Slot::At(id)))
                                && let Some(path) = &page.scene.portrait
                            {
                                self.viewer.mark_seen(path);
                            }
                        }
                        self.goto(Screen::Viewer, now)
                    } else if a.id == 260 && self.progress.byte(3006) != 0 {
                        self.title_notebook = Some(self.progress.notebook());
                        self.notebook = Default::default();
                        self.menu(Screen::Notebook, now);
                    } else if a.id == 261 {
                        self.goto(Screen::Title, now)
                    }
                }
            }
            Screen::RecallMenu => {
                let menu = self.recall_menu.as_mut().context("recall menu unavailable")?;
                let hit = music::focus(&menu.controls, &mut menu.pointer, menu.hover, input, 3);
                if menu.hover != hit { menu.hover = hit; self.dirty = true; }
                let activate = (enter || click).then_some(hit).flatten();
                if back || activate == Some(768) {
                    self.goto(Screen::Bonus, now);
                } else if let Some(tab) = activate.and_then(|id| music::shortcut(self.screen, id)) {
                    self.open_collection(title, host, client, pool, tab, now)?;
                } else if let Some(i) = activate.map(|v| v as usize)
                    && menu.unlocked.get(i) == Some(&true)
                {
                    let path = menu.modules[i].clone();
                    let storage = host.storage(client)?;
                    self.io = Some(pool.spawn(move |cancel| {
                        cancel.check()?;
                        Ok(Completion::RecallPages(crate::dynamic_cg::Segment::load(storage.as_ref(), &path)?))
                    })?);
                }
            }
            Screen::Recall => {
                let skipping = ctrl && !self.settings.read_only_skip || self.forward == Forward::All;
                if self.recall_stills.playing() { return Ok(()); }
                if let Some(ramp) = &mut self.recall_ramp {
                    if ramp.step == ramp.steps {
                        self.recall_ramp = None;
                        self.next_recall_message(host, client, now, skipping)?;
                    } else {
                        let opacity = ramp.advance_at(&mut self.effect_clock, host.presentation_time_ms(), skipping);
                        self.portrait.set_opacity(host, client, opacity)?;
                    }
                    return Ok(());
                }
                let page = &self.recall_pages[self.recall_at];
                let length = page.text.chars().count();
                if self.recall_choice().is_some() {
                    let hit = ui::recall_choice_hit(x, y);
                    self.dirty |= self.choice_hovered != hit;
                    self.choice_hovered = hit;
                    if back {
                        self.request(SystemAction::EndRecall, 7);
                    } else if enter || click && hit {
                        if self.forward == Forward::Auto && !self.settings.continue_auto ||
                            matches!(self.forward, Forward::Read | Forward::All) && !self.settings.continue_skip {
                            self.forward = Forward::Manual;
                        }
                        self.next_recall_message(host, client, now, skipping)?;
                    }
                    return Ok(());
                }
                let hover = ui::button_at(x,y,self.collapsed);
                if hover != self.hover { self.hover = hover; self.dirty=true; }
                if back {
                    self.remember_recall_exit = false;
                    self.request(SystemAction::EndRecall, 7);
                } else if click && let Some(button) = hover {
                    if button.enabled(self, title) {
                        self.toolbar(button, title, host, client, pool, now)?;
                    }
                    self.dirty = true;
                } else if self.forward.cancel_on_input(click || enter) {
                    self.dirty = true;
                } else if (click || enter) && self.visible < length {
                    self.visible = length;
                    self.dirty = true;
                } else if click || enter || skipping && now >= self.next_skip
                    || self.forward == Forward::Auto && self.new_speech.is_none()
                        && self.message_clock.advance(self.entered, now, self.settings.auto_message_ready(
                            &page.text, now.saturating_sub(self.entered), self.visible == length,
                            self.sound.page_voice_busy(host, client, page)?,
                        )) {
                    if self.voice_repeat {
                        self.sound.voice(host, client, None, &self.settings)?;
                        self.voice_repeat = false;
                    }
                    if !skipping && self.settings.cg_animation && self.portrait.active().is_some()
                        && let Some(exit) = self.recall_dismissals.get(&(self.recall_at + 1))
                    {
                        self.recall_ramp = Some(crate::dynamic_cg::OpacityRamp::new(exit.pc, 255, 0, exit.steps));
                        self.visible = 0;
                        self.dirty = true;
                    } else {
                        self.next_recall_message(host, client, now, skipping)?;
                    }
                } else {
                    let count = self.message_clock.reveal(&self.settings, &page.text, self.visible, now);
                    if count > self.visible { self.visible=count;self.dirty=true; }
                }
            }
            Screen::Gallery => {
                use crate::gallery::{BACK, NEXT, PREV, Stage, UNLOCK};
                let g = &mut self.gallery;
                let previous = g.hover;
                g.point([x, y], click, &title.gallery, &title.gallery_controls);
                let activate = (enter || click).then_some(g.hover).flatten();
                if back || activate == Some(BACK) {
                    if g.back(&title.gallery) {
                        self.goto(Screen::Bonus, now);
                    }
                    self.dirty = true;
                } else if matches!(g.stage, Stage::Image { .. }) {
                    self.dirty |= g.browse_image(input.buttons_pressed, &title.gallery);
                } else if g.stage == Stage::Index
                    && let Some(tab) = activate.and_then(|id| music::shortcut(self.screen, id))
                {
                    self.open_collection(title, host, client, pool, tab, now)?;
                } else if activate == Some(UNLOCK) {
                    self.system_action = Some(SystemAction::ReleaseGallery);
                    self.dirty = true;
                } else {
                    let button = if input.buttons_pressed & buttons::WHEEL_UP != 0 {
                        Some(PREV)
                    } else if input.buttons_pressed & buttons::WHEEL_DOWN != 0 {
                        Some(NEXT)
                    } else {
                        activate
                    };
                    if let Some(id) = button {
                        g.select(id, &title.gallery);
                        self.dirty = true;
                    } else if let Some(key) =
                        [buttons::UP, buttons::DOWN, buttons::LEFT, buttons::RIGHT]
                            .into_iter()
                            .find(|key| input.buttons_pressed & key != 0)
                    {
                        g.navigate(key, &title.gallery, &title.gallery_controls);
                    }
                }
                self.dirty |= previous != self.gallery.hover;
            }
            Screen::Viewer => {
                if self.viewer.hidden {
                    if click || back {
                        self.viewer.hidden = false;
                        self.dirty = true;
                    }
                    return Ok(());
                }
                if back {
                    self.goto(Screen::Bonus, now);
                    return Ok(());
                }
                let held = input.buttons_down & buttons::MOUSE_LEFT != 0;
                if self.viewer.pressed_action.is_some() {
                    if held && !click {
                        return Ok(());
                    }
                    self.dirty |= self.viewer.release_action();
                }
                if input.buttons_pressed & (buttons::WHEEL_UP | buttons::WHEEL_DOWN) != 0 {
                    self.viewer.scroll = if input.buttons_pressed & buttons::WHEEL_UP != 0 {
                        self.viewer.scroll.saturating_sub(1)
                    } else {
                        (self.viewer.scroll + 1).min(super::viewer::ACTIONS - 18)
                    };
                    self.dirty = true;
                } else if let Some(a) = title.viewer_controls.iter().find(|a| a.hit(x, y))
                    && (click
                        || held && matches!(a.id, 0x400 | 0x600))
                {
                    let [l, t, w, h] = a.rect;
                    let position = if a.id == 0x400 {
                        (x - 702).clamp(0, 256) as u16
                    } else if a.id == 0x600 {
                        ((y as u32 - t) * 100 / (h - 1)) as u16
                    } else {
                        ((x as u32 - l) * 100 / (w - 1)) as u16
                    };
                    if self.viewer.operate(a.id, position) {
                        self.goto(Screen::Bonus, now)
                    }
                    // Input providers may deliver a complete tap in one frame.
                    if click && !held {
                        self.viewer.release_action();
                    }
                    self.dirty = true;
                }
            }
            Screen::Settings => {
                let pressed = input.buttons_down & buttons::MOUSE_LEFT != 0;
                let areas = if self.sound_tab {
                    &title.sound_controls
                } else {
                    &title.system_controls
                };
                let hit = areas.iter().find(|a| a.hit(x, y));
                if back || click && hit.is_some_and(|a| a.id == 0xf07) {
                    self.store_settings(host, client, pool, self.parent)?;
                } else if let Some(a) = hit
                    && (click || pressed)
                {
                    if a.id >> 8 == 15 && click {
                        match a.id & 255 {
                            0 => self.sound_tab = false,
                            1 => self.sound_tab = true,
                            2 if self.settings_footer_enabled(2) => {
                                self.log_end = self.log_len();
                                self.store_settings(host, client, pool, Screen::Backlog)?;
                            }
                            3 if self.settings_footer_enabled(3) => {
                                self.store_settings(host, client, pool, Screen::Save)?
                            }
                            4 if self.has_save() => {
                                self.store_settings(host, client, pool, Screen::Load)?
                            }
                            5 if self.settings_footer_enabled(5) => {
                                let destination = if self.parent == Screen::Investigation {
                                    self.notebook = Default::default();
                                    Screen::Notebook
                                } else {
                                    Screen::Story
                                };
                                self.store_settings(host, client, pool, destination)?
                            }
                            6 => self.settings.reset_tab(self.sound_tab),
                            8 if self.parent != Screen::Title => {
                                self.request(SystemAction::Title, 6)
                            }
                            9 => self.request(SystemAction::Exit, 4),
                            _ => {}
                        }
                    } else {
                        let [l, _, w, _] = a.rect;
                        let percent = ((x as u32 - l) * 100 / (w - 1)) as u8;
                        self.settings.change(self.sound_tab, a.id, percent, click);
                    }
                    self.dirty = true;
                }
            }
            Screen::Save | Screen::Load => {
                if back {
                    self.back(now);
                } else if let Some(id) = self.confirm {
                    let top = if self.screen == Screen::Save {
                        366
                    } else {
                        292
                    };
                    let row = top..top + 69;
                    if enter || click && (495..600).contains(&x) && row.contains(&y) {
                        self.choose_slot(id, now, host, client, pool)?;
                    } else if click && (680..785).contains(&x) && row.contains(&y) {
                        self.back(now);
                    }
                } else if click {
                    if self.screen == Screen::Load
                        && !self.quick.is_empty()
                        && (860..1050).contains(&x)
                        && y >= 677
                    {
                        self.goto(Screen::QuickList, now);
                    } else if (1067..1119).contains(&x) && y >= 679 {
                        self.back(now);
                    } else if let Some(id) = ui::slot_at(x, y) {
                        self.choose_slot(id, now, host, client, pool)?;
                    }
                }
            }
            Screen::Investigation => self.room_input(title, host, client, pool, input, now)?,
            Screen::Notebook => self.notebook_input(title, host, client, pool, input, now)?,
            Screen::Title => {}
            Screen::ExitPrompt => self.goto(Screen::Title, now),
        }
        Ok(())
    }
    fn manual_message_input(&mut self, total: usize, enter: bool, press: bool, held: bool, now: u64) {
        if self.message_acknowledged(total,enter,press,held) {
            self.advance(now);
        }
    }
    fn message_acknowledged(&mut self, total: usize, enter: bool, press: bool, held: bool) -> bool {
        if self.visible < total {
            if enter || press {
                self.visible = total;
                self.dirty = true;
            }
            return false;
        }
        // The native message wait returns on mouse-up. Revealing unfinished
        // text consumes its click, so that release cannot also start a voice.
        self.message_press_pending |= press;
        enter || (self.message_press_pending && !held)
    }

    fn restore_quick(&mut self, page: usize, now: u64) {
        self.room_history.truncate(0);
        self.room=None;
        self.forward = Forward::Manual;
        self.message(page, now);
        self.new_speech = Some(SpeechStart::Restored);
    }
    fn toolbar(
        &mut self,
        button: ui::Button,
        title: &Title,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
        now: u64,
    ) -> Result<()> {
        use ui::Button;
        self.message_press_pending = false;
        self.dirty = true;
        match button {
            Button::Save => self.menu(Screen::Save, now),
            Button::Load => self.menu(Screen::Load, now),
            Button::Settings => self.menu(Screen::Settings, now),
            Button::QuickSave => self.save_quick(host, client, pool)?,
            Button::QuickLoad => self.load_quick(0, now, host, client, pool)?,
            Button::Voice => {
                self.forward = Forward::Manual;
                self.voice_repeat = !self.voice_repeat;
            }
            Button::Jump => {
                let mut dest = self.page;
                while dest + 1 < MESSAGES && self.is_read(dest) {
                    dest += 1;
                    if title.opening.pages[dest].scene.background
                        != title.opening.pages[self.page].scene.background
                    {
                        break;
                    }
                }
                self.forward = Forward::Manual;
                self.message(dest, now);
            }
            Button::Log => {
                self.log_end = self.log_len();
                self.menu(Screen::Backlog, now);
            }
            Button::Auto | Button::Read | Button::All => {
                if self.voice_repeat {
                    self.sound.voice(host, client, None, &self.settings)?;
                    self.voice_repeat = false;
                }
                let mode = match button {
                    Button::Auto => Forward::Auto,
                    Button::Read => Forward::Read,
                    _ => Forward::All,
                };
                self.forward = if self.forward == mode {
                    Forward::Manual
                } else {
                    mode
                };
                self.next_skip = now.saturating_add(220 - 2 * u64::from(self.settings.skip_speed));
            }
            Button::Fold => self.collapsed = !self.collapsed,
            Button::Notebook => self.open_notebook(now),
        }
        Ok(())
    }
}

#[cfg(test)]
mod message_input_tests {
    use super::{Play, Screen};

    #[test]
    fn cancelling_recall_fast_forward_consumes_the_click_and_keeps_the_current_page() {
        let mut play = Play { screen: Screen::Recall, forward: super::Forward::All, recall_at: 4, ..Play::default() };
        assert!(!play.forward.cancel_on_input(false));
        assert!(play.forward.cancel_on_input(true));
        assert_eq!(play.forward, super::Forward::Manual);
        assert_eq!(play.recall_at, 4);
        assert!(play.new_speech.is_none());
        assert!(!play.forward.cancel_on_input(true));
    }

    #[test]
    fn completed_message_starts_the_next_voice_once_on_mouse_release() {
        let mut play = Play { screen: Screen::Story, page: 82, visible: 5, ..Play::default() };
        play.manual_message_input(5, false, true, true, 100);
        assert_eq!(play.page, 82);
        play.manual_message_input(5, false, false, true, 800);
        assert_eq!(play.page, 82);
        play.manual_message_input(5, false, false, false, 820);
        assert_eq!(play.page, 83);
        play.manual_message_input(5, false, false, false, 836);
        assert_eq!(play.page, 83);
    }

    #[test]
    fn revealing_text_does_not_reuse_its_release_and_taps_can_arrive_in_one_frame() {
        let mut play = Play { screen: Screen::Story, page: 82, ..Play::default() };
        play.manual_message_input(5, false, true, true, 100);
        assert_eq!(play.visible, 5);
        play.manual_message_input(5, false, false, false, 200);
        assert_eq!(play.page, 82);
        play.manual_message_input(5, false, true, false, 300);
        assert_eq!(play.page, 83);
        play.visible = 5;
        play.manual_message_input(5, false, true, true, 350);
        play.goto(Screen::Settings, 360);
        play.goto(Screen::Story, 400);
        play.manual_message_input(5, false, false, false, 415);
        assert_eq!(play.page, 83);
        play.manual_message_input(5, true, false, false, 430);
        assert_eq!(play.page, 84);
    }
}
