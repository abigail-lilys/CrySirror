//! Util 10000. Stage data (4c1270) is a stream of tagged records.
//! 47d710 calls the stage MES twice before opening the deployment panel.
use super::*;
mod deploy;

#[derive(Clone, Copy)]
struct Unit {
    enemy: bool,
    id: u16,
    cell: [u8; 2],
}
struct Field {
    shape: [usize; 2],
    cells: Vec<[u8; 10]>,
    turn_limit: u8,
    units: Vec<Unit>,
}
fn take<'a>(data: &mut &'a [u8], n: usize) -> R<&'a [u8]> {
    let (v, rest) = data
        .split_at_checked(n)
        .ok_or_else(|| error("truncated stage data"))?;
    *data = rest;
    Ok(v)
}
impl Field {
    fn parse(grid: &[u8], mut data: &[u8], difficulty: u8, removed: &[u8]) -> R<Self> {
        if grid.len() < 12 || u(grid, 0) != 0 {
            return Err(error("stage version"));
        }
        let [w, h] = [4, 8].map(|i| u(grid, i) as usize);
        if !(1..=40).contains(&w) || !(1..=40).contains(&h) || grid.len() != 12 + w * h * 10 {
            return Err(error("stage dimensions"));
        }
        let cells = grid[12..]
            .chunks_exact(10)
            .map(|c| c.try_into().unwrap())
            .collect();
        let mut units = vec![];
        let mut guest = 0;
        let mut header = false;
        let mut turn_limit = 0;
        loop {
            let tag = take(&mut data, 1)?[0];
            match tag {
                0 if !header => {
                    let d = take(&mut data, 44)?;
                    turn_limit = *d
                        .get(40 + usize::from(difficulty))
                        .ok_or_else(|| error("stage difficulty"))?;
                    header = true;
                }
                1 => {
                    take(&mut data, 10)?;
                }
                10 | 11 | 100 | 101 if header => {
                    let b = take(&mut data, 72)?;
                    if b[2] != difficulty {
                        continue;
                    }
                    if tag == 101 {
                        let gone = removed.get(guest).copied().unwrap_or(0) != 0;
                        guest += 1;
                        if gone || b[3] == 0 {
                            continue;
                        }
                    }
                    // 11 and type-0 guests register events without creating a unit.
                    if tag == 11 {
                        continue;
                    }
                    let id = if tag == 100 {
                        0
                    } else {
                        u16::from_le_bytes([b[0], b[1]])
                    };
                    let cell = [b[4], b[5]];
                    if cell[0] >= 40 || cell[1] >= 40 {
                        return Err(error("stage unit coordinates"));
                    }
                    units.push(Unit {
                        enemy: tag == 10,
                        id,
                        cell,
                    });
                }
                // Stage 01 contains a second block beyond the terminator.
                255 if header => break,
                _ => return Err(error(format!("stage record {tag}"))),
            }
        }
        Ok(Self {
            shape: [w, h],
            cells,
            units,
            turn_limit,
        })
    }
    fn active(&self, enemy: bool, id: u32) -> bool {
        self.units
            .iter()
            .any(|u| u.enemy == enemy && u32::from(u.id) == id)
    }
    fn spawn(&self, tag: u8) -> Option<[u8; 2]> {
        let i = self.cells.iter().position(|v| v[0] != 0 && v[2] == tag)?;
        Some([(i % self.shape[0]) as u8, (i / self.shape[0]) as u8])
    }
    fn valid(&self, [x, y]: [usize; 2]) -> bool {
        x < self.shape[0] && y < self.shape[1] && self.cells[x + y * self.shape[0]][0] != 0
    }
}

pub(in crate::games::remakes::dk4) struct Stage {
    field: Field,
    models: Models,
    ground: Vec<u8>,
    sky: Vec<u8>,
    origin: [f32; 2],
    focus: [f32; 2],
    yaw: f32,
    show_icons: bool,
    banner: Option<(crate::gfx::Surface, bool)>,
}
impl Stage {
    fn load(e: &Engine, n: u8) -> R<Self> {
        let read = |ext: &str| {
            let name = format!("stage{n:02}.{ext}");
            e.files.data(name.as_bytes()).ok_or_else(|| error(name))
        };
        let field = Field::parse(
            &read("stage")?,
            &read("dat")?,
            e.m.u8(1036),
            &e.m.raw[1073..1178],
        )?;
        let ground = format!("b_map{n:02}.x").into_bytes();
        let sky = format!("b_map{n:02}_sky.x").into_bytes();
        let area = format!(
            "b_map{:02}_area.x",
            if (16..=30).contains(&n) { n - 15 } else { n }
        );
        let mut models = Models::default();
        models.load(e, &ground)?;
        models.load(e, &sky)?;
        // 461140 measures four-unit squares from the area mesh bounds.
        let bytes = e
            .files
            .raw(Kind::Data, area.as_bytes())
            .ok_or_else(|| error(&area))?;
        let area = DirectXAsset::bind_mesh(&bytes).map_err(error)?;
        let mut origin = [f32::INFINITY; 2];
        for (v, _) in area.skin(None, 0.).map_err(error)?.iter().flatten() {
            origin[0] = origin[0].min(v[0]);
            origin[1] = origin[1].min(v[2]);
        }
        if !origin.iter().all(|n| n.is_finite()) {
            return Err(error("stage area mesh"));
        }
        Ok(Self {
            field,
            models,
            ground,
            sky,
            origin,
            focus: [0.; 2],
            yaw: 0.,
            show_icons: true,
            banner: None,
        })
    }
    fn draw(&mut self, e: &mut Engine) -> R {
        let center = |[x, z]: [f32; 2]| {
            [
                self.origin[0] + x * 4. + 2.,
                0.,
                self.origin[1] + z * 4. + 2.,
            ]
        };
        let [x, _, z] = center(self.focus);
        let yaw = self.yaw.to_radians();
        let r = 25. * std::f32::consts::FRAC_1_SQRT_2;
        let mut scene = Scene {
            camera: Camera {
                lens: Lens::Perspective {
                    degrees: 43.,
                    aspect: 4. / 3.,
                },
                transform: Transform {
                    position: [x + r * yaw.sin(), r, -z + r * yaw.cos()],
                    rotation: [0.; 3],
                    scale: [1.; 3],
                },
                target: Some([x, 0., -z]),
                near: 0.1,
                far: 300.,
            },
            objects: vec![],
            lights: vec![],
            clear: e.own.remakes.dk4.clear.unwrap_or([116, 194, 255, 255]),
        };
        self.models.place(&mut scene, &self.sky, [0.; 3], 0.);
        self.models.place(&mut scene, &self.ground, [0.; 3], 0.);
        if self.show_icons {
            for unit in &self.field.units {
                if !self.field.valid(unit.cell.map(usize::from)) {
                    continue;
                }
                let [x, _, z] = center(unit.cell.map(f32::from));
                scene.objects.push(Primitive {
                    shape: Shape::Mesh(
                        vec![
                            [
                                ([x - 1., 0.25, -z], [0.; 2]),
                                ([x, 0.25, -z - 1.], [0.; 2]),
                                ([x + 1., 0.25, -z], [0.; 2]),
                            ],
                            [
                                ([x - 1., 0.25, -z], [0.; 2]),
                                ([x + 1., 0.25, -z], [0.; 2]),
                                ([x, 0.25, -z + 1.], [0.; 2]),
                            ],
                        ]
                        .into(),
                    ),
                    chain: vec![],
                    color: if unit.enemy {
                        [210, 42, 32]
                    } else {
                        [54, 120, 218]
                    },
                    lit: false,
                    texture: None,
                    opacity: 1.,
                });
            }
        }
        e.draw_scene(&scene, [800, 600])?;
        if let Some((sheet, second)) = &mut self.banner {
            let slot = e.gfx.surfaces.len();
            e.gfx.surfaces.push(std::mem::take(sheet));
            if !*second {
                e.gfx.copy_over(slot, rect(300, 0, 256, 40), 0, (272, 210));
            }
            e.gfx.copy_over(slot, rect(300, 48, 800, 88), 0, (0, 256));
            if *second {
                e.gfx.copy_over(slot, rect(300, 144, 800, 32), 0, (0, 355));
            }
            *sheet = e.gfx.surfaces.pop().unwrap();
        }
        Ok(())
    }
    async fn camera(&mut self, e: &mut Engine, p: &Params) -> R {
        let op = p.n(1);
        let from = self.focus;
        let to = if op == 7 {
            from
        } else {
            [p.i(2) as f32, p.i(3) as f32]
        };
        let angle = if op == 6 {
            self.yaw
        } else {
            p.i(if op == 7 { 2 } else { 4 }) as f32
        };
        let ms = match op {
            6 => p.n(4),
            7 => p.n(3),
            _ => 0,
        };
        let start = e.now();
        let yaw = self.yaw;
        loop {
            let t = if ms == 0 || e.any_held(&[Key::Ctrl, Key::Cancel, Key::Enter]) {
                1.
            } else {
                (e.now().saturating_sub(start) as f32 / ms as f32).min(1.)
            };
            self.focus = std::array::from_fn(|i| from[i] + (to[i] - from[i]) * t);
            self.yaw = yaw + (angle - yaw) * t;
            self.draw(e)?;
            if t >= 1. {
                return Ok(());
            }
            e.peek().await?;
        }
    }
}

// Util 23 at 42caf0. The challenge difficulty uses a separate title sheet.
pub(in crate::games::remakes) fn banner(e: &mut Engine, p: &Params) -> R<bool> {
    if e.own.remakes.dk4.battle.is_none() {
        return Ok(false);
    }
    let banner = match p.n(1) {
        0 => {
            let prefix = if e.m.u8(1036) == 3 {
                "MapTopCh"
            } else {
                "MapTop"
            };
            let name = format!("{prefix}{:02}.mmo", p.n(2));
            let pic = e.read_picture(name.as_bytes()).ok_or_else(|| error(name))?;
            let slot = e.gfx.surfaces.len();
            e.gfx.surfaces.push(crate::gfx::Surface::new(1400, 176, 0));
            e.gfx.draw(slot, &pic, 0, 0);
            Some((e.gfx.surfaces.pop().unwrap(), false))
        }
        1 => {
            let stage = e.own.remakes.dk4.battle.as_mut().unwrap();
            let Some((_, second)) = stage.banner.as_mut() else {
                return Err(error("missing MapTop"));
            };
            *second = true;
            return Ok(true);
        }
        2 => None,
        _ => return Ok(false),
    };
    let mut stage = e.own.remakes.dk4.battle.take().unwrap();
    stage.banner = banner;
    let result = stage.draw(e);
    e.own.remakes.dk4.battle = Some(stage);
    result.map(|_| true)
}
async fn begin(e: &mut Engine) -> R {
    if e.own.remakes.dk4.battle.is_some() {
        return e.fault("recursive DK4 battle");
    }
    let n = e.m.u8(1038) & 31;
    if n == 0 {
        return e.fault("invalid DK4 stage number");
    }
    if e.m.u8(4132) != 0 {
        return e.fault("DK4 battle resume");
    }
    let mut stage = Stage::load(e, n)?;
    for i in 0..28 {
        e.m.put(2628 + 40 * i, &[0]);
    }
    if matches!(n, 2 | 17)
        && let Some(cell) = stage.field.spawn(212)
    {
        stage.field.units.push(Unit {
            enemy: false,
            id: 7,
            cell,
        });
        e.m.put(2628 + 6 * 40, &[1]);
    }
    let count = stage.field.units.iter().filter(|u| u.enemy).count() as u8;
    e.m.put(1041, &[count, count]);
    e.m.put(1044, &[1]);
    e.m.put(4228, &[1]);
    e.m.put(1037, &[0]);
    e.m.put(1046, &[0]);
    e.own.remakes.dk4.battle = Some(stage);
    let name = format!("stage{n:02}.mes");
    let result = async {
        for phase in [10, 9] {
            e.answer_word(phase);
            e.call_script(name.as_bytes()).await?;
            if e.restart || e.is(e.p.flags.leave) {
                return Ok(());
            }
        }
        let mut stage = e
            .own
            .remakes
            .dk4
            .battle
            .take()
            .ok_or_else(|| error("missing battle state"))?;
        stage.deploy(e, n).await?;
        e.own.remakes.dk4.battle = Some(stage);
        e.m.put(1037, &[1]);
        e.peek().await?;
        e.fault("DK4 tactical action phase")
    }
    .await;
    e.own.remakes.dk4.battle = None;
    e.m.put(1044, &[0]);
    result
}
pub(in crate::games::remakes) async fn dispatch(e: &mut Engine, p: &Params) -> R<bool> {
    let op = p.n(1);
    if op == 0 {
        begin(e).await?;
        return Ok(true);
    }
    if matches!(op, 10 | 20) {
        return party::update(e, p);
    }
    let Some(mut stage) = e.own.remakes.dk4.battle.take() else {
        return Ok(false);
    };
    let result = match op {
        1 | 2 => {
            let id = if op == 2 && e.m.u8(1036) >= 2 {
                p.or(3, p.n(2))
            } else {
                p.n(2)
            };
            e.answer_word(stage.field.active(op == 2, id).into());
            Ok(true)
        }
        5 => {
            stage.show_icons = p.n(2) != 0;
            stage.draw(e).map(|_| true)
        }
        6..=8 => stage.camera(e, p).await.map(|_| true),
        _ => Ok(false),
    };
    e.own.remakes.dk4.battle = Some(stage);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stage_stream_selects_difficulty_and_stops_at_first_end() {
        let mut grid = vec![0; 22];
        grid[4] = 1;
        grid[8] = 1;
        grid[12] = 1;
        let mut d = vec![0; 45];
        for (kind, id, difficulty) in [
            (10, 3u16, 0),
            (10, 598, 2),
            (11, 31, 2),
            (100, 1, 2),
            (101, 2, 2),
        ] {
            d.push(kind);
            d.extend(id.to_le_bytes());
            d.extend([difficulty, 1]);
            d.resize(d.len() + 68, 0);
        }
        let end = d.len();
        d.extend([255, 99, 8]);
        let stage = Field::parse(&grid, &d, 2, &[1]).unwrap();
        assert!(stage.valid([0, 0]) && !stage.valid([0, 1]));
        assert!(stage.active(true, 598) && !stage.active(true, 3));
        assert!(stage.active(false, 0) && !stage.active(false, 2));
        assert!(!stage.active(true, 31));
        assert!(Field::parse(&grid, &d[..end], 2, &[]).is_err());
        assert!(Field::parse(&grid[..21], &d, 2, &[]).is_err());
    }
}
