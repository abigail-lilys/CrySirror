// SPDX-License-Identifier: MPL-2.0
//! *Ever17*'s group 10 routines (handler table `0x44ccb0`), which run when the machine
//! starts with the program's own first script ([`Machine::program`]).
//!
//! Each routine follows its handler: it reads its operands, changes variables, thread
//! fields, flags and surfaces, and asks for sound. The program stops a thread for the
//! tick with `dword_7b0344`; a handler that also puts the position back runs again the
//! next tick, which is how the program waits for what `system.scr`'s threads do with
//! the variables. Here the first is `Ok(Some(Stop::Delay(1)))` and the second
//! [`Machine::again`]. Routines that need a part of the program that is not ported yet
//! fail and name it.

mod menus;
use super::{Args, Machine, Memory, Position, Scripts, Stop, Thread};
use crate::{
    code::Arg,
    machine::Event,
    profile::System,
    surface::{Cells, Surface, SurfaceOp, field},
};
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;

/// `0x43c198`: the surfaces of the eight character pictures (two per slot).
const CHARACTER_SURFACES: [i32; 8] = [2, 6, 10, 4, 8, 12, 14, 16];
/// `0x44c7e4` with `0x44c800`: sounds that repeat, with the start and end of their loop.
const LOOPING_SOUNDS: [(&str, [i32; 2]); 6] = [
    ("se02_11L", [0, 147_200]),
    ("se09_00L", [21_449, 402_855]),
    ("se09_01L", [36_864, 589_824]),
    ("se09_02L", [4_098, 194_820]),
    ("se09_03L", [0, 276_480]),
    ("se09_04L", [0, 826_384]),
];
/// `0x44c830`, `0x44c83c`, `0x44c920`, `0x44c928`, `0x44c95c`: backgrounds whose
/// characters get tints 1 to 5 (variable 538).
const TINTED_BACKGROUNDS: [&[&str]; 5] = [
    &["BG38A1", "BG39A1"],
    &[
        "BG02A2", "BG03A2", "BG04A2", "BG04B2", "BG05A1", "BG05A3", "BG07A2", "BG07B2", "BG08A2",
        "BG09A2", "BG10A2", "BG11A2", "BG12A2", "BG07A2", "BG07B2", "BG15B2", "BG16A3", "BG17A2",
        "BG18B2", "BG21A2", "BG21B2", "BG22A2", "BG22A4", "BG22A6", "BG22B2", "BG23A2", "BG23A4",
        "BG23B2", "BG24A3", "BG25A2", "BG25A4", "BG25B2", "BG25B4", "BG26A2L", "BG26A2R",
        "BG26A4L", "BG26A4R", "BG26B2L", "BG26B2R", "BG26B4L", "BG26B4R", "BG27A2", "BG27A4",
        "BG28A2L", "BG28A2R", "BG28A4L", "BG28A4R", "BG29A2", "BG30B2", "BG31A2", "BG34A2",
        "BG35A2", "BG36A2", "BG38A3", "BG39A3", "BG40B1",
    ],
    &["BG01A2"],
    &[
        "BG05A2", "BG14A2", "BG14A3", "BG16A2", "BG19B2", "BG20B2", "BG33A5", "BG33A6", "BG33A7",
        "BG33A8", "BG37A1", "BG40B2",
    ],
    &[
        "BG27A1", "BG27A3", "BG28A1L", "BG28A1R", "BG28A3L", "BG28A3R",
    ],
];
/// `0x402c80`: the colours `0x42ce40` lays over a character picture for tints 1 to 5.
const TINTS: [u32; 5] = [
    0xa0aa_6644,
    0xa022_4499,
    0xa044_88ff,
    0xa022_2222,
    0xa0aa_0000,
];
/// `0x44ca28`: the cells of `tm_num.cps`.
const CLOCK_CELLS: [[i32; 4]; 14] = [
    [0, 0, 16, 32],
    [16, 0, 16, 32],
    [32, 0, 16, 32],
    [48, 0, 16, 32],
    [64, 0, 16, 32],
    [80, 0, 16, 32],
    [96, 0, 16, 32],
    [112, 0, 16, 32],
    [128, 0, 16, 32],
    [144, 0, 16, 32],
    [160, 0, 16, 32],
    [177, 0, 33, 32],
    [212, 0, 33, 32],
    [367, 0, 15, 48],
];
/// `0x44cb08`: left, top, right, bottom of where the title's particles start, five for
/// kind 0 and four for kind 1.
const PARTICLE_AREAS: [[i32; 4]; 9] = [
    [435, 83, 564, 358],
    [664, 0, 799, 254],
    [490, 0, 636, 498],
    [360, 234, 484, 599],
    [186, 295, 356, 564],
    [151, 20, 361, 88],
    [96, 77, 438, 347],
    [436, 282, 510, 350],
    [115, 348, 587, 599],
];
/// `0x44cb90`: where the sparks of `10-23 10` sit, by the owner's variable 85.
const SPARKS: [[i32; 2]; 24] = [
    [587, 599],
    [50, 9],
    [73, 49],
    [21, 149],
    [200, 69],
    [183, 105],
    [214, 295],
    [173, 342],
    [233, 330],
    [185, 438],
    [332, 114],
    [442, 99],
    [416, 247],
    [331, 287],
    [350, 413],
    [587, 46],
    [652, 11],
    [765, 37],
    [579, 112],
    [543, 182],
    [783, 190],
    [726, 302],
    [645, 464],
    [539, 491],
];
/// `0x44cc54`: the same for `10-23 11`.
const SECOND_SPARKS: [[i32; 2]; 11] = [
    [550, 0],
    [99, 47],
    [105, 166],
    [33, 296],
    [299, 64],
    [346, 59],
    [656, 179],
    [727, 306],
    [572, 394],
    [413, 50],
    [662, 36],
];
/// `0x44cf00`: the cells of `light.cps`.
const LIGHT_CELLS: [[i32; 4]; 4] = [
    [0, 0, 350, 350],
    [350, 0, 250, 250],
    [600, 0, 150, 150],
    [750, 0, 50, 50],
];
/// `0x44cf40`: the cells of `thunder.cps`.
const THUNDER_CELLS: [[i32; 4]; 4] = [
    [0, 0, 800, 280],
    [0, 280, 800, 280],
    [0, 560, 400, 120],
    [0, 680, 570, 130],
];
/// `0x44cf80`: the cells of `snow.cps`.
const SNOW_CELLS: [[i32; 4]; 36] = [
    [0, 0, 32, 32],
    [32, 0, 32, 32],
    [64, 0, 32, 32],
    [0, 32, 32, 32],
    [32, 32, 32, 32],
    [64, 32, 32, 32],
    [0, 64, 32, 32],
    [32, 64, 32, 32],
    [64, 64, 32, 32],
    [0, 96, 32, 32],
    [32, 96, 32, 32],
    [64, 96, 32, 32],
    [96, 0, 24, 24],
    [120, 0, 24, 24],
    [144, 0, 24, 24],
    [96, 24, 24, 24],
    [120, 24, 24, 24],
    [144, 24, 24, 24],
    [96, 48, 24, 24],
    [120, 48, 24, 24],
    [144, 48, 24, 24],
    [96, 72, 24, 24],
    [120, 72, 24, 24],
    [144, 72, 24, 24],
    [168, 0, 16, 16],
    [184, 0, 16, 16],
    [200, 0, 16, 16],
    [168, 16, 16, 16],
    [184, 16, 16, 16],
    [200, 16, 16, 16],
    [168, 32, 16, 16],
    [184, 32, 16, 16],
    [200, 32, 16, 16],
    [168, 48, 16, 16],
    [184, 48, 16, 16],
    [200, 48, 16, 16],
];
/// `0x44d1c0`: the cells of `watage.cps`.
const FLUFF_CELLS: [[i32; 4]; 3] = [[0, 0, 200, 200], [200, 0, 150, 150], [200, 150, 100, 100]];
/// `0x44d1f0`: the cells of `star.cps`.
const STAR_CELLS: [[i32; 4]; 9] = [
    [0, 0, 150, 150],
    [150, 0, 150, 150],
    [300, 0, 150, 150],
    [450, 0, 150, 150],
    [600, 0, 50, 50],
    [600, 50, 50, 50],
    [600, 100, 50, 50],
    [0, 0, 800, 40],
    [0, 40, 800, 40],
];
/// `0x43cf00`: the pictures whose seen bits start at variable 552.
const PICTURES: [&str; 239] = [
    "EV_YU01A", "EV_YU01B", "EV_YU02A", "EV_YU02B", "EV_YU02C", "EV_YU03A", "EV_YU03B", "EV_YU03C",
    "EV_YU04A", "EV_YU05A", "EV_YU05B", "EV_YU06A", "EV_YU07A", "EV_YU07B", "EV_YU07C", "EV_YU08A",
    "EV_YU08B", "EV_YU08C", "EV_YU08D", "EV_YU09A", "EV_YU10A", "EV_YU10B", "EV_YU10C", "EV_YU11A",
    "EV_YU12A", "EV_YU12B", "EV_YU13A", "EV_YU14A", "EV_YU14B", "EV_TU01A", "EV_TU01B", "EV_TU01C",
    "EV_TU02A", "EV_TU02B", "EV_TU03A", "EV_TU04A", "EV_TU04B", "EV_TU05A", "EV_TU05B", "EV_TU05C",
    "EV_TU06A", "EV_TU06B", "EV_TU07A", "EV_TU07B", "EV_TU07C", "EV_TU08A", "EV_TU08B", "EV_TU08C",
    "EV_TU09A", "EV_TU10A", "EV_TU10B", "EV_TU10C", "EV_TU10D", "EV_TU10E", "EV_TU11A", "EV_TU11B",
    "EV_TU11C", "EV_TU11D", "EV_TU11E", "EV_TU12A", "EV_TU13A", "EV_TU13B", "EV_TU13C", "EV_TU14A",
    "EV_TU14B", "EV_TU14C", "EV_TU14D", "EV_TU14E", "EV_TU15A", "EV_TU15B", "EV_TU15C", "EV_TU16A",
    "EV_TU16B", "EV_TU17A", "EV_SO01A", "EV_SO01B", "EV_SO01C", "EV_SO02A", "EV_SO02B", "EV_SO02C",
    "EV_SO03A", "EV_SO04A", "EV_SO04B", "EV_SO04C", "EV_SO05A", "EV_SO05B", "EV_SO06A", "EV_SO06B",
    "EV_SO06C", "EV_SO07A", "EV_SO07B", "EV_SO07C", "EV_SO08A", "EV_SO08B", "EV_SO08C", "EV_SO09A",
    "EV_SO09B", "EV_SO09C", "EV_SO09D", "EV_SO09E", "EV_SO09F", "EV_SO09G", "EV_SO09H", "EV_SO09I",
    "EV_SO09J", "EV_SO09K", "EV_SO10A", "EV_SO10B", "EV_SO10C", "EV_SO11A", "EV_SO11B", "EV_SO11C",
    "EV_SO11D", "EV_SO12A", "EV_SO12B", "EV_SO12C", "EV_SO13A", "EV_SO13B", "EV_SO14A", "EV_SO14B",
    "EV_SO14C", "EV_SO14D", "EV_SA01A", "EV_SA01B", "EV_SA01C", "EV_SA02A", "EV_SA03A", "EV_SA03B",
    "EV_SA04A", "EV_SA05A", "EV_SA06A", "EV_SA06B", "EV_SA06C", "EV_SA07A", "EV_SA08A", "EV_SA09A",
    "EV_SA09B", "EV_SA10A", "EV_SA11A", "EV_SA11B", "EV_SA12A", "EV_SA12B", "EV_SA12C", "EV_SA13A",
    "EV_SA13B", "EV_SA13C", "EV_SA13D", "EV_SA14A", "EV_SA14B", "EV_SA14C", "EV_SA15A", "EV_CO01A",
    "EV_CO01B", "EV_CO01C", "EV_CO02A", "EV_CO03A", "EV_CO03B", "EV_CO03C", "EV_CO03D", "EV_CO04A",
    "EV_CO05A", "EV_CO06A", "EV_CO07A", "EV_CO07B", "EV_CO08A", "EV_CO08B", "EV_CO09A", "EV_CO09B",
    "EV_CO09C", "EV_CO10A", "EV_CO10B", "EV_CO10C", "EV_CO11A", "EV_CO11B", "EV_CO12A", "EV_CO13A",
    "EV_CO13B", "EV_CO13C", "EV_CO13D", "EV_CO14A", "EV_CO15A", "EV_CO15B", "EV_CO15C", "EV_CO15D",
    "EV_CO15E", "EV_CO15F", "EV_CO15G", "EV_ET01A", "EV_ET01B", "EV_ET01C", "EV_ET02A", "EV_ET02B",
    "EV_ET02C", "EV_ET03A", "EV_ET03B", "POST01", "POST02", "POST03", "POST04", "POST05", "POST06",
    "POST07", "POST08", "POST09", "POST10", "POST11", "POST12", "POST13", "POST14", "POST15",
    "POST16", "POST17", "EV_CO16A", "EV_CO17A", "EV_CO17B", "EV_CO18A", "EV_CO19A", "EV_CO19B",
    "EV_CO19C", "EV_CO19D", "EV_CO20A", "EV_CO21A", "EV_CO21B", "EV_ET04A", "EV_ET05A", "EV_ET05B",
    "EV_ET05C", "EV_ET05D", "EV_SA16A", "EV_SA16B", "EV_SO15A", "EV_SO15B", "EV_TU18A", "EV_YU15A",
    "EV_YU15B", "EV_YU16A", "EV_YU17A", "EV_YU17B", "EV_YU18A",
];

/// Variables that the routines share with `system.scr`.
mod var {
    pub const RESULT: usize = 0;
    pub const SKIP: usize = 2;
    pub const AUTO: usize = 3;
    /// The surface of the background that `10-44` brought back.
    pub const RESTORED: usize = 12;
    pub const BOX_SHOWN: usize = 15;
    pub const BOX_CHANGING: usize = 16;
    pub const CHANGING: usize = 17;
    pub const LOOK: usize = 18;
    pub const TIME: usize = 19;
    /// The handle of the background's thread.
    pub const BACKGROUND_THREAD: usize = 20;
    pub const FAST: usize = 23;
    pub const SPEAKER_SHOWN: usize = 34;
    pub const CALENDAR: usize = 35;
    pub const CLOCK_SHOWN: usize = 36;
    pub const BACKGROUND_KEEPS: usize = 76;
    pub const SCROLLING: usize = 83;
    pub const MOVIE_SHOWN: usize = 84;
    /// `0x41d170` copies the program's `dword_459be8` here.
    pub const MODE: usize = 87;
    /// The handles of the text box's three threads.
    pub const BOX_THREADS: usize = 101;
    /// The handles of the title menu's buttons; 139 + n is button n.
    pub const MENU_THREADS: usize = 140;
    /// The picture codes of the four slots, then those before the last change.
    pub const PICTURES: usize = 159;
    pub const PREVIOUS_PICTURES: usize = 163;
    pub const PICTURE_CODE: usize = 167;
    pub const SPEAKER_PICTURE: usize = 168;
    pub const FLASH: usize = 171;
    pub const SETTINGS: usize = 300;
    pub const BOX_ALPHA: usize = 303;
    pub const MUSIC_SETTING: usize = 374;
    pub const SOUND_SETTING: usize = 375;
    pub const MUSIC_VOLUME: usize = 377;
    pub const SOUND_VOLUME: usize = 378;
    pub const VOICE_VOLUME: usize = 379;
    pub const BACKGROUND_KIND: usize = 501;
    pub const SCROLL_EDGES: usize = 502;
    /// x and y of slots 1, 2 and 4.
    pub const POSITIONS: usize = 503;
    pub const CHANGED_SLOTS: usize = 509;
    pub const CHARACTER_LOOK: usize = 510;
    pub const CHARACTERS_CHANGING: usize = 511;
    /// States of the four slots: 1 or 3 shown, 2 going, 4 kept.
    pub const SLOT_STATES: usize = 512;
    /// x and y of slots 1, 2 and 4 before the last change.
    pub const PREVIOUS_POSITIONS: usize = 516;
    pub const BRIGHTNESS: usize = 522;
    pub const SPEAKER: usize = 531;
    pub const SCENE: usize = 536;
    pub const TINT: usize = 538;
    pub const ORDER: usize = 542;
    pub const PARAMETERS: usize = 547;
    /// Bits of the pictures in [`super::PICTURES`] that were shown.
    pub const SEEN: usize = 552;
    pub const LAYERS: usize = 560;
    /// The rectangle of the background picture that is shown.
    pub const VIEW: usize = 564;
    pub const MESSAGE_COLOR: usize = 590;
    pub const FLASH_WHITE: usize = 593;
    pub const CLOCK: usize = 1204;
    pub const SCENE_NAME: usize = 1274;
}

/// One of the four character slots (1, 2, 4 and 8 in scripts).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Figure {
    /// `dword_459010`, `dword_459bd0`, `dword_45a2f0`, `dword_456230`.
    pub name: String,
    /// `dword_455ebc` to `dword_455ec8`.
    pub shown: bool,
    /// Indices in [`CHARACTER_SURFACES`] (`dword_4560dc` and `dword_4560e0` for the
    /// first slot). A change swaps them and loads into the second, so the first keeps
    /// the picture that goes until `10-0e` frees it.
    pub pair: [usize; 2],
    /// `byte_459a80` and the like: what `10-28` shows.
    pub queued: String,
}

impl Figure {
    fn new(pair: [usize; 2]) -> Self {
        Self {
            name: String::new(),
            shown: false,
            pair,
            queued: String::new(),
        }
    }
}

/// The program's own state that the routines keep outside the variables.

/// What `0x40e970` keeps between frames; not part of saves.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Keys {
    /// `dword_456630`: buttons pressed now or repeating, every fifth frame after four.
    pub repeat: u32,
    /// `dword_459d04`, `dword_45a304`, `dword_45a308`: what repeats and its counters.
    repeating: u32,
    first: u32,
    next: u32,
    /// `Text+88`: where the mouse last was.
    mouse: Option<[i32; 2]>,
    /// `dword_45a1cc`: holding the skip button does not skip.
    no_hold_skip: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Program {
    pub review: Option<usize>,
    pub extra: Vec<String>,
    pub credits: Vec<(String, bool)>,
    pub credit_start: u64,
    pub credit_fade: i32,
    pub credit_threads: BTreeMap<i32, i32>,
    pub option_row: i32,
    pub confirmation: i32,
    pub load_menu: bool,
    pub menu_index: i32,
    pub album_threads: Vec<i32>,
    pub prompt_lines: usize,
    save_slot: usize,
    review_row: i32,
    /// `dword_459d28`, `dword_459d2c`: the surfaces of the background and the one
    /// before it.
    pub backgrounds: [i32; 2],
    /// `dword_459e50`: the background's picture.
    pub background: String,
    /// `byte_459020`: the file the last change loaded.
    pub background_file: String,
    /// `byte_4593b0`: what `10-44` brings back.
    pub queued_background: String,
    /// `dword_45a0a4`
    pub attributes: u32,
    /// `dword_456554`, `dword_4565c0`: look and time of the last change.
    pub change: [i32; 2],
    /// `Text+200`: ticks that a change still waits after it closed the text box.
    pub settle: i32,
    /// `Text+196`
    pub box_step: i32,
    /// `Text+192`: the first call of a change asked for it, the next one goes on.
    pub asked: bool,
    pub figures: [Figure; 4],
    /// `dword_45620c`: the music track, 255 none.
    pub music: i32,
    /// `dword_459a08`: 2 while music plays.
    pub music_state: i32,
    /// `Text+564`: ticks left of the music fade.
    pub music_fade: i32,
    /// `dword_459a04`: the repeating sound in [`LOOPING_SOUNDS`], 255 none.
    pub sound: i32,
    /// `dword_7b044c`, `dword_7c7fa8`: ticks left of the sound and voice fades.
    pub sound_fade: i32,
    pub voice_fade: i32,
    /// `dword_459d24`: voices are off.
    pub voices_off: bool,
    /// `byte_7b03c0`: the movie that `10-39` opened.
    pub movie: Option<String>,
    /// `dword_456380`: text colours that `10-31` sets.
    pub text_colors: BTreeMap<i32, i32>,
    /// `dword_7b0348`: the step of `10-41`.
    pub zoom: i32,
    /// `dword_7b0360` on: which title menu buttons can be chosen.
    pub menu: [bool; 6],
    /// `dword_7b0380`: where the pointer was when the menu last looked.
    pub pointer_seen: [i32; 2],
    /// `dword_7b0378`, `dword_7b034c`: the movie screens' data blocks.
    pub movie_data: [i32; 2],
    /// `dword_7b03a0`: the first option number of the open choice.
    pub first_option: i32,
    /// `dword_45e180`: the threads that screen 202 draws through.
    pub screen_threads: BTreeMap<i32, i32>,
}

impl Default for Program {
    fn default() -> Self {
        Self {
            review: None,
            extra: Vec::new(),
            credits: Vec::new(),
            credit_start: 0,
            credit_fade: 0,
            credit_threads: BTreeMap::new(),
            option_row: 1,
            confirmation: 0,
            load_menu: false,
            menu_index: 0,
            album_threads: Vec::new(),
            prompt_lines: 0,
            save_slot: 0,
            review_row: 0,
            // `0x4281b0`
            backgrounds: [0, 1],
            background: String::new(),
            background_file: String::new(),
            queued_background: String::new(),
            attributes: 0,
            change: [0; 2],
            settle: 0,
            box_step: 0,
            asked: false,
            figures: [
                Figure::new([3, 0]),
                Figure::new([4, 1]),
                Figure::new([5, 2]),
                Figure::new([7, 6]),
            ],
            music: 255,
            music_state: 0,
            music_fade: 0,
            sound: 255,
            sound_fade: 0,
            voice_fade: 0,
            voices_off: false,
            movie: None,
            text_colors: BTreeMap::new(),
            zoom: 0,
            menu: [false; 6],
            pointer_seen: [0; 2],
            movie_data: [0; 2],
            first_option: 0,
            screen_threads: BTreeMap::new(),
        }
    }
}

/// `0x402bf0`: the picture code of a character's file, from its first two letters.
fn picture_code(name: &str) -> i32 {
    let bytes = name.as_bytes();
    let first = i32::from(bytes.first().copied().unwrap_or(0));
    let second = i32::from(bytes.get(1).copied().unwrap_or(0));
    let base = if (0x41..=0x5a).contains(&first) {
        130
    } else {
        194
    };
    (first + second - base) << 16
}

/// What `0x41e170` and the other background changes put in variable 538.
fn tint_of(background: &str) -> i32 {
    TINTED_BACKGROUNDS
        .iter()
        .position(|list| {
            list.iter()
                .any(|name| name.eq_ignore_ascii_case(background))
        })
        .map_or(0, |at| at as i32 + 1)
}

/// The volume formula of `0x405460` calls: `100 · volume · setting / 10000`.
fn level(volume: i32, setting: i32) -> i32 {
    (100 * i64::from(volume) * i64::from(setting) / 10_000) as i32
}

/// Slots 1, 2, 4 and 8 by their index.
fn slot_index(slot: i32) -> Option<usize> {
    match slot {
        1 => Some(0),
        2 => Some(1),
        4 => Some(2),
        8 => Some(3),
        _ => None,
    }
}

impl Machine {
    pub(super) fn var(&self, at: usize) -> i32 {
        self.state.memory[at]
    }

    pub(super) fn set_var(&mut self, at: usize, value: i32) {
        self.state.memory[at] = value;
    }

    /// `0x4324b0`
    pub(super) fn flag(&self, flag: i32) -> bool {
        self.state.flags.contains(&flag)
    }

    /// `0x4324e0`
    pub(super) fn set_flag(&mut self, flag: i32, on: bool) {
        if on {
            self.state.flags.insert(flag);
        } else {
            self.state.flags.remove(&flag);
        }
    }

    /// The handler puts the position back and gives up the tick.
    fn again(&mut self, begin: &Position) -> Result<Option<Stop>> {
        self.state.run.at = begin.clone();
        Ok(Some(Stop::Delay(1)))
    }

    /// The program keeps thread pointers in these variables, the machine handles.
    pub(super) fn thread_in(&mut self, variable: usize) -> Result<&mut Thread> {
        let handle = self.var(variable);
        self.state
            .other(handle.wrapping_neg())
            .with_context(|| format!("KID variable {variable} holds no thread"))
    }

    fn set_field_of(&mut self, variable: usize, index: i32, value: i32) -> Result<()> {
        self.thread_in(variable)?.set(index, value);
        Ok(())
    }

    fn field_of(&mut self, variable: usize, index: i32) -> Result<i32> {
        Ok(self.thread_in(variable)?.field(index))
    }

    fn file_arg(&self, args: &Args, at: usize) -> Result<(String, u32)> {
        match args.0.get(at) {
            Some(Arg::File(index, attributes)) => {
                Ok((self.state.run.script.file((*index).into())?, *attributes))
            }
            arg => bail!("KID operand {at} is {arg:?}, not a file"),
        }
    }

    /// `0x42bc70`: a cleared surface of one cell.
    pub(super) fn new_surface(&mut self, id: i32, width: i32, height: i32) {
        let native = &mut self.state.native;
        native.surfaces.insert(id, Surface::new(width, height));
        native.sources.remove(&id);
        self.events
            .push(Event::Surface(SurfaceOp::Create { id, width, height }));
    }

    /// `0x42d6c0`: a rectangle, or all of it, in a colour.
    fn fill_rect(&mut self, id: i32, rect: Option<[i32; 4]>, [r, g, b]: [u8; 3]) {
        if !self.state.native.surfaces.contains_key(&id) {
            return;
        }
        let color = u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b);
        self.events.push(Event::Surface(match rect {
            None => SurfaceOp::Fill { id, color },
            Some(rect) => SurfaceOp::FillRect { id, rect, color },
        }));
    }

    /// `0x42bfa0`
    pub(super) fn drop_surface(&mut self, id: i32) {
        let native = &mut self.state.native;
        native.sources.remove(&id);
        if native.surfaces.remove(&id).is_some() {
            self.events.push(Event::Surface(SurfaceOp::Free(id)));
        }
    }

    /// `0x42d550` kind 1: cells of a size, 0 the whole side.
    pub(super) fn grid(&mut self, id: i32, width: i32, height: i32) {
        if let Some(surface) = self.state.native.surfaces.get_mut(&id) {
            let (width, height) = (
                if width == 0 { surface.width } else { width },
                if height == 0 { surface.height } else { height },
            );
            let columns = (surface.width / width).max(1);
            surface.cells = Cells::Grid {
                width,
                height,
                columns,
            };
        }
    }

    /// `0x42d550` kind 2: a table of rectangles.
    pub(super) fn rect_cells(&mut self, id: i32, rects: &[[i32; 4]]) {
        if let Some(surface) = self.state.native.surfaces.get_mut(&id) {
            surface.cells = Cells::Rects(rects.to_vec());
        }
    }

    /// `0x42c060`: a picture of an archive at its size. The program ends with a message
    /// box when a picture is missing, so that fails here too.
    pub(super) fn load_picture(
        &mut self,
        id: i32,
        archive: i32,
        file: &str,
        scripts: &dyn Scripts,
    ) -> Result<()> {
        let [width, height] = scripts
            .picture_size(archive, file)
            .with_context(|| format!("KID picture {file} of archive {archive}"))?;
        let native = &mut self.state.native;
        native
            .surfaces
            .insert(id, Surface::new(width as i32, height as i32));
        native.sources.insert(id, (archive, file.to_owned()));
        let name = file.to_owned();
        self.events
            .push(Event::Surface(SurfaceOp::Load { id, archive, name }));
        Ok(())
    }

    /// `0x42c680`: a background picture; of a plain 24-bit one the rectangle is
    /// stretched over an 800x600 surface, others load whole.
    fn load_part(
        &mut self,
        id: i32,
        file: &str,
        rect: [i32; 4],
        scripts: &dyn Scripts,
    ) -> Result<()> {
        let data = scripts
            .picture_file(1, file)
            .with_context(|| format!("KID picture {file} of archive 1"))?;
        let header = crate::prt::header(&data)?;
        let size = if header.bits == 8 || header.placed.is_some() {
            [header.width as i32, header.height as i32]
        } else {
            [800, 600]
        };
        let native = &mut self.state.native;
        native.surfaces.insert(id, Surface::new(size[0], size[1]));
        native.sources.remove(&id);
        let name = file.to_owned();
        self.events
            .push(Event::Surface(SurfaceOp::LoadPart { id, name, rect }));
        Ok(())
    }

    /// `0x402bf0`: a character picture into one of [`CHARACTER_SURFACES`], tinted by
    /// variable 538. Tints above 5 load nothing and count as loaded.
    fn load_figure(&mut self, index: usize, name: &str, scripts: &dyn Scripts) -> Result<()> {
        self.set_var(var::PICTURE_CODE, picture_code(name));
        let file = format!("{name}.cps");
        let id = CHARACTER_SURFACES[index];
        match self.var(var::TINT) {
            0 => self.load_picture(id, 0, &file, scripts),
            tint @ 1..=5 => {
                let [width, height] = scripts
                    .picture_size(0, &file)
                    .with_context(|| format!("KID picture {file} of archive 0"))?;
                let native = &mut self.state.native;
                native
                    .surfaces
                    .insert(id, Surface::new(width as i32, height as i32));
                native.sources.remove(&id);
                let tint = TINTS[tint as usize - 1];
                self.events.push(Event::Surface(SurfaceOp::LoadTinted {
                    id,
                    name: file,
                    tint,
                }));
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// The music request of `0x405460` on channel 2, with variables 377 and 374.
    fn play_music(&mut self, track: i32) {
        let volume = level(self.var(var::MUSIC_VOLUME), self.var(var::MUSIC_SETTING));
        self.events.push(Event::Music { track, volume });
    }

    /// What `0x41d590`, `0x423a10` and others do before music plays: flag 30 and the
    /// track's title on the clock surface (`0x410e00`).
    fn announce_music(&mut self, track: i32) {
        self.set_flag(30, true);
        self.fill_rect(33, Some([0, 0, 750, 30]), [0; 3]);
        if track != 0 && self.state.native.surfaces.contains_key(&33) {
            self.events
                .push(Event::Surface(SurfaceOp::TrackTitle { id: 33, track }));
        }
    }

    /// `0x405850`: marks a picture of [`PICTURES`] as seen.
    fn seen(&mut self, name: &str) {
        let Some(at) = PICTURES
            .iter()
            .position(|known| !known.is_empty() && known.eq_ignore_ascii_case(name))
        else {
            return;
        };
        let word = var::SEEN + at / 32;
        self.set_var(word, self.var(word) | 1 << (at % 32));
    }

    /// The text box closes and the slots empty when a background changes; `step` is
    /// what `Text+196` becomes when the box was open.
    fn drop_figures(&mut self, step: Option<i32>) {
        if self.var(var::BOX_SHOWN) != 0 {
            self.set_var(var::PREVIOUS_PICTURES - 1, 255);
            self.set_var(var::PREVIOUS_PICTURES + 3, 255);
            if let Some(step) = step {
                let program = &mut self.state.native.program;
                program.settle = 5;
                program.box_step = step;
            }
            self.set_var(var::BOX_SHOWN, 0);
            self.set_var(var::BOX_CHANGING, 1);
        }
        for slot in [2, 1, 0] {
            let figure = &mut self.state.native.program.figures[slot];
            if figure.shown {
                figure.name.clear();
                figure.shown = false;
                self.set_var(var::PICTURES + slot, 255);
                self.set_var(var::PREVIOUS_PICTURES + slot, 255);
            }
        }
    }

    /// The swap of the background surfaces that every change makes.
    fn swap_backgrounds(&mut self) -> i32 {
        let program = &mut self.state.native.program;
        program.backgrounds.swap(0, 1);
        program.backgrounds[0]
    }

    /// `0x41e170` (`rect` none), `0x4223a0` (`keep`) and `0x4226c0` (`rect`).
    fn background(
        &mut self,
        args: &Args,
        begin: &Position,
        rect: bool,
        keep: bool,
        scripts: &dyn Scripts,
    ) -> Result<Option<Stop>> {
        let program = &mut self.state.native.program;
        if program.settle != 0 {
            program.settle -= 1;
            return self.again(begin);
        }
        if self.var(var::CHANGING) != 0 {
            return self.again(begin);
        }
        let (name, attributes) = self.file_arg(args, 0)?;
        let change = [
            args.value(1, &mut self.state)?,
            args.value(2, &mut self.state)?,
        ];
        let view = if rect {
            let mut view = [0; 4];
            for (at, side) in view.iter_mut().enumerate() {
                *side = args.value(3 + at, &mut self.state)?;
            }
            view
        } else {
            [0, 0, 800, 600]
        };
        let program = &mut self.state.native.program;
        program.attributes = attributes;
        program.change = change;
        self.set_flag(317, false);
        self.set_var(var::TINT, tint_of(&name));
        if std::mem::take(&mut self.state.native.program.asked) {
            [504, 506, 508]
                .into_iter()
                .for_each(|at| self.set_var(at, 0));
            return Ok(Some(Stop::Delay(1)));
        }
        self.state.native.program.asked = true;
        if !self.flag(512) || self.var(var::AUTO) == 1 {
            self.state.native.program.change[0] = 6;
        }
        self.seen(&name);
        let file = format!("{name}.cps");
        let program = &mut self.state.native.program;
        program.background_file = file.clone();
        program.background = name;
        let [look, time] = program.change;
        self.set_var(var::LOOK, look);
        self.set_var(var::TIME, time);
        self.set_var(var::CHANGING, 1);
        self.set_var(var::BACKGROUND_KIND, 2);
        self.set_var(var::SCROLL_EDGES, 0);
        let id = self.swap_backgrounds();
        for (at, side) in view.into_iter().enumerate() {
            self.set_var(var::VIEW + at, side);
        }
        if rect {
            self.load_part(id, &file, view, scripts)?;
        } else {
            self.load_picture(id, 1, &file, scripts)?;
        }
        if !keep && self.var(var::BACKGROUND_KEEPS) == 0 {
            self.drop_figures(Some(1));
        }
        self.set_var(var::BACKGROUND_KEEPS, 0);
        // It runs again at once when the change has no look, and then waits for it.
        self.state.run.at = begin.clone();
        Ok((look != 6).then_some(Stop::Delay(1)))
    }
}

impl Machine {
    /// Whether an instruction runs one of the program's routines.
    pub(super) fn is_routine(&self, code: u16) -> bool {
        let code = code & 0x7fff;
        code & 0xff00 == 0x1000
            && (self.program
                || (!self.profile.program.is_empty()
                    && !self
                        .profile
                        .instructions
                        .iter()
                        .copied()
                        .flatten()
                        .any(|row| row.0 == code)))
    }

    pub(super) fn routine(
        &mut self,
        op: System,
        args: &Args,
        begin: &Position,
        scripts: &dyn Scripts,
    ) -> Result<Option<Stop>> {
        let value = |machine: &mut Self, at| args.value(at, &mut machine.state);
        let give_up = Ok(Some(Stop::Delay(1)));
        match op {
            System::Reset => self.reset(),
            // `0x41d590`
            System::Music => {
                let (track, volume) = (value(self, 0)?, value(self, 1)?);
                self.set_var(var::MUSIC_VOLUME, volume);
                self.state.native.program.music = track;
                self.events.extend([Event::SoundStop, Event::VoiceStop]);
                self.announce_music(track);
                self.state.native.program.music_state = 2;
                self.play_music(track);
            }
            // `0x41d6d0`: 24 ticks down from 96 percent, then the music stops.
            System::MusicFade => {
                let program = &mut self.state.native.program;
                let step = if program.music_fade == 0 {
                    24
                } else {
                    program.music_fade
                };
                if program.music_fade == 0 {
                    program.music_fade = 24;
                } else {
                    program.music_fade -= 1;
                }
                let (track, done) = (program.music, program.music_fade == 0);
                if done {
                    program.music = 255;
                    program.music_state = 0;
                    self.events.push(Event::MusicStop);
                    return Ok(None);
                }
                let volume =
                    4 * step * self.var(var::MUSIC_SETTING) * self.var(var::MUSIC_VOLUME) / 10_000;
                self.events.push(Event::Music { track, volume });
                return self.again(begin);
            }
            // `0x41d7c0`
            System::Sound => {
                if self.state.native.program.sound_fade != 0 {
                    return self.again(begin);
                }
                let name = args.name(0)?.to_owned();
                let known = LOOPING_SOUNDS
                    .iter()
                    .position(|(known, _)| known.eq_ignore_ascii_case(&name));
                let (repeat, volume) = (value(self, 1)?, value(self, 2)?);
                self.set_var(var::SOUND_VOLUME, volume);
                // Only a sound with a loop repeats, and only when asked with 0.
                let looping = known.is_some() && repeat == 0;
                self.state.native.program.sound = match known {
                    Some(at) if looping => at as i32,
                    _ => 255,
                };
                let volume = level(volume, self.var(var::SOUND_SETTING));
                self.events.push(Event::Sound {
                    name,
                    volume,
                    looping,
                });
            }
            // `0x41d9b0`: the per-tick part fades the sound out (`0x40de50`).
            System::SoundFade => {
                let program = &mut self.state.native.program;
                program.sound_fade = 8;
                program.sound = 255;
            }
            // `0x41da30`
            System::SoundWait => {
                let mut playing = self.playing[0];
                if self.var(var::SKIP) == 1 || self.buttons & 0x10 != 0 {
                    playing = false;
                    self.state.native.program.sound_fade = 8;
                }
                if playing {
                    return self.again(begin);
                }
            }
            // `0x41dac0`: voices are read from `voice.dat` beside the program or on the
            // disc; the host finds them.
            System::Voice => {
                if self.state.native.program.voice_fade != 0 {
                    return self.again(begin);
                }
                let name = args.name(0)?.to_owned();
                if !self.state.native.program.voices_off {
                    self.events.push(Event::Voice(name));
                }
                return give_up;
            }
            // `0x41dce0`
            System::VoiceWait => {
                let mut playing = self.playing[1];
                if self.var(var::SKIP) == 1 || self.held & 0x40 != 0 || self.buttons & 0x10 != 0 {
                    playing = false;
                    self.state.native.program.voice_fade = 8;
                }
                if playing {
                    return self.again(begin);
                }
            }
            System::ScrolledBackground => return self.scrolled_background(args, begin, scripts),
            System::Scroll => return self.scroll(args, begin),
            System::Background => return self.background(args, begin, false, false, scripts),
            System::QueuedBackground => return self.background(args, begin, false, true, scripts),
            System::BackgroundPart => return self.background(args, begin, true, false, scripts),
            System::Fill => return self.fill(args, begin),
            System::BackgroundStep => {
                let step = value(self, 0)?;
                self.background_step(step)?;
            }
            System::Character => return self.character(args, begin, scripts),
            System::RemoveCharacter => return self.remove_character(args, begin),
            // 0x41f4a0 never advances the PC, even when the busy flag
            // clears. Yield to the scheduler in both cases to avoid a spin.
            System::CharacterWait => return self.again(begin),
            System::TwoCharacters => return self.two_characters(args, begin, scripts),
            System::RemoveCharacters => return self.remove_characters(args, begin),
            // `0x41fc10`: variables 560 on and `dword_7b0440` hold the same layers.
            System::Order => {
                let order = [value(self, 0)?, value(self, 1)?, value(self, 2)?];
                for (at, slot) in order.iter().enumerate() {
                    self.set_var(var::ORDER + at, *slot);
                }
                for (slot, layer) in [(order[0], 2), (order[1], 1), (order[2], 0)] {
                    if layer == 0 && slot == 255 {
                        continue;
                    }
                    let at = usize::try_from(slot)
                        .ok()
                        .filter(|at| *at < 3)
                        .with_context(|| {
                            format!("KID character layer of slot {slot} (0x41fc10)")
                        })?;
                    self.set_var(var::LAYERS + at, layer);
                }
                return give_up;
            }
            // `0x41fcb0`
            System::Brightness => {
                let (slot, level) = (value(self, 0)?, value(self, 1)?);
                let brightness = if level > 15 {
                    100
                } else {
                    100 * level.clamp(0, 15) / 15
                };
                match slot {
                    0 => self.set_var(var::BRIGHTNESS, brightness),
                    1 => self.set_var(var::BRIGHTNESS + 2, brightness),
                    _ => {}
                }
                if level > 15 {
                    self.set_var(var::TINT, level - 16);
                } else {
                    if slot & 4 != 0 {
                        self.set_var(var::BRIGHTNESS + 4, brightness);
                    }
                    if slot & 8 != 0 {
                        self.set_var(var::BRIGHTNESS + 6, brightness);
                    }
                }
            }
            System::ThreeCharacters => return self.three_characters(args, begin, scripts),
            System::CloseTextBox => return self.close_text_box(begin),
            System::OpenTextBox => return self.open_text_box(begin),
            // `0x420400` lays out the options that the conversation's text routines
            // (`0x413640`) measured into `dword_4565e0`.
            System::Choice => {
                let address = value(self, 0)?;
                self.state.native.program.first_option = value(self, 1)?;
                if self.var(var::SETTINGS) & 2 == 0 {
                    self.set_var(var::AUTO, 0);
                }
                if self.var(169) != 0 {
                    return self.again(begin);
                }
                self.store_choice(address, None)?;
            }
            // `0x420850` moves the cursor over the options that `0x420400` laid out.
            System::ChoiceStep => {
                let step = value(self, 0)?;
                if let Some(choice) = &self.state.choice {
                    let selected = choice.picked.unwrap_or_default() as i32;
                    if step == 0 {
                        self.state.run.set(field::RESULT, selected);
                    } else if step == 1 {
                        self.state.run.set(field::Y, (300 + 44 * selected) << 16);
                    }
                }
            }
            System::ChoiceSparks => {
                let (group, slot) = (value(self, 0)?, value(self, 1)?);
                self.choice_sparks(group, slot, args.number(2)?.into(), scripts)?;
            }
            System::Calendar => return self.calendar(args, begin, scripts),
            // `0x421540`
            System::Delay => {
                let ticks = value(self, 0)?;
                let run = &mut self.state.run;
                let counter = run.field(field::DELAY);
                if counter <= 0 {
                    run.set(field::DELAY, ticks & 0x3ff);
                } else {
                    if counter < 500 {
                        run.set(field::DELAY, counter - 1);
                    }
                    if self.var(var::SKIP) == 1 || self.held & 0x140 != 0 {
                        self.state.run.set(field::DELAY, 0);
                    }
                }
                if self.state.run.field(field::DELAY) > 0 {
                    return self.again(begin);
                }
            }
            System::Clock => {
                let (month, day) = (value(self, 0)?, value(self, 1)?);
                self.clock(month, day, scripts)?;
                return give_up;
            }
            System::EffectStart => {
                let number = value(self, 0)?;
                self.effect_start(number, scripts)?;
            }
            System::EffectStop => {
                let group = value(self, 0)?;
                return self.effect_stop(group);
            }
            System::Particle => {
                let kind = value(self, 0)?;
                self.particle(kind)?;
            }
            // `0x421c10`
            System::Scene => {
                let scene = value(self, 0)?;
                let last = self.var(var::SCENE);
                if last != scene {
                    if (last as u32) < 2000 {
                        self.set_flag(last + 550, true);
                    }
                    self.set_var(var::SCENE, scene);
                }
            }
            // `0x421c60`: the text log screen.
            System::SystemData => {
                let code = value(self, 0)?;
                self.review(code, false, scripts)?;
            }
            System::TextWindow => {
                let code = value(self, 0)?;
                self.save_screen(code, scripts)?;
            }
            System::ShowQueuedCharacters => return self.show_queued(begin, scripts),
            System::Unlocks => {
                self.extra_overlay();
            }
            System::TitleMenu => {
                let code = value(self, 0)?;
                self.title_menu(code, scripts)?;
            }
            System::TextBoxLook => {
                let code = value(self, 0)?;
                self.text_box_look(code, scripts)?;
            }
            System::MusicControl => self.music_control(args)?,
            // `0x423c80`
            System::Credits => {
                let code = value(self, 0)?;
                if self.credits(code, scripts)? {
                    return self.again(begin);
                }
            }
            // `0x423d00`: codes that it does not know do nothing.
            System::Screen => {
                let (code, parameter) = (value(self, 0)?, value(self, 1)?);
                self.extra_screen(code, parameter, scripts)?;
            }
            // `0x424290`
            System::Query => match value(self, 0)? {
                0 => {
                    let playing = match self.state.native.program.music_state {
                        0 => Some(false),
                        1 => Some(self.playing[2]),
                        2 => Some(true),
                        _ => None,
                    };
                    if let Some(playing) = playing {
                        self.state.run.set(field::RESULT, i32::from(playing));
                    }
                }
                // `0x40cfe0`: the drive letter of the game's disc; there is none.
                1 => self.state.run.set(field::RESULT, 0),
                _ => {}
            },
            System::FourthCharacter => return self.fourth_character(args, begin, scripts),
            // `0x424470`
            System::TextColor => {
                let (index, low, high) = (value(self, 0)?, value(self, 1)?, value(self, 2)?);
                let color = low.wrapping_add(high << 8);
                self.state.native.program.text_colors.insert(index, color);
            }
            // `0x4244d0`
            System::CharacterX => {
                let (slot, x) = (value(self, 0)?, value(self, 1)?);
                if let Some(at) = slot_index(slot).filter(|at| *at < 3) {
                    self.set_var(var::POSITIONS + 2 * at, 800 * x / 640);
                }
            }
            // `0x424540`: `0x4211f0` gives 0.
            System::Clear => {
                let at = value(self, 0)?;
                self.state.store(crate::expr::Space::Variable, at, 0)?;
            }
            // `0x424570`
            System::CharacterParameter => {
                let (slots, parameter) = (value(self, 0)?, value(self, 1)?);
                for bit in 0..4 {
                    if slots & 1 << bit != 0 {
                        self.set_var(var::PARAMETERS + bit, parameter);
                    }
                }
            }
            // `0x4245d0`
            System::CharacterPosition => {
                let (slot, x, y) = (value(self, 0)?, value(self, 1)?, value(self, 2)?);
                if let Some(at) = slot_index(slot).filter(|at| *at < 3) {
                    self.set_var(var::POSITIONS + 2 * at, 800 * x / 640);
                    self.set_var(var::POSITIONS + 2 * at + 1, 600 * y / 480);
                }
            }
            // `0x424690`: the program loops the track between the two points itself.
            System::MusicLoop => {
                let track = value(self, 0)?;
                value(self, 1)?;
                value(self, 2)?;
                self.state.native.program.music = track;
                self.announce_music(track);
                self.play_music(track);
            }
            // `0x4247b0`
            System::Seen => {
                let (name, _) = self.file_arg(args, 0)?;
                self.seen(&name);
            }
            // `0x4247f0`, `0x410e70`
            System::SceneName => {
                self.fill_rect(33, Some([0, 30, 750, 30]), [0; 3]);
                let scene = self.var(var::SCENE_NAME);
                if scene != 0xffff && self.state.native.surfaces.contains_key(&33) {
                    let style = self.var(var::MESSAGE_COLOR) + 32;
                    self.events.push(Event::Surface(SurfaceOp::SceneName {
                        id: 33,
                        scene,
                        style,
                    }));
                }
            }
            // `0x424e90` opens `movie\NAME.e17` and plays it; the host plays it to its
            // end while the machine stops here.
            System::Movie => {
                let name = args.name(0)?.to_owned();
                self.state.native.program.movie = Some(name.clone());
                return Ok(Some(Stop::Movie(name)));
            }
            // `0x424fa0`
            System::MovieClose if !self.program => self.events.push(Event::MovieClose),
            System::MovieClose => {
                self.state.native.program.movie = None;
                self.set_var(var::MOVIE_SHOWN, 0);
                self.events
                    .extend([Event::SoundStop, Event::VoiceStop, Event::MusicStop]);
                let track = self.state.native.program.music;
                if (track as u32) < 255 {
                    self.announce_music(track);
                    self.state.native.program.music_state = 2;
                    self.play_music(track);
                }
                return give_up;
            }
            // `0x425130`
            System::MovieShow => {
                let shown = value(self, 0)?;
                self.set_var(var::MOVIE_SHOWN, i32::from(shown != 0));
            }
            // `0x4251d0`: whether the movie still plays; it ended when the machine
            // went on from `10-39`. It takes the confirm button.
            System::MovieDone => {
                self.state.run.set(field::RESULT, 0);
                self.buttons &= !0x100;
            }
            System::MovieBefore => {
                // Playback suspends the VM. 0x401690 returns -1 seconds when
                // the graph is closed. 0x4252b0 compares in hundredths.
                let limit = value(self, 0)?;
                self.state.run.set(field::RESULT, i32::from(limit > -100));
            }
            // `0x4252f0`
            System::MovieData => {
                let first = self.state.block(None, args.number(0)?.into())?;
                let second = self.state.block(None, args.number(1)?.into())?;
                self.state.native.program.movie_data = [first, second];
            }
            // `0x4239e0`, `0x410d70`
            System::ClearDrawing => {
                // 0x410d70 preserves marked pixels in mode 1. A fresh
                // drawing has no marks until its first stroke.
                let _mode = value(self, 0)?;
                self.new_surface(68, 800, 256);
            }
            System::Zoom => return self.zoom(args, begin, scripts),
            // `0x424c50`
            System::MusicVolume => {
                let volume = value(self, 0)?;
                self.set_var(var::MUSIC_VOLUME, volume);
                if !self.program {
                    if let Some((track, _)) = self.state.scene.music {
                        self.state.scene.music = Some((track, volume));
                        self.events.push(Event::Music { track, volume });
                    }
                    return Ok(None);
                }
                let track = self.state.native.program.music;
                if (track as u32) < 255 {
                    self.play_music(track);
                }
            }
            System::ShowQueuedBackground => return self.show_queued_background(begin, scripts),
            System::Flash => return self.flash(args, begin),
            // `0x424dc0`
            System::TextBoxColor => {
                let color = value(self, 0)?;
                self.set_var(var::MESSAGE_COLOR, color);
                self.message_window(color, scripts)?;
            }
            other => bail!("KID routine {other:?} is not one of the program's"),
        }
        Ok(None)
    }

    /// What the program's frame does with the buttons before the threads run
    /// (`0x40de50` up to `0x40e970`, then `0x40e970`): `keys` are the held buttons as
    /// `0x42eec0` puts them together (the table at `0x453c40` in the low half, the one
    /// at `0x453d40` in the high half, the wheel as `0x10001000` and `0x20002000`),
    /// `mouse` the pointer on the screen. Call it once a frame while the window is
    /// active.
    ///
    /// `dword_7c68b0` and its counter, which a held confirm button sets, are not
    /// ported; neither are the frame's own shortcuts after `0x40e970` (`0x430780` and
    /// the keys of bits 16 to 21).
    pub fn input_frame(&mut self, keys: u32, mouse: Option<[i32; 2]>) {
        // `0x412fb0`: the text in front was read, or there is none.
        let read = self.state.talk.is_none() || self.page_was_read();
        if self.var(var::SETTINGS) & 1 == 0 && !read {
            self.state.native.program.voices_off = false;
            self.set_var(var::AUTO, 0);
        }
        let new = keys & !self.held;
        self.held = keys;
        let held = &mut self.keys;
        if new != 0 {
            (held.repeat, held.repeating) = (new, new);
            (held.first, held.next) = (0, 0);
        } else if keys & held.repeating != 0 {
            let again = keys & held.repeating;
            held.repeating &= keys;
            held.repeat = 0;
            if held.first < 4 {
                held.first += 1;
            } else if held.next < 4 {
                held.next += 1;
            } else {
                held.next = 0;
                held.repeat = again;
            }
        } else {
            *held = Keys {
                mouse: held.mouse,
                no_hold_skip: held.no_hold_skip,
                ..Keys::default()
            };
        }
        self.buttons = new;
        if keys & 0xf != 0 {
            self.pointer = [2000, 2000];
        } else if let Some(mouse) = mouse
            && held.mouse != Some(mouse)
        {
            held.mouse = Some(mouse);
            self.pointer = mouse;
        }
        let mut hold_skip = !self.keys.no_hold_skip && keys & 0x40 != 0;
        self.state.native.program.voices_off = hold_skip;
        if self.var(80) != 0 {
            hold_skip = false;
            self.state.native.program.voices_off = false;
        }
        self.set_var(var::SKIP, i32::from(hold_skip));
        self.set_var(var::FAST, i32::from(hold_skip));
        self.set_var(304, 0);
        if new & 0x20 != 0 && self.var(var::AUTO) != 0 {
            self.set_var(var::AUTO, 0);
            self.set_var(var::SKIP, 0);
        }
        if self.var(43) == 0 && self.var(80) == 0 && new & 0x800 != 0 {
            self.set_var(var::FAST, 1);
            self.set_var(var::AUTO, self.var(var::AUTO) ^ 1);
        }
        if self.var(var::SETTINGS) & 1 != 0 || read {
            if self.var(var::AUTO) != 0 {
                if new & 0x200 != 0 {
                    self.set_var(var::AUTO, 0);
                } else {
                    self.state.native.program.voices_off = true;
                    self.set_var(var::FAST, 1);
                    self.set_var(var::SKIP, 1);
                }
            }
        } else {
            self.state.native.program.voices_off = false;
            self.set_var(var::AUTO, 0);
        }
        if self.var(1054) == 0 {
            self.set_var(var::AUTO, 0);
            self.state.native.program.voices_off = false;
            self.set_var(var::SKIP, 0);
        }
        if !self.flag(0x200) {
            self.set_var(var::FAST, 1);
        }
    }

    /// `0x40de50`, each tick: the sound and voice fades run out and stop the channel.
    pub(super) fn program_tick(&mut self) {
        let program = &mut self.state.native.program;
        if program.voice_fade != 0 {
            program.voice_fade = program.voice_fade.min(8) - 1;
            if program.voice_fade <= 0 {
                program.voice_fade = 0;
                self.events.push(Event::VoiceStop);
            }
        }
        let program = &mut self.state.native.program;
        if program.sound_fade != 0 {
            program.sound_fade -= 1;
            if program.sound_fade == 0 {
                self.events.push(Event::SoundStop);
            }
        }
    }

    /// `0x41d170`
    fn reset(&mut self) {
        self.keys.no_hold_skip = false;
        self.state.memory[1200..1700].fill(0);
        self.state.memory[522..530].fill(100);
        self.state.memory[503..516].fill(0);
        self.state.memory[159..167].fill(255);
        self.state.memory[547..560].fill(0);
        self.state.memory[69..73].fill(0);
        for (at, value) in [
            (560, 2),
            (561, 1),
            (562, 0),
            (169, 0),
            (3, 0),
            (545, 0),
            (152, 0),
            (1274, 0xffff),
            (16, 0),
            (551, -1),
            (546, 0),
            (17, 0),
            (563, 0),
            (396, 0),
        ] {
            self.set_var(at, value);
        }
        // 0x4163d0 resets the review buffer.
        self.log.clear();
        if (self.var(307) as u32) < 10 {
            self.set_var(307, 10);
        }
        for flag in [5, 6, 16] {
            self.set_flag(flag, false);
        }
        // `dword_459be8` stays 0 without the program's settings file.
        self.set_var(var::MODE, 0);
        let program = &mut self.state.native.program;
        program.sound = 255;
        program.background.clear();
        program.asked = false;
        program.music = 255;
        self.events
            .extend([Event::SoundStop, Event::VoiceStop, Event::MusicStop]);
    }

    /// `0x416ce0` without `save_sys.dat`, as `0x42f330` calls it.
    pub(super) fn program_boot(&mut self) {
        self.state.memory[300..400].fill(0);
        self.set_var(var::BOX_ALPHA, 153);
        for flag in 0x200..=0x206 {
            self.set_flag(flag, true);
        }
        self.set_flag(0x208, false);
        self.state.memory[1055..1060].fill(1);
        self.set_var(302, 3);
        self.state.memory[var::MUSIC_SETTING..=var::VOICE_VOLUME].fill(100);
        for (at, side) in [0, 0, 800, 600].into_iter().enumerate() {
            self.set_var(var::VIEW + at, side);
        }
        self.set_var(var::MODE, 0);
    }

    /// `0x41dd90`
    fn scrolled_background(
        &mut self,
        args: &Args,
        begin: &Position,
        scripts: &dyn Scripts,
    ) -> Result<Option<Stop>> {
        if self.var(var::CHANGING) != 0 {
            return self.again(begin);
        }
        let (name, attributes) = self.file_arg(args, 0)?;
        let edges = args.value(1, &mut self.state)?;
        let change = [
            args.value(2, &mut self.state)?,
            args.value(3, &mut self.state)?,
        ];
        let program = &mut self.state.native.program;
        program.attributes = attributes;
        program.change = change;
        self.set_flag(317, false);
        if !self.flag(512) || self.var(var::AUTO) == 1 {
            self.state.native.program.change[0] = 6;
        }
        if self
            .state
            .native
            .program
            .background
            .eq_ignore_ascii_case(&name)
        {
            [504, 506, 508]
                .into_iter()
                .for_each(|at| self.set_var(at, 0));
            return Ok(None);
        }
        self.seen(&name);
        let file = format!("{name}.cps");
        let program = &mut self.state.native.program;
        program.background_file = file.clone();
        program.background = name;
        let [look, time] = program.change;
        self.set_var(var::TIME, time);
        self.set_var(var::SCROLL_EDGES, edges);
        self.set_var(var::LOOK, look);
        self.set_var(var::CHANGING, 1);
        self.set_var(var::BACKGROUND_KIND, 2);
        let id = self.swap_backgrounds();
        self.load_picture(id, 1, &file, scripts)?;
        self.drop_figures(None);
        self.again(begin)
    }

    /// `0x41dfe0`
    fn scroll(&mut self, args: &Args, begin: &Position) -> Result<Option<Stop>> {
        let id = self.state.native.program.backgrounds[0];
        let [width, height] = self
            .state
            .native
            .surfaces
            .get(&id)
            .map_or([0; 2], |surface| [surface.width, surface.height]);
        let edges = args.value(0, &mut self.state)?;
        let speed = args.value(1, &mut self.state)? << 16;
        let fast = self.var(var::FAST) != 0;
        let last = self.var(var::SCROLL_EDGES);
        let thread = self.thread_in(var::BACKGROUND_THREAD)?;
        let (x, y) = (thread.field(field::X), thread.field(field::Y));
        let mut moving = false;
        if last & 1 != 0 {
            if edges & 1 == 0 && x < 0 {
                let next = speed + x;
                if next >= 0 || fast {
                    thread.set(field::X, 0);
                } else {
                    thread.set(field::X, next);
                    moving = true;
                }
            }
        } else if edges & 1 != 0 {
            let end = (800 - width) << 16;
            if x > end {
                let next = x - speed;
                if next <= end || fast {
                    thread.set(field::X, end);
                } else {
                    thread.set(field::X, next);
                    moving = true;
                }
            }
        }
        if last & 2 != 0 {
            if edges & 2 == 0 && y < 0 {
                let next = speed + y;
                if next < 0 && !fast {
                    thread.set(field::Y, next);
                    moving = true;
                } else {
                    thread.set(field::Y, 0);
                }
            }
        } else if edges & 2 != 0 {
            let end = (600 - height) << 16;
            if y > end {
                let next = y - speed;
                if next > end && !fast {
                    thread.set(field::Y, next);
                    moving = true;
                } else {
                    thread.set(field::Y, end);
                }
            }
        }
        if moving {
            self.set_var(var::SCROLLING, 1);
            return self.again(begin);
        }
        self.set_var(var::SCROLLING, 0);
        self.set_var(var::SCROLL_EDGES, edges);
        Ok(None)
    }

    /// `0x41e550`
    fn fill(&mut self, args: &Args, begin: &Position) -> Result<Option<Stop>> {
        let program = &mut self.state.native.program;
        if program.settle != 0 {
            program.settle -= 1;
            return self.again(begin);
        }
        if self.var(var::CHANGING) != 0 {
            return self.again(begin);
        }
        let color = args.value(0, &mut self.state)?;
        let change = [
            args.value(1, &mut self.state)?,
            args.value(2, &mut self.state)?,
        ];
        let program = &mut self.state.native.program;
        program.change = change;
        program.asked = false;
        self.set_var(var::TINT, 0);
        if self.var(var::BACKGROUND_KIND) == color {
            [504, 506, 508]
                .into_iter()
                .for_each(|at| self.set_var(at, 0));
            return Ok(None);
        }
        if !self.flag(512) {
            self.state.native.program.change[0] = 6;
        }
        let [look, time] = self.state.native.program.change;
        self.set_var(var::LOOK, look);
        self.set_var(var::BACKGROUND_KIND, color);
        self.set_var(var::CHANGING, 1);
        self.set_var(var::TIME, time);
        self.set_var(var::SCROLL_EDGES, 0);
        let id = self.swap_backgrounds();
        self.new_surface(id, 800, 600);
        match color {
            0 => {}
            1 => self.fill_rect(id, None, [255, 255, 255]),
            _ => self.fill_rect(id, None, [255, 0, 0]),
        }
        self.state.native.program.background_file.clear();
        if self.var(var::BACKGROUND_KEEPS) == 0 {
            self.drop_figures(Some(3));
        }
        self.set_var(var::BACKGROUND_KEEPS, 0);
        self.again(begin)
    }

    /// `0x41e780`: what `system.scr`'s background thread asks for during a change.
    fn background_step(&mut self, step: i32) -> Result<()> {
        let id = self.state.native.program.backgrounds[0];
        let [width, height] = self
            .state
            .native
            .surfaces
            .get(&id)
            .map_or([0; 2], |surface| [surface.width, surface.height]);
        let corner = |edges: i32| match edges {
            0 => Some((0, 0)),
            1 => Some(((800 - width) << 16, 0)),
            2 => Some((0, (600 - height) << 16)),
            3 => Some(((800 - width) << 16, (600 - height) << 16)),
            _ => None,
        };
        let edges = self.var(var::SCROLL_EDGES);
        match step {
            0 => {
                let run = &mut self.state.run;
                run.set(field::PICTURE, id << 16);
                run.set(field::ORDER, 200);
                if let Some((x, y)) = corner(edges) {
                    run.set(field::X, x);
                    run.set(field::Y, y);
                }
            }
            1 => {
                if let Some((x, y)) = corner(edges) {
                    self.state.run.set(field::X, x);
                    self.state.run.set(field::Y, y);
                }
                self.grid(id, width, height);
                let run = &mut self.state.run;
                let (picture, x, y) = (
                    run.field(field::PICTURE),
                    run.field(field::X),
                    run.field(field::Y),
                );
                run.set(field::FLAGS, 0);
                let thread = self.thread_in(var::BACKGROUND_THREAD)?;
                thread.set(field::FLAGS, crate::surface::flag::VISIBLE as i32);
                thread.set(field::PICTURE, picture);
                thread.set(field::X, x);
                thread.set(91, x);
                thread.set(field::Y, y);
                self.set_var(var::CHANGING, 0);
                let old = self.state.native.program.backgrounds[1];
                self.drop_surface(old);
                for variable in [53, 55, 57, 59, 61, 63] {
                    self.set_field_of(variable, field::FLAGS, 0)?;
                }
                self.state.memory[var::SLOT_STATES..var::SLOT_STATES + 3].fill(0);
            }
            2 => {
                let half = self.state.run.field(88);
                if half != 0 {
                    self.rect_cells(id, &[[0, 300 - half, 800, 2 * half]]);
                }
            }
            8..=11 => {
                let slot = (step - 8) as usize;
                let surface = CHARACTER_SURFACES[self.state.native.program.figures[slot].pair[0]];
                self.drop_surface(surface);
                self.drop_surface(surface + 1);
                if slot < 3 {
                    if !self.state.native.program.figures[slot].shown {
                        self.set_var(var::POSITIONS + 2 * slot + 1, 0);
                    }
                }
                self.set_var(var::CHARACTERS_CHANGING, 0);
            }
            _ => {}
        }
        Ok(())
    }

    /// The change of one slot that `0x41eb90`, `0x41f4c0`, `0x41fd70`, `0x422cf0` and
    /// `0x424310` share once they decided on it: the name, the swap, the picture, its
    /// code and the slot's state.
    fn put_figure(&mut self, slot: usize, name: &str, scripts: &dyn Scripts) -> Result<()> {
        let figure = &mut self.state.native.program.figures[slot];
        figure.name = name.to_owned();
        let old = figure.pair[0];
        figure.pair = [figure.pair[1], old];
        self.load_figure(old, name, scripts)?;
        self.set_var(var::PICTURES + slot, self.var(var::PICTURE_CODE));
        self.state.native.program.figures[slot].shown = true;
        Ok(())
    }

    /// Slot states 1 to 3 after a picture came: 3 stays kept.
    fn figure_shown(&mut self, slot: usize) {
        let state = var::SLOT_STATES + slot;
        self.set_var(state, if self.var(state) != 4 { 1 } else { 3 });
    }

    /// Keeps the position of a slot before it changes.
    fn keep_position(&mut self, slot: usize) {
        let (position, previous) = (
            var::POSITIONS + 2 * slot,
            var::PREVIOUS_POSITIONS + 2 * slot,
        );
        self.set_var(previous, self.var(position));
        self.set_var(previous + 1, self.var(position + 1));
    }

    fn same_figure(&self, slot: usize, name: &str) -> bool {
        self.state.native.program.figures[slot]
            .name
            .eq_ignore_ascii_case(name)
    }

    /// `0x41eb90`
    fn character(
        &mut self,
        args: &Args,
        begin: &Position,
        scripts: &dyn Scripts,
    ) -> Result<Option<Stop>> {
        if self.var(var::CHARACTERS_CHANGING) != 0 {
            return self.again(begin);
        }
        let slot = args.value(0, &mut self.state)?;
        let (name, _) = self.file_arg(args, 1)?;
        let x = 800 * args.value(2, &mut self.state)? / 640;
        let mut look = i32::from(args.value(3, &mut self.state)? != 0);
        if !self.flag(512) {
            look = 0;
        }
        self.set_var(var::PICTURE_CODE, picture_code(&name));
        let Some(index) = slot_index(slot) else {
            return self.again(begin);
        };
        if self.same_figure(index, &name) {
            return Ok(Some(Stop::Delay(1)));
        }
        let code = self.var(var::PICTURE_CODE);
        if index < 3 {
            self.keep_position(index);
        }
        self.set_var(var::CHARACTER_LOOK, look);
        self.set_var(var::CHANGED_SLOTS, if index == 3 { 4 } else { slot });
        self.set_var(var::CHARACTERS_CHANGING, 1);
        match index {
            0 => {
                if self.var(var::PICTURES) != code {
                    self.set_var(var::POSITIONS, x);
                }
            }
            1 => {
                if self.var(var::PICTURES + 1) != code {
                    self.set_var(var::PREVIOUS_PICTURES + 1, 255);
                    self.set_var(var::POSITIONS + 2, x);
                }
            }
            2 => {
                if self.var(var::POSITIONS + 4) != x {
                    self.set_var(var::PREVIOUS_PICTURES + 2, 255);
                }
                self.set_var(var::POSITIONS + 4, x);
            }
            _ => {}
        }
        let before = self.var(var::PICTURES);
        self.put_figure(index, &name, scripts)?;
        if index == 0 {
            self.set_var(var::PREVIOUS_PICTURES, before);
        }
        self.figure_shown(index);
        self.again(begin)
    }

    /// `0x41f150`
    fn remove_character(&mut self, args: &Args, begin: &Position) -> Result<Option<Stop>> {
        if self.var(var::CHARACTERS_CHANGING) != 0 {
            return self.again(begin);
        }
        let slot = args.value(0, &mut self.state)?;
        let mut look = args.value(1, &mut self.state)?;
        if !self.flag(512) {
            look = 0;
        }
        let Some(index) = slot_index(slot) else {
            return self.again(begin);
        };
        let state = var::SLOT_STATES + index;
        if self.var(state) == 0 {
            self.state.native.program.figures[index].name.clear();
            if index < 3 {
                self.set_var(var::POSITIONS + 2 * index + 1, 0);
            }
            return Ok(Some(Stop::Delay(1)));
        }
        if index < 3 {
            self.keep_position(index);
            self.set_var(var::POSITIONS + 2 * index + 1, 0);
        }
        if index == 0 {
            self.set_var(var::PREVIOUS_PICTURES, self.var(var::PICTURES));
        } else {
            self.set_var(var::PREVIOUS_PICTURES + index, 255);
        }
        self.set_var(var::PICTURES + index, 255);
        self.set_var(var::CHANGED_SLOTS, slot);
        self.set_var(var::CHARACTERS_CHANGING, 1);
        self.set_var(var::CHARACTER_LOOK, if look == 3 { 1 } else { look });
        let figure = &mut self.state.native.program.figures[index];
        figure.pair.swap(0, 1);
        figure.shown = false;
        self.set_var(state, 2);
        self.again(begin)
    }

    /// `0x41f4c0`
    fn two_characters(
        &mut self,
        args: &Args,
        begin: &Position,
        scripts: &dyn Scripts,
    ) -> Result<Option<Stop>> {
        if self.var(var::CHARACTERS_CHANGING) != 0 {
            return self.again(begin);
        }
        let slots = [
            args.value(0, &mut self.state)?,
            args.value(1, &mut self.state)?,
        ];
        let names = [self.file_arg(args, 2)?.0, self.file_arg(args, 3)?.0];
        let xs = [
            args.value(4, &mut self.state)?,
            args.value(5, &mut self.state)?,
        ];
        let mut look = i32::from(args.value(6, &mut self.state)? != 0);
        if !self.flag(512) {
            look = 0;
        }
        self.set_var(var::CHARACTER_LOOK, look);
        self.set_var(var::CHANGED_SLOTS, 0);
        for at in 0..2 {
            let x = 800 * xs[at] / 640;
            let Some(index) = (0..3).find(|bit| slots[at] & 1 << bit != 0) else {
                continue;
            };
            if self.same_figure(index, &names[at]) {
                continue;
            }
            self.keep_position(index);
            self.set_var(var::CHARACTERS_CHANGING, 1);
            self.set_var(
                var::CHANGED_SLOTS,
                self.var(var::CHANGED_SLOTS) | 1 << index,
            );
            if index > 0 && self.var(var::POSITIONS + 2 * index) != x {
                self.set_var(var::PREVIOUS_PICTURES + index, 255);
            }
            self.set_var(var::POSITIONS + 2 * index, x);
            self.put_figure(index, &names[at], scripts)?;
            self.figure_shown(index);
        }
        if self.var(var::CHANGED_SLOTS) != 0 {
            self.state.run.at = begin.clone();
        }
        Ok(Some(Stop::Delay(1)))
    }

    /// `0x41f9c0`
    fn remove_characters(&mut self, args: &Args, begin: &Position) -> Result<Option<Stop>> {
        if self.var(var::CHARACTERS_CHANGING) != 0 {
            return self.again(begin);
        }
        let mut slots = args.value(0, &mut self.state)?;
        let mut look = args.value(1, &mut self.state)?;
        if !self.flag(512) {
            look = 0;
        }
        self.set_var(var::CHARACTER_LOOK, if look == 3 { 1 } else { look });
        for index in 0..3 {
            if slots & 1 << index == 0 {
                continue;
            }
            if index == 0 {
                self.set_var(var::PREVIOUS_PICTURES, self.var(var::PICTURES));
            } else {
                self.set_var(var::PREVIOUS_PICTURES + index, 255);
            }
            self.set_var(var::PICTURES + index, 255);
            let state = var::SLOT_STATES + index;
            if self.var(state) != 0 {
                self.keep_position(index);
                self.set_var(var::CHARACTERS_CHANGING, 1);
                let figure = &mut self.state.native.program.figures[index];
                figure.pair.swap(0, 1);
                figure.shown = false;
                self.set_var(state, 2);
            } else {
                self.set_var(var::POSITIONS + 2 * index + 1, 0);
                self.state.native.program.figures[index].name.clear();
                slots ^= 1 << index;
            }
        }
        if slots != 0 {
            self.set_var(var::CHANGED_SLOTS, slots);
            self.state.run.at = begin.clone();
        } else {
            for figure in &mut self.state.native.program.figures[..3] {
                figure.name.clear();
            }
        }
        Ok(Some(Stop::Delay(1)))
    }

    /// `0x41fd70`: the look is on unless flag 512 is off, whatever the operand says.
    fn three_characters(
        &mut self,
        args: &Args,
        begin: &Position,
        scripts: &dyn Scripts,
    ) -> Result<Option<Stop>> {
        if self.var(var::CHARACTERS_CHANGING) != 0 {
            return self.again(begin);
        }
        let names = [
            self.file_arg(args, 0)?.0,
            self.file_arg(args, 1)?.0,
            self.file_arg(args, 2)?.0,
        ];
        let mut xs = [0; 3];
        for (at, x) in xs.iter_mut().enumerate() {
            *x = 800 * args.value(3 + at, &mut self.state)? / 640;
        }
        args.value(6, &mut self.state)?;
        self.set_var(var::CHARACTER_LOOK, i32::from(self.flag(512)));
        let mut changed = 0;
        for index in 0..3 {
            if self.same_figure(index, &names[index]) {
                continue;
            }
            self.keep_position(index);
            changed |= 1 << index;
            self.set_var(var::CHARACTERS_CHANGING, 1);
            self.set_var(var::POSITIONS + 2 * index, xs[index]);
            self.put_figure(index, &names[index], scripts)?;
            self.figure_shown(index);
        }
        if changed != 0 {
            self.set_var(var::CHANGED_SLOTS, changed);
            self.state.run.at = begin.clone();
        }
        Ok(Some(Stop::Delay(1)))
    }

    /// `0x424310`
    fn fourth_character(
        &mut self,
        args: &Args,
        begin: &Position,
        scripts: &dyn Scripts,
    ) -> Result<Option<Stop>> {
        if self.var(var::CHARACTERS_CHANGING) != 0 {
            return self.again(begin);
        }
        let (name, _) = self.file_arg(args, 0)?;
        if self.same_figure(3, &name) && self.state.native.program.figures[3].shown {
            return Ok(Some(Stop::Delay(1)));
        }
        self.put_figure(3, &name, scripts)?;
        if self.var(var::SPEAKER) == 2 && self.var(var::BOX_SHOWN) != 0 {
            self.set_var(var::CHANGED_SLOTS, 8);
            self.set_var(var::CHARACTERS_CHANGING, 1);
            self.set_var(var::CHARACTER_LOOK, 1);
            self.figure_shown(3);
            return self.again(begin);
        }
        Ok(None)
    }

    /// `0x422cf0`: the slots that a loaded game queued.
    fn show_queued(&mut self, begin: &Position, scripts: &dyn Scripts) -> Result<Option<Stop>> {
        if self.var(var::CHARACTERS_CHANGING) != 0 {
            return self.again(begin);
        }
        let mut changed = 0;
        for slot in 0..4 {
            let name = std::mem::take(&mut self.state.native.program.figures[slot].queued);
            if name.is_empty() {
                continue;
            }
            if slot < 3 {
                changed |= 1 << slot;
                self.set_var(var::CHARACTERS_CHANGING, 1);
                self.set_var(var::CHARACTER_LOOK, 1);
            } else {
                self.set_var(var::SLOT_STATES + 3, 0);
            }
            self.put_figure(slot, &name, scripts)?;
            if slot < 3 {
                self.figure_shown(slot);
            }
        }
        if !self.flag(512) {
            self.set_var(var::CHARACTER_LOOK, 0);
        }
        if changed != 0 {
            self.set_var(var::CHANGED_SLOTS, changed);
            self.state.run.at = begin.clone();
        }
        Ok(Some(Stop::Delay(1)))
    }

    /// `0x422b00`: the background that a loaded game queued.
    fn show_queued_background(
        &mut self,
        begin: &Position,
        scripts: &dyn Scripts,
    ) -> Result<Option<Stop>> {
        if self.var(var::CHANGING) != 0 {
            return self.again(begin);
        }
        let name = std::mem::take(&mut self.state.native.program.queued_background);
        if name.is_empty() {
            return Ok(None);
        }
        let file = format!("{name}.cps");
        let program = &mut self.state.native.program;
        program.background_file = file.clone();
        program.background = name;
        self.set_var(var::CHANGING, 1);
        self.set_var(var::LOOK, if self.flag(512) { 0 } else { 6 });
        self.set_var(var::TIME, 2);
        let id = self.swap_backgrounds();
        self.set_var(var::RESTORED, id);
        match self.var(var::BACKGROUND_KIND) {
            0 => self.new_surface(id, 800, 600),
            1 => {
                self.new_surface(id, 800, 600);
                self.fill_rect(id, None, [255, 255, 255]);
            }
            2 => {
                let view: Vec<i32> = (0..4).map(|at| self.var(var::VIEW + at)).collect();
                if view == [0, 0, 800, 600] {
                    self.load_picture(id, 1, &file, scripts)?;
                } else {
                    self.load_part(id, &file, [view[0], view[1], view[2], view[3]], scripts)?;
                }
            }
            3 => {
                self.new_surface(id, 800, 600);
                self.fill_rect(id, None, [255, 0, 0]);
            }
            _ => {}
        }
        self.again(begin)
    }

    /// `0x420210`
    fn close_text_box(&mut self, begin: &Position) -> Result<Option<Stop>> {
        let changing = self.var(var::BOX_CHANGING) != 0;
        let program = &mut self.state.native.program;
        if changing {
            program.box_step = 1;
        } else if program.settle != 0 {
            program.settle -= 1;
        } else if program.box_step != 0 {
            program.box_step = 0;
            if self.var(515) == 2 {
                self.set_var(515, 0);
            }
        } else if self.var(var::BOX_SHOWN) != 0 {
            if self.var(515) == 4 {
                self.set_var(515, 2);
            }
            let program = &mut self.state.native.program;
            program.settle = 5;
            program.box_step = 3;
            self.set_var(var::PREVIOUS_PICTURES - 1, 255);
            self.set_var(var::PREVIOUS_PICTURES + 3, 255);
            self.set_var(var::BOX_SHOWN, 0);
            self.set_var(var::BOX_CHANGING, 1);
        } else {
            return Ok(Some(Stop::Delay(1)));
        }
        self.again(begin)
    }

    /// 0x4202e0. The host redraws the text layer from the current page.
    fn open_text_box(&mut self, begin: &Position) -> Result<Option<Stop>> {
        if self.var(var::BOX_CHANGING) != 0 {
            self.state.native.program.box_step = 1;
            return self.again(begin);
        }
        if self.state.native.program.box_step != 0 {
            self.state.native.program.box_step = 0;
            return self.again(begin);
        }
        if self.var(var::BOX_SHOWN) != 0 {
            return Ok(None);
        }
        let speaker = self.var(var::SPEAKER);
        if self.var(515) != 0 || speaker != 2 {
            self.set_var(515, 0);
            self.state.native.program.figures[3].shown = false;
        } else if self.state.native.program.figures[3].shown {
            self.set_var(515, 1);
            if self.var(var::PREVIOUS_PICTURES - 1) == 255 {
                self.set_var(var::PREVIOUS_PICTURES - 1, self.var(var::SPEAKER_PICTURE));
            }
        }
        self.set_var(var::BOX_SHOWN, 1);
        self.set_var(var::BOX_CHANGING, 1);
        self.set_var(var::SPEAKER_SHOWN, speaker);
        self.again(begin)
    }
}

impl Machine {
    /// `0x421200`: the calendar page `cal_000.cps`, then the day's page, then black.
    fn calendar(
        &mut self,
        args: &Args,
        begin: &Position,
        scripts: &dyn Scripts,
    ) -> Result<Option<Stop>> {
        if self.var(var::CHANGING) != 0 {
            return self.again(begin);
        }
        let step = self.var(var::CALENDAR) as u32;
        let skipping = self.var(var::SKIP) != 0 || self.buttons & 0x10 != 0;
        // A page stays 80 ticks unless skipped, but at least 3.
        let waits = |step: u32| !skipping || step < 3;
        let blacken = match step {
            0 => false,
            1..80 if waits(step) => {
                self.set_var(var::CALENDAR, step as i32 + 1);
                return self.again(begin);
            }
            1..80 => false,
            80..100 => false,
            100..180 if waits(step) => {
                self.set_var(var::CALENDAR, step as i32 + 1);
                return self.again(begin);
            }
            _ => (100..200).contains(&step),
        };
        if blacken {
            self.set_var(var::CHANGING, 1);
            self.set_var(var::BACKGROUND_KIND, 0);
            self.set_var(var::LOOK, if self.flag(512) { 0 } else { 6 });
            self.set_var(var::TIME, 1);
            self.set_var(var::SCROLL_EDGES, 0);
            let id = self.swap_backgrounds();
            self.new_surface(id, 800, 600);
            self.fill_rect(id, None, [0; 3]);
            let program = &mut self.state.native.program;
            program.background_file.clear();
            program.background.clear();
            self.set_var(var::CALENDAR, 200);
            return self.again(begin);
        }
        if step != 0 && step < 100 {
            self.set_var(var::CALENDAR, 100);
        }
        let (name, attributes) = self.file_arg(args, 0)?;
        self.state.native.program.attributes = attributes;
        match self.var(var::CALENDAR) {
            200 => {
                self.set_var(var::CALENDAR, 0);
                return Ok(Some(Stop::Delay(1)));
            }
            // `lstrcatA`: the page's name goes after what the last change left.
            0 => {
                self.state
                    .native
                    .program
                    .background_file
                    .push_str("cal_000.cps");
                self.set_var(var::CALENDAR, 1);
            }
            // 0x416730 changes the date card.
            100 => self.state.native.program.background_file = format!("{name}.cps"),
            _ => {}
        }
        self.set_var(var::CHANGING, 1);
        self.set_var(var::BACKGROUND_KIND, 2);
        self.set_var(var::LOOK, if self.flag(512) { 0 } else { 6 });
        self.set_var(var::TIME, 1);
        self.set_var(var::SCROLL_EDGES, 0);
        let id = self.swap_backgrounds();
        let file = self.state.native.program.background_file.clone();
        self.load_picture(id, 1, &file, scripts)?;
        let first = self.state.native.program.figures[0].pair[0];
        self.drop_surface(CHARACTER_SURFACES[first]);
        self.drop_figures(None);
        self.again(begin)
    }

    /// `0x4215c0`: month and day from `tm_num.cps` onto `tm_base.cps`.
    fn clock(&mut self, month: i32, day: i32, scripts: &dyn Scripts) -> Result<()> {
        self.set_var(var::CLOCK, month);
        self.set_var(var::CLOCK + 1, day);
        self.load_picture(70, 3, "tm_num.cps", scripts)?;
        self.rect_cells(70, &CLOCK_CELLS);
        self.load_picture(71, 3, "tm_base.cps", scripts)?;
        let mut blend = |rect: [i32; 4], x: i32| {
            let op = SurfaceOp::Blend {
                from: 70,
                rect,
                to: 71,
                at: [x, 12],
            };
            self.events.push(Event::Surface(op));
        };
        let (half, mut hour) = if (month as u32) < 12 {
            (264, month)
        } else {
            (320, month - 12)
        };
        blend([half, 0, 49, 48], 24);
        if hour > 9 {
            blend([24, 0, 24, 48], 72);
            hour -= 10;
        }
        blend([24 * hour, 0, 24, 48], 96);
        let day = day as u32;
        blend([24 * (day / 10) as i32, 0, 24, 48], 135);
        blend([24 * (day % 10) as i32, 0, 24, 48], 159);
        self.set_var(var::CLOCK_SHOWN, 1);
        Ok(())
    }

    /// `0x421830`: the falling sparks of the title and where they start.
    fn particle(&mut self, kind: i32) -> Result<()> {
        match kind {
            0 | 1 => {
                let areas = if kind == 0 {
                    &PARTICLE_AREAS[..5]
                } else {
                    &PARTICLE_AREAS[5..]
                };
                let (x, y) = loop {
                    let x = self.state.random(800)?;
                    let y = self.state.random(600)?;
                    let inside = |[left, top, right, bottom]: &[i32; 4]| {
                        *left <= x && x < *right && *top <= y && y < *bottom
                    };
                    if areas.iter().any(inside) {
                        break (x, y);
                    }
                };
                let dx = (self.state.random(0x2000)? - 4096) << 8;
                let dy = (self.state.random(0x2000)? - 4096) << 8;
                let run = &mut self.state.run;
                run.set(field::X, x << 16);
                run.set(field::Y, y << 16);
                run.set(91, dx);
                run.set(92, dy);
                run.set(85, if kind == 0 { 34_734_080 } else { 20_971_520 });
                run.set(field::ORDER, 222);
                run.set(93, 0);
            }
            10 | 11 => {
                let owner = self.state.run.field(field::RESULT);
                let index = self.state.other(owner.wrapping_neg())?.field(85);
                let table: &[[i32; 2]] = if kind == 10 { &SPARKS } else { &SECOND_SPARKS };
                let [x, y] = *usize::try_from(index)
                    .ok()
                    .and_then(|at| table.get(at))
                    .with_context(|| format!("KID spark {index} of 0x421830"))?;
                self.state.run.set(field::X, (x - 16) << 16);
                self.state.run.set(field::Y, (y - 16) << 16);
            }
            100 => {
                let run = &mut self.state.run;
                let fall = run.field(92);
                run.set(field::Y, run.field(field::Y).wrapping_add(fall));
                let side = run.field(93);
                let speed = run.field(91);
                if side != 0 {
                    run.set(field::X, run.field(field::X).wrapping_add(speed));
                    let speed = side.wrapping_add(speed);
                    run.set(91, speed);
                    run.set(field::ORDER, if speed <= 0 { 221 } else { 223 });
                    let side = if run.field(field::X) > run.field(85) {
                        -0x10000
                    } else {
                        0x10000
                    };
                    run.set(92, fall - 0x10000);
                    run.set(93, side);
                } else if !(-0xffff..0x10000).contains(&speed) {
                    run.set(field::X, run.field(field::X).wrapping_add(speed));
                    run.set(92, fall - 0x10000);
                    run.set(91, speed - speed / 4);
                } else {
                    run.set(91, 0);
                    let side = if run.field(field::X) > run.field(85) {
                        -0x20000
                    } else {
                        0x20000
                    };
                    run.set(92, fall - 0x10000);
                    run.set(93, side);
                }
            }
            101 => {
                let order = self.state.run.field(field::ORDER);
                if (self.flag(319) || self.flag(320)) && order < 100 {
                    self.state.run.set(field::ORDER, order + 180);
                }
                let order = self.state.run.field(field::ORDER);
                if !self.flag(318) && order > 100 {
                    self.state.run.set(field::ORDER, order - 180);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// `0x4230c0`. Every cursor move also notes the time in `dword_7b033c`
    /// (`0x428040`), which nothing in the routines reads.
    fn title_menu(&mut self, code: i32, scripts: &dyn Scripts) -> Result<()> {
        const PICTURE: i32 = 64 << 16;
        let [x, y] = self.pointer;
        let keyboard = x == 2000;
        match code {
            0 => {
                for at in 0..5 {
                    self.set_field_of(
                        var::MENU_THREADS + at,
                        field::PICTURE,
                        PICTURE + 2 * at as i32,
                    )?;
                }
                self.state.native.program.menu = [true; 6];
                self.set_var(var::RESULT, i32::from(keyboard));
            }
            1 => {
                let open = [
                    self.var(1013) != 0,
                    self.var(1010) != 0,
                    self.var(1009) != 0,
                    true,
                    true,
                    self.var(1013) != 0,
                ];
                for (at, open) in open.into_iter().enumerate() {
                    let cell = if open { 10 + 2 * at as i32 } else { 22 };
                    self.set_field_of(var::MENU_THREADS + at, field::PICTURE, PICTURE + cell)?;
                }
                self.state.native.program.menu = open;
                self.set_var(var::RESULT, i32::from(keyboard));
            }
            2 => self.save_menu_cursor(),
            3 => self.state.memory[370..374].fill(0),
            10 | 100 => {
                let count = if code == 10 { 5 } else { 6 };
                let menu = self.state.native.program.menu;
                let open = |cursor: i32| menu[cursor as usize - 1];
                if keyboard {
                    let mut cursor = self.var(var::RESULT);
                    if self.buttons & 4 != 0 {
                        loop {
                            cursor = if cursor <= 1 { count } else { cursor - 1 };
                            if open(cursor) {
                                break;
                            }
                        }
                    }
                    if self.buttons & 8 != 0 {
                        loop {
                            cursor = if cursor >= count { 1 } else { cursor + 1 };
                            if open(cursor) {
                                break;
                            }
                        }
                    }
                    self.set_var(var::RESULT, cursor);
                    return Ok(());
                }
                self.state.native.program.pointer_seen = [x, y];
                self.set_var(var::RESULT, 0);
                let mut found = 0;
                for at in 0..count as usize {
                    let left = self.field_of(var::MENU_THREADS + at, field::X)? >> 16;
                    let top = self.field_of(var::MENU_THREADS + at, field::Y)? >> 16;
                    if (left..left + 244).contains(&x)
                        && (top..top + 38).contains(&y)
                        && self.pixel(64, x - left, y - top, scripts)? != 0xff00
                    {
                        found = at as i32 + 1;
                        break;
                    }
                }
                if found != 0 && !open(found) {
                    found = 0;
                }
                self.set_var(var::RESULT, found);
            }
            101 => {
                for at in 0..5 {
                    self.set_field_of(
                        var::MENU_THREADS + at,
                        field::PICTURE,
                        PICTURE + 2 * at as i32,
                    )?;
                }
                let cursor = self.var(var::RESULT);
                if cursor != 0 {
                    self.next_cell(cursor)?;
                }
            }
            102 => {
                let menu = self.state.native.program.menu;
                for at in 0..6 {
                    if menu[at] || at == 3 || at == 4 {
                        self.set_field_of(
                            var::MENU_THREADS + at,
                            field::PICTURE,
                            PICTURE + 10 + 2 * at as i32,
                        )?;
                    }
                }
                let cursor = self.var(var::RESULT);
                if cursor != 0 && menu.get(cursor as usize - 1) == Some(&true) {
                    self.next_cell(cursor)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The highlighted cell of title menu button `cursor`.
    fn next_cell(&mut self, cursor: i32) -> Result<()> {
        let variable = usize::try_from(var::MENU_THREADS as i32 - 1 + cursor)?;
        let picture = self.field_of(variable, field::PICTURE)?;
        self.set_field_of(variable, field::PICTURE, picture + 1)
    }

    /// `0x410800`: the cursor of the six buttons of the saved games menu.
    fn save_menu_cursor(&mut self) {
        let [x, y] = self.pointer;
        let mut cursor = if (76..326).contains(&x) && (264..552).contains(&y) {
            (y - 264) / 48 + 1
        } else if y == 2000 {
            self.var(var::RESULT)
        } else {
            0
        };
        if self.buttons & 4 != 0 {
            cursor = if cursor <= 1 { 6 } else { cursor - 1 };
        }
        if self.buttons & 8 != 0 {
            cursor = if cursor >= 6 { 1 } else { cursor + 1 };
        }
        self.set_var(var::RESULT, cursor);
    }

    /// `0x42ce00`: a pixel of a surface, 0 outside it.
    fn pixel(&self, id: i32, x: i32, y: i32, scripts: &dyn Scripts) -> Result<u32> {
        let surface = self
            .state
            .native
            .surfaces
            .get(&id)
            .with_context(|| format!("KID surface {id} for a pixel"))?;
        if x < 0 || y < 0 || x >= surface.width || y >= surface.height {
            return Ok(0);
        }
        let (archive, name) = self
            .state
            .native
            .sources
            .get(&id)
            .with_context(|| format!("KID surface {id} has no picture to test"))?;
        scripts.picture_pixel(*archive, name, x as u32, y as u32)
    }

    /// `0x4236e0`: the text box threads (variables 101 to 103) fade with the running
    /// thread's parameter.
    fn text_box_look(&mut self, code: i32, scripts: &dyn Scripts) -> Result<()> {
        const SHOWN: i32 = 0x2000_8000;
        const FADED: i32 = 0x2001_0000;
        const CLIPPED: i32 = 0x2000_1000;
        let alpha = self.var(var::BOX_ALPHA);
        let parameter = self.state.run.field(field::PARAMETER);
        let scaled = |level: i32| ((alpha as u32).wrapping_mul(level as u32) / 255) as i32;
        match code {
            0..=2 => self.options(code, scripts)?,
            3 => {
                self.set_field_of(var::BOX_THREADS, field::FLAGS, SHOWN)?;
                self.set_field_of(var::BOX_THREADS + 2, field::FLAGS, CLIPPED)?;
                if (alpha as u32) < 255 {
                    self.set_field_of(var::BOX_THREADS + 1, field::PARAMETER, alpha)?;
                    self.set_field_of(var::BOX_THREADS + 1, field::FLAGS, FADED)?;
                } else {
                    self.set_field_of(var::BOX_THREADS + 1, field::FLAGS, SHOWN)?;
                }
            }
            4 => {
                for at in 0..2 {
                    self.set_field_of(var::BOX_THREADS + at, field::PARAMETER, scaled(parameter))?;
                    self.set_field_of(var::BOX_THREADS + at, field::FLAGS, FADED)?;
                }
                self.set_field_of(var::BOX_THREADS + 2, field::FLAGS, CLIPPED)?;
            }
            5 if parameter as u32 <= 64 => {
                for at in 0..3 {
                    self.set_field_of(var::BOX_THREADS + at, field::FLAGS, 0)?;
                }
                let color = self.var(var::MESSAGE_COLOR);
                if let 0..=2 = color {
                    self.load_picture(40, 3, &format!("messwin0{color}.cps"), scripts)?;
                }
                self.grid(40, 800, 184);
            }
            5 => {
                for at in 0..3 {
                    self.set_field_of(
                        var::BOX_THREADS + at,
                        field::PARAMETER,
                        scaled(parameter - 64),
                    )?;
                    self.set_field_of(var::BOX_THREADS + at, field::FLAGS, FADED)?;
                }
            }
            6 => {
                self.keys.no_hold_skip = true;
                self.set_var(var::AUTO, 0);
                self.set_var(var::SKIP, 0);
                self.state.native.program.voices_off = false;
                self.set_var(396, 0);
            }
            _ => {}
        }
        Ok(())
    }

    /// `0x424dc0` and the text box routines: `messwin0N.cps` into surface 40, in rows
    /// of 800 by 184.
    fn message_window(&mut self, color: i32, scripts: &dyn Scripts) -> Result<()> {
        if let 0..=3 = color {
            self.load_picture(40, 3, &format!("messwin0{color}.cps"), scripts)?;
        }
        self.grid(40, 800, 184);
        Ok(())
    }

    /// `0x423a10`. Music that it starts plays once in the program; the player's
    /// music requests repeat.
    fn music_control(&mut self, args: &Args) -> Result<()> {
        match args.number(0)? {
            0 => {
                let track = args.value(1, &mut self.state)?;
                self.state.native.program.music = track;
                self.announce_music(track);
                self.play_music(track);
            }
            1 => {
                self.state.native.program.music = 255;
                self.events.push(Event::MusicStop);
            }
            // The track is loaded but waits for selector 3.
            2 => self.state.native.program.music = args.value(1, &mut self.state)?,
            3 => {
                let track = self.state.native.program.music;
                self.announce_music(track);
                self.play_music(track);
            }
            _ => {}
        }
        Ok(())
    }

    /// `0x424810`: the view of the background moves to a rectangle in steps of 5.
    fn zoom(
        &mut self,
        args: &Args,
        begin: &Position,
        scripts: &dyn Scripts,
    ) -> Result<Option<Stop>> {
        let mut rect = [0; 4];
        for (at, side) in rect.iter_mut().enumerate() {
            *side = args.value(at, &mut self.state)?;
        }
        let ticks = args.value(4, &mut self.state)?;
        self.state.native.program.zoom += 5;
        let step = self.state.native.program.zoom;
        if step as u32 > ticks as u32 || !self.flag(518) {
            self.state.native.program.zoom = 0;
            for (at, side) in rect.into_iter().enumerate() {
                self.set_var(var::VIEW + at, side);
            }
            return Ok(Some(Stop::Delay(1)));
        }
        let program = &mut self.state.native.program;
        if program.settle != 0 {
            program.settle -= 1;
            return Ok(Some(Stop::Delay(1)));
        }
        let name = program.background.clone();
        self.set_flag(317, false);
        self.set_var(var::TINT, tint_of(&name));
        let program = &mut self.state.native.program;
        program.change[0] = 6;
        let time = program.change[1];
        self.set_var(var::LOOK, 6);
        self.set_var(var::TIME, time);
        let id = self.swap_backgrounds();
        self.set_var(var::CHANGING, 1);
        self.set_var(var::BACKGROUND_KIND, 2);
        self.set_var(var::SCROLL_EDGES, 0);
        let mut view = [0; 4];
        for (at, side) in view.iter_mut().enumerate() {
            let from = self.var(var::VIEW + at);
            *side = from + step * (rect[at] - from) / ticks;
        }
        self.load_part(id, &format!("{name}.cps"), view, scripts)?;
        if self.var(var::BACKGROUND_KEEPS) == 0 {
            self.drop_figures(Some(1));
        }
        self.set_var(var::BACKGROUND_KEEPS, 0);
        self.again(begin)
    }

    /// `0x424ca0`: a flash over surface 87 for some ticks.
    fn flash(&mut self, args: &Args, begin: &Position) -> Result<Option<Stop>> {
        self.set_flag(336, true);
        let flash = self.var(var::FLASH);
        if flash != 0 && (flash as u32) < 1000 {
            self.set_var(var::FLASH, flash - 1);
            if flash == 1 || self.var(var::FAST) == 1 {
                self.set_var(var::FLASH, 1);
                args.value(0, &mut self.state)?;
                args.value(1, &mut self.state)?;
                return Ok(Some(Stop::Delay(1)));
            }
        } else if flash as u32 >= 10_000 {
            self.set_var(var::FLASH, flash - 1);
        } else {
            let ticks = args.value(0, &mut self.state)?;
            let white = args.value(1, &mut self.state)?;
            self.set_var(var::FLASH_WHITE, white);
            self.set_var(var::FLASH, if ticks == 0 { 1 } else { ticks + 1 });
            self.new_surface(87, 800, 600);
            if white != 0 {
                self.fill_rect(87, None, [255, 255, 255]);
            }
        }
        self.again(begin)
    }

    /// The caption and cursor are separate threads. A second call can add the
    /// other row without cancelling the first one.
    pub(super) fn map_start(&mut self, number: i32, native: bool) -> Result<()> {
        if number == 49 {
            self.set_flag(335, true);
            self.set_var(534, 49);
            return Ok(());
        }
        let row = self.var(581);
        if (0..=1).contains(&row) {
            let at = 582 + row as usize * 4;
            let index = self.var(at);
            let [x, y] = crate::map::location(index)?;
            self.set_var(at + 1, 0x440000 + index);
            self.set_var(at + 2, x - 5);
            self.set_var(at + 3, y);
            if native && (row != 0 || index != 19) {
                for id in [0, 1] {
                    if self.state.native.surfaces.contains_key(&id) {
                        self.events.push(Event::Surface(SurfaceOp::MapLeader {
                            id,
                            row: row as u8,
                            index: index as u8,
                        }));
                    }
                }
            }
        }
        self.set_flag(334, true);
        self.set_var(532, 48);
        if native {
            self.set_field_of(20, field::FLAGS, 0x20400000)?;
        }
        Ok(())
    }

    pub(super) fn map_stop(&mut self) {
        // The packed caption codes also identify which rows are live on restore.
        for at in [583, 587] {
            self.set_var(at, 0);
        }
        self.set_flag(334, false);
        self.set_flag(335, false);
        self.set_var(532, 0);
        self.set_var(534, 0);
    }

    /// `0x4217c0` through the table at `0x44d378`.
    pub(super) fn effect_start(&mut self, number: i32, scripts: &dyn Scripts) -> Result<()> {
        match number {
            // `0x425340`, `0x425370`, `0x4253a0`
            0..=6 => {
                if self.flag(0x201) {
                    self.set_flag(0x13c, true);
                    self.set_flag(
                        match number {
                            0 | 1 | 4 => 0x13b,
                            2 | 5 => 0x13a,
                            _ => 0x139,
                        },
                        true,
                    );
                }
            }
            // 0x4217c0 advances the PC before calling the empty subroutine.
            7 | 11 | 25 | 37 => {}
            // `0x4253d0`, `0x425410`, `0x425450`
            8..=14 => {
                if self.flag(0x201) {
                    self.set_flag(0x138, true);
                    self.set_flag([0x139, 0x13b, 0x13a][((number - 8) % 4) as usize], true);
                }
                self.set_var(534, 12 + (number - 8) % 4);
            }
            // `0x425490` to `0x425610`
            15..=18 => {
                if self.flag(0x205) {
                    let file = if number < 17 {
                        "sakura2.cps"
                    } else {
                        "sakura.cps"
                    };
                    self.load_picture(82, 3, file, scripts)?;
                    self.set_flag(if number % 2 == 1 { 0x12c } else { 0x12d }, true);
                    self.grid(82, 24, 24);
                }
                self.set_var(532, number);
            }
            // `0x425690` to `0x425860`
            19..=24 => {
                if self.flag(0x204) {
                    let loads: &[(i32, &str, i32)] = match number {
                        19 => &[(69, "fog2.cps", 0x12f)],
                        20 => &[(69, "fog3.cps", 0x12f)],
                        21 => &[(68, "fog5.cps", 0x130)],
                        22 => &[(69, "fog1.cps", 0x12f)],
                        23 => &[(69, "fog3.cps", 0x12f), (68, "fog4.cps", 0x130)],
                        _ => &[(68, "fog2.cps", 0x130)],
                    };
                    for (id, file, _) in loads {
                        self.load_picture(*id, 3, file, scripts)?;
                    }
                    for (_, _, flag) in loads {
                        self.set_flag(*flag, true);
                    }
                }
                self.set_var(533, number);
            }
            // `0x4258b0`
            26 => {
                if self.flag(0x205) {
                    self.load_picture(82, 3, "rain.cps", scripts)?;
                    self.set_flag(0x133, true);
                    self.grid(82, 16, 32);
                } else {
                    self.set_flag(0x133, false);
                }
                self.set_var(534, 26);
            }
            // `0x425950` to `0x425b30`
            27..=30 => {
                let (file, flag) = match number {
                    27 => ("komore_lm.cps", 0x135),
                    28 => ("komore_rm.cps", 0x134),
                    29 => ("komore_ly.cps", 0x135),
                    _ => ("komore_ry.cps", 0x134),
                };
                if self.flag(0x202) {
                    self.load_picture(68, 3, file, scripts)?;
                    self.set_flag(flag, true);
                    self.grid(68, 320, 448);
                } else {
                    self.set_flag(flag, false);
                }
                self.set_var(532, number);
            }
            // `0x425bd0`
            31 => {
                self.load_picture(69, 3, "light.cps", scripts)?;
                self.set_flag(0x136, true);
                self.rect_cells(69, &LIGHT_CELLS);
            }
            // `0x425c30`
            32 => {
                self.load_picture(90, 3, "filter2.cps", scripts)?;
                self.set_flag(0x137, true);
                self.set_var(85, 1);
                self.set_var(533, 32);
            }
            // `0x425d70`
            33 => {
                self.set_var(90, 0);
                self.load_picture(68, 3, "ball.cps", scripts)?;
                self.set_flag(0x13e, true);
                self.grid(68, 64, 64);
                self.set_var(532, 33);
            }
            // `0x425de0`, `0x425e00`
            34 | 35 => {
                self.set_flag(if number == 34 { 0x13f } else { 0x140 }, true);
                self.set_var(532, number);
            }
            // `0x425e20`
            36 => {
                self.load_picture(68, 3, "thunder.cps", scripts)?;
                self.set_flag(0x141, true);
                self.rect_cells(68, &THUNDER_CELLS);
                self.set_var(533, 36);
            }
            38 | 39 => {
                // 0x4264a0 and 0x4264c0 share the atlas built at 0x425e80.
                self.new_surface(68, 128, 32);
                self.grid(68, 32, 32);
                self.events.push(Event::Surface(SurfaceOp::Sparks));
                self.set_flag(if number == 38 { 323 } else { 324 }, true);
                self.set_var(533, number);
            }
            // `0x4264e0`
            40 => {
                if self.flag(0x201) {
                    self.set_flag(0x145, true);
                }
                self.set_var(534, 40);
            }
            // `0x426510`
            41 => {
                if self.flag(0x205) {
                    self.load_picture(82, 3, "snow.cps", scripts)?;
                    self.set_flag(0x146, true);
                    self.rect_cells(82, &SNOW_CELLS);
                }
                self.set_var(534, 41);
            }
            // `0x426580`
            42 => {
                self.load_picture(82, 3, "watage.cps", scripts)?;
                self.set_flag(0x148, true);
                self.rect_cells(82, &FLUFF_CELLS);
                self.set_var(534, 42);
            }
            // `0x4265e0`
            43 => {
                self.load_picture(69, 3, "star.cps", scripts)?;
                self.set_flag(0x149, true);
                self.rect_cells(69, &STAR_CELLS);
                self.set_var(533, 43);
            }
            // `0x425c80`
            44 => {
                self.new_surface(69, 800, 600);
                self.set_flag(0x14a, true);
                self.set_var(539, 44);
            }
            // `0x425cb0`, `0x425d10`: filled with the colour in a variable's bytes.
            45 | 46 => {
                if self.flag(0x203) {
                    let (id, color, flag) = if number == 45 {
                        (88, 592, 0x14b)
                    } else {
                        (89, 579, 0x14c)
                    };
                    self.new_surface(id, 800, 600);
                    let [r, g, b, _] = self.var(color).to_le_bytes();
                    self.fill_rect(id, None, [r, g, b]);
                    self.set_flag(flag, true);
                }
                if number == 45 {
                    self.set_var(533, 45);
                }
            }
            // `0x426640`
            47 => {
                self.load_picture(68, 3, "eye1.cps", scripts)?;
                self.load_picture(82, 3, "eye2.cps", scripts)?;
                self.set_flag(0x14d, true);
                self.grid(82, 800, 20);
                self.set_var(532, 47);
            }
            48 => {
                self.load_picture(68, 3, "map_coment.cps", scripts)?;
                self.grid(68, 320, 25);
                self.load_picture(82, 3, "map_cur.cps", scripts)?;
                self.map_start(number, true)?;
            }
            49 => {
                self.load_picture(82, 3, "map_root.cps", scripts)?;
                self.map_start(number, true)?;
            }
            _ => bail!("KID effect {number} is outside the table at 0x44d378"),
        }
        Ok(())
    }

    /// `0x4217f0` through the table at `0x44d328`.
    pub(super) fn effect_stop(&mut self, group: i32) -> Result<Option<Stop>> {
        let (flags, variables): (&[i32], &[usize]) = match group {
            // `0x426980`, `0x4269a0`, `0x4269d0`
            0..=2 => (&[0x12f], &[533]),
            3 => (&[0x12f, 0x130], &[533]),
            4 => {
                self.set_flag(0x130, false);
                self.set_var(533, 0);
                return Ok(Some(Stop::Delay(1)));
            }
            5 | 10 => return Ok(None),
            6 => (&[0x133], &[534]),
            7 => (&[0x134, 0x135], &[532]),
            // `0x426a50`
            8 => (
                &[
                    0x12f, 0x130, 0x134, 0x135, 0x133, 0x138, 0x139, 0x13a, 0x13b, 0x12c, 0x12d,
                    0x136, 0x13e, 0x13f, 0x140, 0x141, 0x142, 0x143, 0x144, 0x145, 0x146, 0x148,
                    0x149, 0x14a, 0x14b, 0x14c, 0x14d, 0x14e, 0x14f,
                ],
                &[532, 533, 534, 539],
            ),
            9 => (&[0x136], &[]),
            11 => (&[0x138, 0x139, 0x13a, 0x13b], &[534]),
            12 => (&[0x12c, 0x12d], &[532]),
            13 => (&[0x137, 0x14b, 0x14c], &[533]),
            14 => (&[0x146], &[534]),
            // `0x426cb0` also clears `Text+568` and `Text+569`, which the map uses.
            15 => (&[0x14e, 0x14f], &[532, 534]),
            16 => (&[0x14a], &[539]),
            _ => bail!("KID effect group {group} is outside the table at 0x44d328"),
        };
        for flag in flags {
            self.set_flag(*flag, false);
        }
        for at in variables {
            self.set_var(*at, 0);
        }
        Ok(None)
    }
}

impl Program {
    pub(super) fn save(&self, out: &mut super::Writer) {
        self.backgrounds.iter().for_each(|id| out.number(*id));
        out.text(&self.background);
        out.text(&self.background_file);
        out.text(&self.queued_background);
        out.number(self.attributes as i32);
        self.change.iter().for_each(|value| out.number(*value));
        out.number(self.settle);
        out.number(self.box_step);
        out.number(i32::from(self.asked));
        for figure in &self.figures {
            out.text(&figure.name);
            out.number(i32::from(figure.shown));
            figure.pair.iter().for_each(|at| out.number(*at as i32));
            out.text(&figure.queued);
        }
        for value in [
            self.music,
            self.music_state,
            self.music_fade,
            self.sound,
            self.sound_fade,
            self.voice_fade,
            i32::from(self.voices_off),
        ] {
            out.number(value);
        }
        out.option(self.movie.as_ref(), |out, name| out.text(name));
        out.number(self.text_colors.len() as i32);
        for (index, color) in &self.text_colors {
            out.number(*index);
            out.number(*color);
        }
        out.number(self.zoom);
        self.menu
            .iter()
            .for_each(|open| out.number(i32::from(*open)));
        self.pointer_seen
            .iter()
            .chain(&self.movie_data)
            .for_each(|value| out.number(*value));
        out.number(self.first_option);
        out.number(self.screen_threads.len() as i32);
        for (slot, handle) in &self.screen_threads {
            out.number(*slot);
            out.number(*handle);
        }
    }

    pub(super) fn load(input: &mut super::Reader) -> Result<Self> {
        let mut program = Self::default();
        for id in &mut program.backgrounds {
            *id = input.number()?;
        }
        program.background = input.text()?;
        program.background_file = input.text()?;
        program.queued_background = input.text()?;
        program.attributes = input.number()? as u32;
        for value in &mut program.change {
            *value = input.number()?;
        }
        program.settle = input.number()?;
        program.box_step = input.number()?;
        program.asked = input.number()? != 0;
        for figure in &mut program.figures {
            figure.name = input.text()?;
            figure.shown = input.number()? != 0;
            for at in &mut figure.pair {
                *at = usize::try_from(input.number()?)
                    .ok()
                    .filter(|at| *at < CHARACTER_SURFACES.len())
                    .context("KID save has a bad character surface")?;
            }
            figure.queued = input.text()?;
        }
        for value in [
            &mut program.music,
            &mut program.music_state,
            &mut program.music_fade,
            &mut program.sound,
            &mut program.sound_fade,
            &mut program.voice_fade,
        ] {
            *value = input.number()?;
        }
        program.voices_off = input.number()? != 0;
        program.movie = input.option(|input| input.text())?;
        let count = usize::try_from(input.number()?)?;
        ensure!(count <= 256, "KID save has {count} text colours");
        for _ in 0..count {
            let index = input.number()?;
            program.text_colors.insert(index, input.number()?);
        }
        program.zoom = input.number()?;
        for open in &mut program.menu {
            *open = input.number()? != 0;
        }
        for value in program
            .pointer_seen
            .iter_mut()
            .chain(&mut program.movie_data)
        {
            *value = input.number()?;
        }
        program.first_option = input.number()?;
        let count = usize::try_from(input.number()?)?;
        ensure!(count <= 256, "KID save has {count} screen threads");
        for _ in 0..count {
            let slot = input.number()?;
            program.screen_threads.insert(slot, input.number()?);
        }
        Ok(program)
    }
}
