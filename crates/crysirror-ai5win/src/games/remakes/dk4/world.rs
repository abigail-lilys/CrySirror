//! Util 11000. The 0x10005 layout follows 0x4da8f0. Positions in
//! script calls are tenths of a world unit, measured at cell centres.
pub(in crate::games::remakes) mod battle;
mod marker;
mod motion;
mod snapshot;
use super::*;
use crate::files::Kind;
use marker::Marker;
use motion::{Walk, duration};

use crysirror_puppet::cpu_snapshot::SnapshotTexture;
use crysirror_scene::{milkshape::DirectXAsset, primitive_scene::*, vertex_animation::Triangle};
use std::{collections::HashMap, sync::Arc};

fn error(s: impl std::fmt::Display) -> Stop {
    Stop::Fault(format!("Dragon Knight 4 map: {s}"))
}
fn u(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
fn f(b: &[u8], i: usize) -> f32 {
    f32::from_bits(u(b, i))
}
fn coord(x: i32) -> f32 {
    x as f32 * 0.1 + 0.05
}
fn cell(x: f32) -> i32 {
    (x * 10.).floor() as i32
}

#[derive(Clone)]
struct Object {
    name: Vec<u8>,
    pos: [f32; 3],
    angle: f32,
    id: u32,
    enabled: bool,
    interactive: bool,
    turnable: bool,
    previous: Option<f32>,
    clip: Option<(usize, u64)>,
    marker: Option<Arc<Marker>>,
}
struct Region {
    id: u32,
    from: [i32; 2],
    to: [i32; 2],
}
struct Part {
    faces: Arc<[Triangle]>,
    texture: Option<SnapshotTexture>,
}
#[derive(Default)]
struct Models {
    animations: HashMap<Vec<u8>, DirectXAsset>,
    meshes: HashMap<Vec<u8>, Vec<Part>>,
    textures: HashMap<String, SnapshotTexture>,
}
impl Models {
    fn place(&self, scene: &mut Scene, name: &[u8], pos: [f32; 3], angle: f32) {
        if let Some(parts) = self.meshes.get(name) {
            for part in parts {
                scene.objects.push(Primitive {
                    shape: Shape::Mesh(part.faces.clone()),
                    chain: vec![Transform {
                        position: [pos[0], pos[1], -pos[2]],
                        rotation: [0., -angle, 0.],
                        scale: [1., 1., -1.],
                    }],
                    lit: false,
                    color: [255; 3],
                    opacity: 1.,
                    texture: part.texture.clone(),
                });
            }
        }
    }

    fn motion(&mut self, e: &Engine, name: &[u8], clip: usize) -> R {
        if !self.animations.contains_key(name) {
            let data = e
                .files
                .raw(Kind::Data, name)
                .ok_or_else(|| error(e.files.decode(name)))?;
            let asset = DirectXAsset::parse(&data, None)
                .map_err(|err| error(format!("{}: {err}", e.files.decode(name))))?;
            self.animations.insert(name.to_vec(), asset);
        }
        let clips = self.animations[name].clips();
        if clip >= clips.len() && clip != 0 {
            return Err(error(format!(
                "{}: motion {clip} of {}",
                e.files.decode(name),
                clips.len()
            )));
        }
        Ok(())
    }
    fn pose(
        &self,
        scene: &mut Scene,
        name: &[u8],
        pos: [f32; 3],
        angle: f32,
        motion: Option<(usize, u64)>,
        now: u64,
    ) -> R {
        let start = scene.objects.len();
        self.place(scene, name, pos, angle);
        let Some((index, since)) = motion else {
            return Ok(());
        };
        let asset = self
            .animations
            .get(name)
            .ok_or_else(|| error("missing animation"))?;
        let Some(clip) = asset.clips().get(index) else {
            return Ok(());
        };
        let ticks =
            now.saturating_sub(since) as f32 * clip.ticks_per_second.unwrap_or(4800) as f32 / 1000.;
        let mut groups = std::collections::BTreeMap::new();
        for (i, face) in asset
            .skin(Some(index), ticks % clip.last_tick.max(1) as f32)
            .map_err(error)?
            .into_iter()
            .enumerate()
        {
            groups
                .entry(asset.texture(i))
                .or_insert_with(Vec::new)
                .push(face);
        }
        if groups.len() != scene.objects.len() - start {
            return Err(error("animation material count"));
        }
        for (part, faces) in scene.objects[start..].iter_mut().zip(groups.into_values()) {
            part.shape = Shape::Mesh(faces.into());
        }
        Ok(())
    }
    fn load(&mut self, e: &Engine, name: &[u8]) -> R {
        if self.meshes.contains_key(name) {
            return Ok(());
        }
        let label = e.files.decode(name);
        let data = e.files.raw(Kind::Data, name).ok_or_else(|| error(&label))?;
        let asset =
            DirectXAsset::bind_mesh(&data).map_err(|err| error(format!("{label}: {err}")))?;
        let mut groups = std::collections::BTreeMap::new();
        for (i, face) in asset.skin(None, 0.).map_err(error)?.into_iter().enumerate() {
            groups
                .entry(asset.texture(i))
                .or_insert_with(Vec::new)
                .push(face);
        }
        let mut parts = vec![];
        for (file, faces) in groups {
            let texture = if let Some(file) = file {
                let base = file.rsplit(['/', '\\']).next().unwrap();
                let key = format!("{}.mmo", base.rsplit_once('.').map_or(base, |v| v.0))
                    .to_ascii_lowercase();
                if !self.textures.contains_key(&key) {
                    self.textures
                        .insert(key.clone(), e.scene_texture(key.as_bytes())?);
                }
                Some(self.textures[&key].clone())
            } else {
                None
            };
            parts.push(Part {
                faces: faces.into(),
                texture,
            });
        }
        self.meshes.insert(name.to_vec(), parts);
        Ok(())
    }
}
#[derive(Default)]
pub(super) struct PreviousCamera {
    target: Option<(Option<[i32; 2]>, f32)>,
    orbit: Option<[f32; 2]>,
    distance: Option<f32>,
}
#[derive(Clone)]
struct Sign {
    at: [i32; 3],
    marker: Arc<Marker>,
}
pub(super) struct Snapshot {
    solid: Vec<u8>,
    ground: Vec<u8>,
    objects: Vec<Object>,
    links: Vec<[u32; 2]>,
    signs: Vec<Sign>,
    registered: Vec<u32>,
}
pub(super) struct World {
    width: i32,
    height: i32,
    solid: Vec<u8>,
    objects: Vec<Object>,
    events: Vec<Region>,
    models: Models,
    ground: Vec<u8>,
    sky: Option<Vec<u8>>,
    pos: [i32; 2],
    heading: f32,
    focus: Option<[i32; 2]>,
    bounds: [i32; 4],
    visible: bool,
    orbit: [f32; 2],
    height_offset: f32,
    direction: u32,
    distance: f32,
    links: Vec<[u32; 2]>,
    signs: Vec<Sign>,
    registered: Vec<u32>,
    drift: f32,
    walks: Vec<Walk>,
    player_marker: Option<Arc<Marker>>,
    extras: Vec<(Vec<u8>, u64)>,
}
impl World {
    fn parse(bytes: &[u8], ground: Vec<u8>) -> R<Self> {
        if bytes.len() < 24 || u(bytes, 0) != 0x10005 {
            return Err(error("unsupported 3DM header"));
        }
        let [w, h, n, links, regions] = [4, 8, 12, 16, 20].map(|i| u(bytes, i) as usize);
        if w == 0 || h == 0 || w > 512 || h > 512 || n > 4096 || links > 4096 || regions > 4096 {
            return Err(error("3DM dimensions"));
        }
        let split = 24 + n * 1040;
        let area = split + links * 268;
        let grid = area + regions * 288;
        if bytes.len() != grid + w * h * 400 {
            return Err(error("3DM size"));
        }
        let mut objects = vec![];
        for b in bytes[24..split].chunks_exact(1040) {
            let end = b[..1024]
                .iter()
                .position(|v| *v == 0)
                .ok_or_else(|| error("object name"))?;
            let pos = [1024, 1028, 1032].map(|i| f(b, i));
            if !pos.iter().all(|v| v.is_finite()) {
                return Err(error("object position"));
            }
            objects.push(Object {
                name: b[..end].to_vec(),
                pos,
                angle: (u(b, 1036) as i32 as f32).to_radians(),
                id: 0,
                enabled: true,
                interactive: true,
                turnable: true,
                previous: None,
                clip: None,
                marker: None,
            });
        }
        for b in bytes[split..area].chunks_exact(268) {
            let obj = objects
                .get_mut(u(b, 0) as usize)
                .ok_or_else(|| error("object index"))?;
            obj.id = u(b, 4);
        }
        let events = bytes[area..grid]
            .chunks_exact(288)
            .map(|b| Region {
                id: u(b, 0),
                from: [cell(f(b, 4)), cell(f(b, 12))],
                to: [cell(f(b, 16)), cell(f(b, 24))],
            })
            .collect();
        let width = w as i32 * 20;
        let height = h as i32 * 20;
        Ok(Self {
            width,
            height,
            solid: bytes[grid..].to_vec(),
            objects,
            events,
            models: Models::default(),
            ground,
            sky: None,
            pos: [0; 2],
            focus: None,
            heading: 0.,
            bounds: [0, 0, width - 1, height - 1],
            visible: true,
            orbit: [0., 60.],
            height_offset: 0.,
            direction: 0,
            distance: 11.6,
            links: vec![],
            drift: 0.,
            signs: vec![],
            walks: vec![],
            registered: vec![],
            player_marker: None,
            extras: vec![],
        })
    }
    fn walkable(&self, [x, y]: [i32; 2]) -> bool {
        x >= 0
            && y >= 0
            && x < self.width
            && y < self.height
            && self.solid[(x + self.width * y) as usize] == 0
    }
    fn draw(&self, e: &mut Engine) -> R {
        let [x, z] = self.focus.unwrap_or(self.pos).map(coord);
        let z = z + self.drift;
        let [yaw, pitch] = self.orbit.map(f32::to_radians);
        let radius = self.distance * pitch.cos();
        let mut scene = Scene {
            camera: Camera {
                lens: Lens::Perspective {
                    degrees: 43.,
                    aspect: 4. / 3.,
                },
                transform: Transform {
                    position: [
                        x + radius * yaw.sin(),
                        self.height_offset + self.distance * pitch.sin(),
                        -z + radius * yaw.cos(),
                    ],
                    rotation: [0.; 3],
                    scale: [1.; 3],
                },
                target: Some([x, self.height_offset, -z]),
                near: 0.1,
                far: 160.,
            },
            objects: vec![],
            lights: vec![],
            clear: e.own.remakes.dk4.clear.unwrap_or([112, 153, 188, 255]),
        };
        let mut place = |name: &[u8], pos, angle| self.models.place(&mut scene, name, pos, angle);
        place(&self.ground, [0.; 3], 0.);
        if let Some(name) = &self.sky {
            place(name, [0.; 3], 0.)
        }

        if self.visible {
            place(
                b"c_cake_a.x",
                [coord(self.pos[0]), 0., coord(self.pos[1])],
                self.heading,
            )
        }
        for (name, start) in &self.extras {
            self.models
                .pose(&mut scene, name, [0.; 3], 0., Some((0, *start)), e.now())?;
        }
        for sign in &self.signs {
            let [x, y, z] = sign.at;
            sign.marker.place(
                &mut scene,
                e.now(),
                [coord(x), y as f32 * 0.1, coord(z)],
                yaw,
            );
        }
        if self.visible
            && let Some(mark) = &self.player_marker
        {
            mark.place(
                &mut scene,
                e.now(),
                [coord(self.pos[0]), 0., coord(self.pos[1])],
                yaw,
            );
        }
        for obj in self.objects.iter().filter(|o| o.enabled) {
            self.models
                .pose(&mut scene, &obj.name, obj.pos, obj.angle, obj.clip, e.now())?;
            if let Some(marker) = &obj.marker {
                marker.place(&mut scene, e.now(), obj.pos, yaw);
            }
        }
        e.draw_scene(&scene, [800, 600])
    }
    async fn play(&mut self, e: &mut Engine) -> R<u32> {
        // The introductory pan can hide the walking model. Restore it
        // when control passes from scripted movement to the player.
        self.visible = true;
        self.models.load(e, b"c_cake_a.x")?;
        self.draw(e)?;
        e.gfx.cover(None);
        let animated = !self.signs.is_empty()
            || self.player_marker.is_some()
            || !self.extras.is_empty()
            || self
                .objects
                .iter()
                .any(|o| o.enabled && (o.marker.is_some() || o.clip.is_some()));
        let mut last = e.now();
        loop {
            e.peek().await?;
            let [x, z] = self.pos;
            let mut dx = i32::from(e.held(Key::Right)) - i32::from(e.held(Key::Left));
            let mut dz = i32::from(e.held(Key::Up)) - i32::from(e.held(Key::Down));
            if e.held(Key::Enter) || e.held(Key::Space) {
                let (mx, my) = e.pointer();
                let mouse = e.buttons()[0];
                if let Some(obj) = self
                    .objects
                    .iter()
                    .filter(|o| o.id != 0 && o.enabled && o.interactive)
                    .find(|o| {
                        let a = cell(o.pos[0]) - x;
                        let b = cell(o.pos[2]) - z;
                        a.abs() < 19
                            && b.abs() < 19
                            && (!mouse
                                || ((mx - 400 - a * 64 / 10).abs() < 64
                                    && (my - 255 + b * 55 / 10).abs() < 90))
                    })
                {
                    e.wait_up(Key::Enter).await?;
                    e.wait_up(Key::Space).await?;
                    return Ok(obj.id);
                }
                if mouse {
                    dx = (mx - 400).clamp(-25, 25) / 25;
                    dz = (300 - my).clamp(-25, 25) / 25;
                }
            }
            if dx == 0 && dz == 0 {
                if animated && e.now().saturating_sub(last) >= 32 {
                    self.draw(e)?;
                    last = e.now();
                }
                continue;
            }
            self.focus = None;
            self.heading = (dx as f32).atan2(dz as f32);
            for _ in 0..3 {
                let [x, z] = self.pos;
                if self.walkable([x + dx, z]) {
                    self.pos[0] += dx;
                }
                if self.walkable([self.pos[0], z + dz]) {
                    self.pos[1] += dz;
                }
                for region in &self.events {
                    if (0..2).all(|i| (region.from[i]..=region.to[i]).contains(&self.pos[i]))
                        && !(0..2).all(|i| (region.from[i]..=region.to[i]).contains(&[x, z][i]))
                    {
                        return Ok(region.id);
                    }
                }
            }
            if self.pos != [x, z] {
                self.draw(e)?;
            }
        }
    }
}

pub(in crate::games::remakes) async fn dispatch(e: &mut Engine, p: &Params) -> R<bool> {
    let op = p.n(1);
    if op == 0 {
        let bytes = e.files.data(p.s(2)).ok_or_else(|| {
            error(format!(
                "{} / {}",
                e.files.decode(p.s(2)),
                e.files.decode(p.s(3))
            ))
        })?;
        let mut map = World::parse(&bytes, p.s(3).to_vec())?;
        map.models.load(e, &map.ground)?;
        for obj in &map.objects {
            if !map.models.meshes.contains_key(&obj.name) {
                e.peek().await?;
                map.models.load(e, &obj.name)?;
            }
        }
        e.own.remakes.dk4.world = Some(map);
        return Ok(true);
    }
    if matches!(op, 13 | 14 | 48) {
        e.own.remakes.dk4.clear = Some(if op == 48 {
            [107, 92, 168, 255]
        } else if op == 13 {
            [36, 31, 56, 255]
        } else {
            [255; 4]
        });
        return Ok(true);
    }
    if op == 115 {
        if let Some(map) = e.own.remakes.dk4.world.as_mut() {
            map.drift = 0.;
        }
        return Ok(true);
    }
    if op == 37 {
        e.own.remakes.dk4.town_objects = None;
        e.own.remakes.dk4.camera = Default::default();
    }
    if matches!(op, 2 | 37) {
        e.own.remakes.dk4.world = None;
        return Ok(true);
    }
    let Some(mut map) = e.own.remakes.dk4.world.take() else {
        return Ok(false);
    };
    // 0x4ce220 saves the first value of each independent camera channel.
    // Scripts may change maps between a move and its matching restore.
    let previous = &mut e.own.remakes.dk4.camera;
    if matches!(op, 100 | 104 | 105 | 110 | 111) {
        previous
            .target
            .get_or_insert((map.focus, map.height_offset));
    }
    if matches!(op, 102 | 104 | 105) {
        previous.orbit.get_or_insert(map.orbit);
    }
    if matches!(op, 107 | 112) {
        previous.distance.get_or_insert(map.distance);
    }
    let mut handled = true;
    let mut draw = false;
    match op {
        1 => {
            let answer = map.play(e).await?;
            e.m.set_word(21, answer);
        }
        3 => {
            map.pos = [p.i(2), p.i(3)];
        }
        4 => {
            map.heading = match p.i(2) {
                1 => -90f32,
                2 => 180.,
                3 => 90.,
                10 => -135.,
                11 => -45.,
                12 => 45.,
                13 => 135.,
                _ => 0.,
            }
            .to_radians()
        }
        5 => {
            for obj in &mut map.objects {
                if obj.id == p.n(2) {
                    obj.interactive = p.n(3) != 0;
                    obj.enabled = p.or(4, p.n(3)) != 0;
                }
            }
        }
        6 | 7 => {
            for obj in &mut map.objects {
                if obj.id == p.n(2) {
                    obj.pos[0] = coord(p.i(3));
                    obj.pos[2] = coord(p.i(if op == 7 { 5 } else { 4 }));
                    if op == 7 {
                        obj.pos[1] = p.i(4) as f32 / 10.;
                    }
                }
            }
        }
        8 | 39 => {
            if let Some(obj) = map.objects.iter().find(|o| o.id == p.n(2)) {
                let walk = Walk {
                    id: Some(obj.id),
                    from: [obj.pos[0], obj.pos[2]],
                    to: [coord(p.i(3)), coord(p.i(4))],
                    ms: duration(e, p.n(5)),
                };
                map.walk(e, vec![walk]).await?;
            }
        }
        19 => map.walks.push(Walk {
            id: Some(p.n(2)),
            from: [coord(p.i(3)), coord(p.i(4))],
            to: [coord(p.i(5)), coord(p.i(6))],
            ms: duration(e, p.n(7)),
        }),
        20 => {
            let walks = std::mem::take(&mut map.walks);
            map.walk(e, walks).await?;
        }
        9 => {
            e.own.remakes.dk4.town_objects = Some(Snapshot {
                ground: map.ground.clone(),
                solid: map.solid.clone(),
                objects: map.objects.clone(),
                links: map.links.clone(),
                signs: map.signs.clone(),
                registered: map.registered.clone(),
            });
        }
        10 => {
            if let Some(saved) = &e.own.remakes.dk4.town_objects
                && saved.ground.eq_ignore_ascii_case(&map.ground)
            {
                for o in &saved.objects {
                    map.models.load(e, &o.name)?;
                    if let Some((clip, _)) = o.clip {
                        map.models.motion(e, &o.name, clip)?;
                    }
                }
                if saved.solid.len() != map.solid.len() {
                    return Err(error("saved town grid size"));
                }
                map.solid.clone_from(&saved.solid);
                map.objects.clone_from(&saved.objects);
                map.signs.clone_from(&saved.signs);
                map.registered.clone_from(&saved.registered);
                map.links.clone_from(&saved.links);
            }
        }
        15 => {
            for obj in map.objects.iter_mut().filter(|o| o.id == p.n(2)) {
                obj.angle = (p.i(3) as f32).to_radians();
            }
        }
        16 => {
            let name = p.s(3);
            map.models.load(e, name)?;
            for o in map.objects.iter_mut().filter(|o| o.id == p.n(2)) {
                o.name = name.to_vec();
                o.enabled = true;
                o.interactive = false;
                o.angle = (p.i(4) as f32).to_radians();
                o.clip = None;
                o.previous = None;
            }
        }
        23 => map.drift = -0.04,
        24 => {
            for o in map.objects.iter_mut().filter(|o| o.id == p.n(2)) {
                o.turnable = p.n(3) != 0;
            }
        }
        25 => {
            let name = p.s(2);
            map.models.load(e, name)?;
            map.models.motion(e, name, 0)?;
            map.extras.push((name.to_vec(), e.now()));
        }
        26 | 27 => map.turn(e, p.n(2), op == 27).await?,
        29 => {
            let marker = Arc::new(Marker::load(e, p.s(2), p.i(6) as f32 * 0.1)?);
            map.signs.push(Sign {
                at: [p.i(3), p.i(4), p.i(5)],
                marker,
            });
            draw = true;
        }
        30 => {
            map.player_marker = Some(Arc::new(Marker::load(
                e,
                p.s(3),
                (p.i(2) / 2) as f32 * 0.1,
            )?));
            draw = true;
        }
        31 => {
            map.player_marker = None;
            draw = true;
        }
        35 => {
            let at = [p.i(2), p.i(3), p.i(4)];
            if let Some(i) = map.signs.iter().position(|s| s.at == at) {
                map.signs.remove(i);
            }
            draw = true;
        }
        38 => {
            for o in map.objects.iter_mut().filter(|o| o.id == p.n(2)) {
                let clip = p.n(3) as usize;
                map.models.motion(e, &o.name, clip)?;
                o.clip = Some((clip, e.now()));
            }
            draw = true;
        }
        43 => {
            if !map.registered.contains(&p.n(2)) {
                map.registered.push(p.n(2));
            }
        }
        46 | 47 => {
            e.play_effect(b"skl_teleport.wav", 4);
            for o in map.objects.iter_mut().filter(|o| o.id == p.n(2)) {
                o.enabled = op == 47;
                o.interactive = o.enabled;
            }
            draw = true;
        }
        32 => {
            let mark = Arc::new(Marker::load(e, p.s(4), (p.i(3) / 2) as f32 * 0.1)?);
            for obj in map.objects.iter_mut().filter(|o| o.id == p.n(2)) {
                obj.marker = Some(mark.clone());
            }
            draw = true;
        }
        33 => {
            for obj in map.objects.iter_mut().filter(|o| o.id == p.n(2)) {
                obj.marker = None;
            }
        }
        44 => {
            let pair = [p.n(2), p.n(3)];
            if !map.links.contains(&pair) {
                map.links.push(pair);
            }
        }
        201 => {
            let snapshot = Snapshot::load(e, &map, p.n(2))?;
            e.own.remakes.dk4.town_objects = Some(snapshot);
        }
        102 => {
            map.orbit = [
                p.i(2) as f32 * if p.n(3) == 1 { -1. } else { 1. },
                (p.i(4) as f32 * if p.n(5) == 1 { -1. } else { 1. }).clamp(-89., 89.),
            ];
            draw = true;
        }
        101 => {
            if let Some((focus, height)) = previous.target.take() {
                map.focus = focus;
                map.height_offset = height;
            }
            draw = true;
        }
        103 | 106 => {
            if let Some(saved) = previous.orbit.take() {
                map.orbit = saved;
            }
            draw = true;
        }
        107 | 112 => {
            let amount = p.i(2) as f32;
            map.distance =
                (map.distance + if op == 107 { amount } else { -amount }).clamp(1., 100.);
            draw = true;
        }
        108 => {
            if let Some(saved) = previous.distance.take() {
                map.distance = saved;
            }
            draw = true;
        }
        111 => {
            map.height_offset += p.i(2) as f32;
            draw = true;
        }
        113 if p.n(2) < 4 => {
            map.direction = p.n(2);
            map.orbit[0] = [0., 90., 180., -90.][map.direction as usize];
            draw = true;
        }
        114 => e.m.set_word(3, map.direction),
        11 | 12 => {
            if p.n(5) == 1 {
                map.focus = None;
            } else if map.focus.is_none() {
                map.focus = Some(map.pos);
            }
            let walk = Walk {
                id: None,
                from: map.pos.map(coord),
                to: [coord(p.i(2)), coord(p.i(3))],
                ms: u64::from(p.n(4)) * 1000,
            };
            map.walk(e, vec![walk]).await?;
        }
        110 => {
            map.focus = None;
            draw = true;
        }
        18 => {
            map.visible = p.n(2) != 0;
            if map.visible {
                map.models.load(e, b"c_cake_a.x")?;
            }
        }
        34 => {
            let mut name = p.s(2).to_vec();
            name.extend_from_slice(b".x");
            map.models.load(e, &name)?;
            map.sky = Some(name);
        }
        100 | 104 | 105 => {
            let [a, b, c, d] = map.bounds;
            map.focus = Some([p.i(2).clamp(a, c), p.i(3).clamp(b, d)]);
            if op == 104 {
                map.orbit = [p.i(4) as f32, p.i(5).clamp(-89, 89) as f32];
            }
            if op == 105 {
                map.orbit = [p.i(4) as f32, p.i(6).clamp(-89, 89) as f32];
            }
            draw = true;
        }
        109 => {
            let b = [p.i(2), p.i(3), p.i(4), p.i(5)];
            if b[0] > b[2] || b[1] > b[3] {
                return Err(error("camera bounds"));
            }
            map.bounds = b;
        }
        _ => handled = false,
    }
    if draw {
        map.draw(e)?;
    }
    e.own.remakes.dk4.world = Some(map);
    Ok(handled)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grid_begins_after_scene_objects_links_and_regions() {
        let mut bytes = Vec::new();
        for field in [0x10005u32, 2, 1, 1, 1, 1] {
            bytes.extend(field.to_le_bytes());
        }
        bytes.resize(24 + 1040 + 268 + 288 + 800, 0);
        *bytes.last_mut().unwrap() = 1;
        let map = World::parse(&bytes, vec![]).unwrap();
        assert!(map.walkable([38, 19]));
        assert!(!map.walkable([39, 19]));
        assert!(!map.walkable([40, 0]));
        assert!(!map.walkable([0, -1]));
        bytes.pop();
        assert!(World::parse(&bytes, vec![]).is_err());
    }
}

// 0x42bc20 constructs five repeating sections for the opening and ending.
pub(super) struct Road {
    models: Models,
    z: f32,
    companion: Option<bool>,
    clip: Option<(usize, u64)>,
    marker: Option<Marker>,
}
const ROAD: [&[u8]; 6] = [
    b"22ending.x",
    b"22ending_obj.x",
    b"22ending_sky.x",
    b"22ending_tree.x",
    b"c_cake_c.x",
    b"c_nata_c.x",
];
impl Road {
    fn draw(&self, e: &mut Engine) -> R {
        let z = self.z;
        let mut scene = Scene {
            camera: Camera {
                lens: Lens::Perspective {
                    degrees: 43.,
                    aspect: 4. / 3.,
                },
                transform: Transform {
                    position: [0., 2., -z - 6.],
                    rotation: [0.; 3],
                    scale: [1.; 3],
                },
                target: Some([0., 1., -z]),
                near: 0.1,
                far: 160.,
            },
            objects: vec![],
            lights: vec![],
            clear: [255; 4],
        };
        self.models.place(&mut scene, ROAD[2], [0., 2., z], 0.);
        for i in -3..=1 {
            let pos = [0., 0., (z / 10.).round() * 10. + i as f32 * 10.];
            for name in &ROAD[..2] {
                self.models.place(&mut scene, name, pos, 0.);
            }
        }
        self.models.pose(
            &mut scene,
            ROAD[4],
            [0., 0., z],
            std::f32::consts::PI,
            self.clip,
            e.now(),
        )?;
        if let Some(ending) = self.companion {
            self.models.place(&mut scene, ROAD[3], [-3.5, 0., -40.], 0.);
            self.models.place(
                &mut scene,
                ROAD[5],
                [if ending { -3.2 } else { -2.5 }, 0., -40.],
                -std::f32::consts::FRAC_PI_2,
            );
        }
        if let Some(marker) = &self.marker {
            marker.place(&mut scene, e.now(), [0., 0., z], std::f32::consts::PI);
        }
        e.draw_scene(&scene, [800, 600])
    }
}
pub(in crate::games::remakes) async fn cinematic(e: &mut Engine, p: &Params) -> R<bool> {
    let op = p.n(1);
    if op == 0 {
        let mut models = Models::default();
        for name in ROAD {
            e.peek().await?;
            models.load(e, name)?;
        }
        e.own.remakes.dk4.road = Some(Road {
            models,
            z: -9.,
            companion: None,
            clip: None,
            marker: None,
        });
        return Ok(true);
    }
    if op == 1 {
        e.own.remakes.dk4.road = None;
        return Ok(true);
    }
    let Some(mut road) = e.own.remakes.dk4.road.take() else {
        return Ok(false);
    };
    let mut handled = true;
    match op {
        3 => {
            road.models.motion(e, ROAD[4], p.u(2))?;
            road.clip = Some((p.u(2), e.now()));
            road.draw(e)?;
        }
        2 | 4 => {
            let to = if op == 4 {
                -20.
            } else {
                road.z - p.n(2).min(10000) as f32
            };

            let start = e.now();
            let from = road.z;
            while road.z > to {
                road.draw(e)?;
                e.peek().await?;
                if e.any_held(&[Key::Ctrl, Key::Enter, Key::Cancel]) {
                    break;
                }
                road.z = from - e.now().saturating_sub(start) as f32 * 0.01;
            }
            road.z = to;

            road.draw(e)?;
        }
        5 => {
            road.marker = Some(Marker::load(e, p.s(2), 0.)?);
            road.draw(e)?;
        }
        7 => {
            road.companion = Some(p.n(2) != 0);
            road.draw(e)?;
        }
        _ => handled = false,
    }
    e.own.remakes.dk4.road = Some(road);
    Ok(handled)
}
