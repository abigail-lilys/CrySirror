// SPDX-License-Identifier: MPL-2.0
//! Unity 6's original AsyncOperation marshaller uses an IntPtr carrier.
//! Its value here is an Engine-local operation id owned by one CLR heap,
//! never a native address. Only the exact original ABI gets these bindings.
use super::{
    Engine, Operation, R, Shared, enqueue_load, enqueue_unload, handle, scene_source, unload_ready,
};
use crate::native::bind::{managed_utf16, matches_static_icall as matches_call};
use crate::native::{host, math::bool_arg};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, metadata::TypeSig, runtime::MethodKey};

const AO: &str = "UnityEngine.AsyncOperation";
const SM: &str = "UnityEngine.SceneManagement.SceneManager";
const OPTIONS: &str = "UnityEngine.SceneManagement.UnloadSceneOptions";
const M: &str = "UnityEngine.AsyncOperation+BindingsMarshaller";

fn key(
    vm: &Runtime,
    a: usize,
    owner: &str,
    name: &str,
    params: &[(TypeSig, &str)],
    result: &TypeSig,
) -> Option<MethodKey> {
    let m = vm.find_method(a, owner, name, params.len()).ok()?;
    let code = vm.assembly(a).ok()?.method(m.token).ok()?;
    let abi = params.iter().map(|(s, _)| s.clone()).collect::<Vec<_>>();
    if !matches_call(code, &abi, result) {
        return None;
    }
    Some(MethodKey {
        type_name: owner.to_owned(),
        name: name.to_owned(),
        parameter_types: params
            .iter()
            .map(|(_, param)| (*param).to_owned())
            .collect(),
        is_static: true,
    })
}

fn native_id(a: &[Value]) -> R<isize> {
    match a.first() {
        Some(Value::NativeInt(id)) if *id > 0 => Ok(*id),
        _ => Err(host("expected a live Unity AsyncOperation handle")),
    }
}

fn with_live<T>(
    e: &Engine,
    vm: &mut Runtime,
    id: isize,
    run: impl FnOnce(&mut Operation) -> R<T>,
) -> R<T> {
    e.with_op(id, |op| {
        if op.owner_heap != vm.heap.id() {
            return Err(host("AsyncOperation belongs to another managed domain"));
        }
        let wrapper = op
            .native_owner
            .or_else(|| op.wrapper.as_ref().map(|w| w.object()))
            .ok_or_else(|| host("AsyncOperation was not associated with its managed wrapper"))?;
        if vm.get_field(wrapper, "m_Ptr")? != Value::NativeInt(id) {
            return Err(host("AsyncOperation wrapper no longer owns this handle"));
        }
        run(op)
    })?
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let version = e.unity_version.as_str();
    // 2023.1 uses a managed object and String instead; do not route it
    // through the IntPtr and ManagedSpanWrapper ABI for this release.
    if !version.starts_with("6000.") && version != "2023.2.22f1" {
        return;
    }
    let Some(a) = vm
        .assemblies()
        .find(|(_, a)| {
            a.name == "UnityEngine.CoreModule"
                && crate::native::bind::props::mono6::pointer_abi_profile(version, a.module_version_id)
        })
        .map(|(a, _)| a)
    else {
        return;
    };
    let Ok(ao) = vm.find_type(a, AO) else { return };
    let Ok(scene) = vm.find_type(a, handle::SCENE) else {
        return;
    };
    let Ok(options) = vm.find_type(a, OPTIONS) else {
        return;
    };
    if handle::SceneHandleLayout::from_scene(vm, &scene).is_err() {
        return;
    }
    let Ok(marshal) = vm.find_method(a, M, "ConvertToManaged", 1) else {
        return;
    };
    let Ok(ctor) = vm.find_method(a, AO, ".ctor", 1) else {
        return;
    };
    let Ok(assembly) = vm.assembly(a) else { return };
    let Ok(marshal_il) = assembly.method(marshal.token) else {
        return;
    };
    let Ok(ctor_il) = assembly.method(ctor.token) else {
        return;
    };
    if marshal_il.signature.has_this
        || marshal_il.signature.params != [TypeSig::I]
        || marshal_il.signature.return_type != TypeSig::Class(ao.token)
        || !ctor_il.signature.has_this
        || ctor_il.signature.params != [TypeSig::I]
        || ctor_il.signature.return_type != TypeSig::Void
        || ctor_il.body.is_none()
        || !marshal_il.body.as_ref().is_some_and(|body| {
            body.code
                .windows(5)
                .any(|c| c[0] == 0x73 && c[1..] == ctor.token.to_le_bytes())
        })
    {
        return;
    }

    let ptr = [(TypeSig::I, "System.IntPtr")];
    let Some(set_managed) = key(
        vm,
        a,
        AO,
        "InternalSetManagedObject",
        &[
            (TypeSig::I, "System.IntPtr"),
            (TypeSig::Class(ao.token), AO),
        ],
        &TypeSig::Void,
    ) else {
        return;
    };
    let Ok(set_managed_method) = vm.find_method(a, AO, "InternalSetManagedObject", 2) else {
        return;
    };
    if !ctor_il.body.as_ref().is_some_and(|body| {
        body.code
            .windows(5)
            .any(|c| c[0] == 0x28 && c[1..] == set_managed_method.token.to_le_bytes())
    }) {
        return;
    }
    let Some(destroy) = key(vm, a, AO, "InternalDestroy", &ptr, &TypeSig::Void) else {
        return;
    };
    let Some(unload) = key(
        vm,
        a,
        SM,
        "UnloadSceneAsyncInternal_Injected",
        &[
            (
                TypeSig::ByRef(Box::new(TypeSig::ValueType(scene.token))),
                "UnityEngine.SceneManagement.Scene&",
            ),
            (TypeSig::ValueType(options.token), OPTIONS),
        ],
        &TypeSig::I,
    ) else {
        return;
    };

    let get = |name, result| key(vm, a, AO, name, &ptr, &result);
    let set = |name, ty, desc| {
        key(
            vm,
            a,
            AO,
            name,
            &[(TypeSig::I, "System.IntPtr"), (ty, desc)],
            &TypeSig::Void,
        )
    };
    let (
        Some(done),
        Some(progress),
        Some(priority),
        Some(set_priority),
        Some(activation),
        Some(set_activation),
    ) = (
        get("get_isDone_Injected", TypeSig::Bool),
        get("get_progress_Injected", TypeSig::R4),
        get("get_priority_Injected", TypeSig::I4),
        set("set_priority_Injected", TypeSig::I4, "System.Int32"),
        get("get_allowSceneActivation_Injected", TypeSig::Bool),
        set(
            "set_allowSceneActivation_Injected",
            TypeSig::Bool,
            "System.Boolean",
        ),
    )
    else {
        return;
    };

    let engine = e.clone();
    vm.bind(unload, move |vm, a| {
        let [argument @ Value::ByRef(_), options] = a else {
            return Err(host("UnloadSceneAsync requires a typed Scene ByRef"));
        };
        if options.as_i32()? != 0 {
            return Err(host(
                "only UnloadSceneOptions.None is supported by this path",
            ));
        }
        let id = handle::scene_id(vm, &scene, argument)?;
        if !unload_ready(&engine, id)? {
            return Ok(Some(Value::NativeInt(0)));
        }
        let op = allocate_operation(&engine, vm, false, |op| enqueue_unload(&engine, id, op))?;
        Ok(Some(Value::NativeInt(op)))
    });

    let engine = e.clone();
    vm.bind(set_managed, move |vm, a| {
        let id = native_id(a)?;
        let Some(object) = a.get(1) else {
            return Err(host("missing AsyncOperation wrapper"));
        };
        let wrapper = object.as_object()?;
        let kind = engine.with_op(id, |o| o.resource_async.as_ref().map(|r| r.request.clone()))?;
        if vm.runtime_type(object)? != *kind.as_ref().unwrap_or(&ao)
            || vm.get_field(wrapper, "m_Ptr")? != Value::NativeInt(0)
        {
            return Err(host("expected the fresh original AsyncOperation wrapper"));
        }
        engine.with_op(id, |op| {
            if op.owner_heap != vm.heap.id() || !op.native_pending || op.wrapper.is_some() {
                return Err(host("AsyncOperation cannot be claimed by this wrapper"));
            }
            op.wrapper = Some(vm.root(wrapper)?);
            op.native_owner = Some(wrapper);
            op.native_pending = false;
            Ok(None)
        })?
    });

    let engine = e.clone();
    vm.bind(destroy, move |vm, a| {
        let [Value::NativeInt(id)] = a else {
            return Err(host("expected AsyncOperation handle"));
        };
        if *id == 0 {
            return Ok(None);
        }
        let mut t = engine.ops.lock().map_err(|_| host("operation lock"))?;
        if let Some(op) = t.0.get(id) {
            if op.owner_heap != vm.heap.id() {
                return Err(host("AsyncOperation belongs to another managed domain"));
            }
            if op.native_pending || (op.native_owner.is_some() && !op.done) {
                return Err(host(
                    "cannot release a queued scene operation before completion",
                ));
            }
            t.0.remove(id);
        }
        Ok(None)
    });

    let bool_value = |b| Some(Value::I32(i32::from(b)));
    let engine = e.clone();
    vm.bind(done, move |vm, a| {
        with_live(&engine, vm, native_id(a)?, |op| Ok(bool_value(op.done)))
    });
    let engine = e.clone();
    vm.bind(progress, move |vm, a| {
        with_live(&engine, vm, native_id(a)?, |op| {
            Ok(Some(Value::F32(if op.done {
                1.0
            } else if !op.allow_activation {
                0.9
            } else {
                op.progress
            })))
        })
    });
    let engine = e.clone();
    vm.bind(priority, move |vm, a| {
        with_live(&engine, vm, native_id(a)?, |op| {
            Ok(Some(Value::I32(op.priority)))
        })
    });
    let engine = e.clone();
    vm.bind(set_priority, move |vm, a| {
        let priority = a
            .get(1)
            .ok_or_else(|| host("missing operation priority"))?
            .as_i32()?;
        with_live(&engine, vm, native_id(a)?, |op| {
            op.priority = priority;
            Ok(None)
        })
    });
    let engine = e.clone();
    vm.bind(activation, move |vm, a| {
        with_live(&engine, vm, native_id(a)?, |op| {
            Ok(bool_value(op.allow_activation))
        })
    });
    let engine = e.clone();
    vm.bind(set_activation, move |vm, a| {
        let activate = bool_arg(
            a.get(1)
                .ok_or_else(|| host("missing operation activation flag"))?,
        )?;
        with_live(&engine, vm, native_id(a)?, |op| {
            op.allow_activation = activate;
            Ok(None)
        })
    });
    install_load(vm, e, a);
}

pub(super) fn allocate_operation(e: &Engine, vm: &Runtime, scene_load: bool, enqueue: impl FnOnce(isize) -> R<()>) -> R<isize> {
    let id = {
        let mut table = e.ops.lock().map_err(|_| host("operation lock"))?;
        let id = table
            .1
            .checked_add(1)
            .ok_or_else(|| host("operation id exhausted"))?;
        table.1 = id;
        table.0.insert(
            id,
            Operation {
                owner_heap: vm.heap.id(),
                native_pending: true,
                scene_load,
                allow_activation: true,
                ..Operation::default()
            },
        );
        id
    };
    if let Err(error) = enqueue(id) {
        if let Ok(mut table) = e.ops.lock() {
            table.0.remove(&id);
        }
        return Err(error);
    }
    Ok(id)
}

const LOAD_API: &str = "UnityEngine.SceneManagement.SceneManagerAPIInternal";
const LOAD_PARAMS: &str = "UnityEngine.SceneManagement.LoadSceneParameters";
const SPAN: &str = "UnityEngine.Bindings.ManagedSpanWrapper";

fn ref_value(vm: &Runtime, arg: &Value, ty: &TypeHandle) -> R<Value> {
    let Value::ByRef(r) = arg else {
        return Err(host("scene load requires a typed ByRef"));
    };
    match vm.read_byref(r)? {
        Value::Struct(s) if &s.ty == ty => Ok(Value::Struct(s)),
        _ => Err(host("wrong scene load argument type")),
    }
}

fn read_scene_name(vm: &mut Runtime, arg: &Value, span: &TypeHandle) -> R<Option<String>> {
    managed_utf16::read(vm, arg, span, 32_768)
}

fn install_load(vm: &mut Runtime, e: &Shared, a: usize) {
    const LOAD: &str = "LoadSceneAsyncNameIndexInternal_Injected";
    let Ok(method) = vm.find_method(a, LOAD_API, LOAD, 4) else {
        return;
    };
    let Ok(code) = vm.assembly(a).and_then(|a| a.method(method.token)) else {
        return;
    };
    let TypeSig::ByRef(span_sig) = code.signature.params[0].clone() else {
        return;
    };
    if !matches!(*span_sig, TypeSig::ValueType(_)) {
        return;
    }
    let Ok(span) = vm.signature_type(a, &span_sig, &[], &[]) else {
        return;
    };
    if !vm.type_name(&span).is_ok_and(|name| name == SPAN)
        || !vm.assembly(span.assembly).is_ok_and(|a| {
            matches!(
                a.name.as_str(),
                "UnityEngine.CoreModule" | "UnityEngine.ScriptingModule"
            )
        })
    {
        return;
    }
    let Ok(params) = vm.find_type(a, LOAD_PARAMS) else {
        return;
    };
    let Some(load) = key(
        vm,
        a,
        LOAD_API,
        LOAD,
        &[
            (
                TypeSig::ByRef(span_sig),
                "UnityEngine.Bindings.ManagedSpanWrapper&",
            ),
            (TypeSig::I4, "System.Int32"),
            (
                TypeSig::ByRef(Box::new(TypeSig::ValueType(params.token))),
                "UnityEngine.SceneManagement.LoadSceneParameters&",
            ),
            (TypeSig::Bool, "System.Boolean"),
        ],
        &TypeSig::I,
    ) else {
        return;
    };
    let engine = e.clone();
    vm.bind(load, move |vm, a| {
        let [name, index, flags, immediate] = a else {
            return Err(host("wrong scene load arity"));
        };
        let name = read_scene_name(vm, name, &span)?;
        let flags = ref_value(vm, flags, &params)?;
        let mode =
            crate::native::bind::extras::get_field(vm, &flags, "m_LoadSceneMode")?.as_i32()?;
        let physics =
            crate::native::bind::extras::get_field(vm, &flags, "m_LocalPhysicsMode")?.as_i32()?;
        if physics != 0 || !matches!(mode, 0 | 1) {
            return Err(host("unsupported scene load/physics mode"));
        }
        let immediate = bool_arg(immediate)?;
        let Some(source) = scene_source(&engine, name.as_deref(), index.as_i32()?)? else {
            return Ok(Some(Value::NativeInt(0)));
        };
        let op = allocate_operation(&engine, vm, true, |op| {
            enqueue_load(&engine, source, mode == 1, immediate, op)
        })?;
        Ok(Some(Value::NativeInt(op)))
    });
}
