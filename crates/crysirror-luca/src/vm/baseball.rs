// SPDX-License-Identifier: MPL-2.0
//! Win32 0x515190. Training results and match variables share the
//! original number banks. Only PT itself can own an interactive wait.
use super::*;
mod game;

#[derive(Default)]
pub(super) struct Baseball {
    active: [bool; 10],
    checkpoint: Option<Box<MatchStart>>,
    random: Option<Box<random::Random>>,
}

impl Baseball {
    // 0x59D090 and 0x59CFF0. Relative weights for the six roll intervals,
    // in actor order. A seventh stat is carried through the results table.
    fn growth(&mut self, points: i32, catches: i32, hits: i32) -> [[i32; 7]; 10] {
        let rng = self
            .random
            .get_or_insert_with(|| Box::new(random::Random::new(5489)));
        let weights = [
            [20, 20, 15, 15, 15, 15],
            [10, 15, 25, 20, 15, 15],
            [17, 15, 17, 17, 17, 17],
            [10, 10, 20, 20, 25, 15],
            [10, 15, 20, 25, 10, 20],
            [10, 15, 15, 15, 25, 20],
            [15, 15, 15, 15, 20, 20],
            [20, 25, 15, 20, 10, 10],
            [20, 20, 10, 15, 20, 15],
            [16, 16, 17, 17, 17, 17],
        ];
        let mut gains = [[0i32; 7]; 10];
        for (actor, row) in gains.iter_mut().enumerate() {
            let rolls = match actor {
                0 => points + hits / 2,
                1 => 3 * points / 2,
                6 => points + catches / 2,
                9 => 9 * points / 10,
                _ => points,
            };
            for _ in 0..rolls {
                let mut roll = (rng.next() % 100) as i32;
                let stat = weights[actor]
                    .iter()
                    .position(|weight| {
                        roll -= weight;
                        roll < 0
                    })
                    .unwrap_or(6);
                row[stat] = (row[stat] + 1).min(9);
            }
        }
        gains
    }
}

impl Scenario {
    pub(crate) fn finish_practice(
        &mut self,
        event: &Event,
        day: i32,
        drill: i32,
        points: u32,
        hits: u32,
    ) -> Result<()> {
        ensure!(
            self.owns(event)
                && matches!(
                    &event.operation,
                    Operation::Native {
                        opcode: crate::profile::LB_PT,
                        ..
                    }
                )
                && points <= 99
                && hits <= points,
            "invalid PT completion"
        );
        self.apply_growth(day, drill, false, points as i32, hits as i32)?;
        self.lb_set(1024, 0)?;
        self.lb_set(6071, 0)
    }
    fn lb_number(&self, id: u16) -> i32 {
        self.numbers.values.get(&id).copied().unwrap_or_default()
    }
    fn lb_set(&mut self, id: u16, value: i32) -> Result<()> {
        self.numbers.assign(&mut self.system, id, value)
    }

    // 0x595090 (day 20) only publishes the deltas. 0x5C5210 additionally
    // commits them, filtered by the active roster on the twentieth.
    pub(super) fn training(
        &mut self,
        day: i32,
        drill: i32,
        commit: bool,
        points: i32,
    ) -> Result<()> {
        self.apply_growth(day, drill, commit, points, 0)
    }
    fn apply_growth(
        &mut self,
        day: i32,
        drill: i32,
        commit: bool,
        points: i32,
        hits: i32,
    ) -> Result<()> {
        ensure!(
            (0..=31).contains(&day) && (0..=32).contains(&drill),
            "invalid LUCA training arguments"
        );
        let gains = self.baseball.growth(points, 0, hits);
        let filter = self.lb_number(6003) == 20;
        for id in 6076..6196 {
            self.lb_set(id, 0)?;
        }
        for (actor, row) in gains.iter().enumerate() {
            let actor = actor as u16;
            let active = if self.lb_number(1024) != 0 {
                self.lb_number(8167 + actor) != -1
            } else if day == 20 {
                actor == 6 || (drill != 8 && i32::from(actor) == drill)
            } else {
                // 0x5A4380 / 0x5A6490. Positions -1 are absent.
                match day {
                    15 => matches!(actor, 0 | 6 | 7 | 9),
                    16 | 17 => matches!(actor, 0 | 1 | 6 | 7 | 9),
                    18 => matches!(actor, 0 | 1 | 6 | 7 | 9) || (actor == 2 && drill == 1),
                    19 => matches!(actor, 0 | 1 | 2 | 4 | 6 | 7 | 9),
                    21 => !matches!(actor, 5 | 8),
                    22.. => match actor {
                        8 => self.lb_number(39) != 0,
                        4 => self.lb_number(78) == 0,
                        _ => true,
                    },
                    _ => true,
                }
            };
            self.baseball.active[actor as usize] = active;
            for (stat, &gain) in row.iter().enumerate() {
                let offset = stat as u16 * 15 + actor;
                self.lb_set(6076 + offset, gain)?;
                if commit && (!filter || active) {
                    let id = 8047 + offset;
                    self.lb_set(id, self.lb_number(id) + gain)?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn practice_roster(&self) -> impl Iterator<Item = u16> + '_ {
        [6, 0, 9, 7, 8, 1, 2, 4, 3, 5]
            .into_iter()
            .filter(|&id| self.baseball.active[id as usize])
    }

    // 0x5C8620. One final flush on completion, including fast-forward.
    pub(super) fn commit_training(&mut self) -> Result<()> {
        for actor in 0u16..10 {
            if self.lb_number(6003) == 20 && !self.baseball.active[actor as usize] {
                continue;
            }
            for stat in 0..7 {
                let offset = actor + stat * 15;
                let delta = self.lb_number(6076 + offset);
                if delta >= 0 {
                    self.lb_set(8047 + offset, self.lb_number(8047 + offset) + delta)?;
                }
                self.lb_set(6076 + offset, 0)?;
            }
        }
        Ok(())
    }

    // 0x523080 resolves lineup and position independently. Unmatched
    // searches leave the script's previous value intact.
    fn lineup(&mut self, side: i32, index: i32) -> Result<()> {
        ensure!(
            (0..5).contains(&index),
            "invalid GMFUNC lineup slot {index}"
        );
        let index = index as u16;
        let actor = self.lb_number(6099 + index);
        for (start, dest) in [(6124, 6114), (6142, 6119)] {
            let base = start + if side != 0 { 9 } else { 0 };
            if let Some(pos) = (0..9).find(|pos| self.lb_number(base + pos) == actor) {
                self.lb_set(dest + index, i32::from(pos))?;
            }
        }
        Ok(())
    }

    // 0x522E90, once per play. Some combinations intentionally preserve
    // the previous classification, including plays outside 4..=14.
    fn classify(&mut self) -> Result<()> {
        if self.lb_number(372) != 0 {
            return Ok(());
        }
        self.lb_set(372, 1)?;
        if !(4..=14).contains(&self.lb_number(6217)) {
            return Ok(());
        }
        let pos = self.lb_number(6221);
        let kind = match self.lb_number(6218) {
            0 | 1 | 4 | 6 | 7 | 10 | 12 | 13 | 16 => 0,
            2 | 8 | 14 | 18 => 3,
            3 | 9 | 15 => 1,
            5 | 11 | 17 | 22 => 2,
            19 if matches!(pos, 2 | 3) => 4,
            20 if pos == 4 => 0,
            20 if pos == 3 => 1,
            21 if matches!(pos, 4 | 5) => 5,
            _ => return Ok(()),
        };
        self.lb_set(6220, kind)
    }

    fn lb_function(&mut self, selector: u16, cx: &DecodeContext) -> Result<()> {
        match selector {
            0 | 4 => {
                let base = if selector == 0 { 367 } else { 627 };
                let found = (0..260)
                    .any(|n| self.lb_number(6076 + n) & 1 != 0 && self.lb_number(base + n) == 0);
                self.lb_set(20001, i32::from(found))
            }
            1 => {
                let found = (6370..6388).any(|id| self.lb_number(id) == 1);
                self.lb_set(20001, i32::from(found))
            }
            2 | 3 | 5 => {
                let (counter, valid, result) = if selector == 2 {
                    (6346, 6347, 6348)
                } else {
                    (6354, 359, 360)
                };
                let limit = if selector == 5 { 22 } else { 36 };
                let step = (self.lb_number(counter) + 1).min(255);
                ensure!(step >= 0, "invalid LBFUNC step");
                let mut ok = step <= limit;
                let position = [self.lb_number(10003), self.lb_number(10004)];
                // Original title history can also initialize these flags.
                // Direct play uses the route flags supplied by the script.
                for route in 0..2 {
                    let enabled = if selector == 5 {
                        route == 0
                    } else {
                        self.lb_number(1033 + route) != 0
                    };
                    if ok && enabled {
                        ok = position == self.battle.route_position(route, step as usize, cx)?;
                    }
                }
                self.lb_set(counter, step)?;
                if !ok {
                    self.lb_set(valid, 0)?;
                }
                let passed = self.lb_number(valid) == 1 && (selector == 2 || step == limit);
                self.lb_set(result, i32::from(passed))
            }
            6 => {
                for id in 6076..6346 {
                    self.lb_set(id, 0)?;
                }
                Ok(())
            }
            _ => bail!("unsupported LBFUNC {selector}"),
        }
    }

    pub(super) fn game_call(
        &mut self,
        op: u8,
        mut data: &[u8],
        cx: &DecodeContext,
    ) -> Result<bool> {
        use crate::profile::*;
        let selector = if op == LB_PT { 0 } else { word(&mut data)? };
        let arg = |i: usize| -> Result<i32> {
            let bytes = data
                .get(i * 4..i * 4 + 4)
                .context("missing LUCA game argument")?;
            Ok(i32::from_le_bytes(bytes.try_into()?))
        };
        match (op, selector) {
            (LB_PT, _) if arg(0)? == 20 => self.training(20, arg(2)?, false, 20)?,
            (LB_PTFUNC, 0) => self.training(arg(0)?, arg(2)?, true, 20)?,
            (LB_LBFUNC, n) => self.lb_function(n, cx)?,
            (LB_GMFUNC, 100) => self.lineup(arg(0)?, arg(1)?)?,
            (LB_GMFUNC, n @ (1..=4 | 8..=29)) => self.match_action(n)?,
            (LB_GMFUNC, 30) => self.classify()?,
            _ => return Ok(false),
        }
        Ok(true)
    }
}

// 0x57CF40 (998) saves the return context. Only the confirmed give-up
// path in 0x580680 resumes it with 20001 set.
struct MatchStart {
    at: Location,
    code: Vec<u8>,
    boundaries: Vec<bool>,
    returns: Vec<(Location, i16)>,
    locals: Vec<[Option<i32>; 20]>,
    values: BTreeMap<u16, i32>,
    strings: strings::Strings,
    line: Option<i16>,
    point: Option<u16>,
}
impl Scenario {
    pub(super) fn match_checkpoint(&mut self, mode: i32, next: usize) {
        match mode {
            998 => {
                self.baseball.checkpoint = Some(Box::new(MatchStart {
                    at: Location {
                        pc: next,
                        ..self.at
                    },
                    code: self.code.clone(),
                    boundaries: self.boundaries.clone(),
                    returns: self.returns.clone(),
                    locals: self.lb_locals.clone(),
                    values: self.numbers.values.clone(),
                    strings: self.strings.clone(),
                    line: self.line,
                    point: self.point,
                }))
            }
            -2 | -1 => self.baseball.checkpoint = None,
            _ => {}
        }
    }
    pub(crate) fn can_concede(&self) -> bool {
        self.baseball.checkpoint.is_some() && self.lb_number(1012) != 0
    }
    pub(crate) fn concede(&mut self, event: &Event) -> Result<()> {
        ensure!(self.owns(event) && self.can_concede(), "invalid match exit");
        let state = self
            .baseball
            .checkpoint
            .take()
            .context("missing match checkpoint")?;
        self.at = state.at;
        self.code = state.code;
        self.boundaries = state.boundaries;
        self.returns = state.returns;
        self.lb_locals = state.locals;
        self.numbers.values = state.values;
        self.strings = state.strings;
        self.line = state.line;
        self.point = state.point;
        self.pending = None;
        self.lb_set(20001, 1)
    }
}
