//! `vmArray`: sums, searches and ways over arrays of numbers. A negative index
//! goes from that place backwards.
use super::super::{Answer, Desk, int, nothing, truth};
use anyhow::{Result, anyhow};
use std::collections::VecDeque;

fn places(index: i32, length: usize) -> Vec<usize> {
    if index >= 0 {
        return (index as usize..length).collect();
    }
    (0..=(-1 - index) as usize)
        .rev()
        .filter(|i| *i < length)
        .collect()
}
fn sum(name: &str, a: i32, b: i32) -> Option<i32> {
    let (x, y) = (i64::from(a), i64::from(b));
    let value = match name {
        "Add" => x + y,
        "Sub" => x - y,
        "Mul" => x * y,
        "Div" => x.checked_div(y).unwrap_or(x),
        "And" => x & y,
        "Or" => x | y,
        "Xor" => x ^ y,
        "Min" => x.min(y),
        "Max" => x.max(y),
        _ => return None,
    };
    Some(value.clamp(i32::MIN.into(), i32::MAX.into()) as i32)
}
/// Which numbers a function means: `Equ`, `Not`, `Low`, `High` or `Range`.
fn fits(name: &str, value: i32, [a, b]: [i32; 2]) -> Option<bool> {
    Some(match name {
        "Equ" => value == a,
        "Not" => value != a,
        "Low" => value <= a,
        "High" => value >= a,
        "Range" => (a..=b).contains(&value),
        _ => return None,
    })
}
/// Whether a place is on a board of hexagons, whose odd columns stand half a
/// field lower and are one field shorter.
fn on_board([x, y]: [i32; 2], [w, h]: [i32; 2]) -> bool {
    (0..w).contains(&x) && (0..h).contains(&y) && !(y == h - 1 && x % 2 == 1)
}
/// One step round a middle: down right, down, down left, up left, up, up right.
fn hex_step([x, y]: [i32; 2], way: usize) -> [i32; 2] {
    let odd = |x: i32| x & 1 == 1;
    match way {
        0 => [x + 1, y + i32::from(!odd(x + 1))],
        1 => [x, y + 1],
        2 => [x - 1, y + i32::from(!odd(x - 1))],
        3 => [x - 1, y - i32::from(odd(x - 1))],
        4 => [x, y - 1],
        _ => [x + 1, y - i32::from(odd(x + 1))],
    }
}
fn square_step([x, y]: [i32; 2], way: usize) -> [i32; 2] {
    let [dx, dy] = [[1, 1], [-1, 1], [-1, -1], [1, -1]][way];
    [x + dx, y + dy]
}
/// Looks at places in rings around one, `most` at the utmost.
fn around(
    hex: bool,
    mut at: [i32; 2],
    mut most: i32,
    hit: impl Fn([i32; 2]) -> bool,
) -> Option<[i32; 2]> {
    let ways = if hex { 6 } else { 4 };
    for ring in 1.. {
        at[1] -= 1;
        for n in 0..ways * ring {
            // The first place of a ring is the one above the ring before.
            if n > 0 {
                let way = (n - 1) / ring;
                at = if hex {
                    hex_step(at, way)
                } else {
                    square_step(at, way)
                };
            }
            most -= 1;
            if most < 0 {
                return None;
            }
            if hit(at) {
                return Some(at);
            }
        }
        at = if hex {
            hex_step(at, ways - 1)
        } else {
            square_step(at, ways - 1)
        };
    }
    None
}
/// Writes into each field how many steps it is away, up to `length`; fields
/// below zero are closed.
fn paint(values: &mut [i32], hex: bool, [w, h]: [i32; 2], from: [i32; 2], length: i32) -> i32 {
    let place = |[x, y]: [i32; 2]| (y * w + x) as usize;
    for (i, value) in values.iter_mut().enumerate().take((w * h) as usize) {
        let at = [i as i32 % w, i as i32 / w];
        *value = if *value < 0 || hex && !on_board(at, [w, h]) {
            -2
        } else {
            -1
        };
    }
    values[place(from)] = 0;
    let (mut queue, mut count) = (VecDeque::from([from]), 0);
    while let Some(at) = queue.pop_front() {
        let far = values[place(at)];
        let [x, y] = at;
        let near = match hex {
            true => (0..6).map(|way| hex_step(at, way)).collect(),
            false => vec![[x, y - 1], [x, y + 1], [x - 1, y], [x + 1, y]],
        };
        for next in near {
            let inside = (0..w).contains(&next[0]) && (0..h).contains(&next[1]);
            if far < length && inside && values[place(next)] == -1 {
                values[place(next)] = far + 1;
                count += 1;
                queue.push_back(next);
            }
        }
    }
    count
}
fn area(size: [i32; 2]) -> Option<usize> {
    let [w, h] = size.map(|n| usize::try_from(n).ok());
    w?.checked_mul(h?).filter(|n| *n > 0)
}
fn put(desk: &mut Desk<'_>, i: usize, values: &[i32]) -> Result<()> {
    desk.set_array(i, values)
}

pub(super) fn call(name: &str, desk: &mut Desk<'_>) -> Answer {
    match name {
        "GrepLowOrder" | "GrepHighOrder" => {
            let (values, index, mut taken) = (desk.array(0)?, desk.int(1)?, desk.array(2)?);
            if index < 0 {
                return Err(anyhow!("a negative index is not known here").into());
            }
            let free = places(index, values.len().min(taken.len()))
                .into_iter()
                .filter(|i| taken[*i] == 0);
            // Among equal ones the first.
            let found = match name {
                "GrepLowOrder" => free.min_by_key(|i| values[*i]),
                _ => free.rev().max_by_key(|i| values[*i]),
            };
            if let Some(at) = found {
                taken[at] = 1;
                put(desk, 2, &taken)?;
                desk.set(3, at as i32)?;
            }
            return truth(found.is_some());
        }
        "AroundRect" | "AroundHexa" => {
            let (values, [w, h, x, y, most, wanted]) = (desk.array(0)?, desk.ints(1)?);
            let hex = name == "AroundHexa";
            let hit = |[x, y]: [i32; 2]| {
                let inside = (0..w).contains(&x)
                    && (0..h).contains(&y)
                    && (!hex || on_board([x, y], [w, h]));
                inside && values.get((y * w + x) as usize) == Some(&wanted)
            };
            let found = around(hex, [x, y], most, hit);
            if let Some(at) = found {
                desk.set(7, at[0])?;
                desk.set(8, at[1])?;
            }
            return truth(found.is_some());
        }
        "PaintRect" | "PaintHexa" => {
            let (mut values, [w, h, x, y, length]) = (desk.array(0)?, desk.ints(1)?);
            let inside = (0..w).contains(&x) && (0..h).contains(&y) && length >= 0;
            if !inside || area([w, h]).is_none_or(|n| values.len() < n) {
                return int(0);
            }
            let count = paint(&mut values, name == "PaintHexa", [w, h], [x, y], length);
            put(desk, 0, &values)?;
            return int(count);
        }
        "CopyRectToRect" | "CopyHexaToHexa" => {
            let (mut to, [dw, dh, dx, dy]) = (desk.array(0)?, desk.ints(1)?);
            let (from, [sw, sh, sx, sy, w, h]) = (desk.array(5)?, desk.ints(6)?);
            let fits = |all: &[i32], size| area(size).is_some_and(|n| all.len() >= n);
            if !fits(&to, [dw, dh]) || !fits(&from, [sw, sh]) {
                return int(0);
            }
            let hex = name == "CopyHexaToHexa";
            let inside = |[x, y]: [i32; 2], [w, h]: [i32; 2]| {
                (0..w).contains(&x) && (0..h).contains(&y) && (!hex || on_board([x, y], [w, h]))
            };
            // Columns that go from even to odd or back move by half a field.
            let [odd_from, odd_to] = [sx, dx].map(|x| x & 1);
            for y in 0..h.min(dh.max(sh).saturating_mul(2)) {
                for x in 0..w.min(dw.max(sw).saturating_mul(2)) {
                    let odd = (sx + x) & 1;
                    let (a, b) = match (hex, odd_from, odd_to) {
                        (true, 1, 0) => (1 - odd, 0),
                        (true, 0, 1) => (0, odd),
                        _ => (0, 0),
                    };
                    let (from_at, to_at) = ([sx + x, sy + y + a], [dx + x, dy + y + b]);
                    if inside(from_at, [sw, sh]) && inside(to_at, [dw, dh]) {
                        to[(to_at[1] * dw + to_at[0]) as usize] =
                            from[(from_at[1] * sw + from_at[0]) as usize];
                    }
                }
            }
            put(desk, 0, &to)?;
            return int(1);
        }
        "ConvertRectSide" => {
            let (mut to, from, [w, h, side]) = (desk.array(0)?, desk.array(1)?, desk.ints(2)?);
            let [w, h] = if side != 0 { [w, h] } else { [h, w] };
            let Some(count) = area([w, h]).filter(|n| to.len() >= *n && from.len() >= *n) else {
                return int(0);
            };
            for (i, value) in from[..count].iter().enumerate() {
                to[i % w as usize * h as usize + i / w as usize] = *value;
            }
            put(desk, 0, &to)?;
            return int(1);
        }
        _ => {}
    }
    if let Some(what) = name.strip_suffix("Array") {
        let (mut values, index, others) = (desk.array(0)?, desk.int(1)?, desk.array(2)?);
        if sum(what, 0, 0).is_none() {
            return Ok(None);
        }
        for (i, other) in places(index, values.len()).into_iter().zip(others) {
            values[i] = sum(what, values[i], other).unwrap_or(values[i]);
        }
        put(desk, 0, &values)?;
        return nothing();
    }
    let Some(what) = name.strip_suffix("Num") else {
        return Ok(None);
    };
    let (mut values, index) = (desk.array(0)?, desk.int(1)?);
    if sum(what, 0, 0).is_some() {
        let number = desk.int(2)?;
        for i in places(index, values.len()) {
            values[i] = sum(what, values[i], number).unwrap_or(values[i]);
        }
        put(desk, 0, &values)?;
        return nothing();
    }
    const VERBS: [&str; 6] = ["Enum", "Change", "Grep", "Set", "Or", "And"];
    let Some((verb, kind)) = VERBS
        .iter()
        .find_map(|verb| Some((*verb, what.strip_prefix(verb)?)))
    else {
        return Ok(None);
    };
    if fits(kind, 0, [0; 2]).is_none() {
        return Ok(None);
    }
    let range = kind == "Range";
    let limits = [desk.int(2)?, if range { desk.int(3)? } else { 0 }];
    let next = 3 + usize::from(range);
    let fit = |value: i32| fits(kind, value, limits).unwrap_or(false);
    let mut all = places(index, values.len()).into_iter();
    match verb {
        "Enum" => int(all.filter(|i| fit(values[*i])).count() as i32),
        "Grep" => {
            let found = all.find(|i| fit(values[*i]));
            if let Some(at) = found {
                desk.set(next, at as i32)?;
            }
            truth(found.is_some())
        }
        "Change" => {
            let new = desk.int(next)?;
            for i in all {
                values[i] = if fit(values[i]) { new } else { values[i] };
            }
            put(desk, 0, &values)?;
            nothing()
        }
        _ => {
            let mut marks = desk.array(next)?;
            let count = marks.len();
            for i in all.filter(|i| *i < count) {
                marks[i] = match (verb, fit(values[i])) {
                    ("Set", fits) => fits.into(),
                    ("Or", true) => 1,
                    ("And", false) => 0,
                    _ => marks[i],
                };
            }
            put(desk, next, &marks)?;
            nothing()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rings_go_outwards() {
        let seen = |hex: bool, count: i32, from: [i32; 2]| {
            let seen = std::cell::RefCell::new(Vec::new());
            let hit = |at| {
                seen.borrow_mut().push(at);
                false
            };
            assert_eq!(around(hex, from, count, hit), None);
            seen.into_inner()
        };
        assert_eq!(
            seen(false, 5, [5, 5]),
            [[5, 4], [6, 5], [5, 6], [4, 5], [5, 3]]
        );
        // The six neighbours of a hexagon in an even and in an odd column.
        assert_eq!(
            seen(true, 7, [4, 4]),
            [[4, 3], [5, 3], [5, 4], [4, 5], [3, 4], [3, 3], [4, 2]]
        );
        assert_eq!(
            seen(true, 6, [3, 4]),
            [[3, 3], [4, 4], [4, 5], [3, 5], [2, 5], [2, 4]]
        );
        // Every ring is whole: the places are all different.
        for hex in [false, true] {
            let count = if hex { 6 + 12 + 18 } else { 4 + 8 + 12 };
            let mut all = seen(hex, count, [10, 10]);
            all.sort();
            all.dedup();
            assert_eq!((all.len() as i32, all.contains(&[10, 10])), (count, false));
        }
    }
    #[test]
    fn steps_are_counted_round_closed_fields() {
        let mut board = [0, -1, 0, 0, -1, 0, 0, 0, 0];
        assert_eq!(paint(&mut board, false, [3, 3], [0, 0], 9), 6);
        assert_eq!(board, [0, -2, 6, 1, -2, 5, 2, 3, 4]);
        let mut board = [0; 9];
        // The middle column is one field shorter.
        assert_eq!(paint(&mut board, true, [3, 3], [1, 0], 1), 5);
        assert_eq!(board, [1, 0, 1, 1, 1, 1, -1, -2, -1]);
    }
}
