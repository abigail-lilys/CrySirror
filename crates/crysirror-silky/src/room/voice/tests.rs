use super::*;
use crate::room::{Library, Module, tests::message_services::scenario};
use crate::story::Scene;

fn background(name: &[u8], enabled: i32, next: i32, time: i32) -> Vec<u8> {
    let mut data: Vec<u8> = [2, enabled, next, time, 100, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    data.extend_from_slice(name);
    data.resize(284, 0);
    data
}

fn member(events: &[Vec<u8>]) -> Vec<u8> {
    let mut data = (events.len() as i32).to_le_bytes().to_vec();
    for event in events {
        data.extend(event);
    }
    data
}

fn source(bytes: &[u8]) -> Result<VoiceTrack> {
    VoiceTrack::from_bytes("silky/data/TEST.VO".into(), bytes)
}

fn room(bytes: &[u8]) -> Result<Room> {
    let mut body = b"\x0bTest\0".to_vec();
    for v in [3_i32, 22] {
        body.push(0x32);
        body.extend(v.to_be_bytes());
    }
    body.push(0x18);
    let module = scenario(body)?;
    let lib = Library::load(Module::parse("TEST.LIB", vec![0; 9])?)?;
    let mut room = Room::enter(
        &module,
        &lib,
        &Scene {
            background: "silky/layer/OLD.AKB".into(),
            ..Default::default()
        },
    )?;
    room.voice_track = Some(source(bytes)?);
    Ok(room)
}

fn layer(room: &Room) -> Option<(&str, u8)> {
    room.voice_track.as_ref()?.background_layer()
}

fn cold(room: &mut Room, bytes: &[u8]) -> Result<()> {
    *room = Room::decode_checkpoint(&room.checkpoint()?)?;
    room.voice_track
        .as_mut()
        .unwrap()
        .bind_source(source(bytes)?)
}

#[test]
fn typed_payload_lengths_links_and_bounds() -> Result<()> {
    let bg = background(b"Room.akb", 1, -1, 3150);
    assert!(source(&member(&vec![bg.clone(); 129])).is_ok());
    for end in [0, 3, 15, 23, 24, 283] {
        assert!(source(&member(&[bg[..end].to_vec()])).is_err());
    }
    for (offset, value) in [
        (0, 1_i32),
        (8, 1),
        (8, -2),
        (8, 0),
        (12, -1),
        (16, 99),
        (20, 1),
    ] {
        let mut bad = bg.clone();
        bad[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        assert!(source(&member(&[bad])).is_err());
    }
    let mut bad = bg.clone();
    bad[24..].fill(b'A');
    assert!(source(&member(&[bad])).is_err());
    assert!(source(&member(&[background(b"../bad.akb", 1, -1, 0)])).is_err());
    let mut extra = member(&[bg]);
    extra.push(0);
    assert!(source(&extra).is_err());
    Ok(())
}

#[test]
fn delayed_surface_fades_once_per_frame_and_survives_cold_restore() -> Result<()> {
    let data = member(&[background(b"New.akb", 1, -1, 3150)]);
    let mut r = room(&data)?;
    assert!(!r.tick_voice_track(100)?);
    assert!(!r.tick_voice_track(3249)?);
    cold(&mut r, &data)?;
    assert!(!r.tick_voice_track(90_000)?);
    for i in 1..=11 {
        assert!(r.tick_voice_track(90_000 + i)?);
        assert_eq!(layer(&r), Some(("silky/layer/NEW.AKB", (22 * i) as u8)));
        assert!(!r.tick_voice_track(90_000 + i)?);
        assert_eq!(r.scene.background, "silky/layer/OLD.AKB");
        if i == 5 {
            cold(&mut r, &data)?;
            assert!(!r.tick_voice_track(90_005)?);
        }
    }
    assert!(r.gallery_requests.is_empty());
    assert!(r.tick_voice_track(90_040)?);
    assert_eq!(r.gallery_requests, ["silky/layer/NEW.AKB"]);
    assert_eq!(r.scene.background, "silky/layer/NEW.AKB");
    assert_eq!(layer(&r), None);
    cold(&mut r, &data)?;
    assert!(!r.tick_voice_track(61)?);
    assert!(!r.tick_voice_track(62)?);
    assert_eq!(
        r.page.as_ref().unwrap().scene.background,
        r.scene.background
    );
    r.finish_voice_track()?;
    Ok(())
}

#[test]
fn long_frame_does_one_step_and_early_exit_walks_backward_links() -> Result<()> {
    let bytes = member(&[
        background(b"Last.akb", 0, -1, 12_000),
        background(b"First.akb", 1, 0, 200),
    ]);
    let mut r = room(&bytes)?;
    assert!(!r.tick_voice_track(100)?);
    assert!(r.tick_voice_track(11_100)?);
    assert_eq!(layer(&r), Some(("silky/layer/FIRST.AKB", 22)));
    r.suspend_voice_clock();
    assert!(!r.tick_voice_track(20_000)?);
    r.finish_voice_track()?;
    assert_eq!(r.scene.background, "silky/layer/LAST.AKB");
    let vars = serde_json::to_value(&r.vm.vars)?;
    assert_eq!(
        vars["records"][&((3_u32) << 16).to_string()],
        serde_json::to_value(vec![Value::Bytes(b"Last.akb".to_vec())])?
    );
    Ok(())
}

#[test]
fn simultaneous_roots_and_linked_restore_follow_record_order() -> Result<()> {
    let data = member(&[
        background(b"One.akb", 1, 2, 0),
        background(b"Two.akb", 1, -1, 0),
        background(b"End.akb", 0, -1, 100),
    ]);
    let mut r = room(&data)?;
    for frame in 0..12 {
        assert!(r.tick_voice_track(frame)?);
    }
    assert_eq!(r.scene.background, "silky/layer/TWO.AKB");
    assert_eq!(layer(&r), Some(("silky/layer/END.AKB", 0)));
    cold(&mut r, &data)?;
    assert!(!r.tick_voice_track(1000)?);
    assert!(!r.tick_voice_track(1088)?);
    assert!(r.tick_voice_track(1089)?);
    assert_eq!(layer(&r), Some(("silky/layer/END.AKB", 22)));
    Ok(())
}

#[test]
fn cold_binding_rejects_another_resource_or_impossible_fade() -> Result<()> {
    let data = member(&[background(b"New.akb", 1, -1, 20)]);
    let mut track = source(&data)?;
    assert!(
        track
            .bind_source(source(&member(&[background(b"Other.akb", 1, -1, 20)]))?)
            .is_err()
    );
    track.fades.insert(0, 22);
    assert!(track.bind_source(source(&data)?).is_err());
    track.elapsed_ms = 20;
    track.fades.insert(0, 17);
    assert!(track.bind_source(source(&data)?).is_err());
    Ok(())
}

fn message_fade_event() -> Vec<u8> {
    let mut event: Vec<_> = [4_i32, 1, -1, 30, 2, 0, 50, 5, 0, -1, 5, 34, -1]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    for bank in [b"IncomingA.psb", b"IncomingB.psb"] {
        let mut field = [0; 260];
        field[..bank.len()].copy_from_slice(bank);
        event.extend(field);
    }
    member(&[event])
}

// No file names in the first record. Its link, not the remaining length,
// identifies the destination player. Use unrelated names and a shorter clock.
fn handoff() -> Vec<u8> {
    let hide: Vec<_> = [3_i32, 1, 1, 30, -1, 2, 50, -1, -1, -1, -1, -1, 4]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let mut show = message_fade_event()[4..].to_vec();
    show[4..8].copy_from_slice(&0_i32.to_le_bytes());
    show[12..16].copy_from_slice(&300_i32.to_le_bytes());
    member(&[hide, show])
}

fn speaking_plane(bytes: &[u8]) -> Result<Room> {
    let mut live = room(bytes)?;
    let banks = [
        "silky/data/INCOMINGA.PSB".into(),
        "silky/data/INCOMINGB.PSB".into(),
    ];
    let model = crate::story::StandingModels::new(banks.clone());
    live.retained_lip_banks = Some(banks);
    live.retained_lip_curve = Some("silky/data/TEST.CSV".into());
    live.page.as_mut().unwrap().mouth = vec![0., 1., 0.25];
    live.scene.standing_plane = 2;
    live.scene.scale = 50;
    model.publish(&mut live.scene);
    live.model = Some((2, model));
    live.vm.vars.replace_record(
        32,
        2,
        Some(vec![
            Value::Bytes(b"IncomingA.psb".to_vec()),
            Value::Bytes(b"IncomingB.psb".to_vec()),
            Value::Int(2),
            Value::Int(50),
        ]),
    )?;
    live.page.as_mut().unwrap().scene = live.scene.clone();
    live.voice_track.as_ref().unwrap().validate_handoff(&live)?;
    Ok(live)
}

#[test]
fn pending_voice_keeps_only_the_owning_standing_layer_until_speech() -> Result<()> {
    let mut live = speaking_plane(&handoff())?;
    let shown = live.scene.portrait.clone();
    let track = live.voice_track.take();
    live.wait = crate::room::Wait::LoadVoice("silky/data/TEST.VO".into());
    assert!(live.holds_voice_standing(shown.as_deref(), false));
    assert!(!live.holds_voice_standing(None, true));
    assert!(!live.holds_voice_standing(Some("silky/data/OTHER.PSB"), true));
    live.wait = crate::room::Wait::Message;
    assert!(!live.holds_voice_standing(shown.as_deref(), true));
    live.voice_track = track;
    assert!(live.holds_voice_standing(shown.as_deref(), true));
    assert!(!live.holds_voice_standing(shown.as_deref(), false));
    live.tick_voice_track(1000)?;
    assert!(!live.holds_voice_standing(shown.as_deref(), true));
    Ok(())
}

#[test]
fn standing_handoff_reads_the_linked_message_without_consuming_names() -> Result<()> {
    let bytes = handoff();
    let mut live = speaking_plane(&bytes)?;
    let track = live.voice_track.as_ref().unwrap();
    assert_eq!(track.events.len(), 2);
    assert_eq!(track.events[0].next, Some(1));
    assert_eq!(track.events[1].time, 300);
    assert!(!track.events[1].enabled);
    assert_eq!(live.voice_message_banks()?, live.retained_lip_banks);
    assert!(track.waiting_for_speech());
    assert_eq!(live.face_generation, 0);
    assert!(!live.tick_voice_track(0)?);
    assert!(!live.tick_voice_track(29)?);
    for step in 0..12 {
        let now = 30 + step * 16;
        assert!(live.tick_voice_track(now)?);
        assert!(!live.tick_voice_track(now)?);
        assert_eq!(live.model.is_some(), step < 11);
        assert!(live.message_face.is_none());
        assert_eq!(
            live.voice_track.as_ref().unwrap().standing_exit(),
            (step < 11).then_some((4 * (step as i32 + 1), 255 - (255 * (step + 1) / 12) as u8))
        );
        assert_eq!(live.page.as_ref().unwrap().scene, live.scene);
        assert_eq!(live.vm.vars.record(32, 2).is_some(), step < 11);
    }
    assert!(!live.tick_voice_track(299)?);
    assert!(live.tick_voice_track(300)?);
    assert_eq!(live.voice_track.as_ref().unwrap().message_alpha(), Some(15));
    assert!(live.message_face.as_ref().unwrap().visible);
    assert_eq!(live.page.as_ref().unwrap().mouth, [0., 1., 0.25]);
    assert_eq!(live.face_generation, 1);
    Ok(())
}

#[test]
fn standing_exit_rejects_truncated_shifted_or_unowned_payloads() {
    let bytes = handoff();
    for end in 0..bytes.len() {
        assert!(source(&bytes[..end]).is_err(), "truncated at {end}");
    }
    let mut bad = bytes.clone();
    bad.push(0);
    assert!(source(&bad).is_err());
    let mut short = message_fade_event();
    short[4] = 3;
    short.drain(48..56);
    assert!(source(&short).is_err());
    for (offset, value) in [
        (4, 4_i32),
        (8, 0),
        (12, -1),
        (12, 2),
        (12, 0),
        (16, -1),
        (20, -2),
        (20, 0),
        (24, 4),
        (28, 0),
        (32, 0),
        (36, 0),
        (40, 0),
        (44, 0),
        (48, 0),
        (52, -1),
        (52, 12),
        (56, 3),
        (60, 1),
        (64, 0),
        (68, 29),
        (72, -1),
        (76, 1),
        (80, 0),
        (84, 14),
        (104, 4),
    ] {
        let mut bad = bytes.clone();
        bad[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        assert!(source(&bad).is_err(), "accepted {value} at {offset}");
    }
    for start in [108, 368] {
        let mut bad = bytes.clone();
        bad[start] = b'/';
        assert!(source(&bad).is_err());
        bad[start..start + 260].fill(b'X');
        assert!(source(&bad).is_err());
    }
}

#[test]
fn live_handoff_does_not_run_at_monitor_refresh() -> Result<()> {
    let bytes = handoff();
    for hz in [60, 144, 240, 1000] {
        let mut r = speaking_plane(&bytes)?;
        let mut exit = Vec::new();
        let mut enter = Vec::new();
        for n in 0..=hz {
            let now = n * 1000 / hz;
            let changed = r.poll_voice_track(now, true)?;
            assert!(!r.poll_voice_track(now, true)?);
            let t = r.voice_track.as_ref().unwrap();
            assert_eq!(t.elapsed_ms, now);
            if changed {
                if r.message_face.is_some() {
                    enter.push(now);
                } else {
                    exit.push(now);
                }
            }
        }
        assert_eq!((exit.len(), enter.len()), (12, 16));
        assert!((30..=47).contains(&exit[0]));
        assert!((213..=248).contains(&exit[11]), "{hz} Hz: {exit:?}");
        assert!((300..=317).contains(&enter[0]));
        assert!((550..=584).contains(&enter[15]), "{hz} Hz: {enter:?}");
        assert_eq!(r.face_generation, 1);
    }
    Ok(())
}

#[test]
fn live_handoff_resumes_the_saved_step_and_keeps_absolute_link_time() -> Result<()> {
    let bytes = handoff();
    let mut live = speaking_plane(&bytes)?;
    assert!(!live.poll_voice_track(0, true)?);
    assert!(live.poll_voice_track(30, true)?);
    assert!(!live.poll_voice_track(45, true)?);
    let saved = live.checkpoint()?;
    cold(&mut live, &bytes)?;
    assert!(!live.poll_voice_track(8100, true)?);
    assert_eq!(live.checkpoint()?, saved);
    assert!(!live.poll_voice_track(8116, true)?);
    assert!(live.poll_voice_track(8117, true)?);
    assert_eq!(live.voice_track.as_ref().unwrap().standing_step, Some(2));
    // A slow host may pass both gates. Advance once, keeping the old layer
    // until the exit really completes and the second timer starts afresh.
    for step in 3..=12 {
        let now = 12000 + (step - 3) * 17;
        assert!(live.poll_voice_track(now, true)?);
        assert_eq!(live.message_face.is_some(), step == 12);
    }
    assert_eq!(live.voice_track.as_ref().unwrap().message_alpha(), Some(15));
    assert!(!live.poll_voice_track(12154, true)?);
    assert!(live.poll_voice_track(12170, true)?);
    cold(&mut live, &bytes)?;
    assert!(!live.poll_voice_track(20000, true)?);
    assert!(!live.poll_voice_track(20016, true)?);
    assert_eq!(live.voice_track.as_ref().unwrap().message_alpha(), Some(31));
    assert!(live.poll_voice_track(20017, true)?);
    live.suspend_voice_clock();
    assert!(!live.poll_voice_track(60000, true)?);
    assert!(!live.poll_voice_track(60001, true)?);
    assert_eq!(live.voice_track.as_ref().unwrap().message_alpha(), Some(47));
    live.finish_voice_track()?;
    assert_eq!(live.face_generation, 1);

    // A normal message-only cue still follows its own task contract.
    let mut ordinary = room(&message_fade_event())?;
    assert!(!ordinary.poll_voice_track(0, true)?);
    assert!(ordinary.poll_voice_track(30, true)?);
    assert!(ordinary.poll_voice_track(31, true)?);
    assert_eq!(
        ordinary.voice_track.as_ref().unwrap().message_alpha(),
        Some(31)
    );
    Ok(())
}

#[test]
fn late_scan_and_early_acknowledgement_handoff_exactly_once() -> Result<()> {
    let bytes = handoff();
    for ticks in [0, 1, 11, 12, 20, 27, 40] {
        let mut live = speaking_plane(&bytes)?;
        live.vm
            .vars
            .replace_record(32, 1, Some(vec![Value::Int(88)]))?;
        live.tick_voice_track(10)?;
        for t in 0..ticks {
            let now = 1_000 + t;
            // Both time gates are open. Only the completed predecessor
            // releases the successor, in the very same forward scan.
            assert_eq!(live.tick_voice_track(now)?, t < 27);
            assert!(!live.tick_voice_track(now)?);
            assert_eq!(live.message_face.is_some(), t >= 11);
            assert_eq!(live.face_generation, u64::from(t >= 11));
        }
        cold(&mut live, &bytes)?;
        live.voice_track.as_ref().unwrap().validate_handoff(&live)?;
        assert!(!live.tick_voice_track(40_000)?);
        live.finish_voice_track()?;
        let done = live.checkpoint()?;
        live.finish_voice_track()?;
        assert_eq!(live.checkpoint()?, done);
        assert!(live.model.is_none() && live.scene.portrait.is_none());
        assert_eq!(
            live.vm.vars.record(32, 1),
            Some([Value::Int(88)].as_slice())
        );
        assert!(
            STANDING_KEYS
                .iter()
                .all(|&g| live.vm.vars.record(g, 2).is_none())
        );
        assert_eq!(live.vm.vars.record(91, 0), Some([Value::Int(5)].as_slice()));
        assert_eq!(live.vm.vars.record(94, 0), Some([Value::Int(5)].as_slice()));
        assert_eq!(
            live.vm.vars.record(95, 0),
            Some([Value::Int(34)].as_slice())
        );
        assert_eq!(live.face_generation, 1);
        assert_eq!(live.page.as_ref().unwrap().mouth, [0., 1., 0.25]);
    }
    Ok(())
}

#[test]
fn invalid_handoff_cannot_retire_the_speaker_or_commit_a_partial_record() -> Result<()> {
    let bytes = handoff();
    for defect in 0..6 {
        let mut live = speaking_plane(&bytes)?;
        match defect {
            0 => live.face_generation = u64::MAX,
            1 => live.scene.standing_plane = 0,
            2 => live.vm.vars.replace_record(32, 2, None)?,
            3 => live.retained_lip_curve = Some("silky/data/OTHER.CSV".into()),
            4 => live.model = None,
            _ => {
                for i in 0..511 {
                    live.vm
                        .vars
                        .replace_record(1, i, Some(vec![Value::Int(0)]))?;
                }
            }
        }
        let before = live.checkpoint()?;
        assert!(live.finish_voice_track().is_err());
        assert_eq!(live.checkpoint()?, before);
    }
    Ok(())
}

#[test]
fn detached_handoff_rejects_impossible_cursors_and_substituted_destinations() -> Result<()> {
    let bytes = handoff();
    let mut live = speaking_plane(&bytes)?;
    live.tick_voice_track(0)?;
    live.tick_voice_track(30)?;
    let valid = live.checkpoint()?;
    for step in [None, Some(0), Some(2), Some(12), Some(255)] {
        let mut staged = Room::decode_checkpoint(&valid)?;
        staged.voice_track.as_mut().unwrap().standing_step = step;
        assert!(cold(&mut staged, &bytes).is_err());
    }
    for t in 31..=41 {
        live.tick_voice_track(t)?;
    }
    live.tick_voice_track(300)?;
    let valid = live.checkpoint()?;
    let mut staged = Room::decode_checkpoint(&valid)?;
    staged.message_face.as_mut().unwrap().scene.pose = Some(2);
    cold(&mut staged, &bytes)?;
    assert!(
        staged
            .voice_track
            .as_ref()
            .unwrap()
            .validate_handoff(&staged)
            .is_err()
    );
    assert_eq!(live.checkpoint()?, valid);
    Ok(())
}

#[test]
fn voice_can_replace_the_visible_message_banks_while_the_page_is_waiting() -> Result<()> {
    let bytes = message_fade_event();
    let mut room = room(&bytes)?;
    room.bind_message_face([
        "silky/data/FIRST.PSB".into(),
        "silky/data/SECOND.PSB".into(),
    ])?;
    room.message_face.as_mut().unwrap().visible = true;
    assert!(!room.tick_voice_track(100)?);
    assert!(!room.tick_voice_track(129)?);
    assert!(room.tick_voice_track(130)?);
    assert_eq!(room.outgoing_face.as_ref().unwrap().generation, 1);
    assert_eq!(room.message_face.as_ref().unwrap().generation, 2);
    assert_eq!(room.message_face.as_ref().unwrap().scene.pose, Some(5));
    assert_eq!(room.voice_track.as_ref().unwrap().message_alpha(), Some(31));
    assert!(!room.tick_voice_track(130)?);
    cold(&mut room, &bytes)?;
    assert!(!room.tick_voice_track(4000)?);
    assert_eq!(room.voice_track.as_ref().unwrap().message_alpha(), Some(31));
    for now in 4001..4008 {
        assert!(room.tick_voice_track(now)?);
    }
    assert!(room.outgoing_face.is_none());
    assert!(room.message_face.as_ref().unwrap().visible);
    assert_eq!(room.voice_track.as_ref().unwrap().message_alpha(), None);
    assert!(!room.tick_voice_track(4010)?);
    room.finish_voice_track()?;
    assert_eq!(room.message_face.as_ref().unwrap().scene.idle, Some(34));
    Ok(())
}

#[test]
fn voice_message_preparation_does_not_advance_or_rebind_the_saved_face() -> Result<()> {
    let data = message_fade_event();
    let (mut live, _, _) = recorded_message(&data)?;
    let target = [
        "silky/data/INCOMINGA.PSB".into(),
        "silky/data/INCOMINGB.PSB".into(),
    ];
    live.bind_message_face(["silky/data/A.PSB".into(), "silky/data/B.PSB".into()])?;
    live.message_face.as_mut().unwrap().visible = true;
    assert!(!live.tick_voice_track(100)?);
    assert!(!live.tick_voice_track(129)?);
    cold(&mut live, &data)?;
    let snapshot = live.checkpoint()?;
    assert_eq!(live.voice_message_banks()?, Some(target.clone()));
    assert_eq!(live.checkpoint()?, snapshot);
    assert!(!live.tick_voice_track(900)?);
    assert!(live.tick_voice_track(901)?);
    assert_eq!(live.voice_message_banks()?, None);
    assert_eq!(live.outgoing_face.as_ref().unwrap().generation, 1);
    assert_eq!(live.message_face.as_ref().unwrap().models.banks(), &target);
    assert_eq!(live.voice_track.as_ref().unwrap().message_alpha(), Some(31));
    live.finish_voice_track()?;
    assert_eq!(live.voice_message_banks()?, None);
    Ok(())
}

#[test]
fn voice_message_preparation_skips_disabled_and_consumed_records() -> Result<()> {
    let mut data = message_fade_event();
    data[8..12].copy_from_slice(&0_i32.to_le_bytes());
    let (live, _, _) = recorded_message(&data)?;
    assert_eq!(live.voice_message_banks()?, None);
    data[8..12].copy_from_slice(&1_i32.to_le_bytes());
    let (mut live, _, _) = recorded_message(&data)?;
    let target = live.voice_message_banks()?.unwrap();
    live.bind_message_face(target.clone())?;
    live.message_face.as_mut().unwrap().visible = true;
    assert!(!live.tick_voice_track(100)?);
    assert_eq!(live.voice_message_banks()?, Some(target));
    assert!(live.tick_voice_track(130)?);
    assert!(live.outgoing_face.is_none());
    assert_eq!(live.voice_message_banks()?, None);
    Ok(())
}

#[test]
fn voice_prefetch_tracks_only_the_current_standing_pair_across_a_cold_switch() -> Result<()> {
    let mut a = message_fade_event()[4..].to_vec();
    a[0] = 3;
    a[8..12].copy_from_slice(&1_i32.to_le_bytes());
    a[28..32].copy_from_slice(&8_i32.to_le_bytes());
    let mut b = a.clone();
    b[4..8].copy_from_slice(&0_i32.to_le_bytes());
    b[8..12].copy_from_slice(&(-1_i32).to_le_bytes());
    b[12..16].copy_from_slice(&60_i32.to_le_bytes());
    b[28..32].copy_from_slice(&0_i32.to_le_bytes());
    let bytes = member(&[a, b]);
    let mut r = room(&bytes)?;
    let first = "silky/data/INCOMINGA.PSB";
    let other = "silky/data/INCOMINGB.PSB";
    let pair = crate::story::StandingModels::new([first.into(), other.into()]);
    pair.publish(&mut r.scene);
    r.model = Some((0, pair));
    assert!(!r.tick_voice_track(100)?);
    assert_eq!(r.voice_standing_bank(None), None);
    assert_eq!(r.voice_standing_bank(Some("unrelated")), None);
    assert_eq!(r.voice_standing_bank(Some(first)), Some(other));
    assert_eq!(r.scene.portrait.as_deref(), Some(first));
    assert!(r.tick_voice_track(130)?);
    assert_eq!(r.voice_standing_bank(Some(first)), Some(other));
    cold(&mut r, &bytes)?;
    assert_eq!(r.voice_standing_bank(Some(other)), Some(first));
    assert!(!r.tick_voice_track(200)?);
    assert!(r.tick_voice_track(230)?);
    assert_eq!(r.voice_standing_bank(Some(other)), Some(first));
    assert_eq!(r.voice_standing_bank(Some(first)), None);
    Ok(())
}

#[test]
fn portrait_records_share_the_clock_with_an_independent_background() -> Result<()> {
    let mut portrait: Vec<_> = [3_i32, 1, -1, 30, 2, 2, 80, 1, 1, 0, 12, 7, -1]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    for bank in [b"A.psb", b"B.psb"] {
        let mut name = [0; 260];
        name[..bank.len()].copy_from_slice(bank);
        portrait.extend(name);
    }
    let bytes = member(&[background(b"One.akb", 1, -1, 20), portrait.clone()]);
    let mut room = room(&bytes)?;
    assert!(!room.tick_voice_track(100)?);
    assert!(room.tick_voice_track(130)?);
    assert_eq!(layer(&room), Some(("silky/layer/ONE.AKB", 22)));
    assert_eq!(room.scene.pose, Some(12));
    assert_eq!(room.scene.idle, Some(7));
    assert!(room.message_face.is_none());
    assert!(source(&member(&[portrait[..portrait.len() - 1].to_vec()])).is_err());
    portrait[..4].copy_from_slice(&4_i32.to_le_bytes());
    assert!(matches!(
        format::parse(&member(&[portrait]))?[0].effect,
        Effect::Portrait(PortraitCue {
            message_window: true,
            ..
        })
    ));
    Ok(())
}

#[test]
#[ignore = "requires the complete installed game VO inventory"]
fn installed_members_parse_except_the_short_portrait_layout() -> Result<()> {
    let root = std::env::var_os("KIMATEN_ROOM_CUES")
        .context("set KIMATEN_ROOM_CUES to the VO inventory")?;
    let mut kinds = [0usize; 3];
    let mut accepted = 0;
    let mut rejected = Vec::new();
    for item in std::fs::read_dir(root)? {
        let path = item?.path();
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("vo"))
        {
            continue;
        }
        let data = std::fs::read(&path)?;
        match format::parse(&data) {
            Ok(events) => {
                accepted += 1;
                for event in events {
                    let index = match event.effect {
                        Effect::Background { .. } => 0,
                        Effect::Portrait(cue) if cue.message_window => 2,
                        Effect::Portrait(_) | Effect::StandingExit { .. } => 1,
                    };
                    kinds[index] += 1;
                }
            }
            Err(e) => {
                assert!(format!("{e:#}").contains("record 0"));
                rejected.push(
                    path.file_name()
                        .unwrap()
                        .to_string_lossy()
                        .to_ascii_uppercase(),
                );
            }
        }
    }
    rejected.sort();
    assert_eq!(rejected, ["KT_A0022.VO"]);
    assert_eq!((accepted, kinds), (124, [10, 113, 18]));
    Ok(())
}

#[test]
#[ignore = "requires installed Kimaten scripts, library and room VO members"]
fn installed_standing_handoff_follows_the_third_inspection_through_the_next_message() -> Result<()>
{
    use crate::room::Wait;
    use std::{fs, path::PathBuf};
    let root = |var| {
        std::env::var_os(var)
            .map(PathBuf::from)
            .with_context(|| format!("set {var}"))
    };
    let scripts = root("KIMATEN_SCENE_SCRIPTS")?;
    let cues = root("KIMATEN_ROOM_CUES")?;
    let load = |name: &str| Module::parse(name, fs::read(scripts.join(name))?);
    let script = load("01.MES")?;
    let lib = Library::load(load("LIBLARY.LIB")?)?;
    let data = fs::read(cues.join("KT_A0067.VO"))?;
    let events = format::parse(&data)?;
    assert_eq!(events.len(), 2);
    let (exit, target) = (&events[0], &events[1]);
    assert_eq!((exit.enabled, exit.next, exit.time), (true, Some(1), 1253));
    assert!(matches!(
        exit.effect,
        Effect::StandingExit {
            plane: 2,
            scale: 50
        }
    ));
    assert_eq!(
        (target.enabled, target.next, target.time),
        (false, None, 1520)
    );
    let Effect::Portrait(c) = &target.effect else {
        panic!("expected a linked face")
    };
    assert!(c.message_window);
    assert_eq!(
        (c.plane, c.scale, c.face, c.arm, c.blush, c.pose, c.idle),
        (0, 50, 2, 1, -1, 168, 168)
    );
    assert_eq!(
        c.model_banks()?,
        ["silky/data/TA00_H0007.PSB", "silky/data/TA00_H0813.PSB"]
    );
    for end in [0, 5, 12, 18, 28] {
        let mut live = Room::enter(
            &script,
            &lib,
            &Scene {
                background: "silky/layer/BG009_03.AKB".into(),
                ..Default::default()
            },
        )?;
        let mut inputs = [1, 4, 1, 4, 4, 4].into_iter();
        let mut reached = Vec::new();
        for _ in 0..512 {
            let answer = match &mut live.wait {
                Wait::LoadVoice(path) => {
                    let raw = fs::read(cues.join(path.rsplit('/').next().unwrap()))?;
                    if live.vm.label == Some(272) {
                        assert_eq!(live.vm.pc, 0x17f7c);
                        assert_eq!(raw, data);
                    }
                    let track = VoiceTrack::from_bytes(path.clone(), &raw)?;
                    live.voice_loaded(&script, &lib, track)?;
                    continue;
                }
                Wait::Hotspot { .. } | Wait::Action(_) => {
                    Some(inputs.next().context("unexpected menu")?)
                }
                Wait::MessageFaceFade { step, steps, .. } => {
                    *step = *steps;
                    None
                }
                Wait::Message => {
                    let label = live.label().unwrap();
                    if matches!(label, 149 | 271..=274) {
                        reached.push(label);
                    }
                    if label == 272 {
                        assert_eq!(live.vm.pc, 0x18031);
                        assert_eq!(
                            live.page.as_ref().unwrap().lip_curve.as_deref(),
                            Some("silky/data/KT_A0067.CSV")
                        );
                        assert_eq!(
                            live.page.as_ref().unwrap().voice.as_deref(),
                            Some("silky/voice/KT_A0067.OGG")
                        );
                        assert_eq!(
                            (live.scene.pose, live.scene.idle, live.scene.face),
                            (Some(162), Some(168), Some(2))
                        );
                        assert_eq!(live.voice_message_banks()?, Some(c.model_banks()?));
                        assert!(!live.tick_voice_track(0)?);
                        assert!(!live.tick_voice_track(1252)?);
                        for step in 0..end {
                            let t = if step < 12 {
                                1253 + step * 17
                            } else {
                                1520 + (step - 12) * 17
                            };
                            assert!(live.tick_voice_track(t)?);
                            assert!(!live.tick_voice_track(t)?);
                            assert_eq!(live.scene.portrait.is_some(), step < 11);
                            assert_eq!(live.vm.vars.record(32, 2).is_some(), step < 11);
                            assert_eq!(live.message_face.is_some(), step >= 12);
                            if step >= 12 {
                                let alpha = live
                                    .voice_track
                                    .as_ref()
                                    .unwrap()
                                    .message_alpha()
                                    .unwrap_or(255);
                                assert_eq!(u64::from(alpha), 255 * (step - 11) / 16);
                            }
                            if step == 11 {
                                assert!(!live.tick_voice_track(1519)?);
                            }
                        }
                        let bytes = live.checkpoint()?;
                        let mut copy = Room::decode_checkpoint(&bytes)?;
                        let track = copy.voice_track.as_mut().unwrap();
                        track.bind_source(VoiceTrack::from_bytes(track.member.clone(), &data)?)?;
                        copy.validate(&script, &lib)?;
                        assert!(!copy.tick_voice_track(20000)?);
                        assert_eq!(copy.checkpoint()?, bytes);
                        if end == 28 {
                            assert_eq!(copy.voice_track.as_ref().unwrap().applied, [true, true]);
                            assert!(!copy.tick_voice_track(30000)?);
                            let face = copy.message_face.as_ref().unwrap();
                            assert_eq!(
                                (face.scene.face, face.scene.pose, face.scene.idle),
                                (Some(2), Some(168), Some(168))
                            );
                        }
                        live = copy;
                    }
                    if label == 273 {
                        assert_eq!(live.vm.pc, 0x1817e);
                        assert!(live.model.is_none() && live.scene.portrait.is_none());
                        assert!(live.message_face.is_none() && live.voice_track.is_none());
                        assert!(
                            STANDING_KEYS
                                .iter()
                                .all(|&g| live.vm.vars.record(g, 2).is_none())
                        );
                        assert!((90..=96).all(|g| live.vm.vars.record(g, 0).is_none()));
                        assert_eq!(live.vm.vars.record(0, 0), Some([Value::Int(14)].as_slice()));
                    }
                    if label == 274 {
                        assert_eq!(live.vm.pc, 0x1844b);
                        let face = live.message_face.as_ref().unwrap();
                        assert_eq!((face.scene.face, face.scene.pose), (Some(0), Some(168)));
                        break;
                    }
                    None
                }
                _ => None,
            };
            live.reply(&script, &lib, answer)?;
        }
        assert_eq!(reached, [149, 271, 272, 273, 274]);
    }
    Ok(())
}

fn recorded_message(data: &[u8]) -> Result<(Room, Module, Library)> {
    use crate::room::tests::message_services::call;
    let mut body = b"\x32\0\0\0\0\x33test.ogg\0".to_vec();
    call(&mut body, &[5, 18]);
    body.extend(b"\x33test.vo\0");
    for value in [0_i32, 10, 997] {
        body.push(0x32);
        body.extend(value.to_be_bytes());
    }
    body.push(0x34);
    call(&mut body, &[29]);
    body.extend(b"\x0bTest\0");
    call(&mut body, &[3, 22]);
    let script = scenario(body)?;
    let library = Library::load(Module::parse("TEST.LIB", vec![0; 9])?)?;
    let mut live = Room::enter(
        &script,
        &library,
        &Scene {
            background: "silky/layer/OLD.AKB".into(),
            ..Default::default()
        },
    )?;
    live.voice_loaded(&script, &library, source(data)?)?;
    Ok((live, script, library))
}

#[test]
fn restored_fade_requires_the_authored_incoming_banks_and_a_distinct_outgoing_pair() -> Result<()> {
    let data = message_fade_event();
    let (mut live, script, library) = recorded_message(&data)?;
    live.bind_message_face(["silky/data/A.PSB".into(), "silky/data/B.PSB".into()])?;
    live.message_face.as_mut().unwrap().visible = true;
    assert!(!live.tick_voice_track(100)?);
    assert!(live.tick_voice_track(130)?);
    cold(&mut live, &data)?;
    live.validate(&script, &library)?;
    let good = live.checkpoint()?;
    for swap in [true, false] {
        let mut staged = Room::decode_checkpoint(&good)?;
        let current = staged.message_face.as_mut().unwrap();
        let old = staged.outgoing_face.as_mut().unwrap();
        if swap {
            std::mem::swap(current, old);
            std::mem::swap(&mut current.generation, &mut old.generation);
        } else {
            let generation = old.generation;
            *old = serde_json::from_value(serde_json::to_value(current)?)?;
            old.generation = generation;
        }
        cold(&mut staged, &data)?;
        assert!(staged.validate(&script, &library).is_err());
    }
    assert_eq!(live.checkpoint()?, good);
    Ok(())
}

#[test]
fn restored_track_must_belong_to_the_suspended_message() -> Result<()> {
    let data = member(&[background(b"Test.akb", 1, -1, 10)]);
    let (live, script, library) = recorded_message(&data)?;
    let good = live.checkpoint()?;
    let mut staged = Room::decode_checkpoint(&good)?;
    staged.validate(&script, &library)?;
    // A different, valid VO and its own digest also pass the file-level checks.
    let mut other = source(&data)?;
    other.member = "silky/data/OTHER.VO".into();
    staged.voice_track = Some(other);
    let mut wrong_clip = Room::decode_checkpoint(&good)?;
    wrong_clip.page.as_mut().unwrap().voice = Some("silky/voice/OTHER.OGG".into());
    assert!(wrong_clip.validate(&script, &library).is_err());
    assert!(staged.validate(&script, &library).is_err());
    staged.page.as_mut().unwrap().voice = Some("silky/voice/OTHER.OGG".into());
    assert!(staged.validate(&script, &library).is_err());
    staged.voice_track = None;
    assert!(staged.validate(&script, &library).is_err());
    assert_eq!(good, live.checkpoint()?);
    Ok(())
}

#[test]
fn overdue_fades_cannot_disappear_or_rewind_a_reachable_chain() -> Result<()> {
    let data = member(&[
        background(b"First.akb", 1, 1, 10),
        background(b"Last.akb", 0, -1, 20),
    ]);
    let mut t = source(&data)?;
    t.elapsed_ms = 40;
    assert!(t.bind_source(source(&data)?).is_err());
    t.applied[1] = true;
    assert!(t.bind_source(source(&data)?).is_err());
    t.applied = vec![true, false];
    t.elapsed_ms = 10; // A completed surface needs more than its first tick.
    assert!(t.bind_source(source(&data)?).is_err());
    t.elapsed_ms = 40;
    assert!(t.bind_source(source(&data)?).is_err());
    t.fades.insert(1, 22);
    t.bind_source(source(&data)?)?;
    t.elapsed_ms = 21;
    t.fades.insert(1, 66);
    assert!(t.bind_source(source(&data)?).is_err());
    // A backwards link can legitimately be pending until the next pass.
    let backward = member(&[
        background(b"Last.akb", 0, -1, 10),
        background(b"First.akb", 1, 0, 10),
    ]);
    let mut r = room(&backward)?;
    for tick in 0..=21 {
        r.tick_voice_track(tick)?;
    }
    cold(&mut r, &backward)?;
    assert_eq!(layer(&r), Some(("silky/layer/LAST.AKB", 0)));
    Ok(())
}

#[test]
fn failed_message_exit_can_retry_without_losing_the_track_or_reapplying_the_surface() -> Result<()>
{
    let bytes = member(&[background(b"New.akb", 1, -1, 10)]);
    let mut r = room(&bytes)?;
    for i in 0..512 {
        r.vm.vars.replace_record(9, i, Some(vec![Value::Int(1)]))?;
    }
    let error = r.finish_voice_track().unwrap_err();
    assert!(error.to_string().contains("record capacity"));
    assert!(r.voice_track.as_ref().is_some_and(|t| t.events.len() == 1));
    r.vm.vars.clear_record_group(9);
    r.finish_voice_track()?;
    assert!(r.voice_track.is_none());
    assert_eq!(r.gallery_requests, ["silky/layer/NEW.AKB"]);
    let vars = serde_json::to_value(&r.vm.vars)?;
    assert_eq!(
        vars["records"][&((3_u32) << 16).to_string()],
        serde_json::to_value(vec![Value::Bytes(b"New.akb".to_vec())])?
    );
    Ok(())
}

#[test]
fn failed_link_write_keeps_the_fade_and_defers_its_successor() -> Result<()> {
    let data = member(&[
        background(b"First.akb", 1, 1, 0),
        background(b"Last.akb", 0, -1, 0),
    ]);
    let mut r = room(&data)?;
    for i in 0..512 {
        r.vm.vars.replace_record(9, i, Some(vec![Value::Int(1)]))?;
    }
    for i in 0..11 {
        assert!(r.tick_voice_track(i)?);
    }
    assert!(r.tick_voice_track(11).is_err());
    assert_eq!(layer(&r), Some(("silky/layer/FIRST.AKB", 242)));
    assert!(r.gallery_requests.is_empty());
    r.vm.vars.clear_record_group(9);
    assert!(r.tick_voice_track(12)?);
    assert_eq!(layer(&r), Some(("silky/layer/LAST.AKB", 22)));
    r.finish_voice_track()?;
    assert_eq!(
        r.gallery_requests,
        ["silky/layer/FIRST.AKB", "silky/layer/LAST.AKB"]
    );
    Ok(())
}
