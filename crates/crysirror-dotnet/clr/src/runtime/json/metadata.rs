//! Reflection-backed JSON members. Attribute identity is resolved through the
//! loader; an identically named user attribute never becomes a JSON policy.
//! Reading metadata does not execute attribute constructors or user getters.
use super::*;
use crate::metadata::{AttributeType, AttributeValueData, Constant, CustomAttribute, MethodDef};

const PREFIX: &str = "System.Text.Json.Serialization.";
const IGNORE_ENUM: &str = "System.Text.Json.Serialization.JsonIgnoreCondition";
const NUMBERS_ENUM: &str = "System.Text.Json.Serialization.JsonNumberHandling";

#[derive(Clone)]
pub(super) struct Member {
    pub name: String,
    pub clr_name: String,
    pub ty: TypeHandle,
    pub getter: Option<MethodHandle>,
    pub setter: Option<MethodHandle>,
    pub field: Option<FieldHandle>,
    pub serialize: bool,
    pub deserialize: bool,
    pub ignore: Option<i32>,
    pub numbers: Option<i32>,
    pub order: i32,
}

#[derive(Default)]
struct Attributes {
    name: Option<String>,
    include: bool,
    ignore: Option<i32>,
    numbers: Option<i32>,
    order: i32,
}

struct Candidate {
    member: Member,
    clr_name: String,
    declaring: TypeHandle,
    virtual_property: bool,
}

fn metadata_error(message: &str) -> Error {
    managed("System.Reflection.CustomAttributeFormatException", message)
}

fn policy_error(message: &str) -> Error {
    managed("System.InvalidOperationException", message)
}

fn unsupported_policy(name: &str) -> Error {
    Error::Unsupported(format!("JSON metadata policy {name} is not implemented"))
}

fn attribute_constructor(
    vm: &mut Runtime,
    assembly: usize,
    attribute: &CustomAttribute,
) -> Result<(
    TypeHandle,
    String,
    MethodSig,
    usize,
    Vec<TypeHandle>,
    Vec<TypeHandle>,
)> {
    Ok(
        match vm.resolve_method(assembly, attribute.constructor, &[], &[])? {
            CallTarget::Managed(method) => {
                let definition = vm.assembly(method.assembly)?.method(method.token)?.clone();
                let owner = TypeHandle {
                    assembly: method.assembly,
                    token: definition.owner,
                    generic_args: (method.type_args.clone()).into(),
                };
                (
                    owner,
                    definition.name,
                    definition.signature,
                    method.assembly,
                    (method.type_args).into(),
                    (method.method_args).into(),
                )
            }
            CallTarget::External(method) => (
                method.owner.clone(),
                method.name.clone(),
                method.signature.clone(),
                method.assembly,
                (method.owner.generic_args.clone()).into(),
                method.method_args.clone(),
            ),
        },
    )
}

fn derived_converter(vm: &mut Runtime, ty: &TypeHandle) -> Result<bool> {
    let mut ty = ty.clone();
    let mut seen = HashSet::default();
    while !ty.is_builtin() {
        charge(vm, 1)?;
        if !seen.insert(ty.clone()) || seen.len() > 128 {
            return Err(metadata_error("cyclic JSON attribute base type"));
        }
        let Some(base) = vm.assembly(ty.assembly)?.type_def(ty.token)?.extends else {
            return Ok(false);
        };
        ty = vm.resolve_type(ty.assembly, base, &ty.generic_args, &[])?;
    }
    Ok(vm.base_type_name(&ty)? == "System.Text.Json.Serialization.JsonConverterAttribute")
}

fn enum_shape(vm: &mut Runtime, assembly: usize, serialized: &str) -> Result<AttributeType> {
    let ty = vm.ca_resolve_serialized(assembly, serialized)?;
    let name = vm.base_type_name(&ty)?;
    if !ty.is_builtin()
        || !ty.generic_args.is_empty()
        || !matches!(name.as_str(), IGNORE_ENUM | NUMBERS_ENUM)
        || vm.enum_storage_type(&ty)? != Some(TypeHandle::builtin(8))
    {
        return Err(metadata_error(
            "JSON attribute named argument has the wrong enum identity",
        ));
    }
    Ok(AttributeType::Enum {
        name: (name).into(),
        underlying: Box::new(AttributeType::I4),
    })
}

fn number(value: &crate::metadata::AttributeValue) -> Result<i32> {
    match value.value {
        AttributeValueData::Scalar(Constant::I4(value)) => Ok(value),
        _ => Err(metadata_error(
            "JSON attribute integer has an incorrect encoding",
        )),
    }
}

fn attributes(
    vm: &mut Runtime,
    assembly: usize,
    token: u32,
    include_only: bool,
) -> Result<Attributes> {
    let records: Vec<_> = vm
        .assembly(assembly)?
        .custom_attributes_for(token)
        .cloned()
        .collect();
    let mut result = Attributes::default();
    let mut seen = HashSet::default();
    for attribute in records {
        charge(vm, 1)?;
        let (owner, ctor_name, signature, context, type_args, method_args) =
            attribute_constructor(vm, assembly, &attribute)?;
        if !owner.is_builtin() {
            if !include_only && derived_converter(vm, &owner)? {
                return Err(unsupported_policy("derived JsonConverterAttribute"));
            }
            continue;
        }
        let name = vm.base_type_name(&owner)?;
        if include_only && name != "System.Text.Json.Serialization.JsonIncludeAttribute" {
            continue;
        }
        if matches!(
            name.as_str(),
            "System.Runtime.CompilerServices.RequiredMemberAttribute"
                | "System.Runtime.CompilerServices.CompilerFeatureRequiredAttribute"
        ) {
            return Err(unsupported_policy(&name));
        }
        if !name.starts_with(PREFIX) {
            continue;
        }
        let kind = name.trim_start_matches(PREFIX);
        if !matches!(
            kind,
            "JsonPropertyNameAttribute"
                | "JsonIgnoreAttribute"
                | "JsonIncludeAttribute"
                | "JsonPropertyOrderAttribute"
                | "JsonNumberHandlingAttribute"
        ) {
            return Err(unsupported_policy(&name));
        }
        if !seen.insert(name.clone()) {
            return Err(managed(
                "System.Reflection.AmbiguousMatchException",
                "duplicate JSON attribute",
            ));
        }
        if ctor_name != ".ctor"
            || !signature.has_this
            || signature.explicit_this
            || signature.calling_convention != 0
            || signature.generic_arity != 0
            || signature.sentinel.is_some()
            || !signature.return_type.is_void()
            || !owner.generic_args.is_empty()
            || !method_args.is_empty()
        {
            return Err(metadata_error(
                "JSON attribute constructor has an invalid signature",
            ));
        }
        let (expected, shapes) = match kind {
            "JsonPropertyNameAttribute" => {
                (vec![TypeHandle::builtin(14)], vec![AttributeType::String])
            }
            "JsonPropertyOrderAttribute" => (vec![TypeHandle::builtin(8)], vec![AttributeType::I4]),
            "JsonNumberHandlingAttribute" => (
                vec![vm.builtin_type(NUMBERS_ENUM)],
                vec![AttributeType::Enum {
                    name: NUMBERS_ENUM.into(),
                    underlying: Box::new(AttributeType::I4),
                }],
            ),
            _ => (Vec::new(), Vec::new()),
        };
        let actual = signature
            .params
            .iter()
            .map(|sig| vm.resolve_sig(context, sig, &type_args, &method_args))
            .collect::<Result<Vec<_>>>()?;
        if actual != expected {
            return Err(metadata_error(
                "JSON attribute constructor parameter identity differs",
            ));
        }
        if kind == "JsonNumberHandlingAttribute"
            && !matches!(signature.params.as_slice(), [TypeSig::ValueType(_)])
        {
            return Err(metadata_error(
                "JSON number handling requires a value-type enum parameter",
            ));
        }
        let decoded = crate::metadata::decode_custom_attribute(&attribute.value, &shapes, |name| {
            enum_shape(vm, assembly, name)
        })
        .map_err(|error| match error {
            Error::BadImage(message) => metadata_error(&message),
            other => other,
        })?;
        if kind != "JsonIgnoreAttribute" && !decoded.named_arguments.is_empty() {
            return Err(metadata_error(
                "JSON attribute contains an unknown named argument",
            ));
        }
        match kind {
            "JsonPropertyNameAttribute" => {
                let value = &decoded.fixed_arguments[0].value;
                let AttributeValueData::Scalar(Constant::String(units)) = value else {
                    return Err(policy_error("JsonPropertyName cannot be null"));
                };
                result.name = Some(String::from_utf16(units).map_err(|_| {
                    unsupported_policy("property name containing an unpaired UTF-16 surrogate")
                })?);
            }
            "JsonIgnoreAttribute" => {
                let mut condition = 1;
                let mut assigned = false;
                for argument in decoded.named_arguments {
                    if assigned
                        || argument.is_field
                        || argument.name != "Condition"
                        || !matches!(&argument.value.ty, AttributeType::Enum { name, underlying }
                            if name == IGNORE_ENUM && underlying.as_ref() == &AttributeType::I4)
                    {
                        return Err(metadata_error(
                            "JsonIgnore has an invalid Condition argument",
                        ));
                    }
                    assigned = true;
                    condition = number(&argument.value)?;
                }
                if !(0..=3).contains(&condition) {
                    return Err(policy_error("JsonIgnoreCondition value is invalid"));
                }
                result.ignore = Some(condition);
            }
            "JsonIncludeAttribute" => result.include = true,
            "JsonPropertyOrderAttribute" => result.order = number(&decoded.fixed_arguments[0])?,
            "JsonNumberHandlingAttribute" => {
                let flags = number(&decoded.fixed_arguments[0])?;
                if flags & !7 != 0 {
                    return Err(managed("System.ArgumentOutOfRangeException", "handling"));
                }
                result.numbers = Some(flags);
            }
            _ => unreachable!(),
        }
    }
    Ok(result)
}

fn public(method: &MethodDef) -> bool {
    method.flags & 7 == 6
}

fn method_handle(ty: &TypeHandle, token: u32) -> MethodHandle {
    MethodHandle {
        assembly: ty.assembly,
        token,
        type_args: (ty.generic_args.clone()).into(),
        method_args: (vec![]).into(),
    }
}

fn accessor(
    vm: &mut Runtime,
    declaring: &TypeHandle,
    token: Option<u32>,
    property_type: &TypeHandle,
    setter: bool,
    include: bool,
) -> Result<Option<MethodHandle>> {
    let Some(token) = token else { return Ok(None) };
    let method = vm.assembly(declaring.assembly)?.method(token)?.clone();
    if method.flags & 0x10 != 0 || (!include && !public(&method)) {
        return Ok(None);
    }
    let sig = &method.signature;
    if method.owner != declaring.token
        || !sig.has_this
        || sig.explicit_this
        || sig.calling_convention != 0
        || sig.generic_arity != 0
        || sig.sentinel.is_some()
        || sig.params.len() != usize::from(setter)
    {
        return Err(invalid("JSON property accessor has an invalid signature"));
    }
    let returned = vm.resolve_sig(
        declaring.assembly,
        &sig.return_type,
        &declaring.generic_args,
        &[],
    )?;
    let expected_return = if setter {
        TypeHandle::builtin(1)
    } else {
        property_type.clone()
    };
    if returned != expected_return
        || (setter
            && vm.resolve_sig(
                declaring.assembly,
                &sig.params[0],
                &declaring.generic_args,
                &[],
            )? != *property_type)
    {
        return Err(invalid(
            "JSON property accessor type differs from its property",
        ));
    }
    Ok(Some(method_handle(declaring, token)))
}

fn invalid_member_type(vm: &Runtime, ty: &TypeHandle) -> Result<bool> {
    Ok(*ty == TypeHandle::builtin(1)
        || matches!(
            vm.compound_elements.get(ty),
            Some((_, CompoundTypeKind::ByRef | CompoundTypeKind::Pointer))
        )
        || vm.reflection_contains_generic_parameters(ty)?
        || vm.generic_type_is_byref_like(ty)?)
}

fn number_handling(
    vm: &mut Runtime,
    ty: &TypeHandle,
    attributes: &Attributes,
    parent: Option<i32>,
) -> Result<Option<i32>> {
    if attributes.ignore == Some(1) {
        return Ok(None);
    }
    let mut potential_number = ty.clone();
    if let Some((element, rank)) = vm.array_types.get(ty) {
        // byte[] has the scalar base64 converter rather than a numeric
        // collection converter. A numeric policy on that property is invalid.
        if *rank == 1 && *element != TypeHandle::builtin(5) {
            potential_number = element.clone();
        }
    } else if ty.is_builtin() {
        let name = vm.base_type_name(ty)?;
        match (name.as_str(), ty.generic_args.as_slice()) {
            (
                "System.Collections.Generic.List`1"
                | "System.Collections.Generic.IList`1"
                | "System.Collections.Generic.ICollection`1"
                | "System.Collections.Generic.IEnumerable`1"
                | "System.Collections.Generic.IReadOnlyList`1"
                | "System.Collections.Generic.IReadOnlyCollection`1",
                [element],
            ) => potential_number = element.clone(),
            (
                "System.Collections.Generic.Dictionary`2"
                | "System.Collections.Generic.IDictionary`2"
                | "System.Collections.Generic.IReadOnlyDictionary`2",
                [_, element],
            ) => potential_number = element.clone(),
            _ => {}
        }
    }
    potential_number = vm
        .nullable_inner(&potential_number)?
        .unwrap_or(potential_number);
    let applicable = potential_number.is_builtin()
        && ((4..=13).contains(&potential_number.token)
            || potential_number == TypeHandle::builtin(28)
            || vm.base_type_name(&potential_number)? == "System.Decimal");
    if applicable {
        Ok(attributes.numbers.or(parent))
    } else if attributes.numbers.is_some_and(|flags| flags != 0) {
        Err(policy_error(
            "JsonNumberHandling is invalid for this property type",
        ))
    } else {
        // Type-level number handling applies to numeric members only; it
        // must not leak through an unrelated nested POCO's member options.
        Ok(None)
    }
}

fn add_member(
    vm: &mut Runtime,
    members: &mut Vec<Candidate>,
    ignored: &mut Vec<(String, TypeHandle, TypeHandle, bool)>,
    candidate: Candidate,
    insensitive: bool,
) -> VmResult<()> {
    let mut collision = None;
    for (index, previous) in members.iter().enumerate() {
        if options::names_equal(
            vm,
            &previous.member.name,
            &candidate.member.name,
            insensitive,
        )? {
            collision = Some(index);
            break;
        }
    }
    let ignored_now = candidate.member.ignore == Some(1);
    let ignored_entry = ignored_now.then(|| {
        (
            candidate.clr_name.clone(),
            candidate.declaring.clone(),
            candidate.member.ty.clone(),
            candidate.virtual_property,
        )
    });
    if let Some(index) = collision {
        let previous = &members[index];
        if previous.member.ignore == Some(1) {
            members[index] = candidate;
        } else if !ignored_now {
            let shadowed = previous.clr_name == candidate.clr_name
                && vm.type_assignable(&previous.declaring, &candidate.declaring)?;
            let mut hidden_by_ignored = false;
            for (name, declaring, _, _) in ignored.iter() {
                if name == &candidate.clr_name
                    && vm.type_assignable(declaring, &candidate.declaring)?
                {
                    hidden_by_ignored = true;
                    break;
                }
            }
            if !shadowed && !hidden_by_ignored {
                return Err(policy_error("JSON property names collide").into());
            }
        }
    } else {
        reserve(members, 1)?;
        members.push(candidate);
    }
    if let Some(entry) = ignored_entry {
        reserve(ignored, 1)?;
        ignored.push(entry);
    }
    Ok(())
}

fn hierarchy(vm: &mut Runtime, ty: &TypeHandle) -> Result<Vec<TypeHandle>> {
    let mut nodes = Vec::new();
    let mut pending = vec![ty.clone()];
    let mut seen = HashSet::default();
    while let Some(current) = pending.pop() {
        charge(vm, 1)?;
        if current.is_builtin() {
            continue;
        }
        if !seen.insert(current.clone()) {
            continue;
        }
        if seen.len() > 128 {
            return Err(Error::TypeLoad(
                "JSON member hierarchy exceeds 128 types".into(),
            ));
        }
        let definition = vm
            .assembly(current.assembly)?
            .type_def(current.token)?
            .clone();
        let context = vm.reflection_type_context(&current)?;
        let mut parents = Vec::new();
        if definition.flags & 0x20 != 0 {
            for &interface in &definition.interfaces {
                parents.push(vm.resolve_type(current.assembly, interface, &context, &[])?);
            }
        } else if let Some(base) = definition.extends {
            parents.push(vm.resolve_type(current.assembly, base, &context, &[])?);
        }
        parents.retain(|parent| !parent.is_builtin());
        reserve(&mut pending, parents.len())?;
        pending.extend(parents.iter().rev().cloned());
        reserve(&mut nodes, 1)?;
        nodes.push((current, parents));
    }
    // Match the fixed reference's Kahn ordering: enqueue base interfaces in
    // discovery order, remove their edges, then reverse the completed sequence.
    // Merely choosing a derived node first gives a different sibling order in
    // an interface diamond, which also changes the observable property order.
    let mut result = Vec::new();
    reserve(&mut result, nodes.len())?;
    let mut queue = Vec::new();
    reserve(&mut queue, nodes.len())?;
    for (index, (_, parents)) in nodes.iter().enumerate() {
        if parents.is_empty() {
            queue.push(index);
        }
    }
    let mut next = 0;
    while next < queue.len() {
        charge(vm, nodes.len())?;
        let current = nodes[queue[next]].0.clone();
        next += 1;
        for (index, (_, parents)) in nodes.iter_mut().enumerate() {
            if parents.contains(&current) {
                parents.retain(|parent| parent != &current);
                if parents.is_empty() {
                    queue.push(index);
                }
            }
        }
        result.push(current);
    }
    if result.len() != nodes.len() {
        return Err(Error::TypeLoad("cyclic JSON member hierarchy".into()));
    }
    result.reverse();
    Ok(result)
}

#[derive(Clone)]
pub(super) struct Parameter {
    pub ty: TypeHandle,
    pub member: usize,
    pub default: Value,
}

#[derive(Clone)]
pub(super) struct Constructor {
    pub method: Option<MethodHandle>,
    pub parameters: Vec<Parameter>,
}

/// Select a constructor from actual metadata, then bind its CLR parameter names
/// to member names/types. A JSON naming policy never renames constructor args.
pub(super) fn constructor(
    vm: &mut Runtime,
    ty: &TypeHandle,
    members: &[Member],
) -> VmResult<Constructor> {
    let definition = vm.assembly(ty.assembly)?.type_def(ty.token)?.clone();
    let mut selected = None;
    for token in definition.methods {
        let method = vm.assembly(ty.assembly)?.method(token)?.clone();
        if method.name != ".ctor" {
            continue;
        }
        let records: Vec<_> = vm
            .assembly(ty.assembly)?
            .custom_attributes_for(token)
            .cloned()
            .collect();
        for attribute in records {
            charge(vm, 1)?;
            let (owner, name, sig, _, _, method_args) =
                attribute_constructor(vm, ty.assembly, &attribute)?;
            if !owner.is_builtin()
                || vm.base_type_name(&owner)?
                    != "System.Text.Json.Serialization.JsonConstructorAttribute"
            {
                continue;
            }
            if name != ".ctor"
                || !sig.has_this
                || sig.explicit_this
                || sig.calling_convention != 0
                || sig.generic_arity != 0
                || sig.sentinel.is_some()
                || !sig.return_type.is_void()
                || !sig.params.is_empty()
                || !owner.generic_args.is_empty()
                || !method_args.is_empty()
            {
                return Err(
                    metadata_error("JsonConstructor attribute has an invalid signature").into(),
                );
            }
            let decoded = crate::metadata::decode_custom_attribute(&attribute.value, &[], |name| {
                enum_shape(vm, ty.assembly, name)
            })
            .map_err(|error| match error {
                Error::BadImage(message) => metadata_error(&message),
                other => other,
            })?;
            if !decoded.named_arguments.is_empty() {
                return Err(
                    metadata_error("JsonConstructor attribute contains named arguments").into(),
                );
            }
            if selected.replace(method.clone()).is_some() {
                return Err(policy_error("more than one JSON constructor is selected").into());
            }
        }
    }

    let definition = vm.assembly(ty.assembly)?.type_def(ty.token)?.clone();
    let is_value = vm.is_value_type(ty)?;
    if selected.is_none() {
        let mut public_constructors = Vec::new();
        for token in &definition.methods {
            let method = vm.assembly(ty.assembly)?.method(*token)?.clone();
            if method.name == ".ctor" && public(&method) && method.flags & 0x10 == 0 {
                reserve(&mut public_constructors, 1)?;
                public_constructors.push(method);
            }
        }
        selected = public_constructors
            .iter()
            .find(|method| method.signature.params.is_empty())
            .cloned();
        if selected.is_none() && !is_value && public_constructors.len() == 1 {
            selected = public_constructors.pop();
        }
    }
    let Some(method) = selected else {
        if is_value {
            return Ok(Constructor {
                method: None,
                parameters: Vec::new(),
            });
        }
        return Err(managed(
            "System.NotSupportedException",
            "JSON needs a selected constructor or one unambiguous public constructor",
        )
        .into());
    };
    if !method.signature.has_this
        || method.flags & 0x10 != 0
        || method.signature.explicit_this
        || method.signature.calling_convention != 0
        || method.signature.sentinel.is_some()
        || method.signature.generic_arity != 0
        || !method.signature.return_type.is_void()
    {
        return Err(policy_error("invalid JSON constructor signature").into());
    }
    let handle = method_handle(ty, method.token);
    let mut parameters = Vec::new();
    reserve(&mut parameters, method.signature.params.len())?;
    let records = vm
        .assembly(ty.assembly)?
        .params
        .iter()
        .filter(|p| p.method == method.token && p.sequence != 0)
        .cloned()
        .collect::<Vec<_>>();
    let mut bound = HashSet::default();
    for (index, signature) in method.signature.params.iter().enumerate() {
        charge(vm, 1)?;
        let parameter_type = vm.resolve_sig(ty.assembly, signature, &ty.generic_args, &[])?;
        let record = records
            .iter()
            .find(|p| usize::from(p.sequence) == index + 1)
            .ok_or_else(|| policy_error("JSON constructor parameter metadata is missing"))?;
        if record.name.is_empty() || invalid_member_type(vm, &parameter_type)? {
            return Err(policy_error("JSON constructor parameter cannot be bound").into());
        }
        let mut found = None;
        for (position, member) in members.iter().enumerate() {
            if member.ty == parameter_type
                && options::names_equal(vm, &record.name, &member.clr_name, true)?
            {
                if found.replace(position).is_some() {
                    return Err(policy_error(
                        "multiple JSON members bind one constructor parameter",
                    )
                    .into());
                }
            }
        }
        let member = found.ok_or_else(|| policy_error("each JSON constructor parameter must bind a member with the same CLR name and type"))?;
        if !bound.insert(member) {
            return Err(
                policy_error("multiple constructor parameters bind one JSON member").into(),
            );
        }
        let default = if let Some(constant) = &record.constant {
            if matches!(constant, Constant::Null) && vm.is_value_type(&parameter_type)? {
                vm.default_value(&parameter_type)?
            } else {
                vm.constant_value(constant.clone())?
            }
        } else if let Some(value) =
            vm.reflection_attribute_constant(ty.assembly, record.token, false)?
        {
            if vm.is_value_type(&parameter_type)? {
                vm.unbox_for_type(value, &parameter_type)?
            } else {
                value
            }
        } else {
            vm.default_value(&parameter_type)?
        };
        vm.transient_roots.push(default.clone());
        parameters.push(Parameter {
            ty: parameter_type,
            member,
            default,
        });
    }
    Ok(Constructor {
        method: Some(handle),
        parameters,
    })
}

/// Primitive/enum and null shortcuts still need the declared type's policy.
/// Inspect metadata without constructing an instance or invoking attributes.
pub(super) fn validate_type_policy(vm: &mut Runtime, ty: &TypeHandle) -> VmResult<()> {
    if !ty.is_builtin() {
        attributes(vm, ty.assembly, ty.token, false)?;
    }
    Ok(())
}

pub(super) fn members(
    vm: &mut Runtime,
    ty: &TypeHandle,
    options: &options::Options,
) -> VmResult<Vec<Member>> {
    if ty.is_builtin() {
        return Err(unsupported_policy("reflection members of an intrinsic type").into());
    }
    let mark = vm.transient_roots.len();
    vm.transient_roots.push(options.naming.clone());
    let result = (|| {
        let type_attributes = attributes(vm, ty.assembly, ty.token, false)?;
        let mut selected = Vec::new();
        let mut ignored = Vec::new();
        for declaring in hierarchy(vm, ty)? {
            let definition = vm
                .assembly(declaring.assembly)?
                .type_def(declaring.token)?
                .clone();
            let properties: Vec<_> = vm
                .assembly(declaring.assembly)?
                .properties
                .iter()
                .filter(|property| property.owner == declaring.token)
                .cloned()
                .collect();
            for property in properties {
                charge(vm, 1)?;
                if !property.signature.has_this || !property.signature.params.is_empty() {
                    continue;
                }
                let property_type = vm.resolve_sig(
                    declaring.assembly,
                    &property.signature.return_type,
                    &declaring.generic_args,
                    &[],
                )?;
                let mut virtual_property = false;
                let mut publicly_accessible = false;
                for token in [property.getter, property.setter].into_iter().flatten() {
                    let method = vm.assembly(declaring.assembly)?.method(token)?;
                    virtual_property |= method.flags & 0x40 != 0;
                    publicly_accessible |= method.flags & 0x10 == 0 && public(method);
                }
                if virtual_property
                    && ignored.iter().any(|(name, _, ty, virtual_member)| {
                        name == &property.name && ty == &property_type && *virtual_member
                    })
                {
                    continue;
                }
                if !publicly_accessible
                    && !attributes(vm, declaring.assembly, property.token, true)?.include
                {
                    continue;
                }
                let attributes = attributes(vm, declaring.assembly, property.token, false)?;
                let getter = accessor(
                    vm,
                    &declaring,
                    property.getter,
                    &property_type,
                    false,
                    attributes.include,
                )?;
                let setter = accessor(
                    vm,
                    &declaring,
                    property.setter,
                    &property_type,
                    true,
                    attributes.include,
                )?;
                if getter.is_none() && setter.is_none() && !attributes.include {
                    continue;
                }
                if invalid_member_type(vm, &property_type)? {
                    if attributes.ignore == Some(1) {
                        continue;
                    }
                    return Err(
                        policy_error("JSON property has an invalid serialization type").into(),
                    );
                }
                if attributes.ignore == Some(3)
                    && vm.is_value_type(&property_type)?
                    && vm.nullable_inner(&property_type)?.is_none()
                {
                    return Err(policy_error(
                        "JsonIgnore WhenWritingNull requires a nullable property type",
                    )
                    .into());
                }
                let numbers =
                    number_handling(vm, &property_type, &attributes, type_attributes.numbers)?;
                let name = match attributes.name {
                    Some(name) => name,
                    None => options::convert_name(vm, &options.naming, &property.name)?,
                };
                let active = attributes.ignore != Some(1);
                let member = Member {
                    name,
                    clr_name: property.name.clone(),
                    ty: property_type,
                    serialize: active && getter.is_some(),
                    deserialize: active && setter.is_some(),
                    getter,
                    setter,
                    field: None,
                    ignore: attributes.ignore,
                    numbers,
                    order: attributes.order,
                };
                add_member(
                    vm,
                    &mut selected,
                    &mut ignored,
                    Candidate {
                        member,
                        clr_name: property.name,
                        declaring: declaring.clone(),
                        virtual_property,
                    },
                    options.insensitive,
                )?;
            }
            for token in definition.fields {
                charge(vm, 1)?;
                let field = vm.assembly(declaring.assembly)?.field(token)?.clone();
                if field.flags & 0x10 != 0 {
                    continue;
                }
                if !(options.fields && field.flags & 7 == 6)
                    && !attributes(vm, declaring.assembly, token, true)?.include
                {
                    continue;
                }
                let attributes = attributes(vm, declaring.assembly, token, false)?;
                let field_type =
                    vm.resolve_sig(declaring.assembly, &field.ty, &declaring.generic_args, &[])?;
                if invalid_member_type(vm, &field_type)? {
                    if attributes.ignore == Some(1) {
                        continue;
                    }
                    return Err(policy_error("JSON field has an invalid serialization type").into());
                }
                if attributes.ignore == Some(3)
                    && vm.is_value_type(&field_type)?
                    && vm.nullable_inner(&field_type)?.is_none()
                {
                    return Err(policy_error(
                        "JsonIgnore WhenWritingNull requires a nullable field type",
                    )
                    .into());
                }
                let numbers =
                    number_handling(vm, &field_type, &attributes, type_attributes.numbers)?;
                let name = match attributes.name {
                    Some(name) => name,
                    None => options::convert_name(vm, &options.naming, &field.name)?,
                };
                let active = attributes.ignore != Some(1);
                let member = Member {
                    name,
                    clr_name: field.name.clone(),
                    ty: field_type,
                    getter: None,
                    setter: None,
                    field: Some(FieldHandle::new(
                        declaring.assembly,
                        token,
                        declaring.clone(),
                    )),
                    serialize: active,
                    deserialize: active && field.flags & 0x20 == 0,
                    ignore: attributes.ignore,
                    numbers,
                    order: attributes.order,
                };
                add_member(
                    vm,
                    &mut selected,
                    &mut ignored,
                    Candidate {
                        member,
                        clr_name: field.name,
                        declaring: declaring.clone(),
                        virtual_property: false,
                    },
                    options.insensitive,
                )?;
            }
        }
        selected.sort_by_key(|candidate| candidate.member.order);
        Ok(selected
            .into_iter()
            .map(|candidate| candidate.member)
            .collect())
    })();
    vm.transient_roots.truncate(mark);
    result
}

fn field_address(vm: &Runtime, receiver: &Value, field: &FieldHandle) -> Result<ManagedByRef> {
    Ok(match receiver {
        Value::ByRef(parent) => ManagedByRef::StructField {
            parent: Box::new(parent.clone()),
            field: field.clone().into(),
        },
        Value::Object(object) => match vm.heap.get(*object)? {
            ObjectData::Instance { .. } => ManagedByRef::Field {
                object: *object,
                field: field.clone().into(),
            },
            ObjectData::Boxed {
                value: Value::Struct(_),
                ..
            } => ManagedByRef::StructField {
                parent: Box::new(ManagedByRef::Boxed(*object)),
                field: field.clone().into(),
            },
            _ => return Err(invalid("JSON field receiver has no instance storage")),
        },
        _ => return Err(invalid("JSON field receiver is not addressable")),
    })
}

fn method_receiver(vm: &Runtime, receiver: &Value) -> Result<Value> {
    Ok(match receiver {
        Value::Object(object) if matches!(vm.heap.get(*object)?, ObjectData::Boxed { .. }) => {
            Value::ByRef(ManagedByRef::Boxed(*object))
        }
        Value::Object(_) | Value::ByRef(_) => receiver.clone(),
        _ => return Err(invalid("JSON property receiver is not addressable")),
    })
}

pub(super) fn read_value(vm: &mut Runtime, receiver: &Value, member: &Member) -> VmResult<Value> {
    if !member.serialize {
        return Err(invalid("JSON member is not readable").into());
    }
    let mark = vm.transient_roots.len();
    vm.transient_roots.push(receiver.clone());
    let result = (|| {
        if let Some(field) = &member.field {
            if let Value::Struct(record) = receiver {
                return record
                    .fields
                    .get(field)
                    .cloned()
                    .ok_or_else(|| invalid("JSON struct field is missing").into());
            }
            return vm
                .read_byref(&field_address(vm, receiver, field)?)
                .map_err(Into::into);
        }
        let method = member
            .getter
            .as_ref()
            .ok_or_else(|| invalid("JSON getter is missing"))?;
        let receiver = method_receiver(vm, receiver)?;
        let target = vm.virtual_target(CallTarget::Managed(method.clone()), &receiver)?;
        vm.invoke_target(target, vec![receiver])?
            .ok_or_else(|| invalid("JSON getter returned void").into())
    })();
    vm.transient_roots.truncate(mark);
    result
}

pub(super) fn write_value(
    vm: &mut Runtime,
    receiver: &Value,
    member: &Member,
    value: Value,
) -> VmResult<()> {
    if !member.deserialize {
        return Err(invalid("JSON member is not writable").into());
    }
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend([receiver.clone(), value.clone()]);
    let result = (|| {
        if !vm.value_fits(&value, &member.ty)? {
            return Err(invalid("JSON member value has an incompatible type").into());
        }
        if let Some(field) = &member.field {
            return vm
                .write_byref(&field_address(vm, receiver, field)?, value)
                .map_err(Into::into);
        }
        let method = member
            .setter
            .as_ref()
            .ok_or_else(|| invalid("JSON setter is missing"))?;
        let receiver = method_receiver(vm, receiver)?;
        let target = vm.virtual_target(CallTarget::Managed(method.clone()), &receiver)?;
        if vm.invoke_target(target, vec![receiver, value])?.is_some() {
            return Err(invalid("JSON setter returned a value").into());
        }
        Ok(())
    })();
    vm.transient_roots.truncate(mark);
    result
}
