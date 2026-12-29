// SPDX-License-Identifier: MPL-2.0
mod controls;
mod map;
mod module;
mod save;
mod scenario;
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
    service::{AudioRequest, HostServices, InputFrame, MediaPhase, MediaRequest, buttons},
    state::ClientId,
    vm::{VmAdapter, VmYield},
};
use crysirror_runtime::{model::ClientSpec, runtime::VmFactory};
use crysirror_scene::animation::ScalarTween;
use crysirror_tasks::{Task, TaskPool};
use module::Module;
use scenario::{Action, RIGHT, RightToLeft, Scene, actor_left};
use serde_json::{Value as Json, json};
use std::sync::Arc;
/// Original GDS 1 application and associated scalar SVRAC guest.
#[derive(serde::Deserialize)]
pub struct Config {
    /// Asset-relative GDE file containing CLW scenario resources.
    pub script: String,
    /// Asset-relative copy of the original EGLD1 image from the installation.
    pub codec: String,
}
pub(crate) struct Factory;

struct Boot {
    module: Module,
    codec: Arc<[u8]>,
}
struct Palette {
    tween: ScalarTween,
    fade_music: bool,
    hide_after: bool,
}
struct Picture {
    file: String,
    asset: String,
    size: [u32; 2],
}
type Pixels = ([u32; 2], Vec<u8>);
struct Player {
    client: ClientId,
    pool: TaskPool,
    paths: [VfsPath; 2],
    opening: Option<Task<Boot>>,
    game: Option<Boot>,
    scene: Scene,
    menu: Vec<String>,
    pictures: [Option<Picture>; 7],
    save_job: Option<(save::Transfer, Task<Option<Vec<u8>>>)>,
    voice: Option<Task<crysirror_core::service::PcmAudio>>,
    spoken: usize,
    saved: usize,
    loaded: usize,
    movement: Option<RightToLeft>,
    actor_x: [Option<i32>; 2],
    opacity: i32,
    bg_fade: Option<(ScalarTween, bool)>,
    map_asset: Option<String>,
    map_view: Option<map::View>,
    map_zoom: u8,
    cursor_assets: Vec<String>,
    cache: std::collections::VecDeque<Picture>,
    scroll: Option<[ScalarTween; 2]>,
    palette: Option<Palette>,
    frame_delay: Option<u64>,
    frame_end: Option<u64>,
    pending: Option<(usize, String, Task<Pixels>)>,
    audio: Option<u64>,
    movie: Option<(String, String, bool)>,
    warnings: Vec<String>,
    published: Vec<Json>,
    sequence: u32,
}
impl VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(spec.program.is_empty(), "GDS requires a GDE");
        let config: Config = serde_json::from_value(spec.config.clone()).context("GDS1 config")?;
        Ok(Box::new(Player {
            client,
            pool: TaskPool::new("entis-gds", 1, 2)?,
            paths: [
                VfsPath::new(Mount::Asset, &config.script)?,
                VfsPath::new(Mount::Asset, &config.codec)?,
            ],
            opening: None,
            game: None,
            scene: Scene::default(),
            menu: vec![],
            pictures: Default::default(),
            save_job: None,
            voice: None,
            spoken: 0,
            saved: 0,
            loaded: 0,
            movement: None,
            actor_x: [None; 2],
            opacity: 0,
            bg_fade: None,
            map_asset: None,
            map_view: None,
            map_zoom: 3,
            cursor_assets: Vec::new(),
            cache: Default::default(),
            scroll: None,
            palette: None,
            frame_delay: None,
            frame_end: None,
            pending: None,
            audio: None,
            movie: None,
            warnings: vec![],
            published: vec![],
            sequence: 100,
        }))
    }
}
impl Player {
    fn load(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if let Some(task) = &mut self.opening {
            if let Some(mut boot) = task.try_take()? {
                host.mount_asset_provider(
                    self.client,
                    "__gds",
                    Arc::new(std::mem::take(&mut boot.module.audio)),
                )?;
                for (i, key) in ["IDB_BOOT_CAPTION", "IDB_MAIDEN_PLAY", "IDB_LOG_OUT"]
                    .iter()
                    .enumerate()
                {
                    let bytes = boot
                        .module
                        .menu
                        .remove(*key)
                        .context("missing GDS menu bitmap")?;
                    let upload =
                        host.upload_encoded_image(self.client, 10 + i as u32, "menu.bmp", &bytes)?;
                    self.menu.push(upload.path.relative().to_owned());
                }
                if let Some(data) = boot.module.menu.remove("ID_MAP_BMP") {
                    let map = host.upload_encoded_image(self.client, 13, "map.bmp", &data)?;
                    self.map_asset = Some(map.path.relative().to_owned());
                }
                for i in 1..=60 {
                    if let Some(data) = boot.module.menu.remove(&format!("ID_WTCUR{i:03}_BMP")) {
                        let cursor =
                            host.upload_encoded_image(self.client, 13 + i, "cursor.bmp", &data)?;
                        self.cursor_assets.push(cursor.path.relative().to_owned());
                    }
                }
                self.opening = None;
                self.game = Some(boot);
            }
        } else {
            let storage = host.storage(self.client)?;
            let [script, codec] = self.paths.clone();
            self.opening = Some(self.pool.spawn(move |cancel| {
                let read = |p: &VfsPath, limit| -> Result<Vec<u8>> {
                    cancel.check()?;
                    let source = storage.open_asset(p)?;
                    crysirror_resource::io::read_all_checked(source.as_ref(), limit, &|| {
                        cancel.check()
                    })
                };
                let codec = read(&codec, 2 << 20)?;
                ensure!(
                    crysirror_image::svrac::supported(&codec),
                    "unsupported Egld1.exe codec build"
                );
                let mut module = Module::parse(&read(&script, 64 << 20)?)?;
                let clear = save::path(16)?;
                if storage.exists(&clear) {
                    let source = storage.open_read(&clear)?;
                    let data = crysirror_resource::io::read_all_checked(
                        source.as_ref(),
                        save::LEN as u64,
                        &|| cancel.check(),
                    )?;
                    if data.len() == save::LEN && data[1596..1600] != [0; 4] {
                        let key = module.flags.symbol("VALLUA")?;
                        module
                            .flags
                            .set(key, i32::from_le_bytes(data[1592..1596].try_into()?))?;
                    }
                }
                Ok(Boot {
                    module,
                    codec: codec.into(),
                })
            })?);
        }
        Ok(())
    }
    fn sound(
        &mut self,
        host: &mut dyn HostServices,
        channel: u32,
        file: Option<String>,
        looping: bool,
    ) -> Result<()> {
        use crysirror_core::service::{AudioAsset, AudioParameters};
        if let Some(file) = file {
            let path = VfsPath::new(Mount::Asset, &file)?;
            let req = AudioRequest::PlayAsset {
                channel,
                source: AudioAsset {
                    path,
                    frame_limit: None,
                },
                intro: None,
                parameters: AudioParameters {
                    looping,
                    ..Default::default()
                },
            };
            match host.begin_audio(self.client, req) {
                Ok(id) => self.audio = Some(id),
                Err(e) => self.warn(host, e.to_string())?,
            }
        } else {
            host.submit_audio(
                self.client,
                AudioRequest::Stop {
                    channel,
                    fade_ms: 0.,
                },
            )?;
        }
        Ok(())
    }
    fn warn(&mut self, host: &mut dyn HostServices, s: String) -> Result<()> {
        if self.warnings.len() < 8 && !self.warnings.contains(&s) {
            host.append_log(self.client, &s)?;
            self.warnings.push(s);
        }
        Ok(())
    }
    fn discard(&mut self, host: &mut dyn HostServices, slot: usize) -> Result<()> {
        if let Some(old) = self.pictures[slot].take() {
            // Return to already decoded poses and backgrounds without another
            // guest run. Bound inactive, client-owned RGBA generations by bytes.
            self.cache.push_back(old);
            while self.cache.len() > 10
                || self
                    .cache
                    .iter()
                    .map(|p| p.size[0] as u64 * p.size[1] as u64 * 4)
                    .sum::<u64>()
                    > 12 << 20
            {
                let p = self.cache.pop_front().unwrap();
                host.release_image_resource(self.client, &p.asset)?;
            }
        }
        Ok(())
    }
    fn update(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> Result<VmYield> {
        use crysirror_core::service::AudioPreparePhase;
        if self.game.is_none() {
            self.load(host)?;
            return Ok(VmYield::BudgetExhausted);
        }
        if let Some((_, job)) = &mut self.save_job {
            let result = match job.poll_owner() {
                Ok(None) => return Ok(VmYield::BudgetExhausted),
                v => v,
            };
            let (request, _) = self.save_job.take().unwrap();
            let module = &mut self.game.as_mut().unwrap().module;
            let restored = result.and_then(|value| match value.flatten() {
                Some(data) => {
                    self.scene.restore(module, &data)?;
                    self.loaded += 1;
                    self.scene.queue.push_back(Action::Reset);
                    Ok(())
                }
                None => {
                    self.saved += 1;
                    Ok(())
                }
            });
            request.complete(&mut module.flags, restored.is_ok())?;
            if let Err(e) = restored {
                self.warn(host, format!("CLW save/load: {e:#}"))?;
                self.scene.message = "Save/load failed".into();
                self.scene.waiting = true;
                return Ok(VmYield::WaitForInput);
            }
        }
        if let Some(task) = &mut self.voice {
            match task.poll_owner() {
                Ok(None) => return Ok(VmYield::BudgetExhausted),
                Ok(Some(source)) => {
                    use crysirror_core::service::{AudioParameters, PcmBus};
                    host.submit_audio(
                        self.client,
                        AudioRequest::PlayPcm {
                            channel: 2,
                            source,
                            parameters: AudioParameters {
                                bus: PcmBus::Voice,
                                ..Default::default()
                            },
                        },
                    )?;
                    self.spoken += 1;
                }
                Err(e) => self.warn(host, format!("GDS voice: {e:#}"))?,
            }
            self.voice = None;
            return Ok(VmYield::WaitForInput);
        }
        if let Some(id) = self.audio {
            let status = host.audio_preparation(self.client, id)?;
            if status.phase == AudioPreparePhase::Pending {
                return Ok(VmYield::BudgetExhausted);
            }
            host.release_audio(self.client, id)?;
            self.audio = None;
            if let Some(error) = status.error {
                self.warn(host, error)?;
            }
        }
        if let Some((_, _, task)) = &mut self.pending {
            let Some((size, rgba)) = task.poll_owner()? else {
                return Ok(VmYield::BudgetExhausted);
            };
            let (slot, file, _) = self.pending.take().unwrap();
            let resource =
                crysirror_core::image_processing::RgbaImage::new(self.client, size, rgba.into())?;
            self.sequence = self
                .sequence
                .checked_add(1)
                .context("image generation overflow")?;
            let upload =
                host.publish_image_resource(self.client, self.sequence, Arc::new(resource))?;
            self.discard(host, slot)?;
            self.pictures[slot] = Some(Picture {
                file,
                asset: upload.path.relative().to_owned(),
                size,
            });
        }
        let hit = |mask| input.buttons_pressed & mask != 0;
        let back = hit(buttons::ESCAPE | buttons::MOUSE_RIGHT);
        let click = hit(buttons::MOUSE_LEFT);
        let accept = hit(buttons::ENTER | buttons::SPACE);
        if let Some((name, _, visible)) = &mut self.movie {
            let info = host.media_info(self.client, MOVIE_ID)?;
            if info.phase == MediaPhase::Loading
                || (info.phase == MediaPhase::Playing && !accept && !click && !back)
            {
                *visible = info.published_frames > 0;
                return Ok(VmYield::WaitUntil(host.now_ms().saturating_add(16)));
            }
            let failed = info.phase == MediaPhase::Failed;
            let name = name.clone();
            // Publish the layer removal before retiring the movie surface.
            // The next instruction can park on a slow SVRAC task, during
            // which the host keeps the last submitted layers on screen.
            self.movie = None;
            self.present(host)?;
            host.media_request(self.client, MediaRequest::Remove { id: MOVIE_ID })?;
            if failed {
                self.warn(host, format!("GDS could not decode {name}"))?;
            }
            return Ok(VmYield::BudgetExhausted);
        }
        let now = host.now_ms();
        if let Some((t, music)) = self.bg_fade {
            if !accept && !click && !t.complete(now) {
                self.opacity = t.sample(now) as i32;
                return Ok(VmYield::WaitUntil(now.saturating_add(16)));
            }
            self.opacity = t.end as i32;
            if music {
                self.sound(host, 0, None, false)?;
            }
            self.bg_fade = None;
        }
        if let Some(motion) = self.movement {
            let elapsed = if accept || click {
                RightToLeft::DURATION
            } else {
                now.saturating_sub(motion.started)
            };
            self.actor_x[motion.slot] = Some(motion.left(elapsed));
            if elapsed < RightToLeft::DURATION {
                return Ok(VmYield::WaitUntil(now.saturating_add(16)));
            }
            self.movement = None;
        }
        if let Some(delay) = self.frame_delay.take() {
            self.frame_end = Some(now.saturating_add(delay));
        }
        if let Some(end) = self.frame_end {
            if accept || click || back {
                self.scene.stop_series();
            } else if now < end {
                return Ok(VmYield::WaitUntil(end));
            }
            self.frame_end = None;
        }
        if let Some(palette) = &self.palette {
            let t = &palette.tween;
            if !accept && !click && !t.complete(now) {
                self.scene.brightness = t.sample(now).round() as i32;
                return Ok(VmYield::WaitUntil(now.saturating_add(16)));
            }
            if palette.fade_music {
                // Skipping the visual fade must also end the old voice now.
                host.submit_audio(
                    self.client,
                    AudioRequest::Stop {
                        channel: 0,
                        fade_ms: 0.,
                    },
                )?;
            }
            if palette.hide_after {
                self.scene.hidden = true;
                self.scene.brightness = 0;
            } else {
                self.scene.brightness = t.end as i32;
            }
            self.palette = None;
        }
        if let Some(tween) = self.scroll {
            let now = host.now_ms();
            let skip = accept || click;
            self.scene.offset = tween.map(|t| {
                if skip {
                    t.end as i32
                } else {
                    t.sample(now).round() as i32
                }
            });
            if !skip && !tween[0].complete(now) {
                return Ok(VmYield::WaitUntil(now.saturating_add(16)));
            }
            self.scroll = None;
        }
        if matches!(
            self.scene.modal,
            Some(scenario::Modal::Log | scenario::Modal::Hide)
        ) {
            let s = &mut self.scene;
            let dy = if hit(buttons::UP | buttons::WHEEL_UP) {
                1
            } else if hit(buttons::DOWN | buttons::WHEEL_DOWN) {
                -1
            } else {
                0
            };
            if let Some(page) = &mut s.page {
                *page = page
                    .saturating_add_signed(dy)
                    .min(s.backlog.len().saturating_sub(1));
            } else {
                s.offset[1] = (s.offset[1] - dy as i32 * 5).clamp(0, 100);
            }
            if accept || click || back {
                s.close_view();
            } else {
                return Ok(VmYield::WaitForInput);
            }
            if s.waiting {
                return Ok(VmYield::WaitForInput);
            }
        }
        let menu =
            self.scene.id == 0 && self.scene.modal.is_none() && self.scene.transfer.is_none();
        if let Some(view) = &mut self.map_view {
            let scene = &mut self.scene;
            if view.finish(now) {
                scene.choose(&mut self.game.as_mut().unwrap().module.flags, false)?;
                self.map_view = None;
            } else if view.moving() {
                return Ok(VmYield::WaitUntil(now.saturating_add(16)));
            } else {
                let mut dx = i32::from(hit(buttons::RIGHT)) - i32::from(hit(buttons::LEFT));
                let mut dy = i32::from(hit(buttons::UP | buttons::WHEEL_UP))
                    - i32::from(hit(buttons::DOWN | buttons::WHEEL_DOWN));
                let mouse = view.pointer_step([input.pointer_x, input.pointer_y]);
                if dx == 0 && dy == 0 {
                    [dx, dy] = mouse;
                }
                if accept || click {
                    view.confirm(now)?;
                    return Ok(VmYield::WaitUntil(now.saturating_add(16)));
                }
                if dx == 0 && dy == 0 {
                    return Ok(VmYield::WaitForInput);
                }
                let old = scene.cursor;
                view.navigate(scene, &mut self.map_zoom, dx, dy, now)?;
                if old == scene.cursor {
                    return Ok(VmYield::WaitUntil(now.saturating_add(16)));
                }
                scene.queue.push_back(scene.plate());
            }
        } else if menu || !self.scene.options.is_empty() {
            let count = if menu { 4 } else { self.scene.options.len() };
            let (left, top, width, step) = layout(menu, count);
            let s = &mut self.scene;
            if hit(buttons::DOWN | buttons::RIGHT) {
                s.cursor = (s.cursor + 1) % count;
            }
            if hit(buttons::UP | buttons::LEFT) {
                s.cursor = (s.cursor + count - 1) % count;
            }
            if click {
                if !(left..left + width).contains(&input.pointer_x)
                    || !(top..top + step * count as i32).contains(&input.pointer_y)
                {
                    return Ok(VmYield::WaitForInput);
                }
                s.cursor = ((input.pointer_y - top) / step) as usize;
            }
            if !accept && !click && !back {
                return Ok(VmYield::WaitForInput);
            }
            let m = &mut self.game.as_mut().unwrap().module;
            if menu {
                if back || s.cursor == 3 {
                    return Ok(VmYield::Halted);
                }
                if s.cursor == 2 {
                    s.slots(true, None, false);
                    return Ok(VmYield::WaitForInput);
                }
                let start = [9999, 3000][s.cursor];
                s.start(
                    m,
                    if m.scripts.contains_key(&start) {
                        start
                    } else {
                        s.cursor as i32 + 1
                    },
                )?;
            } else {
                s.choose(&mut m.flags, back)?;
                if let Some(scenario::Modal::Section(page)) = s.modal {
                    if s.options.is_empty() {
                        s.list_sections(m, page);
                    }
                }
                if s.id == 0 && s.transfer.is_none() {
                    return Ok(VmYield::WaitForInput);
                }
                if s.transfer.is_some() {
                    s.waiting = false;
                }
                if s.waiting {
                    return Ok(VmYield::WaitForInput);
                }
            }
        } else if self.scene.waiting {
            if back {
                self.scene.pause_menu(true);
                return Ok(VmYield::WaitForInput);
            }
            if hit(buttons::WHEEL_UP) {
                self.scene.ui_wait = true;
                self.scene.log();
                return Ok(VmYield::WaitForInput);
            }
            if !accept && !click && !hit(buttons::WHEEL_DOWN) {
                return Ok(VmYield::WaitForInput);
            }
            if self.scene.speech.take().is_some() {
                self.sound(host, 2, None, false)?;
            }
            self.scene.message.clear();
            self.scene.waiting = false;
        }
        for _ in 0..budget.min(512) {
            let boot = self.game.as_mut().unwrap();
            boot.module.flags.control_down =
                (input.buttons_down | input.buttons_pressed) & buttons::CTRL != 0;
            self.scene.clock = host.now_ms() as u32;
            let at = (self.scene.id, self.scene.pc);
            let action = self
                .scene
                .step(&mut boot.module)
                .with_context(|| format!("GDS section {} byte {}", at.0, at.1))?;
            match action {
                Action::Notice(message) => self.warn(host, message)?,
                Action::Delay(ms) => {
                    return Ok(VmYield::WaitUntil(now.saturating_add(ms)));
                }
                Action::Sections => {
                    self.scene.list_sections(&boot.module, 0);
                    return Ok(VmYield::WaitForInput);
                }
                Action::Transfer => {
                    let mut request = self.scene.transfer.take().context("missing transfer")?;
                    let storage = host.storage(self.client)?;
                    let path = save::path(request.slot)?;
                    let data = request.data.take();
                    let task = self.pool.spawn(move |cancel| {
                        cancel.check()?;
                        if let Some(data) = data {
                            storage.write_atomic(&path, &data)?;
                            Ok(None)
                        } else {
                            let source = storage.open_read(&path)?;
                            Ok(Some(crysirror_resource::io::read_all_checked(
                                source.as_ref(),
                                save::LEN as u64,
                                &|| cancel.check(),
                            )?))
                        }
                    })?;
                    self.save_job = Some((request, task));
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::Voice(file) => {
                    let codec = boot.codec.clone();
                    let storage = host.storage(self.client)?;
                    let path = VfsPath::new(Mount::Asset, &file)?;
                    self.voice = Some(self.pool.spawn(move |cancel| {
                        let source = storage.open_asset(&path).with_context(|| file)?;
                        let data = crysirror_resource::io::read_all_checked(
                            source.as_ref(),
                            2 << 20,
                            &|| cancel.check(),
                        )?;
                        let (rate, frames) =
                            crysirror_image::svrac::decode_sound(&codec, &data, &|| {
                                cancel.check()
                            })?;
                        Ok(crysirror_core::service::PcmAudio::new(rate, frames)?)
                    })?);
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::ResetVoice => self.sound(host, 2, None, false)?,
                Action::Reset => {
                    for slot in 0..self.pictures.len() {
                        self.discard(host, slot)?;
                    }
                    self.sound(host, 2, None, false)?;
                    self.opacity = 0;
                    self.actor_x = [None; 2];
                }
                Action::Alpha(from, to, ms, music) => {
                    if music {
                        host.submit_audio(
                            self.client,
                            AudioRequest::Stop {
                                channel: 0,
                                fade_ms: ms as f32,
                            },
                        )?;
                    }
                    self.bg_fade = Some((
                        ScalarTween::new(
                            from.clamp(0, 256) as f32,
                            to.clamp(0, 256) as f32,
                            now,
                            ms,
                            Default::default(),
                        )?,
                        music,
                    ));
                    return Ok(VmYield::WaitUntil(now.saturating_add(16)));
                }
                Action::Shift(slot) => {
                    if let Some(pic) = &self.pictures[slot + 1] {
                        let start_x = self.actor_x[slot]
                            .unwrap_or_else(|| actor_left(RIGHT, pic.size[0] as i32));
                        self.actor_x[slot] = Some(start_x);
                        self.movement = Some(RightToLeft {
                            slot,
                            start_x,
                            started: now,
                        });
                        return Ok(VmYield::WaitUntil(now.saturating_add(16)));
                    }
                }
                Action::FadeMusic | Action::Brightness(..) => {
                    // CLW:Fade_M checks CLMidiMusic:IsPlaying before calling
                    // FadePaletteBrightness(0, -256, 1000, 1) or Fade(1).
                    let (from, to, ms, fade_music, hide_after) = match action {
                        Action::Brightness(a, b, ms, music) => (a, b, ms, music, false),
                        _ if host.audio_playing(self.client, 0)? => (0, -256, 1000, true, true),
                        _ => {
                            self.scene.hidden = true;
                            self.scene.brightness = 0;
                            continue;
                        }
                    };
                    if fade_music {
                        host.submit_audio(
                            self.client,
                            AudioRequest::Stop {
                                channel: 0,
                                fade_ms: ms as f32,
                            },
                        )?;
                    }
                    self.scene.brightness = from;
                    self.palette = Some(Palette {
                        tween: ScalarTween::new(
                            from as f32,
                            to as f32,
                            now,
                            ms,
                            Default::default(),
                        )?,
                        fade_music,
                        hide_after,
                    });
                    return Ok(VmYield::WaitUntil(now.saturating_add(16)));
                }
                Action::Continue => {}
                Action::Wait if self.map_view.as_ref().is_some_and(map::View::moving) => {
                    return Ok(VmYield::WaitUntil(now.saturating_add(16)));
                }
                Action::Wait => return Ok(VmYield::WaitForInput),
                Action::Menu => {
                    self.scene = Scene::default();
                    for slot in 0..self.pictures.len() {
                        self.discard(host, slot)?;
                    }
                    for channel in 0..=2 {
                        self.sound(host, channel, None, false)?;
                    }
                    return Ok(VmYield::WaitForInput);
                }
                Action::RemoveActors => {
                    self.discard(host, 1)?;
                    self.discard(host, 2)?;
                }
                Action::Remove(slot) => self.discard(host, slot)?,
                Action::Scroll(target, duration) => {
                    ensure!(
                        self.pictures[3].is_some(),
                        "scroll without attached graphic"
                    );
                    let now = host.now_ms();
                    let tween = |i: usize| {
                        ScalarTween::new(
                            self.scene.offset[i] as f32,
                            target[i] as f32,
                            now,
                            duration,
                            Default::default(),
                        )
                    };
                    self.scroll = Some([tween(0)?, tween(1)?]);
                    return Ok(VmYield::WaitUntil(now.saturating_add(16)));
                }
                Action::Image(_, _) | Action::Frame(_, _) | Action::Chip(..) => {
                    let (slot, mut file) = match action {
                        Action::Chip(file, delay) => {
                            if !host
                                .storage(self.client)?
                                .exists(&VfsPath::new(Mount::Asset, &file)?)
                            {
                                self.scene.queue.retain(|a| !matches!(a, Action::Chip(..)));
                                self.warn(host, format!("missing AnmChip {file}"))?;
                                continue;
                            }
                            self.frame_delay = Some(delay);
                            (5, file)
                        }
                        Action::Frame(file, delay) => {
                            if !host
                                .storage(self.client)?
                                .exists(&VfsPath::new(Mount::Asset, &file)?)
                            {
                                self.scene.stop_series();
                                continue;
                            }
                            self.frame_delay = Some(delay);
                            (0, file)
                        }
                        Action::Image(i, file) => (i, file),
                        _ => unreachable!(),
                    };
                    if slot == 6 && self.map_asset.is_none() {
                        continue;
                    }
                    if slot == 6 && self.map_view.is_none() {
                        self.map_view = Some(map::View::new(
                            &self.scene,
                            self.map_zoom,
                            [input.pointer_x, input.pointer_y],
                        ));
                    }
                    if slot == 0 {
                        self.opacity = 0;
                    }
                    if matches!(slot, 1 | 2) {
                        self.actor_x[slot - 1] = None;
                    }
                    // GetEventGraphic probes the four-digit spelling first.
                    if let Some(stem) = file
                        .strip_prefix("graphics/events/c_")
                        .filter(|s| s.len() == 7)
                    {
                        let alternate = format!("graphics/events/c_0{stem}");
                        if host
                            .storage(self.client)?
                            .exists(&VfsPath::new(Mount::Asset, &alternate)?)
                        {
                            file = alternate;
                        }
                    }
                    if self.pictures[slot].as_ref().is_some_and(|p| p.file == file) {
                        if self.frame_delay.is_some() {
                            return Ok(VmYield::BudgetExhausted);
                        }
                        continue;
                    }
                    if let Some(i) = self.cache.iter().position(|p| p.file == file) {
                        let cached = self.cache.remove(i);
                        self.discard(host, slot)?;
                        self.pictures[slot] = cached;
                        if self.frame_delay.is_some() {
                            return Ok(VmYield::BudgetExhausted);
                        }
                        continue;
                    }
                    let path = VfsPath::new(Mount::Asset, &file)?;
                    let codec = boot.codec.clone();
                    let storage = host.storage(self.client)?;
                    let task = self.pool.spawn(move |cancel| {
                        let source = storage
                            .open_asset(&path)
                            .with_context(|| format!("GDS {}", path.relative()))?;
                        let data = crysirror_resource::io::read_all_checked(
                            source.as_ref(),
                            2 << 20,
                            &|| cancel.check(),
                        )?;
                        if data.starts_with(b"BM") {
                            let bmp = crysirror_image::decode_standard(&data)?;
                            return Ok(([bmp.width, bmp.height], bmp.rgba));
                        }
                        crysirror_image::svrac::decode(&codec, &data, &|| cancel.check())
                            .with_context(|| format!("SVRAC {}", path.relative()))
                    })?;
                    self.pending = Some((slot, file, task));
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::Movie(index) => {
                    let storage = host.storage(self.client)?;
                    let files = movie_paths(index)?;
                    let asset = files
                        .into_iter()
                        .find(|p| {
                            VfsPath::new(Mount::Asset, p).is_ok_and(|path| storage.exists(&path))
                        })
                        .with_context(|| format!("missing CLW movie {index}"))?;
                    let path = host.media_request(
                        self.client,
                        MediaRequest::Play {
                            id: MOVIE_ID,
                            asset: asset.clone(),
                            looping: false,
                            audio: true,
                            gain: 1.,
                        },
                    )?;
                    self.movie = Some((asset, path.relative().to_owned(), false));
                    return Ok(VmYield::WaitUntil(host.now_ms().saturating_add(16)));
                }
                Action::PauseMidi(paused) => {
                    host.submit_audio(
                        self.client,
                        AudioRequest::Pause {
                            channel: 0,
                            paused,
                            fade_ms: 0.,
                        },
                    )?;
                }
                Action::Midi(n) => {
                    self.sound(host, 0, n.map(|i| format!("__gds/{i}.mid")), true)?
                }
                Action::Wav(n, repeat) => {
                    self.sound(host, 1, n.map(|i| format!("wavs/se/se{i:04}.wav")), repeat)?
                }
            }
            if self.audio.is_some() {
                return Ok(VmYield::BudgetExhausted);
            }
        }
        Ok(VmYield::BudgetExhausted)
    }
    fn present(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let s = &self.scene;
        let mut current = Vec::new();
        let mut put = |rect: [i32; 4], mut paint: Json| {
            let i = current.len();
            let uv = paint.as_object_mut().and_then(|p| p.remove("uv"));
            let mut layer = json!({"id":40000+i,"rect":rect,"order":[i,0],"paint":paint});
            if let Some(uv) = uv {
                layer["uv"] = uv;
            }
            current.push(layer);
        };
        let solid = |color: [u8; 4]| json!({"kind":"solid","color":color});
        let image = |asset: &str| json!({"kind":"image","asset":asset});
        let text = |t: &str, size: i32| json!({"kind":"text","font":"default","text":t,"size":size,"color":[245,248,253,255]});
        put([0, 0, 640, 480], solid([6, 12, 21, 255]));
        let menu = s.id == 0 && s.modal.is_none();
        if menu {
            put([0, 0, 640, 40], image(&self.menu[0]));
            put([195, 98, 300, 64], text("luv wave", 48));
        } else {
            if !s.hidden {
                for (i, pic) in self.pictures.iter().enumerate() {
                    if let Some(pic) = pic {
                        let [w, h] = pic.size.map(|v| v as i32);
                        if i == 6 {
                            continue;
                        }
                        if i == 5 {
                            let [x, y] = s.chip.unwrap_or_default();
                            put([x, y, w, h], image(&pic.asset));
                            continue;
                        }
                        if i == 3 {
                            if s.overlay_hidden {
                                continue;
                            }
                            let scroll = |dim: i32, window: i32, pos: i32| {
                                let extra = (dim - window).max(0);
                                extra.saturating_mul(pos.clamp(0, 100)) / 100
                            };
                            let x = scroll(w, 640, s.offset[0]);
                            let y = scroll(h, 480, s.offset[1]);
                            let mut paint = image(&pic.asset);
                            paint["uv"] = json!([
                                x as f32 / w as f32,
                                y as f32 / h as f32,
                                (x + 640).min(w) as f32 / w as f32,
                                (y + 480).min(h) as f32 / h as f32
                            ]);
                            put([0, 0, w.min(640), h.min(480)], paint);

                            continue;
                        }
                        if i == 4 {
                            put([636 - w, 4, w, h], image(&pic.asset));
                            continue;
                        }
                        let (x, y) = match i {
                            0 => (0, 0),
                            1 | 2 => {
                                let position = s.position(i as i32 - 1)?;
                                (
                                    self.actor_x[i - 1].unwrap_or_else(|| actor_left(position, w)),
                                    30,
                                )
                            }
                            _ => (320 - w / 2, 480 - h),
                        };
                        put([x, y, w, h], image(&pic.asset));
                        if i == 0 && self.opacity > 0 {
                            put(
                                [0, 0, 640, 360],
                                solid([0, 0, 0, self.opacity.min(255) as u8]),
                            );
                        }
                    }
                }
            }
            if s.brightness != 0 {
                let gray = if s.brightness > 0 { 255 } else { 0 };
                put(
                    [0, 0, 640, 360],
                    solid([gray, gray, gray, s.brightness.unsigned_abs().min(255) as u8]),
                );
            }
            let message = s.page.and_then(|i| s.backlog.get(i)).unwrap_or(&s.message);
            if !s.text_hidden && !message.is_empty() {
                put(
                    [0, 360, 640, 120],
                    solid([5, 10, 20, if s.gradient { 230 } else { 255 }]),
                );
                let mut msg = String::new();
                let mut col = 0;
                let count = message.chars().count();
                let size = if count > 135 {
                    14
                } else if count > 90 {
                    16
                } else {
                    20
                };
                for c in message.chars() {
                    if col + size > 600 && c != '\n' {
                        msg.push('\n');
                        col = 0;
                    }
                    if c == '\n' {
                        col = 0
                    } else {
                        col += if s.english && c.is_ascii() {
                            size / 2
                        } else {
                            size
                        }
                    }
                    msg.push(c);
                }
                let mut paint = text(&msg, size);
                if let Some([r, g, b]) = s.color {
                    paint["color"] = json!([r, g, b, 255]);
                }
                put([20, 368, 600, 108], paint);
                if s.waiting && s.pause_cursor && !self.cursor_assets.is_empty() {
                    put(
                        [600, 444, 32, 32],
                        image(
                            &self.cursor_assets
                                [(s.pauses.saturating_sub(1)) % self.cursor_assets.len()],
                        ),
                    );
                }
            }
        }
        if let (Some(view), Some(asset)) = (&self.map_view, &self.map_asset) {
            let (frame, fade) = view.frame(asset, host.now_ms())?;
            put([0, 0, 640, 480], solid([0, 0, 0, 255]));
            put(
                map::VIEWPORT,
                json!({"kind":"projected_mesh","frame":frame}),
            );
            if view.show_plate()
                && let Some(plate) = &self.pictures[6]
            {
                put(map::PLATE, image(&plate.asset));
            }
            if fade != 0 {
                put(map::VIEWPORT, solid([0, 0, 0, fade]));
            }
        } else if menu || !s.options.is_empty() {
            let count = if menu { 4 } else { s.options.len() };
            let (x, y, w, h) = layout(menu, count);
            for i in 0..count {
                let top = y + h * i as i32;
                put(
                    [x, top, w, h - 3],
                    solid(if i == s.cursor {
                        [41, 105, 135, 255]
                    } else {
                        [20, 33, 50, 248]
                    }),
                );
                if menu {
                    let (k, width) = if i == 3 { (2, 65) } else { (1, 98) };
                    put([x + 18, top + 14, width, 15], image(&self.menu[k]));
                    put(
                        [x + 150, top + 9, 132, 27],
                        text(["Start 01", "Start 02", "Load", "Exit"][i], 18),
                    );
                } else {
                    let option = &s.options[i].1;
                    let size = (w - 22)
                        .checked_div(option.chars().count() as i32)
                        .unwrap_or(18)
                        .clamp(10, 18)
                        .min(h - 5);
                    put([x + 10, top + 3, w - 20, h - 5], text(option, size));
                }
            }
        }
        if let Some((_, asset, true)) = &self.movie {
            put([0, 0, 640, 480], solid([0, 0, 0, 255]));
            put([0, 60, 640, 360], image(asset));
        }
        if current != self.published {
            let mut ops = Vec::new();
            for i in current.len()..self.published.len() {
                ops.push(json!({"op":"remove","id":40000+i}));
            }
            for (i, layer) in current.iter().enumerate() {
                if self.published.get(i) != Some(layer) {
                    ops.push(json!({"op":"put","layer":layer}));
                }
            }
            host.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers":ops}))?)?;
            self.published = current;
        }
        Ok(())
    }
}
fn layout(menu: bool, count: usize) -> (i32, i32, i32, i32) {
    if menu {
        (178, 210, 284, 46)
    } else {
        let step = (406 / count as i32).min(38);
        (32, (480 - step * count as i32) / 2, 576, step)
    }
}
impl VmAdapter for Player {
    fn engine_id(&self) -> &'static str {
        "entisgds"
    }
    fn snapshot_schema(&self) -> u32 {
        1
    }
    fn preparation_pending(&self) -> bool {
        self.game.is_none()
    }
    fn presentation_pending(&self) -> bool {
        self.pending.is_some()
            || self.audio.is_some()
            || self.voice.is_some()
            || self.save_job.is_some()
    }
    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        let status = self
            .update(host, input, budget)
            .map_err(|e| Error::Io(format!("GDS1: {e:#}")))?;
        if self.game.is_some() && !self.presentation_pending() {
            self.present(host)
                .map_err(|e| Error::Io(format!("GDS1 presentation: {e:#}")))?;
        }
        Ok(status)
    }
    fn diagnostics(&self) -> Vec<u8> {
        let s = &self.scene;
        json!({"section":s.id,"pc":s.pc,"instructions":s.steps,"pauses":s.pauses,"choices":s.options.len(),"cursor":s.cursor,
        "waiting":s.waiting,"glyphs":s.message.chars().count(),"talk":s.talk,"svt":s.voice,"spoken":self.spoken,"saved":self.saved,"loaded":self.loaded,"map":s.map,"map_zoom":s.map.then_some(self.map_zoom),"images":self.pictures.iter().flatten().map(|p|&p.file).collect::<Vec<_>>(),
        "movie":self.movie.as_ref().map(|m|(&m.0,m.2)),"pending":self.presentation_pending(),"warnings":self.warnings,"sections":self.game.as_ref().map(|g|g.module.scripts.len())}).to_string().into_bytes()
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("GDS1 snapshot"))
    }
    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("GDS1 restore"))
    }
}

// PlayMovie uses zero-based groups of three quality variants.
// The host reserves 0..1024 per client. CLW owns one movie at a time.
const MOVIE_ID: u32 = 1;
fn movie_paths(index: i32) -> Result<[String; 3]> {
    let base = [
        "s1", "s2", "s3", "s4", "s5", "s6", "s7", "network", "menu_bg", "inroads", "s8", "s9",
        "xinn_m",
    ]
    .get(index as usize)
    .context("unknown CLW movie index")?;
    Ok(["0", "1", "2"].map(|q| {
        let suffix = match *base {
            "menu_bg" => "1",
            "network" | "inroads" | "xinn_m" if q == "0" => "",
            _ => q,
        };
        format!("streams/{base}{suffix}.avi")
    }))
}
