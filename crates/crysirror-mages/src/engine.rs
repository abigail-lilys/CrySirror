// SPDX-License-Identifier: MPL-2.0
//! The running game: one [`Engine::update`] is one of the scripts' frames, 60 a second.

use crate::{
    animation::Animation,
    config::{self, AUTO_SPEEDS, Config},
    draw::{Canvas, Draw, SCREEN, Texture, black, white},
    files::{Files, Mount, Store},
    input::{Buttons, Control, Input},
    mo6tw::{self, MODES},
    movie::Movies,
    page::{PAGES, Pace, Page, STRIDE, window},
    pictures,
    save::{self, Save, Time},
    scene::Scene,
    sound::{Sounds, channel},
    text::{self, Mode, Token},
    tips::Tip,
    ui::Ui,
    vars::{Vars, *},
    vm::{Location, Machine, field, state},
};
use anyhow::{Context, Result};
use std::{collections::BTreeSet, sync::Arc};

/// What a thread's drawing type puts on the screen.
pub mod component {
    pub const TEXT: i32 = 0;
    pub const MAIN: i32 = 1;
    pub const MASK: i32 = 3;
    pub const ICONS: i32 = 6;
    pub const TITLE: i32 = 7;
    pub const SYSTEM_MENU: i32 = 0xA;
    pub const SYSTEM_MESSAGE: i32 = 0xB;
    pub const RECORDS: i32 = 0xC;
    pub const ALBUM: i32 = 0xD;
    pub const MUSIC: i32 = 0xE;
    pub const MOVIES: i32 = 0x10;
    pub const VOICES: i32 = 0x11;
    pub const BACKLOG: i32 = 2;
}

/// Ends the longest play times that the menus can show.
const LONGEST_PLAY: i32 = 999 * 3600 + 59 * 60 + 59;
const LONGEST_TOTAL: i32 = 99999 * 3600 + 59 * 60 + 59;
const FRAMES_PER_SECOND: u32 = 60;
/// Sounds are recorded louder than voices and music.
const SOUND_GAIN: f32 = 0.3;
/// How long the icon that waits for the reader takes to turn.
const WAIT_ICON_TURN: f32 = 3.2;

// SC3 SaveError values used by InstSaveOld.
const SAVE_FAILED: i32 = 100;
const SAVE_CORRUPTED: i32 = 255;

#[derive(Default)]
enum SaveAccess {
    #[default]
    Unread,
    Mounted,
    Rejected(i32),
}

pub struct Engine {
    pub files: Box<dyn Files>,
    pub store: Box<dyn Store>,
    pub vm: Machine,
    pub vars: Vars,
    pub input: Input,
    pub pages: [Page; PAGES],
    pub modes: [Mode; MODES],
    /// Line-break classes by character.
    pub classes: Vec<u8>,
    pub scene: Scene,
    pub sounds: Sounds,
    pub movies: Movies,
    pub save: Save,
    save_access: SaveAccess,
    pictures_writable: bool,
    pub tips: Vec<Tip>,
    pub config: Config,
    pub ui: Ui,
    pub skip_mode: bool,
    pub auto_mode: bool,
    /// What to draw, from back to front.
    pub components: Vec<i32>,
    /// The host's clock.
    pub now: Time,
    /// The script asked to end the program.
    pub quit: bool,
    /// The script asked to begin again, as if the program had just started.
    pub restart: bool,
    /// What went wrong or was left out, each once.
    pub problems: BTreeSet<String>,
    wait_icon: Animation,
    frames: u32,
    /// The last picture of the story, without menus and text.
    picture: Option<Arc<Vec<Draw>>>,
}

impl Engine {
    /// Starts the first script. `seed` is for the scripts' random numbers.
    pub fn new(files: Box<dyn Files>, store: Box<dyn Store>, seed: u32) -> Result<Self> {
        let mut engine = Self {
            files,
            store,
            vm: Machine::new(seed),
            vars: Vars::default(),
            input: Input::default(),
            pages: std::array::from_fn(|_| Page::new()),
            modes: [Mode::default(); MODES],
            classes: mo6tw::classes(),
            scene: Scene::default(),
            sounds: Sounds::default(),
            movies: Movies::default(),
            save: Save::default(),
            save_access: SaveAccess::default(),
            pictures_writable: false,
            tips: Vec::new(),
            config: Config::default(),
            ui: Ui::default(),
            skip_mode: false,
            auto_mode: false,
            components: Vec::new(),
            now: [2000, 1, 1, 0, 0, 0, 6],
            quit: false,
            restart: false,
            problems: BTreeSet::new(),
            wait_icon: Animation::endless(WAIT_ICON_TURN),
            frames: 0,
            picture: None,
        };
        engine.load_config();
        engine.boot()?;
        Ok(engine)
    }

    fn boot(&mut self) -> Result<()> {
        self.load_script(0, 0).context("the first script")?;
        self.vars[SW_TITLE] = 1;
        let start = self.vm.script(0)?.label(0)?;
        let thread = self.vm.create(0, 0, start)?;
        let thread = self.vm.threads[thread].as_mut().context("first thread")?;
        thread[field::FLAGS] |= state::DISPLAY;
        Ok(())
    }

    /// Begins with the first script again. Saves, options and what was read stay.
    fn begin_again(&mut self) -> Result<()> {
        self.restart = false;
        let seen = std::mem::take(&mut self.vm.seen);
        self.vm = Machine::new(self.vm.random() as u32);
        self.vm.seen = seen;
        self.vars = Vars::default();
        self.pages = std::array::from_fn(|_| Page::new());
        self.modes = [Mode::default(); MODES];
        self.classes = mo6tw::classes();
        self.scene = Scene::default();
        for channel in 0..channel::COUNT {
            self.sounds.stop(channel, 0.0);
        }
        for player in 0..self.movies.players.len() {
            self.movies.stop(player);
        }
        self.tips.clear();
        self.ui = Ui::default();
        (self.skip_mode, self.auto_mode) = (false, false);
        self.components.clear();
        self.picture = None;
        self.boot()
    }

    pub fn note(&mut self, problem: impl Into<String>) {
        self.problems.insert(problem.into());
    }

    fn load_config(&mut self) {
        let config = self.store.load(config::FILE).and_then(|data| {
            data.map(|data| Ok(serde_json::from_slice(&data)?))
                .transpose()
        });
        match config {
            Ok(config) => self.config = config.unwrap_or_else(Config::default).checked(),
            Err(error) => self.note(format!("{}: {error:#}", config::FILE)),
        }
    }

    pub fn write_config(&mut self) {
        let result = serde_json::to_vec_pretty(&self.config)
            .map_err(Into::into)
            .and_then(|data| self.store.save(config::FILE, &data));
        if let Err(error) = result {
            self.note(format!("{}: {error:#}", config::FILE));
        }
    }

    /// Mount the native file after parsing it in isolation. A failed read
    /// protects both files until an explicit mount succeeds.
    pub fn read_saves(&mut self) {
        self.mount_saves(true);
    }

    pub(crate) fn mount_saves(&mut self, install: bool) {
        let mut save = match self.store.load(save::FILE) {
            Ok(Some(bytes)) => match Save::read(&bytes) {
                Ok(save) => save,
                Err(error) => {
                    self.reject_save(SAVE_CORRUPTED, error);
                    return;
                }
            },
            Ok(None) => {
                self.vars[SW_SAVEERRORCODE] = 0;
                if install {
                    self.save_access = SaveAccess::Unread;
                }
                return;
            }
            Err(error) => {
                self.reject_save(SAVE_FAILED, error);
                return;
            }
        };
        self.vars[SW_SAVEERRORCODE] = 0;
        if !install {
            return;
        }
        self.pictures_writable = match self
            .store
            .load(pictures::FILE)
            .and_then(|data| save.read_pictures(&data.unwrap_or_default()))
        {
            Ok(()) => true,
            Err(error) => {
                self.note(format!("{}: {error:#}", pictures::FILE));
                false
            }
        };
        self.save = save;
        self.save_access = SaveAccess::Mounted;
        self.ui.files.stale = true;
    }

    fn reject_save(&mut self, code: i32, error: anyhow::Error) {
        self.save_access = SaveAccess::Rejected(code);
        self.vars[SW_SAVEERRORCODE] = code;
        self.note(format!("{}: {error:#}", save::FILE));
    }

    pub(crate) fn load_system_save(&mut self) -> Result<()> {
        if let SaveAccess::Rejected(code) = self.save_access {
            self.vars[SW_SAVEERRORCODE] = code;
            return Ok(());
        }
        self.save.load_system(&mut self.vars)?;
        self.vars[SW_SAVEERRORCODE] = 0;
        self.ui.tips.stale = true;
        Ok(())
    }

    pub fn write_saves(&mut self) {
        match self.save_access {
            SaveAccess::Unread => {
                // A save can precede the first mount on a new installation.
                match self.store.load(save::FILE) {
                    Ok(None) => {
                        self.pictures_writable =
                            matches!(self.store.load(pictures::FILE), Ok(None));
                        if !self.pictures_writable {
                            self.note("preserving unmounted pictures.bin");
                        }
                    }
                    Ok(Some(_)) => {
                        self.reject_save(
                            SAVE_FAILED,
                            anyhow::anyhow!("mount existing save before writing"),
                        );
                        return;
                    }
                    Err(error) => {
                        self.reject_save(SAVE_FAILED, error);
                        return;
                    }
                }
            }
            SaveAccess::Rejected(code) => {
                self.vars[SW_SAVEERRORCODE] = code;
                return;
            }
            SaveAccess::Mounted => {}
        }
        if let Err(error) = self.store.save(save::FILE, &self.save.write()) {
            self.vars[SW_SAVEERRORCODE] = SAVE_FAILED;
            self.note(format!("{}: {error:#}", save::FILE));
            return;
        }
        self.save_access = SaveAccess::Mounted;
        self.vars[SW_SAVEERRORCODE] = 0;
        if self.pictures_writable
            && let Err(error) = self.store.save(pictures::FILE, &self.save.write_pictures())
        {
            self.note(format!("{}: {error:#}", pictures::FILE));
        }
    }

    /// Keeps the story as it is now for the next save.
    pub fn keep_state(&mut self) {
        if let Some(entry) = save::Entry::capture(&self.vars, &self.vm) {
            self.save.working = Some(entry);
        }
    }

    /// The working state as a quick save, if the game may save now.
    pub fn quick_save(&mut self) {
        if self.save.store_quick(self.now) {
            self.ui.icons.show_save_for(2.4);
        }
    }

    pub fn tokens(&self, at: Location) -> Result<Vec<Token>> {
        text::tokens(self.vm.at(at)?, at.address)
    }

    /// A string of a text table, for menus; empty if it is not there.
    pub fn words(&mut self, table: usize, index: usize) -> Vec<Token> {
        let words = self
            .vm
            .table_string(table, index)
            .and_then(|string| self.tokens(string));
        words.unwrap_or_else(|error| {
            self.note(format!("text {index} of table {table}: {error:#}"));
            Vec::new()
        })
    }

    /// The same for a string whose place is known.
    pub fn words_at(&mut self, at: Location) -> Vec<Token> {
        self.tokens(at).unwrap_or_else(|error| {
            self.note(format!("text: {error:#}"));
            Vec::new()
        })
    }

    pub fn gain(&self, channel: usize) -> f32 {
        let percent = |word: usize| self.vars[word].clamp(0, 100) as f32 / 100.0;
        match channel {
            channel::SOUND..channel::VOICE => {
                self.config.sound * percent(SW_SEVOL + channel) * SOUND_GAIN
            }
            channel::VOICE..channel::BACKLOG => {
                let page = channel - channel::VOICE;
                let character = self.pages.get(page).map_or(0, |page| page.character);
                self.voice_gain(character)
            }
            channel::BACKLOG => self.voice_gain(self.ui.backlog.speaker),
            _ => self.config.music * percent(SW_BGMVOL),
        }
    }

    fn voice_gain(&self, character: i32) -> f32 {
        let mapped = usize::try_from(character)
            .ok()
            .and_then(|character| self.vars.work.get(SW_CHARACTERIDMAPPING + character));
        let muted = mapped
            .and_then(|mapped| self.config.muted.get(usize::try_from(*mapped).ok()?))
            .is_some_and(|muted| *muted);
        if muted { 0.0 } else { self.config.voice }
    }

    /// Whether the story runs and no menu is over it.
    pub fn playing(&self) -> bool {
        self.vars[SW_GAMESTATE] & 5 == 1
    }

    /// Works out whether text is skipped; an instruction asks again for each new line.
    pub fn check_skip(&mut self) {
        let (mut skip, mut skip_all) = (false, false);
        if self.vars[SW_SYSMESALPHA] != 255 {
            (self.skip_mode, self.auto_mode) = (false, false);
        }
        if self.playing() && !self.vars.flag(SF_UIHIDDEN) {
            skip = self.input.control(Control::Next);
            let force = self.input.holds(Control::ForceSkip);
            self.skip_mode ^= self.input.control(Control::SkipMode);
            self.auto_mode ^= self.input.control(Control::AutoMode);
            let allowed = !self.config.skip_read || self.vars.flag(SF_MESREAD);
            skip_all = force || self.skip_mode && allowed;
            skip |= skip_all;
        }
        self.vars.set_flag(SF_MESSKIP, skip);
        self.vars.set_flag(SF_MESALLSKIP, skip_all);
    }

    fn check_hide(&mut self) {
        let blocked = [SF_SYSTEMMENUDISABLE, SF_GAMEPAUSE, SF_SYSMENUDISABLE]
            .iter()
            .any(|flag| self.vars.flag(*flag));
        if !self.playing() || blocked || !self.input.control(Control::Hide) {
            return;
        }
        let shown = self.vars.flag(SF_MESWINDOW0OPENFL) && self.pages[0].opaque();
        let waiting = (0..PAGES).any(|page| self.vars.flag(SF_SHOWWAITICON + page));
        if shown || waiting {
            let hidden = self.vars.flag(SF_UIHIDDEN);
            self.vars.set_flag(SF_UIHIDDEN, !hidden);
        }
    }

    /// Runs one frame and returns what it shows. Sound and movie requests are left in
    /// [`Engine::sounds`] and [`Engine::movies`].
    pub fn update(&mut self, buttons: Buttons) -> Result<Canvas> {
        self.input.update(buttons);
        self.frames += 1;
        if self.frames.is_multiple_of(FRAMES_PER_SECOND) {
            for (word, most) in [
                (SW_PLAYTIME, LONGEST_PLAY),
                (SW_TOTALPLAYTIME, LONGEST_TOTAL),
            ] {
                self.vars[word] = self.vars[word].saturating_add(1).min(most);
            }
        }
        self.check_hide();
        self.check_skip();
        let mut ui = std::mem::take(&mut self.ui);
        ui.update(self);
        self.ui = ui;
        let running = self.vars[SW_GAMESTATE] & 5 != 0 && !self.vars.flag(SF_GAMEPAUSE);
        if running {
            self.scene.waves.update();
            if self.vars.flag(SF_BGEFF1DISP) {
                self.scene.screen_waves.update();
            }
        }
        self.run_scripts()?;
        if self.restart {
            self.begin_again()?;
        }
        self.update_mouths();
        self.update_pages();
        Ok(self.draw())
    }

    fn update_mouths(&mut self) {
        self.scene.mouths.skipping = self.vars.flag(SF_MESALLSKIP);
        for voice in 0..PAGES {
            let voiced = self.pages[voice].voice.is_some();
            self.scene.mouths.voices[voice] = (voiced, self.sounds.mouth(voice));
        }
        let vm = &mut self.vm;
        self.scene
            .mouths
            .update(|limit| limit.wrapping_mul(vm.random()) >> 15);
    }

    fn update_pages(&mut self) {
        if !self.vars.flag(SF_UIHIDDEN) && self.vars[SW_GAMESTATE] & 4 == 0 {
            let skip = self.vars.flag(SF_MESALLSKIP);
            let dialogue = self.sounds.playing[channel::VOICE].filter(|_| self.config.sync_voice);
            for page in &mut self.pages {
                let voice = dialogue.filter(|sound| page.voice == Some(sound.id as i32));
                let pace = Pace {
                    letters: self.config.letters(),
                    auto_letters: AUTO_SPEEDS[self.config.auto_speed],
                    auto: self.auto_mode,
                    voice: voice.and_then(|_| self.sounds.voice_left()),
                    hold_voice: voice.is_some_and(|sound| sound.pending || sound.paused),
                };
                page.update(pace, skip);
            }
        }
        self.wait_icon.update();
        for (id, page) in self.pages.iter().enumerate() {
            self.vars[SW_MESWINDOW0ALPHA + id] = (page.fade.smooth() * 256.0) as i32;
        }
    }

    fn draw(&mut self) -> Canvas {
        let mut canvas = Canvas::default();
        for kind in std::mem::take(&mut self.components) {
            match kind {
                component::TEXT => {
                    self.draw_pages(&mut canvas);
                    self.ui.choice.draw(&mut canvas);
                }
                component::MAIN => self.draw_main(&mut canvas),
                component::MASK => {
                    let opacity = self.vars[SW_RESTARTMASK] as f32 / 256.0;
                    canvas.fill(SCREEN, black(opacity.clamp(0.0, 1.0)));
                }
                kind => self.ui.draw(self, kind, &mut canvas),
            }
        }
        canvas
    }

    fn draw_pages(&self, canvas: &mut Canvas) {
        if self.vars.flag(SF_UIHIDDEN) || self.vars.flag(SF_SELECTMODE) {
            return;
        }
        for (id, page) in self.pages.iter().enumerate().rev() {
            let mode = usize::try_from(self.vars[SW_MESMODE0 + STRIDE * id]).unwrap_or(0);
            let mode = self.modes.get(mode).copied().unwrap_or_default();
            page.draw(canvas, id, &self.vars, &mode, self.wait_icon.progress);
        }
        if !self.vars.flag(SF_MOVIEPLAY) {
            self.ui.notice.draw(canvas);
        }
    }

    fn draw_main(&mut self, canvas: &mut Canvas) {
        self.scene.draw(canvas, &mut self.vars);
        if self.vars.flag(SF_SAVECAPTURE) {
            self.vars.set_flag(SF_SAVECAPTURE, false);
            self.save.picture = canvas.capture();
        }
        self.picture = canvas.capture();
        self.ui.date.draw(canvas);
        let opacity = (self.vars[SW_MOVIEALPHA] as f32 / 256.0).clamp(0.0, 1.0);
        for (player, movie) in self.movies.players.iter().enumerate() {
            if movie.id.is_some() {
                canvas.fill(SCREEN, black(opacity));
                canvas.picture(Texture::Movie(player), SCREEN, SCREEN, white(opacity));
            }
        }
    }

    /// The last picture of the story, which a script can put into a background.
    pub fn last_picture(&self) -> Option<Arc<Vec<Draw>>> {
        self.picture.clone()
    }

    /// Whether a page's window has one of the bits of [`window`].
    pub fn window_has(&self, page: usize, bit: i32) -> bool {
        self.vars[SW_MESWIN0TYPE + STRIDE * page] & bit != 0
    }

    /// Adds a page's line to the backlog.
    pub fn log_page(&mut self, page: usize) {
        if self.window_has(page, window::NO_BACKLOG) || self.vars.flag(SF_REVADDDISABLE) {
            return;
        }
        let Page {
            source,
            voice,
            character,
            ..
        } = self.pages[page];
        if let Some(source) = source {
            self.log_line(source, voice, character);
        }
    }

    pub fn log_line(&mut self, source: Location, voice: Option<i32>, character: i32) {
        let words = self.words_at(source);
        let setting = self.setting(text::Kind::Backlog, mo6tw::MODE_BACKLOG);
        let mut text = text::Text::default();
        if let Err(error) = setting.set(&words, &mut text) {
            self.note(format!("backlog: {error:#}"));
            return;
        }
        self.ui.backlog.add(text, voice, character);
    }

    pub fn setting(&self, kind: text::Kind, mode: usize) -> text::Setting<'_> {
        text::Setting {
            kind,
            mode: self.modes.get(mode).copied().unwrap_or_default(),
            classes: &self.classes,
            special_colors: [0, 1, 2].map(|index| self.vars[SW_SYSMESCOL1 + index]),
            color: 0,
        }
    }

    /// Marks the line on a page as read.
    pub fn mark_read(&mut self, page: usize) {
        let [script, line] = [SW_SCRIPTID, SW_LINEID].map(|word| self.vars[word + 2 * page]);
        self.save.set_line_read(script, line);
    }

    /// Whether a file can be played; a missing one must not end the story.
    pub fn has(&mut self, mount: Mount, id: i32) -> bool {
        let there = u32::try_from(id).is_ok_and(|id| self.files.exists(mount, id));
        if !there {
            self.note(format!("{mount:?} file {id} is missing"));
        }
        there
    }
}
