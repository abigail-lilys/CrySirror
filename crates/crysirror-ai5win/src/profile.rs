//! What differs between the titles, as data: how scripts are written, where
//! the variables are, how many surfaces there are, and what each flag does.

use crate::gfx::Depth;
use crate::memory::Layout;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Game {
    Yuno,
    YunoEnglish,
    Shangrlia,
    Shangrlia2,
    Isaku,
    Doukyuusei,
    Doukyuusei2,
    Kakyuusei,
    AiShimai,
    Beyond,
    AllStars,
    Elle,
    Koihime,
    Yukinojou,
    Yukinojou2,
    RefrainBlue,
    Datsuijan2,
    Hyakki,
    Shuusaku,
    Kisaku,
    KisakuAnimation,
    Hagesaku,
    Kawarazakike,
    /// The remakes from 2003 on, which share one engine.
    Doukyuusei2008,
    Nonomura2008,
    DragonKnight4,
    WordsWorth,
    Kakyuusei2,
    HanaToHebi,
    Datsuijan3,
    RaimuiroSenkitan,
    RaimuiroRyuukitanX,
    /// 野々村病院の人々 before its remake.
    Nonomura,
    /// A title that is not listed, by what its files hold.
    Unknown(Media),
}

/// The pictures of a title tell its generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Media {
    Gp4,
    Gp8,
    G16,
    G24,
    Aiwin,
}

/// Which numbers the statements and operators have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    Classic,
    Usual,
    /// With line marks and message places.
    Marked,
    /// With procedures that are put aside.
    Stacked,
    /// With arguments and subroutines.
    Subroutines,
    /// The same, with choices in groups.
    Remake,
    Aiwin,
}

/// What happens to a flag value that needs more than four bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Store {
    Whole,
    Cut,
    Most,
    /// The most where the flag is named in the code, whole elsewhere.
    MostAt,
}

/// No place for a variable.
pub const NONE: usize = usize::MAX;

/// Places of the system words.
#[derive(Clone, Copy, Debug)]
pub struct Words {
    pub heap: usize,
    pub surface: usize,
    pub flags: usize,
    pub cursor: usize,
    /// Left, top, right and bottom of the text.
    pub text: usize,
    pub pen: usize,
    pub back: usize,
    pub front: usize,
    pub number: usize,
    /// Width, height and weight.
    pub font: usize,
    pub weight: usize,
    pub char_space: usize,
    pub line_space: usize,
    /// Place and size of the last picture.
    pub picture: usize,
    pub mask: usize,
    pub menu_count: usize,
    pub menu_no: usize,
}

/// Places of the system longs.
#[derive(Clone, Copy, Debug)]
pub struct Longs {
    pub memory: usize,
    pub picture: usize,
    pub data: usize,
    pub palette: usize,
    pub map: usize,
    pub sprites: usize,
    pub events: usize,
    pub areas: usize,
    pub file: usize,
    pub menu_places: usize,
    pub menu_numbers: usize,
    pub map_data: usize,
    pub mask: usize,
}

pub const WORDS: Words = Words {
    heap: 0,
    surface: 1,
    flags: 2,
    cursor: 3,
    text: 5,
    pen: 9,
    back: 11,
    front: 12,
    number: 13,
    font: 14,
    weight: 16,
    char_space: 17,
    line_space: 18,
    picture: 19,
    mask: 23,
    menu_count: 24,
    menu_no: 25,
};
/// Without the two text colours.
pub const WORDS_SHORT: Words = Words {
    back: NONE,
    front: NONE,
    number: 11,
    font: 12,
    weight: 14,
    char_space: 15,
    line_space: 16,
    picture: 17,
    mask: NONE,
    menu_count: 21,
    menu_no: 22,
    ..WORDS
};
/// The same with a mask colour.
pub const WORDS_MASK: Words = Words {
    mask: 23,
    ..WORDS_SHORT
};
pub const WORDS_DATES: Words = Words {
    flags: 3,
    cursor: 4,
    text: 6,
    pen: 10,
    back: 12,
    front: NONE,
    number: 13,
    font: 14,
    weight: 16,
    char_space: 17,
    line_space: 18,
    picture: 21,
    mask: 25,
    menu_count: 26,
    menu_no: 27,
    ..WORDS
};
pub const WORDS_AIWIN: Words = Words {
    heap: NONE,
    pen: 0,
    text: 2,
    back: 7,
    front: NONE,
    picture: 8,
    surface: 12,
    flags: 14,
    line_space: 18,
    cursor: NONE,
    number: NONE,
    font: NONE,
    weight: NONE,
    char_space: NONE,
    mask: NONE,
    menu_count: NONE,
    menu_no: NONE,
};

pub const LONGS: Longs = Longs {
    memory: 0,
    picture: 1,
    data: 2,
    palette: NONE,
    map: 3,
    sprites: 4,
    events: 5,
    areas: 6,
    file: 7,
    menu_places: 8,
    menu_numbers: 9,
    map_data: 10,
    mask: 11,
};
pub const LONGS_CLASSIC: Longs = Longs {
    palette: 5,
    map: NONE,
    sprites: NONE,
    events: NONE,
    areas: NONE,
    map_data: NONE,
    mask: NONE,
    ..LONGS
};
pub const LONGS_DATES: Longs = Longs {
    memory: NONE,
    picture: 0,
    data: 1,
    map: 2,
    sprites: 3,
    events: 4,
    areas: 5,
    file: 6,
    menu_places: 7,
    menu_numbers: 8,
    map_data: 9,
    mask: NONE,
    ..LONGS
};
/// The first part is set by the title.
pub const LONGS_MANY: Longs = Longs {
    memory: NONE,
    picture: NONE,
    data: 2,
    map: NONE,
    sprites: NONE,
    events: NONE,
    areas: 4,
    file: NONE,
    menu_places: NONE,
    menu_numbers: NONE,
    map_data: NONE,
    mask: NONE,
    ..LONGS
};
/// AIWIN has no system longs.
pub const NO_LONGS: Longs = Longs {
    data: NONE,
    areas: NONE,
    ..LONGS_MANY
};
/// All but the mask are set by the titles.
pub const LONGS_2008: Longs = Longs {
    mask: 9,
    ..NO_LONGS
};

/// Bits of the flag word. Zero is a flag that the title lacks, and `ALWAYS`
/// one that cannot be switched off.
#[derive(Clone, Copy, Debug, Default)]
pub struct Flags {
    pub reflector: u16,
    pub animation: u16,
    pub menu_return: u16,
    pub leave: u16,
    pub procedure: u16,
    pub log: u16,
    pub log_on: u16,
    pub log_text: u16,
    pub log_calls: u16,
    pub load_palette: u16,
    pub save_palette: u16,
    pub palette_only: u16,
    pub voice: u16,
    pub sound: u16,
    pub measure: u16,
    pub wait_release: u16,
}
pub const ALWAYS: u16 = 0xffff;

/// How animation files are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Animation {
    /// Bytes, in columns of eight pixels.
    S4,
    /// Bytes with pixel places.
    A8,
    /// Words.
    A,
    /// Words, for 320 programs in groups of 32.
    Many,
    /// The remakes.
    Remake,
}

/// What lies under a letter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shadow {
    None,
    /// Beside and below, close to the letter.
    Close,
    /// Two pixels away.
    Far,
    /// All around.
    Outline,
}

#[derive(Clone, Debug)]
pub struct Profile {
    pub game: Game,
    /// Whose system calls are used.
    pub family: Game,
    /// The title is not known well, so utility calls are left out.
    pub generic: bool,
    pub depth: Depth,
    pub code: Code,
    pub store: Store,
    /// The range of a random number is written behind the operator.
    pub fixed_random: bool,
    pub layout: Layout,
    pub words: Words,
    pub longs: Longs,
    pub flags: Flags,
    pub surfaces: Vec<(i32, i32)>,
    pub view: (i32, i32),
    /// Pixels in a unit of the text places.
    pub column: i32,
    pub animation: Animation,
    /// Bytes of a drawing in an animation file.
    pub drawing: usize,
    /// Surface that animations take their pictures from.
    pub sheet: usize,
    pub frame_ms: u64,
    pub shadow: Shadow,
    /// The lines that can be read again are kept in the older way.
    pub old_log: bool,
    /// Scripts begin with a table of places.
    pub tables: bool,
}

impl Game {
    pub fn is_aiwin(self) -> bool {
        matches!(
            self,
            Self::Shuusaku
                | Self::Kisaku
                | Self::Hagesaku
                | Self::Kawarazakike
                | Self::Unknown(Media::Aiwin)
        )
    }
    pub fn is_remake(self) -> bool {
        matches!(
            self,
            Self::Doukyuusei2008
                | Self::Nonomura2008
                | Self::DragonKnight4
                | Self::Kakyuusei2
                | Self::HanaToHebi
                | Self::Datsuijan3
                | Self::RaimuiroSenkitan
                | Self::RaimuiroRyuukitanX
        )
    }
}
