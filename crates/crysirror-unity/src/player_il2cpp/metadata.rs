// SPDX-License-Identifier: MPL-2.0
//! Materializes metadata-only ECMA-335 assemblies in the workspace CLR from a
//! booted IL2CPP guest runtime (`crysirror-guest-x64::il2cpp::Il2Cpp`), along
//! with bidirectional maps between CLR handles and guest `Il2CppClass*` /
//! `MethodInfo*` pointers.
use crysirror_dotnet::clr::{
    Assembly, MethodHandle, Runtime, TypeHandle,
    metadata::{
        AssemblyReference, ClassLayout, FieldDef, FieldLayout, GenericParam, MethodDef, MethodSig, TypeDef,
        TypeRef, TypeSig,
    },
};
use crysirror_guest_x64::{
    Machine, Res, Stop,
    il2cpp::{FieldInfo, Il2Cpp, MethodInfo},
};
use std::collections::HashMap;

/// ECMA-335 public-key token of `mscorlib` so `crysirror-clr` resolves
/// framework references against its built-in intrinsic core library.
const ECMA_TOKEN: [u8; 8] = [0xb7, 0x7a, 0x5c, 0x56, 0x19, 0x34, 0xe0, 0x89];

/// Bidirectional lookup between CLR metadata handles and guest IL2CPP pointers.
#[derive(Default)]
pub(super) struct MetadataMap {
    // Moved out at link time. No duplicate guest enumeration per icall,
    // and no retained MethodInfo / parameter allocations after linking.
    pub(super) value_sizes: HashMap<u64, usize>,
    pub(super) link_methods: HashMap<u64, Vec<MethodInfo>>,
    pub(super) class_to_type: HashMap<u64, TypeHandle>,
    // Closed classes are materialized lazily by IL2CPP, outside image_get_class.
    inflated: std::cell::RefCell<HashMap<u64, TypeHandle>>,
    inflated_classes: std::cell::RefCell<HashMap<TypeHandle,u64>>,
    pub(super) type_to_class: HashMap<TypeHandle, u64>,
    pub(super) method_to_guest: HashMap<(usize, u32), u64>,
    pub(super) name_to_class: HashMap<String, u64>,
    pub(super) class_names: HashMap<u64, String>,
    pub(super) assembly_count: usize,
    pub(super) type_count: usize,
    pub(super) method_count: usize,
}

impl MetadataMap {
    pub(super) fn guest_method(&self, handle: &MethodHandle) -> Option<u64> {
        self.method_to_guest
            .get(&(handle.assembly, handle.token))
            .copied()
    }

    pub(super) fn class_for_type(
        &self,
        vm: &Runtime,
        guest: &Il2Cpp,
        m: &mut Machine,
        ty: &TypeHandle,
    ) -> Res<Option<u64>> {
        if let Some(&class) = self.inflated_classes.borrow().get(ty) {
            return Ok(Some(class));
        }
        if let Some(&class) = self.type_to_class.get(ty) {
            return Ok(Some(class));
        }
        // A native API can construct a closed type before the player ever
        // passes it to us (for example GetPlayableType). It has no image row.
        if !ty.generic_args.is_empty() && !ty.is_builtin() {
            let mut definition = ty.clone();
            definition.generic_args = Default::default();
            if let Some(&open) = self.type_to_class.get(&definition) {
                let mut args = Vec::with_capacity(ty.generic_args.len());
                for arg in ty.generic_args.iter() {
                    let Some(class) = self.class_for_type(vm, guest, m, arg)? else {
                        return Ok(None);
                    };
                    args.push(class);
                }
                let class = close_generic(guest, m, open, &args)?;
                self.inflated.borrow_mut().insert(class, ty.clone());
                self.inflated_classes.borrow_mut().insert(ty.clone(), class);
                return Ok(Some(class));
            }
        }
        let Ok(name) = vm.type_name(ty) else {
            return Ok(None);
        };
        if let Some(&class) = self.name_to_class.get(&name) {
            return Ok(Some(class));
        }
        guest_class_by_name(guest, m, &name)
    }

    pub(super) fn type_for_class(
        &self,
        vm: &mut Runtime,
        guest: &Il2Cpp,
        m: &mut Machine,
        class: u64,
    ) -> Res<Option<TypeHandle>> {
        self.resolve_class(vm,guest,m,class,0)
    }

    fn resolve_class(&self, vm: &mut Runtime, guest: &Il2Cpp, m: &mut Machine,
        class: u64, depth: usize) -> Res<Option<TypeHandle>> {
        if class == 0 { return Ok(None); }
        if depth >= 64 {return crysirror_guest_x64::bad("recursive IL2CPP generic signature");}
        if let Some(ty) = self.inflated.borrow().get(&class) {
            return Ok(Some(ty.clone()));
        }
        if let Some(ty) = self.class_to_type.get(&class) {
            return Ok(Some(ty.clone()));
        }
        let full = match self.class_names.get(&class) {
            Some(n) => n.clone(),
            None => guest.class_full_name(m, class)?,
        };
        if full.is_empty() {
            return Ok(None);
        }
        if let Some(builtin) = builtin_name(&full) {
            return Ok(Some(vm.builtin(builtin)));
        }
        let normalized = full.replace('/', "+");
        if normalized.ends_with("[]") {
            let element = guest.class_element_class(m,class)?;
            let Some(ty) = self.resolve_class(vm,guest,m,element,depth+1)? else {return Ok(None)};
            return vm.sz_array_type(&ty).map(Some).map_err(|e| Stop::Error(e.to_string()));
        }
        let image = if m.has_export("il2cpp_class_get_image") {
            let ptr = guest.class_image(m,class)?;
            guest.images().iter().find(|(_,p)| *p == ptr)
                .map(|(file,_)| file.strip_suffix(".dll").unwrap_or(file))
        } else { None };
        let found = vm.assemblies().find_map(|(id, asm)| {
            if image.is_some_and(|s| !s.eq_ignore_ascii_case(&asm.name)) {return None;}
            vm.find_type(id,&normalized).ok()
        });
        let mut ty = match found {
            Some(ty) => ty,
            // The CLR supplies System.Action<T> itself. A callback can also be
            // the outermost reference, with the closed argument supplied by
            // the guest. Keep resolving the arguments below for that case.
            None if image.is_some_and(is_bcl_image)
                && (depth > 0 || normalized == "System.Action`1") => vm.builtin(&normalized),
            None => return Ok(None),
        };
        if normalized.contains('`')
            && let Some(arguments) = guest.generic_arguments(m,class)?
            && !arguments.is_empty()
        {
            let mut args = Vec::with_capacity(arguments.len());
            for ptr in arguments {
                let arg = guest.class_from_type(m,ptr)?;
                let Some(t) = self.resolve_class(vm,guest,m,arg,depth+1)? else {
                    return crysirror_guest_x64::bad(format!("unmapped generic argument of {full}: {}",guest.type_name(m,ptr)?));
                };
                args.push(t);
            }
            ty.generic_args = args.into();
            self.inflated.borrow_mut().insert(class,ty.clone());
            self.inflated_classes.borrow_mut().insert(ty.clone(),class);
        }
        Ok(Some(ty))
    }
}

// Let the guest enforce arity, constraints and AOT availability. Never pass
// a CLR mirror or the open definition as a constructed System.Type.
pub(super) fn close_generic(g: &Il2Cpp, m: &mut Machine, open: u64, args: &[u64]) -> Res<u64> {
    use crysirror_guest_x64::{bad, il2cpp::Outcome};
    let obj = g.type_object(m, open)?;
    let runtime_type = g.class_of(m, obj)?;
    let Some(make) = g.method_in_hierarchy(m, runtime_type, "MakeGenericType", 1)? else {
        return bad("guest runtime lacks Type.MakeGenericType");
    };
    let Some(element) = g.class(m, "System", "Type")? else {
        return bad("guest runtime lacks System.Type");
    };
    let array = g.new_array(m, element, args.len() as u64)?;
    let root = g.retain(m, array)?;
    let result = (|| {
        let (base, len, stride) = g.array(m, array)?;
        if len != args.len() as u64 || stride != 8 {
            return bad("invalid MakeGenericType argument buffer");
        }
        for (i, &arg) in args.iter().enumerate() {
            let value = g.type_object(m, arg)?;
            g.set_reference(m, array, base + stride * i as u64, value)?;
        }
        match g.invoke(m, make, obj, &[array])? {
            Outcome::Returned(value) => g.class_from_system_type(m, value)?
                .ok_or_else(|| Stop::Error("MakeGenericType returned no class".into())),
            Outcome::Threw { class, message } => bad(format!("MakeGenericType: {class}: {message}")),
        }
    })();
    g.release(m, root)?;
    result
}

/// Finds `Namespace.Outer/Nested` or `Namespace.Outer+Nested` in the guest runtime.
pub(super) fn guest_class_by_name(
    guest: &Il2Cpp,
    m: &mut Machine,
    name: &str,
) -> Res<Option<u64>> {
    let mut parts = name.split(['/', '+']);
    let outer = parts.next().unwrap_or(name);
    let (ns, simple) = outer.rsplit_once('.').unwrap_or(("", outer));
    let Some(mut class) = guest.class(m, ns, simple)? else {
        return Ok(None);
    };
    for part in parts {
        let Some((_, nested)) = guest.nested(m, class)?.into_iter().find(|(n, _)| n == part) else {
            return Ok(None);
        };
        class = nested;
    }
    Ok(Some(class))
}

fn is_bcl_image(stem: &str) -> bool {
    let lower = stem.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "mscorlib" | "netstandard" | "system" | "system.private.corelib"
    ) || lower.starts_with("system.")
        || lower.starts_with("mono.")
        || lower.starts_with("microsoft.")
}

fn builtin_name(full: &str) -> Option<&'static str> {
    Some(match full {
        "System.Void" => "System.Void",
        "System.Boolean" => "System.Boolean",
        "System.Char" => "System.Char",
        "System.SByte" => "System.SByte",
        "System.Byte" => "System.Byte",
        "System.Int16" => "System.Int16",
        "System.UInt16" => "System.UInt16",
        "System.Int32" => "System.Int32",
        "System.UInt32" => "System.UInt32",
        "System.Int64" => "System.Int64",
        "System.UInt64" => "System.UInt64",
        "System.Single" => "System.Single",
        "System.Double" => "System.Double",
        "System.String" => "System.String",
        "System.IntPtr" => "System.IntPtr",
        "System.UIntPtr" => "System.UIntPtr",
        "System.Object" => "System.Object",
        "System.ValueType" => "System.ValueType",
        "System.Enum" => "System.Enum",
        "System.Type" => "System.Type",
        "System.Array" => "System.Array",
        "System.Delegate" => "System.Delegate",
        "System.MulticastDelegate" => "System.MulticastDelegate",
        "System.Exception" => "System.Exception",
        "System.Attribute" => "System.Attribute",
        _ => return None,
    })
}

struct RawClass {
    ptr: u64,
    image_idx: usize,
    namespace: String,
    name: String,
    declaring: Option<u64>,
    parent: Option<u64>,
    flags: u32,
    is_valuetype: bool,
    is_enum: bool,
    enum_base: Option<u64>,
    fields: Vec<FieldInfo>,
    methods: Vec<MethodInfo>,
    interfaces: Vec<u64>,
}

struct RefBuilder<'a> {
    assembly: &'a mut Assembly,
    asm_refs: HashMap<String, u32>,
    type_refs: HashMap<(u32, String, String), u32>,
    // TypeRef tokens are image-local. Never share this cache between images.
    signatures: HashMap<u64, TypeSig>,
    class_aliases: HashMap<u64, u32>,
    closed_parents: HashMap<u64,u32>,
}

impl<'a> RefBuilder<'a> {
    fn new(assembly: &'a mut Assembly) -> Self {
        Self {
            assembly,
            asm_refs: HashMap::new(),
            type_refs: HashMap::new(),
            signatures: HashMap::new(),
            class_aliases: HashMap::new(),
            closed_parents: HashMap::new(),
        }
    }

    fn assembly_ref(&mut self, name: &str, is_corlib: bool) -> u32 {
        if let Some(&tok) = self.asm_refs.get(name) {
            return tok;
        }
        let token = 0x2300_0001 + self.assembly.references.len() as u32;
        self.assembly.references.push(AssemblyReference {
            token,
            name: name.to_owned(),
            version: if is_corlib { [4, 0, 0, 0] } else { [0, 0, 0, 0] },
            culture: String::new(),
            flags: 0,
            public_key_or_token: if is_corlib {
                ECMA_TOKEN.to_vec()
            } else {
                Vec::new()
            },
            hash_value: Vec::new(),
        });
        self.asm_refs.insert(name.to_owned(), token);
        token
    }

    fn type_ref(&mut self, scope: u32, namespace: &str, name: &str) -> u32 {
        let key = (scope, namespace.to_owned(), name.to_owned());
        if let Some(&tok) = self.type_refs.get(&key) {
            return tok;
        }
        let token = 0x0100_0001 + self.assembly.type_refs.len() as u32;
        self.assembly.type_refs.push(TypeRef {
            token,
            scope,
            namespace: namespace.to_owned(),
            name: name.to_owned(),
        });
        self.type_refs.insert(key, token);
        token
    }

    fn corlib_ref(&mut self, namespace: &str, name: &str) -> u32 {
        let scope = self.assembly_ref("mscorlib", true);
        self.type_ref(scope, namespace, name)
    }

    fn class_token(
        &mut self,
        target: u64,
        current_image: usize,
        local_tokens: &HashMap<u64, u32>,
        all_classes: &HashMap<u64, usize>,
        raw_classes: &[RawClass],
        image_names: &[String],
        guest: &Il2Cpp,
        m: &mut Machine,
    ) -> Res<Option<u32>> {
        if let Some(&tok) = local_tokens.get(&target) {
            return Ok(Some(tok));
        }
        if let Some(&idx) = all_classes.get(&target) {
            let rc = &raw_classes[idx];
            if rc.image_idx == current_image {
                if let Some(&tok) = local_tokens.get(&target) {
                    return Ok(Some(tok));
                }
            }
            if let Some(outer) = rc.declaring
                && outer != target
                && let Some(outer_tok) = self.class_token(
                    outer,
                    current_image,
                    local_tokens,
                    all_classes,
                    raw_classes,
                    image_names,
                    guest,
                    m,
                )?
            {
                if outer_tok >> 24 == 1 {
                    return Ok(Some(self.type_ref(outer_tok, "", &rc.name)));
                }
            }
            let asm_name = &image_names[rc.image_idx];
            let scope = self.assembly_ref(asm_name, false);
            return Ok(Some(self.type_ref(scope, &rc.namespace, &rc.name)));
        }
        // Inflated classes have distinct pointers and are absent from
        // image_get_class. Resolve the declaring image before picking a scope.
        if let Some(&token) = self.class_aliases.get(&target) {
            return Ok(Some(token));
        }
        let ns = guest.class_namespace(m, target)?;
        let name = guest.class_name(m, target)?;
        if name.is_empty() {
            return Ok(None);
        }
        if let Some(outer) = guest.class_declaring_type(m, target)?
            && outer != target
            && let Some(outer_tok) = self.class_token(
                outer,
                current_image,
                local_tokens,
                all_classes,
                raw_classes,
                image_names,
                guest,
                m,
            )?
        {
            // class_from_name(image, ns, name) searches top-level types.
            // An inflated nested class has a different guest pointer from
            // its definition, but still belongs to the same declaring type.
            let token = if outer_tok >> 24 == 1 {
                Some(self.type_ref(outer_tok, "", &name))
            } else {
                raw_classes.iter().find_map(|row| {
                    if row.image_idx != current_image || row.name != name {
                        return None;
                    }
                    let owner = local_tokens.get(&row.declaring?)?;
                    (*owner == outer_tok).then(|| local_tokens[&row.ptr])
                })
            };
            if let Some(token) = token {
                self.class_aliases.insert(target, token);
            }
            return Ok(token);
        }
        let image = guest.class_image(m, target)?;
        let Some((filename, _)) = guest.images().iter().find(|(_, id)| *id == image) else {
            return crysirror_guest_x64::bad(format!("IL2CPP: unknown image {image:#x} for {ns}.{name}"));
        };
        let stem = filename.strip_suffix(".dll").or_else(||filename.strip_suffix(".DLL")).unwrap_or(filename);
        let token = if is_bcl_image(stem) {
            self.corlib_ref(&ns, &name)
        } else {
            // The CLR metadata projection needs the open definition for
            // inheritance. Never let a same-named class in a different
            // assembly capture this reference.
            let definition = guest.class_in(m, filename, &ns, &name)?;
            if let Some(def) = definition.filter(|p| all_classes.contains_key(p)) {
                let Some(token) = self.class_token(def, current_image, local_tokens,
                    all_classes, raw_classes, image_names, guest, m)? else { return Ok(None) };
                token
            } else {
                let scope = self.assembly_ref(stem, false);
                self.type_ref(scope, &ns, &name)
            }
        };
        self.class_aliases.insert(target, token);
        Ok(Some(token))
    }
}

/// Converts an `Il2CppType*` into an ECMA-335 `TypeSig` within `current_image`.
fn guest_array_element(guest:&Il2Cpp,m:&mut Machine,ty:u64)->Res<Option<u64>> {
    if guest.type_kind(m,ty)? & 255 != 0x1d {return Ok(None);}
    let array=guest.class_from_type(m,ty)?;
    if array==0 {return Ok(None);}
    let elem=guest.class_element_class(m,array)?;
    if elem==0 {return Ok(None);}
    Ok(Some(guest.class_type(m,elem)?))
}

#[allow(clippy::too_many_arguments)]
fn il2cpp_type_to_sig(
    ty_ptr: u64,
    depth: usize,
    current_image: usize,
    local_tokens: &HashMap<u64, u32>,
    all_classes: &HashMap<u64, usize>,
    raw_classes: &[RawClass],
    image_names: &[String],
    refs: &mut RefBuilder<'_>,
    guest: &Il2Cpp,
    m: &mut Machine,
) -> Res<TypeSig> {
    if ty_ptr == 0 || depth > 8 {
        return Ok(TypeSig::Object);
    }
    if depth == 0 && let Some(sig) = refs.signatures.get(&ty_ptr) {
        return Ok(sig.clone());
    }
    let byref = guest.type_is_byref(m, ty_ptr)?;
    let kind = guest.type_kind(m, ty_ptr)?;
    let inner = match kind {
        0x01 => TypeSig::Void,
        0x02 => TypeSig::Bool,
        0x03 => TypeSig::Char,
        0x04 => TypeSig::I1,
        0x05 => TypeSig::U1,
        0x06 => TypeSig::I2,
        0x07 => TypeSig::U2,
        0x08 => TypeSig::I4,
        0x09 => TypeSig::U4,
        0x0a => TypeSig::I8,
        0x0b => TypeSig::U8,
        0x0c => TypeSig::R4,
        0x0d => TypeSig::R8,
        0x0e => TypeSig::String,
        0x18 => TypeSig::I,
        0x19 => TypeSig::U,
        0x1c => TypeSig::Object,
        0x0f => {
            // IL2CPP_TYPE_PTR stores another Il2CppType* in data.type.
            // The older class-or-element export only unwraps arrays; passing
            // PTR there interprets the pointee as a TypeDefinition handle.
            let pointee = m.r64(ty_ptr)?;
            if pointee == 0 || pointee == ty_ptr || depth >= 8 {
                return crysirror_guest_x64::bad(format!("invalid IL2CPP pointer signature at {ty_ptr:#x}"));
            }
            TypeSig::Ptr(Box::new(il2cpp_type_to_sig(
                pointee, depth + 1, current_image, local_tokens, all_classes,
                raw_classes, image_names, refs, guest, m,
            )?))
        }
        0x1d => {
            // SZARRAY
            let class = guest.class_from_type(m, ty_ptr)?;
            let elem_class = if class != 0 {
                guest.class_element_class(m, class)?
            } else {
                0
            };
            let elem = if elem_class != 0 {
                let elem_ty = guest.class_type(m, elem_class)?;
                if elem_ty != 0 && elem_ty != ty_ptr {
                    il2cpp_type_to_sig(
                        elem_ty,
                        depth + 1,
                        current_image,
                        local_tokens,
                        all_classes,
                        raw_classes,
                        image_names,
                        refs,
                        guest,
                        m,
                    )?
                } else {
                    TypeSig::Object
                }
            } else {
                TypeSig::Object
            };
            TypeSig::SzArray(Box::new(elem))
        }
        0x14 => {
            // ARRAY (multi-dimensional)
            let class = guest.class_from_type(m, ty_ptr)?;
            let elem_class = if class != 0 {
                guest.class_element_class(m, class)?
            } else {
                0
            };
            let elem = if elem_class != 0 {
                let elem_ty = guest.class_type(m, elem_class)?;
                if elem_ty != 0 && elem_ty != ty_ptr {
                    il2cpp_type_to_sig(
                        elem_ty,
                        depth + 1,
                        current_image,
                        local_tokens,
                        all_classes,
                        raw_classes,
                        image_names,
                        refs,
                        guest,
                        m,
                    )?
                } else {
                    TypeSig::Object
                }
            } else {
                TypeSig::Object
            };
            TypeSig::Array(Box::new(elem), 2)
        }
        0x11 | 0x12 => {
            // VALUETYPE or CLASS
            let class = guest.class_from_type(m, ty_ptr)?;
            if class == 0 {
                TypeSig::Object
            } else if let Some(tok) = refs.class_token(
                class,
                current_image,
                local_tokens,
                all_classes,
                raw_classes,
                image_names,
                guest,
                m,
            )? {
                if kind == 0x11 {
                    TypeSig::ValueType(tok)
                } else {
                    TypeSig::Class(tok)
                }
            } else {
                TypeSig::Object
            }
        }
        0x15 => {
            // A value-typed instantiation is stored inline. Losing its arguments
            // would make the CLR allocate an open definition for a closed
            // field (including ValueTuple, Nullable and nested containers).
            let class = guest.class_from_type(m, ty_ptr)?;
            if class == 0 {
                TypeSig::Object
            } else if guest.class_is_valuetype(m, class)? {
                if let Some(tok) = refs.class_token(
                    class,
                    current_image,
                    local_tokens,
                    all_classes,
                    raw_classes,
                    image_names,
                    guest,
                    m,
                )? {
                    if let Some(arguments) = guest.generic_arguments(m, class)?
                        && !arguments.is_empty()
                    {
                        let args = arguments.into_iter().map(|arg| il2cpp_type_to_sig(
                            arg, depth + 1, current_image, local_tokens, all_classes,
                            raw_classes, image_names, refs, guest, m,
                        )).collect::<Res<Vec<_>>>()?;
                        TypeSig::GenericInst { is_value_type: true, base: tok, args }
                    } else {
                        TypeSig::ValueType(tok)
                    }
                } else {
                    TypeSig::Object
                }
            } else {
                TypeSig::Object
            }
        }
        0x13 => TypeSig::Var(0),
        0x1e => TypeSig::MVar(0),
        _ => TypeSig::Object,
    };
    let sig = if byref { TypeSig::ByRef(Box::new(inner)) } else { inner };
    if depth == 0 {
        refs.signatures.insert(ty_ptr, sig.clone());
    }
    Ok(sig)
}

/// Inspects every non-BCL image loaded in `guest`, synthesizes matching
/// metadata-only CLR assemblies, loads them into `vm`, and returns the map
/// connecting CLR tokens back to guest `Il2CppClass*` and `MethodInfo*`.
pub(super) fn populate(m: &mut Machine, guest: &Il2Cpp, vm: &mut Runtime) -> Res<MetadataMap> {
    let mut map = MetadataMap::default();
    let header_size = guest.object_header_size(m)? as u32;

    // Pass 1: collect non-BCL images and all of their classes.
    let mut target_images: Vec<(String, u64)> = Vec::new();
    for (filename, image_ptr) in guest.images() {
        let stem = filename
            .strip_suffix(".dll")
            .or_else(|| filename.strip_suffix(".DLL"))
            .unwrap_or(filename);
        if is_bcl_image(stem) {
            continue;
        }
        target_images.push((stem.to_owned(), *image_ptr));
    }
    let image_names: Vec<String> = target_images.iter().map(|(n, _)| n.clone()).collect();

    let mut raw_classes: Vec<RawClass> = Vec::new();
    let mut all_classes: HashMap<u64, usize> = HashMap::new();
    let mut per_image: Vec<Vec<usize>> = vec![Vec::new(); target_images.len()];

    for (image_idx, (_, image_ptr)) in target_images.iter().enumerate() {
        let classes = guest.image_classes(m, *image_ptr)?;
        for ptr in classes {
            if all_classes.contains_key(&ptr) {
                continue;
            }
            let name = guest.class_name(m, ptr)?;
            if name.is_empty() || name == "<Module>" {
                continue;
            }
            let namespace = guest.class_namespace(m, ptr)?;
            let declaring = guest.class_declaring_type(m, ptr)?;
            let parent = guest.class_parent(m, ptr)?;
            let flags = guest.class_flags(m, ptr)?;
            let is_valuetype = guest.class_is_valuetype(m, ptr)?;
            let is_enum = guest.class_is_enum(m, ptr)?;
            let enum_base = if is_enum {
                guest.class_enum_basetype(m, ptr)?
            } else {
                None
            };
            let fields = guest.fields(m, ptr)?;
            let methods = guest.methods(m, ptr)?;
            let interfaces = guest.class_interfaces(m, ptr)?;
            let full_name = guest.class_full_name(m, ptr)?;

            let idx = raw_classes.len();
            all_classes.insert(ptr, idx);
            per_image[image_idx].push(idx);
            map.name_to_class.insert(full_name.clone(), ptr);
            map.class_names.insert(ptr, full_name.clone());
            raw_classes.push(RawClass {
                ptr,
                image_idx,
                namespace,
                name,
                declaring,
                parent,
                flags,
                is_valuetype,
                is_enum,
                enum_base,
                fields,
                methods,
                interfaces,
            });
        }
    }

    // Pass 2: build each metadata-only Assembly and load it into the CLR.
    for (image_idx, (asm_name, _)) in target_images.iter().enumerate() {
        let mut assembly = Assembly::metadata_only(asm_name.clone());
        let indices = &per_image[image_idx];

        // Assign local TypeDef tokens starting at 0x0200_0002 (0x0200_0001 is <Module>).
        let mut local_tokens: HashMap<u64, u32> = HashMap::with_capacity(indices.len());
        for (i, &rc_idx) in indices.iter().enumerate() {
            let token = 0x0200_0002 + i as u32;
            local_tokens.insert(raw_classes[rc_idx].ptr, token);
        }

        // Pre-populate nested_types so TypeDef names resolve as Outer+Inner.
        for &rc_idx in indices {
            let rc = &raw_classes[rc_idx];
            if let Some(outer) = rc.declaring
                && let Some(&outer_tok) = local_tokens.get(&outer)
                && let Some(&nested_tok) = local_tokens.get(&rc.ptr)
                && nested_tok != outer_tok
            {
                assembly.nested_types.push((nested_tok, outer_tok));
            }
        }

        let mut pending_methods: Vec<(u32, u64)> = Vec::new();
        let mut refs = RefBuilder::new(&mut assembly);

        for &rc_idx in indices {
            let rc = &raw_classes[rc_idx];
            let type_token = local_tokens[&rc.ptr];
            let is_nested_local = rc
                .declaring
                .is_some_and(|outer| local_tokens.contains_key(&outer) && outer != rc.ptr);

            let extends = if rc.flags & 0x20 != 0 {
                // Interface has no base class.
                None
            } else if rc.is_enum {
                Some(refs.corlib_ref("System", "Enum"))
            } else if let Some(parent) = rc.parent {
                let base = refs.class_token(
                    parent,
                    image_idx,
                    &local_tokens,
                    &all_classes,
                    &raw_classes,
                    &image_names,
                    guest,
                    m,
                )?;
                if let Some(&spec) = refs.closed_parents.get(&parent) {
                    Some(spec)
                } else if let Some(base) = base
                    && !all_classes.contains_key(&parent)
                    && guest.class_name(m, parent)?.contains('`')
                    && let Some(arguments) = guest.generic_arguments(m, parent)?
                    && !arguments.is_empty()
                {
                    let args = arguments.into_iter().map(|ptr| il2cpp_type_to_sig(
                        ptr, 0, image_idx, &local_tokens, &all_classes, &raw_classes, &image_names, &mut refs, guest, m,
                    )).collect::<Res<Vec<_>>>()?;
                    let token = 0x1b00_0001 + refs.assembly.type_specs.len() as u32;
                    refs.assembly.type_specs.push(TypeSig::GenericInst { is_value_type:false, base, args });
                    refs.closed_parents.insert(parent, token);
                    Some(token)
                } else {
                    base
                }
            } else if rc.is_valuetype {
                Some(refs.corlib_ref("System", "ValueType"))
            } else {
                Some(refs.corlib_ref("System", "Object"))
            };

            let mut iface_tokens = Vec::new();
            for &iface in &rc.interfaces {
                if let Some(tok) = refs.class_token(
                    iface,
                    image_idx,
                    &local_tokens,
                    &all_classes,
                    &raw_classes,
                    &image_names,
                    guest,
                    m,
                )? {
                    iface_tokens.push(tok);
                }
            }

            // A compiler-generated fixed buffer exposes just FixedElementField.
            // Its remaining lanes (and any trailing struct padding) live in the
            // class size, which cannot be inferred from the last field offset.
            if rc.is_valuetype && !rc.is_enum && !rc.name.contains('`')
                && m.has_export("il2cpp_class_value_size")
            {
                let (size, _) = guest.class_value_size(m, rc.ptr)?;
                if size > 0 && size <= i32::MAX as u32 {
                    refs.assembly.class_layouts.push(ClassLayout {
                        parent: type_token,
                        packing_size: 0,
                        class_size: size,
                    });
                    map.value_sizes.insert(rc.ptr, size as usize);
                }
            }
            let explicit_layout = rc.flags & 0x18 == 0x10;
            let mut field_tokens = Vec::new();
            let mut saw_enum_value = false;
            let mut declared_params = None;
            for f in &rc.fields {
                let field_token = 0x0400_0001 + refs.assembly.fields.len() as u32;
                let sig = il2cpp_type_to_sig(
                    f.ty,
                    0,
                    image_idx,
                    &local_tokens,
                    &all_classes,
                    &raw_classes,
                    &image_names,
                    &mut refs,
                    guest,
                    m,
                )?;
                // List<T> fields serialize as a vector of T. A blanket Object
                // erasure here loses renderer features and other nested data.
                // Resolve T from the *inflated* storage, not a guessed layout
                // or the first generic parameter of the enclosing script.
                let sig = if sig == TypeSig::Object && f.flags & 0x10 == 0
                    && guest.type_kind(m,f.ty)? & 255 == 0x15
                    && let class=guest.class_from_type(m,f.ty)?
                    && class!=0 && guest.class_full_name(m,class)?=="System.Collections.Generic.List`1"
                    && let Some(items)=guest.fields(m,class)?.into_iter()
                        .find(|d|d.name=="_items" && d.flags&0x10==0)
                    && let Some(array)=guest_array_element(guest,m,items.ty)?
                {
                    let arg=il2cpp_type_to_sig(array,1,image_idx,&local_tokens,&all_classes,
                        &raw_classes,&image_names,&mut refs,guest,m)?;
                    // On an open owner the element can be any of its type
                    // parameters. Match canonical guest type identity so that
                    // List<TKey> and List<TValue> remain distinct on subclasses.
                    let arg = if matches!(arg, TypeSig::Var(_)) {
                        if declared_params.is_none() {
                            declared_params = Some(guest.reflected_arguments(m, rc.ptr)?);
                        }
                        let params = declared_params.as_deref().unwrap_or_default();
                        let position = params.iter().position(|&ty| ty == array)
                            .ok_or_else(|| Stop::Error(format!(
                                "unresolved list parameter in {}.{}", rc.name, f.name
                            )))?;
                        TypeSig::Var(position as u32)
                    } else {
                        arg
                    };
                    if matches!(arg,TypeSig::MVar(_)|TypeSig::Object) {
                        sig
                    } else {
                        TypeSig::GenericInst { is_value_type:false,
                            base:refs.corlib_ref("System.Collections.Generic","List`1"),args:vec![arg] }
                    }
                } else {sig};
                if rc.is_enum && f.flags & 0x10 == 0 && f.name == "value__" {
                    saw_enum_value = true;
                }
                if explicit_layout && f.flags & 0x10 == 0 {
                    let offset = if rc.is_valuetype {
                        f.offset.saturating_sub(header_size)
                    } else {
                        f.offset
                    };
                    refs.assembly.field_layouts.push(FieldLayout {
                        field: field_token,
                        offset,
                    });
                }
                refs.assembly.fields.push(FieldDef {
                    token: field_token,
                    owner: type_token,
                    flags: f.flags as u16,
                    name: f.name.clone(),
                    ty: sig,
                    constant: None,
                    rva: None,
                });
                field_tokens.push(field_token);
            }
            if rc.is_enum && !saw_enum_value {
                let field_token = 0x0400_0001 + refs.assembly.fields.len() as u32;
                let base_sig = match rc.enum_base {
                    Some(ty) => il2cpp_type_to_sig(
                        ty,
                        0,
                        image_idx,
                        &local_tokens,
                        &all_classes,
                        &raw_classes,
                        &image_names,
                        &mut refs,
                        guest,
                        m,
                    )?,
                    None => TypeSig::I4,
                };
                refs.assembly.fields.push(FieldDef {
                    token: field_token,
                    owner: type_token,
                    flags: 0x0606, // Public | SpecialName | RTSpecialName
                    name: "value__".into(),
                    ty: base_sig,
                    constant: None,
                    rva: None,
                });
                field_tokens.push(field_token);
            }

            let mut method_tokens = Vec::new();
            for meth in &rc.methods {
                // Static constructors run natively inside GameAssembly.dll via
                // il2cpp_runtime_class_init; omit them from synthetic metadata
                // so the CLR never attempts to run them directly.
                if meth.name == ".cctor" {
                    continue;
                }
                let method_token = 0x0600_0001 + refs.assembly.methods.len() as u32;
                let is_static = meth.flags & 0x10 != 0;
                let return_type = il2cpp_type_to_sig(
                    meth.return_type,
                    0,
                    image_idx,
                    &local_tokens,
                    &all_classes,
                    &raw_classes,
                    &image_names,
                    &mut refs,
                    guest,
                    m,
                )?;
                let mut params = Vec::with_capacity(meth.param_types.len());
                for &pt in &meth.param_types {
                    params.push(il2cpp_type_to_sig(
                        pt,
                        0,
                        image_idx,
                        &local_tokens,
                        &all_classes,
                        &raw_classes,
                        &image_names,
                        &mut refs,
                        guest,
                        m,
                    )?);
                }
                refs.assembly.methods.push(MethodDef {
                    token: method_token,
                    owner: type_token,
                    flags: meth.flags as u16,
                    impl_flags: 0x1000, // InternalCall marker for bodyless guest methods
                    name: meth.name.clone(),
                    signature: MethodSig {
                        has_this: !is_static,
                        explicit_this: false,
                        generic_arity: 0,
                        params,
                        return_type,
                        calling_convention: if is_static { 0 } else { 0x20 },
                        sentinel: None,
                    },
                    body: None,
                });
                method_tokens.push(method_token);
                pending_methods.push((method_token, meth.ptr));
            }

            // Emit GenericParam rows for generic TypeDefs (`Foo`N`) so the CLR
            // knows generic arity when resolving `TypeSig::Var(i)`.
            // Nested types (including iterator state machines) also declare
            // the generic parameters inherited from each enclosing class.
            let mut generic_arity = 0u16;
            let mut owner = Some(rc);
            for _ in 0..32 {
                let Some(row) = owner else {break};
                let arity = row.name.rsplit_once('`').and_then(|(_,n)| n.parse::<u16>().ok()).unwrap_or(0);
                generic_arity = generic_arity.checked_add(arity)
                    .ok_or_else(|| Stop::Error("IL2CPP type arity overflow".into()))?;
                owner = row.declaring.and_then(|id| all_classes.get(&id)).map(|&idx| &raw_classes[idx]);
            }
            for number in 0..generic_arity {
                let gp_token = 0x2a00_0001 + refs.assembly.generic_params.len() as u32;
                refs.assembly.generic_params.push(GenericParam {
                    token: gp_token,
                    number,
                    flags: 0,
                    owner: type_token,
                    name: format!("T{number}"),
                    constraints: Vec::new(),
                });
            }

            // Ensure BeforeFieldInit (0x0010_0000) is set so CLR skips eager cctor checks.
            let type_flags = rc.flags | 0x0010_0000;
            refs.assembly.types.push(TypeDef {
                token: type_token,
                flags: type_flags,
                namespace: if is_nested_local {
                    String::new()
                } else {
                    rc.namespace.clone()
                },
                name: rc.name.clone(),
                extends,
                fields: field_tokens,
                methods: method_tokens,
                interfaces: iface_tokens,
            });
        }

        let asm_id = vm
            .load_metadata_assembly(assembly)
            .map_err(|e| Stop::Error(format!("load metadata assembly {asm_name}: {e}")))?;
        map.assembly_count += 1;

        for &rc_idx in indices {
            let ptr = raw_classes[rc_idx].ptr;
            let token = local_tokens[&ptr];
            let handle = TypeHandle::new(asm_id, token);
            map.class_to_type.insert(ptr, handle.clone());
            map.type_to_class.insert(handle, ptr);
            map.type_count += 1;
        }
        for (method_token, guest_ptr) in pending_methods {
            map.method_to_guest.insert((asm_id, method_token), guest_ptr);
            map.method_count += 1;
        }
    }

    map.link_methods = raw_classes.into_iter()
        .filter(|c| !c.methods.is_empty())
        .map(|c| (c.ptr, c.methods))
        .collect();
    Ok(map)
}
