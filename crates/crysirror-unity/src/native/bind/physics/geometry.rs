// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::{
    managed::Fields,
    native::{loader::ASSET_SCENE, world::Kind},
};
use glam::{Mat4, Quat, Vec3};

pub(in crate::native::bind) fn collider_class(class: i32) -> bool {
    matches!(class, 64 | 65 | 135 | 136 | 143 | 146 | 154)
}

fn vector(f: &Fields, key: &str, default: Vec3) -> R<Vec3> {
    match f.components(key) {
        None if f.get(key).is_none() => Ok(default),
        Some(v) if v.len() == 3 => Ok(Vec3::from_slice(&v)),
        _ => Err(host(format!("malformed collider {key}"))),
    }
}

pub(super) fn primitive(class: i32, f: &Fields, matrix: Mat4, rotation: Quat) -> R<ShapeQuery> {
    let (shape, pose) = primitive_desc(class, f, matrix, rotation)?;
    ShapeQuery::new(&shape, pose).map_err(anyhow_err)
}

pub(super) fn primitive_desc(class: i32, f: &Fields, matrix: Mat4, rotation: Quat) -> R<(Shape, Pose)> {
    let scale = Vec3::new(
        matrix.x_axis.truncate().length(),
        matrix.y_axis.truncate().length(),
        matrix.z_axis.truncate().length(),
    );
    let translation = matrix.transform_point3(vector(f, "m_Center", Vec3::ZERO)?);
    let mut pose = Pose {
        translation,
        rotation,
    };
    let shape = match class {
        65 => Shape::Cuboid {
            half_extents: vector(f, "m_Size", Vec3::ONE)?.abs() * scale * 0.5,
        },
        135 => Shape::Ball {
            radius: f.float("m_Radius").unwrap_or(0.5) as f32 * scale.max_element(),
        },
        136 | 143 => {
            let (axis, height_scale, width_scale) = match f.int("m_Direction").unwrap_or(1) {
                0 => (Vec3::X, scale.x, scale.y.max(scale.z)),
                1 => (Vec3::Y, scale.y, scale.x.max(scale.z)),
                2 => (Vec3::Z, scale.z, scale.x.max(scale.y)),
                n => return Err(host(format!("invalid capsule direction {n}"))),
            };
            let radius = f.float("m_Radius").unwrap_or(0.5) as f32 * width_scale;
            let default_height = 2.0;
            let height = f.float("m_Height").unwrap_or(default_height) as f32 * height_scale;
            pose.rotation *= Quat::from_rotation_arc(Vec3::Y, axis);
            Shape::Capsule {
                radius,
                half_height: (height * 0.5 - radius).max(0.0),
            }
        }
        other => {
            return Err(host(format!(
                "Unity collider geometry for class {other} is unavailable"
            )));
        }
    };
    Ok((shape, pose))
}

pub(in crate::native::bind) fn eligible(e: &Engine, mask: i32, triggers: bool) -> R<Vec<i32>> {
    let w = e.world()?;
    let mut ids = Vec::new();
    for &id in w.ordered_colliders() {
        let Some(obj) = w.objects.get(&id) else {
            continue;
        };
        if !collider_class(obj.class) {
            continue;
        }
        let Kind::Component(c) = &obj.kind else {
            continue;
        };
        let go = w.go(c.go)?;
        if go.scene != ASSET_SCENE
            && (0..32).contains(&go.layer)
            && (mask as u32 & (1u32 << go.layer)) != 0
            && c.fields.bool("m_Enabled").unwrap_or(c.enabled)
            && w.active_in_hierarchy(c.go)
            && (triggers || !c.fields.bool("m_IsTrigger").unwrap_or(false))
        {
            ids.push(id);
        }
    }
    Ok(ids)
}

pub(in crate::native::bind) fn placed(e: &Engine, vm: &mut Runtime, id: i32) -> R<Option<ShapeQuery>> {
    at_pose(e, vm, id, None)
}

pub(super) fn at_pose(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
    overridden: Option<Pose>,
) -> R<Option<ShapeQuery>> {
    let w = e.world()?;
    let obj = w.obj(id)?;
    let Kind::Component(c) = &obj.kind else {
        return Err(host("Collider receiver is not a component"));
    };
    if overridden.is_none()
        && (!c.fields.bool("m_Enabled").unwrap_or(c.enabled) || !w.active_in_hierarchy(c.go))
    {
        return Ok(None);
    }
    let tr = w.transform_of(c.go)?;
    let mut matrix = w.world_matrix(tr)?;
    let mut rotation = w.world_rotation(tr)?;
    if let Some(p) = overridden {
        let delta = Mat4::from_quat(p.rotation * rotation.inverse());
        matrix = delta * matrix;
        matrix.w_axis = p.translation.extend(1.);
        rotation = p.rotation;
    }
    if obj.class == 64 {
        let convex = c.fields.bool("m_Convex").unwrap_or(false);
        drop(w);
        let Some(mesh) = crate::native::bind::props::object_id(e, vm, id, "m_Mesh")? else {
            return Ok(None);
        };
        return cooked::placed(e, mesh, convex, matrix, rotation).map(Some);
    }
    primitive(obj.class, &c.fields, matrix, rotation).map(Some)
}

pub(super) fn capsule(a: Vec3, b: Vec3, radius: f32) -> R<ShapeQuery> {
    let segment = b - a;
    let pose = Pose {
        translation: (a + b) * 0.5,
        rotation: segment.try_normalize().map_or(Quat::IDENTITY, |axis| {
            Quat::from_rotation_arc(Vec3::Y, axis)
        }),
    };
    ShapeQuery::new(
        &Shape::Capsule {
            radius,
            half_height: segment.length() * 0.5,
        },
        pose,
    )
    .map_err(anyhow_err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed::Value as Field;
    #[test]
    fn offset_rotated_box_produces_world_hit_and_bounds() {
        let f = Fields(vec![
            ("m_Center".into(), Field::Floats(vec![1., 0., 0.])),
            ("m_Size".into(), Field::Floats(vec![2., 1., 1.])),
        ]);
        let rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let matrix = Mat4::from_scale_rotation_translation(
            Vec3::new(2., 1., 1.),
            rotation,
            Vec3::new(5., 1., 0.),
        );
        let geometry = primitive(65, &f, matrix, rotation).unwrap();
        let (lo, hi) = geometry.bounds();
        assert!(lo.abs_diff_eq(Vec3::new(4.5, 1., -0.5), 1e-5));
        assert!(hi.abs_diff_eq(Vec3::new(5.5, 5., 0.5), 1e-5));
        assert!(
            geometry
                .ray_from_outside(Vec3::new(5., 2., 0.), Vec3::Y, 99., false)
                .is_none()
        );
        let hit = geometry
            .ray_from_outside(Vec3::new(5., 0., 0.), Vec3::Y * 3., f32::INFINITY, false)
            .unwrap();
        assert!((hit.distance - 1.).abs() < 1e-5);
        assert!(hit.normal.abs_diff_eq(Vec3::NEG_Y, 1e-5));
        assert!(
            geometry
                .closest_point(Vec3::new(99., 4., 0.))
                .abs_diff_eq(Vec3::new(5.5, 4., 0.), 1e-5)
        );
    }
    #[test]
    fn capsule_direction_scaling_overlap_and_sweep_use_real_surfaces() {
        let f = Fields(vec![
            ("m_Direction".into(), Field::Int(0)),
            ("m_Height".into(), Field::Float(4.)),
            ("m_Radius".into(), Field::Float(0.25)),
        ]);
        let target = primitive(
            136,
            &f,
            Mat4::from_scale(Vec3::new(2., 1., 3.)),
            Quat::IDENTITY,
        )
        .unwrap();
        let (lo, hi) = target.bounds();
        assert!(hi.abs_diff_eq(Vec3::new(4., 0.75, 0.75), 1e-5));
        assert!(lo.abs_diff_eq(-hi, 1e-5));
        let sphere = ShapeQuery::new(&Shape::Ball { radius: 0.5 }, Pose::at(Vec3::Y * 3.)).unwrap();
        assert!(!sphere.intersects(&target).unwrap());
        assert!(sphere.sweep(Vec3::NEG_Y, 1., &target).unwrap().is_none());
        let hit = sphere.sweep(Vec3::NEG_Y, 5., &target).unwrap().unwrap();
        assert!((hit.distance - 1.75).abs() < 0.002);
        assert!((hit.point.y - 0.75).abs() < 0.002);
        let inside = capsule(Vec3::ZERO, Vec3::X, 0.1).unwrap();
        assert!(inside.intersects(&target).unwrap());
        assert!(inside.sweep(Vec3::X, 9., &target).unwrap().is_none());
    }
}
