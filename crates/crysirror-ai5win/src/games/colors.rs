//! Where the colours of 同級生2 are in its program.
//!
//! The title keeps its tables of colours in the program itself. They are
//! found by a fingerprint of their red, green and blue parts, so none of them
//! is part of this engine.

use std::collections::HashMap;

/// The factor of the fingerprints.
const BASE: u64 = 0x9e37_79b9_7f4a_7c15;

/// The first colours of the interface.
pub const LOW: (usize, u64) = (16, 0x1122_262a_8511_0770);
/// Those of people.
pub const MIDDLE: (usize, u64) = (48, 0x038a_630d_cd58_6a8c);
/// A whole table.
pub const WHOLE: (usize, u64) = (256, 0xafe3_8ee5_4d04_13db);
/// The one with the petals.
pub const PETALS: (usize, u64) = (256, 0x1b30_8bc9_5940_ffcc);
/// The first colours of the endings.
pub const LOW_ENDING: (usize, u64) = (16, 0x69fa_d1c6_9a83_5350);
/// The town, by the time of the day.
pub const TOWN: (usize, [u64; 4]) = (
    172,
    [
        0xaf48_7ef3_7856_52cf,
        0x6c88_39b0_3688_8b58,
        0x7e85_0d31_ca03_0307,
        0xb318_81e6_7d8c_4d8f,
    ],
);
/// The endings, first in brown, then in colour.
pub const BROWN: (usize, [u64; 64]) = (
    220,
    [
        0xc35d_c634_d501_12bd,
        0x9c94_cc4b_99e8_aa8f,
        0x0d5d_3349_1cac_f686,
        0xa9b4_1c01_9e1c_12ed,
        0xef79_675d_28cb_4631,
        0x8ff4_f4cf_edeb_8b5c,
        0x062d_016f_dc05_2484,
        0xced3_288e_1025_81fd,
        0x108e_ee84_f7e1_8b62,
        0xb112_8c00_b38e_b7d0,
        0x5e52_f2b7_10c1_f8bf,
        0xa9b4_1c01_9e1c_12ed,
        0x5bda_167d_4198_3787,
        0xa1fc_0466_551f_f9b8,
        0xacd4_223b_76d3_b5a2,
        0xe1ab_ac74_8edf_5858,
        0x8673_275c_5fc8_9f8b,
        0x8c12_a1d6_3b7b_c804,
        0x6804_cd2d_39ff_bb13,
        0xbdfb_eb37_76ef_7d14,
        0xe100_1666_51e2_3841,
        0x5e09_776f_583e_d5ef,
        0x39bf_de9e_7270_fe22,
        0x75fe_b47e_3843_8dbd,
        0x6fb7_5a5b_fcbb_7007,
        0x8863_26ec_6f9d_40bb,
        0x0d47_a47e_e5b9_a2f6,
        0x83d7_a5d7_3a8f_5aa2,
        0x4d48_2224_50b7_5df0,
        0x3bc1_a6c4_eb5f_5fa8,
        0xd698_96dd_c7a5_675a,
        0xc42a_c3a8_76f8_d5f2,
        0xec1d_1389_d665_9ea1,
        0xc4b8_54f0_157c_1fed,
        0xb60c_a294_f7c0_14eb,
        0x17d7_8d76_343c_a39c,
        0x01b6_837f_d09f_3d99,
        0x50df_a0af_b77b_c1a0,
        0x709c_1976_3fd7_7785,
        0x6781_2f12_3351_2311,
        0x95fe_cb5c_2fa2_ae0b,
        0xc85a_a83a_8b06_506f,
        0xecba_c513_bd44_ac33,
        0x3209_6219_861e_87fe,
        0xae88_fb7f_9f34_b7db,
        0xf5a6_4b44_877e_f03d,
        0x43d0_f868_4fa8_600b,
        0xc09f_7637_07f5_3be9,
        0x4614_9ebb_6a6e_45c0,
        0x8ae1_957c_30e5_10e7,
        0x649b_a78c_a82e_e1e6,
        0x086d_93e6_5c61_32a9,
        0x69b9_1a4b_75e9_9cdd,
        0x3895_acb6_5865_e644,
        0x8b24_c97f_bc6d_0ff4,
        0x291d_f8d1_9f45_dec4,
        0xf429_cc92_3510_925d,
        0x908d_7629_8304_4f30,
        0x5a03_f81c_d787_fd05,
        0x5568_0bf6_56b0_29ca,
        0xb207_fd13_c5b4_54c8,
        0x7255_00a3_90b0_c4d7,
        0x338c_3d02_fcaa_0049,
        0x1d1d_622f_4a42_b455,
    ],
);
pub const BRIGHT: (usize, [u64; 64]) = (
    220,
    [
        0xcc5e_8794_432b_fdcb,
        0x8dbc_33a8_cf10_2e1d,
        0x0d42_987d_14e3_2fa2,
        0x1dcc_6fee_edd5_10c5,
        0xb6bb_636e_2de8_f93e,
        0x940a_34ae_d4b2_ee8a,
        0xb1d8_e639_0929_d5a9,
        0xad04_cf2f_beb7_d142,
        0xdfdd_2967_4205_a36d,
        0x8dbc_33a8_cf10_2e1d,
        0x0d42_987d_14e3_2fa2,
        0x1dcc_6fee_edd5_10c5,
        0xde8e_ad01_c207_fec7,
        0xbda7_1b35_7c60_abe5,
        0x4be9_164b_d58c_ecd3,
        0x8434_8193_18f9_7f4c,
        0xea52_f5f1_5aed_1b98,
        0x78a3_a321_0af5_2380,
        0x9f38_d6bb_fb37_7784,
        0xaf94_558f_3bf0_f61c,
        0xa7e4_29ce_077d_e7b1,
        0x5092_6e07_9d9b_c9af,
        0xcc2d_aeb8_e4ae_7c3e,
        0x0a78_1e9d_a7dd_e474,
        0xc107_50ca_3d73_4cc6,
        0xb38e_c1a0_7cc9_46d6,
        0xf0ce_267c_08c8_9913,
        0x23a8_6580_b7e7_b30c,
        0xc8f9_da0e_454f_3493,
        0x4315_f04c_6683_beca,
        0x94fc_847b_38b6_d72f,
        0xe8f1_ffd7_2b20_2d21,
        0x05de_247c_8758_a83b,
        0x03f4_bf94_1006_ab13,
        0xf337_b037_1c7b_7ae6,
        0x4a47_ec0b_4d30_0f9e,
        0x1bab_6ae0_a2a2_0f59,
        0xed25_c8ef_bdc3_5636,
        0x2bb0_e5bc_9dcb_9801,
        0x111f_e5f1_58ed_ec93,
        0x6c9f_4ae8_ea3c_b8e1,
        0xcae1_fe9a_99e3_012a,
        0xe270_acb9_c1ab_a1db,
        0x029d_8f74_3ad4_1978,
        0xc405_023d_ef90_b883,
        0x0009_9cf4_40c1_d493,
        0xf96e_2747_b156_6de4,
        0x0c5b_eb11_12d3_85c3,
        0x316b_58a8_13b2_1690,
        0x650e_251f_c401_b885,
        0x5c48_95ae_d892_3321,
        0xbb91_123d_9450_0578,
        0x5f82_a210_8693_7ea7,
        0x3b6c_85ae_6468_6009,
        0xcc94_d569_22ec_07c1,
        0x92b6_a8d3_9163_15dd,
        0xa201_9221_1b57_a6ec,
        0xfeed_6196_3c05_9858,
        0xecc7_155e_6d8f_4a56,
        0xde7c_6872_93cf_b63c,
        0x454e_4689_3692_b121,
        0x82d6_b8d3_561e_5268,
        0x2e49_681c_b747_0014,
        0x1398_b910_2ef4_f975,
    ],
);

/// Read all tables that the program holds, by their fingerprints. Colours may
/// have three or four bytes, with red or blue in front.
pub fn find(program: &[u8]) -> HashMap<u64, Vec<[u8; 3]>> {
    let one = [LOW, MIDDLE, WHOLE, PETALS, LOW_ENDING];
    let mut wanted: Vec<(usize, Vec<u64>)> = one.map(|(n, f)| (n, vec![f])).into();
    wanted.push((TOWN.0, TOWN.1.to_vec()));
    wanted.push((BROWN.0, [BROWN.1, BRIGHT.1].concat()));
    let mut found = HashMap::new();
    for (stride, blue_first) in [(4, true), (4, false), (3, true), (3, false)] {
        for first in 0..stride {
            let colors: Vec<[u8; 3]> = program[first.min(program.len())..]
                .chunks_exact(stride)
                .map(|c| {
                    if blue_first {
                        [c[2], c[1], c[0]]
                    } else {
                        [c[0], c[1], c[2]]
                    }
                })
                .collect();
            for (n, prints) in &wanted {
                scan(&colors, *n, prints, &mut found);
            }
        }
    }
    found
}
fn scan(colors: &[[u8; 3]], n: usize, prints: &[u64], found: &mut HashMap<u64, Vec<[u8; 3]>>) {
    let value = |[r, g, b]: [u8; 3]| u64::from(r) << 16 | u64::from(g) << 8 | u64::from(b);
    let highest = (0..n).fold(1u64, |a, _| a.wrapping_mul(BASE));
    let mut sum = 0u64;
    for (i, &c) in colors.iter().enumerate() {
        sum = sum.wrapping_mul(BASE).wrapping_add(value(c));
        if i >= n {
            sum = sum.wrapping_sub(value(colors[i - n]).wrapping_mul(highest));
        }
        if i + 1 >= n && prints.contains(&sum) {
            found
                .entry(sum)
                .or_insert_with(|| colors[i + 1 - n..=i].to_vec());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_is_found_at_any_place() {
        let colors: Vec<[u8; 3]> = (0..40u8)
            .map(|i| [i.wrapping_mul(7), 200 - i, i ^ 0x55])
            .collect();
        let sum = |[r, g, b]: [u8; 3]| u64::from(r) << 16 | u64::from(g) << 8 | u64::from(b);
        let print = colors[9..25]
            .iter()
            .fold(0u64, |a, &c| a.wrapping_mul(BASE).wrapping_add(sum(c)));
        let mut found = HashMap::new();
        scan(&colors, 16, &[print], &mut found);
        assert_eq!(found[&print], colors[9..25]);
        assert!(find(&[0; 5000]).is_empty());
    }
}
