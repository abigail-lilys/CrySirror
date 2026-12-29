//! Private storage referenced by original Mono mscorlib List<T> method bodies.
//! Both a managed .ctor and the intrinsic List factory publish the same fields.
use super::*;
const EMPTY_ARRAY: u32 = 0xfb30_0021;

impl Runtime {
    pub(in super::super) fn is_mono_list(&self, ty: &TypeHandle) -> Result<bool> {
        if ty.generic_args.len() != 1 {
            return Ok(false);
        }
        if ty.is_builtin() {
            return Ok(self.builtins.get(LIST) == Some(&ty.token));
        }
        if self.corlib_il != Some(ty.assembly) {
            return Ok(false);
        }
        Ok(self.assembly(ty.assembly)?.type_name(ty.token)? == LIST)
    }
    pub(super) fn list_storage_field(&self, ty: &TypeHandle, token: u32) -> Result<FieldHandle> {
        if !ty.is_builtin()
            && self.is_mono_list(ty)?
            && let Some(&id) = self.builtins.get(LIST)
        {
            let mut canonical = TypeHandle::builtin(id);
            canonical.generic_args = ty.generic_args.clone();
            return Ok(field(&canonical, token));
        }
        Ok(field(ty, token))
    }
    pub(super) fn list_empty_array(&mut self, elem: &TypeHandle) -> Result<ObjectRef> {
        let list = self.list_type(LIST, std::slice::from_ref(elem));
        let slot = field(&list, EMPTY_ARRAY);
        if let Some(value) = self.statics.get(&slot) {
            return value.as_object();
        }
        let empty = self.make_array(elem.clone(), vec![])?;
        self.statics.insert(slot, Value::Object(empty));
        Ok(empty)
    }
    pub(in super::super) fn mono_list_field(
        &mut self,
        owner: &TypeHandle,
        name: &str,
        signature: &TypeSig,
    ) -> Result<Option<FieldHandle>> {
        if owner.generic_args.len() != 1 || self.builtins.get(LIST) != Some(&owner.token) {
            return Ok(None);
        }
        let token = match name {
            "_emptyArray" | "s_emptyArray" => EMPTY_ARRAY,
            "_items" => DATA,
            "_size" => COUNT,
            "_version" => VERSION,
            _ => return Ok(None),
        };
        let matches = if matches!(token, DATA | EMPTY_ARRAY) {
            matches!(signature,TypeSig::SzArray(element) if **element==TypeSig::Var(0))
        } else {
            *signature == TypeSig::I4
        };
        if !matches {
            return Err(Error::MissingField(format!(
                "{LIST}::{name} has an incompatible signature"
            )));
        }
        if token == EMPTY_ARRAY {
            self.list_empty_array(&owner.generic_args[0])?;
        }
        Ok(Some(field(owner, token)))
    }
    /// The list slot behind a field of an unrelated class laid over a
    /// `List<T>`. Newer Unity helpers reinterpret a list as a class which
    /// declares the same private fields and access it through that class.
    pub(in super::super) fn overlaid_list_field(&mut self, receiver: &Value, field: &FieldHandle) -> Result<Option<FieldHandle>> {
        let Value::Object(object) = receiver else { return Ok(None) };
        if field.owner.is_builtin() || field.owner.generic_args.len() != 1 {
            return Ok(None);
        }
        let data = self.heap.get(*object)?;
        if !matches!(data, ObjectData::Instance { fields, .. } if fields.get(field).is_none()) {
            return Ok(None);
        }
        let actual = self.object_type_data(data);
        let list = self.collection_native_base(&actual)?;
        if !self.is_mono_list(&list)? || list.generic_args != field.owner.generic_args {
            return Ok(None);
        }
        let token = match self.assembly(field.assembly)?.field(field.token)?.name.as_str() {
            "_items" => DATA,
            "_size" => COUNT,
            "_version" => VERSION,
            _ => return Ok(None),
        };
        self.list_storage_field(&list, token).map(Some)
    }
}
