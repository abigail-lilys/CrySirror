// SPDX-License-Identifier: MPL-2.0
use super::{Engine, GradientData, NativeValue, R, Shared, host, on, ptr};
use crate::native::math::{boolean, f32_arg};
use crysirror_dotnet::clr::{Runtime, Value};

const GRADIENT: &str = "UnityEngine.Gradient";
const COLOR: &str = "UnityEngine.GradientColorKey";
const ALPHA: &str = "UnityEngine.GradientAlphaKey";

fn current(e: &Engine, vm: &mut Runtime, this: &Value) -> R<(isize, GradientData)> {
    let id = ptr(vm, this)?;
    let NativeValue::Gradient(g) = e.native_get(id)? else {
        return Err(host("invalid Gradient handle"));
    };
    Ok((id, g))
}

fn key_fields(
    e: &Engine,
    vm: &mut Runtime,
    ty: &str,
) -> R<[crysirror_dotnet::clr::value::FieldHandle; 2]> {
    e.layouts
        .get(vm, ty)?
        .fields
        .try_into()
        .map_err(|_| host(format!("unsupported {ty} layout")))
}

fn normalized_keys<T: Copy>(mut keys: Vec<(T, f32)>, default: T) -> R<Vec<(T, f32)>> {
    // Player Gradient stores key time as a normalized unsigned 16-bit value.
    for (_, t) in &mut keys {
        if !t.is_finite() {
            return Err(host("non-finite gradient time"));
        }
        *t = (t.clamp(0., 1.) * 65535.).round() / 65535.;
    }
    keys.sort_by(|a, b| a.1.total_cmp(&b.1));
    if keys.len() < 2 {
        let v = keys.first().map_or(default, |k| k.0);
        return Ok(vec![(v, 0.), (v, 1.)]);
    }
    Ok(keys)
}

fn read_keys<T: Copy>(
    e: &Engine,
    vm: &mut Runtime,
    array: &Value,
    ty: &str,
    default: T,
    mut read: impl FnMut(&mut Runtime, &Value) -> R<T>,
) -> R<Vec<(T, f32)>> {
    let [value, time] = key_fields(e, vm, ty)?;
    let items = crate::native::bind::renamed6000::elements(vm, array)?;
    if items.len() > 8 {
        return Err(host("gradient exceeds eight keys"));
    }
    let mut keys = Vec::with_capacity(items.len());
    for item in items {
        let Value::Struct(key) = item else {
            return Err(host("expected gradient key"));
        };
        let get = |field| {
            key.fields
                .get(field)
                .ok_or_else(|| host(format!("invalid {ty} key")))
        };
        keys.push((read(vm, get(&value)?)?, f32_arg(get(&time)?)?));
    }
    normalized_keys(keys, default)
}

fn write_keys<T: Copy>(
    e: &Engine,
    vm: &mut Runtime,
    ty: &str,
    keys: &[(T, f32)],
    mut write: impl FnMut(&mut Runtime, T) -> R<Value>,
) -> R<Value> {
    let [value, time] = key_fields(e, vm, ty)?;
    let ty = e.managed_type(vm, ty)?;
    let mut out = Vec::with_capacity(keys.len());
    for &(v, t) in keys {
        let Value::Struct(mut key) = vm.default_value(&ty)? else {
            return Err(host("gradient key type"));
        };
        key.fields.insert(value.clone(), write(vm, v)?);
        key.fields.insert(time.clone(), Value::F32(t));
        out.push(Value::Struct(key));
    }
    Ok(Value::Object(vm.new_array(ty, out)?))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for (method, colors, alphas) in [
        ("SetKeys", true, true),
        ("set_colorKeys", true, false),
        ("set_alphaKeys", false, true),
    ] {
        on(
            vm,
            e,
            GRADIENT,
            &[method],
            usize::from(colors) + usize::from(alphas),
            false,
            move |e, vm, a| {
                let (id, mut g) = current(e, vm, &a[0])?;
                if colors {
                    g.colors = read_keys(e, vm, &a[1], COLOR, [1.; 3], |vm, c| {
                        let [r, g, b, _] = e.layouts.color(vm, c)?;
                        Ok([r, g, b])
                    })?;
                }
                if alphas {
                    g.alphas = read_keys(e, vm, &a[1 + usize::from(colors)], ALPHA, 1., |_, v| {
                        f32_arg(v)
                    })?;
                }
                e.native_set(id, NativeValue::Gradient(g))?;
                Ok(None)
            },
        );
    }
    on(vm, e, GRADIENT, &["get_colorKeys"], 0, false, |e, vm, a| {
        let (_, g) = current(e, vm, &a[0])?;
        Ok(Some(write_keys(
            e,
            vm,
            COLOR,
            &g.colors,
            |vm, [r, g, b]| e.layouts.new_color(vm, [r, g, b, 1.]),
        )?))
    });
    on(vm, e, GRADIENT, &["get_alphaKeys"], 0, false, |e, vm, a| {
        let (_, g) = current(e, vm, &a[0])?;
        Ok(Some(write_keys(e, vm, ALPHA, &g.alphas, |_, v| {
            Ok(Value::F32(v))
        })?))
    });
    on(
        vm,
        e,
        GRADIENT,
        &["INTERNAL_CALL_Evaluate"],
        3,
        true,
        |e, vm, a| {
            let (_, g) = current(e, vm, &a[0])?;
            e.layouts
                .put_color(vm, &a[2], g.evaluate(f32_arg(&a[1])?))?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        GRADIENT,
        &["Internal_Equals"],
        1,
        false,
        |e, vm, a| {
            let (_, g) = current(e, vm, &a[0])?;
            let Value::NativeInt(id) = a[1] else {
                return Err(host("expected gradient handle"));
            };
            Ok(boolean(
                matches!(e.native_get(id)?, NativeValue::Gradient(other) if g == other),
            ))
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gradient_tracks_sort_and_sample_independently() {
        let g = GradientData {
            colors: normalized_keys(vec![([0., 0., 1.], 0.8), ([1., 0., 0.], 0.2)], [1.; 3])
                .unwrap(),
            alphas: normalized_keys(vec![(1., 1.), (0., 0.5)], 1.).unwrap(),
            mode: 0,
        };
        let c = g.evaluate(0.5);
        assert!((c[0] - 0.5).abs() < 1e-5 && (c[2] - 0.5).abs() < 1e-5 && c[3] == 0.);
        assert!(normalized_keys(vec![(1., f32::NAN)], 1.).is_err());
    }
}
