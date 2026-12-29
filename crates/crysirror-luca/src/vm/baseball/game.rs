// SPDX-License-Identifier: MPL-2.0
//! LB_EN GMFUNC. Each matchup copies two players to the VM's scratch
//! banks. Later script expressions read both the rolls and these copies.
use super::*;
type Stats = [i32; 7];
enum Player {
    Field(i32),
    Runner(u16),
    Batter,
}
use Player::*;

fn advantage(a: i32, b: i32) -> i32 {
    let sum = a + b;
    if sum == 0 {
        return 0;
    }
    let weight = 60 + 10 * (sum / 30).clamp(0, 4);
    weight * (100 * (a - b) / sum) / 100 / 2
}
fn mean(a: i32, b: i32) -> i32 {
    (a + b) / 2
}
impl Scenario {
    fn roll(&mut self, n: i32) -> i32 {
        let rng = self
            .baseball
            .random
            .get_or_insert_with(|| Box::new(random::Random::new(5489)));
        (rng.next() % n as u32) as i32
    }
    fn chance(&mut self, p: i32) -> bool {
        let x = self.roll(101);
        x < p || (x == p && p >= 50)
    }
    fn contest(&mut self, a: i32, b: i32) -> i32 {
        let base = if a + b == 0 { 0 } else { 50 + advantage(a, b) };
        (base + self.roll(9) - 4).clamp(0, 100)
    }
    // 0x51DAD0, 0x51DC80, 0x51DE40. The field and batting
    // arrays are different permutations of the same roster.
    fn player(&mut self, slot: u16, player: Player) -> Result<()> {
        let side = self.lb_number(if matches!(player, Field(_)) { 352 } else { 351 });
        ensure!((0..=1).contains(&side), "invalid GM side {side}");
        let (base, pos) = match player {
            Field(n) => (6142, n),
            Runner(n) => (6124, self.lb_number(6190 + n)),
            Batter => (6124, self.lb_number(6162 + side as u16)),
        };
        ensure!((0..9).contains(&pos), "invalid GM position {pos}");
        let actor = self.lb_number(base + (side * 9 + pos) as u16);
        ensure!((0..20).contains(&actor), "invalid GM actor {actor}");
        for (src, dest) in [(6076, 6099), (309, 379)]
            .into_iter()
            .chain((0..7).map(|s| (22182 + 20 * s, 22322 + 5 * s)))
        {
            self.lb_set(dest + slot, self.lb_number(src + actor as u16))?;
        }
        Ok(())
    }
    // 0x51D810. Stamina controls the inning adjustment to six stats.
    fn adjusted(&mut self, slot: u16) -> Result<Stats> {
        let mut row = std::array::from_fn(|i| self.lb_number(22322 + slot + 5 * i as u16));
        let weight = match row[1] {
            v @ 0..=99 => 15 - v / 10,
            v @ 100..=199 => 10 - v / 20,
            _ => 0,
        };
        let delta = weight * self.lb_number(6186);
        for (i, v) in row[..6].iter_mut().enumerate() {
            *v = (*v + delta).clamp(0, 999);
            self.lb_set(22322 + slot + 5 * i as u16, *v)?;
        }
        Ok(row)
    }
    fn matchup(&mut self, a: Player, b: Player) -> Result<(Stats, Stats)> {
        self.player(0, a)?;
        self.player(1, b)?;
        Ok((self.adjusted(0)?, self.adjusted(1)?))
    }
    pub(super) fn match_action(&mut self, op: u16) -> Result<()> {
        match op {
            1 => {
                if self.roll(1001) < 20 {
                    self.player(0, Field(0))?;
                    if let Some(i) = (0..3).find(|i| self.lb_number(6190 + i) != -1) {
                        self.lb_set(6211, i.into())?;
                        let a = self.adjusted(0)?;
                        let b = self.adjusted(1)?;
                        let result = self.contest(mean(a[4], a[5]), mean(b[2], b[3]));
                        self.lb_set(6224, i32::from(result >= 50))?;
                    }
                }
            }
            2 => self.steal()?,
            3 => {
                self.lb_set(6213, 0)?;
                if self.lb_number(341 + self.field_side()?) == 0 {
                    for n in 0..self.lb_number(6187).clamp(0, 2) {
                        self.player(0, Field(0))?;
                        let p = self.adjusted(0)?;
                        let chance =
                            (advantage(mean(p[1], p[4]), 80) * 160 / 100 + 10).clamp(10, 100);
                        if self.chance(chance) {
                            let index = if n == 0 {
                                self.roll(7)
                            } else {
                                7 + self.roll(2)
                            };
                            if self.lb_number(332 + index as u16) != 0 {
                                self.lb_set(6213, index)?
                            }
                        }
                    }
                }
            }
            4 => self.pitch()?,
            8..=24 => self.field_play(op)?,
            25 => self.tag_up()?,
            26 | 27 => self.throws(op == 27)?,
            28 | 29 => self.advance_runners(op == 29)?,
            _ => bail!("unsupported GMFUNC {op}"),
        }
        Ok(())
    }
    fn field_side(&self) -> Result<u16> {
        let side = self.lb_number(352);
        ensure!((0..2).contains(&side), "invalid defending side");
        Ok(side as u16)
    }
    fn steal(&mut self) -> Result<()> {
        let plan = self.lb_number(6208);
        if matches!(plan, 1 | 2 | 4 | 7) {
            if self.roll(100) < 40 {
                self.lb_set(358, 1)?;
            }
            self.lb_set(6209, self.lb_number(6209) + 1)?;
            if self.lb_number(6209) >= 2 {
                self.lb_set(358, 1)?;
            }
            if self.lb_number(358) == 1 {
                for base in 0..3 {
                    let go = match plan {
                        1 => match self.lb_number(6194) {
                            1 | 5 => base == 0,
                            2 => base == 1,
                            _ => false,
                        },
                        2 => base < 2,
                        4 => self.lb_number(6190 + base) != -1,
                        _ => base == 2,
                    };
                    if go {
                        self.lb_set(359 + base, 1)?;
                    }
                }
            }
        } else if plan == 0 && self.roll(1001) < 20 {
            for i in [1, 0] {
                if self.lb_number(6190 + i) != -1
                    && (self.lb_number(6191 + i) == -1 || self.lb_number(360 + i) == 1)
                {
                    let (a, b) = self.matchup(Runner(i), Field(1))?;
                    if self.contest(mean(a[2], a[5]), mean(b[0], b[4])) >= 40 {
                        self.lb_set(359 + i, 1)?;
                    }
                }
            }
        }
        Ok(())
    }
    fn luck(&mut self, value: i32) -> i32 {
        let n = value / 4;
        if n == 0 {
            0
        } else {
            n.min(0) + self.roll(n.abs() + 1)
        }
    }
    fn field_play(&mut self, op: u16) -> Result<()> {
        let pos = self.lb_number(6221);
        let side = self.field_side()?;
        if op >= 20 && pos == 7 && self.lb_number(345 + side) == 0 {
            return self.lb_set(6222, 6);
        }
        let (a, b) = self.matchup(Field(pos), Batter)?;
        let (x, y) = match op {
            8..=10 | 19 | 20 => {
                let x = if op == 20 { mean(a[2], a[5]) } else { a[4] };
                let y = if matches!(op, 9 | 10) { b[4] } else { b[0] };
                (x + self.luck(a[6]), y + self.luck(b[6]))
            }
            11..=13 => (mean(a[2], a[4]), mean(b[4], b[5])),
            14..=18 => (mean(a[3], a[4]), b[0]),
            _ => (mean(a[2], a[5]), b[0]),
        };
        let bias = match self.lb_number(6219) {
            0 => 3,
            2 => -3,
            3 => -6,
            _ => 0,
        };
        let offset = match op {
            15 => 5,
            16 | 22 => -5,
            17 | 21 => 0,
            18 | 23 => -10,
            24 => -15,
            _ => 10,
        };
        let score = self.contest(x, y) + bias + offset;
        let zone = self.lb_number(6218);
        let result = match op {
            10 | 19
                if self.lb_number(6189) < 2 && matches!(self.lb_number(6194), 1 | 4 | 5 | 7) =>
            {
                3
            }
            8..=10 | 19 | 20 => {
                if score >= if op == 20 { 35 } else { 50 } {
                    3
                } else {
                    5
                }
            }
            11..=14 => {
                if score >= 50 {
                    1
                } else {
                    5
                }
            }
            15..=18 if score >= 50 => {
                if op < 17 {
                    1
                } else {
                    3
                }
            }
            15 | 17 => [0, 4, 5][self.roll(3) as usize],
            16 | 18 => [0, 2, 4, 5][self.roll(4) as usize],
            _ if score >= 50 => 3,
            21 | 22 if score < 35 => 4 + self.roll(2),
            21 if score >= 40 || matches!(zone, 36..=38) => 1,
            21 | 22 if matches!(zone, 23..=25) => 5,
            23 if score < 29 => 5,
            _ => 0,
        };
        self.lb_set(6222, result)?;
        if matches!(op, 16 | 18 | 21..=24) && score >= 50 {
            if self.lb_number(341 + side) == 0 {
                let (a, b) = self.matchup(Field(pos), Batter)?;
                if self.chance((advantage(a[6], b[6]) * 80 / 100 + 3).clamp(3, 100)) {
                    self.lb_set(373, 1)?;
                }
            }
            if op == 24 && self.lb_number(373) == 0 {
                self.lb_set(6222, 0)?;
            }
        }
        Ok(())
    }
}

impl Scenario {
    // 0x51E7C0. A called pitch can bypass contact entirely. Preserve
    // the previous contact and landing cells on those paths.
    fn pitch(&mut self) -> Result<()> {
        let plan = self.lb_number(6208);
        let running = self.lb_number(358) != 0;
        let bunt = matches!(plan, 5 | 6) || plan == 7 && running;
        self.lb_set(6214, bunt.into())?;
        let special = self.lb_number(6213);
        ensure!((0..=8).contains(&special), "invalid GM pitch {special}");
        let mut kind = 0;
        if special == 0 {
            self.player(0, Field(0))?;
            let p = self.adjusted(0)?;
            let chance = (2 * advantage(mean(p[1], p[4]), 70) + 30).clamp(20, 100);
            if !self.chance(chance) {
                kind = 1;
                for outcome in [2, 3] {
                    if outcome == 3 && (kind != 1 || self.lb_number(6194) == 0 || plan != 0) {
                        break;
                    }
                    if self.roll(1001) < 50 {
                        self.player(0, Field(0))?;
                        let p = self.adjusted(0)?;
                        if self.chance((advantage(80, p[4]) * 70 / 100 + 2).clamp(2, 100)) {
                            kind = outcome;
                        }
                    }
                }
            }
        }
        self.lb_set(6215, kind)?;
        if kind <= 1 {
            let (a, b) = self.matchup(Batter, Field(0))?;
            let bonus = [0, 10, 20, 20, 20, 30, 30, 30, 60][special as usize];
            let diff = advantage(mean(a[3], a[4]), mean(b[0], b[4]) + bonus);
            let rate = if kind == 1 {
                (160 * diff / 100).clamp(10, 100)
            } else {
                ((160 * diff / 100 + 60).clamp(20, 100)
                    + if matches!(plan, 4 | 7) { 20 } else { 0 })
                .min(100)
            };
            let contact =
                self.chance(rate) && !matches!(plan, 1..=3) && (!matches!(plan, 4 | 7) || running);
            let outcome = if contact {
                3
            } else {
                let (a, b) = self.matchup(Batter, Field(0))?;
                let rate = if kind == 1 {
                    advantage(a[5], b[4]) + 70
                } else {
                    advantage(a[4], b[4]) + 50
                };
                if self.chance(rate.clamp(0, 100))
                    && special == 0
                    && !(matches!(plan, 4 | 7) && running)
                {
                    1 - kind
                } else {
                    2
                }
            };
            self.lb_set(6216, outcome)?;
        }
        if self.lb_number(6216) != 3 {
            return Ok(());
        }
        let deep = if bunt {
            false
        } else {
            let (a, b) = self.matchup(Batter, Field(0))?;
            self.chance(advantage(a[0], b[0]) + 50)
        };
        let (a, b) = self.matchup(Field(0), Batter)?;
        let misplay = self.chance((70 * advantage(a[4], b[4]) / 100 + 5).clamp(5, 100));
        let play = if misplay {
            if deep {
                15
            } else {
                let x = self.roll(100);
                if bunt && plan == 7 {
                    5
                } else if x < 50 {
                    if bunt { 2 } else { 0 }
                } else if x < 70 {
                    if bunt { 3 } else { 1 }
                } else if bunt {
                    4
                } else {
                    14
                }
            }
        } else if bunt {
            plan + 1
        } else {
            let (a, b) = self.matchup(Batter, Field(0))?;
            let power = advantage(a[0], b[0]);
            let rolls: &[(i32, i32)] = if deep {
                &[(999, 16), (30, 17), (20, 18), (5, 19)]
            } else {
                &[(999, 9), (30, 10), (25, 12), (20, 11), (15, 13)]
            };
            let mut value = self.lb_number(6217);
            for &(bonus, outcome) in rolls {
                if self.chance((power + bonus).clamp(0, 100)) {
                    value = outcome;
                }
            }
            if deep && self.roll(1001) < 5 && self.roll(1001) < 5 {
                value = 19;
            }
            value
        };
        self.lb_set(6217, play)?;
        let mut zone = if matches!(play, 0 | 2) {
            self.lb_number(6218)
        } else {
            landing(play, self.roll(100))
        };
        if self.lb_number(345 + self.field_side()?) == 0 {
            match play {
                15..=17 if zone != 30 && (matches!(zone, 24 | 27 | 37) || self.roll(100) < 30) => {
                    zone = 30
                }
                18 | 19 => {
                    let centre = if play == 18 { 40 } else { 47 };
                    if zone != centre && self.roll(100) < 20 {
                        zone = centre;
                    }
                }
                _ => {}
            }
        }
        self.lb_set(6218, zone)?;
        self.lb_set(
            6219,
            match zone {
                0..=11 | 23..=28 => 0,
                12..=17 | 29..=31 => 1,
                18..=22 | 32..=41 => 2,
                42..=52 => 3,
                _ => bail!("invalid landing zone {zone}"),
            },
        )?;
        self.lb_set(6220, 0)
    }
    fn tag_up(&mut self) -> Result<()> {
        if self.lb_number(6189) < 2 {
            for i in [2, 1] {
                if self.lb_number(6190 + i) != -1 && self.lb_number(354 + i) == 1 {
                    let (a, b) = self.matchup(Runner(i), Field(self.lb_number(6221)))?;
                    if self.contest(mean(a[2], a[5]), mean(b[4], b[5])) >= 50
                        || i == 1 && self.lb_number(6192) != -1 && self.lb_number(365) == 1
                    {
                        self.lb_set(363 + i, 1)?;
                    }
                }
            }
        }
        Ok(())
    }
    fn verdict(&mut self, dest: u16, close: u16, score: i32) -> Result<()> {
        self.lb_set(dest, (score >= 50).into())?;
        self.lb_set(close, (40..60).contains(&score).into())
    }
    fn throws(&mut self, tag: bool) -> Result<()> {
        let pos = self.lb_number(6221);
        for i in (0..=3u16).rev() {
            if tag && i == 0 {
                break;
            }
            if i != 0
                && if tag {
                    self.lb_number(362 + i) != 1
                } else {
                    self.lb_number(6189 + i) == -1 || self.lb_number(362 + i) != 0
                }
            {
                continue;
            }
            let (a, b) = self.matchup(Field(pos), if i == 0 { Batter } else { Runner(i - 1) })?;
            let mut score = if tag {
                self.contest(a[0] + a[5], b[2] + b[3])
            } else {
                self.contest(a[0], b[2])
            };
            score = (score + 5).min(100);
            if i == 0 {
                if self.lb_number(6214) == 1 {
                    score = ((score - 3).max(0) + self.roll(19) - 9).clamp(0, 100);
                }
            } else {
                if self.lb_number(358 + i) == 1 {
                    score = (score + if tag { 5 } else { -3 }).clamp(0, 100);
                }
                if !tag && self.lb_number(6217) == 7 {
                    score = (score - 3).max(0);
                }
            }
            let slot = i - u16::from(tag);
            self.verdict(6227 + slot, 6231 + slot, score - 4 * self.lb_number(6223))?;
            if !tag {
                self.lb_set(6235 + i, 2)?;
            }
        }
        Ok(())
    }
    fn advance_runners(&mut self, extra: bool) -> Result<()> {
        let pos = self.lb_number(6221);
        let dest = if extra { 369 } else { 366 };
        for i in (u16::from(extra)..=2u16).rev() {
            let base = 6189 + i + u16::from(extra);
            if i < 2 && self.lb_number(base + 1) != -1 && self.lb_number(dest + i + 1) != 1 {
                continue;
            }
            let runner = if i == 0 {
                if self.lb_number(6212) != 0 || self.lb_number(375) != 0 {
                    continue;
                }
                Batter
            } else {
                if self.lb_number(base) == -1 {
                    continue;
                }
                Runner(i - 1 + u16::from(extra))
            };
            let (a, b) = self.matchup(runner, Field(pos))?;
            if self.contest(a[2], b[0]) >= 50 {
                self.lb_set(dest + i, 1)?;
            }
        }
        self.player(0, Field(pos))?;
        if let Some(i) = (0..=2).rev().find(|i| self.lb_number(dest + i) == 1) {
            // 0x522B90 uses slot zero for the two trailing runners.
            if extra {
                self.player(u16::from(i == 2), Runner(i))?;
            } else {
                self.player(1, if i == 0 { Batter } else { Runner(i - 1) })?;
            }
            let a = self.adjusted(0)?;
            let b = self.adjusted(1)?;
            let score = self.contest(a[0], b[2]);
            self.verdict(6224, 6225, score)?;
        }
        Ok(())
    }
}

fn landing(play: i32, r: i32) -> i32 {
    let (cuts, zones): (&[i32], &[i32]) = match play {
        1 => (&[34, 67], &[7, 8, 11]),
        3 => (&[], &[7]),
        4 | 5 => (&[50], &[6, 7]),
        6..=8 => (&[20, 40, 60, 80], &[0, 14, 17, 18, 22]),
        9..=13 => (
            &[7, 14, 21, 28, 35, 42, 49, 56, 63, 71, 78, 85, 92],
            &[0, 2, 3, 4, 5, 14, 15, 16, 17, 18, 19, 20, 21, 22],
        ),
        14 => (&[20, 40, 60, 80], &[6, 8, 9, 10, 11]),
        15 => (
            &[9, 19, 28, 41, 55, 68, 76, 84, 92],
            &[26, 27, 28, 29, 30, 31, 32, 33, 34, 35],
        ),
        16 => (
            &[7, 15, 22, 32, 42, 52, 59, 67, 74, 80, 87, 94],
            &[23, 24, 25, 29, 30, 31, 36, 37, 38, 32, 33, 34, 35],
        ),
        17 => (
            &[9, 19, 28, 42, 58, 72, 78, 86, 94],
            &[23, 24, 25, 29, 30, 31, 32, 33, 34, 35],
        ),
        18 | 19 => {
            return (if play == 18 { 39 } else { 46 })
                + [20, 44, 64, 70, 82, 94].partition_point(|&v| r >= v) as i32;
        }
        _ => unreachable!(),
    };
    zones[cuts.partition_point(|&v| r >= v)]
}
