// SPDX-License-Identifier: MPL-2.0
//! `Matrix32` and `Matrix44` (krkrz `common/visual/opengl/Matrix32Intf.*`,
//! `Matrix44Intf.*`). Matrix32 keeps `a[6]` with x' = a0 x + a2 y + a4 and
//! y' = a1 x + a3 y + a5; Matrix44 keeps a column-major glm `mat4` and the
//! glm 0.9.9 right-handed, -1..1 depth projection formulas.
use super::*;

fn mat(rt: &Rt, h: H) -> Result<[f32; 6]> {
    rt.host().gpu.matrices.get(&h.0).copied().ok_or_else(|| err("Matrix32 instance required"))
}
pub(super) fn matrix32(rt: &Rt, v: &V) -> Option<[f32; 6]> {
    obj_of(rt, v).and_then(|h| rt.host().gpu.matrices.get(&h.0).copied())
}
pub(super) fn set32(rt: &mut Rt, h: H, m: [f32; 6]) {
    st(rt).matrices.insert(h.0, m);
}
fn put(rt: &mut Rt, t: Option<H>, f: impl FnOnce(&mut [f32; 6])) -> Result<V> {
    let h = this_of(rt, t, "Matrix32")?;
    let mut m = mat(rt, h)?;
    f(&mut m);
    set32(rt, h, m);
    Ok(V::Void)
}
const IDENTITY: [f32; 6] = [1., 0., 0., 1., 0., 0.];
fn deg(d: f64) -> f32 {
    d as f32 * std::f32::consts::PI / 180.
}
fn translate(tx: f32, ty: f32) -> [f32; 6] {
    [1., 0., 0., 1., tx, ty]
}
fn scale(sx: f32, sy: f32) -> [f32; 6] {
    [sx, 0., 0., sy, 0., 0.]
}
fn rotate(d: f32) -> [f32; 6] {
    let r = d * std::f32::consts::PI / 180.;
    let (s, c) = r.sin_cos();
    [c, s, -s, c, 0., 0.]
}
fn skew_x(a: f32) -> [f32; 6] {
    [1., 0., a.tan(), 1., 0., 0.]
}
fn skew_y(a: f32) -> [f32; 6] {
    [1., a.tan(), 0., 1., 0., 0.]
}
/// `Multiply(t, s)`: t becomes t followed by s.
fn multiply(t: &mut [f32; 6], s: &[f32; 6]) {
    let t0 = t[0] * s[0] + t[1] * s[2];
    let t2 = t[2] * s[0] + t[3] * s[2];
    let t4 = t[4] * s[0] + t[5] * s[2] + s[4];
    t[1] = t[0] * s[1] + t[1] * s[3];
    t[3] = t[2] * s[1] + t[3] * s[3];
    t[5] = t[4] * s[1] + t[5] * s[3] + s[5];
    t[0] = t0;
    t[2] = t2;
    t[4] = t4;
}
fn premultiply(t: &mut [f32; 6], s: &[f32; 6]) {
    let mut s2 = *s;
    multiply(&mut s2, t);
    *t = s2;
}
fn f(a: &[V], i: usize) -> Result<f32> {
    Ok(real(a, i)? as f32)
}
fn other(rt: &Rt, a: &[V]) -> Result<[f32; 6]> {
    matrix32(rt, arg(a, 0)?).ok_or_else(|| err("Matrix32 instance required"))
}
fn vector(m: &M4, v: [f32; 4]) -> [f32; 4] {
    std::array::from_fn(|r| (0..4).map(|k| m[k][r] * v[k]).sum())
}

fn install32(rt: &mut Rt) {
    let c = class(rt, "Matrix32", |rt, t, a| {
        let h = this_of(rt, t, "Matrix32")?;
        let m = if a.len() == 6 { [f(&a, 0)?, f(&a, 1)?, f(&a, 2)?, f(&a, 3)?, f(&a, 4)?, f(&a, 5)?] } else { IDENTITY };
        set32(rt, h, m);
        Ok(V::Void)
    });
    method(rt, c, "set", |rt, t, a| {
        let h = this_of(rt, t, "Matrix32.set")?;
        mat(rt, h)?;
        let m = match a.len() {
            6 => [f(&a, 0)?, f(&a, 1)?, f(&a, 2)?, f(&a, 3)?, f(&a, 4)?, f(&a, 5)?],
            1 => {
                if let Some(m) = matrix32(rt, &a[0]) {
                    m
                } else {
                    let list = obj_of(rt, &a[0]).and_then(|o| rt.array_elements(o)).filter(|l| l.len() >= 6);
                    let list = list.ok_or_else(|| err("Matrix32.set: invalid parameter"))?;
                    let mut m = [0.; 6];
                    for (k, v) in m.iter_mut().enumerate() {
                        *v = list[k].to_real()? as f32;
                    }
                    m
                }
            }
            _ => return Err(TjsError::bad_param_count()),
        };
        set32(rt, h, m);
        Ok(V::Void)
    });
    method(rt, c, "reset", |rt, t, _| put(rt, t, |m| *m = IDENTITY));
    method(rt, c, "setTranslate", |rt, t, a| {
        let (x, y) = (f(&a, 0)?, f(&a, 1)?);
        put(rt, t, |m| *m = translate(x, y))
    });
    method(rt, c, "setScale", |rt, t, a| {
        let (x, y) = (f(&a, 0)?, f(&a, 1)?);
        put(rt, t, |m| *m = scale(x, y))
    });
    method(rt, c, "setRotate", |rt, t, a| {
        let d = f(&a, 0)?;
        put(rt, t, |m| *m = rotate(d))
    });
    method(rt, c, "setSkewX", |rt, t, a| {
        let d = deg(real(&a, 0)?);
        put(rt, t, |m| *m = skew_x(d))
    });
    method(rt, c, "setSkewY", |rt, t, a| {
        let d = deg(real(&a, 0)?);
        put(rt, t, |m| *m = skew_y(d))
    });
    method(rt, c, "translate", |rt, t, a| {
        let s = translate(f(&a, 0)?, f(&a, 1)?);
        put(rt, t, |m| premultiply(m, &s))
    });
    method(rt, c, "rotate", |rt, t, a| {
        let d = f(&a, 0)?;
        let s = if a.len() < 3 {
            rotate(d)
        } else {
            // T(p) R T(-p), each composed with Multiply like the original.
            let (px, py) = (f(&a, 1)?, f(&a, 2)?);
            let mut r = rotate(d);
            multiply(&mut r, &translate(px, py));
            let mut t2 = translate(-px, -py);
            multiply(&mut t2, &r);
            t2
        };
        put(rt, t, |m| premultiply(m, &s))
    });
    method(rt, c, "scale", |rt, t, a| {
        let s = scale(f(&a, 0)?, f(&a, 1)?);
        put(rt, t, |m| premultiply(m, &s))
    });
    method(rt, c, "preScale", |rt, t, a| {
        let s = scale(f(&a, 0)?, f(&a, 1)?);
        put(rt, t, |m| multiply(m, &s))
    });
    method(rt, c, "skewX", |rt, t, a| {
        let s = skew_x(deg(real(&a, 0)?));
        put(rt, t, |m| premultiply(m, &s))
    });
    // The original SkewY builds its matrix with SetSkewX.
    method(rt, c, "skewY", |rt, t, a| {
        let s = skew_x(deg(real(&a, 0)?));
        put(rt, t, |m| premultiply(m, &s))
    });
    method(rt, c, "multiply", |rt, t, a| {
        let s = other(rt, &a)?;
        put(rt, t, |m| multiply(m, &s))
    });
    method(rt, c, "premultiply", |rt, t, a| {
        let s = other(rt, &a)?;
        put(rt, t, |m| premultiply(m, &s))
    });
    // transform(x, y) stores the result into its two argument variables.
    method(rt, c, "transform", |rt, t, a| {
        need(&a, 2)?;
        let m = mat(rt, this_of(rt, t, "Matrix32.transform")?)?.map(f64::from);
        let (x, y) = (real(&a, 0)?, real(&a, 1)?);
        rt.write_native_reals(0, &[m[0]*x + m[2]*y + m[4], m[1]*x + m[3]*y + m[5]]);
        Ok(V::Void)
    });
    read_only(rt, c, "array", |rt, h| {
        let m = mat(rt, h)?;
        Ok(V::Object(rt.alloc_array_object(m.iter().map(|v| V::Real(f64::from(*v))).collect())))
    });
    for (k, name) in ["m11", "m12", "m21", "m22", "m31", "m32"].into_iter().enumerate() {
        rt.register_object_native_property(
            c,
            name,
            move |rt, t| Ok(V::Real(f64::from(mat(rt, this_of(rt, t, name)?)?[k]))),
            move |rt, t, v| {
                let x = v.to_real()? as f32;
                put(rt, t, |m| m[k] = x).map(|_| ())
            },
        );
    }
}

type M4 = [[f32; 4]; 4];
const I4: M4 = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [0., 0., 0., 1.]];
fn mat4(rt: &Rt, h: H) -> Result<M4> {
    rt.host().gpu.matrices44.get(&h.0).copied().ok_or_else(|| err("Matrix44 instance required"))
}
fn other4(rt: &Rt, v: &V) -> Option<M4> {
    obj_of(rt, v).and_then(|h| rt.host().gpu.matrices44.get(&h.0).copied())
}
fn put4(rt: &mut Rt, t: Option<H>, f: impl FnOnce(&mut M4)) -> Result<V> {
    let h = this_of(rt, t, "Matrix44")?;
    let mut m = mat4(rt, h)?;
    f(&mut m);
    st(rt).matrices44.insert(h.0, m);
    Ok(V::Void)
}
/// glm `a * b` (column-major).
fn mul4(a: &M4, b: &M4) -> M4 {
    std::array::from_fn(|c| std::array::from_fn(|r| (0..4).map(|k| a[k][r] * b[c][k]).sum()))
}
fn inverse4(m: &M4) -> M4 {
    // Cofactor expansion (glm::inverse).
    let a: Vec<f32> = m.iter().flatten().copied().collect();
    let mut inv = [0f32; 16];
    inv[0] = a[5] * a[10] * a[15] - a[5] * a[11] * a[14] - a[9] * a[6] * a[15] + a[9] * a[7] * a[14] + a[13] * a[6] * a[11] - a[13] * a[7] * a[10];
    inv[4] = -a[4] * a[10] * a[15] + a[4] * a[11] * a[14] + a[8] * a[6] * a[15] - a[8] * a[7] * a[14] - a[12] * a[6] * a[11] + a[12] * a[7] * a[10];
    inv[8] = a[4] * a[9] * a[15] - a[4] * a[11] * a[13] - a[8] * a[5] * a[15] + a[8] * a[7] * a[13] + a[12] * a[5] * a[11] - a[12] * a[7] * a[9];
    inv[12] = -a[4] * a[9] * a[14] + a[4] * a[10] * a[13] + a[8] * a[5] * a[14] - a[8] * a[6] * a[13] - a[12] * a[5] * a[10] + a[12] * a[6] * a[9];
    inv[1] = -a[1] * a[10] * a[15] + a[1] * a[11] * a[14] + a[9] * a[2] * a[15] - a[9] * a[3] * a[14] - a[13] * a[2] * a[11] + a[13] * a[3] * a[10];
    inv[5] = a[0] * a[10] * a[15] - a[0] * a[11] * a[14] - a[8] * a[2] * a[15] + a[8] * a[3] * a[14] + a[12] * a[2] * a[11] - a[12] * a[3] * a[10];
    inv[9] = -a[0] * a[9] * a[15] + a[0] * a[11] * a[13] + a[8] * a[1] * a[15] - a[8] * a[3] * a[13] - a[12] * a[1] * a[11] + a[12] * a[3] * a[9];
    inv[13] = a[0] * a[9] * a[14] - a[0] * a[10] * a[13] - a[8] * a[1] * a[14] + a[8] * a[2] * a[13] + a[12] * a[1] * a[10] - a[12] * a[2] * a[9];
    inv[2] = a[1] * a[6] * a[15] - a[1] * a[7] * a[14] - a[5] * a[2] * a[15] + a[5] * a[3] * a[14] + a[13] * a[2] * a[7] - a[13] * a[3] * a[6];
    inv[6] = -a[0] * a[6] * a[15] + a[0] * a[7] * a[14] + a[4] * a[2] * a[15] - a[4] * a[3] * a[14] - a[12] * a[2] * a[7] + a[12] * a[3] * a[6];
    inv[10] = a[0] * a[5] * a[15] - a[0] * a[7] * a[13] - a[4] * a[1] * a[15] + a[4] * a[3] * a[13] + a[12] * a[1] * a[7] - a[12] * a[3] * a[5];
    inv[14] = -a[0] * a[5] * a[14] + a[0] * a[6] * a[13] + a[4] * a[1] * a[14] - a[4] * a[2] * a[13] - a[12] * a[1] * a[6] + a[12] * a[2] * a[5];
    inv[3] = -a[1] * a[6] * a[11] + a[1] * a[7] * a[10] + a[5] * a[2] * a[11] - a[5] * a[3] * a[10] - a[9] * a[2] * a[7] + a[9] * a[3] * a[6];
    inv[7] = a[0] * a[6] * a[11] - a[0] * a[7] * a[10] - a[4] * a[2] * a[11] + a[4] * a[3] * a[10] + a[8] * a[2] * a[7] - a[8] * a[3] * a[6];
    inv[11] = -a[0] * a[5] * a[11] + a[0] * a[7] * a[9] + a[4] * a[1] * a[11] - a[4] * a[3] * a[9] - a[8] * a[1] * a[7] + a[8] * a[3] * a[5];
    inv[15] = a[0] * a[5] * a[10] - a[0] * a[6] * a[9] - a[4] * a[1] * a[10] + a[4] * a[2] * a[9] + a[8] * a[1] * a[6] - a[8] * a[2] * a[5];
    let det = a[0] * inv[0] + a[1] * inv[4] + a[2] * inv[8] + a[3] * inv[12];
    std::array::from_fn(|c| std::array::from_fn(|r| inv[c * 4 + r] / det))
}
/// glm::rotate(angle, axis): the rotation matrix about the normalized axis.
fn rotation(angle: f32, v: [f32; 3]) -> M4 {
    let (s, c) = angle.sin_cos();
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let a = v.map(|x| x / len);
    let t = a.map(|x| x * (1. - c));
    let mut r = I4;
    r[0][0] = c + t[0] * a[0];
    r[0][1] = t[0] * a[1] + s * a[2];
    r[0][2] = t[0] * a[2] - s * a[1];
    r[1][0] = t[1] * a[0] - s * a[2];
    r[1][1] = c + t[1] * a[1];
    r[1][2] = t[1] * a[2] + s * a[0];
    r[2][0] = t[2] * a[0] + s * a[1];
    r[2][1] = t[2] * a[1] - s * a[0];
    r[2][2] = c + t[2] * a[2];
    r
}
fn zero_proj(far: f32, near: f32) -> M4 {
    let mut m = [[0.; 4]; 4];
    m[2][2] = -(far + near) / (far - near);
    m[2][3] = -1.;
    m[3][2] = -(2. * far * near) / (far - near);
    m
}
fn norm(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    v.map(|x| x / l)
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn v3(a: &[V], i: usize) -> Result<[f32; 3]> {
    Ok([f(a, i)?, f(a, i + 1)?, f(a, i + 2)?])
}
fn z_or(a: &[V], i: usize, d: f32) -> Result<f32> {
    if a.len() > i { f(a, i) } else { Ok(d) }
}
fn need(a: &[V], n: usize) -> Result<()> {
    if a.len() < n { Err(TjsError::bad_param_count()) } else { Ok(()) }
}

fn install44(rt: &mut Rt) {
    let c = class(rt, "Matrix44", |rt, t, _| {
        let h = this_of(rt, t, "Matrix44")?;
        st(rt).matrices44.insert(h.0, I4);
        Ok(V::Void)
    });
    method(rt, c, "set", |rt, t, a| {
        let h = this_of(rt, t, "Matrix44.set")?;
        mat4(rt, h)?;
        let flat: Vec<f32> = match a.len() {
            16 => (0..16).map(|i| f(&a, i)).collect::<Result<_>>()?,
            1 => {
                if let Some(m) = other4(rt, &a[0]) {
                    m.iter().flatten().copied().collect()
                } else {
                    let list = obj_of(rt, &a[0]).and_then(|o| rt.array_elements(o)).filter(|l| l.len() >= 16);
                    let list = list.ok_or_else(|| err("Matrix44.set: invalid parameter"))?;
                    list[..16].iter().map(|v| Ok(v.to_real()? as f32)).collect::<Result<_>>()?
                }
            }
            _ => return Err(TjsError::bad_param_count()),
        };
        let m: M4 = std::array::from_fn(|c| std::array::from_fn(|r| flat[c * 4 + r]));
        st(rt).matrices44.insert(h.0, m);
        Ok(V::Void)
    });
    method(rt, c, "reset", |rt, t, _| put4(rt, t, |m| *m = I4));
    method(rt, c, "setTranslate", |rt, t, a| {
        need(&a, 2)?;
        let v = [f(&a, 0)?, f(&a, 1)?, z_or(&a, 2, 0.)?];
        put4(rt, t, |m| m[3][..3].copy_from_slice(&v))
    });
    method(rt, c, "setScale", |rt, t, a| {
        need(&a, 2)?;
        let v = [f(&a, 0)?, f(&a, 1)?, z_or(&a, 2, 1.)?];
        put4(rt, t, |m| (0..3).for_each(|i| m[i][i] = v[i]))
    });
    method(rt, c, "setRotate", |rt, t, a| {
        need(&a, 4)?;
        let r = rotation(deg(real(&a, 0)?), v3(&a, 1)?);
        put4(rt, t, |m| *m = r)
    });
    method(rt, c, "setRotateZ", |rt, t, a| {
        let (s, co) = deg(real(&a, 0)?).sin_cos();
        put4(rt, t, |m| {
            m[0][0] = co;
            m[1][0] = s;
            m[0][1] = -s;
            m[1][1] = co;
        })
    });
    for (name, k) in [("add", 0u8), ("sub", 1), ("mul", 2), ("div", 3)] {
        rt.register_object_native(c, name, move |rt: &mut Rt, t, a: Vec<V>| {
            let o = other4(rt, arg(&a, 0)?).ok_or_else(|| err("Matrix44 instance required"))?;
            put4(rt, t, |m| {
                *m = match k {
                    0 => std::array::from_fn(|c| std::array::from_fn(|r| m[c][r] + o[c][r])),
                    1 => std::array::from_fn(|c| std::array::from_fn(|r| m[c][r] - o[c][r])),
                    2 => mul4(m, &o),
                    _ => mul4(m, &inverse4(&o)),
                }
            })
        });
    }
    method(rt, c, "translate", |rt, t, a| {
        need(&a, 2)?;
        let v = [f(&a, 0)?, f(&a, 1)?, z_or(&a, 2, 0.)?];
        put4(rt, t, |m| {
            let col: [f32; 4] = std::array::from_fn(|r| m[0][r] * v[0] + m[1][r] * v[1] + m[2][r] * v[2] + m[3][r]);
            m[3] = col;
        })
    });
    method(rt, c, "rotate", |rt, t, a| {
        need(&a, 4)?;
        let r = rotation(deg(real(&a, 0)?), v3(&a, 1)?);
        put4(rt, t, |m| *m = mul4(m, &r))
    });
    // RotateX composes T(p) R T(-p) with the class's Multiply/Premultiply
    // (glm matrices start as the identity).
    method(rt, c, "rotateX", |rt, t, a| {
        need(&a, 4)?;
        let p = v3(&a, 1)?;
        let (s, co) = deg(real(&a, 0)?).sin_cos();
        let mut tr = I4;
        tr[3][..3].copy_from_slice(&p);
        let mut r = I4;
        r[1][1] = co;
        r[1][2] = s;
        r[2][1] = -s;
        r[2][2] = co;
        // Multiply(m1, m2) stores m1 * m2; Premultiply(m2, m1) stores m1 * m2.
        let r = mul4(&r, &tr);
        let mut back = I4;
        back[3][..3].copy_from_slice(&p.map(|x| -x));
        let tt = mul4(&back, &r);
        put4(rt, t, |m| *m = mul4(&tt, m))
    });
    method(rt, c, "scale", |rt, t, a| {
        need(&a, 2)?;
        let v = [f(&a, 0)?, f(&a, 1)?, z_or(&a, 2, 1.)?];
        put4(rt, t, |m| (0..3).for_each(|i| m[i] = m[i].map(|x| x * v[i])))
    });
    method(rt, c, "ortho", |rt, t, a| {
        need(&a, 4)?;
        let [l, r, b, tp] = [f(&a, 0)?, f(&a, 1)?, f(&a, 2)?, f(&a, 3)?];
        let depth = if a.len() >= 6 { Some((f(&a, 4)?, f(&a, 5)?)) } else { None };
        put4(rt, t, |m| {
            *m = I4;
            m[0][0] = 2. / (r - l);
            m[1][1] = 2. / (tp - b);
            m[3][0] = -(r + l) / (r - l);
            m[3][1] = -(tp + b) / (tp - b);
            match depth {
                Some((n, fa)) => {
                    m[2][2] = -2. / (fa - n);
                    m[3][2] = -(fa + n) / (fa - n);
                }
                None => m[2][2] = -1.,
            }
        })
    });
    method(rt, c, "frustum", |rt, t, a| {
        need(&a, 6)?;
        let [l, r, b, tp, n, fa] = [f(&a, 0)?, f(&a, 1)?, f(&a, 2)?, f(&a, 3)?, f(&a, 4)?, f(&a, 5)?];
        put4(rt, t, |m| {
            *m = zero_proj(fa, n);
            m[0][0] = 2. * n / (r - l);
            m[1][1] = 2. * n / (tp - b);
            m[2][0] = (r + l) / (r - l);
            m[2][1] = (tp + b) / (tp - b);
        })
    });
    // glm::perspective takes the vertical field of view in radians.
    method(rt, c, "perspective", |rt, t, a| {
        need(&a, 4)?;
        let [fovy, aspect, n, fa] = [f(&a, 0)?, f(&a, 1)?, f(&a, 2)?, f(&a, 3)?];
        put4(rt, t, |m| {
            let th = (fovy / 2.).tan();
            *m = zero_proj(fa, n);
            m[0][0] = 1. / (aspect * th);
            m[1][1] = 1. / th;
        })
    });
    method(rt, c, "perspectiveFov", |rt, t, a| {
        need(&a, 5)?;
        let [fov, w, h, n, fa] = [f(&a, 0)?, f(&a, 1)?, f(&a, 2)?, f(&a, 3)?, f(&a, 4)?];
        put4(rt, t, |m| {
            let hh = (0.5 * fov).cos() / (0.5 * fov).sin();
            *m = zero_proj(fa, n);
            m[0][0] = hh * h / w;
            m[1][1] = hh;
        })
    });
    method(rt, c, "lookAt", |rt, t, a| {
        need(&a, 9)?;
        let (eye, center, up) = (v3(&a, 0)?, v3(&a, 3)?, v3(&a, 6)?);
        let fw = norm([center[0] - eye[0], center[1] - eye[1], center[2] - eye[2]]);
        let s = norm(cross(fw, up));
        let u = cross(s, fw);
        put4(rt, t, |m| {
            *m = I4;
            for i in 0..3 {
                m[i][0] = s[i];
                m[i][1] = u[i];
                m[i][2] = -fw[i];
            }
            m[3][0] = -dot(s, eye);
            m[3][1] = -dot(u, eye);
            m[3][2] = dot(fw, eye);
        })
    });
    // mulVector(x, y, z, w) and the static project(model, proj, viewport,
    // x, y, z) store their results into the argument variables.
    method(rt, c, "mulVector", |rt, t, a| {
        need(&a, 4)?;
        let m = mat4(rt, this_of(rt, t, "Matrix44.mulVector")?)?;
        let v = [real(&a, 0)? as f32, real(&a, 1)? as f32, real(&a, 2)? as f32, real(&a, 3)? as f32];
        rt.write_native_reals(0, &vector(&m, v).map(f64::from));
        Ok(V::Void)
    });
    method(rt, c, "project", |rt, _, a| {
        need(&a, 6)?;
        let model = other4(rt, &a[0]).ok_or_else(|| err("Matrix44 model required"))?;
        let projection = other4(rt, &a[1]).ok_or_else(|| err("Matrix44 projection required"))?;
        let viewport = obj_of(rt, &a[2]).ok_or_else(|| err("Rect viewport required"))?;
        let [l, t, r, b] = crate::native_rect::edges_of(rt, viewport)?.map(|x| x as f32);
        let v = [real(&a, 3)? as f32, real(&a, 4)? as f32, real(&a, 5)? as f32, 1.];
        let [x, y, z, w] = vector(&projection, vector(&model, v));
        // glm::projectNO maps clip depth from [-w,w] to window depth [0,1].
        let unit = |n: f32| (n / w) * 0.5 + 0.5;
        rt.write_native_reals(3, &[l + unit(x)*(r-l), t + unit(y)*(b-t), unit(z)].map(f64::from));
        Ok(V::Void)
    });
    read_only(rt, c, "array", |rt, h| {
        let m = mat4(rt, h)?;
        Ok(V::Object(rt.alloc_array_object(m.iter().flatten().map(|v| V::Real(f64::from(*v))).collect())))
    });
    for i in 0..4 {
        for j in 0..4 {
            let name: &'static str = ["m11", "m12", "m13", "m14", "m21", "m22", "m23", "m24", "m31", "m32", "m33", "m34", "m41", "m42", "m43", "m44"][i * 4 + j];
            rt.register_object_native_property(
                c,
                name,
                move |rt, t| Ok(V::Real(f64::from(mat4(rt, this_of(rt, t, name)?)?[i][j]))),
                move |rt, t, v| {
                    let x = v.to_real()? as f32;
                    put4(rt, t, |m| m[i][j] = x).map(|_| ())
                },
            );
        }
    }
}

pub(super) fn install(rt: &mut Rt) {
    install32(rt);
    install44(rt);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rotate_about_a_point_keeps_the_point() {
        let (px, py) = (3., 4.);
        let mut r = rotate(90.);
        multiply(&mut r, &translate(px, py));
        let mut t2 = translate(-px, -py);
        multiply(&mut t2, &r);
        let x = px * t2[0] + py * t2[2] + t2[4];
        let y = px * t2[1] + py * t2[3] + t2[5];
        assert!((x - px).abs() < 1e-4 && (y - py).abs() < 1e-4);
        let i = mul4(&rotation(0.7, [0., 0., 1.]), &inverse4(&rotation(0.7, [0., 0., 1.])));
        for c in 0..4 {
            for r in 0..4 {
                assert!((i[c][r] - I4[c][r]).abs() < 1e-5);
            }
        }
    }
}
