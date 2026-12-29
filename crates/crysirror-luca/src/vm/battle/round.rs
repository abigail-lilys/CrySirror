// SPDX-License-Identifier: MPL-2.0
//! LITBUS_WIN32 0x51B9C0 and 0x51CFD0. Order is significant: each
//! non-degenerate range consumes one draw, including the tie at 50%.
use super::*;
type Writes = Vec<(u16, i32)>;

fn range(rng: &mut random::Random, a: i32, b: i32) -> i32 {
    if a == b {
        return a;
    }
    let span = (i64::from(a) - i64::from(b)).unsigned_abs() + 1;
    (i64::from(a.min(b)) + (u64::from(rng.next()) % span) as i64) as i32
}

fn chance(rng: &mut random::Random, threshold: i32) -> i32 {
    let roll = (rng.next() % 101) as i32;
    i32::from(roll < threshold || (roll == threshold && threshold >= 50))
}

fn balance(a: i32, b: i32) -> i32 {
    let total = a + b;
    let factor = match total {
        0 => return 0,
        ..=29 => 60,
        30..=59 => 70,
        60..=89 => 80,
        90..=119 => 90,
        _ => 100,
    };
    factor * (100 * (a - b) / total) / 100 / 2
}

// 0x51B8B0 also refreshes these bounds during BATTLE 410.
pub(super) fn bounds(v: &impl Fn(u16) -> i32, side: u16, writes: &mut Writes) -> Result<[i32; 2]> {
    ensure!(side <= 1, "invalid BATTLE side");
    let actor = v(6168 + side);
    let row = v(6200 + side);
    let key = 4001 + 15 * row + actor;
    ensure!(
        (0..15).contains(&actor) && (4001..6000).contains(&key),
        "invalid battle stat table index"
    );
    let low = v(6208 + side);
    let cap = v(6210 + side);
    let high = (low + v(key as u16)).min(cap);
    writes.extend([
        (6271 + side, low),
        (6273 + side, high),
        (341 + side, i32::from(high == cap)),
    ]);
    Ok([low, high])
}

pub(super) fn prepare(
    v: impl Fn(u16) -> i32,
    rng: &mut random::Random,
    writes: &mut Writes,
    boost: bool,
) -> Result<()> {
    let (a, b) = (v(6226) as u16, v(6227) as u16);
    ensure!(
        matches!((a, b), (0, 1) | (1, 0)),
        "invalid battle turn order {a}/{b}"
    );
    if boost {
        for (slot, side) in [(6244, a), (6245, b)] {
            let (lo, hi) = match v(8208 + side) {
                ..=-1 => (0, 0),
                0..=59 => (1, 1),
                60..=79 => (1, 2),
                80..=99 => (1, 3),
                100..=119 => (2, 3),
                120..=139 => (2, 4),
                _ => (3, 5),
            };
            writes.push((slot, range(rng, lo, hi)));
        }
        for id in (22031..=22050).chain(22071..=22093) {
            let damage = v(id).wrapping_mul(500) / 100 + (rng.next() % 2) as i32;
            writes.push((
                id,
                if id == 22091 || id == 22093 {
                    damage
                } else {
                    damage.clamp(0, 999)
                },
            ));
        }
        return Ok(());
    }
    let turns = bounds(&v, a, writes)?;
    let other = bounds(&v, b, writes)?;
    writes.extend([
        (6244, range(rng, turns[0], turns[1])),
        (6245, range(rng, other[0], other[1])),
    ]);
    writes.extend((22011..=22030).chain(22051..=22070).map(|id| (id, 1)));
    let special = v(1007) != 0;
    let bonus = match v(6036) {
        0..=9 if !special => 10 + v(6036) / 2,
        _ => 0,
    };
    let mut first = [v(22031), v(22071)];
    for (idx, (side, enemy, start)) in [(a, b, 22031), (b, a, 22071)].into_iter().enumerate() {
        let stat = match v(6202 + side) {
            0 => 0,
            1 => {
                let (defense, scale) = if special { (25, 25) } else { (50, 20) };
                (v(8192 + side) - defense * v(8194 + enemy) / 100).clamp(0, 999) * scale / 100
            }
            _ => continue,
        };
        for j in 0..20 {
            let base = range(rng, v(22359 + side), v(22361 + side)).saturating_add(stat);
            let spread = (base.clamp(0, 999) / 10).max(2);
            let mut damage =
                (base.saturating_add(bonus + range(rng, -spread, spread))).clamp(0, 999);
            if !special && v(6168 + enemy) == 10 {
                damage = damage * 80 / 100;
            }
            if j == 0 {
                first[idx] = damage;
            }
            writes.push((start + j, damage));
        }
    }

    let hit = |s| v(8198 + s) + v(8200 + s);
    let critical = |s| v(8200 + s) + v(8204 + s);
    let counter = |s| v(8198 + s) + v(8204 + s) / 2;
    let evade = |s| v(8196 + s) + v(8198 + s);
    let guard = |s| v(8192 + s) + v(8194 + s) + v(8200 + s);
    writes.push((
        318,
        chance(rng, (90 + balance(hit(a), hit(b))).clamp(5, 98)),
    ));
    writes.push((
        319,
        chance(rng, (5 + balance(critical(a), critical(b))).clamp(5, 100)),
    ));
    let multiplier = (turns[0] + turns[1]) / 2 + 1;
    writes.push((
        22091,
        first[0]
            .wrapping_mul(multiplier)
            .wrapping_add((rng.next() % 2) as i32),
    ));
    for (id, delta, base, min) in [
        (323, balance(counter(b), counter(a)), 20, 10),
        (320, balance(evade(b), evade(a)), 5, 5),
        (321, balance(guard(b), guard(a)), 5, 5),
        (324, balance(counter(b), counter(a)), 20, 10),
    ] {
        writes.push((id, chance(rng, (base + delta).clamp(min, 100))));
    }
    writes.push((22092, first[1].wrapping_add((rng.next() % 2) as i32)));
    writes.push((
        322,
        chance(rng, (5 + balance(v(8200 + b), v(8200 + a))).clamp(5, 100)),
    ));
    writes.push((
        22093,
        first[1]
            .wrapping_mul(2)
            .wrapping_add((rng.next() % 2) as i32),
    ));
    let threshold =
        if v(6168 + b) == 6 && v(1000) == 1 && v(1004) == 1 && (0..=21).contains(&v(6167)) {
            match v(6051) {
                0..=3 => 60 - 5 * v(6051),
                _ => 40,
            }
        } else {
            0
        };
    writes.push((317, chance(rng, threshold)));
    Ok(())
}
