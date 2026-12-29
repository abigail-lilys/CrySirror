//! 0x438160 and 0x437dc0. Each party member occupies 40 bytes starting
//! at flag 2500. The second half supplies carry-over stats for a new run.
use super::*;
fn word(row: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([row[i], row[i + 1]])
}
fn put(row: &mut [u8], i: usize, n: u16) {
    row[i..i + 2].copy_from_slice(&n.to_le_bytes())
}
fn limit(id: u8) -> u8 {
    match id {
        11 | 16 | 32..=36 => 1,
        5 | 6 | 13 | 17..=21 | 30 | 31 | 37 => 2,
        1..=31 => 3,
        _ => 0,
    }
}
fn skills(row: &mut [u8], data: &[u8], new: bool) {
    for (i, skill) in data[100..132].chunks_exact(8).enumerate() {
        let at = 13 + 2 * i;
        for j in 0..3 {
            let id = skill[4 + j];
            if id == 0 {
                continue;
            }
            if new && skill[j] > row[1] {
                row[at] = id;
            } else if (new || skill[j] == row[1]) && limit(id) > 0 {
                row[at] = id;
                row[at + 1] = row[at + 1].saturating_add(1).min(limit(id));
            }
        }
    }
}
fn init(e: &mut Engine, i: usize, row: &mut [u8], data: &[u8]) {
    let carry = e.m.u8(407) != 0;
    let at = 2628
        + 40 * if carry && matches!(i, 0 | 2) {
            2 - i
        } else {
            i
        };
    let bonus = if carry {
        let xp = word(row, 2);
        put(row, 21, xp);
        (i32::from(xp) + 100 * (i32::from(row[1]) - i32::from(word(data, 34))))
            / if i == 2 { 10 } else { 20 }
    } else {
        0
    };
    row[0] = 0;
    row[1] = data[34];
    let difficulty = if e.m.u8(1036) == 3 {
        58
    } else if carry {
        56
    } else {
        54
    };
    put(
        row,
        2,
        (i32::from(word(data, difficulty)) + bonus).clamp(0, 9999) as u16,
    );
    put(
        row,
        4,
        word(data, 36).saturating_add(e.m.u16(at + 23) / 2).min(999),
    );
    for (j, b) in [40, 41, 42, 46, 47, 48, 49].into_iter().enumerate() {
        row[6 + j] = data[b].saturating_add(e.m.u8(at + 25 + j) / 2).min(100);
    }
    for j in (13..21).step_by(2) {
        let item = e.m.u16(at + j + 19);
        if carry && matches!(i, 0 | 2) {
            let [id, n] = item.to_le_bytes();
            let flag = match id {
                1..=10 | 12..=15 => {
                    [0, 1, 2, 4, 3, 5, 6, 8, 10, 12, 13, 0, 9, 14, 7, 11][id as usize]
                }
                17..=32 => usize::from(id) - 2,
                _ => 0,
            };
            if flag > 0 {
                e.m.set_flag(1000 + flag, e.m.flag(1000 + flag).wrapping_add(n));
            }
            put(row, j, 0);
        } else {
            put(row, j, item);
        }
    }
    skills(row, data, true);
}
fn level(e: &mut Engine, row: &mut [u8], data: &[u8]) -> u32 {
    let before = row[1];
    let mut xp = word(row, 2);
    while row[1] < 30 && xp >= 100 {
        row[1] += 1;
        xp -= 100;
        let at = 60 + 8 * usize::from((row[1] - 1) / 6);
        for (j, &growth) in data[at..at + 8].iter().enumerate() {
            let (base, range) = match growth {
                1 => (0, 2),
                2 => (1, 2),
                3 => (1, 3),
                4 => (2, 3),
                5 => (3, 3),
                6 => (5, 3),
                _ => (0, 1),
            };
            let gain = base + e.random(range) as u8;
            if j == 0 {
                put(row, 4, word(row, 4).saturating_add(gain.into()).min(999));
            } else {
                row[5 + j] = row[5 + j].saturating_add(gain).min(100);
            }
        }
        skills(row, data, false);
    }
    put(row, 2, if row[1] >= 30 { 0 } else { xp });
    (row[1] - before).into()
}
pub(in crate::games::remakes) fn update(e: &mut Engine, p: &Params) -> R<bool> {
    let range = match p.n(1) {
        10 => 0..28,
        20 if (1..=28).contains(&p.n(2)) => p.u(2) - 1..p.u(2),
        _ => return Ok(false),
    };
    let Some(data) = e.files.data(b"StatusP.dat").filter(|b| b.len() >= 29 * 132) else {
        return e.fault("invalid DK4 StatusP.dat");
    };
    for i in range {
        let at = 2628 + 40 * i;
        let mut row = [0; 40];
        row.copy_from_slice(&e.m.raw[at..at + 40]);
        let index = if i == 1 && e.m.u8(250) != 0 { 28 } else { i };
        let unit = &data[index * 132..][..132];
        if p.n(1) == 10 {
            init(e, i, &mut row, unit);
        }
        let levels = level(e, &mut row, unit);
        e.m.put(at, &row);
        if p.n(1) == 20 {
            e.answer_word(levels)
        }
    }
    Ok(true)
}
