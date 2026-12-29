// SPDX-License-Identifier: MPL-2.0
//! Remaining ParticleSystem natives: external-force influence lists,
//! texture-sheet sprites, single-particle emission, trigger/collision
//! queries, renderer meshes and vertex streams, and mesh baking.
//!
//! Collision events use the scene solver. Trigger volumes remain unsupported. Baked
//! meshes use live quads or the retained samples for per-particle trails.
use super::{PS, from_unity, live, on, owner, playback, props, published_frame};
use crate::managed::{self, Fields};
use crate::native::{Engine, R, Shared, host, math::boolean};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Vec2, Vec3, Vec4};

const PSR: &str = "UnityEngine.ParticleSystemRenderer";
const EXT: &str = "UnityEngine.ParticleSystem+ExternalForcesModule";
const UV: &str = "UnityEngine.ParticleSystem+TextureSheetAnimationModule";
const EXTENSIONS: &str = "UnityEngine.ParticleSystemExtensionsImpl";
const MESH_SLOTS: [&str; 4] = ["m_Mesh", "m_Mesh1", "m_Mesh2", "m_Mesh3"];

fn pptr(e: &Engine, v: &Value) -> R<managed::Value> {
    let target = e.world()?.try_id(v);
    Ok(managed::Value::PPtr(target.map_or(crate::PPtr::default(), |t| crate::PPtr { file_id: props::INSTANCE_FILE, path_id: i64::from(t) })))
}

fn object_list(e: &Engine, id: i32, path: &str) -> R<Vec<managed::Value>> {
    let (f, _) = props::component_fields(e, id)?;
    Ok(match props::field(&f, path) {
        Some(managed::Value::Array(v)) => v.clone(),
        _ => Vec::new(),
    })
}

fn target_id(e: &Engine, vm: &mut Runtime, id: i32, item: &managed::Value) -> R<Option<i32>> {
    let managed::Value::PPtr(p) = item else { return Ok(None) };
    let file = props::component_fields(e, id)?.1;
    let v = props::resolve_pointer(e, vm, file, Some(*p))?;
    Ok(e.world()?.try_id(&v))
}

/// Live particles in the Unity simulation space.
fn unity_particles(e: &Engine, id: i32) -> R<Vec<(Vec3, f32, f32, Vec4)>> {
    let frame = published_frame(e, id)?;
    Ok(live(e, id)?
        .into_iter()
        .map(|p| {
            let pos = frame.as_ref().map_or(Vec3::from(crate::gltf::mirror_point(p.position)), |f| super::unity_point(f, Vec3::from(p.position), true));
            (pos, p.size[0], p.rotation, Vec4::from(p.color))
        })
        .collect())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    // ---- External forces: the influence list and filter ----
    const LIST: &str = "ExternalForcesModule.influenceList";
    on(vm, e, EXT, &["AddInfluence_Injected"], 2, true, |e, vm, a| {
        let Some(id) = owner(e, vm, &a[0], true)? else { return Ok(None) };
        let mut list = object_list(e, id, LIST)?;
        let item = pptr(e, &a[1])?;
        if !list.contains(&item) {
            list.push(item);
        }
        props::update_fields(e, id, |f| props::set_field(f, LIST, managed::Value::Array(list)))?;
        Ok(None)
    });
    on(vm, e, EXT, &["RemoveInfluence_Injected"], 2, true, |e, vm, a| {
        let Some(id) = owner(e, vm, &a[0], true)? else { return Ok(None) };
        let item = pptr(e, &a[1])?;
        let mut list = object_list(e, id, LIST)?;
        list.retain(|x| *x != item);
        props::update_fields(e, id, |f| props::set_field(f, LIST, managed::Value::Array(list)))?;
        Ok(None)
    });
    on(vm, e, EXT, &["RemoveInfluenceAtIndex_Injected"], 2, true, |e, vm, a| {
        let Some(id) = owner(e, vm, &a[0], true)? else { return Ok(None) };
        let i = a[1].as_i32()?;
        let mut list = object_list(e, id, LIST)?;
        let i = usize::try_from(i).ok().filter(|&i| i < list.len()).ok_or_else(|| host("ExternalForcesModule influence index out of range"))?;
        list.remove(i);
        props::update_fields(e, id, |f| props::set_field(f, LIST, managed::Value::Array(list)))?;
        Ok(None)
    });
    on(vm, e, EXT, &["RemoveAllInfluences_Injected"], 1, true, |e, vm, a| {
        let Some(id) = owner(e, vm, &a[0], true)? else { return Ok(None) };
        props::update_fields(e, id, |f| props::set_field(f, LIST, managed::Value::Array(Vec::new())))?;
        Ok(None)
    });
    // Filter: 0 layer mask, 1 list, 2 both.
    on(vm, e, EXT, &["IsAffectedBy_Injected"], 2, true, |e, vm, a| {
        let Some(id) = owner(e, vm, &a[0], true)? else { return Ok(boolean(false)) };
        let Some(field) = e.world()?.try_id(&a[1]) else { return Ok(boolean(false)) };
        let (f, _) = props::component_fields(e, id)?;
        let filter = props::num(props::field(&f, "ExternalForcesModule.influenceFilter")).unwrap_or(0.0) as i32;
        let mask = match props::field(&f, "ExternalForcesModule.influenceMask") {
            Some(managed::Value::Struct(s)) => s.int("m_Bits").unwrap_or(-1),
            other => props::num(other).map_or(-1, |v| v as i64),
        } as u32;
        let layer = { let w = e.world()?; w.go(w.owner(field)?)?.layer };
        let by_mask = (0..32).contains(&layer) && mask & (1 << layer) != 0;
        let mut by_list = false;
        for item in object_list(e, id, LIST)? {
            if target_id(e, vm, id, &item)? == Some(field) {
                by_list = true;
            }
        }
        Ok(boolean(match filter {
            1 => by_list,
            2 => by_mask || by_list,
            _ => by_mask,
        }))
    });

    // ---- Texture sheet sprites ----
    const SPRITES: &str = "UVModule.sprites";
    let add = |e: &Engine, id: i32, sprite: &Value| -> R<()> {
        let mut list = object_list(e, id, SPRITES)?;
        list.push(managed::Value::Struct(Fields(vec![("sprite".into(), pptr(e, sprite)?)])));
        props::update_fields(e, id, |f| props::set_field(f, SPRITES, managed::Value::Array(list)))
    };
    let remove = |e: &Engine, id: i32, index: i32| -> R<()> {
        let mut list = object_list(e, id, SPRITES)?;
        let i = usize::try_from(index).ok().filter(|&i| i < list.len()).ok_or_else(|| host("TextureSheetAnimationModule sprite index out of range"))?;
        list.remove(i);
        props::update_fields(e, id, |f| props::set_field(f, SPRITES, managed::Value::Array(list)))
    };
    on(vm, e, UV, &["AddSprite"], 2, true, move |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        add(e, id, &a[1]).map(|_| None)
    });
    on(vm, e, UV, &["AddSprite_Injected"], 2, true, move |e, vm, a| {
        let Some(id) = owner(e, vm, &a[0], true)? else { return Ok(None) };
        add(e, id, &a[1]).map(|_| None)
    });
    on(vm, e, UV, &["RemoveSprite"], 2, true, move |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        remove(e, id, a[1].as_i32()?).map(|_| None)
    });
    on(vm, e, UV, &["RemoveSprite_Injected"], 2, true, move |e, vm, a| {
        let Some(id) = owner(e, vm, &a[0], true)? else { return Ok(None) };
        remove(e, id, a[1].as_i32()?).map(|_| None)
    });

    // ---- One particle with explicit values (Emit(Particle)) ----
    on(vm, e, PS, &["EmitOld_Internal"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let item = crate::native::math::deref(vm, &a[1])?;
        let mut list = live(e, id)?;
        if let Some(p) = from_unity(e, vm, id, &item, list.len() as u64)? {
            list.push(p);
        }
        let restarts = playback(e, id)?.restarts;
        let time = super::elapsed(e,id)?;
        let mut s = e.particles()?;
        s.explicit_time.insert(id,time);
        s.explicit_revision += 1;
        let revision = s.explicit_revision;
        s.explicit.insert(id, (restarts, revision, list));
        Ok(None)
    });

    // ---- Trigger volumes ----
    on(vm, e, EXTENSIONS, &["GetSafeTriggerParticlesSize"], 2, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, EXTENSIONS, &["GetTriggerParticles"], 3, true, |_, vm, a| {
        if let Value::Object(list) = &a[2] {
            vm.list_assign(*list, Vec::new())?;
        }
        Ok(Some(Value::I32(0)))
    });
    on(vm, e, EXTENSIONS, &["SetTriggerParticles"], 5, true, |_, _, _| Ok(None));

    // ---- Renderer meshes (up to four) ----
    on(vm, e, PSR, &["Internal_GetMeshCount"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let (f, _) = props::component_fields(e, id)?;
        let n = MESH_SLOTS.iter().filter(|k| matches!(props::field(&f, k), Some(managed::Value::PPtr(p)) if !p.is_null())).count();
        Ok(Some(Value::I32(n as i32)))
    });
    on(vm, e, PSR, &["GetMeshes"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let array = a[1].as_object()?;
        let len = vm.array_values(&a[1])?.len();
        let mut n = 0;
        for k in MESH_SLOTS {
            let v = props::get_object(e, vm, id, k)?;
            if v.is_null() || n >= len {
                continue;
            }
            vm.write_byref(&crysirror_dotnet::clr::value::ManagedByRef::ArrayElement { array, index: n }, v)?;
            n += 1;
        }
        Ok(Some(Value::I32(n as i32)))
    });
    on(vm, e, PSR, &["SetMeshes"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let items = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
        let size = usize::try_from(a[2].as_i32()?).unwrap_or(0).min(items.len()).min(4);
        for (i, k) in MESH_SLOTS.iter().enumerate() {
            let v = if i < size { items[i].clone() } else { Value::Null };
            props::set_object(e, id, k, &v)?;
        }
        Ok(None)
    });

    // 5.5 has a single bit mask. From 5.6 the API accepts a list of
    // individual fields, whose enum ordinals are not bit values.
    if e.unity_version.starts_with("5.5.") {
        const FIELDS: i32 = (1 << 14) - 1;
        const BASE: i32 = 1 | 2 | 8 | 16; // Position, Normal, Color, UV
        for (name, n) in [("Internal_SetVertexStreams", 2), ("Internal_GetEnabledVertexStreams", 1)] {
            on(vm, e, PSR, &[name], n, false, move |e, _, a| {
                let id = e.world()?.id(&a[0])?;
                let mask = a[1].as_i32()? & FIELDS;
                let bits = props::get_num(e, id, "m_VertexStreams", f64::from(BASE))? as i32;
                if n == 1 { return Ok(Some(Value::I32(bits & mask))); }
                let next = if crate::native::math::bool_arg(&a[2])? { bits | mask } else { bits & !mask };
                props::update_fields(e, id, |f| props::set_field(f, "m_VertexStreams", managed::Value::Int(i64::from(next))))?;
                Ok(None)
            });
        }
    }

    // ---- Vertex streams (ParticleSystemVertexStream values) ----
    fn streams(e: &Engine, id: i32) -> R<Vec<i32>> {
        let (f, _) = props::component_fields(e, id)?;
        Ok(match props::field(&f, "m_VertexStreams") {
            Some(managed::Value::Bytes(b)) => b.iter().map(|&x| i32::from(x)).collect(),
            Some(managed::Value::Array(v)) => v.iter().filter_map(|x| props::num(Some(x)).map(|n| n as i32)).collect(),
            // Position, Normal, Color, UV.
            _ => vec![0, 1, 3, 4],
        })
    }
    for name in ["GetActiveVertexStreams", "GetActiveVertexStreamsInternal"] {
        on(vm, e, PSR, &[name], 1, false, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let list = streams(e, id)?.into_iter().map(Value::I32).collect();
            vm.list_assign(a[1].as_object()?, list)?;
            Ok(None)
        });
    }
    for name in ["SetActiveVertexStreams", "SetActiveVertexStreamsInternal"] {
        on(vm, e, PSR, &[name], 1, false, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let items = vm.list_values(a[1].as_object()?)?;
            let bytes = items.iter().map(|v| v.as_i32().map(|n| n.clamp(0, 255) as u8)).collect::<R<Vec<_>>>()?;
            props::update_fields(e, id, |f| props::set_field(f, "m_VertexStreams", managed::Value::Bytes(bytes)))?;
            Ok(None)
        });
    }

    // ---- BakeMesh: camera-facing quads of the live particles ----
    on(vm, e, PSR, &["BakeMesh"], 3, false, |e, _, a| {
        let renderer = e.world()?.id(&a[0])?;
        let mesh = e.world()?.id(&a[1])?;
        let camera = e.world()?.id(&a[2])?;
        let use_transform = crate::native::math::bool_arg(&a[3])?;
        let ps = {
            let w = e.world()?;
            let go = w.owner(renderer)?;
            w.go(go)?.components.iter().copied().find(|&c| w.obj(c).is_ok_and(|o| o.class == crate::particles::PARTICLE_SYSTEM))
        };
        let (cam_rot, world) = {
            let w = e.world()?;
            let cam = w.world_rotation(w.transform_of(w.owner(camera)?)?)?;
            (cam, w.world_matrix(w.transform_of(w.owner(renderer)?)?)?)
        };
        let particles = match ps { Some(ps) => unity_particles(e, ps)?, None => Vec::new() };
        let to_local = if use_transform { glam::Mat4::IDENTITY } else { world.inverse() };
        let (right, up) = (cam_rot * Vec3::X, cam_rot * Vec3::Y);
        let mut data = crate::native::gfx::MeshData::default();
        let mut indices = Vec::with_capacity(particles.len() * 6);
        for (pos, size, rot, color) in &particles {
            let (s, c) = (-rot).sin_cos();
            let r = (right * c + up * s) * (size * 0.5);
            let u = (up * c - right * s) * (size * 0.5);
            let base = data.positions.len() as u32;
            for (corner, uv) in [(-r - u, Vec2::new(0., 0.)), (r - u, Vec2::new(1., 0.)), (r + u, Vec2::new(1., 1.)), (-r + u, Vec2::new(0., 1.))] {
                data.positions.push(to_local.transform_point3(*pos + corner));
                data.normals.push(-(cam_rot * Vec3::Z));
                data.colors.push(color.to_array());
                data.uv[0].push(uv.extend(0.).extend(0.));
            }
            indices.extend([base, base + 2, base + 1, base, base + 3, base + 2]);
        }
        data.submeshes.push(crate::native::gfx::SubMesh { topology: 0, indices, base_vertex: 0 });
        data.recalculate_bounds();
        e.gfx()?.store_mesh(mesh, data);
        Ok(None)
    });
    on(vm, e, PSR, &["BakeTrailsMesh"], 3, false, super::trails::bake);
}
