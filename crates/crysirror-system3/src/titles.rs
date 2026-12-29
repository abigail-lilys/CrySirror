//! What single titles do in their own way.
//!
//! The System 1 titles were each built with an engine of their own, so some
//! have openings outside the script and functions nobody else has. Later ones
//! only need help where a mouse was not foreseen.

use std::rc::Rc;

use crysirror_system35::R;
use crysirror_system35::io::{Cursor, CursorImage, CursorShape};

use crate::engine::{Engine, PictureUse};
use crate::field::Field;
use crate::screen::{Area, Side};
use crate::title::Game::{self, *};

/// State of single titles.
#[derive(Default)]
pub(crate) struct Extra {
    /// Gakuen Senki can leave its pictures out.
    no_pictures: bool,
    /// Place that was painted last on a map, and the picture of the map.
    painted: Option<(i32, i32)>,
    map: i32,
    /// Which direction a pointer on a grid moves in first.
    rows_first: bool,
    pub field: Option<Box<Field>>,
}

/// A menu that a script draws itself and reads arrow keys for. The pointer
/// moves its mark.
struct Grid {
    page: usize,
    /// Variable of the marked entry, counted from one.
    var: usize,
    x: i32,
    y: i32,
    rows: i32,
    columns: i32,
    w: i32,
    h: i32,
    /// The entries are not on the screen, so draw them.
    drawn: bool,
}

const fn grid(page: usize, var: usize, at: [i32; 2], n: [i32; 2], size: [i32; 2]) -> Grid {
    Grid {
        page,
        var,
        x: at[0],
        y: at[1],
        rows: n[0],
        columns: n[1],
        w: size[0],
        h: size[1],
        drawn: false,
    }
}
const fn yakata3(shift: usize) -> [Grid; 6] {
    [
        // Main menu, choice of a game, and the questions of a quiz.
        grid(71, 61 - shift, [463, 28], [5, 1], [162, 48]),
        grid(72, 60 - shift, [32, 0], [2, 3], [192, 138]),
        grid(35, 61 - shift, [192, 136], [3, 1], [256, 56]),
        grid(37, 61 - shift, [192, 136], [3, 1], [256, 56]),
        grid(39, 61 - shift, [192, 136], [3, 1], [256, 56]),
        Grid {
            drawn: true,
            ..grid(36, 61 - shift, [200, 200], [1, 5], [48, 48])
        },
    ]
}
const YAKATA3_CD: [Grid; 6] = yakata3(0);
const YAKATA3_FD: [Grid; 6] = yakata3(2);
const ONLY_YOU: [Grid; 1] = [grid(7, 235, [392, 0], [2, 3], [48, 48])];

impl Engine {
    /// Openings that System 1 titles show before their script.
    pub(crate) async fn opening(&mut self) -> R {
        match self.game {
            LittleVampire => {
                self.play_music(4);
                self.show_picture(3, -1);
                self.sleep(2000).await;
                self.show_picture(38, -1);
                self.wait_page().await?;
                self.draw_box(0);
            }
            GakuenSenki => {
                self.audio.tracks[1] = 1;
                self.show_picture(302, -1);
                self.sleep(3000).await;
                self.show_picture(303, -1);
                self.sleep(3000).await;
                self.play_music(1);
                self.show_picture(304, -1);
                self.sleep(4000).await;
            }
            Intruder => {
                self.show_picture(77, -1);
                self.sleep(1667).await;
                self.show_picture(74, -1);
            }
            Crescent => {
                self.play_music(2);
                self.show_picture(1, -1);
                self.sleep(3000).await;
                self.show_picture(81, -1);
            }
            _ => {}
        }
        Ok(())
    }

    /// Commands of System 1 that a title has for itself. False when it uses
    /// the common one.
    pub(crate) async fn own_command(&mut self, command: u8, a: &[i32; 30]) -> R<bool> {
        match (self.game, command) {
            (GakuenSenki, b'G') => {
                let no = if a[0] == 3 { 94 } else { a[0] };
                self.senki_picture(no);
            }
            (GakuenSenki, b'Y') => return self.senki(a[0], a[1]).await,
            (GakuenSenki, b'Z') => self.senki_face(a[1]),
            (Intruder, b'G') => {
                let no = match a[0] {
                    97 => 96,
                    98 => 97,
                    n => n,
                };
                self.show_picture(no, -1);
                if no == 94 {
                    self.sleep(400).await;
                }
                if matches!(no, 81 | 82) {
                    self.extra.map = no;
                }
            }
            (Intruder, b'U') => {
                self.show_picture(a[0], 11);
                if a[0] == 5 {
                    self.sleep(400).await;
                }
            }
            (Intruder, b'Y') => return self.intruder(a[0], a[1]).await,
            (Intruder, b'Z') => self.intruder_map(a[0], a[1]).await?,
            (Crescent, b'Y' | b'Z') => {
                if a[0] == 2 {
                    self.var[39..=48].fill(0);
                }
                self.y1(a[0], a[1]).await?;
            }
            (Tengu, b'Y') if a[0] == 130 => self.tengu_ending(a[1]).await?,
            (Tengu, b'Z') if a[0] == 10 => {}
            (Tengu, b'Z') if a[0] == 20 => match a[1] {
                20 => self
                    .scr
                    .copy_bytes(8, 8, 46, 144, (Side::Front, Side::Back)),
                21 => self
                    .scr
                    .copy_bytes(8, 8, 46, 144, (Side::Back, Side::Front)),
                _ => {}
            },
            (Rance2 | Rance2Hint, b'G') => {
                self.show_picture(a[0], -1);
                self.extra.painted = None;
            }
            (Rance2 | Rance2Hint, b'Y') => match a[0] {
                7 => {
                    let right = match a[1] {
                        6 => 424,
                        7 => 640,
                        _ => return Ok(true),
                    };
                    let area = Area::new(0, 0, right, 276);
                    self.scr.side_mut(Side::Front).fill(area, 0);
                }
                // Parts of a sound driver that is not there.
                12 | 13 => {}
                20 => self.show_picture(a[1], -1),
                _ => return Ok(false),
            },
            (Rance2 | Rance2Hint, b'Z') => {
                if let Some((x, y)) = self.extra.painted.replace((a[0], a[1])) {
                    self.scr.paint(x, y, 0);
                }
                self.scr.paint(a[0], a[1], 3);
            }
            (g, b'Y') if g.is_dps() => match a[0] {
                2 => self.var[..=20].fill(0),
                7 => {
                    if a[1] == 1 {
                        let area = Area::new(40, 8, 598, 270);
                        self.scr.side_mut(Side::Front).fill(area, 0);
                    }
                }
                255 => return Err(crysirror_system35::Stop::Quit),
                _ => return Ok(false),
            },
            _ => return Ok(false),
        }
        Ok(true)
    }

    // Gakuen Senki.

    fn senki_picture(&mut self, no: i32) {
        if !self.extra.no_pictures {
            self.show_picture(no, -1);
        }
    }
    async fn senki(&mut self, what: i32, p: i32) -> R<bool> {
        match what {
            1 => self.y1(4, p).await?,
            2 => {
                let last = (p.max(0) as usize).min(511);
                self.var[..=last].fill(0);
            }
            3 => self.show_text(p.to_string().as_bytes()).await?,
            4 if p == 0 => self.play_music(1),
            4 => self.stop_music(),
            5 => self.extra.no_pictures = p != 0,
            6 | 7 => {}
            _ => self.missing(&format!("Y {what}")),
        }
        Ok(true)
    }
    /// Pictures of enemies, and faces in a row below.
    fn senki_face(&mut self, p: i32) {
        let (from, x) = match p {
            46 => return,
            30 => (Area::new(10, 182, 48, 224), 7),
            34..=39 => (Area::new(269, 182, 307, 224), (39 - p) * 37 + 45),
            40..=45 => {
                let x = (45 - p) * 37 + 45;
                (Area::new(x + 2, 182, x + 38, 224), x)
            }
            _ => return self.senki_picture(p + 250),
        };
        self.picture_behind(296);
        self.scr.copy(Side::Back, Side::Front, from, x, 210, None);
    }

    // Intruder.

    async fn intruder(&mut self, what: i32, p: i32) -> R<bool> {
        match what {
            0 => self.clear_text(true),
            1 => {
                self.wait_page().await?;
            }
            2 if p == 0 => self.halt().await?,
            2 => self.sleep(100).await,
            3 => self.sleep(p * 1000).await,
            255 => self.halt().await?,
            _ => self.missing(&format!("Y {what}")),
        }
        Ok(true)
    }
    async fn intruder_map(&mut self, what: i32, p: i32) -> R {
        const HERE: u8 = 18;
        const SEEN: u8 = 21;
        match (what, p) {
            (1, 1..=4) => {
                if self.extra.map != 0 {
                    self.show_picture(self.extra.map, -1);
                    if let Some((x, y)) = self.extra.painted {
                        self.scr.paint(x, y, HERE);
                    }
                }
                let arrow = ["＜", "∧", "＞", "∨"][p as usize - 1];
                self.draw_line(456, 103, arrow, 24, 16).await;
            }
            (2, 0) => {
                let area = Area::new(0, 0, 640, 400);
                self.scr.side_mut(Side::Front).fill(area, 0);
            }
            (2, _) => {
                self.show_picture(74, 8);
                self.show_picture(81, -1);
                self.extra.map = 81;
            }
            (3, _) => self.y1(4, p).await?,
            (460..=625, 20..=55) => {
                if let Some((x, y)) = self.extra.painted.replace((what, p * 2)) {
                    self.scr.paint(x, y, SEEN);
                }
                self.scr.paint(what, p * 2, HERE);
            }
            _ => self.extra.painted = None,
        }
        Ok(())
    }

    /// The end of Abunai Tengu Densetsu.
    async fn tengu_ending(&mut self, last: i32) -> R {
        let out = (Side::Back, Side::Front);
        self.sleep(2000).await;
        self.show_picture(180, -1);
        self.sleep(2000).await;
        self.draw_box(0);
        self.picture_behind(173);
        self.scr.copy_bytes(0x1ecd, 0x3a2a, 8, 60, out);
        self.sleep(667).await;
        self.scr.copy_bytes(0x1b65, 0x262e, 8, 60, out);
        self.scr.copy_bytes(0x2e25, 0x38ee, 7, 9, out);
        self.sleep(667).await;
        self.scr.copy_bytes(0x1914, 0x1914, 8, 63, out);
        self.sleep(667).await;
        self.scr.copy_bytes(0x182c, 0x182c, 7, 50, out);
        self.sleep(667).await;
        self.scr
            .copy_bytes(0, 0x1ecd, 32, 60, (Side::Back, Side::Back));
        self.sleep(667).await;
        for i in 0x2306 + 12..=0x2306 + 57 {
            self.scr.copy_bytes(i, i, 1, 165, out);
        }
        // Six seconds, or until a key is pressed.
        let end = self.now() + 6000;
        while self.now() < end && self.key() == 0 {
            self.frame().await;
        }
        while self.now() < end && self.key() != 0 {
            self.frame().await;
        }
        self.draw_box(last);
        Ok(())
    }

    // Menus that only knew arrow keys.

    /// `K 3` in a menu that the script draws: give the arrow key that leads to
    /// the pointer. False when the page is no such menu.
    pub(crate) async fn pointer_choice(&mut self) -> R<bool> {
        let all: &[Grid] = match self.game {
            Yakata3Cd => &YAKATA3_CD,
            Yakata3Fd => &YAKATA3_FD,
            Onlyyou => &ONLY_YOU,
            _ => return Ok(false),
        };
        let Some(g) = all.iter().find(|g| g.page == self.sc.page) else {
            return Ok(false);
        };
        let area = Area::new(g.x - 6, g.y - 6, g.x + g.w * g.columns + 6, g.y + g.h + 6);
        let marked = i32::from(self.var[g.var]) - 1;
        if g.drawn {
            let s = self.menu_style;
            self.scr.window(area, true, s.frame, s.back);
            let color = self.text_style.color;
            self.draw_line(g.x, g.y, "１２３４５", g.w, color).await;
            let x = g.x + g.w * marked;
            let mark = Area::new(x, g.y, x + g.w, g.y + g.h);
            self.scr.side_mut(Side::Front).outline(mark, color);
        }
        self.extra.rows_first = !self.extra.rows_first;
        let key = loop {
            let (x, y) = self.pointer();
            let whole = Area::sized(g.x, g.y, g.w * g.columns, g.h * g.rows);
            if whole.has(x, y) {
                let (row, column) = ((y - g.y) / g.h, (x - g.x) / g.w);
                let way = |to: i32, from: i32, less: u16, more: u16| match to.cmp(&from) {
                    std::cmp::Ordering::Less => less,
                    std::cmp::Ordering::Equal => 0,
                    std::cmp::Ordering::Greater => more,
                };
                let rows = way(row, marked.div_euclid(g.columns), 1, 2);
                let columns = way(column, marked.rem_euclid(g.columns), 4, 8);
                let [first, second] = if self.extra.rows_first {
                    [rows, columns]
                } else {
                    [columns, rows]
                };
                if first | second != 0 {
                    break if first != 0 { first } else { second };
                }
            }
            let k = self.key();
            if k != 0 {
                self.release(0xff).await;
                break k;
            }
            self.frame().await;
        };
        self.set_rnd(key.into());
        if g.drawn {
            self.scr.side_mut(Side::Front).fill(area, 0);
        }
        Ok(true)
    }

    // Pointer pictures.

    /// Ten pointers of sixteen pixels stand side by side in a picture. They
    /// are shown twice as large, white with a black edge.
    pub(crate) fn read_cursors(&mut self, no: i32) {
        let place = self.place.replace((0, 0));
        let uses: PictureUse = self.picture_use;
        self.draw_picture(no, -1, Side::Back, uses);
        self.place = place;
        for i in 0..10 {
            let on = |x: i32, y: i32| {
                (0..32).contains(&x)
                    && (0..32).contains(&y)
                    && self.scr.back.get(x / 2 + 16 * i, y / 2) & 15 != 0
            };
            let mut rgba = Vec::with_capacity(32 * 32 * 4);
            for y in 0..32 {
                for x in 0..32 {
                    let edge = on(x - 1, y) || on(x + 1, y) || on(x, y - 1) || on(x, y + 1);
                    rgba.extend(match (on(x, y), edge) {
                        (true, _) => [255; 4],
                        (_, true) => [0, 0, 0, 255],
                        _ => [0; 4],
                    });
                }
            }
            self.cursors[i as usize] = Some(Rc::new(CursorImage {
                width: 32,
                height: 32,
                hot_x: 2,
                hot_y: 2,
                rgba,
            }));
        }
    }
    pub(crate) fn choose_cursor(&mut self, index: i32) {
        let cursor = match index {
            0 => Some(Cursor::Shape(CursorShape::Arrow)),
            _ => usize::try_from(index - 1)
                .ok()
                .and_then(|i| self.cursors.get(i)?.clone())
                .map(Cursor::Image),
        };
        if cursor.is_some() {
            self.io.borrow_mut().cursor = cursor;
        }
    }
}

/// Titles that the reference implementation lists as not playable with it.
pub fn is_incomplete(game: Game) -> bool {
    matches!(
        game,
        Rance | Rance2 | Rance3 | Rance4 | Rance4Opt | Toushin | Toushin2 | Dalk | AyumiLiveFull
    )
}
