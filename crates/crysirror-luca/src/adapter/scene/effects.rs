// SPDX-License-Identifier: MPL-2.0
//! Named Win32 overlay and ending sequences. Motion is sampled on the host clock.
use super::*;
const SCREEN: [f32; 4] = [0., 0., 1920., 1080.];
fn sequence(s: &Source, p: &mut Prepared, first: u32, count: u32, step: u32) -> Result<()> {
    for i in 0..count {
        s.image(p, first + step * i)?
            .motion(Motion::Sequence(i, count));
    }
    Ok(())
}
fn ending(s: &Source, p: &mut Prepared, c: &Call) -> Result<()> {
    use Kind::*;
    let en = s.en;
    let (start, count, step, back) = match c.kind {
        Ed00 if c.mode == 9501 => (25020 + en * 5, 5 + en, 1, None),
        Ed00 => (25066 + en * 5, 5, 1, None),
        Ed01 => (25032 + en * 7, 6, 1, Some(25038)),
        Ed02 => (25047 + en * 9, 6, 1, Some(25053)),
        Ed04 => (25076 + en * 7, 6, 1, Some(25082)),
        Ed05 => (25111 + en, 12, 2, Some(25091)),
        _ => bail!("invalid ending"),
    };
    p.solid(SCREEN, [0, 0, 0, 255]);
    if let Some(bg) = back {
        s.image(p, bg)?.size(1920., 1080.).at(0., 0.);
    }
    if c.kind == Ed05 {
        sequence(s, p, 25096, 7, 1)?;
    }
    let begin = p.sprites.len();
    let mut y = 1080.;
    for i in 0..count {
        let tile = s.image(p, start + i * step)?;
        tile.rect[1] = y;
        y += tile.rect[3] + if step == 2 { 180. } else { 0. };
    }
    for sprite in &mut p.sprites[begin..] {
        sprite.motion(Motion::Pan(0., -y));
    }
    if c.kind == Ed00 {
        s.image(p, 25031)?;
    }
    p.timed((y * 6.) as u64, 900, true);
    Ok(())
}
pub(super) fn prepare(s: &Source, p: &mut Prepared, c: &Call) -> Result<()> {
    use Kind::*;
    let m = c.mode;
    let i = m.max(0) as u32;
    let a = &c.args;
    let en = s.en;
    let clear = |p: &mut Prepared| p.clear.push(p.group);
    match c.kind {
        VcName => {
            if m < 0 {
                clear(p);
            } else {
                s.image(p, 25201 + i)?.at(744., 72.);
                p.hold = true;
            }
        }
        Tnr => {
            if m <= 0 {
                clear(p);
            } else {
                // 0x55B750 reads the voice as an unsigned word.
                if a[1] != 0 {
                    p.voice = Some(Clip::load(&*s.banks.voices, a[1] as u32, s.cx, 64 << 20)?);
                }
                let tile = s.image(p, 25572 + i * 2 + en)?;
                tile.at(944. - tile.rect[2] * 0.5, 195.);
                p.timed(a[0] as u64, 160, true);
            }
        }
        Episode => {
            s.image(p, 25871 + 2 * i + en)?;
            p.timed(a[0] as u64, 500, true);
        }
        Heart => {
            if m < 0 {
                clear(p);
            } else {
                p.solid(SCREEN, [if m >= 2 { 165 } else { 35 }, 0, 0, 200])
                    .motion(Motion::Pulse);
                p.timed(a[0] as u64, 0, false);
                p.repeat = true;
            }
        }
        Noise0518 | Noise2513 => {
            if c.kind == Noise0518 {
                p.writes.push((1029, i32::from(m == 0)));
            }
            if m == 1 {
                clear(p);
            } else {
                sequence(
                    s,
                    p,
                    if c.kind == Noise0518 { 25868 } else { 25867 },
                    if c.kind == Noise0518 { 3 } else { 4 },
                    1,
                )?;
                p.timed(240, 0, false);
                p.repeat = c.kind == Noise0518;
            }
        }
        TuAn => {
            s.image(p, 25666)?;
            s.image(p, 25667 + en)?.motion(Motion::Slide(600., 0.));
            p.timed(1800, 300, true);
        }
        MojiKm => {
            if a[0] == 0 {
                clear(p);
            } else {
                let sprite = s.image(p, 25669 + 2 * a[0] as u32 + en)?;
                let y = match a[2] {
                    4 => 435.,
                    2 => 550.,
                    _ => 490.,
                };
                sprite.rect[1] = y;
                sprite.rect[3] /= 16.;
                sprite.motion(Motion::Strip(16, false));
                p.timed(m as u64, 500, true);
                p.hold = true;
            }
        }
        MojiKm9510 => {
            s.image(p, 25223 + 9 * i + 2 * a[0] as u32 + en)?;
            p.timed(2600, 550, true);
        }
        MojiKm03 => {
            let (first, n) = [(25253, 2), (25257, 3), (25263, 3), (25269, 4)][i as usize];
            sequence(s, p, first + en, n, 2)?;
            p.timed(2200 * n as u64, 400, true);
        }
        MojiSs => {
            s.image(p, 25955 + i * 2 + en)?;
            p.timed(a.iter().sum::<i32>() as u64, a[0].min(a[2]) as u64, true);
        }
        MojiSsFilm => {
            s.image(p, 25945 + 2 * i + en)?.motion(Motion::Zoom(1.05));
            p.timed(3600, 600, true);
        }
        MojiBlack => {
            p.solid(SCREEN, [0, 0, 0, 255]);
            s.image(p, 25913 + en)?;
            p.timed(3000, 600, true);
        }
        MojiBlack2 => {
            p.solid(SCREEN, [0, 0, 0, 255]);
            s.image(p, 25959 + en)?.motion(Motion::Pan(0., -240.));
            p.timed(4800, 600, true);
        }
        MojiYk => {
            sequence(s, p, 25277 + en, 33, 2)?;
            p.timed(66000, 700, true);
        }
        World => {
            if m < 0 {
                clear(p);
            } else {
                sequence(s, p, 25915 + i * 3, 3, 1)?;
                s.image(p, 25953 + i % 2)?.motion(Motion::Pulse);
                p.timed(840, 120, true);
            }
        }
        Hamon => {
            s.image(p, 25198)?.alpha(178);
            s.image(p, 26011)?.motion(Motion::Zoom(4. + i as f32));
            p.timed(1200, 450, false);
        }
        Sea => {
            s.image(p, 25199)?;
            s.image(p, 25200)?.motion(Motion::Pulse);
            p.timed(3200, 450, true);
        }
        Gas => {
            if m < 0 {
                clear(p);
            } else if m == 0 {
                let (kind, dir) = (a[0], a[1]);
                let gas = s.image(p, if kind == 2 { 25964 } else { 25961 })?;
                gas.alpha(a[3] as u8)
                    .motion(Motion::Pan(if dir == 0 { 160. } else { -160. }, 0.));
                if kind != 0 {
                    s.image(p, 25965)?
                        .alpha(a[2] as u8)
                        .motion(Motion::Pan(480., 0.));
                }
                p.timed((a[4] as u64 * 1000 / 60).max(1), 0, false);
                p.hold = true;
            } else {
                s.image(p, 25961)?
                    .motion(Motion::Pan(if m == 1 { -192. } else { 192. }, 0.));
                p.timed(1800, 320, true);
            }
        }
        Rotation => {
            let sign = if m % 2 == 0 { 1. } else { -1. };
            s.image(p, 25962)?
                .motion(Motion::Spin(sign * std::f32::consts::PI));
            s.image(p, 25963)?
                .alpha(178)
                .motion(Motion::Spin(-sign * std::f32::consts::PI));
            p.timed(if m < 10 { 1500 } else { 720 }, 180, true);
        }
        Elevator => {
            p.writes.push((1030, i32::from(m == 0)));
            if m == 1 {
                clear(p);
            } else {
                s.image(p, 25992)?
                    .motion(Motion::Spin(std::f32::consts::TAU));
                s.image(p, 25993)?;
                p.timed(3600, 0, false);
                p.repeat = true;
            }
        }
        Kama => {
            for id in 30048..=30049 {
                s.image(p, id)?
                    .motion(Motion::Slide(if id == 30048 { -840. } else { 840. }, 0.));
            }
            p.timed(620, 160, true);
        }
        Laser => {
            s.image(p, 25966)?
                .motion(Motion::Pan(0., (m - 10) as f32 * 12.));
            s.image(p, 25967)?.motion(Motion::Pulse);
            p.timed(620, 110, true);
        }
        Sword => {
            s.image(p, 26003 + i / 10)?
                .motion(Motion::Spin(if m == 0 { 1.2 } else { -1.2 }));
            p.timed(480, 180, true);
        }
        Statue => {
            if m < 0 {
                clear(p);
            } else {
                let pair = match m {
                    0 => 25994,
                    10 => 25997,
                    20 | 23 => 25999,
                    _ => 26001,
                };
                s.image(p, pair)?.motion(Motion::Slide(0., 600.));
                if pair != 26001 {
                    s.image(p, pair + 1)?.motion(Motion::Slide(0., -600.));
                }
                p.timed(830, 130, true);
            }
        }
        Explosion => {
            s.image(p, 25968)?.motion(Motion::Zoom(1.65));
            s.image(p, 25969)?.motion(Motion::Pulse);
            p.timed(700, 220, true);
        }
        M134 => {
            if m < 0 {
                clear(p);
            } else {
                s.image(p, 25968)?.motion(Motion::Pulse);
                p.timed(
                    a.first().copied().unwrap_or(6).max(1) as u64 * 1000 / 60,
                    0,
                    false,
                );
                p.repeat = true;
            }
        }
        Tokikaze => {
            if m == 110 {
                clear(p);
            } else {
                let tile = s.image(
                    p,
                    if matches!(m, 40 | 50 | 70) {
                        25480
                    } else {
                        26002
                    },
                )?;
                match m {
                    40 => {
                        tile.motion(Motion::Slide(a[0] as f32, a[1] as f32));
                    }
                    50 | 70 => {
                        tile.motion(Motion::Pan(a[0] as f32 * 90., 0.));
                    }
                    80 => {
                        tile.at(a[1] as f32 * 1.5, a[2] as f32 * 1.5)
                            .motion(Motion::Zoom(1. + a[0] as f32 * 0.25));
                    }
                    _ => {
                        tile.motion(Motion::Zoom(1. + i as f32 / 100.));
                    }
                }
                p.timed(
                    if m == 80 {
                        a[3].unsigned_abs() as u64
                    } else {
                        500
                    },
                    80,
                    true,
                );
            }
        }
        CloseCombat => {
            s.image(p, 25483)?.at(864., 764.);
            s.image(p, 25968)?.motion(Motion::Zoom(1. + i as f32 / 40.));
            p.timed(550, 100, true);
        }
        Carnival | Hato | Final => {
            let stop = if c.kind == Carnival { m < 0 } else { m == 1 };
            if c.kind != Final {
                p.writes.push((
                    if c.kind == Carnival { 1028 } else { 1053 },
                    i32::from(!stop),
                ));
            }
            if stop {
                clear(p);
            } else {
                match c.kind {
                    Carnival => sequence(s, p, 25909, 4, 1)?,
                    Hato => {
                        s.image(p, 25906)?
                            .at(-828., 164.)
                            .motion(Motion::Pan(2748., 164.));
                    }
                    _ => sequence(s, p, 25900, 6, 1)?,
                }
                p.timed(if c.kind == Hato { 4200 } else { 1100 }, 0, false);
                p.repeat = true;
            }
        }
        Seen4003 => {
            sequence(s, p, 25882 + en, 9, 2)?;
            p.timed(18000, 500, true);
        }
        Saya => {
            s.image(p, 26011)?.motion(Motion::Zoom(12.));
            p.timed(1700, 720, true);
        }
        Ed00 | Ed01 | Ed02 | Ed04 | Ed05 => ending(s, p, c)?,
        _ => bail!("invalid LUCA effect"),
    }
    Ok(())
}
