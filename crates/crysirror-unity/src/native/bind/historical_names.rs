// SPDX-License-Identifier: MPL-2.0
//! Through 5.6 many native entrypoints took a property name, or no element
//! count, where the later `*Impl` entrypoint takes an ID and a count. The
//! operation is the same: adapt the operands and call the shared handler.
use super::{Runtime, Shared, Value, generated_wrappers::release, on};
use crate::native::text;

const MATERIAL: &str = "UnityEngine.Material";
const BLOCK: &str = "UnityEngine.MaterialPropertyBlock";
const SHADER: &str = "UnityEngine.Shader";
const GL: &str = "UnityEngine.GL";

#[derive(Clone, Copy, PartialEq)]
enum Tail {
    Same,
    /// The later entrypoint takes the array's length.
    Count,
    /// A `List<T>` argument; the later one takes its array and count.
    List,
}

/// Serve `name` with the handler already registered as `target`. `property`
/// is the operand which may be a property name instead of its ID.
#[allow(clippy::too_many_arguments)]
fn forward(vm: &mut Runtime, e: &Shared, ty: &'static str, name: &str, arity: usize, is_static: bool, target: &str, property: usize, tail: Tail) {
    if vm.has_any_binding(ty, name, arity, is_static) {
        return;
    }
    let target_arity = arity + usize::from(tail != Tail::Same);
    let Some(shared) = vm.named_callback(ty, target, target_arity, is_static) else { return };
    on(vm, e, ty, &[name], arity, is_static, move |e, vm, a| {
        let mut args = a.to_vec();
        if matches!(args[property], Value::Object(_)) {
            let name = text(vm, &args[property])?;
            args[property] = Value::I32(e.gfx()?.property_id(&name));
        }
        if tail != Tail::Same {
            let values = args.pop().unwrap_or(Value::Null);
            let (array, count) = if values.is_null() {
                (Value::Null, 0)
            } else if tail == Tail::List {
                let (array, count) = vm.list_backing(values.as_object()?)?;
                (Value::Object(array), count)
            } else {
                let count = vm.array_values(&values)?.len();
                (values, count)
            };
            args.extend([array, Value::I32(count as i32)]);
        }
        shared(vm, &args)
    });
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !(1..=5).contains(&release(&e.unity_version)) {
        return;
    }
    materials(vm, e);
    blocks(vm, e);
    shaders(vm, e);
    immediate(vm, e);
}

fn materials(vm: &mut Runtime, e: &Shared) {
    use Tail::{Count, List, Same};
    for (name, arity, is_static, target) in [
        ("GetFloat", 1, false, "GetFloatImpl"),
        ("SetFloat", 2, false, "SetFloatImpl"),
        ("GetTexture", 1, false, "GetTextureImpl"),
        ("SetTexture", 2, false, "SetTextureImpl"),
        ("INTERNAL_CALL_GetColor", 3, true, "INTERNAL_CALL_GetColorImpl"),
        ("INTERNAL_CALL_SetColor", 3, true, "INTERNAL_CALL_SetColorImpl"),
        ("INTERNAL_CALL_GetMatrix", 3, true, "INTERNAL_CALL_GetMatrixImpl"),
        ("INTERNAL_CALL_SetMatrix", 3, true, "INTERNAL_CALL_SetMatrixImpl"),
        ("INTERNAL_CALL_SetTextureOffset", 3, true, "INTERNAL_CALL_SetTextureOffsetImpl"),
        ("INTERNAL_CALL_SetTextureScale", 3, true, "INTERNAL_CALL_SetTextureScaleImpl"),
        ("Internal_GetTextureScaleAndOffset", 3, true, "INTERNAL_CALL_GetTextureScaleAndOffsetImpl"),
    ] {
        forward(vm, e, MATERIAL, name, arity, is_static, target, 1, Same);
    }
    for (name, first) in [("Internal_GetTextureScale", 0), ("Internal_GetTextureOffset", 2)] {
        if vm.has_any_binding(MATERIAL, name, 3, true) {
            continue;
        }
        on(vm, e, MATERIAL, &[name], 3, true, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let property = text(vm, &a[1])?;
            let material = super::material::material(e, vm, id)?;
            let [x, y] = material.textures.get(&property).map_or(
                if first == 0 { [1.0, 1.0] } else { [0.0, 0.0] },
                |t| if first == 0 { t.scale.to_array() } else { t.offset.to_array() },
            );
            let value = e.layouts.make(vm, "UnityEngine.Vector2", &[x, y])?;
            crate::native::math::put(vm, &a[2], value)?;
            Ok(None)
        });
    }
    for owner in [MATERIAL, BLOCK] {
        for kind in ["Float", "Vector", "Color", "Matrix"] {
            let target = format!("Set{kind}ArrayImpl");
            forward(vm, e, owner, &format!("Set{kind}Array"), 2, false, &target, 1, Count);
            forward(vm, e, owner, &target, 2, false, &target, 1, Count);
            forward(vm, e, owner, &format!("Set{kind}ArrayImplList"), 2, false, &target, 1, List);
        }
    }
}

fn blocks(vm: &mut Runtime, e: &Shared) {
    // Add* is the name these had before 4.6.
    for prefix in ["Set", "Add"] {
        forward(vm, e, BLOCK, &format!("{prefix}Float"), 2, false, "SetFloatImpl", 1, Tail::Same);
        forward(vm, e, BLOCK, &format!("{prefix}Texture"), 2, false, "SetTextureImpl", 1, Tail::Same);
        for kind in ["Color", "Vector", "Matrix"] {
            let target = format!("INTERNAL_CALL_Set{kind}Impl");
            forward(vm, e, BLOCK, &format!("INTERNAL_CALL_{prefix}{kind}"), 3, true, &target, 1, Tail::Same);
            // A release with its own setter keeps the obsolete name beside it.
            let own = format!("INTERNAL_CALL_Set{kind}");
            forward(vm, e, BLOCK, &format!("INTERNAL_CALL_{prefix}{kind}"), 3, true, &own, 1, Tail::Same);
        }
        for kind in ["Float", "Texture"] {
            let own = format!("Set{kind}");
            forward(vm, e, BLOCK, &format!("{prefix}{kind}"), 2, false, &own, 1, Tail::Same);
        }
    }
    for kind in ["Float", "Texture"] {
        forward(vm, e, BLOCK, &format!("Get{kind}"), 1, false, &format!("Get{kind}Impl"), 1, Tail::Same);
    }
    for kind in ["Vector", "Matrix"] {
        let target = format!("INTERNAL_CALL_Get{kind}Impl");
        forward(vm, e, BLOCK, &format!("INTERNAL_CALL_Get{kind}"), 3, true, &target, 1, Tail::Same);
    }
}

fn shaders(vm: &mut Runtime, e: &Shared) {
    for (name, target) in [
        ("SetGlobalFloat", "SetGlobalFloatImpl"),
        ("SetGlobalTexture", "SetGlobalTextureImpl"),
        ("INTERNAL_CALL_SetGlobalColor", "INTERNAL_CALL_SetGlobalColorImpl"),
        ("INTERNAL_CALL_SetGlobalMatrix", "INTERNAL_CALL_SetGlobalMatrixImpl"),
    ] {
        forward(vm, e, SHADER, name, 2, true, target, 0, Tail::Same);
    }
    for kind in ["Float", "Vector", "Matrix"] {
        let target = format!("SetGlobal{kind}ArrayImpl");
        forward(vm, e, SHADER, &format!("SetGlobal{kind}ArrayInternal"), 2, true, &target, 0, Tail::Count);
        forward(vm, e, SHADER, &target, 2, true, &target, 0, Tail::Count);
        forward(vm, e, SHADER, &format!("SetGlobal{kind}ArrayImplList"), 2, true, &target, 0, Tail::List);
    }
}

/// Immediate-mode calls which later split their struct into scalars.
fn immediate(vm: &mut Runtime, e: &Shared) {
    // The 1.x scalar callbacks live on the private call reached by the
    // framework relay. Lookup must follow the same rename as registration.
    fn scalar(vm: &Runtime, name: &str, count: usize) -> Option<crysirror_dotnet::clr::runtime::HostCallback> {
        vm.named_callback(GL, name, count, true)
            .or_else(|| vm.named_callback(GL, &format!("Internal_{name}Custom"), count, true))
    }
    /// Components of a struct operand, and the operands before it.
    fn spread(vm: &mut Runtime, e: &Shared, name: &str, kept: usize, color: bool, target: &str) {
        let width = if color { 4 } else { 3 };
        let Some(shared) = scalar(vm, target, kept + width) else { return };
        on(vm, e, GL, &[name], kept + 1, true, move |e, vm, a| {
            let mut args = a[..kept].to_vec();
            if color {
                args.extend(e.layouts.color(vm, &a[kept])?.map(Value::F32));
            } else {
                args.extend(e.layouts.vec3(vm, &a[kept])?.to_array().map(Value::F32));
            }
            shared(vm, &args)
        });
    }
    spread(vm, e, "INTERNAL_CALL_Vertex", 0, false, "Vertex3");
    spread(vm, e, "INTERNAL_CALL_TexCoord", 0, false, "TexCoord3");
    spread(vm, e, "INTERNAL_CALL_MultiTexCoord", 1, false, "MultiTexCoord3");
    spread(vm, e, "INTERNAL_CALL_Color", 0, true, "ImmediateColor");
    for (name, arity, target) in [("TexCoord2", 2, "TexCoord3"), ("MultiTexCoord2", 3, "MultiTexCoord3")] {
        if let Some(shared) = scalar(vm, target, arity + 1) {
            on(vm, e, GL, &[name], arity, true, move |_, vm, a| {
                let mut args = a.to_vec();
                args.push(Value::F32(0.0));
                shared(vm, &args)
            });
        }
    }
    for (name, arity, target) in [
        ("LoadPixelMatrixArgs", 4, "GLLoadPixelMatrixScript"),
        ("BeginInternal", 1, "Begin"),
        ("INTERNAL_CALL_Internal_Clear", 4, "INTERNAL_CALL_GLClear"),
    ] {
        if let Some(shared) = vm.named_callback(GL, target, arity, true) {
            on(vm, e, GL, &[name], arity, true, move |_, vm, a| shared(vm, a));
        }
    }
    // 4.1 added the depth operand, with 1 as its default.
    if let Some(shared) = vm.named_callback(GL, "INTERNAL_CALL_GLClear", 4, true) {
        on(vm, e, GL, &["INTERNAL_CALL_Clear"], 3, true, move |_, vm, a| {
            let mut args = a.to_vec();
            args.push(Value::F32(1.0));
            shared(vm, &args)
        });
    }
}
