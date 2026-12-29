//! Dungeons that the player walks through: DrawDungeon (Rance VI), DrawDungeon2
//! (Dungeons & Dolls), DrawDungeon14 (GALZOO Island) and DrawField (Pastel
//! Chime Continue). The picture is drawn on workers and becomes the sprite's.
mod field;
mod grid;
mod maze;
mod pastel;
mod plan;
#[cfg(test)]
mod tests;
mod textures;
mod view;

use super::{
    Answer, Desk, Outcome, Stop, float, int, nothing,
    solid::{self, Matrix, Texture},
    truth,
};
use anyhow::{Context, Result};
use grid::{Cell, EAST, Grid, NORTH, SOUTH, WEST, beside, walked};
use plan::Plan;
use std::{collections::BTreeMap, sync::Arc};
pub(super) use textures::members;
use textures::{Look, Sheet, Sounds, Things, dlf_member};
use view::{Camera, DRAW_ALL, Figure, Scene};

/// The library that a dungeon belongs to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Kind {
    First,
    Second,
    Fourteenth,
    Field,
}
const FIGURES: usize = 256;
/// How often a picture that moves by itself is drawn, in milliseconds.
const PACE: u64 = 33;

#[derive(Debug)]
struct Dungeon {
    kind: Kind,
    level: i32,
    size: [u32; 2],
    shown: bool,
    grid: Option<Arc<Grid>>,
    look: Option<Arc<Look>>,
    sounds: Option<Sounds>,
    plan: Option<Plan>,
    camera: Camera,
    player: [i32; 3],
    figures: Vec<Figure>,
    objects: u32,
    signs: bool,
    shades: bool,
    /// The height of waves over the picture, when there are any.
    wave: Option<f32>,
    /// The picture is out of date, or is being drawn at this moment.
    stale: bool,
    drawing: Option<Scene>,
    drawn_at: u64,
}
impl Dungeon {
    fn new(kind: Kind, size: [u32; 2]) -> Self {
        Self {
            kind,
            level: 0,
            size,
            shown: false,
            grid: None,
            look: None,
            sounds: None,
            plan: (kind != Kind::Fourteenth).then(|| Plan::new(kind)),
            camera: Camera {
                at: [0.; 3],
                turn: [0.; 2],
                lens: [
                    60f32.to_radians(),
                    size[0] as f32 / size[1] as f32,
                    0.5,
                    100.,
                ],
            },
            player: [0; 3],
            figures: vec![Figure::default(); if kind == Kind::Field { FIGURES } else { 0 }],
            objects: DRAW_ALL,
            signs: true,
            shades: true,
            wave: None,
            stale: true,
            drawing: None,
            drawn_at: 0,
        }
    }
    fn loaded(&self) -> bool {
        self.grid.is_some() && self.look.is_some()
    }
    fn grid_mut(&mut self) -> Option<&mut Grid> {
        self.stale = true;
        self.grid.as_mut().map(Arc::make_mut)
    }
    fn cell(&self, at: [i32; 3]) -> Option<&Cell> {
        self.grid.as_ref()?.get(at)
    }
    /// Changes a cell, and what the map shows of it when `mapped`.
    fn change(&mut self, at: [i32; 3], mapped: bool, change: impl FnOnce(&mut Cell)) {
        let Some(cell) = self.grid_mut().and_then(|g| g.get_mut(at)) else {
            return;
        };
        change(cell);
        if let (true, Some(grid), Some(plan)) = (mapped, &self.grid, &mut self.plan) {
            plan.draw(self.kind, grid, at);
        }
    }
    fn begin_plan(&mut self, desk: &Desk<'_>) -> Result<()> {
        if let (Some(grid), Some(plan)) = (&self.grid, &mut self.plan) {
            plan.take_symbols(|sprite| desk.sprite(sprite))?;
            plan.begin(self.kind, grid)?;
        }
        Ok(())
    }
    fn reveal(&mut self, at: [i32; 3], old: bool) {
        if let (Some(grid), Some(plan)) = (&self.grid, &mut self.plan) {
            plan.reveal(self.kind, grid, at, old);
        }
    }
    fn set_grid(&mut self, grid: Grid, desk: &Desk<'_>) -> Result<()> {
        self.grid = Some(Arc::new(grid));
        self.stale = true;
        self.begin_plan(desk)
    }
    fn walk(&mut self, at: [i32; 3], walked: bool) {
        let kind = self.kind;
        if self.cell(at).is_none() {
            return;
        }
        if !walked {
            self.change(at, false, |cell| cell.walked = 0);
            if let (Some(grid), Some(plan)) = (&self.grid, &mut self.plan) {
                plan.hide(grid, at);
            }
            return;
        }
        self.change(at, false, |cell| {
            cell.walked = if kind == Kind::Second { 3 } else { 1 }
        });
        self.reveal(at, false);
        for side in [WEST, EAST, SOUTH, NORTH] {
            let near = beside(at, side);
            let floor = self.cell(near).map(|c| c.floor >= 0);
            // The first kind shows the rock beside a way, the second where ways lead.
            let mark = match (kind, floor) {
                (Kind::First, Some(false)) => 1,
                (Kind::Second, Some(true)) => 2,
                _ => continue,
            };
            self.change(near, false, |cell| {
                cell.walked = if kind == Kind::First {
                    mark
                } else {
                    cell.walked | mark
                }
            });
            self.reveal(near, false);
        }
    }
    fn set_walked(&mut self, walked: Vec<i32>) {
        let Some(grid) = self.grid_mut() else {
            return;
        };
        for (cell, walked) in grid.cells.iter_mut().zip(walked) {
            cell.walked = walked;
        }
        let seen = grid
            .places()
            .filter(|at| grid[*at].walked != 0)
            .collect::<Vec<_>>();
        for at in seen {
            self.reveal(at, true);
        }
    }
    /// Reads a dungeon by its number.
    fn load(&mut self, desk: &mut Desk<'_>, number: i32) -> Outcome<bool> {
        let parse = |bytes: &[u8]| match Grid::parse(bytes, false) {
            Ok(grid) => Some(grid),
            Err(error) => {
                log::warn!("System4 dungeon {number}: {error:#}");
                None
            }
        };
        let copy = |bytes: &[u8]| Arc::new(bytes.to_vec());
        let mut things = Things::default();
        let (grid, sheet, sounds) = match self.kind {
            Kind::First => {
                let Some(file) = desk.asset_file("Data/DungeonData.dlf")? else {
                    return Ok(false);
                };
                let member = |n: i32| dlf_member(&file, number.checked_mul(3)?.checked_add(n)?);
                let sheet = member(1).map(|m| Sheet::dtx(copy(m))).transpose()?;
                (
                    member(0).and_then(parse),
                    sheet,
                    member(2).and_then(Sounds::parse),
                )
            }
            Kind::Second => {
                let file = desk.asset_file("Data/Texture.dtl")?;
                let sheet =
                    file.and_then(|file| Sheet::dtl(file, (number.wrapping_mul(25) | 1) as u32));
                (Some(maze::generate(number)), sheet, None)
            }
            Kind::Fourteenth => {
                let grid = desk.asset_file(&format!("Data/map{number:02}.dgn"))?;
                let sheet = desk.asset_file(&format!("Data/map{number:02}.dtx"))?;
                let sounds = desk.asset_file(&format!("Data/map{number:02}.tes"))?;
                let Some(found) = desk.asset_file("Data/PolyObj.lin")?.and_then(Things::parse)
                else {
                    log::warn!("System4 dungeon: there is no Data/PolyObj.lin");
                    return Ok(false);
                };
                things = found;
                let sheet = sheet.map(Sheet::dtx).transpose()?;
                (
                    grid.and_then(|g| parse(&g)),
                    sheet,
                    sounds.and_then(|s| Sounds::parse(&s)),
                )
            }
            Kind::Field => return Ok(false),
        };
        let signs = desk.asset_file("Data/Event.alk")?;
        let (Some(grid), Some(sheet), Some(signs)) = (grid, sheet, signs) else {
            log::warn!("System4 dungeon {number}: its map or pictures are missing");
            return Ok(false);
        };
        let look = Look::load(desk, &sheet, Some(&signs), &Arc::new(things))?;
        (self.level, self.look, self.sounds) = (number, Some(look), sounds);
        self.set_grid(grid, desk)?;
        Ok(true)
    }
    fn load_grid(&mut self, desk: &mut Desk<'_>, name: &[u8]) -> Outcome<bool> {
        let Some(file) = desk.named_file(name)? else {
            log::warn!(
                "System4 dungeon: there is no {}",
                desk.code_page().readable(name)
            );
            return Ok(false);
        };
        match Grid::parse(&file, self.kind == Kind::Field) {
            Ok(grid) => self.set_grid(grid, desk)?,
            Err(error) => {
                log::warn!(
                    "System4 dungeon {}: {error:#}",
                    desk.code_page().readable(name)
                );
                return Ok(false);
            }
        }
        Ok(true)
    }
    fn load_pictures(&mut self, desk: &mut Desk<'_>, name: &[u8]) -> Outcome<bool> {
        let Some(file) = desk.named_file(name)? else {
            log::warn!(
                "System4 dungeon: there is no {}",
                desk.code_page().readable(name)
            );
            return Ok(false);
        };
        // The sounds are in a file of the same name.
        let sounds = match name.len().checked_sub(4).filter(|n| name[*n] == b'.') {
            Some(end) => desk.named_file(&[&name[..end], b".tes"].concat())?,
            None => None,
        };
        let look = Look::load(desk, &Sheet::dtx(file)?, None, &Arc::new(Things::default()))?;
        self.look = Some(look);
        self.sounds = sounds.and_then(|s| Sounds::parse(&s));
        (self.objects, self.shades, self.signs, self.stale) = (DRAW_ALL, true, true, true);
        Ok(true)
    }
    fn matrix(&self) -> Matrix {
        self.camera.lens().times(&self.camera.view(self.kind))
    }
    /// Where a place is on the picture.
    fn on_screen(&self, [x, y, z]: [f32; 3]) -> Option<[i32; 2]> {
        let [x, y, _, w] = self.matrix().apply([x, y, -z]);
        let [width, height] = self.size.map(|n| n as f32);
        (w > 0.).then(|| {
            [
                ((x / w + 1.) / 2. * width).round() as i32,
                ((1. - y / w) / 2. * height).round() as i32,
            ]
        })
    }
    /// Where the line of sight through a pixel meets a level plane.
    fn on_plane(&self, [x, y]: [i32; 2], plane: f32) -> Option<[f32; 3]> {
        let (view, lens) = (self.camera.view(self.kind), self.camera.lens());
        let [width, height] = self.size.map(|n| n as f32);
        let [x, y] = [x as f32 / width * 2. - 1., 1. - y as f32 / height * 2.];
        let back = view.turn_back();
        let way = back.way([x / lens.0[0][0], y / lens.0[1][1], -1.]);
        let eye = back.way([-view.0[0][3], -view.0[1][3], -view.0[2][3]]);
        let far = (plane - eye[1]) / way[1];
        (far.is_finite() && far > 0.)
            .then(|| [eye[0] + way[0] * far, plane, -(eye[2] + way[2] * far)])
    }
    fn paint(&mut self, surface: i32, desk: &mut Desk<'_>) -> Outcome<()> {
        let (true, true, Some(grid), Some(look)) =
            (self.shown, desk.has_sprite(surface), &self.grid, &self.look)
        else {
            return Ok(());
        };
        let scene = match self.drawing.clone() {
            Some(scene) => scene,
            None => {
                let time = desk.host.now_ms();
                let mut scene = Scene {
                    kind: self.kind,
                    level: self.level,
                    size: self.size,
                    grid: grid.clone(),
                    look: look.clone(),
                    camera: self.camera,
                    player: self.player,
                    figures: Default::default(),
                    objects: self.objects,
                    signs: self.signs,
                    shades: self.shades,
                    time,
                };
                let moves =
                    self.wave.is_some() || scene.moves() || self.figures.iter().any(|f| f.shown);
                if !self.stale && !(moves && time >= self.drawn_at + PACE) {
                    return Ok(());
                }
                let mut figures = Vec::new();
                for figure in self.figures.iter().filter(|f| f.shown && f.sprite > 0) {
                    if let Some(picture) = desk.sprite(figure.sprite)? {
                        figures.push((*figure, Texture::plain(picture)));
                    }
                }
                scene.figures = Arc::new(figures);
                self.stale = false;
                self.drawing = Some(scene.clone());
                scene
            }
        };
        let (time, wave) = (scene.time, self.wave);
        let bands = desk.work_shared(self.size[1], |share| {
            let scene = scene.clone();
            move |_: &_| scene.band(share)
        })?;
        let picture = desk.work(move |_| {
            let picture =
                solid::join(&bands).context("the bands of a dungeon do not fit together")?;
            Ok(wave.map_or_else(
                || picture.clone(),
                |height| view::wave(&picture, height, time),
            ))
        })?;
        self.drawing = None;
        self.drawn_at = time;
        desk.set_sprite(surface, picture.as_ref().clone())?;
        // Pictures that are drawn after this one begin anew.
        desk.over_again();
        Ok(())
    }
    fn draw_plan(&mut self, desk: &mut Desk<'_>, sprite: i32, large: bool) -> Outcome<()> {
        let (Some(grid), Some(plan)) = (&self.grid, &mut self.plan) else {
            return Ok(());
        };
        let Some(mut canvas) = desk.sprite(sprite)? else {
            return Err(Stop::Failed(anyhow::anyhow!(
                "there is no sprite {sprite} for the map"
            )));
        };
        if !plan.is_ready() {
            return Ok(());
        }
        plan.take_symbols(|sprite| desk.sprite(sprite))?;
        let turn =
            ((self.camera.turn[0] / std::f32::consts::FRAC_PI_2).round() as i32 & 3) as usize;
        if large || self.kind == Kind::Second {
            plan.large(&mut canvas, self.kind, grid, self.player, turn);
        } else {
            plan.small(&mut canvas, self.kind, grid, self.player, turn);
        }
        desk.set_sprite(sprite, canvas)?;
        Ok(())
    }
    /// Draws the cells with events again, after what is known of them changed.
    fn redraw_events(&mut self) {
        if let (Some(grid), Some(plan)) = (&self.grid, &mut self.plan) {
            for at in grid.places().filter(|at| grid[*at].event != 0) {
                plan.draw(self.kind, grid, at);
            }
        }
    }
}

/// Takes a name apart that asks for one side of a cell: what stands before the
/// letter of the side and what comes after it.
fn sided(name: &str) -> Option<(&str, usize, &str)> {
    let end = ["2", "Angle", "Lock", ""]
        .into_iter()
        .find(|end| name.ends_with(end))?;
    let whole = name.strip_suffix(end)?;
    let side = match whole.as_bytes().last()? {
        b'N' => NORTH,
        b'W' => WEST,
        b'S' => SOUTH,
        b'E' => EAST,
        _ => return None,
    };
    Some((&whole[..whole.len() - 1], side, end))
}

/// The dungeons by the number of their sprite.
#[derive(Default)]
pub(crate) struct Dungeons {
    held: BTreeMap<i32, Dungeon>,
    pastel: pastel::Pastel,
}
impl Dungeons {
    pub(crate) fn paint(&mut self, desk: &mut Desk<'_>) -> Outcome<()> {
        for (surface, dungeon) in &mut self.held {
            dungeon.paint(*surface, desk)?;
        }
        Ok(())
    }
    pub(crate) fn cancel(&mut self) {
        for dungeon in self.held.values_mut() {
            dungeon.stale |= dungeon.drawing.take().is_some();
        }
    }
    pub(crate) fn call(&mut self, library: &[u8], name: &str, desk: &mut Desk<'_>) -> Answer {
        if library == b"PastelChime2" {
            let surface = self.pastel.surface;
            let dungeon = self
                .held
                .get_mut(&surface)
                .filter(|d| d.kind == Kind::Field);
            return self.pastel.call(name, desk, dungeon);
        }
        let kind = match library {
            b"DrawDungeon" => Kind::First,
            b"DrawDungeon2" => Kind::Second,
            b"DrawDungeon14" => Kind::Fourteenth,
            _ => Kind::Field,
        };
        match name {
            // How the original drew: a player needs none of it.
            "SetDrawHalfFlag"
            | "SetInterlaceMode"
            | "SaveDrawSettingFlag"
            | "DeleteDrawSettingFile"
            | "SetSSEFlag"
            | "StopTimer"
            | "RestartTimer" => return nothing(),
            "SetLapFilter" => {
                log::warn!("System4 dungeons: colours laid over the picture are not drawn");
                return nothing();
            }
            "GetDrawHalfFlag" => return int(0),
            "GetDrawSettingFlag" => {
                desk.set(0, 1)?;
                desk.set(1, 0)?;
                return nothing();
            }
            "SetDirect3DMode" | "GetDirect3DMode" | "IsDrawSettingFile" | "IsSSEFlag" => {
                return truth(true);
            }
            "IsPVSData" => return truth(false),
            "CosDeg" => return float(desk.real(0)?.to_radians().cos()),
            "SinDeg" => return float(desk.real(0)?.to_radians().sin()),
            "TanDeg" => return float(desk.real(0)?.to_radians().tan()),
            "Sqrt" => return float(desk.real(0)?.sqrt()),
            "Atan2" => return float(desk.real(0)?.atan2(desk.real(1)?).to_degrees()),
            _ => {}
        }
        let surface = desk.int(0)?;
        if name == "Init" {
            let size = desk
                .bridge
                .sact
                .as_ref()
                .and_then(|s| s.sprites.as_ref())
                .and_then(|s| s.get(surface));
            let Some(size) = size
                .map(|s| s.size)
                .filter(|size| size.iter().all(|n| *n > 0))
            else {
                return int(0);
            };
            self.held.insert(surface, Dungeon::new(kind, size));
            return int(1);
        }
        if name == "Release" {
            self.held.remove(&surface);
            return nothing();
        }
        // Without a dungeon every question has the answer "none".
        let missing = |name: &str| {
            name.starts_with("GetTex") || matches!(name, "GetBattleBack" | "GetMapStep")
        };
        let Some(dungeon) = self.held.get_mut(&surface).filter(|d| d.kind == kind) else {
            log::warn!("System4 {name}: there is no dungeon on sprite {surface}");
            return int(if missing(name) { -1 } else { 0 });
        };
        dungeon.call(name, desk, missing(name))
    }
}

impl Dungeon {
    fn call(&mut self, name: &str, desk: &mut Desk<'_>, missing: bool) -> Answer {
        let kind = self.kind;
        match name {
            "SetDrawFlag" => {
                self.shown = desk.flag(1)?;
                self.stale = true;
                nothing()
            }
            "GetDrawFlag" => truth(self.shown),
            "BeginLoad" | "LoadFromFile" if desk.is_text(1) => {
                let name = desk.text(1)?;
                let done = self.load_grid(desk, &name)?;
                truth(done)
            }
            "BeginLoad" => {
                let number = desk.int(1)?;
                let done = self.load(desk, number)?;
                truth(done)
            }
            "LoadTexture" | "BeginLoadTexture" => {
                let name = desk.text(1)?;
                let done = self.load_pictures(desk, &name)?;
                truth(done)
            }
            "IsLoading" => truth(false),
            "IsLoadEnd" | "IsLoadTextureEnd" | "StopLoad" | "StopLoadTexture" => truth(true),
            "IsSucceededLoading" => truth(self.loaded()),
            "IsLoadSucceeded" => truth(self.grid.is_some()),
            "IsLoadTextureSucceeded" => truth(self.look.is_some()),
            "GetLoadingPercent" | "GetLoadPercent" | "GetLoadTexturePercent" => float(100.),
            "UpdateTexture" => nothing(),
            "GetMapX" | "GetMapY" | "GetMapZ" => {
                let axis = (name.as_bytes()[6] - b'X') as usize;
                int(self.grid.as_ref().map_or(-1, |g| g.size[axis]))
            }
            "IsInMap" => {
                let at = desk.ints(1)?;
                int(self
                    .grid
                    .as_ref()
                    .map_or(-1, |g| g.place(at).is_some().into()))
            }
            "SetCamera" => {
                let [x, y, z, turn, up] = [
                    desk.real(1)?,
                    desk.real(2)?,
                    desk.real(3)?,
                    desk.real(4)?,
                    desk.real(5)?,
                ];
                self.set_camera([x, y, z], turn, up);
                nothing()
            }
            "SetPerspective" => {
                let ([w, h], near, far) = (desk.ints(1)?, desk.real(3)?, desk.real(4)?);
                let angle = desk.real(5)?.to_radians();
                if w > 0 && h > 0 && angle > 0. {
                    self.camera.lens = [angle, w as f32 / h as f32, near.max(0.4), far.min(500.)];
                    self.stale = true;
                }
                nothing()
            }
            "SetPlayerPos" => {
                self.player = desk.ints(1)?;
                nothing()
            }
            "GetTexSound" => {
                let [kind, number] = desk.ints(1)?;
                int(self.sounds.as_ref().map_or(-1, |s| s.get(kind, number)))
            }
            "DrawMap" | "DrawLMap" => {
                let sprite = desk.int(1)?;
                self.draw_plan(desk, sprite, name == "DrawLMap")?;
                nothing()
            }
            "SetMapAllViewFlag" | "SetDrawMapRadar" | "SetDrawMapFloor" | "SetDrawLMapFloor" => {
                let value = desk.int(1)?;
                if let Some(plan) = &mut self.plan {
                    match name {
                        "SetMapAllViewFlag" => plan.all = value != 0,
                        "SetDrawMapRadar" => plan.radar = value != 0,
                        "SetDrawMapFloor" => plan.small = value,
                        _ => plan.large = value,
                    }
                }
                if !name.ends_with("Floor") {
                    self.redraw_events();
                }
                nothing()
            }
            "SetMapCG" => {
                let [number, sprite] = desk.ints(1)?;
                if let Some(plan) = &mut self.plan {
                    let number = usize::try_from(number)
                        .ok()
                        .filter(|n| *n < plan.symbols.len());
                    let number = number.context("a map has 14 symbols")?;
                    plan.set_symbol(number, sprite);
                    plan.take_symbols(|sprite| desk.sprite(sprite))?;
                }
                nothing()
            }
            "SetWalked" => {
                let [x, y, z, walked] = desk.ints(1)?;
                self.walk([x, y, z], walked != 0);
                nothing()
            }
            "SetWalkedAll" => {
                let places = self.grid.as_ref().map(|g| g.places());
                for at in places.into_iter().flatten() {
                    let floor = self.cell(at).is_some_and(|c| c.floor >= 0);
                    if kind != Kind::Second || floor {
                        self.change(at, false, |cell| {
                            cell.walked = if kind == Kind::Second { 3 } else { 1 }
                        });
                        self.reveal(at, false);
                    }
                }
                nothing()
            }
            "GetWalked" => {
                let at = desk.ints(1)?;
                int(self.cell(at).map_or(0, |c| c.walked))
            }
            "CalcConquer" => int(self.grid.as_ref().map_or(0, |g| g.conquered())),
            "LoadWalkData" => {
                let (map, notes) = (desk.int(1)?, desk.array(2)?);
                let Some(grid) = &self.grid else {
                    return truth(false);
                };
                let walked = match kind {
                    Kind::Field => return truth(false),
                    Kind::Second => walked::read_single(&notes, grid).map(Some),
                    _ => walked::read(&notes, map, grid),
                };
                let done = walked.is_some();
                if let Some(walked) = walked.flatten() {
                    self.set_walked(walked);
                }
                truth(done)
            }
            "SaveWalkData" => {
                let (map, notes) = (desk.int(1)?, desk.array(2)?);
                let Some(grid) = &self.grid else {
                    return truth(false);
                };
                let notes = match kind {
                    Kind::Field => return truth(false),
                    // The game makes the array itself.
                    Kind::Second if notes.len() != grid.cells.len() + 5 => return truth(false),
                    Kind::Second => walked::write_single(grid),
                    _ => walked::write(notes, map, grid),
                };
                desk.set_numbers(2, notes)?;
                truth(true)
            }
            "GetPlayerStartPos" | "GetExitPos" => {
                if let Some(grid) = &self.grid {
                    let at = if name == "GetExitPos" {
                        grid.exit
                    } else {
                        grid.start
                    };
                    desk.set(1, at[0])?;
                    desk.set(2, at[1])?;
                }
                nothing()
            }
            "PaintStep" => {
                let [x, _, z] = desk.ints(1)?;
                if let Some(grid) = self.grid_mut() {
                    maze::mark_way(grid, [x, z]);
                }
                nothing()
            }
            "SetRasterScroll" => {
                self.wave = desk.flag(1)?.then(|| self.wave.unwrap_or(0.));
                self.stale = true;
                nothing()
            }
            "SetRasterAmp" => {
                let height = desk.real(1)?;
                self.wave = self.wave.map(|_| height);
                nothing()
            }
            "GetDrawMapObjectFlag" => truth(self.signs),
            "SetDrawMapObjectFlag" => {
                self.signs = desk.flag(1)?;
                self.stale = true;
                nothing()
            }
            _ => match self.call_field(name, desk)? {
                None => self.call_cell(name, desk, missing),
                done => Ok(done),
            },
        }
    }
    pub(crate) fn set_camera(&mut self, [x, y, z]: [f32; 3], turn: f32, up: f32) {
        let camera = Camera {
            at: [x, y, -z],
            turn: [-turn.to_radians(), up.to_radians()],
            ..self.camera
        };
        self.stale |= camera != self.camera;
        self.camera = camera;
        if self.kind != Kind::Field {
            self.player = [x, y, z].map(|n| (n / 2.).round() as i32);
        }
    }
    fn figure(&mut self, desk: &Desk<'_>) -> Result<Option<&mut Figure>> {
        Ok(usize::try_from(desk.int(1)?)
            .ok()
            .and_then(|n| self.figures.get_mut(n)))
    }
    fn set_figure(&mut self, number: i32, change: impl FnOnce(&mut Figure)) {
        if let Some(figure) = usize::try_from(number)
            .ok()
            .and_then(|n| self.figures.get_mut(n))
        {
            change(figure);
            self.stale = true;
        }
    }
    /// What only DrawField has.
    fn call_field(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        if self.kind != Kind::Field {
            return Ok(None);
        }
        let set_floats = |desk: &mut Desk<'_>, values: &[f32]| {
            values
                .iter()
                .enumerate()
                .try_for_each(|(i, n)| desk.set(1 + i, n.to_bits() as i32))
        };
        match name {
            "CalcShadowMap" => {
                if let Some(grid) = self.grid_mut() {
                    grid.shade();
                }
                nothing()
            }
            "SetDrawShadowMap" => {
                self.shades = desk.flag(1)?;
                self.stale = true;
                nothing()
            }
            // The reference player ignores these too.
            "SetLooked" | "SetCenterOffsetY" => nothing(),
            "SetHideDrawMapFloor" => truth(false),
            "GetCharaNumMax" => int(FIGURES as i32),
            "SetCharaSprite" | "SetCharaCG" | "SetCharaShow" | "SetCharaCGInfo" | "SetCharaPos" => {
                let value = desk.real(2)?;
                let whole = desk.exact(2)? as i32;
                let more = if name == "SetCharaPos" {
                    [desk.real(3)?, desk.real(4)?]
                } else {
                    [0.; 2]
                };
                let rows = if name == "SetCharaCGInfo" {
                    desk.int(3)?
                } else {
                    0
                };
                if let Some(figure) = self.figure(desk)? {
                    match name {
                        "SetCharaSprite" => figure.sprite = whole,
                        "SetCharaCG" => figure.picture = whole,
                        "SetCharaShow" => figure.shown = whole != 0,
                        "SetCharaCGInfo" => (figure.columns, figure.rows) = (whole, rows),
                        _ => figure.at = [value, more[0], -more[1]],
                    }
                }
                self.stale = true;
                nothing()
            }
            "SetSphereTheta" | "SetSphereColor" => {
                let count = if name == "SetSphereTheta" { 3 } else { 2 };
                let values = (0..count)
                    .map(|i| desk.real(1 + i))
                    .collect::<Result<Vec<_>>>()?;
                if let Some(grid) = self.grid_mut() {
                    if count == 3 {
                        grid.sphere_turn.copy_from_slice(&values);
                    } else {
                        grid.sphere_color.copy_from_slice(&values);
                    }
                }
                nothing()
            }
            "GetSphereTheta" | "GetSphereColor" => {
                let Some(grid) = &self.grid else {
                    return truth(false);
                };
                let values = if name == "GetSphereTheta" {
                    &grid.sphere_turn[..]
                } else {
                    &grid.sphere_color
                };
                set_floats(desk, values)?;
                truth(true)
            }
            "SetBackColor" => {
                let color = desk.ints(1)?;
                if let Some(grid) = self.grid_mut() {
                    grid.back_color = color;
                }
                nothing()
            }
            "GetBackColor" => {
                let Some(grid) = &self.grid else {
                    return truth(false);
                };
                for (i, n) in grid.back_color.into_iter().enumerate() {
                    desk.set(1 + i, n)?;
                }
                truth(true)
            }
            "SetDrawObjFlag" | "GetDrawObjFlag" => {
                let flag = u32::try_from(desk.int(1)?)
                    .ok()
                    .and_then(|n| 1u32.checked_shl(n))
                    .unwrap_or(0)
                    & DRAW_ALL;
                if name == "GetDrawObjFlag" {
                    return truth(self.objects & flag != 0);
                }
                self.objects = if desk.flag(2)? {
                    self.objects | flag
                } else {
                    self.objects & !flag
                };
                self.stale = true;
                nothing()
            }
            "TransPos3DToPos2D" => {
                let Some([x, y]) = self.on_screen([desk.real(1)?, desk.real(2)?, desk.real(3)?])
                else {
                    return truth(false);
                };
                desk.set(4, x)?;
                desk.set(5, y)?;
                truth(true)
            }
            "TransPos2DToPos3DOnPlane" => {
                let Some(at) = self.on_plane(desk.ints(1)?, desk.real(3)?) else {
                    return truth(false);
                };
                for (i, n) in at.into_iter().enumerate() {
                    desk.set(4 + i, n.to_bits() as i32)?;
                }
                truth(true)
            }
            _ => Ok(None),
        }
    }
    /// Questions about a cell and changes of it.
    fn call_cell(&mut self, name: &str, desk: &mut Desk<'_>, missing: bool) -> Answer {
        if desk.count() < 4 {
            return Ok(None);
        }
        let at = desk.ints(1)?;
        let get =
            |read: fn(&Cell) -> i32| int(self.cell(at).map_or(if missing { -1 } else { 0 }, read));
        match name {
            "IsFloor" => return get(|c| (c.floor != -1).into()),
            "IsStair" => return get(|c| (c.stairs != -1).into()),
            "IsEnter" => return get(|c| c.enter),
            "GetEvFloor" => return get(|c| c.event),
            "GetEvFloor2" => return get(|c| c.event2),
            "GetTexFloor" => return get(|c| c.floor),
            "GetTexCeiling" => return get(|c| c.ceiling),
            "GetTexStair" => return get(|c| c.stairs),
            "GetBattleBack" => return get(|c| c.battle_back),
            "GetMapStep" => return get(|c| c.step),
            "GetPolyObj" => return get(|c| c.object.number),
            "IsFloorFillTexture" => {
                let floor = self.cell(at).map_or(-1, |c| c.floor);
                let texture = self
                    .look
                    .as_ref()
                    .and_then(|l| l.surface(textures::FLOOR, floor));
                return truth(texture.is_some_and(|t| t.opaque));
            }
            "GetPolyObjMag" => return float(self.cell(at).map_or(0., |c| c.object.size)),
            "GetPolyObjRotateH" => return float(self.cell(at).map_or(0., |c| c.object.turn)),
            "GetPolyObjOffsetX" | "GetPolyObjOffsetY" | "GetPolyObjOffsetZ" => {
                let axis = (name.as_bytes()[16] - b'X') as usize;
                return float(self.cell(at).map_or(0., |c| c.object.at[axis]));
            }
            _ => {}
        }
        if let Some((what, side, end)) = sided(name) {
            let cell = self.cell(at);
            let answer = match (what, end) {
                ("IsWall", "") => cell.map(|c| (c.wall[side] != -1).into()),
                ("IsDoor", "") => cell.map(|c| (c.door[side] != -1).into()),
                ("IsStair", "") => {
                    cell.map(|c| (c.stairs != -1 && c.stairs_turn == side as i32).into())
                }
                ("IsEnter", "") => cell.map(|c| c.enter_side[side]),
                ("GetEvWall", "") => cell.map(|c| c.side_event[side]),
                ("GetEvWall", "2") => cell.map(|c| c.side_event2[side]),
                ("GetTexWall", "") => cell.map(|c| c.wall[side]),
                ("GetTexDoor", "") => cell.map(|c| c.door[side]),
                ("GetDoor", "Lock" | "Angle") => {
                    let Some(cell) = cell.filter(|c| c.door[side] != -1) else {
                        return truth(false);
                    };
                    let turn = cell.door_turn[side].to_bits() as i32;
                    let value = if end == "Lock" { cell.lock[side] } else { turn };
                    desk.set(4, value)?;
                    return truth(true);
                }
                _ => return self.set_side(what, side, end, at, desk),
            };
            return int(answer.unwrap_or(if missing { -1 } else { 0 }));
        }
        if desk.count() < 5 || !name.starts_with("Set") {
            return Ok(None);
        }
        let (whole, real) = (desk.exact(4)? as i32, desk.real(4)?);
        match name {
            "SetEvFloor" => self.change(at, true, |c| c.event = whole),
            "SetEvFloor2" => self.change(at, false, |c| c.event2 = whole),
            "SetEvRate" => self.change(at, false, |c| c.rate = whole),
            "SetEnter" => self.change(at, false, |c| c.enter = whole),
            "SetTexFloor" => self.change(at, true, |c| c.floor = whole),
            "SetTexCeiling" => self.change(at, false, |c| c.ceiling = whole),
            "SetShadowTexFloor" => self.change(at, false, |c| c.floor_shade = whole),
            "SetShadowTexCeiling" => self.change(at, false, |c| c.ceiling_shade = whole),
            "SetPolyObj" => self.change(at, false, |c| c.object.number = whole),
            "SetPolyObjMag" => self.change(at, false, |c| c.object.size = real),
            "SetPolyObjRotateH" => self.change(at, false, |c| c.object.turn = real),
            "SetPolyObjOffsetX" | "SetPolyObjOffsetY" | "SetPolyObjOffsetZ" => {
                let axis = (name.as_bytes()[16] - b'X') as usize;
                self.change(at, false, |c| c.object.at[axis] = real);
            }
            _ => return Ok(None),
        }
        nothing()
    }
    /// Changes something at a side of a cell.
    fn set_side(
        &mut self,
        what: &str,
        side: usize,
        end: &str,
        at: [i32; 3],
        desk: &mut Desk<'_>,
    ) -> Answer {
        if desk.count() < 5 {
            return Ok(None);
        }
        let (n, real) = (desk.exact(4)? as i32, desk.real(4)?);
        match (what, end) {
            ("SetEvWall", "") => self.change(at, true, |c| c.side_event[side] = n),
            ("SetEvWall", "2") => self.change(at, false, |c| c.side_event2[side] = n),
            ("SetEnter", "") => self.change(at, true, |c| c.enter_side[side] = n),
            ("SetTexWall", "") => self.change(at, true, |c| c.wall[side] = n),
            ("SetTexDoor", "") => self.change(at, true, |c| c.door[side] = n),
            ("SetShadowTexWall", "") => self.change(at, false, |c| c.wall_shade[side] = n),
            ("SetDoor", "Angle") => self.change(at, false, |c| c.door_turn[side] = real),
            ("SetDoor", "Lock") => {
                if self.cell(at).is_some_and(|c| c.door[side] != -1) {
                    self.change(at, true, |c| c.lock[side] = n);
                }
            }
            _ => return Ok(None),
        }
        // DrawField tells whether there is such a cell.
        truth(self.cell(at).is_some())
    }
}
