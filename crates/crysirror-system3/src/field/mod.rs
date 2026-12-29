//! The two titles that walk on a map: Nise Naguri and Gakuen King.
//!
//! Their engine was changed beyond the common commands. It keeps a map of
//! tiles, moves a figure on it, and has screens for choosing icons and showing
//! numbers. Digits, a pointer and other small pictures come out of the game's
//! own program file.

mod panels;
mod save;

use crysirror_system35::io::{Cursor, CursorShape, vk};
use crysirror_system35::{R, Stop};

use crate::engine::{Engine, key};
use crate::screen::{Area, Sheet, Side};
use crate::title::Game;

/// The map is this many cells wide and high.
const MAP: i32 = 100;
const CELLS: usize = (MAP * MAP) as usize;
const EMPTY: u8 = 0xff;
/// Bytes that tell which cells of one map the player has seen.
const SEEN: usize = 1400;
const AREAS: usize = 60;

const TILE: i32 = 32;
const COLUMNS: i32 = 11;
const ROWS: i32 = 9;
/// The window on the map. The middle cell is five from the left and four from
/// the top.
const VIEW: Area = Area::sized(16, 8, COLUMNS * TILE, ROWS * TILE);
/// Four arrows that show where the figure turns.
const ARROWS: Area = Area::sized(16, 304, 88, 88);
/// The whole map in small, two pixels for a cell.
const SMALL: Area = Area::sized(392, 24, MAP * 2, MAP * 2);
/// Index that is left out of tiles and figures.
const CLEAR: Option<u8> = Some(7);
/// Longest way that a click walks.
const WAY: usize = 20;
/// Directions as keys, and the step to the next cell.
const STEPS: [(u16, i32, i32); 4] = [
    (key::UP, 0, -1),
    (key::DOWN, 0, 1),
    (key::LEFT, -1, 0),
    (key::RIGHT, 1, 0),
];
const ARROW_KEYS: u16 = 15;

struct Map {
    base: Vec<u16>,
    /// Things on the ground, and things above that let it show through.
    things: [Vec<u8>; 2],
    /// Number of the map.
    area: i32,
    loaded: i32,
    outside: u8,
    /// One record for each map, and one for all other numbers.
    seen: Vec<Vec<u8>>,
}

fn cell(x: i32, y: i32) -> Option<usize> {
    let inside = (0..MAP).contains(&x) && (0..MAP).contains(&y);
    inside.then_some((y * MAP + x) as usize)
}

impl Map {
    fn seen(&mut self) -> &mut Vec<u8> {
        let i = usize::try_from(self.area).map_or(AREAS, |a| a.min(AREAS));
        &mut self.seen[i]
    }
    /// A cell that scripts name. They may count on from the end of a row.
    fn named(x: i32, y: i32) -> Option<usize> {
        let i = usize::from((y as u16).wrapping_mul(MAP as u16).wrapping_add(x as u16));
        (i < CELLS).then_some(i)
    }
    fn is_free(&self, x: i32, y: i32) -> bool {
        cell(x, y).is_some_and(|i| {
            self.things.iter().all(|t| t[i] == EMPTY) && self.base[i] >> 13 & 1 == 0
        })
    }
    fn clear_things(&mut self) {
        self.things.iter_mut().for_each(|t| t.fill(EMPTY));
    }
}

/// The mark of the player in the small map.
#[derive(Default)]
struct Mark {
    shown: bool,
    at: (i32, i32),
    last: (i32, i32),
    /// Colour below the mark, unless the map was drawn again.
    under: Option<u8>,
    color: u8,
    turns: u64,
}

pub(crate) struct Field {
    /// Gakuen King, and not Nise Naguri.
    king: bool,
    map: Map,
    view: (i32, i32),
    figure: (i32, i32),
    /// Picture of the figure in its sheet, or `EMPTY` when it is hidden.
    pose: u8,
    /// What was on the screen last.
    drawn_view: Option<(i32, i32)>,
    drawn_figure: Option<(i32, i32)>,
    move_ticks: i32,
    figures: (i32, Option<Sheet>),
    tiles: [(i32, Option<Sheet>); 3],
    /// Ground is drawn in the window and in the small map.
    ground: bool,
    small: bool,
    small_is_old: bool,
    mark: Mark,
    /// The next part of the third tile bank, and the picture whose colours the
    /// map needs. Only Nise Naguri.
    part: i32,
    colors: i32,
    colors_lost: bool,

    arrows: (i32, Option<Sheet>),
    arrows_x: i32,
    direction: u16,
    facing: u16,
    walk_facing: u16,
    key_mode: u8,
    from_click: bool,
    from_mouse: bool,
    hover: (i32, i32),
    way: Vec<(i32, i32)>,

    waves: [i32; 5],
    long_wave: i32,
    panels: panels::Panels,
}

impl Engine {
    pub(crate) fn prepare_field(&mut self) {
        let king = self.game == Game::GakuenKing;
        let file = if king { "GAKUEN.COM" } else { "ADVT2.COM" };
        let program = self.files.loose(file);
        if program.is_none() {
            self.note(format!("{file} is missing, so numbers cannot be shown"));
        }
        self.text.letter_ms = 0;
        self.extra.field = Some(Box::new(Field {
            king,
            map: Map {
                base: vec![0; CELLS],
                things: [vec![EMPTY; CELLS], vec![EMPTY; CELLS]],
                area: 0,
                loaded: -1,
                outside: EMPTY,
                seen: vec![vec![0; SEEN]; AREAS + 1],
            },
            view: (0, 0),
            figure: (0, 0),
            pose: EMPTY,
            drawn_view: None,
            drawn_figure: None,
            move_ticks: 9,
            figures: (0, None),
            tiles: Default::default(),
            ground: true,
            small: true,
            small_is_old: false,
            mark: Mark {
                shown: true,
                under: Some(0),
                ..Mark::default()
            },
            part: 0,
            colors: 0,
            colors_lost: false,
            arrows: (296, None),
            arrows_x: 0,
            direction: 0,
            facing: key::UP,
            walk_facing: 0,
            key_mode: EMPTY,
            from_click: false,
            from_mouse: false,
            hover: (-1, -1),
            way: Vec::new(),
            waves: [0; 5],
            long_wave: 0,
            panels: panels::Panels::new(king, program.as_deref().unwrap_or(&[])),
        }));
    }
    /// Before a page that waits.
    pub(crate) fn field_push(&mut self) {
        let Some(mut f) = self.extra.field.take() else {
            return;
        };
        let which = self.random(100) as usize;
        self.text.push = f.panels.push(which);
        f.small_is_old = true;
        self.extra.field = Some(f);
    }
    /// False when the command is one that all titles have.
    pub(crate) async fn field_command(&mut self, command: u8) -> R<bool> {
        let Some(mut f) = self.extra.field.take() else {
            return Ok(false);
        };
        let done = f.command(self, command).await;
        self.extra.field = Some(f);
        done
    }
    /// The variables one to four, which map commands use.
    fn cell_values(&mut self) -> &mut [u16] {
        &mut self.var[1..5]
    }
}

impl Field {
    async fn command(&mut self, e: &mut Engine, command: u8) -> R<bool> {
        match command {
            b'K' => {
                let mode = e.byte()?;
                self.keys(e, mode).await?;
            }
            b'Y' => {
                let what = e.value()?;
                let p = if self.king && what == 82 {
                    e.sc.reference().map_err(Stop::Fault)? as i32
                } else {
                    e.value()?
                };
                self.function(e, what, p).await?;
            }
            b'G' if self.king => return Ok(false),
            b'B' | b'N' | b'J' | b'T' | b'I' | b'W' | b'Z' | b'P' | b'G' | b'L' | b'Q' => {
                let a = e.numbers(command)?;
                self.map_command(e, command, a[0], a[1], a[2]).await?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    async fn map_command(&mut self, e: &mut Engine, command: u8, x: i32, y: i32, v: i32) -> R {
        match command {
            b'P' => e.text_style.color = x as u8,
            b'G' => {
                if self.long_wave != 0 {
                    self.long_wave = 0;
                    e.stop_wave();
                }
                e.show_picture(x, -1);
                self.colors_lost = true;
            }
            b'L' if self.king => {
                if !((1..=26).contains(&x) && self.load(e, x)?) {
                    e.set_rnd(255);
                }
            }
            b'Q' if self.king => {
                let done = (1..=26).contains(&x) && self.save(e, x);
                e.set_rnd(if done { 1 } else { 255 });
            }
            b'L' | b'Q' if x == 1000 => {
                while e.wave_plays() {
                    e.frame().await;
                }
                if command == b'L' {
                    let done = self.load(e, 0)?;
                    e.set_rnd(if done { 255 } else { 0 });
                } else if self.save(e, 0) {
                    e.set_rnd(1);
                }
            }
            b'L' | b'Q' => e.missing(&format!("{} {x}", command as char)),
            b'I' => self.icons(e, x, y, v).await?,
            b'J' => {
                self.view = (x, y);
                self.show_map(e).await;
            }
            b'T' => {
                self.figure = (x, y);
                self.pose = match v {
                    0 | 255 => v as u8,
                    1 | 2 | 4 | 8 => {
                        // Two pictures for each direction take turns.
                        let first = v.trailing_zeros() as u8 * 2;
                        first + u8::from(self.pose & 1 == 0)
                    }
                    3 | 5..=7 => u8::from(self.pose & 1 == 0),
                    _ => 0,
                };
            }
            b'W' | b'Z' => {
                let things = &mut self.map.things[usize::from(command == b'W')];
                if v == 254 {
                    things.fill(EMPTY);
                } else if let Some(i) = Map::named(x, y) {
                    things[i] = v as u8;
                }
            }
            b'B' => {
                if let Some(i) = Map::named(x, y) {
                    let &mut [a, b, tile, kind] = e.cell_values() else {
                        return Ok(());
                    };
                    let high = (a & 1) << 6 | (b & 1) << 5 | kind & 31;
                    self.map.base[i] = high << 8 | tile & 0xff;
                }
            }
            _ => {
                if let Some(i) = Map::named(x, y) {
                    let [ground, above] = [0, 1].map(|n| self.map.things[n][i]);
                    let v = self.map.base[i];
                    let found = if above != EMPTY {
                        [1, 1, above.into(), 64]
                    } else if ground != EMPTY {
                        [1, 1, ground.into(), 32]
                    } else {
                        // The kind of ground is what the low byte says here.
                        [v >> 14 & 1, v >> 13 & 1, v & 0xff, v & 31]
                    };
                    e.cell_values().copy_from_slice(&found);
                }
            }
        }
        Ok(())
    }

    /// The functions of `Y`. Some have other meanings than in common.
    async fn function(&mut self, e: &mut Engine, what: i32, p: i32) -> R {
        match (what, self.king) {
            (11, _) => self.status(e, p).await,
            (13, _) => e.text.letter_ms = if p == 2 { 30 } else { 0 },
            (14, _) => e.text.letter_ms = p * 16 / 10 * 10,
            (25, _) => {
                self.panels.fixed = self.king && p == 1;
                if (0..=if self.king { 4 } else { 3 }).contains(&p) {
                    let dark = p == 1 || p == 2 || p == 3 && !self.king;
                    let back = u8::from(!dark);
                    (e.menu_style.back, e.text_style.back) = (back, back);
                    e.open_text(p as usize + 1, false);
                }
            }
            (26, _) => {
                if (0..=4).contains(&p) {
                    e.text.menu = p as usize + 1;
                }
                e.menu_style.back = (p == 0).into();
            }
            (50, _) => {
                self.small_is_old = true;
                self.figures = (p, self.sheet(e, p)?);
            }
            (51..=53, true) => {
                self.small_is_old = true;
                self.tiles[what as usize - 51] = (p, self.sheet(e, p)?);
            }
            (51..=53, false) => self.tile_bank(e, what as usize - 51, p)?,
            (55, _) => self.go_to(e, p)?,
            (112, true) => self.small_is_old = true,
            (112, false) => self.part = p,

            // Gakuen King.
            (5 | 6, true) => {}
            (9, true) => {
                for (page, track) in e.audio.tracks.iter_mut().enumerate().skip(1) {
                    *track = if p != 0 { page as i32 } else { 0 };
                }
            }
            (12, true) => self.troops(e).await,
            (20, true) => e.y3(14, p).await?,
            (56, true) => self.ground = p != 0,
            (57, true) => {
                (self.small, self.mark.shown) = (p != 0, p != 0);
                self.empty_small(e);
            }
            (58, true) => self.map.outside = p as u8,
            (59, true) => self.map.seen().fill(if p != 0 { 0xff } else { 0 }),
            (80, true) => self.battle(e, p),
            (81, true) => self.credits(e).await,
            (82, true) => self.saved_variable(e, p as usize),
            (83, true) => e.sc.calls.clear(),
            (84, true) => self.dissolve(e, p).await,
            (111, true) => e.picture_behind(p),
            (118, true) => e.text.x = p,
            (119, true) => e.text.y = p,

            // Nise Naguri.
            (3, false) => {
                let kept = e.rnd();
                e.y3(3, p).await?;
                e.set_rnd(kept.into());
            }
            (70, false) => {
                let whole = Area::new(0, 0, 639, e.scr.height - 1);
                let (from, to) = match p {
                    1 => (Side::Front, Side::Back),
                    0 => (Side::Back, Side::Front),
                    _ => return Ok(()),
                };
                e.scr.copy(from, to, whole, 0, 0, None);
                e.scr.target = to;
                e.picture_use.show_colors = p == 0;
                if p == 0 {
                    e.scr.show_colors(0, 16);
                }
            }
            (83, false) => {
                e.play_wave(p, 1);
                while e.wave_plays() {
                    e.frame().await;
                }
            }
            (84, false) => {
                e.stop_wave();
                let wave = usize::try_from(p - 1).ok().and_then(|i| self.waves.get(i));
                if let Some(&wave) = wave.filter(|&&w| w != 0) {
                    e.play_wave(wave, 1);
                }
            }
            (85..=89, false) if p == 0 => self.waves = [0; 5],
            (85..=89, false) => self.waves[what as usize - 85] = p,
            (111, false) => {
                self.arrows = (p, None);
                self.key_mode = 0;
            }
            (114, false) => {
                if p > 0 {
                    let (x, y) = ((p - 1) % COLUMNS, (p - 1) / COLUMNS);
                    let at = Area::sized(VIEW.sx + x * TILE, VIEW.sy + y * TILE, TILE, TILE);
                    e.scr.to().fill(at, 0);
                }
            }
            (115, false) => {
                e.stop_wave();
                self.long_wave = p;
            }
            (116, false) => e.play_wave(self.long_wave, (p & 0xff).max(1)),

            (1 | 2 | 4 | 7 | 8 | 40..=43 | 255, _)
            | (3 | 16 | 31 | 46 | 60 | 101..=103 | 239 | 240 | 253, true) => {
                e.y3(what, p).await?;
            }
            _ => e.missing(&format!("Y {what}")),
        }
        Ok(())
    }

    // Tiles.

    fn sheet(&self, e: &mut Engine, page: i32) -> R<Option<Sheet>> {
        if page == 0 {
            return Ok(None);
        }
        let uses = e.picture_use;
        let mut sheet = e.read_picture(page, 7, uses);
        if let Some(s) = &mut sheet {
            s.clear = None;
        }
        Ok(sheet)
    }
    /// The third bank of Nise Naguri is put together from rows of four tiles.
    fn tile_bank(&mut self, e: &mut Engine, bank: usize, page: i32) -> R {
        let Some(sheet) = self.sheet(e, page)? else {
            return Ok(());
        };
        self.colors = page;
        if bank < 2 {
            self.tiles[bank] = (page, Some(sheet));
            return Ok(());
        }
        let whole = Area::sized(0, 0, 8 * TILE, 8 * TILE);
        let (_, old) = std::mem::take(&mut self.tiles[2]);
        let mut all = old.unwrap_or_else(|| Sheet::new(0, 0, 8 * TILE, 8 * TILE));
        match self.part {
            0 => {
                all.fill(whole, 0);
                all.draw(&sheet, whole, 0, 0);
            }
            n @ 1..=16 => {
                let (x, y) = ((n - 1) % 2 * 4 * TILE, (n - 1) / 2 * TILE);
                all.draw(&sheet, Area::sized(0, 0, 4 * TILE, TILE), x, y);
            }
            n => e.note(format!("part {n} of the tiles does not exist")),
        }
        self.tiles[2] = (page, Some(all));
        Ok(())
    }
    fn draw_tile(&self, to: &mut Sheet, tile: u8, x: i32, y: i32, clear: Option<u8>) {
        let (_, bank) = self.tiles.get(usize::from(tile / 64)).unwrap_or(&(0, None));
        let n = i32::from(tile % 64);
        if let Some(sheet) = bank {
            let area = Area::sized(n % 8 * TILE, n / 8 * TILE, TILE, TILE);
            to.draw_but(sheet, area, x, y, clear);
        }
    }

    // The map.

    fn go_to(&mut self, e: &mut Engine, area: i32) -> R {
        self.small_is_old = true;
        self.way.clear();
        self.map.area = area;
        match area {
            0 => {
                e.scr.side_mut(Side::Front).fill(ARROWS, 1);
                self.empty_small(e);
            }
            255 => {
                self.map.seen.iter_mut().for_each(|s| s.fill(0));
            }
            _ => {
                if !self.king || area != self.map.loaded {
                    self.read_map(e, area)?;
                }
                self.map.clear_things();
                self.map.outside = EMPTY;
                self.empty_small(e);
            }
        }
        Ok(())
    }
    fn read_map(&mut self, e: &Engine, area: i32) -> R {
        let data = e.files.page("AMAP.DAT", area.max(0) as usize);
        let Some(data) = data.filter(|d| d.len() >= CELLS * 2) else {
            return Err(e.fault(&format!("map {area} is missing")));
        };
        for (cell, b) in self.map.base.iter_mut().zip(data.chunks_exact(2)) {
            *cell = u16::from_le_bytes([b[0], b[1]]);
        }
        self.map.loaded = area;
        Ok(())
    }
    async fn show_map(&mut self, e: &mut Engine) {
        if std::mem::take(&mut self.colors_lost) && self.colors != 0 {
            let uses = crate::engine::PictureUse {
                draw: false,
                show_colors: true,
                read_colors: true,
            };
            e.read_picture(self.colors, -1, uses);
        }
        let step = |from: Option<(i32, i32)>, to: (i32, i32)| {
            from.map(|f| (to.0 - f.0, to.1 - f.1))
                .filter(|s| s.0.abs() <= 1 && s.1.abs() <= 1)
        };
        let shown = self.pose != EMPTY;
        let view_step = step(self.drawn_view, self.view);
        let figure_step = if self.drawn_figure.is_some() && shown {
            step(self.drawn_figure, self.figure)
        } else {
            Some((0, 0))
        };
        // A single step slides. Nise Naguri only slides the figure.
        let slides = if self.king {
            !self.small_is_old
        } else {
            view_step == Some((0, 0))
        };
        let ((vx, vy), (fx, fy)) = match (view_step, figure_step) {
            (Some(v), Some(f)) if slides => (v, f),
            _ => ((0, 0), (0, 0)),
        };
        // The first cell of a picture that holds both ends of the way.
        let (x0, y0) = (self.view.0 - 5 - vx.max(0), self.view.1 - 4 - vy.max(0));
        let (columns, rows) = (COLUMNS + vx.abs(), ROWS + vy.abs());
        let mut all = Sheet::new(0, 0, columns * TILE, rows * TILE);
        for (row, column) in (0..rows).flat_map(|r| (0..columns).map(move |c| (r, c))) {
            let at = cell(x0 + column, y0 + row);
            let (x, y) = (column * TILE, row * TILE);
            let base = at.map_or(self.map.outside, |i| self.map.base[i] as u8);
            if base != EMPTY && self.ground {
                self.draw_tile(&mut all, base, x, y, None);
            }
            for (things, clear) in self.map.things.iter().zip([None, CLEAR]) {
                let tile = at.map_or(EMPTY, |i| things[i]);
                if tile != EMPTY {
                    self.draw_tile(&mut all, tile, x, y, clear);
                }
            }
        }
        if self.king {
            self.show_small(e);
        }
        let ms = Engine::ticks(self.move_ticks).max(1);
        let start = e.now();
        loop {
            let left = (ms - (e.now() - start).min(ms as u64) as i32) * TILE / ms;
            let slide = |to: i32, step: i32| to * TILE - step * left;
            let wx = slide(self.view.0 - 5 - x0, vx);
            let wy = slide(self.view.1 - 4 - y0, vy);
            let mut window = all.part(Area::sized(wx, wy, COLUMNS * TILE, ROWS * TILE));
            if let Some(figures) = self.figures.1.as_ref().filter(|_| shown) {
                let from = Area::sized(i32::from(self.pose) * TILE, 0, TILE, TILE);
                let x = slide(self.figure.0 - x0, fx) - wx;
                let y = slide(self.figure.1 - y0, fy) - wy;
                window.draw_but(figures, from, x, y, CLEAR);
            }
            let to = e.scr.side_mut(Side::Front);
            to.draw(&window, window.whole(), VIEW.sx, VIEW.sy);
            e.frame().await;
            if left == 0 {
                break;
            }
        }
        self.small_is_old = false;
        self.drawn_view = Some(self.view);
        self.drawn_figure = shown.then_some(self.figure);
    }

    // The small map.

    fn empty_small(&mut self, e: &mut Engine) {
        if self.king {
            self.small_is_old = true;
            e.scr.side_mut(Side::Front).fill(SMALL, 0);
        }
    }
    fn show_small(&mut self, e: &mut Engine) {
        if self.small_is_old {
            self.mark.under = None;
        }
        if !self.small {
            return;
        }
        let map = &mut self.map;
        let tile = |map: &Map, i: usize| {
            let above = [map.things[1][i], map.things[0][i]];
            let first = above.into_iter().find(|&t| t != EMPTY);
            first.unwrap_or(map.base[i] as u8)
        };
        let mut cells = Vec::new();
        if self.small_is_old {
            e.scr.side_mut(Side::Front).fill(SMALL, 0);
            for (x, y) in (0..MAP).flat_map(|y| (0..MAP).map(move |x| (x, y))) {
                let byte = map.seen()[(y * 14 + x / 8) as usize];
                if byte & 0x80 >> (x % 8) != 0 {
                    cells.push((x, y));
                }
            }
        }
        for (row, column) in (0..ROWS).flat_map(|r| (0..COLUMNS).map(move |c| (r, c))) {
            let (x, y) = (self.view.0 - 5 + column, self.view.1 - 4 + row);
            let Some(i) = cell(x, y) else { continue };
            // Without its ground only things above are found.
            if self.ground || map.things[1][i] != EMPTY {
                map.seen()[(y * 14 + x / 8) as usize] |= 0x80 >> (x % 8);
                cells.push((x, y));
            }
        }
        self.mark.at = self.view;
        for (x, y) in cells {
            let tile = tile(map, (y * MAP + x) as usize);
            let bank = self.tiles.get(usize::from(tile / 64));
            if let Some((_, Some(sheet))) = bank {
                // Small tiles stand below the large ones.
                let n = i32::from(tile % 64);
                let from = Area::sized(n % 8 * 2, 256 + n / 8 * 2, 2, 2);
                let to = e.scr.side_mut(Side::Front);
                to.draw(sheet, from, SMALL.sx + x * 2, SMALL.sy + y * 2);
            }
        }
    }
    fn blink(&mut self, e: &mut Engine) {
        let m = &mut self.mark;
        if !self.king || !m.shown || cell(m.at.0, m.at.1).is_none() {
            return;
        }
        let place = |(x, y): (i32, i32)| Area::sized(SMALL.sx + x * 2, SMALL.sy + y * 2, 2, 2);
        let now = e.now();
        if m.at != m.last {
            let to = e.scr.side_mut(Side::Front);
            if let Some(c) = m.under {
                to.fill(place(m.last), c);
            }
            m.last = m.at;
            m.under = Some(to.get(place(m.at).sx, place(m.at).sy));
        }
        if now >= m.turns {
            m.turns = now + Engine::ticks(self.move_ticks + 10) as u64;
            m.color ^= 15;
            e.scr.side_mut(Side::Front).fill(place(m.at), m.color);
        }
    }

    // Walking.

    /// `K`: the next step on the map, or a direction.
    async fn keys(&mut self, e: &mut Engine, mode: u8) -> R {
        if !self.king {
            match mode {
                0 => return Ok(()),
                1..=3 => {}
                _ => {
                    e.missing(&format!("K {mode}"));
                    return Ok(());
                }
            }
            if self.arrows.1.is_none() {
                let page = self.arrows.0;
                self.arrows.1 = self.sheet(e, page)?;
            }
        }
        let menu = mode != 1;
        self.arrows_x = if menu && (self.king || mode == 2) {
            264
        } else {
            0
        };
        if mode != self.key_mode {
            (self.key_mode, self.direction, self.facing) = (mode, 0, 0);
            self.show_arrows(e);
            self.turn(e, if menu { key::UP } else { self.walk_facing });
        }
        if menu {
            self.way.clear();
        }
        if !std::mem::take(&mut self.from_mouse) {
            e.release(0xf0).await;
        }
        let answer = if menu {
            self.choose_direction(e).await
        } else {
            self.walk(e).await
        };
        e.var[1] = answer;
        if !self.from_mouse {
            e.release(0xf0).await;
        }
        Ok(())
    }
    fn step(&mut self, e: &mut Engine, key: u16) -> u16 {
        let way = self.turn(e, key) & ARROW_KEYS;
        self.walk_facing = self.facing;
        way
    }
    async fn walk(&mut self, e: &mut Engine) -> u16 {
        if let Some(way) = self.next_step() {
            self.from_mouse = true;
            return self.step(e, way);
        }
        self.hover = e.pointer();
        loop {
            if !self.king
                && let Some(way) = self.pointed(e, true)
            {
                self.turn(e, way);
            }
            let k = e.key();
            let (x, y) = e.pointer();
            let [left, right] = [vk::MOUSE_LEFT, vk::MOUSE_RIGHT].map(|b| e.mouse_held(b));
            if k & ARROW_KEYS != 0 {
                return self.step(e, k);
            }
            if k & (key::ESCAPE | key::TAB) != 0 {
                return k;
            }
            if self.king && (left || right) {
                if ARROWS.has(x, y) || !left && VIEW.has(x, y) {
                    self.from_click = true;
                    return key::CANCEL;
                }
                if !VIEW.has(x, y) {
                    return if left { key::ENTER } else { key::ESCAPE };
                }
                self.from_mouse = true;
                let to = (
                    self.view.0 - 5 + (x - VIEW.sx) / TILE,
                    self.view.1 - 4 + (y - VIEW.sy) / TILE,
                );
                self.find_way(to);
                let way = self.next_step().unwrap_or_else(|| {
                    let middle = (VIEW.sx + VIEW.ex + 1) / 2;
                    side_of(x - middle, y - (VIEW.sy + VIEW.ey + 1) / 2)
                });
                return self.step(e, way);
            }
            if k & key::CANCEL != 0 {
                self.from_click = right;
                return key::CANCEL;
            }
            if k & key::ENTER != 0 {
                if self.king {
                    return key::ENTER;
                }
                let way = if left && VIEW.has(x, y) {
                    self.side_of_figure(x, y)
                } else {
                    Some(self.facing)
                };
                if let Some(way) = way.filter(|&w| w != 0) {
                    return self.step(e, way);
                }
            }
            self.blink(e);
            e.frame().await;
        }
    }
    async fn choose_direction(&mut self, e: &mut Engine) -> u16 {
        let mut back = None;
        if std::mem::take(&mut self.from_click) {
            back = self.king.then(|| e.pointer());
            let (x, y) = (
                (ARROWS.sx + ARROWS.ex + 1) / 2,
                (ARROWS.sy + ARROWS.ey + 1) / 2,
            );
            e.move_pointer(x, y);
        }
        self.hover = e.pointer();
        let answer = loop {
            if let Some(way) = self.pointed(e, false) {
                self.turn(e, way);
            }
            let held = e.key();
            let k = self.turn(e, held);
            if k & key::CANCEL != 0 {
                break key::CANCEL;
            }
            if k & key::ENTER != 0 {
                break self.facing;
            }
            self.blink(e);
            e.frame().await;
        };
        if let Some((x, y)) = back {
            e.move_pointer(x, y);
        }
        answer
    }
    /// The direction that a moved pointer shows.
    fn pointed(&mut self, e: &Engine, in_view: bool) -> Option<u16> {
        let (x, y) = e.pointer();
        let moved = self.hover != (x, y);
        self.hover = (x, y);
        if !moved && !self.king {
            return None;
        }
        if ARROWS.has(x, y) {
            let (u, v) = (x - ARROWS.sx, y - ARROWS.sy);
            return Some(match (u >= v, u + v <= 88) {
                (true, true) => key::UP,
                (true, false) => key::RIGHT,
                (false, true) => key::LEFT,
                (false, false) => key::DOWN,
            });
        }
        (in_view && VIEW.has(x, y))
            .then(|| self.side_of_figure(x, y))
            .flatten()
    }
    fn side_of_figure(&self, x: i32, y: i32) -> Option<u16> {
        let dx = x - VIEW.sx - (self.figure.0 - self.view.0 + 5) * TILE - TILE / 2;
        let dy = y - VIEW.sy - (self.figure.1 - self.view.1 + 4) * TILE - TILE / 2;
        let on_it = dx.abs() < TILE / 2 && dy.abs() < TILE / 2;
        (!on_it).then(|| side_of(dx, dy))
    }
    /// Turn to a direction. Of two keys at once the newer one counts, when
    /// the figure can go there.
    fn turn(&mut self, e: &mut Engine, mut keys: u16) -> u16 {
        let mut way = keys & ARROW_KEYS;
        if way == 0 {
            return keys;
        }
        if way.is_power_of_two() {
            self.facing = way;
        } else {
            let other = way ^ self.facing;
            let free = STEPS
                .iter()
                .find(|s| s.0 == other)
                .map(|&(_, dx, dy)| self.map.is_free(self.figure.0 + dx, self.figure.1 + dy));
            way = match free {
                Some(true) => other,
                Some(false) => self.facing,
                None => way,
            };
            keys = keys & !ARROW_KEYS | way;
        }
        if way != self.direction {
            self.direction = way;
            self.show_arrows(e);
        }
        keys
    }
    fn show_arrows(&self, e: &mut Engine) {
        let part = |x: i32, y: i32, w, h| Area::sized(self.arrows_x + x, y, w, h);
        let lit = match self.direction {
            key::UP => Some((part(192, 304, 88, 40), 0, 0)),
            key::DOWN => Some((part(192, 352, 88, 40), 0, 48)),
            key::LEFT => Some((part(280, 304, 40, 88), 0, 0)),
            key::RIGHT => Some((part(328, 304, 40, 88), 48, 0)),
            _ => None,
        };
        for (from, x, y) in [Some((part(104, 304, 88, 88), 0, 0)), lit]
            .into_iter()
            .flatten()
        {
            let (x, y) = (ARROWS.sx + x, ARROWS.sy + y);
            if self.king {
                e.scr.copy(Side::Back, Side::Front, from, x, y, None);
            } else if let Some(s) = &self.arrows.1 {
                let from = Area::new(from.sx - s.x, from.sy - s.y, from.ex - s.x, from.ey - s.y);
                e.scr.side_mut(Side::Front).draw(s, from, x, y);
            }
        }
    }

    /// The shortest way to a cell, last step first.
    fn find_way(&mut self, to: (i32, i32)) {
        self.way.clear();
        let from = self.figure;
        let (Some(goal), Some(start)) = (cell(to.0, to.1), cell(from.0, from.1)) else {
            return;
        };
        let mut before = vec![None; CELLS];
        before[start] = Some(from);
        let mut edge = vec![from];
        for _ in 0..WAY {
            let mut next = Vec::new();
            for &(x, y) in &edge {
                for (_, dx, dy) in STEPS {
                    let near = (x + dx, y + dy);
                    if let Some(i) = cell(near.0, near.1)
                        && before[i].is_none()
                        && self.map.is_free(near.0, near.1)
                    {
                        before[i] = Some((x, y));
                        next.push(near);
                    }
                }
            }
            if before[goal].is_some() {
                break;
            }
            edge = next;
        }
        let mut at = to;
        while at != from {
            let Some(p) = cell(at.0, at.1).and_then(|i| before[i]) else {
                return self.way.clear();
            };
            self.way.push(at);
            at = p;
        }
    }
    fn next_step(&mut self) -> Option<u16> {
        let to = self.way.pop()?;
        let step = (to.0 - self.figure.0, to.1 - self.figure.1);
        let way = STEPS.iter().find(|s| (s.1, s.2) == step);
        if way.is_none() {
            // The script moved the figure elsewhere.
            self.way.clear();
        }
        way.map(|s| s.0)
    }
}

fn side_of(dx: i32, dy: i32) -> u16 {
    if dx.abs() > dy.abs() {
        if dx < 0 { key::LEFT } else { key::RIGHT }
    } else if dy < 0 {
        key::UP
    } else {
        key::DOWN
    }
}

fn hide_pointer(e: &mut Engine, hidden: bool) {
    let shape = if hidden {
        CursorShape::Hidden
    } else {
        CursorShape::Arrow
    };
    e.io.borrow_mut().cursor = Some(Cursor::Shape(shape));
}
