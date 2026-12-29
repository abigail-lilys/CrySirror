// SPDX-License-Identifier: MPL-2.0
//! Force components are sampled once per fixed step. Queries also sync the
//! simulation, so applying forces during a sync would multiply them by the
//! number of reads of e.g. Rigidbody2D.velocity.
use super::*;

pub(super) fn accumulate(
    e: &Engine,
    w: &World,
    s: &mut Sim,
    settings: &managed::Fields,
    cols: &[Collider2],
    dt: f32,
) -> R<()> {
    for class in [247, 249] {
        for &id in w.component_ids(class) {
            let Kind::Component(c) = &w.obj(id)?.kind else {
                continue;
            };
            let go = w.go(c.go)?;
            if !c.enabled
                || !w.active_in_hierarchy(c.go)
                || go.scene == crate::native::loader::ASSET_SCENE
            {
                continue;
            }
            let tr = w.transform_of(c.go)?;
            let f = &c.fields;
            let angle = angle_of(w.world_rotation(tr)?);
            if class == 247 {
                let Some(body) = owning_body(w, tr)? else {
                    continue;
                };
                if !go.components.contains(&body) {
                    continue;
                }
                let force = v2(f, "m_Force", Vec2::ZERO)
                    + Vec2::from_angle(angle).rotate(v2(f, "m_RelativeForce", Vec2::ZERO));
                let p = s.pending.entry(body).or_default();
                p.impulse += force * dt;
                p.torque += f.float("m_Torque").unwrap_or(0.) as f32 * dt;
                continue;
            }
            let direction = Vec2::from_angle(
                (f.float("m_ForceAngle").unwrap_or(0.) as f32).to_radians()
                    + if f.bool("m_UseGlobalAngle").unwrap_or(false) {
                        0.
                    } else {
                        angle
                    },
            );
            let value = |key: &str| f.float(key).unwrap_or_default() as f32;
            let variation = value("m_ForceVariation");
            let mask = if f.bool("m_UseColliderMask").unwrap_or(true) {
                match super::super::props::field(f, "m_ColliderMask") {
                    Some(managed::Value::Struct(bits)) => bits.int("m_Bits").unwrap_or(-1) as u32,
                    other => super::super::props::num(other).unwrap_or(-1.) as i64 as u32,
                }
            } else {
                layer_filter(settings, go.layer.clamp(0, 31) as u32)
            };
            for area in cols.iter().filter(|a| go.components.contains(&a.id)) {
                let Kind::Component(source) = &w.obj(area.id)?.kind else {
                    continue;
                };
                if !source.fields.bool("m_UsedByEffector").unwrap_or(false) {
                    continue;
                }
                for target in cols {
                    let Some(body) = target.body else { continue };
                    if area.body == Some(body)
                        || mask & (1 << target.layer) == 0
                        || go.components.contains(&target.id)
                    {
                        continue;
                    }
                    let Some(b) = s.bodies.get(&body) else {
                        continue;
                    };
                    if !b.desc.enabled
                        || b.desc.kind != BodyKind::Dynamic
                        || w.go(w.owner(body)?)?.scene != go.scene
                    {
                        continue;
                    }
                    if !queries::touching(area, target) || queries::ignored(e, area.id, target.id)?
                    {
                        continue;
                    }
                    let mut magnitude = value("m_ForceMagnitude");
                    if variation != 0. {
                        magnitude += variation
                            * (super::super::runtime::unit(&mut e.settings()?.random) * 2. - 1.)
                    }
                    let state = s.world.state(b.handle).map_err(anyhow_err)?;
                    let impulse = (direction * magnitude
                        - state.linear_velocity.truncate() * value("m_Drag"))
                        * dt;
                    let p = s.pending.entry(body).or_default();
                    p.torque -= state.angular_velocity.z * value("m_AngularDrag") * dt;
                    if f.int("m_ForceTarget").unwrap_or(1) == 1 && !target.prims.is_empty() {
                        let center = target.prims.iter().map(centroid).sum::<Vec2>()
                            / target.prims.len() as f32;
                        p.at.push((impulse, center));
                    } else {
                        p.impulse += impulse
                    }
                }
            }
        }
    }
    Ok(())
}
