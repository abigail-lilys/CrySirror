// SPDX-License-Identifier: MPL-2.0
//! Plain TJS data only. krkr2-k2 7149e207 PlayerCore.cpp, PlayerInternal.h
//! and EmotePlayer.cpp. References to loaded models stay client-local.
use super::*;
pub(super) const DEFAULT_RATIO: f64 = 1000. / 60.;

fn plain(rt: &Rt, v: &Variant, depth: usize, left: &mut usize) -> Result<PsbValue> {
    if depth > 16 || *left == 0 {
        return Err(err("motion dictionary too large or cyclic"));
    }
    *left -= 1;
    Ok(match v {
        Variant::Void | Variant::Null => PsbValue::Null,
        Variant::Integer(v) => PsbValue::Int(*v),
        Variant::Real(v) if (*v as f32).is_finite() => PsbValue::Double(*v),
        Variant::String(s) => PsbValue::String(s.trim_end_matches('\0').into()),
        _ => {
            let h = v
                .object_handle()
                .ok_or_else(|| err("invalid motion dictionary value"))?;
            if let Some(items) = rt.array_elements(h) {
                if items.len() > *left {
                    return Err(err("motion array limit"));
                }
                PsbValue::List(
                    items
                        .iter()
                        .map(|v| plain(rt, v, depth + 1, left))
                        .collect::<Result<_>>()?,
                )
            } else {
                let mut fields = vec![];
                for (k, v) in rt.object_members(h) {
                    fields.push((k, plain(rt, &v, depth + 1, left)?));
                }
                PsbValue::Object(fields)
            }
        }
    })
}
fn fields(rt: &Rt, h: ObjectHandle, keys: &[&str]) -> Result<PsbValue> {
    let mut left = 65536usize;
    let mut entries = vec![];
    for &key in keys {
        let v = rt.object_member(h, key);
        if !matches!(v, Variant::Void | Variant::Null) {
            entries.push((key.to_string(), plain(rt, &v, 0, &mut left)?));
        }
    }
    Ok(PsbValue::Object(entries))
}

pub(super) fn physics(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "initPhysics")?;
    let rules = a
        .first()
        .and_then(Variant::object_handle)
        .map(|key| fields(rt, key, &["bustControl", "hairControl", "partsControl"]))
        .transpose()?;
    let p = player_mut(rt, h)?;
    p.control.reset_physics_rules(
        rules.as_ref(),
        p.resource.as_ref().map(|r| r.model.as_ref()),
    );
    p.physics_rules = rules;
    Ok(Variant::Void)
}

pub(super) fn serialize(rt: &mut Rt, t: Option<ObjectHandle>, _: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "serialize")?;
    let p = player(rt, h)?;
    let mut fields = p.control.player().save_controls();
    fields.extend([
        ("chara".into(), PsbValue::String(p.object.clone())),
        ("motion".into(), PsbValue::String(p.animation.clone())),
        ("outline".into(), PsbValue::String(p.outline.clone())),
        ("tickcount".into(), PsbValue::Double(p.clock.tick / 0.06)),
        ("speed".into(), PsbValue::Double(p.clock.speed)),
    ]);
    // Namespaced extension: the native dictionary has no integrator fields.
    let snapshot = serde_json::to_string(&p.control.physics_snapshot()).map_err(err)?;
    if snapshot.len() > 2 << 20 {
        return Err(err("motion physics snapshot too large"));
    }
    fields.push(("crysirrorPhysics".into(), PsbValue::String(snapshot)));
    if let Some(rules) = &p.physics_rules {
        fields.push(("crysirrorPhysicsRules".into(), rules.clone()));
    }
    fields.push((
        "queing".into(),
        PsbValue::Int(p.control.player().queuing().into()),
    ));
    if let Some(ratio) = p.speed_ratio {
        fields.push(("speedRatio".into(), PsbValue::Double(ratio)))
    }
    Ok(value(rt, &PsbValue::Object(fields)))
}

fn number(rt: &Rt, h: ObjectHandle, key: &str, fallback: f64) -> Result<f64> {
    let v = rt.object_member(h, key);
    if matches!(v, Variant::Void) {
        return Ok(fallback);
    }
    let n = v.to_real()?;
    if !n.is_finite() || n < 0. {
        return Err(err(format!("invalid motion {key}")));
    }
    Ok(n)
}
pub(super) fn unserialize(
    rt: &mut Rt,
    t: Option<ObjectHandle>,
    a: Vec<Variant>,
) -> Result<Variant> {
    let h = this_of(rt, t, "unserialize")?;
    let Some(data) = a.first().and_then(Variant::object_handle) else {
        return Ok(Variant::Void);
    };
    let saved = fields(rt, data, &["variables", "variableAnimators", "timelines"])?;
    let snapshot = match rt.object_member(data, "crysirrorPhysics") {
        Variant::Void | Variant::Null => None,
        Variant::String(s) if s.len() <= 2 << 20 => Some(
            serde_json::from_str::<crysirror_puppet_eluna::motion::MotionPhysicsSnapshot>(&s)
                .map_err(err)?,
        ),
        _ => return Err(err("invalid motion physics snapshot")),
    };
    let rules = rt
        .object_member(data, "crysirrorPhysicsRules")
        .object_handle()
        .map(|key| fields(rt, key, &["bustControl", "hairControl", "partsControl"]))
        .transpose()?;
    let queued = rt.object_member(data, "queing").is_truthy();
    let p = player(rt, h)?;
    let text = |key: &str, fallback: &str| -> Result<String> {
        match rt.object_member(data, key) {
            Variant::Void => Ok(fallback.to_owned()),
            v => v.to_tjs_string(),
        }
    };
    let mut object = text("chara", &p.object)?;
    let animation = text("motion", &p.animation)?;
    let outline = text("outline", &p.outline)?;
    let speed_ratio = p
        .speed_ratio
        .map(|old| number(rt, data, "speedRatio", old))
        .transpose()?;
    let speed = number(rt, data, "speed", p.clock.speed)?;
    let tick = number(rt, data, "tickcount", p.clock.tick / 0.06)? * 0.06;
    // Stage the replacement before touching the current model. A malformed
    // timeline or unavailable resource must leave the previous pose intact.
    let mut resource = p.resource.clone();
    let mut clock = p.clock.clone();
    let mut control =
        if (animation.as_str(), object.as_str()) == (p.animation.as_str(), p.object.as_str()) {
            p.control.clone()
        } else if animation.is_empty() {
            resource = None;
            clock = MotionClock::new(MotionTiming {
                duration: 0.,
                loop_start: None,
            });
            clock.playing = false;
            MotionControl::new()
        } else {
            let next = resolve_motion(rt, p.manager, &object, &animation)?;
            if object.is_empty() {
                object = next.model.base_object().to_owned()
            }
            clock = MotionClock::new(next.model.timing(&object, &animation).map_err(err)?);
            let control = MotionControl::for_model(&next.model);
            resource = Some(next);
            control
        };
    clock.tick = tick;
    clock.speed = speed;
    let same = animation == p.animation && object == p.object;
    let mut physics_rules = if same { p.physics_rules.clone() } else { None };
    if let Some(snapshot) = snapshot {
        control.reset_physics_rules(rules.as_ref(), resource.as_ref().map(|r| r.model.as_ref()));
        control.restore_physics_snapshot(&snapshot).map_err(err)?;
        physics_rules = rules;
    }
    control.player_mut().set_queuing(queued);
    control.player_mut().restore_controls(&saved).map_err(err)?;
    let p = player_mut(rt, h)?;
    p.resource = resource;
    p.control = control;
    p.physics_rules = physics_rules;
    p.clock = clock;
    p.object = object;
    p.clip_label.clear();
    p.bindings.clear();
    p.animation = animation;
    p.outline = outline;
    p.speed_ratio = speed_ratio;
    p.step = None;
    p.event_variables = p.sample_variables();
    p.sequence = Arc::new(());
    p.edits.clear();
    if let Some(entries) = saved.field("variables").and_then(PsbValue::as_object) {
        p.written = entries.iter().map(|(k, _)| k.clone()).collect();
    }
    Ok(Variant::Void)
}
