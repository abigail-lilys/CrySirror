// SPDX-License-Identifier: MPL-2.0
//! LB_EN 0x57CF40. The scoreboard, announcement, portrait, ball
//! flight and cut-in each have their own lifetime.
use super::*;
const BOARD: u32 = 66;
const MESSAGE: u32 = 67;
const LINEUP: u32 = 68;
const PLAYER: u32 = 69;
const BALL: u32 = 70;
const CUT: u32 = 71;

// 0x583760. Empty entries are intentionally absent in GM.PAK.
fn portrait(actor: i32, pose: i32, uniform: i32) -> Option<u32> {
    if (10..=18).contains(&actor) {
        return (0..=1)
            .contains(&uniform)
            .then_some((32008 + 2 * (actor - 10) + uniform) as u32);
    }
    let row: [u32; 10] = match pose {
        0 => [99, 62, 109, 38, 27, 0, 87, 74, 47, 65],
        6 => [97, 61, 106, 44, 34, 0, 90, 86, 55, 69],
        8 => [99, 62, 108, 40, 35, 0, 87, 77, 48, 68],
        9 => [101, 61, 108, 43, 31, 0, 90, 78, 51, 73],
        10 => [96, 64, 110, 40, 35, 0, 87, 74, 50, 71],
        13 => [98, 61, 108, 46, 29, 0, 90, 80, 53, 70],
        14 => [99, 62, 109, 38, 27, 0, 87, 74, 47, 65],
        15 => [97, 63, 110, 45, 31, 0, 90, 84, 55, 70],
        16 => [93, 58, 107, 40, 28, 0, 91, 76, 49, 65],
        17 => [100, 61, 106, 42, 33, 0, 90, 85, 55, 73],
        18 => [97, 61, 109, 43, 33, 0, 90, 81, 55, 73],
        21 => [99, 59, 108, 43, 33, 0, 92, 74, 48, 69],
        22 => [99, 62, 109, 45, 31, 0, 88, 82, 56, 69],
        25 => [95, 62, 109, 45, 36, 0, 88, 74, 50, 65],
        26 => [95, 62, 109, 45, 36, 0, 88, 74, 50, 65],
        27 => [98, 59, 108, 42, 33, 0, 89, 79, 54, 73],
        28 => [101, 62, 105, 39, 30, 0, 90, 83, 51, 67],
        29 => [95, 57, 106, 45, 26, 0, 88, 74, 50, 66],
        30 => [99, 60, 106, 45, 32, 0, 88, 74, 48, 66],
        33 => [94, 58, 110, 41, 37, 0, 91, 75, 52, 72],
        34 => [102, 58, 107, 40, 36, 0, 91, 74, 52, 72],
        35 => [93, 57, 106, 38, 26, 0, 91, 76, 49, 68],
        36 => [103, 61, 108, 43, 33, 0, 90, 80, 55, 70],
        37 if actor == 0 => return Some(32104),
        48 if actor == 0 => return Some(32103),
        49 if actor == 6 => return Some(32092),
        _ => return None,
    };
    row.get(actor as usize)
        .filter(|&&v| v != 0)
        .map(|v| 32000 + v)
}
pub(super) fn prepare(s: &Source, p: &mut Prepared, c: &Call) -> Result<()> {
    let m = c.mode;
    let a = &c.args;
    let en = s.en;
    match c.kind {
        Kind::GmMeeting => {
            let idx = if m == 3 { 3 + a[0] } else { m };
            p.writes.push((12053 + idx as u16, 1));
            s.image(p, 32148 + en)?.at(600., 140.);
            s.image(p, 32155 + en)?.at(162., 140.);
            let mut roster = [[0; 9]; 2];
            for (k, line) in roster.iter_mut().enumerate() {
                for (i, id) in line.iter_mut().enumerate() {
                    *id = s.v((if k == 0 { 6490 } else { 6508 }) + i as u16);
                }
            }
            // Publish the name atlas once for both tabs. The control
            // selects the rows again after each swap.
            s.image(p, 32158 + en)?.alpha(0);
            p.interactive(Control::meeting(roster, m < 2, s.v(6098) != 0, en != 0));
        }
        Kind::BattleRanking => {
            s.image(p, 30174)?.size(1920., 1080.).at(0., 0.);
            let mut actors: Vec<_> = (0..16u16).collect();
            actors.sort_by_key(|i| s.v(6451 + i));
            for (i, id) in actors.into_iter().enumerate() {
                let x = 285. + (i / 8) as f32 * 760.;
                let y = 130. + (i % 8) as f32 * 101.;
                if a[..2].contains(&(id as i32)) {
                    p.solid([x - 12., y, 644., 86.], [188, 87, 26, 200]);
                }
                s.image(p, 30168 + en)?
                    .row(id.into(), 16)
                    .at(x + 86., y + 14.);
                s.image(p, 30172)?
                    .row(s.v(6451 + id).clamp(0, 18) as u32, 19)
                    .at(x, y);
            }
            p.interactive(Control::Confirm);
        }
        Kind::BtRankWin => {
            if m <= 0 {
                p.clear.extend([72, 73]);
                return Ok(());
            }
            let slot = (m - 1) % 2;
            p.group = 72 + slot as u32;
            p.writes.push((1025 + slot as u16, i32::from(m <= 2)));
            if m >= 3 {
                p.clear.push(p.group);
            } else {
                let actor = s.v(6099 + slot as u16).clamp(0, 18);
                let rank = s.v(6451 + actor as u16).clamp(0, 18) as u32;
                let tile = s.image(p, 30043)?;
                tile.row(rank % 10, 10).at(190. + slot as f32 * 1230., 124.);
                tile.uv = Some([
                    (rank / 10) as f32 / 2.,
                    (rank % 10) as f32 / 10.,
                    (rank / 10 + 1) as f32 / 2.,
                    (rank % 10 + 1) as f32 / 10.,
                ]);
                tile.rect[2] /= 2.;
                p.hold = true;
            }
        }
        Kind::Gm => match m {
            -2 | -1 | 0 | 998 => {
                p.clear.extend(BOARD..=CUT);
                p.portrait = Some(-1);
                if m == 0 {
                    score(s, p, false)?;
                }
            }
            1 => p.clear.push(BOARD),
            2 => p.clear.extend([BOARD, LINEUP, MESSAGE]),
            10 => {
                ensure!((0..=2).contains(&a[0]), "invalid GM scoreboard mode");
                score(s, p, true)?;
            }
            15 => p.clear.push(BOARD),
            20 => {
                ensure!((0..18).contains(&a[0]), "invalid GM announcement");
                p.group = MESSAGE;
                p.hold = true;
                let y = match a[0] {
                    12 | 16 => 408.,
                    17 => 249.,
                    _ => 492.,
                };
                s.image(p, 32004 + en)?.row(a[0] as u32, 18).at(660., y);
                if a[0] == 12 {
                    s.image(p, 32001)?.at(0., 264.);
                    s.image(p, 32002)?.at(756., 368.);
                }
            }
            21 => p.clear.push(MESSAGE),
            30 => {
                p.group = LINEUP;
                p.hold = true;
                p.timed(200, 0, false);
                let side = s.v(351).clamp(0, 1) as u16;
                let now = s.v(6162 + side);
                s.image(p, 32153 + en)?
                    .at(6., 32.)
                    .motion(Motion::Slide(-390., 0.));
                for i in 0..9 {
                    let id = s.v(6124 + 9 * side + i);
                    if !(0..19).contains(&id) || (i == 8 && side == 1 && s.v(6098) == 0) {
                        continue;
                    }
                    let y = 72. + i as f32 * 51.;
                    s.image(p, 32158 + en)?
                        .row(id as u32, 19)
                        .at(94., y)
                        .motion(Motion::Slide(-390., 0.));
                    if now == i as i32 {
                        s.image(p, 32160)?.at(44., y);
                    }
                }
            }
            // The Win32 switch takes its default return for both selectors.
            32 | 210 => {}
            200 | 201 | 205 => {
                let (actor, pose) = if m == 205 {
                    (s.v(6243), a[0])
                } else {
                    (a[0], a[1])
                };
                p.group = PLAYER;
                if m == 205 {
                    p.repose = Some(actor);
                } else {
                    p.portrait = Some(actor);
                    p.writes.push((6243, actor));
                }
                if let Some(id) = portrait(actor, pose, s.v(1011)) {
                    let sprite = s.image(p, id)?;
                    let x = if m == 200 { 0. } else { 1920. - sprite.rect[2] };
                    sprite.at(x, 0.);
                    if m != 205 {
                        sprite.motion(Motion::Slide(if m == 200 { -1920. } else { 1920. }, 0.));
                        p.timed(333, 0, true);
                    }
                    p.hold = true;
                }
            }
            202..=204 | 220 => {
                p.clear.push(PLAYER);
                p.portrait = Some(-1);
            }
            230 => p.compare = Some(a[0]),
            300..=319 => {
                let i = (m - 300) as usize;
                let ms = [
                    800, 800, 1000, 1000, 1000, 1000, 1000, 600, 400, 400, 200, 1300, 1400, 1300,
                    600, 1200, 1400, 800, 1600, 400,
                ][i];
                let row = [0, 4, 0, 4, 4, 0, 0, 0, 0, 3, 3, 4, 4, 4, 4, 4, 4, 1, 2, 3][i];
                let height = [
                    50, 170, 40, 130, 130, 40, 30, 30, 30, 10, 10, 170, 210, 160, 40, 160, 180, 30,
                    160, 10,
                ][i] as f32;
                p.group = BALL;
                p.timed(ms, 90, true);
                s.image(p, 32007)?.row(row, 5).at(696., 368.);
                s.image(p, 32006)?
                    .at(716., 579.)
                    .motion(Motion::Ball(472., -145., height * 1.5));
            }
            400 => {
                let actor = a[2];
                ensure!(
                    (0..=1).contains(&a[0]) && (0..=9).contains(&actor),
                    "invalid GM cut-in"
                );
                p.group = CUT;
                p.timed(u64::from(a[1].unsigned_abs()).max(1), 150, true);
                s.image(p, 32124 + a[0] as u32)?.at(240., 228.);
                if actor != 5 {
                    s.image(p, 32126 + actor as u32 - u32::from(actor > 5))?
                        .at(462., 230.)
                        .motion(Motion::Slide(970., 0.));
                }
                s.image(p, 32135 + a[0] as u32)?.at(670., 433.);
            }
            _ => bail!("unsupported GM selector {m}"),
        },
        _ => bail!("not a match task"),
    }
    Ok(())
}
fn score(s: &Source, p: &mut Prepared, full: bool) -> Result<()> {
    p.group = BOARD;
    p.hold = true;
    p.timed(500, 0, full);
    let (x, y) = if full { (675., 402.) } else { (1320., 20.) };
    s.image(p, 32168 + s.en)?.at(x, y);
    // SEEN8030 adds runs to 6168[5 * #351 + #6186] and
    // 6166[#351]. A called game leaves the later columns blank.
    for side in 0..2 {
        let row = y + 76. + side as f32 * 54.;
        for inning in 0..5 {
            let runs = s.v(6168 + side * 5 + inning);
            if runs >= 0 && i32::from(inning) <= s.v(6186) {
                p.text(
                    [x + 175. + inning as f32 * 59., row, 54., 44.],
                    runs.to_string(),
                    26,
                );
            }
        }
        p.text([x + 484., row, 75., 44.], s.v(6166 + side).to_string(), 28);
    }
    for sprite in &mut p.sprites {
        sprite.motion(Motion::Slide(600., 0.));
    }
    Ok(())
}
