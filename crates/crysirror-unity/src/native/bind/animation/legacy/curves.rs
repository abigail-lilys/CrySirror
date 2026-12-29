// SPDX-License-Identifier: MPL-2.0
//! The legacy Keyframe curves have paths and per-component Hermite tangents.
use super::super::*;
use crate::animator::Binding;
use crate::managed::{Fields, Value as Field};
use crate::native::bind::values::{Curve, Key};
use glam::{EulerRot, Quat, Vec3};

pub(crate) struct Data {
    tracks: Vec<Track>,
    pub start: f32,
    pub end: f32,
    pub wrap: i32,
    pub(super) events: Vec<super::events::Event>,
}
struct Track {
    target: Binding,
    channels: Vec<Curve>,
    euler: Option<i32>,
    first_channel: usize,
}

impl Data {
    pub fn from_fields(f: &Fields) -> R<Self> {
        if !f.bool("m_Legacy").unwrap_or(false) {
            return Err(host("Animation requires a legacy AnimationClip"));
        }
        for group in ["m_CompressedRotationCurves", "m_PPtrCurves"] {
            if f.array(group).is_some_and(|a| !a.is_empty()) {
                return Err(host(format!(
                    "unsupported legacy AnimationClip track {group}"
                )));
            }
        }
        let (start, end) = super::super::clips::time_bounds(f)?;
        let mut tracks = Vec::new();
        for (group, attribute, count) in [
            ("m_PositionCurves", 1, 3),
            ("m_ScaleCurves", 3, 3),
            ("m_RotationCurves", 2, 4),
            ("m_EulerCurves", 2, 3),
        ] {
            for item in f.array(group).unwrap_or_default() {
                let Field::Struct(tr) = item else {
                    return Err(host("invalid legacy animation track"));
                };
                let path = tr
                    .string("path")
                    .ok_or_else(|| host("legacy animation track missing path"))?;
                let curve = tr
                    .fields("curve")
                    .ok_or_else(|| host("legacy animation track missing curve"))?;
                let mut channels = vec![Curve::default(); count];
                for key in curve
                    .array("m_Curve")
                    .ok_or_else(|| host("legacy animation key table missing"))?
                {
                    let Field::Struct(key) = key else {
                        return Err(host("invalid legacy key"));
                    };
                    let mode = key.int("weightedMode").unwrap_or(0) as i32;
                    if mode != 0 && count == 4 {
                        return Err(host("weighted legacy quaternion curve"));
                    }
                    let time = key.float("time").ok_or_else(|| host("missing key time"))? as f32;
                    let components = |name| {
                        key.components(name)
                            .filter(|v| v.len() == count)
                            .ok_or_else(|| host(format!("invalid key {name}")))
                    };
                    let value = components("value")?;
                    let incoming = components("inSlope")?;
                    let outgoing = components("outSlope")?;
                    let in_weights = (mode & 1 != 0)
                        .then(|| components("inWeight"))
                        .transpose()?;
                    let out_weights = (mode & 2 != 0)
                        .then(|| components("outWeight"))
                        .transpose()?;
                    for (i, c) in channels.iter_mut().enumerate() {
                        if !time.is_finite() || c.keys.last().is_some_and(|prev| prev.time > time) {
                            return Err(host("unordered legacy animation key time"));
                        }
                        c.keys.push(Key {
                            time,
                            value: value[i],
                            in_tangent: incoming[i],
                            out_tangent: outgoing[i],
                            mode,
                            in_weight: in_weights.as_ref().map_or(1. / 3., |w| w[i]),
                            out_weight: out_weights.as_ref().map_or(1. / 3., |w| w[i]),
                        });
                    }
                }
                if channels[0].keys.is_empty() {
                    continue;
                }
                let euler = (group == "m_EulerCurves")
                    .then(|| curve.int("m_RotationOrder").unwrap_or(4) as i32);
                tracks.push(Track {
                    target: Binding {
                        path: crc32(path),
                        attribute,
                        class_id: 4,
                        script: PPtr::default(),
                        pptr: false,
                        custom: 0,
                        curves: if attribute == 2 { 4 } else { 3 },
                    },
                    channels,
                    euler,
                    first_channel: 0,
                });
            }
        }
        let mut rotations = std::collections::BTreeMap::new();
        for record in f.array("m_FloatCurves").unwrap_or_default() {
            let Field::Struct(tr) = record else {
                return Err(host("invalid legacy float track"));
            };
            let path = tr
                .string("path")
                .ok_or_else(|| host("legacy float curve path"))?;
            let class = tr
                .int("classID")
                .ok_or_else(|| host("legacy float curve class"))? as i32;
            let name = tr
                .string("attribute")
                .ok_or_else(|| host("legacy float attribute"))?;
            let mut binding = Binding {
                path: crc32(path),
                attribute: crc32(name),
                class_id: class,
                script: PPtr::default(),
                pptr: false,
                custom: 0,
                curves: 1,
            };
            let mut first = 0;
            if class == 4 {
                let (prop, axis) = name
                    .rsplit_once('.')
                    .ok_or_else(|| host("legacy Transform scalar attribute"))?;
                first = match axis {
                    "x" => 0,
                    "y" => 1,
                    "z" => 2,
                    "w" if prop == "m_LocalRotation" => 3,
                    _ => return Err(host(format!("unsupported legacy Transform axis {name}"))),
                };
                binding.attribute = match prop {
                    "m_LocalPosition" => 1,
                    "m_LocalScale" => 3,
                    "m_LocalRotation" => 2,
                    _ => return Err(host(format!("unsupported legacy Transform channel {name}"))),
                };
                binding.curves = if binding.attribute == 2 { 4 } else { 3 };
            } else {
                (binding.attribute, binding.custom) = crate::native::bind::animation::slots::named(class, name);
            }
            let raw = tr
                .fields("curve")
                .ok_or_else(|| host("missing legacy float curve"))?;
            let mut curve = Curve::default();
            for k in raw
                .array("m_Curve")
                .ok_or_else(|| host("missing legacy float key table"))?
            {
                let Field::Struct(k) = k else {
                    return Err(host("invalid legacy float key"));
                };
                let mode = k.int("weightedMode").unwrap_or(0) as i32;
                let number = |s| {
                    k.float(s)
                        .map(|v| v as f32)
                        .ok_or_else(|| host(format!("missing scalar key {s}")))
                };
                let time = number("time")?;
                if !time.is_finite() || curve.keys.last().is_some_and(|p| p.time > time) {
                    return Err(host("unordered legacy animation key time"));
                }
                curve.keys.push(Key {
                    time,
                    value: number("value")?,
                    in_tangent: number("inSlope")?,
                    out_tangent: number("outSlope")?,
                    mode,
                    in_weight: if mode & 1 != 0 {
                        number("inWeight")?
                    } else {
                        1. / 3.
                    },
                    out_weight: if mode & 2 != 0 {
                        number("outWeight")?
                    } else {
                        1. / 3.
                    },
                });
            }
            curve.pre = raw.int("m_PreInfinity").unwrap_or(2) as i32;
            curve.post = raw.int("m_PostInfinity").unwrap_or(2) as i32;
            if class == 4 && binding.attribute == 2 && !curve.keys.is_empty() {
                let (_, channels) = rotations
                    .entry(path)
                    .or_insert_with(|| (binding, vec![Curve::default(); 4]));
                channels[first] = curve;
            } else if !curve.keys.is_empty() {
                tracks.push(Track {
                    target: binding,
                    channels: vec![curve],
                    euler: None,
                    first_channel: first,
                });
            }
        }
        for (path, (target, channels)) in rotations {
            if channels.iter().any(|c| c.keys.is_empty()) {
                return Err(host(format!("incomplete quaternion curves at {path}")));
            }
            tracks.push(Track {
                target,
                channels,
                euler: None,
                first_channel: 0,
            });
        }
        Ok(Self {
            tracks,
            start,
            end,
            wrap: f.int("m_WrapMode").unwrap_or(0) as i32,
            events: super::events::read(f)?,
        })
    }
    pub(crate) fn values(&self, time: f32) -> R<Vec<(Binding, usize, f32)>> {
        let mut out = Vec::new();
        for tr in &self.tracks {
            let vals = tr
                .channels
                .iter()
                .map(|c| {
                    let first = c.keys.first().unwrap();
                    let last = c.keys.last().unwrap();
                    if time <= first.time {
                        first.value
                    } else if time >= last.time {
                        last.value
                    } else {
                        c.evaluate(time)
                    }
                })
                .collect::<Vec<_>>();
            let vals = if tr.target.class_id == 4 && tr.target.attribute == 2 {
                let q = if let Some(order) = tr.euler {
                    let a = Vec3::from_slice(&vals) * std::f32::consts::PI / 180.;
                    // Unity's rotation order describes rotations applied from
                    // left to right; glam uses intrinsic matrix product order.
                    match order {
                        0 => Quat::from_euler(EulerRot::ZYX, a.z, a.y, a.x),
                        1 => Quat::from_euler(EulerRot::YZX, a.y, a.z, a.x),
                        2 => Quat::from_euler(EulerRot::ZXY, a.z, a.x, a.y),
                        3 => Quat::from_euler(EulerRot::XZY, a.x, a.z, a.y),
                        4 => Quat::from_euler(EulerRot::YXZ, a.y, a.x, a.z),
                        5 => Quat::from_euler(EulerRot::XYZ, a.x, a.y, a.z),
                        _ => return Err(host("invalid legacy Euler rotation order")),
                    }
                } else {
                    Quat::from_array([vals[0], vals[1], vals[2], vals[3]])
                };
                if q.length_squared() == 0. {
                    return Err(host("zero legacy rotation key"));
                }
                q.normalize().to_array().to_vec()
            } else {
                vals
            };
            for (i, v) in vals.into_iter().enumerate() {
                out.push((tr.target.clone(), tr.first_channel + i, v));
            }
        }
        Ok(out)
    }
}
pub(super) fn wrapped(t: f32, d: f32, mode: i32) -> f32 {
    if d <= 0. {
        return 0.;
    }
    match mode {
        2 => t.rem_euclid(d),
        4 => d - (t.rem_euclid(d * 2.) - d).abs(),
        _ => t.clamp(0., d),
    }
}
