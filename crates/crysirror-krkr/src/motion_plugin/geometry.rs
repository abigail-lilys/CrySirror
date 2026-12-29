// SPDX-License-Identifier: MPL-2.0
//! Motion geometry values and BezierPatchTjs calling convention (krkr2-mp 7149e207).
use super::*;
use eluna::emote::EmoteMeshPatch;

fn array(rt: &mut Rt, values: impl IntoIterator<Item = f32>) -> Variant {
    Variant::Object(
        rt.alloc_array_object(
            values
                .into_iter()
                .map(|n| Variant::Real(n.into()))
                .collect(),
        ),
    )
}

fn bounds(rt: &mut Rt, rect: [f32; 4]) -> Variant {
    let h = rt.alloc_dictionary_object();
    for (k, n) in ["left", "top", "right", "bottom"].into_iter().zip(rect) {
        rt.set_object_member(h, k, Variant::Real(n.into()));
    }
    Variant::Object(h)
}

fn read_net(rt: &Rt, v: &Variant) -> Result<EmoteMeshPatch> {
    let items = object_arg(v)
        .and_then(|h| rt.array_elements(h))
        .ok_or_else(TjsError::invalid_param)?;
    let mut patch = EmoteMeshPatch::identity(1, 1);
    for (i, x) in patch.control_points.iter_mut().flatten().enumerate() {
        *x = finite(items, i, 0., "BezierPatch")?;
    }
    Ok(patch)
}

fn patch(rt: &mut Rt, op: &str, a: &[Variant]) -> Result<Variant> {
    let mut net = read_net(rt, a.first().ok_or_else(TjsError::bad_param_count)?)?;
    let arg = |i| need_real(a, i, op);
    match op {
        "calcBezierPatch" => return Ok(array(rt, net.sample(arg(1)?, arg(2)?))),
        "calcBezierPatchList" => {
            if a.len() != 2 {
                return Err(TjsError::bad_param_count());
            }
            let uv = read_net(rt, &a[1])?;
            return Ok(array(
                rt,
                uv.control_points
                    .into_iter()
                    .flat_map(|[u, v]| net.sample(u, v)),
            ));
        }
        "reverseCalcBezierPatch" => {
            if a.len() < 5 {
                return Err(TjsError::bad_param_count());
            }
            // The native five-argument call returns void and leaves its net alone.
            return Ok(Variant::Void);
        }
        "calcMeshBounds" | "calcPatchBounds" => {
            return Ok(bounds(
                rt,
                crysirror_puppet_eluna::motion::point_bounds(net.control_points)
                    .unwrap_or_default(),
            ));
        }
        _ => {}
    }
    let [a, b, c, d, x, y] = if op == "translatePatch" {
        [1., 0., 0., 1., arg(1)?, arg(2)?]
    } else {
        let mut m = [arg(1)?, arg(2)?, arg(3)?, arg(4)?, arg(5)?, arg(6)?];
        if op == "affinePatch" {
            m[4..].fill(0.)
        }
        m
    };
    for p in &mut net.control_points {
        let [u, v] = *p;
        *p = [a * u + c * v + x, b * u + d * v + y];
    }
    Ok(array(rt, net.control_points.into_iter().flatten()))
}

fn contains(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "contains")?;
    let x = need_real(&a, 0, "contains")?;
    let y = need_real(&a, 1, "contains")?;
    let get = |key| rt.object_member(h, key).to_real().map(|v| v as f32);
    let inside = match rt.object_member(h, "type").to_integer()? {
        0 => x == get("x")? && y == get("y")?,
        1 => (x - get("x")?).hypot(y - get("y")?) <= get("r")?,
        2 => {
            x >= get("l")?
                && x < get("l")? + get("w")?
                && y >= get("t")?
                && y < get("t")? + get("h")?
        }
        _ => {
            let p = rt.object_member(h, "p");
            let points = object_arg(&p)
                .and_then(|p| rt.array_elements(p))
                .unwrap_or_default();
            let mut quad = [[0.; 2]; 4];
            for (i, n) in quad.iter_mut().flatten().enumerate() {
                *n = finite(points, i, 0., "quad")?
            }
            crysirror_puppet_eluna::motion::point_in_quad(quad, [x, y])
        }
    };
    Ok(Variant::Integer(inside.into()))
}

const SHAPES: [&str; 4] = ["Point", "Circle", "Rect", "Quad"];
fn init_shape(rt: &mut Rt, h: ObjectHandle, ty: usize, args: &[Variant]) -> Result<()> {
    rt.set_object_member(h, "type", Variant::Integer(ty as i64));
    let keys: &[&str] = match ty {
        0 => &["x", "y"],
        1 => &["x", "y", "r"],
        2 => &["l", "t", "w", "h"],
        _ => &[],
    };
    for (i, k) in keys.iter().enumerate() {
        rt.set_object_member(h, *k, Variant::Real(real(args, i, 0.)?));
    }
    if ty == 3 {
        let p = if args.len() == 1 {
            args[0].clone()
        } else {
            Variant::Object(rt.alloc_array_object(args.to_vec()))
        };
        rt.set_object_member(h, "p", p);
    }
    rt.register_object_native(h, "contains", contains);
    Ok(())
}

pub(super) fn shape(rt: &mut Rt, src: &PsbValue, x: f32, y: f32) -> Variant {
    let ty = src.field_u32("type").unwrap_or(0).min(3) as usize;
    let h = rt.alloc_ordinary_object();
    rt.add_object_class_info(h, SHAPES[ty]);
    let num = |k, d| Variant::Real(src.field_f32(k).unwrap_or(d).into());
    let args = match ty {
        2 => vec![num("l", x), num("t", y), num("w", 0.), num("h", 0.)],
        3 => vec![
            src.field("p")
                .map(|v| value(rt, v))
                .unwrap_or(Variant::Void),
        ],
        _ => vec![num("x", x), num("y", y), num("r", 0.)],
    };
    let _ = init_shape(rt, h, ty, &args);
    Variant::Object(h)
}

pub(super) fn install(rt: &mut Rt, motion: ObjectHandle) {
    for (ty, name) in SHAPES.into_iter().enumerate() {
        class(rt, motion, name, move |rt, t, a| {
            let h = this_of(rt, t, "shape")?;
            init_shape(rt, h, ty, &a)?;
            Ok(Variant::Void)
        });
    }
    let c = rt.alloc_ordinary_object();
    rt.set_global_member("BezierPatch", Variant::Object(c));
    for key in [
        "calcBezierPatch",
        "calcBezierPatchList",
        "reverseCalcBezierPatch",
        "translatePatch",
        "affinePatch",
        "affineTranslatePatch",
        "calcPatchBounds",
        "calcMeshBounds",
    ] {
        rt.register_object_native(c, key, move |rt: &mut Rt, _, a: Vec<Variant>| {
            patch(rt, key, &a)
        });
    }
}

pub(super) fn measure(rt: &mut Rt, h: ObjectHandle, op: &str, args: &[Variant]) -> Result<Variant> {
    let p = player(rt, h)?;
    let query = matches!(op, "contains" | "hitTest");
    let label = if query && args.len() > 2 {
        string(args, 0, op)?
    } else {
        String::new()
    };
    let at = usize::from(args.len() > 2);
    let point = if query {
        Some([need_real(args, at, op)?, need_real(args, at + 1, op)?])
    } else {
        None
    };
    let mut result = Default::default();
    if let Some(resource) = &p.resource {
        let pose = resource
            .model
            .pose(
                &p.object,
                &p.animation,
                p.clock.tick,
                &p.sample_variables(),
                &p.edits,
                p.step.as_ref().map(|(_, s)| s.as_ref()),
            )
            .map_err(err)?;
        let (affine, opacity) = bindings::view_parameters(rt, h, p, None)?;
        let threshold = finite(
            &[rt.object_member(h, "hitThreshold")],
            0,
            0.,
            "hitThreshold",
        )?;
        let threshold = if threshold > 1. {
            threshold / 255.
        } else {
            threshold
        };
        result = crysirror_puppet_eluna::motion::measure_pose(
            &pose,
            affine,
            &label,
            point,
            opacity,
            threshold.clamp(0., 1.),
        )
        .map_err(err)?;
    }
    let (rect, hit, vertices) = result;
    Ok(match op {
        "bounds" => bounds(rt, rect),
        "processedMeshVerticesNum" => Variant::Integer(vertices as i64),
        _ => Variant::Integer((hit && p.visible).into()),
    })
}
