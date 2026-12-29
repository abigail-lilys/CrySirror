// SPDX-License-Identifier: MPL-2.0
//! Endpoint convenience properties are views of the authored curve and
//! gradient, not independent renderer fields. The actual bake consumes them.
use super::*;
use crate::native::bind::values::{self, Curve, Key};

const CURVE: &str = "m_Parameters.widthCurve";
const GRADIENT: &str = "m_Parameters.colorGradient";
const WIDTH_EPSILON: f32 = 1e-6;

fn curve(f: &Fields) -> Curve {
    match props::field(f, CURVE) {
        Some(managed::Value::Struct(f)) => values::curve_from_fields(f),
        _ => Curve::default(),
    }
}

fn gradient(f: &Fields) -> GradientData {
    match props::field(f, GRADIENT) {
        Some(managed::Value::Struct(f)) => values::gradient_from_fields(f),
        _ => GradientData::default(),
    }
}

fn endpoint<T>(keys: &[T], last: bool) -> Option<&T> {
    if last { keys.last() } else { keys.first() }
}

fn width(e: &Engine, id: i32, last: bool) -> R<f32> {
    props::with_fields(e, id, |f, _| {
        endpoint(&curve(f).keys, last).map_or(1., |k| k.value) * bake::width_multiplier(f)
    })
}

fn set_width(e: &Engine, id: i32, last: bool, value: f32) -> R<()> {
    let (mut c, factor) = props::with_fields(e, id, |f, _| (curve(f), bake::width_multiplier(f)))?;
    let relative = value / factor;
    // Do not publish non-finite authored mesh state if the supplied
    // multiplier or endpoint produces an invalid quotient.
    if !value.is_finite() || !factor.is_finite() || !relative.is_finite() {
        return Err(host("unsupported ribbon endpoint width"));
    }
    if c.keys.is_empty() {
        // The existing serialized empty/default ribbon is uniformly unit-wide.
        c.keys.push(Key {
            value: 1.,
            ..Default::default()
        });
        c.keys.push(Key {
            time: 1.,
            value: 1.,
            ..Default::default()
        });
    }
    if last && c.keys.len() == 1 {
        c.keys.push(Key {
            time: 1.,
            value: relative,
            ..Default::default()
        });
    } else {
        let k = if last {
            c.keys.last_mut()
        } else {
            c.keys.first_mut()
        }
        .unwrap();
        if (k.value - relative).abs() <= WIDTH_EPSILON {
            return Ok(());
        }
        k.value = relative;
    }
    props::update_fields(e, id, |f| {
        let fields = crate::native::bind::particles::curve_fields(&c);
        props::set_field(f, CURVE, managed::Value::Struct(fields));
    })
}

// Clamp/round Color32 as the six native getter/setter pairs do, not raw
// unclamped HDR state or a second color-space conversion.
fn ldr(c: [f32; 4]) -> [f32; 4] {
    c.map(|x| ((x.clamp(0., 1.) * 255. + 0.5).trunc() as u8) as f32 / 255.)
}
fn first_color(g: &GradientData) -> [f32; 4] {
    let c = g.colors.first().map_or([1.; 3], |k| k.0);
    [c[0], c[1], c[2], g.alphas.first().map_or(1., |k| k.0)]
}

fn set_color(e: &Engine, id: i32, last: bool, color: [f32; 4]) -> R<()> {
    if !color.iter().all(|c| c.is_finite()) {
        return Err(host("unsupported ribbon endpoint color"));
    }
    let c = ldr(color);
    let rgb = [c[0], c[1], c[2]];
    let mut g = props::with_fields(e, id, |f, _| gradient(f))?;
    if !last && ldr(first_color(&g)) == c {
        return Ok(());
    }
    fn write<T: Copy>(keys: &mut Vec<(T, f32)>, last: bool, value: T, default: T) {
        if keys.is_empty() {
            keys.push((default, 0.));
        }
        if last && keys.len() == 1 {
            keys.push((value, 1.));
        } else {
            let entry = if last {
                keys.last_mut()
            } else {
                keys.first_mut()
            }
            .unwrap();
            entry.0 = value;
        }
    }
    write(&mut g.colors, last, rgb, [1.; 3]);
    write(&mut g.alphas, last, c[3], 1.);
    props::update_fields(e, id, |f| {
        props::set_field(f, GRADIENT, managed::Value::Struct(gradient_fields(&g)));
    })
}

pub(super) fn install(vm: &mut Runtime, owner: &Owner<'_>) {
    let Ok(color) = vm.find_type(owner.ty.assembly, "UnityEngine.Color") else {
        return;
    };
    let color_ref = (
        "UnityEngine.Color&",
        TypeSig::ByRef(Box::new(TypeSig::ValueType(color.token))),
    );
    for (tag, last) in [("start", false), ("end", true)] {
        owner.install(
            vm,
            &format!("get_{tag}Width_Injected"),
            &[],
            &TypeSig::R4,
            move |e, _, id, _| Ok(Some(Value::F32(width(e, id, last)?))),
        );
        owner.install(
            vm,
            &format!("set_{tag}Width_Injected"),
            &[FLOAT],
            &TypeSig::Void,
            move |e, _, id, a| {
                let [Value::F32(v)] = a else {
                    return Err(host("ribbon endpoint width requires Single"));
                };
                set_width(e, id, last, *v)?;
                Ok(None)
            },
        );
        for (verb, write) in [("get", false), ("set", true)] {
            let ty = color.clone();
            owner.install(
                vm,
                &format!("{verb}_{tag}Color_Injected"),
                std::slice::from_ref(&color_ref),
                &TypeSig::Void,
                move |e, vm, id, a| {
                    if !valid_reference(vm, &a[0], Some(&ty))? {
                        return Err(host(
                            "ribbon endpoint color requires an exact Color reference",
                        ));
                    }
                    if write {
                        set_color(e, id, last, e.layouts.color(vm, &a[0])?)?;
                    } else {
                        let g = props::with_fields(e, id, |f, _| gradient(f))?;
                        let c = if last {
                            g.evaluate(1.)
                        } else {
                            first_color(&g)
                        };
                        e.layouts.put_color(vm, &a[0], ldr(c))?;
                    }
                    Ok(None)
                },
            );
        }
    }
}

fn subject(e: &Engine, a: &[Value]) -> R<i32> {
    e.world()?.id(&a[0])
}

/// The same views where the accessors are plain internal calls.
pub(in crate::native::bind::lines) fn install_calls(vm: &mut Runtime, e: &Shared, owner: &'static str) {
    for (tag, last) in [("start", false), ("end", true)] {
        let names = |verb: &str, part: &str| [format!("{verb}_{tag}{part}"), format!("INTERNAL_{verb}_{tag}{part}"), format!("{verb}_{tag}{part}_Injected")];
        let (get, set) = (names("get", "Width"), names("set", "Width"));
        on(vm, e, owner, &[&get[0]], 0, false, move |e, _, a| Ok(Some(Value::F32(width(e, subject(e, a)?, last)?))));
        on(vm, e, owner, &[&set[0]], 1, false, move |e, _, a| {
            set_width(e, subject(e, a)?, last, crate::native::math::f32_arg(&a[1])?)?;
            Ok(None)
        });
        let (get, set) = (names("get", "Color"), names("set", "Color"));
        on(vm, e, owner, &[&get[1], &get[2]], 1, false, move |e, vm, a| {
            let g = props::with_fields(e, subject(e, a)?, |f, _| gradient(f))?;
            let c = if last { g.evaluate(1.) } else { first_color(&g) };
            e.layouts.put_color(vm, &a[1], ldr(c))?;
            Ok(None)
        });
        on(vm, e, owner, &[&set[1], &set[2]], 1, false, move |e, vm, a| {
            let c = e.layouts.color(vm, &a[1])?;
            set_color(e, subject(e, a)?, last, c)?;
            Ok(None)
        });
    }
}
