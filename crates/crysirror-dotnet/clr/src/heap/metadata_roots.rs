//! Loader allocation ownership participates in the same fixed point as object
//! references and ephemerons. Metadata identities are not native pointers.
use super::*;
use crate::value::{FieldHandle, ManagedByRef, MemoryView, MethodHandle, Reinterpreted, RuntimeToken, TypeHandle};

#[derive(Default)]
pub(crate) struct MetadataRoots {
    pub assemblies: HashMap<usize, ObjectRef>,
    pub aliases: HashMap<TypeHandle, Vec<TypeHandle>>,
    pub objects: HashMap<ObjectRef, Vec<Value>>,
    pub late_finalizers: HashSet<ObjectRef>,
}

impl MetadataRoots {
    pub(crate) fn type_owners(&self, ty: &TypeHandle) -> HashSet<ObjectRef> {
        let mut result = HashSet::default();
        if self.assemblies.is_empty() { return result; }
        self.visit_parts(Part::Type(ty), &mut |owner| { result.insert(owner); });
        result
    }
    pub(crate) fn field_owners(&self, field: &FieldHandle) -> HashSet<ObjectRef> {
        let mut result = HashSet::default();
        if self.assemblies.is_empty() { return result; }
        self.visit_parts(Part::Field(field), &mut |owner| { result.insert(owner); });
        result
    }
    pub(super) fn value_roots(&self, value: &Value, pending: &mut Vec<ObjectRef>) {
        if !self.assemblies.is_empty() {
            self.visit_parts(Part::Value(value), &mut |owner| pending.push(owner));
        }
    }
    pub(super) fn object_roots(&self, object: ObjectRef, data: &ObjectData, pending: &mut Vec<ObjectRef>) {
        if self.assemblies.is_empty() { return; }
        let mut add = |owner| pending.push(owner);
        match data {
            ObjectData::Instance { ty, fields } => {
                self.visit_parts(Part::Type(ty), &mut add);
                for (field, value) in fields {
                    self.visit_parts(Part::Field(field), &mut add);
                    self.visit_parts(Part::Value(value), &mut add);
                }
            }
            ObjectData::Array { element_type, elements, .. } => {
                self.visit_parts(Part::Type(element_type), &mut add);
                if !element_type.is_primitive_scalar() {
                    for value in elements.values().unwrap_or_default() { self.visit_parts(Part::Value(value), &mut add); }
                }
            }
            ObjectData::Boxed { ty, value } => {
                self.visit_parts(Part::Type(ty), &mut add);
                self.visit_parts(Part::Value(value), &mut add);
            }
            ObjectData::Delegate { ty, invocations } => {
                self.visit_parts(Part::Type(ty), &mut add);
                for invocation in invocations {
                    self.visit_parts(Part::Method(&invocation.method), &mut add);
                    self.visit_parts(Part::Value(&invocation.target), &mut add);
                }
            }
            ObjectData::Exception { ty, .. } => self.visit_parts(Part::Type(ty), &mut add),
            ObjectData::Reflection { ty, target } => {
                self.visit_parts(Part::Type(ty), &mut add);
                self.visit_parts(Part::Token(target), &mut add);
            }
            ObjectData::String(_) => (),
        }
        if let Some(values) = self.objects.get(&object) {
            for value in values {
                value.visit_object_refs(|child| pending.push(child));
                self.value_roots(value, pending);
            }
        }
    }
    fn visit_parts<'a>(&'a self, first: Part<'a>, visitor: &mut impl FnMut(ObjectRef)) {
        let mut pending = vec![first];
        let mut seen = HashSet::default();
        while let Some(part) = pending.pop() {
            match part {
                Part::Type(ty) => {
                    if !seen.insert(ty) { continue; }
                    if let Some(owner) = self.assemblies.get(&ty.assembly) { visitor(*owner); }
                    pending.extend(ty.generic_args.iter().map(Part::Type));
                    if let Some(aliases) = self.aliases.get(ty) {
                        pending.extend(aliases.iter().map(Part::Type));
                    }
                }
                Part::Method(method) => {
                    if let Some(owner) = self.assemblies.get(&method.assembly) { visitor(*owner); }
                    pending.extend(method.type_args.iter().map(Part::Type));
                    pending.extend(method.method_args.iter().map(Part::Type));
                }
                Part::Field(field) => {
                    if let Some(owner) = self.assemblies.get(&field.assembly) { visitor(*owner); }
                    pending.push(Part::Type(&field.owner));
                }
                Part::Token(RuntimeToken::Type(ty)) => pending.push(Part::Type(ty)),
                Part::Token(RuntimeToken::Method(method)) => pending.push(Part::Method(method)),
                Part::Token(RuntimeToken::Field(field)) => pending.push(Part::Field(field)),
                Part::Value(Value::Struct(value)) => {
                    pending.push(Part::Type(&value.ty));
                    for (field, value) in &value.fields {
                        pending.push(Part::Field(field)); pending.push(Part::Value(value));
                    }
                }
                Part::Value(Value::ByRef(byref)) => pending.push(Part::ByRef(byref)),
                Part::Value(Value::MethodPtr(method)) => pending.push(Part::Method(method)),
                Part::Value(Value::Token(token)) => pending.push(Part::Token(token)),
                Part::ByRef(ManagedByRef::Field { field, .. })
                | Part::ByRef(ManagedByRef::Static(field))
                | Part::ByRef(ManagedByRef::ThreadStatic { field, .. }) => pending.push(Part::Field(field)),
                Part::ByRef(ManagedByRef::MemoryView(view)) => { let MemoryView { source_element, target_element, .. } = &**view;
                    pending.push(Part::Type(source_element)); pending.push(Part::Type(target_element));
                }
                Part::ByRef(ManagedByRef::Reinterpreted(view)) => { let Reinterpreted { base, source_element, target_element, .. } = &**view;
                    pending.push(Part::ByRef(base)); pending.push(Part::Type(source_element)); pending.push(Part::Type(target_element));
                }
                Part::ByRef(ManagedByRef::Native { element, .. }) => pending.push(Part::Type(element)),
                Part::ByRef(ManagedByRef::StructField { parent, field }) => {
                    pending.push(Part::ByRef(parent)); pending.push(Part::Field(field));
                }
                _ => (),
            }
        }
    }
}

enum Part<'a> {
    Type(&'a TypeHandle), Method(&'a MethodHandle), Field(&'a FieldHandle),
    Token(&'a RuntimeToken), Value(&'a Value), ByRef(&'a ManagedByRef),
}
