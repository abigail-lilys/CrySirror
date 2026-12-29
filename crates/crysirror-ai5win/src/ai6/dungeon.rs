//! MP stores a 30x30 field. Opposite edges on adjacent cells coincide.
//! The edge high byte selects a material. The low byte carries collision.
use super::machine::Vm;
use crate::engine::{Engine, Key, Param, R};
use crysirror_scene::primitive_scene::{Camera, Lens, Primitive, Scene, Shape, Transform};
use crysirror_scene::vertex_animation::Triangle;
use crysirror_system35::Stop;
use std::collections::HashMap;

const DELTA: [[i32; 2]; 4] = [[0, 1], [1, 0], [0, -1], [-1, 0]];
#[derive(Default)]
pub(super) struct Dungeon {
    atlas: Option<u8>,
    tiles: Vec<[u16; 8]>,
    pos: [i32; 2],
    dir: usize,
    pending: bool,
    actors: HashMap<[i32; 2], Vec<u8>>,
    enemies: HashMap<u32, (Vec<u8>, u32, u32)>,
}
impl Dungeon {
    fn tile(&self, [x, y]: [i32; 2]) -> Option<&[u16; 8]> {
        if !(0..30).contains(&x) || !(0..30).contains(&y) {
            return None;
        }
        self.tiles.get((30 * y + x) as usize)
    }
    fn step(&mut self, back: bool) -> bool {
        let d = (self.dir + if back { 2 } else { 0 }) % 4;
        let Some(tile) = self.tile(self.pos) else {
            return false;
        };
        if tile[d] & 128 != 0 {
            return false;
        }
        let to = [self.pos[0] + DELTA[d][0], self.pos[1] + DELTA[d][1]];
        if self.tile(to).is_none() {
            return false;
        }
        self.pos = to;
        self.pending = true;
        true
    }
    // FLOOR00 replaces the actor in the line of sight before stepping back.
    fn remove_facing(&mut self) {
        let [dx, dy] = DELTA[self.dir];
        let mut pos = self.pos;
        for _ in 0..6 {
            let Some(tile) = self.tile(pos) else { break };
            if tile[self.dir] & 255 != 0 {
                break;
            }
            pos = [pos[0] + dx, pos[1] + dy];
            if self.actors.remove(&pos).is_some() {
                break;
            }
        }
    }
    fn motion(&mut self, op: u32) {
        match op {
            5 | 6 => {
                self.step(op == 6);
            }
            7 => self.dir = (self.dir + 1) % 4,
            8 => self.dir = (self.dir + 3) % 4,
            _ => unreachable!(),
        }
        self.pending = false;
    }
    pub(super) fn draw(&self, e: &mut Engine) -> R {
        let [cx, cy] = self.pos;
        let [dx, dy] = DELTA[self.dir];
        let eye = [
            cx as f32 - dx as f32 * 0.27,
            0.5,
            cy as f32 - dy as f32 * 0.27,
        ];
        let mut scene = Scene {
            camera: Camera {
                lens: Lens::Perspective {
                    degrees: 78.,
                    aspect: 4. / 3.,
                },
                transform: Transform {
                    position: eye,
                    rotation: [0.; 3],
                    scale: [1.; 3],
                },
                target: Some([(cx + dx) as f32, 0.5, (cy + dy) as f32]),
                near: 0.035,
                far: 11.,
            },
            objects: vec![],
            lights: vec![],
            clear: [0, 0, 0, 255],
        };
        let mut groups: [Vec<Triangle>; 8] = Default::default();
        let mut quad = |kind: usize, a, b, c, d| {
            // The Lxx07 atlas packs four floor/ceiling samples. The first
            // five atlases place a wall beside half a doorway.
            let [l, t, r, bottom] = if self.atlas.is_some() {
                match kind {
                    0 => [0.005, 0.505, 0.495, 0.995],
                    1 => [0.005, 0.005, 0.495, 0.495],
                    2 => [0.505, 0.505, 0.995, 0.995],
                    _ => [0.005, 0.005, 0.655, 0.995],
                }
            } else {
                [0., 0., 1., 1.]
            };
            groups[kind].extend([
                [(a, [l, t]), (b, [r, t]), (c, [r, bottom])],
                [(a, [l, t]), (c, [r, bottom]), (d, [l, bottom])],
            ]);
        };
        for y in cy - 10..=cy + 10 {
            for x in cx - 10..=cx + 10 {
                let Some(tile) = self.tile([x, y]) else {
                    continue;
                };
                let (x, y) = (x as f32, y as f32);
                for (h, k) in [(0., 0), (1., 1)] {
                    quad(
                        k,
                        [x - 0.5, h, y - 0.5],
                        [x + 0.5, h, y - 0.5],
                        [x + 0.5, h, y + 0.5],
                        [x - 0.5, h, y + 0.5],
                    );
                }
                for (i, [a, b]) in DELTA.iter().enumerate() {
                    if tile[i] & 0xff == 0 {
                        continue;
                    }
                    let (u, v) = (*a as f32 * 0.5, *b as f32 * 0.5);
                    let edge = |t: f32, h| [x + u + t * v, h, y + v - t * u];
                    quad(
                        if tile[i] & 128 != 0 {
                            2 + usize::from((tile[i] >> 8).clamp(1, 5))
                        } else {
                            2
                        },
                        edge(-1., 1.),
                        edge(1., 1.),
                        edge(1., 0.),
                        edge(-1., 0.),
                    );
                }
            }
        }
        for (kind, faces) in groups.into_iter().enumerate() {
            let name = if let Some(level) = self.atlas {
                let part = match kind {
                    0 | 1 => 7,
                    2 => 9,
                    _ => kind - 2,
                };
                format!("l{level:02}{part:02}.akb")
            } else {
                ["bfloor.akb", "d_top.akb", "wood.akb", "d_side.akb"][kind.min(3)].to_owned()
            };
            if faces.is_empty() {
                continue;
            }
            let texture = e.scene_texture(name.as_bytes())?;
            scene.objects.push(Primitive {
                shape: Shape::Mesh(faces.into()),
                chain: vec![],
                color: [255; 3],
                opacity: 1.,
                lit: false,
                texture: Some(texture),
            });
        }
        // The portraits registered by selector 10 face the viewer.
        for distance in 1..=6 {
            let x = cx + dx * distance;
            let y = cy + dy * distance;
            let Some(tile) = self.tile([x - dx, y - dy]) else {
                break;
            };
            if tile[self.dir] & 0xff != 0 {
                break;
            }
            if let Some(name) = self.actors.get(&[x, y]) {
                let p = |u: f32, h: f32| [x as f32 - dy as f32 * u, h, y as f32 + dx as f32 * u];
                let [a, b, c, d] = [p(-0.46, 0.92), p(0.46, 0.92), p(0.46, 0.), p(-0.46, 0.)];
                let faces = [
                    [(a, [0., 0.]), (b, [1., 0.]), (c, [1., 1.])],
                    [(a, [0., 0.]), (c, [1., 1.]), (d, [0., 1.])],
                ];
                scene.objects.push(Primitive {
                    shape: Shape::Mesh(faces.into()),
                    chain: vec![],
                    color: [255; 3],
                    opacity: 1.,
                    lit: false,
                    texture: Some(e.scene_texture(name)?),
                });
                break;
            }
        }
        e.draw_scene(&scene, [640, 480])?;
        e.gfx.cover(None);
        Ok(())
    }
    async fn event(&mut self, e: &mut Engine, params: &mut [Param]) -> R<u32> {
        let mut dirty = true;
        loop {
            if self.pending {
                self.pending = false;
                let event = self
                    .tile(self.pos)
                    .ok_or_else(|| Stop::Fault("AI6WIN floor position".into()))?[4];
                if event != 0 {
                    return Ok(event.into());
                }
            }
            if dirty {
                self.draw(e)?;
                dirty = false;
            }
            e.peek().await?;
            let Some(key) = [Key::Left, Key::Right, Key::Up, Key::Down, Key::Enter]
                .into_iter()
                .find(|&k| e.held(k))
            else {
                continue;
            };
            let action = if e.buttons()[0] {
                match e.pointer() {
                    (x, _) if x < 160 => Key::Left,
                    (x, _) if x > 480 => Key::Right,
                    (_, y) if y > 360 => Key::Down,
                    _ => Key::Up,
                }
            } else {
                key
            };
            match action {
                Key::Left => {
                    self.dir = (self.dir + 1) % 4;
                    dirty = true;
                }
                Key::Right => {
                    self.dir = (self.dir + 3) % 4;
                    dirty = true;
                }
                _ => dirty = self.step(matches!(action, Key::Down)),
            }
            params[22..25].clone_from_slice(
                &[self.pos[0] as u32, self.pos[1] as u32, self.dir as u32].map(Param::Number),
            );
            e.wait_up(key).await?;
        }
    }
}
impl Vm {
    pub(super) async fn floor(&mut self, e: &mut Engine) -> R {
        let op = self.num()?;
        match op {
            0 | 21 | 22 => {
                let name = if op == 21 {
                    b"TOWN.MP".to_vec()
                } else {
                    self.string()?
                };
                if op == 0 {
                    let _variant = self.num()?;
                }
                let Some(b) = e.files.data(&name).filter(|b| b.len() == 30 * 30 * 16) else {
                    return e.fault(format!("AI6WIN floor {}", e.files.decode(&name)));
                };
                self.dungeon.atlas = e
                    .files
                    .decode(&name)
                    .to_ascii_lowercase()
                    .strip_prefix("fl")
                    .and_then(|stem| {
                        stem.split(|c: char| !c.is_ascii_digit())
                            .next()?
                            .parse::<u8>()
                            .ok()
                    })
                    .filter(|n| (1..=6).contains(n));
                self.dungeon.tiles = b
                    .chunks_exact(16)
                    .map(|chunk| {
                        std::array::from_fn(|i| {
                            u16::from_le_bytes([chunk[i * 2], chunk[i * 2 + 1]])
                        })
                    })
                    .collect();
            }
            2 => self.dungeon = Dungeon::default(),
            3 | 12 | 13 => {
                // FLOOR08 writes a destination to the parameter bank before
                // requesting a warp without inline operands.
                let [x, y, d] = if op == 12 {
                    let Some([Param::Number(x), Param::Number(y), Param::Number(d)]) =
                        self.banks.params.get(22..25)
                    else {
                        return e.fault("AI6WIN warp parameters");
                    };
                    [*x, *y, *d]
                } else {
                    self.args()?
                };
                if x >= 30 || y >= 30 || d >= 4 || self.banks.params.len() < 25 {
                    return e.fault("AI6WIN floor coordinates");
                }
                self.dungeon.pos = [x as i32, y as i32];
                self.dungeon.dir = d as usize;
                self.dungeon.pending = op == 3;
            }
            4 => {
                if self.banks.params.len() < 25 || self.dungeon.tiles.is_empty() {
                    return e.fault("AI6WIN missing floor");
                }
                let event = self.dungeon.event(e, &mut self.banks.params).await?;
                self.push(event);
            }
            5..=8 => {
                let count = self.num()?;
                if count > 64 || self.banks.params.len() < 25 || self.dungeon.tiles.is_empty() {
                    return e.fault("AI6WIN scripted movement");
                }
                // FLOOR05C crosses an intermediate event square during a
                // scripted walk. Only interactive entry dispatches events.
                for _ in 0..count {
                    self.dungeon.motion(op);
                    self.banks.params[22..25].clone_from_slice(
                        &[
                            self.dungeon.pos[0] as u32,
                            self.dungeon.pos[1] as u32,
                            self.dungeon.dir as u32,
                        ]
                        .map(Param::Number),
                    );
                    self.dungeon.draw(e)?;
                    let mut start = e.now();
                    e.pace(&mut start, if e.held(Key::Ctrl) { 1 } else { 96 })
                        .await?;
                }
            }
            9 => {
                let facing = self.num()?;
                if facing >= 4 || self.banks.params.len() < 25 {
                    return e.fault("AI6WIN floor direction");
                }
                self.dungeon.dir = facing as usize;
                self.banks.params[24] = Param::Number(facing);
            }
            20 => {
                let [x, y] = self.args()?;
                self.dungeon.actors.remove(&[x as i32, y as i32]);
            }
            10 => {
                let pic = self.string()?;
                let [x, y] = self.args()?;
                if x >= 30 || y >= 30 {
                    return e.fault("AI6WIN actor position");
                }
                self.dungeon.actors.insert([x as i32, y as i32], pic);
            }
            11 => self.dungeon.remove_facing(),
            14 => {
                // Returning from combat must not redispatch the square.
                self.dungeon.pending = false;
                self.dungeon.draw(e)?;
            }
            15 | 16 => {
                // The trap scripts own the damage and audio. Approximate the
                // impact and recovery frames without changing the floor state.
                let old = e.gfx.covered();
                if op == 15 {
                    e.gfx.cover(Some((0x800000, 64)));
                } else {
                    e.gfx.cover(None);
                }
                let mut start = e.now();
                let wait = e
                    .pace(&mut start, if e.held(Key::Ctrl) { 1 } else { 64 })
                    .await;
                e.gfx.cover(old);
                wait?;
            }
            17 => self.dungeon.pending = true,
            19 => self.dungeon.actors.clear(),
            23 => {
                let ms = self.num()?;
                if ms > 600000 || self.dungeon.tiles.is_empty() {
                    return e.fault("AI6WIN town transition");
                }
                self.dungeon.draw(e)?;
                let mut start = e.now();
                e.pace(&mut start, u64::from(ms)).await?;
            }
            24 => {
                let name = self.string()?;
                let [i, v] = self.args()?;
                let Some(data) = e.files.data(&name).filter(|b| b.len() >= 24) else {
                    return e.fault(format!("AI6WIN enemy {}", e.files.decode(&name)));
                };
                let Some(Param::Number(index)) = self.banks.vars.get(4) else {
                    return e.fault("AI6WIN enemy index");
                };
                self.dungeon.enemies.insert(*index, (data, i, v));
            }
            25 => {
                let index = self.num()?;
                self.dungeon.enemies.remove(&index);
            }
            26 => {
                let _ = self.num()?;
            }
            27 => {
                self.banks.params.fill(Param::Number(0));
                self.dungeon = Dungeon::default();
            }
            _ => return e.fault(format!("AI6WIN floor {op}")),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scripted_walk_crosses_events_without_reentering_the_vm() {
        let mut d = Dungeon {
            tiles: vec![[0; 8]; 900],
            pos: [16, 22],
            dir: 3,
            ..Default::default()
        };
        d.tiles[22 * 30 + 15][4] = 7;
        for op in [5, 7, 5, 5, 5, 5, 5] {
            d.motion(op);
            assert!(!d.pending);
        }
        assert_eq!((d.pos, d.dir), ([15, 27], 0));
        d.motion(8);
        d.motion(6);
        assert_eq!((d.pos, d.dir), ([16, 27], 3));
    }
    #[test]
    fn walls_block_movement_and_doors_dispatch_once() {
        let mut d = Dungeon {
            tiles: vec![[0; 8]; 900],
            pos: [2, 1],
            dir: 3,
            ..Default::default()
        };
        d.tiles[32][3] = 0x281;
        assert!(!d.step(false));
        assert_eq!(d.pos, [2, 1]);
        assert!(!d.pending);
        d.tiles[32][3] = 0x4303;
        assert!(d.step(false));
        assert!(d.pending);
        assert_eq!(d.pos, [1, 1]);
        d.pos = [0, 1];
        assert!(!d.step(false));
    }
}

#[cfg(test)]
#[test]
fn actor_replacement_stops_at_walls_and_leaves_unrelated_actors() {
    let mut d = Dungeon {
        tiles: vec![[0; 8]; 900],
        pos: [2, 2],
        dir: 0,
        ..Default::default()
    };
    for p in [[2, 3], [2, 4], [3, 2]] {
        d.actors.insert(p, b"ACTOR.AKB".to_vec());
    }
    d.remove_facing();
    assert!(!d.actors.contains_key(&[2, 3]));
    assert_eq!(d.actors.len(), 2);
    d.tiles[2 + 30 * 2][0] = 1;
    d.remove_facing();
    assert_eq!(d.actors.len(), 2);
}
