// SPDX-License-Identifier: MPL-2.0
//! LB_EN interactive TASK handlers. Only a completed input receipt can
//! commit the result to the corresponding scenario variables.
use super::*;
use crate::vm::task::room;

const CANCEL: u64 = buttons::ESCAPE | buttons::MOUSE_RIGHT;
const STEP: [(i32, i32); 4] = [(0, -1), (1, 0), (0, 1), (-1, 0)];
pub(super) enum Control {
    Confirm,
    Replay {
        labels: Vec<String>,
        choice: usize,
    },
    Meeting {
        roster: [[i32; 9]; 2],
        editable: bool,
        full: bool,
        english: bool,
        tab: usize,
        cursor: usize,
        picked: Option<usize>,
    },
    Maze {
        pos: [i32; 2],
        dir: usize,
        flags: Box<[u8; 260]>,
    },
    Shooting {
        kind: Kind,
        hp: i32,
        flag: u16,
        targets: u32,
        hits: u32,
        missed: u64,
        cursor: [i32; 2],
        phase: u64,
        cell: Option<(u16, i32)>,
    },
    Timing {
        score: i32,
        next: u64,
    },
}
fn label(rect: [f32; 4], message: impl Into<String>, size: u32) -> Sprite {
    Sprite::new(
        rect,
        json!({"kind":"text","text":message.into(),"size":size,"color":[255,255,255,255]}),
    )
}
fn solid(rect: [f32; 4], color: [u8; 4]) -> Sprite {
    Sprite::new(rect, json!({"kind":"solid","color":color}))
}
fn target(t: u64, hits: u32, phase: u64) -> [i32; 2] {
    let v = (t + phase + u64::from(hits) * 621) as f32 * 0.002;
    [
        960 + (v.sin() * 564.) as i32,
        480 + ((v * 1.6).sin() * 264.) as i32,
    ]
}
fn cell(s: &Source) -> Option<(u16, i32)> {
    let id = 6076 + room(s.v(6073), s.v(6074))?;
    Some((id, s.v(id) | 4))
}
fn maze_view(flags: &[u8; 260], pos: [i32; 2], dir: usize) -> i32 {
    let [x, y] = pos;
    let state = |x, y| room(x, y).map_or(0, |n| flags[n as usize]);
    let current = state(x, y);
    if current & 1 == 0 {
        return 198;
    }
    let mut view = 0;
    for k in 0..4 {
        let d = (dir + k) % 4;
        let (dx, dy) = STEP[d];
        if current & (128 >> d) != 0 {
            continue;
        }
        let next = state(x + dx, y + dy);
        if next & 1 != 0 {
            view |= 8 >> k;
        }
        if k == 0 && next & 2 != 0 {
            view |= 16;
        }
    }
    if current & 2 != 0 {
        if current & 4 == 0 {
            return 198;
        }
        return 212 + i32::from(view & 8 != 0) + 2 * i32::from(current & 8 != 0);
    }
    199 + (view & 1) + ((view & 12) >> 1) + if view & 24 == 24 { 4 } else { 0 }
}
impl Control {
    pub(super) fn damage_count(&self) -> u64 {
        if let Self::Shooting { missed, .. } = self {
            *missed
        } else {
            0
        }
    }

    pub(super) fn meeting(
        roster: [[i32; 9]; 2],
        editable: bool,
        full: bool,
        english: bool,
    ) -> Self {
        Self::Meeting {
            roster,
            editable,
            full,
            english,
            tab: 0,
            cursor: 0,
            picked: None,
        }
    }
    pub(super) fn poll(&mut self, input: InputFrame, t: u64, writes: &mut Writes) -> Result<bool> {
        let key = input.buttons_pressed;
        let enter = key & ADVANCE != 0;
        let cancel = key & CANCEL != 0;
        let clicked = key & buttons::MOUSE_LEFT != 0;
        let [x, y] = [input.pointer_x, input.pointer_y];
        match self {
            Self::Confirm => Ok(enter || cancel),
            Self::Replay { choice, .. } => {
                if key & (buttons::UP | buttons::DOWN | buttons::LEFT | buttons::RIGHT) != 0 {
                    *choice ^= 1;
                }
                if cancel {
                    *choice = 1;
                }
                if clicked {
                    *choice = usize::from(y >= 665);
                }
                if enter || cancel {
                    writes.push((6005, *choice as i32));
                    return Ok(true);
                }
                Ok(false)
            }
            Self::Meeting {
                roster,
                editable,
                full,
                tab,
                cursor,
                picked,
                ..
            } => {
                if !*editable {
                    return Ok(enter || cancel);
                }
                let missing = if *full { None } else { Some([8, 7][*tab]) };
                if key & (buttons::LEFT | buttons::RIGHT) != 0 {
                    *tab ^= 1;
                    *cursor = 0;
                    *picked = None;
                    return Ok(false);
                }
                let step = if key & buttons::UP != 0 {
                    9
                } else if key & buttons::DOWN != 0 {
                    1
                } else {
                    0
                };
                if step != 0 {
                    *cursor = (*cursor + step) % 10;
                    if Some(*cursor) == missing {
                        *cursor = (*cursor + step) % 10;
                    }
                }
                if clicked && (160..910).contains(&y) {
                    *cursor = ((y - 160) / 75) as usize;
                }
                if cancel && picked.is_some() {
                    *picked = None;
                    return Ok(false);
                }
                if enter && *cursor < 9 {
                    if Some(*cursor) != missing {
                        if let Some(i) = picked.take() {
                            roster[*tab].swap(i, *cursor);
                        } else {
                            *picked = Some(*cursor);
                        }
                    }
                    return Ok(false);
                }
                if enter || cancel {
                    for (k, row) in roster.iter().enumerate() {
                        for (i, &v) in row.iter().enumerate() {
                            if *full || i != [8, 7][k] {
                                writes.push(((if k == 0 { 6490 } else { 6508 }) + i as u16, v));
                            }
                        }
                    }
                    return Ok(true);
                }
                Ok(false)
            }
            Self::Maze { pos, dir, flags } => {
                if key & buttons::LEFT != 0 {
                    *dir = (*dir + 3) % 4;
                }
                if key & buttons::RIGHT != 0 {
                    *dir = (*dir + 1) % 4;
                }
                if key & (buttons::UP | buttons::DOWN) != 0 {
                    let d = (*dir + if key & buttons::DOWN != 0 { 2 } else { 0 }) % 4;
                    let (dx, dy) = STEP[d];
                    let next = [pos[0] + dx, pos[1] + dy];
                    if let (Some(from), Some(to)) = (room(pos[0], pos[1]), room(next[0], next[1]))
                        && flags[from as usize] & (128 >> d) == 0
                        && flags[to as usize] & 1 != 0
                    {
                        *pos = next;
                    } else {
                        return Ok(false);
                    }
                } else if !enter && !cancel {
                    return Ok(false);
                }
                let id = room(pos[0], pos[1]).context("invalid maze cell")?;
                writes.extend([
                    (367 + id, 1),
                    (6073, pos[0]),
                    (6074, pos[1]),
                    (6075, *dir as i32),
                    (10003, pos[0]),
                    (10004, pos[1]),
                    (8001, maze_view(flags, *pos, *dir)),
                ]);
                Ok(true)
            }
            Self::Timing { score, next } => {
                if enter && t >= *next {
                    *next = t + 100;
                    if (t % 1000).abs_diff(500) < 200 {
                        *score += 1;
                    }
                }
                if cancel || t >= 30000 || *score >= 45 {
                    writes.push((
                        6005,
                        [20, 35, 40, 45].partition_point(|v| *v <= *score) as i32,
                    ));
                    return Ok(true);
                }
                Ok(false)
            }
            Self::Shooting {
                kind,
                hp,
                flag,
                targets,
                hits,
                missed,
                cursor,
                phase,
                cell,
            } => {
                if clicked || x != 0 || y != 0 {
                    *cursor = [x, y];
                }
                for (button, (dx, dy)) in
                    [buttons::UP, buttons::RIGHT, buttons::DOWN, buttons::LEFT]
                        .into_iter()
                        .zip(STEP)
                {
                    if key & button != 0 {
                        cursor[0] = (cursor[0] + dx * 96).clamp(0, 1920);
                        cursor[1] = (cursor[1] + dy * 96).clamp(0, 1080);
                    }
                }
                let at = target(t, *hits, *phase);
                if enter && cursor[0].abs_diff(at[0]) <= 134 && cursor[1].abs_diff(at[1]) <= 134 {
                    *hits += 1;
                }
                let attacks = t / 1900;
                if attacks > *missed {
                    *hp = (*hp - (attacks - *missed).min(13) as i32 * 80).max(0);
                    *missed = attacks;
                }
                if *hits < *targets && *hp > 0 && !cancel {
                    return Ok(false);
                }
                let won = *hits >= *targets;
                let timed = matches!(kind, Kind::MgGs2 | Kind::MgGsTK);
                let result = if won {
                    if timed {
                        if t > u64::from(*targets) * 2000 { 2 } else { 1 }
                    } else {
                        1
                    }
                } else if timed && *hp > 0 {
                    2
                } else {
                    0
                };
                writes.extend([
                    (10002, 0),
                    (8001, 225),
                    (8003, *hp),
                    (308, i32::from(!won && timed && *hp > 0)),
                    (6005, result),
                ]);
                if *flag != 0 {
                    writes.push((*flag, if !won && timed && *hp > 0 { 1 } else { 2 }));
                }
                if won && let Some(mark) = cell {
                    writes.push(*mark);
                }
                Ok(true)
            }
        }
    }
    pub(super) fn overlays(&self, t: u64, sprites: &[Sprite]) -> Result<Vec<Sprite>> {
        let mut out = vec![];
        match self {
            Self::Confirm => {}
            Self::Replay { labels, choice } => {
                for (i, text) in labels.iter().enumerate() {
                    let y = 580. + i as f32 * 85.;
                    if i == *choice {
                        out.push(solid([633., y, 650., 77.], [129, 57, 31, 245]));
                    }
                    out.push(label([682., y + 8., 560., 72.], text, 42));
                }
            }
            Self::Meeting {
                roster,
                tab,
                cursor,
                picked,
                english,
                editable,
                full,
            } => {
                let names = &sprites.last().context("missing GM meeting names")?.path;
                out.push(solid([612., 84., 684., 890.], [18, 32, 48, 227]));
                let titles = if *english {
                    ["Batting order", "Field positions", "Finish"]
                } else {
                    ["打順", "守備位置", "決定"]
                };
                out.push(label([640., 94., 620., 55.], titles[*tab], 36));
                for (i, actor) in roster[*tab]
                    .iter()
                    .copied()
                    .map(Some)
                    .chain([None])
                    .enumerate()
                {
                    let y = 160. + i as f32 * 75.;
                    if i == *cursor || Some(i) == *picked {
                        out.push(solid(
                            [632., y, 624., 64.],
                            if Some(i) == *picked {
                                [30, 133, 113, 232]
                            } else {
                                [178, 87, 34, 232]
                            },
                        ));
                    }
                    if let Some(actor) = actor {
                        let missing = !*full && i == [8, 7][*tab];
                        out.push(label(
                            [671., y + 6., 130., 60.],
                            format!("{:02}", i + 1),
                            36,
                        ));
                        if missing || !(0..19).contains(&actor) {
                            out.push(label([816., y + 6., 240., 60.], "—", 36));
                        } else {
                            let mut name =
                                Sprite::new([816., y + 12., 288., 36.], serde_json::Value::Null);
                            name.path = names.clone();
                            name.uv = Some([0., actor as f32 / 19., 1., (actor + 1) as f32 / 19.]);
                            out.push(name);
                        }
                    } else {
                        out.push(label([671., y + 6., 490., 60.], titles[2], 36));
                    }
                }
                if *editable {
                    out.push(label(
                        [656., 920., 612., 48.],
                        if *english {
                            "← →   Switch     Enter   Swap"
                        } else {
                            "← →   切替     Enter   入替"
                        },
                        26,
                    ));
                }
            }
            Self::Maze { pos, dir, .. } => {
                let x = 550. + pos[0] as f32 * 40.;
                let y = 130. + pos[1] as f32 * 40.;
                out.push(solid([x, y, 34., 34.], [235, 100, 32, 255]));
                out.push(label([x + 3., y, 40., 40.], ["↑", "→", "↓", "←"][*dir], 30));
            }
            Self::Timing { score, .. } => {
                out.push(solid([480., 790., 960., 44.], [25, 32, 40, 230]));
                out.push(solid([768., 790., 384., 44.], [56, 158, 104, 255]));
                out.push(solid(
                    [480. + (t % 1000) as f32 * 0.96, 777., 10., 70.],
                    [255, 240, 205, 255],
                ));
                out.push(label([870., 845., 300., 100.], format!("{score} / 45"), 44));
            }
            Self::Shooting {
                cursor,
                hits,
                hp,
                targets,
                phase,
                ..
            } => {
                let [x, y] = target(t, *hits, *phase).map(|v| v as f32);
                for (w, h) in [(158., 10.), (10., 158.)] {
                    out.push(solid([x - w / 2., y - h / 2., w, h], [210, 40, 40, 255]));
                }
                let [x, y] = cursor.map(|v| v as f32);
                for (w, h) in [(92., 4.), (4., 92.)] {
                    out.push(solid([x - w / 2., y - h / 2., w, h], [255, 249, 200, 255]));
                }
                out.push(label(
                    [61., 43., 750., 76.],
                    format!("HP  {hp}        {hits} / {targets}"),
                    36,
                ));
            }
        }
        Ok(out)
    }
}

pub(super) fn prepare(s: &Source, p: &mut Prepared, c: &Call) -> Result<()> {
    use Kind::*;
    let m = c.mode;
    let a = &c.args;
    let en = s.en;
    match c.kind {
        Lb | LbMap => {
            if c.kind == LbMap && m == 0 {
                p.clear.push(p.group);
                p.writes.push((962, 0));
                return Ok(());
            }
            let flags: Box<[u8; 260]> =
                Box::new(std::array::from_fn(|i| s.v(6076 + i as u16) as u8));
            let pos = [s.v(6073), s.v(6074)];
            let dir = s.v(6075).rem_euclid(4) as usize;
            let tile = s.image(p, 25522)?;
            tile.rect = [510., 90., 860., 860.];
            tile.uv = Some([0., 0., 1., 1. / 40.]);
            p.solid([510., 90., 860., 860.], [10, 17, 28, 240]);
            for y in 0..20 {
                for x in 0..20 {
                    if let Some(id) = room(x, y) {
                        let state = flags[id as usize];
                        if state & 1 == 0 {
                            continue;
                        }
                        let color = if s.v(367 + id) == 0 {
                            [52, 63, 81, 255]
                        } else if state & 2 != 0 {
                            [111, 147, 180, 255]
                        } else {
                            [76, 110, 123, 255]
                        };
                        p.solid(
                            [550. + 40. * x as f32, 130. + 40. * y as f32, 36., 36.],
                            color,
                        );
                    }
                }
            }
            if c.kind == Lb {
                ensure!(room(pos[0], pos[1]).is_some(), "invalid LB start {pos:?}");
                p.interactive(Control::Maze { pos, dir, flags });
            } else {
                p.hold = true;
            }
        }
        LbStart => {
            s.image(p, 25521)?;
            p.interactive(Control::Confirm);
        }
        LbOver => {
            p.solid([0., 0., 1920., 1080.], [0, 0, 0, 185]);
            s.image(p, 25519)?.at(528., 336.);
            p.interactive(Control::Replay {
                labels: c.labels.clone(),
                choice: 0,
            });
        }
        LbHeal => {
            let hp = s.v(8003).clamp(0, 680);
            p.writes.push((8003, 680));
            s.image(p, 25494)?.at(30., 30.);
            s.image(p, 25497)?.at(135., 35.).size(408., 27.);
            p.timed(((680 - hp) / 4 * 1000 / 60).max(1) as u64, 0, true);
        }
        LbFloor => {
            let floor = |i: i32| if i >= 9 { i - 9 } else { i.min(7) };
            let first = floor(a[0]);
            let end = floor(a[1]);
            let count = if m == 1 {
                (end - first).max(0) as u32
            } else {
                0
            };
            for k in 0..=count {
                let tile = s.image(p, 25515 + en)?;
                tile.row((end - count as i32 + k as i32) as u32, 8)
                    .at(732., 450.)
                    .motion(Motion::Sequence(k, count + 1));
            }
            if count > 0 {
                sequence_doors(s, p, first as u32, count)?;
            }
            p.timed(850 + u64::from(count) * 440, 220, true);
        }
        ExInfo => {
            s.image(p, 25499 + en)?;
            s.image(p, 25495)?.at(30., 30.);
            p.interactive(Control::Confirm);
        }
        MgGsT => {
            if m < 0 {
                p.clear.push(p.group);
            } else {
                s.image(p, 25463)?.at(432., 126.);
                s.image(p, 25490 + en)?.row((m / 4) as u32, 3).at(0., 779.);
                s.image(p, 25481)?.at(816., 745.);
                s.image(p, 25492)?.at(840., 315.);
                if m > 0 {
                    s.image(p, 25493)?.at(888., 363.).motion(Motion::Pulse);
                }
                p.hold = true;
                p.timed(1000, 0, false);
            }
        }
        MgGsN => {
            s.image(p, 25451)?.motion(Motion::Slide(0., -140.));
            p.timed(840, 150, true);
            p.writes
                .extend([(8001, 225), (308, i32::from(m == 2)), (6005, 1)]);
            if a[1] != 0 {
                p.writes.push((a[1] as u16, 2));
            }
            if let Some(mark) = cell(s) {
                p.writes.push(mark);
            }
        }
        MgGsE => {
            s.image(p, 25460)?.row(m as u32, 4).motion(Motion::Zoom(6.));
            p.timed(380, 130, true);
        }
        MgGs1 | MgGs2 | MgGsTK => {
            let (flag, targets, phase) = match c.kind {
                MgGs1 => (
                    a.get(3).copied().unwrap_or(0),
                    a[2],
                    a[0] * 411 + a[1] * 207,
                ),
                MgGs2 => (
                    if m == 2 { a[2] } else { 0 },
                    a[if m == 2 { 3 } else { 2 }..]
                        .iter()
                        .filter(|&&v| v != 0)
                        .count() as i32,
                    a[0] * 181,
                ),
                _ => (0, 10, 0),
            };
            ensure!(
                matches!(flag, 0 | 6370..=6387),
                "invalid shooting result cell {flag}"
            );
            s.image(p, if c.kind == MgGs1 { 25457 } else { 25458 })?;
            s.image(p, if c.kind == MgGsTK { 25480 } else { 25478 })?
                .size(600., 525.)
                .at(660., 248.);
            s.image(p, 25481)?.at(816., 786.);
            // 0x5E7B50 and 0x5EDC90 select from distinct hit reactions.
            let voices = match c.kind {
                MgGs1 => 40898..40904,
                MgGs2 => 41141..41151,
                _ => 0..0,
            };
            for id in voices {
                if let Some(text) = s.vm.saya_caption(id, s.en != 0)? {
                    let clip = Clip::load(&*s.banks.voices, u32::from(id), s.cx, 4 << 20)?;
                    p.reactions.push((text, clip));
                }
            }
            p.interactive(Control::Shooting {
                kind: c.kind,
                hp: s.v(8003).clamp(0, 1000),
                flag: flag as u16,
                targets: targets.clamp(1, 20) as u32,
                hits: 0,
                missed: 0,
                cursor: [960, 480],
                phase: phase.unsigned_abs().into(),
                cell: cell(s),
            });
        }
        MgHz => {
            s.image(p, 30242)?.at(-65., 55.);
            s.image(p, 30246)?.at(-65., 555.);
            s.image(p, 25541 + en)?;
            p.interactive(Control::Timing { score: 0, next: 0 });
        }
        _ => bail!("invalid game task"),
    }
    Ok(())
}
fn sequence_doors(s: &Source, p: &mut Prepared, first: u32, count: u32) -> Result<()> {
    for k in 0..count {
        s.image(p, 25501 + first + k)?
            .motion(Motion::Sequence(k, count + 1));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(buttons_pressed: u64) -> InputFrame {
        InputFrame {
            buttons_pressed,
            ..Default::default()
        }
    }

    #[test]
    fn maze_only_commits_a_legal_move() -> Result<()> {
        let mut flags = Box::new([0; 260]);
        flags[0] = 1 | 0x40;
        flags[1] = 1;
        let mut control = Control::Maze {
            pos: [3, 0],
            dir: 1,
            flags,
        };
        let mut writes = Vec::new();
        assert!(!control.poll(key(buttons::UP), 0, &mut writes)?);
        assert!(!control.poll(key(buttons::DOWN), 0, &mut writes)?);
        assert!(writes.is_empty());
        let Control::Maze { flags, .. } = &mut control else {
            unreachable!()
        };
        flags[0] = 1;
        assert!(control.poll(key(buttons::UP), 0, &mut writes)?);
        for row in [
            (368, 1),
            (6073, 4),
            (6074, 0),
            (6075, 1),
            (10003, 4),
            (10004, 0),
        ] {
            assert!(writes.contains(&row));
        }
        Ok(())
    }

    #[test]
    fn meeting_tracks_independent_rows_and_skips_missing_players() -> Result<()> {
        let mut control = Control::meeting([[1, 2, 3, 4, 5, 6, 7, 8, 9]; 2], true, false, true);
        let mut writes = Vec::new();
        for button in [
            buttons::ENTER,
            buttons::DOWN,
            buttons::ENTER,
            buttons::RIGHT,
            buttons::UP,
        ] {
            assert!(!control.poll(key(button), 0, &mut writes)?);
            assert!(writes.is_empty());
        }
        assert!(control.poll(key(buttons::ENTER), 0, &mut writes)?);
        assert_eq!(writes.len(), 16);
        for row in [(6490, 2), (6491, 1), (6508, 1), (6516, 9)] {
            assert!(writes.contains(&row));
        }
        assert!(writes.iter().all(|&(id, _)| id != 6498 && id != 6515));
        Ok(())
    }

    #[test]
    fn shooting_commits_health_and_marks_only_cleared_rooms() -> Result<()> {
        let new = || Control::Shooting {
            kind: Kind::MgGs2,
            hp: 160,
            flag: 6370,
            targets: 1,
            hits: 0,
            missed: 0,
            cursor: [0, 0],
            phase: 45,
            cell: Some((6076, 5)),
        };
        let mut writes = vec![];
        let mut control = new();
        assert!(!control.poll(key(buttons::ENTER), 0, &mut writes)?);
        assert!(writes.is_empty());
        let [pointer_x, pointer_y] = target(120, 0, 45);
        assert!(control.poll(
            InputFrame {
                pointer_x,
                pointer_y,
                ..key(buttons::MOUSE_LEFT)
            },
            120,
            &mut writes
        )?);
        for row in [(6076, 5), (6005, 1), (6370, 2), (8003, 160)] {
            assert!(writes.contains(&row));
        }
        writes.clear();
        assert!(new().poll(key(buttons::ESCAPE), 0, &mut writes)?);
        assert!(writes.contains(&(6370, 1)) && writes.contains(&(308, 1)));
        writes.clear();
        assert!(new().poll(key(0), 3800, &mut writes)?);
        assert!(writes.contains(&(8003, 0)) && writes.contains(&(6005, 0)));
        assert!(!writes.contains(&(6076, 5)));
        Ok(())
    }

    #[test]
    fn timing_and_replay_wait_for_a_result() -> Result<()> {
        let mut writes = vec![];
        let mut control = Control::Timing { score: 19, next: 0 };
        assert!(!control.poll(key(buttons::ENTER), 500, &mut writes)?);
        assert!(control.poll(key(0), 30000, &mut writes)?);
        let mut replay = Control::Replay {
            labels: vec!["Yes".into(), "No".into()],
            choice: 0,
        };
        assert!(!replay.poll(key(buttons::DOWN), 0, &mut writes)?);
        assert!(replay.poll(key(buttons::ENTER), 0, &mut writes)?);
        assert_eq!(writes, [(6005, 1), (6005, 1)]);
        Ok(())
    }
}
