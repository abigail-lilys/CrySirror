//! Little-endian dialogue event records for the reviewed Silky profile.
use crate::profile::resource_name;
use anyhow::{Context, Result, ensure};

pub(super) use crate::voice_events::BYTE_LIMIT;
use crate::voice_events::{self, member, word};
pub(super) type Event = voice_events::Event<Effect>;
#[derive(Debug)]
pub(super) enum Effect {
    Background { member: Vec<u8>, asset: String },
    StandingExit { plane: i32, scale: u8 },
    Portrait(PortraitCue),
}

#[derive(Debug)]
pub(super) struct PortraitCue {
    pub message_window: bool,
    pub plane: i32,
    pub scale: u8,
    pub face: i32,
    pub arm: i32,
    pub blush: i32,
    pub pose: i32,
    pub idle: i32,
    pub banks: [Vec<u8>; 2],
}

fn effect(kind: i32, bytes: &mut &[u8]) -> Result<Effect> {
    if kind == 2 {
        let parameter = word(bytes)?;
        let children = word(bytes)?;
        ensure!(
            parameter == 100 && children == 0,
            "unsupported VO background parameters {parameter}, {children} child layers"
        );
        let member = member(bytes)?;
        let asset = resource_name(&member, "layer", ".AKB")?;
        return Ok(Effect::Background { member, asset });
    }
    ensure!(matches!(kind, 3 | 4), "unsupported VO event type {kind}");
    let count = word(bytes)?;
    let plane = word(bytes)?;
    let scale = u8::try_from(word(bytes)?)?;
    let face = word(bytes)?;
    let arm = word(bytes)?;
    let blush = word(bytes)?;
    let pose = word(bytes)?;
    let idle = word(bytes)?;
    let transition = word(bytes)?;
    // 0x46612c consumes all nine words. Only type 3 has a no-name
    // sentinel. Code 4 transfers speech to a linked message player.
    if kind == 3 && count == -1 {
        ensure!(
            transition == 4
                && (0..4).contains(&plane)
                && scale != 0
                && [face, arm, blush, pose, idle] == [-1; 5],
            "unsupported VO standing exit fields, transition {transition}"
        );
        return Ok(Effect::StandingExit { plane, scale });
    }
    ensure!(
        count == 2 && transition == -1,
        "unsupported VO portrait bank count {count}, transition {transition}"
    );
    ensure!(
        (0..4).contains(&plane)
            && (-1..14).contains(&face)
            && (-1..3).contains(&arm)
            && (-1..=1).contains(&blush)
            && (-1..180).contains(&pose)
            && (-1..180).contains(&idle),
        "invalid VO portrait fields"
    );
    let banks = [member(bytes)?, member(bytes)?];
    for name in &banks {
        resource_name(name, "data", ".PSB")?;
    }
    Ok(Effect::Portrait(PortraitCue {
        message_window: kind == 4,
        plane,
        scale,
        face,
        arm,
        blush,
        pose,
        idle,
        banks,
    }))
}

pub(super) fn parse(bytes: &[u8]) -> Result<Vec<Event>> {
    let events = voice_events::parse(bytes, effect)?;
    if let Some((i, exit)) = standing_exit(&events) {
        // Only the single-owner transfer is understood. Do not let a second
        // chain change either live plane while the exit is in progress.
        let link = exit.next.context("VO standing exit without a successor")?;
        let target = &events[link];
        ensure!(
            exit.enabled
                && link > i
                && !target.enabled
                && target.next.is_none()
                && target.time >= exit.time
                && matches!((&exit.effect, &target.effect),
                    (Effect::StandingExit { scale, .. }, Effect::Portrait(c))
                    if c.message_window && c.plane == 0 && c.scale == *scale)
                && events.iter().enumerate().all(|(j, _)| j == i || j == link),
            "invalid VO standing exit link at record {i}"
        );
    }
    Ok(events)
}

pub(super) fn standing_exit(events: &[Event]) -> Option<(usize, &Event)> {
    events
        .iter()
        .enumerate()
        .find(|(_, e)| matches!(e.effect, Effect::StandingExit { .. }))
}
