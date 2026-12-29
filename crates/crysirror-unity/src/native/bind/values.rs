// SPDX-License-Identifier: MPL-2.0
//! Engine-allocated value classes reached through `m_Ptr`: AnimationCurve,
//! Gradient, RectOffset and GUIStyle payloads.
mod gradient;
mod ortho;
mod curve_keys;
mod weighted;
use super::on;
use crate::managed::Fields;
use crate::native::{Engine, R, Shared, host, math::f32_arg};
use crysirror_dotnet::clr::{ObjectRef, Runtime, Value};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Key {
    pub time: f32,
    pub value: f32,
    pub in_tangent: f32,
    pub out_tangent: f32,
    pub mode: i32,
    pub in_weight: f32,
    pub out_weight: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Curve {
    pub keys: Vec<Key>,
    pub pre: i32,
    pub post: i32,
    pub rotation_order: i32,
}

impl Default for Curve {
    fn default() -> Self {
        Self { keys: Vec::new(), pre: 2, post: 2, rotation_order: 4 }
    }
}

impl Curve {
    fn wrap(&self, t: f32, mode: i32) -> f32 {
        let (a, b) = (self.keys[0].time, self.keys[self.keys.len() - 1].time);
        let len = b - a;
        if len <= 0.0 {
            return a;
        }
        match mode {
            // Loop, PingPong.
            1 => a + (t - a).rem_euclid(len),
            0 => {
                let x = (t - a).rem_euclid(2.0 * len);
                a + if x > len { 2.0 * len - x } else { x }
            }
            _ => t.clamp(a, b),
        }
    }

    pub fn evaluate(&self, t: f32) -> f32 {
        let n = self.keys.len();
        if n == 0 {
            return 0.0;
        }
        if n == 1 {
            return self.keys[0].value;
        }
        let t = if t < self.keys[0].time {
            self.wrap(t, self.pre)
        } else if t > self.keys[n - 1].time {
            self.wrap(t, self.post)
        } else {
            t
        };
        if t == self.keys[n - 1].time { return self.keys[n - 1].value; }
        let i = self.keys.partition_point(|k| k.time <= t).clamp(1, n - 1);
        let (k0, k1) = (self.keys[i - 1], self.keys[i]);
        let dt = k1.time - k0.time;
        if dt <= 0.0 {
            return k1.value;
        }
        if !k0.out_tangent.is_finite() || !k1.in_tangent.is_finite() {
            return k0.value;
        }
        let s = (t - k0.time) / dt;
        if k0.mode & 2 != 0 || k1.mode & 1 != 0 {
            return weighted::sample(k0, k1, s);
        }
        let (s2, s3) = (s * s, s * s * s);
        let m0 = k0.out_tangent * dt;
        let m1 = k1.in_tangent * dt;
        (2.0 * s3 - 3.0 * s2 + 1.0) * k0.value
            + (s3 - 2.0 * s2 + s) * m0
            + (s3 - s2) * m1
            + (-2.0 * s3 + 3.0 * s2) * k1.value
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GradientData {
    pub colors: Vec<([f32; 3], f32)>,
    pub alphas: Vec<(f32, f32)>,
    pub mode: i32,
}

impl Default for GradientData {
    fn default() -> Self {
        Self { colors: vec![([1.0; 3], 0.0), ([1.0; 3], 1.0)], alphas: vec![(1.0, 0.0), (1.0, 1.0)], mode: 0 }
    }
}

impl GradientData {
    pub fn evaluate(&self, t: f32) -> [f32; 4] {
        fn sample<const N: usize>(keys: &[([f32; N], f32)], t: f32, fixed: bool) -> [f32; N] {
            if keys.is_empty() {
                return [1.0; N];
            }
            if t <= keys[0].1 {
                return keys[0].0;
            }
            for w in keys.windows(2) {
                if t <= w[1].1 {
                    if fixed {
                        return w[1].0;
                    }
                    let span = (w[1].1 - w[0].1).max(1e-6);
                    let s = (t - w[0].1) / span;
                    let mut out = [0.0; N];
                    for (i, o) in out.iter_mut().enumerate() {
                        *o = w[0].0[i] + (w[1].0[i] - w[0].0[i]) * s;
                    }
                    return out;
                }
            }
            keys[keys.len() - 1].0
        }
        let fixed = self.mode == 1;
        let c = sample(&self.colors, t, fixed);
        let alphas: Vec<([f32; 1], f32)> = self.alphas.iter().map(|&(a, t)| ([a], t)).collect();
        let a = sample(&alphas, t, fixed);
        [c[0], c[1], c[2], a[0]]
    }
}

#[derive(Clone, Debug)]
pub(crate) enum NativeValue {
    Curve(Curve),
    Gradient(GradientData),
    Offset([i32; 4]),
    Style(Fields),
    Event(super::vfx::Attributes),
    Spawner(super::vfx::spawner::State),
    Expressions(super::vfx::spawner::Expressions),
    /// A MaterialPropertyBlock's values.
    Block(crate::native::gfx::MaterialData),
}

impl Engine {
    pub(crate) fn native_new(&self, v: NativeValue) -> R<isize> {
        let mut t = self.natives.lock().map_err(|_| host("native value lock"))?;
        t.1 += 1;
        let id = t.1;
        t.0.insert(id, v);
        Ok(id)
    }
    pub(crate) fn native_get(&self, ptr: isize) -> R<NativeValue> {
        self.natives
            .lock()
            .map_err(|_| host("native value lock"))?
            .0
            .get(&ptr)
            .cloned()
            .ok_or_else(|| host("released native value"))
    }
    pub(crate) fn native_set(&self, ptr: isize, v: NativeValue) -> R<()> {
        self.natives.lock().map_err(|_| host("native value lock"))?.0.insert(ptr, v);
        Ok(())
    }
    pub(crate) fn native_drop(&self, ptr: isize) {
        if let Ok(mut t) = self.natives.lock() {
            t.0.remove(&ptr);
        }
    }
}

pub(super) fn ptr(vm: &mut Runtime, this: &Value) -> R<isize> {
    match vm.get_field(this.as_object()?, "m_Ptr")? {
        Value::NativeInt(p) => Ok(p),
        Value::I64(p) => Ok(p as isize),
        other => Err(host(format!("m_Ptr is {}", other.kind()))),
    }
}

pub(super) fn wrap_curve(e: &Engine, vm: &mut Runtime, curve: Curve) -> R<Value> {
    let ty = e.managed_type(vm, "UnityEngine.AnimationCurve")?;
    let obj = vm.new_object(&ty)?;
    let ptr = e.native_new(NativeValue::Curve(curve))?;
    if let Err(err) = vm.set_field(obj, "m_Ptr", Value::NativeInt(ptr)) {
        e.native_drop(ptr);
        return Err(err);
    }
    Ok(Value::Object(obj))
}

fn curve(e: &Engine, vm: &mut Runtime, this: &Value) -> R<(isize, Curve)> {
    let p = ptr(vm, this)?;
    match e.native_get(p)? {
        NativeValue::Curve(c) => Ok((p, c)),
        _ => Err(host("m_Ptr is not an AnimationCurve")),
    }
}

const KEY: &str = "UnityEngine.Keyframe";

fn key_from(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Key> {
    let c = e.layouts.read(vm, KEY, v)?;
    let g = |i: usize| c.get(i).copied().unwrap_or(0.0);
    Ok(Key { time: g(0), value: g(1), in_tangent: g(2), out_tangent: g(3), mode: g(4) as i32, in_weight: g(5), out_weight: g(6) })
}

fn key_value(e: &Engine, vm: &mut Runtime, k: &Key) -> R<Value> {
    e.layouts.make(vm, KEY, &[k.time, k.value, k.in_tangent, k.out_tangent, k.mode as f32, k.in_weight, k.out_weight])
}

fn keys_from(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Vec<Key>> {
    let mut keys = Vec::new();
    for item in super::renamed6000::elements(vm, v)? {
        keys.push(key_from(e, vm, &item)?);
    }
    keys.sort_by(|a, b| a.time.total_cmp(&b.time));
    Ok(keys)
}

/// A serialized `AnimationCurve`.
pub(crate) fn curve_from_fields(f: &Fields) -> Curve {
    let num = |v: &crate::managed::Value| match v {
        crate::managed::Value::Float(x) => *x as f32,
        crate::managed::Value::Int(i) => *i as f32,
        crate::managed::Value::String(s) if s == "Infinity" => f32::INFINITY,
        crate::managed::Value::String(s) if s == "-Infinity" => f32::NEG_INFINITY,
        _ => 0.0,
    };
    let mut c = Curve { keys: Vec::new(), pre: f.int("m_PreInfinity").unwrap_or(2) as i32, post: f.int("m_PostInfinity").unwrap_or(2) as i32, rotation_order: f.int("m_RotationOrder").unwrap_or(4) as i32 };
    for k in f.array("m_Curve").unwrap_or(&[]) {
        if let crate::managed::Value::Struct(k) = k {
            let g = |n: &str| k.get(n).map(num).unwrap_or(0.0);
            c.keys.push(Key {
                time: g("time"),
                value: g("value"),
                in_tangent: g("inSlope"),
                out_tangent: g("outSlope"),
                mode: g("weightedMode") as i32,
                in_weight: g("inWeight"),
                out_weight: g("outWeight"),
            });
        }
    }
    c
}

/// A serialized `Gradient`.
pub(crate) fn gradient_from_fields(f: &Fields) -> GradientData {
    let nc = f.int("m_NumColorKeys").unwrap_or(2) as usize;
    let na = f.int("m_NumAlphaKeys").unwrap_or(2) as usize;
    let mut g = GradientData { colors: Vec::new(), alphas: Vec::new(), mode: f.int("m_Mode").unwrap_or(0) as i32 };
    for i in 0..8 {
        let name = format!("key{i}");
        let key = if let Some(color) = f.fields(&name) {
            // JSON members need not follow the type-tree channel order.
            ["r", "g", "b", "a"].map(|channel| match color.get(channel) {
                Some(crate::managed::Value::Float(x)) => *x as f32,
                Some(crate::managed::Value::Int(i)) => *i as f32,
                _ => 1.,
            })
        } else {
            f.components(&name).filter(|c| c.len() >= 4)
                .map(|c| [c[0], c[1], c[2], c[3]]).unwrap_or([1.0; 4])
        };
        if i < nc {
            let t = f.int(&format!("ctime{i}")).unwrap_or(0) as f32 / 65535.0;
            g.colors.push(([key[0], key[1], key[2]], t));
        }
        if i < na {
            let t = f.int(&format!("atime{i}")).unwrap_or(0) as f32 / 65535.0;
            g.alphas.push((key[3], t));
        }
    }
    g
}

/// These managed objects have native state and no serializable CLR fields.
/// Instantiate constructs a fresh owner first, then copies the actual value
/// into that owner's handle. The two owners must never share a native slot.
pub(crate) fn copy_inline(
    e: &Engine, vm: &mut Runtime, src: ObjectRef, dst: ObjectRef, name: &str,
) -> R<bool> {
    if !matches!(name, "UnityEngine.AnimationCurve" | "UnityEngine.Gradient" | "UnityEngine.RectOffset") {
        return Ok(false);
    }
    let source = ptr(vm, &Value::Object(src))?;
    let target = ptr(vm, &Value::Object(dst))?;
    if source == target {
        return Err(host("inline native value aliases its source"));
    }
    let payload = e.native_get(source)?;
    e.native_set(target, payload)?;
    Ok(true)
}

/// Serialized engine payloads of inline value classes.
pub(crate) fn restore_native(e: &Engine, vm: &mut Runtime, class: &str, obj: ObjectRef, f: &Fields) -> R<()> {
    let p = ptr(vm, &Value::Object(obj))?;
    match class {
        "UnityEngine.AnimationCurve" => {
            let c = curve_from_fields(f);
            e.native_set(p, NativeValue::Curve(c))
        }
        "UnityEngine.Gradient" => {
            let g = gradient_from_fields(f);
            e.native_set(p, NativeValue::Gradient(g))
        }
        "UnityEngine.RectOffset" => {
            let g = |n: &str| f.int(n).unwrap_or(0) as i32;
            e.native_set(p, NativeValue::Offset([g("m_Left"), g("m_Right"), g("m_Top"), g("m_Bottom")]))
        }
        _ => e.native_set(p, NativeValue::Style(f.clone())),
    }
}

/// A managed `AnimationCurve` or `Gradient` owning a new native slot.
pub(crate) fn native_object(e: &Engine, vm: &mut Runtime, class: &str, f: &Fields) -> R<Value> {
    let ty = e.managed_type(vm, class)?;
    let obj = vm.new_object(&ty)?;
    // No constructor ran, so the object has no native slot yet.
    let slot = e.native_new(NativeValue::Style(Fields::default()))?;
    let restored = vm.set_field(obj, "m_Ptr", Value::NativeInt(slot)).map_err(Into::into).and_then(|()| restore_native(e, vm, class, obj, f));
    if let Err(err) = restored {
        e.native_drop(slot);
        return Err(err);
    }
    // From 2023 the finalizer releases only slots marked as owned.
    for field in vm.instance_fields(&ty)? {
        if vm.assembly(field.assembly)?.field(field.token)?.name == "m_RequiresNativeCleanup" {
            vm.set_field(obj, "m_RequiresNativeCleanup", Value::I32(1))?;
        }
    }
    Ok(Value::Object(obj))
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    const AC: &str = "UnityEngine.AnimationCurve";
    on(vm, e, AC, &["Internal_Create"], 1, true, |e, vm, a| {
        let keys = keys_from(e, vm, &a[0])?;
        let p = e.native_new(NativeValue::Curve(Curve { keys, ..Curve::default() }))?;
        Ok(Some(Value::NativeInt(p)))
    });
    if e.unity_version.starts_with("2.") {
        on(vm, e, AC, &[".ctor"], 0, false, |e, vm, a| {
            let p = e.native_new(NativeValue::Curve(Curve::default()))?;
            vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(p))?;
            Ok(None)
        });
    }
    // 2017.4: Init(Keyframe[]) stores m_Ptr itself.
    on(vm, e, AC, &["Init"], 1, false, |e, vm, a| {
        let keys = keys_from(e, vm, &a[1])?;
        let p = e.native_new(NativeValue::Curve(Curve { keys, ..Curve::default() }))?;
        vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(p))?;
        Ok(None)
    });
    on(vm, e, AC, &["Internal_Destroy"], 1, true, |e, _, a| {
        if let Value::NativeInt(p) = a[0] {
            e.native_drop(p);
        }
        Ok(None)
    });
    on(vm, e, AC, &["Cleanup"], 0, false, |e, vm, a| {
        if let Ok(p) = ptr(vm, &a[0]) {
            e.native_drop(p);
        }
        Ok(None)
    });
    on(vm, e, AC, &["Evaluate"], 1, false, |e, vm, a| {
        let (_, c) = curve(e, vm, &a[0])?;
        Ok(Some(Value::F32(c.evaluate(f32_arg(&a[1])?))))
    });
    on(vm, e, AC, &["GetKeys"], 0, false, |e, vm, a| {
        let (_, c) = curve(e, vm, &a[0])?;
        let mut values = Vec::new();
        for k in &c.keys {
            values.push(key_value(e, vm, k)?);
        }
        let ty = e.layouts.get(vm, KEY)?.ty;
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });
    on(vm, e, AC, &["SetKeys"], 1, false, |e, vm, a| {
        let (p, mut c) = curve(e, vm, &a[0])?;
        c.keys = keys_from(e, vm, &a[1])?;
        e.native_set(p, NativeValue::Curve(c))?;
        Ok(None)
    });
    on(vm, e, AC, &["ClearKeys"], 0, false, |e, vm, a| {
        let (p, mut c) = curve(e, vm, &a[0])?;
        c.keys.clear();
        e.native_set(p, NativeValue::Curve(c))?;
        Ok(None)
    });
    on(vm, e, AC, &["Internal_CopyFrom"], 1, false, |e, vm, a| {
        let p = ptr(vm, &a[0])?;
        let source = e.native_get(a[1].as_native_int()?)?;
        if !matches!(source, NativeValue::Curve(_)) {
            return Err(host("the copied value is not an AnimationCurve"));
        }
        e.native_set(p, source)?;
        Ok(None)
    });
    curve_keys::install(vm, e);
    on(vm, e, AC, &["get_length"], 0, false, |e, vm, a| {
        let (_, c) = curve(e, vm, &a[0])?;
        Ok(Some(Value::I32(c.keys.len() as i32)))
    });
    for (name, pre) in [("get_preWrapMode", true), ("get_postWrapMode", false)] {
        on(vm, e, AC, &[name], 0, false, move |e, vm, a| {
            let (_, c) = curve(e, vm, &a[0])?;
            let internal = if pre { c.pre } else { c.post };
            Ok(Some(Value::I32(match internal { 0 => 4, 1 => 2, 3 => 0, _ => 8 })))
        });
    }
    for (name, pre) in [("set_preWrapMode", true), ("set_postWrapMode", false)] {
        on(vm, e, AC, &[name], 1, false, move |e, vm, a| {
            let (p, mut c) = curve(e, vm, &a[0])?;
            let mode = match a[1].as_i32()? { 0 => 3, 2 => 1, 4 => 0, _ => 2 };
            if pre { c.pre = mode } else { c.post = mode }
            e.native_set(p, NativeValue::Curve(c))?;
            Ok(None)
        });
    }

    gradient::install(vm, e);
    ortho::install(vm, e);
    const GR: &str = "UnityEngine.Gradient";
    on(vm, e, GR, &["Init"], 0, true, |e, _, _| {
        Ok(Some(Value::NativeInt(e.native_new(NativeValue::Gradient(GradientData::default()))?)))
    });
    on(vm, e, GR, &["Init"], 0, false, |e, vm, a| {
        let p = e.native_new(NativeValue::Gradient(GradientData::default()))?;
        vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(p))?;
        Ok(None)
    });
    on(vm, e, GR, &["Cleanup"], 0, false, |e, vm, a| {
        if let Ok(p) = ptr(vm, &a[0]) {
            e.native_drop(p);
        }
        Ok(None)
    });
    let gradient = |e: &Engine, vm: &mut Runtime, this: &Value| -> R<(isize, GradientData)> {
        let p = ptr(vm, this)?;
        match e.native_get(p)? {
            NativeValue::Gradient(g) => Ok((p, g)),
            _ => Err(host("m_Ptr is not a Gradient")),
        }
    };
    on(vm, e, GR, &["Evaluate"], 1, false, move |e, vm, a| {
        let (_, g) = gradient(e, vm, &a[0])?;
        let c = g.evaluate(f32_arg(&a[1])?);
        Ok(Some(e.layouts.new_color(vm, c)?))
    });
    on(vm, e, GR, &["Evaluate_Injected", "INTERNAL_CALL_Evaluate"], 2, false, move |e, vm, a| {
        let (_, g) = gradient(e, vm, &a[0])?;
        let c = g.evaluate(f32_arg(&a[1])?);
        e.layouts.put_color(vm, &a[2], c)?;
        Ok(None)
    });
    on(vm, e, GR, &["get_mode"], 0, false, move |e, vm, a| Ok(Some(Value::I32(gradient(e, vm, &a[0])?.1.mode))));
    on(vm, e, GR, &["set_mode"], 1, false, move |e, vm, a| {
        let (p, mut g) = gradient(e, vm, &a[0])?;
        g.mode = a[1].as_i32()?;
        e.native_set(p, NativeValue::Gradient(g))?;
        Ok(None)
    });

    const RO: &str = "UnityEngine.RectOffset";
    on(vm, e, RO, &["InternalCreate"], 0, true, |e, _, _| Ok(Some(Value::NativeInt(e.native_new(NativeValue::Offset([0; 4]))?))));
    on(vm, e, RO, &["Init"], 0, false, |e, vm, a| {
        let p = e.native_new(NativeValue::Offset([0; 4]))?;
        vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(p))?;
        Ok(None)
    });
    on(vm, e, RO, &["InternalDestroy"], 1, true, |e, _, a| {
        if let Value::NativeInt(p) = a[0] {
            e.native_drop(p);
        }
        Ok(None)
    });
    on(vm, e, RO, &["Cleanup"], 0, false, |e, vm, a| {
        if let Ok(p) = ptr(vm, &a[0]) {
            e.native_drop(p);
        }
        Ok(None)
    });
    for (i, side) in ["left", "right", "top", "bottom"].into_iter().enumerate() {
        let get: &'static str = Box::leak(format!("get_{side}").into_boxed_str());
        let set: &'static str = Box::leak(format!("set_{side}").into_boxed_str());
        on(vm, e, RO, &[get], 0, false, move |e, vm, a| {
            let p = ptr(vm, &a[0])?;
            let NativeValue::Offset(o) = e.native_get(p)? else { return Err(host("RectOffset")) };
            Ok(Some(Value::I32(o[i])))
        });
        on(vm, e, RO, &[set], 1, false, move |e, vm, a| {
            let p = ptr(vm, &a[0])?;
            let NativeValue::Offset(mut o) = e.native_get(p)? else { return Err(host("RectOffset")) };
            o[i] = a[1].as_i32()?;
            e.native_set(p, NativeValue::Offset(o))?;
            Ok(None)
        });
    }
    for (name, idx) in [("get_horizontal", [0usize, 1]), ("get_vertical", [2, 3])] {
        on(vm, e, RO, &[name], 0, false, move |e, vm, a| {
            let p = ptr(vm, &a[0])?;
            let NativeValue::Offset(o) = e.native_get(p)? else { return Err(host("RectOffset")) };
            Ok(Some(Value::I32(o[idx[0]] + o[idx[1]])))
        });
    }
    for (name, arity, static_call, sign) in [
        ("INTERNAL_CALL_Add", 3, true, 1.0f32),
        ("INTERNAL_CALL_Remove", 3, true, -1.0),
        ("Add_Injected", 2, false, 1.0),
        ("Remove_Injected", 2, false, -1.0),
    ] {
        on(vm, e, RO, &[name], arity, static_call, move |e, vm, args| {
            let NativeValue::Offset(sides) = e.native_get(ptr(vm, &args[0])?)? else { return Err(host("RectOffset")) };
            let [left, right, top, bottom] = sides.map(|v| v as f32 * sign);
            let [x, y, width, height] = e.layouts.rect(vm, &args[1])?;
            e.layouts.put_rect(vm, &args[2], [x - left, y - top, width + left + right, height + top + bottom])?;
            Ok(None)
        });
    }
}
