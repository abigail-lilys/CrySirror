// SPDX-License-Identifier: MPL-2.0
//! CDefaultSceneNodeAnimatorFactory and CSceneNodeAnimator*::serializeAttributes
//! in drawdeviceIrrlicht (dec49af9). The two array-based animators are
//! available to the scene loader, not exported as TJS factory methods.
use super::*;
const TYPES: &[(&str, &str)] = &[
    ("flyCircle", "createFlyCircleAnimator"),
    ("flyStraight", "createFlyStraightAnimator"),
    ("followSpline", "followSpline"),
    ("rotation", "createRotationAnimator"),
    ("texture", "texture"),
    ("deletion", "createDeleteAnimator"),
    ("collisionResponse", "createCollisionResponseAnimator"),
];
pub(super) fn save(rt: &Rt, node: H, out: &mut String) -> Result<()> {
    let Some(list) = rt.object_member(node, "__animators").object_handle() else {
        return Ok(());
    };
    out.push_str("<animators>\n");
    for entry in rt
        .array_elements(list)
        .ok_or_else(TjsError::invalid_param)?
    {
        let a = entry.object_handle().ok_or_else(TjsError::invalid_param)?;
        let op = rt.object_member(a, "__type").to_tjs_string()?;
        let (ty, _) = TYPES
            .iter()
            .find(|t| t.1 == op)
            .ok_or_else(|| err("unknown scene animator"))?;
        let args = rt
            .array_elements(field(rt, a, "__parameters")?)
            .ok_or_else(TjsError::invalid_param)?;
        out.push_str("<attributes>\n");
        attr(out, "string", "Type", ty);
        let param = |i: usize| args.get(i).ok_or_else(TjsError::bad_param_count);
        let vec = |out: &mut String, name: &str, h: H| -> Result<()> {
            let [x, y, z] = animator::read(rt, h)?;
            attr(out, "vector3d", name, &format!("{x}, {y}, {z}"));
            Ok(())
        };
        let boolean = |v: &V| if v.is_truthy() { "true" } else { "false" };
        match *ty {
            "rotation" => vec(out, "Rotation", obj(args, 0)?)?,
            "flyStraight" => {
                vec(out, "Start", obj(args, 0)?)?;
                vec(out, "End", obj(args, 1)?)?;
                attr(out, "int", "TimeForWay", &param(2)?.to_tjs_string()?);
                attr(out, "bool", "Loop", boolean(param(3)?));
            }
            "flyCircle" => {
                vec(out, "Center", obj(args, 0)?)?;
                attr(out, "float", "Radius", &param(1)?.to_tjs_string()?);
                attr(out, "float", "Speed", &param(2)?.to_tjs_string()?);
                vec(out, "Direction", obj(args, 3)?)?;
            }
            "collisionResponse" => {
                for (key, prop) in [
                    ("Radius", "ellipsoidRadius"),
                    ("Gravity", "gravity"),
                    ("Translation", "ellipsoidTranslation"),
                ] {
                    vec(out, key, field(rt, a, prop)?)?;
                }
            }
            "deletion" => attr(out, "int", "Time", &param(0)?.to_tjs_string()?),
            "followSpline" => {
                attr(out, "float", "Speed", &param(0)?.to_tjs_string()?);
                attr(out, "float", "Tightness", &param(1)?.to_tjs_string()?);
                for i in 2..args.len() {
                    vec(out, &format!("Point{}", i - 1), obj(args, i)?)?;
                }
            }
            "texture" => {
                attr(out, "int", "TimePerFrame", &param(0)?.to_tjs_string()?);
                attr(out, "bool", "Loop", boolean(param(1)?));
                for i in 2..args.len() {
                    let path = rt.object_member(obj(args, i)?, "__path").to_tjs_string()?;
                    attr(out, "texture", &format!("Texture{}", i - 1), &path);
                }
            }
            _ => return Err(err("scene animator")),
        }
        out.push_str("</attributes>\n");
        if out.len() > MAX {
            return Err(err("scene size limit"));
        }
    }
    out.push_str("</animators>\n");
    Ok(())
}

pub(super) fn restore(rt: &mut Rt, m: H, d: H, node: H, n: Node<'_, '_>) -> Result<()> {
    for (i, b) in n
        .children()
        .filter(|c| c.has_tag_name("animators"))
        .flat_map(|x| x.children().filter(|c| c.has_tag_name("attributes")))
        .enumerate()
    {
        if i >= 1024 {
            return Err(err("too many animators"));
        }
        let attrs = b
            .children()
            .filter_map(|a| Some((a.attribute("name")?, a.attribute("value")?)))
            .collect::<std::collections::BTreeMap<_, _>>();
        let get = |k: &str| attrs.get(k).copied();
        let ty = get("Type").ok_or_else(|| err("missing animator type"))?;
        let &(_, op) = TYPES
            .iter()
            .find(|t| t.0 == ty)
            .ok_or_else(|| err(format!("unknown scene animator {ty}")))?;
        let vector = |rt: &mut Rt, k: &str, def: [f32; 3], scale: f32| -> Result<V> {
            let v = get(k).map(tuple::<3>).transpose()?.unwrap_or(def);
            Ok(O(value(
                rt,
                "vector3df",
                &v.map(|x| F((x * scale) as f64)),
            )?))
        };
        let num = |k: &str, def: f32| -> Result<V> {
            Ok(F(get(k).map(float).transpose()?.unwrap_or(def) as f64))
        };
        let time = |k: &str, def: u32| -> Result<V> {
            Ok(I(get(k)
                .map(str::parse::<u32>)
                .transpose()
                .map_err(err)?
                .unwrap_or(def) as i64))
        };
        let looping =
            I(get("Loop").is_none_or(|s| s == "1" || s.eq_ignore_ascii_case("true")) as i64);
        let mut args = match ty {
            "rotation" => vec![vector(rt, "Rotation", [0.3, 0., 0.], 1.)?],
            "flyStraight" => vec![
                vector(rt, "Start", [0.; 3], 1.)?,
                vector(rt, "End", [100.; 3], 1.)?,
                time("TimeForWay", 10000)?,
                looping,
            ],
            "flyCircle" => vec![
                vector(rt, "Center", [0.; 3], 1.)?,
                num("Radius", 10.)?,
                num("Speed", 0.001)?,
                vector(rt, "Direction", [0., 1., 0.], 1.)?,
            ],
            "deletion" => vec![time("Time", 5000)?],
            // The native format stores gravity per millisecond and does
            // not serialize the world selector. Scripts may attach one later.
            "collisionResponse" => vec![
                V::Null,
                O(node),
                vector(rt, "Radius", [30., 60., 30.], 1.)?,
                vector(rt, "Gravity", [0., -0.1, 0.], 1000.)?,
                vector(rt, "Translation", [0.; 3], 1.)?,
                F(0.0005),
            ],
            "followSpline" => vec![num("Speed", 1.)?, num("Tightness", 0.5)?],
            "texture" => vec![time("TimePerFrame", 250)?, looping],
            _ => return Err(err("scene animator")),
        };
        let a = if matches!(ty, "followSpline" | "texture") {
            let prefix = if ty == "texture" { "Texture" } else { "Point" };
            for i in 1..=attrs.len() {
                let k = format!("{prefix}{i}");
                let Some(v) = get(&k) else { break };
                if i > 65536 {
                    return Err(err("animator key limit"));
                }
                if ty == "texture" {
                    if !v.is_empty() {
                        args.push(rt.call_object_method(d, "getTexture", vec![Str(v.into())])?);
                    }
                } else {
                    args.push(vector(rt, &k, [0.; 3], 1.)?);
                }
            }
            animator::sequence(rt, op, args)
        } else {
            rt.call_object_method(m, op, args)?
        };
        rt.call_object_method(node, "addAnimator", vec![a])?;
    }
    Ok(())
}
