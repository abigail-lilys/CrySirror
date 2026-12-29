// SPDX-License-Identifier: MPL-2.0
//! WSH RubyScript. Each TJS owner retains its Ruby globals and methods. Only
//! synchronous calls can see the owner's global dispatch during evaluation.
use super::{Result, Rt, TjsError, V};
use crysirror_ruby::{Step, Value, Vm, VmError, compile};
use scoped_tls_hkt::scoped_thread_local;

scoped_thread_local!(static mut OWNER: Rt);

#[derive(Default)]
pub(super) struct State {
    vm: Option<Box<Vm>>,
    running: bool,
    bytecode: usize,
}

fn error(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(format!("RubyScript: {e}"))
}

fn to_tjs(vm: &Vm, val: Value) -> Result<V> {
    Ok(match val {
        Value::Nil => V::Null,
        Value::True => V::Integer(1),
        Value::False => V::Integer(0),
        Value::Int(i) => V::Integer(i),
        Value::Float(f) => V::Real(f),
        Value::Sym(s) => V::String(vm.sym_name(s)),
        Value::Obj(_) => {
            let text = vm
                .str_bytes(val)
                .ok_or_else(|| error("expected a scalar value"))?;
            V::String(std::str::from_utf8(text).map_err(error)?.to_owned())
        }
    })
}

fn dispatch(
    vm: &mut Vm,
    _: Value,
    args: &[Value],
    _: Value,
) -> std::result::Result<Value, VmError> {
    let Some((&Value::Sym(sym), args)) = args.split_first() else {
        return Err(vm.raise_arg("missing TJS member name"));
    };
    let name = vm.sym_name(sym);
    let values = args
        .iter()
        .map(|&v| to_tjs(vm, v))
        .collect::<Result<Vec<_>>>()
        .map_err(|e| vm.raise_type(&e.to_string()))?;
    let result = OWNER
        .with(|rt| {
            let global = rt.global_handle();
            if let Some(key) = name.strip_suffix('=') {
                let [value] = values.as_slice() else {
                    return Err(TjsError::bad_param_count());
                };
                rt.put_object_member(global, key, value.clone())?;
                return Ok(value.clone());
            }
            let member = rt.resolve_object_member(global, &name)?;
            if member
                .object_handle()
                .is_some_and(|h| rt.object_is_callable(h))
                || !values.is_empty()
            {
                return rt.call_object_method(global, &name, values);
            }
            Ok(member)
        })
        .map_err(|e| vm.raise_arg(&e.to_string()))?;
    Ok(match result {
        V::Void | V::Null => Value::Nil,
        V::Integer(i) => Value::Int(i),
        V::Real(f) => Value::Float(f),
        V::String(s) => vm.str_from(s),
        _ => return Err(vm.raise_type("expected a scalar TJS result")),
    })
}

fn create() -> std::result::Result<Box<Vm>, VmError> {
    let mut vm = Box::new(Vm::with_mrblib()?);
    let root = Value::Obj(vm.define_module("Kirikiri"));
    let class = vm.singleton_class(root)?;
    vm.define_closure(class, "method_missing", dispatch);
    vm.global_set("$kirikiri", root);
    vm.define_method(vm.core.object, "kirikiri", |vm, _, _, _| {
        Ok(vm.global_get("$kirikiri"))
    });
    Ok(vm)
}

pub(crate) fn run(rt: &mut Rt, source: &str) -> Result<V> {
    if source.len() > 1024 * 1024 {
        return Err(error("source exceeds 1 MiB"));
    }
    if rt.host().scripts.ruby.running {
        return Err(error("recursive execution"));
    }
    let code = compile::compile(source.as_bytes(), &Default::default()).map_err(error)?;
    let state = &mut rt.host_mut().scripts.ruby;
    if code.len() > (8 * 1024 * 1024usize).saturating_sub(state.bytecode) {
        return Err(error("compiled script budget exceeded"));
    }
    let mut vm = match state.vm.take() {
        Some(vm) => vm,
        None => create().map_err(error)?,
    };
    let entry = vm.load(&code).map_err(error)?;
    state.bytecode += code.len();
    state.running = true;
    let suspend = std::mem::replace(&mut rt.host_mut().can_suspend, false);
    let result = OWNER.set(rt, || {
        vm.start(entry);
        vm.step(1_000_000)
    });
    rt.host_mut().can_suspend = suspend;
    let state = &mut rt.host_mut().scripts.ruby;
    state.running = false;
    // A paused or unwinding VM cannot be reused as a fresh WSH invocation.
    let result = match result {
        Ok(Step::Finished(value)) => {
            let result = to_tjs(&vm, value);
            vm.take_output();
            state.vm = Some(vm);
            return result;
        }
        Ok(Step::Paused) => error("instruction budget exceeded"),
        Err(e) => error(vm.describe_error(&e)),
    };
    state.bytecode = 0;
    Err(result)
}
