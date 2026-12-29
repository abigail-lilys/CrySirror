// SPDX-License-Identifier: MPL-2.0
// Behaviour reference: wamsoft/richtext f5264691 TimingInfo.
//! Per-character reveal times. `Start` entries open a section with its own
//! per-character time (`diff`) and optional total duration (`all`).

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Entry {
    Char { index: i32, percent: f32, ms: f32 },
    Wait { index: i32, percent: f32, ms: f32 },
    Sync { index: i32, ms: f32 },
    KeyWait { index: i32 },
    Start { index: i32, diff: f32, all: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Resolved {
    pub delay: f32,
    pub index: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeyWait {
    pub index: i32,
    pub delay: f32,
}

#[allow(clippy::too_many_arguments)]
fn section(
    entries: &[Entry],
    diff: f32,
    all: f32,
    widths: Option<&[f32]>,
    now: &mut f32,
    out: &mut Vec<Resolved>,
    waits: &mut Vec<KeyWait>,
) {
    let instant = diff == 0.;
    let average = widths.filter(|w| !w.is_empty()).map(|w| {
        let (sum, n) = w.iter().filter(|&&x| x > 0.).fold((0., 0), |(s, n), x| (s + x, n + 1));
        if n > 0 { sum / n as f32 } else { 1. }
    });
    let (first, first_wait, begin) = (out.len(), waits.len(), *now);
    for e in entries {
        match *e {
            Entry::Start { .. } => {}
            Entry::Sync { ms, .. } => {
                if !instant && ms >= 0. {
                    *now = ms;
                }
            }
            Entry::Wait { ms, percent, .. } => {
                if instant {
                } else if ms >= 0. {
                    *now += ms;
                } else if percent >= 0. {
                    *now += diff * percent / 100.;
                }
            }
            Entry::KeyWait { index } => {
                if !instant {
                    waits.push(KeyWait { index, delay: *now });
                }
            }
            Entry::Char { index, percent, ms } => {
                out.push(Resolved { delay: *now, index });
                if !instant {
                    let mut d = if ms >= 0. { ms } else { diff * percent / 100. };
                    if let (Some(w), Some(avg)) = (widths, average)
                        && avg > 0.
                        && index >= 0
                        && let Some(&cw) = w.get(index as usize)
                        && cw > 0.
                    {
                        d *= cw / avg;
                    }
                    *now += d;
                }
            }
        }
    }
    if all > 0. {
        let span = *now - begin;
        if span > 0. {
            let k = all / span;
            out[first..].iter_mut().for_each(|r| r.delay = begin + (r.delay - begin) * k);
            waits[first_wait..].iter_mut().for_each(|r| r.delay = begin + (r.delay - begin) * k);
            *now = begin + all;
        }
    }
}

/// Resolves reveal times; without a leading `Start` the text is instant.
pub fn resolve(entries: &[Entry], scale: f32, widths: Option<&[f32]>) -> (Vec<Resolved>, Vec<KeyWait>) {
    let mut out = Vec::with_capacity(entries.len());
    let mut waits = Vec::new();
    let (mut now, mut diff, mut all, mut from) = (0., 0., 0., 0);
    for (i, e) in entries.iter().enumerate() {
        if let Entry::Start { diff: d, all: a, .. } = *e {
            if i > from {
                section(&entries[from..i], diff, all, widths, &mut now, &mut out, &mut waits);
            }
            (diff, all, from) = (d, a, i + 1);
        }
    }
    if from < entries.len() {
        section(&entries[from..], diff, all, widths, &mut now, &mut out, &mut waits);
    }
    if scale != 1. && scale > 0. {
        out.iter_mut().for_each(|r| r.delay *= scale);
        waits.iter_mut().for_each(|r| r.delay *= scale);
    }
    (out, waits)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(index: i32) -> Entry {
        Entry::Char { index, percent: 100., ms: -1. }
    }

    #[test]
    fn sections_wait_sync_and_total_duration() {
        let e = [
            Entry::Start { index: 0, diff: 10., all: 0. },
            ch(0),
            Entry::Wait { index: 1, percent: 50., ms: -1. },
            ch(1),
            Entry::KeyWait { index: 2 },
            Entry::Sync { index: 2, ms: 100. },
            ch(2),
            Entry::Start { index: 3, diff: 5., all: 40. },
            ch(3),
            ch(4),
        ];
        let (r, w) = resolve(&e, 2., None);
        let d: Vec<_> = r.iter().map(|r| r.delay).collect();
        // 0, 15, 100 | section from 110 spread over 40: 110, 130.
        assert_eq!(d, [0., 30., 200., 220., 260.]);
        assert_eq!(w, [KeyWait { index: 2, delay: 50. }]);
        // Without a Start everything is instant.
        let (r, _) = resolve(&[ch(0), ch(1)], 1., None);
        assert!(r.iter().all(|r| r.delay == 0.));
    }
}
