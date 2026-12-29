// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{
    bind::props,
    loader::ASSET_SCENE,
    world::{ARTICULATION, Kind, World},
};
use crysirror_physics::{ColliderDesc, CollisionGroups};
use glam::{Mat3, Mat4};

/// Live collider geometry shares vertex/index ownership with the physics world.
/// The bounded query LRU may evict its entry without forcing a recook each tick.
pub(super) struct LiveMesh {
    mesh: i32,
    revision: u64,
    convex: bool,
    basis: Mat3,
    shape: crysirror_physics::Shape,
}

pub(super) struct Actor {
    pub transform: i32,
    pub desc: BodyDesc,
    pub colliders: Vec<ColliderDesc>,
}

fn world_pose(w: &World, tr: i32) -> R<Pose> {
    Ok(Pose {
        translation: w.world_matrix(tr)?.w_axis.truncate(),
        rotation: w.world_rotation(tr)?,
    })
}

pub(super) fn owning_body(w: &World, mut tr: i32) -> R<Option<i32>> {
    loop {
        let transform = w.tr(tr)?;
        if let Some(&body) = w
            .go(transform.go)?
            .components
            .iter()
            .find(|id| w.objects.get(id).is_some_and(|o| matches!(o.class, 54 | ARTICULATION)))
        {
            return Ok(Some(body));
        }
        let Some(p) = transform.parent else {
            return Ok(None);
        };
        tr = p;
    }
}

pub(super) fn layer_filter(fields: &crate::managed::Fields, layer: u32) -> u32 {
    use crate::managed::Value;
    match fields.get("m_LayerCollisionMatrix") {
        Some(Value::Array(values)) => match values.get(layer as usize) {
            Some(Value::Int(mask)) => *mask as u32,
            _ => u32::MAX,
        },
        Some(Value::Bytes(bytes)) => bytes
            .get(4 * layer as usize..4 * layer as usize + 4)
            .and_then(|x| x.try_into().ok())
            .map(u32::from_le_bytes)
            .unwrap_or(u32::MAX),
        _ => u32::MAX,
    }
}

pub(super) fn actors(
    e: &Engine,
    vm: &mut Runtime,
    settings: &crate::managed::Fields,
    meshes: &mut BTreeMap<i32, LiveMesh>,
) -> R<BTreeMap<i32, Actor>> {
    let w = e.world()?;
    let mut actors = BTreeMap::new();
    for &id in &w.rigidbodies {
        let Kind::Component(c) = &w.obj(id)?.kind else {
            continue;
        };
        if w.go(c.go)?.scene == ASSET_SCENE {
            continue;
        }
        let transform = w.transform_of(c.go)?;
        let f = &c.fields;
        if w.obj(id)?.class == ARTICULATION {
            let desc = BodyDesc {
                enabled: w.active_in_hierarchy(c.go) && f.bool("m_Enabled").unwrap_or(c.enabled),
                kind: if articulation::kinematic(&w, id)? { BodyKind::KinematicPosition } else { BodyKind::Dynamic },
                pose: world_pose(&w, transform)?,
                mass: Some(f.float("m_Mass").unwrap_or(1.) as f32),
                gravity_scale: f.bool("m_UseGravity").unwrap_or(true) as u8 as f32,
                linear_damping: f.float("m_LinearDamping").unwrap_or(0.05) as f32,
                angular_damping: f.float("m_AngularDamping").unwrap_or(0.05) as f32,
                ccd: f.int("m_CollisionDetectionMode").unwrap_or(0) != 0,
                mass_override: mass_override(f),
                ..Default::default()
            };
            actors.insert(id, Actor { transform, desc, colliders: vec![] });
            continue;
        }
        let bits = f.int("m_Constraints").unwrap_or(0);
        let desc = BodyDesc {
            enabled: w.active_in_hierarchy(c.go),
            kind: if f.bool("m_IsKinematic").unwrap_or(false) {
                BodyKind::KinematicPosition
            } else {
                BodyKind::Dynamic
            },
            pose: world_pose(&w, transform)?,
            mass: Some(f.float("m_Mass").unwrap_or(1.) as f32),
            gravity_scale: f.bool("m_UseGravity").unwrap_or(true) as u8 as f32,
            linear_damping: f.float("m_LinearDamping").or_else(|| f.float("m_Drag")).unwrap_or(0.) as f32,
            angular_damping: f.float("m_AngularDamping").or_else(|| f.float("m_AngularDrag")).unwrap_or(0.05) as f32,
            locked_translation: [2, 4, 8].map(|mask| bits & mask != 0),
            locked_rotation: [16, 32, 64].map(|mask| bits & mask != 0),
            ccd: f.int("m_CollisionDetection").unwrap_or(0) != 0,
            mass_override: mass_override(f),
            ..Default::default()
        };
        actors.insert(
            id,
            Actor {
                transform,
                desc,
                colliders: vec![],
            },
        );
    }
    let ids: Vec<_> = w.physics_colliders.iter().copied().collect();
    drop(w);
    if actors.is_empty() && !events::controllers_trigger(e, vm)? {
        meshes.clear();
        return Ok(actors);
    }
    let mut active_meshes = std::collections::BTreeSet::new();
    for id in ids {
        let w = e.world()?;
        let o = w.obj(id)?;
        let Kind::Component(c) = &o.kind else {
            continue;
        };
        let go = w.go(c.go)?;
        if go.scene == ASSET_SCENE
            || !w.active_in_hierarchy(c.go)
            || !c.fields.bool("m_Enabled").unwrap_or(c.enabled)
        {
            continue;
        }
        let tr = w.transform_of(c.go)?;
        let owner = owning_body(&w, tr)?.unwrap_or(id);
        let body_tr = actors.get(&owner).map_or(tr, |a| a.transform);
        let body_pose = world_pose(&w, body_tr)?;
        let body_rotation = body_pose.rotation;
        let matrix = w.world_matrix(tr)?;
        let rotation = w.world_rotation(tr)?;
        // Express the geometry in body-local axes. Same-transform colliders
        // have an exact identity rotation and zero origin after removing pose.
        let aligned = if body_tr == tr {
            let scale = if w.tr(tr)?.parent.is_none() {
                w.tr(tr)?.scale
            } else {
                let basis = Mat3::from_quat(rotation.inverse()) * Mat3::from_mat4(matrix);
                Vec3::new(
                    basis.x_axis.length().copysign(basis.x_axis.x),
                    basis.y_axis.length().copysign(basis.y_axis.y),
                    basis.z_axis.length().copysign(basis.z_axis.z),
                )
            };
            Mat4::from_scale(scale)
        } else {
            Mat4::from_rotation_translation(body_rotation, body_pose.translation).inverse() * matrix
        };
        let local_rotation = if body_tr == tr {
            glam::Quat::IDENTITY
        } else {
            body_rotation.inverse() * rotation
        };
        let layer = u32::try_from(go.layer)
            .ok()
            .filter(|&n| n < 32)
            .ok_or_else(|| host("invalid physics layer"))?;
        let groups = CollisionGroups {
            memberships: 1 << layer,
            filter: layer_filter(settings, layer),
        };
        let sensor = c.fields.bool("m_IsTrigger").unwrap_or(false);
        if owner != id {
            let Kind::Component(body) = &w.obj(owner)?.kind else {
                continue;
            };
            if !body.fields.bool("m_DetectCollisions").unwrap_or(true) {
                continue;
            }
        }
        let (shape, local_pose) = match o.class {
            146 => continue, // Ray suspension, not a solid collision shape.
            65 | 135 | 136 | 143 => {
                super::super::geometry::primitive_desc(o.class, &c.fields, aligned, local_rotation)?
            }
            64 => {
                let convex = c.fields.bool("m_Convex").unwrap_or(false);
                drop(w);
                let Some(mesh) = props::object_id(e, vm, id, "m_Mesh")? else {
                    continue;
                };
                // PhysX disallows nonconvex mesh shapes on a dynamic actor.
                if !convex
                    && actors
                        .get(&owner)
                        .is_some_and(|a| a.desc.kind == BodyKind::Dynamic)
                {
                    continue;
                }
                let basis = Mat3::from_quat(local_rotation.inverse()) * Mat3::from_mat4(aligned);
                let revision = e.gfx()?.meshes.get(&mesh).map(|m| m.revision);
                let shape = if let Some(live) = meshes.get(&id).filter(|live| {
                    live.mesh == mesh
                        && live.convex == convex
                        && live.basis == basis
                        && Some(live.revision) == revision
                }) {
                    live.shape.clone()
                } else {
                    let shape = super::super::cooked::simulation(e, mesh, convex, basis)?;
                    let revision = e
                        .gfx()?
                        .meshes
                        .get(&mesh)
                        .ok_or_else(|| host("lost MeshCollider source"))?
                        .revision;
                    meshes.insert(
                        id,
                        LiveMesh {
                            mesh,
                            convex,
                            basis,
                            revision,
                            shape: shape.clone(),
                        },
                    );
                    shape
                };
                active_meshes.insert(id);
                (
                    shape,
                    Pose {
                        translation: aligned.w_axis.truncate(),
                        rotation: local_rotation,
                    },
                )
            }
            other => {
                return Err(host(format!(
                    "simulation requires unavailable Unity collider class {other}"
                )));
            }
        };
        let actor = actors.entry(owner).or_insert_with(|| Actor {
            transform: tr,
            desc: BodyDesc {
                pose: body_pose,
                ..Default::default()
            },
            colliders: Vec::new(),
        });
        actor.colliders.push(ColliderDesc {
            shape,
            local_pose,
            sensor,
            groups,
            // The collider's instance id, for Physics.IgnoreCollision pairs.
            tag: id as u32,
            ..Default::default()
        });
    }
    meshes.retain(|id, _| active_meshes.contains(id));
    Ok(actors)
}

/// An explicit `centerOfMass`/`inertiaTensor(Rotation)` set from script
/// (`m_ImplicitCom`/`m_ImplicitTensor` false) until the Reset calls.
fn mass_override(f: &crate::managed::Fields) -> Option<crysirror_physics::MassOverride> {
    use crate::native::bind::props::{field, floats};
    let center = (f.bool("m_ImplicitCom") == Some(false))
        .then(|| floats(field(f, "m_CenterOfMass"), 3).map(|v| Vec3::new(v[0], v[1], v[2])))
        .flatten();
    let inertia = (f.bool("m_ImplicitTensor") == Some(false))
        .then(|| {
            let i = floats(field(f, "m_InertiaTensor"), 3)?;
            let r = floats(field(f, "m_InertiaRotation"), 4).unwrap_or(vec![0., 0., 0., 1.]);
            Some((Vec3::new(i[0], i[1], i[2]).max(Vec3::ZERO), glam::Quat::from_xyzw(r[0], r[1], r[2], r[3]).normalize()))
        })
        .flatten();
    (center.is_some() || inertia.is_some()).then_some(crysirror_physics::MassOverride { center, inertia })
}
