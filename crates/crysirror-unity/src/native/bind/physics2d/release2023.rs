// SPDX-License-Identifier: MPL-2.0
//! Physics2D calls added or widened by 2022.3, 2023.1 and Unity 6: casts
//! and overlaps of posed bodies, `Rigidbody2D.Slide`, and list forms. They
//! take the managed operands of the generated methods.
use super::*;
use crate::native::bind::extras::get_field;

const C2: &str = "UnityEngine.Collider2D";
const S2: &str = "UnityEngine.PhysicsScene2D";
/// `useFullKinematicContacts`-independent gap a slide keeps to a surface.
const SLIDE_GAP: f32 = 0.01;

/// Colliders with those of `mine` carried from pose `from` to `to`.
fn posed(cols: Vec<Collider2>, mine: &[i32], from: (Vec2, f32), to: (Vec2, f32)) -> Vec<Collider2> {
    let turn = to.1 - from.1;
    let place = |p: Vec2| rotate(p - from.0, turn) + to.0;
    cols.into_iter()
        .map(|mut c| {
            if mine.contains(&c.id) {
                for p in &mut c.prims {
                    match p {
                        Prim::Poly(points) => points.iter_mut().for_each(|q| *q = place(*q)),
                        Prim::Capsule(a, b, _) => (*a, *b) = (place(*a), place(*b)),
                    }
                }
            }
            c
        })
        .collect()
}

/// Drop hits on colliders the caster ignores (`Physics2D.IgnoreCollision`).
fn unignored(e: &Engine, mine: &[i32], hits: Vec<Hit2>) -> R<Vec<Hit2>> {
    let mut out = Vec::with_capacity(hits.len());
    for h in hits {
        let mut skip = false;
        for &m in mine {
            skip |= ignored(e, m, h.collider)?;
        }
        if !skip {
            out.push(h);
        }
    }
    Ok(out)
}

/// The pose a body or collider currently has, and its colliders.
fn subject(e: &Engine, this: &Value, body: bool) -> R<(Vec<i32>, (Vec2, f32))> {
    let id = e.world()?.id(this)?;
    if body {
        return Ok((body_colliders(e, id)?, body_pose(e, id)?));
    }
    let attached = colliders(e)?.iter().find(|c| c.id == id).and_then(|c| c.body);
    let pose = match attached {
        Some(b) => body_pose(e, b)?,
        None => {
            let w = e.world()?;
            let tr = w.transform_of(w.owner(id)?)?;
            (w.world_position(tr)?.truncate(), angle_of(w.world_rotation(tr)?))
        }
    };
    Ok((vec![id], pose))
}

fn pose(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<(Vec2, f32)> {
    Ok((e.layouts.vec2(vm, &a[0])?, f32_arg(&a[1])?.to_radians()))
}

fn overlaps_out(e: &Engine, vm: &mut Runtime, out: Out, ids: &[i32], target: &Value) -> R<Option<Value>> {
    if out == Out::Native {
        return collider_buffer(e, vm, target, ids);
    }
    let values = collider_values(e, ids)?;
    if out == Out::List { list(vm, target, values) } else { fill_buffer(vm, &crate::native::math::deref(vm, target)?, values) }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    casts(vm, e);
    overlaps(vm, e);
    motion(vm, e);
}

fn casts(vm: &mut Runtime, e: &Shared) {
    // 2023.2 Linux has list overloads without the later ignore-collision
    // switch. Resolve each short overload from its managed signature. In
    // particular, the ContactFilter2D immediately follows distance.
    if e.unity_version.starts_with("2023.2.") {
        short_list_casts(vm, e);
    }
    // (name, at a given pose, with a contact filter, output) after the
    // receiver: [position, angle], direction, distance, then flags and the
    // filter, results last.
    for (name, posed_form, filtered, out) in [
        ("CastArray_Internal", false, false, Out::Buffer),
        ("CastList_Internal", false, false, Out::List),
        ("CastFilteredArray_Internal", false, true, Out::Buffer),
        ("CastFilteredList_Internal", false, true, Out::List),
        ("CastFrom_Internal", true, false, Out::List),
        ("CastFromFiltered_Internal", true, true, Out::List),
        ("CastFilteredNativeArray_Internal", false, true, Out::Native),
        ("CastFromNativeArrayFiltered_Internal", true, true, Out::Native),
    ] {
        let lead = if posed_form { 2 } else { 0 };
        let arity = lead + 4 + usize::from(filtered);
        on(vm, e, RB, &[name], arity, false, move |e, vm, a| {
            let (mine, now) = subject(e, &a[0], true)?;
            let at = if posed_form { pose(e, vm, &a[1..])? } else { now };
            let a = &a[1 + lead..];
            let (dir, max, check) = (e.layouts.vec2(vm, &a[0])?, f32_arg(&a[1])?, bool_arg(&a[2])?);
            let f = if filtered { filter(e, vm, &a[3])? } else { default_filter(e)? };
            let hits = self_cast(&posed(colliders(e)?, &mine, now, at), &mine, &f, dir, max, true);
            let hits = if check { unignored(e, &mine, hits)? } else { hits };
            hits_out(e, vm, out, hits, a.last())
        });
    }
    for (name, posed_form, filtered, out) in [
        ("CastArray_Internal", false, true, Out::Buffer),
        ("CastListFiltered_Internal", false, true, Out::List),
        ("CastList_Internal", false, false, Out::List),
        ("CastFrom_Internal", true, false, Out::List),
        ("CastFromFiltered_Internal", true, true, Out::List),
        ("CastNativeArrayFiltered_Internal", false, true, Out::Native),
        ("CastFromNativeArrayFiltered_Internal", true, true, Out::Native),
    ] {
        let lead = if posed_form { 2 } else { 0 };
        let filters = usize::from(filtered);
        on(vm, e, C2, &[name], lead + 5 + filters, false, move |e, vm, a| {
            let (mine, now) = subject(e, &a[0], false)?;
            let at = if posed_form { pose(e, vm, &a[1..])? } else { now };
            let a = &a[1 + lead..];
            let (dir, max) = (e.layouts.vec2(vm, &a[0])?, f32_arg(&a[1])?);
            let f = if filtered { filter(e, vm, &a[2])? } else { default_filter(e)? };
            let (siblings, check) = (bool_arg(&a[2 + filters])?, bool_arg(&a[3 + filters])?);
            let hits = self_cast(&posed(colliders(e)?, &mine, now, at), &mine, &f, dir, max, siblings);
            let hits = if check { unignored(e, &mine, hits)? } else { hits };
            hits_out(e, vm, out, hits, a.last())
        });
    }
    on(vm, e, S2, &["LinecastList_Internal"], 5, true, |e, vm, a| run_query(e, vm, Shape::Line, Out::List, &a[1..]));
}

fn short_list_casts(vm: &mut Runtime, e: &Shared) {
    for (owner, name, posed_form, filtered) in [
        (RB, "CastFrom_Internal", true, false),
        (RB, "CastFromFiltered_Internal", true, true),
        (C2, "CastList_Internal", false, false),
        (C2, "CastListFiltered_Internal", false, true),
        (C2, "CastFrom_Internal", true, false),
        (C2, "CastFromFiltered_Internal", true, true),
    ] {
        let body = owner == RB;
        let lead = if posed_form { 2 } else { 0 };
        let arity = lead + 3 + usize::from(filtered) + usize::from(!body);
        let Ok(ty) = e.managed_type(vm, owner) else { continue };
        if vm.find_method(ty.assembly, owner, name, arity).is_err() {
            continue;
        }
        on(vm, e, owner, &[name], arity, false, move |e, vm, a| {
            let (mine, now) = subject(e, &a[0], body)?;
            let mut cols = colliders(e)?;
            if posed_form {
                cols = posed(cols, &mine, now, pose(e, vm, &a[1..])?);
            }
            let a = &a[1 + lead..];
            let dir = e.layouts.vec2(vm, &a[0])?;
            let distance = f32_arg(&a[1])?;
            let f = if filtered { filter(e, vm, &a[2])? } else { default_filter(e)? };
            let siblings = body || bool_arg(&a[2 + usize::from(filtered)])?;
            let hits = self_cast(&cols, &mine, &f, dir, distance, siblings);
            hits_out(e, vm, Out::List, hits, a.last())
        });
    }
}

#[cfg(test)]
#[path = "release2023/cast_tests.rs"]
mod cast_tests;

fn overlaps(vm: &mut Runtime, e: &Shared) {
    // (owner, name, at a given pose, filtered, output); PhysicsScene2D
    // names the collider after the pose.
    for (owner, name, posed_form, filtered, out) in [
        (RB, "OverlapArray_Internal", false, true, Out::Buffer),
        (RB, "OverlapList_Internal", false, false, Out::List),
        (RB, "OverlapFilteredList_Internal", false, true, Out::List),
        (RB, "OverlapFromList_Internal", true, false, Out::List),
        (RB, "OverlapFromFilteredList_Internal", true, true, Out::List),
        (S2, "OverlapColliderFilteredArray_Internal", false, true, Out::Buffer),
        (S2, "OverlapColliderList_Internal", false, false, Out::List),
        (S2, "OverlapColliderFilteredList_Internal", false, true, Out::List),
        (S2, "OverlapColliderFromList_Internal", true, false, Out::List),
        (S2, "OverlapColliderFromFilteredList_Internal", true, true, Out::List),
        (S2, "OverlapColliderFromPhysicsBuffer_Internal", true, true, Out::Native),
    ] {
        let body = owner == RB;
        let lead = if posed_form { 2 } else { 0 };
        let arity = lead + 1 + usize::from(filtered) + usize::from(!body);
        on(vm, e, owner, &[name], arity, !body, move |e, vm, a| {
            let (this, poses) = if body { (&a[0], &a[1..]) } else { (&a[lead], a) };
            let (mine, now) = subject(e, this, body)?;
            let at = if posed_form { pose(e, vm, poses)? } else { now };
            let f = if filtered { filter(e, vm, &a[a.len() - 2])? } else { default_filter(e)? };
            let ids = overlap_of(&posed(colliders(e)?, &mine, now, at), &mine, &f);
            overlaps_out(e, vm, out, &ids, &a[a.len() - 1])
        });
    }
    let attached = |e: &Engine, this: &Value, triggers: bool| -> R<Vec<i32>> {
        let id = e.world()?.id(this)?;
        Ok(colliders(e)?.iter().filter(|c| c.body == Some(id) && (triggers || !c.trigger)).map(|c| c.id).collect())
    };
    on(vm, e, RB, &["GetAttachedColliderCount_Internal"], 1, false, move |e, _, a| {
        Ok(Some(Value::I32(attached(e, &a[0], bool_arg(&a[1])?)?.len() as i32)))
    });
    for (name, out) in [("GetAttachedCollidersArray_Internal", Out::Buffer), ("GetAttachedCollidersList_Internal", Out::List)] {
        on(vm, e, RB, &[name], 2, false, move |e, vm, a| {
            let ids = attached(e, &a[0], bool_arg(&a[2])?)?;
            overlaps_out(e, vm, out, &ids, &a[1])
        });
    }
    on(vm, e, RB, &["GetAttachedCollidersPhysicsBuffer_Internal"], 2, false, move |e, vm, a| {
        let ids = attached(e, &a[0], bool_arg(&a[1])?)?;
        collider_buffer(e, vm, &a[2], &ids)
    });
    let between = |e: &Engine, vm: &mut Runtime, (one, pose_one, body): (&Value, (Vec2, f32), bool), other: &Value, pose_other: (Vec2, f32)| -> R<Option<Value>> {
        let (mine, from) = subject(e, one, body)?;
        let (theirs, other_from) = subject(e, other, false)?;
        let cols = posed(posed(colliders(e)?, &mine, from, pose_one), &theirs, other_from, pose_other);
        let prims = |ids: &[i32]| -> Vec<Prim> { cols.iter().filter(|c| ids.contains(&c.id)).flat_map(|c| c.prims.clone()).collect() };
        let values = match prims_separation(&prims(&mine), &prims(&theirs)) {
            Some((d, pa, pb, n)) => vec![
                ("m_PointA", Field::Vec2(pa)), ("m_PointB", Field::Vec2(pb)), ("m_Normal", Field::Vec2(n)),
                ("m_Distance", Field::F32(d)), ("m_IsValid", Field::Bool(true)),
            ],
            None => vec![("m_IsValid", Field::Bool(false))],
        };
        fill(e, vm, "UnityEngine.ColliderDistance2D", values).map(Some)
    };
    on(vm, e, RB, &["DistanceFrom_Internal"], 5, false, move |e, vm, a| {
        let (one, two) = (pose(e, vm, &a[1..])?, pose(e, vm, &a[4..])?);
        between(e, vm, (&a[0], one, true), &a[3], two)
    });
    on(vm, e, P2, &["DistanceFrom_Internal"], 6, true, move |e, vm, a| {
        let (one, two) = (pose(e, vm, &a[1..])?, pose(e, vm, &a[4..])?);
        between(e, vm, (&a[0], one, false), &a[3], two)
    });
    on(vm, e, C2, &["GetShapeBounds"], 3, false, |e, vm, a| {
        let (mine, (origin, angle)) = subject(e, &a[0], false)?;
        let (radii, world) = (bool_arg(&a[2])?, bool_arg(&a[3])?);
        let cols = colliders(e)?;
        let c = collider_shape(&cols, mine[0]);
        let mut all: Option<(Vec2, Vec2)> = None;
        let mut values = Vec::new();
        let z = c.map_or(0., |c| if world { c.z } else { 0. });
        for p in c.iter().flat_map(|c| &c.prims) {
            let shape = core(p);
            let r = Vec2::splat(if radii { shape.radius } else { 0. });
            let (mut lo, mut hi) = (Vec2::INFINITY, Vec2::NEG_INFINITY);
            for q in shape.points {
                let q = if world { q } else { rotate(q - origin, -angle) };
                (lo, hi) = (lo.min(q - r), hi.max(q + r));
            }
            let (centre, extent) = ((lo + hi) * 0.5, (hi - lo) * 0.5);
            values.push(e.layouts.make(vm, "UnityEngine.Bounds", &[centre.x, centre.y, z, extent.x, extent.y, 0.])?);
            all = Some(all.map_or((lo, hi), |(l, h)| (l.min(lo), h.max(hi))));
        }
        list(vm, &a[1], values)?;
        let (lo, hi) = all.unwrap_or_default();
        let (centre, extent) = ((lo + hi) * 0.5, (hi - lo) * 0.5);
        e.layouts.make(vm, "UnityEngine.Bounds", &[centre.x, centre.y, z, extent.x, extent.y, 0.]).map(Some)
    });
}

fn motion(vm: &mut Runtime, e: &Shared) {
    for (name, quaternion) in [("MovePositionAndRotation", false), ("MovePositionAndRotation_Quaternion", true)] {
        on(vm, e, RB, &[name], 2, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let at = e.layouts.vec2(vm, &a[1])?;
            let angle = if quaternion { angle_of(e.layouts.quat(vm, &a[2])?).to_degrees() } else { f32_arg(&a[2])? };
            pend(e, id, |p| (p.position, p.rotation) = (Some(at), Some(angle)))?;
            Ok(None)
        });
    }
    // Each fixed update steps once; no time is left over.
    on(vm, e, S2, &["SubStepCount_Internal"], 1, true, |_, _, _| Ok(Some(Value::I32(1))));
    on(vm, e, S2, &["SubStepLostTime_Internal"], 1, true, |_, _, _| Ok(Some(Value::F32(0.))));
    on(vm, e, P2, &["Simulate_Internal"], 3, true, |e, vm, a| {
        if member(vm, &a[0], "m_Handle")?.as_i32()? != 0 {
            return Err(host("simulation requires the default 2D physics scene"));
        }
        // The layer mask of a partial simulation selects bodies by layer.
        if a[2].as_i32()? != -1 {
            return Err(host("Physics2D.Simulate of selected layers is unsupported"));
        }
        simulate(e, vm, f32_arg(&a[1])?)?;
        Ok(boolean(true))
    });
    on(vm, e, RB, &["Slide_Internal"], 3, false, slide);
}

/// `Rigidbody2D.Slide`: move along `velocity`, turning at every surface
/// into its tangent, then apply gravity and the surface anchor.
fn slide(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let id = e.world()?.id(&a[0])?;
    let (velocity, dt) = (e.layouts.vec2(vm, &a[1])?, f32_arg(&a[2])?);
    let options = crate::native::math::deref(vm, &a[3])?;
    let part = |vm: &Runtime, name: &str| get_field(vm, &options, &format!("<{name}>k__BackingField"));
    let vector = |vm: &mut Runtime, name: &str| -> R<Vec2> { let v = part(vm, name)?; e.layouts.vec2(vm, &v) };
    let flag = |vm: &Runtime, name: &str| -> R<bool> { bool_arg(&part(vm, name)?) };
    let up = vector(vm, "surfaceUp")?.normalize_or(Vec2::Y);
    let (anchor, gravity) = (vector(vm, "surfaceAnchor")?, vector(vm, "gravity")?);
    let limit = f32_arg(&part(vm, "surfaceSlideAngle")?)?.to_radians();
    let slip = f32_arg(&part(vm, "gravitySlipAngle")?)?.to_radians();
    let iterations = part(vm, "maxIterations")?.as_i32()?.max(0);
    let mut f = default_filter(e)?;
    f.triggers = false;
    if flag(vm, "useLayerMask")? {
        let mask = part(vm, "layerMask")?;
        f.mask = Some(member(vm, &mask, "m_Mask")?.as_i32()? as u32);
    }
    let (mut mine, now) = subject(e, &a[0], true)?;
    let selected = part(vm, "selectedCollider")?;
    if let Some(one) = e.world()?.try_id(&selected) {
        mine.retain(|&c| c == one);
    }
    let cols = colliders(e)?;
    if !flag(vm, "useAttachedTriggers")? {
        mine.retain(|&id| collider_shape(&cols, id).is_some_and(|c| !c.trigger));
    }
    let start = if flag(vm, "useStartPosition")? { vector(vm, "startPosition")? } else { now.0 };
    let mut cols = posed(cols, &mine, now, (start, now.1));
    let mut at = start;
    // Advance by at most `step`; the hit that stopped it.
    let mut advance = |at: &mut Vec2, step: Vec2| -> R<(Vec2, Option<Hit2>)> {
        let length = step.length();
        if length <= EPSILON {
            return Ok((Vec2::ZERO, None));
        }
        let dir = step / length;
        let hits = unignored(e, &mine, self_cast(&cols, &mine, &f, dir, length + SLIDE_GAP, true))?;
        // A surface the motion leaves does not stop it.
        let hit = hits.into_iter().find(|h| h.normal.dot(dir) < -EPSILON);
        let travelled = hit.as_ref().map_or(length, |h| (h.distance - SLIDE_GAP).clamp(0., length));
        let moved = dir * travelled;
        for c in cols.iter_mut().filter(|c| mine.contains(&c.id)) {
            c.prims = c.prims.iter().map(|p| translated(p, moved)).collect();
        }
        *at += moved;
        Ok((step - moved, hit))
    };
    let mut remaining = velocity * dt;
    let (mut slide_hit, mut surface_hit, mut used) = (None, None, 0);
    while used < iterations && remaining.length() > EPSILON {
        used += 1;
        let (left, hit) = advance(&mut at, remaining)?;
        remaining = left;
        let Some(h) = hit else { break };
        // A surface steeper than the slide angle blocks like a wall.
        let steep = h.normal.angle_between(up).abs() > limit;
        let normal = if steep && h.normal.dot(up).abs() < 1. - EPSILON { (h.normal - up * h.normal.dot(up)).normalize_or(h.normal) } else { h.normal };
        remaining -= normal * remaining.dot(normal).min(0.);
        slide_hit = Some(h);
    }
    if anchor.length() > EPSILON {
        let before = at;
        let (_, hit) = advance(&mut at, anchor)?;
        // Without a surface in reach the body stays where it was.
        if hit.is_none() {
            let back = before - at;
            advance(&mut at, back)?;
        }
        surface_hit = hit;
    }
    if surface_hit.is_none() && gravity.length() > EPSILON {
        let mut fall = gravity * dt;
        for _ in 0..iterations.max(1) {
            let (left, hit) = advance(&mut at, fall)?;
            let Some(h) = hit else { break };
            let slips = h.normal.angle_between(up).abs() > slip;
            fall = left - h.normal * left.dot(h.normal).min(0.);
            surface_hit = Some(h);
            if !slips {
                break;
            }
        }
    }
    if !flag(vm, "useNoMove")? {
        if flag(vm, "useSimulationMove")? {
            pend(e, id, |p| p.position = Some(at))?;
        } else {
            let mut w = e.world()?;
            let tr = w.transform_of(w.owner(id)?)?;
            let z = w.world_position(tr)?.z;
            w.set_world_position(tr, at.extend(z))?;
        }
    }
    let velocity = if dt > 0. { remaining / dt } else { Vec2::ZERO };
    let fields = [
        ("<remainingVelocity>k__BackingField", e.layouts.new_vec2(vm, velocity)?),
        ("<position>k__BackingField", e.layouts.new_vec2(vm, at)?),
        ("<iterationsUsed>k__BackingField", Value::I32(used)),
        ("<slideHit>k__BackingField", hit_value(e, vm, slide_hit.as_ref())?),
        ("<surfaceHit>k__BackingField", hit_value(e, vm, surface_hit.as_ref())?),
    ];
    crate::native::bind::physics::named(e, vm, "UnityEngine.Rigidbody2D+SlideResults", &fields).map(Some)
}
