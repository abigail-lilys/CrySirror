// SPDX-License-Identifier: MPL-2.0
use super::*;
use crysirror_core::service::{InputSourcesFrame, extended_keys};
use scene::{Director, Event, Mode};

const FRAME: Duration = Duration::from_millis(64);

#[test]
fn active_slots_match_native_counts() -> Result<()> {
    let input = Selection {
        random: Some(2),
        previous_timeout: 7.,
        saved: None,
    };
    let ids: Vec<_> = (1..=94)
        .filter(|&id| Program::select(id, input).is_ok())
        .collect();
    assert_eq!(ids.len(), 50);
    for (id, expected) in [
        (1, &[9, 23, 24][..]),
        (5, &[141, 142, 143, 0]),
        (7, &[0, 1]),
        (11, &[1]),
        (17, &[29]),
        (45, &[106, 107, 108, 109, 110]),
        (92, &[151, 151, 151, 152]),
        (93, &[153, 154]),
        (94, &[155]),
    ] {
        assert_eq!(Program::select(id, input)?.slots(), expected);
    }
    assert_eq!(Program::select(27, input)?.slots().len(), 17);
    assert_eq!(Program::select(92, input)?.timeout(), 7.);
    assert!(Program::select(92, Selection::default()).is_err());
    let saved = Selection {
        saved: Some((3, 1, 3.5)),
        ..input
    };
    assert_eq!(Program::select(42, saved)?.slots(), [1, 0, 0]);
    assert_eq!(Program::select(42, saved)?.timeout(), 3.5);
    assert!(
        Program::select(
            42,
            Selection {
                saved: Some((257, 0, 1.)),
                ..input
            }
        )
        .is_err()
    );
    assert!(Program::new(&[0; 257], 1.).is_err());
    assert!(Program::new(&[156], 1.).is_err());
    assert!(Program::new(&[1], f32::NAN).is_err());
    Ok(())
}

#[test]
fn two_timed_actions_follow_x86_frame_boundaries() -> Result<()> {
    let mut vm = Behavior::new(Program::new(&[1, 1], 2.)?);
    let mut changes = vec![];
    for n in 1..=32 {
        let status = vm.step(FRAME, Observations::default())?;
        if status != Status::Running {
            changes.push((n, status, vm.pc()));
        }
        if n == 15 {
            assert_eq!(vm.elapsed_seconds(), 0.9600001);
        }
    }
    assert_eq!(changes, [(16, Status::Next, 1), (32, Status::Finished, 2)]);
    assert!(vm.motion().completed_wait);
    assert_eq!(vm.current(), None);
    assert_eq!(vm.step(FRAME, Observations::default())?, Status::Finished);
    Ok(())
}

#[test]
fn clock_caps_stalls_and_retains_sub_millisecond_time() -> Result<()> {
    let mut vm = Behavior::new(Program::select(11, Selection::default())?);
    let input = Observations {
        use_selected_timeout: true,
        ..Default::default()
    };
    vm.step(Duration::from_secs(10), input)?;
    assert_eq!(vm.timeout_seconds(), 2.);
    assert_eq!(vm.elapsed_seconds().to_bits(), 0x3dca_c084);
    for _ in 0..2 {
        vm.step(Duration::from_micros(500), input)?;
    }
    assert_eq!(vm.elapsed_seconds().to_bits(), 0x3dcc_ccce);
    Ok(())
}

#[test]
fn native_terminal_indices_and_pose_outputs() -> Result<()> {
    let input = Observations {
        distance: Some(80.),
        location_motion: Some(17),
        ..Default::default()
    };
    for (op, frames, pc, pose) in [
        (12, 2, 1, 19),
        (13, 2, 1, 21),
        (20, 2, 0, 1),
        (22, 2, 0, 1),
        (24, 2, 0, 1),
        (92, 1, 0, 0),
        (93, 2, 1, 17),
        (101, 1, 0, 1),
        (152, 16, 0, 1),
        (154, 1, 0, 0),
    ] {
        let mut vm = Behavior::new(Program::new(&[op], 0.1)?);
        for _ in 1..frames {
            assert_eq!(vm.step(FRAME, input)?, Status::Running);
        }
        assert_eq!(vm.step(FRAME, input)?, Status::Finished, "action {op}");
        assert_eq!((vm.pc(), vm.motion().pose), (pc, pose), "action {op}");
    }
    Ok(())
}

#[test]
fn distance_and_turn_gates_and_missing_target() -> Result<()> {
    let input = Observations {
        distance: Some(80.),
        facing_error: Some(-0.5),
        ..Default::default()
    };
    let mut vm = Behavior::new(Program::new(&[23, 24], 1.)?);
    assert!(vm.step(FRAME, Observations::default()).is_err());
    assert_eq!(vm.pc(), 0);
    assert_eq!(vm.step(FRAME, input)?, Status::Running);
    assert_eq!(vm.motion().turn, 2);
    assert_eq!(
        vm.step(
            FRAME,
            Observations {
                facing_error: Some(0.05),
                ..input
            }
        )?,
        Status::Next
    );
    assert_eq!(vm.step(FRAME, input)?, Status::Running);
    assert_eq!(
        vm.step(
            FRAME,
            Observations {
                distance: Some(79.),
                ..input
            }
        )?,
        Status::Finished
    );
    assert_eq!(vm.pc(), 1);
    for (id, elapsed) in [(34, 0.), (36, 0.064)] {
        let mut a = Behavior::new(Program::select(id, Selection::default())?);
        a.step(FRAME, input)?;
        assert_eq!(a.elapsed_seconds(), elapsed);
        for _ in 0..63 {
            a.step(
                FRAME,
                Observations {
                    facing_error: Some(0.),
                    ..input
                },
            )?;
        }
        assert_eq!(a.status(), Status::Finished);
        assert_eq!(a.motion().release_target, id == 34);
        assert_eq!(a.motion().clear_location, id == 36);
    }
    Ok(())
}

#[test]
fn unknowns_and_interruption_do_not_advance_to_unrelated_commands() -> Result<()> {
    let mut vm = Behavior::new(Program::new(&[2], 0.)?);
    let err = vm.step(FRAME, Observations::default()).unwrap_err();
    assert!(format!("{err:#}").contains("unsupported AI2 action 2"));
    assert_eq!((vm.pc(), vm.elapsed_seconds()), (0, 0.));
    let mut vm = Behavior::new(Program::new(&[22, 23, 24], 1.)?);
    assert_eq!(
        vm.step(
            FRAME,
            Observations {
                interrupted: true,
                ..Default::default()
            }
        )?,
        Status::Finished
    );
    assert_eq!(vm.pc(), 2);
    assert!(vm.motion().clear_special_wait);
    Ok(())
}

#[test]
fn logo_fades_holds_and_hands_off_once() -> Result<()> {
    let mut d = Director::default();
    let mut sounds = 0;
    for n in 1..=150 {
        let tick = d.step_with(FRAME, &Default::default(), Event::None, Ok)?;
        assert_eq!(tick.mode, Mode::Logo);
        if tick.start_logo_sound {
            sounds += 1;
            assert_eq!(tick.logo_alpha, 1.);
            assert_eq!(n, 41);
        }
        if tick.next == Mode::Title {
            assert_eq!(tick.logo_alpha, 0.);
            assert_eq!(n, 145);
            break;
        }
    }
    assert_eq!(sounds, 1);
    let tick = d.step_with(FRAME, &Default::default(), Event::None, Ok)?;
    assert!(tick.enter);
    assert_eq!(tick.leave, Some(Mode::Logo));
    Ok(())
}

#[test]
fn scene_transitions_only_commit_after_presentation() -> Result<()> {
    let mut d = Director::default();
    let x = InputSourcesFrame {
        extended_keys: extended_keys::KEY_X,
        ..Default::default()
    };
    assert!(
        d.step_with(FRAME, &x, Event::None, |_| -> Result<()> {
            anyhow::bail!("cancelled")
        })
        .is_err()
    );
    assert_eq!(d.requested(), Mode::Logo);
    assert_eq!(d.step_with(FRAME, &x, Event::None, Ok)?.next, Mode::Title);
    let empty = InputSourcesFrame::default();
    assert!(d.step_with(FRAME, &empty, Event::Menu(88), Ok).is_err());
    for (event, next) in [
        (Event::Menu(3), Mode::Setup),
        (Event::Accept, Mode::Setup),
        (Event::Cancel, Mode::Title),
        (Event::Menu(3), Mode::Setup),
        (Event::Accept, Mode::Setup),
        (Event::Accept, Mode::Game),
    ] {
        assert_eq!(d.step_with(FRAME, &empty, event, Ok)?.next, next);
    }
    Ok(())
}

#[test]
fn route_actions_hold_the_pc_until_arrival() -> Result<()> {
    for op in [0, 4, 15, 21] {
        let mut vm = Behavior::new(Program::new(&[op, 101], 0.)?);
        let mut input = Observations {
            walking: Some(true),
            ..Default::default()
        };
        assert_eq!(vm.step(FRAME, input)?, Status::Running);
        assert_eq!(vm.pc(), 0);
        input.walking = Some(false);
        assert_eq!(vm.step(FRAME, input)?, Status::Next);
        assert_eq!(vm.pc(), 1);
        assert_eq!(vm.step(FRAME, input)?, Status::Finished);
    }
    Ok(())
}

#[test]
fn hour_edges_and_arbitration_are_stateful() -> Result<()> {
    let midnight = TimeChange::between(23, 0)?;
    assert!(midnight.three_hour_tick());
    assert!(!TimeChange::between(0, 0)?.hour_changed());
    assert!(TimeChange::between(0, 24).is_err());
    let mut p = Planner::new(2);
    p.counters = [98, 0, 0, 0, 0, 0];
    assert!(p.tick(1, 55, midnight, 64)?.is_none());
    assert_eq!(p.priority, 5);
    assert_eq!(p.counters, [99, 1, 1, 1, 1, 1]);
    p.tick(1, 41, midnight, 64)?;
    assert_eq!(p.counters, [99, 1, 1, 1, 1, 1]);
    p.counters = [3, 10, 8, 30, 15, 12];
    p.stimuli.priority_40_enabled = true;
    assert_eq!(p.tick(1, 0, Default::default(), 0)?.unwrap().selector, 61);
    assert_eq!(p.priority, 40);
    p.stimuli.priority_40_enabled = false;
    assert!(p.tick(1, 61, Default::default(), 0)?.is_none());
    p.complete(LocationEvent::Activity130Finished);
    assert_eq!(p.tick(1, 61, Default::default(), 0)?.unwrap().selector, 26);
    assert_eq!(p.priority, 33);
    Ok(())
}

#[test]
fn rest_location_depends_on_height_and_mood() -> Result<()> {
    for (mood, height, selector, location) in [
        (0, 39., 23, 17),
        (0, 40., 41, 19),
        (2, 40., 23, 17),
        (2, 39., 23, 16),
        (3, 40., 23, 16),
    ] {
        let mut p = Planner::default();
        p.mood = mood;
        p.stimuli.target_pose = 7;
        p.stimuli.target_height = height;
        p.counters[3] = 16;
        let plan = p.tick(1, 0, TimeChange::default(), 0)?.unwrap();
        assert_eq!(
            (plan.selector, plan.destination),
            (selector, Destination::Fixed(location))
        );
        assert!(p.locked);
    }
    Ok(())
}

#[test]
fn route_opcodes_and_location_alignment_have_distinct_wait_rules() -> Result<()> {
    for op in [29, 49, 51, 94, 128, 131, 145, 148] {
        let mut vm = Behavior::new(Program::new(&[op], 0.)?);
        assert!(vm.step(FRAME, Default::default()).is_err());
        for walking in [true, false] {
            let result = vm.step(
                FRAME,
                Observations {
                    walking: Some(walking),
                    ..Default::default()
                },
            )?;
            assert_eq!(
                result,
                if walking {
                    Status::Running
                } else {
                    Status::Finished
                }
            );
        }
        assert_eq!(vm.pc(), 0);
        if op == 29 || op == 94 {
            assert_eq!(vm.motion().pose, if op == 29 { 12 } else { 10 });
        }
    }
    for op in [96, 97, 100, 114] {
        let mut vm = Behavior::new(Program::new(&[op], 0.1)?);
        let mut obs = Observations {
            location_error: Some(1.),
            location_motion: Some(29),
            ..Default::default()
        };
        vm.step(FRAME, obs)?;
        assert_eq!(vm.elapsed_seconds(), if op == 96 { 0.064 } else { 0. });
        obs.location_error = Some(0.);
        vm.step(FRAME, obs)?;
        assert_eq!(vm.motion().pose, 29);
        assert_eq!(vm.status() == Status::Finished, matches!(op, 96 | 114));
        if op == 96 {
            assert_eq!(vm.pc(), 1);
        }
        vm.step(FRAME, obs)?;
        assert_eq!(vm.status() == Status::Running, op == 100);
    }
    Ok(())
}

#[test]
fn activity_completion_reports_one_shot_effects() -> Result<()> {
    for (selector, expected) in [
        (21, LocationEvent::Interact),
        (61, LocationEvent::Activity130Finished),
        (26, LocationEvent::Activity46Finished),
    ] {
        let mut vm = Behavior::new(Program::select(selector, Default::default())?);
        let mut ready = 0;
        let mut cue = 0;
        let mut props = vec![];
        for _ in 0..160 {
            let status = vm.step(
                FRAME,
                Observations {
                    walking: Some(false),
                    same_map: true,
                    distance: Some(50.),
                    location_motion: Some(1),
                    location_error: Some(0.),
                    ..Default::default()
                },
            )?;
            let m = vm.motion();
            ready += usize::from(m.location_event == Some(LocationEvent::Activity129Ready));
            cue += usize::from(m.play_e00);
            if let Some(pose) = m.prop_pose
                && props.last() != Some(&pose)
            {
                props.push(pose);
            }
            if status == Status::Finished {
                break;
            }
        }
        assert_eq!(ready, usize::from(selector == 61));
        assert_eq!(cue, usize::from(selector == 26));
        if selector == 26 {
            assert_eq!(props, [1, 3]);
        }
        assert_eq!(vm.motion().location_event, Some(expected));
    }
    Ok(())
}

#[test]
fn approach_blocks_45_until_release_and_changes_42_reaction() -> Result<()> {
    let mut vm = Behavior::new(Program::select(24, Selection::default())?);
    let mut obs = Observations {
        walking: Some(false),
        same_map: true,
        distances_to_place: Some((20., 5.)),
        location_motion: Some(19),
        location_error: Some(0.),
        ..Default::default()
    };
    assert_eq!(vm.step(FRAME, obs)?, Status::Next);
    assert_eq!(vm.motion().reaction, Some(Reaction::Approach));
    for _ in 0..60 {
        vm.step(FRAME, obs)?;
        assert_eq!(vm.current(), Some(45));
        assert_eq!(vm.motion().pose, 6);
        assert_eq!(vm.motion().reaction, None);
    }
    obs.release_approach = true;
    obs.distances_to_place = Some((0., 6.));
    vm.step(FRAME, obs)?;
    obs.release_approach = false;
    for _ in 0..45 {
        vm.step(FRAME, obs)?;
    }
    assert_eq!(vm.current(), Some(114));
    vm.step(FRAME, obs)?;
    assert_eq!(vm.current(), Some(42));
    for _ in 0..47 {
        vm.step(FRAME, obs)?;
    }
    assert!(vm.motion().play_e00);
    obs.distances_to_place = Some((0., 4.));
    vm.step(FRAME, obs)?;
    assert_eq!(vm.motion().reaction, Some(Reaction::Interrupted));
    assert!(!vm.motion().play_e00);
    for _ in 0..108 {
        vm.step(FRAME, obs)?;
        assert_eq!(vm.motion().reaction, None);
    }
    assert_eq!(vm.motion().prop_pose, Some(3));
    assert_eq!(vm.step(FRAME, obs)?, Status::Finished);
    assert_eq!(
        vm.motion().location_event,
        Some(LocationEvent::Activity42Finished)
    );
    Ok(())
}

#[test]
fn transition_wait_requires_matching_response_and_map_four_samples() -> Result<()> {
    let mut vm = Behavior::new(Program::new(&[36, 37], 0.)?);
    let mut obs = Observations {
        same_map: true,
        location: Some(0),
        location_motion: Some(1),
        location_error: Some(0.),
        ..Default::default()
    };
    assert_eq!(vm.step(FRAME, obs)?, Status::Running);
    assert_eq!(vm.motion().transition, Some(Transition::Begin));
    obs.transition_done = Some(Transition::Restore);
    assert_eq!(vm.step(FRAME, obs)?, Status::Running);
    assert_eq!(vm.motion().transition, None);
    obs.transition_done = Some(Transition::Begin);
    assert_eq!(vm.step(FRAME, obs)?, Status::Next);
    assert_eq!(vm.step(FRAME, obs)?, Status::Running);
    assert_eq!(vm.motion().transition, Some(Transition::AtObject));
    obs.transition_done = Some(Transition::AtObject);
    obs.area = Some(4);
    let err = vm.step(FRAME, obs).unwrap_err();
    assert!(format!("{err:#}").contains("random samples"));
    assert_eq!(vm.current(), Some(37));
    obs.area = Some(1);
    assert_eq!(vm.step(FRAME, obs)?, Status::Finished);
    Ok(())
}

#[test]
fn map_four_inserts_a_single_actor_local_detour_before_or_after_return() -> Result<()> {
    let base = Program::select(18, Default::default())?;
    for (early, first) in [(true, 145), (true, 148), (false, 145), (false, 148)] {
        let mut vm = Behavior::new(base.clone());
        let mut seen = vec![];
        let mut transition = None;
        let mut cues = vec![];
        let mut consumed = 0;
        let mut reroutes = vec![];
        for _ in 0..800 {
            let op = vm.current().unwrap();
            if seen.last() != Some(&vm.pc()) {
                seen.push(vm.pc());
            }
            let which = if first == 145 { 50 } else { 51 };
            let samples = if op == 37 {
                [if early { 50 } else { 51 }, which]
            } else {
                [which, 1]
            };
            let status = vm.step(
                FRAME,
                Observations {
                    area: Some(4),
                    location: Some(41),
                    location_error: Some(0.),
                    same_map: true,
                    walking: Some(false),
                    transition_done: transition,
                    samples: Some(samples),
                    ..Default::default()
                },
            )?;
            let motion = vm.motion();
            transition = motion.transition;
            if let Some(cue) = motion.scene_cue {
                cues.push(cue);
            }
            if let Some(LocationEvent::Detour(id)) = motion.location_event {
                reroutes.push(id);
            }
            consumed += motion.samples_used;
            if status == Status::Finished {
                break;
            }
        }
        assert_eq!(seen, (0..11).collect::<Vec<_>>());
        assert_eq!(vm.status(), Status::Finished);
        assert_eq!(base.slots(), [0, 36, 0, 115, 37, 0, 36, 38]);
        let at = if early { 5 } else { 7 };
        assert_eq!(
            &vm.program().slots()[at..at + 3],
            &[first, first + 1, first + 2]
        );
        assert_eq!(reroutes, [if first == 145 { 42 } else { 63 }]);
        assert_eq!(consumed, if first == 145 { 2 } else { 3 });
        assert_eq!(cues, [if first == 145 { [1, 2, 2] } else { [1, 0, 1] }]);
    }
    Ok(())
}

#[test]
fn location_52_uses_the_smoothed_step_and_99_rejects_missing_distance() -> Result<()> {
    let mut vm = Behavior::new(Program::new(&[52, 99], 0.)?);
    let mut obs = Observations {
        location_error: Some(1.),
        frame_average: Some(Duration::from_millis(80)),
        location_motion: Some(19),
        same_map: true,
        ..Default::default()
    };
    for _ in 0..25 {
        vm.step(FRAME, obs)?;
    }
    // Native float stores can leave the timer just below two seconds.
    if vm.current() == Some(52) {
        vm.step(FRAME, obs)?;
    }
    assert_eq!(vm.current(), Some(99));
    obs.location_error = Some(0.);
    for _ in 0..93 {
        vm.step(FRAME, obs)?;
    }
    let previous = vm.elapsed_seconds();
    assert!(vm.step(FRAME, obs).is_err());
    assert_eq!(vm.elapsed_seconds(), previous);
    obs.distance = Some(51.);
    assert_eq!(vm.step(FRAME, obs)?, Status::Finished);
    assert_eq!(vm.motion().location_event, Some(LocationEvent::LoadB01));
    Ok(())
}

#[test]
fn encounter_boundaries_preserve_pc_and_voice_edges() -> Result<()> {
    for (distance, status) in [(39.99, Status::Finished), (40., Status::Next)] {
        let mut vm = Behavior::new(Program::select(1, Default::default())?);
        let result = vm.step(
            FRAME,
            Observations {
                distance: Some(distance),
                walking: Some(false),
                ..Default::default()
            },
        )?;
        assert_eq!((result, vm.pc()), (status, 1));
    }
    let mut vm = Behavior::new(Program::select(6, Default::default())?);
    let mut obs = Observations {
        distance: Some(90.),
        target_displacement: Some(19.),
        use_selected_timeout: true,
        walking: Some(true),
        ..Default::default()
    };
    assert_eq!(vm.step(FRAME, obs)?, Status::Running);
    assert!(vm.motion().target_near);
    obs.target_displacement = Some(20.);
    assert_eq!(vm.step(FRAME, obs)?, Status::Next);
    let mut vm = Behavior::new(Program::select(87, Default::default())?);
    let mut count = 0;
    for i in 0..112 {
        vm.step(
            FRAME,
            Observations {
                active_pose: Some(33),
                same_map: true,
                walking: Some(i < 111),
                ..Default::default()
            },
        )?;
        count += usize::from(vm.motion().voice == Some([8, 4, -1]));
    }
    assert_eq!(count, 1);
    assert_eq!(vm.status(), Status::Finished);
    Ok(())
}

#[test]
fn signal_branches_use_visibility_deadlines_and_two_random_draws() -> Result<()> {
    let mut obs = Observations {
        same_map: true,
        distance: Some(100.),
        area: Some(5),
        facing_error: Some(0.),
        ..Default::default()
    };
    let mut vm = Behavior::new(Program::new(&[132, 133, 134], 0.)?);
    for _ in 0..78 {
        assert_eq!(vm.step(FRAME, obs)?, Status::Running);
    }
    assert_eq!(vm.step(FRAME, obs)?, Status::Finished);
    let mut vm = Behavior::new(Program::new(&[132, 133, 134], 0.)?);
    obs.target_visible = true;
    assert_eq!(vm.step(FRAME, obs)?, Status::Next);
    let mut signals = 0;
    for _ in 0..79 {
        vm.step(FRAME, obs)?;
        signals += usize::from(vm.motion().encounter_sound == Some(EncounterSound::Call));
    }
    assert_eq!(signals, 1);
    assert_eq!(vm.current(), Some(134));
    assert!(vm.step(FRAME, obs).is_err());
    assert_eq!(vm.elapsed_seconds(), 0.);
    obs.samples = Some([60, 0]);
    vm.step(FRAME, obs)?;
    assert_eq!(vm.motion().samples_used, 2);
    assert_eq!(
        vm.program().slots(),
        [132, 133, 134, 119, 120, 121, 125, 23]
    );
    Ok(())
}

#[test]
fn repeated_routes_and_variant_changes() -> Result<()> {
    let mut vm = Behavior::new(Program::select(
        92,
        Selection {
            random: Some(1),
            ..Default::default()
        },
    )?);
    let mut obs = Observations {
        effect_level: 3,
        ..Default::default()
    };
    assert!(vm.step(FRAME, obs).is_err());
    obs.walking = Some(true);
    assert_eq!(vm.step(FRAME, obs)?, Status::Running);
    assert_eq!(vm.motion().palette, Some(2));
    assert_eq!(vm.motion().body_blend, Some((64, 0.64)));
    obs.walking = Some(false);
    assert_eq!(vm.step(FRAME, obs)?, Status::Next);
    assert_eq!(vm.motion().palette, None);
    assert_eq!(vm.current(), Some(151));
    assert_eq!(vm.step(FRAME, obs)?, Status::Next);
    assert_eq!(vm.current(), Some(152));
    for _ in 0..16 {
        vm.step(FRAME, obs)?;
    }
    assert_eq!(vm.status(), Status::Finished);
    assert!(vm.motion().clear_location);
    let mut vm = Behavior::new(Program::select(93, Default::default())?);
    obs.walking = Some(true);
    obs.route_variants = Some(([1, 0], [1, 1]));
    assert_eq!(vm.step(FRAME, obs)?, Status::Running);
    assert_eq!(vm.motion().voice, Some([0, 2, -1]));
    assert_eq!(vm.motion().route_variant, Some([1, 1]));
    obs.walking = Some(false);
    assert_eq!(vm.step(FRAME, obs)?, Status::Next);
    assert!(vm.motion().voice.is_none());
    assert_eq!(vm.step(FRAME, obs)?, Status::Finished);
    Ok(())
}

#[test]
fn placement_uses_live_height_and_target_pose() -> Result<()> {
    let new = || Program::select(94, Default::default()).map(Behavior::new);
    let mut vm = new()?;
    let mut obs = Observations {
        target_height: Some(40.),
        target_pose: Some(7),
        facing_error: Some(1.),
        ..Default::default()
    };
    let mut cues = vec![];
    for n in 1..=94 {
        vm.step(FRAME, obs)?;
        assert_eq!(vm.motion().placement, Some([17., 45.5, -66.94]));
        if let Some(cue) = vm.motion().scene_cue {
            cues.push((n, cue));
        }
    }
    assert_eq!(cues, vec![(47, [3, 0, 1]), (94, [3, 0, 0])]);
    assert_eq!(vm.status(), Status::Finished);
    assert!(vm.motion().release_scene);
    vm = new()?;
    obs.target_pose = Some(1);
    obs.target_height = Some(39.);
    assert_eq!(vm.step(FRAME, obs)?, Status::Finished);
    assert_eq!(vm.motion().scene_cue, Some([3, 1, 0]));
    assert_eq!(vm.motion().pose, 19);
    assert_eq!(vm.motion().placement, Some([40.57, 0., -29.69]));
    Ok(())
}
