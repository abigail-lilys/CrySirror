//! Explicit legacy disablement, with usable local configuration objects.
//! No formatter, permission, proxy, lease or cross-domain callback is executed
//! by a rejected member. Persistent local references use the existing GC heap.
use super::*;
mod domain_events;
pub(super) use domain_events::notify_assembly_loaded;

#[cfg(test)]
mod tests;

const FORMATTER: &str = "System.Runtime.Serialization.Formatters.Binary.BinaryFormatter";
const IFORMATTER: &str = "System.Runtime.Serialization.IFormatter";
const BINDER: &str = "System.Runtime.Serialization.SerializationBinder";
const SELECTOR: &str = "System.Runtime.Serialization.ISurrogateSelector";
const CONTEXT: &str = "System.Runtime.Serialization.StreamingContext";
const PERMISSIONS: &str = "System.Security.PermissionSet";
const STACK_WALK: &str = "System.Security.IStackWalk";
const MBR: &str = "System.MarshalByRefObject";
const HANDLE: &str = "System.Runtime.Remoting.ObjectHandle";
const DOMAIN: &str = "System.AppDomain";
const BINDER_FIELD: u32 = 0xfd31_7001;
const SELECTOR_FIELD: u32 = 0xfd31_7002;
const CONTEXT_FIELD: u32 = 0xfd31_7003;
const TYPE_FORMAT: u32 = 0xfd31_7004;
const ASSEMBLY_FORMAT: u32 = 0xfd31_7005;
const FILTER_LEVEL: u32 = 0xfd31_7006;
const HANDLE_VALUE: u32 = 0xfd31_7007;
const CURRENT_DOMAIN: u32 = 0xfd31_7010;

impl Runtime {
    /// The same rooted, domain-local object as managed AppDomain.CurrentDomain.
    pub fn current_app_domain(&mut self) -> Result<Value> {
        current_domain(self)
    }

    /// Select only PermissionSet's three actual Object virtual overrides.
    /// The loader calls this after guest overrides have had their normal
    /// opportunity to resolve. A direct nonvirtual Object call stays local.
    pub(crate) fn legacy_policy_virtual_target(
        &self,
        target: &CallTarget,
        actual: &TypeHandle,
    ) -> Result<Option<CallTarget>> {
        let CallTarget::External(e) = target else {
            return Ok(None);
        };
        if !actual.is_builtin()
            || !actual.generic_args.is_empty()
            || self.base_type_name(actual)? != PERMISSIONS
            || !e.owner.is_builtin()
            || !e.owner.generic_args.is_empty()
            || self.base_type_name(&e.owner)? != "System.Object"
            || !e.signature.has_this
            || e.signature.explicit_this
            || e.signature.calling_convention != 0
            || e.signature.sentinel.is_some()
            || e.signature.generic_arity != 0
            || !e.method_args.is_empty()
        {
            return Ok(None);
        }
        let matches_slot = match e.name.as_str() {
            "Equals" => {
                e.signature.params == [TypeSig::Object] && e.signature.return_type == TypeSig::Bool
            }
            "GetHashCode" => {
                e.signature.params.is_empty() && e.signature.return_type == TypeSig::I4
            }
            "ToString" => {
                e.signature.params.is_empty() && e.signature.return_type == TypeSig::String
            }
            _ => false,
        };
        if !matches_slot {
            return Ok(None);
        }
        let mut forwarded = e.clone();
        std::sync::Arc::make_mut(&mut forwarded).owner = actual.clone();
        Ok(Some(CallTarget::External(forwarded)))
    }
}

fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "{} legacy member/signature {}::{} {:?}",
        crate::legacy_policy::PROFILE_ID,
        e.owner.token,
        e.name,
        e.signature
    ))
    .into()
}

fn not_supported() -> Trap {
    managed("System.NotSupportedException",
        "BinaryFormatter execution is disabled by net8-legacy-disabled-v1; AppContext switches cannot enable it.").into()
}

fn platform_not_supported(facility: &str) -> Trap {
    managed(
        "System.PlatformNotSupportedException",
        &format!("{facility} is disabled by net8-legacy-disabled-v1."),
    )
    .into()
}

fn get(vm: &Runtime, receiver: &Value, token: u32) -> Result<Option<Value>> {
    match vm.heap.get(receiver.as_object()?)? {
        ObjectData::Instance { ty, fields } => Ok(fields
            .get(&FieldHandle::new(usize::MAX, token, ty.clone()))
            .cloned()),
        _ => Err(invalid("legacy local state requires an instance")),
    }
}

fn set(vm: &mut Runtime, receiver: &Value, token: u32, value: Value) -> Result<()> {
    match vm.heap.get_mut(receiver.as_object()?)? {
        ObjectData::Instance { ty, fields } => {
            fields.insert(FieldHandle::new(usize::MAX, token, ty.clone()), value);
            Ok(())
        }
        _ => Err(invalid("legacy local state requires an instance")),
    }
}

fn shape(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<(Vec<String>, String)> {
    if !e.owner.generic_args.is_empty()
        || e.signature.explicit_this
        || e.signature.calling_convention != 0
        || e.signature.sentinel.is_some()
        || e.signature.generic_arity != 0
        || !e.method_args.is_empty()
        || args.len() != e.signature.params.len() + usize::from(e.signature.has_this)
        || !e
            .signature
            .params
            .iter()
            .chain(std::iter::once(&e.signature.return_type))
            .all(|sig| vm.linq_signature_type_kind(e, sig, 0))
    {
        return Err(unsupported(e));
    }
    vm.validate_intrinsic_modifiers(e)?;
    let mut names = Vec::with_capacity(e.signature.params.len() + 1);
    for signature in e
        .signature
        .params
        .iter()
        .chain(std::iter::once(&e.signature.return_type))
    {
        let ty = vm.resolve_sig(e.assembly, signature, &[], &[])?;
        // A user type with the same spelling is not a framework type identity.
        if !ty.is_builtin() {
            return Err(unsupported(e));
        }
        names.push(vm.type_name(&ty)?);
    }
    let result = names.pop().ok_or_else(|| unsupported(e))?;
    if e.signature.has_this {
        if matches!(vm.deref(&args[0])?, Value::Null) {
            return Err(managed(
                "System.NullReferenceException",
                "null legacy member receiver",
            )
            .into());
        }
        if !vm.assignable(&args[0], &e.owner)? {
            return Err(unsupported(e));
        }
    }
    Ok((names, result))
}

fn formatter(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[&str],
    r: &str,
    interface: bool,
) -> VmResult<Option<Value>> {
    if !e.signature.has_this {
        return Err(unsupported(e));
    }
    match (e.name.as_str(), p, r) {
        ("Serialize", ["System.IO.Stream", "System.Object"], "System.Void")
        | ("Deserialize", ["System.IO.Stream"], "System.Object") => return Err(not_supported()),
        (".ctor", [], "System.Void") if !interface => {
            set(vm, &args[0], TYPE_FORMAT, Value::I32(1))?;
            set(vm, &args[0], ASSEMBLY_FORMAT, Value::I32(0))?;
            set(vm, &args[0], FILTER_LEVEL, Value::I32(3))?;
            set(vm, &args[0], BINDER_FIELD, Value::Null)?;
            set(vm, &args[0], SELECTOR_FIELD, Value::Null)?;
            let context = serialization_info::streaming_context_value(vm, 255, Value::Null);
            set(vm, &args[0], CONTEXT_FIELD, context)?;
            return Ok(None);
        }
        (".ctor", [SELECTOR, CONTEXT], "System.Void") if !interface => {
            set(vm, &args[0], TYPE_FORMAT, Value::I32(1))?;
            set(vm, &args[0], ASSEMBLY_FORMAT, Value::I32(0))?;
            set(vm, &args[0], FILTER_LEVEL, Value::I32(3))?;
            set(vm, &args[0], BINDER_FIELD, Value::Null)?;
            set(vm, &args[0], SELECTOR_FIELD, args[1].clone())?;
            let context = vm.deref(&args[2])?;
            set(vm, &args[0], CONTEXT_FIELD, context)?;
            return Ok(None);
        }
        _ => {}
    }
    let Some((write, property)) = e
        .name
        .strip_prefix("get_")
        .map(|s| (false, s))
        .or_else(|| e.name.strip_prefix("set_").map(|s| (true, s)))
    else {
        return Err(unsupported(e));
    };
    let (token, declared) = match property {
        "TypeFormat" if !interface => (
            TYPE_FORMAT,
            "System.Runtime.Serialization.Formatters.FormatterTypeStyle",
        ),
        "AssemblyFormat" if !interface => (
            ASSEMBLY_FORMAT,
            "System.Runtime.Serialization.Formatters.FormatterAssemblyStyle",
        ),
        "FilterLevel" if !interface => (
            FILTER_LEVEL,
            "System.Runtime.Serialization.Formatters.TypeFilterLevel",
        ),
        "Binder" => (BINDER_FIELD, BINDER),
        "SurrogateSelector" => (SELECTOR_FIELD, SELECTOR),
        "Context" => (CONTEXT_FIELD, CONTEXT),
        _ => return Err(unsupported(e)),
    };
    if write {
        if p != [declared] || r != "System.Void" {
            return Err(unsupported(e));
        }
        let value = vm.deref(&args[1])?;
        set(vm, &args[0], token, value)?;
        return Ok(None);
    }
    if !p.is_empty() || r != declared {
        return Err(unsupported(e));
    }
    let value = get(vm, &args[0], token)?.unwrap_or_else(|| match token {
        TYPE_FORMAT | ASSEMBLY_FORMAT | FILTER_LEVEL => Value::I32(0),
        _ => Value::Null,
    });
    if token == CONTEXT_FIELD && matches!(value, Value::Null) {
        return Ok(Some(serialization_info::streaming_context_value(
            vm,
            0,
            Value::Null,
        )));
    }
    Ok(Some(value))
}

fn permissions(
    e: &ExternalMethod,
    p: &[&str],
    r: &str,
    interface: bool,
) -> VmResult<Option<Value>> {
    if !interface
        && e.signature.has_this
        && e.name == ".ctor"
        && r == "System.Void"
        && (p == ["System.Security.Permissions.PermissionState"] || p == [PERMISSIONS])
    {
        // CoreCLR accepts even an unnamed PermissionState and a null copy.
        // This creates a descriptor object, never an enforced permission grant.
        return Ok(None);
    }
    let valid = if interface {
        e.signature.has_this
            && matches!(
                (e.name.as_str(), p, r),
                (
                    "Demand" | "Assert" | "Deny" | "PermitOnly",
                    [],
                    "System.Void"
                )
            )
    } else if !e.signature.has_this {
        matches!(
            (e.name.as_str(), p, r),
            ("RevertAssert", [], "System.Void")
                | (
                    "ConvertPermissionSet",
                    ["System.String", "System.Byte[]", "System.String"],
                    "System.Byte[]"
                )
        )
    } else {
        matches!(
            (e.name.as_str(), p, r),
            (
                "Demand" | "Assert" | "Deny" | "PermitOnly",
                [],
                "System.Void"
            ) | ("get_Count" | "GetHashCode", [], "System.Int32")
                | (
                    "get_IsReadOnly"
                        | "get_IsSynchronized"
                        | "ContainsNonCodeAccessPermissions"
                        | "IsEmpty"
                        | "IsUnrestricted",
                    [],
                    "System.Boolean"
                )
                | ("get_SyncRoot", [], "System.Object")
                | ("GetEnumerator", [], "System.Collections.IEnumerator")
                | ("Copy", [], PERMISSIONS)
                | ("CopyTo", ["System.Array", "System.Int32"], "System.Void")
                | (
                    "AddPermission" | "SetPermission",
                    ["System.Security.IPermission"],
                    "System.Security.IPermission"
                )
                | (
                    "GetPermission" | "RemovePermission",
                    ["System.Type"],
                    "System.Security.IPermission"
                )
                | ("Intersect" | "Union", [PERMISSIONS], PERMISSIONS)
                | ("IsSubsetOf", [PERMISSIONS], "System.Boolean")
                | ("Equals", ["System.Object"], "System.Boolean")
                | ("ToXml", [], "System.Security.SecurityElement")
                | (
                    "FromXml",
                    ["System.Security.SecurityElement"],
                    "System.Void"
                )
                | ("ToString", [], "System.String")
        )
    };
    if !valid {
        return Err(unsupported(e));
    }
    Err(platform_not_supported(
        "CAS permission execution and inspection",
    ))
}

fn current_domain(vm: &mut Runtime) -> Result<Value> {
    let ty = vm.builtin_type(DOMAIN);
    let key = FieldHandle::new(usize::MAX, CURRENT_DOMAIN, ty.clone());
    if let Some(value) = vm.statics.get(&key) {
        return Ok(value.clone());
    }
    let value = Value::Object(vm.heap.allocate(ObjectData::Instance {
        ty,
        fields: crate::value::FieldMap::new(),
    })?);
    vm.statics.insert(key, value.clone());
    Ok(value)
}

fn app_domain(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[&str],
    r: &str,
) -> VmResult<Option<Value>> {
    if !e.signature.has_this {
        return match (e.name.as_str(), p, r) {
            ("get_CurrentDomain", [], DOMAIN) => Ok(Some(current_domain(vm)?)),
            ("CreateDomain", ["System.String"], DOMAIN) => {
                if matches!(args[0], Value::Null) {
                    Err(vm.reflection_instantiation_error(
                        "System.ArgumentNullException",
                        "Value cannot be null.",
                        Some("friendlyName"),
                    ))
                } else {
                    Err(platform_not_supported("Additional AppDomains"))
                }
            }
            ("Unload", [DOMAIN], "System.Void") => {
                if matches!(args[0], Value::Null) {
                    Err(vm.reflection_instantiation_error(
                        "System.ArgumentNullException",
                        "Value cannot be null.",
                        Some("domain"),
                    ))
                } else {
                    Err(managed(
                        "System.CannotUnloadAppDomainException",
                        "The current local domain cannot be unloaded.",
                    )
                    .into())
                }
            }
            _ => Err(unsupported(e)),
        };
    }
    match (e.name.as_str(), p, r) {
        ("GetAssemblies", [], "System.Reflection.Assembly[]") =>
            domain_events::loaded_assemblies(vm).map(Some),
        ("add_AssemblyLoad" | "remove_AssemblyLoad", ["System.AssemblyLoadEventHandler"], "System.Void") =>
            domain_events::subscribe(vm, e, args),
        // The one local domain is never unloaded while guest code runs.
        ("add_DomainUnload" | "remove_DomainUnload" | "add_ProcessExit" | "remove_ProcessExit", ["System.EventHandler"], "System.Void") => Ok(None),
        ("get_Id", [], "System.Int32") => Ok(Some(Value::I32(1))),
        ("IsDefaultAppDomain", [], "System.Boolean") => Ok(Some(Value::I32(1))),
        ("IsFinalizingForUnload", [], "System.Boolean") => Ok(Some(Value::I32(0))),
        ("GetData", ["System.String"], "System.Object")
        | ("SetData", ["System.String", "System.Object"], "System.Void") => {
            let mut forwarded = e.clone();
            forwarded.owner = vm.builtin_type("System.AppContext");
            forwarded.signature.has_this = false;
            forwarded.method_token = None;
            app_context::call(vm, &forwarded, &args[1..]).ok_or_else(|| unsupported(e))?
        }
        _ => Err(unsupported(e)),
    }
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    if !e.owner.is_builtin() {
        return None;
    }
    let owner = vm.base_type_name(&e.owner).ok()?;
    if !matches!(
        owner.as_str(),
        FORMATTER | IFORMATTER | BINDER | PERMISSIONS | STACK_WALK | MBR | HANDLE | DOMAIN | domain_events::ARGS
    ) {
        return None;
    }
    if matches!(owner.as_str(), IFORMATTER | STACK_WALK) && e.signature.has_this {
        if let Some(receiver) = args.first() {
            if !matches!(receiver, Value::Null) {
                let expected = vm.builtin_type(if owner == IFORMATTER {
                    FORMATTER
                } else {
                    PERMISSIONS
                });
                match vm.assignable(receiver, &expected) {
                    Ok(false) => return None, // Ordinary guest interface bodies retain normal dispatch.
                    Err(error) => return Some(Err(error.into())),
                    Ok(true) => {}
                }
            }
        }
    }
    // Run-only dynamic assemblies (Reflection.Emit builders).
    if owner == DOMAIN && e.signature.has_this && e.name == "DefineDynamicAssembly" {
        return Some(vm.emit_define_dynamic_assembly(&args[1]).map(Some));
    }
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend_from_slice(args);
    let result = (|| {
        let (parameters, result) = shape(vm, e, args)?;
        let p: Vec<_> = parameters.iter().map(String::as_str).collect();
        match owner.as_str() {
            FORMATTER | IFORMATTER => formatter(vm, e, args, &p, &result, owner == IFORMATTER),
            PERMISSIONS | STACK_WALK => permissions(e, &p, &result, owner == STACK_WALK),
            DOMAIN => app_domain(vm, e, args, &p, &result),
            domain_events::ARGS => domain_events::event_args(vm, e, args, &p, &result),
            BINDER | MBR
                if e.signature.has_this
                    && e.name == ".ctor"
                    && p.is_empty()
                    && result == "System.Void" =>
            {
                Ok(None)
            }
            HANDLE
                if e.signature.has_this
                    && e.name == ".ctor"
                    && p == ["System.Object"]
                    && result == "System.Void" =>
            {
                set(vm, &args[0], HANDLE_VALUE, args[1].clone())?;
                Ok(None)
            }
            HANDLE
                if e.signature.has_this
                    && e.name == "Unwrap"
                    && p.is_empty()
                    && result == "System.Object" =>
            {
                Ok(Some(
                    get(vm, &args[0], HANDLE_VALUE)?.unwrap_or(Value::Null),
                ))
            }
            MBR | HANDLE
                if e.signature.has_this
                    && matches!(
                        e.name.as_str(),
                        "GetLifetimeService" | "InitializeLifetimeService"
                    )
                    && p.is_empty()
                    && result == "System.Object" =>
            {
                Err(platform_not_supported("Remoting lifetime services"))
            }
            _ => Err(unsupported(e)),
        }
    })();
    vm.transient_roots.truncate(mark);
    Some(result)
}
