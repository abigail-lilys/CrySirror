// SPDX-License-Identifier: MPL-2.0
//! `leaf_inspect list GAME_DIR [OUTPUT_DIR]` lists the files in the game's archives, and
//! writes them to the output folder if there is one: `.tga`, `.bmp`, `.OGG`, `.WAV` and
//! the scripts, as they are.
//!
//! `leaf_inspect report GAME_DIR [ROUNDS]` checks the game's scripts and images, plays
//! the story, and prints which functions, numbers and files this crate does not
//! understand or find. It prints none of the game's text.
use anyhow::{Context, Result, bail, ensure};
use crysirror_leaf::{
    engine::Progress,
    files::{Files, Folder, Store},
    lf,
    resources::{Edition, Game},
    survey,
};
use std::{fs, path::Path};

const USAGE: &str = "usage: leaf_inspect list GAME_DIR [OUTPUT_DIR] | report GAME_DIR [ROUNDS]";

fn list(folder: &str, output: Option<&str>) -> Result<()> {
    let files = Folder::open(folder)?;
    let mut failed = 0;
    let store = Store::open(Box::new(Folder::open(folder)?))?;
    for (path, _, entries) in store.archives() {
        for entry in entries {
            println!("{path}\t{}\t{} bytes", entry.name, entry.size);
            let Some(output) = output else { continue };
            let name = &entry.name;
            ensure!(
                !name.contains(['/', '\\', ':']) && !name.starts_with('.'),
                "unsafe file name {name:?}"
            );
            let folder = Path::new(output).join(path.replace('/', "_"));
            fs::create_dir_all(&folder)?;
            let data = files.read(path, entry.offset, entry.size);
            match data.and_then(|data| entry.unpack(data)) {
                Ok(data) => fs::write(folder.join(name), data)?,
                Err(error) => {
                    failed += 1;
                    println!("{path}\t{name}\tFAILED\t{error:#}");
                }
            }
        }
    }
    ensure!(failed == 0, "{failed} files cannot be unpacked");
    Ok(())
}

fn images(store: &Store) {
    println!("# images");
    let (count, failed) = survey::images(store);
    println!("{count} images, {} fail", failed.len());
    for failed in failed {
        println!("  {failed}");
    }
}

fn played(played: survey::Played) {
    println!("lines: {}, choices: {}", played.lines, played.choices);
    let scripts: Vec<_> = played.scripts.iter().map(String::as_str).collect();
    println!("scripts: {}", scripts.join(" "));
    for problem in played.problems {
        println!("  {problem}");
    }
    if let Some(stopped) = played.stopped {
        println!("STOPPED: {stopped}");
    }
}

fn archives(store: &Store) {
    for (path, size, entries) in store.archives() {
        println!("{path}: {size} bytes, {} files", entries.count());
    }
}

/// A game with `LF` scripts.
fn older(game: &lf::Game, rounds: usize) -> Result<()> {
    println!("# {}", game.profile().name);
    archives(&game.store);
    println!("# scripts");
    let mut text = String::new();
    lf::survey::scripts(game).write(&mut text)?;
    print!("{text}");
    images(&game.store);
    let mut progress = lf::engine::Progress::default();
    for round in 0..rounds {
        println!("# round {round}");
        played(lf::survey::play(game, round, &mut progress)?);
    }
    Ok(())
}

fn report(folder: &str, rounds: usize) -> Result<()> {
    if let Some(game) = lf::Game::open(Box::new(Folder::open(folder)?))? {
        return older(&game, rounds);
    }
    let game = Game::open(Box::new(Folder::open(folder)?), Edition::Auto)?;
    println!("# {}", game.profile().name);
    println!(
        "Chinese: {}, own font: {}",
        game.chinese,
        game.has_letters()
    );
    archives(&game.store);
    println!("# scripts");
    let mut text = String::new();
    survey::scripts(&game).write(&game, &mut text)?;
    print!("{text}");
    images(&game.store);
    let mut progress = Progress::default();
    for round in 0..rounds {
        for (title, script) in game.starts() {
            println!("# round {round}: {title}");
            played(survey::play(&game, script, round, &mut progress)?);
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
    match arguments[..] {
        ["list", folder] => list(folder, None),
        ["list", folder, output] => list(folder, Some(output)),
        ["report", folder] => report(folder, 4),
        ["report", folder, rounds] => report(folder, rounds.parse().context(USAGE)?),
        _ => bail!(USAGE),
    }
}
