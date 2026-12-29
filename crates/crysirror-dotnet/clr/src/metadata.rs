//! Bounded PE/CLI metadata and signature decoding.
//!
//! Tokens retain their ECMA-335 table/rid representation. Parsing an assembly
//! does not execute initializers or resolve external dependencies.
use crate::{Error, Result};

#[path = "metadata/custom_attributes.rs"]
mod custom_attributes;
#[path = "metadata/framework.rs"]
mod framework;
#[path = "metadata/parser.rs"]
mod parser;
#[path = "metadata/resources.rs"]
mod resources;
#[path = "metadata/signature.rs"]
mod signature;
#[path = "metadata/strong_name.rs"]
pub mod strong_name;
pub use custom_attributes::{
    decode_attribute_constructor, decode_attribute_fixed, decode_attribute_named,
    decode_custom_attribute, AttributeConstructorArguments, AttributeType, AttributeValue,
    AttributeValueData, DecodedCustomAttribute, NamedAttributeArgument,
};
pub use framework::{
    public_key_token, AssemblyIdentity, FrameworkFamily, FrameworkInfo, FrameworkVersion,
    TargetFramework, TargetFrameworkDeclaration,
};
pub use resources::{AssemblyFile, ManifestResource, ResourceDirectory};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TypeSig {
    Void,
    Bool,
    Char,
    I1,
    U1,
    I2,
    U2,
    I4,
    U4,
    I8,
    U8,
    R4,
    R8,
    I,
    U,
    String,
    Object,
    Class(u32),
    ValueType(u32),
    Ptr(Box<TypeSig>),
    ByRef(Box<TypeSig>),
    Array(Box<TypeSig>, usize),
    SzArray(Box<TypeSig>),
    Var(u32),
    MVar(u32),
    GenericInst {
        is_value_type: bool,
        base: u32,
        args: Vec<TypeSig>,
    },
    FnPtr(Box<MethodSig>),
    TypedByRef,
    Pinned(Box<TypeSig>),
    Modified {
        required: bool,
        modifier: u32,
        ty: Box<TypeSig>,
    },
}

impl TypeSig {
    /// Custom modifiers annotate a return contract without adding a value to
    /// the evaluation stack (notably modreq(IsExternalInit) on init setters).
    pub fn is_void(&self) -> bool {
        let mut ty = self;
        while let Self::Modified { ty: inner, .. } = ty {
            ty = inner;
        }
        matches!(ty, Self::Void)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MethodSig {
    pub has_this: bool,
    pub explicit_this: bool,
    pub generic_arity: u32,
    pub params: Vec<TypeSig>,
    pub return_type: TypeSig,
    pub calling_convention: u8,
    pub sentinel: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Constant {
    Bool(bool),
    Char(u16),
    I1(i8),
    U1(u8),
    I2(i16),
    U2(u16),
    I4(i32),
    U4(u32),
    I8(i64),
    U8(u64),
    R4(f32),
    R8(f64),
    String(Vec<u16>),
    Null,
}

#[derive(Clone, Debug)]
pub struct AssemblyReference {
    pub token: u32,
    pub name: String,
    pub version: [u16; 4],
    pub culture: String,
    pub flags: u32,
    /// Full public key when AssemblyFlags.PublicKey is set, otherwise its
    /// eight-byte token. Empty means an unsigned reference.
    pub public_key_or_token: Vec<u8>,
    pub hash_value: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct ExportedType {
    pub token: u32,
    pub flags: u32,
    pub type_def_id: u32,
    pub name: String,
    pub namespace: String,
    /// Validated File, AssemblyRef, or enclosing ExportedType metadata token.
    pub implementation: u32,
}

impl ExportedType {
    pub fn is_forwarder(&self) -> bool {
        self.flags & 0x0020_0000 != 0
    }
}

#[derive(Clone, Debug)]
pub struct TypeDef {
    pub token: u32,
    pub flags: u32,
    pub namespace: String,
    pub name: String,
    pub extends: Option<u32>,
    pub fields: Vec<u32>,
    pub methods: Vec<u32>,
    pub interfaces: Vec<u32>,
}

#[derive(Clone, Debug)]
pub struct TypeRef {
    pub token: u32,
    pub scope: u32,
    pub namespace: String,
    pub name: String,
}

#[derive(Clone, Debug)]
pub struct FieldDef {
    pub token: u32,
    pub owner: u32,
    pub flags: u16,
    pub name: String,
    pub ty: TypeSig,
    pub constant: Option<Constant>,
    pub rva: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct MethodDef {
    pub token: u32,
    pub owner: u32,
    pub flags: u16,
    pub impl_flags: u16,
    pub name: String,
    pub signature: MethodSig,
    pub body: Option<MethodBody>,
}

#[derive(Clone, Debug)]
pub struct ParamDef {
    pub token: u32,
    pub method: u32,
    /// Zero identifies the return parameter; arguments start at one.
    pub sequence: u16,
    pub flags: u16,
    pub name: String,
    /// Optional Constant-table default; custom Decimal/DateTime defaults are attributes.
    pub constant: Option<Constant>,
}

#[derive(Clone, Debug)]
pub struct PropertyDef {
    pub token: u32,
    pub owner: u32,
    pub flags: u16,
    pub name: String,
    pub constant: Option<Constant>,
    /// Property return/index types, represented with a validated default
    /// method convention and the property's HASTHIS bit.
    pub signature: MethodSig,
    pub getter: Option<u32>,
    pub setter: Option<u32>,
    pub others: Vec<u32>,
}

#[derive(Clone, Debug)]
pub struct EventDef {
    pub token: u32,
    pub owner: u32,
    pub flags: u16,
    pub name: String,
    pub event_type: u32,
    pub add: Option<u32>,
    pub remove: Option<u32>,
    pub raise: Option<u32>,
    pub others: Vec<u32>,
}

#[derive(Clone, Debug)]
pub struct FieldMarshal {
    /// A Field or Param token, as encoded by HasFieldMarshal.
    pub parent: u32,
    pub native_type: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct MemberRef {
    pub token: u32,
    pub parent: u32,
    pub name: String,
    pub signature: MemberRefSig,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum MemberRefSig {
    Field(TypeSig),
    Method(MethodSig),
}

#[derive(Clone, Debug)]
pub struct MethodSpec {
    pub token: u32,
    pub method: u32,
    pub args: Vec<TypeSig>,
}

#[derive(Clone, Debug)]
pub struct MethodImpl {
    pub class: u32,
    pub body: u32,
    pub declaration: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MethodBody {
    pub max_stack: u16,
    pub init_locals: bool,
    pub locals: Vec<TypeSig>,
    pub code: Vec<u8>,
    pub exception_clauses: Vec<ExceptionClause>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExceptionClause {
    pub kind: ExceptionKind,
    pub try_offset: u32,
    pub try_length: u32,
    pub handler_offset: u32,
    pub handler_length: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExceptionKind {
    Catch(u32),
    Filter(u32),
    Finally,
    Fault,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StandaloneSig {
    Field(TypeSig),
    Locals(Vec<TypeSig>),
    Method(MethodSig),
}

#[derive(Clone, Debug)]
pub struct GenericParam {
    pub token: u32,
    pub number: u16,
    pub flags: u16,
    pub owner: u32,
    pub name: String,
    pub constraints: Vec<u32>,
}

#[derive(Clone, Debug)]
pub struct ClassLayout {
    pub parent: u32,
    pub packing_size: u16,
    pub class_size: u32,
}

#[derive(Clone, Debug)]
pub struct FieldLayout {
    pub field: u32,
    pub offset: u32,
}

#[derive(Clone, Debug)]
pub struct ImplMap {
    pub flags: u16,
    pub member: u32,
    pub import_name: String,
    pub module_name: String,
}

#[derive(Clone, Debug)]
pub struct CustomAttribute {
    /// Metadata token carrying the attribute (TypeDef, MethodDef, Field, ...).
    pub parent: u32,
    /// Constructor token (MethodDef or MemberRef).
    pub constructor: u32,
    /// Raw ECMA-335 custom-attribute value blob including the 0x0001 prolog.
    pub value: Vec<u8>,
}

/// Raw ECMA-335 DeclSecurity metadata. Retaining a declaration does not enforce
/// Code Access Security or grant permissions to the managed application.
#[derive(Clone, Debug)]
pub struct DeclarativeSecurity {
    pub token: u32,
    pub action: u16,
    pub parent: u32,
    pub permission_set: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct Assembly {
    pub name: String,
    pub version: [u16; 4],
    pub culture: String,
    pub flags: u32,
    pub hash_algorithm: u32,
    pub public_key: Vec<u8>,
    /// Separate from identity/token matching. Parsing defaults to not_verified.
    pub strong_name_verification: strong_name::StrongNameReport,
    /// A standalone netmodule has no Assembly row and is not an assembly.
    pub has_assembly_manifest: bool,
    pub module_name: String,
    /// Module table MVID in ECMA-335 GUID heap byte order.
    pub module_version_id: [u8; 16],
    /// ModuleRef names in metadata RID order.
    pub module_refs: Vec<String>,
    pub pe_machine: u16,
    pub pe_magic: u16,
    /// CLI header MajorRuntimeVersion and MinorRuntimeVersion. These are
    /// metadata-format/runtime-header values, not a target-framework version.
    pub cli_runtime_version: [u16; 2],
    /// Metadata root version string such as v2.0.50727 or v4.0.30319.
    pub metadata_version: String,
    pub references: Vec<AssemblyReference>,
    /// File (0x26) rows in metadata RID order. No filesystem access is implied.
    pub files: Vec<AssemblyFile>,
    /// ManifestResource (0x28) rows in metadata RID order.
    pub manifest_resources: Vec<ManifestResource>,
    /// CLI managed-resource data directory, separate from native PE resources.
    pub managed_resources: ResourceDirectory,
    pub exported_types: Vec<ExportedType>,
    pub types: Vec<TypeDef>,
    pub methods: Vec<MethodDef>,
    pub params: Vec<ParamDef>,
    pub properties: Vec<PropertyDef>,
    pub events: Vec<EventDef>,
    pub fields: Vec<FieldDef>,
    pub member_refs: Vec<MemberRef>,
    pub type_refs: Vec<TypeRef>,
    pub type_specs: Vec<TypeSig>,
    pub method_specs: Vec<MethodSpec>,
    pub method_impls: Vec<MethodImpl>,
    pub entry_point: u32,
    pub cli_flags: u32,
    pub standalone_signatures: Vec<StandaloneSig>,
    pub generic_params: Vec<GenericParam>,
    /// (nested TypeDef token, enclosing TypeDef token).
    pub nested_types: Vec<(u32, u32)>,
    pub class_layouts: Vec<ClassLayout>,
    pub field_layouts: Vec<FieldLayout>,
    pub impl_maps: Vec<ImplMap>,
    pub field_marshals: Vec<FieldMarshal>,
    pub custom_attributes: Vec<CustomAttribute>,
    pub declarative_security: Vec<DeclarativeSecurity>,
    image: Vec<u8>,
    sections: Vec<Section>,
    size_of_headers: u32,
    user_strings: Vec<u8>,
    /// Display names of the TypeDef rows present at first use; rows appended
    /// later resolve through the uncached path.
    type_def_names: std::sync::OnceLock<Vec<Option<std::sync::Arc<str>>>>,
    /// Reverse of `type_def_names`, built with it.
    type_def_index: std::sync::OnceLock<(usize, std::collections::HashMap<String, u32>)>,
    /// Attribute rows by parent token, for the rows present when built.
    attribute_index: std::sync::OnceLock<(usize, std::collections::HashMap<u32, Vec<u32>>)>,
}

#[derive(Clone, Debug)]
struct Section {
    virtual_address: u32,
    raw_offset: u32,
    raw_size: u32,
}

fn bad(s: impl Into<String>) -> Error {
    Error::BadImage(s.into())
}

fn token_index(token: u32, table: u8, len: usize) -> Result<usize> {
    let rid = token & 0x00ff_ffff;
    if token >> 24 != u32::from(table) || rid == 0 || rid as usize > len {
        return Err(bad(format!(
            "invalid token 0x{token:08x} for table {table}"
        )));
    }
    Ok(rid as usize - 1)
}

impl Assembly {
    /// Empty storage for a retired stable identity. Runtime access rejects this
    /// slot before it reaches any metadata API; the old PE payload is dropped.
    pub(crate) fn unloaded_placeholder() -> Self {
        Self::empty_metadata()
    }
    pub(crate) fn empty_metadata() -> Self {
        Self {
            name: Default::default(),
            version: Default::default(),
            culture: Default::default(),
            flags: Default::default(),
            hash_algorithm: Default::default(),
            public_key: Default::default(),
            strong_name_verification: Default::default(),
            has_assembly_manifest: Default::default(),
            module_name: Default::default(),
            module_version_id: [0; 16],
            module_refs: Default::default(),
            pe_machine: Default::default(),
            pe_magic: Default::default(),
            cli_runtime_version: Default::default(),
            metadata_version: Default::default(),
            references: Default::default(),
            files: Default::default(),
            manifest_resources: Default::default(),
            managed_resources: Default::default(),
            exported_types: Default::default(),
            types: Default::default(),
            methods: Default::default(),
            params: Default::default(),
            properties: Default::default(),
            events: Default::default(),
            fields: Default::default(),
            member_refs: Default::default(),
            type_refs: Default::default(),
            type_specs: Default::default(),
            method_specs: Default::default(),
            method_impls: Default::default(),
            entry_point: Default::default(),
            cli_flags: Default::default(),
            standalone_signatures: Default::default(),
            generic_params: Default::default(),
            nested_types: Default::default(),
            class_layouts: Default::default(),
            field_layouts: Default::default(),
            impl_maps: Default::default(),
            field_marshals: Default::default(),
            custom_attributes: Default::default(),
            declarative_security: Default::default(),
            image: Default::default(),
            sections: Default::default(),
            size_of_headers: Default::default(),
            user_strings: Default::default(),
            type_def_names: Default::default(),
            type_def_index: Default::default(),
            attribute_index: Default::default(),
        }
    }
    /// An empty metadata-only assembly carrying a `<Module>` root type, for
    /// hosts that materialize ECMA-335 type/member shapes from non-PE sources
    /// such as IL2CPP metadata.
    pub fn metadata_only(name: impl Into<String>) -> Self {
        let name = name.into();
        let mut assembly = Self::empty_metadata();
        assembly.has_assembly_manifest = true;
        assembly.module_name = format!("{name}.dll");
        assembly.name = name;
        assembly.cli_flags = 1;
        assembly.metadata_version = "v4.0.30319".into();
        assembly.types.push(TypeDef {
            token: 0x0200_0001,
            flags: 0,
            namespace: String::new(),
            name: "<Module>".into(),
            extends: None,
            fields: Vec::new(),
            methods: Vec::new(),
            interfaces: Vec::new(),
        });
        assembly
    }
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        parser::parse(bytes)
    }

    /// Parse a managed execution image while preserving arbitrary raw
    /// TargetFrameworkAttribute strings. `parse` and framework analysis keep
    /// their existing strict moniker-validation contract.
    pub fn parse_for_execution(bytes: &[u8]) -> Result<Self> {
        parser::parse_for_execution(bytes)
    }

    pub fn method(&self, token: u32) -> Result<&MethodDef> {
        self.methods
            .get(token_index(token, 6, self.methods.len())?)
            .ok_or_else(|| bad("method token outside table"))
    }
    pub fn field(&self, token: u32) -> Result<&FieldDef> {
        self.fields
            .get(token_index(token, 4, self.fields.len())?)
            .ok_or_else(|| bad("field token outside table"))
    }
    pub fn property(&self, token: u32) -> Result<&PropertyDef> {
        self.properties
            .get(token_index(token, 23, self.properties.len())?)
            .ok_or_else(|| bad("property token outside table"))
    }
    pub fn event(&self, token: u32) -> Result<&EventDef> {
        self.events
            .get(token_index(token, 20, self.events.len())?)
            .ok_or_else(|| bad("event token outside table"))
    }
    pub fn type_def(&self, token: u32) -> Result<&TypeDef> {
        self.types
            .get(token_index(token, 2, self.types.len())?)
            .ok_or_else(|| bad("type token outside table"))
    }
    pub fn member_ref(&self, token: u32) -> Result<&MemberRef> {
        self.member_refs
            .get(token_index(token, 10, self.member_refs.len())?)
            .ok_or_else(|| bad("member token outside table"))
    }
    pub fn exported_type(&self, token: u32) -> Result<&ExportedType> {
        self.exported_types
            .get(token_index(token, 39, self.exported_types.len())?)
            .ok_or_else(|| bad("ExportedType token outside table"))
    }
    pub fn exported_type_name(&self, token: u32) -> Result<String> {
        let mut parts = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut current = token;
        loop {
            if parts.len() >= 128 || !seen.insert(current) {
                return Err(bad("cyclic or overly nested ExportedType implementation"));
            }
            let entry = self.exported_type(current)?;
            if entry.implementation >> 24 == 39 {
                if !entry.namespace.is_empty() {
                    return Err(bad("nested ExportedType namespace must be empty"));
                }
                parts.push(entry.name.clone());
                current = entry.implementation;
            } else {
                let mut name = qualified(&entry.namespace, &entry.name);
                for part in parts.iter().rev() {
                    name.push('+');
                    name.push_str(part);
                }
                return Ok(name);
            }
        }
    }
    /// TypeDef token of a display name (`Ns.Outer+Inner`). Rows appended
    /// after the index was built are found by a linear scan.
    pub fn type_def_by_name(&self, name: &str) -> Option<u32> {
        let (indexed, index) = self.type_def_index.get_or_init(|| {
            let mut map = std::collections::HashMap::with_capacity(self.types.len());
            for t in &self.types {
                if let Ok(n) = self.type_name(t.token) {
                    map.entry(n).or_insert(t.token);
                }
            }
            (self.types.len(), map)
        });
        if let Some(&t) = index.get(name) {
            return Some(t);
        }
        self.types.get(*indexed..)?.iter().find(|t| self.type_name(t.token).is_ok_and(|n| n == name)).map(|t| t.token)
    }
    pub fn type_name(&self, token: u32) -> Result<String> {
        self.type_name_shared(token).map(|n| n.to_string())
    }
    /// `type_name` without copying the cached TypeDef name.
    pub fn type_name_shared(&self, token: u32) -> Result<std::sync::Arc<str>> {
        if token >> 24 == 2 {
            let names = self.type_def_names.get_or_init(|| {
                (1..=self.types.len() as u32)
                    .map(|rid| self.type_name_inner(0x0200_0000 | rid, 0).ok().map(Into::into))
                    .collect()
            });
            let rid = (token & 0x00ff_ffff) as usize;
            if let Some(Some(name)) = rid.checked_sub(1).and_then(|i| names.get(i)) {
                return Ok(name.clone());
            }
        }
        self.type_name_inner(token, 0).map(Into::into)
    }

    /// Returns raw attributes attached to one metadata parent token.
    pub fn custom_attributes_for(&self, parent: u32) -> impl Iterator<Item = &CustomAttribute> {
        let (indexed, index) = self.attribute_index.get_or_init(|| {
            let mut map: std::collections::HashMap<u32, Vec<u32>> = std::collections::HashMap::new();
            for (i, a) in self.custom_attributes.iter().enumerate() {
                map.entry(a.parent).or_default().push(i as u32);
            }
            (self.custom_attributes.len(), map)
        });
        let rows: &[u32] = index.get(&parent).map_or(&[], Vec::as_slice);
        // Rows appended after the index was built are scanned in order.
        let later = self.custom_attributes.get(*indexed..).unwrap_or(&[]);
        rows.iter()
            .map(move |&i| &self.custom_attributes[i as usize])
            .chain(later.iter().filter(move |a| a.parent == parent))
    }

    /// Resolves the declaring type of a custom-attribute constructor.
    pub fn custom_attribute_type_name(&self, attribute: &CustomAttribute) -> Result<String> {
        match attribute.constructor >> 24 {
            6 => {
                let method = self.method(attribute.constructor)?;
                self.type_name(method.owner)
            }
            10 => {
                let member = self.member_ref(attribute.constructor)?;
                match member.parent >> 24 {
                    1 | 2 | 27 => self.type_name(member.parent),
                    6 => {
                        let method = self.method(member.parent)?;
                        self.type_name(method.owner)
                    }
                    _ => Err(bad(
                        "custom-attribute constructor has no resolvable declaring type",
                    )),
                }
            }
            _ => Err(bad(
                "custom-attribute constructor is not MethodDef/MemberRef",
            )),
        }
    }

    pub fn has_custom_attribute(&self, parent: u32, type_name: &str) -> Result<bool> {
        for attribute in self.custom_attributes_for(parent) {
            if self.custom_attribute_type_name(attribute)? == type_name {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn type_name_inner(&self, token: u32, depth: usize) -> Result<String> {
        if depth > 128 {
            return Err(bad("cyclic or overly nested type name"));
        }
        match token >> 24 {
            2 => {
                let t = self.type_def(token)?;
                if let Some((_, owner)) = self
                    .nested_types
                    .iter()
                    .find(|(nested, _)| *nested == token)
                {
                    return Ok(format!(
                        "{}+{}",
                        self.type_name_inner(*owner, depth + 1)?,
                        t.name
                    ));
                }
                Ok(qualified(&t.namespace, &t.name))
            }
            1 => {
                let t = &self.type_refs[token_index(token, 1, self.type_refs.len())?];
                if t.scope >> 24 == 1 {
                    return Ok(format!(
                        "{}+{}",
                        self.type_name_inner(t.scope, depth + 1)?,
                        t.name
                    ));
                }
                Ok(qualified(&t.namespace, &t.name))
            }
            27 => {
                let t = &self.type_specs[token_index(token, 27, self.type_specs.len())?];
                match t {
                    TypeSig::Class(t) | TypeSig::ValueType(t) => {
                        self.type_name_inner(*t, depth + 1)
                    }
                    TypeSig::GenericInst { base, .. } => self.type_name_inner(*base, depth + 1),
                    other => Ok(format!("{other:?}")),
                }
            }
            _ => Err(bad(format!("0x{token:08x} is not a type token"))),
        }
    }

    pub fn user_string(&self, token: u32) -> Result<Vec<u16>> {
        if token >> 24 != 0x70 {
            return Err(bad("expected a #US token"));
        }
        let offset = (token & 0x00ff_ffff) as usize;
        if offset == 0 {
            return Ok(Vec::new());
        }
        let bytes = signature::blob_at(&self.user_strings, offset)?;
        if bytes.is_empty() || bytes.len() % 2 != 1 {
            return Err(bad(
                "#US entry must contain UTF-16 bytes and one trailing flag",
            ));
        }
        Ok(bytes[..bytes.len() - 1]
            .chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .collect())
    }

    pub fn rva_bytes(&self, rva: u32, size: usize) -> Result<&[u8]> {
        let offset = parser::map_rva(
            &self.sections,
            self.size_of_headers,
            self.image.len(),
            rva,
            size,
        )?;
        self.image
            .get(
                offset
                    ..offset
                        .checked_add(size)
                        .ok_or_else(|| bad("RVA range overflow"))?,
            )
            .ok_or_else(|| bad("RVA outside file"))
    }
}

fn qualified(namespace: &str, name: &str) -> String {
    if namespace.is_empty() {
        name.to_owned()
    } else {
        format!("{namespace}.{name}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const FIXTURE: &[u8] = include_bytes!("../tests/fixtures/Fixture.dll");

    #[test]
    fn pe32_plus_has_the_same_managed_semantics() {
        let a = Assembly::parse(include_bytes!("../tests/fixtures/Fixture64.dll")).unwrap();
        let x86 = Assembly::parse(FIXTURE).unwrap();
        assert_eq!(a.methods.len(), x86.methods.len());
        assert_eq!(a.types.len(), x86.types.len());
        for (x, y) in a.methods.iter().zip(&x86.methods) {
            assert_eq!(x.name, y.name);
            assert_eq!(x.signature, y.signature);
            assert_eq!(x.body, y.body);
        }
    }

    #[test]
    fn real_csharp_assembly_preserves_tokens_generics_and_eh() {
        let a = Assembly::parse(FIXTURE).unwrap();
        assert_eq!(a.name, "Fixture");
        assert!(a.references.iter().any(|r| r.name == "mscorlib"));
        let derived = a.types.iter().find(|t| t.name == "Derived").unwrap();
        assert_eq!(derived.interfaces.len(), 1);
        let get = a.methods.iter().find(|m| m.name == "Get").unwrap();
        assert_eq!(get.signature.return_type, TypeSig::Var(0));
        assert!(!a.method_specs.is_empty());
        assert!(!a.method_impls.is_empty());
        assert!(!a.generic_params.is_empty());
        for ty in &a.types {
            assert_eq!(a.type_def(ty.token).unwrap().token, ty.token);
            for method in &ty.methods {
                assert_eq!(a.method(*method).unwrap().owner, ty.token);
            }
            for field in &ty.fields {
                assert_eq!(a.field(*field).unwrap().owner, ty.token);
            }
        }
        let filter = a
            .methods
            .iter()
            .find(|m| m.name == "ExceptionFilter")
            .unwrap()
            .body
            .as_ref()
            .unwrap();
        assert!(filter
            .exception_clauses
            .iter()
            .any(|e| matches!(e.kind, ExceptionKind::Filter(_))));
        let finally = a
            .methods
            .iter()
            .find(|m| m.name == "ReturnInTry")
            .unwrap()
            .body
            .as_ref()
            .unwrap();
        assert!(finally
            .exception_clauses
            .iter()
            .any(|e| e.kind == ExceptionKind::Finally));
        assert!(a
            .methods
            .iter()
            .filter_map(|m| m.body.as_ref())
            .any(|b| !b.locals.is_empty()));
        assert!(a.fields.iter().any(|f| f.rva.is_some()));
        assert!(a.fields.iter().any(|f| f.constant == Some(Constant::I2(7))));
        let string_body = a
            .methods
            .iter()
            .find(|m| m.name == "StringUtf16")
            .unwrap()
            .body
            .as_ref()
            .unwrap();
        let ldstr = string_body.code.iter().position(|b| *b == 0x72).unwrap();
        let token = u32::from_le_bytes(string_body.code[ldstr + 1..ldstr + 5].try_into().unwrap());
        assert_eq!(
            a.user_string(token).unwrap(),
            vec![0x41, 0xd83d, 0xde00, 0x5a]
        );
        assert!(a.method(0x06000000).is_err());
        assert!(a.user_string(0x70ffffff).is_err());
        assert!(a.rva_bytes(u32::MAX, 2).is_err());
    }

    #[test]
    fn custom_attributes_keep_parent_constructor_and_raw_value() {
        let a = Assembly::parse(include_bytes!("../tests/fixtures/EdgeCases.dll")).unwrap();
        assert!(!a.custom_attributes.is_empty());
        let first = &a.custom_attributes[0];
        assert!(first.value.starts_with(&[1, 0]));
        let name = a.custom_attribute_type_name(first).unwrap();
        assert!(!name.is_empty());
        assert!(a
            .custom_attributes_for(first.parent)
            .any(|attribute| attribute.constructor == first.constructor));
        assert!(a.has_custom_attribute(first.parent, &name).unwrap());
    }

    #[test]
    fn all_truncations_and_seeded_mutations_are_panic_free() {
        for len in 0..FIXTURE.len() {
            let result = std::panic::catch_unwind(|| Assembly::parse(&FIXTURE[..len]));
            assert!(result.is_ok(), "panic at truncated length {len}");
        }
        let mut seed = 0x93ad_74e1_u32;
        for _ in 0..1200 {
            let mut input = FIXTURE.to_vec();
            for _ in 0..4 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let pos = seed as usize % input.len();
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                input[pos] = seed as u8;
            }
            assert!(std::panic::catch_unwind(|| Assembly::parse(&input)).is_ok());
        }
    }
}
#[path = "metadata/native_image.rs"]
pub mod native_image;
#[path = "metadata/portable_pdb.rs"]
pub mod portable_pdb;
