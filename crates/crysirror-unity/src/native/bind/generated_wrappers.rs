// SPDX-License-Identifier: MPL-2.0
//! Unity 2023.1 and later generate a managed body for each former extern
//! method. That body turns objects, strings and arrays into pointers and
//! spans and calls a static `<name>_Injected` InternalCall. Shared handlers
//! implement the operation on managed arguments, which are exactly the
//! arguments of that generated method, so they are bound there.
//!
//! InternalCalls with their own binding for the pointer convention keep the
//! original body. That is only known once every subsystem is installed, so
//! registrations are collected first and bound by `finish`.
use super::{Engine, R, Runtime, Shared, Value, early_wrappers};
use crysirror_dotnet::clr::{
    TypeHandle,
    metadata::{Assembly, MethodDef, TypeSig},
    runtime::MethodKey,
};
use std::collections::BTreeMap;
use std::sync::Arc;

type Handler = Arc<dyn Fn(&Engine, &mut Runtime, &[Value]) -> R<Option<Value>> + Send + Sync>;

struct Pending {
    owner: String,
    name: String,
    arity: usize,
    is_static: bool,
    icall: (String, usize),
    exact: Option<(MethodKey, u32)>,
    out: Option<TypeHandle>,
    ids: Ids,
    /// A trailing operand added after the shared handler's release.
    extra: Option<Extra>,
    f: Handler,
}

/// Operands and result which are id structs instead of an Int32.
#[derive(Clone, Default)]
struct Ids {
    arguments: Vec<usize>,
    result: Option<TypeHandle>,
}

#[derive(Clone, Copy, PartialEq)]
enum Extra {
    /// Level zero is the whole former index range.
    MeshLod,
    /// Names an allocation for the memory profiler.
    MemoryLabel,
}

fn extra_operand(asm: &Assembly, method: &MethodDef) -> Option<Extra> {
    let last = method.signature.params.len() as u16;
    let param = asm.params.iter().find(|p| p.method == method.token && p.sequence == last)?;
    match param.name.as_str() {
        "meshlod" | "meshLod" => Some(Extra::MeshLod),
        "label" | "memLabelPtr" | "memoryLabel" => Some(Extra::MemoryLabel),
        _ => None,
    }
}

/// The arity of an InternalCall which is `name` with one more operand.
pub(super) fn extended_icall(vm: &mut Runtime, e: &Engine, owner: &str, name: &str, arity: usize, is_static: bool) -> bool {
    let Ok(Some(ty)) = e.managed_type_if_loaded(vm, owner) else { return false };
    if ty.is_builtin() {
        return false;
    }
    let Ok(asm) = vm.assembly(ty.assembly) else { return false };
    let Ok(def) = asm.type_def(ty.token) else { return false };
    def.methods
        .iter()
        .filter_map(|t| asm.method(*t).ok())
        .any(|m| m.name == name && m.body.is_none() && m.signature.has_this != is_static && m.signature.params.len() == arity + 1 && extra_operand(asm, m) == Some(Extra::MemoryLabel))
}

fn call(ids: &Ids, extra: Option<Extra>, out: &Option<TypeHandle>, e: &Engine, vm: &mut Runtime, args: &[Value], f: &Handler) -> R<Option<Value>> {
    let args = match extra {
        None => args,
        Some(extra) => {
            let (last, rest) = args.split_last().ok_or_else(|| crate::native::host("missing trailing operand"))?;
            if extra == Extra::MeshLod && last.as_i32()? > 0 {
                return Err(crate::native::host("mesh index ranges of a LOD above zero"));
            }
            rest
        }
    };
    let mut converted = Vec::new();
    let args = if ids.arguments.is_empty() {
        args
    } else {
        converted.extend_from_slice(args);
        for &i in &ids.arguments {
            if let Some(v) = converted.get_mut(i) {
                *v = Value::I32(super::entity_ids::decode(vm, v)?);
            }
        }
        &converted
    };
    let result = match out {
        Some(ty) => early_wrappers::call_with_out(vm, ty, args, |vm, a| f(e, vm, a)),
        None => f(e, vm, args),
    }?;
    match (&ids.result, result) {
        (Some(ty), Some(Value::I32(id))) => super::entity_ids::encode(vm, ty, id).map(Some),
        (_, result) => Ok(result),
    }
}

/// `None` once `finish` ran: later registrations bind at once.
pub(crate) struct Plans(
    Option<BTreeMap<(String, String, usize, bool), Pending>>,
    std::collections::BTreeSet<(String, u32)>,
    /// Shared handlers whose InternalCall is only reached through `Pending`.
    BTreeMap<(String, String, usize, bool), Handler>,
);

impl Default for Plans {
    fn default() -> Self {
        Self(Some(BTreeMap::new()), Default::default(), Default::default())
    }
}

/// The leading number of a Unity version: 1–5, 2017–2023, 6000.
pub(crate) fn release(version: &str) -> u32 {
    version.split('.').next().and_then(|v| v.parse().ok()).unwrap_or(0)
}

pub(super) fn applies(version: &str) -> bool {
    release(version) >= 2023
}

/// The InternalCall behind a generated method.
pub(super) fn injected<'a>(asm: &'a Assembly, methods: &[u32], wrapper: &MethodDef) -> Option<&'a MethodDef> {
    let body = wrapper.body.as_ref()?;
    methods.iter().filter_map(|t| asm.method(*t).ok()).find(|m| {
        m.name.strip_suffix("_Injected") == Some(wrapper.name.as_str())
            && m.body.is_none()
            && m.flags & 0x0410 == 0x10
            && m.impl_flags & 0x1000 != 0
            && m.impl_flags & 3 != 3
            && !m.signature.has_this
            && body.code.windows(5).any(|w| w[0] == 0x28 && w[1..] == m.token.to_le_bytes())
    })
}

/// Find the generated method that `handler` implements and remember it.
/// Returns false when this framework has no such method.
pub(super) fn plan(
    vm: &mut Runtime,
    e: &Shared,
    owner: &str,
    handler: &str,
    arity: usize,
    is_static: bool,
    f: Handler,
) -> R<bool> {
    let (name, byref_form) = early_wrappers::public_name(handler);
    let supplied = arity + usize::from(!is_static);
    let Some(ty) = e.managed_type_if_loaded(vm, owner)? else { return Ok(false) };
    if ty.is_builtin() {
        return Ok(false);
    }
    let asm = vm.assembly(ty.assembly)?;
    let def = asm.type_def(ty.token)?;
    // 6000.3 gave value types by-ref overloads over one `Internal_` wrapper.
    let internal = format!("Internal_{name}");
    let generated = |name: &str| def.methods.iter().filter_map(|t| asm.method(*t).ok()).any(|m| m.name == name && injected(asm, &def.methods, m).is_some());
    let name = if byref_form && release(&e.unity_version) >= 6000 && !generated(name) && generated(&internal) { internal.as_str() } else { name };
    // Some generated methods keep the affix of the handler in their name.
    let affixed = handler.strip_suffix("_Injected").unwrap_or(handler);
    let name = if byref_form && affixed != name && !generated(name) && generated(affixed) { affixed } else { name };
    let mut found = None;
    let mut candidates = 0;
    // The CLR only consults name/arity callbacks for bodyless methods, so
    // the signature of the actual generated wrapper is bound. A string
    // convenience overload calling the integer overload keeps its own IL.
    let mut wrapper = None;
    let mut extra = None;
    // The declaration with the handler's own arity wins over one which has
    // gained a trailing operand.
    for longer in [false, true] {
        if longer && candidates != 0 {
            break;
        }
        for method in def.methods.iter().filter_map(|t| asm.method(*t).ok()).filter(|m| m.name == name) {
            let sig = &method.signature;
            let arguments = sig.params.len() + usize::from(sig.has_this);
            // An instance method may since have become static or the reverse;
            // only the affixed names are known to carry the same operands.
            if !byref_form && sig.has_this == is_static {
                continue;
            }
            let arguments = arguments - usize::from(longer && !sig.params.is_empty());
            let out = byref_form && arguments + 1 == supplied && matches!(sig.return_type, TypeSig::ValueType(_));
            if !out && arguments != supplied {
                continue;
            }
            if longer {
                extra = extra_operand(asm, method);
                if extra.is_none() {
                    continue;
                }
            }
            let target = injected(asm, &def.methods, method);
            if method.body.is_some() && target.is_none() {
                continue;
            }
            candidates += 1;
            // Blittable struct receivers need no marshalling: from 2023.1 their
            // former `_Injected` calls are instance InternalCalls on the struct.
            if byref_form && !out && method.body.is_none() && method.impl_flags & 0x1003 == 0x1000 {
                found = Some((sig.params.len(), !sig.has_this, (method.name.clone(), sig.params.len()), None));
                continue;
            }
            if let Some(target) = target {
                if sig.generic_arity != 0 || sig.sentinel.is_some() {
                    return Ok(false);
                }
                wrapper = Some((sig.params.clone(), sig.return_type.clone(), target.token));
                found = Some((
                    sig.params.len(),
                    !sig.has_this,
                    (target.name.clone(), target.signature.params.len()),
                    out.then(|| sig.return_type.clone()),
                ));
            }
        }
    }
    let (Some((arity, is_static, icall, out)), 1) = (found, candidates) else { return Ok(false) };
    let out = match out {
        Some(sig) => Some(vm.signature_type(ty.assembly, &sig, &[], &[])?),
        None => None,
    };
    let mut ids = Ids::default();
    let exact = if let Some((params, result, token)) = wrapper {
        let mut parameter_types = Vec::with_capacity(params.len());
        for param in &params {
            let t = vm.signature_type(ty.assembly, param, &[], &[])?;
            let type_name = vm.type_name(&t)?;
            if matches!(param, TypeSig::ValueType(_)) && super::entity_ids::is_id_type(&type_name) {
                ids.arguments.push(parameter_types.len() + usize::from(!is_static));
            }
            parameter_types.push(type_name);
        }
        if out.is_none() && matches!(result, TypeSig::ValueType(_)) {
            let t = vm.signature_type(ty.assembly, &result, &[], &[])?;
            if super::entity_ids::is_id_type(&vm.type_name(&t)?) {
                ids.result = Some(t);
            }
        }
        Some((
            MethodKey {
                type_name: owner.into(),
                name: name.into(),
                parameter_types,
                is_static,
            },
            token,
        ))
    } else {
        None
    };
    let pending = Pending {
        ids,
        extra,
        exact,
        owner: owner.into(),
        name: name.into(),
        arity,
        is_static,
        icall,
        out,
        f,
    };
    let mut plans = super::super::lock(&e.wrappers, "generated wrappers")?;
    if let Some(plans) = &mut plans.0 {
        let key = (owner.into(), name.into(), arity, is_static);
        // Older by-ref forms can have as many operands as this wrapper has
        // without its result; the form that returns the result wins.
        let returns = |p: &Pending| p.out.is_some();
        if !(byref_form && !returns(&pending) && plans.get(&key).is_some_and(returns)) {
            plans.insert(key, pending);
        }
        return Ok(true);
    }
    drop(plans);
    bind(vm, e, pending);
    Ok(true)
}

pub(super) fn remember(e: &Engine, owner: &str, name: &str, arity: usize, is_static: bool, f: Handler) {
    if let Ok(mut plans) = e.wrappers.lock() {
        plans.2.insert((owner.into(), name.into(), arity, is_static), f);
    }
}

/// The shared handler registered for a call, to serve another declaration
/// of the same operation. It takes the operands of its own declaration.
pub(super) fn shared(vm: &Runtime, e: &Shared, owner: &str, name: &str, arity: usize, is_static: bool) -> Option<crysirror_dotnet::clr::runtime::HostCallback> {
    if let Some(callback) = vm.named_callback(owner, name, arity, is_static) {
        return Some(callback);
    }
    let handler = e.wrappers.lock().ok()?.2.get(&(owner.into(), name.into(), arity, is_static)).cloned()?;
    let engine = Arc::downgrade(e);
    Some(Arc::new(move |vm: &mut Runtime, a: &[Value]| match engine.upgrade() {
        Some(e) => handler(&e, vm, a),
        None => Err(crate::native::host("the engine is gone")),
    }))
}

pub(super) fn is_planned(e: &Engine, owner: &str, name: &str, arity: usize, is_static: bool) -> bool {
    e.wrappers
        .lock()
        .is_ok_and(|p| p.0.as_ref().is_some_and(|p| p.contains_key(&(owner.into(), name.into(), arity, is_static))))
}

/// Whether a shared handler will serve this InternalCall, by itself or
/// through its generated method.
pub(super) fn serves(e: &Engine, owner: &str, icall: &str, arity: usize, is_static: bool) -> bool {
    is_planned(e, owner, icall, arity, is_static)
        || e.wrappers.lock().is_ok_and(|p| p.0.as_ref().is_some_and(|p| p.values().any(|p| p.owner == owner && p.icall.1 == arity && p.icall.0 == icall)))
}

/// Record that the host serves a caller of this InternalCall instead.
pub(super) fn cover(e: &Engine, owner: &str, icall: u32) {
    if let Ok(mut plans) = e.wrappers.lock() {
        plans.1.insert((owner.into(), icall));
    }
}

fn bind(vm: &mut Runtime, e: &Shared, p: Pending) {
    if vm.has_any_binding(&p.owner, &p.icall.0, p.icall.1, true) {
        return;
    }
    if let Some((key, token)) = p.exact {
        // An exact managed override captures the owning world. Do not
        // pin an incompatible target into a subsequently valid install.
        if super::props::mono6::conflicting_core_target(vm, e) {
            return;
        }
        if !vm.has_exact_binding(&key) {
            let engine = e.clone();
            let (out, ids, extra, f) = (p.out, p.ids, p.extra, p.f);
            let label = format!("{}::{}", p.owner, p.name);
            vm.bind(key, move |vm, args| {
                call(&ids, extra, &out, &engine, vm, args, &f).map_err(|err| super::native_error(&engine, vm, &label, err))
            });
        }
        if let Ok(mut plans) = e.wrappers.lock() {
            plans.1.insert((p.owner, token));
        }
        return;
    }
    if vm.has_any_binding(&p.owner, &p.name, p.arity, p.is_static) {
        return;
    }
    let Pending {
        owner,
        name,
        arity,
        is_static,
        out,
        ids,
        extra,
        f,
        ..
    } = p;
    super::register(vm, e, &owner, &name, arity, is_static, Arc::new(move |e, vm, a| call(&ids, extra, &out, e, vm, a, &f)));
}

pub(super) fn finish(vm: &mut Runtime, e: &Shared) {
    let plans = e.wrappers.lock().ok().and_then(|mut p| p.0.take()).unwrap_or_default();
    for pending in plans.into_values() {
        bind(vm, e, pending);
    }
}

/// Whether an InternalCall is reached only through a generated method that
/// the host binds.
pub(crate) fn covered(engine: &Engine, vm: &Runtime, asm: &Assembly, methods: &[u32], owner: &str, icall: &MethodDef) -> bool {
    if engine.wrappers.lock().is_ok_and(|p| p.1.contains(&(owner.to_owned(), icall.token))) {
        return true;
    }
    // Bootstrap services (application paths, preferences and scene lookup)
    // install typed callbacks independently of the planner.
    let Some(name) = icall.name.strip_suffix("_Injected") else { return false };
    methods.iter().filter_map(|t| asm.method(*t).ok()).any(|m| {
        if m.name != name || !injected(asm, methods, m).is_some_and(|target| target.token == icall.token) {
            return false;
        }
        let mut params = Vec::new();
        for sig in &m.signature.params {
            params.push(match sig {
                TypeSig::I4 => "System.Int32",
                TypeSig::R4 => "System.Single",
                TypeSig::String => "System.String",
                _ => return false,
            });
        }
        vm.has_exact_binding(&MethodKey::new(owner, name, &params, !m.signature.has_this))
    })
}
