// SPDX-License-Identifier: MPL-2.0
//! Native finite SHAKE tracks and registered SHAKELIST tracks.
use super::*;
use crysirror_scene::animation::ScalarTween;

#[derive(Clone)]
pub(super) enum Shake {
    Sg(quake::Quake),
    Pulse {
        frames: u16,
        count: u16,
        delta: [i16; 2],
        wave: u8,
        forced: bool,
        delay: u16,
    },
    List {
        points: Arc<[(u32, [i16; 2])]>,
        looping: bool,
    },
}
impl Shake {
    pub(super) fn parse(op: u8, data: &[u8], vm: &Scenario) -> Result<(Address, Self)> {
        use crate::script::word;
        let &[g, i, ref args @ ..] = data else {
            bail!("missing LUCA shake target")
        };
        let a = if g == 255 && ((1..=3).contains(&i) || vm.lb_en() && i == 0) {
            Address::screen(i)
        } else {
            Address::new(g as i8, i as i8)?
        };
        let mut args = args;
        if op == 0x41 {
            let looping = word(&mut args)? != 0;
            let id = word(&mut args)?;
            ensure!(
                matches!(args, [] | [0, 0]),
                "unsupported LUCA SHAKELIST motor"
            );
            return Ok((
                a,
                Self::List {
                    points: vm.tables.shake(id)?.into(),
                    looping,
                },
            ));
        }
        let frames = word(&mut args)?;
        let count = word(&mut args)?;
        let delta = [word(&mut args)? as i16, word(&mut args)? as i16];
        let mut options = [0, 0, 0, 1, 0, 0, 255, 0];
        ensure!(
            matches!(args.len(), 0 | 1 | 3 | 4 | 6 | 7 | 8),
            "invalid LUCA SHAKE options"
        );
        options[..args.len()].copy_from_slice(args);
        let [force, m, n, wave, lo, hi, lane, exclusive] = options;
        let delay = u16::from_le_bytes([lo, hi]);
        ensure!(
            (2..32768).contains(&frames)
                && count > 0
                && count <= frames / 2
                && [m, n] == [0, 0]
                && wave <= 5
                && delay < 32768
                && matches!(lane, 255 | 0)
                && exclusive == 0,
            "unsupported LUCA SHAKE parameters"
        );
        Ok((
            a,
            Self::Pulse {
                frames,
                count,
                delta,
                wave,
                forced: force != 0,
                delay,
            },
        ))
    }
    pub(super) fn finite(&self) -> bool {
        !matches!(self, Self::List { looping: true, .. })
    }
    fn sample(&self, tick: u64, skip: bool) -> Result<Option<[f32; 2]>> {
        Ok(Some(match self {
            Self::Sg(q) => return if skip { Ok(None) } else { q.offset(tick) },
            Self::Pulse {
                frames,
                count,
                delta,
                wave,
                forced,
                delay,
            } => {
                if skip && !forced {
                    return Ok(None);
                }
                let t = tick.saturating_sub(u64::from(*delay));
                if t >= u64::from(*frames) {
                    return Ok(None);
                }
                let gain = if tick < u64::from(*delay) {
                    0.
                } else {
                    repeat::shake_sample(t, *frames, *count, 0, *wave)?
                };
                delta.map(|v| f32::from(v) * 1.5 * gain)
            }
            Self::List { points, looping } => {
                let total = u64::from(points.last().context("empty LUCA shake")?.0);
                if !looping && (tick >= total || skip) {
                    return Ok(None);
                }
                let t = tick % total;
                let index = points.partition_point(|p| u64::from(p.0) <= t);
                let (begin, from) = if index == 0 {
                    (
                        0,
                        if tick >= total {
                            points[points.len() - 1].1
                        } else {
                            [0; 2]
                        },
                    )
                } else {
                    points[index - 1]
                };
                let (end, to) = points[index];
                let mut value = [0.; 2];
                for axis in 0..2 {
                    value[axis] = ScalarTween::new(
                        f32::from(from[axis]) * 1.5,
                        f32::from(to[axis]) * 1.5,
                        0,
                        u64::from(end - begin),
                        Easing::Linear,
                    )?
                    .sample(t - u64::from(begin));
                }
                value
            }
        }))
    }
}

#[derive(Clone)]
pub(super) struct Active {
    pub(super) track: Shake,
    pub(super) rect: [f32; 4],
    pub(super) start: u64,
}
impl Active {
    pub(super) fn advance(
        &self,
        a: Address,
        now: u64,
        skip: bool,
        commands: &mut Vec<Value>,
    ) -> Result<bool> {
        let offset = self.track.sample(
            now.saturating_sub(self.start).saturating_mul(60) / 1000,
            skip,
        )?;
        let mut rect = self.rect;
        if let Some([x, y]) = offset {
            rect[0] += x;
            rect[1] += y;
        }
        commands.push(json!({"op":"set_rect","id":a.id(),"rect":rect}));
        Ok(offset.is_some())
    }
}
