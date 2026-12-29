// SPDX-License-Identifier: MPL-2.0
mod audio;
mod movies;
use crate::{
    image::Image,
    sprite::{Layer, Paint},
    value::Value,
    vm::{Effect, Vm},
};
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
    service::{EngineQuery, HostServices, InputFrame, buttons},
    state::ClientId,
    vm::{VmAdapter, VmYield},
};
use crysirror_runtime::{AdapterRegistry, model::ClientSpec, runtime::VmFactory};
use crysirror_tasks::{Task, TaskPool};
use serde_json::{Value as Json, json};
use std::sync::Arc;

const PANEL: u32 = 41000;
const BUTTON: u32 = PANEL + 3;
const NAMES: [&str; 5] = ["OK", "Cancel", "Yes", "No", "Retry"];

fn results(style: i64) -> &'static [usize] {
    match style {
        1 => &[0, 1],
        2 => &[2, 3],
        3 => &[2, 3, 1],
        4 => &[4, 1],
        _ => &[0],
    }
}

enum State {
    Open(VfsPath),
    Reading { task: Task<Image> },
    Running(Vm),
}

struct PendingImage {
    return_object: bool,
    owner: Arc<u32>,
    asset: String,
    task: Task<([u32; 2], [i32; 2], crate::frames::Frames)>,
}

struct PendingSkin {
    id: usize,
    root: String,
    task: Task<(crysirror_resource::ArchiveMount, crate::form::Skin)>,
}
enum Thumbnail {
    Drawing(usize, Arc<u32>, crysirror_core::image_processing::ImageJob),
    Encoding(usize, Task<Vec<u8>>),
}
struct Adapter {
    thumbnail: Option<Thumbnail>,
    clock: Option<Box<dyn crysirror_core::service::CivilTimeQuery>>,
    movies: movies::Movies,
    draw: Option<(Arc<u32>, crysirror_core::image_processing::ImageJob)>,
    surfaces: Vec<(std::sync::Weak<str>, String)>,
    audio: audio::Audio,
    pending_skin: Option<PendingSkin>,
    skin_count: u32,
    commit: Option<(usize, Task<Vec<u8>>, u64, i64, i64)>,
    pending_file: Option<(usize, Task<Vec<u8>>)>,
    archives: Vec<(String, String, bool)>,
    pending_image: Option<PendingImage>,
    pool: TaskPool,
    packed: bool,
    published: Vec<Layer>,
    client: ClientId,
    state: State,
    wake: Option<u64>,
    choices: &'static [usize],
}

fn relative(path: &str) -> String {
    let path = path.replace('\\', "/");
    let path = path.strip_prefix("$(CURRENT)/").unwrap_or(&path);
    path.trim_start_matches("./").to_owned()
}

fn resolve_asset(
    storage: &dyn crysirror_core::service::ClientStorage,
    packed: bool,
    archives: &[(String, String, bool)],
    name: &str,
) -> Result<VfsPath> {
    let asset = VfsPath::new(Mount::Asset, name)?;
    if storage.exists(&asset) {
        return Ok(asset);
    }
    for (_, root, enabled) in archives {
        if *enabled {
            let candidate = VfsPath::new(Mount::Asset, &format!("{root}/{name}"))?;
            if storage.exists(&candidate) {
                return Ok(candidate);
            }
        }
    }
    if packed {
        return Ok(VfsPath::new(Mount::Asset, &format!("__entis/{name}"))?);
    }
    Ok(asset)
}

impl Adapter {
    fn advance(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> Result<VmYield> {
        let client = self.client;
        match &mut self.state {
            State::Open(path) => {
                let storage = host.storage(client)?;
                let path = path.clone();
                let task = self.pool.spawn(move |cancel| {
                    cancel.check()?;
                    let source = storage.open_asset(&path)?;
                    let bytes = crysirror_resource::io::read_all_checked(
                        source.as_ref(),
                        64 * 1024 * 1024,
                        &|| cancel.check(),
                    )?;
                    cancel.check()?;
                    Image::parse(&bytes)
                })?;
                self.state = State::Reading { task };
                return Ok(VmYield::WaitForInput);
            }
            State::Reading { task, .. } => {
                let Some(image) = task.try_take()? else {
                    return Ok(VmYield::WaitForInput);
                };
                self.state = State::Running(Vm::new(image)?);
                // Offline preparation polls carry no input or simulation time.
                // Start execution on the first ordinary tick.
                return Ok(VmYield::BudgetExhausted);
            }
            State::Running(_) => {}
        }
        let State::Running(vm) = &mut self.state else {
            unreachable!()
        };
        let now = host.now_ms();
        if let Some(clock) = self.clock.as_mut() {
            use crysirror_core::service::CivilTimeState;
            match clock.poll()? {
                CivilTimeState::Pending => return Ok(VmYield::BudgetExhausted),
                CivilTimeState::Failed(err) => anyhow::bail!("GetLocalTime: {err}"),
                CivilTimeState::Ready(t) => {
                    let value = vm.variables.create(&"Time".into(), 0)?;
                    let Value::Table(id) = value else {
                        anyhow::bail!("invalid Time class")
                    };
                    vm.variables.store_fields(
                        id,
                        "Time",
                        &[
                            ("nYear", t.year),
                            ("nMonth", t.month.into()),
                            ("nDay", t.day.into()),
                            ("nWeek", t.weekday().context("invalid date")?.into()),
                            ("nHour", t.hour.into()),
                            ("nMinute", t.minute.into()),
                            ("nSecond", t.second.into()),
                        ],
                    )?;
                    vm.push(value)?;
                }
            }
            self.clock = None;
        }
        if self.movies.poll(host, client, vm)? {
            return Ok(VmYield::BudgetExhausted);
        }
        if self.choices.is_empty() {
            let pressed = |mask| input.buttons_pressed & mask != 0;
            let deferred = vm.pointer(
                [input.pointer_x, input.pointer_y],
                [pressed(buttons::MOUSE_LEFT), pressed(buttons::MOUSE_RIGHT)],
                [
                    input.buttons_down & buttons::MOUSE_LEFT != 0,
                    input.buttons_down & buttons::MOUSE_RIGHT != 0,
                ],
            )?;
            vm.variables.scene.interact_wheel(
                i32::from(pressed(buttons::RIGHT | buttons::DOWN))
                    - i32::from(pressed(buttons::LEFT | buttons::UP)),
                pressed(buttons::ENTER | buttons::SPACE),
                [input.pointer_x, input.pointer_y],
                pressed(buttons::MOUSE_LEFT) && !deferred,
                i32::from(pressed(buttons::WHEEL_DOWN)) - i32::from(pressed(buttons::WHEEL_UP)),
            )?;
            vm.variables.scene.repeat_input(
                now,
                input.buttons_down & (buttons::ENTER | buttons::SPACE) != 0,
                input.buttons_down & buttons::MOUSE_LEFT != 0,
            )?;
            for (button, device, key) in [
                (buttons::ENTER, 0, 13),
                (buttons::SPACE, 0, 32),
                (buttons::ESCAPE, 0, 27),
                (buttons::LEFT, 0, 37),
                (buttons::UP, 0, 38),
                (buttons::RIGHT, 0, 39),
                (buttons::DOWN, 0, 40),
                (buttons::MOUSE_LEFT, 1, 1),
                (buttons::MOUSE_RIGHT, 1, 2),
                (buttons::MOUSE_MIDDLE, 1, 4),
            ] {
                if input.buttons_down & button == 0 {
                    vm.release(device, key);
                }
                if input.buttons_pressed & button != 0 {
                    vm.press(device, key);
                }
            }
        }
        // LoadImage returns only once the client-scoped decoder has validated
        // the file. Suspend this VM while the shared metadata worker runs.
        // Offline hosts grant a bounded completion deadline. Live hosts
        // poll without waiting, leaving their event loop responsive.
        if let Some(request) = &mut self.pending_skin {
            let Some((mount, skin)) = request.task.poll_owner()? else {
                return Ok(VmYield::BudgetExhausted);
            };
            host.mount_asset_provider(client, &request.root, Arc::new(mount))?;
            vm.skins.insert(request.id, skin);
            vm.push(Value::Int(0))?;
            self.pending_skin = None;
        }
        if let Some((id, task, pos, success, failure)) = &mut self.commit {
            match task.poll_owner() {
                Ok(None) => return Ok(VmYield::BudgetExhausted),
                Ok(Some(bytes)) => {
                    vm.committed(*id, bytes, *pos)?;
                    vm.push(Value::Int(*success))?;
                }
                Err(e) => {
                    host.append_log(client, &format!("File write: {e}"))?;
                    vm.push(Value::Int(*failure))?;
                }
            }
            self.commit = None;
        }
        if let Some((id, task)) = &mut self.pending_file {
            match task.poll_owner() {
                Ok(None) => return Ok(VmYield::BudgetExhausted),
                Ok(Some(data)) => vm.complete_open(*id, Some(data))?,
                Err(e) => {
                    host.append_log(client, &format!("File.Open: {e}"))?;
                    vm.complete_open(*id, None)?;
                }
            }
            self.pending_file = None;
        }
        if !self.audio.update(host, client, vm)? {
            return Ok(VmYield::BudgetExhausted);
        }
        if let Some((owner, job)) = &mut self.draw {
            use crysirror_core::image_processing::ImageProcessState;
            match job.poll()? {
                ImageProcessState::Pending => return Ok(VmYield::BudgetExhausted),
                ImageProcessState::Failed(err) => {
                    host.append_log(client, &err)?;
                    vm.push(Value::Int(1))?;
                }
                ImageProcessState::Ready(result) => {
                    let file = host.publish_image_resource(client, **owner, result)?;
                    let path: Arc<str> = file.path.relative().into();
                    self.surfaces
                        .push((Arc::downgrade(&path), path.to_string()));
                    vm.variables.scene.drawn(**owner, path)?;
                    vm.push(Value::Int(0))?;
                }
            }
            self.draw = None;
        }
        for i in (0..self.surfaces.len()).rev() {
            if self.surfaces[i].0.strong_count() == 0 {
                host.release_image_resource(client, &self.surfaces[i].1)?;
                self.surfaces.swap_remove(i);
            }
        }
        if let Some(req) = &mut self.pending_image {
            match req.task.poll_owner() {
                Ok(None) => return Ok(VmYield::BudgetExhausted),
                Ok(Some((size, origin, frames))) => {
                    vm.variables
                        .scene
                        .loaded(*req.owner, req.asset.as_str().into(), size)?;
                    vm.variables.scene.set_origin(*req.owner, origin)?;
                    vm.variables.scene.set_frames(*req.owner, frames)?;
                    vm.push(if req.return_object {
                        Value::Object(req.owner.clone())
                    } else {
                        Value::Int(0)
                    })?;
                }
                Err(err) => {
                    host.append_log(client, &format!("LoadImage {}: {err}", req.asset))?;
                    vm.push(if req.return_object {
                        Value::Null
                    } else {
                        Value::Int(1)
                    })?;
                }
            }
            self.pending_image = None;
        }
        if let Some(deadline) = self.wake {
            if now < deadline {
                return Ok(VmYield::WaitUntil(deadline));
            }
            self.wake = None;
        }
        if !self.choices.is_empty() {
            let events: Vec<Json> =
                serde_json::from_slice(&host.query_engine(client, EngineQuery::UiEvents)?)?;
            let choice = events
                .iter()
                .find_map(|event| {
                    if event["widget"]["owner"].as_u64() != Some(client.0 as u64) {
                        return None;
                    }
                    if event["kind"] == "cotopha_cancel"
                        && event["widget"]["id"] == PANEL
                        && self.choices.contains(&1)
                    {
                        return Some(1);
                    }
                    if event["kind"] != "activate" {
                        return None;
                    }
                    let index = u32::try_from(event["widget"]["id"].as_u64()?)
                        .ok()?
                        .checked_sub(BUTTON)?;
                    self.choices.get(index as usize).copied()
                })
                .or_else(|| {
                    if input.buttons_pressed & buttons::ESCAPE != 0 && self.choices.contains(&1) {
                        Some(1)
                    } else if input.buttons_pressed & (buttons::ENTER | buttons::SPACE) != 0 {
                        self.choices.first().copied()
                    } else {
                        None
                    }
                });
            let Some(choice) = choice else {
                return Ok(VmYield::WaitForInput);
            };
            host.submit_engine(
                client,
                1,
                &serde_json::to_vec(&json!({"ui":[{"op":"remove","id":PANEL}]}))?,
            )?;
            self.choices = &[];
            vm.push(Value::Int(choice as i64))?;
        }
        if let Some(stage) = &mut self.thumbnail {
            use crysirror_core::image_processing::ImageProcessState;
            match stage {
                Thumbnail::Drawing(id, _source, job) => match job.poll()? {
                    ImageProcessState::Pending => return Ok(VmYield::BudgetExhausted),
                    ImageProcessState::Failed(e) => {
                        host.append_log(client, &e)?;
                        vm.push(Value::Int(1))?;
                    }
                    ImageProcessState::Ready(image) => {
                        let task = self.pool.spawn(move |cancel| {
                            use crysirror_image::bmp_encode::{BmpDepth, encode_bmp};
                            cancel.check()?;
                            let [w, h] = image.size();
                            encode_bmp(w, h, &image.rgba(), BmpDepth::Bgra32)
                        })?;
                        self.thumbnail = Some(Thumbnail::Encoding(*id, task));
                        return Ok(VmYield::BudgetExhausted);
                    }
                },
                Thumbnail::Encoding(id, task) => match task.poll_owner() {
                    Ok(None) => return Ok(VmYield::BudgetExhausted),
                    Err(err) => {
                        host.append_log(client, &format!("SaveThumbnailImage: {err}"))?;
                        vm.push(Value::Int(1))?;
                    }
                    Ok(Some(data)) => {
                        vm.stage_preview(*id, &data)?;
                    }
                },
            }
            self.thumbnail = None;
        }
        for _ in 0..budget {
            let effect = vm.step(now)?;
            let return_object = matches!(effect, Effect::SkinImage(..));
            match effect {
                Effect::Halt => return Ok(VmYield::Halted),
                Effect::Movie(owner, action) => {
                    let path = if let crate::vm::Movie::Open(name) = &action {
                        let storage = host.storage(client)?;
                        let file = resolve_asset(
                            storage.as_ref(),
                            self.packed,
                            &self.archives,
                            &relative(name),
                        )?;
                        storage.exists(&file).then(|| file.relative().to_owned())
                    } else {
                        None
                    };
                    match self.movies.call(host, client, vm, owner, action, path) {
                        Ok(Some(value)) => vm.push(value)?,
                        Ok(None) => return Ok(VmYield::BudgetExhausted),
                        Err(err) => {
                            host.append_log(client, &format!("MovieSprite: {err}"))?;
                            vm.push(Value::Int(1))?;
                        }
                    }
                }
                Effect::Thumbnail(id, owner, mut size) => {
                    let mut layer = vm.variables.scene.surface(*owner, 0)?;
                    let [_, _, w, h] = layer.rect;
                    if size.contains(&0) {
                        size = [w.max(0) as u32, h.max(0) as u32];
                    }
                    if w <= 0
                        || h <= 0
                        || u64::from(size[0]) * u64::from(size[1]) > 4_000_000
                        || size.iter().any(|&v| v > 16384)
                    {
                        vm.push(Value::Int(1))?;
                        continue;
                    }
                    layer.rect = [0, 0, size[0] as i32, size[1] as i32];
                    let layer = render_layer(host, client, 0, &layer)?;
                    let ops = serde_json::to_vec(&json!([{"op":"put","layer":layer}]))?;
                    let job =
                        host.begin_detached_layers_image(client, size, [i32::MAX; 2], &ops)?;
                    self.thumbnail = Some(Thumbnail::Drawing(id, owner, job));
                    return Ok(VmYield::BudgetExhausted);
                }
                Effect::LocalTime => {
                    self.clock = Some(host.begin_civil_time(client)?);
                    return Ok(VmYield::BudgetExhausted);
                }
                Effect::Next => {}
                Effect::Draw(dst, src, param) => {
                    let job = draw_image(
                        host,
                        client,
                        &mut vm.variables.scene,
                        *dst,
                        *src,
                        &param,
                        now,
                    )?;
                    self.draw = Some((dst, job));
                    return Ok(VmYield::BudgetExhausted);
                }
                Effect::Sleep(ms) => {
                    let deadline = now.saturating_add(ms);
                    self.wake = Some(deadline);
                    return Ok(VmYield::WaitUntil(deadline));
                }
                Effect::EnableArchive(id, on) => {
                    let entry = self
                        .archives
                        .iter_mut()
                        .find(|(key, _, _)| key.as_str() == id.as_ref());
                    let missing = entry.is_none();
                    if let Some((_, _, enabled)) = entry {
                        *enabled = on;
                    }
                    vm.push(Value::Int(missing as i64))?;
                }
                Effect::MountArchive(path, id) => {
                    let path = VfsPath::new(Mount::Asset, &relative(&path))?;
                    let target = host.storage(client)?.container_mount(path.relative())?;
                    let missing = target.is_none();
                    if let Some(target) = target {
                        ensure!(self.archives.len() < 128, "Cotopha archive limit");
                        self.archives.retain(|(_, root, _)| *root != target);
                        self.archives.push((id.to_string(), target, true));
                    }
                    vm.push(Value::Int(missing as i64))?;
                }
                Effect::LoadSkin(id, path) => {
                    let storage = host.storage(client)?;
                    let asset = resolve_asset(
                        storage.as_ref(),
                        self.packed,
                        &self.archives,
                        &relative(&path),
                    )?;
                    if !storage.exists(&asset) {
                        vm.push(Value::Int(1))?;
                        continue;
                    }
                    ensure!(self.skin_count < 128, "skin mount limit");
                    self.skin_count += 1;
                    let root = format!("__entis_skin_{}", self.skin_count);
                    let prefix = root.clone();
                    let task = self.pool.spawn(move |cancel| {
                        cancel.check()?;
                        let source = storage.open_asset(&asset)?;
                        let cx = crysirror_resource::DecodeContext::new(client);
                        let arc = crysirror_formats_arc::legacy_archive("entis/noa")
                            .context("NOA reader")?
                            .open(source, &cx)?;
                        let manifest = arc
                            .entries()
                            .iter()
                            .find(|e| e.path.eq_ignore_ascii_case("system.inf"))
                            .context("missing skin system.inf")?;
                        let reader = arc.open(manifest.id, &cx)?;
                        let bytes = crysirror_resource::io::read_all_checked(
                            reader.as_ref(),
                            1024 * 1024,
                            &|| cancel.check(),
                        )?;
                        let skin = crate::form::parse(&bytes, &prefix)?;
                        cancel.check()?;
                        Ok((crysirror_resource::ArchiveMount::new(arc, cx)?, skin))
                    })?;
                    self.pending_skin = Some(PendingSkin { id, root, task });
                    return Ok(VmYield::BudgetExhausted);
                }
                Effect::Exists(path) => {
                    let name = relative(&path);
                    let storage = host.storage(client)?;
                    let asset =
                        resolve_asset(storage.as_ref(), self.packed, &self.archives, &name)?;
                    let save = VfsPath::new(Mount::Save, &name)?;
                    vm.push(Value::boolean(
                        storage.exists(&save) || storage.exists(&asset),
                    ))?;
                }
                Effect::Commit(id, path, data, pos, success, failure) => {
                    let storage = host.storage(client)?;
                    let raw = path.replace('\\', "/");
                    let relative = raw.strip_prefix("$(CURRENT)/").unwrap_or(&raw);
                    let relative = relative.strip_prefix("./").unwrap_or(relative);
                    let Ok(save) = VfsPath::new(Mount::Save, relative) else {
                        vm.push(Value::Int(failure))?;
                        continue;
                    };
                    let task = self.pool.spawn(move |cancel| {
                        cancel.check()?;
                        storage.write_atomic(&save, &data)?;
                        Ok(data)
                    })?;
                    self.commit = Some((id, task, pos, success, failure));
                    return Ok(VmYield::BudgetExhausted);
                }
                Effect::OpenFile(id, path) => {
                    let name = relative(&path);
                    let storage = host.storage(client)?;
                    let asset =
                        resolve_asset(storage.as_ref(), self.packed, &self.archives, &name)?;
                    let save = VfsPath::new(Mount::Save, &name)?;
                    let task = self.pool.spawn(move |cancel| {
                        cancel.check()?;
                        let stream = if storage.exists(&save) {
                            storage.open_read(&save)?
                        } else {
                            storage.open_asset(&asset)?
                        };
                        crysirror_resource::io::read_all_checked(
                            stream.as_ref(),
                            16 * 1024 * 1024,
                            &|| cancel.check(),
                        )
                    })?;
                    self.pending_file = Some((id, task));
                    return Ok(VmYield::BudgetExhausted);
                }
                Effect::LoadImage(owner, path) | Effect::SkinImage(owner, path) => {
                    let name = relative(&path);
                    let storage = host.storage(client)?;
                    let asset =
                        resolve_asset(storage.as_ref(), self.packed, &self.archives, &name)?;
                    let metadata = host.image_metadata(client)?;
                    let source = asset.clone();
                    let asset = asset.relative().to_owned();
                    let key = asset.clone();
                    let task = self.pool.spawn(move |cancel| {
                        cancel.check()?;
                        let mut size = metadata.size(&key)?;
                        cancel.check()?;
                        let (origin, frames) = if key.to_ascii_lowercase().ends_with(".eri") {
                            let stream = storage.open_asset(&source)?;
                            let info =
                                crysirror_formats_arc::images_a::eri_metadata(stream.as_ref())?;
                            anyhow::ensure!(
                                size[1] % info.frames == 0,
                                "unaligned ERI frame strip"
                            );
                            size[1] /= info.frames;
                            (
                                info.origin,
                                crate::frames::Frames::new(
                                    info.frames,
                                    info.duration_ms,
                                    info.sequence,
                                ),
                            )
                        } else {
                            ([0; 2], Default::default())
                        };
                        Ok((size, origin, frames))
                    })?;
                    self.pending_image = Some(PendingImage {
                        owner,
                        asset,
                        task,
                        return_object,
                    });
                    return Ok(VmYield::BudgetExhausted);
                }
                Effect::Sound(owner, crate::vm::Sound::Load(path)) => {
                    let asset = resolve_asset(
                        host.storage(client)?.as_ref(),
                        self.packed,
                        &self.archives,
                        &relative(&path),
                    )?;
                    if let Some(value) = self.audio.load(host, client, owner, asset, &self.pool)? {
                        vm.push(value)?;
                    } else {
                        return Ok(VmYield::BudgetExhausted);
                    }
                }
                Effect::Sound(owner, action) => {
                    let value =
                        self.audio
                            .command(host, client, *owner, action, &vm.variables.scene)?;
                    if self.audio.pending() {
                        return Ok(VmYield::BudgetExhausted);
                    }
                    vm.push(value)?;
                }
                Effect::FontList(out, flags) => {
                    // Only expose aliases authorized for this client. Approximate
                    // Win32 charset flags by coverage in each published face.
                    let library = host.font_library(client)?;
                    for alias in library.aliases()? {
                        if flags != 0
                            && flags & 1 == 0
                            && ![(2, 'A'), (4, 'あ'), (8, '★')]
                                .into_iter()
                                .any(|(bit, ch)| {
                                    flags & bit != 0
                                        && library
                                            .glyph_id(&alias, ch)
                                            .is_ok_and(|glyph| glyph != 0)
                                })
                        {
                            continue;
                        }
                        vm.variables
                            .array_call(out, "Push", &[Value::Str(alias.into())])?;
                    }
                    vm.push(Value::Int(vm.variables.length(out)? as i64))?;
                }
                Effect::Trace(text) => {
                    host.append_log(client, &text)?;
                }
                Effect::Message {
                    message,
                    caption,
                    style,
                } => {
                    self.choices = results(style);
                    // The shared UI owns focus, hit testing and pointer capture.
                    let _ = host.query_engine(client, EngineQuery::UiEvents)?;
                    let mut ui = vec![
                        json!({"op":"put","widget":{"kind":"panel","modal":true,"key_event_scope":true,"key_events":[{"buttons":buttons::ESCAPE,"event":"cotopha_cancel"}],"z":1000,"id":PANEL,"rect":[80,130,640,340],"color":[32,38,50,255]}}),
                        json!({"op":"put","widget":{"kind":"label","parent":PANEL,"id":PANEL+1,"rect":[24,16,592,38],"text":caption.as_ref(),"font":"default","text_size":26}}),
                        json!({"op":"put","widget":{"kind":"label","parent":PANEL,"id":PANEL+2,"rect":[24,66,592,184],"text":message.as_ref(),"font":"default","text_size":22}}),
                    ];
                    for (i, &choice) in self.choices.iter().enumerate() {
                        let x = 320 - 84 * self.choices.len() + 168 * i;
                        ui.push(json!({"op":"put","widget":{"kind":"button","parent":PANEL,"id":BUTTON+i as u32,"rect":[x,266,152,50],"text":NAMES[choice],"font":"default","text_size":22}}));
                    }
                    host.submit_engine(client, 1, &serde_json::to_vec(&json!({"ui":ui}))?)?;
                    return Ok(VmYield::WaitForInput);
                }
            }
        }
        Ok(VmYield::BudgetExhausted)
    }
}

impl VmAdapter for Adapter {
    fn engine_id(&self) -> &'static str {
        "entisgls"
    }
    // A chapter can contain a script-side XML parser. Bound the work per
    // owner tick while retaining explicit sleep, input and I/O yields.
    fn instruction_budget(&self) -> u32 {
        16384
    }
    fn snapshot_schema(&self) -> u32 {
        1
    }
    fn presentation_pending(&self) -> bool {
        self.audio.pending()
            || self.movies.loading()
            || self.thumbnail.is_some()
            || self.clock.is_some()
            || self.draw.is_some()
            || self.pending_image.is_some()
            || self.commit.is_some()
            || self.pending_file.is_some()
            || self.pending_skin.is_some()
    }
    fn preparation_pending(&self) -> bool {
        !matches!(self.state, State::Running(_))
    }
    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        let outcome = self
            .advance(host, input, budget)
            .map_err(|err| Error::Io(format!("EntisGLS: {err:#}")))?;
        if let State::Running(vm) = &mut self.state {
            if vm.variables.scene.locked() {
                return Ok(outcome);
            }
            let scene = &mut vm.variables.scene;
            let (mut current, pending) = scene.layers(host.now_ms());
            if let Some(size) = scene.display_size() {
                if scene.canvas != Some(size) {
                    host.request_canvas_size(self.client, size)?;
                    // The window owner handles physical pixels. Issue a request
                    // only on a display change so manual resizes persist.
                    host.submit_engine(
                        self.client,
                        1,
                        json!({
                            "ui":[{"op":"set_window_size","size":size}]
                        })
                        .to_string()
                        .as_bytes(),
                    )?;
                    scene.canvas = Some(size);
                }
                for window in current.iter_mut().filter(|n| n.window) {
                    window.scale =
                        std::array::from_fn(|i| size[i] as f32 / window.rect[i + 2] as f32);
                }
            }
            if current != self.published {
                let mut ops = Vec::new();
                // Remove obsolete descendants before their former parents.
                for old in self.published.iter().rev() {
                    if !current.iter().any(|n| n.id == old.id) {
                        ops.push(json!({"op":"remove","id":50000+old.id}));
                    }
                }
                for (i, node) in current.iter().enumerate() {
                    if self.published.get(i) == Some(node) {
                        continue;
                    }
                    let layer = render_layer(host, self.client, i, node)?;
                    ops.push(json!({"op":"put","layer":layer}));
                }
                host.submit_engine(self.client, 1, json!({"layers":ops}).to_string().as_bytes())?;
                self.published = current;
            }
            // Keep revealing glyphs during a script Sleep. The saved wake
            // deadline still prevents the following instruction from running.
            if pending && let VmYield::WaitUntil(end) = outcome {
                return Ok(VmYield::WaitUntil(
                    end.min(host.now_ms().saturating_add(16)),
                ));
            }
        }
        Ok(outcome)
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("Cotopha VM snapshot"))
    }
    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("Cotopha VM restore"))
    }
    fn diagnostics(&self) -> Vec<u8> {
        let data = match &self.state {
            State::Running(vm) => {
                json!({"pc":vm.task.pc,"instructions":vm.steps,"halted":vm.task.halted,"dialog":!self.choices.is_empty(),"wake":self.wake,"loading_image":self.pending_image.is_some(),"canvas":vm.variables.scene.canvas,"layers":self.published.len()})
            }
            _ => json!({"loading":true}),
        };
        data.to_string().into_bytes()
    }
}
/// Configuration for a Cotopha execution image.
#[derive(serde::Deserialize)]
pub struct Config {
    /// Asset-relative path to the CSX program, preserving the installed spelling.
    pub script: String,
    /// Initial, separately mounted asset namespaces in search order.
    #[serde(default)]
    pub archives: Vec<String>,
}

struct Factory;
impl VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(
            spec.program.is_empty(),
            "EntisGLS requires a native CSX image"
        );
        let config: Config =
            serde_json::from_value(spec.config.clone()).context("EntisGLS config")?;
        let path = VfsPath::new(Mount::Asset, &config.script)?;
        Ok(Box::new(Adapter {
            client,
            commit: None,
            pending_file: None,
            pending_skin: None,
            skin_count: 0,
            archives: config
                .archives
                .into_iter()
                .map(|point| (String::new(), point, true))
                .collect(),
            audio: Default::default(),
            clock: None,
            thumbnail: None,
            movies: Default::default(),
            draw: None,
            surfaces: vec![],
            pending_image: None,
            pool: TaskPool::new("cotopha-image", 1, 2)?,
            published: Vec::new(),
            packed: path.relative().starts_with("__entis/"),
            state: State::Open(path),
            wake: None,
            choices: &[],
        }))
    }
}
/// Register the Cotopha adapter in the host-independent player.
pub fn register(registry: &mut AdapterRegistry) -> Result<()> {
    registry.register("entisgds", Arc::new(crate::gds::Factory))?;
    registry.register("entisgls", Arc::new(Factory))
}

fn render_layer(
    host: &mut dyn HostServices,
    client: ClientId,
    i: usize,
    node: &Layer,
) -> crysirror_core::Result<Json> {
    let paint = match &node.paint {
        Paint::Solid(color) => json!({"kind":"solid","color":color}),
        Paint::Form(frame) => json!({"kind":"image","asset":frame.asset.as_ref()}),
        Paint::Image(path) => json!({"kind":"image","asset":path.as_ref()}),
        Paint::Text(text, style) => {
            let font = if node.font.as_ref() != "default"
                && host
                    .font_metrics(&node.font, style.size as f32, 'M')
                    .is_ok()
            {
                node.font.as_ref()
            } else {
                "default"
            };
            // Translated scripts supply line breaks for the original
            // font. Fit the fallback face inside that same box.
            let mut size = style.size as f32;
            if !text.is_empty() {
                let mut width = 0f32;
                let mut lines = 0u32;
                let mut advances = std::collections::BTreeMap::new();
                for line in text.lines() {
                    lines += 1;
                    let mut extent = 0.;
                    for c in line.chars() {
                        extent += *advances.entry(c).or_insert_with(|| {
                            host.font_metrics(font, size, c)
                                .map(|v| v.advance)
                                .unwrap_or(size)
                        });
                    }
                    width = width.max(extent);
                }
                let ratio = (node.rect[2] as f32 / width.max(1.))
                    .min(node.rect[3] as f32 / (size * 1.3 * lines.max(1) as f32));
                size = (size * ratio.min(1.)).floor().max(1.);
            }
            json!({"kind":"text","text":text.as_ref(),"font":font,"size":size as u32,"color":style.color})
        }
    };
    let mut layer = json!({
        "id":50000+node.id, "order":[1000+i,0], "rect":node.rect,
        "parent":node.parent.map(|id|50000+id), "paint":paint,
        "opacity":node.opacity, "visible":node.visible,
    });
    if let Some([frame, count]) = node.band {
        layer["uv"] = json!([
            0.,
            frame as f32 / count as f32,
            1.,
            (frame + 1) as f32 / count as f32
        ]);
    }
    if let Paint::Form(frame) = &node.paint
        && let Some([x, y, w, h]) = frame.rect
    {
        let [width, height] = host
            .image_metadata(client)?
            .size(&frame.asset)
            .map_err(|e| Error::Io(format!("skin texture: {e}")))?;
        if width == 0 || height == 0 {
            return Err(Error::Invalid("empty skin texture"));
        }
        let (width, height) = (width as f32, height as f32);
        layer["uv"] = json!([
            x as f32 / width,
            y as f32 / height,
            (x + w) as f32 / width,
            (y + h) as f32 / height
        ]);
    }
    if (node.rotate != 0. || node.scale != [1.; 2]) && !node.scale.contains(&0.) {
        layer["transform"] =
            json!({"scale_x":node.scale[0],"scale_y":node.scale[1],"rotate":node.rotate});
    }
    if let Some((bright, degree)) = node.color_filter {
        let value = f32::from(degree) / 256.;
        layer["filter"] = if bright {
            json!({"bright":value})
        } else {
            json!({"dark":value})
        };
    }
    // Approximate EGL's five intermediate blur levels with
    // the shared nine-tap kernel, retaining its quadratic fade.
    if let Some((light, _, degree)) = node.shading
        && degree != 0
    {
        let t = f32::from(degree) / 256.;
        let width = node.rect[2].max(1) as f32;
        let height = node.rect[3].max(1) as f32;
        let radius = 2f32.powf(4. * t) - 1.;
        layer["filter"]["distortion"] = json!({"kind":"nine_tap","offset":[radius/width,radius/height],"center_weight":0.25,"neighbor_weight":0.09375});
        if light {
            layer["filter"]["bright"] = json!(t * t);
        }
    }
    if let Some((path, range, degree)) = &node.mask {
        let scale = f32::from(*range);
        let offset = 256. - (scale + 1.) * f32::from(*degree);
        layer["filter"]["mask"] = json!({"asset":path.as_ref(),"channel":"red","scale":scale,"offset":offset,"preserve_source_alpha":true});
    }
    Ok(layer)
}

// ECSSprite::Call_DrawImage freezes the source at call time. Composite the
// previous destination and the source in a private shared Layer transaction.
fn draw_image(
    host: &mut dyn HostServices,
    client: ClientId,
    scene: &mut crate::sprite::Scene,
    dst: u32,
    src: u32,
    param: &crate::vm::Draw,
    now: u64,
) -> Result<crysirror_core::image_processing::ImageJob> {
    let target = scene.surface(dst, 0)?;
    let size = [target.rect[2] as u32, target.rect[3] as u32];
    let mut base = render_layer(host, client, 0, &target)?;
    base["id"] = json!(40000);
    let mut ops = vec![json!({"op":"put","layer":base})];
    let mut source = scene.surface(src, param.frame)?;
    let window = source.window;
    source.window = false;
    let [_, _, w, h] = source.rect;
    ensure!(w > 0 && h > 0, "empty DrawImage source");
    let [x, y] = param.position;
    source.rect[0] = x.round() as i32;
    source.rect[1] = y.round() as i32;
    source.scale = param.scale;
    source.rotate = param.angle;
    source.opacity = param.alpha;
    let mut layer = render_layer(host, client, 1, &source)?;
    if let Some([l, t, r, b]) = param.clip {
        ensure!(
            !window && l >= 0 && t >= 0 && r >= l && r < w && b >= t && b < h,
            "invalid DrawImage source rectangle"
        );
        let [f, n] = source.band.unwrap_or([0, 1]);
        layer["uv"] = json!([
            l as f32 / w as f32,
            (f as f32 + t as f32 / h as f32) / n as f32,
            (r + 1) as f32 / w as f32,
            (f as f32 + (b + 1) as f32 / h as f32) / n as f32
        ]);
        layer["rect"] = json!([x, y, r - l + 1, b - t + 1]);
    }
    ops.push(json!({"op":"put","layer":layer}));
    if window {
        let mut ids = std::collections::BTreeSet::from([src]);
        for node in scene.layers(now).0 {
            if node.parent.is_some_and(|p| ids.contains(&p)) {
                ids.insert(node.id);
                let child = render_layer(host, client, ops.len(), &node)?;
                ops.push(json!({"op":"put","layer":child}));
            }
        }
    }
    Ok(host.begin_detached_layers_image(client, size, [i32::MAX; 2], &serde_json::to_vec(&ops)?)?)
}
