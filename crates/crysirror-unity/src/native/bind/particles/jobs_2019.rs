// SPDX-License-Identifier: MPL-2.0
//! 2019.4 IJobParticleSystem: a system hands managed jobs its live
//! particles as structure-of-arrays guest buffers (NativeParticleData).
//!
//! `GetManagedJobData` names a per-system NativeListData {system, length,
//! capacity}; the producer passes it to `CopyManagedJobData`, which takes a
//! snapshot of the live particles into fresh buffers. Jobs run when
//! scheduled (one logical worker), and every managed `Schedule` variant then
//! calls `SetManagedJobHandle`, where the buffers are written back as the
//! system's particles, as `SetParticles` does. Buffers use the units of
//! `ParticleSystem.Particle`: rotations in radians, `aliveTimePercent` in
//! 0..100 of the start lifetime. Custom data streams are zero.
use super::{PS, from_unity, live, on, particle_layout, playback, to_unity};
use crate::native::{Engine, R, Shared, host, math::put};
use crysirror_dotnet::clr::{Runtime, Value};
use std::collections::HashMap;

/// Float lanes per particle in the snapshot, in NativeParticleData order:
/// position, velocity, rotation, rotational speed, size (3 each).
const VEC_LANES: usize = 15;

#[derive(Default)]
pub(super) struct Jobs {
    /// NativeListData storage by system.
    lists: HashMap<i32, usize>,
    /// Outstanding snapshot by system: base address and particle count.
    snapshots: HashMap<i32, (usize, usize)>,
    handles: HashMap<i32, Value>,
}

fn system(e: &Engine, ptr: isize) -> R<i32> {
    let id = i32::try_from(ptr).map_err(|_| host("unknown particle system job data"))?;
    let w = e.world()?;
    if w.objects.get(&id).is_none_or(|o| o.class != 198) {
        return Err(host("unknown particle system job data"));
    }
    Ok(id)
}

fn read_f32(bytes: &[u8], i: usize) -> f32 {
    f32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap())
}

/// Write the outstanding snapshot of `id` back as its particles.
fn commit(e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    let Some((base, n)) = e.particles()?.jobs.snapshots.remove(&id) else { return Ok(()) };
    let lanes = vm.read_native(base, n * (VEC_LANES + 4) * 4 + n * 4)?;
    vm.release_domain_storage(base)?;
    let layout = particle_layout(e, vm)?;
    let template = live(e, id)?;
    let mut list = Vec::with_capacity(n);
    for i in 0..n.min(template.len()) {
        let v3 = |k: usize| glam::Vec3::new(read_f32(&lanes, (k * 3) * n + i), read_f32(&lanes, (k * 3 + 1) * n + i), read_f32(&lanes, (k * 3 + 2) * n + i));
        let colors = n * VEC_LANES * 4;
        let color = &lanes[colors + i * 4..colors + i * 4 + 4];
        let alive = read_f32(&lanes[colors + n * 4..], i);
        let inverse = read_f32(&lanes[colors + n * 8..], i);
        let start = if inverse > 0. { 1. / inverse } else { 0. };
        let Value::Struct(mut s) = to_unity(e, vm, &layout, id, &template[i])? else { return Err(host("particle layout")) };
        for field in &layout.fields {
            let name = vm.assembly(field.assembly)?.field(field.token)?.name.clone();
            let value = match name.as_str() {
                "m_Position" => e.layouts.new_vec3(vm, v3(0))?,
                "m_Velocity" => e.layouts.new_vec3(vm, v3(1))?,
                "m_Rotation" => e.layouts.new_vec3(vm, v3(2))?,
                "m_AngularVelocity" => e.layouts.new_vec3(vm, v3(3))?,
                "m_StartSize" => e.layouts.new_vec3(vm, v3(4))?,
                "m_StartColor" => e.layouts.make(vm, "UnityEngine.Color32", &color.iter().map(|&c| f32::from(c)).collect::<Vec<_>>())?,
                "m_StartLifetime" => Value::F32(start),
                "m_Lifetime" => Value::F32(start * (1. - alive / 100.)),
                _ => continue,
            };
            s.fields.insert(field.clone(), value);
        }
        if let Some(p) = from_unity(e, vm, id, &Value::Struct(s), list.len() as u64)? {
            list.push(p);
        }
    }
    let restarts = playback(e, id)?.restarts;
    let mut s = e.particles()?;
    s.explicit_revision += 1;
    let revision = s.explicit_revision;
    s.explicit.insert(id, (restarts, revision, list));
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2019, 1) {
        return;
    }
    on(vm, e, PS, &["GetManagedJobData"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let count = live(e, id)?.len() as i32;
        let existing = e.particles()?.jobs.lists.get(&id).copied();
        let list = match existing {
            Some(p) => p,
            None => {
                let p = vm.allocate_domain_storage(16, 8)?;
                e.particles()?.jobs.lists.insert(id, p);
                p
            }
        };
        let mut bytes = (id as i64).to_le_bytes().to_vec();
        bytes.extend(count.to_le_bytes());
        bytes.extend(count.to_le_bytes());
        vm.write_native(list, &bytes)?;
        Ok(Some(Value::NativeInt(list as isize)))
    });
    on(vm, e, PS, &["GetManagedJobHandle_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let handle = match e.particles()?.jobs.handles.get(&id).cloned() {
            Some(h) => h,
            None => {
                let ty = e.managed_type(vm, "Unity.Jobs.JobHandle")?;
                vm.default_value(&ty)?
            }
        };
        put(vm, &a[1], handle)?;
        Ok(None)
    });
    on(vm, e, PS, &["SetManagedJobHandle_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        crate::native::bind::jobs::complete_all(e, vm)?;
        commit(e, vm, id)?;
        let handle = crate::native::math::deref(vm, &a[1])?;
        e.particles()?.jobs.handles.insert(id, handle);
        Ok(None)
    });
    // The single-job producer reads the list through CopyManagedJobData.
    on(vm, e, PS, &["ScheduleManagedJob_Injected"], 3, true, |e, vm, a| {
        let params = crate::native::math::deref(vm, &a[0])?;
        let data = super::super::physics::member(vm, &params, "JobDataPtr")?.as_native_int()?;
        let reflection = super::super::physics::member(vm, &params, "ReflectionData")?.as_native_int()?;
        crate::native::bind::jobs::complete_all(e, vm)?;
        crate::native::bind::jobs::run_producer(e, vm, reflection, data as usize, a[1].as_native_int()?, 0)?;
        let ty = e.managed_type(vm, "Unity.Jobs.JobHandle")?;
        let done = vm.default_value(&ty)?;
        put(vm, &a[2], done)?;
        Ok(None)
    });
    on(vm, e, PS, &["CopyManagedJobData"], 2, true, |e, vm, a| {
        let id = system(e, a[0].as_native_int()?)?;
        commit(e, vm, id)?;
        let layout = particle_layout(e, vm)?;
        let particles = live(e, id)?;
        let n = particles.len();
        let size = (n * (VEC_LANES + 4) * 4 + n * 4).max(4);
        let base = vm.allocate_domain_storage(size, 16)?;
        let mut floats = vec![0f32; n * VEC_LANES];
        let mut colors = vec![0u8; n * 4];
        let (mut alive, mut inverse, mut seeds) = (vec![0f32; n], vec![0f32; n], vec![0u32; n]);
        for (i, p) in particles.iter().enumerate() {
            let v = to_unity(e, vm, &layout, id, p)?;
            let m = |vm: &Runtime, name: &str| super::super::physics::member(vm, &v, name);
            for (k, name) in ["m_Position", "m_Velocity", "m_Rotation", "m_AngularVelocity", "m_StartSize"].into_iter().enumerate() {
                let value = m(vm, name).ok();
                let lane = match value { Some(v) => e.layouts.vec3(vm, &v)?, None => glam::Vec3::ZERO };
                for (c, x) in lane.to_array().into_iter().enumerate() {
                    floats[(k * 3 + c) * n + i] = x;
                }
            }
            let color = m(vm, "m_StartColor")?;
            for (c, x) in e.layouts.read(vm, "UnityEngine.Color32", &color)?.into_iter().enumerate().take(4) {
                colors[i * 4 + c] = x as u8;
            }
            let (start, remaining) = (crate::native::math::f32_arg(&m(vm, "m_StartLifetime")?)?, crate::native::math::f32_arg(&m(vm, "m_Lifetime")?)?);
            alive[i] = if start > 0. { (1. - remaining / start) * 100. } else { 0. };
            inverse[i] = if start > 0. { 1. / start } else { 0. };
            seeds[i] = m(vm, "m_RandomSeed")?.as_i32()? as u32;
        }
        let mut bytes = floats.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<_>>();
        bytes.extend(&colors);
        bytes.extend(alive.iter().flat_map(|f| f.to_le_bytes()));
        bytes.extend(inverse.iter().flat_map(|f| f.to_le_bytes()));
        bytes.extend(seeds.iter().flat_map(|s| s.to_le_bytes()));
        bytes.resize(size, 0);
        vm.write_native(base, &bytes)?;
        e.particles()?.jobs.snapshots.insert(id, (base, n));
        // NativeParticleData: count, five Array3 pointer triples, four
        // stream pointers, two Array4 custom streams (null).
        let lane = |k: usize| (base + k * n * 4) as u64;
        let colors_at = base + n * VEC_LANES * 4;
        let mut out = Vec::with_capacity(8 + 8 * 27);
        out.extend(i64::from(n as i32).to_le_bytes());
        for k in 0..VEC_LANES {
            out.extend(lane(k).to_le_bytes());
        }
        for p in [colors_at, colors_at + n * 4, colors_at + n * 8, colors_at + n * 12] {
            out.extend((p as u64).to_le_bytes());
        }
        out.extend([0u8; 64]);
        let ty = e.managed_type(vm, "UnityEngine.ParticleSystemJobs.NativeParticleData")?;
        let value = vm.native_value_from_image(&ty, &out)?;
        put(vm, &a[1], value)?;
        Ok(None)
    });
}
