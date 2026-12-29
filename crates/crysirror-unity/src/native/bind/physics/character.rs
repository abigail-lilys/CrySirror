// SPDX-License-Identifier: MPL-2.0
//! CharacterController movement: collide-and-slide of the controller
//! capsule against the scene's eligible colliders. Each pass sweeps the
//! remaining motion, stops `skinWidth` short of the first contact and
//! slides along the contact plane (three passes, as PhysX's CCT recursion
//! depth). Contacts are classified Below/Sides/Above against `slopeLimit`.
#[path = "character_mono.rs"]
mod modern;

use super::*;
use crate::native::{bind::props, world::CharacterMotion};

const CC: &str = "UnityEngine.CharacterController";
const SIDES: i32 = 1;
const ABOVE: i32 = 2;
const BELOW: i32 = 4;
const LEGACY_EPSILON: f32 = 1e-5;

fn motion(e: &Engine, id: i32) -> R<CharacterMotion> {
    Ok(e.world()?.character_motion.get(&id).copied().unwrap_or_default())
}

fn capsule_at(e: &Engine, id: i32, position: Vec3) -> R<(ShapeQuery, f32, f32)> {
    let (f, _) = props::component_fields(e, id)?;
    let num = |path: &str, d: f64| props::num(props::field(&f, path)).unwrap_or(d) as f32;
    let height = num("m_Height", 2.0);
    let radius = num("m_Radius", 0.5);
    let skin = num("m_SkinWidth", 0.08);
    let slope = num("m_SlopeLimit", 45.0);
    let center = props::floats(props::field(&f, "m_Center"), 3).map_or(Vec3::ZERO, |c| Vec3::new(c[0], c[1], c[2]));
    let tr = { let w = e.world()?; w.transform_of(w.owner(id)?)? };
    let (scale, rotation) = { let w = e.world()?; let m = w.world_matrix(tr)?; let (s, r, _) = m.to_scale_rotation_translation(); (s, r) };
    let r = radius * scale.x.abs().max(scale.z.abs());
    let half = (height * scale.y.abs() * 0.5 - r).max(0.0);
    let c = position + rotation * (center * scale);
    let axis = Vec3::Y * half;
    Ok((geometry::capsule(c - axis, c + axis, r)?, skin, slope))
}

fn move_controller(e: &Engine, vm: &mut Runtime, id: i32, motion: Vec3, minimum: Option<f32>) -> R<i32> {
    let tr = { let w = e.world()?; w.transform_of(w.owner(id)?)? };
    let start = e.world()?.world_position(tr)?;
    let own = e.world()?.owner(id)?;
    let mut position = start;
    let mut remaining = motion;
    let mut flags = 0;
    let colliders: Vec<i32> = geometry::eligible(e, -1, false)?
        .into_iter()
        .filter(|&c| e.world().ok().and_then(|w| w.owner(c).ok()) != Some(own))
        .collect();
    let (_, skin, slope) = capsule_at(e, id, position)?;
    let cos_slope = slope.to_radians().cos();
    let mut touched = Vec::new();
    for _ in 0..3 {
        let distance = remaining.length();
        if minimum.map_or(distance < LEGACY_EPSILON, |min| distance <= min) {
            break;
        }
        let (moving, _, _) = capsule_at(e, id, position)?;
        let mut first: Option<(i32, SurfaceHit)> = None;
        for &c in &colliders {
            let Some(target) = geometry::placed(e, vm, c)? else { continue };
            if let Some(hit) = moving.sweep(remaining, distance + skin, &target).map_err(anyhow_err)?
                && first.as_ref().is_none_or(|(_, f)| hit.distance < f.distance)
            {
                first = Some((c, hit));
            }
        }
        let Some((collider, hit)) = first else {
            position += remaining;
            break;
        };
        let travel = (hit.distance - skin).max(0.0).min(distance);
        position += remaining.normalize() * travel;
        let normal = hit.normal.try_normalize().unwrap_or(Vec3::Y);
        touched.push(ControllerHit { collider, point: hit.point, normal, direction: remaining.normalize(), length: travel });
        flags |= if normal.y >= cos_slope { BELOW } else if normal.y <= -cos_slope { ABOVE } else { SIDES };
        let left = remaining - remaining.normalize() * travel;
        let slide = left - normal * left.dot(normal).min(0.0);
        // For the scoped modern controller, an uphill collision with a
        // steep face must not turn horizontal input into a climb. Keep
        // the tangential ground-plane motion (e.g. along the wall).
        remaining = if minimum.is_some()
            && 0.0 < normal.y && normal.y < cos_slope && slide.y > left.y.max(0.0)
        {
            let horizontal = Vec3::new(normal.x, 0.0, normal.z).normalize_or_zero();
            left - horizontal * left.dot(horizontal).min(0.0)
        } else {
            slide
        };
    }
    let dt = e.clock()?.delta.max(1e-6);
    let mut w = e.world()?;
    w.set_world_position(tr, position)?;
    w.character_motion.insert(id, CharacterMotion { flags, velocity: (position - start) / dt });
    drop(w);
    report_hits(e, vm, id, own, &touched)?;
    Ok(flags)
}

struct ControllerHit {
    collider: i32,
    point: Vec3,
    normal: Vec3,
    direction: Vec3,
    length: f32,
}

/// `OnControllerColliderHit` for the surfaces this move ran into.
fn report_hits(e: &Engine, vm: &mut Runtime, id: i32, go: i32, hits: &[ControllerHit]) -> R<()> {
    use crate::native::bind::contacts;
    const NAME: &str = "OnControllerColliderHit";
    if hits.is_empty() || !contacts::wanted(e, vm, go, NAME)? {
        return Ok(());
    }
    let ty = e.managed_type(vm, "UnityEngine.ControllerColliderHit")?;
    for hit in hits {
        let (controller, collider) = {
            let w = e.world()?;
            if !w.objects.contains_key(&id) || !w.objects.contains_key(&hit.collider) {
                continue;
            }
            (w.wrapper(id)?, w.wrapper(hit.collider)?)
        };
        let object = vm.new_object(&ty)?;
        let object = vm.root(object)?;
        vm.set_field(object.object(), "m_Controller", controller)?;
        vm.set_field(object.object(), "m_Collider", collider)?;
        for (name, v) in [("m_Point", hit.point), ("m_Normal", hit.normal), ("m_MoveDirection", hit.direction)] {
            let v = e.layouts.new_vec3(vm, v)?;
            vm.set_field(object.object(), name, v)?;
        }
        vm.set_field(object.object(), "m_MoveLength", Value::F32(hit.length))?;
        contacts::deliver(e, vm, go, NAME, &Value::Object(object.object()))?;
    }
    Ok(())
}

fn simple_move(e: &Engine, vm: &mut Runtime, id: i32, speed: Vec3, minimum: Option<f32>) -> R<bool> {
    let dt = e.clock()?.delta;
    let previous = motion(e,id)?;
    let gravity = auto::physics_vec3(e, vm, "m_Gravity", Vec3::new(0.0, -9.81, 0.0))?;
    let vy = if previous.flags & BELOW != 0 { 0.0 } else { previous.velocity.y } + gravity.y * dt;
    let flags = move_controller(e,vm,id,Vec3::new(speed.x * dt, vy * dt, speed.z * dt),minimum)?;
    Ok(flags & BELOW != 0)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    modern::install(vm,e);
    on(vm, e, CC, &["Move_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let motion = e.layouts.vec3(vm, &a[1])?;
        Ok(Some(Value::I32(move_controller(e, vm, id, motion,None)?)))
    });
    on(vm, e, CC, &["INTERNAL_CALL_Move"], 2, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let motion = e.layouts.vec3(vm, &a[1])?;
        Ok(Some(Value::I32(move_controller(e, vm, id, motion,None)?)))
    });
    // SimpleMove: horizontal speed per second plus accumulated gravity.
    for (names, arity) in [(&["SimpleMove_Injected"][..], 1usize), (&["INTERNAL_CALL_SimpleMove"][..], 2)] {
        on(vm, e, CC, names, arity, arity == 2, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let speed = e.layouts.vec3(vm, &a[1])?;
            Ok(boolean(simple_move(e,vm,id,speed,None)?))
        });
    }
    on(vm, e, CC, &["get_isGrounded"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(motion(e,id)?.flags & BELOW != 0))
    });
    on(vm, e, CC, &["get_collisionFlags"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(motion(e,id)?.flags)))
    });
    on(vm, e, CC, &["get_velocity_Injected", "INTERNAL_get_velocity"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let v = motion(e,id)?.velocity;
        e.layouts.put_vec3(vm, &a[1], v)?;
        Ok(None)
    });
}
