//! Small drawing helpers that work on whole sprites: `FillAngle`,
//! `P3MapSprite`, `P3SquareSprite` and `DrawEffect`.
use super::{Answer, Canvas, Desk, canvas::Mode, nothing, truth};
use anyhow::{Result, ensure};
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Planes {
    /// The map without its grid, the grid alone, and how strongly it shows.
    map: Option<(Arc<Canvas>, Arc<Canvas>)>,
    grid_rate: i32,
    effect: Option<[i32; 4]>,
}

/// One picture of a change from `old` to `new`, `at` from 0 to 1. Kinds that are
/// not written here fade over.
pub(super) fn transition(kind: i32, old: &Canvas, new: &Canvas, at: f32) -> Canvas {
    let at = at.clamp(0.0, 1.0);
    let mut out = old.clone();
    if at >= 1.0 && !matches!(kind, 2 | 4) {
        out.copy([0, 0], new, new.bounds(), Mode::Color);
        return out;
    }
    let (rate, rest) = ((at * 255.0) as i32, ((1.0 - at) * 255.0) as i32);
    let [w, h] = [out.width(), out.height()];
    // A band of this width runs over the picture.
    const BAND: f32 = 210.0;
    let start = |length: i32, at: f32| (length as f32 + BAND) * at - BAND;
    match kind {
        2 => out.copy([0, 0], old, old.bounds(), Mode::Bright(rest)),
        3 => out.copy([0, 0], new, new.bounds(), Mode::Bright(rate)),
        4 | 5 => {
            out.fill(old.bounds(), [255; 4], Mode::Color);
            let (from, rate) = if kind == 4 { (old, rest) } else { (new, rate) };
            out.copy([0, 0], from, from.bounds(), Mode::Blend(rate));
        }
        6 => {
            let size = ((1.0 - (at * 2.0 - 1.0).abs()) * 128.0).floor().max(1.0) as i32;
            let middle = |v: i32, length: i32| {
                let first = length / 2 - length / 2 / size * size;
                first + (v - first).div_euclid(size) * size + size / 2
            };
            for y in 0..h {
                for x in 0..w {
                    let (cx, cy) = (middle(x, w).clamp(0, w - 1), middle(y, h).clamp(0, h - 1));
                    let (Some(a), Some(b)) = (old.pixel(cx, cy), new.pixel(cx, cy)) else {
                        continue;
                    };
                    out.with(x, y, |t| {
                        Mode::Color.apply(t, a);
                        Mode::Blend(rate).apply(t, b);
                    });
                }
            }
        }
        7 | 8 | 12 | 13 | 45 | 46 => {
            let down = matches!(kind, 7 | 12 | 13);
            let length = if down { h } else { w };
            // How much of the new picture shows on each line.
            let share = |n: i32| match kind {
                7 | 8 => {
                    let from = n as f32 + 0.5 - start(length, at);
                    if from.rem_euclid(15.0) >= from / 15.0 {
                        255
                    } else {
                        0
                    }
                }
                13 | 46 => {
                    let from = n as f32 + 0.5 - start(length, 1.0 - at);
                    ((from / BAND).clamp(0.0, 1.0) * 255.0) as i32
                }
                _ => {
                    let from = n as f32 + 0.5 - start(length, at);
                    ((1.0 - (from / BAND).clamp(0.0, 1.0)) * 255.0) as i32
                }
            };
            for n in 0..length {
                let line = if down { [0, n, w, 1] } else { [n, 0, 1, h] };
                out.copy([line[0], line[1]], new, line, Mode::Blend(share(n)));
            }
        }
        43 | 44 => {
            let edge = (w as f32 * at).round() as i32;
            let (left, right) = if kind == 43 {
                ((new, edge), old)
            } else {
                ((old, w - edge), new)
            };
            out.stretch(
                [left.1, 0, w - left.1, h],
                right,
                right.bounds(),
                Mode::Color,
            );
            out.stretch([0, 0, left.1, h], left.0, left.0.bounds(), Mode::Color);
        }
        _ => out.copy([0, 0], new, new.bounds(), Mode::Blend(rate)),
    }
    out
}

impl Planes {
    pub(super) fn call(&mut self, library: &[u8], name: &str, desk: &mut Desk<'_>) -> Answer {
        match (library, name) {
            (b"FillAngle", "FillAngleAMAP") => {
                let [number, cx, cy, from, angle, alpha] = desk.ints(0)?;
                let Some(mut canvas) = desk.sprite(number)? else {
                    return truth(false);
                };
                fill_angle(
                    &mut canvas,
                    [cx, cy],
                    from as f32,
                    angle as f32,
                    alpha as u8,
                );
                desk.set_sprite(number, canvas)?;
                truth(true)
            }
            (b"P3MapSprite", "Create") => {
                let [map, square, x, y, lines, columns, rate] = desk.ints(0)?;
                let cells = desk.array(7)?;
                let (Some(map), Some(square)) = (desk.sprite(map)?, desk.sprite(square)?) else {
                    return truth(false);
                };
                let count = i64::from(lines) * i64::from(columns);
                check_cells(count, cells.len())?;
                let mut grid = Canvas::new(map.size, [0; 4])?;
                for (i, _) in cells.iter().enumerate().filter(|(_, c)| **c == 0) {
                    let (row, column) = (i as i32 / columns, i as i32 % columns);
                    let at = [
                        (column - row - 1) * (square.width() / 2) + x,
                        (column + row) * (square.height() / 2) + y,
                    ];
                    grid.copy(at, &square, square.bounds(), Mode::Both);
                }
                self.map = Some((Arc::new(map), Arc::new(grid)));
                self.grid_rate = rate;
                truth(true)
            }
            (b"P3MapSprite", "Delete") => {
                self.map = None;
                nothing()
            }
            (b"P3MapSprite", "CreateMatrixPixel") => {
                self.grid_rate = desk.int(0)?;
                truth(true)
            }
            (b"P3MapSprite", "Copy") => {
                let [number, x, y] = desk.ints(0)?;
                let with_grid = desk.flag(3)?;
                let (Some((map, grid)), Some(mut canvas)) =
                    (self.map.clone(), desk.sprite(number)?)
                else {
                    return truth(false);
                };
                let from = [x, y, canvas.width(), canvas.height()];
                canvas.copy([0, 0], &map, from, Mode::Color);
                if with_grid {
                    canvas.copy(
                        [0, 0],
                        &grid,
                        from,
                        Mode::BlendAlpha {
                            rate: self.grid_rate,
                            bright: 255,
                        },
                    );
                }
                desk.set_sprite(number, canvas)?;
                truth(true)
            }
            (b"P3MapSprite", "CopyMatrix") => {
                let [number, x, y, sx, sy, w, h] = desk.ints(0)?;
                let (Some((_, grid)), Some(mut canvas)) = (self.map.clone(), desk.sprite(number)?)
                else {
                    return truth(false);
                };
                canvas.copy([x, y], &grid, [sx, sy, w, h], Mode::BLEND_ALPHA);
                canvas.copy([x, y], &grid, [sx, sy, w, h], Mode::AlphaMax);
                desk.set_sprite(number, canvas)?;
                truth(true)
            }
            (b"P3SquareSprite", "Copy") => {
                let [number, square, size] = desk.ints(0)?;
                let cells = desk.array(3)?;
                let (Some(mut canvas), Some(square)) = (desk.sprite(number)?, desk.sprite(square)?)
                else {
                    return truth(false);
                };
                let side = i64::from(size) * 2 + 1;
                check_cells(side.saturating_mul(side), cells.len())?;
                let side = side as i32;
                for (i, _) in cells.iter().enumerate().filter(|(_, c)| **c != 0) {
                    let (x, y) = (i as i32 % side - size, i as i32 / side - size);
                    let at = [
                        canvas.width() / 2 + (x - y - 1) * (square.width() / 2),
                        canvas.height() / 2 + (x + y - 1) * (square.height() / 2),
                    ];
                    canvas.copy(at, &square, square.bounds(), Mode::Border(1));
                    canvas.copy(at, &square, square.bounds(), Mode::AlphaMax);
                }
                desk.set_sprite(number, canvas)?;
                truth(true)
            }
            (b"DrawGraph", "CopyStretchWithAlphaMap" | "CopyStretchBilinearWithAlphaMap") => {
                let [to, dx, dy, dw, dh, from, sx, sy, sw, sh] = desk.ints(0)?;
                if let (Some(mut canvas), Some(from)) = (desk.sprite(to)?, desk.sprite(from)?) {
                    canvas.stretch([dx, dy, dw, dh], &from, [sx, sy, sw, sh], Mode::Both);
                    desk.set_sprite(to, canvas)?;
                }
                nothing()
            }
            (b"DrawGraph", "DrawDeformedSpriteBilinear") => {
                let mut corners = [[0.0; 4]; 4];
                for (n, corner) in corners.iter_mut().enumerate() {
                    // The third number is a depth, which changes nothing.
                    for (to, from) in [0, 1, 3, 4].into_iter().enumerate() {
                        corner[to] = desk.float(2 + n * 5 + from)?;
                    }
                }
                let to = desk.int(0)?;
                if let (Some(mut canvas), Some(from)) =
                    (desk.sprite(to)?, desk.sprite(desk.int(1)?)?)
                {
                    canvas.corners(&from, corners, Mode::Color);
                    desk.set_sprite(to, canvas)?;
                }
                nothing()
            }
            (b"DrawEffect", "Begin") => {
                let [to, wx, wy, old, dx, dy, new, sx, sy, w, h, kind] = desk.ints(0)?;
                let screen = desk
                    .bridge
                    .sact
                    .as_ref()
                    .map_or([0; 2], |s| s.canvas)
                    .map(|n| n as i32);
                // Only changes of the whole screen are known.
                let whole = [wx, wy, dx, dy, sx, sy] == [0; 6] && [w, h] == screen;
                if whole {
                    self.effect = Some([kind, to, old, new]);
                }
                truth(whole)
            }
            (b"DrawEffect", "Draw") => {
                let [time, total] = desk.ints(0)?;
                let Some([kind, to, old, new]) = self
                    .effect
                    .filter(|e| e[1..].iter().all(|n| desk.has_sprite(*n)))
                else {
                    return nothing();
                };
                let at = time as f32 / total.max(1) as f32;
                let inputs = [old, new].map(|n| desk.cg.sprite_input(desk.owner, n, desk.bridge));
                let [old, new] = inputs;
                let (old, new) = (old?, new?);
                let done = desk.work(move |_| {
                    Ok(transition(
                        kind,
                        &Canvas::from_input(&old)?,
                        &Canvas::from_input(&new)?,
                        at,
                    ))
                })?;
                if let Some(mut canvas) = desk.sprite(to)? {
                    canvas.copy([0, 0], &done, done.bounds(), Mode::Color);
                    desk.set_sprite(to, canvas)?;
                }
                nothing()
            }
            (b"DrawEffect", "End") => {
                self.effect = None;
                nothing()
            }
            _ => Ok(None),
        }
    }
}
fn check_cells(wanted: i64, found: usize) -> Result<()> {
    ensure!(
        wanted == found as i64,
        "a table of {found} fields where {wanted} belong"
    );
    Ok(())
}
/// Sets the alpha inside a slice of a circle; angles in degrees, clockwise.
fn fill_angle(canvas: &mut Canvas, [cx, cy]: [i32; 2], from: f32, angle: f32, alpha: u8) {
    use std::f32::consts::TAU;
    let (w, h) = (canvas.width(), canvas.height());
    for y in 0..h {
        for x in 0..w {
            // The original measures the angle on a picture made square.
            let dx = (x as f32 + 0.5 - cx as f32) / w as f32;
            let dy = (y as f32 + 0.5 - cy as f32) / h as f32;
            if (dy.atan2(dx) - from.to_radians()).rem_euclid(TAU) <= angle.to_radians() {
                canvas.with(x, y, |p| p[3] = alpha);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_change_begins_with_the_old_picture_and_ends_with_the_new() {
        let old = Canvas::new([40, 30], [200, 0, 0, 255]).unwrap();
        let new = Canvas::new([40, 30], [0, 0, 100, 255]).unwrap();
        for kind in [1, 6, 7, 8, 12, 13, 43, 44, 45, 46, 60] {
            assert_eq!(transition(kind, &old, &new, 0.0), old, "kind {kind}");
            assert_eq!(transition(kind, &old, &new, 1.0), new, "kind {kind}");
            let half = transition(kind, &old, &new, 0.5);
            assert!(half != old && half != new, "kind {kind}");
        }
        assert_eq!(
            transition(2, &old, &new, 1.0).pixel(0, 0),
            Some([0, 0, 0, 255])
        );
        assert_eq!(
            transition(3, &old, &new, 0.0).pixel(0, 0),
            Some([0, 0, 0, 255])
        );
        assert_eq!(transition(4, &old, &new, 1.0).pixel(0, 0), Some([255; 4]));
    }
    #[test]
    fn a_quarter_of_the_circle() {
        let mut c = Canvas::new([4, 4], [0; 4]).unwrap();
        fill_angle(&mut c, [2, 2], 0.0, 90.0, 9);
        let set = c
            .pixels
            .chunks(4)
            .enumerate()
            .filter(|(_, p)| p[3] == 9)
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        assert_eq!(set, [10, 11, 14, 15]);
    }
}
