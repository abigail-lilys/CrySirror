// SPDX-License-Identifier: MPL-2.0
//! AI2 startup and direct scene entry. The VM worker owns the scene, route and clock.
//! Only the active navigation map is retained. The host owns presentation.
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{HostServices, InputFrame, buttons},
    state::{ClientId, Color, Command, Rect, Sprite, Visual, VisualNode},
    vm::{VmAdapter, VmYield},
};
use crysirror_illusion::{
    GroundMap,
    ai2::{
        checkpoint::{Checkpoint, NativeSlot},
        editor::EditorAsset,
        opening::{Opening, Profile},
        player::Player,
        points::Points,
        replay::Tape,
    },
};
use crysirror_runtime::{AdapterRegistry, model::ClientSpec, runtime::VmFactory};
use serde_json::json;
use std::{sync::Arc, time::Duration};

mod controls;
const ID: &str = "illusion";
struct Factory;
pub fn register(registry: &mut AdapterRegistry) -> Result<()> {
    registry.register(ID, Arc::new(Factory))
}
impl VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(
            spec.program.is_empty()
                && matches!(spec.config["mode"].as_str(), Some("ai2" | "ai2-scene")),
            "unsupported ILLUSION entry"
        );
        let asset =
            |s: &serde_json::Value| VfsPath::new(Mount::Asset, s.as_str().unwrap_or_default());
        let resources = if spec.config["mode"] == "ai2" {
            let paths = spec.config["opening"]
                .as_array()
                .context("missing AI2 startup resources")?;
            ensure!(paths.len() == 3, "invalid AI2 startup resources");
            Some([asset(&paths[0])?, asset(&paths[1])?, asset(&paths[2])?])
        } else {
            None
        };
        let pack = asset(&spec.config["pack"])?;
        let maps = spec.config["maps"].as_array().context("missing AI2 maps")?;
        ensure!(maps.len() == 10, "expected ten AI2 scene maps");
        let maps = maps
            .iter()
            .map(asset)
            .collect::<crysirror_core::Result<_>>()?;
        Ok(Box::new(SceneVm {
            client,
            pack,
            maps,
            resources,
            saves: spec.config["saves"]
                .as_array()
                .into_iter()
                .flatten()
                .take(64)
                .map(asset)
                .collect::<crysirror_core::Result<_>>()?,
            editor: EditorAsset::FILES
                .into_iter()
                .filter_map(|(kind, key)| {
                    spec.config["editor"]
                        .get(key)
                        .map(|v| asset(v).map(|path| (kind, path)))
                })
                .collect::<crysirror_core::Result<_>>()?,
            editor_pending: true,
            editor_errors: Vec::new(),
            rejected: 0,
            controls: controls::Controls::default(),
            call: spec.config["call"]
                .as_str()
                .map(|s| VfsPath::new(Mount::Asset, s))
                .transpose()?,
            templates: vec![],
            template: None,
            tape: None,
            cursor: None,
            full: false,

            points: spec
                .config
                .get("points")
                .filter(|s| !s.is_null())
                .map(asset)
                .transpose()?,
            hair: spec
                .config
                .get("hair")
                .filter(|s| !s.is_null())
                .map(asset)
                .transpose()?,
            opening: None,
            profile: None,
            player: None,
            last: None,
            frames: 0,
            scene_sprite: PublishedSprite::default(),
        }))
    }
}
struct SceneVm {
    client: ClientId,
    pack: VfsPath,
    maps: Vec<VfsPath>,
    resources: Option<[VfsPath; 3]>,
    saves: Vec<VfsPath>,
    rejected: usize,
    controls: controls::Controls,
    call: Option<VfsPath>,
    templates: Vec<Option<VfsPath>>,
    template: Option<VfsPath>,
    tape: Option<Tape>,
    cursor: Option<usize>,
    full: bool,

    editor: Vec<(EditorAsset, VfsPath)>,
    editor_pending: bool,
    editor_errors: Vec<String>,
    hair: Option<VfsPath>,
    points: Option<VfsPath>,
    opening: Option<Opening>,
    profile: Option<Profile>,
    player: Option<Player>,
    last: Option<u64>,
    frames: u64,
    scene_sprite: PublishedSprite,
}
fn read(
    host: &mut dyn HostServices,
    client: ClientId,
    path: &VfsPath,
    limit: usize,
) -> Result<Vec<u8>> {
    let reader = host.storage(client)?.open_read(path)?;
    let len = usize::try_from(reader.len()?)?;
    ensure!(
        len > 0 && len <= limit,
        "AI2 asset size: {}",
        path.relative()
    );
    let mut buf = vec![0; len];
    let mut pos = 0;
    while pos < len {
        let end = (pos + (1 << 20)).min(len);
        let n = reader.read_at(pos as u64, &mut buf[pos..end])?;
        ensure!(
            n > 0 && n <= end - pos,
            "short AI2 asset: {}",
            path.relative()
        );
        pos += n;
    }
    Ok(buf)
}
// Every upload owns an immutable generation, even when the numeric
// slot stays constant. Keep only the generation currently on screen.
#[derive(Default)]
struct PublishedSprite(Option<VfsPath>);
impl PublishedSprite {
    fn show(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        id: u32,
        bounds: Rect,
        rgba: &[u8],
    ) -> Result<()> {
        let asset = host.upload_rgba(client, id, bounds.width, bounds.height, rgba)?;
        let put = Command::PutVisual {
            id,
            node: VisualNode {
                z: id as i32,
                visual: Visual::Sprite(Sprite {
                    asset: asset.clone(),
                    bounds,
                    tint: Color([255; 4]),
                }),
            },
        };
        if let Err(err) = host.submit(client, &[put]) {
            host.release_image_resource(client, asset.relative())?;
            return Err(err.into());
        }
        if let Some(old) = self.0.replace(asset) {
            host.release_image_resource(client, old.relative())?;
        }
        Ok(())
    }
    fn remove(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        id: u32,
    ) -> crysirror_core::Result<()> {
        if let Some(old) = &self.0 {
            host.submit(client, &[Command::RemoveVisual { id }])?;
            host.release_image_resource(client, old.relative())?;
            self.0 = None;
        }
        Ok(())
    }
}
impl SceneVm {
    fn run(&mut self, host: &mut dyn HostServices, input: InputFrame) -> Result<VmYield> {
        self.controls.poll(host, self.client)?;
        let now = host.now_ms();
        let elapsed = self
            .last
            .replace(now)
            .map_or(16, |prev| now.saturating_sub(prev));
        let mut dt = Duration::from_millis(elapsed.min(99));
        let replay = VfsPath::new(Mount::Save, "ai2-replay.cs")?;
        let next = VmYield::WaitUntil(now.saturating_add(1));
        if self.controls.options(
            host,
            self.client,
            input,
            self.player.is_some(),
            self.cursor.is_some(),
        )? {
            return Ok(next);
        }
        let checkpoint = VfsPath::new(Mount::Save, "ai2-waypoint.cs")?;
        let mut resume = None;
        let mut character = None;
        let mut input = input;
        if self.resources.is_some()
            && self.player.is_some()
            && input.buttons_pressed & buttons::ESCAPE != 0
        {
            self.controls.stop(host)?;
            self.controls.hide(host, self.client)?;
            self.player = None;
            self.cursor = None;
            self.tape = None;
            self.full = false;
            self.template = None;
            self.profile = None;
            input = InputFrame {
                buttons_pressed: buttons::ESCAPE,
                ..Default::default()
            };
        }
        if self.player.is_none() && self.opening.is_none() {
            if let Some(paths) = &self.resources {
                let mut boot = Opening::load(
                    &read(host, self.client, &paths[0], 32 << 20)?,
                    &read(host, self.client, &paths[1], 48 << 20)?,
                    &read(host, self.client, &paths[2], 64 << 20)?,
                )?;
                if let Some(path) = self.hair.as_ref() {
                    boot.hair(read(host, self.client, path, 8 << 20)?)?;
                }
                let mut maps = std::collections::BTreeMap::new();
                self.rejected = 0;
                self.templates.clear();
                if host
                    .storage(self.client)?
                    .metadata(Mount::Save, replay.relative())
                    .ok()
                    .flatten()
                    .is_some()
                {
                    match read(host, self.client, &replay, Tape::MAX_BYTES)
                        .and_then(|data| Tape::decode(&data))
                    {
                        Ok(tape) => {
                            let start = &tape.initial;
                            let map = GroundMap::parse(&read(
                                host,
                                self.client,
                                &self.maps[start.area as usize],
                                GroundMap::MAX_BYTES,
                            )?)?;
                            if (start.node as usize) < map.nodes().len()
                                && start
                                    .partner
                                    .is_none_or(|p| (p.node as usize) < map.nodes().len())
                            {
                                boot.set_replay(start.clone());
                                self.tape = Some(tape);
                            } else {
                                self.rejected += 1;
                            }
                        }
                        Err(_) => self.rejected += 1,
                    }
                }
                let storage = host.storage(self.client)?;
                if let Ok(Some(meta)) = storage.metadata(Mount::Save, checkpoint.relative()) {
                    let record = if meta.size.is_some_and(|n| n <= 64) {
                        storage
                            .read(&checkpoint)
                            .ok()
                            .and_then(|data| Checkpoint::decode(&data).ok())
                    } else {
                        None
                    };
                    if let Some(slot) = record {
                        let map = GroundMap::parse(&read(
                            host,
                            self.client,
                            &self.maps[slot.area as usize],
                            GroundMap::MAX_BYTES,
                        )?)?;
                        if (slot.node as usize) < map.nodes().len()
                            && slot
                                .partner
                                .is_none_or(|p| (p.node as usize) < map.nodes().len())
                        {
                            maps.insert(slot.area, map);
                            boot.set_checkpoint(slot)?;
                            self.templates.push(None);
                        } else {
                            self.rejected += 1;
                        }
                    } else {
                        self.rejected += 1;
                    }
                }
                for path in &self.saves {
                    let record = read(host, self.client, path, NativeSlot::BYTES)
                        .and_then(|data| NativeSlot::parse(&data));
                    let Ok(record) = record else {
                        self.rejected += 1;
                        continue;
                    };
                    let map = match maps.entry(record.area) {
                        std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                        std::collections::btree_map::Entry::Vacant(e) => {
                            e.insert(GroundMap::parse(&read(
                                host,
                                self.client,
                                &self.maps[record.area as usize],
                                GroundMap::MAX_BYTES,
                            )?)?)
                        }
                    };
                    boot.set_checkpoint(record.waypoint(map)?)?;
                    self.templates.push(Some(path.clone()));
                }
                self.editor_pending = true;
                self.editor_errors.clear();
                self.opening = Some(boot);
            }
        }
        if let Some(boot) = self.opening.as_mut() {
            // The first name page precedes the editor. Delay optional range
            // reads until a profile will be displayed.
            if self.editor_pending && matches!(boot.screen(), "player-name" | "load" | "replay") {
                self.editor_pending = false;
                for (kind, path) in &self.editor {
                    let result = (|| -> Result<()> {
                        let reader = host.storage(self.client)?.open_read(path)?;
                        boot.editor_asset(*kind, reader.len()?, |offset, buf| {
                            let mut pos = 0;
                            while pos < buf.len() {
                                let end = (pos + (1 << 20)).min(buf.len());
                                let n = reader.read_at(offset + pos as u64, &mut buf[pos..end])?;
                                ensure!(n > 0 && n <= end - pos, "short AI2 editor region");
                                pos += n;
                            }
                            Ok(())
                        })
                    })();
                    if let Err(e) = result {
                        self.editor_errors
                            .push(format!("{}: {e:#}", path.relative()));
                    }
                }
            }
            if let Some(img) = boot.step(input, dt)? {
                self.publish(host, img.width, img.height, &img.rgba)?;
                return Ok(VmYield::WaitUntil(now.saturating_add(1)));
            }
            if boot.exited() {
                return Ok(VmYield::Halted);
            }
            ensure!(boot.playing(), "missing AI2 startup frame");
            resume = boot.resume().cloned();
            self.template = boot
                .resume_index()
                .and_then(|i| self.templates.get(i)?.clone());
            if boot.playback() {
                self.cursor = Some(0);
            } else {
                self.tape = None;
            }
            self.profile = Some(boot.profile().clone());
            character = self
                .opening
                .take()
                .context("missing opening")?
                .into_character()?;
            // The transition consumes the click. Do not also start a walk.
            input = InputFrame::default();
        }
        if let Some(index) = self.cursor {
            let Some((event, delta)) = self.tape.as_ref().and_then(|t| t.frame(index)) else {
                return Ok(next);
            };
            self.cursor = Some(index + 1);
            input = event;
            dt = delta;
        } else {
            input = self.controls.map(input);
        }
        let old = self.player.as_ref().map_or(0, Player::area);
        let area = if let Some(save) = &resume {
            save.area
        } else if input.buttons_pressed & (buttons::PAGE_DOWN | buttons::TAB) != 0 {
            (old + 1) % 10
        } else if input.buttons_pressed & buttons::PAGE_UP != 0 {
            (old + 9) % 10
        } else {
            self.player
                .as_ref()
                .and_then(Player::reached_exit)
                .unwrap_or(old)
        };
        if self.player.is_none() || old != area {
            let map = GroundMap::parse(&read(
                host,
                self.client,
                &self.maps[area as usize],
                GroundMap::MAX_BYTES,
            )?)?;
            if let Some(p) = &mut self.player {
                p.switch(area, map)?;
            } else {
                let mut player =
                    Player::open(read(host, self.client, &self.pack, 64 << 20)?, area, map)?;
                if let Some(path) = &self.points {
                    let bytes = read(host, self.client, path, Points::MAX_BYTES)?;
                    player.set_points(Points::parse(&bytes)?);
                }
                self.player = Some(player);
            }
        }
        let player = self.player.as_mut().context("AI2 scene unavailable")?;
        if let Some(record) = &resume {
            player.restore_waypoint(record.node as usize, record.yaw)?;
        }
        if let Some(actor) = character {
            player.attach(actor, resume.as_ref().and_then(|r| r.partner))?;
        }
        if self.cursor.is_none()
            && let Some(profile) = &self.profile
        {
            let tape = self
                .tape
                .get_or_insert_with(|| Tape::new(Checkpoint::capture(profile, player)));
            self.full = !tape.record(input, dt);
            if input.buttons_pressed & buttons::F6 != 0 {
                host.storage(self.client)?
                    .write_atomic(&replay, &tape.encode())?;
            }
        }
        let frame = player.step(input, dt)?;
        if player.call_sound()
            && let Some(path) = &self.call
        {
            self.controls.call(host, self.client, path)?;
        }
        if input.buttons_pressed & buttons::F5 != 0 {
            if let Some(profile) = &self.profile {
                let record = Checkpoint::capture(profile, player);
                host.storage(self.client)?
                    .write_atomic(&checkpoint, &record.encode())?;
                if let Some(template) = &self.template {
                    let raw = read(host, self.client, template, NativeSlot::BYTES)?;
                    let out = NativeSlot::export(raw, &record, player.position())?;
                    host.storage(self.client)?
                        .write_atomic(&VfsPath::new(Mount::Save, "ai2-export.aid")?, &out)?;
                }
            }
        }

        self.controls.status(
            host,
            self.client,
            player.companion(),
            input,
            self.cursor.is_some(),
            self.full,
            dt,
        )?;
        if let Some(image) = frame {
            let (width, height) = (image.width, image.height);
            self.publish(host, width, height, &image.rgba)?;
        }
        Ok(VmYield::WaitUntil(now.saturating_add(1)))
    }
    fn publish(
        &mut self,
        host: &mut dyn HostServices,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<()> {
        self.scene_sprite.show(
            host,
            self.client,
            1,
            Rect {
                x: 0,
                y: 0,
                width,
                height,
            },
            rgba,
        )?;
        self.frames += 1;
        Ok(())
    }
}
impl VmAdapter for SceneVm {
    fn engine_id(&self) -> &'static str {
        ID
    }
    fn snapshot_schema(&self) -> u32 {
        1
    }
    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        _budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        let result = self.run(host, input);
        if result.is_err() || matches!(result, Ok(VmYield::Halted)) {
            self.controls.stop(host)?;
            self.controls.close(host, self.client)?;
            self.scene_sprite.remove(host, self.client, 1)?;
        }
        result.map_err(|e| crysirror_core::Error::Io(format!("AI2 scene: {e:#}")))
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::Unsupported("AI2 scene snapshot"))
    }
    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::Unsupported("AI2 scene snapshot"))
    }
    fn diagnostics(&self) -> Vec<u8> {
        let state=self.player.as_ref().map(|p| {
            let roam=p.roam().map(|(position,selector,action,following)|json!({
                "position":position,"selector":selector,"action":action,"following":following
            }));
            json!({"reaction":p.reaction(),"partner":p.companion().map(|c|json!({"node":c.node,"bond":c.bond,"escort":c.escort,"pose":p.companion_pose()})),"area":p.area(),"node":p.node(),"position":p.position(),"action":p.action(),"roam":roam})
        });
        let screen = self.opening.as_ref().map_or("game", Opening::screen);
        let setup = self
            .profile
            .as_ref()
            .or_else(|| self.opening.as_ref().map(Opening::profile))
            .map(|p| json!({"lengths":p.names.each_ref().map(Vec::len),"choices":p.selections,"colors":p.colors,"size":p.size,"outfit":p.outfit}));
        json!({"adapter":ID,"mode":if self.resources.is_some(){"ai2"}else{"ai2-scene"},"screen":screen,"setup":setup,"rejected_saves":self.rejected,"editor_errors":self.editor_errors,"controls":self.controls.diagnostics(),"replay":{"cursor":self.cursor,"frames":self.tape.as_ref().map(Tape::count),"full":self.full},"frames":self.frames,"state":state})
            .to_string()
            .into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::{Error, Result as CoreResult, service::FileSystem};
    #[derive(Default)]
    struct Images {
        serial: u32,
        live: std::collections::BTreeSet<String>,
        displayed: Option<String>,
        fail: bool,
    }
    impl FileSystem for Images {
        fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
            Err(Error::NotFound)
        }
        fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
            Err(Error::ReadOnly)
        }
    }
    impl HostServices for Images {
        fn now_ms(&self) -> u64 {
            0
        }
        fn submit(&mut self, _: ClientId, commands: &[Command]) -> CoreResult<()> {
            if self.fail {
                return Err(Error::Limit("submit"));
            }
            self.displayed = match &commands[0] {
                Command::PutVisual {
                    node:
                        VisualNode {
                            visual: Visual::Sprite(s),
                            ..
                        },
                    ..
                } => Some(s.asset.relative().into()),
                Command::RemoveVisual { .. } => None,
                _ => unreachable!(),
            };
            Ok(())
        }
        fn upload_rgba(
            &mut self,
            _: ClientId,
            _: u32,
            _: u32,
            _: u32,
            _: &[u8],
        ) -> CoreResult<VfsPath> {
            self.serial += 1;
            let name = format!("image-{}", self.serial);
            self.live.insert(name.clone());
            VfsPath::new(Mount::Asset, &name)
        }
        fn release_image_resource(&mut self, _: ClientId, path: &str) -> CoreResult<()> {
            assert_ne!(self.displayed.as_deref(), Some(path));
            assert!(self.live.remove(path));
            Ok(())
        }
    }
    #[test]
    fn retire_replaced_and_rejected_frames() -> Result<()> {
        let mut host = Images::default();
        let mut sprite = PublishedSprite::default();
        let bounds = Rect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        };
        let client = ClientId(1);
        for _ in 0..512 {
            sprite.show(&mut host, client, 1, bounds, &[255; 4])?;
            assert_eq!(host.live.len(), 1);
        }
        host.fail = true;
        assert!(
            sprite
                .show(&mut host, client, 1, bounds, &[255; 4])
                .is_err()
        );
        assert_eq!(host.live.len(), 1);
        host.fail = false;
        sprite.remove(&mut host, client, 1)?;
        assert!(host.live.is_empty());
        Ok(())
    }
}
