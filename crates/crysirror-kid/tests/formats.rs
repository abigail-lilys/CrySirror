// SPDX-License-Identifier: MPL-2.0
//! Every input here is constructed; no commercial game data is involved.
mod common;

use anyhow::Context;
use common::{cps, lnk, prt, waf};
use crysirror_kid::{
    adx, afs, bip, bytes, code, cps as cps_file, lnd, lnk as lnk_file, lzss,
    machine::{Background, Event, Machine, Scripts, Stop},
    profile::{EVER17, NEVER7},
    prt as prt_file, r11,
    resources::{Files, Folder, Game},
    scr::Script,
    t2p, tiles, waf as waf_file,
};
use std::collections::BTreeSet;

#[test]
fn lnd_runs_every_operation() {
    // Literal "ab", "xyz" three times, five bytes from two back, 35 times '!'.
    let stream = [
        0x01, b'a', b'b', 0x41, 2, b'x', b'y', b'z', 0x8c, 1, 0xe1, 1, b'!',
    ];
    let expected = [b"abxyzxyzxyzyzyzy".as_slice(), &[b'!'; 35]].concat();
    assert_eq!(lnd::unpack(&stream, expected.len()).unwrap(), expected);
    assert!(
        lnd::unpack(&stream, expected.len() + 1).is_err(),
        "truncated input"
    );
    let short = &expected[..expected.len() - 1];
    assert_eq!(
        lnd::unpack(&stream, short.len()).unwrap(),
        short,
        "the last run is cut"
    );
    assert!(
        lnd::unpack(&[0x80, 0], 2).is_err(),
        "copy before the output"
    );
}

#[test]
fn lnk_reads_stored_and_packed_entries() {
    let long = b"scenario ".repeat(300);
    let data = lnk(&[("A.WAF", b"hello", false), ("op00.scr", &long, true)]);
    let archive = lnk_file::Archive::new(&data).unwrap();
    assert_eq!(
        archive
            .read(archive.find("a.waf").unwrap())
            .unwrap()
            .as_ref(),
        b"hello"
    );
    assert_eq!(
        archive
            .read(archive.find("op00.scr").unwrap())
            .unwrap()
            .as_ref(),
        long
    );
    assert!(
        lnk_file::Archive::new(&data[..data.len() - 1]).is_err(),
        "entry outside the file"
    );
    let mut huge = data.clone();
    huge[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(lnk_file::Archive::new(&huge).is_err());
}

#[test]
fn prt_flips_rows_and_applies_alpha() {
    // 1x2, 24-bit: bottom row first, one padding byte each, then the alpha plane.
    let image = prt(0x66, 24, [1, 2], &[1, 2, 3, 0, 4, 5, 6, 0, 10, 20], true);
    let decoded = prt_file::decode(&image).unwrap();
    assert_eq!(
        (decoded.width, decoded.height, decoded.offset),
        (1, 2, [-3, 7])
    );
    assert_eq!(decoded.rgba, [6, 5, 4, 10, 3, 2, 1, 20]);
    assert_eq!(decoded.base_width, 1);

    let mut body = vec![0; 0x400];
    body[4..7].copy_from_slice(&[30, 20, 10]);
    body.extend([1, 0, 0, 0]);
    let decoded = prt_file::decode(&prt(0x65, 8, [2, 1], &body, false)).unwrap();
    assert_eq!(decoded.rgba, [10, 20, 30, 255, 0, 0, 0, 255]);
    assert!(prt_file::decode(&image[..image.len() - 1]).is_err());
}

#[test]
fn cps_unpacks_every_known_method() {
    let body: Vec<u8> = (0..16 * 8 * 3).map(|i| (i * 7) as u8).collect();
    let image = prt(0x65, 24, [16, 8], &body, false);
    for (method, key_at) in [(1, 0x40), (0, 0x40), (1, 0), (0, 0)] {
        let mut file = cps(&image, method, key_at);
        assert_eq!(
            cps_file::unpack(&file).unwrap(),
            image,
            "method {method}, key at {key_at:#x}"
        );
        file[0x16] ^= 0xff;
        assert!(cps_file::unpack(&file).is_err(), "damaged data is refused");
    }
    assert!(
        cps_file::unpack(&cps(&image, 2, 0x40)).is_err(),
        "unknown method"
    );
}

#[test]
fn waf_decodes_ms_adpcm() {
    let sound = waf_file::decode(&waf()).unwrap();
    assert_eq!((sound.channels, sound.rate), (1, 22050));
    assert_eq!(sound.samples, [50, 100, 116, 100, 100, 100]);
    assert_eq!(sound.wav().unwrap().len(), 44 + 12);
}

#[test]
fn bip_lzss_copies_from_the_ring() {
    // Three literals, then six bytes from the ring's start position 0xfee.
    let data = [9, 0, 0, 0, 0b0000_0111, b'k', b'i', b'd', 0xee, 0xf3];
    assert_eq!(lzss::unpack(&data).unwrap(), b"kidkidkid");
    assert!(lzss::unpack(&data[..9]).is_err());
}

#[test]
fn afs_reads_names_when_present() {
    let mut data = b"AFS\0\x01\0\0\0".to_vec();
    for value in [0x20u32, 3, 0x30, 0x30, 0, 0] {
        data.extend(value.to_le_bytes());
    }
    data.extend(b"abc");
    data.resize(0x30, 0);
    let mut record = b"INIT.BIP".to_vec();
    record.resize(0x20, 0);
    record.push(2);
    record.resize(0x30, 0);
    data.extend(record);
    let entries = afs::index(&data).unwrap();
    assert_eq!(entries[0].bip_shift(), 2);
    assert_eq!(
        (entries[0].name.as_str(), entries[0].offset, entries[0].size),
        ("INIT.BIP", 0x20, 3)
    );
    data[16..24].fill(0);
    assert_eq!(afs::index(&data).unwrap()[0].name, "00000");
}

fn wrapped_png(name: &[u8], png: &[u8]) -> Vec<u8> {
    let mut out = b"PNGFILE\0".to_vec();
    out.resize(24, 0);
    out.extend((0x7c + png.len() as u32).to_le_bytes());
    out.extend(name);
    out.resize(0x7c, 0);
    out.extend(png);
    out
}

#[test]
fn t2p_reads_pixels_and_wrapped_png() {
    let mut data = b"TIM2\x04\0\x01\0".to_vec();
    data.resize(0x40, 0);
    data[0x24] = 1;
    data[0x26] = 2;
    data.extend([1, 2, 3, 64, 4, 5, 6, 128]);
    let size = data.len() as u32 - 16;
    data[0x10..0x14].copy_from_slice(&size.to_le_bytes());
    let t2p::Picture::Rgba {
        width,
        height,
        data: rgba,
    } = t2p::decode(&data).unwrap()
    else {
        panic!("expected pixels")
    };
    assert_eq!(
        (width, height, rgba.as_slice()),
        (1, 2, [1, 2, 3, 128, 4, 5, 6, 255].as_slice())
    );
    data.truncate(0x40);
    data.extend(wrapped_png(b"a.png", b"png"));
    assert!(matches!(t2p::decode(&data).unwrap(), t2p::Picture::Png(png) if png.data == b"png"));
}

#[test]
fn bip_finds_tiles_and_their_images() {
    let mut tiles = Vec::new();
    for value in [1u32, 0, 4 | 2 << 16] {
        tiles.extend(value.to_le_bytes());
    }
    tiles.extend([7, 0, 0, 0, 0, 0, 0, 0]);
    for value in [2u16, 1, 2, 1, 4, 2, 4, 2] {
        tiles.extend(value.to_le_bytes());
    }
    tiles.extend(0u32.to_le_bytes());
    assert_eq!(tiles.len(), 40);
    let mut data = Vec::new();
    // Offsets are in 16-byte units behind the padded table.
    for value in [2u32, 0, 3] {
        data.extend(value.to_le_bytes());
    }
    data.resize(16, 0);
    data.extend(&tiles);
    data.resize(16 + 48, 0);
    data.extend(b"EMUARC__");
    data.extend(wrapped_png(b"tile", b"png"));
    let chunks = bip::chunks(&data, 4).unwrap();
    let chunks = [&chunks[0][..40], chunks[1]];
    let frames = bip::frames(&chunks).unwrap();
    assert_eq!((frames.len(), frames[0].size), (1, [4, 2]));
    let tile = &frames[0].tiles[0];
    assert_eq!(
        (tile.position, tile.size, tile.png.data),
        ([2, 1], [2, 1], b"png".as_slice())
    );
}

#[test]
fn adx_applies_scale_and_prediction() {
    let mut data = vec![0x80, 0, 0, 0x10, 3, 4, 4, 1];
    data.extend(8000u32.to_be_bytes());
    data.extend(3u32.to_be_bytes());
    data.extend([0, 0, 3, 0]);
    // Scale 99 + 1, residuals 1, -1, 0. Without a high-pass the predictor is 2x - y.
    data.extend([0, 99, 0x1f, 0x00]);
    let sound = adx::decode(&data).unwrap();
    assert_eq!(
        (sound.rate, sound.samples.as_slice()),
        (8000, [100, 100, 100].as_slice())
    );
    data[0x13] = 8;
    assert!(adx::decode(&data).is_err(), "encrypted sound is refused");
}

#[test]
fn remember11_listing_follows_jumps() {
    let mut data = vec![9, 0x0f, 6, 0, 0, 0, 8, 0];
    data.extend([0x02, 0, 0x17, 0, 5, 0x20, 3, 0, 0, 0]); // if mem1[5] == 3, to 0x17
    data.extend([0x73, 0, 0x18, 0]);
    data.extend([1, 0]);
    data.push(0x06);
    data[0x12..].copy_from_slice(&[0x06, 0, 0, 0, 0, 0, 0]);
    data.extend(b"hello\0");
    data[0x17] = 0x60;
    let (text, failed) = r11::listing(&data).unwrap();
    assert!(text.contains("0008 02 00 ->0017 mem1[5] 3 0"), "{text}");
    assert!(text.contains("0017 60"), "{text}");
    // The path then runs into the text.
    assert_eq!(failed, 1, "{text}");
}

struct Memory(Vec<(&'static str, Vec<u8>)>);

impl Files for Memory {
    fn append_files(&self) -> Vec<String> {
        self.0
            .iter()
            .filter(|f| f.0.ends_with(".snr"))
            .map(|f| f.0.to_owned())
            .collect()
    }

    fn size(&self, name: &str) -> anyhow::Result<Option<u64>> {
        Ok(self
            .0
            .iter()
            .find(|file| file.0 == name)
            .map(|file| file.1.len() as u64))
    }
    fn read(&self, name: &str, offset: u64, length: usize) -> anyhow::Result<Vec<u8>> {
        let file = self
            .0
            .iter()
            .find(|file| file.0 == name)
            .context("missing")?;
        Ok(bytes::slice(&file.1, offset as usize, length)?.to_vec())
    }
}

#[test]
fn game_is_recognised_and_finds_its_files() {
    let image = cps(&prt(0x65, 24, [1, 1], &[1, 2, 3, 0], false), 1, 0x10);
    let open = |start: &str, voices: &'static str| {
        let images = lnk(&[("ab01.cps", &image, false)]);
        Game::open(Box::new(Memory(vec![
            ("script.dat", lnk(&[(start, b"SC3\0", true)])),
            ("bg.dat", images.clone()),
            ("chara.dat", images),
            (voices, lnk(&[])),
            ("movie/opmov.e17", vec![0xff, 0, 1, 0xba, 9]),
        ])))
    };
    let ever17 = open("op00.scr", "voice.dat").unwrap();
    assert_eq!(ever17.profile, &EVER17);
    assert_eq!(ever17.script("op00").unwrap(), b"SC3\0");
    assert_eq!(ever17.background("AB01").unwrap().rgba, [3, 2, 1, 255]);
    assert!(ever17.character("AB01NA").is_err());
    assert_eq!(ever17.track(7).as_deref(), Some("bgm07"));
    let movie = ever17.movie("OPMOV").unwrap();
    assert_eq!(movie.as_deref(), Some("movie/opmov.e17"));
    assert!(ever17.movie("none").unwrap().is_none());
    let never7 = open("OP.SCR", "wave.dat").unwrap();
    assert_eq!(
        (never7.profile, never7.script_names()),
        (&NEVER7, vec!["op".to_owned()])
    );
    assert!(never7.character("AB01NA").is_ok() && never7.character("AB01D").is_ok());
    assert!(
        open("op.scr", "voice.dat").is_err(),
        "other games are refused"
    );
}

#[test]
fn append_choices_branch_and_restore_in_the_same_folder() {
    let game = Game::open(Box::new(Memory(vec![
        ("script.dat", lnk(&[("op.scr", b"SC3\0", false)])),
        ("bg.dat", lnk(&[])),
        ("chara.dat", lnk(&[])),
        ("wave.dat", lnk(&[])),
        (
            "append/sub/start.snr",
            br#"SCRIP-400
Reg
{
result
}
:START
Select result
{
"Stay"
"Go"
}
if result == 0,finish
Load "Next.snr"
:finish
End"#
                .to_vec(),
        ),
        (
            "append/sub/next.snr",
            b"Reg\n{\n}\n:START\nif result == 1,ok\nEnd\n:ok\nWait 12\nEnd".to_vec(),
        ),
        (
            "append/sub/bad.snr",
            b"Reg\n{\n}\nLoad ../outside.snr".to_vec(),
        ),
        ("append/sub/missing.snr", b"Reg\n{\n}\nGoto absent".to_vec()),
    ])))
    .unwrap();
    assert_eq!(game.append_entries(), ["append/sub/start.snr"]);
    assert!(game.script("append/sub/bad.snr").is_err());
    assert!(game.script("append/sub/missing.snr").is_err());
    let mut vm = Machine::starting(game.profile, &game.append_entries()[0], &game, 1).unwrap();
    assert_eq!(vm.run(&game, 100).unwrap(), Stop::Choice);
    let saved = vm.save();
    vm.choose(0).unwrap();
    assert_eq!(vm.run(&game, 100).unwrap(), Stop::End);
    vm.load(&saved, &game).unwrap();
    vm.choose(1).unwrap();
    assert_eq!(vm.run(&game, 100).unwrap(), Stop::Delay(12));
    assert!(vm.position().starts_with("append/sub/next.snr "));
    assert_eq!(vm.run(&game, 100).unwrap(), Stop::End);
}

/// Set `CRYSIRROR_KID_GAME` to the folder of an installed *Ever17* or *Never7*.
#[test]
#[ignore = "needs an owned KID PC game"]
fn installed_game_scripts_decode() {
    let folder = std::env::var_os("CRYSIRROR_KID_GAME").expect("CRYSIRROR_KID_GAME");
    let game = Game::open(Box::new(Folder::open(folder).unwrap())).unwrap();
    let mut failed = Vec::new();
    let names = game.script_names();
    println!("{} archived scripts", names.len());
    for name in names {
        let script = Script::parse(game.script(&name).unwrap()).unwrap();
        let count = code::listing(&script, game.profile, Default::default()).1;
        if count > 0 {
            failed.push((name, count));
        }
    }
    assert!(failed.is_empty(), "blocks that do not decode: {failed:?}");
}

/// Plays the story with changing choices and checks everything it asks for. What
/// the machine skipped or could not load fails the test.
#[test]
#[ignore = "needs an owned KID PC game"]
fn installed_game_plays() {
    let folder = std::env::var_os("CRYSIRROR_KID_GAME").expect("CRYSIRROR_KID_GAME");
    let game = Game::open(Box::new(Folder::open(folder).unwrap())).unwrap();
    let mut progress = Default::default();
    let (mut seen, mut missing) = (BTreeSet::new(), BTreeSet::new());
    let mut left_out = BTreeSet::new();
    for round in 1..=12u64 {
        let mut machine = Machine::new(game.profile, &game, round).unwrap();
        machine.lenient = false;
        machine.set_progress(progress);
        let mut pages = 0;
        let mut ended = false;
        let mut branch = round;

        // Long enough for a whole route; a loop without an end stops here too.
        for _ in 0..200_000u64 {
            machine.now += 100;
            let stop = machine
                .run(&game, 100_000)
                .unwrap_or_else(|e| panic!("round {round}: {e:#}"));
            let mut check = |kind: &str, name: &str, load: &dyn Fn() -> anyhow::Result<()>| {
                if seen.insert(format!("{kind} {name}"))
                    && let Err(error) = load()
                {
                    missing.insert(format!("{kind} {name}: {error:#}"));
                }
            };
            if let Background::Image { file, .. } = &machine.scene().background {
                check("image", file, &|| game.background(file).map(drop));
            }
            for character in machine.scene().characters.values() {
                let file = &character.file;
                check("character", file, &|| game.character(file).map(drop));
            }
            for event in machine.take_events() {
                match &event {
                    Event::Score(_) => {
                        check("score", "score", &|| game.picture(3, "score").map(drop))
                    }
                    Event::Effect(48 | 49) if game.profile == &EVER17 => {
                        for name in ["map_coment", "map_cur", "map_root"] {
                            check("map", name, &|| game.picture(3, name).map(drop));
                        }
                    }
                    Event::Voice(name) => check("voice", name, &|| game.voice(name).map(drop)),
                    Event::Sound { name, .. } => {
                        check("sound", name, &|| game.sound(name).map(drop));
                    }
                    Event::Music { track, .. } => {
                        let name = game.track(*track).unwrap_or_default();
                        check("music", &name, &|| game.music(&name).map(drop));
                    }
                    _ => {}
                }
            }
            match stop {
                Stop::Choice => {
                    let options = machine.choice().unwrap().options.iter().enumerate();
                    let open: Vec<_> = options.filter(|(_, option)| option.1).collect();
                    // Keep branch selection independent of the number of intervening waits.
                    let pick = open[branch as usize % open.len()].0;
                    branch = branch
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1)
                        .rotate_left(23);
                    machine.choose(pick).unwrap();
                }
                Stop::Text => pages += 1,
                Stop::Movie(ref name) => check("movie", name, &|| {
                    game.movie(name)?.context("movie missing").map(drop)
                }),
                Stop::Budget => panic!("round {round} loops at {}", machine.position()),
                Stop::End => {
                    ended = true;
                    break;
                }
                _ => {}
            }
        }
        assert!(
            ended,
            "round {round} did not finish at {}",
            machine.position()
        );
        let chapter = machine.scene().chapter.clone().unwrap_or_default();
        println!(
            "round {round}: {pages} pages, ends at {} {chapter}",
            machine.position()
        );
        left_out.extend(machine.left_out.keys().cloned());
        progress = machine.progress;
    }
    assert!(left_out.is_empty(), "{left_out:#?}");
    println!("left out: {left_out:#?}");
    assert!(missing.is_empty(), "{missing:#?}");
}

/// The same folder; any KID PC game with `*.dat` archives works here.
#[test]
#[ignore = "needs an owned KID PC game"]
fn installed_game_decodes() {
    let folder = std::env::var_os("CRYSIRROR_KID_GAME").expect("CRYSIRROR_KID_GAME");
    let mut checked = 0;
    for file in std::fs::read_dir(folder).unwrap() {
        let path = file.unwrap().path();
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("dat"))
        {
            continue;
        }
        let data = std::fs::read(&path).unwrap();
        if !data.starts_with(b"LNK\0") {
            continue;
        }
        let archive = lnk_file::Archive::new(&data).unwrap();
        for entry in &archive.entries {
            let contents = archive.read(entry).unwrap();
            if contents.starts_with(b"CPS\0") {
                let image =
                    cps_file::unpack(&contents).unwrap_or_else(|e| panic!("{}: {e:#}", entry.name));
                prt_file::decode(&image).unwrap_or_else(|e| panic!("{}: {e:#}", entry.name));
            } else if contents.starts_with(b"WAF\0") {
                waf_file::decode(&contents).unwrap_or_else(|e| panic!("{}: {e:#}", entry.name));
            }
            checked += 1;
        }
    }
    assert!(checked > 0, "no LNK archive found");
}

/// A picture of 31 x 30 pixels from two PSP tiles, one of them over the edge, or of
/// 48 x 16 from three PS2 tiles.
#[test]
fn tile_images_are_put_together() {
    for (cell, size, width) in [(32usize, 30usize, 31usize), (16, 16, 48)] {
        let columns = width.div_ceil(size);
        let mut data = Vec::new();
        let words = [5u32, 24, 0, 48, 48 + 1024, 0];
        words.iter().for_each(|v| data.extend(v.to_le_bytes()));
        for value in [1, 1, 0, 0, width as u16, size as u16, 2, 1] {
            data.extend(value.to_le_bytes());
        }
        data.extend([0, 0, columns as u8, 1]);
        data.resize(48, 0);
        for color in 0..256 {
            data.extend([color as u8, 0, 0, 100]);
        }
        // Every tile of the sheet has its own colour, and its border another one.
        let border = (cell - size) / 2;
        for y in 0..cell {
            for x in 0..512 {
                let inner = |at: usize| (border..border + size).contains(&(at % cell));
                let edge = !inner(x) || !inner(y);
                data.push(if edge { 99 } else { (x / cell) as u8 });
            }
        }
        let pictures = tiles::decode(&data).unwrap();
        assert_eq!((pictures.len(), pictures[0].width), (1, width));
        let alpha = if cell == 16 { 200 } else { 100 };
        let row: Vec<_> = pictures[0].rgba[..width * 4].chunks_exact(4).collect();
        for (x, pixel) in row.iter().enumerate() {
            assert_eq!(**pixel, [1 + (x / size) as u8, 0, 0, alpha], "{x}");
        }
        assert!(tiles::decode(&data[..data.len() - 1024]).is_err());
        data[0] = 6;
        assert!(tiles::decode(&data).is_err());
    }
}

/// *Ever17*'s own start runs strictly through its routines to the title menu, which
/// waits for the reader in `startup` block 21.
#[test]
#[ignore = "needs an owned KID PC game"]
fn installed_game_starts_with_its_program() {
    let folder = std::env::var_os("CRYSIRROR_KID_GAME").expect("CRYSIRROR_KID_GAME");
    let game = Game::open(Box::new(Folder::open(folder).unwrap())).unwrap();
    if game.profile.program.is_empty() {
        play_append_scenarios(&game);
        return;
    }
    let mut machine = Machine::program(game.profile, &game, 1).unwrap();
    let mut wait = 0;
    for tick in 0..600u64 {
        machine.now = tick * 1000 / 60;
        machine.take_events();
        machine
            .tick(&game)
            .unwrap_or_else(|e| panic!("tick {tick}: {e:#}"));
        wait -= 1;
        while wait <= 0 {
            match machine
                .run(&game, 10_000)
                .unwrap_or_else(|e| panic!("tick {tick}: {e:#}"))
            {
                Stop::Delay(ticks) => wait = ticks,
                _ => wait = 1,
            }
        }
    }
    assert_eq!(machine.position(), "startup block 21 at 0x5");
    assert!(machine.left_out.is_empty(), "{:?}", machine.left_out);
}

#[test]
#[ignore = "needs an owned KID PC game"]
fn installed_game_menu_and_credits() {
    let folder = std::env::var_os("CRYSIRROR_KID_GAME").expect("CRYSIRROR_KID_GAME");
    let game = Game::open(Box::new(Folder::open(folder).unwrap())).unwrap();
    if game.profile.program.is_empty() {
        let mut machine = Machine::new(game.profile, &game, 1).unwrap();
        for _ in 0..500 {
            match machine.run(&game, 10000).unwrap() {
                Stop::Text => return,
                Stop::End => break,
                _ => {}
            }
        }
        panic!("no dialogue at {}", machine.position());
    }
    use crysirror_kid::machine::Scripts;
    assert!(
        !game
            .credit_rows(0, crysirror_kid::text::Encoding::Japanese)
            .unwrap()
            .is_empty()
    );
    let mut player = crysirror_kid::program::ProgramPlayer::new(game.profile, game, 1).unwrap();
    for tick in 0..1000 {
        let keys = match tick {
            165 | 375 => 256,
            230 => 32,
            _ => 0,
        };
        player
            .frame(keys, Some([342, if tick < 300 { 362 } else { 322 }]))
            .unwrap();
        player.movie_done();
    }
    assert!(
        player.machine.position().starts_with("op00 conversation"),
        "{}",
        player.machine.position()
    );
    assert!(player.machine.left_out.is_empty());
    assert!(player.left_out().is_empty(), "{:?}", player.left_out());
    let position = player.machine.position();
    let data = player.machine.save();
    player.machine.load(&data, &player.library).unwrap();
    assert_eq!(player.machine.position(), position);
    player.frame(0, None).unwrap();
}

fn play_append_scenarios(game: &Game) {
    let mut seen = BTreeSet::new();
    for entry in game.append_entries() {
        let mut endings = BTreeSet::new();
        for round in 0..4 {
            let mut vm = Machine::starting(game.profile, entry, game, 1).unwrap();
            let mut pages = 0;
            let mut picks = 0;
            let mut ended = false;
            for _ in 0..50000 {
                vm.now += 1000;
                vm.tick(game).unwrap();
                let stop = vm
                    .run(game, 10000)
                    .unwrap_or_else(|e| panic!("{} {e:#}", vm.position()));
                if let Background::Image { file, .. } = &vm.scene().background
                    && seen.insert(("bg", file.clone()))
                {
                    game.background(file).unwrap();
                }
                for ch in vm.scene().characters.values() {
                    if seen.insert(("ch", ch.file.clone())) {
                        game.character(&ch.file).unwrap();
                    }
                }
                for event in vm.take_events() {
                    if let Event::Sound { name, .. } = event
                        && seen.insert(("se", name.clone()))
                    {
                        game.sound(&name).unwrap();
                    }
                }
                match stop {
                    Stop::End => {
                        ended = true;
                        break;
                    }
                    Stop::Text => {
                        vm.mark_read();
                        pages += 1;
                    }
                    Stop::Choice => {
                        let choices = vm.choice().unwrap().options.len();
                        let pick = if entry.ends_with("/testmode.snr") && picks > 0 {
                            1
                        } else if picks == 7 {
                            0
                        } else {
                            round
                        };
                        vm.choose(pick % choices).unwrap();
                        picks += 1;
                    }
                    _ => {}
                }
            }
            println!("APP {entry} {pages} {picks} {}", vm.position());
            assert!(ended && pages > 0);
            assert!(vm.left_out.is_empty());
            endings.insert(vm.position());
        }
        if entry.ends_with("/c_yuka0.snr") {
            assert!(endings.iter().any(|s| s.contains("/c_yuka7.snr ")));
        }
    }
}
