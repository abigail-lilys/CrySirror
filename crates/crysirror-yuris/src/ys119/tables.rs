// SPDX-License-Identifier: MPL-2.0
//! The CG gallery tables of `sydxmm.exe` 1.04 (mode 13): per page (7) and
//! slot (12) the `@01016` ids of its pictures (`dword_47B640`, a count and
//! up to six ids), the slot thumbnails under `cg\\ev_s` (64-byte names at
//! 0x480080), the pictures under `cg\\ev` in table order (at 0x47bf80) and each
//! page's first picture (`dword_481D30`). Only file stems are kept.

pub(super) const PAGE_BASE: [usize; 7] = [0, 26, 55, 78, 104, 131, 162];

pub(super) const SLOTS: [[&[u32]; 12]; 7] = [
    [&[101], &[102], &[103, 106, 108], &[109, 110], &[111, 112, 113, 114], &[115, 116, 117], &[118], &[119, 120], &[121, 122, 123], &[127, 128], &[130, 131, 132], &[133]],
    [&[134], &[135], &[201], &[202], &[203], &[204, 205, 206, 207], &[208, 209, 210, 211, 212], &[213, 214, 215], &[216, 217, 218], &[219, 220], &[221, 222, 223], &[224, 225, 226, 227]],
    [&[228, 229], &[230], &[231], &[232], &[301, 302, 303], &[304], &[305], &[306, 307, 308], &[309, 310, 311, 312], &[313], &[314, 315, 316], &[317, 318]],
    [&[319, 320, 321], &[322, 323, 324], &[325, 326], &[327], &[328], &[329, 330], &[401], &[402], &[403], &[404, 405, 406, 407, 408], &[409, 410, 411], &[412, 413, 414]],
    [&[415, 416], &[417, 418], &[419, 420, 421], &[422, 423, 424], &[425, 426, 427], &[428], &[429], &[430, 431], &[501, 502], &[503], &[504, 505, 506, 507], &[508, 509, 510]],
    [&[511, 512, 513], &[514, 515, 516, 517, 518, 519], &[520], &[521, 522, 523, 524], &[525, 526, 527], &[528, 529, 530], &[531], &[532], &[533], &[601], &[602, 603, 604, 605], &[606, 607, 608]],
    [&[609, 610, 611], &[612, 613], &[614, 615], &[617, 618, 619], &[620, 621, 622], &[623, 624, 625], &[626], &[627], &[628, 629], &[701, 702], &[703, 704, 705], &[706, 707]],
];

pub(super) const THUMBS: [&str; 84] = [
    "nanami_ev1", "nanami_ev2", "nanami_ev3a", "nanami_lh1a", "nanami_lh2a", "nanami_sh1b",
    "nanami_sh2", "nanami_sh3a", "nanami_fh1a", "nanami_fh2b1", "nanami_fh3a", "nanami_k1",
    "nanami_k2", "nanami_ed", "neko_ev1", "neko_ev2", "neko_ev3", "neko_lh1a",
    "neko_lh2a", "neko_sh1a", "neko_sh2a", "neko_sh3a", "neko_fh1a", "neko_fh2a",
    "neko_fh3a", "neko_k1", "neko_k2", "neko_ed", "kaya_ev1a", "kaya_ev2",
    "kaya_ev3", "kaya_lh1a", "kaya_lh2a", "kaya_sh1", "kaya_sh2a", "kaya_sh3a",
    "kaya_fh1a", "kaya_fh2a", "kaya_fh3a", "kaya_k1", "kaya_k2", "kaya_eda",
    "yoshino_ev1", "yoshino_ev2", "yoshino_ev3", "yoshino_lh1", "yoshino_lh2a", "yoshino_sh1a",
    "yoshino_sh2a", "yoshino_sh3a", "yoshino_fh1a", "yoshino_fh2a", "yoshino_fh3a", "yoshino_k1",
    "yoshino_k2", "yoshino_eda", "miki_ev1a", "miki_ev2", "miki_lh1a", "miki_lh2a",
    "miki_sh1a", "miki_sh2a1", "miki_sh3", "miki_fh1a", "miki_fh2a", "miki_fh3a",
    "miki_k1", "miki_k2", "miki_ed", "iku_ev1", "iku_lh1a", "iku_lh2a",
    "iku_sh1a", "iku_sh2a", "iku_sh3a", "iku_fh1a", "iku_fh2a", "iku_fh3a",
    "iku_k1", "iku_k2", "iku_eda", "yori_ev1a", "yori_sh1a", "yori_sh2a",
];

pub(super) const PICTURES: [&str; 189] = [
    "nanami_ev1", "nanami_ev2", "nanami_ev3a", "nanami_ev3d", "nanami_ev3f", "nanami_lh1a",
    "nanami_lh1b", "nanami_lh2a", "nanami_lh2b", "nanami_lh2c", "nanami_lh2d", "nanami_sh1a",
    "nanami_sh1b", "nanami_sh1c", "nanami_sh2", "nanami_sh3a", "nanami_sh3b", "nanami_fh1a",
    "nanami_fh1b", "nanami_fh1c", "nanami_fh2b1", "nanami_fh2b2", "nanami_fh3a", "nanami_fh3b",
    "nanami_fh3c", "nanami_k1", "nanami_k2", "nanami_ed", "neko_ev1", "neko_ev2",
    "neko_ev3", "neko_lh1a", "neko_lh1b", "neko_lh1c", "neko_lh1d", "neko_lh2a",
    "neko_lh2b", "neko_lh2c", "neko_lh2d", "neko_lh2e", "neko_sh1a", "neko_sh1b",
    "neko_sh1c", "neko_sh2a", "neko_sh2b", "neko_sh2c", "neko_sh3a", "neko_sh3b",
    "neko_fh1a", "neko_fh1b", "neko_fh1c", "neko_fh2a", "neko_fh2b", "neko_fh2c",
    "neko_fh2d", "neko_fh3a", "neko_fh3b", "neko_k1", "neko_k2", "neko_ed",
    "kaya_ev1a", "kaya_ev1b", "kaya_ev1c", "kaya_ev2", "kaya_ev3", "kaya_lh1a",
    "kaya_lh1b", "kaya_lh1c", "kaya_lh2a", "kaya_lh2b", "kaya_lh2c", "kaya_lh2d",
    "kaya_sh1", "kaya_sh2a", "kaya_sh2b", "kaya_sh2c", "kaya_sh3a", "kaya_sh3b",
    "kaya_fh1a", "kaya_fh1b", "kaya_fh1c", "kaya_fh2a", "kaya_fh2b", "kaya_fh2c",
    "kaya_fh3a", "kaya_fh3b", "kaya_k1", "kaya_k2", "kaya_eda", "kaya_edb",
    "yoshino_ev1", "yoshino_ev2", "yoshino_ev3", "yoshino_lh1", "yoshino_lh1a", "yoshino_lh1b",
    "yoshino_lh1c", "yoshino_lh1d", "yoshino_lh2a", "yoshino_lh2b", "yoshino_lh2c", "yoshino_sh1a",
    "yoshino_sh1b", "yoshino_sh1c", "yoshino_sh2a", "yoshino_sh2b", "yoshino_sh3a", "yoshino_sh3b",
    "yoshino_fh1a", "yoshino_fh1b", "yoshino_fh1c", "yoshino_fh2a", "yoshino_fh2b", "yoshino_fh2c",
    "yoshino_fh3a", "yoshino_fh3b", "yoshino_fh3c", "yoshino_k1", "yoshino_k2", "yoshino_eda",
    "yoshino_edb", "miki_ev1a", "miki_ev1b", "miki_ev2", "miki_lh1a", "miki_lh1b",
    "miki_lh1c", "miki_lh1d", "miki_lh2a", "miki_lh2b", "miki_lh2c", "miki_sh1a",
    "miki_sh1b", "miki_sh1c", "miki_sh2a1", "miki_sh2a2", "miki_sh2a3", "miki_sh2b1",
    "miki_sh2b2", "miki_sh2b3", "miki_sh3", "miki_fh1a", "miki_fh1b", "miki_fh1c",
    "miki_fh1d", "miki_fh2a", "miki_fh2b", "miki_fh2c", "miki_fh3a", "miki_fh3b",
    "miki_fh3c", "miki_k1", "miki_k2", "miki_ed", "iku_ev1", "iku_lh1a",
    "iku_lh1b", "iku_lh1c", "iku_lh1d", "iku_lh2a", "iku_lh2b", "iku_lh2c",
    "iku_sh1a", "iku_sh1b", "iku_sh1c", "iku_sh2a", "iku_sh2b", "iku_sh3a",
    "iku_sh3b", "iku_fh1a", "iku_fh1b", "iku_fh1c", "iku_fh2a", "iku_fh2b",
    "iku_fh2c", "iku_fh3a", "iku_fh3b", "iku_fh3c", "iku_k1", "iku_k2",
    "iku_eda", "iku_edb", "yori_ev1a", "yori_ev1b", "yori_sh1a", "yori_sh1b",
    "yori_sh1c", "yori_sh2a", "yori_sh2b",
];
