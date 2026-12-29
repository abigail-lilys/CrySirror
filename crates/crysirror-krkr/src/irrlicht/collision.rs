// SPDX-License-Identifier: MPL-2.0
//! drawdeviceIrrlicht dec49af9. Selectors retain their node and follow its
//! transform. Gravity and requested motion are resolved separately, as in
//! CSceneNodeAnimatorCollisionResponse::animateNode.
use super::*;
use V::{Integer as I, Object as O};

fn vec_copy(rt: &mut Rt, v: [f32; 3]) -> Result<H> {
    value(rt, "vector3df", &v.map(|n| V::Real(n as f64)))
}
pub(super) fn register(rt: &mut Rt, manager: H) {
    for name in [
        "createTriangleSelector",
        "createOctTreeTriangleSelector",
        "createTriangleSelectorFromBoundingBox",
        "createTerrainTriangleSelector",
    ] {
        rt.register_object_native(manager, name, move |rt: &mut Rt, _, a: Vec<V>| {
            let with_mesh = matches!(
                name,
                "createTriangleSelector" | "createOctTreeTriangleSelector"
            );
            let node = obj(&a, usize::from(with_mesh))?;
            let selector = rt.alloc_ordinary_object();
            rt.add_object_class_info(selector, "ITriangleSelector");
            rt.set_object_member(selector, "__owner", O(node));
            rt.set_object_member(
                selector,
                "__bounds",
                I(name.ends_with("BoundingBox").into()),
            );
            if with_mesh {
                let mesh = obj(&a, 0)?;
                rt.set_object_member(selector, "__mesh", O(mesh));
            }
            Ok(O(selector))
        });
    }
    rt.register_object_native(
        manager,
        "createCollisionResponseAnimator",
        |rt: &mut Rt, _, a: Vec<V>| {
            if a.len() < 6 {
                return Err(TjsError::bad_param_count());
            }
            if !matches!(a[0], V::Null) {
                field(rt, obj(&a, 0)?, "__owner")?;
            }
            let node = obj(&a, 1)?;
            let anim = rt.alloc_ordinary_object();
            rt.add_object_class_info(anim, "ISceneNodeAnimator");
            rt.add_object_class_info(anim, "ISceneNodeAnimatorCollisionResponse");
            rt.set_object_member(
                anim,
                "__type",
                V::String("createCollisionResponseAnimator".into()),
            );
            let params = rt.alloc_array_object(vec![a[5].clone()]);
            rt.set_object_member(anim, "__parameters", O(params));
            rt.set_object_member(anim, "world", a[0].clone());
            rt.set_object_member(anim, "__start", I(rt.host().now as i64));
            for (key, index, scale) in [
                ("ellipsoidRadius", 2, 1.),
                ("gravity", 3, 0.001),
                ("ellipsoidTranslation", 4, 1.),
            ] {
                let v = animator::read(rt, obj(&a, index)?)?.map(|n| n * scale);
                let copy = vec_copy(rt, v)?;
                rt.set_object_member(anim, key, O(copy));
            }
            let last = vec_copy(rt, vector(rt, node, "position")?)?;
            rt.set_object_member(anim, "__last", O(last));
            rt.set_object_member(anim, "__falling", I(0));
            rt.register_object_native(anim, "isFalling", move |rt: &mut Rt, _, _| {
                Ok(rt.object_member(anim, "__falling"))
            });
            accessors::bind(
                rt,
                anim,
                &[
                    (
                        "ellipsoidRadius",
                        "getEllipsoidRadius",
                        "setEllipsoidRadius",
                    ),
                    (
                        "ellipsoidTranslation",
                        "getEllipsoidTranslation",
                        "setEllipsoidTranslation",
                    ),
                    ("world", "getWorld", "setWorld"),
                ],
            );
            accessors::bind(rt, anim, &[("gravity", "getGravity", "setGravity")]);
            animator::methods(rt, anim);
            Ok(O(anim))
        },
    );
}
pub(super) fn shape(rt: &Rt, node: H) -> Result<Shape> {
    let radius = rt.object_member(node, "__size").to_real()? as f32;
    match rt.object_member(node, "__kind").to_tjs_string()?.as_str() {
        "addMeshSceneNode"
        | "addAnimatedMeshSceneNode"
        | "addTerrainSceneNode"
        | "addWaterSurfaceSceneNode" => mesh::shape(rt, node),
        "addSphereSceneNode" => Ok(Shape::Sphere {
            radius,
            segments: [24, 16],
        }),
        "addBillboardSceneNode" | "addTextSceneNode" | "addBillboardTextSceneNode" => {
            let size = field(rt, node, "size")?;
            Ok(Shape::Plane([
                rt.object_member(size, "width").to_real()? as f32,
                rt.object_member(size, "height").to_real()? as f32,
            ]))
        }
        "addCubeSceneNode" => Ok(Shape::Box([radius; 3])),
        _ => Err(err("selector needs scene geometry")),
    }
}
fn geometry(rt: &Rt, world: H) -> Result<Vec<[[f32; 3]; 3]>> {
    let node = field(rt, world, "__owner")?;
    let mut chain = vec![];
    let mut cur = Some(node);
    while let Some(p) = cur {
        if chain.len() >= 64 {
            return Err(err("selector parent chain limit"));
        }
        chain.push(transform(rt, p)?);
        cur = rt.object_member(p, "parent").object_handle();
    }
    chain.reverse();
    let s = if let Some(m) = rt.object_member(world, "__mesh").object_handle()
        && rt.object_member(node, "__mesh").object_handle() != Some(m)
    {
        mesh::shape(rt, world)?
    } else {
        shape(rt, node)?
    };
    s.collision_triangles(&chain, rt.object_member(world, "__bounds").is_truthy())
        .map_err(err)
}

pub(super) fn step(rt: &mut Rt, anim: H, node: H, t: u64, skin: f32) -> Result<()> {
    if matches!(rt.object_member(anim, "world"), V::Null) {
        return Ok(());
    }
    let last = vector(rt, anim, "__last")?;
    let wanted = vector(rt, node, "position")?;
    let gravity = vector(rt, anim, "gravity")?;
    let translation = vector(rt, anim, "ellipsoidTranslation")?;
    let radii = vector(rt, anim, "ellipsoidRadius")?;
    let delta = t.saturating_sub(integer(rt, anim, "__tick")? as u64);
    if delta == 0 && last == wanted {
        return Ok(());
    }
    let falling = rt.object_member(anim, "__falling").is_truthy();
    let age = t.saturating_sub(integer(rt, anim, "__fallStart")? as u64);
    let elapsed = if delta == 0 {
        0.
    } else if falling {
        age as f32 * delta as f32
    } else {
        1.
    };
    let faces = geometry(rt, field(rt, anim, "world")?)?;
    let flip = |[x, y, z]: [f32; 3]| [x, y, -z];
    let origin = flip(std::array::from_fn(|i| last[i] - translation[i]));
    let velocity = flip(std::array::from_fn(|i| wanted[i] - last[i]));
    let g = flip(gravity.map(|n| n * elapsed));
    let (pos, _) =
        crysirror_physics::slide_ellipsoid(&faces, origin, velocity, radii, skin).map_err(err)?;
    let (pos, blocked) =
        crysirror_physics::slide_ellipsoid(&faces, pos, g, radii, skin).map_err(err)?;
    if delta != 0 {
        let in_air = !blocked && gravity != [0.; 3];
        if in_air && !falling {
            rt.set_object_member(anim, "__fallStart", I(t as i64));
        }
        rt.set_object_member(anim, "__falling", I(in_air.into()));
    }
    let pos = flip(pos);
    let center = std::array::from_fn(|i| pos[i] + translation[i]);
    animator::set(rt, node, "position", center)?;
    animator::set(rt, anim, "__last", center)?;
    rt.set_object_member(anim, "__tick", I(t as i64));
    Ok(())
}
