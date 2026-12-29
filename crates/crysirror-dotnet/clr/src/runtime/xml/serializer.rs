//! Interpreted public DTO XmlSerializer. No emitted code or host CLR execution.
//! The complete static mapping is checked before object callbacks or XML I/O.
use super::*;
mod metadata;
mod read;
mod scalar;
mod write;
#[cfg(test)]
mod tests;

pub(super) const NAME: &str = "System.Xml.Serialization.XmlSerializer";
const TYPE: u32 = 0xfd32_0100;
const SCOPE_DEPTH: u32 = 0xfd32_0101;
// These routines still use native recursion around interpreted callbacks.
// Share the limit across nested serializer operations as well as nested XML
// elements; a fresh XmlSerializer in a getter must not reset the admission.
const MAX_NATIVE_SCOPES: usize = 24;
const MAX_MAPPING_DEPTH: usize = MAX_NATIVE_SCOPES - 1;
const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";
const XSD: &str = "http://www.w3.org/2001/XMLSchema";

#[derive(Clone)]
struct Element {
    name: String,
    ns: String,
    nullable: bool,
    node: usize,
}
#[derive(Clone)]
struct Member {
    clr_name: String,
    ty: TypeHandle,
    field: Option<FieldHandle>,
    getter: Option<MethodHandle>,
    setter: Option<MethodHandle>,
    element: Element,
    attribute: bool,
    flat: bool,
    item: Option<Element>,
    order: Option<i32>,
}
#[derive(Clone)]
enum Kind {
    Pending,
    Scalar,
    Enumeration { storage: TypeHandle, flags: bool, values: Vec<(String, u64)> },
    Nullable(usize),
    Array(Element),
    Object { constructor: MethodHandle, members: Vec<Member>, ordered: bool },
}
#[derive(Clone)]
struct Node {
    ty: TypeHandle,
    name: String,
    ns: String,
    kind: Kind,
}
struct Plan {
    nodes: Vec<Node>,
    root: Element,
    primitive: bool,
}

fn policy(name: &str) -> Error {
    Error::Unsupported(format!("XmlSerializer public DTO profile does not implement {name}"))
}
fn mapping(message: &str) -> Error {
    managed("System.InvalidOperationException", message)
}
fn malformed(message: &str) -> Error {
    managed("System.Reflection.CustomAttributeFormatException", message)
}
fn reserve<T>(vm: &mut Runtime, values: &mut Vec<T>, additional: usize) -> Result<()> {
    let count = values.len().checked_add(additional)
        .ok_or_else(|| Error::ResourceLimit("XmlSerializer metadata size overflow".into()))?;
    vm.heap.check_array_allocation(count, 1, &Value::Null)?;
    values.try_reserve(additional).map_err(|_| Error::ResourceLimit("XmlSerializer native workspace".into()))
}
fn wrap(vm: &mut Runtime, error: Trap, message: &str) -> Trap {
    match vm.normalize_trap(error) {
        Trap::Exception(inner) => {
            let result = (|| {
                let _root = vm.heap.root(inner)?;
                let ty = vm.builtin_type("System.InvalidOperationException");
                vm.heap.allocate(ObjectData::Exception {
                    ty, message: message.into(), inner: Some(inner), stack_trace: Vec::new(),
                })
            })();
            match result { Ok(value) => Trap::Exception(value), Err(e) => Trap::Error(e) }
        }
        // Resource/admission/capability errors remain explicit host failures.
        other => other,
    }
}
fn safe_point(vm: &mut Runtime) -> Result<()> {
    work(vm, 1)?;
    vm.thread_safepoint()?;
    if vm.config.gc_stress || vm.config.gc_threshold > 0 && vm.heap.stats().live_objects >= vm.config.gc_threshold {
        vm.collect_garbage_automatic()?;
    }
    Ok(())
}
fn native_scope<T>(vm: &mut Runtime, action: impl FnOnce(&mut Runtime) -> VmResult<T>) -> VmResult<T> {
    let owner = vm.builtin_type(NAME);
    let key = field(&owner, SCOPE_DEPTH);
    let thread = vm.thread_id;
    let previous = vm.thread_statics.get(&thread).and_then(|fields| fields.get(&key))
        .map(Value::as_i32).transpose()?.unwrap_or(0);
    if previous < 0 || previous as usize >= MAX_NATIVE_SCOPES {
        return Err(Error::ResourceLimit("XmlSerializer native traversal/callback scope limit is 24".into()).into());
    }
    let inherited = vm.reflection_interpreted_enter()?;
    vm.thread_statics.entry(thread).or_default().insert(key.clone(), Value::I32(previous + 1));
    let result = action(vm);
    if previous == 0 {
        vm.thread_statics.entry(thread).or_default().remove(&key);
    } else {
        vm.thread_statics.entry(thread).or_default().insert(key, Value::I32(previous));
    }
    vm.reflection_interpreted_exit(inherited);
    result
}
fn signature(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<()> {
    if !e.signature.has_this || e.signature.explicit_this || e.signature.calling_convention != 0
        || e.signature.sentinel.is_some() || e.signature.generic_arity != 0
        || !e.method_args.is_empty() || !e.owner.generic_args.is_empty()
        || args.len() != e.signature.params.len() + 1 {
        return Err(unsupported(e));
    }
    let (parameters, result): (&[&str], &str) = match e.name.as_str() {
        ".ctor" => (&["System.Type"], "System.Void"),
        "Serialize" => (&[WRITER, "System.Object"], "System.Void"),
        "Deserialize" => (&[READER], "System.Object"),
        _ => return Err(unsupported(e)),
    };
    if parameters.len() != e.signature.params.len() { return Err(unsupported(e)); }
    let shape = match (e.name.as_str(), e.signature.params.as_slice(), &e.signature.return_type) {
        (".ctor", [TypeSig::Class(_)], TypeSig::Void)
        | ("Serialize", [TypeSig::Class(_), TypeSig::Object], TypeSig::Void)
        | ("Deserialize", [TypeSig::Class(_)], TypeSig::Object) => true,
        _ => false,
    };
    if !shape { return Err(unsupported(e)); }
    for (actual, expected) in e.signature.params.iter().zip(parameters).chain(std::iter::once((&e.signature.return_type, &result))) {
        let ty = vm.resolve_sig(e.assembly, actual, &[], &[])?;
        let expected = vm.builtin_type(expected);
        if ty != expected || matches!(actual, TypeSig::ByRef(_) | TypeSig::Ptr(_)) {
            return Err(unsupported(e));
        }
    }
    Ok(())
}
fn endpoint(vm: &mut Runtime, value: &Value, expected: &str) -> VmResult<()> {
    if matches!(value, Value::Null) {
        return Err(managed("System.NullReferenceException", "Object reference not set to an instance of an object.").into());
    }
    let ty = vm.value_type(value)?;
    if !ty.is_builtin() || vm.base_type_name(&ty)? != expected {
        return Err(policy("custom XmlReader/XmlWriter implementations").into());
    }
    Ok(())
}
pub(super) fn call(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
    signature(vm, e, args)?;
    native_scope(vm, |vm| call_checked(vm, e, args))
}
fn call_checked(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
    let actual=vm.value_type(&args[0])?;
    if !actual.is_builtin()||vm.base_type_name(&actual)?!=NAME {
        return Err(policy("XmlSerializer subclasses").into());
    }
    if e.name == ".ctor" {
        if matches!(args[1], Value::Null) {
            return Err(vm.completion_parameter_error("System.ArgumentNullException", "type"));
        }
        let ty = vm.reflected_type(&args[1])?;
        let plan = metadata::plan(vm, &ty)?;
        // Publish only a completed mapping identity. Recreate its immutable
        // metadata plan per operation; no hidden global cache pins assemblies.
        set(vm, &args[0], TYPE, Value::Token(RuntimeToken::Type((plan.nodes[plan.root.node].ty.clone()).into())))?;
        return Ok(None);
    }
    let Value::Token(RuntimeToken::Type(ty)) = get(vm, &args[0], TYPE)? else {
        return Err(mapping("XmlSerializer has not been initialized.").into());
    };
    let plan = metadata::plan(vm, &ty)?;
    for node in &plan.nodes { vm.transient_roots.push(Value::Token(RuntimeToken::Type(node.ty.clone().into()))); }
    if e.name == "Serialize" {
        let outcome = vm.with_exception_boundary(|vm| {
            endpoint(vm, &args[1], WRITER_IMPL)?;
            write::document(vm, &plan, &args[1], &args[2])
        });
        outcome.map_err(|error| wrap(vm, error, "There was an error generating the XML document."))?;
        // CoreCLR's final Flush is deliberately outside its wrapping catch.
        writer::flush(vm, &args[1])?;
        Ok(None)
    } else {
        let outcome = vm.with_exception_boundary(|vm| {
            endpoint(vm, &args[1], READER_IMPL)?;
            read::document(vm, &plan, &args[1])
        });
        outcome.map(Some).map_err(|error| wrap(vm, error, "There is an error in the XML document."))
    }
}
