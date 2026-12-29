//! Static Silky planes. Preserve the distinction between a queued change and
//! the join at operation 2. No renderer or foreign player lives in the VM.
use super::flow::Flow;
use crate::{
    profile::resource_name,
    voice_events::{self, Event, member, word},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Actor {
    pub body: String,
    pub face: Option<String>,
    pub scale: i32,
    pub offset: [i32; 2],
}
impl Actor {
    pub fn new(body: String, scale: i32, offset: [i32; 2]) -> Self {
        Self {
            body,
            face: None,
            scale,
            offset,
        }
    }
    pub fn rect(&self, plane: i32) -> [f32; 4] {
        let s = self.scale as f32 / 100.;
        // 46c350 plane centers, 46a7b5 original single-precision truncation.
        let top = ((1. - s) * 300. - s * 400.).trunc();
        let dx = match plane {
            1 => -300,
            2 => 300,
            _ => 0,
        };
        [
            640. + (dx + self.offset[0]) as f32 - 1024. * s,
            top + self.offset[1] as f32,
            2048. * s,
            2048. * s,
        ]
    }
}
pub(super) type Planes = BTreeMap<i32, Actor>;
#[derive(Debug)]
pub(super) struct Cue {
    stage: Option<(i32, i32)>,
    pair: [String; 2],
}
pub(super) type Track = Vec<Event<Cue>>;
pub(super) fn parse(bytes: &[u8]) -> Result<Track> {
    voice_events::parse(bytes, |kind, b| {
        ensure!(matches!(kind, 0 | 1), "unexpected static VO type");
        let stage = if kind == 1 {
            let plane = word(b)?;
            let scale = word(b)?;
            ensure!(
                (0..=2).contains(&plane) && (1..=100).contains(&scale),
                "invalid VO stage"
            );
            Some((plane, scale))
        } else {
            None
        };
        let pair = [
            resource_name(&member(b)?, "layer", ".AKB")?,
            resource_name(&member(b)?, "layer", ".AKB")?,
        ];
        ensure!(member(b)?.is_empty(), "unexpected third static layer");
        Ok(Cue { stage, pair })
    })
}
#[derive(Serialize, Deserialize, Debug)]
pub(super) struct Cursor {
    pub voice_frame: Option<u64>,
    pub member: String,
    pub elapsed: u64,
    pub applied: Vec<bool>,
    pub digest: [u8; 32],
}
impl Flow {
    pub fn edit(&mut self, steps: i32) -> &mut Planes {
        self.duration = self.duration.max(steps as u32);
        self.pending.get_or_insert_with(|| self.planes.clone())
    }
    pub fn tick_track(
        &mut self,
        tracks: &BTreeMap<String, ([u8; 32], Track)>,
        elapsed: u64,
        finish: bool,
    ) -> Result<()> {
        let Some(cur) = &mut self.track else {
            return Ok(());
        };
        let (hash, events) = tracks.get(&cur.member).context("missing dialogue cues")?;
        ensure!(cur.digest == *hash, "VO digest mismatch");
        cur.elapsed = cur.elapsed.max(elapsed);
        voice_events::schedule(
            events,
            &cur.applied.clone(),
            cur.elapsed,
            finish,
            |i, done, _| {
                if !done {
                    let cue = &events[i].effect;
                    let [body, face] = cue.pair.clone();
                    if let Some((plane, scale)) = cue.stage {
                        let mut actor = Actor::new(body, scale, [0; 2]);
                        actor.face = Some(face);
                        self.planes.insert(plane, actor);
                    } else {
                        self.body = Some(body);
                        self.face = Some(face);
                        self.portrait = Some(cue.pair.clone());
                    }
                    cur.applied[i] = true;
                }
                Ok(true)
            },
        )?;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn record(t: i32, enabled: i32, next: i32, ms: i32) -> Vec<u8> {
        let mut b = [t, enabled, next, ms]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect::<Vec<_>>();
        if t == 1 {
            b.extend([2_i32, 50].into_iter().flat_map(i32::to_le_bytes))
        }
        for n in [b"body.akb".as_slice(), b"face.akb", b""] {
            let end = b.len() + 260;
            b.extend(n);
            b.resize(end, 0)
        }
        b
    }
    #[test]
    fn mixed_vo_waits_for_deadline_and_commits_link_on_turn() -> Result<()> {
        let b = [
            2_i32.to_le_bytes().to_vec(),
            record(1, 1, 1, 6000),
            record(0, 0, -1, 7000),
        ]
        .concat();
        let tracks = BTreeMap::from([("test".into(), ([1; 32], parse(&b)?))]);
        let mut f = Flow::new(2, true);
        f.track = Some(Cursor {
            member: "test".into(),
            digest: [1; 32],
            applied: vec![false; 2],
            elapsed: 0,
            voice_frame: Some(0),
        });
        f.tick_track(&tracks, 5999, false)?;
        assert!(f.planes.is_empty());
        f.tick_track(&tracks, 6000, false)?;
        assert_eq!(f.planes[&2].scale, 50);
        assert!(f.portrait.is_none());
        f.tick_track(&tracks, 6001, true)?;
        assert_eq!(f.portrait.unwrap()[1], "silky/layer/FACE.AKB");
        assert!(parse(&b[..b.len() - 1]).is_err());
        let mut bad = b.clone();
        bad[20..24].copy_from_slice(&8_i32.to_le_bytes());
        assert!(parse(&bad).is_err());
        Ok(())
    }
    #[test]
    #[ignore = "requires external VO corpus"]
    fn installed_static_cues_are_bounded() -> Result<()> {
        let mut count = 0;
        let mut cues = 0;
        for entry in std::fs::read_dir(std::env::var("FUYUKURU_VO")?)? {
            let path = entry?.path();
            if path.extension().is_some_and(|s| s == "VO") {
                cues += parse(&std::fs::read(path)?)?.len();
                count += 1;
            }
        }
        assert_eq!((count, cues), (182, 198));
        Ok(())
    }
}
