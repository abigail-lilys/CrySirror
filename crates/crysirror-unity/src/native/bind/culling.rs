// SPDX-License-Identifier: MPL-2.0
//! CullingGroup. Each frame the bounding spheres (read from the managed
//! array the script registered, as Unity does) are tested against the target
//! camera frustum and sorted into distance bands around the reference point;
//! changes are delivered through the group's `onStateChanged` delegate.
//! A group without a target camera keeps every sphere invisible.
use super::on;
use super::physics::member;
use crate::native::{Engine, R, Shared, host, lifecycle, math::{bool_arg, f32_arg}};
use crysirror_dotnet::clr::{MethodHandle, Runtime, Value, heap::RootedObject, value::{ManagedByRef, ObjectData}};
use glam::{Mat4, Vec3, Vec4};
use std::collections::BTreeMap;
use std::sync::{atomic::{AtomicIsize, Ordering}, MutexGuard};

const CG: &str = "UnityEngine.CullingGroup";
const VISIBLE: u8 = 128;

#[derive(Default)]
struct Group {
    managed: Option<RootedObject>,
    spheres: Option<RootedObject>,
    count: usize,
    distances: Vec<f32>,
    reference: Reference,
    camera: Option<i32>,
    enabled: bool,
    states: Vec<u8>,
}

#[derive(Default, Clone, Copy)]
enum Reference {
    #[default]
    Origin,
    Point(Vec3),
    Transform(i32),
}

// Managed roots are meaningful only in the CLR that created them.
#[derive(Default)]
pub(crate) struct Groups(BTreeMap<isize, Group>);
static NEXT: AtomicIsize = AtomicIsize::new(0x4347_0000);
fn groups(e: &Engine) -> R<MutexGuard<'_, Groups>> {
    e.culling.lock().map_err(|_| host("CullingGroup lock"))
}

fn classify(planes: Option<&[Vec4; 6]>, origin: Vec3, distances: &[f32], centre: Vec3, radius: f32) -> u8 {
    let nearest = (centre.distance(origin) - radius).max(0.0);
    let band = distances.iter().position(|&b| nearest < b).unwrap_or(distances.len());
    let visible = (distances.is_empty() || band < distances.len())
        && planes.is_some_and(|pl| pl.iter().all(|q| q.truncate().dot(centre) + q.w >= -radius));
    band.min(127) as u8 | if visible { VISIBLE } else { 0 }
}

fn ptr(vm: &mut Runtime, this: &Value) -> R<isize> {
    match vm.get_field(this.as_object()?, "m_Ptr")? {
        Value::NativeInt(p) if p != 0 => Ok(p),
        _ => Err(host("CullingGroup has been disposed")),
    }
}

pub(super) fn frustum_planes(m: Mat4) -> [Vec4; 6] {
    let r = [m.row(0), m.row(1), m.row(2), m.row(3)];
    [r[3] + r[0], r[3] - r[0], r[3] + r[1], r[3] - r[1], r[3] + r[2], r[3] - r[2]].map(|p| p / p.truncate().length().max(1e-12))
}

/// Recompute every enabled group and raise state-change events.
pub(crate) fn frame(e: &Engine, vm: &mut Runtime) -> R<()> {
    let handles: Vec<isize> = groups(e)?.0.iter().filter(|(_, g)| g.enabled && g.spheres.is_some()).map(|(&p, _)| p).collect();
    for p in handles {
        let (spheres, count, distances, reference, camera, managed) = {
            let g = groups(e)?;
            let Some(g) = g.0.get(&p) else { continue };
            (g.spheres.as_ref().map(|r| r.object()), g.count, g.distances.clone(), g.reference, g.camera, g.managed.as_ref().map(|r| r.object()))
        };
        let Some(spheres) = spheres else { continue };
        #[cfg(feature = "il2cpp-guest")]
        crate::player_il2cpp::refresh_culling(e, vm, spheres, managed, count)?;
        let ObjectData::Array { elements, .. } = vm.heap.get(spheres)? else {
            return Err(host("CullingGroup spheres are not an array"));
        };
        let items = elements.iter().take(count).collect::<Vec<_>>();
        let planes = match camera {
            Some(c) if e.world()?.obj(c).is_ok() => {
                let v = super::camera::view(e, c)?;
                Some(frustum_planes(v.projection * v.world_to_camera))
            }
            _ => None,
        };
        let origin = match reference {
            Reference::Origin => Vec3::ZERO,
            Reference::Point(p) => p,
            Reference::Transform(t) => e.world()?.world_position(t).unwrap_or(Vec3::ZERO),
        };
        let mut states = Vec::with_capacity(count.min(items.len()));
        for v in items.iter().take(count) {
            let centre = e.layouts.vec3(vm, &member(vm, v, "position")?)?;
            let radius = f32_arg(&member(vm, v, "radius")?)?;
            states.push(classify(planes.as_ref(), origin, &distances, centre, radius));
        }
        let changes: Vec<(usize, u8, u8)> = {
            let mut g = groups(e)?;
            let Some(g) = g.0.get_mut(&p) else { continue };
            let old = std::mem::replace(&mut g.states, states.clone());
            states.iter().enumerate().filter_map(|(i, &s)| {
                let prev = old.get(i).copied().unwrap_or(0);
                (prev != s).then_some((i, prev, s))
            }).collect()
        };
        let Some(managed) = managed else { continue };
        if changes.is_empty() {
            continue;
        }
        let callback = vm.get_field(managed, "m_OnStateChanged")?;
        if callback.is_null() {
            continue;
        }
        let ty = vm.runtime_type(&callback)?;
        let invoke = {
            let asm = vm.assembly(ty.assembly)?;
            asm.type_def(ty.token)?.methods.iter().copied().find(|&t| asm.method(t).is_ok_and(|m| m.name == "Invoke"))
        };
        let Some(invoke) = invoke else { continue };
        for (index, prev, this) in changes {
            let ev = event(e, vm, index, prev, this)?;
            lifecycle::guarded(e, vm, "CullingGroup.onStateChanged", |vm| vm.invoke(MethodHandle::new(ty.assembly, invoke), &[callback.clone(), ev]))?;
        }
    }
    Ok(())
}

fn event(e: &Engine, vm: &mut Runtime, index: usize, prev: u8, this: u8) -> R<Value> {
    let layout = e.layouts.get(vm, "UnityEngine.CullingGroupEvent")?;
    let Value::Struct(mut s) = vm.default_value(&layout.ty)? else { return Err(host("CullingGroupEvent layout")) };
    for f in &layout.fields {
        let name = vm.assembly(f.assembly)?.field(f.token)?.name.clone();
        let v = match name.as_str() {
            "m_Index" => Value::I32(index as i32),
            "m_PrevState" => Value::I32(i32::from(prev)),
            "m_ThisState" => Value::I32(i32::from(this)),
            _ => continue,
        };
        s.fields.insert(f.clone(), v);
    }
    Ok(Value::Struct(s))
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, CG, &["Init"], 1, true, |e, vm, a| {
        let p = NEXT.fetch_add(16, Ordering::Relaxed);
        let managed = if a[0].is_null() { None } else { Some(vm.root(a[0].as_object()?)?) };
        groups(e)?.0.insert(p, Group { managed, enabled: true, ..Default::default() });
        Ok(Some(Value::NativeInt(p)))
    });
    // 2017.4: `Init()` sets `m_Ptr` on the group itself; `Dispose` frees it.
    on(vm, e, CG, &["Init"], 0, false, |e, vm, a| {
        let p = NEXT.fetch_add(16, Ordering::Relaxed);
        let this = a[0].as_object()?;
        groups(e)?.0.insert(p, Group { managed: Some(vm.root(this)?), enabled: true, ..Default::default() });
        vm.set_field(this, "m_Ptr", Value::NativeInt(p))?;
        Ok(None)
    });
    on(vm, e, CG, &["Dispose"], 0, false, |e, vm, a| {
        if let Ok(p) = ptr(vm, &a[0]) {
            groups(e)?.0.remove(&p);
        }
        vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(0))?;
        Ok(None)
    });
    on(vm, e, CG, &["DisposeInternal"], 0, false, |e, vm, a| {
        if let Ok(p) = ptr(vm, &a[0]) {
            groups(e)?.0.remove(&p);
        }
        Ok(None)
    });
    on(vm, e, CG, &["FinalizerFailure"], 0, false, |e, _, _| {
        e.warn("A CullingGroup was not disposed before its finalizer ran");
        Ok(None)
    });
    fn with<T>(e: &Engine, vm: &mut Runtime, this: &Value, f: impl FnOnce(&mut Group) -> T) -> R<T> {
        let p = ptr(vm, this)?;
        let mut g = groups(e)?;
        Ok(f(g.0.get_mut(&p).ok_or_else(|| host("CullingGroup handle"))?))
    }
    on(vm, e, CG, &["SetBoundingSpheres"], 1, false, |e, vm, a| {
        let root = if a[1].is_null() { None } else { Some(vm.root(a[1].as_object()?)?) };
        let len = if let Some(r) = &root {
            let ObjectData::Array { elements, .. } = vm.heap.get(r.object())? else {return Err(host("CullingGroup spheres"))};
            elements.len()
        } else { 0 };
        with(e, vm, &a[0], |g| { g.spheres = root; g.count = len; g.states.clear(); })?;
        Ok(None)
    });
    on(vm, e, CG, &["SetBoundingSphereCount"], 1, false, |e, vm, a| {
        let n = a[1].as_i32()?.max(0) as usize;
        with(e, vm, &a[0], |g| { g.count = n; g.states.truncate(n); })?;
        Ok(None)
    });
    on(vm, e, CG, &["EraseSwapBack"], 1, false, |e, vm, a| {
        let i = a[1].as_i32()?.max(0) as usize;
        with(e, vm, &a[0], |g| {
            if i < g.states.len() {
                g.states.swap_remove(i);
            }
            if i < g.count {
                g.count -= 1;
            }
        })?;
        Ok(None)
    });
    on(vm, e, CG, &["SetBoundingDistances"], 1, false, |e, vm, a| {
        let d: Vec<f32> = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])?.iter().map(|v| f32_arg(v).unwrap_or(0.0)).collect() };
        with(e, vm, &a[0], |g| g.distances = d)?;
        Ok(None)
    });
    on(vm, e, CG, &["SetDistanceReferencePoint_InternalTransform"], 1, false, |e, vm, a| {
        let t = e.world()?.try_id(&a[1]);
        with(e, vm, &a[0], |g| g.reference = t.map_or(Reference::Origin, Reference::Transform))?;
        Ok(None)
    });
    on(vm, e, CG, &["SetDistanceReferencePoint"], 1, false, |e, vm, a| {
        let t = e.world()?.try_id(&a[1]);
        with(e, vm, &a[0], |g| g.reference = t.map_or(Reference::Origin, Reference::Transform))?;
        Ok(None)
    });
    on(vm, e, CG, &["INTERNAL_CALL_SetDistanceReferencePoint"], 2, true, |e, vm, a| {
        let p = e.layouts.vec3(vm, &a[1])?;
        with(e, vm, &a[0], |g| g.reference = Reference::Point(p))?;
        Ok(None)
    });
    on(vm, e, CG, &["SetDistanceReferencePoint_InternalVector3_Injected"], 1, false, |e, vm, a| {
        let p = e.layouts.vec3(vm, &a[1])?;
        with(e, vm, &a[0], |g| g.reference = Reference::Point(p))?;
        Ok(None)
    });
    on(vm, e, CG, &["set_targetCamera"], 1, false, |e, vm, a| {
        let c = e.world()?.try_id(&a[1]);
        with(e, vm, &a[0], |g| g.camera = c)?;
        Ok(None)
    });
    on(vm, e, CG, &["get_targetCamera"], 0, false, |e, vm, a| {
        let c = with(e, vm, &a[0], |g| g.camera)?;
        Ok(Some(e.world()?.wrapper_opt(c)))
    });
    on(vm, e, CG, &["get_enabled"], 0, false, |e, vm, a| Ok(Some(Value::I32(i32::from(with(e, vm, &a[0], |g| g.enabled)?)))));
    on(vm, e, CG, &["set_enabled"], 1, false, |e, vm, a| {
        let v = bool_arg(&a[1])?;
        with(e, vm, &a[0], |g| g.enabled = v)?;
        Ok(None)
    });
    on(vm, e, CG, &["IsVisible"], 1, false, |e, vm, a| {
        let i = a[1].as_i32()?.max(0) as usize;
        Ok(Some(Value::I32(i32::from(with(e, vm, &a[0], |g| g.states.get(i).is_some_and(|s| s & VISIBLE != 0))?))))
    });
    on(vm, e, CG, &["GetDistance"], 1, false, |e, vm, a| {
        let i = a[1].as_i32()?.max(0) as usize;
        Ok(Some(Value::I32(with(e, vm, &a[0], |g| g.states.get(i).map_or(0, |s| i32::from(s & !VISIBLE)))?)))
    });
    // CullingQueryOptions: Normal, IgnoreVisibility, IgnoreDistance.
    on(vm, e, CG, &["QueryIndices"], 5, false, |e, vm, a| {
        let visible = bool_arg(&a[1])?;
        let band = a[2].as_i32()?;
        let options = a[3].as_i32()?;
        let first = a[5].as_i32()?.max(0) as usize;
        let states = with(e, vm, &a[0], |g| g.states.clone())?;
        if a[4].is_null() {
            return Err(host("CullingGroup.QueryIndices result array is null"));
        }
        let array = a[4].as_object()?;
        let cap = match vm.heap.get(array)? { ObjectData::Array { elements, .. } => elements.len(), _ => 0 };
        let mut n = 0;
        for (i, &s) in states.iter().enumerate().skip(first) {
            if n >= cap {
                break;
            }
            let vis_ok = options == 1 || ((s & VISIBLE != 0) == visible);
            let dist_ok = options == 2 || i32::from(s & !VISIBLE) == band;
            if vis_ok && dist_ok {
                vm.write_byref(&ManagedByRef::ArrayElement { array, index: n }, Value::I32(i as i32))?;
                n += 1;
            }
        }
        Ok(Some(Value::I32(n as i32)))
    });
}

#[cfg(test)]
mod tests;
