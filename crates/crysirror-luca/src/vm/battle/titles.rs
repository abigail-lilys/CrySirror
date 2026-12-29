// SPDX-License-Identifier: MPL-2.0
//! Win32 0x517870, BTFUNC 201. Candidates are one-based references to
//! SEEN8501. Group choice, candidate order and duplicate entries affect RNG.
use super::*;

// Boundaries of adjacent recipient pools. Equal endpoints mean that
// recipient has no dedicated entries before the common candidates.
fn pool(out: &mut Vec<i32>, starts: &[i32], i: usize) {
    if let Some(&[first, end]) = starts.get(i..i + 2) {
        out.extend(first..end)
    }
}

fn next_title(out: &mut Vec<i32>, first: i32, count: i32, cursor: i32) {
    if (0..count).contains(&cursor) {
        out.push(first + cursor)
    }
}

// 0x51AA70 / 0x51AAB0 exclude the current title before 0x51A9F0
// draws a slot. Empty pools write zero without consuming a draw.
fn draw(mut pool: Vec<i32>, old: i32, roll: &mut impl FnMut(usize) -> usize) -> i32 {
    pool.retain(|&id| id != old);
    if pool.is_empty() {
        0
    } else {
        pool[roll(pool.len())]
    }
}

pub(super) fn award(
    source: i32,
    recipient: i32,
    mode: i32,
    value: impl Fn(u16) -> i32,
    mut roll: impl FnMut(usize) -> usize,
    writes: &mut Vec<(u16, i32)>,
) -> Result<()> {
    // The native outer switch has no fallback writes.
    if !(0..=10).contains(&source) {
        return Ok(());
    }
    ensure!(
        (0..15).contains(&recipient),
        "invalid BTFUNC 201 recipient {recipient}"
    );
    let actor = recipient as usize;
    let group = matches!(actor, 0..=5 | 11 | 12);
    let mut first = Vec::new();
    let mut second = Vec::new();
    let mut repeat = false;
    match source {
        0 => match actor {
            0 => first.extend(1..=6),
            7 => {
                if roll(2) == 0 {
                    first.extend((if value(1008) != 0 { 40 } else { 41 })..=45)
                } else {
                    first.extend(46..=51)
                }
            }
            9 => pool(&mut first, &[60, 65, 70], roll(2)),
            _ => pool(
                &mut first,
                &[1, 1, 7, 13, 19, 25, 32, 40, 52, 60, 70, 72],
                actor,
            ),
        },
        1 => {
            pool(
                &mut first,
                &[72, 75, 75, 78, 81, 84, 87, 87, 90, 92, 95],
                actor,
            );
            pool(&mut first, &[95, 99, 103, 107, 111], roll(4));
        }
        2 => {
            match actor {
                0..=5 => pool(&mut first, &[111, 113, 117, 117, 121, 125, 129], actor),
                6 => first.extend((if value(1009) != 0 { 129 } else { 130 })..=131),
                7 => {
                    first.extend(132..=134);
                    next_title(&mut first, 135, 3, value(6052));
                }
                8 => first.extend(138..=139),
                9 => {
                    first.push(111);
                    first.extend(140..=143);
                }
                _ => {}
            }
            pool(&mut first, &[144, 148, 152, 157], roll(3));
        }
        3 => {
            pool(
                &mut first,
                &[157, 162, 169, 174, 174, 182, 188, 192, 197, 203, 205],
                actor,
            );
            first.extend(205..=207);
            next_title(&mut first, 208, 3, value(6053));
            next_title(&mut first, 211, 3, value(6054));
            next_title(&mut first, 214, 2, value(6055));
        }
        4 => {
            pool(
                &mut first,
                &[216, 221, 224, 227, 230, 230, 233, 235, 239, 242, 244],
                actor,
            );
            pool(&mut first, &[244, 248, 252], roll(2));
        }
        5 => {
            pool(
                &mut first,
                &[252, 259, 264, 269, 273, 278, 278, 285, 291, 296, 302],
                actor,
            );
            pool(&mut first, &[302, 304, 306], roll(2));
        }
        6 => {
            pool(&mut first, &[306, 313, 320, 327, 333, 339], roll(5));
            pool(&mut second, &[339, 345, 351, 357, 364, 371], roll(5));
        }
        7 => {
            match actor {
                0 => {
                    first.extend(371..=378);
                    first.push(441);
                }
                2 => first.push(439),
                6 => {
                    pool(&mut first, &[379, 385, 391, 397, 402, 407], roll(5));
                    first.push(437);
                }
                8 => {
                    pool(&mut first, &[407, 413, 419, 425, 432], roll(4));
                    first.push(438);
                }
                9 => {
                    first.extend(432..=436);
                    first.extend([431, 437]);
                }
                10 => first.extend([440, 442]),
                _ => first.push(441),
            }
            if !matches!(actor, 6 | 10) {
                first.push(442);
                next_title(&mut first, 443, 10, value(6056));
                if group {
                    next_title(&mut first, 459, 6, value(6059));
                    next_title(&mut first, 465, 6, value(6060));
                } else {
                    next_title(&mut first, 453, 3, value(6057));
                    next_title(&mut first, 456, 3, value(6058));
                }
            }
        }
        8 => match actor {
            0 => first.extend((if value(1010) != 0 { 471 } else { 472 })..=480),
            1..=4 => pool(&mut first, &[481, 489, 494, 499, 504], actor - 1),
            5 => match value(6061) {
                n @ 0..=3 => first.push(504 + n),
                // This row bypasses the normal exclusion check.
                _ => {
                    first.push(508);
                    repeat = true;
                }
            },
            6 => pool(&mut first, &[509, 516, 523], roll(2)),
            7 => {
                if roll(2) == 0 {
                    first.push(70);
                    first.extend(523..=528)
                } else {
                    first.extend(529..=534)
                }
            }
            9 => {
                first.push(432);
                first.extend(535..=540)
            }
            10 => first.extend(541..=542),
            _ => {}
        },
        9 if mode == 1 => {
            pool(&mut first, &[635, 641, 647, 653, 659, 665, 672], roll(6));
            let choice = roll(6);
            pool(&mut second, &[672, 678, 684, 690, 696, 703, 708], choice);
            if choice == 5 {
                if group {
                    second.push(710)
                } else {
                    second.extend([708, 709])
                }
            }
        }
        9 => match actor {
            0 => pool(&mut first, &[543, 548, 554], roll(2)),
            1..=5 => pool(&mut first, &[554, 563, 572, 579, 585, 591], actor - 1),
            6 => pool(&mut first, &[591, 597, 603, 608], roll(3)),
            7 => {
                if roll(2) == 0 {
                    first.push(523);
                    first.extend(608..=613)
                } else {
                    first.extend(614..=620)
                }
            }
            8 => {
                if roll(2) == 0 {
                    first.extend((if value(6037) == 3 { 621 } else { 622 })..=627)
                } else {
                    first.extend(628..=634)
                }
            }
            _ => {}
        },
        10 => {
            let side = value(6151);
            ensure!((0..=1).contains(&side), "invalid title side {side}");
            let turn = value(6167);
            repeat = true;
            match value(6174 + side as u16) {
                mood @ 0..=2 => first.push(711 + mood),
                mood @ 3..=4 => first.push(714 + 2 * (mood - 3) + i32::from(turn < 12)),
                5 => first.push(if turn < 2 {
                    720
                } else if turn < 12 {
                    719
                } else {
                    718
                }),
                _ => {}
            }
        }
        _ => unreachable!(),
    }
    let id = 8017 + actor as u16;
    let primary = draw(first, if repeat { 0 } else { value(id) }, &mut roll);
    let secondary = draw(second, value(id + 15), &mut roll);
    writes.extend([(id, primary), (id + 15, secondary)]);
    // 0x51AAF0 advances only the sequence actually selected.
    let counter = match primary {
        135..=137 => 6052,
        208..=210 => 6053,
        211..=213 => 6054,
        214..=215 => 6055,
        443..=452 => 6056,
        453..=455 => 6057,
        456..=458 => 6058,
        459..=464 => 6059,
        465..=470 => 6060,
        504..=508 => 6061,
        _ => return Ok(()),
    };
    writes.push((counter, value(counter) + 1));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pick(
        source: i32,
        actor: i32,
        mode: i32,
        vars: &[(u16, i32)],
        rolls: &[usize],
    ) -> Vec<(u16, i32)> {
        let mut out = vec![];
        let mut rolls = rolls.iter();
        award(
            source,
            actor,
            mode,
            |id| vars.iter().find(|&&(k, _)| k == id).map_or(0, |p| p.1),
            |limit| {
                let n = *rolls.next().unwrap();
                assert!(n < limit);
                n
            },
            &mut out,
        )
        .unwrap();
        assert_eq!(rolls.next(), None);
        out
    }
    #[test]
    fn two_part_titles_filter_each_previous_part_independently() {
        assert_eq!(
            pick(6, 1, 0, &[(8018, 306), (8033, 345)], &[0, 1, 0, 0]),
            [(8018, 307), (8033, 346)]
        );
        assert_eq!(
            pick(9, 12, 1, &[], &[5, 5, 6, 5]),
            [(8029, 671), (8044, 710)]
        );
        assert_eq!(
            pick(9, 13, 1, &[], &[5, 5, 6, 6]),
            [(8030, 671), (8045, 709)]
        );
    }
    #[test]
    fn only_a_selected_sequence_advances() {
        assert_eq!(
            pick(2, 7, 0, &[(6052, 1)], &[0, 3]),
            [(8024, 136), (8039, 0), (6052, 2)]
        );
        assert_eq!(
            pick(2, 7, 0, &[(6052, 1), (8024, 136)], &[0, 3]),
            [(8024, 144), (8039, 0)]
        );
        assert_eq!(
            pick(3, 3, 0, &[(6053, 3), (6054, 2)], &[3]),
            [(8020, 213), (8035, 0), (6054, 3)]
        );
        assert_eq!(
            pick(7, 2, 0, &[], &[3]),
            [(8019, 459), (8034, 0), (6059, 1)]
        );
        assert_eq!(
            pick(8, 5, 0, &[(6061, 4), (8022, 508)], &[0]),
            [(8022, 508), (8037, 0), (6061, 5)]
        );
        assert_eq!(
            pick(8, 5, 0, &[(6061, 0), (8022, 504)], &[]),
            [(8022, 0), (8037, 0)]
        );
    }
    #[test]
    fn flags_random_groups_and_unconditional_rows() {
        for (source, actor, mode, expected, rolls) in [
            (0, 7, 0, 41, &[0, 0][..]),
            (1, 0, 0, 110, &[3, 6]),
            (2, 6, 0, 130, &[0, 0]),
            (4, 4, 0, 248, &[1, 0]),
            (5, 5, 0, 305, &[1, 1]),
            (7, 6, 0, 437, &[4, 5]),
            (7, 9, 0, 431, &[5]),
            (8, 0, 0, 472, &[0]),
            (9, 8, 0, 622, &[0, 0]),
        ] {
            assert_eq!(pick(source, actor, mode, &[], rolls)[0].1, expected);
        }
        assert_eq!(pick(0, 7, 0, &[(1008, 1)], &[0, 0])[0].1, 40);
        assert_eq!(pick(9, 8, 0, &[(6037, 3)], &[0, 0])[0].1, 621);
        assert!(pick(11, 0, 0, &[], &[]).is_empty());
    }
}
