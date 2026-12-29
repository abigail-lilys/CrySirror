//! DefaultBinder selection uses resolved metadata identities and the fixed CLR
//! primitive conversion table. Guest binders execute ordinary managed methods.
use super::*;
use crate::runtime::builtins::ReflectionFlags;

#[derive(Clone)]
struct MethodCandidate {
    method: MethodHandle,
    value: Value,
    parameters: Vec<TypeHandle>,
}

struct PropertyCandidate {
    owner: TypeHandle,
    definition: PropertyDef,
    value: Value,
    property_type: TypeHandle,
    parameters: Vec<TypeHandle>,
}

impl Runtime {
    fn reflection_binding_work(&mut self, count: usize) -> Result<()> {
        self.steps = self
            .steps
            .checked_add(count as u64)
            .ok_or_else(|| Error::ResourceLimit("reflection binding work overflow".into()))?;
        if self
            .config
            .max_steps
            .is_some_and(|limit| self.steps > limit)
        {
            return Err(Error::ResourceLimit(
                "maximum instruction count exceeded".into(),
            ));
        }
        Ok(())
    }

    fn reflection_binding_null(&mut self, parameter: &str) -> Trap {
        self.reflection_instantiation_error(
            "System.ArgumentNullException",
            "Value cannot be null.",
            Some(parameter),
        )
    }

    fn reflection_binding_types(
        &mut self,
        value: &Value,
        parameter: &str,
    ) -> VmResult<Vec<TypeHandle>> {
        if matches!(value, Value::Null) {
            return Err(self.reflection_binding_null(parameter));
        }
        let values = self.array_elements(value)?;
        self.reflection_binding_work(values.len())?;
        values
            .iter()
            .map(|value| {
                if matches!(value, Value::Null) {
                    Err(self.reflection_binding_null(parameter))
                } else {
                    self.reflected_type(value).map_err(Into::into)
                }
            })
            .collect()
    }

    fn reflection_binding_method(&mut self, value: Value) -> Result<MethodCandidate> {
        let method = self.reflection_member_method(&value)?;
        let definition = self.reflection_method_definition(&method)?;
        let (types, methods) = self.reflection_method_context(&method)?;
        let parameters = definition
            .signature
            .params
            .iter()
            .map(|sig| self.resolve_sig(method.assembly, sig, &types, &methods))
            .collect::<Result<Vec<_>>>()?;
        Ok(MethodCandidate {
            method,
            value,
            parameters,
        })
    }

    fn reflection_binding_depth(&mut self, method: &MethodHandle) -> Result<usize> {
        let definition = self.reflection_method_definition(method)?;
        let owner = self.reflection_method_owner(method, &definition);
        self.reflection_binding_type_depth(&owner)
    }

    fn reflection_binding_type_depth(&mut self, owner: &TypeHandle) -> Result<usize> {
        let mut current = Some(owner.clone());
        let mut visited = HashSet::default();
        while let Some(ty) = current {
            self.reflection_binding_work(1)?;
            if visited.len() >= 128 || !visited.insert(ty.clone()) {
                return Err(Error::TypeLoad(
                    "cyclic reflection declaring hierarchy".into(),
                ));
            }
            current = self.reflection_base_type(&ty)?;
        }
        Ok(visited.len())
    }

    fn reflection_binding_property(&mut self, value: Value) -> Result<PropertyCandidate> {
        let (owner, definition) = self.reflection_property_descriptor(&value)?;
        let context = self.reflection_type_context(&owner)?;
        let property_type = self.resolve_sig(
            owner.assembly,
            &definition.signature.return_type,
            &context,
            &[],
        )?;
        let parameters = definition
            .signature
            .params
            .iter()
            .map(|sig| self.resolve_sig(owner.assembly, sig, &context, &[]))
            .collect::<Result<Vec<_>>>()?;
        Ok(PropertyCandidate {
            owner,
            definition,
            value,
            property_type,
            parameters,
        })
    }

    fn reflection_binding_specific_type(
        &mut self,
        left: &TypeHandle,
        right: &TypeHandle,
        requested: Option<&TypeHandle>,
    ) -> Result<i32> {
        if left == right {
            return Ok(0);
        }
        if requested == Some(left) {
            return Ok(1);
        }
        if requested == Some(right) {
            return Ok(2);
        }
        let left_element = match self.compound_elements.get(left) {
            Some((element, CompoundTypeKind::ByRef)) => Some(element.clone()),
            _ => None,
        };
        let right_element = match self.compound_elements.get(right) {
            Some((element, CompoundTypeKind::ByRef)) => Some(element.clone()),
            _ => None,
        };
        if left_element.as_ref() == Some(right) && right_element.is_none() {
            return Ok(2);
        }
        if right_element.as_ref() == Some(left) && left_element.is_none() {
            return Ok(1);
        }
        let left = left_element.as_ref().unwrap_or(left);
        let right = right_element.as_ref().unwrap_or(right);
        let primitive = |ty: &TypeHandle| ty.is_builtin() && matches!(ty.token, 2..=13 | 24 | 25);
        let (a, b) = if primitive(left) && primitive(right) {
            (
                self.reflection_bind_primitive_type(right, left)?,
                self.reflection_bind_primitive_type(left, right)?,
            )
        } else {
            (
                self.type_assignable(right, left)?,
                self.type_assignable(left, right)?,
            )
        };
        Ok(if a == b {
            0
        } else if a {
            2
        } else {
            1
        })
    }

    fn reflection_binding_best_property(
        &mut self,
        candidates: Vec<PropertyCandidate>,
        returned: Option<&TypeHandle>,
        indexes: Option<&[TypeHandle]>,
        exact: bool,
    ) -> VmResult<Value> {
        let mut matching = Vec::new();
        for candidate in candidates {
            self.reflection_binding_work(candidate.parameters.len() + 1)?;
            if let Some(indexes) = indexes {
                if !self.reflection_constructor_accepts(&candidate.parameters, indexes, exact)? {
                    continue;
                }
            }
            if let Some(returned) = returned {
                if !self.reflection_constructor_accepts(
                    std::slice::from_ref(&candidate.property_type),
                    std::slice::from_ref(returned),
                    exact,
                )? {
                    continue;
                }
            }
            matching.push(candidate);
        }
        if matching.is_empty() {
            return Ok(Value::Null);
        }
        let mut best = 0;
        let mut ambiguous = false;
        for index in 1..matching.len() {
            let a = &matching[best];
            let b = &matching[index];
            let mut order = self.reflection_binding_specific_type(
                &a.property_type,
                &b.property_type,
                returned,
            )?;
            if order == 0 {
                if let Some(indexes) = indexes {
                    order = self.reflection_constructor_more_specific(
                        &a.parameters,
                        &b.parameters,
                        indexes,
                    )?;
                }
            }
            if order == 0 && a.definition.name == b.definition.name {
                let left = self.reflection_binding_type_depth(&a.owner)?;
                let right = self.reflection_binding_type_depth(&b.owner)?;
                order = if left > right {
                    1
                } else if left < right {
                    2
                } else {
                    0
                };
            }
            if order == 0 {
                ambiguous = true;
            } else if order == 2 {
                best = index;
                ambiguous = false;
            }
        }
        if ambiguous || exact && matching.len() > 1 {
            return Err(managed(
                "System.Reflection.AmbiguousMatchException",
                "ambiguous property binding",
            )
            .into());
        }
        Ok(matching.swap_remove(best).value)
    }

    fn reflection_get_property_binding(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        parameters: &[&str],
        returned: &str,
    ) -> VmResult<Option<Value>> {
        if !e.signature.has_this || returned != "System.Reflection.PropertyInfo" {
            return Err(unsupported(e));
        }
        let mut flags = 28u32;
        let mut binder = Value::Null;
        let mut return_value = Value::Null;
        let mut type_values = None;
        let mut modifiers = Value::Null;
        match parameters {
            ["System.String"] => {}
            ["System.String", "System.Reflection.BindingFlags"] => {
                flags = args[2].as_i32()? as u32;
            }
            ["System.String", "System.Type"] => {
                return_value = args[2].clone();
            }
            ["System.String", "System.Type[]"] => {
                type_values = Some(args[2].clone());
            }
            ["System.String", "System.Type", "System.Type[]"] => {
                return_value = args[2].clone();
                type_values = Some(args[3].clone());
            }
            ["System.String", "System.Type", "System.Type[]", "System.Reflection.ParameterModifier[]"] =>
            {
                return_value = args[2].clone();
                type_values = Some(args[3].clone());
                modifiers = args[4].clone();
            }
            ["System.String", "System.Reflection.BindingFlags", "System.Reflection.Binder", "System.Type", "System.Type[]", "System.Reflection.ParameterModifier[]"] =>
            {
                flags = args[2].as_i32()? as u32;
                binder = args[3].clone();
                return_value = args[4].clone();
                type_values = Some(args[5].clone());
                modifiers = args[6].clone();
            }
            _ => return Err(unsupported(e)),
        }
        if matches!(args[1], Value::Null) {
            return Err(self.reflection_binding_null("name"));
        }
        let index_values = type_values
            .as_ref()
            .map(|types| {
                if matches!(types, Value::Null) {
                    Err(self.reflection_binding_null("types"))
                } else {
                    self.array_elements(types).map_err(Trap::from)
                }
            })
            .transpose()?;
        let requested_return = if matches!(return_value, Value::Null) {
            None
        } else {
            Some(self.reflected_type(&return_value)?)
        };
        let name = String::from_utf16_lossy(&self.string_value(&args[1])?);
        let ty = self.reflected_type(&args[0])?;
        let mut candidates = Vec::new();
        for (owner, token) in self.ca_type_members(&ty, false, flags)? {
            self.reflection_binding_work(1)?;
            let property = self.gc_or_metadata_property(owner.assembly, token)?;
            let matches = if flags & 1 != 0 {
                if !name.is_ascii() || !property.name.is_ascii() {
                    return Err(
                        Error::Unsupported("non-ASCII IgnoreCase property lookup".into()).into(),
                    );
                }
                property.name.eq_ignore_ascii_case(&name)
            } else {
                property.name == name
            };
            if !matches
                || index_values
                    .as_ref()
                    .is_some_and(|types| types.len() != property.signature.params.len())
            {
                continue;
            }
            let value = self.reflection_member_object_context(
                "System.Reflection.PropertyInfo",
                &owner,
                token,
                &ty,
            )?;
            self.transient_roots.push(value.clone());
            candidates.push(self.reflection_binding_property(value)?);
        }
        if candidates.is_empty() {
            return Ok(Some(Value::Null));
        }
        if index_values.as_ref().is_none_or(Vec::is_empty) {
            if candidates.len() == 1 {
                let first = candidates.remove(0);
                return Ok(Some(
                    if requested_return
                        .as_ref()
                        .is_some_and(|ty| *ty != first.property_type)
                    {
                        Value::Null
                    } else {
                        first.value
                    },
                ));
            }
            if requested_return.is_none() {
                return Err(managed(
                    "System.Reflection.AmbiguousMatchException",
                    "ambiguous property binding",
                )
                .into());
            }
        }
        let exact = flags & EXACT_BINDING as u32 != 0;
        if !exact
            && !matches!(binder, Value::Null)
            && !self.reflection_is_sentinel(&binder, "System.DefaultBinder")?
        {
            let property_type = self.builtin_type("System.Reflection.PropertyInfo");
            let property_array =
                self.compound_type(property_type.clone(), CompoundTypeKind::Vector)?;
            let values = Value::Object(self.make_array(
                property_type.clone(),
                candidates.into_iter().map(|c| c.value).collect(),
            )?);
            self.transient_roots.push(values.clone());
            let type_type = self.builtin_type("System.Type");
            let type_array = self.compound_type(type_type.clone(), CompoundTypeKind::Vector)?;
            let modifier_type = self.builtin_type("System.Reflection.ParameterModifier");
            let modifier_array = self.compound_type(modifier_type, CompoundTypeKind::Vector)?;
            let flag_type = self.builtin_type("System.Reflection.BindingFlags");
            return self
                .reflection_private_callback(
                    binder,
                    "System.Reflection.Binder",
                    "SelectProperty",
                    vec![
                        flag_type,
                        property_array,
                        type_type,
                        type_array,
                        modifier_array,
                    ],
                    property_type,
                    &[
                        Value::I32(flags as i32),
                        values,
                        return_value,
                        type_values.unwrap_or(Value::Null),
                        modifiers,
                    ],
                )
                .map(Some);
        }
        if exact
            && index_values
                .as_ref()
                .is_some_and(|values| values.iter().any(|v| matches!(v, Value::Null)))
        {
            return Ok(Some(Value::Null));
        }
        let indexes = type_values
            .as_ref()
            .map(|types| self.reflection_binding_types(types, "indexes"))
            .transpose()?;
        self.reflection_binding_best_property(
            candidates,
            requested_return.as_ref(),
            indexes.as_deref(),
            exact,
        )
        .map(Some)
    }

    fn reflection_binding_best_method(
        &mut self,
        candidates: Vec<MethodCandidate>,
        requested: Option<&[TypeHandle]>,
    ) -> VmResult<Value> {
        let mut matching = Vec::new();
        for candidate in candidates {
            self.reflection_binding_work(candidate.parameters.len() + 1)?;
            if requested
                .map(|types| {
                    self.reflection_constructor_accepts(&candidate.parameters, types, false)
                })
                .transpose()?
                .unwrap_or(true)
            {
                matching.push(candidate);
            }
        }
        if matching.is_empty() {
            return Ok(Value::Null);
        }
        let mut best = 0;
        let mut ambiguous = false;
        for index in 1..matching.len() {
            let a = &matching[best];
            let b = &matching[index];
            let mut order = if let Some(types) = requested {
                self.reflection_constructor_more_specific(&a.parameters, &b.parameters, types)?
            } else {
                0
            };
            if order == 0 && a.parameters == b.parameters {
                let left = self.reflection_binding_depth(&a.method)?;
                let right = self.reflection_binding_depth(&b.method)?;
                order = if left > right {
                    1
                } else if left < right {
                    2
                } else {
                    0
                };
            }
            if order == 0 {
                ambiguous = true;
            } else if order == 2 {
                best = index;
                ambiguous = false;
            }
        }
        if ambiguous {
            return Err(managed(
                "System.Reflection.AmbiguousMatchException",
                "ambiguous method binding",
            )
            .into());
        }
        Ok(matching.swap_remove(best).value)
    }

    fn reflection_get_method_binding(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        parameters: &[&str],
        returned: &str,
    ) -> VmResult<Option<Value>> {
        if !e.signature.has_this || returned != "System.Reflection.MethodInfo" {
            return Err(unsupported(e));
        }
        let mut flags = 28u32;
        let mut binder = Value::Null;
        let mut types = None;
        let mut modifiers = Value::Null;
        let mut generic_count = None;
        let mut convention = 3i32;
        match parameters {
            ["System.String"] => {}
            ["System.String", "System.Reflection.BindingFlags"] => {
                flags = args[2].as_i32()? as u32;
            }
            ["System.String", "System.Type[]"] => {
                types = Some(args[2].clone());
            }
            ["System.String", "System.Type[]", "System.Reflection.ParameterModifier[]"] => {
                types = Some(args[2].clone());
                modifiers = args[3].clone();
            }
            ["System.String", "System.Reflection.BindingFlags", "System.Type[]"] => {
                flags = args[2].as_i32()? as u32;
                types = Some(args[3].clone());
            }
            ["System.String", "System.Reflection.BindingFlags", "System.Reflection.Binder", "System.Type[]", "System.Reflection.ParameterModifier[]"] =>
            {
                flags = args[2].as_i32()? as u32;
                binder = args[3].clone();
                types = Some(args[4].clone());
                modifiers = args[5].clone();
            }
            ["System.String", "System.Reflection.BindingFlags", "System.Reflection.Binder", "System.Reflection.CallingConventions", "System.Type[]", "System.Reflection.ParameterModifier[]"] =>
            {
                flags = args[2].as_i32()? as u32;
                binder = args[3].clone();
                convention = args[4].as_i32()?;
                types = Some(args[5].clone());
                modifiers = args[6].clone();
            }
            ["System.String", "System.Int32", "System.Type[]"] => {
                generic_count = Some(args[2].as_i32()?);
                types = Some(args[3].clone());
            }
            ["System.String", "System.Int32", "System.Type[]", "System.Reflection.ParameterModifier[]"] =>
            {
                generic_count = Some(args[2].as_i32()?);
                types = Some(args[3].clone());
                modifiers = args[4].clone();
            }
            ["System.String", "System.Int32", "System.Reflection.BindingFlags", "System.Reflection.Binder", "System.Type[]", "System.Reflection.ParameterModifier[]"] =>
            {
                generic_count = Some(args[2].as_i32()?);
                flags = args[3].as_i32()? as u32;
                binder = args[4].clone();
                types = Some(args[5].clone());
                modifiers = args[6].clone();
            }
            ["System.String", "System.Int32", "System.Reflection.BindingFlags", "System.Reflection.Binder", "System.Reflection.CallingConventions", "System.Type[]", "System.Reflection.ParameterModifier[]"] =>
            {
                generic_count = Some(args[2].as_i32()?);
                flags = args[3].as_i32()? as u32;
                binder = args[4].clone();
                convention = args[5].as_i32()?;
                types = Some(args[6].clone());
                modifiers = args[7].clone();
            }
            _ => return Err(unsupported(e)),
        }
        if matches!(args[1], Value::Null) {
            return Err(self.reflection_binding_null("name"));
        }
        if generic_count.is_some_and(|count| count < 0) {
            return Err(self.reflection_instantiation_error(
                "System.ArgumentOutOfRangeException",
                "generic parameter count must be nonnegative",
                Some("genericParameterCount"),
            ));
        }
        let requested = types
            .as_ref()
            .map(|value| self.reflection_binding_types(value, "types"))
            .transpose()?;
        let name = String::from_utf16_lossy(&self.string_value(&args[1])?);
        let owner = self.reflected_type(&args[0])?;
        let methods = self.reflect_methods(&owner, ReflectionFlags(flags & 0x7f), Some(&name))?;
        let mut candidates = Vec::new();
        for method in methods {
            self.reflection_binding_work(1)?;
            let definition = self.reflection_method_definition(&method)?;
            if generic_count.is_some_and(|count| count as u32 != definition.signature.generic_arity)
            {
                continue;
            }
            // RuntimeType's exact fixed convention predicate is deliberately
            // used here: Any/Standard/VarArgs do not form an exclusive mask.
            if convention & 3 == 0
                && (convention & 2 != 0 && definition.signature.calling_convention != 5
                    || convention & 1 != 0 && definition.signature.calling_convention == 5)
            {
                continue;
            }
            let value =
                Value::Object(self.reflection_object(RuntimeToken::Method(method.clone().into()))?);
            self.transient_roots.push(value.clone());
            let candidate = self.reflection_binding_method(value)?;
            if let Some(types) = &requested {
                if !self.reflection_constructor_candidate(
                    method.assembly,
                    &definition,
                    &candidate.parameters,
                    types,
                    flags,
                )? {
                    continue;
                }
            }
            candidates.push(candidate);
        }
        if candidates.is_empty() {
            return Ok(Some(Value::Null));
        }
        if requested.as_ref().is_none_or(Vec::is_empty) && candidates.len() == 1 {
            return Ok(Some(candidates.remove(0).value));
        }
        if requested.is_none() {
            return self
                .reflection_binding_best_method(candidates, None)
                .map(Some);
        }
        if !matches!(binder, Value::Null)
            && !self.reflection_is_sentinel(&binder, "System.DefaultBinder")?
        {
            let method_type = self.builtin_type("System.Reflection.MethodBase");
            let method_array = self.compound_type(method_type.clone(), CompoundTypeKind::Vector)?;
            let candidate_array = Value::Object(self.make_array(
                method_type.clone(),
                candidates.into_iter().map(|c| c.value).collect(),
            )?);
            self.transient_roots.push(candidate_array.clone());
            let flag_type = self.builtin_type("System.Reflection.BindingFlags");
            let type_type = self.builtin_type("System.Type");
            let types_type = self.compound_type(type_type, CompoundTypeKind::Vector)?;
            let modifier_type = self.builtin_type("System.Reflection.ParameterModifier");
            let modifiers_type = self.compound_type(modifier_type, CompoundTypeKind::Vector)?;
            let result = self.reflection_private_callback(
                binder,
                "System.Reflection.Binder",
                "SelectMethod",
                vec![flag_type, method_array, types_type, modifiers_type],
                method_type,
                &[
                    Value::I32(flags as i32),
                    candidate_array,
                    types.unwrap(),
                    modifiers,
                ],
            )?;
            if matches!(result, Value::Null) {
                return Ok(Some(result));
            }
            let method = self.reflection_member_method(&result)?;
            let definition = self.reflection_method_definition(&method)?;
            return Ok(Some(if definition.name.starts_with('.') {
                Value::Null
            } else {
                result
            }));
        }
        self.reflection_binding_best_method(candidates, requested.as_deref())
            .map(Some)
    }

    pub(super) fn reflection_binding_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin() {
            return None;
        }
        let owner = self.base_type_name(&e.owner).ok()?;
        let get_method = matches!(
            owner.as_str(),
            "System.Type" | "System.RuntimeType" | "System.Reflection.TypeInfo"
        ) && e.name == "GetMethod";
        let get_property = matches!(
            owner.as_str(),
            "System.Type" | "System.RuntimeType" | "System.Reflection.TypeInfo"
        ) && e.name == "GetProperty";
        let select_method = owner == "System.Reflection.Binder" && e.name == "SelectMethod";
        let select_property = owner == "System.Reflection.Binder" && e.name == "SelectProperty";
        if !get_method && !get_property && !select_method && !select_property {
            return None;
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(args);
        let result = (|| {
            let (parameters, returned) = self.reflection_shape(e, args, 0)?;
            let parameters = parameters.iter().map(String::as_str).collect::<Vec<_>>();
            if get_method {
                return self.reflection_get_method_binding(e, args, &parameters, &returned);
            }
            if get_property {
                return self.reflection_get_property_binding(e, args, &parameters, &returned);
            }
            if select_property {
                if !e.signature.has_this
                    || parameters
                        != [
                            "System.Reflection.BindingFlags",
                            "System.Reflection.PropertyInfo[]",
                            "System.Type",
                            "System.Type[]",
                            "System.Reflection.ParameterModifier[]",
                        ]
                    || returned != "System.Reflection.PropertyInfo"
                    || !self.reflection_is_sentinel(&args[0], "System.DefaultBinder")?
                {
                    return Err(unsupported(e));
                }
                let indexes = if matches!(args[4], Value::Null) {
                    None
                } else {
                    Some(self.reflection_binding_types(&args[4], "indexes")?)
                };
                if matches!(args[2], Value::Null) || self.array_elements(&args[2])?.is_empty() {
                    return Err(self.reflection_instantiation_error(
                        "System.ArgumentException",
                        "empty property candidates",
                        Some("match"),
                    ));
                }
                let returned = if matches!(args[3], Value::Null) {
                    None
                } else {
                    Some(self.reflected_type(&args[3])?)
                };
                let mut candidates = Vec::new();
                for value in self.array_elements(&args[2])? {
                    candidates.push(self.reflection_binding_property(value)?);
                }
                return self
                    .reflection_binding_best_property(
                        candidates,
                        returned.as_ref(),
                        indexes.as_deref(),
                        false,
                    )
                    .map(Some);
            }
            if !e.signature.has_this
                || parameters
                    != [
                        "System.Reflection.BindingFlags",
                        "System.Reflection.MethodBase[]",
                        "System.Type[]",
                        "System.Reflection.ParameterModifier[]",
                    ]
                || returned != "System.Reflection.MethodBase"
                || !self.reflection_is_sentinel(&args[0], "System.DefaultBinder")?
            {
                return Err(unsupported(e));
            }
            // SelectMethod validates the requested types before match[].
            if matches!(args[3], Value::Null)
                || self
                    .array_elements(&args[3])?
                    .iter()
                    .any(|value| matches!(value, Value::Null))
            {
                return Err(managed(
                    "System.NullReferenceException",
                    "SelectMethod requires non-null requested types",
                )
                .into());
            }
            let types = self.reflection_binding_types(&args[3], "types")?;
            if matches!(args[2], Value::Null) || self.array_elements(&args[2])?.is_empty() {
                return Err(self.reflection_instantiation_error(
                    "System.ArgumentException",
                    "empty method candidates",
                    Some("match"),
                ));
            }
            let mut candidates = Vec::new();
            for value in self.array_elements(&args[2])? {
                candidates.push(self.reflection_binding_method(value)?);
            }
            self.reflection_binding_best_method(candidates, Some(&types))
                .map(Some)
        })();
        self.transient_roots.truncate(mark);
        Some(result)
    }
}
