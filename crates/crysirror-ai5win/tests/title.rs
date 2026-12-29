//! Which game a folder is, by files made here.

mod common;

use std::rc::Rc;

use common::*;
use crysirror_ai5win::files::Folder;
use crysirror_ai5win::profile::{Game, Media};
use crysirror_ai5win::title::{self, Found};
use crysirror_system35::io::Encoding;

fn mes() -> Vec<u8> {
    arc(&[("START.MES", b"\0"), ("A.MES", b"\0")])
}
fn found(disk: Disk) -> Option<Found> {
    let folder: Rc<dyn Folder> = Rc::new(disk);
    title::find(&folder, &Plain, None)
}
fn game(files: &[(&str, &[u8])]) -> Option<Game> {
    let scripts = Disk::default().with("MES.ARC", mes());
    let disk = files
        .iter()
        .fold(scripts, |d, (n, b)| d.with(n, b.to_vec()));
    found(disk).map(|f| f.game)
}
fn named(title: &str) -> Option<Game> {
    game(&[(
        "AI5WIN.INI",
        format!("[CONFIG]\r\nTITLE={title}\r\n").as_bytes(),
    )])
}

#[test]
fn names_in_the_settings() {
    for (title, want) in [
        ("この世の果てで恋を唄う少女ＹＵ－ＮＯ", Game::Yuno),
        (
            "YU-NO - The Girl that Chants Love at the Edge of the World",
            Game::YunoEnglish,
        ),
        ("在世界尽头歌唱恋曲的少女ＹＵ-ＮＯ", Game::Yuno),
        ("ＹＵ－ＮＯ", Game::Yuno),
        ("同級生２", Game::Doukyuusei2),
        ("下級生", Game::Kakyuusei),
        ("下級生2", Game::Kakyuusei2),
        ("同级生", Game::Doukyuusei),
        ("鬼作", Game::Kisaku),
        ("臭作", Game::Shuusaku),
        ("あしたの雪之丞2", Game::Yukinojou2),
        ("あしたの雪之丞", Game::Yukinojou),
        ("らいむいろ流奇譚Ｘ", Game::RaimuiroRyuukitanX),
        ("らいむいろ戦奇譚", Game::RaimuiroSenkitan),
        ("ELF ALLSTARS 脱衣雀2", Game::Datsuijan2),
        ("elf all stars脱衣雀", Game::AllStars),
        ("ワーズワース", Game::Unknown(Media::G16)),
    ] {
        assert_eq!(named(title), Some(want), "{title}");
    }
}

#[test]
fn files_tell_the_rest() {
    let ini: &[u8] = b"[FILE]\nbArcMES=1\n";
    let s = |n| (n, &b""[..]);
    assert_eq!(
        game(&[("AI5WIN.INI", ini), s("EVENT.ARC"), s("EVERY.ARC")]),
        Some(Game::Kakyuusei)
    );
    assert_eq!(
        game(&[("AI5WIN.INI", ini), s("Hyakki.exe")]),
        Some(Game::Hyakki)
    );
    assert_eq!(
        game(&[("AI5WIN.INI", ini), s("mmo.arc")]),
        Some(Game::Doukyuusei2008)
    );
    assert_eq!(
        game(&[("AI5WIN.INI", ini), s("A.G24")]),
        Some(Game::Unknown(Media::G24))
    );
    assert_eq!(
        game(&[("AI5WIN.INI", ini), s("A.S4")]),
        Some(Game::Unknown(Media::Gp4))
    );
    assert_eq!(game(&[("hagesaku.ini", ini)]), Some(Game::Hagesaku));
    assert_eq!(game(&[("syuusaku.ini", ini)]), Some(Game::Shuusaku));
    // Nothing but an installer beside the scripts.
    assert_eq!(
        game(&[("AI5WIN.INI", ini), s("setup_isaku.exe")]),
        Some(Game::Unknown(Media::G16))
    );
}

#[test]
fn other_engines_are_left_alone() {
    let ini = b"[FILE]\nbArcMES=1\n".to_vec();
    assert!(found(Disk::default().with("AI5WIN.INI", ini.clone())).is_none());
    let other = arc(&[("A.TXT", b"1")]);
    assert!(
        found(
            Disk::default()
                .with("AI5WIN.INI", ini.clone())
                .with("MES.ARC", other)
        )
        .is_none()
    );
    // An archive of AI6WIN.
    let mut six = 1u32.to_le_bytes().to_vec();
    let mut name = b"START.MES".to_vec();
    let long = name.len();
    name.iter_mut()
        .enumerate()
        .for_each(|(i, b)| *b += (long + 1 - i) as u8);
    name.resize(260, 0);
    six.extend(name);
    six.extend([1u32, 1, 276].iter().flat_map(|v| v.to_be_bytes()));
    six.push(0);
    let disk = Disk::default().with("AI5WIN.INI", ini).with("MES.ARC", six);
    assert!(!crysirror_ai5win::survey::is_ai6win(&disk));
    let disk = disk.with(
        "AI6WIN.INI",
        b"[Script]\nFile=mes.arc\nStartup=START.MES\n".to_vec(),
    );
    assert!(crysirror_ai5win::survey::is_ai6win(&disk));
    let disk: Rc<dyn Folder> = Rc::new(disk);
    let mut report = String::new();
    crysirror_ai5win::survey::files(disk.clone(), None, &mut report).unwrap();
    assert!(report.contains("AI6WIN resources only"));
    assert!(title::find(&disk, &Plain, None).is_none());
}

#[test]
fn the_start_and_the_packing_come_from_the_settings() {
    let ini = "[CONFIG]\nTITLE=鬼作\n[SYSTEM]\nArcDecode=1\n";
    let scripts = arc(&[("STARTUP.MES", b"\x55"), ("START.MES", b"\x55")]);
    let folder: Rc<dyn Folder> = Rc::new(
        Disk::default()
            .with("AI5WIN.INI", ini.into())
            .with("MES.ARC", scripts),
    );
    let found = title::find(&folder, &Plain, None).unwrap();
    let files = title::files(folder, &found);
    assert_eq!(files.packing.key, 0x55);
    assert!(!files.packing.scripts && files.packing.by_bits);
    let options = title::options(&found, &files, Encoding::Utf8, 1);
    assert_eq!(options.start, b"STARTUP.MES");
    assert_eq!(files.script(b"START.MES").unwrap(), [0]);
    assert_eq!(options.title, "鬼作");
}

#[test]
fn dll_translation_does_not_change_the_encoding_of_the_original_scripts() {
    let disk = Disk::default()
        .with("vMES.ARC", mes())
        .with(
            "AI5WIN.INI",
            b"[CONFIG]\nTITLE=YU-NO\n[FILE]\nARCMESNAME=vMES.ARC\n".to_vec(),
        )
        .with(
            "AI5CHS.INI",
            b"[CONFIG]\nTITLE=YU-NO\n[FILE]\nARCMESNAME=VMES.ARC\n".to_vec(),
        )
        .with("AI5CHS.DLL", vec![])
        .with("mes_chs.bin", vec![]);
    let f = found(disk).unwrap();
    assert_eq!(f.game, Game::Yuno);
    assert_eq!(f.ini_name.as_deref(), Some("AI5WIN.INI"));
    assert!(!f.chinese);
}
