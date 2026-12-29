// SPDX-License-Identifier: MPL-2.0
//! NavMeshAgent steering and NavMeshPath objects over the registered
//! surfaces. Destination requests are resolved on the next AI update; an
//! explicit CalculatePath is synchronous. The agent accelerates toward the next
//! corner at `speed`, brakes inside `stoppingDistance` when `autoBraking`,
//! turns at `angularSpeed` and follows registered surface and link segments.
//! Dynamic link crossings support both automatic motion and script completion.
//! Crowd avoidance and imported scene OffMeshLink components have separate requirements.
mod sample;
use super::{Engine, R, Shared, baked, data, host, on};
use crate::native::bind::{extras::put_fields, props};
use crate::native::math::{bool_arg, boolean, f32_arg};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Quat, Vec3};
use std::collections::HashMap;

const AGENT: &str = "UnityEngine.AI.NavMeshAgent";
const PATH: &str = "UnityEngine.AI.NavMeshPath";
/// NavMeshPathStatus.
const COMPLETE: i32 = 0;
const PARTIAL: i32 = 1;
const INVALID: i32 = 2;

#[derive(Clone, Default)]
pub(crate) struct Path {
    corners: Vec<Vec3>,
    crossings: Vec<baked::Crossing>,
    status: i32,
}

#[derive(Clone)]
pub(crate) struct AgentState {
    destination: Vec3,
    pending: bool,
    stale: bool,
    path: Option<std::sync::Arc<Path>>,
    crossing: Option<baked::Crossing>,
    corner: usize,
    velocity: Vec3,
    next_position: Option<Vec3>,
    stopped: bool,
    update_position: bool,
    update_rotation: bool,
}

impl Default for AgentState {
    fn default() -> Self {
        Self {
            destination: Vec3::ZERO,
            pending: false,
            stale: false,
            path: None,
            crossing: None,
            corner: 1,
            velocity: Vec3::ZERO,
            next_position: None,
            stopped: false,
            update_position: true,
            update_rotation: true,
        }
    }
}

#[derive(Default)]
pub(crate) struct Runtime_ {
    pub(super) agents: HashMap<i32, AgentState>,
    pub(super) paths: HashMap<isize, Path>,
    next_path: isize,
}

fn num(e: &Engine, id: i32, field: &str, default: f32) -> R<f32> {
    Ok(props::get_num(e, id, field, f64::from(default))? as f32)
}

fn agent_type(e: &Engine, id: i32) -> R<i32> {
    Ok(props::get_num(e, id, "m_AgentTypeID", 0.0)? as i32)
}

fn areas(e: &Engine, id: i32) -> R<u32> {
    let (f, _) = props::component_fields(e, id)?;
    Ok(match props::field(&f, "m_WalkableMask") {
        Some(crate::managed::Value::Struct(s)) => s.int("m_Bits").unwrap_or(-1) as u32,
        other => props::num(other).map_or(u32::MAX, |v| v as i64 as u32),
    })
}

fn transform(e: &Engine, id: i32) -> R<i32> {
    let w = e.world()?;
    w.transform_of(w.owner(id)?)
}

fn position(e: &Engine, id: i32) -> R<Vec3> {
    let s = data(e)?.agent_runtime.agents.get(&id).and_then(|a| a.next_position);
    match s {
        Some(p) => Ok(p),
        None => {
            let tr = transform(e, id)?;
            let base = num(e, id, "m_BaseOffset", 0.0)?;
            Ok(e.world()?.world_position(tr)? - Vec3::Y * base)
        }
    }
}

fn state<T>(e: &Engine, id: i32, f: impl FnOnce(&mut AgentState) -> T) -> R<T> {
    let mut s = data(e)?;
    Ok(f(s.agent_runtime.agents.entry(id).or_default()))
}

fn plan(e: &Engine, id: i32, from: Vec3, to: Vec3) -> R<Path> {
    let height = num(e, id, "m_Height", 2.0)?.max(0.1);
    let costs = data(e)?.path_costs(Some(id));
    Ok(match baked::plan(e, from, to, Some(agent_type(e, id)?), areas(e, id)?, height, &costs)? {
        Some(route) => Path { corners: route.corners, crossings: route.crossings, status: if route.complete { COMPLETE } else { PARTIAL } },
        None => Path { status: INVALID, ..Default::default() },
    })
}

fn remaining(s: &AgentState, at: Vec3) -> f32 {
    let Some(path) = &s.path else { return 0.0 };
    let mut d = 0.0;
    let mut prev = at;
    for &c in path.corners.iter().skip(s.corner) {
        d += prev.distance(c);
        prev = c;
    }
    d
}

fn steering(s: &AgentState, at: Vec3) -> Vec3 {
    s.path.as_ref().and_then(|p| p.corners.get(s.corner).copied()).unwrap_or(at)
}

fn path_handle(vm: &mut Runtime, path: &Value) -> R<isize> {
    let Value::Object(o) = path else { return Err(host("null NavMeshPath")) };
    Ok(vm.get_field(*o, "m_Ptr")?.as_native_int()?)
}

fn request_destination(e: &Engine, id: i32, target: Vec3) -> R<bool> {
    let height = num(e, id, "m_Height", 2.0)?.max(0.1);
    if !target.is_finite() || baked::project(e, position(e, id)?, height, Some(agent_type(e, id)?), areas(e, id)?)?.is_none() {
        return Ok(false);
    }
    state(e, id, |s| {
        s.destination = target;
        s.pending = true;
    })?;
    Ok(true)
}

impl Runtime_ {
    pub(super) fn invalidate(&mut self, agent: Option<i32>) {
        for (id, state) in &mut self.agents {
            if agent.is_none_or(|agent| agent == *id) && state.path.is_some() {
                state.stale = true;
            }
        }
    }
}

fn place(e: &Engine, id: i32, s: &mut AgentState, point: Vec3) -> R<()> {
    s.next_position = (!s.update_position).then_some(point);
    if s.update_position {
        let tr = transform(e, id)?;
        let base = num(e, id, "m_BaseOffset", 0.)?;
        e.world()?.set_world_position(tr, point + Vec3::Y * base)?;
    }
    Ok(())
}

fn finish_crossing(e: &Engine, id: i32, s: &mut AgentState, link: baked::Crossing) -> R<()> {
    let radius = num(e, id, "m_Height", 2.)?.max(0.1);
    let target = if baked::link_status(e,link.handle)?.is_some() {
        baked::project(e, link.end, radius, Some(agent_type(e, id)?), areas(e, id)?)?
    } else { None };
    if let Some(target) = target {
        place(e, id, s, target)?;
        s.corner = link.exit_corner + 1;
    } else {
        s.path = None;
    }
    s.crossing = None;
    s.velocity = Vec3::ZERO;
    Ok(())
}

fn complete_crossing(e: &Engine, id: i32) -> R<()> {
    let mut agent = state(e, id, |s| s.clone())?;
    if let Some(link) = agent.crossing {
        finish_crossing(e, id, &mut agent, link)?;
        data(e)?.agent_runtime.agents.insert(id, agent);
    }
    Ok(())
}

fn link_info(e: &Engine, vm: &mut Runtime, id: i32, next: bool) -> R<Value> {
    let crossing = state(e, id, |s| {
        if next {
            s.path.as_ref().and_then(|p| {
                p.crossings.iter().copied().find(|link| {
                    link.exit_corner >= s.corner
                        && s.crossing.is_none_or(|c| c.exit_corner != link.exit_corner)
                })
            })
        } else {
            s.crossing
        }
    })?;
    let layout = e.layouts.get(vm, "UnityEngine.AI.OffMeshLinkData")?;
    let mut result = vm.default_value(&layout.ty)?;
    if let Some(crossing) = crossing
        && let Some((active, _)) = baked::link_status(e, crossing.handle)?
    {
        let Value::Struct(record) = &mut result else {
            return Err(host("OffMeshLinkData layout"));
        };
        let start = e.layouts.new_vec3(vm, crossing.start)?;
        let end = e.layouts.new_vec3(vm, crossing.end)?;
        for field in layout.fields {
            let value = match vm
                .assembly(field.assembly)?
                .field(field.token)?
                .name
                .as_str()
            {
                "m_Valid" => Value::I32(1),
                "m_Activated" => Value::I32(i32::from(active)),
                // A runtime NavMeshLinkData is manual and has no OffMeshLink component.
                "m_InstanceID" | "m_LinkType" => Value::I32(0),
                "m_StartPos" => start.clone(),
                "m_EndPos" => end.clone(),
                other => return Err(host(format!("unrecognized OffMeshLinkData field {other}"))),
            };
            let sig = vm.assembly(field.assembly)?.field(field.token)?.ty.clone();
            let value = crate::native::bind::entity_ids::typed(vm, field.assembly, &sig, value)?;
            record.fields.insert(field, value);
        }
    }
    Ok(result)
}

/// One AI update for every agent with a path.
pub(crate) fn frame(e: &Engine, delta: f32) -> R<()> {
    if delta <= 0.0 {
        return Ok(());
    }
    let ids: Vec<i32> = data(e)?.agent_runtime.agents.keys().copied().collect();
    for id in ids {
        let alive = e.world()?.obj(id).is_ok();
        if !alive {
            data(e)?.agent_runtime.agents.remove(&id);
            continue;
        }
        let at = position(e, id)?;
        let speed = num(e, id, "m_Speed", 3.5)?;
        let acceleration = num(e, id, "m_Acceleration", 8.0)?;
        let angular = num(e, id, "m_AngularSpeed", 120.0)?;
        let stopping = num(e, id, "m_StoppingDistance", 0.0)?;
        let braking = props::get_num(e, id, "m_AutoBraking", 1.0)? != 0.0;
        let mut s = data(e)?.agent_runtime.agents[&id].clone();
        if s.pending || (s.stale && s.crossing.is_none() && num(e, id, "m_AutoRepath", 1.0)? != 0.) {
            let route = plan(e, id, at, s.destination)?;
            s.path = (route.status != INVALID).then(|| std::sync::Arc::new(route));
            s.corner = 1;
            s.crossing = None;
            s.pending = false;
            s.stale = false;
        }
        if !s.stopped && s.path.is_some() && s.crossing.is_none() {
            let path = s.path.as_ref().unwrap();
            while s.corner + 1 < path.corners.len()
                && (steering(&s, at) - at).with_y(0.).length() < 0.01
            {
                s.corner += 1;
            }
            if let Some(link) = path
                .crossings
                .iter()
                .find(|link| link.exit_corner == s.corner)
            {
                s.crossing = Some(*link);
            }
        }
        if let Some(link) = s.crossing {
            let Some((active, _)) = baked::link_status(e, link.handle)? else {
                s.path = None;
                s.crossing = None;
                s.velocity = Vec3::ZERO;
                data(e)?.agent_runtime.agents.insert(id, s);
                continue;
            };
            let auto = props::get_num(e, id, "m_AutoTraverseOffMeshLink", 1.)? != 0.;
            let offset = link.end - at;
            if !s.stopped && active && auto {
                let distance = offset.length();
                if distance <= speed.max(0.) * delta || distance < 0.001 {
                    finish_crossing(e, id, &mut s, link)?;
                } else {
                    s.velocity = offset / distance * speed.max(0.);
                    let next = at + s.velocity * delta;
                    place(e, id, &mut s, next)?;
                }
            } else {
                s.velocity = Vec3::ZERO;
            }
            data(e)?.agent_runtime.agents.insert(id, s);
            continue;
        }
        let mut desired = Vec3::ZERO;
        if !s.stopped && s.path.is_some() {
            let left = remaining(&s, at);
            let target = steering(&s, at);
            let to = (target - at).with_y(0.0);
            if left > stopping.max(0.001) && to.length() > 1e-5 {
                let mut v = speed;
                if braking && left < speed * speed / (2.0 * acceleration.max(0.01)) {
                    v = speed * (left / (speed * speed / (2.0 * acceleration.max(0.01)))).sqrt();
                }
                desired = to.normalize() * v;
            }
        }
        let change = desired - s.velocity;
        let step = acceleration.max(0.0) * delta;
        s.velocity = if change.length() <= step {
            desired
        } else {
            s.velocity + change.normalize() * step
        };
        let mut next = at + s.velocity * delta;
        // Do not overshoot the current corner.
        let target = steering(&s, at);
        if s.path.is_some() && (target - at).with_y(0.0).length() < (next - at).with_y(0.0).length()
        {
            next = target.with_y(next.y);
        }
        let height = num(e, id, "m_Height", 2.0)?.max(0.1);
        if let Some(p) = baked::project(e, next, height, Some(agent_type(e, id)?), areas(e, id)?)? {
            next = p;
        }
        if remaining(&s, next) <= stopping.max(0.001)
            && desired == Vec3::ZERO
            && s.velocity.length() < 1e-4
        {
            s.velocity = Vec3::ZERO;
        }
        let (update_position, update_rotation) = (s.update_position, s.update_rotation);
        s.next_position = if update_position { None } else { Some(next) };
        data(e)?.agent_runtime.agents.insert(id, s.clone());
        let tr = transform(e, id)?;
        let base = num(e, id, "m_BaseOffset", 0.0)?;
        let mut w = e.world()?;
        if update_position {
            w.set_world_position(tr, next + Vec3::Y * base)?;
        }
        let flat = s.velocity.with_y(0.0);
        if update_rotation && flat.length() > 1e-3 {
            let current = w.world_rotation(tr)?;
            let goal = Quat::from_rotation_arc(Vec3::Z, flat.normalize());
            let max = angular.to_radians() * delta;
            let angle = current.angle_between(goal);
            let q = if angle <= max {
                goal
            } else {
                current.slerp(goal, max / angle)
            };
            w.set_world_rotation(tr, q)?;
        }
    }
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    sample::install(vm, e);
    // ---- NavMeshPath ----
    on(vm, e, PATH, &["InitializeNavMeshPath"], 0, true, |e, _, _| {
        let mut s = data(e)?;
        let r = &mut s.agent_runtime;
        r.next_path += 1;
        let h = r.next_path;
        r.paths.insert(h, Path { status: INVALID, ..Default::default() });
        Ok(Some(Value::NativeInt(h)))
    });
    on(vm, e, PATH, &[".ctor"], 0, false, |e, vm, a| {
        let h = {
            let mut s = data(e)?;
            let r = &mut s.agent_runtime;
            r.next_path += 1;
            r.paths.insert(r.next_path, Path { status: INVALID, ..Default::default() });
            r.next_path
        };
        let Value::Object(o) = &a[0] else { return Err(host("NavMeshPath receiver")) };
        vm.set_field(*o, "m_Ptr", Value::NativeInt(h))?;
        Ok(None)
    });
    on(vm, e, PATH, &["DestroyNavMeshPath"], 1, true, |e, _, a| {
        data(e)?.agent_runtime.paths.remove(&a[0].as_native_int()?);
        Ok(None)
    });
    on(vm, e, PATH, &["DestroyNavMeshPath"], 0, false, |e, vm, a| {
        let h = path_handle(vm, &a[0])?;
        data(e)?.agent_runtime.paths.remove(&h);
        Ok(None)
    });
    on(vm, e, PATH, &["get_status"], 0, false, |e, vm, a| {
        let h = path_handle(vm, &a[0])?;
        Ok(Some(Value::I32(data(e)?.agent_runtime.paths.get(&h).map_or(INVALID, |p| p.status))))
    });
    on(vm, e, PATH, &["ClearCornersInternal"], 0, false, |e, vm, a| {
        let h = path_handle(vm, &a[0])?;
        data(e)?.agent_runtime.paths.insert(h, Path { status: INVALID, ..Default::default() });
        Ok(None)
    });
    on(vm, e, PATH, &["CalculateCornersInternal"], 0, false, |e, vm, a| {
        let h = path_handle(vm, &a[0])?;
        let corners = data(e)?.agent_runtime.paths.get(&h).map(|p| p.corners.clone()).unwrap_or_default();
        let ty = e.managed_type(vm, "UnityEngine.Vector3")?;
        let mut values = Vec::with_capacity(corners.len());
        for c in corners {
            values.push(e.layouts.new_vec3(vm, c)?);
        }
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });
    on(vm, e, PATH, &["GetCornersNonAlloc"], 1, false, |e, vm, a| {
        let h = path_handle(vm, &a[0])?;
        let corners = data(e)?.agent_runtime.paths.get(&h).map(|p| p.corners.clone()).unwrap_or_default();
        let Value::Object(array) = &a[1] else { return Err(host("null corner array")) };
        let capacity = vm.array_values(&a[1])?.len();
        let n = corners.len().min(capacity);
        for (i, c) in corners.into_iter().take(n).enumerate() {
            let v = e.layouts.new_vec3(vm, c)?;
            vm.write_byref(&crysirror_dotnet::clr::value::ManagedByRef::ArrayElement { array: *array, index: i }, v)?;
        }
        Ok(Some(Value::I32(n as i32)))
    });
    // Static path queries on the NavMesh.
    const NAV: &str = "UnityEngine.AI.NavMesh";
    on(vm, e, NAV, &["INTERNAL_CALL_CalculatePathInternal", "CalculatePathInternal_Injected"], 4, true, |e, vm, a| {
        let (from, to) = (e.layouts.vec3(vm, &a[0])?, e.layouts.vec3(vm, &a[1])?);
        let areas = a[2].as_i32()? as u32;
        let h = path_handle(vm, &a[3])?;
        let costs = data(e)?.path_costs(None);
        let path = match baked::plan(e, from, to, None, areas, 2.0, &costs)? {
            Some(route) => Path { corners: route.corners, crossings: route.crossings, status: if route.complete { COMPLETE } else { PARTIAL } },
            None => Path { status: INVALID, ..Default::default() },
        };
        let ok = path.status != INVALID;
        data(e)?.agent_runtime.paths.insert(h, path);
        Ok(boolean(ok))
    });
    on(vm, e, NAV, &["INTERNAL_CALL_CalculatePathFilterInternal", "CalculatePathFilterInternal_Injected"], 6, true, |e, vm, a| {
        let (from, to) = (e.layouts.vec3(vm, &a[0])?, e.layouts.vec3(vm, &a[1])?);
        let h = path_handle(vm, &a[2])?;
        let (agent, areas) = (a[3].as_i32()?, a[4].as_i32()? as u32);
        let mut costs = [1.; 32];
        if !a[5].is_null() {
            let entries = vm.array_values(&a[5])?;
            if entries.len() != costs.len() { return Err(host("expected 32 NavMesh query costs")); }
            for (cost, entry) in costs.iter_mut().zip(&entries) {
                *cost = f32_arg(entry)?;
                if !cost.is_finite() || *cost < 1. {
                    return Err(host("unsupported NavMesh query cost below one or non-finite"));
                }
            }
        }
        let path = match baked::plan(e, from, to, Some(agent), areas, 2.0, &costs)? {
            Some(route) => Path { corners: route.corners, crossings: route.crossings, status: if route.complete { COMPLETE } else { PARTIAL } },
            None => Path { status: INVALID, ..Default::default() },
        };
        let ok = path.status != INVALID;
        data(e)?.agent_runtime.paths.insert(h, path);
        Ok(boolean(ok))
    });

    // ---- Agent destination and path ----
    on(vm, e, AGENT, &["SetDestination_Injected"], 1, false, |e, vm, a| {
        let (id, t) = (e.world()?.id(&a[0])?, e.layouts.vec3(vm, &a[1])?);
        Ok(boolean(request_destination(e, id, t)?))
    });
    on(vm, e, AGENT, &["INTERNAL_CALL_SetDestination"], 2, true, |e, vm, a| {
        let (id, t) = (e.world()?.id(&a[0])?, e.layouts.vec3(vm, &a[1])?);
        Ok(boolean(request_destination(e, id, t)?))
    });
    for (names, arity) in [(&["set_destination_Injected", "INTERNAL_set_destination"][..], 1)] {
        on(vm, e, AGENT, names, arity, false, |e, vm, a| {
            let (id, t) = (e.world()?.id(&a[0])?, e.layouts.vec3(vm, &a[1])?);
            request_destination(e, id, t)?;
            Ok(None)
        });
    }
    for (names, which) in [
        (&["get_destination_Injected", "INTERNAL_get_destination"][..], 0),
        (&["get_velocity_Injected", "INTERNAL_get_velocity"][..], 1),
        (&["get_desiredVelocity_Injected", "INTERNAL_get_desiredVelocity"][..], 2),
        (&["get_nextPosition_Injected", "INTERNAL_get_nextPosition"][..], 3),
        (&["get_steeringTarget_Injected", "INTERNAL_get_steeringTarget"][..], 4),
        (&["get_pathEndPosition_Injected", "INTERNAL_get_pathEndPosition"][..], 5),
    ] {
        on(vm, e, AGENT, names, 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let at = position(e, id)?;
            let speed = num(e, id, "m_Speed", 3.5)?;
            let s = state(e, id, |s| s.clone())?;
            let v = match which {
                0 => if s.pending || s.path.is_some() { s.destination } else { at },
                1 => s.velocity,
                2 => {
                    let to = (steering(&s, at) - at).with_y(0.0);
                    if s.stopped || to.length() < 1e-5 { Vec3::ZERO } else { to.normalize() * speed }
                }
                3 => at,
                4 => steering(&s, at),
                _ => s.path.as_ref().and_then(|p| p.corners.last().copied()).unwrap_or(at),
            };
            e.layouts.put_vec3(vm, &a[1], v)?;
            Ok(None)
        });
    }
    on(vm, e, AGENT, &["set_velocity_Injected", "INTERNAL_set_velocity"], 1, false, |e, vm, a| {
        let (id, v) = (e.world()?.id(&a[0])?, e.layouts.vec3(vm, &a[1])?);
        state(e, id, |s| s.velocity = v)?;
        Ok(None)
    });
    on(vm, e, AGENT, &["set_nextPosition_Injected", "INTERNAL_set_nextPosition"], 1, false, |e, vm, a| {
        let (id, p) = (e.world()?.id(&a[0])?, e.layouts.vec3(vm, &a[1])?);
        state(e, id, |s| s.next_position = (!s.update_position).then_some(p))?;
        Ok(None)
    });
    on(vm, e, AGENT, &["get_remainingDistance"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let at = position(e, id)?;
        let s = state(e, id, |s| s.clone())?;
        Ok(Some(Value::F32(if s.path.is_some() { remaining(&s, at) } else { f32::INFINITY })))
    });
    on(vm, e, AGENT, &["get_hasPath"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(state(e, id, |s| s.path.is_some())?))
    });
    for (name, pending) in [("get_pathPending", true), ("get_isPathStale", false)] {
        on(vm, e, AGENT, &[name], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(boolean(state(e, id, |s| if pending { s.pending } else { s.path.is_some() && s.stale })?))
        });
    }
    on(vm, e, AGENT, &["get_areaMask"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(areas(e, id)? as i32)))
    });
    on(vm, e, AGENT, &["set_areaMask"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let mask = a[1].as_i32()?;
        if areas(e, id)? != mask as u32 {
            props::update_fields(e, id, |f| {
                let path = if f.fields("m_WalkableMask").is_some() { "m_WalkableMask.m_Bits" } else { "m_WalkableMask" };
                props::set_field(f, path, crate::managed::Value::Int(i64::from(mask)));
            })?;
            data(e)?.agent_runtime.invalidate(Some(id));
        }
        Ok(None)
    });
    on(vm, e, AGENT, &["get_autoRepath"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(num(e, id, "m_AutoRepath", 1.0)? != 0.0))
    });
    on(vm, e, AGENT, &["set_autoRepath"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let enabled = bool_arg(&a[1])?;
        props::update_fields(e, id, |f| props::set_field(f, "m_AutoRepath", crate::managed::Value::Bool(enabled)))?;
        Ok(None)
    });
    on(vm, e, AGENT, &["get_pathStatus"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(state(e, id, |s| s.path.as_ref().map_or(COMPLETE, |p| p.status))?)))
    });
    for (method, owner) in [("get_isOnNavMesh", false), ("GetOwnerInternal", true)] {
        on(vm, e, AGENT, &[method], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let enabled = {
                let world = e.world()?;
                matches!(&world.obj(id)?.kind, crate::native::world::Kind::Component(c) if c.enabled)
                    && world.active_in_hierarchy(world.owner(id)?)
            };
            if enabled && let Some(link) = state(e,id,|s|s.crossing)?
                && let Some((_,id)) = baked::link_status(e,link.handle)? {
                return if owner {Ok(Some(e.world()?.wrapper_opt(Some(id))))} else {Ok(boolean(true))};
            }
            let placed = if enabled {
                let at = position(e, id)?;
                let height = num(e, id, "m_Height", 2.0)?.max(0.1);
                baked::placement(e, at, height, Some(agent_type(e, id)?), areas(e, id)?)?
            } else {
                None
            };
            if owner {
                Ok(Some(e.world()?.wrapper_opt(placed.map(|(_, owner)| owner))))
            } else {
                Ok(boolean(placed.is_some()))
            }
        });
    }
    on(vm, e, AGENT, &["get_isStopped"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(state(e, id, |s| s.stopped)?))
    });
    on(vm, e, AGENT, &["set_isStopped"], 1, false, |e, _, a| {
        let (id, v) = (e.world()?.id(&a[0])?, bool_arg(&a[1])?);
        state(e, id, |s| s.stopped = v)?;
        Ok(None)
    });
    on(vm, e, AGENT, &["Stop", "StopInternal"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        state(e, id, |s| { s.stopped = true; s.velocity = Vec3::ZERO; })?;
        Ok(None)
    });
    on(vm, e, AGENT, &["Stop"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let immediate = a[1].as_i32()? != 0;
        state(e, id, |s| {
            s.stopped = true;
            if immediate { s.velocity = Vec3::ZERO; }
        })?;
        Ok(None)
    });
    on(vm, e, AGENT, &["Resume"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        state(e, id, |s| s.stopped = false)?;
        Ok(None)
    });
    for (prop, position) in [("updatePosition", true), ("updateRotation", false)] {
        on(vm, e, AGENT, &[&format!("get_{prop}")], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(boolean(state(e, id, |s| if position { s.update_position } else { s.update_rotation })?))
        });
        on(vm, e, AGENT, &[&format!("set_{prop}")], 1, false, move |e, _, a| {
            let (id, v) = (e.world()?.id(&a[0])?, bool_arg(&a[1])?);
            let at = position_of(e, id)?;
            state(e, id, |s| if position {
                s.update_position = v;
                s.next_position = (!v).then_some(at);
            } else {
                s.update_rotation = v;
            })?;
            Ok(None)
        });
    }
    on(vm, e, AGENT, &["ResetPath"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        complete_crossing(e,id)?;
        state(e, id, |s| { s.pending = false; s.stale = false; s.path = None; s.corner = 1; })?;
        Ok(None)
    });
    on(vm, e, AGENT, &["SetPath"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let h = path_handle(vm, &a[1])?;
        let path = data(e)?.agent_runtime.paths.get(&h).cloned().unwrap_or_default();
        let ok = path.status != INVALID && !path.corners.is_empty();
        state(e, id, |s| {
            s.destination = path.corners.last().copied().unwrap_or(s.destination);
            s.corner = 1;
            s.crossing = None;
            s.pending = false;
            s.stale = false;
            s.path = ok.then(|| std::sync::Arc::new(path));
        })?;
        Ok(boolean(ok))
    });
    on(vm, e, AGENT, &["CopyPathTo"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let h = path_handle(vm, &a[1])?;
        let path = state(e, id, |s| s.path.as_deref().cloned())?.unwrap_or(Path { status: INVALID, ..Default::default() });
        data(e)?.agent_runtime.paths.insert(h, path);
        Ok(None)
    });
    for (names, arity) in [(&["CalculatePathInternal_Injected"][..], 2usize), (&["INTERNAL_CALL_CalculatePathInternal"][..], 3)] {
        on(vm, e, AGENT, names, arity, arity == 3, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let to = e.layouts.vec3(vm, &a[1])?;
            let h = path_handle(vm, &a[2])?;
            let from = position(e, id)?;
            let path = plan(e, id, from, to)?;
            let ok = path.status != INVALID;
            data(e)?.agent_runtime.paths.insert(h, path);
            Ok(boolean(ok))
        });
    }
    for (names, arity) in [(&["Warp_Injected"][..], 1usize), (&["INTERNAL_CALL_Warp"][..], 2)] {
        on(vm, e, AGENT, names, arity, arity == 2, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let p = e.layouts.vec3(vm, &a[1])?;
            let height = num(e, id, "m_Height", 2.0)?.max(0.1);
            let Some(p) = baked::project(e, p, height, Some(agent_type(e, id)?), areas(e, id)?)? else { return Ok(boolean(false)) };
            state(e, id, |s| { s.pending = false; s.stale = false; s.path = None; s.crossing = None; s.velocity = Vec3::ZERO; s.next_position = (!s.update_position).then_some(p); })?;
            let tr = transform(e, id)?;
            let base = num(e, id, "m_BaseOffset", 0.0)?;
            e.world()?.set_world_position(tr, p + Vec3::Y * base)?;
            Ok(boolean(true))
        });
    }
    for (names, arity) in [(&["Move_Injected"][..], 1usize), (&["INTERNAL_CALL_Move"][..], 2)] {
        on(vm, e, AGENT, names, arity, arity == 2, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let offset = e.layouts.vec3(vm, &a[1])?;
            let at = position(e, id)?;
            let height = num(e, id, "m_Height", 2.0)?.max(0.1);
            let next = baked::project(e, at + offset, height, Some(agent_type(e, id)?), areas(e, id)?)?.unwrap_or(at);
            let follow = state(e, id, |s| { if !s.update_position { s.next_position = Some(next); } s.update_position })?;
            if follow {
                let tr = transform(e, id)?;
                let base = num(e, id, "m_BaseOffset", 0.0)?;
                e.world()?.set_world_position(tr, next + Vec3::Y * base)?;
            }
            Ok(None)
        });
    }
    for (names, arity) in [(&["Raycast_Injected"][..], 2usize), (&["INTERNAL_CALL_Raycast"][..], 3)] {
        on(vm, e, AGENT, names, arity, arity == 3, move |e, vm, a| {
            // Straight surface walk: sampled along the segment at half-radius steps.
            let id = e.world()?.id(&a[0])?;
            let from = position(e, id)?;
            let to = e.layouts.vec3(vm, &a[1])?;
            let height = num(e, id, "m_Height", 2.0)?.max(0.1);
            let step = (num(e, id, "m_Radius", 0.5)? * 0.5).max(0.05);
            let n = ((to - from).length() / step).ceil().max(1.0) as usize;
            let mut last = from;
            let mut blocked = None;
            for i in 1..=n {
                let p = from.lerp(to, i as f32 / n as f32);
                match baked::project(e, p, height * 0.5, Some(agent_type(e, id)?), areas(e, id)?)? {
                    Some(q) if (q - p).with_y(0.0).length() < step => last = q,
                    _ => { blocked = Some(last); break; }
                }
            }
            let hit = blocked.unwrap_or(to);
            let point = e.layouts.new_vec3(vm, hit)?;
            put_fields(vm, &a[2], &[
                ("m_Position", point),
                ("m_Distance", Value::F32(from.distance(hit))),
                ("m_Hit", Value::I32(i32::from(blocked.is_some()))),
            ])?;
            Ok(boolean(blocked.is_some()))
        });
    }
    // NavMesh.Raycast walks the surface from the source at 0.1 m steps
    // (agent-free queries use the default 2 m agent height).
    for (names, filter) in [(["Raycast_Injected", "INTERNAL_CALL_Raycast"], false), (["RaycastFilter_Injected", "INTERNAL_CALL_RaycastFilter"], true)] {
        on(vm, e, NAV, &names, 4 + usize::from(filter), true, move |e, vm, a| {
            let (from, to) = (e.layouts.vec3(vm, &a[0])?, e.layouts.vec3(vm, &a[1])?);
            let agent = if filter { Some(a[3].as_i32()?) } else { None };
            let areas = a[3 + usize::from(filter)].as_i32()? as u32;
            let step = 0.1f32;
            let Some(start) = baked::project(e, from, 1.0, agent, areas)? else {
                put_fields(vm, &a[2], &[("m_Hit", Value::I32(1)), ("m_Distance", Value::F32(0.0))])?;
                return Ok(boolean(true));
            };
            let n = ((to - start).length() / step).ceil().max(1.0) as usize;
            let mut last = start;
            let mut blocked = None;
            for i in 1..=n {
                let p = start.lerp(to, i as f32 / n as f32);
                match baked::project(e, p, 1.0, agent, areas)? {
                    Some(q) if (q - p).with_y(0.0).length() < step => last = q,
                    _ => { blocked = Some(last); break; }
                }
            }
            let hit = blocked.unwrap_or(to);
            let point = e.layouts.new_vec3(vm, hit)?;
            put_fields(vm, &a[2], &[
                ("m_Position", point),
                ("m_Distance", Value::F32(start.distance(hit))),
                ("m_Hit", Value::I32(i32::from(blocked.is_some()))),
            ])?;
            Ok(boolean(blocked.is_some()))
        });
    }
    // The closest edge to the agent, for its type and areas.
    on(vm, e, AGENT, &["FindClosestEdge"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let at = position(e, id)?;
        let (hit, found) = baked::closest_edge_hit(e, vm, at, Some(agent_type(e, id)?), areas(e, id)?)?;
        crate::native::math::put(vm, &a[1], hit)?;
        Ok(boolean(found))
    });
    props::table(vm,e,AGENT,&[("autoTraverseOffMeshLink","m_AutoTraverseOffMeshLink",props::P::Bool(true))]);
    on(vm,e,AGENT,&["get_isOnOffMeshLink"],0,false,|e,_,a|{
        let id=e.world()?.id(&a[0])?;
        let link=state(e,id,|s|s.crossing)?;
        Ok(boolean(match link { Some(l)=>baked::link_status(e,l.handle)?.is_some(),None=>false }))
    });
    for (name, injected, next) in [
        ("GetCurrentOffMeshLinkDataInternal","GetCurrentOffMeshLinkDataInternal_Injected",false),
        ("GetNextOffMeshLinkDataInternal","GetNextOffMeshLinkDataInternal_Injected",true),
    ] {
        on(vm,e,AGENT,&[name],0,false,move |e,vm,a|{
            let id=e.world()?.id(&a[0])?;
            Ok(Some(link_info(e,vm,id,next)?))
        });
        on(vm,e,AGENT,&[injected],1,false,move |e,vm,a|{
            let id=e.world()?.id(&a[0])?;
            let value=link_info(e,vm,id,next)?;
            crate::native::math::put(vm,&a[1],value)?;
            Ok(None)
        });
    }
    on(vm,e,AGENT,&["CompleteOffMeshLink"],0,false,|e,_,a|{
        let id=e.world()?.id(&a[0])?;
        complete_crossing(e,id)?;
        Ok(None)
    });
    on(vm,e,AGENT,&["ActivateCurrentOffMeshLink"],1,false,|e,_,a|{
        let id=e.world()?.id(&a[0])?;
        if let Some(link)=state(e,id,|s|s.crossing)? {
            baked::set_link_active(e,link.handle,bool_arg(&a[1])?)?;
        }
        Ok(None)
    });
}

fn position_of(e: &Engine, id: i32) -> R<Vec3> {
    let tr = transform(e, id)?;
    Ok(e.world()?.world_position(tr)?)
}
