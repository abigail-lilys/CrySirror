//! Game-domain intrinsics and eligibility checks for shared class-library calls.
use super::*;
mod metadata_queries;
mod linked_list;
mod memory_stream;
pub(super) mod mono_hash;

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    key: &MethodKey,
) -> VmResult<Option<Value>> {
    let sig = &e.signature;
    if sig.explicit_this || sig.calling_convention != 0 || sig.sentinel.is_some() {
        return dispatch_intrinsics::unbound_game_method(vm, e, args, key);
    }
    if key.type_name == "System.Runtime.InteropServices.Marshal"
        && matches!(e.name.as_str(), "GetFunctionPointerForDelegate" | "GetDelegateForFunctionPointer")
        && let Some(result) = vm.native_callback_call(e,args) {
        return result;
    }
    if let Some(result) = linked_list::call(vm,e,args,key) { return result; }
    if let Some(result) = crate::runtime::game_network::call(vm, e, args, key) {
        return result;
    }
    if let Some(result) = metadata_queries::call(vm, e, args, key) {
        return result;
    }
    if matches!(
        e.name.as_str(),
        ".ctor"
            | "Invoke"
            | "Combine"
            | "Remove"
            | "Equals"
            | "op_Equality"
            | "op_Inequality"
            | "GetInvocationList"
    ) && vm.delegate_type(&e.owner)?
    {
        // The constructor accepts only a CLR MethodPtr. Each invocation goes
        // through begin_target again, including the check on native imports.
        return vm.delegate_call(e, args);
    }
    if !e.owner.is_builtin() {
        if sig.has_this
            && e.name != ".ctor"
            && let CallTarget::Managed(method) =
                vm.virtual_target(CallTarget::External(std::sync::Arc::new(e.clone())), &args[0])?
            && vm
                .assembly(method.assembly)?
                .method(method.token)?
                .body
                .is_some()
        {
            return vm.invoke_managed(method, args.to_vec());
        }
        return dispatch_intrinsics::unbound_game_method(vm, e, args, key);
    }
    vm.validate_intrinsic_modifiers(e)?;
    // A by-value struct cannot be null. Do not deep-clone its fields to
    // check the receiver. Preserve validation of indirect receivers.
    if sig.has_this && match &args[0] {
        Value::ByRef(r) => vm.read_byref(r)?.is_null(),
        value => value.is_null(),
    } {
        return Err(managed("System.NullReferenceException", "null method receiver").into());
    }
    // The host binding, modifier and null checks have already run. Route
    // exact, ordinary core types directly to their existing overload checks.
    // Keep interfaces, subclasses and all OS-facing operations on the chain.
    if sig.generic_arity == 0 && e.method_args.is_empty() {
        // Rectangular arrays expose CLI-synthesized methods. They cannot
        // implement user overloads. Keep the same bounds, rank, element and
        // byref checks as the full intrinsic dispatcher.
        if sig.has_this && matches!(e.name.as_str(), "Address" | "Get" | "Set" | ".ctor")
            && vm.array_types.contains_key(&e.owner)
        {
            return vm.array_call(e, args);
        }
        let direct = match key.type_name.as_str() {
            "System.Collections.Generic.Dictionary`2" => vm.dictionary_runtime_call(e, args),
            "System.Collections.Generic.List`1" => vm.list_runtime_call(e, args),
            "System.IO.MemoryStream" => memory_stream::call(vm, e, args, key),
            "System.Version" => core_identity::call(vm, e, args),
            "System.Object" if e.name == ".ctor" && sig.has_this
                && sig.params.is_empty() && sig.return_type.is_void() =>
                return vm.object_call(e, args),
            _ => None,
        };
        if let Some(result) = direct { return result; }
    }
    if let Some(result) = dispatch_intrinsics::managed_foundation(vm, e, args) {
        return result;
    }
    if let Some(result) = vm.encoding_runtime_call(e, args)
        .or_else(|| vm.array_completion_call(e, args))
        .or_else(|| vm.ordered_collections_call(e, args))
    {
        return result;
    }
    match key.type_name.as_str() {
        "System.Threading.Interlocked" => return vm.interlocked_call(e, args),
        "System.Threading.Volatile" => return vm.volatile_call(e, args),
        "System.GC" => return vm.gc_call(e, args),
        "System.Runtime.GCSettings" => return vm.gc_settings_call(e, args),
        "System.BitConverter" => {
            if let Some(result) = vm.numeric_types_call(e, args).or_else(|| vm.bit_converter_call(e, args)) {
                return result;
            }
        }
        "System.TimeSpan" | "System.DateOnly" | "System.TimeOnly" => {
            if let Some(result) = vm.time_call(e, args) {
                return result;
            }
        }
        "System.Decimal" => {
            if let Some(result) = vm.decimal_call(e, args) {
                return result;
            }
        }
        _ => {}
    }
    if sig.generic_arity != 0 || !e.method_args.is_empty() {
        return dispatch_intrinsics::unbound_game_method(vm, e, args, key);
    }
    if sig.has_this && key.type_name.ends_with("Exception") {
        // Token-bearing constructors and CancellationToken on derived task
        // exceptions use the task runtime's GC-visible token field.
        if matches!(key.type_name.as_str(), "System.OperationCanceledException" | "System.Threading.Tasks.TaskCanceledException")
            && let Some(result) = vm.task_auxiliary_call(e, args) {
            return result;
        }
        let exception = vm.builtin_type("System.Exception");
        if vm.type_assignable(&e.owner, &exception)? {
            let valid = match (e.name.as_str(), sig.params.as_slice(), &sig.return_type) {
                (".ctor", _, TypeSig::Void) => true, // The exception family validates each constructor overload.
                ("get_Message" | "get_ParamName" | "get_StackTrace" | "ToString", [], TypeSig::String) => true,
                ("get_ActualValue", [], TypeSig::Object) => true,
                ("get_HResult", [], TypeSig::I4) | ("set_HResult", [TypeSig::I4], TypeSig::Void) => true,
                ("get_InnerException" | "GetBaseException", [], TypeSig::Class(_)) =>
                    vm.resolve_sig(e.assembly, &sig.return_type, &[], &[])? == exception,
                _ => false,
            };
            if valid { return vm.exception_call(e, args, key); }
        }
    }
    if key.type_name == "System.Xml.XmlConvert"
        && let Some(result) = xml::convert::call(vm, e, args)
    {
        return result;
    }
    if matches!(key.type_name.as_str(), "System.Xml.XmlReaderSettings" | "System.Xml.XmlReader"
        | "System.Xml.XmlTextReaderImpl" | "System.Xml.XmlNameTable" | "System.Xml.NameTable" | "System.Xml.IXmlLineInfo")
        && let Some(result) = xml::call(vm, e, args)
    {
        return result;
    }
    if let Some(result) = memory_stream::call(vm, e, args, key) {
        return result;
    }
    // These families validate the declared owner, receiver, and overload. Their
    // child callbacks use the normal restricted method dispatcher.
    if let Some(result) = vm.dictionary_runtime_call(e, args) {
        return result;
    }
    if let Some(result) = vm.list_runtime_call(e, args) {
        return result;
    }
    if let Some(result) = vm.collections_extra_call(e, args) {
        return result;
    }
    if matches!(key.type_name.as_str(), "System.Enum" | "System.Object" | "System.ValueType")
        && sig.has_this && matches!(e.name.as_str(), "Equals" | "GetHashCode")
        && let Some(result) = vm.enum_contract_call(e, args)
    {
        return result;
    }
    if sig.has_this && sig.return_type == TypeSig::Void && sig.generic_arity == 0
        && ((key.type_name == "System.Security.Cryptography.RNGCryptoServiceProvider"
                && e.name == ".ctor" && sig.params.is_empty())
            || (matches!(key.type_name.as_str(), "System.Security.Cryptography.RandomNumberGenerator"
                    | "System.Security.Cryptography.RNGCryptoServiceProvider")
                && e.name == "GetBytes" && key.parameter_types == ["System.Byte[]"]))
        && let Some(result) = cryptography::call(vm, e, args)
    {
        return result;
    }
    if sig.has_this && e.name == "ToString" && sig.return_type == TypeSig::String
        && matches!(key.type_name.as_str(), "System.SByte" | "System.Byte" | "System.Int16" | "System.UInt16"
            | "System.Int32" | "System.UInt32" | "System.Int64" | "System.UInt64" | "System.Single"
            | "System.Double" | "System.IFormattable")
        && let Some(result) = vm.numeric_types_call(e, args)
    {
        return result;
    }
    if (key.type_name == "System.Guid" && e.name == "NewGuid"
        || matches!(key.type_name.as_str(), "System.Guid" | "System.ValueType" | "System.Object" | "System.IFormattable")
            && e.name == "ToString")
        && let Some(result) = guid::call(vm, e, args)
    {
        return result;
    }
    if (key.type_name == "System.AppDomain" && matches!(e.name.as_str(),
        "get_CurrentDomain" | "GetAssemblies" | "GetData" | "SetData" | "add_AssemblyLoad" | "remove_AssemblyLoad"
        | "add_DomainUnload" | "remove_DomainUnload" | "add_ProcessExit" | "remove_ProcessExit")
        || key.type_name == "System.AssemblyLoadEventArgs"
            && matches!(e.name.as_str(), ".ctor" | "get_LoadedAssembly"))
        && let Some(result) = legacy_policy::call(vm, e, args)
    {
        return result;
    }
    if matches!(key.type_name.as_str(), "System.Reflection.Assembly" | "System.Reflection.RuntimeAssembly") {
        if matches!(e.name.as_str(), "GetName" | "get_FullName" | "get_IsDynamic" | "ToString" | "GetAssembly")
            && let Some(result) = core_identity::call(vm, e, args) {
            return result;
        }
        if matches!(e.name.as_str(), "get_Location" | "GetExecutingAssembly" | "GetEntryAssembly"
            | "op_Equality" | "op_Inequality")
            && let Some(result) = vm.assembly_resources_call(e, args) {
            return result;
        }
        if matches!(e.name.as_str(), "get_ReflectionOnly" | "GetReferencedAssemblies" | "GetTypes" | "GetExportedTypes")
            && let Some(result) = managed_loading::call(vm, e, args) {
            return result;
        }
    }
    if (key.type_name == "System.Version"
        || key.type_name == "System.Reflection.AssemblyName" && matches!(e.name.as_str(), "get_Name" | "get_FullName"))
        && let Some(result) = core_identity::call(vm, e, args) {
        return result;
    }
    if key.type_name == "System.Threading.Thread"
        && (e.name == ".ctor" && key.parameter_types.len() == 1
            || matches!(e.name.as_str(), "Start" | "get_IsBackground" | "set_IsBackground")) {
        if matches!(e.name.as_str(), ".ctor" | "Start")
            && (vm.resource_limits().max_guest_threads.is_none() || vm.config.max_steps.is_none()) {
            return Err(Error::ResourceLimit("game threads require finite guest thread and execution budgets".into()).into());
        }
        if let Some(result) = vm.threading_call(e, args) {
            return result;
        }
    }
    if matches!(key.type_name.as_str(), "System.Type" | "System.RuntimeType")
        && e.name == "get_Assembly" && let Some(result) = core_identity::call(vm, e, args) {
        return result;
    }
    if let Some(result) = vm.comparers_call(e, args) {
        return result;
    }
    if key.type_name == "System.StringComparer"
        && let Some(result) = vm.ordinal_string_comparer_call(e, args)
    {
        return result;
    }
    if matches!(
        key.type_name.as_str(),
        "System.Type" | "System.RuntimeType" | "System.Reflection.MemberInfo"
    ) && matches!(
        e.name.as_str(),
        "GetTypeFromHandle"
            | "get_TypeHandle"
            | "get_Name"
            | "get_Namespace"
            | "get_FullName"
            | "get_AssemblyQualifiedName"
            | "op_Equality"
            | "op_Inequality"
            | "get_BaseType"
            | "IsAssignableFrom"
            | "IsInstanceOfType"
            | "get_IsValueType"
            | "get_IsEnum"
            | "get_IsArray"
            | "get_IsClass"
            | "get_IsInterface"
    ) && !(key.type_name == "System.Reflection.MemberInfo"
        && e.signature.has_this
        && vm.reflected_token(&args[0]).is_err())
    {
        // Property, event and constructor objects answer MemberInfo
        // members through the custom-attribute reflection model.
        return vm.reflection_call(e, args, key);
    }
    use TypeSig::*;
    let params = sig.params.as_slice();
    match (
        key.type_name.as_str(),
        e.name.as_str(),
        sig.has_this,
        params,
        &sig.return_type,
    ) {
        ("System.Text.Unicode.Utf8", "FromUtf16" | "ToUtf16" | "IsValid", false, _, _)
            if let Some(result) = vm.text_primitives_call(e, args) => result,
        ("System.HashCode" | "System.Text.Ascii", _, _, _, _) => vm.modern_call(e, args),
        ("System.String", ".ctor", true, [Ptr(t)] | [Ptr(t), I4, I4], Void)
            if **t == Char => vm.string_call(e, args, key),
        ("System.String", "Format", false, _, String) if sig.generic_arity == 0 => {
            vm.modern_call(e, args)
        }
        ("System.Runtime.CompilerServices.RuntimeHelpers", "get_OffsetToStringData", false, [], I4) => {
            Ok(Some(Value::I32(super::super::interpreter::STRING_DATA_OFFSET)))
        }
        ("System.String", "GetHashCode", true, [], I4) => {
            let text = vm.string_value(&args[0])?;
            Ok(Some(Value::I32(mono_hash::hash(vm, &text)?)))
        }
        (
            "System.Runtime.CompilerServices.RuntimeHelpers",
            "InitializeArray",
            false,
            [Class(_), ValueType(_)],
            Void,
        ) if key.parameter_types == ["System.Array", "System.RuntimeFieldHandle"] => {
            vm.initialize_array(&args[0], &args[1])?;
            Ok(None)
        }
        ("System.Object", ".ctor", true, [], Void)
        | ("System.Object", "GetType", true, [], Class(_))
        | ("System.Object", "GetHashCode", true, [], I4)
        | ("System.Object", "ReferenceEquals", false, [Object, Object], Bool) => {
            vm.object_call(e, args)
        }
        ("System.String", "get_Length", true, [], I4)
        | ("System.String", "get_Chars", true, [I4], Char)
        | ("System.String", "Substring", true, [I4] | [I4, I4], String)
        | ("System.String", "IsNullOrEmpty", false, [String], Bool)
        | ("System.String", "Equals", true, [String] | [Object], Bool)
        | ("System.String", "Equals", false, [String, String], Bool)
        | ("System.String", "Replace", true, [String, String], String)
        | ("System.String", "op_Equality" | "op_Inequality", false, [String, String], Bool)
        | (
            "System.String",
            "Concat",
            false,
            [String, String] | [String, String, String] | [String, String, String, String],
            String,
        ) => {
            // Only the string overloads are admitted. Reject invalid IL stack
            // types before Concat could dispatch a user-provided ToString.
            for (param, value) in params.iter().zip(&args[usize::from(sig.has_this)..]) {
                if *param == String && !matches!(value, Value::Null) {
                    if !matches!(vm.heap.get(value.as_object()?)?, ObjectData::String(_)) {
                        return Err(invalid("string argument expected").into());
                    }
                }
            }
            vm.string_call(e, args, key)
        }
        ("System.String", "Equals", true, [String, ValueType(_)], Bool)
        | ("System.String", "Equals", false, [String, String, ValueType(_)], Bool)
            if key.parameter_types.last().is_some_and(|p| p == "System.StringComparison")
                && let Some(result) = vm.globalization_call(e, args) => result,
        ("System.String", "Concat", false, [Object] | [Object, Object] | [Object, Object, Object], String) => {
            for value in args {
                if !matches!(value, Value::Object(_) | Value::Null) { return Err(invalid("object argument expected").into()); }
            }
            vm.string_call(e, args, key)
        }
        ("System.String", "Concat", false, [SzArray(t)], String)
            if matches!(t.as_ref(), String | Object) => {
            if args[0] == Value::Null { return Err(vm.completion_parameter_error("System.ArgumentNullException", "values")); }
            let actual = vm.value_type(&args[0])?;
            let declared = vm.resolve_sig(e.assembly, &params[0], &[], &[])?;
            if !vm.type_assignable(&actual, &declared)? { return Err(invalid("invalid string concatenation array").into()); }
            vm.string_call(e, args, key)
        }
        ("System.Array", "get_Rank" | "get_Length", true, [], I4)
        | ("System.Array", "GetLength" | "GetLowerBound" | "GetUpperBound", true, [I4], I4) => vm.array_call(e, args),
        ("System.Globalization.CultureInfo", "get_InvariantCulture", false, [], Class(_))
        | ("System.Globalization.CultureInfo", "get_NumberFormat", true, [], Class(_))
        | ("System.String", "ToLower" | "ToUpper", true, [Class(_)], String)
            if let Some(result) = vm.globalization_call(e, args) => result,
        ("System.String", "Split", true, [SzArray(element)] | [SzArray(element), I4], SzArray(result))
            if **element == Char && **result == String
                && let Some(result) = vm.text_primitives_call(e, args) => result,
        ("System.String", "EndsWith" | "StartsWith", true, [String] | [String, ValueType(_)] | [String, Bool, Class(_)], Bool)
            if let Some(result) = vm.text_primitives_call(e, args) => result,
        ("System.Text.StringBuilder", ".ctor", true, [] | [I4] | [String], Void)
        | ("System.Text.StringBuilder", "Append", true, [String] | [Char], Class(_))
        | ("System.Text.StringBuilder", "ToString", true, [], String)
        | ("System.Text.StringBuilder", "get_Length", true, [], I4) => vm.modern_call(e, args),
        ("System.Object", "ToString", true, [], String)
            if let Some(result) = core_identity::call(vm, e, args) => result,
        ("System.Object", "ToString", true, [], String)
            if let actual = vm.value_type(&args[0])?
                && actual.is_builtin()
                && vm.base_type_name(&actual)? == "System.Text.StringBuilder"
                && let Some(result) = vm.modern_virtual_call(e, args) => result,
        ("System.Int32", "TryParse", false, [String, ByRef(output)], Bool) if **output == I4 => {
            vm.scalar_call(e, args, key)
        }
        ("System.IntPtr", ".ctor", true, [I4] | [I8], Void)
        | ("System.UIntPtr", ".ctor", true, [U4] | [U8], Void)
        | ("System.IntPtr", "ToInt32", true, [], I4)
        | ("System.IntPtr", "ToInt64", true, [], I8)
        | ("System.UIntPtr", "ToUInt32", true, [], U4)
        | ("System.UIntPtr", "ToUInt64", true, [], U8)
        | ("System.IntPtr" | "System.UIntPtr", "get_Size", false, [], I4) => vm.scalar_call(e, args, key),
        ("System.IntPtr" | "System.UIntPtr", "op_Explicit", false, [I | U | Ptr(_)], I | U | Ptr(_)) => vm.scalar_call(e, args, key),
        ("System.IntPtr" | "System.UIntPtr", ".ctor", true, [Ptr(element)], Void)
            if **element == Void => vm.scalar_call(e, args, key),
        ("System.IntPtr" | "System.UIntPtr", "ToPointer", true, [], Ptr(element))
            if **element == Void => vm.scalar_call(e, args, key),
        (owner @ ("System.IntPtr" | "System.UIntPtr"), "op_Equality" | "op_Inequality",
            false, [I | U | ValueType(_), I | U | ValueType(_)], Bool)
            if key.parameter_types == [owner, owner] => vm.scalar_call(e, args, key),
        ("System.Math" | "System.MathF", _, false, _, _) if pure_math_signature(key, sig) => {
            vm.math_call(e, args, key)
        }
        ("System.Console", "Write" | "WriteLine", false, _, Void) => {
            let text = match (params, args) {
                ([], []) if e.name == "WriteLine" => std::string::String::new(),
                ([String], [Value::Null]) => std::string::String::new(),
                ([String], [value]) => {
                    std::string::String::from_utf16_lossy(&vm.string_value(value)?)
                }
                ([Char], [Value::I32(v)]) => std::string::String::from_utf16_lossy(&[*v as u16]),
                ([Bool], [Value::I32(v)]) => if *v == 0 { "False" } else { "True" }.to_owned(),
                ([I4], [Value::I32(v)]) => v.to_string(),
                ([U4], [Value::I32(v)]) => (*v as u32).to_string(),
                ([I8], [Value::I64(v)]) => v.to_string(),
                ([U8], [Value::I64(v)]) => (*v as u64).to_string(),
                ([R4], [Value::F32(v)]) if v.is_finite() => v.to_string(),
                ([R4], [Value::F32(v)]) => float_text(f64::from(*v)),
                ([R8], [Value::F64(v)]) => float_text(*v),
                _ => return dispatch_intrinsics::unbound_game_method(vm, e, args, key),
            };
            vm.output.push_str(&text);
            if e.name == "WriteLine" {
                vm.output.push('\n');
            }
            Ok(None)
        }
        _ => dispatch_intrinsics::unbound_game_method(vm, e, args, key),
    }
}

fn pure_math_signature(key: &MethodKey, sig: &MethodSig) -> bool {
    use TypeSig::*;
    if key.type_name == "System.Math" && super::integral_math::signature(&key.name,sig) {return true;}
    let ret = &sig.return_type;
    let float = if key.type_name == "System.MathF" {
        R4
    } else {
        R8
    };
    let scalar = |ty: &TypeSig| {
        *ty == float
            || (key.type_name == "System.Math"
                && matches!(ty, I1 | I2 | I4 | I8 | U1 | U2 | U4 | U8 | R4))
    };
    match (key.name.as_str(), sig.params.as_slice()) {
        ("Clamp", [a, b, c]) => key.type_name == "System.Math" && matches!(a, R4 | R8) && a == b && b == c && ret == a,
        ("ILogB",[a]) => *a == float && *ret == I4,
        ("ScaleB",[a,I4]) => *a == float && ret == a,
        ("FusedMultiplyAdd",[a,b,c]) => *a == float && a == b && b == c && ret == a,
        ("Min" | "Max", [a, b]) => scalar(a) && a == b && ret == a,
        ("Abs" | "Sign", [a]) => {
            scalar(a)
                && !matches!(a, U1 | U2 | U4 | U8)
                && if key.name == "Sign" {
                    *ret == I4
                } else {
                    ret == a
                }
        }
        (
            "Sqrt" | "Sin" | "Cos" | "Tan" | "Asin" | "Acos" | "Atan" | "Sinh" | "Cosh" | "Tanh"
            | "Asinh" | "Acosh" | "Atanh" | "Cbrt" | "Log2" | "BitIncrement" | "BitDecrement" | "Exp" | "Log" | "Log10" | "Floor" | "Ceiling" | "Truncate" | "Round",
            [a],
        ) => *a == float && ret == a,
        ("Round", [a, b]) if *a == float && ret == a => {
            *b == I4 || key.parameter_types.get(1).is_some_and(|t| t == "System.MidpointRounding")
        }
        ("Round", [a, I4, _]) if *a == float && ret == a => {
            key.parameter_types.get(2).is_some_and(|t| t == "System.MidpointRounding")
        }
        ("IEEERemainder" | "CopySign" | "MinMagnitude" | "MaxMagnitude" | "Pow" | "Atan2" | "Log", [a, b]) => *a == float && a == b && ret == a,
        _ => false,
    }
}
