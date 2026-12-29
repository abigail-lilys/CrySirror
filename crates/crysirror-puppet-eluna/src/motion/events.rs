// SPDX-License-Identifier: MPL-2.0
//! krkr2-k2 7149e207 RuntimeSupport.cpp scanLayerActions and
//! PlayerFrameProgress.cpp dispatchPendingMotionEvents. Index on the model
//! worker. The owner receives only immutable values for the crossed interval.
use super::*;

#[derive(Clone, Debug, PartialEq)]
pub enum MotionEvent {
    Action { action: Arc<str>, layer: Arc<str> },
    Sync,
}
#[derive(Clone)]
struct Driver {
    source: Arc<Key>,
    end: f64,
    key_tick: f64,
}
#[derive(Clone)]
struct Mark {
    driver: Option<Driver>,
    tick: f64,
    event: MotionEvent,
}
#[derive(Default)]
pub(super) struct Events(BTreeMap<String, BTreeMap<String, Vec<Mark>>>);
fn layers(v: &PsbValue, marks: &mut Vec<Mark>, left: &mut usize) -> Result<()> {
    let Some(children) = v
        .field("children")
        .or_else(|| v.field("layer"))
        .and_then(PsbValue::as_list)
    else {
        return Ok(());
    };
    for layer in children {
        let label = ["label", "name", "id"]
            .into_iter()
            .find_map(|k| layer.field_str(k))
            .unwrap_or_default();
        let mut shared = None::<Arc<str>>;
        for f in layer
            .field("frameList")
            .and_then(PsbValue::as_list)
            .unwrap_or_default()
        {
            let Some(content) = f.field("content") else {
                continue;
            };
            let action = content
                .field_str("action")
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    if content.field_i64("mask").is_some_and(|m| m & 0x40000 == 0) {
                        None
                    } else {
                        content.field_str("act").filter(|s| !s.is_empty())
                    }
                });
            let sync = match content.field("sync") {
                Some(PsbValue::Bool(b)) => *b,
                Some(v) => v.as_f32().is_some_and(|n| n != 0.),
                None => false,
            };
            if action.is_none() && !sync {
                continue;
            }
            let tick = match f.field("time") {
                Some(PsbValue::Double(t)) => *t,
                Some(n) => f64::from(n.as_f32().context("invalid motion event time")?),
                None => bail!("missing motion event time"),
            };
            ensure!(tick.is_finite(), "nonfinite motion event time");
            *left = left
                .checked_sub(usize::from(action.is_some()) + usize::from(sync))
                .context("motion event limit")?;
            if let Some(action) = action {
                ensure!(
                    action.len() <= 65536 && label.len() <= 65536,
                    "motion event text limit"
                );
                let layer = shared.get_or_insert_with(|| Arc::from(label)).clone();
                marks.push(Mark {
                    driver: None,
                    tick,
                    event: MotionEvent::Action {
                        action: Arc::from(action),
                        layer,
                    },
                });
            }
            if sync {
                marks.push(Mark {
                    driver: None,
                    tick,
                    event: MotionEvent::Sync,
                })
            }
        }
        layers(layer, marks, left)?;
    }
    Ok(())
}
type Key = (String, String);
struct Child {
    key: Key,
    start: f64,
    end: f64,
    offset: f64,
}
#[derive(Default)]
struct Clip {
    parameterized: bool,
    marks: Vec<Mark>,
    children: Vec<Child>,
    duration: f64,
    looping: Option<f64>,
}

fn references(node: &PsbValue, clip: &mut Clip, left: &mut usize) -> Result<()> {
    let children = node
        .field("children")
        .or_else(|| node.field("layer"))
        .and_then(PsbValue::as_list)
        .unwrap_or_default();
    for layer in children {
        let frames = layer
            .field("frameList")
            .and_then(PsbValue::as_list)
            .unwrap_or_default();
        for (i, f) in frames.iter().enumerate() {
            let start = f64::from(f.field_f32("time").unwrap_or(0.));
            clip.duration = clip.duration.max(start);
            if layer.field_i64("type") != Some(3) {
                continue;
            }
            let Some(c) = f.field("content") else {
                continue;
            };
            let Some(src) = c.field_str("src") else {
                continue;
            };
            let Some((obj, motion)) = src
                .strip_prefix("motion/")
                .and_then(|s| s.split_once('/'))
                .or_else(|| c.field_str("icon").map(|icon| (src, icon)))
            else {
                continue;
            };
            let offset = f64::from(
                c.field("motion")
                    .and_then(|v| v.field_f32("timeOffset"))
                    .or_else(|| c.field_f32("timeOffset"))
                    .unwrap_or(0.),
            );
            let end = frames
                .get(i + 1)
                .and_then(|f| f.field_f32("time"))
                .map_or(f64::INFINITY, f64::from);
            ensure!(
                start.is_finite() && offset.is_finite(),
                "invalid child motion time"
            );
            *left = left.checked_sub(1).context("motion reference limit")?;
            clip.children.push(Child {
                key: (obj.to_owned(), motion.to_owned()),
                start,
                end,
                offset,
            });
        }
        references(layer, clip, left)?;
    }
    Ok(())
}

// Project each child key into its parent's active window. Parent clock wraps
// remain the responsibility of crossed(). Cycle guards apply per ancestry.
fn expand(
    key: &Key,
    clips: &BTreeMap<Key, Clip>,
    stack: &mut Vec<Key>,
    left: &mut usize,
    visits: &mut usize,
) -> Result<Vec<Mark>> {
    let Some(clip) = clips.get(key) else {
        return Ok(vec![]);
    };
    if stack.len() >= 32 || stack.contains(key) {
        return Ok(vec![]);
    }
    *visits = visits
        .checked_sub(1 + clip.marks.len() + clip.children.len())
        .context("motion event traversal limit")?;
    stack.push(key.clone());
    let mut marks = clip.marks.clone();
    for child in &clip.children {
        let Some(source) = clips.get(&child.key) else {
            continue;
        };
        let end = child.end.min(clip.duration);
        if end <= child.start {
            continue;
        }
        for mark in expand(&child.key, clips, stack, left, visits)? {
            if source.parameterized && mark.driver.is_none() {
                *left = left.checked_sub(1).context("parameter event limit")?;
                marks.push(Mark {
                    tick: child.start,
                    driver: Some(Driver {
                        source: Arc::new(child.key.clone()),
                        end: child.end,
                        key_tick: mark.tick,
                    }),
                    event: mark.event,
                });
                continue;
            }
            let mut tick = child.start + mark.tick - child.offset;
            let period = source
                .looping
                .filter(|&start| start >= 0. && mark.tick >= start && start < source.duration)
                .map(|start| source.duration - start);
            if let Some(period) = period
                && tick < child.start
            {
                tick += ((child.start - tick) / period).ceil() * period;
            }
            while tick >= child.start && tick <= end && tick < child.end {
                *left = left.checked_sub(1).context("child motion event limit")?;
                marks.push(Mark {
                    driver: mark.driver.as_ref().map(|d| Driver {
                        source: d.source.clone(),
                        end: (tick + d.end - mark.tick).min(child.end),
                        key_tick: d.key_tick,
                    }),
                    tick,
                    event: mark.event.clone(),
                });
                let Some(period) = period else { break };
                tick += period;
            }
        }
    }
    stack.pop();
    marks.sort_by(|a, b| a.tick.total_cmp(&b.tick));
    Ok(marks)
}

impl Events {
    pub(super) fn index(root: &PsbValue) -> Result<Self> {
        let mut result = Self::default();
        let mut left = 65536usize;
        let mut clips = BTreeMap::new();
        for (name, object) in root
            .field("object")
            .and_then(PsbValue::as_object)
            .unwrap_or_default()
        {
            for (motion, clip) in object
                .field("motion")
                .and_then(PsbValue::as_object)
                .unwrap_or_default()
            {
                let mut info = Clip {
                    parameterized: eluna::emote::parameterized_motion_tick(
                        clip,
                        root,
                        &BTreeMap::new(),
                    )
                    .is_some(),
                    duration: f64::from(clip.field_f32("lastTime").unwrap_or(0.)),
                    looping: clip.field_f32("loopTime").map(f64::from),
                    ..Default::default()
                };
                layers(clip, &mut info.marks, &mut left)?;
                references(clip, &mut info, &mut left)?;
                if !info.children.is_empty() || !info.marks.is_empty() {
                    clips.insert((name.clone(), motion.clone()), info);
                }
            }
        }
        let mut visits = 262144;
        for key in clips.keys() {
            let marks = expand(key, &clips, &mut vec![], &mut left, &mut visits)?;
            if !marks.is_empty() {
                result
                    .0
                    .entry(key.0.clone())
                    .or_default()
                    .insert(key.1.clone(), marks);
            }
        }
        Ok(result)
    }
}

fn crossed(marks: &[Mark], clock: &MotionClock, delta: f64) -> Result<Vec<MotionEvent>> {
    let mut out = vec![];
    if marks.is_empty() || !clock.playing || delta <= 0. {
        return Ok(out);
    }
    let mut emit = |start: f64, end: f64, inclusive: bool, repeats: f64| -> Result<()> {
        let lo = marks.partition_point(|m| {
            if inclusive {
                m.tick < start
            } else {
                m.tick <= start
            }
        });
        let hi = marks.partition_point(|m| m.tick <= end);
        if hi <= lo || repeats <= 0. {
            return Ok(());
        }
        ensure!(
            repeats * (hi - lo) as f64 <= (4096 - out.len()) as f64,
            "motion event delivery limit"
        );
        for _ in 0..repeats as usize {
            out.extend(marks[lo..hi].iter().map(|m| m.event.clone()));
        }
        Ok(())
    };
    let end = clock.tick + delta;
    let duration = clock.timing.duration;
    emit(
        clock.tick,
        if duration > 0. {
            end.min(duration)
        } else {
            end
        },
        false,
        1.,
    )?;
    if let Some(start) = clock.timing.loop_start
        && end >= duration
    {
        let span = duration - start;
        ensure!(span > 0., "invalid motion event loop");
        let remaining = end - duration;
        emit(start, duration, true, (remaining / span).floor())?;
        emit(start, start + remaining % span, true, 1.)?;
    }
    Ok(out)
}
impl MotionModel {
    /// Advance the clock only after validating the complete delivery batch.
    pub fn advance_with_events(
        &self,
        object: &str,
        animation: &str,
        clock: &mut MotionClock,
        ms: f64,
    ) -> Result<(bool, Vec<MotionEvent>)> {
        self.advance_sampled(
            object,
            animation,
            clock,
            ms,
            &BTreeMap::new(),
            &BTreeMap::new(),
        )
    }

    /// Whether the active clip needs variable endpoints for event dispatch.
    pub fn has_driven_events(&self, object: &str, animation: &str) -> bool {
        self.events
            .0
            .get(object)
            .and_then(|o| o.get(animation))
            .is_some_and(|marks| marks.iter().any(|m| m.driver.is_some()))
    }

    /// Advance with the evaluated variable values on both sides of this step.
    /// A driven clip has no independent wall-clock event stream.
    pub fn advance_sampled(
        &self,
        object: &str,
        animation: &str,
        clock: &mut MotionClock,
        ms: f64,
        before: &BTreeMap<String, f32>,
        after: &BTreeMap<String, f32>,
    ) -> Result<(bool, Vec<MotionEvent>)> {
        let delta = ms * 0.06 * clock.speed;
        ensure!(
            delta.is_finite() && (clock.tick + delta).is_finite(),
            "motion event time overflow"
        );
        let mut next = clock.clone();
        let finished = next.advance_ms(ms)?;
        let marks = self
            .events
            .0
            .get(object)
            .and_then(|o| o.get(animation))
            .map(Vec::as_slice)
            .unwrap_or_default();
        let batch = if marks.iter().any(|m| m.driver.is_some()) && clock.playing && delta > 0. {
            let root = &self.psb.root;
            let objects = root.field("object").context("motion event objects")?;
            let mut sampled = Vec::new();
            let mut cache = BTreeMap::new();
            for mark in marks {
                let Some(d) = &mark.driver else { continue };
                let (a, b) = *cache.entry(d.source.as_ref()).or_insert_with(|| {
                    let motion = objects
                        .field(&d.source.0)
                        .and_then(|o| o.field("motion"))
                        .and_then(|m| m.field(&d.source.1));
                    let time = |vars| {
                        motion
                            .and_then(|m| eluna::emote::parameterized_motion_tick(m, root, vars))
                            .map(f64::from)
                            .unwrap_or(0.)
                    };
                    (time(before), time(after))
                });
                if a == b {
                    continue;
                }
                let fraction = (d.key_tick - a) / (b - a);
                if fraction <= 0. || fraction > 1. {
                    continue;
                }
                let tick = clock.tick + delta * fraction;
                let local = if let Some(start) = clock.timing.loop_start
                    && tick >= clock.timing.duration
                {
                    let period = clock.timing.duration - start;
                    ensure!(period > 0., "invalid motion loop");
                    start + (tick - clock.timing.duration) % period
                } else {
                    tick
                };
                if local >= mark.tick
                    && local < d.end
                    && (clock.timing.duration <= 0. || local <= clock.timing.duration)
                {
                    sampled.push(Mark {
                        tick,
                        driver: None,
                        event: mark.event.clone(),
                    });
                }
            }
            // Place a driven crossing only once even if this update spans
            // several loops. Static keys repeat in each authored window.
            let mut all = Vec::new();
            for m in marks.iter().filter(|m| m.driver.is_none()) {
                let mut t = m.tick;
                if let Some(loop_start) = clock.timing.loop_start
                    && m.tick >= loop_start
                {
                    let period = clock.timing.duration - loop_start;
                    ensure!(period > 0., "invalid motion loop");
                    if t <= clock.tick {
                        t += period;
                    }
                    while t <= clock.tick + delta {
                        ensure!(all.len() < 4096, "motion event delivery limit");
                        all.push((t, m.event.clone()));
                        t += period;
                    }
                } else if t > clock.tick && t <= clock.tick + delta {
                    all.push((t, m.event.clone()));
                }
            }
            all.extend(sampled.into_iter().map(|m| (m.tick, m.event)));
            ensure!(all.len() <= 4096, "motion event delivery limit");
            all.sort_by(|a, b| a.0.total_cmp(&b.0));
            all.into_iter().map(|(_, event)| event).collect()
        } else {
            crossed(marks, clock, delta)?
        };
        *clock = next;
        Ok((finished, batch))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn event_boundaries_wrap_and_respect_the_batch_limit() -> Result<()> {
        let mut c = MotionClock::new(MotionTiming {
            duration: 10.,
            loop_start: Some(3.),
        });
        c.tick = 8.;
        let marks = [3., 8., 10.].map(|tick| Mark {
            driver: None,
            tick,
            event: MotionEvent::Sync,
        });
        assert_eq!(crossed(&marks, &c, 0.)?.len(), 0);
        assert_eq!(crossed(&marks, &c, 2.)?.len(), 2);
        assert_eq!(crossed(&marks, &c, 9.)?.len(), 5);
        assert!(crossed(&marks, &c, 50000.).is_err());
        Ok(())
    }
}
