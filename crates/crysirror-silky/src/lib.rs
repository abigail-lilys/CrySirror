//! Native controllers for a reviewed Silky MES build. See README.
#![forbid(unsafe_code)]
mod gallery;
pub mod dynamic_cg;
mod mes;
mod motion;
mod play;
mod portrait;
mod room;
mod settings;
mod slots;
mod sound;
mod story;
mod ui;
mod viewer;
use play::{Play, Screen};
mod profile;
mod scenario;
mod voice_events;
pub use profile::{fuyukuru, verify_executable};

use anyhow::{Result, ensure};
use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
    service::{HostServices, InputFrame, buttons},
    state::ClientId,
    vm::{VmAdapter, VmYield},
};
use crysirror_runtime::{AdapterRegistry, model::ClientSpec, runtime::VmFactory};
use crysirror_tasks::{Task, TaskPool};
use profile::{BUTTONS, CANVAS, Title};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    profile: String,
    executable: String,
}

struct Factory;
impl VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        let cfg: Config = serde_json::from_value(spec.config.clone())?;
        if cfg.profile == fuyukuru::PROFILE {
            ensure!(spec.program.is_empty() && fuyukuru::matches_name(&cfg.executable),
                "invalid Silky 1.01 configuration");
            return Ok(Box::new(scenario::Controller::new(client, cfg.executable)?));
        }
        ensure!(
            spec.program.is_empty() && cfg.profile == "kimaten-patch-title",
            "unsupported Silky execution profile"
        );
        ensure!(
            VfsPath::new(Mount::Asset, &cfg.executable)?.relative() == cfg.executable
                && cfg.executable.eq_ignore_ascii_case("kimaten_patch.exe"),
            "invalid Silky title executable"
        );
        Ok(Box::new(TitleController {
            client,
            executable: cfg.executable,
            // One outstanding job each for the portrait, slot I/O and read markers.
            pool: TaskPool::new("silky-title", 1, 3)?,
            pending: None,
            title: None,
            shown: None,
            first_frame: None,
            expressions: motion::Expressions::default(),
            pressed: None,
            notice: false,
            last_selection: None,
            play: Play::default(),
        }))
    }
}
pub fn register(registry: &mut AdapterRegistry) -> Result<()> {
    registry.register("silky", Arc::new(Factory))
}

type Prepared = (Title, play::Library);
struct TitleController {
    play: Play,
    client: ClientId,
    executable: String,
    pool: TaskPool,
    pending: Option<Task<Prepared>>,
    title: Option<Title>,
    shown: Option<[(u32, u32); BUTTONS]>,
    first_frame: Option<u64>,
    expressions: motion::Expressions,
    pressed: Option<usize>,
    notice: bool,
    last_selection: Option<usize>,
}

fn put(id: u32, rect: [u32; 4], paint: Value, uv: Option<[f32; 4]>) -> Value {
    json!({"op":"put","layer":{"id":id,"order":[id,0],"rect":rect,"paint":paint,"uv":uv}})
}

fn released(input: InputFrame, pressed: &mut Option<usize>, hover: Option<usize>) -> Option<usize> {
    if input.buttons_pressed & buttons::MOUSE_LEFT != 0 {
        *pressed = hover;
    }
    if input.buttons_down & buttons::MOUSE_LEFT != 0 {
        None
    } else {
        pressed.take().filter(|id| Some(*id) == hover)
    }
}

impl TitleController {
    fn tick(&mut self, h: &mut dyn HostServices, input: InputFrame) -> Result<VmYield> {
        if self.play.exit {
            return Ok(VmYield::Halted);
        }
        if self.title.is_none() {
            if self.pending.is_none() {
                let storage = h.storage(self.client)?;
                let exe = self.executable.clone();
                self.pending = Some(self.pool.spawn(move |cancel| {
                    cancel.check()?;
                    let title = Title::load(storage.as_ref(), &exe)?;
                    cancel.check()?;
                    Ok((title, play::initial(storage.as_ref())?))
                })?);
            }
            if let Some((title, library)) = self.pending.as_mut().unwrap().try_take()? {
                self.title = Some(title);
                self.play.slots = library.slots;
                self.play.settings = library.settings;
                self.play.sound.music_loops = library.music_loops;
                self.play.quick = library.quick;
                self.play.read = library.read;
                self.play.scenario_reads = library.scenario_reads;
                self.play.progress = library.progress;
                self.pending = None;
            }
            return Ok(VmYield::WaitUntil(h.now_ms().saturating_add(1)));
        }
        let title = self.title.as_ref().unwrap();
        if self.play.screen != Screen::Title {
            let was_story = self.play.screen == Screen::Investigation;
            self.play.tick(title, h, self.client, &self.pool, input)?;
            if was_story && self.play.screen == Screen::Title {
                self.shown = None;
                self.first_frame = None;
                self.pressed = None;
                self.last_selection = None;
                let mut layers = Vec::new();
                self.expressions.retire(&mut layers);
                if self.notice {
                    layers.extend([10, 11].map(|id| json!({"op":"remove","id":id})));
                    self.notice = false;
                }
                if !layers.is_empty() {
                    h.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers":layers}))?)?;
                }
            }
            return Ok(VmYield::WaitUntil(h.now_ms().saturating_add(16)));
        }
        self.play.sound.poll(h, self.client)?;
        self.play.sound.update_gains(h, self.client, &self.play.settings)?;
        self.play.sound.bgm(h, self.client, Some(21))?;
        let hover = title
            .buttons
            .iter()
            .position(|b| b.contains(input.pointer_x, input.pointer_y))
            .filter(|&id| id != 1 && (id != 2 || self.play.has_save()));
        let selected = released(input, &mut self.pressed, hover);
        let now = h.now_ms();
        let elapsed = now.saturating_sub(*self.first_frame.get_or_insert(now));
        let rows = std::array::from_fn(|id| {
            (
                match id {
                    1 => 3,
                    2 if !self.play.has_save() => 3,
                    _ if hover == Some(id) && self.pressed == Some(id) => 2,
                    _ if hover == Some(id) => 1,
                    _ => 0,
                },
                motion::button_y(self.play.settings.effect_time(elapsed), id),
            )
        });
        let mut layers = Vec::new();
        if self.shown.is_none() {
            layers.push(put(
                1,
                [0, 0, CANVAS[0], CANVAS[1]],
                json!({"kind":"image","asset":title.background}),
                None,
            ));
        }
        for (id, button) in title.buttons.iter().enumerate() {
            if self.shown.as_ref().is_none_or(|old| old[id] != rows[id]) {
                let mut rect = button.rect;
                rect[1] = rows[id].1;
                layers.push(put(
                    2 + id as u32,
                    rect,
                    json!({"kind":"image","asset":title.atlas}),
                    Some(button.uv(rows[id].0, title.atlas_size)),
                ));
            }
        }
        self.expressions
            .sample(elapsed, title.face_atlas_size, &mut layers);
        let mut notice = self.notice;
        if let Some(id) = selected {
            self.last_selection = Some(id);
            match id {
                0 => self.play.start(now),
                2 => self.play.menu(Screen::Load, now),
                3 => self.play.menu(Screen::Settings, now),
                4 => self.play.menu(Screen::Bonus, now),
                5 => {
                    self.play.menu(Screen::ExitPrompt, now);
                    self.play.request_exit();
                }
                _ => notice = true,
            }
        } else if input.buttons_pressed & (buttons::ESCAPE | buttons::MOUSE_LEFT) != 0 {
            notice = false;
        }
        if notice != self.notice {
            if notice {
                layers.push(put(
                    10,
                    [230, 590, 820, 48],
                    json!({"kind":"solid","color":[18,18,24,225]}),
                    None,
                ));
                layers.push(put(
                    11,
                    [250, 600, 780, 34],
                    json!({"kind":"text","font":"default","size":22,
                    "text":"CrySirror title preview. This menu action is not implemented."}),
                    None,
                ));
            } else {
                for id in [10, 11] {
                    layers.push(json!({"op":"remove","id":id}));
                }
            }
        }
        if !layers.is_empty() {
            h.submit_engine(
                self.client,
                1,
                &serde_json::to_vec(&json!({"layers":layers}))?,
            )?;
            self.shown = Some(rows);
            self.notice = notice;
        }
        if self.play.screen != Screen::Title {
            self.play
                .tick(title, h, self.client, &self.pool, InputFrame::default())?;
        }
        Ok(VmYield::WaitUntil(now.saturating_add(16)))
    }
}

impl VmAdapter for TitleController {
    fn frame_schedule(&self) -> Option<crysirror_core::vm::FrameSchedule> {
        self.play.frame_schedule()
    }
    fn engine_id(&self) -> &'static str {
        "silky"
    }
    fn snapshot_schema(&self) -> u32 {
        1
    }
    fn preparation_pending(&self) -> bool {
        self.title.is_none()
    }
    fn step(
        &mut self,
        h: &mut dyn HostServices,
        input: InputFrame,
        _budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        self.tick(h, input)
            .map_err(|e| Error::Io(format!("Silky: {e:#}")))
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("Silky title snapshot"))
    }
    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("Silky title restore"))
    }
    fn diagnostics(&self) -> Vec<u8> {
        let room = self.play.room.as_ref().filter(|_| matches!(self.play.screen, Screen::Investigation | Screen::Notebook));
        let recall = self.play.screen == Screen::Recall;
        let page_index = if recall { self.play.recall_at } else { self.play.page };
        let page = if let Some(room) = room { room.page.as_ref() }
            else if recall { self.play.recall_pages.get(page_index) }
            else { self.title.as_ref().and_then(|title| title.opening.pages.get(page_index)) };
        let mut data = json!({"profile":"kimaten-patch-title","phase":if self.title.is_none(){"preparing".into()}else{format!("{:?}",self.play.screen).to_lowercase()},
            "message":if let Some(room)=room {room.page.as_ref().and_then(|_|room.label())}else{Some(page_index as i32)},"message_pc":page.map(|p|p.pc),"room_line_read":room.map(|_|self.play.room_line_read()),
            "room":room.zip(self.title.as_ref()).map(|(r,t)|r.diagnostics(&t.opening.script,&t.library)),
            "recall_opacity_ramp":self.play.recall_ramp,
            "recall_previous_portrait":self.play.previous_portrait.active(),
            "recall_choice":self.play.recall_choice(),
            "recall":recall.then(||page.map(|p|json!({"model":p.scene.portrait,"main":p.scene.pose,"difference":p.scene.face,"load_pc":p.scene.cg_load_pc}))),
            "background":room.map(|r|&r.scene.background).or_else(||page.map(|p|&p.scene.background)),"bgm":self.play.sound.music,"audio_prepared":self.play.sound.prepared,"portrait":self.play.portrait.active(),"visible_chars":self.play.visible,"text_speed":self.play.settings.speed,"read_only_skip":self.play.settings.read_only_skip,
            "slots":self.play.slots.map(|s|format!("{s:?}")),"storage_status":self.play.note,
            "quick_pages":self.play.quick,"history_count":self.play.log_len(),"toolbar_folded":self.play.collapsed,
            "voice_repeat":self.play.voice_repeat,"forward_mode":format!("{:?}",self.play.forward),"message_hidden":self.play.message_hidden,
            "settings":self.play.settings,"settings_tab_sound":self.play.sound_tab,"viewer":if self.play.screen==Screen::Viewer{Some(serde_json::json!({"suit":self.play.viewer.suit,"stance":self.play.viewer.stance,"face":self.play.viewer.face,"blush":self.play.viewer.blush,"action":self.play.viewer.action,"zoom":(self.play.viewer.zoom * 100.).round() as u8,"hidden":self.play.viewer.hidden,"scroll":self.play.viewer.scroll,"unlock":self.play.viewer.unlock}))}else{None},
            "gallery":(self.play.screen==Screen::Gallery).then(||json!({"page":self.play.gallery.page+1,"stage":self.play.gallery.stage,"seen":self.play.gallery.seen.count(0..self.title.as_ref().unwrap().gallery.images.len())})),
            "button_rows":self.shown.map(|s|s.map(|(row,_)|row)),"expression":self.expressions.current,
            "selected":self.last_selection});
        data["progress"] = self.play.progress.diagnostics();
        data["music_mode"] = json!((self.play.screen == Screen::Music).then_some(&self.play.music));
        data["action_skip"] = json!(self.play.action_skip.map(|state| format!("{state:?}")));
        data["notebook"] = json!((self.play.screen == Screen::Notebook).then(|| json!({
            "title": self.play.title_notebook.is_some(),
            "first": self.play.notebook.first, "selected": self.play.notebook.selected,
            "scroll": self.play.notebook.scroll, "hover": self.play.notebook.hover
        })));
        data.to_string().into_bytes()
    }
}
