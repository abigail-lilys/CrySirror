//! Dynamic assemblies for the Reflection.Emit surface serializers use at
//! run time: AssemblyBuilder, ModuleBuilder and TypeBuilder with static
//! fields and a type initializer. Each dynamic assembly is an in-memory
//! metadata image in the domain, so its types and fields have ordinary
//! handles for reflection, `ldsfld`/`stsfld` and static storage.
//!
//! Field rows declare `object` storage (an in-memory image has no TypeRefs
//! into other assemblies); the FieldBuilder keeps the declared type for
//! `FieldType`. CreateType runs the emitted type initializer before
//! returning the type, so static fields are initialized eagerly.
//! Instance methods (MethodBuilder) and dynamic parent types are rejected.
use super::*;

const ASSEMBLY_BUILDER: &str = "System.Reflection.Emit.AssemblyBuilder";
const MODULE_BUILDER: &str = "System.Reflection.Emit.ModuleBuilder";
const TYPE_BUILDER: &str = "System.Reflection.Emit.TypeBuilder";
const FIELD_BUILDER: &str = "System.Reflection.Emit.FieldBuilder";
const B_NAME: u32 = 0xf728_0001;
const B_ASSEMBLY: u32 = 0xf728_0002;
const B_INDEX: u32 = 0xf728_0003;
const B_TYPEDEF: u32 = 0xf728_0004;
const B_INIT: u32 = 0xf728_0005;
const B_CREATED: u32 = 0xf728_0006;
const B_MODULE: u32 = 0xf728_0007;

impl Runtime {
    /// AppDomain.DefineDynamicAssembly: a run-only dynamic assembly.
    pub(crate) fn emit_define_dynamic_assembly(&mut self, name: &Value) -> VmResult<Value> {
        if matches!(name, Value::Null) {
            return Err(self.emit_error("System.ArgumentNullException", "name is null", Some("name")));
        }
        let simple = core_identity::simple_name(self, name).unwrap_or_else(|| "RuntimeEmitted".into());
        let mut image = Assembly::empty_metadata();
        image.name = simple.clone();
        image.module_name = simple.clone();
        image.has_assembly_manifest = true;
        image.types.push(crate::metadata::TypeDef {
            token: 0x0200_0001,
            flags: 0,
            namespace: String::new(),
            name: "<Module>".into(),
            extends: None,
            fields: Vec::new(),
            methods: Vec::new(),
            interfaces: Vec::new(),
        });
        self.assemblies.try_reserve(1).map_err(|e| Error::ResourceLimit(e.to_string()))?;
        let index = self.assemblies.len();
        self.assemblies.push(Arc::new(image));
        let text = Value::Object(self.string(&simple)?);
        Ok(self.emit_object(ASSEMBLY_BUILDER, vec![(B_NAME, text), (B_INDEX, Value::I64(index as i64))])?)
    }

    fn emit_dynamic_image(&mut self, index: usize) -> Result<&mut Assembly> {
        let slot = self.assemblies.get_mut(index).ok_or_else(|| invalid("dynamic assembly index"))?;
        Ok(Arc::make_mut(slot))
    }

    pub(super) fn emit_builder_owner(owner: &str) -> bool {
        matches!(owner, ASSEMBLY_BUILDER | MODULE_BUILDER | TYPE_BUILDER | FIELD_BUILDER)
    }

    pub(super) fn emit_builder_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        params: &[&str],
        returned: &str,
        owner: &str,
    ) -> VmResult<Option<Value>> {
        match (owner, e.name.as_str(), params) {
            (ASSEMBLY_BUILDER, "DefineDynamicModule", ["System.String"] | ["System.String", "System.Boolean"]) => {
                let index = self.emit_get(&args[0], B_INDEX)?;
                Ok(Some(self.emit_object(MODULE_BUILDER, vec![
                    (B_NAME, args[1].clone()),
                    (B_INDEX, index),
                    (B_ASSEMBLY, args[0].clone()),
                ])?))
            }
            (ASSEMBLY_BUILDER, "get_FullName" | "GetName" | "ToString", []) if returned == "System.String" => {
                Ok(Some(self.emit_get(&args[0], B_NAME)?))
            }
            (ASSEMBLY_BUILDER, "SetCustomAttribute", _) => Ok(None),
            (MODULE_BUILDER, "get_Name" | "get_ScopeName" | "get_FullyQualifiedName", []) => Ok(Some(self.emit_get(&args[0], B_NAME)?)),
            (MODULE_BUILDER, "get_Assembly", []) => Ok(Some(self.emit_get(&args[0], B_ASSEMBLY)?)),
            (MODULE_BUILDER, "DefineType", ["System.String"] | ["System.String", "System.Reflection.TypeAttributes"]
                | ["System.String", "System.Reflection.TypeAttributes", "System.Type"]) => {
                if let Some(parent) = args.get(3)
                    && !matches!(parent, Value::Null)
                    && self.reflected_type(parent)? != TypeHandle::builtin(28)
                {
                    return Err(Error::Unsupported("TypeBuilder with a parent other than System.Object".into()).into());
                }
                let full = String::from_utf16_lossy(&self.string_value(&args[1])?);
                let flags = args.get(2).map(|v| v.as_i32()).transpose()?.unwrap_or(0) as u32;
                let index = self.emit_get(&args[0], B_INDEX)?.as_i64()? as usize;
                let (namespace, name) = match full.rsplit_once('.') {
                    Some((ns, n)) => (ns.to_owned(), n.to_owned()),
                    None => (String::new(), full.clone()),
                };
                let image = self.emit_dynamic_image(index)?;
                let token = 0x0200_0000 | (image.types.len() as u32 + 1);
                image.types.push(crate::metadata::TypeDef {
                    token,
                    flags,
                    namespace,
                    name,
                    extends: None,
                    fields: Vec::new(),
                    methods: Vec::new(),
                    interfaces: Vec::new(),
                });
                Ok(Some(self.emit_object(TYPE_BUILDER, vec![
                    (B_NAME, args[1].clone()),
                    (B_INDEX, Value::I64(index as i64)),
                    (B_TYPEDEF, Value::I32(token as i32)),
                    (B_MODULE, args[0].clone()),
                    (B_INIT, Value::Null),
                    (B_CREATED, Value::Null),
                ])?))
            }
            (TYPE_BUILDER, "DefineField", ["System.String", "System.Type", "System.Reflection.FieldAttributes"]) => {
                if !matches!(self.emit_get(&args[0], B_CREATED)?, Value::Null) {
                    return Err(self.emit_error("System.InvalidOperationException", "type has already been created", None));
                }
                let name = String::from_utf16_lossy(&self.string_value(&args[1])?);
                let declared = self.reflected_type(&args[2])?;
                let attributes = args[3].as_i32()? as u16;
                let index = self.emit_get(&args[0], B_INDEX)?.as_i64()? as usize;
                let owner_token = self.emit_get(&args[0], B_TYPEDEF)?.as_i32()? as u32;
                let image = self.emit_dynamic_image(index)?;
                let token = 0x0400_0000 | (image.fields.len() as u32 + 1);
                image.fields.push(crate::metadata::FieldDef {
                    token,
                    owner: owner_token,
                    flags: attributes,
                    name,
                    ty: TypeSig::Object,
                    constant: None,
                    rva: None,
                });
                let rid = (owner_token & 0x00ff_ffff) as usize - 1;
                image.types[rid].fields.push(token);
                let handle = FieldHandle::new(index, token, TypeHandle::new(index, owner_token));
                self.emit_field_types.insert(handle.clone(), declared);
                // The FieldInfo of the new row, typed as a FieldBuilder.
                let object = self.reflection_object(RuntimeToken::Field(handle.into()))?;
                let builder = self.builtin_type(FIELD_BUILDER);
                if let ObjectData::Reflection { ty, .. } = self.heap.get_mut(object)? {
                    *ty = builder;
                }
                Ok(Some(Value::Object(object)))
            }
            (TYPE_BUILDER, "DefineTypeInitializer", []) => {
                let method = self.emit_object(DYNAMIC, Vec::new())?;
                self.transient_roots.push(method.clone());
                let name = Value::Object(self.string(".cctor")?);
                let empty = self.emit_array("System.Type", Vec::new())?;
                self.emit_constructor(e, &[method.clone(), name, Value::Null, empty], &["System.String", "System.Type", "System.Type[]"])?;
                self.emit_set(&args[0], B_INIT, method.clone())?;
                Ok(Some(method))
            }
            (TYPE_BUILDER, "CreateType" | "CreateTypeInfo", []) => {
                let created = self.emit_get(&args[0], B_CREATED)?;
                if !matches!(created, Value::Null) {
                    return Ok(Some(created));
                }
                let index = self.emit_get(&args[0], B_INDEX)?.as_i64()? as usize;
                let token = self.emit_get(&args[0], B_TYPEDEF)?.as_i32()? as u32;
                let ty = TypeHandle::new(index, token);
                self.ensure_initialized(&ty)?;
                let init = self.emit_get(&args[0], B_INIT)?;
                if !matches!(init, Value::Null) {
                    self.emit_execute(&init, &[])?;
                }
                let object = Value::Object(self.reflection_object(RuntimeToken::Type(ty.into()))?);
                self.emit_set(&args[0], B_CREATED, object.clone())?;
                Ok(Some(object))
            }
            // A FieldBuilder is the field's own FieldInfo.
            (FIELD_BUILDER, _, _) => {
                let mut forwarded = e.clone();
                forwarded.owner = self.builtin_type("System.Reflection.FieldInfo");
                self.call_external(&forwarded, args)
            }
            (TYPE_BUILDER, "get_Name" | "get_FullName", []) => Ok(Some(self.emit_get(&args[0], B_NAME)?)),
            (TYPE_BUILDER, "get_Module", []) => Ok(Some(self.emit_get(&args[0], B_MODULE)?)),
            _ => Err(emit_unsupported(e)),
        }
    }

    /// The declared type of a FieldBuilder field (its row stores `object`).
    pub(crate) fn emit_declared_field_type(&self, field: &FieldHandle) -> Option<TypeHandle> {
        self.emit_field_types.get(field).cloned()
    }
}
