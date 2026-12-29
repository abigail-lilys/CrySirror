// SPDX-License-Identifier: MPL-2.0
//! Album index for 0x419970. Entries refer to the owner's BG archive.
use super::{Context, Machine, Result, Scripts, ensure};

// 0x42f450, first variation and count for each thumbnail.
const PAGES: [[(usize, usize); 20]; 5] = [
    [
        (0, 0),
        (0, 0),
        (0, 1),
        (1, 2),
        (3, 1),
        (0, 0),
        (0, 0),
        (4, 1),
        (5, 1),
        (6, 1),
        (7, 3),
        (10, 3),
        (13, 1),
        (14, 1),
        (15, 1),
        (16, 1),
        (17, 3),
        (20, 1),
        (21, 2),
        (23, 1),
    ],
    [
        (0, 0),
        (0, 0),
        (0, 0),
        (0, 1),
        (1, 1),
        (2, 2),
        (4, 1),
        (5, 1),
        (6, 1),
        (7, 1),
        (0, 0),
        (0, 0),
        (8, 2),
        (10, 1),
        (11, 1),
        (0, 0),
        (0, 0),
        (12, 1),
        (13, 1),
        (14, 1),
    ],
    [
        (0, 0),
        (0, 0),
        (0, 1),
        (1, 4),
        (5, 3),
        (8, 1),
        (9, 2),
        (0, 0),
        (11, 1),
        (12, 3),
        (15, 2),
        (17, 2),
        (0, 0),
        (19, 1),
        (20, 1),
        (21, 2),
        (23, 1),
        (24, 2),
        (26, 2),
        (28, 1),
    ],
    [
        (0, 0),
        (0, 0),
        (0, 1),
        (1, 1),
        (2, 2),
        (4, 4),
        (8, 2),
        (10, 2),
        (0, 0),
        (12, 1),
        (13, 1),
        (14, 1),
        (15, 3),
        (0, 0),
        (18, 1),
        (19, 1),
        (20, 1),
        (21, 1),
        (0, 0),
        (22, 1),
    ],
    [
        (0, 0),
        (0, 0),
        (0, 1),
        (1, 1),
        (0, 0),
        (2, 2),
        (4, 1),
        (5, 1),
        (6, 1),
        (0, 0),
        (7, 1),
        (8, 2),
        (10, 1),
        (11, 1),
        (0, 0),
        (12, 2),
        (14, 1),
        (15, 1),
        (16, 1),
        (0, 0),
    ],
];
// 0x42f0d0. Archive identifiers, in progress flag order.
const NAMES: [&str; 111] = [
    "EV_yu01", "EV_yu14a", "EV_yu14b", "EV_yu14c", "EV_yu14d", "EV_yu16a", "EV_yu16b", "EV_yu16c",
    "EV_yu02", "EV_yu11a", "EV_yu11b", "EV_yu13", "EV_yu15a", "EV_yu15b", "EV_yu15c", "EV_yu03a",
    "EV_yu03b", "EV_yu04a", "EV_yu04b", "EV_yu05", "EV_yu06", "EV_yu07", "EV_yu12", "EV_yu17",
    "EV_yu08a", "EV_yu08b", "EV_yu09a", "EV_yu09b", "EV_yu10", "EV_ha01", "EV_ha13a", "EV_ha13b",
    "EV_ha06", "EV_ha02a", "EV_ha11", "EV_ha12", "EV_ha03a", "EV_ha03b", "EV_ha03c", "EV_ha03d",
    "EV_ha03e", "EV_ha03f", "EV_ha05", "EV_ha04", "EV_ha14", "EV_ha07", "EV_ha15a", "EV_ha15b",
    "EV_ha15c", "EV_ha08", "EV_ha10a", "EV_ha10b", "EV_ha09", "EV_sa01", "EV_sa11", "EV_sa06a",
    "EV_sa06b", "EV_sa02a", "EV_sa02b", "EV_sa02c", "EV_sa02d", "EV_ky03a", "EV_ky03b", "EV_sa12a",
    "EV_sa12b", "EV_sa13", "EV_sa04", "EV_sa05", "EV_sa14a", "EV_sa14b", "EV_sa14c", "EV_sa10",
    "EV_sa07", "EV_sa03", "EV_sa08", "EV_sa09", "EV_ku01", "EV_ku02", "EV_ku11a", "EV_ku11b",
    "EV_ku03", "EV_ku04", "EV_ku05", "EV_ku10", "EV_ku06a", "EV_ku06b", "EV_ku12", "EV_ku07",
    "EV_ku13", "EV_ku08", "EV_ku09", "EV_iz01", "EV_iz02", "EV_iz09a", "EV_iz09b", "EV_iz03",
    "EV_iz10", "EV_iz04", "EV_iz05", "EV_iz11a", "EV_iz11b", "EV_iz06a", "EV_iz12", "EV_iz07a",
    "EV_iz07b", "EV_iz13", "EV_iz08", "EV_iz14", "EV_ky04a", "EV_ky05", "EV_ky06",
];
const OFFSETS: [usize; 5] = [29, 76, 0, 53, 91];
const BASE: [i32; 5] = [0, 25, 41, 71, 95];

impl Machine {
    fn album_unlocked(&self, i: usize) -> bool {
        self.var(600 + i) != 0
            || self.var(1264 + i) != 0
            || self
                .progress
                .images
                .contains(&NAMES[i].to_ascii_lowercase())
    }
    fn variations(&self, page: usize, cell: usize) -> Vec<usize> {
        let Some(&(start, count)) = PAGES[page].get(cell) else {
            return Vec::new();
        };
        let i = OFFSETS[page] + start;
        (i..i + count).filter(|&n| self.album_unlocked(n)).collect()
    }

    pub(super) fn never_album(&mut self, code: i32, scripts: &dyn Scripts) -> Result<()> {
        let page = self.var(108).saturating_sub(1).clamp(0, 4) as usize;
        let cell = self.var(111) as usize;
        let variation = self.var(113) as usize;
        match code {
            0 => {
                let [x, y] = self.pointer;
                let mut row = self.var(108).clamp(0, 5);
                if self.buttons & 1 != 0 {
                    row = if row <= 1 { 5 } else { row - 1 };
                } else if self.buttons & 2 != 0 {
                    row = row % 5 + 1;
                } else if y != 2000 {
                    row = 0;
                    if (187..600).contains(&y) {
                        for (i, left, right, dx) in [
                            (3, 248, 520, -248),
                            (1, 0, 278, 272),
                            (4, 478, 671, 72),
                            (2, 46, 276, 697),
                            (5, 595, 787, 378),
                        ] {
                            if (left..right).contains(&x)
                                && let Some((archive, name)) = self.state.native.sources.get(&24)
                                && scripts.picture_pixel(
                                    *archive,
                                    name,
                                    (x + dx) as u32,
                                    (y - 187) as u32,
                                )? >> 24
                                    > 100
                            {
                                row = i;
                            }
                        }
                    }
                }
                self.set_var(108, row);
                let t = &mut self.state.run;
                t.set(0, if row == 0 { 0 } else { 0x20008000 });
                if row > 0 {
                    t.set(35, 0x180000 + row - 1);
                    t.set(34, 200);
                    t.set(33, 187 << 16);
                    t.set(32, [0, 46, 248, 478, 595][row as usize - 1] << 16);
                }
            }
            1 => {
                let threads = &mut self.state.native.program.album_threads;
                if self.state.memory[109] == 0 {
                    threads.clear();
                }
                ensure!(threads.len() < 80, "KID album thread limit");
                threads.push(self.state.run.id);
                self.state.memory[109] = threads.len() as i32;
            }
            2 => {
                let mut handles = self.state.native.program.album_threads.clone().into_iter();
                for (cell, &(_, count)) in PAGES[page].iter().enumerate() {
                    let shown = self.variations(page, cell);
                    for j in 0..count {
                        let handle = handles.next().context("KID missing thumbnail thread")?;
                        let t = self.state.other(handle)?;
                        let frame = shown.get(j).map_or(0, |n| (n - OFFSETS[page] + 1) as i32);
                        let y = 90 + 140 * (cell as i32 / 5);
                        let x = 150 * (cell as i32 % 5) + 40;
                        t.set(0, 0x20000000);
                        t.set(32, (x + j as i32 * 8) << 16);
                        t.set(33, (y - 640 - j as i32 * 8) << 16);
                        t.set(34, 500 - 2 * j as i32);
                        t.set(35, 0x190000 + BASE[page] + frame);
                        t.set(94, (j as i32) << 16);
                        for (k, dy) in [[-20, 20, 0], [-28, 12, -8], [-24, 4, -16], [-16, -4, -16]]
                            [j]
                            .into_iter()
                            .enumerate()
                        {
                            t.set(88 + k as i32, (y + dy) << 16);
                        }
                        t.set(92, (y - 40 + 8 * j as i32) << 16);
                    }
                }
                self.set_var(111, 255);
            }
            3 => {
                let [x, y] = self.pointer;
                let mut index = 255;
                if y == 2000 {
                    index = cell;
                    let step = match self.buttons & 15 {
                        1 => -1,
                        2 => 1,
                        4 => -5,
                        8 => 5,
                        _ => 0,
                    };
                    if step != 0 {
                        let mut next = if cell < 20 {
                            cell as i32
                        } else if step > 0 {
                            -step
                        } else {
                            0
                        };
                        for _ in 0..20 {
                            next = (next + step).rem_euclid(20);
                            if PAGES[page][next as usize].1 != 0 {
                                index = next as usize;
                                break;
                            }
                        }
                    }
                } else {
                    for (i, &(_, count)) in PAGES[page].iter().enumerate() {
                        let left = 48 + 150 * (i as i32 % 5);
                        let top = 50 + 140 * (i as i32 / 5);
                        if count != 0
                            && (left - 8..left + 120).contains(&x)
                            && (top..top + 98).contains(&y)
                        {
                            index = i;
                            break;
                        }
                    }
                }
                self.set_var(111, index as i32);
                let locked = self.variations(page, index).is_empty();
                let t = self.thread_in(112)?;
                t.set(0, 0);
                if index < 20 {
                    let count = PAGES[page][index].1 as i32;
                    t.set(0, 0x20008000);
                    t.set(
                        32,
                        (150 * (index as i32 % 5) - 2 - i32::from(count == 1)) << 16,
                    );
                    t.set(
                        33,
                        (140 * (index as i32 / 5) + 7 + i32::from(count >= 3)) << 16,
                    );
                    t.set(35, 0x1a0000 + count - 1 + 4 * i32::from(locked));
                }
            }
            4 | 10 => {
                let index = if code == 10 {
                    variation.saturating_add(1)
                } else {
                    0
                };
                let exists = index < self.variations(page, cell).len();
                self.set_var(113, index.min(4) as i32);
                self.state.run.set(7, i32::from(exists == (code == 4)));
            }
            5 => {
                let id = *self
                    .variations(page, cell)
                    .get(variation)
                    .context("KID locked album cell")?;
                let surface = 28 + (variation & 1) as i32;
                self.load_picture(surface, 1, NAMES[id], scripts)?;
                let picture = &self.state.native.surfaces[&surface];
                self.set_var(
                    119,
                    if picture.height > 600 {
                        1
                    } else if picture.width > 800 {
                        2
                    } else {
                        0
                    },
                );
                self.set_var(8, self.var(7));
                self.set_var(7, variation as i32);
                let t = self.thread_in(115 + variation)?;
                for (at, v) in [(0, 0x20010000), (32, 0), (33, 0), (34, 600), (36, 16)] {
                    t.set(at, v);
                }
            }
            6..=9 => {
                let index = 115
                    + usize::try_from(self.var(7))
                        .ok()
                        .filter(|&n| n < 4)
                        .context("KID album layer")?;
                let t = self.thread_in(index)?;
                let alpha = t.field(36);
                match code {
                    6 | 7 => {
                        t.set(36, alpha.saturating_add(32));
                        if alpha > 223 {
                            t.set(0, 0x20000000);
                            t.set(34, 550);
                            if code == 7 && (0..4).contains(&self.var(8)) {
                                self.thread_in(115 + self.var(8) as usize)?.set(0, 0);
                            }
                        }
                    }
                    8 => {
                        t.set(0, 0x20010000);
                        t.set(34, 600);
                        t.set(36, 240);
                    }
                    _ => {
                        if alpha >= 32 {
                            t.set(36, alpha - 32);
                        } else {
                            t.set(0, 0);
                        }
                    }
                }
            }
            11 => self
                .state
                .run
                .set(7, if self.flag(17) { 0 } else { self.var(119) }),
            12 | 13 => {
                let vertical = self.var(119) == 1;
                let axis = if vertical { 33 } else { 32 };
                let extent = if vertical { 600 } else { 480 } << 16;
                let step = if code == 13 {
                    -20
                } else if self.held & (if vertical { 4 } else { 1 }) != 0 {
                    -20
                } else if self.held & (if vertical { 8 } else { 2 }) != 0 {
                    20
                } else {
                    0
                };
                let skip = code == 13 && self.buttons & 0x120 != 0;
                let t = self.thread_in(115 + self.var(7).clamp(0, 3) as usize)?;
                let pos = if skip {
                    -extent
                } else {
                    t.field(axis).saturating_add(step << 16).clamp(-extent, 0)
                };
                t.set(axis, pos);
                if code == 13 {
                    self.set_flag(17, pos == -extent);
                    self.state.run.set(7, i32::from(pos != -extent));
                }
            }
            _ => {}
        }
        Ok(())
    }
}
