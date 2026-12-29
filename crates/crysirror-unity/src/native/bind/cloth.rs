// SPDX-License-Identifier: MPL-2.0
//! Cloth (class 183) over the shared `crysirror_physics::cloth` solver.
//! Particles are the SkinnedMeshRenderer mesh's vertices welded by
//! position, simulated in the renderer's local frame towards the skinned
//! pose (`BakeMesh` positions/normals) under the serialized coefficients,
//! sphere/capsule colliders, virtual particles and self-collision indices.
//! The world velocity scale keeps that share of the renderer's motion in
//! world space. Each frame after LateUpdate the simulated mesh replaces the
//! renderer's skinned draw. Scalar properties are served from the
//! serialized fields by `auto.rs`.
//!
//! Approximations: a finite collision-sphere distance is a backstop plane
//! that deep behind the skinned vertex along its normal; acceleration
//! scaling, continuous collision and collision mass scaling are not
//! modelled; virtual particles are used only when set by scripts.
mod interactive;
use super::{on, props};
use crate::managed::{self, Fields};
use crate::native::{Engine, R, Shared, gfx::MeshData, host, math::{bool_arg, f32_arg, put}, world::Kind};
use crysirror_dotnet::clr::{Runtime, Value};
use crysirror_physics::cloth::{Cloth, ClothCollider, ClothParams, ClothSphere, Coefficient};
use glam::{Mat4, Vec3};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub(crate) const CLASS_CLOTH: i32 = 183;
const C: &str = "UnityEngine.Cloth";

struct State {
    interactive: Option<interactive::Interaction>,
    renderer: i32,
    mesh: i32,
    sim: Cloth,
    /// Mesh vertex → particle, and each particle's first vertex.
    map: Vec<u32>,
    firsts: Vec<u32>,
    base: MeshData,
    render: Option<Arc<MeshData>>,
    revision: u64,
    last_world: Option<Mat4>,
    coefficients: Vec<Coefficient>,
    /// (start time, duration, enabling).
    fading: Option<(f64, f32, bool)>,
    virtual_indices: Vec<u32>,
    virtual_weights: Vec<Vec3>,
}

type Key = (usize, i32);

static STATES: Mutex<Option<HashMap<Key, State>>> = Mutex::new(None);

fn key(e: &Engine, id: i32) -> Key {
    (std::ptr::from_ref(e) as usize, id)
}

fn with_states<T>(f: impl FnOnce(&mut HashMap<Key, State>) -> T) -> R<T> {
    let mut g = STATES.lock().map_err(|_| host("Cloth lock"))?;
    Ok(f(g.get_or_insert_with(HashMap::new)))
}

fn num(f: &Fields, k: &str, d: f32) -> f32 {
    props::num(props::field(f, k)).map_or(d, |v| v as f32)
}

fn vec3(f: &Fields, k: &str) -> Vec3 {
    props::floats(props::field(f, k), 3).map_or(Vec3::ZERO, |v| Vec3::new(v[0], v[1], v[2]))
}

fn coefficients(f: &Fields, n: usize) -> Option<Vec<Coefficient>> {
    let list = f.array("m_Coefficients")?;
    (list.len() == n).then(|| {
        list.iter()
            .map(|c| match c {
                managed::Value::Struct(s) => Coefficient { max_distance: s.float("maxDistance").unwrap_or(f64::from(f32::MAX)) as f32, collision_sphere_distance: s.float("collisionSphereDistance").unwrap_or(f64::from(f32::MAX)) as f32 },
                _ => Coefficient::default(),
            })
            .collect()
    })
}

fn uints(f: &Fields, k: &str) -> Vec<u32> {
    f.array(k).unwrap_or_default().iter().filter_map(|v| props::num(Some(v)).map(|n| n as u32)).collect()
}

/// Weld mesh vertices by exact position: (particles, vertex map, firsts).
fn weld(positions: &[Vec3]) -> (Vec<Vec3>, Vec<u32>, Vec<u32>) {
    let mut seen: HashMap<[u32; 3], u32> = HashMap::new();
    let (mut particles, mut map, mut firsts) = (Vec::new(), Vec::with_capacity(positions.len()), Vec::new());
    for (i, p) in positions.iter().enumerate() {
        let k = p.to_array().map(f32::to_bits);
        let id = *seen.entry(k).or_insert_with(|| {
            particles.push(*p);
            firsts.push(i as u32);
            particles.len() as u32 - 1
        });
        map.push(id);
    }
    (particles, map, firsts)
}

fn renderer_of(e: &Engine, id: i32) -> R<Option<i32>> {
    let w = e.world()?;
    let go = w.owner(id)?;
    let class = if w.obj(id)?.class == 160 {161} else {super::renderer::CLASS_SKINNED_MESH_RENDERER};
    Ok(w.go(go)?.components.iter().copied().find(|&c| w.obj(c).is_ok_and(|o| o.class == class)))
}

fn create(e: &Engine, vm: &mut Runtime, id: i32) -> R<Option<State>> {
    let Some(renderer) = renderer_of(e, id)? else { return Ok(None) };
    let Some(mesh) = super::renderer::renderer_mesh(e, vm, renderer)? else { return Ok(None) };
    let data = super::mesh::mesh(e, mesh)?;
    let (particles, map, firsts) = weld(&data.positions);
    let triangles: Vec<[u32; 3]> = data.submeshes.iter().flat_map(|s| s.indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]].map(|v| map.get(v as usize).copied().unwrap_or(0)))).collect();
    let (f, _) = props::component_fields(e, id)?;
    let interactive = (e.world()?.obj(id)?.class == 160).then(|| interactive::Interaction::new(&particles, &triangles));
    let coefficients = match coefficients(&f, particles.len()) {
        None if interactive.is_some() => vec![Coefficient::default(); particles.len()],
        Some(c) => c,
        None => {
            e.warn(format!("Cloth {id}: {} coefficients for {} welded vertices; all vertices are pinned", f.array("m_Coefficients").map_or(0, <[_]>::len), particles.len()));
            vec![Coefficient { max_distance: 0.0, ..Default::default() }; particles.len()]
        }
    };
    let mut sim = Cloth::new(&particles, &triangles, &coefficients);
    sim.self_collision = uints(&f, "m_SelfAndInterCollisionIndices");
    let mut base = (*data).clone();
    base.skin = None;
    let virtual_indices = uints(&f, "m_VirtualParticleIndices");
    let virtual_weights = f.array("m_VirtualParticleWeights").unwrap_or_default().iter().filter_map(|v| props::floats(Some(v), 3).map(|c| Vec3::new(c[0], c[1], c[2]))).collect();
    let mut state = State { interactive, renderer, mesh, sim, map, firsts, base, render: None, revision: 0, last_world: None, coefficients, fading: None, virtual_indices, virtual_weights };
    apply_virtual(&mut state);
    Ok(Some(state))
}

/// Virtual particles: groups of three particle indices and a weight index.
fn apply_virtual(s: &mut State) {
    s.sim.virtual_particles = s
        .virtual_indices
        .chunks_exact(4)
        .filter_map(|g| Some(([g[0], g[1], g[2]], *s.virtual_weights.get(g[3] as usize)?)))
        .collect();
}

/// Colliders in the renderer's local frame.
fn colliders(e: &Engine, vm: &mut Runtime, id: i32, to_local: Mat4) -> R<Vec<ClothCollider>> {
    let (f, file) = props::component_fields(e, id)?;
    let resolve = |e: &Engine, vm: &mut Runtime, v: &managed::Value| -> R<Option<i32>> {
        let managed::Value::PPtr(p) = v else { return Ok(None) };
        let o = props::resolve_pointer(e, vm, file, Some(*p))?;
        Ok(e.world()?.try_id(&o))
    };
    let sphere = |e: &Engine, c: i32| -> R<Option<ClothSphere>> {
        let w = e.world()?;
        let Ok(o) = w.obj(c) else { return Ok(None) };
        let Kind::Component(rc) = &o.kind else { return Ok(None) };
        if !rc.fields.bool("m_Enabled").unwrap_or(rc.enabled) {
            return Ok(None);
        }
        let m = to_local * w.world_matrix(w.transform_of(w.owner(c)?)?)?;
        let scale = m.to_scale_rotation_translation().0.abs().max_element();
        Ok(Some(ClothSphere { center: m.transform_point3(vec3(&rc.fields, "m_Center")), radius: num(&rc.fields, "m_Radius", 0.5) * scale }))
    };
    let mut out = Vec::new();
    for pair in f.array("m_SphereColliders").unwrap_or_default() {
        let managed::Value::Struct(p) = pair else { continue };
        let a = match p.get("first") { Some(v) => resolve(e, vm, v)?, None => None };
        let b = match p.get("second") { Some(v) => resolve(e, vm, v)?, None => None };
        match (a.map(|a| sphere(e, a)).transpose()?.flatten(), b.map(|b| sphere(e, b)).transpose()?.flatten()) {
            (Some(a), Some(b)) => out.push(ClothCollider::Capsule(a, b)),
            (Some(s), None) | (None, Some(s)) => out.push(ClothCollider::Sphere(s)),
            _ => {}
        }
    }
    for c in f.array("m_CapsuleColliders").unwrap_or_default() {
        let Some(c) = resolve(e, vm, c)? else { continue };
        let w = e.world()?;
        let Ok(o) = w.obj(c) else { continue };
        let Kind::Component(rc) = &o.kind else { continue };
        if !rc.fields.bool("m_Enabled").unwrap_or(rc.enabled) {
            continue;
        }
        let m = to_local * w.world_matrix(w.transform_of(w.owner(c)?)?)?;
        let (scale, _, _) = m.to_scale_rotation_translation();
        let dir = num(&rc.fields, "m_Direction", 1.0) as usize;
        let axis = [Vec3::X, Vec3::Y, Vec3::Z][dir.min(2)];
        let radius = num(&rc.fields, "m_Radius", 0.5);
        let half = (num(&rc.fields, "m_Height", 2.0) * 0.5 - radius).max(0.0);
        let center = vec3(&rc.fields, "m_Center");
        let r = radius * scale.abs().max_element();
        out.push(ClothCollider::Capsule(
            ClothSphere { center: m.transform_point3(center - axis * half), radius: r },
            ClothSphere { center: m.transform_point3(center + axis * half), radius: r },
        ));
    }
    Ok(out)
}

fn params(e: &Engine, vm: &mut Runtime, f: &Fields, to_local: Mat4) -> R<ClothParams> {
    let gravity = if num(f, "m_UseGravity", 1.0) != 0.0 { super::auto::physics_vec3(e, vm, "m_Gravity", Vec3::new(0.0, -9.81, 0.0))? } else { Vec3::ZERO };
    let d = ClothParams::default();
    Ok(ClothParams {
        stretching_stiffness: num(f, "m_StretchingStiffness", 1.0),
        bending_stiffness: num(f, "m_BendingStiffness", 0.0),
        damping: num(f, "m_Damping", 0.0),
        gravity: to_local.transform_vector3(gravity),
        external_acceleration: to_local.transform_vector3(vec3(f, "m_ExternalAcceleration")),
        random_acceleration: vec3(f, "m_RandomAcceleration"),
        friction: num(f, "m_Friction", 0.5),
        world_velocity_scale: num(f, "m_WorldVelocityScale", 0.5),
        solver_frequency: num(f, "m_SolverFrequency", 120.0),
        stiffness_frequency: num(f, "m_StiffnessFrequency", d.stiffness_frequency),
        use_tethers: num(f, "m_UseTethers", 1.0) != 0.0,
        sleep_threshold: num(f, "m_SleepThreshold", 0.1),
        self_collision_distance: num(f, "m_SelfCollisionDistance", 0.0),
        self_collision_stiffness: num(f, "m_SelfCollisionStiffness", 0.2),
    })
}

/// Simulate one cloth for the frame.
fn step(e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    let k = key(e, id);
    if !with_states(|s| s.contains_key(&k))? {
        let Some(state) = create(e, vm, id)? else { return Ok(()) };
        with_states(|s| s.insert(k, state))?;
    }
    let (renderer, mesh) = with_states(|s| s.get(&k).map(|st| (st.renderer, st.mesh)))?.ok_or_else(|| host("Cloth state"))?;
    let source = super::mesh::mesh(e, mesh)?;
    // Without bones or blend shapes the mesh itself is the target pose.
    let baked = if source.skin.is_some() {
        crate::native::render::static_world::bake_mesh(e, vm, renderer, (*source).clone()).map_err(|err| host(format!("Cloth {id}: {err:#}")))?
    } else {
        (*source).clone()
    };
    let world = {
        let w = e.world()?;
        w.world_matrix(w.transform_of(w.owner(renderer)?)?)?
    };
    let to_local = world.inverse();
    let (f, _) = props::component_fields(e, id)?;
    let params = params(e, vm, &f, to_local)?;
    let colliders = colliders(e, vm, id, to_local)?;
    let clock = e.clock()?;
    let revision = e.gfx()?.revision();
    let mut reactions = Vec::new();
    let transforms = interactive::matrices(e, k)?;
    with_states(|s| {
        let Some(st) = s.get_mut(&k) else { return };
        let mut targets: Vec<Vec3> = st.firsts.iter().map(|&v| baked.positions.get(v as usize).copied().unwrap_or(Vec3::ZERO)).collect();
        let normals: Vec<Vec3> = st.firsts.iter().map(|&v| baked.normals.get(v as usize).copied().unwrap_or(Vec3::ZERO)).collect();
        match st.last_world {
            None => st.sim.teleport(&targets),
            Some(prev) => st.sim.move_frame(to_local * prev, params.world_velocity_scale),
        }
        st.last_world = Some(world);
        if let Some(i) = &mut st.interactive {
            i.advance(&mut st.sim, &mut targets, &mut st.coefficients, &f, world, &transforms, clock.delta, params.solver_frequency, &mut reactions);
        }
        st.sim.step(clock.delta, &params, &targets, &normals, &st.coefficients, &colliders);
        // Fading blends between the skinned and the simulated pose.
        let mut blend = 1.0f32;
        if let Some((start, duration, enabling)) = st.fading {
            let t = if duration > 0.0 { ((clock.time - start) as f32 / duration).clamp(0.0, 1.0) } else { 1.0 };
            blend = if enabling { t } else { 1.0 - t };
            if t >= 1.0 {
                st.fading = None;
            }
        }
        let sim_normals = st.sim.normals();
        let mut out = st.base.clone();
        for (v, &p) in st.map.iter().enumerate() {
            let p = p as usize;
            if let (Some(dst), Some(&target)) = (out.positions.get_mut(v), baked.positions.get(v)) {
                *dst = target.lerp(st.sim.positions[p], blend);
            }
            if let (Some(dst), Some(&target)) = (out.normals.get_mut(v), baked.normals.get(v)) {
                *dst = target.lerp(sim_normals[p], blend).normalize_or_zero();
            }
        }
        out.recalculate_bounds();
        out.revision = revision;
        st.revision = revision;
        st.render = Some(Arc::new(out));
    })?;
    for (collider, impulse, point) in reactions {
        super::physics::body::cloth_reaction(e, vm, collider, impulse, point)?;
    }
    Ok(())
}

/// Simulate every enabled, active Cloth (after LateUpdate).
pub(crate) fn frame(e: &Engine, vm: &mut Runtime) -> R<()> {
    let cloths: Vec<(i32, bool)> = {
        let w = e.world()?;
        w.order
            .iter()
            .filter_map(|&id| {
                let o = w.objects.get(&id)?;
                let Kind::Component(c) = &o.kind else { return None };
                matches!(o.class, CLASS_CLOTH | 160 | 163).then(|| (id, c.fields.bool("m_Enabled").unwrap_or(c.enabled) && w.active_in_hierarchy(c.go)))
            })
            .collect()
    };
    let fading: Vec<i32> = with_states(|s| s.iter().filter(|((owner, _), st)| *owner == key(e, 0).0 && st.fading.is_some()).map(|((_, id), _)| *id).collect())?;
    for (id, enabled) in cloths {
        if enabled || fading.contains(&id) {
            if let Err(err) = step(e, vm, id) {
                e.warn(format!("{err}"));
                let k = key(e, id);
                with_states(|s| s.remove(&k))?;
                props::update_fields(e, id, |f| props::set_field(f, "m_Enabled", managed::Value::Bool(false)))?;
            }
        } else {
            let k = key(e, id);
            with_states(|s| {
                if let Some(st) = s.get_mut(&k) {
                    st.render = None;
                    st.last_world = None;
                }
            })?;
        }
    }
    Ok(())
}

/// The simulated mesh drawn in place of `renderer`'s skinned mesh.
pub(crate) fn render_mesh(e: &Engine, renderer: i32) -> R<Option<Arc<MeshData>>> {
    let owner = key(e, 0).0;
    with_states(|s| s.iter().find(|((o, _), st)| *o == owner && st.renderer == renderer).and_then(|(_, st)| st.render.clone()))
}

fn ensure(e: &Engine, vm: &mut Runtime, id: i32) -> R<bool> {
    let k = key(e, id);
    if with_states(|s| s.contains_key(&k))? {
        return Ok(true);
    }
    match create(e, vm, id)? {
        Some(st) => {
            with_states(|s| s.insert(k, st))?;
            Ok(true)
        }
        None => Ok(false),
    }
}

fn read<T>(e: &Engine, vm: &mut Runtime, id: i32, f: impl FnOnce(&mut State) -> T) -> R<Option<T>> {
    if !ensure(e, vm, id)? {
        return Ok(None);
    }
    let k = key(e, id);
    with_states(|s| s.get_mut(&k).map(f))
}

fn vec3_array(e: &Engine, vm: &mut Runtime, items: &[Vec3]) -> R<Value> {
    let ty = e.layouts.get(vm, "UnityEngine.Vector3")?.ty;
    let mut out = Vec::with_capacity(items.len());
    for v in items {
        out.push(e.layouts.new_vec3(vm, *v)?);
    }
    Ok(Value::Object(vm.new_array(ty, out)?))
}

fn uint_array(vm: &mut Runtime, items: &[u32]) -> R<Value> {
    let ty = vm.builtin("System.UInt32");
    Ok(Value::Object(vm.new_array(ty, items.iter().map(|&v| Value::I32(v as i32)).collect())?))
}

fn read_uints(vm: &mut Runtime, v: &Value, list: bool) -> R<Vec<u32>> {
    if v.is_null() {
        return Ok(Vec::new());
    }
    let items = if list { vm.list_values(v.as_object()?)? } else { vm.array_values(v)? };
    items.iter().map(|x| Ok(x.as_i32()? as u32)).collect()
}

fn read_vec3s(e: &Engine, vm: &mut Runtime, v: &Value, list: bool) -> R<Vec<Vec3>> {
    if v.is_null() {
        return Ok(Vec::new());
    }
    let items = if list { vm.list_values(v.as_object()?)? } else { vm.array_values(v)? };
    items.iter().map(|x| e.layouts.vec3(vm, x)).collect()
}

fn pptr_of(e: &Engine, v: &Value) -> R<managed::Value> {
    let target = e.world()?.try_id(v);
    Ok(managed::Value::PPtr(target.map_or(crate::PPtr::default(), |t| crate::PPtr { file_id: props::INSTANCE_FILE, path_id: i64::from(t) })))
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    interactive::install(vm, e);
    on(vm, e, C, &["get_vertices"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let p = read(e, vm, id, |s| s.sim.positions.clone())?.unwrap_or_default();
        Ok(Some(vec3_array(e, vm, &p)?))
    });
    on(vm, e, C, &["get_normals"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let n = read(e, vm, id, |s| s.sim.normals())?.unwrap_or_default();
        Ok(Some(vec3_array(e, vm, &n)?))
    });
    on(vm, e, C, &["get_coefficients"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let list = read(e, vm, id, |s| s.coefficients.clone())?.unwrap_or_default();
        let ty = e.layouts.get(vm, "UnityEngine.ClothSkinningCoefficient")?.ty;
        let mut out = Vec::with_capacity(list.len());
        for c in list {
            out.push(super::text::make_struct(e, vm, "UnityEngine.ClothSkinningCoefficient", &[("maxDistance", Value::F32(c.max_distance)), ("collisionSphereDistance", Value::F32(c.collision_sphere_distance))])?);
        }
        Ok(Some(Value::Object(vm.new_array(ty, out)?)))
    });
    on(vm, e, C, &["set_coefficients"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let items = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
        let mut list = Vec::with_capacity(items.len());
        for v in &items {
            let get = |n: &str| super::extras::get_field(vm, v, n).and_then(|x| f32_arg(&x));
            list.push(Coefficient { max_distance: get("maxDistance")?, collision_sphere_distance: get("collisionSphereDistance")? });
        }
        let ok = read(e, vm, id, |s| {
            if list.len() != s.firsts.len() {
                return false;
            }
            let rest: Vec<Vec3> = s.firsts.iter().map(|&v| s.base.positions.get(v as usize).copied().unwrap_or(Vec3::ZERO)).collect();
            s.sim.set_coefficients(&rest, &list);
            s.coefficients = list.clone();
            true
        })?;
        if ok == Some(false) {
            return Err(host("Cloth.coefficients: the array length must equal the vertex count"));
        }
        let serialized = list.iter().map(|c| managed::Value::Struct(Fields(vec![("maxDistance".into(), managed::Value::Float(f64::from(c.max_distance))), ("collisionSphereDistance".into(), managed::Value::Float(f64::from(c.collision_sphere_distance)))]))).collect();
        props::update_fields(e, id, |f| props::set_field(f, "m_Coefficients", managed::Value::Array(serialized)))?;
        Ok(None)
    });
    on(vm, e, C, &["get_capsuleColliders"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (f, file) = props::component_fields(e, id)?;
        let mut out = Vec::new();
        for v in f.array("m_CapsuleColliders").unwrap_or_default() {
            let managed::Value::PPtr(p) = v else { continue };
            out.push(props::resolve_pointer(e, vm, file, Some(*p))?);
        }
        let ty = e.managed_type(vm, "UnityEngine.CapsuleCollider")?;
        Ok(Some(Value::Object(vm.new_array(ty, out)?)))
    });
    on(vm, e, C, &["set_capsuleColliders"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let items = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
        let list = items.iter().map(|v| pptr_of(e, v)).collect::<R<Vec<_>>>()?;
        props::update_fields(e, id, |f| props::set_field(f, "m_CapsuleColliders", managed::Value::Array(list)))?;
        Ok(None)
    });
    on(vm, e, C, &["get_sphereColliders"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (f, file) = props::component_fields(e, id)?;
        let ty = e.layouts.get(vm, "UnityEngine.ClothSphereColliderPair")?.ty;
        let mut out = Vec::new();
        for pair in f.array("m_SphereColliders").unwrap_or_default() {
            let managed::Value::Struct(p) = pair else { continue };
            let side = |e: &Engine, vm: &mut Runtime, k: &str| -> R<Value> {
                match p.get(k) {
                    Some(managed::Value::PPtr(ptr)) => props::resolve_pointer(e, vm, file, Some(*ptr)),
                    _ => Ok(Value::Null),
                }
            };
            let (first, second) = (side(e, vm, "first")?, side(e, vm, "second")?);
            out.push(super::text::make_struct(e, vm, "UnityEngine.ClothSphereColliderPair", &[("<first>k__BackingField", first), ("<second>k__BackingField", second)])?);
        }
        Ok(Some(Value::Object(vm.new_array(ty, out)?)))
    });
    on(vm, e, C, &["set_sphereColliders"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let items = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
        let mut list = Vec::new();
        for v in &items {
            let first = super::extras::get_field(vm, v, "<first>k__BackingField")?;
            let second = super::extras::get_field(vm, v, "<second>k__BackingField")?;
            list.push(managed::Value::Struct(Fields(vec![("first".into(), pptr_of(e, &first)?), ("second".into(), pptr_of(e, &second)?)])));
        }
        props::update_fields(e, id, |f| props::set_field(f, "m_SphereColliders", managed::Value::Array(list)))?;
        Ok(None)
    });
    for (name, arity, is_static) in [("ClearTransformMotion", 0usize, false), ("INTERNAL_CALL_ClearTransformMotion", 1, true)] {
        on(vm, e, C, &[name], arity, is_static, |e, _, a| {
            let k = key(e, e.world()?.id(&a[0])?);
            // The next frame starts from the current transform: no inertia.
            with_states(|s| {
                if let Some(st) = s.get_mut(&k) {
                    st.last_world = None;
                }
            })?;
            Ok(None)
        });
    }
    on(vm, e, C, &["SetEnabledFading"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (enabling, duration) = (bool_arg(&a[1])?, f32_arg(&a[2])?);
        let now = e.clock()?.time;
        if enabling {
            props::update_fields(e, id, |f| props::set_field(f, "m_Enabled", managed::Value::Bool(true)))?;
        }
        read(e, vm, id, |s| s.fading = Some((now, duration.max(0.0), enabling)))?;
        if !enabling && duration <= 0.0 {
            props::update_fields(e, id, |f| props::set_field(f, "m_Enabled", managed::Value::Bool(false)))?;
        }
        Ok(None)
    });

    // Index and weight lists: arrays (2018+) and List-filling `…Mono` forms.
    type GetU = fn(&State) -> Vec<u32>;
    type SetU = fn(&mut State, Vec<u32>);
    let lists: [(&str, GetU, SetU); 2] = [
        ("SelfAndInterCollisionIndices", |s| s.sim.self_collision.clone(), |s, v| s.sim.self_collision = v),
        ("VirtualParticleIndices", |s| s.virtual_indices.clone(), |s, v| {
            s.virtual_indices = v;
            apply_virtual(s);
        }),
    ];
    for (name, get, set) in lists {
        on(vm, e, C, &[&format!("Get{name}")], 0, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let v = read(e, vm, id, |s| get(s))?.unwrap_or_default();
            Ok(Some(uint_array(vm, &v)?))
        });
        on(vm, e, C, &[&format!("Get{name}Mono")], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let v = read(e, vm, id, |s| get(s))?.unwrap_or_default();
            vm.list_assign(a[1].as_object()?, v.iter().map(|&x| Value::I32(x as i32)).collect())?;
            Ok(None)
        });
        for (suffix, list) in [("", false), ("Mono", true)] {
            on(vm, e, C, &[&format!("Set{name}{suffix}")], 1, false, move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let v = read_uints(vm, &a[1], list)?;
                read(e, vm, id, |s| set(s, v))?;
                Ok(None)
            });
        }
    }
    on(vm, e, C, &["GetVirtualParticleWeights"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let v = read(e, vm, id, |s| s.virtual_weights.clone())?.unwrap_or_default();
        Ok(Some(vec3_array(e, vm, &v)?))
    });
    on(vm, e, C, &["GetVirtualParticleWeightsMono"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let v = read(e, vm, id, |s| s.virtual_weights.clone())?.unwrap_or_default();
        let mut items = Vec::with_capacity(v.len());
        for w in v {
            items.push(e.layouts.new_vec3(vm, w)?);
        }
        vm.list_assign(a[1].as_object()?, items)?;
        Ok(None)
    });
    for (name, list) in [("SetVirtualParticleWeights", false), ("SetVirtualParticleWeightsMono", true)] {
        on(vm, e, C, &[name], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let v = read_vec3s(e, vm, &a[1], list)?;
            read(e, vm, id, |s| {
                s.virtual_weights = v;
                apply_virtual(s);
            })?;
            Ok(None)
        });
    }
    // Raycast against the simulated triangles (world ray).
    on(vm, e, C, &["Raycast_Injected"], 4, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let ray = crate::native::math::deref(vm, &a[1])?;
        let origin = super::extras::get_field(vm, &ray, "m_Origin")?;
        let dir = super::extras::get_field(vm, &ray, "m_Direction")?;
        let (origin, dir) = (e.layouts.vec3(vm, &origin)?, e.layouts.vec3(vm, &dir)?);
        let max = f32_arg(&a[2])?;
        let renderer = renderer_of(e, id)?;
        let world = match renderer {
            Some(r) => {
                let w = e.world()?;
                w.world_matrix(w.transform_of(w.owner(r)?)?)?
            }
            None => Mat4::IDENTITY,
        };
        let inv = world.inverse();
        let (lo, ld) = (inv.transform_point3(origin), inv.transform_vector3(dir.normalize_or_zero()));
        let hit = read(e, vm, id, |s| {
            let h = s.sim.raycast(lo, ld, f32::MAX)?;
            let tri = s.sim.triangles[h.1];
            let n = (s.sim.positions[tri[1] as usize] - s.sim.positions[tri[0] as usize]).cross(s.sim.positions[tri[2] as usize] - s.sim.positions[tri[0] as usize]);
            Some((lo + ld * h.0, n, h.1))
        })?
        .flatten();
        let hit = hit.map(|(p, n, face)| (world.transform_point3(p), world.transform_vector3(n).normalize_or_zero(), face)).filter(|(p, _, _)| p.distance(origin) <= max);
        put(vm, &a[3], Value::I32(i32::from(hit.is_some())))?;
        let point = e.layouts.new_vec3(vm, hit.map_or(Vec3::ZERO, |h| h.0))?;
        let normal = e.layouts.new_vec3(vm, hit.map_or(Vec3::ZERO, |h| h.1))?;
        let distance = Value::F32(hit.map_or(0.0, |h| h.0.distance(origin)));
        let face = Value::I32(hit.map_or(0, |h| h.2 as i32));
        let out = super::text::make_struct(e, vm, "UnityEngine.RaycastHit", &[("m_Point", point), ("m_Normal", normal), ("m_Distance", distance), ("m_FaceID", face)])?;
        put(vm, &a[4], out)?;
        Ok(None)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weld_shares_positions() {
        let p = [Vec3::ZERO, Vec3::X, Vec3::ZERO, Vec3::Y];
        let (particles, map, firsts) = weld(&p);
        assert_eq!(particles.len(), 3);
        assert_eq!(map, vec![0, 1, 0, 2]);
        assert_eq!(firsts, vec![0, 1, 3]);
    }
}
