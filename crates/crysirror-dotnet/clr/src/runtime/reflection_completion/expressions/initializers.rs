//! Executable object/collection initializers with preserved member identities.
use super::*;
use super::evaluate::EvalResult;

const BINDING: &str = "System.Linq.Expressions.MemberBinding";
const ELEMENT: &str = "System.Linq.Expressions.ElementInit";
const ITEMS: u32 = 0xf625_0020;
const READONLY_ITEMS: u32 = 0xf625_0021;

#[derive(Clone)]
struct Member {
    value: Value,
    owner: TypeHandle,
    ty: TypeHandle,
    field: Option<FieldHandle>,
    property: Option<PropertyDef>,
    is_static: bool,
}

impl Runtime {
    fn expr_init_member(&mut self, value: &Value, accessor: bool) -> VmResult<Member> {
        let parameter = if accessor { "propertyAccessor" } else { "member" };
        if matches!(value, Value::Null) { return Err(self.expr_null(parameter)); }
        let mut value = value.clone();
        if accessor {
            let method = self.reflection_member_method(&value)?;
            let definition = self.reflection_method_definition(&method)?;
            let owner = self.reflection_method_owner(&method, &definition);
            if owner.is_builtin() {
                return Err(self.expr_error("System.ArgumentException", "accessor has no property", Some(parameter)));
            }
            let token = self.assembly(owner.assembly)?.properties.iter()
                .find(|property| property.owner == owner.token
                    && (property.getter == Some(method.token) || property.setter == Some(method.token)))
                .map(|property| property.token);
            let token = token.ok_or_else(|| self.expr_error("System.ArgumentException", "method is not a property accessor", Some(parameter)))?;
            value = self.ca_member_object("System.Reflection.PropertyInfo", &owner, token)?;
            self.transient_roots.push(value.clone());
        }
        let field_type = self.builtin_type("System.Reflection.FieldInfo");
        if self.assignable(&value, &field_type)? {
            let RuntimeToken::Field(field) = self.reflected_token(&value)? else { return Err(invalid("initializer field identity").into()); };
            let definition = self.assembly(field.assembly)?.field(field.token)?.clone();
            let ty = self.resolve_sig(field.assembly, &definition.ty, &field.owner.generic_args, &[])?;
            return Ok(Member { value, owner: field.owner.clone(), ty, field: Some(std::sync::Arc::unwrap_or_clone(field)), property: None, is_static: definition.flags & 0x10 != 0 });
        }
        let property_type = self.builtin_type("System.Reflection.PropertyInfo");
        if self.assignable(&value, &property_type)? {
            let (owner, property) = self.reflection_property_descriptor(&value)?;
            let ty = self.resolve_sig(owner.assembly, &property.signature.return_type, &owner.generic_args, &[])?;
            let token = property.getter.or(property.setter).ok_or_else(|| self.expr_error("System.ArgumentException", "property has no accessor", Some("member")))?;
            let is_static = !self.assembly(owner.assembly)?.method(token)?.signature.has_this;
            return Ok(Member { value, owner, ty, field: None, property: Some(property), is_static });
        }
        Err(self.expr_error("System.ArgumentException", "member must be a field or property", Some("member")))
    }

    fn expr_init_validate_bindings(&mut self, owner: &TypeHandle, bindings: &[Value]) -> VmResult<()> {
        for (index, binding) in bindings.iter().enumerate() {
            if matches!(binding, Value::Null) { return Err(self.expr_null("bindings")); }
            let actual = self.value_type(binding)?;
            let name = self.base_type_name(&actual)?;
            if !matches!(name.as_str(), "System.Linq.Expressions.MemberAssignment" | "System.Linq.Expressions.MemberMemberBinding" | "System.Linq.Expressions.MemberListBinding") {
                return Err(self.expr_error("System.ArgumentException", "unknown member binding implementation", Some(&format!("bindings[{index}]"))));
            }
            let member = self.expr_init_member(&self.expr_get(binding, K_MEMBER)?, false)?;
            if !self.type_assignable(owner, &member.owner)? {
                return Err(self.expr_error("System.ArgumentException", "binding belongs to another type", Some(&format!("bindings[{index}]"))));
            }
        }
        Ok(())
    }

    fn expr_init_validate_elements(&mut self, owner: &TypeHandle, elements: &[Value], parameter: &str) -> VmResult<()> {
        let enumerable = self.builtin_type("System.Collections.IEnumerable");
        if !self.type_assignable(owner, &enumerable)? {
            return Err(self.expr_error("System.ArgumentException", "collection must implement IEnumerable", Some(parameter)));
        }
        let element_type = self.builtin_type(ELEMENT);
        for (index, element) in elements.iter().enumerate() {
            if matches!(element, Value::Null) { return Err(self.expr_null(&format!("initializers[{index}]"))); }
            if !self.assignable(element, &element_type)? { return Err(invalid("ElementInit storage").into()); }
            let (_, declaring, _, _, _) = self.expr_method_shape(&self.expr_get(element, K_MEMBER)?, "addMethod", false)?;
            if !self.type_assignable(owner, &declaring)? {
                return Err(self.expr_error("System.ArgumentException", "Add method does not belong to collection type", None));
            }
        }
        Ok(())
    }

    fn expr_element_init(&mut self, method: Value, arguments: Vec<Value>) -> VmResult<Value> {
        let (handle, _, parameters, _, instance) = self.expr_method_shape(&method, "addMethod", false)?;
        let definition = self.reflection_method_definition(&handle)?;
        if !instance || !definition.name.eq_ignore_ascii_case("Add") || parameters.is_empty()
            || parameters.iter().any(|ty| matches!(self.compound_elements.get(ty), Some((_, CompoundTypeKind::ByRef)))) {
            return Err(self.expr_error("System.ArgumentException", "invalid collection Add method", Some("addMethod")));
        }
        if arguments.len() != parameters.len() {
            return Err(self.expr_error("System.ArgumentException", "Add argument count mismatch", Some("method")));
        }
        self.expr_check_arguments(&arguments, &parameters, "arguments")?;
        let children = self.expr_array(EXPR, arguments)?;
        self.transient_roots.push(children.clone());
        self.expr_allocate(ELEMENT, &[], vec![(K_MEMBER, method), (K_CHILDREN, children)]).map_err(Into::into)
    }

    fn expr_binding_init(&mut self, member: Member, kind: i32, values: Vec<Value>) -> VmResult<Value> {
        if kind == 0 {
            if member.property.as_ref().is_some_and(|property| property.setter.is_none()) {
                return Err(self.expr_error("System.ArgumentException", "property has no setter", Some("member")));
            }
            let actual = self.expr_type(&values[0], "expression")?;
            if !self.expr_reference_assignable(&member.ty, &actual)? {
                return Err(self.expr_error("System.ArgumentException", "binding type mismatch", None));
            }
        } else {
            if member.property.as_ref().is_some_and(|property| property.getter.is_none()) {
                return Err(self.expr_error("System.ArgumentException", "property has no getter", Some("member")));
            }
            if kind == 1 { self.expr_init_validate_bindings(&member.ty, &values)?; }
            else { self.expr_init_validate_elements(&member.ty, &values, "member")?; }
        }
        let array = self.expr_array(if kind == 0 { EXPR } else if kind == 1 { BINDING } else { ELEMENT }, values)?;
        self.transient_roots.push(array.clone());
        self.expr_allocate(match kind {
            0 => "System.Linq.Expressions.MemberAssignment", 1 => "System.Linq.Expressions.MemberMemberBinding",
            _ => "System.Linq.Expressions.MemberListBinding",
        }, &[], vec![(K_MEMBER, member.value), (K_FLAGS, Value::I32(kind)), (ITEMS, array)]).map_err(Into::into)
    }

    fn expr_init_node(&mut self, new: Value, values: Vec<Value>, list: bool, validate_list: bool) -> VmResult<Value> {
        let ty = self.expr_type(&new, "newExpression")?;
        if self.expr_kind(&new)? != NEW { return Err(invalid("initializer requires NewExpression").into()); }
        if list {
            if validate_list { self.expr_init_validate_elements(&ty, &values, "newExpression")?; }
        } else { self.expr_init_validate_bindings(&ty, &values)?; }
        let array = self.expr_array(if list { ELEMENT } else { BINDING }, values)?;
        self.transient_roots.push(array.clone());
        self.expr_node(if list { "System.Linq.Expressions.ListInitExpression" } else { "System.Linq.Expressions.MemberInitExpression" },
            &[], if list { LIST_INIT } else { MEMBER_INIT }, ty, vec![new], vec![(ITEMS, array)]).map_err(Into::into)
    }

    pub(super) fn expr_initializer_factory(&mut self, e: &ExternalMethod, args: &[Value], parameters: &[&str], returned: &TypeHandle) -> Option<VmResult<Value>> {
        let name = e.name.as_str();
        if !matches!(name, "Bind" | "MemberBind" | "ListBind" | "ElementInit" | "MemberInit" | "ListInit") { return None; }
        Some((|| {
            if !e.method_args.is_empty() { return Err(expression_unsupported(e)); }
            let result = self.base_type_name(returned)?;
            if name == "ElementInit" {
                if parameters.len() != 2 || parameters[0] != "System.Reflection.MethodInfo"
                    || !matches!(parameters[1], "System.Linq.Expressions.Expression[]" | "System.Collections.Generic.IEnumerable`1[System.Linq.Expressions.Expression]")
                    || result != ELEMENT { return Err(expression_unsupported(e)); }
                if matches!(args[0], Value::Null) { return Err(self.expr_null("addMethod")); }
                let values = self.expr_values(&args[1], EXPR, false, "arguments")?;
                return self.expr_element_init(args[0].clone(), values);
            }
            if matches!(name, "Bind" | "MemberBind" | "ListBind") {
                let kind = if name == "Bind" { 0 } else if name == "MemberBind" { 1 } else { 2 };
                let expected = match kind { 0 => "System.Linq.Expressions.MemberAssignment", 1 => "System.Linq.Expressions.MemberMemberBinding", _ => "System.Linq.Expressions.MemberListBinding" };
                if parameters.len() != 2 || !matches!(parameters[0], "System.Reflection.MemberInfo" | "System.Reflection.MethodInfo") || result != expected { return Err(expression_unsupported(e)); }
                let valid = match kind {
                    0 => parameters[1] == EXPR,
                    1 => matches!(parameters[1], "System.Linq.Expressions.MemberBinding[]" | "System.Collections.Generic.IEnumerable`1[System.Linq.Expressions.MemberBinding]"),
                    _ => matches!(parameters[1], "System.Linq.Expressions.ElementInit[]" | "System.Collections.Generic.IEnumerable`1[System.Linq.Expressions.ElementInit]"),
                };
                if !valid { return Err(expression_unsupported(e)); }
                let member = self.expr_init_member(&args[0], parameters[0] == "System.Reflection.MethodInfo")?;
                let values = if kind == 0 { vec![args[1].clone()] } else {
                    self.expr_values(&args[1], if kind == 1 { BINDING } else { ELEMENT }, false, if kind == 1 { "bindings" } else { "initializers" })?
                };
                return self.expr_binding_init(member, kind, values);
            }
            if parameters.first() != Some(&"System.Linq.Expressions.NewExpression") { return Err(expression_unsupported(e)); }
            if matches!(args[0], Value::Null) { return Err(self.expr_null("newExpression")); }
            if name == "MemberInit" {
                if parameters.len() != 2 || !matches!(parameters[1], "System.Linq.Expressions.MemberBinding[]" | "System.Collections.Generic.IEnumerable`1[System.Linq.Expressions.MemberBinding]") || result != "System.Linq.Expressions.MemberInitExpression" { return Err(expression_unsupported(e)); }
                let values = self.expr_values(&args[1], BINDING, false, "bindings")?;
                return self.expr_init_node(args[0].clone(), values, false, false);
            }
            if result != "System.Linq.Expressions.ListInitExpression" { return Err(expression_unsupported(e)); }
            if parameters.len() == 2 && matches!(parameters[1], "System.Linq.Expressions.ElementInit[]" | "System.Collections.Generic.IEnumerable`1[System.Linq.Expressions.ElementInit]") {
                let values = self.expr_values(&args[1], ELEMENT, false, "initializers")?;
                return self.expr_init_node(args[0].clone(), values, true, true);
            }
            let offset = usize::from(parameters.get(1) == Some(&"System.Reflection.MethodInfo"));
            if parameters.len() != 2 + offset || !matches!(parameters[1 + offset], "System.Linq.Expressions.Expression[]" | "System.Collections.Generic.IEnumerable`1[System.Linq.Expressions.Expression]") { return Err(expression_unsupported(e)); }
            let expressions = self.expr_values(&args[1 + offset], EXPR, false, "initializers")?;
            let explicit = offset == 1 && !matches!(args[1], Value::Null);
            if expressions.is_empty() && !explicit { return self.expr_init_node(args[0].clone(), Vec::new(), true, false); }
            let method = if explicit { args[1].clone() } else {
                let owner = self.expr_type(&args[0], "newExpression")?;
                let actual = self.expr_type(&expressions[0], "arguments[0]")?;
                let methods = self.reflect_methods(&owner, super::super::super::builtins::ReflectionFlags(4 | 16 | 32), Some("Add"))?;
                let mut matches = Vec::new();
                for method in methods {
                    let value = Value::Object(self.reflection_object(RuntimeToken::Method(method.into()))?);
                    let (_, _, parameters, _, instance) = self.expr_method_shape(&value, "addMethod", false)?;
                    if instance && parameters.len() == 1 && self.expr_reference_assignable(&parameters[0], &actual)? { matches.push(value); }
                }
                if matches.len() != 1 { return Err(self.expr_error("System.InvalidOperationException", "no unique matching Add method", None)); }
                matches.pop().unwrap()
            };
            let mut elements = Vec::new();
            for expression in expressions {
                let element = self.expr_element_init(method.clone(), vec![expression])?;
                self.transient_roots.push(element.clone()); elements.push(element);
            }
            self.expr_init_node(args[0].clone(), elements, true, true)
        })())
    }

    pub(super) fn expr_initializer_member(&mut self, e: &ExternalMethod, args: &[Value], parameters: &[&str], returned: &TypeHandle) -> Option<VmResult<Option<Value>>> {
        let owner = self.base_type_name(&e.owner).ok()?;
        let binding = matches!(owner.as_str(), "System.Linq.Expressions.MemberBinding" | "System.Linq.Expressions.MemberAssignment" | "System.Linq.Expressions.MemberMemberBinding" | "System.Linq.Expressions.MemberListBinding");
        let element = owner == ELEMENT;
        let initializer = self.expr_kind(&args[0]).is_ok_and(|kind| matches!(kind, MEMBER_INIT | LIST_INIT));
        if !(binding || element || initializer && matches!(e.name.as_str(), "get_CanReduce" | "get_NewExpression" | "get_Bindings" | "get_Initializers" | "Reduce" | "ReduceAndCheck" | "ReduceExtensions" | "Update")) { return None; }
        Some((|| {
            let result = self.base_type_name(returned)?;
            let name = e.name.as_str();
            if name == "Update" {
                if binding {
                    let kind = self.expr_get(&args[0], K_FLAGS)?.as_i32()?;
                    let (declaring, parameter) = match kind {
                        0 => ("System.Linq.Expressions.MemberAssignment", EXPR),
                        1 => ("System.Linq.Expressions.MemberMemberBinding", "System.Collections.Generic.IEnumerable`1[System.Linq.Expressions.MemberBinding]"),
                        2 => ("System.Linq.Expressions.MemberListBinding", "System.Collections.Generic.IEnumerable`1[System.Linq.Expressions.ElementInit]"),
                        _ => return Err(invalid("initializer binding kind").into()),
                    };
                    if owner != declaring || result != declaring || parameters != [parameter] { return Err(expression_unsupported(e)); }
                    let values = if kind == 0 { vec![args[1].clone()] } else { self.expr_values(&args[1], if kind == 1 { BINDING } else { ELEMENT }, false, if kind == 1 { "bindings" } else { "initializers" })? };
                    if values == self.array_elements(&self.expr_get(&args[0], ITEMS)?)? { return Ok(Some(args[0].clone())); }
                    let member = self.expr_init_member(&self.expr_get(&args[0], K_MEMBER)?, false)?;
                    return self.expr_binding_init(member, kind, values).map(Some);
                }
                if element {
                    if result != ELEMENT || parameters != ["System.Collections.Generic.IEnumerable`1[System.Linq.Expressions.Expression]"] { return Err(expression_unsupported(e)); }
                    let values = self.expr_values(&args[1], EXPR, false, "arguments")?;
                    if values == self.array_elements(&self.expr_get(&args[0], K_CHILDREN)?)? { return Ok(Some(args[0].clone())); }
                    return self.expr_element_init(self.expr_get(&args[0], K_MEMBER)?, values).map(Some);
                }
                let list = self.expr_kind(&args[0])? == LIST_INIT;
                let declaring = if list { "System.Linq.Expressions.ListInitExpression" } else { "System.Linq.Expressions.MemberInitExpression" };
                let element = if list { "System.Collections.Generic.IEnumerable`1[System.Linq.Expressions.ElementInit]" } else { "System.Collections.Generic.IEnumerable`1[System.Linq.Expressions.MemberBinding]" };
                if owner != declaring || result != declaring || parameters != ["System.Linq.Expressions.NewExpression", element] { return Err(expression_unsupported(e)); }
                let values = self.expr_values(&args[2], if list { ELEMENT } else { BINDING }, false, if list { "initializers" } else { "bindings" })?;
                if self.array_elements(&self.expr_get(&args[0], K_CHILDREN)?)?[0] == args[1] && values == self.array_elements(&self.expr_get(&args[0], ITEMS)?)? { return Ok(Some(args[0].clone())); }
                return self.expr_init_node(args[1].clone(), values, list, list).map(Some);
            }
            if !parameters.is_empty() { return Err(expression_unsupported(e)); }
            let kind = if binding { Some(self.expr_get(&args[0], K_FLAGS)?.as_i32()?) } else { None };
            let readonly_element = if result == "System.Collections.ObjectModel.ReadOnlyCollection`1" && returned.generic_args.len() == 1 {
                Some(self.base_type_name(&returned.generic_args[0])?)
            } else { None };
            match name {
                "get_CanReduce" if initializer && result == "System.Boolean" => Ok(Some(Value::I32(1))),
                "get_NewExpression" if initializer && result == "System.Linq.Expressions.NewExpression" => Ok(Some(self.array_elements(&self.expr_get(&args[0], K_CHILDREN)?)?[0].clone())),
                "get_Member" if binding && result == "System.Reflection.MemberInfo" => Ok(Some(self.expr_get(&args[0], K_MEMBER)?)),
                "get_BindingType" if binding && result == "System.Linq.Expressions.MemberBindingType" => Ok(Some(self.expr_get(&args[0], K_FLAGS)?)),
                "get_Expression" if kind == Some(0) && result == EXPR => Ok(Some(self.array_elements(&self.expr_get(&args[0], ITEMS)?)?[0].clone())),
                "get_AddMethod" if element && result == "System.Reflection.MethodInfo" => Ok(Some(self.expr_get(&args[0], K_MEMBER)?)),
                "get_Arguments" if element && readonly_element.as_deref() == Some(EXPR) => self.expr_readonly(&args[0], K_CHILDREN, K_READONLY_CHILDREN, EXPR).map(Some).map_err(Into::into),
                "get_Bindings" if readonly_element.as_deref() == Some(BINDING) && (kind == Some(1) || self.expr_kind(&args[0]).ok() == Some(MEMBER_INIT)) => self.expr_readonly(&args[0], ITEMS, READONLY_ITEMS, BINDING).map(Some).map_err(Into::into),
                "get_Initializers" if readonly_element.as_deref() == Some(ELEMENT) && (kind == Some(2) || self.expr_kind(&args[0]).ok() == Some(LIST_INIT)) => self.expr_readonly(&args[0], ITEMS, READONLY_ITEMS, ELEMENT).map(Some).map_err(Into::into),
                "Reduce" | "ReduceAndCheck" | "ReduceExtensions" if initializer && result == EXPR => self.expr_reduce_initializer(&args[0]).map(Some),
                _ => Err(expression_unsupported(e)),
            }
        })())
    }

    pub(super) fn expr_initializer_expressions(&mut self, node: &Value) -> VmResult<Vec<Value>> {
        let mut result = self.array_elements(&self.expr_get(node, K_CHILDREN)?)?;
        let mut pending = self.array_elements(&self.expr_get(node, ITEMS)?)?;
        while let Some(item) = pending.pop() {
            self.expr_work(1)?;
            if let Ok(children) = self.expr_get(&item, K_CHILDREN) { result.extend(self.array_elements(&children)?); }
            else if self.expr_get(&item, K_FLAGS)?.as_i32()? == 0 { result.extend(self.array_elements(&self.expr_get(&item, ITEMS)?)?); }
            else { pending.extend(self.array_elements(&self.expr_get(&item, ITEMS)?)?); }
        }
        Ok(result)
    }

    pub(super) fn expr_validate_initializer(&mut self, node: &Value, depth: usize) -> VmResult<()> {
        self.expr_depth(depth)?;
        if self.expr_kind(node)? == LIST_INIT { return Ok(()); }
        let mut pending = self.array_elements(&self.expr_get(node, ITEMS)?)?;
        while let Some(binding) = pending.pop() {
            self.expr_work(1)?;
            let kind = self.expr_get(&binding, K_FLAGS)?.as_i32()?;
            if kind == 1 {
                let member = self.expr_init_member(&self.expr_get(&binding, K_MEMBER)?, false)?;
                if member.property.is_some() && self.is_value_type(&member.ty)? { return Err(self.expr_error("System.InvalidOperationException", "cannot initialize value-type property members", None)); }
                pending.extend(self.array_elements(&self.expr_get(&binding, ITEMS)?)?);
            }
        }
        Ok(())
    }

    fn expr_init_address(&mut self, receiver: &Value, member: &Member) -> VmResult<ManagedByRef> {
        let field = member.field.clone().ok_or_else(|| invalid("initializer field required"))?;
        if member.is_static { return self.static_field_address(&field).map_err(Into::into); }
        match receiver {
            Value::Object(object) => Ok(ManagedByRef::Field { object: *object, field: field.into() }),
            Value::ByRef(parent) => Ok(ManagedByRef::StructField { parent: Box::new(parent.clone()), field: field.into() }),
            Value::Null => Err(managed("System.NullReferenceException", "null initializer member").into()),
            _ => Err(invalid("initializer receiver").into()),
        }
    }

    fn expr_init_accessor(&mut self, receiver: &Value, member: &Member, setter: bool, values: Vec<Value>) -> VmResult<Option<Value>> {
        let property = member.property.as_ref().ok_or_else(|| invalid("initializer property required"))?;
        let token = if setter { property.setter } else { property.getter }.ok_or_else(|| invalid("initializer property accessor missing"))?;
        let method = MethodHandle { assembly: member.owner.assembly, token, type_args: (member.owner.generic_args.clone()).into(), method_args: (Vec::new()).into() };
        self.expr_execute_method(&method, if member.is_static { Value::Null } else { receiver.clone() }, values)
    }

    fn expr_init_elements(&mut self, receiver: &Value, elements: &[Value], environment: &Value, depth: usize) -> EvalResult<()> {
        self.expr_depth(depth)?;
        for element in elements {
            self.expr_work(1)?;
            let method = self.reflection_member_method(&self.expr_get(element, K_MEMBER)?)?;
            let (_, _, parameters, _, _) = self.expr_method_shape(&self.expr_get(element, K_MEMBER)?, "addMethod", false)?;
            let arguments = self.array_elements(&self.expr_get(element, K_CHILDREN)?)?;
            let values = self.expr_eval_arguments(&arguments, &parameters, environment, depth + 1)?;
            self.expr_execute_method(&method, receiver.clone(), values)?;
        }
        Ok(())
    }

    fn expr_init_bindings(&mut self, receiver: &Value, bindings: &[Value], environment: &Value, depth: usize) -> EvalResult<()> {
        self.expr_depth(depth)?;
        for binding in bindings {
            self.expr_work(1)?;
            let member = self.expr_init_member(&self.expr_get(binding, K_MEMBER)?, false)?;
            let kind = self.expr_get(binding, K_FLAGS)?.as_i32()?;
            let values = self.array_elements(&self.expr_get(binding, ITEMS)?)?;
            if kind == 0 {
                let value = self.expr_eval(&values[0], environment, depth + 1)?;
                self.transient_roots.push(value.clone());
                if member.field.is_some() { let address = self.expr_init_address(receiver, &member)?; self.write_byref(&address, value)?; }
                else { self.expr_init_accessor(receiver, &member, true, vec![value])?; }
            } else {
                let nested = if member.field.is_some() && self.is_value_type(&member.ty)? && !self.expr_interpret_mode(environment)? {
                    Value::ByRef(self.expr_init_address(receiver, &member)?)
                } else {
                    let value = if member.field.is_some() { let address = self.expr_init_address(receiver, &member)?; self.read_byref(&address)? }
                    else { self.expr_init_accessor(receiver, &member, false, Vec::new())?.ok_or_else(|| invalid("void initializer getter"))? };
                    if self.is_value_type(&member.ty)? { let array = self.make_array(member.ty.clone(), vec![value])?; Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 }) } else { value }
                };
                self.transient_roots.push(nested.clone());
                if kind == 1 { self.expr_init_bindings(&nested, &values, environment, depth + 1)?; }
                else { self.expr_init_elements(&nested, &values, environment, depth + 1)?; }
            }
        }
        Ok(())
    }

    pub(super) fn expr_eval_initializer(&mut self, node: &Value, environment: &Value, depth: usize) -> EvalResult<Value> {
        let constructor = self.array_elements(&self.expr_get(node, K_CHILDREN)?)?[0].clone();
        let value = self.expr_eval(&constructor, environment, depth + 1)?;
        self.transient_roots.push(value.clone());
        let ty = self.expr_type(node, "initializer")?;
        let receiver = if self.is_value_type(&ty)? { let array = self.make_array(ty, vec![value])?; Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 }) } else { value };
        self.transient_roots.push(receiver.clone());
        let values = self.array_elements(&self.expr_get(node, ITEMS)?)?;
        if self.expr_kind(node)? == LIST_INIT { self.expr_init_elements(&receiver, &values, environment, depth + 1)?; }
        else { self.expr_init_bindings(&receiver, &values, environment, depth + 1)?; }
        self.deref(&receiver).map_err(Into::into)
    }

    fn expr_init_reduce_part(&mut self, object: Value, values: Vec<Value>, list: bool, keep: bool, depth: usize) -> VmResult<Value> {
        self.expr_depth(depth)?;
        let ty = self.expr_type(&object, "expression")?;
        let type_object = Value::Object(self.reflection_object(RuntimeToken::Type(ty.clone().into()))?);
        self.transient_roots.push(type_object.clone());
        let variable = self.expr_parameter(&type_object, Value::Null, true)?;
        self.transient_roots.push(variable.clone());
        let first = self.expr_binary(ASSIGN, variable.clone(), object, false, Value::Null)?;
        self.transient_roots.push(first.clone());
        let mut children = vec![first];
        for item in values {
            let expression = if list {
                self.expr_call_node(variable.clone(), self.expr_get(&item, K_MEMBER)?, self.array_elements(&self.expr_get(&item, K_CHILDREN)?)?)?
            } else {
                let member = self.expr_init_member(&self.expr_get(&item, K_MEMBER)?, false)?;
                if member.is_static { return Err(self.expr_error("System.ArgumentException", "static initializer reduction has an instance expression", Some("expression"))); }
                let access = self.expr_member_node(variable.clone(), member.value, member.property.is_some())?;
                self.transient_roots.push(access.clone());
                let kind = self.expr_get(&item, K_FLAGS)?.as_i32()?;
                let values = self.array_elements(&self.expr_get(&item, ITEMS)?)?;
                if kind == 0 { self.expr_binary(ASSIGN, access, values[0].clone(), false, Value::Null)? }
                else { self.expr_init_reduce_part(access, values, kind == 2, false, depth + 1)? }
            };
            self.transient_roots.push(expression.clone()); children.push(expression);
        }
        let last = if keep { variable.clone() } else { self.expr_node("System.Linq.Expressions.DefaultExpression", &[], DEFAULT, TypeHandle::builtin(1), Vec::new(), Vec::new())? };
        self.transient_roots.push(last.clone());children.push(last);
        let parameters = self.expr_array(PARAM, vec![variable])?;
        self.transient_roots.push(parameters.clone());
        self.expr_node("System.Linq.Expressions.ScopeN", &[], BLOCK, if keep { ty } else { TypeHandle::builtin(1) }, children, vec![(K_PARAMETERS, parameters)]).map_err(Into::into)
    }

    pub(super) fn expr_reduce_initializer(&mut self, node: &Value) -> VmResult<Value> {
        let object = self.array_elements(&self.expr_get(node, K_CHILDREN)?)?[0].clone();
        let values = self.array_elements(&self.expr_get(node, ITEMS)?)?;
        self.expr_init_reduce_part(object, values, self.expr_kind(node)? == LIST_INIT, true, 0)
    }
}

#[cfg(test)]
mod tests_dev26r {
    use super::*;

    fn method(vm: &mut Runtime, owner: &str, name: &str) -> ExternalMethod {
        ExternalMethod {
            owner: vm.builtin_type(owner), name: name.into(), assembly: usize::MAX,
            method_token: None, method_args: Vec::new(),
            signature: MethodSig { has_this: true, explicit_this: false, generic_arity: 0,
                params: Vec::new(), return_type: TypeSig::Object, calling_convention: 0, sentinel: None },
        }
    }

    #[test]
    fn dev26r_initializer_updates_and_readonly_getters_reject_signature_aliases() {
        let mut vm = Runtime::new();
        let expression = vm.expr_node("System.Linq.Expressions.DefaultExpression", &[], DEFAULT,
            TypeHandle::builtin(8), Vec::new(), Vec::new()).unwrap();
        let values = vm.expr_array(EXPR, vec![expression.clone()]).unwrap();
        let assignment = vm.expr_allocate("System.Linq.Expressions.MemberAssignment", &[],
            vec![(K_FLAGS, Value::I32(0)), (ITEMS, values)]).unwrap();
        let update = method(&mut vm, "System.Linq.Expressions.MemberAssignment", "Update");
        let returned = vm.builtin_type("System.Linq.Expressions.MemberAssignment");
        let valid = vm.expr_initializer_member(&update, &[assignment.clone(), expression.clone()], &[EXPR], &returned).unwrap().unwrap();
        assert_eq!(valid, Some(assignment.clone()));
        let wrong_return = vm.builtin_type(BINDING);
        let before = vm.heap.stats();
        let wrong = vm.expr_initializer_member(&update, &[assignment, expression.clone()], &[EXPR], &wrong_return).unwrap();
        assert!(matches!(wrong, Err(Trap::Error(Error::Unsupported(_)))));
        assert_eq!(vm.heap.stats(), before);

        let values = vm.expr_array(EXPR, vec![expression]).unwrap();
        let element = vm.expr_allocate(ELEMENT, &[], vec![(K_CHILDREN, values)]).unwrap();
        let getter = method(&mut vm, ELEMENT, "get_Arguments");
        let mut wrong = vm.builtin_type("System.Collections.ObjectModel.ReadOnlyCollection`1");
        wrong.generic_args = vec![vm.builtin_type(ELEMENT)];
        let before = vm.heap.stats();
        let result = vm.expr_initializer_member(&getter, &[element], &[], &wrong).unwrap();
        assert!(matches!(result, Err(Trap::Error(Error::Unsupported(_)))));
        assert_eq!(vm.heap.stats(), before);
    }
}
