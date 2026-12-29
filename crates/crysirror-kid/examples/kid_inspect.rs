// SPDX-License-Identifier: MPL-2.0
//! Lists a KID archive or a single file and checks that everything known decodes.
//! `kid_inspect FILE [OUTPUT_DIR]`: with an output folder, decoded files are written
//! there as well (`.ppm` and `.png` images, `.wav` sound, `.txt` scenario listings).
//! Scenario files are read as *Ever17*; put `never7` in front for *Never7*, and
//! `english`, `gbk` or `big5` for text that is not plain Shift-JIS.
//!
//! `kid_inspect report GAME_DIR` prints which instructions and numbers the scripts of a
//! game use that are not understood yet, and none of its text.
//!
//! `kid_inspect frames GAME_DIR COUNT OUT.ppm` runs the program's own presentation for
//! that many frames without input, movies left out, and writes the last screen.
use anyhow::{Context, Result, ensure};
use crysirror_kid::{
    adx, afs, bip, code, cps, lnd, lnk, lzss,
    machine::{Event, Machine, Scripts, Stop},
    player::Request,
    profile::{EVER17, NEVER7, Profile},
    program::ProgramPlayer,
    prt, r11,
    resources::{Folder, Game},
    scr::Script,
    t2p,
    text::Encoding,
    tiles, waf,
};
use std::{borrow::Cow, fs, path::Path};

/// Name, `BIP` offset shift and contents.
type Source<'a> = (String, u32, Result<Cow<'a, [u8]>>);

/// Extensions and contents to write.
type Decoded = Vec<(String, Vec<u8>)>;

fn ppm(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let mut out = format!("P6 {width} {height} 255\n").into_bytes();
    out.extend(rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
    out
}

fn sound(sound: &waf::Sound) -> Result<(String, Decoded)> {
    let text = format!(
        "sound {} Hz, {} channels, {} samples",
        sound.rate,
        sound.channels,
        sound.samples.len()
    );
    Ok((text, vec![("wav".into(), sound.wav()?)]))
}

/// The listing is written even when blocks fail, so the failures can be read in place.
fn listing((text, failed): (String, usize)) -> Result<(String, Decoded)> {
    let summary = if failed == 0 {
        "scenario".to_owned()
    } else {
        format!("scenario, {failed} blocks do not decode")
    };
    Ok((summary, vec![("txt".into(), text.into_bytes())]))
}

/// The contents of a `BIP`, which are images, a scenario or unknown.
fn bip_contents(data: &[u8], shift: u32) -> Result<(String, Decoded)> {
    if let Ok(frames) = bip::chunks(data, shift).and_then(|chunks| bip::frames(&chunks)) {
        let tiles = frames.iter().flat_map(|frame| &frame.tiles);
        let images = tiles
            .enumerate()
            .map(|(i, tile)| (format!("{i:02}.png"), tile.png.data.to_vec()));
        return Ok((
            format!("BIP image, {} frames", frames.len()),
            images.collect(),
        ));
    }
    if let Ok(pictures) = tiles::decode(data) {
        let images = pictures.iter().enumerate().map(|(i, picture)| {
            let (width, height) = (picture.width as u32, picture.height as u32);
            (format!("{i:02}.ppm"), ppm(width, height, &picture.rgba))
        });
        return Ok((
            format!("tile image, {} pictures", pictures.len()),
            images.collect(),
        ));
    }
    match r11::listing(data) {
        Ok(result) => listing(result),
        Err(_) => Ok((
            format!("BIP, {} bytes unpacked", data.len()),
            vec![("bin".into(), data.to_vec())],
        )),
    }
}

/// What the file is, and its decoded form.
fn inspect(
    name: &str,
    data: &[u8],
    shift: u32,
    game: (&Profile, Encoding),
) -> Result<(String, Decoded)> {
    let name = name.to_ascii_lowercase();
    if data.starts_with(lnd::MAGIC) {
        return inspect(&name, &lnd::unpack_file(data)?, shift, game);
    }
    if data.starts_with(b"CPS\0") || data.starts_with(b"PRT\0") {
        let image = if data.starts_with(b"CPS\0") {
            prt::decode(&cps::unpack(data)?)?
        } else {
            prt::decode(data)?
        };
        let text = format!(
            "image {}x{} alpha={} offset={:?} base={}",
            image.width, image.height, image.has_alpha, image.offset, image.base_width
        );
        return Ok((
            text,
            vec![("ppm".into(), ppm(image.width, image.height, &image.rgba))],
        ));
    }
    if data.starts_with(b"WAF\0") {
        return sound(&waf::decode(data)?);
    }
    if data.starts_with(b"SC3\0") {
        return listing(code::listing(
            &Script::parse(data.to_vec())?,
            game.0,
            game.1,
        ));
    }
    if name.ends_with(".adx") || data.starts_with(&[0x80, 0]) {
        return sound(&adx::decode(data)?);
    }
    if name.ends_with(".t2p") {
        let unpacked;
        let data = if data.starts_with(b"TIM2") {
            data
        } else {
            unpacked = lzss::unpack(data)?;
            &unpacked
        };
        return Ok(match t2p::decode(data)? {
            t2p::Picture::Rgba {
                width,
                height,
                data,
            } => (
                format!("image {width}x{height}"),
                vec![("ppm".into(), ppm(width.into(), height.into(), &data))],
            ),
            t2p::Picture::Png(png) => ("wrapped PNG".into(), vec![("png".into(), png.data.into())]),
        });
    }
    if name.ends_with(".bip") {
        return bip_contents(&lzss::unpack(data)?, shift);
    }
    // Header bytes of formats that still have to be worked out.
    Ok((
        format!("unknown, starts {:02x?}", &data[..data.len().min(32)]),
        Vec::new(),
    ))
}

/// Ten seconds of the start, without its text.
fn run_startup(machine: &mut Machine, game: &Game) -> Result<()> {
    let mut wait = 0;
    let mut last = None;
    let mut surface_ops = 0;
    for tick in 0..600 {
        machine.now = tick * 1000 / 60;
        surface_ops += machine
            .take_events()
            .iter()
            .filter(|event| matches!(event, Event::Surface(_)))
            .count();
        if machine.tick(game)? {
            wait = 0;
        }
        wait -= 1;
        for _ in 0..100 {
            if wait > 0 {
                break;
            }
            let stop = machine.run(game, 10_000)?;
            if last.as_ref() != Some(&stop) {
                println!("tick {tick}: {stop:?} at {}", machine.position());
            }
            match &stop {
                Stop::Delay(ticks) => wait = *ticks,
                Stop::Choice => machine.choose(0)?,
                Stop::End => break,
                Stop::Budget => wait = 1,
                _ => {}
            }
            last = Some(stop);
        }
    }
    println!("surface changes: {surface_ops}");
    for (id, surface) in machine.surfaces() {
        println!(
            "  surface {id}: {}x{} {:?}",
            surface.width, surface.height, surface.cells
        );
    }
    for sprite in machine.sprites(false) {
        println!("  sprite {sprite:?}");
    }
    Ok(())
}

/// Prints music file names and a survey of the scripts.
fn report(folder: &Path) -> Result<()> {
    let game = Game::open(Box::new(Folder::open(folder)?))?;
    println!("# {}", game.profile.name);
    println!("music: {}", game.music_names().join(" "));
    let mut survey = code::Survey::default();
    for name in game.script_names() {
        match game.script(&name).and_then(Script::parse) {
            Ok(script) => survey.add(&name, &script, game.profile),
            Err(error) => survey.failed.push(format!("{name} {error:#}")),
        }
    }
    print!("{survey}");
    // How far the game's own start gets, which brings up the original title screen.
    // With the program's routines read it runs strictly; otherwise it leaves out what
    // it does not know.
    let program = !game.profile.program.is_empty();
    println!(
        "# startup{}",
        if program { " (program)" } else { " (lenient)" }
    );
    let machine = if program {
        Machine::program(game.profile, &game, 1)
    } else {
        Machine::starting(game.profile, "startup", &game, 1)
    };
    match machine {
        Ok(mut machine) => {
            machine.lenient = !program;
            if let Err(error) = run_startup(&mut machine, &game) {
                println!("stopped: {error:#}");
            }
            println!("at the end: {}", machine.position());
            for (what, count) in &machine.left_out {
                println!("  {count} x {what}");
            }
        }
        Err(error) => println!("does not start: {error:#}"),
    }
    Ok(())
}

/// The program's screen after some frames.
fn frames(folder: &Path, count: u32, out: &Path) -> Result<()> {
    let game = Game::open(Box::new(Folder::open(folder)?))?;
    let profile = game.profile;
    let mut player = ProgramPlayer::new(profile, game, 1)?;
    for frame in 0..count {
        player.frame(0, None)?;
        for request in player.take_requests() {
            if let Request::Movie(name) = request {
                println!("frame {frame}: movie {name}");
                player.movie_done();
            }
        }
    }
    println!("at the end: {}", player.machine.position());
    for problem in player.left_out() {
        println!("  {problem}");
    }
    let rgba = player.take_picture().unwrap_or_default();
    fs::write(out, ppm(800, 600, &rgba))?;
    Ok(())
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1).peekable();
    if args.next_if(|arg| arg == "frames").is_some() {
        let usage = "usage: kid_inspect frames GAME_DIR COUNT OUT.ppm";
        let folder = args.next().context(usage)?;
        let count = args.next().context(usage)?.to_string_lossy().parse()?;
        let out = args.next().context(usage)?;
        return frames(Path::new(&folder), count, Path::new(&out));
    }
    if args.next_if(|arg| arg == "report").is_some() {
        let folder = args.next().context("usage: kid_inspect report GAME_DIR")?;
        return report(Path::new(&folder));
    }
    let never7 = args.next_if(|arg| arg == "never7").is_some();
    let profile = if never7 { &NEVER7 } else { &EVER17 };
    let mut encoding = Encoding::Japanese;
    for (name, other) in [
        ("english", Encoding::English),
        ("gbk", Encoding::Simplified),
        ("big5", Encoding::Traditional),
    ] {
        if args.next_if(|arg| arg == name).is_some() {
            encoding = other;
        }
    }
    let source = args
        .next()
        .context("usage: kid_inspect [never7] [english|gbk|big5] FILE [OUTPUT_DIR]")?;
    let output = args.next();
    let data = fs::read(&source)?;
    let mut files: Vec<Source> = Vec::new();
    if data.starts_with(b"LNK\0") {
        let archive = lnk::Archive::new(&data)?;
        files.extend(
            archive
                .entries
                .iter()
                .map(|e| (e.name.clone(), 0, archive.read(e))),
        );
    } else if data.starts_with(b"AFS") {
        let entries = afs::index(&data)?.into_iter();
        files.extend(entries.map(|e| {
            let shift = e.bip_shift();
            (e.name, shift, Ok(data[e.offset..e.offset + e.size].into()))
        }));
    } else {
        let name = Path::new(&source)
            .file_name()
            .context("the file has no name")?;
        files.push((
            name.to_string_lossy().into_owned(),
            4,
            Ok(data.as_slice().into()),
        ));
    }
    if let Some(output) = &output {
        fs::create_dir_all(output)?;
    }
    let mut failed = 0;
    let total = files.len();
    for (name, shift, contents) in files {
        match contents
            .and_then(|data| Ok((inspect(&name, &data, shift, (profile, encoding))?, data)))
        {
            Ok(((text, decoded), data)) => {
                println!("{name}\t{}\t{text}", data.len());
                if let Some(output) = &output {
                    ensure!(
                        !name.contains(['/', '\\', ':']) && !name.starts_with('.'),
                        "unsafe file name {name:?}"
                    );
                    let path = Path::new(output).join(&name);
                    if decoded.is_empty() {
                        fs::write(&path, &data)?;
                    }
                    for (extension, bytes) in decoded {
                        fs::write(format!("{}.{extension}", path.display()), bytes)?;
                    }
                }
            }
            Err(error) => {
                failed += 1;
                println!("{name}\tFAILED\t{error:#}");
            }
        }
    }
    println!("{total} files, {failed} failed");
    Ok(())
}
