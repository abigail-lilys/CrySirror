// SPDX-License-Identifier: MPL-2.0
//! Effects on the whole screen, films from memory, a restart, and pictures of saves.

mod common;

use anyhow::{Context, Result, ensure};
use common::*;
use crysirror_core::service::buttons as key;
use crysirror_mages::{files::Mount, page::Phase, pictures, scene::background::WAVES, vars::*};
use serde_json::Value;

/// The numbers and the blend of every program in what is shown, the outermost first.
fn programs(value: &Value, found: &mut Vec<(Vec<f32>, Option<String>)>) {
    let program = &value["filter"]["program"];
    if program.is_object() {
        let numbers = program["params"].as_array().expect("numbers");
        let number = |word: &Value| f32::from_bits(word.as_u64().expect("a word") as u32);
        let blend = value["blend"].as_str().map(str::to_owned);
        found.push((numbers.iter().map(number).collect(), blend));
    }
    match value {
        Value::Array(parts) => parts.iter().for_each(|part| programs(part, found)),
        Value::Object(parts) => parts.values().for_each(|part| programs(part, found)),
        _ => {}
    }
}

fn shown(run: &Run) -> Vec<(Vec<f32>, Option<String>)> {
    let mut found = Vec::new();
    for layer in run.screen.layers.values() {
        programs(layer, &mut found);
    }
    found
}

fn first_line(run: &mut Run) -> Result<()> {
    run.until("the first line", |run| {
        run.session.engine.pages[0].phase() == Phase::Shown
    })
}

#[test]
fn effects_cover_what_lies_under_them() -> Result<()> {
    let mut game = game();
    game.files.insert(
        (Mount::Script, STORY),
        story(|script| {
            script.set(SW_EFF_WAVE_PRI, 40);
            script.put(0x10, 0x30, &[B(10)]);
            let wave = [0xF, 6, 0, 0x100, 0x400].map(E);
            script.put(0x10, 0x30, &[&[B(11)], &wave[..]].concat());
        }),
    );
    let mut run = Run::new(&game)?;
    first_line(&mut run)?;
    ensure!(shown(&run).is_empty(), "an effect nobody asked for");

    let vars = &mut run.engine().vars;
    (vars[SW_FEATHERING], vars[SW_FEATHERING_PRI]) = (6, 20);
    (vars[SW_MOSAIC], vars[SW_MOSAIC_PRI]) = (8, 30);
    vars.set_flag(SF_BGEFF1DISP, true);
    run.frames(1)?;
    let found = shown(&run);
    // From the outside in: the waves, the squares, and the blur across and down.
    let kinds: Vec<_> = found.iter().map(|(numbers, _)| numbers[0]).collect();
    assert_eq!(kinds, [2.0, 1.0, 0.0, 0.0]);
    assert_eq!(found[0].0.len(), 4 * (2 + WAVES));
    assert_eq!(found[0].0[8..10], [15.0, 6.0]);
    assert_eq!(found[1].0[4], 8.0);
    assert_eq!(found[2].0[4..6], [1.0, 0.0]);
    assert_eq!(found[3].0[4..6], [0.0, 1.0]);

    // The waves move on, and stop with their flag.
    let phase = found[0].0[10];
    run.frames(1)?;
    ensure!(shown(&run)[0].0[10] != phase, "the waves stand still");
    let vars = &mut run.engine().vars;
    vars.set_flag(SF_BGEFF1DISP, false);
    (vars[SW_FEATHERING], vars[SW_MOSAIC]) = (0, 0);
    run.frames(1)?;
    ensure!(shown(&run).is_empty(), "an effect stays");
    assert_eq!(run.engine().problems, Default::default());
    Ok(())
}

#[test]
fn a_captured_picture_hides_a_background_where_it_is_black() -> Result<()> {
    let mut run = Run::new(&game())?;
    first_line(&mut run)?;
    let vars = &mut run.engine().vars;
    vars.set_flag(SF_MASK_CAPTURE, true);
    vars[SW_MASK_CAPTURE_PRI] = 50;
    run.frames(1)?;
    let vars = &mut run.engine().vars;
    vars.set_flag(SF_MASK_CAPTURE, false);
    vars[SW_BG1FADETYPE] = 23;
    vars[SW_BG1FADECT] = 256;
    run.frames(1)?;
    let found = shown(&run);
    let [(numbers, blend)] = &found[..] else {
        anyhow::bail!("{} programs", found.len());
    };
    assert_eq!(numbers[0], 3.0);
    assert_eq!(blend.as_deref(), Some("destination_in"));
    Ok(())
}

#[test]
fn a_film_loaded_ahead_plays_and_waits() -> Result<()> {
    let mut game = game();
    game.files.insert((Mount::Movie, 7), b"film".to_vec());
    game.files.insert(
        (Mount::Script, STORY),
        story(|script| {
            script.put(0x01, 0x29, &[E(7)]);
            script.put(0x01, 0x2A, &[B(0), B(0), E(0)]);
        }),
    );
    let mut run = Run::new(&game)?;
    run.until("the film", |run| !run.screen.movies.is_empty())?;
    assert_eq!(run.screen.movies.values().copied().collect::<Vec<_>>(), [7]);
    for paused in [true, false] {
        run.engine().movies.pause(paused);
        run.frames(1)?;
        ensure!(run.screen.paused.values().all(|now| *now == paused));
        ensure!(!run.screen.paused.is_empty(), "nobody heard of it");
    }
    Ok(())
}

#[test]
fn a_restart_keeps_saves_and_begins_again() -> Result<()> {
    let mut run = Run::new(&game())?;
    first_line(&mut run)?;
    let now = run.engine().now;
    let engine = run.engine();
    engine.vars[ANSWER] = 5;
    ensure!(engine.save.store(3, now), "nothing to save");
    engine.restart = true;
    run.frames(1)?;
    ensure!(run.engine().vars[ANSWER] == 0, "a word is left");
    ensure!(run.engine().save.full[3].is_some(), "the save is gone");
    ensure!(run.screen.playing.is_empty(), "a sound goes on");
    first_line(&mut run)?;
    run.screen.playing.clear();
    run.press(key::ENTER)?;
    run.until("the choice", |run| {
        run.session.engine.ui.choice.fade.shown()
    })?;
    assert_eq!(run.engine().problems, Default::default());
    Ok(())
}

#[test]
fn saves_keep_their_pictures() -> Result<()> {
    let game = game();
    let mut run = Run::new(&game)?;
    first_line(&mut run)?;
    let vars = &mut run.engine().vars;
    (vars[SW_MOSAIC], vars[SW_MOSAIC_PRI]) = (8, 30);
    run.frames(1)?;
    let engine = run.engine();
    engine.save.picture = engine.last_picture();
    let now = engine.now;
    ensure!(engine.save.store(3, now), "nothing to save");
    let kept = engine.save.full[3]
        .as_ref()
        .and_then(|entry| entry.picture.clone())
        .context("no picture")?;
    engine.write_saves();

    let mut run = Run::new(&game)?;
    run.engine().read_saves();
    let entry = run.engine().save.full[3].as_ref().context("no save")?;
    let read = entry.picture.as_ref().context("the picture is gone")?;
    assert_eq!(**read, *kept);

    // Damaged ones are told from good ones.
    let good = game.saved.lock().unwrap()[pictures::FILE].clone();
    assert_eq!(pictures::read(&good)?.len(), 1);
    let duplicate = [&good[..], &good[4..]].concat();
    assert!(pictures::read(&duplicate).is_err());
    let mut invalid = good.clone();
    invalid[4..8].copy_from_slice(&96u32.to_le_bytes());
    assert!(pictures::read(&invalid).is_err());
    for length in [1u32, 65537, u32::MAX] {
        let mut invalid = good.clone();
        invalid[32..36].copy_from_slice(&length.to_le_bytes());
        assert!(pictures::read(&invalid).is_err());
    }
    for length in [3, 10, good.len() - 1] {
        ensure!(pictures::read(&good[..length]).is_err(), "{length} bytes");
    }
    game.saved
        .lock()
        .unwrap()
        .insert(pictures::FILE.into(), good[..40].into());
    let mut run = Run::new(&game)?;
    run.engine().read_saves();
    let entry = run.engine().save.full[3].as_ref();
    ensure!(entry.is_some_and(|entry| entry.picture.is_none()));
    assert_eq!(run.engine().problems.len(), 1);
    run.engine().write_saves();
    assert_eq!(game.saved.lock().unwrap()[pictures::FILE], good[..40]);
    Ok(())
}

#[test]
fn failed_mount_protects_the_previous_save_and_pictures_until_remounted() -> Result<()> {
    use crysirror_mages::save::{FILE, Save};
    let mut game = game();
    game.files.insert(
        (Mount::Script, STORY),
        story(|script| {
            for step in [32, 33, 2, 30, 31] {
                script.put(0, 0x2A, &[B(step)]);
            }
        }),
    );
    let mut run = Run::new(&game)?;
    let bad = vec![0xAB; 41];
    game.saved.lock().unwrap().insert(FILE.into(), bad.clone());
    first_line(&mut run)?;
    assert_eq!(run.engine().vars[SW_SAVEERRORCODE], 255);
    let saved = game.saved.lock().unwrap().clone();
    assert_eq!(saved[FILE], bad);
    assert!(!saved.contains_key(pictures::FILE));

    let good = Save::default().write();
    game.saved.lock().unwrap().insert(FILE.into(), good);
    run.engine().read_saves();
    let engine = run.engine();
    engine.save.unlock_picture(9);
    engine.write_saves();
    assert_eq!(engine.vars[SW_SAVEERRORCODE], 0);
    assert!(Save::read(&game.saved.lock().unwrap()[FILE])?.picture(9));
    Ok(())
}

#[test]
fn writing_before_mount_and_failed_primary_writes_leave_pictures_alone() -> Result<()> {
    use crysirror_mages::{
        files::Store,
        save::{FILE, Save},
    };
    let game = game();
    let mut save = Save::default();
    save.unlock_picture(9);
    let good = save.write();
    game.saved.lock().unwrap().insert(FILE.into(), good.clone());
    let mut run = Run::new(&game)?;
    let engine = run.engine();
    engine.write_saves();
    assert_eq!(engine.vars[SW_SAVEERRORCODE], 100);
    assert_eq!(game.saved.lock().unwrap()[FILE], good);
    engine.read_saves();
    struct Failed;
    impl Store for Failed {
        fn load(&self, _: &str) -> Result<Option<Vec<u8>>> {
            unreachable!()
        }
        fn save(&mut self, name: &str, _: &[u8]) -> Result<()> {
            assert_eq!(name, FILE, "unexpected sidecar write");
            anyhow::bail!("test write failure")
        }
    }
    engine.store = Box::new(Failed);
    engine.write_saves();
    assert_eq!(engine.vars[SW_SAVEERRORCODE], 100);
    Ok(())
}

#[test]
fn character_wave_commands_keep_their_own_parameters() -> Result<()> {
    use crysirror_mages::bend::Bend;
    let mut game = game();
    game.files.insert(
        (Mount::Script, STORY),
        story(|script| {
            let wave = [15, 3, 222, 4, 333].map(E);
            script.put(0x10, 0x30, &[&[B(3)], &wave[..]].concat());
            script.put(0x10, 0x30, &[B(2)]);
            script.put(0x10, 0x30, &[&[B(3)], &wave[..]].concat());
            script.put(0x10, 0x30, &[B(5), E(0), E(-1), E(8), E(-1), E(9), E(-1)]);
        }),
    );
    let mut run = Run::new(&game)?;
    first_line(&mut run)?;
    let scene = &run.engine().scene;
    let Some(Bend::Waves(waves)) = scene.character_waves.bend() else {
        anyhow::bail!("missing SC3 character wave")
    };
    assert_eq!(waves.len(), 1);
    let w = waves[0];
    assert_eq!(
        [w.edges, w.amplitude, w.phase, w.speed, w.frequency],
        [15, 8, 222, 9, 333]
    );
    assert!(scene.waves.bend().is_none() && scene.screen_waves.bend().is_none());
    assert_eq!(run.engine().problems.len(), 1);
    Ok(())
}
