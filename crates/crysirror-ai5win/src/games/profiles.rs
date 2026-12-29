//! The profile of each title.

use super::remakes;
use crate::gfx::Depth;
use crate::memory::Layout;
use crate::profile::*;

const VGA: (i32, i32) = (640, 480);
const LOW: (i32, i32) = (640, 400);

const CLASSIC_FLAGS: Flags = Flags {
    reflector: 0,
    animation: 4,
    menu_return: 8,
    leave: 0x10,
    procedure: 0,
    log: 0x80,
    log_on: 0,
    log_text: 0,
    log_calls: 0,
    load_palette: 0x2000,
    save_palette: 0,
    palette_only: 0x8000,
    voice: 0x100,
    sound: ALWAYS,
    measure: 0,
    wait_release: ALWAYS,
};

/// A title of the first Windows engine, to which the others are compared.
fn classic(game: Game) -> Profile {
    Profile {
        game,
        family: game,
        generic: matches!(game, Game::Unknown(_)),
        depth: Depth::Indexed,
        code: Code::Classic,
        store: Store::Whole,
        fixed_random: false,
        layout: Layout::new(2048, 25, 62, 4096),
        words: WORDS_MASK,
        longs: LONGS_CLASSIC,
        flags: CLASSIC_FLAGS,
        surfaces: vec![LOW, LOW, (640, 768), (640, 768), (1280, 800)],
        view: LOW,
        column: 1,
        animation: Animation::S4,
        drawing: 10,
        sheet: 1,
        frame_ms: 16,
        shadow: Shadow::None,
        old_log: false,
        tables: false,
    }
}

/// Flags of the titles from 1999 to 2002.
const MODERN_FLAGS: Flags = Flags {
    reflector: 0,
    animation: 4,
    menu_return: 8,
    leave: 0x10,
    procedure: 0,
    log_on: 0x20,
    log_text: 0x40,
    log: 0x80,
    log_calls: 0x1000,
    load_palette: 0,
    save_palette: 0,
    palette_only: 0,
    voice: 0x100,
    sound: ALWAYS,
    measure: 0,
    wait_release: ALWAYS,
};

impl Profile {
    fn named(self, game: Game) -> Self {
        Self { game, ..self }
    }
    /// The profile of a title that is written after another one.
    fn of(self, game: Game) -> Self {
        Self {
            game,
            family: game,
            ..self
        }
    }
}

pub fn profile(game: Game) -> Profile {
    match game {
        Game::WordsWorth => Profile {
            animation: Animation::A8,
            drawing: 17,
            sheet: 7,
            surfaces: vec![VGA; 10],
            ..remake(game)
        },
        Game::Shangrlia | Game::Shangrlia2 => classic(game),
        Game::Unknown(Media::Gp4) => Profile {
            game,
            generic: true,
            ..profile(Game::Yuno)
        },
        Game::Yuno | Game::YunoEnglish => Profile {
            store: Store::Cut,
            layout: Layout::new(4096, 26, 161, 8192),
            flags: Flags {
                reflector: 2,
                ..CLASSIC_FLAGS
            },
            surfaces: vec![LOW, LOW, (640, 768), (640, 768), (1696, 720)],
            column: 8,
            drawing: 33,
            ..classic(game)
        },
        Game::Isaku => Profile {
            depth: Depth::High,
            code: Code::Usual,
            store: Store::Whole,
            layout: Layout::new(2048, 26, 61, 4096),
            words: WORDS,
            longs: LONGS,
            flags: Flags {
                animation: 4,
                menu_return: 8,
                leave: 0x10,
                procedure: 0x40,
                voice: 0x100,
                sound: 0x200,
                measure: 0x400,
                wait_release: 0x800,
                ..Flags::default()
            },
            surfaces: vec![
                VGA,
                (1000, 1750),
                VGA,
                VGA,
                VGA,
                VGA,
                (352, 32),
                (320, 32),
                VGA,
            ],
            view: VGA,
            animation: Animation::A,
            drawing: 17,
            ..classic(game)
        },
        Game::Doukyuusei => Profile {
            store: Store::Most,
            fixed_random: true,
            layout: Layout::new(4096, 26, 211, 8192),
            flags: Flags {
                animation: 4,
                menu_return: 8,
                leave: 0x10,
                log_on: 0x20,
                log_text: 0x40,
                log: 0x80,
                voice: 0x100,
                sound: 0x200,
                measure: 0x400,
                log_calls: 0x1000,
                wait_release: ALWAYS,
                ..Flags::default()
            },
            surfaces: vec![
                VGA,
                VGA,
                VGA,
                VGA,
                VGA,
                (992, 832),
                VGA,
                (640, 1280),
                VGA,
                (1280, 1280),
                (264, 532),
                (2672, 480),
            ],
            sheet: 9,
            ..profile(Game::Isaku)
        }
        .of(game),
        Game::Doukyuusei2 | Game::Kakyuusei => {
            let first = game == Game::Doukyuusei2;
            Profile {
                code: Code::Usual,
                store: if first { Store::MostAt } else { Store::Whole },
                fixed_random: true,
                layout: if first {
                    Layout::new(2048, 28, 110, 4096)
                } else {
                    Layout::new(4096, 28, 210, 8192)
                },
                words: WORDS_DATES,
                longs: LONGS_DATES,
                flags: Flags {
                    load_palette: 1,
                    save_palette: 2,
                    animation: 4,
                    menu_return: 8,
                    leave: 0x10,
                    log_text: 0x40,
                    log: 0x80,
                    voice: 0x200,
                    log_on: 0x400,
                    sound: ALWAYS,
                    wait_release: ALWAYS,
                    ..Flags::default()
                },
                surfaces: if first {
                    vec![LOW, (640, 1800), LOW, LOW, LOW, (640, 2800)]
                } else {
                    vec![
                        LOW,
                        (2688, 864),
                        LOW,
                        LOW,
                        LOW,
                        LOW,
                        LOW,
                        (640, 896),
                        (640, 512),
                        (988, 1800),
                    ]
                },
                animation: Animation::A8,
                drawing: 17,
                shadow: Shadow::Close,
                old_log: true,
                ..classic(game)
            }
        }
        Game::AiShimai | Game::Elle | Game::Koihime | Game::Unknown(Media::G24) => {
            let wide = !matches!(game, Game::Elle | Game::Koihime);
            let generic = matches!(game, Game::Unknown(_));
            Profile {
                family: if generic { Game::AiShimai } else { game },
                generic,
                depth: if wide { Depth::True } else { Depth::High },
                // A title that is not known may have the longer list of words.
                layout: Layout::new(2048, if generic { 28 } else { 24 }, 62, 4096),
                words: if generic { WORDS } else { WORDS_MASK },
                flags: MODERN_FLAGS,
                surfaces: if wide {
                    vec![
                        VGA,
                        (640, 1280),
                        VGA,
                        VGA,
                        VGA,
                        VGA,
                        VGA,
                        (640, 512),
                        (864, 468),
                        (720, 680),
                        VGA,
                    ]
                } else {
                    vec![
                        VGA,
                        (1280, 1280),
                        VGA,
                        (640, 960),
                        VGA,
                        VGA,
                        VGA,
                        (640, 960),
                        (640, 960),
                        VGA,
                    ]
                },
                sheet: 1,
                ..profile(Game::Isaku)
            }
            .named(game)
        }
        // The animated edition differs only in how its archives are written.
        Game::KisakuAnimation => profile(Game::Unknown(Media::G24)).named(game),
        Game::Beyond | Game::AllStars => Profile {
            family: Game::Beyond,
            generic: game == Game::AllStars,
            layout: Layout::new(4096, 24, 61, 8192),
            words: WORDS_MASK,
            flags: Flags {
                measure: 0x400,
                ..MODERN_FLAGS
            },
            surfaces: vec![
                VGA,
                (1280, 1280),
                VGA,
                (640, 960),
                VGA,
                VGA,
                VGA,
                VGA,
                VGA,
                VGA,
                (768, 440),
                (472, 104),
                (32, 480),
                (640, 240),
                (320, 240),
            ],
            ..profile(Game::Isaku)
        }
        .named(game),
        Game::Yukinojou | Game::Yukinojou2 => {
            let first = game == Game::Yukinojou;
            let mut surfaces = vec![
                VGA,
                (640, 1440),
                VGA,
                (640, 960),
                (272, 184),
                (640, 700),
                VGA,
                VGA,
                (1264, 2068),
                VGA,
            ];
            if !first {
                (surfaces[4], surfaces[8]) = ((272, 208), (1144, 2380));
                surfaces.extend([(436, 368), (128, 384), (128, 384), (128, 384), (640, 984)]);
            }
            Profile {
                family: game,
                depth: Depth::True,
                code: if first { Code::Usual } else { Code::Marked },
                layout: Layout::new(4096, 24, 62, 8192),
                words: WORDS_MASK,
                flags: MODERN_FLAGS,
                surfaces,
                tables: !first,
                ..profile(Game::Isaku)
            }
            .named(game)
        }
        Game::RefrainBlue => Profile {
            family: game,
            depth: Depth::True,
            layout: Layout::new(4096, 24, 62, 8192),
            words: WORDS_MASK,
            flags: Flags {
                sound: 0,
                measure: 0x400,
                wait_release: 0x800,
                ..MODERN_FLAGS
            },
            surfaces: vec![
                VGA,
                (640, 1440),
                (2000, 2000),
                VGA,
                (320, 240),
                (320, 468),
                VGA,
                VGA,
                VGA,
                VGA,
                VGA,
            ],
            ..profile(Game::Isaku)
        }
        .named(game),
        Game::Datsuijan2 => {
            let (double, tall) = ((1280, 960), (640, 960));
            let mut layout = Layout::with_name(64, 4096, 24, 112, 0x1_2000);
            layout.heap = 0x12d0;
            Profile {
                family: game,
                layout,
                words: WORDS_MASK,
                longs: LONGS_MANY,
                flags: MODERN_FLAGS,
                surfaces: vec![
                    VGA,
                    VGA,
                    VGA,
                    VGA,
                    VGA,
                    double,
                    double,
                    tall,
                    tall,
                    tall,
                    tall,
                    (1280, 1440),
                    (640, 1920),
                    (640, 1520),
                    tall,
                    tall,
                ],
                animation: Animation::Many,
                sheet: 11,
                ..profile(Game::Isaku)
            }
            .named(game)
        }
        Game::Hyakki => {
            let mut surfaces = vec![VGA; 16];
            surfaces[1..4].copy_from_slice(&[(1152, 1368), (960, 480), (1760, 480)]);
            (surfaces[10], surfaces[13]) = ((1216, 2732), (1280, 1920));
            Profile {
                family: game,
                code: Code::Stacked,
                layout: Layout::new(4096, 26, 61, 8192),
                longs: LONGS_MANY,
                flags: Flags {
                    animation: 2,
                    menu_return: 4,
                    leave: 8,
                    log_on: 0x10,
                    log_text: 0x20,
                    log: 0x40,
                    log_calls: 0x80,
                    voice: ALWAYS,
                    ..MODERN_FLAGS
                },
                surfaces,
                animation: Animation::Many,
                sheet: 11,
                tables: true,
                ..profile(Game::Isaku)
            }
            .named(game)
        }
        g if g.is_remake() => remake(g),
        g if g.is_aiwin() => aiwin(g),
        Game::Unknown(Media::Gp8) => Profile {
            game,
            generic: true,
            ..profile(Game::Doukyuusei2)
        },
        Game::Unknown(Media::G16) => Profile {
            game,
            generic: true,
            ..profile(Game::Isaku)
        },
        _ => Profile {
            view: VGA,
            ..classic(game)
        },
    }
}

fn remake(game: Game) -> Profile {
    const BIG: (i32, i32) = (800, 600);
    let (view, flags, size) = match game {
        Game::DragonKnight4 => (BIG, 0x2000, 0x3000),
        Game::Datsuijan3 => (BIG, 0x2000, 0x4000),
        Game::HanaToHebi => (VGA, 0x2000, 0x4000),
        Game::Kakyuusei2 | Game::RaimuiroRyuukitanX => (VGA, 0x6000, 0x8000),
        _ => (VGA, 0x1000, 0x2000),
    };
    let surfaces = if game == Game::Doukyuusei2008 {
        vec![
            VGA,
            VGA,
            BIG,
            VGA,
            (992, 816),
            VGA,
            VGA,
            (1280, 1280),
            (72, 74),
            BIG,
            VGA,
            VGA,
        ]
    } else {
        let atlas = if game == Game::DragonKnight4 {
            // TITLE_P.MMO keeps its buttons below the two logo rows.
            (992, 1648)
        } else {
            (992, 816)
        };
        let all = [
            VGA,
            VGA,
            (1920, 600),
            BIG,
            atlas,
            BIG,
            BIG,
            (1920, 1280),
            VGA,
            BIG,
            BIG,
            BIG,
            VGA,
            VGA,
            VGA,
            VGA,
        ];
        all.map(|(w, h)| (w.max(view.0), h.max(view.1))).to_vec()
    };
    let mut layout = Layout::new(flags, 26, 11, size);
    layout.heap += remakes::MORE_WORDS;
    Profile {
        family: game,
        depth: Depth::Alpha,
        code: Code::Remake,
        store: Store::MostAt,
        layout,
        words: WORDS_SHORT,
        longs: LONGS_2008,
        flags: Flags {
            animation: 2,
            menu_return: 4,
            leave: 8,
            voice: ALWAYS,
            sound: ALWAYS,
            wait_release: ALWAYS,
            ..Flags::default()
        },
        surfaces,
        view,
        animation: Animation::Remake,
        drawing: 28,
        sheet: 7,
        tables: true,
        ..classic(game)
    }
}

fn aiwin(game: Game) -> Profile {
    const SHEET: (i32, i32) = (1280, 1280);
    let first = matches!(game, Game::Shuusaku | Game::Unknown(_));
    let (words, size) = if first { (500, 3736) } else { (1024, 0x4000) };
    let longs = 32;
    let flags = longs + 26 * 4 + words * 2;
    let end = flags + 2500;
    let layout = Layout {
        name: 32,
        flags,
        flag_count: 2500,
        pointer: None,
        words: longs + 26 * 4,
        longs,
        // The system words of the first title are not in a save.
        system_words: if first { size } else { end },
        system_longs: 0,
        heap: if first { end } else { 0x1400 },
        size,
    };
    let mut surfaces = vec![(640, 960); 14];
    if first {
        surfaces = [1200, 560, 480, 480, 480, 1200, 2040, 1480, 480]
            .map(|h| (640, h))
            .to_vec();
    } else {
        (surfaces[0], surfaces[1], surfaces[7]) = (VGA, SHEET, SHEET);
    }
    let family = match game {
        Game::Unknown(_) => Game::Shuusaku,
        Game::Hagesaku => Game::Kisaku,
        g => g,
    };
    Profile {
        family,
        depth: match family {
            Game::Shuusaku => Depth::Indexed,
            Game::Kisaku => Depth::High,
            _ => Depth::Alpha,
        },
        code: Code::Aiwin,
        layout,
        words: WORDS_AIWIN,
        longs: NO_LONGS,
        flags: Flags {
            animation: ALWAYS,
            voice: ALWAYS,
            sound: ALWAYS,
            wait_release: ALWAYS,
            load_palette: if first { 1 } else { 0 },
            ..Flags::default()
        },
        surfaces,
        view: VGA,
        animation: if first { Animation::A8 } else { Animation::A },
        drawing: 17,
        frame_ms: 20,
        shadow: Shadow::Far,
        ..classic(game)
    }
}

/// 野々村病院の人々 before its remake. Its pictures tell which engine drew it,
/// while its scripts are already like those of the remakes.
pub fn nonomura(media: Media) -> Profile {
    let base = match media {
        Media::Gp4 => profile(Game::Yuno),
        Media::G16 => profile(Game::Isaku),
        _ => profile(Game::Doukyuusei2),
    };
    let tall = |s: (i32, i32)| {
        if s == LOW && media != Media::Gp4 {
            VGA
        } else {
            s
        }
    };
    Profile {
        generic: true,
        code: Code::Subroutines,
        store: Store::Whole,
        fixed_random: false,
        layout: Layout::new(2048, 28, 110, 4096),
        words: WORDS,
        longs: LONGS,
        surfaces: base.surfaces.iter().map(|&s| tall(s)).collect(),
        view: tall(base.view),
        ..base
    }
    .named(Game::Nonomura)
}
