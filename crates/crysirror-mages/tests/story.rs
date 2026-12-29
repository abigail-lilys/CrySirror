// SPDX-License-Identifier: MPL-2.0
//! Plays a small made-up story from its first script to a loaded save.

mod common;

use anyhow::{Context, Result, ensure};
use common::*;
use crysirror_core::service::buttons as key;
use crysirror_core::state::ClientId;
use crysirror_mages::{archive::Archives, files::Mount, page::Phase, sound::channel, survey};
use std::sync::Arc;

fn shown(run: &Run) -> bool {
    run.session.engine.pages[0].phase() == Phase::Shown
}

/// Whether these words, without spaces, are on the page.
fn reads(run: &Run, words: &str) -> bool {
    let glyphs = &run.session.engine.pages[0].text.glyphs;
    let codes: Vec<_> = glyphs
        .iter()
        .map(|glyph| glyph.code)
        .filter(|code| *code != 0)
        .collect();
    let words = words.chars().filter(|character| *character != ' ');
    codes
        .into_iter()
        .eq(words.map(crysirror_mages::mo6tw::code))
}

#[test]
fn a_story_is_told_chosen_and_loaded() -> Result<()> {
    let game = game();
    let mut run = Run::new(&game)?;
    run.until("the first line", shown)?;
    ensure!(reads(&run, "Hello there"), "wrong text");
    ensure!(run.session.engine.pages[0].name_shown, "no name");
    let images = run.images();
    let back = images.first().context("nothing on the screen")?;
    assert_eq!((back.width, &back.rgba[..4]), (1280, &GREEN[..]));
    ensure!(
        images.iter().any(|image| image.height == 1184),
        "no letters"
    );

    // The line waits for its voice, and for the reader after that.
    ensure!(run.screen.playing.contains_key(&channel::VOICE), "no voice");
    run.screen.playing.clear();
    run.frames(200)?;
    ensure!(reads(&run, "Hello there"), "the text went on by itself");
    ensure!(
        !run.engine().save.line_read(STORY as usize, 0),
        "read too early"
    );
    let now = run.engine().now;
    ensure!(run.engine().save.store(3, now), "nothing to save");
    run.engine().write_saves();

    run.press(key::ENTER)?;
    run.until("the choice", |run| {
        run.session.engine.ui.choice.fade.shown()
    })?;
    ensure!(
        run.engine().save.line_read(STORY as usize, 0),
        "the line is not marked"
    );
    // The second of two choices.
    run.pointer = [640.0, 390.0];
    run.frames(2)?;
    run.press(key::MOUSE_LEFT)?;
    run.until("the answer", |run| reads(run, "Left") && shown(run))?;
    assert_eq!(run.engine().vars[ANSWER], 1);
    run.press(key::ENTER)?;
    run.until("the end", |run| run.session.engine.quit)?;
    assert_eq!(run.engine().problems, Default::default());

    // Another run finds the save and goes on at the line.
    let mut run = Run::new(&game)?;
    run.engine().read_saves();
    let entry = run.engine().save.full[3]
        .clone()
        .context("the save is gone")?;
    assert_eq!(entry.date(), [2026, 12, 25, 10, 30, 0]);
    run.until("the first line", shown)?;
    run.press(key::ENTER)?;
    run.until("the choice", |run| {
        run.session.engine.ui.choice.fade.shown()
    })?;
    let engine = run.engine();
    entry.restore(&mut engine.vars, &mut engine.vm)?;
    run.until("the first line again", |run| {
        reads(run, "Hello there") && shown(run)
    })?;
    Ok(())
}

#[test]
fn skipping_stops_at_choices_and_unread_lines() -> Result<()> {
    let game = game();
    let mut run = Run::new(&game)?;
    run.until("the first line", shown)?;
    run.screen.playing.clear();
    run.engine().skip_mode = true;
    run.frames(60)?;
    ensure!(reads(&run, "Hello there"), "an unread line was skipped");
    run.engine().config.skip_read = false;
    run.until("the choice", |run| {
        run.session.engine.ui.choice.fade.shown()
    })?;
    run.frames(60)?;
    ensure!(
        run.session.engine.ui.choice.fade.shown(),
        "a choice was skipped"
    );
    Ok(())
}

#[test]
fn a_survey_tells_what_is_there_and_how_far_it_runs() -> Result<()> {
    let mut game = game();
    game.files
        .insert((Mount::Background, SCENERY + 1), b"other".to_vec());
    let archives = Arc::new(Archives::open(Box::new(game), ClientId(1))?);
    let mut report = String::new();
    survey::files(&archives, &mut report)?;
    survey::play(&archives, 1, 5000, &mut report)?;
    for part in [
        "not those of",
        "BG: 5 files, 4 do not",
        "run 1: ended",
        "00-34",
    ] {
        ensure!(report.contains(part), "no {part:?} in\n{report}");
    }
    ensure!(!report.contains("Hello"), "it has the game's text");
    Ok(())
}

#[test]
fn same_frame_sound_replacement_tracks_the_last_request_on_each_channel() -> Result<()> {
    let mut game = game();
    // A truncated ADX fails before the host gets a preparation ticket.
    game.files.insert((Mount::Sound, 1), vec![0x80, 0]);
    game.files.insert((Mount::Sound, 2), b"effect".to_vec());
    let script = story(|script| {
        for (channel, effect) in [(0, 1), (1, 2), (0, 2), (1, 1)] {
            script.put(0, 0x23, &[B(channel), E(effect), E(1)]);
        }
        script.put(0, 0x3B, &[B(1)]);
    });
    game.files.insert((Mount::Script, STORY), script);
    let mut run = Run::new(&game)?;
    let at = channel::SOUND;
    run.until("replacement effect", |run| {
        run.screen.playing.contains_key(&at)
    })?;
    assert!(!run.screen.playing.contains_key(&(at + 1)));
    assert!(run.engine().sounds.playing[at + 1].is_none());
    let playing = run.engine().sounds.playing[at].context("lost replacement")?;
    assert_eq!(playing.id, 2);
    assert!(playing.pending && playing.paused);
    run.screen.playing.get_mut(&at).unwrap().position = 0.25;
    run.frames(1)?;
    let playing = run.engine().sounds.playing[at].context("lost published effect")?;
    assert!(!playing.pending && playing.paused);
    assert_eq!(playing.position, 0.25);
    run.engine().sounds.stop(at, 0.0);
    run.frames(1)?;
    assert!(!run.screen.playing.contains_key(&at));
    Ok(())
}

#[test]
fn first_voiced_line_tracks_its_own_playback_clock() -> Result<()> {
    let mut run = Run::new(&game())?;
    run.until("voice request", |run| {
        run.screen.playing.contains_key(&channel::VOICE)
    })?;
    let voice = run.screen.playing.get_mut(&channel::VOICE).unwrap();
    voice.duration = Some(10.0);
    run.frames(60)?;
    let progress = run.engine().pages[0].typing.run.progress;
    assert!((0.09..0.11).contains(&progress), "progress {progress}");
    run.screen
        .playing
        .get_mut(&channel::VOICE)
        .unwrap()
        .position = 9.99;
    run.frames(1)?;
    assert_eq!(run.engine().pages[0].typing.run.progress, 1.0);
    Ok(())
}

fn pending_line() -> Result<Run> {
    let mut run = Run::new(&game())?;
    run.until("voice request", |run| {
        run.screen.playing.contains_key(&channel::VOICE)
    })?;
    run.screen.playing.get_mut(&channel::VOICE).unwrap().pending = true;
    run.frames(200)?;
    let page = &run.engine().pages[0];
    assert_eq!(page.typing.run.progress, 0.0);
    assert!(page.text.glyphs.iter().all(|glyph| glyph.opacity == 0.0));
    assert!(page.fade.is_in());
    Ok(run)
}

#[test]
fn pending_voice_holds_only_synced_text_and_releases_on_failure() -> Result<()> {
    let mut run = pending_line()?;
    run.screen.playing.clear();
    run.until("text after failed audio", shown)?;
    let mut run = pending_line()?;
    run.engine().config.sync_voice = false;
    run.until("text with sync disabled", shown)?;
    let mut run = pending_line()?;
    run.press(key::ENTER)?;
    run.until("reader reveals pending line", shown)?;
    Ok(())
}

#[test]
fn sc3_uses_declared_mouth_ticks_after_preparation_and_pause() -> Result<()> {
    let mut game = game();
    let script = story(|script| script.put(0x00, 0x31, &[E(15)]));
    game.files.insert((Mount::Script, STORY), script);
    let mut table = vec![0; 4 + 4 * (VOICE as usize + 1)];
    table[1] = (VOICE + 1) as u8;
    table[6 + 4 * VOICE as usize] = 2;
    table.push(0b11_11_10_01);
    game.files.insert((Mount::System, 15), table);
    let mut run = Run::new(&game)?;
    run.until("voice request", |run| {
        run.screen.playing.contains_key(&channel::VOICE)
    })?;
    assert_eq!(run.engine().scene.mouths.voices[0], (true, None));
    run.screen
        .playing
        .get_mut(&channel::VOICE)
        .unwrap()
        .duration = Some(5.0);
    run.frames(1)?;
    assert_eq!(run.engine().scene.mouths.voices[0], (true, Some(1)));
    let progress = run.engine().pages[0].typing.run.progress;
    run.engine().sounds.pause(channel::VOICE, true);
    run.frames(120)?;
    assert_eq!(run.engine().scene.mouths.voices[0], (true, None));
    assert_eq!(run.engine().pages[0].typing.run.progress, progress);
    run.engine().sounds.pause(channel::VOICE, false);
    for (position, level) in [(0.2, 2), (0.4, 0)] {
        run.screen
            .playing
            .get_mut(&channel::VOICE)
            .unwrap()
            .position = position;
        run.frames(1)?;
        assert_eq!(run.engine().scene.mouths.voices[0], (true, Some(level)));
    }
    Ok(())
}

#[test]
fn music_stop_wait_does_not_wait_for_a_replacement_loop_or_an_empty_channel() -> Result<()> {
    let mut g = game();
    for track in [3, 4] {
        g.files.insert((Mount::Music, track), sound());
    }
    let script = story(|script| {
        script.put(0, 0x40, &[]);
        script.put(0, 0x21, &[B(1), E(3)]);
        script.put(0, 0x22, &[B(0)]);
        script.put(0, 0x21, &[B(1), E(4)]);
        script.put(0, 0x40, &[]);
        script.set(ANSWER, 12);
    });
    g.files.insert((Mount::Script, STORY), script);
    let mut run = Run::new(&g)?;
    run.until("replacement", |r| r.session.engine.vars[ANSWER] == 12)?;
    let music = run.engine().sounds.playing[channel::MUSIC].context("lost music")?;
    assert_eq!(music.id, 4);
    assert!(!music.stopping);
    assert!(run.screen.playing.contains_key(&channel::MUSIC));
    Ok(())
}
