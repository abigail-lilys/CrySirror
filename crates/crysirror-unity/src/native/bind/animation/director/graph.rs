// SPDX-License-Identifier: MPL-2.0
//! Compile serialized Timeline animation/activation tracks to clips bound
//! relative to the track's own asset file. Other PlayableAsset classes
//! require their managed CreatePlayable graph and fail explicitly.
use super::super::{read_clip, resolve};
use crate::{
    animator::{Binding, Clip},
    managed::{Fields, Value},
    native::{
        Engine, R, anyhow_err,
        assets::{Files, Source},
        host,
    },
    timeline::TimelineClip,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub(super) struct Graph {
    pub tracks: Vec<Track>,
    pub duration: f64,
    pub scripts: Vec<String>,
}
pub(super) struct Track {
    pub key: Source,
    pub content: Content,
    pub clips: Vec<Span>,
    pub channels: Vec<(Binding, usize)>,
}
pub(super) enum Content {
    Animation {
        infinite: Option<Arc<Clip>>,
        offset: f64,
    },
    Activation {
        after: i32,
    },
}
pub(super) struct Span {
    timing: TimelineClip,
    anim: Option<Arc<Clip>>,
    pre: i64,
    post: i64,
    pre_seconds: f64,
    post_seconds: f64,
    blend_in: f64,
    blend_out: f64,
    in_curve: Option<Fields>,
    out_curve: Option<Fields>,
}

fn at(files: &mut Files, file: usize, f: &Fields, k: &str) -> R<Option<Source>> {
    resolve(files, file, f.pptr(k).unwrap_or_default())
}
fn class_name(files: &mut Files, src: Source, f: &Fields) -> R<String> {
    let script = at(files, src.file, f, "m_Script")?
        .ok_or_else(|| host("Timeline asset without MonoScript"))?;
    let sf = files.decode(script).map_err(anyhow_err)?;
    Ok(format!(
        "{}.{}",
        sf.string("m_Namespace").unwrap_or_default(),
        sf.string("m_ClassName").unwrap_or_default()
    ))
}

pub(super) fn compile(e: &Engine, asset: Source) -> R<Graph> {
    let mut files = e.files()?;
    let fields = files.decode(asset).map_err(anyhow_err)?;
    let ty = class_name(&mut files, asset, &fields)?;
    if ty != "UnityEngine.Timeline.TimelineAsset" {
        return Err(host(format!("unsupported PlayableAsset graph {ty}")));
    }
    let mut graph = Graph {
        tracks: Vec::new(),
        duration: 0.,
        scripts: Vec::new(),
    };
    let mut slots = HashMap::new();
    let mut clips = HashMap::new();
    fn clip(
        files: &mut Files,
        src: Source,
        slots: &mut HashMap<Source, usize>,
        scripts: &mut Vec<String>,
        cache: &mut HashMap<Source, Arc<Clip>>,
    ) -> R<Arc<Clip>> {
        if let Some(c) = cache.get(&src) {
            return Ok(c.clone());
        }
        let clip = Arc::new(read_clip(files, src, slots, scripts)?);
        cache.insert(src, clip.clone());
        Ok(clip)
    }
    let mut work = Vec::new();
    let mut visited = HashSet::new();
    fn children(
        files: &mut Files,
        file: usize,
        f: &Fields,
        k: &str,
        out: &mut Vec<Source>,
    ) -> R<()> {
        for val in f.array(k).unwrap_or_default().iter().rev() {
            if let Value::PPtr(p) = val
                && let Some(s) = resolve(files, file, *p)?
            {
                out.push(s)
            }
        }
        Ok(())
    }
    if fields.array("m_Tracks").is_none() {
        return Err(host("TimelineAsset track table missing"));
    }
    children(&mut files, asset.file, &fields, "m_Tracks", &mut work)?;
    while let Some(key) = work.pop() {
        if !visited.insert(key) {
            return Err(host("cyclic or repeated Timeline track"));
        }
        let f = files.decode(key).map_err(anyhow_err)?;
        if f.bool("m_Muted").unwrap_or(false) {
            continue;
        }
        children(&mut files, key.file, &f, "m_Children", &mut work)?;
        let ty = class_name(&mut files, key, &f)?;
        let content = match ty.as_str() {
            "UnityEngine.Timeline.GroupTrack" => continue,
            "UnityEngine.Timeline.AnimationTrack" => {
                let source = match at(&mut files, key.file, &f, "m_InfiniteClip")? {
                    Some(s) => Some(s),
                    None => at(&mut files, key.file, &f, "m_AnimClip")?,
                };
                let infinite = source
                    .map(|s| clip(&mut files, s, &mut slots, &mut graph.scripts, &mut clips))
                    .transpose()?;
                if let Some(c) = &infinite {
                    graph.duration = graph.duration.max(f64::from(c.duration()));
                }
                Content::Animation {
                    infinite,
                    offset: f
                        .float("m_OpenClipTimeOffset")
                        .or_else(|| f.float("m_InfiniteClipTimeOffset"))
                        .unwrap_or(0.),
                }
            }
            "UnityEngine.Timeline.ActivationTrack" => Content::Activation {
                after: f.int("m_PostPlaybackState").unwrap_or(3) as i32,
            },
            _ => return Err(host(format!("unsupported PlayableDirector track {ty}"))),
        };
        let mut spans = Vec::new();
        for field in f.array("m_Clips").unwrap_or_default() {
            let Value::Struct(c) = field else {
                return Err(host("invalid Timeline clip"));
            };
            let timing = TimelineClip::from_fields(c);
            if !timing.start.is_finite() || !timing.duration.is_finite() || timing.duration < 0. {
                return Err(host("invalid Timeline clip duration"));
            }
            graph.duration = graph.duration.max(timing.end());
            let anim = if matches!(content, Content::Animation { .. }) && !timing.asset.is_null() {
                let playable = resolve(&mut files, key.file, timing.asset)?
                    .ok_or_else(|| host("missing Timeline motion asset"))?;
                let pf = files.decode(playable).map_err(anyhow_err)?;
                let ty = class_name(&mut files, playable, &pf)?;
                if ty != "UnityEngine.Timeline.AnimationPlayableAsset" {
                    return Err(host(format!("unsupported animation track playable {ty}")));
                }
                at(&mut files, playable.file, &pf, "m_Clip")?
                    .map(|s| clip(&mut files, s, &mut slots, &mut graph.scripts, &mut clips))
                    .transpose()?
            } else {
                None
            };
            let ease = |blend: &str, ease: &str| {
                c.float(blend)
                    .filter(|v| *v > 0.)
                    .or_else(|| c.float(ease))
                    .unwrap_or(0.)
            };
            spans.push(Span {
                timing,
                anim,
                pre: c.int("m_PreExtrapolationMode").unwrap_or(0),
                post: c.int("m_PostExtrapolationMode").unwrap_or(0),
                pre_seconds: c.float("m_PreExtrapolationTime").unwrap_or(0.),
                post_seconds: c.float("m_PostExtrapolationTime").unwrap_or(0.),
                blend_in: ease("m_BlendInDuration", "m_EaseInDuration"),
                blend_out: ease("m_BlendOutDuration", "m_EaseOutDuration"),
                in_curve: c.fields("m_MixInCurve").cloned(),
                out_curve: c.fields("m_MixOutCurve").cloned(),
            });
        }
        if matches!(content, Content::Animation { .. }) {
            extrapolation_times(&mut spans);
        }
        let mut channels = Vec::new();
        let mut unique = HashSet::new();
        let infinite = match &content {
            Content::Animation { infinite, .. } => infinite.as_deref(),
            _ => None,
        };
        for clip in infinite
            .into_iter()
            .chain(spans.iter().filter_map(|s| s.anim.as_deref()))
        {
            for b in &clip.bindings {
                for k in 0..b.curves {
                    if unique.insert((b.clone(), k)) {
                        channels.push((b.clone(), k));
                    }
                }
            }
        }
        graph.tracks.push(Track {
            channels,
            key,
            content,
            clips: spans,
        });
    }
    if fields.int("m_DurationMode") == Some(1) {
        graph.duration = fields.float("m_FixedDuration").unwrap_or(0.)
    } else if graph.duration > 0. {
        // TimelineAsset.CalculateDuration returns OneTickBefore the maximum
        // TrackAsset.end, so evaluating duration still samples that final clip.
        const TICK: f64 = 1.0e-12;
        graph.duration = ((graph.duration / TICK).round() - 1.).max(0.) * TICK;
    }
    Ok(graph)
}

fn extrapolation_times(spans: &mut [Span]) {
    // TrackAsset.UpdateDuration calculates these after deserialization.
    const EPS: f64 = 1.0e-14;
    spans.sort_by(|a, b| a.timing.start.total_cmp(&b.timing.start));
    let ranges: Vec<_> = spans
        .iter()
        .map(|s| (s.timing.start, s.timing.end(), s.post))
        .collect();
    for (i, span) in spans.iter_mut().enumerate() {
        let (start, end, _) = ranges[i];
        let mut after = f64::INFINITY;
        for (j, &(other, other_end, _)) in ranges.iter().enumerate() {
            if j == i {
                continue;
            }
            let gap = other - end;
            if gap >= -EPS {
                after = after.min(gap);
            }
            if other <= end && other_end > end {
                after = 0.;
            }
        }
        span.post_seconds = if after <= 1000. * EPS { 0. } else { after };
        if i == 0 {
            span.pre_seconds = start.max(0.);
            continue;
        }
        let mut nearest = None;
        let mut gap = f64::INFINITY;
        for &(_, previous_end, previous_post) in &ranges[..i] {
            let distance = start - previous_end;
            if distance < 0. {
                gap = 0.;
                break;
            }
            if distance < gap {
                nearest = Some(previous_post);
                gap = distance;
            }
        }
        span.pre_seconds = if gap <= 1000. * EPS || nearest.is_some_and(|post| post != 0) {
            0.
        } else {
            gap
        };
    }
}

fn extrapolate(x: f64, d: f64, mode: i64) -> f64 {
    if d == 0. {
        return 0.;
    }
    match mode {
        1 => x.clamp(0., d),
        2 if x < 0. => d - (-x % d),
        2 if x > d => x % d,
        2 => x,
        3 => d - (x.rem_euclid(2. * d) - d).abs(),
        _ => x,
    }
}

impl Span {
    fn local(&self, t: f64) -> Option<f64> {
        let c = &self.timing;
        let rel = t - c.start;
        let local = if c.contains(t) {
            rel
        } else if t < c.start && self.pre != 0 && -rel <= self.pre_seconds {
            extrapolate(rel, c.duration, self.pre)
        } else if t >= c.end() && self.post != 0 && t - c.end() < self.post_seconds {
            extrapolate(rel, c.duration, self.post)
        } else {
            return None;
        };
        Some(if t < 0. {
            t
        } else {
            c.clip_in + local * c.time_scale
        })
    }
    fn weight(&self, t: f64) -> f32 {
        let curve = |f: Option<&Fields>, time: f64, invert: bool| {
            let x = time.clamp(0., 1.) as f32;
            let v = f
                .and_then(|f| crate::particles::curve(f, x))
                .unwrap_or_else(|| {
                    let v = x * x * (3. - 2. * x);
                    if invert { 1. - v } else { v }
                });
            v.clamp(0., 1.)
        };
        let attack = if self.blend_in > 0. {
            curve(
                self.in_curve.as_ref(),
                (t - self.timing.start) / self.blend_in,
                false,
            )
        } else {
            1.
        };
        let release = if self.blend_out > 0. {
            curve(
                self.out_curve.as_ref(),
                (t - self.timing.end() + self.blend_out) / self.blend_out,
                true,
            )
        } else {
            1.
        };
        attack * release
    }
}

impl Track {
    pub(super) fn active(&self, t: f64) -> bool {
        self.clips
            .iter()
            .any(|c| c.local(t).is_some() && c.weight(t) > 0.)
    }
    pub(super) fn sample(&self, t: f64, rest: &[Option<f32>]) -> Vec<(Binding, usize, f32)> {
        let mut values: Vec<(Binding, usize, f32, f32)> = Vec::new();
        let mut indices: HashMap<(Binding, usize), usize> = HashMap::new();
        let mut mix = |clip: &Clip, time: f64, weight: f32| {
            let d = clip.duration();
            let t = if clip.looping && d > 0. {
                (time as f32).rem_euclid(d)
            } else {
                (time as f32).clamp(0., d)
            };
            let mut samples = clip.sample(t).into_iter();
            for b in &clip.bindings {
                for channel in 0..b.curves {
                    let Some(v) = samples.next() else { break };
                    let index = *indices.entry((b.clone(), channel)).or_insert_with(|| {
                        values.push((b.clone(), channel, 0.0, 0.0));
                        values.len() - 1
                    });
                    if b.pptr {
                        // References do not blend: the heaviest clip shows.
                        if weight > values[index].3 {
                            (values[index].2, values[index].3) = (v, weight);
                        }
                        continue;
                    }
                    values[index].2 += v * weight;
                    values[index].3 += weight;
                }
            }
        };
        if let Content::Animation {
            infinite: Some(c),
            offset,
        } = &self.content
            && self.clips.is_empty()
        {
            mix(c, t + offset, 1.)
        }
        for span in &self.clips {
            if let Some(c) = &span.anim
                && let Some(local) = span.local(t)
            {
                let w = span.weight(t);
                if w > 0. {
                    mix(c, local, w);
                }
            }
        }
        self.channels
            .iter()
            .zip(rest)
            .filter_map(|((b, k), base)| {
                let (sum, w) = indices
                    .get(&(b.clone(), *k))
                    .map(|idx| {
                        let v = &values[*idx];
                        (v.2, v.3)
                    })
                    .unwrap_or((0., 0.));
                let v = if b.pptr {
                    if w >= 0.5 { sum } else { (*base)? }
                } else if w >= 1. {
                    sum / w
                } else if let Some(v) = base {
                    sum + (1. - w) * v
                } else if w > 0. {
                    sum / w
                } else {
                    return None;
                };
                Some((b.clone(), *k, v))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PPtr, animator::crc32};

    fn object(entries: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
        Value::Struct(Fields(
            entries
                .into_iter()
                .map(|(key, v)| (key.into(), v))
                .collect(),
        ))
    }
    fn alpha_clip(alpha: f32) -> Arc<Clip> {
        let data = object([(
            "m_ConstantClip",
            object([("data", Value::Floats(vec![alpha]))]),
        )]);
        let binding = object([
            ("attribute", Value::Int(i64::from(crc32("m_Alpha")))),
            ("typeID", Value::Int(225)),
        ]);
        let Value::Struct(fields) = object([
            (
                "m_MuscleClip",
                object([
                    ("m_Clip", object([("data", data)])),
                    ("m_StopTime", Value::Float(1.)),
                ]),
            ),
            (
                "m_ClipBindingConstant",
                object([("genericBindings", Value::Array(vec![binding]))]),
            ),
        ]) else {
            unreachable!()
        };
        Arc::new(Clip::decode(&fields).unwrap())
    }
    #[test]
    fn extrapolation_holds_the_outgoing_clip_through_the_gap() {
        let span = |start, post| Span {
            timing: TimelineClip {
                start,
                duration: 1.,
                clip_in: 0.,
                time_scale: 1.,
                asset: PPtr::default(),
                display_name: String::new(),
            },
            anim: None,
            pre: 1,
            post,
            pre_seconds: 0.,
            post_seconds: 0.,
            blend_in: 0.,
            blend_out: 0.,
            in_curve: None,
            out_curve: None,
        };
        let mut spans = [span(4., 1), span(1., 1)];
        extrapolation_times(&mut spans);
        assert_eq!(spans[0].local(0.), Some(0.));
        assert_eq!(spans[0].local(3.), Some(1.));
        assert_eq!(spans[1].local(3.), None);
        assert_eq!(spans[0].local(4.), None);
        assert_eq!(spans[1].local(4.), Some(0.));
        assert_eq!(spans[1].local(12.), Some(1.));
        spans[0].post = 0;
        extrapolation_times(&mut spans);
        assert_eq!(spans[0].local(3.), None);
        assert_eq!(spans[1].local(3.), Some(0.));
    }
    #[test]
    fn timeline_fades_from_rest_blends_overlaps_and_releases() {
        let fading = |start, alpha| Span {
            timing: TimelineClip {
                start,
                duration: 1.,
                clip_in: 0.,
                time_scale: 1.,
                asset: PPtr::default(),
                display_name: String::new(),
            },
            anim: Some(alpha_clip(alpha)),
            pre: 0,
            post: 0,
            pre_seconds: 0.,
            post_seconds: 0.,
            blend_in: 1.,
            blend_out: 0.,
            in_curve: None,
            out_curve: None,
        };
        let first = fading(0., 1.);
        let channel = (first.anim.as_ref().unwrap().bindings[0].clone(), 0);
        let track = Track {
            key: Source {
                file: 0,
                path_id: 1,
            },
            content: Content::Animation {
                infinite: None,
                offset: 0.,
            },
            clips: vec![first, fading(0., 0.5)],
            channels: vec![channel],
        };
        assert_eq!(track.sample(-1., &[Some(0.2)])[0].2, 0.2);
        assert!(!track.active(0.));
        let result = track.sample(0.25, &[Some(0.2)])[0].2;
        // Hermite(0.25) = 5/32 on each input. The remaining 22/32 is rest.
        assert!((result - (1.5 * 5. / 32. + 0.2 * 22. / 32.)).abs() < 1e-6);
        assert_eq!(track.sample(0.75, &[Some(0.2)])[0].2, 0.75);
        assert_eq!(track.sample(2., &[Some(0.2)])[0].2, 0.2);
    }
}
