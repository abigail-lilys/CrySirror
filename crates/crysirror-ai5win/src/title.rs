//! Which game a folder holds: by the name in its settings, by archives that
//! only one title has, by the names of its files, and at last by what its
//! archives hold.

use std::rc::Rc;

use crysirror_system35::io::{Codecs, Encoding};

use crate::Options;
use crate::files::{Archive, Files, Folder, Kind, Packing};
use crate::formats::archive::Scheme;
use crate::games;
use crate::ini::Ini;
use crate::profile::{Game, Media, Profile};

/// Games by their short names.
pub const TITLES: [(&str, Game); 38] = [
    ("words-worth", Game::WordsWorth),
    ("yuno", Game::Yuno),
    ("yuno-eng", Game::YunoEnglish),
    ("shangrlia", Game::Shangrlia),
    ("shangrlia2", Game::Shangrlia2),
    ("isaku", Game::Isaku),
    ("doukyuusei", Game::Doukyuusei),
    ("doukyuusei-2008", Game::Doukyuusei2008),
    ("doukyuusei2", Game::Doukyuusei2),
    ("kakyuusei", Game::Kakyuusei),
    ("kakyuusei2", Game::Kakyuusei2),
    ("aishimai", Game::AiShimai),
    ("beyond", Game::Beyond),
    ("allstars", Game::AllStars),
    ("elle", Game::Elle),
    ("koihime", Game::Koihime),
    ("yukinojou", Game::Yukinojou),
    ("yukinojou2", Game::Yukinojou2),
    ("refrain-blue", Game::RefrainBlue),
    ("datsuijan2", Game::Datsuijan2),
    ("datsuijan3", Game::Datsuijan3),
    ("hyakki", Game::Hyakki),
    ("shuusaku", Game::Shuusaku),
    ("kisaku", Game::Kisaku),
    ("kisaku-anim", Game::KisakuAnimation),
    ("hagesaku", Game::Hagesaku),
    ("kawarazakike", Game::Kawarazakike),
    ("nonomura", Game::Nonomura),
    ("nonomura-2008", Game::Nonomura2008),
    ("dragon-knight4", Game::DragonKnight4),
    ("hanatohebi", Game::HanaToHebi),
    ("raimuiro-senkitan", Game::RaimuiroSenkitan),
    ("raimuiro-ryuukitan-x", Game::RaimuiroRyuukitanX),
    ("unknown-gp4", Game::Unknown(Media::Gp4)),
    ("unknown-gp8", Game::Unknown(Media::Gp8)),
    ("unknown-g16", Game::Unknown(Media::G16)),
    ("unknown-g24", Game::Unknown(Media::G24)),
    ("unknown-aiwin", Game::Unknown(Media::Aiwin)),
];

pub fn by_id(id: &str) -> Option<Game> {
    if id == "nanpa2" {
        return Some(Game::Doukyuusei2);
    }
    TITLES.iter().find(|t| t.0 == id).map(|t| t.1)
}
pub fn id(game: Game) -> &'static str {
    TITLES
        .iter()
        .find(|t| t.1 == game)
        .map_or("unknown", |t| t.0)
}

/// What a name tells. Some titles need a look at the files as well.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hint {
    Sure(Game),
    Doukyuusei,
    Nonomura,
    Koihime,
    Elle,
    /// Titles that nobody has described, with or without AIWIN.
    Like {
        aiwin: bool,
    },
}
use Hint::Sure;

/// Parts of the title in the settings, in Japanese, Chinese and Latin letters.
/// Earlier lines win.
const NAMES: [(&[&str], Hint); 38] = [
    (&["the girl that chants love"], Sure(Game::YunoEnglish)),
    (
        &[
            "yu-no",
            "この世の果てで恋を唄う少女",
            "在世界尽头咏唱恋曲的少女",
            "在世界尽头歌唱恋曲的少女",
        ],
        Sure(Game::Yuno),
    ),
    (&["ｼｬﾝｸﾞﾘﾗ2", "shangrlia2"], Sure(Game::Shangrlia2)),
    (&["ｼｬﾝｸﾞﾘﾗ", "shangrlia", "香格里拉"], Sure(Game::Shangrlia)),
    (&["kisaku-anim", "鬼作 アニメ"], Sure(Game::KisakuAnimation)),
    (&["鬼作", "kisaku"], Sure(Game::Kisaku)),
    (&["遺作", "遗作"], Sure(Game::Isaku)),
    (&["臭作", "shuusaku", "syuusaku"], Sure(Game::Shuusaku)),
    (&["禿作", "秃作", "hagesaku"], Sure(Game::Hagesaku)),
    (&["盗作", "tousaku"], Hint::Like { aiwin: true }),
    (&["isaku"], Sure(Game::Isaku)),
    (&["河原崎", "kawarazaki"], Sure(Game::Kawarazakike)),
    (&["愛姉妹", "爱姐妹", "aishimai"], Sure(Game::AiShimai)),
    (&["同臭生", "doushuusei"], Sure(Game::Doukyuusei)),
    (
        &[
            "同級生2",
            "同級生２",
            "同级生2",
            "同级生２",
            "doukyuusei2",
            "doukyusei2",
        ],
        Sure(Game::Doukyuusei2),
    ),
    (
        &[
            "下級生2",
            "下級生２",
            "下级生2",
            "下级生２",
            "kakyuusei2",
            "kakyusei2",
        ],
        Sure(Game::Kakyuusei2),
    ),
    (
        &["下級生", "下级生", "kakyuusei", "kakyusei"],
        Sure(Game::Kakyuusei),
    ),
    (
        &["同級生", "同级生", "doukyuusei", "doukyusei"],
        Hint::Doukyuusei,
    ),
    (
        &["花と蛇", "花与蛇", "hanatohebi", "hana to hebi"],
        Sure(Game::HanaToHebi),
    ),
    (&["be-yond", "beyond", "ヨンド"], Sure(Game::Beyond)),
    (&["野々村", "野野村", "nonomura"], Hint::Nonomura),
    (
        &["words worth", "ワーズワース", "wordsworth"],
        Hint::Like { aiwin: false },
    ),
    (&["恋姫", "恋姬", "koihime"], Hint::Koihime),
    (
        &["リフレイン", "蓝色乐章", "藍色樂章", "refrain"],
        Sure(Game::RefrainBlue),
    ),
    (
        &["流奇譚", "流奇谭", "ryuukitan"],
        Sure(Game::RaimuiroRyuukitanX),
    ),
    (
        &["らいむいろ", "莱姆色", "萊姆色", "礼武战奇谭", "raimuiro"],
        Sure(Game::RaimuiroSenkitan),
    ),
    (
        &[
            "ドラゴンナイト",
            "龙骑士4",
            "龍騎士4",
            "dragon knight",
            "dragonknight",
        ],
        Sure(Game::DragonKnight4),
    ),
    (&["百鬼", "hyakki"], Sure(Game::Hyakki)),
    (
        &["雪之丞2", "雪之丞２", "yukinojou2", "yukino2"],
        Sure(Game::Yukinojou2),
    ),
    (&["雪之丞", "yukino"], Sure(Game::Yukinojou)),
    (
        &["脱衣雀3", "脱衣雀３", "datsuijan3"],
        Sure(Game::Datsuijan3),
    ),
    (
        &["脱衣雀2", "脱衣雀２", "datsuijan2"],
        Sure(Game::Datsuijan2),
    ),
    (
        &["オールスターズ", "脱衣雀", "allstars", "datsuijan"],
        Sure(Game::AllStars),
    ),
    // A whole name, because it is short.
    (&["elle"], Hint::Elle),
    // Names of files only.
    (&["ai5eng"], Sure(Game::YunoEnglish)),
    (&["yuno"], Sure(Game::Yuno)),
    (&["dou2"], Sure(Game::Doukyuusei2)),
    (&["dk4"], Sure(Game::DragonKnight4)),
];
/// Where the lines for file names begin.
const FILE_NAMES: usize = 34;

fn hint(text: &str, file: bool) -> Option<Hint> {
    // Names of files are written with either kind of line.
    let text = text
        .chars()
        .map(|c| match c {
            'Ａ'..='Ｚ' | 'ａ'..='ｚ' => char::from_u32(c as u32 - 0xfee0).unwrap(),
            '－' | '_' => '-',
            _ => c,
        })
        .collect::<String>()
        .to_lowercase();
    let mut names = &NAMES[..];
    if !file {
        names = &names[..FILE_NAMES];
    }
    let fits = |part: &str| match part {
        "elle" if file => text.split('.').next() == Some(part),
        "elle" => text
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| w == part),
        // This one is a part of other names.
        _ => {
            text.contains(part)
                || file
                    && text
                        .replace('-', "")
                        .contains(&part.replace(['-', ' '], ""))
        }
    };
    names
        .iter()
        .find(|(parts, _)| parts.iter().any(|p| fits(p)))
        .map(|n| n.1)
}

/// What a folder holds.
#[derive(Clone, Debug)]
pub struct Found {
    pub game: Game,
    pub profile: Profile,
    /// Name in the settings, or the short name.
    pub name: String,
    pub ini: Ini,
    pub ini_name: Option<String>,
    pub program: Option<String>,
    /// The name could be read as Chinese only.
    pub chinese: bool,
    /// How the game was found, for reports.
    pub by: &'static str,
}

/// Settings of the program, most wanted first. Changed copies bring their own.
const SETTINGS: [&str; 20] = [
    "AI5CHN.INI",
    "AI5WIN_CHS.INI",
    "AI5WIN_CN.INI",
    "AI5CHS.INI",
    "AI5CN.INI",
    "AI5ENG.INI",
    "AI5WIN.INI",
    "ELFIMAGE/AI5WIN.INI",
    "SYUUSAKU.INI",
    "SHUUSAKU.INI",
    "AIWIN.INI",
    "KISAKUDVD.INI",
    "HAGESAKU.INI",
    "AI.INI",
    "FANCLUB.INI",
    "AI5HAN.INI",
    "SYUUSAK2.INI",
    "HANCLUB.INI",
    "AI5WIN.CINI",
    "ISAKU.INI",
];
/// Settings of a changed copy that count only with an archive of it.
const CHANGED: [(&str, &[&str]); 4] = [
    ("AI5HAN.INI", &["CHS.ARC", "HATA.ARC"]),
    ("SYUUSAK2.INI", &["MSG2CHS.ARC"]),
    ("HANCLUB.INI", &["CHS.ARC"]),
    ("AI5WIN.CINI", &["MES.CHS", "BG.CHS"]),
];
const SECTIONS: [&str; 11] = [
    "FILE",
    "FILES",
    "GAME",
    "CONFIG",
    "ARC",
    "COMMON",
    "SYSTEM",
    "SYSTEMSTATE",
    "ENV",
    "MES",
    "GRAPHICS",
];
/// Files that only AIWIN has.
const AIWIN: [&str; 10] = [
    "AIWIN.INI",
    "SYUUSAKU.INI",
    "SYUUSAK2.INI",
    "SHUUSAKU.INI",
    "SYUUSAKU.EXE",
    "SHUUSAKU.EXE",
    "HAGESAKU.INI",
    "KISAKUDVD.INI",
    "SCRIPT.ARC",
    "SCRIPH.ARC",
];
const TITLE: [(&str, &str); 2] = [("CONFIG", "TITLE"), ("GAME", "APPTITLE")];
const START: [(&str, &str); 4] = [
    ("CONFIG", "STARTMES"),
    ("GAME", "STARTMES"),
    ("FILE", "STARTMES"),
    ("COMMON", "STARTMES"),
];
const SCRIPT_TYPE: [(&str, &str); 4] = [
    ("MES", "BMESTYPE"),
    ("FILE", "BMESTYPE"),
    ("FILES", "BCOMMES"),
    ("COMMON", "MESTYPE"),
];
const DATA_TYPE: [(&str, &str); 4] = [
    ("DATA", "BDATATYPE"),
    ("FILE", "BDATATYPE"),
    ("FILES", "BCOMDAT"),
    ("COMMON", "DATATYPE"),
];
const STARTS: [&str; 8] = [
    "STARTUP.MES",
    "START.MES",
    "MAIN.MES",
    "TITLE.MES",
    "OPENING.MES",
    "OP.MES",
    "SYS.MES",
    "INIT.MES",
];

struct Look<'a> {
    folder: &'a Rc<dyn Folder>,
    names: Vec<String>,
    ini: Ini,
}

impl Look<'_> {
    fn has(&self, name: &str) -> bool {
        self.names.iter().any(|n| n.eq_ignore_ascii_case(name))
    }
    fn archive(&self, name: &str) -> Option<Archive> {
        Archive::open(self.folder.as_ref(), name)
    }
    /// Settings and programs of installers tell nothing.
    fn telling(name: &str) -> bool {
        let name = name.to_ascii_lowercase();
        let other = ["desktop.ini", "id.ini", "autorun.ini"].contains(&name.as_str());
        !other
            && !["uninst", "install", "setup", ".dll"]
                .iter()
                .any(|p| name.contains(p))
    }
    fn by_files(&self) -> Option<Hint> {
        let rank = |name: &str| match name.rsplit('.').next()?.to_ascii_lowercase().as_str() {
            "ini" => Some(0),
            "exe" => Some(1),
            "arc" | "dat" => Some(2),
            _ => Some(3),
        };
        let names = self.names.iter().filter(|n| Self::telling(n));
        let known = names.filter_map(|n| Some((rank(n)?, hint(n, true)?)));
        known.min_by_key(|k| k.0).map(|k| k.1)
    }
    fn by_archives(&self) -> Option<Hint> {
        let all = |list: &[&str]| list.iter().all(|n| self.has(n));
        if self.has("AI5ENG.EXE") || self.has("AI5ENG.INI") {
            Some(Sure(Game::YunoEnglish))
        } else if all(&["EVENT.ARC", "EVERY.ARC"]) {
            Some(Sure(Game::Kakyuusei))
        } else if self.has("VOICEMEN.ARC")
            || self.has("VOICEGIRLS.ARC")
            || all(&["VOICE1.ARC", "VOICE2.ARC", "VOICE3.ARC"])
        {
            Some(Sure(Game::RefrainBlue))
        } else {
            None
        }
    }
    /// The remake of 同級生 and what was made like it.
    fn is_remake(&self) -> bool {
        const BEGINS: [u8; 5] = [0, 0, 0, 0, 0x1f];
        let picture = self
            .ini
            .get("FILE", "ARCBGNAME")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let library = |name: &str| {
            let a = self.archive(name)?;
            let first = || a.read(a.index.find(b"START.MES")?);
            Some(
                a.index.find(b"LIBLARY.LIB").is_some()
                    || first().is_some_and(|d| d.starts_with(&BEGINS)),
            )
        };
        let mut head = [0; 5];
        let loose = self
            .folder
            .open("START.MES")
            .is_some_and(|f| f.read_at(0, &mut head));
        picture.windows(3).any(|w| w == b"mmo")
            || self.ini.has_section("ARC")
            || ["ELFIMAGE/MMO.ARC", "MMO.ARC"]
                .iter()
                .any(|n| self.folder.open(n).is_some())
            || ["ELFIMAGE/MES.ARC", "MES.ARC"]
                .iter()
                .any(|n| library(n) == Some(true))
            || loose && head == BEGINS
    }
    /// Kinds of pictures, in the order of [`Media`].
    fn media(&self) -> [bool; 5] {
        let mut found = [false; 5];
        let mut note = |name: &str| {
            let i = match name
                .rsplit('.')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase()
                .as_str()
            {
                "s4" | "gp4" => 0,
                "gp8" | "gpx" => 1,
                "g16" => 2,
                "g24" | "g32" | "akb" | "gcc" | "gpr" | "mmo" => 3,
                "awd" | "awf" => 4,
                _ => return,
            };
            found[i] = true;
        };
        self.names.iter().for_each(|n| note(n));
        let files = Files::open(self.folder.clone(), &self.ini);
        for kind in [Kind::Picture, Kind::Data, Kind::Script] {
            for a in files.archives(kind) {
                a.index
                    .entries
                    .iter()
                    .for_each(|e| note(&String::from_utf8_lossy(&e.name)));
            }
        }
        found[4] |= AIWIN.iter().any(|n| self.has(n)) || self.has("MES.DAT") && self.has("PIC.DAT");
        found
    }
    fn like(&self, aiwin: bool) -> Game {
        let [gp4, gp8, _, deep, old] = self.media();
        Game::Unknown(if aiwin && old {
            Media::Aiwin
        } else if deep {
            Media::G24
        } else if gp4 {
            Media::Gp4
        } else if gp8 {
            Media::Gp8
        } else {
            Media::G16
        })
    }
    fn settle(&self, hint: Hint) -> Game {
        let [gp4, gp8, g16, deep, _] = self.media();
        match hint {
            Sure(game) => game,
            Hint::Like { aiwin } => self.like(aiwin),
            Hint::Doukyuusei if self.is_remake() => Game::Doukyuusei2008,
            Hint::Doukyuusei => Game::Doukyuusei,
            Hint::Nonomura if deep || self.is_remake() => Game::Nonomura2008,
            Hint::Nonomura => Game::Nonomura,
            Hint::Koihime if deep => Game::Unknown(Media::G24),
            Hint::Koihime => Game::Koihime,
            Hint::Elle if g16 || self.has("DATA.ARC") && self.has("BG.ARC") && !gp4 => Game::Elle,
            Hint::Elle if deep || gp8 => self.like(false),
            Hint::Elle => Game::Unknown(Media::Gp4),
        }
    }
}

fn settings(folder: &dyn Folder, names: &[String]) -> Option<String> {
    let there = |n: &str| {
        names.iter().any(|m| m.eq_ignore_ascii_case(n))
            || n.contains('/') && folder.open(n).is_some()
    };
    let changed = CHANGED
        .iter()
        .find(|(n, with)| there(n) && with.iter().any(|w| there(w)));
    let listed = || SETTINGS.iter().copied().find(|n| there(n));
    if let Some(name) = changed.map(|c| c.0).or_else(listed) {
        // In the voice edition of YU-NO both launchers read the same Japanese
        // scripts. The alternate text is supplied separately by a Windows DLL.
        if name == "AI5CHS.INI"
            && ["AI5WIN.INI", "AI5CHS.DLL", "mes_chs.bin", "vMES.ARC"]
                .iter()
                .all(|n| there(n))
            && [name, "AI5WIN.INI"].iter().all(|n| {
                read_ini(folder, n).is_some_and(|ini| {
                    ini.get("FILE", "ARCMESNAME")
                        .is_some_and(|a| a.eq_ignore_ascii_case(b"vMES.ARC"))
                })
            })
        {
            return Some("AI5WIN.INI".into());
        }
        return Some(name.into());
    }
    let own = |name: &&String| {
        let lower = name.to_ascii_lowercase();
        (lower.ends_with(".ini") || lower.ends_with(".cini"))
            && Look::telling(name)
            && read_ini(folder, name).is_some_and(|i| SECTIONS.iter().any(|s| i.has_section(s)))
            && !lower.starts_with("ai6")
    };
    names.iter().find(own).cloned()
}
fn read_ini(folder: &dyn Folder, name: &str) -> Option<Ini> {
    let data = crate::files::read_all(folder.open(name)?.as_ref())?;
    Some(Ini::read(&data))
}

/// Whether the scripts of this engine are here. Other engines have archives
/// and settings of the same names.
fn has_scripts(files: &Files) -> bool {
    let script = |n: &[u8]| n.ends_with(b".MES") || n.ends_with(b".LIB");
    let packed = files
        .archives(Kind::Script)
        .iter()
        .any(|a| a.index.entries.iter().any(|e| script(&e.name)));
    packed || STARTS[..3].iter().any(|n| files.source(n).is_some())
}

/// Find the game of a folder. `chosen` is a title that the user named.
pub fn find(folder: &Rc<dyn Folder>, codecs: &dyn Codecs, chosen: Option<Game>) -> Option<Found> {
    let names = folder.names();
    if chosen == Some(Game::WordsWorth)
        || (chosen.is_none()
            && names.iter().any(|n| n.eq_ignore_ascii_case("AI6WIN.INI"))
            && crate::ai6::settings(folder.as_ref()).is_some())
    {
        return crate::ai6::identify(folder.as_ref());
    }
    if names.iter().any(|n| n.eq_ignore_ascii_case("nanpa2.exe"))
        && chosen.is_none_or(|g| g == Game::Doukyuusei2)
        && crate::nanpa::matches(folder.as_ref())
    {
        let game = Game::Doukyuusei2;
        let mut profile = games::profile(game);
        profile.view = (640, 400);
        profile.shadow = crate::profile::Shadow::None;
        profile.surfaces = vec![(640, 400), (640, 1800), (640, 400), (640, 400)];
        return Some(Found {
            game,
            profile,
            name: "Doukyuusei 2".into(),
            ini: Ini::default(),
            ini_name: None,
            program: Some("nanpa2.exe".into()),
            chinese: false,
            by: "NANPA2 and loose AI5 scripts",
        });
    }
    let ini_name = settings(folder.as_ref(), &names);
    let ini = ini_name
        .as_deref()
        .and_then(|n| read_ini(folder.as_ref(), n))
        .unwrap_or_default();
    let files = Files::open(folder.clone(), &ini);
    if !has_scripts(&files) || ini_name.is_none() && files.archives(Kind::Script).is_empty() {
        return None;
    }
    let counted = files
        .archives(Kind::Script)
        .iter()
        .any(|a| a.index.scheme == Scheme::Counted);
    let look = Look { folder, names, ini };
    let raw = look.ini.first(&TITLE).unwrap_or_default();
    let read = |e: Encoding| codecs.decode_text(e, raw);
    let titles = [Encoding::Utf8, Encoding::Sjis, Encoding::Gbk].map(|e| (e, read(e)));
    let titled = titles
        .iter()
        .find_map(|(e, t)| Some((*e, t, hint(t, false)?)));
    let (game, by) = if let Some(game) = chosen {
        (game, "as chosen")
    } else if let Some((_, _, h)) = titled {
        (look.settle(h), "the name in its settings")
    } else if let Some(h) = look.by_archives() {
        (look.settle(h), "its archives")
    } else if let Some(h) = ini_name
        .as_deref()
        .and_then(|n| hint(n, true))
        .or_else(|| look.by_files())
    {
        (look.settle(h), "the names of its files")
    } else if look.is_remake() {
        (Game::Doukyuusei2008, "its scripts")
    } else {
        (look.like(true), "its pictures alone")
    };
    // AI6WIN has such archives, and of this engine one title only.
    if counted && game != Game::KisakuAnimation && chosen.is_none() {
        return None;
    }
    let profile = if game == Game::Nonomura {
        let [gp4, gp8, g16, ..] = look.media();
        games::nonomura(match (gp4, gp8, g16) {
            (true, ..) => Media::Gp4,
            (false, false, true) => Media::G16,
            _ => Media::Gp8,
        })
    } else {
        games::profile(game)
    };
    let own = ini_name
        .as_deref()
        .and_then(|n| Some(format!("{}.EXE", n.rsplit('/').next()?.rsplit_once('.')?.0)));
    let programs =
        own.iter()
            .map(String::as_str)
            .chain(["AI5WIN_CHS.EXE", "AI5WIN_CN.EXE", "AI5WIN.EXE"]);
    let program = programs
        .into_iter()
        .find(|n| look.has(n))
        .map(str::to_owned);
    let named = titled.map_or_else(|| titles[1].1.clone(), |t| t.1.clone());
    Some(Found {
        game,
        profile,
        name: if named.is_empty() {
            id(game).into()
        } else {
            named
        },
        ini: look.ini,
        ini_name,
        program,
        chinese: titled.is_some_and(|t| t.0 == Encoding::Gbk),
        by,
    })
}

/// Open the archives as the title packs them.
pub fn files(folder: Rc<dyn Folder>, found: &Found) -> Files {
    let (game, ini) = (found.game, &found.ini);
    if game == Game::WordsWorth {
        return crate::ai6::open(folder, ini);
    }
    let mut files = Files::open(folder, ini);
    if found.program.as_deref() == Some("nanpa2.exe") {
        files.packing = Packing::default();
        return files;
    }
    let late = matches!(game, Game::Kisaku | Game::Hagesaku | Game::Kawarazakike);
    let plain = late || game == Game::RefrainBlue;
    let packed = game.is_remake() || matches!(game, Game::Datsuijan2 | Game::Hyakki);
    // The DVD of 鬼作 hides its scripts though its settings say nothing.
    let hidden = ini.number("SYSTEM", "ARCDECODE").is_some_and(|n| n != 0)
        || game == Game::Kisaku
            && ["KISAKUDVD.INI", "SCRIPH.ARC", "KISAKUDVD.EXE"]
                .iter()
                .any(|n| files.source(n).is_some());
    files.packing = Packing {
        scripts: ini.first_number(&SCRIPT_TYPE).map_or(!plain, |n| n != 0),
        data: ini.first_number(&DATA_TYPE).map_or(packed, |n| n != 0),
        by_bits: found.profile.family.is_aiwin(),
        key: if hidden { 0x55 } else { 0 },
    };
    files.effects_in_music = !(game.is_remake()
        || found.profile.family.is_aiwin()
        || matches!(
            game,
            Game::Shangrlia | Game::Shangrlia2 | Game::Yuno | Game::YunoEnglish | Game::Unknown(_)
        ));
    files.picture_endings = match game {
        g if g.is_remake() => &["mmo", "gcc", "g24", "gpr"],
        Game::Kisaku | Game::Hagesaku => &["gpr", "g16", "gpx"],
        Game::Kawarazakike => &["gcc", "g24", "gpr"],
        _ => &[],
    };
    files
}

/// Everything that the engine wants to know.
pub fn options(found: &Found, files: &Files, encoding: Encoding, seed: u32) -> Options {
    let start = match found.game {
        Game::Kisaku | Game::Hagesaku | Game::Kawarazakike => "STARTUP.MES",
        Game::RefrainBlue => "MAIN.MES",
        _ => "START.MES",
    };
    let named = if found.game == Game::WordsWorth {
        found.ini.get("SCRIPT", "STARTUP")
    } else {
        found.ini.first(&START)
    }
    .map(<[u8]>::to_vec);
    let there = |n: &[u8]| files.has_script(n);
    let start = named.filter(|n| there(n)).unwrap_or_else(|| {
        let mut all = std::iter::once(start).chain(STARTS);
        all.find(|n| there(n.as_bytes())).unwrap_or(start).into()
    });
    Options {
        profile: found.profile.clone(),
        encoding,
        title: found.name.clone(),
        start,
        resident: found.ini.get("GAME", "STARTDEF").map(<[u8]>::to_vec),
        ini: found.ini.clone(),
        program: found.program.clone(),
        seed,
    }
}
