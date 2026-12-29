// SPDX-License-Identifier: MPL-2.0
//! Original recent Mono Object name and DebugLogHandler ABI.
//! Output strings use the domain-owned BindingsAllocator.
//! A guest IntPtr is a checked live object identity, never an address to dereference.
use crate::native::bind::binding_spans::Allocator;
use crate::native::{
    Engine, R, Shared,
    bind::{core, extras::get_field, managed_utf16, props::mono6},
    host, text, world,
};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, metadata::TypeSig, runtime::MethodKey};

const CORE: &str = "UnityEngine.CoreModule";
const OBJECT: &str = "UnityEngine.Object";
const HANDLER: &str = "UnityEngine.DebugLogHandler";
const LOG_TYPE: &str = "UnityEngine.LogType";
const LOG_OPTION: &str = "UnityEngine.LogOption";

fn id(engine: &Engine, vm: &mut Runtime, owner: &TypeHandle, raw: &Value) -> R<i32> {
    let Value::NativeInt(value) = raw else {
        return Err(host("expected Unity Object IntPtr"));
    };
    if *value == 0 {
        return Err(world::null_reference());
    }
    let id = i32::try_from(*value).map_err(|_| world::destroyed())?;
    let (value, ty) = {
        let w = engine.world()?;
        let object = w.obj(id)?;
        let value = Value::Object(object.wrapper.object());
        if w.try_id(&value) != Some(id) {
            return Err(world::destroyed());
        }
        (value, object.ty.clone())
    };
    if vm.runtime_type(&value)? != ty || vm.get_field(value.as_object()?, "m_CachedPtr")? != *raw {
        return Err(world::destroyed());
    }
    let mut current = ty;
    for _ in 0..64 {
        if &current == owner {
            return Ok(id);
        }
        if current.is_builtin() {
            break;
        }
        let Some(parent) = vm
            .assembly(current.assembly)?
            .type_def(current.token)?
            .extends
        else {
            break;
        };
        current = vm.resolve_type(current.assembly, parent, &current.generic_args, &[])?;
    }
    Err(world::destroyed())
}

fn target(engine: &Engine, id: i32) -> R<String> {
    let w = engine.world()?;
    core::object_name(&w, id)
}

fn route(
    vm: &mut Runtime,
    asm: usize,
    owner: &str,
    name: &str,
    params: &[TypeSig],
    ret: &TypeSig,
) -> bool {
    vm.find_method(asm, owner, name, params.len())
        .and_then(|handle| {
            Ok(mono6::matches_call(
                vm.assembly(asm)?.method(handle.token)?,
                params,
                ret,
            ))
        })
        .unwrap_or(false)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, allocator: Allocator) {
    let Some((asm, _)) = vm
        .assemblies()
        .find(|(_, a)| a.name == CORE && mono6::verified_linux_core(e, a.module_version_id))
    else {
        return;
    };
    let (Ok(owner), Ok(level), Ok(option)) = (
        vm.find_type(asm, OBJECT),
        vm.find_type(asm, LOG_TYPE),
        vm.find_type(asm, LOG_OPTION),
    ) else {
        return;
    };

    let raw_string = e.unity_version == "2023.1.22f1";
    let wide = if raw_string {
        None
    } else {
        vm.find_method(asm, OBJECT, "SetName_Injected", 2)
            .and_then(|m| {
                Ok(vm
                    .assembly(asm)?
                    .method(m.token)?
                    .signature
                    .params
                    .get(1)
                    .cloned())
            })
            .ok()
            .flatten()
            .and_then(|sig| managed_utf16::parameter(vm, asm, &sig))
    };
    if !raw_string && wide.is_none() {
        return;
    }
    let (name_arg, name_key) = wide
        .as_ref()
        .map_or((TypeSig::String, "System.String"), |(sig, _)| {
            (sig.clone(), "UnityEngine.Bindings.ManagedSpanWrapper&")
        });

    let (get_args, get_names, get_ret) = if raw_string {
        (vec![TypeSig::I], vec!["System.IntPtr"], TypeSig::String)
    } else {
        (
            vec![TypeSig::I, name_arg.clone()],
            vec!["System.IntPtr", name_key],
            TypeSig::Void,
        )
    };
    if route(vm, asm, OBJECT, "GetName_Injected", &get_args, &get_ret) {
        let e = e.clone();
        let owner = owner.clone();
        let span = wide.as_ref().map(|(_, ty)| ty.clone());
        let c_string_name = e.unity_version == "6000.7.0f1";
        vm.bind(
            MethodKey::new(OBJECT, "GetName_Injected", &get_names, true),
            move |vm, a| {
                let (raw, out) = match (a, &span) {
                    ([raw], None) => (raw, None),
                    ([raw, out], Some(ty)) => {
                        let parsed = managed_utf16::typed_referenced_value(vm, out, ty)?;
                        if get_field(vm, &parsed, "begin")?.as_native_int()? != 0
                            || get_field(vm, &parsed, "length")?.as_i32()? != 0
                        {
                            return Err(host("Unity Object names require a fresh output span"));
                        }
                        (raw, Some(out))
                    }
                    _ => return Err(host("unexpected Unity Object name result ABI")),
                };
                let id = id(&e, vm, &owner, raw)?;
                let name = target(&e, id)?;
                // The verified .7 native getter measures the vtable's UTF-8
                // name with strlen before handing the UTF-16 buffer to CIL.
                let name = if c_string_name {
                    name.split_once('\0')
                        .map_or(name.as_str(), |(prefix, _)| prefix)
                } else {
                    name.as_str()
                };
                if let Some(out) = out {
                    allocator.write_string(vm, out, name)?;
                    Ok(None)
                } else {
                    e.string(vm, name)
                }
            },
        );
    }

    if route(
        vm,
        asm,
        OBJECT,
        "SetName_Injected",
        &[TypeSig::I, name_arg.clone()],
        &TypeSig::Void,
    ) {
        let e = e.clone();
        let owner = owner.clone();
        let span = wide.as_ref().map(|(_, ty)| ty.clone());
        vm.bind(
            MethodKey::new(
                OBJECT,
                "SetName_Injected",
                &["System.IntPtr", name_key],
                true,
            ),
            move |vm, a| {
                let [raw, value] = a else {
                    return Err(host("unexpected Unity Object name input ABI"));
                };
                let id = id(&e, vm, &owner, raw)?;
                let name = match &span {
                    Some(ty) => {
                        managed_utf16::read(vm, value, ty, 1024 * 1024)?.unwrap_or_default()
                    }
                    None if value.is_null() => String::new(),
                    None => text(vm, value)?,
                };
                let mut w = e.world()?;
                core::set_object_name(&mut w, id, name)
            },
        );
    }

    let args = [
        TypeSig::ValueType(level.token),
        TypeSig::ValueType(option.token),
        name_arg,
        TypeSig::I,
    ];
    if route(
        vm,
        asm,
        HANDLER,
        "Internal_Log_Injected",
        &args,
        &TypeSig::Void,
    ) {
        let e = e.clone();
        let span = wide.as_ref().map(|(_, ty)| ty.clone());
        vm.bind(
            MethodKey::new(
                HANDLER,
                "Internal_Log_Injected",
                &[LOG_TYPE, LOG_OPTION, name_key, "System.IntPtr"],
                true,
            ),
            move |vm, a| {
                let [Value::I32(level), Value::I32(0 | 1), message, context] = a else {
                    return Err(host("unsupported Unity diagnostic log arguments"));
                };
                if context.as_native_int()? != 0 {
                    id(&e, vm, &owner, context)?;
                }
                let message = match &span {
                    Some(ty) => {
                        managed_utf16::read(vm, message, ty, 1024 * 1024)?.unwrap_or_default()
                    }
                    None if message.is_null() => String::new(),
                    None => text(vm, message)?,
                };
                let kind = match level {
                    0 => "Error",
                    1 => "Assert",
                    2 => "Warning",
                    3 => "Log",
                    4 => "Exception",
                    _ => return Err(host("unsupported Unity LogType")),
                };
                e.warn(format!("Debug.{kind}: {message}"));
                super::super::runtime::log_callbacks::notify(&e, vm, &message, "", *level)?;
                Ok(None)
            },
        );
    }
}
