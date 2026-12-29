// SPDX-License-Identifier: MPL-2.0
//! Harmonia FHD 0x304E80, 0x304F90 and 0x3091B0. While the title
//! owns input, the scenario stays at its first instruction with no receipt.
use super::panel::art;
use super::*;
use crysirror_core::{
    image_processing::RgbaImage,
    service::{AudioParameters, AudioRequest, EncodedAudio, PcmBus, PreparedAudioChannels},
};
use crysirror_scene::ui::navigation::{GridDirection, grid_neighbor};
use serde_json::Value;

mod focus;
mod intro;
mod lists;
mod manual;
mod options;
mod reveal;
mod system;
pub(super) use system::Destination;

const BASE: u32 = 0x4c55_6000;
const BACK: u64 = buttons::ESCAPE | buttons::MOUSE_RIGHT;
const CONFIRM: u64 = buttons::SPACE | buttons::ENTER;
const MUSIC: u32 = 1;
const EFFECT: u32 = 2;
const SAMPLE: u32 = 27;

#[derive(Clone, Copy)]
#[repr(usize)]
enum Cue {
    Cancel,
    Cursor,
    Enter,
    Invalid,
    Toggle,
    Page,
}

fn cues(banks: &Banks, cx: &DecodeContext) -> Result<Vec<EncodedAudio>> {
    let bank = banks
        .system_effects
        .as_ref()
        .context("missing LUCA system effects")?;
    ["CANCEL", "CURSOR", "ENTER", "INVALID", "TOGGLE", "PAGE"]
        .into_iter()
        .map(|name| {
            let id = bank
                .resolve(name)
                .with_context(|| format!("LUCA SYSSE {name}"))?;
            let reader = bank.open(id, cx)?;
            let bytes =
                crysirror_resource::read_all(&*reader, cx.limits.max_entry_size.min(1 << 20))?;
            cx.check_cancelled()?;
            Ok(EncodedAudio {
                bytes: bytes.into(),
                frame_limit: None,
            })
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(usize)]
enum Item {
    Start,
    Load,
    Chapter,
    Options,
    Extras,
    Manual,
    Exit,
    Gallery,
    Music,
    Back,
    Save,
    Title,
    QuickSave,
    QuickLoad,
}
use Item::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Main,
    Confirm(Destination),
    Extras,
    Chapter,
    Options,
    Speakers,
    Text,
    Music,
    Manual,
}

pub(super) enum Action {
    Wait,
    Slots(slots::Mode),
    Resume,
    Leave(Destination, Box<Machine>),
    Start(u32),
    Gallery,
    Exit,
}

enum Entry {
    Intro,
    Title,
    Story,
}

struct Assets {
    cues: Vec<EncodedAudio>,
    images: Vec<Arc<RgbaImage>>,
    music: Option<AudioRequest>,
    warning: Option<intro::Card>,
}
fn music(id: u32, banks: &Banks, cx: &DecodeContext) -> Result<AudioRequest> {
    let op = Media::Music {
        id,
        fade: 0,
        options: vec![],
    };
    let Sound::Play {
        channel: Some(channel),
        source,
        parameters,
        ..
    } = Sound::prepare(&op, banks, cx)?
    else {
        bail!("LUCA menu music")
    };
    Ok(AudioRequest::Play {
        channel,
        source,
        parameters,
        intro: None,
    })
}
fn theme(clear: bool) -> u32 {
    if clear { 100002 } else { 100006 }
}

impl Assets {
    fn read(banks: &Banks, clear: bool, cx: &DecodeContext) -> Result<Self> {
        let ui = &**banks.stills.get(3).context("missing LUCA title bank")?;
        let images = if clear {
            vec![
                art(ui, "title_bg2", CANVAS, cx)?,
                art(ui, "title_logo2", [888, 266], cx)?,
                art(ui, "title_menu2", [1080, 1100], cx)?,
            ]
        } else {
            vec![
                art(ui, "title_bg", CANVAS, cx)?,
                art(ui, "title_logo", [856, 242], cx)?,
                art(ui, "title_menu", [720, 1100], cx)?,
            ]
        };
        Ok(Self {
            images,
            cues: cues(banks, cx)?,
            music: Some(music(theme(clear), banks, cx)?),
            warning: None,
        })
    }
}

pub(super) struct Menu {
    client: ClientId,
    story: Option<system::Story>,
    clear: bool,
    page: Page,
    index: usize,
    pointer: Option<[i32; 2]>,
    paths: Vec<String>,
    layers: u32,
    assets: Option<Task<Assets>>,
    intro: Option<intro::Intro>,
    reveal: Option<reveal::Reveal>,
    focus: Option<focus::Focus>,
    switching: Option<font::Switch>,
    font_preview: Option<Arc<font::Faces>>,
    saving: Option<Task<crate::save::options::Profile>>,
    settings_error: Option<String>,
    cues: Vec<EncodedAudio>,
    audio: PreparedAudioChannels,
    song: Option<Task<AudioRequest>>,
    track: u32,
    manual: manual::Book,
    reset: Option<bool>,
    speakers: Option<Arc<speakers::Speakers>>,
    alternate_sample: bool,
    entries: lists::Entries,
}

fn inside([x, y]: [i32; 2], [l, t, w, h]: [i32; 4]) -> bool {
    (l..l + w).contains(&x) && (t..t + h).contains(&y)
}
fn put(layers: &mut Vec<Value>, rect: [i32; 4], paint: Value) {
    let i = layers.len() as u32;
    layers.push(json!({"op":"put","layer":{"id":BASE+i,"order":[6,i],"rect":rect,"paint":paint}}));
}
fn image(asset: &str) -> Value {
    json!({"kind":"image","asset":asset})
}
fn text(font: &str, label: &str, size: u16, color: [u8; 4]) -> Value {
    json!({"kind":"text","text":label,"font":font,"size":size,"color":color})
}

impl Menu {
    pub(super) fn open(machine: &Machine, pool: &TaskPool) -> Result<Self> {
        Self::prepare(machine, pool, Entry::Title)
    }

    pub(super) fn boot(machine: &Machine, pool: &TaskPool, intro: bool) -> Result<Self> {
        Self::prepare(
            machine,
            pool,
            if intro { Entry::Intro } else { Entry::Title },
        )
    }

    fn prepare(machine: &Machine, pool: &TaskPool, entry: Entry) -> Result<Self> {
        let story = matches!(entry, Entry::Story);
        let language = machine.language;
        let client = machine.vm.client;
        let clear = machine
            .vm
            .assigned(12013)
            .context("missing LUCA READ_COMPLETE")?
            != 0;
        let banks = machine.banks.clone();
        let assets = pool.spawn(move |cancel| {
            let cx = DecodeContext::new(client).with_cancellation(cancel);
            if story {
                let parts = &**banks.stills.get(5).context("missing LUCA PARTS")?;
                Ok(Assets {
                    images: vec![art(parts, "system_icon", [2640, 528], &cx)?],
                    cues: cues(&banks, &cx)?,
                    music: None,
                    warning: None,
                })
            } else {
                let mut assets = Assets::read(&banks, clear, &cx)?;
                if matches!(entry, Entry::Intro) {
                    assets.warning = Some(intro::Card::read(&banks, language, 0, &cx)?);
                    if clear {
                        let ui = banks.stills.get(3).context("missing LUCA title bank")?;
                        assets.images.push(art(&**ui, "title_bg2up", CANVAS, &cx)?);
                    }
                }
                Ok(assets)
            }
        })?;
        Ok(Self {
            client,
            story: story.then(system::Story::default),
            clear,
            page: Page::Main,
            index: 0,
            pointer: None,
            paths: vec![],
            layers: 0,
            assets: Some(assets),
            intro: None,
            reveal: None,
            focus: None,
            switching: None,
            font_preview: None,
            saving: None,
            settings_error: None,
            cues: vec![],
            audio: PreparedAudioChannels::new(client),
            song: None,
            track: if story { 0 } else { theme(clear) },
            entries: lists::Entries::new(machine)?,
            manual: manual::Book::default(),
            reset: None,
            speakers: machine.banks.speakers.clone(),
            alternate_sample: false,
        })
    }

    pub(super) fn initializing(&self) -> bool {
        self.assets.is_some()
    }
    pub(super) fn loading(&self) -> bool {
        self.initializing()
            || self.intro.is_some()
            || self.reveal.is_some()
            || self.switching.is_some()
            || self.saving.is_some()
            || self.audio.is_pending(SAMPLE)
            || self.audio.is_pending(MUSIC)
            || self.audio.is_pending(self.effect_channel())
            || self.leaving()
            || self.song.is_some()
            || self.manual.pending.is_some()
    }
    pub(super) fn can_restore(&self) -> bool {
        self.page == Page::Main && !self.loading() && self.settings_error.is_none()
    }
    fn items(&self) -> &'static [Item] {
        match self.page {
            Page::Main if self.in_story() => system::BUTTONS,
            Page::Main if self.clear => &[Start, Load, Chapter, Options, Extras, Manual, Exit],
            Page::Main => &[Start, Load, Chapter, Options, Manual, Extras, Exit],
            Page::Extras => &[Gallery, Music, Back],
            _ => &[],
        }
    }
    pub(super) fn diagnostics(&self) -> Value {
        json!({"loading":self.loading(),"clear":self.clear,"page":format!("{:?}",self.page),
            "failure":self.settings_error.as_deref().or_else(||self.story.as_ref().and_then(|s| s.failure.as_deref())),
            "intro":self.intro.as_ref().map(intro::Intro::diagnostics),
            "revealing":self.reveal.is_some(),
            "selected":self.items().get(self.index).filter(|_|self.intro.is_none() && self.reveal.is_none()).map(|item|format!("{item:?}")),
            "index":self.index,"reset":self.reset,"track":self.track,"manual":self.manual.number()})
    }

    // Button sprites are 110 px tall but spaced 96 px apart. Split
    // their transparent margins so adjacent hit regions never intersect.
    fn button(&self, index: usize) -> [i32; 4] {
        let (x, y) = if self.clear { (368, 326) } else { (780, 334) };
        [x, y + 96 * index as i32, 360, 110]
    }
    fn hit(&self, point: [i32; 2]) -> Option<usize> {
        (0..self.items().len()).find(|&i| {
            let [x, y, w, _] = self.button(i);
            inside(point, [x, y, w, 96])
        })
    }
    fn select(&mut self, page: Page, item: Item) {
        self.page = page;
        self.index = self
            .items()
            .iter()
            .position(|&v| v == item)
            .unwrap_or_default();
    }

    pub(super) fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        pool: &TaskPool,
        settings: &mut Settings,
        machine: &Machine,
        window: &mut Window,
    ) -> Result<Action> {
        if let Some(task) = &mut self.switching {
            let faces = match task.poll(host, self.client) {
                Ok(None) => return Ok(Action::Wait),
                Ok(Some(faces)) => faces,
                Err(e) => {
                    self.switching = None;
                    self.font_failure(host, settings, window, e)?;
                    return Ok(Action::Wait);
                }
            };
            self.switching = None;
            self.font_preview = Some(faces);
            self.draw(host, settings)?;
            return Ok(Action::Wait);
        }
        if let Some(task) = &mut self.saving {
            match task.poll_owner() {
                Ok(None) => return Ok(Action::Wait),
                Ok(Some(profile)) => settings.profile = Some(profile),
                Err(err) => {
                    self.settings_error = Some(format!("{err:#}"));
                    self.draw(host, settings)?;
                }
            }
            self.saving = None;
            return Ok(Action::Wait);
        }
        if self.settings_error.is_some() {
            if input.buttons_pressed & (ADVANCE | BACK) != 0 {
                self.settings_error = None;
                self.draw(host, settings)?;
            }
            return Ok(Action::Wait);
        }
        if self.leaving() {
            return self.poll_leave(host, pool, settings);
        }
        if let Some(task) = &mut self.assets {
            if let Some(ready) = task.poll_owner()? {
                self.assets = None;
                for (i, image) in ready.images.into_iter().enumerate() {
                    let handle =
                        host.publish_image_resource(self.client, BASE + i as u32, image)?;
                    self.paths.push(handle.path.relative().to_owned());
                }
                self.cues = ready.cues;
                if let Some(card) = ready.warning {
                    self.intro = Some(intro::Intro::new(
                        host.now_ms(),
                        ready.music.context("missing LUCA title music")?,
                    ));
                    self.show_card(host, machine, pool, card)?;
                    return Ok(Action::Wait);
                }
                if let Some(music) = ready.music {
                    self.audio.begin(host, music)?;
                }
                if self.page == Page::Manual {
                    self.manual.request(1, pool, machine)?;
                } else {
                    self.draw(host, settings)?;
                }
            }
            return Ok(Action::Wait);
        }
        if self.intro.is_some() {
            self.step_intro(host, input, machine, settings, pool)?;
            return Ok(Action::Wait);
        }
        if self.reveal.is_some() && self.step_reveal(host, input, settings)? {
            return Ok(Action::Wait);
        }
        if self.page == Page::Options && self.font_preview.is_none() {
            self.font_preview = window.faces.clone();
        }
        let before = (self.page, self.index);
        let action = match self.input(host, input, pool, settings, machine)? {
            Action::Start(chapter) if self.in_story() => {
                self.confirm(Destination::Chapter(chapter));
                self.draw(host, settings)?;
                Action::Wait
            }
            action => action,
        };
        if self.page == Page::Text
            && self
                .font_preview
                .as_ref()
                .is_some_and(|faces| faces.style != settings.style())
        {
            self.font_preview = window.faces.clone();
            if self
                .font_preview
                .as_ref()
                .is_some_and(|faces| faces.style == settings.style())
            {
                self.draw(host, settings)?;
            } else {
                match font::Switch::begin(host, self.client, pool, settings) {
                    Ok(task) => self.switching = Some(task),
                    Err(e) => self.font_failure(host, settings, window, e)?,
                }
            }
        }
        if before.0 == Page::Options && self.page == Page::Main {
            let replacement = self.font_preview.take().filter(|faces| {
                window
                    .faces
                    .as_ref()
                    .is_none_or(|old| !Arc::ptr_eq(old, faces))
            });
            window.restyle(host, self.client, settings, replacement)?;
            self.save_options(host, settings, pool)?;
        }
        let cue = match action {
            Action::Slots(_) | Action::Gallery => {
                if self.index != before.1 {
                    self.draw(host, settings)?;
                }
                Some(Cue::Enter)
            }
            Action::Start(_) | Action::Exit | Action::Resume | Action::Leave(..) => None,
            Action::Wait if before.0 != self.page => Some(
                if self.page == Page::Main
                    || matches!(before.0, Page::Music | Page::Speakers | Page::Text)
                {
                    Cue::Cancel
                } else {
                    Cue::Enter
                },
            ),
            Action::Wait if before.1 != self.index && input.buttons_pressed & ADVANCE == 0 => {
                Some(Cue::Cursor)
            }
            _ => None,
        };
        if let Some(cue) = cue {
            self.cue(host, cue)?;
        }
        Ok(action)
    }

    fn cue(&mut self, host: &mut dyn HostServices, cue: Cue) -> Result<()> {
        self.audio.begin(
            host,
            AudioRequest::Play {
                source: self.cues[cue as usize].clone(),
                channel: self.effect_channel(),
                intro: None,
                parameters: AudioParameters {
                    bus: PcmBus::Sfx,
                    mix_group: Some(Group::System.name().into()),
                    ..Default::default()
                },
            },
        )?;
        Ok(())
    }

    fn input(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        pool: &TaskPool,
        settings: &mut Settings,
        machine: &Machine,
    ) -> Result<Action> {
        let key = input.buttons_pressed;
        let point = [input.pointer_x, input.pointer_y];
        let moved = self.pointer.replace(point) != Some(point);
        let click = key & buttons::MOUSE_LEFT != 0;
        if self.page == Page::Manual {
            self.book_step(host, settings, pool, machine, key, point)?;
            return Ok(Action::Wait);
        }
        if self.in_story() && matches!(self.page, Page::Main | Page::Confirm(_)) {
            return self.story_input(host, input, pool, settings, machine, moved);
        }
        if matches!(self.page, Page::Options | Page::Speakers | Page::Text) {
            return self.option_step(host, settings, input, moved);
        }
        if self.items().is_empty() {
            return self.list_step(host, settings, pool, machine, input, moved);
        }
        let old = (self.page, self.index);
        if key & BACK != 0 {
            if self.page == Page::Extras {
                self.select(Page::Main, Extras);
            }
        } else if self.page == Page::Main && key & buttons::KEY_H != 0 {
            self.manual.request(1, pool, machine)?;
            self.select(Page::Manual, Manual);
            return Ok(Action::Wait);
        } else if self.page == Page::Main && key & buttons::KEY_L != 0 {
            return Ok(Action::Slots(slots::Mode::Load));
        } else if self.page == Page::Main && key & buttons::F2 != 0 {
            return Ok(Action::Slots(slots::Mode::QuickLoad));
        } else if key & buttons::KEY_C != 0 {
            return Ok(Action::Gallery);
        } else if let Some(dir) = direction(key) {
            self.index =
                grid_neighbor(self.index as i32, self.items().len() as u32, 1, dir)? as usize;
        } else {
            let hit = self.hit(point);
            if (click || moved && key == 0)
                && let Some(index) = hit
            {
                self.index = index;
            }
            if key & CONFIRM != 0 || click && hit.is_some() {
                match self.items()[self.index] {
                    Save | Title | QuickSave | QuickLoad => {
                        bail!("unexpected LUCA story item on title")
                    }
                    Start => return Ok(Action::Start(1)),
                    Load => return Ok(Action::Slots(slots::Mode::Load)),
                    Gallery => return Ok(Action::Gallery),
                    Exit => return Ok(Action::Exit),
                    Extras => self.select(Page::Extras, Gallery),
                    Back => self.select(Page::Main, Extras),
                    Chapter => self.select(Page::Chapter, Chapter),
                    Options => self.select(Page::Options, Options),
                    Music => self.select(Page::Music, Music),
                    Manual => {
                        self.manual.request(1, pool, machine)?;
                        self.select(Page::Manual, Manual);
                        return Ok(Action::Wait);
                    }
                }
            }
        }
        if (self.page, self.index) != old {
            self.draw(host, settings)?;
        } else if let Some(change) = self.focus_change(host.now_ms(), 255)? {
            host.submit_engine(
                self.client,
                1,
                &serde_json::to_vec(&json!({"layers":[change]}))?,
            )?;
        }
        Ok(Action::Wait)
    }

    pub(super) fn poll_audio(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if let Some(job) = &mut self.song
            && let Some(request) = job.poll_owner()?
        {
            self.song = None;
            self.audio.begin(host, request)?;
        }
        if let Some(error) = self.audio.poll(host)?.first() {
            bail!("LUCA menu audio: {:?}", error.error)
        }
        Ok(())
    }
    fn draw(&mut self, host: &mut dyn HostServices, settings: &Settings) -> Result<()> {
        let mut layers = vec![];
        if !self.in_story() {
            put(&mut layers, [0, 0, 1920, 1080], image(&self.paths[0]));
        }
        if self.in_story() && matches!(self.page, Page::Main | Page::Confirm(_)) {
            self.draw_story(&mut layers, settings);
        } else if self.page == Page::Manual {
            self.manual.draw(&mut layers, &settings.config.font);
        } else if matches!(self.page, Page::Options | Page::Speakers | Page::Text) {
            self.draw_options(&mut layers, settings);
        } else if self.items().is_empty() {
            self.draw_list(&mut layers, settings);
        } else {
            let logo = if self.clear {
                [104, 56, 888, 266]
            } else {
                [532, 72, 856, 242]
            };
            put(&mut layers, logo, image(&self.paths[1]));
            for (i, &item) in self.items().iter().enumerate() {
                let columns = if self.clear { 3.0 } else { 2.0 };
                let col = if self.index == i { columns - 1.0 } else { 0.0 };
                let row = item as usize as f32;
                let paint = image(&self.paths[2]);
                let rect = self.button(i);
                put(&mut layers, rect, paint);
                layers.last_mut().unwrap()["layer"]["uv"] = json!([
                    col / columns,
                    row / 10.,
                    (col + 1.) / columns,
                    (row + 1.) / 10.
                ]);
            }
        }
        if let Some(reveal) = &self.reveal {
            reveal.install(&mut layers, &self.paths)?;
        }
        self.put_focus(host.now_ms(), &mut layers)?;
        if self.settings_error.is_some() {
            let label = if self.page == Page::Options {
                match settings.config.language {
                    Language::English => "Font unavailable. Press Enter to continue.",
                    Language::Japanese => "フォントを読み込めません。Enterで続行します。",
                    Language::SimplifiedChinese => "字体加载失败。按回车键继续。",
                }
            } else {
                match settings.config.language {
                    Language::English => "Could not save settings. Press Enter to continue.",
                    Language::Japanese => "設定を保存できませんでした。Enterで続行します。",
                    Language::SimplifiedChinese => "设置未能保存。按回车键继续游戏。",
                }
            };
            put(
                &mut layers,
                [390, 440, 1140, 180],
                json!({"kind":"solid","color":[10,35,60,250]}),
            );
            put(
                &mut layers,
                [452, 502, 1020, 64],
                text(&settings.config.font, label, 35, [255; 4]),
            );
        }
        // A live message occupies order 8. Keep menu work out of captures
        // and below the slot browser (10) while returning to the same line.
        if self.in_story() {
            for layer in &mut layers {
                layer["layer"]["order"][0] = json!(9);
            }
        }
        self.submit_layers(host, layers)
    }
    fn submit_layers(&mut self, host: &mut dyn HostServices, mut layers: Vec<Value>) -> Result<()> {
        let count = layers.len() as u32;
        layers.extend((count..self.layers).map(|i| json!({"op":"remove","id":BASE+i})));
        host.submit_engine(
            self.client,
            1,
            &serde_json::to_vec(&json!({"layers":layers}))?,
        )?;
        self.layers = count;
        Ok(())
    }
    pub(super) fn retirement(&self, layers: &mut Vec<Value>, paths: &mut Vec<String>) {
        if let Some(intro) = &self.intro {
            intro.retire(paths);
        }
        layers.extend((0..self.layers).map(|i| json!({"op":"remove","id":BASE+i})));
        paths.extend(self.paths.iter().cloned());
        self.manual.retire(paths);
    }
    pub(super) fn close(mut self, host: &mut dyn HostServices) -> Result<()> {
        let mut layers = vec![];
        let mut paths = vec![];
        self.retirement(&mut layers, &mut paths);
        let mut result = self.audio.shutdown(host);
        if !layers.is_empty() {
            result = result.and(
                host.submit_engine(
                    self.client,
                    1,
                    &serde_json::to_vec(&json!({"layers":layers}))?,
                )
                .map(|_| ()),
            );
        }
        for path in paths {
            result = result.and(host.release_image_resource(self.client, &path));
        }
        Ok(result?)
    }
}
fn direction(key: u64) -> Option<GridDirection> {
    if key & (buttons::UP | buttons::WHEEL_UP) != 0 {
        Some(GridDirection::Up)
    } else if key & (buttons::DOWN | buttons::WHEEL_DOWN) != 0 {
        Some(GridDirection::Down)
    } else {
        None
    }
}
