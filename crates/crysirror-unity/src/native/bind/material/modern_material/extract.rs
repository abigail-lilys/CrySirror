// SPDX-License-Identifier: MPL-2.0
//! 6000.6–7 combine the two ShaderLab names, flags, type, raw four
//! default components and texture dimension into one metadata query.
use super::{
    CLASS_SHADER, CORE, Runtime, SHADER, Shared, TypeSig, Value, host, managed_utf16, mono6,
    register,
};
use crate::native::{bind::binding_spans::Allocator, math::put};

const METHOD: &str = "GetValuesForExtractMaterialProperty_Injected";
const OUTPUTS: [&str; 4] = [
    "UnityEngine.Rendering.ShaderPropertyFlags",
    "UnityEngine.Rendering.ShaderPropertyType",
    "UnityEngine.Vector4",
    "UnityEngine.Rendering.TextureDimension",
];

pub(super) fn install(vm: &mut Runtime, e: &Shared, allocator: Allocator) {
    let Some((asm, _)) = vm
        .assemblies()
        .find(|(_, a)| a.name == CORE && mono6::verified_linux_core(e, a.module_version_id))
    else {
        return;
    };
    let (Ok(owner), Ok(method)) = (
        vm.find_type(asm, SHADER),
        vm.find_method(asm, SHADER, METHOD, 8),
    ) else {
        return;
    };
    let Some(params) = vm
        .assembly(asm)
        .ok()
        .and_then(|a| a.method(method.token).ok())
        .map(|m| m.signature.params.clone())
    else {
        return;
    };
    let [TypeSig::I, TypeSig::I4, first, second, rest @ ..] = params.as_slice() else {
        return;
    };
    let Some((_, span)) = managed_utf16::parameter(vm, asm, first) else {
        return;
    };
    if first != second || rest.len() != 4 {
        return;
    }
    for (arg, name) in rest.iter().zip(OUTPUTS) {
        let TypeSig::ByRef(inner) = arg else { return };
        let Ok(ty) = vm.signature_type(asm, inner, &[], &[]) else {
            return;
        };
        if vm.type_name(&ty).ok().as_deref() != Some(name) {
            return;
        }
    }
    register(
        vm,
        e,
        asm,
        SHADER,
        METHOD,
        &[
            "System.IntPtr",
            "System.Int32",
            "UnityEngine.Bindings.ManagedSpanWrapper&",
            "UnityEngine.Bindings.ManagedSpanWrapper&",
            "UnityEngine.Rendering.ShaderPropertyFlags&",
            "UnityEngine.Rendering.ShaderPropertyType&",
            "UnityEngine.Vector4&",
            "UnityEngine.Rendering.TextureDimension&",
        ],
        &params,
        &TypeSig::Void,
        move |e, vm, args| {
            let [
                raw,
                index,
                name,
                description,
                flags,
                kind,
                defaults,
                dimension,
            ] = args
            else {
                return Err(host("unexpected Shader property extraction ABI"));
            };
            let object = mono6::asset_receiver(e, vm, &owner, CLASS_SHADER, raw)?;
            let id = e.world()?.id(&object)?;
            let info = super::super::shader_info(e, id)?;
            let property = usize::try_from(index.as_i32()?)
                .ok()
                .and_then(|i| info.properties.get(i))
                .ok_or_else(|| host("invalid Shader property index"))?;
            managed_utf16::typed_referenced_value(vm, name, &span)?;
            managed_utf16::typed_referenced_value(vm, description, &span)?;
            put(vm, flags, Value::I32(property.flags as i32))?;
            put(vm, kind, Value::I32(property.ty as i32))?;
            e.layouts.put_vec4(vm, defaults, property.default.into())?;
            put(vm, dimension, Value::I32(property.texture_dim as i32))?;
            allocator.write_pair(
                vm,
                (name, &property.name),
                (description, &property.description),
            )?;
            Ok(None)
        },
    );
}

#[cfg(test)]
pub(super) fn exercise(
    vm: &mut Runtime,
    engine: &super::Engine,
    asm: usize,
    shader: &Value,
) -> anyhow::Result<()> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    let get = vm.find_method(asm, SHADER, "GetValuesForExtractMaterialProperty", 8)?;
    assert!(vm.assembly(asm)?.method(get.token)?.body.is_some());
    let mut args = vec![shader.clone(), Value::I32(2)];
    let mut roots = Vec::new();
    for ty in ["System.String", "System.String"]
        .into_iter()
        .chain(OUTPUTS)
    {
        let t = if ty == "System.String" {
            vm.builtin(ty)
        } else {
            vm.find_type(asm, ty)?
        };
        let init = vm.default_value(&t)?;
        let array = vm.new_array(t, vec![init])?;
        roots.push(vm.root(array)?);
        args.push(Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 }));
    }
    let bytes = vm.resource_usage()?.native_buffer_bytes;
    for _ in 0..32 {
        vm.invoke(get.clone(), &args)?;
        assert_eq!(bytes, vm.resource_usage()?.native_buffer_bytes);
    }
    let read = |vm: &Runtime, i: usize| {
        let Value::ByRef(r) = &args[i] else {
            unreachable!()
        };
        vm.read_byref(r)
    };
    for (i, expected) in [(2, "_ProbeTex"), (3, "水面 🫧")] {
        let v = read(vm, i)?;
        assert_eq!(String::from_utf16(&vm.string_value(&v)?)?, expected);
    }
    for (i, expected) in [(4, 128), (5, 4), (7, 3)] {
        assert_eq!(read(vm, i)?.as_i32()?, expected);
    }
    let value = read(vm, 6)?;
    assert_eq!(
        engine.layouts.vec4(vm, &value)?.to_array(),
        [0.25, 0.5, 0.75, 1.0]
    );
    assert_eq!(bytes, vm.resource_usage()?.native_buffer_bytes);
    args[1] = Value::I32(-1);
    assert!(vm.invoke(get, &args).is_err());
    assert_eq!(bytes, vm.resource_usage()?.native_buffer_bytes);
    Ok(())
}
