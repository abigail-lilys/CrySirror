// SPDX-License-Identifier: MPL-2.0
//! The IL2CPP embedding interface a loaded GameAssembly.dll exports.
use crate::machine::{Import, Machine, Res, bad};

/// How a managed call ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Returned(u64),
    Threw { class: String, message: String },
}

/// A GC handle in the guest. Weak handles can return a null target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Handle(u64);

/// A reflected field of a guest `Il2CppClass`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldInfo {
    pub ptr: u64,
    pub name: String,
    pub ty: u64,
    pub flags: u32,
    pub offset: u32,
}

/// A reflected method of a guest `Il2CppClass`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodInfo {
    pub ptr: u64,
    pub name: String,
    pub flags: u32,
    pub param_count: u32,
    pub return_type: u64,
    pub param_types: Vec<u64>,
}

/// One argument for [`Il2Cpp::invoke_values`]. Reference types pass their guest
/// object address directly; value types pass a byte slice copied into temporary
/// guest storage whose pointer is placed in `il2cpp_runtime_invoke`'s `params`.
#[derive(Debug, Clone, Copy)]
pub enum InvokeArg<'a> {
    Object(u64),
    Value(&'a [u8]),
}

/// Prepared buffers for a guest `il2cpp_runtime_invoke` call driven externally
/// through [`Machine::begin_call`] / [`Machine::resume_call`].
pub struct PreparedInvoke {
    pub entry: u64,
    pub args: [u64; 4],
    list: u64,
    thrown: u64,
    temps: Vec<u64>,
}

pub struct Il2Cpp {
    images: Vec<(String, u64)>,
}

impl Il2Cpp {
    /// Boots the runtime with the metadata below a guest `Name_Data` directory.
    pub fn start(m: &mut Machine, data: &str) -> Res<Self> {
        let dir = m.new_cstr(&format!("C:\\game\\{data}\\il2cpp_data"))?;
        export(m, "il2cpp_set_data_dir", &[dir])?;
        m.dealloc(dir);
        let name = m.new_cstr("IL2CPP Root Domain")?;
        export(m, "il2cpp_init", &[name])?;
        m.dealloc(name);
        let domain = export(m, "il2cpp_domain_get", &[])?;
        let count = m.alloc(8)?;
        let list = export(m, "il2cpp_domain_get_assemblies", &[domain, count])?;
        let mut images = vec![];
        for i in 0..m.r64(count)? {
            let assembly = m.r64(list + 8 * i)?;
            let image = export(m, "il2cpp_assembly_get_image", &[assembly])?;
            let name = export(m, "il2cpp_image_get_name", &[image])?;
            images.push((m.cstr(name)?, image));
        }
        m.dealloc(count);
        Ok(Self { images })
    }

    /// Loaded assembly images `(filename, Il2CppImage*)`.
    pub fn images(&self) -> &[(String, u64)] {
        &self.images
    }

    /// Address of an exported `il2cpp_*` function in the loaded DLL.
    pub fn export_addr(m: &Machine, name: &str) -> Res<u64> {
        match m.exports.get(name) {
            Some(&f) => Ok(f),
            None => bad(format!("the image does not export {name}")),
        }
    }

    /// Answers an engine call such as `UnityEngine.Time::get_time`.
    pub fn provide(&self, m: &mut Machine, name: &str, f: Import) -> Res<()> {
        let stub = m.provide(name, f);
        let name = m.new_cstr(name)?;
        export(m, "il2cpp_add_internal_call", &[name, stub]).map(drop)
    }

    /// Registers an intercepted stub for an engine call so it yields
    /// [`crate::Pause::Import`] during [`Machine::resume_call`].
    pub fn intercept(&self, m: &mut Machine, name: &str) -> Res<()> {
        let stub = m.intercept(name);
        let name = m.new_cstr(name)?;
        export(m, "il2cpp_add_internal_call", &[name, stub]).map(drop)
    }

    /// Resolves an internal call registered in the guest runtime.
    pub fn resolve_icall(&self, m: &mut Machine, name: &str) -> Res<u64> {
        let text = m.new_cstr(name)?;
        let addr = export(m, "il2cpp_resolve_icall", &[text])?;
        m.dealloc(text);
        Ok(addr)
    }

    /// Every `Il2CppClass*` defined in `image`.
    pub fn image_classes(&self, m: &mut Machine, image: u64) -> Res<Vec<u64>> {
        let count = export(m, "il2cpp_image_get_class_count", &[image])?;
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count {
            let class = export(m, "il2cpp_image_get_class", &[image, i])?;
            if class != 0 {
                out.push(class);
            }
        }
        Ok(out)
    }

    /// A method by assembly, type and name; `None` when stripped.
    pub fn method(
        &self,
        m: &mut Machine,
        assembly: &str,
        ns: &str,
        class: &str,
        name: &str,
        arity: u64,
    ) -> Res<Option<u64>> {
        let assembly = assembly.trim_end_matches(".dll");
        let Some(&(_, image)) = self
            .images
            .iter()
            .find(|(n, _)| n.trim_end_matches(".dll") == assembly)
        else {
            return Ok(None);
        };
        let (ns, class, name) = (m.new_cstr(ns)?, m.new_cstr(class)?, m.new_cstr(name)?);
        let cls = export(m, "il2cpp_class_from_name", &[image, ns, class])?;
        let method = if cls == 0 {
            0
        } else {
            export(m, "il2cpp_class_get_method_from_name", &[cls, name, arity])?
        };
        m.dealloc(ns);
        m.dealloc(class);
        m.dealloc(name);
        Ok((method != 0).then_some(method))
    }

    /// Finds `name` with `arity` parameters on `class` or any of its base classes.
    pub fn method_in_hierarchy(
        &self,
        m: &mut Machine,
        mut class: u64,
        name: &str,
        arity: u64,
    ) -> Res<Option<u64>> {
        let text = m.new_cstr(name)?;
        let mut found = 0;
        for _ in 0..64 {
            if class == 0 {
                break;
            }
            found = export(
                m,
                "il2cpp_class_get_method_from_name",
                &[class, text, arity],
            )?;
            if found != 0 {
                break;
            }
            class = export(m, "il2cpp_class_get_parent", &[class])?;
        }
        m.dealloc(text);
        Ok((found != 0).then_some(found))
    }

    /// A reflected MethodDef belongs to an open type. A component can inherit
    /// the same definition through a closed generic base. Its MethodInfo carries
    /// that base's RGCTX even for non-virtual callbacks such as Awake.
    pub fn instance_method(
        &self,
        m: &mut Machine,
        object: u64,
        definition: u64,
        method: u64,
    ) -> Res<u64> {
        if !m.has_export("il2cpp_class_get_type_token")
            || !m.has_export("il2cpp_method_get_token")
            || !m.has_export("il2cpp_class_get_image")
        {
            return Ok(method);
        }
        let token = export(m, "il2cpp_class_get_type_token", &[definition])? as u32;
        if token == 0 {
            return Ok(method);
        }
        let mut class = self.class_of(m, object)?;
        for _ in 0..128 {
            if class == 0 || class == definition {
                return Ok(method);
            }
            if export(m, "il2cpp_class_get_type_token", &[class])? as u32 == token
                && self.class_image(m, class)? == self.class_image(m, definition)?
            {
                let target = export(m, "il2cpp_method_get_token", &[method])? as u32;
                if target == 0 {
                    return Ok(method);
                }
                let cursor = m.alloc(8)?;
                let result = (|| {
                    m.w64(cursor, 0)?;
                    loop {
                        let candidate = export(m, "il2cpp_class_get_methods", &[class, cursor])?;
                        if candidate == 0 {
                            return bad(format!("closed guest class lacks method {target:#x}"));
                        }
                        if export(m, "il2cpp_method_get_token", &[candidate])? as u32 == target {
                            return Ok(candidate);
                        }
                    }
                })();
                m.dealloc(cursor);
                return result;
            }
            class = self.class_parent(m, class)?.unwrap_or_default();
        }
        bad("cyclic guest class hierarchy")
    }

    /// Resolves the virtual override of `method` for `object`.
    pub fn virtual_method(&self, m: &mut Machine, object: u64, method: u64) -> Res<u64> {
        if !m.has_export("il2cpp_object_get_virtual_method") {
            return Ok(method);
        }
        let resolved = export(m, "il2cpp_object_get_virtual_method", &[object, method])?;
        Ok(if resolved != 0 { resolved } else { method })
    }

    /// Allocates guest argument buffers for a reentrant `il2cpp_runtime_invoke`.
    pub fn prepare_invoke(
        &self,
        m: &mut Machine,
        method: u64,
        this: u64,
        args: &[InvokeArg<'_>],
    ) -> Res<PreparedInvoke> {
        let entry = Self::export_addr(m, "il2cpp_runtime_invoke")?;
        let list = m.alloc(8 * args.len() as u64 + 8)?;
        let thrown = m.alloc(8)?;
        let mut temps = Vec::new();
        for (i, arg) in args.iter().enumerate() {
            let slot = match arg {
                InvokeArg::Object(ptr) => *ptr,
                InvokeArg::Value(bytes) => {
                    let buf = m.alloc(bytes.len().max(8) as u64)?;
                    if !bytes.is_empty() {
                        m.write(buf, bytes)?;
                    }
                    temps.push(buf);
                    buf
                }
            };
            m.w64(list + 8 * i as u64, slot)?;
        }
        Ok(PreparedInvoke {
            entry,
            args: [method, this, list, thrown],
            list,
            thrown,
            temps,
        })
    }

    /// Decodes the return value/exception and frees buffers from [`Self::prepare_invoke`].
    pub fn finish_invoke(
        &self,
        m: &mut Machine,
        prepared: PreparedInvoke,
        returned: u64,
    ) -> Res<Outcome> {
        let exception = m.r64(prepared.thrown)?;
        m.dealloc(prepared.list);
        m.dealloc(prepared.thrown);
        for buf in prepared.temps {
            m.dealloc(buf);
        }
        if exception == 0 {
            return Ok(Outcome::Returned(returned));
        }
        let class = export(m, "il2cpp_object_get_class", &[exception])?;
        let name = export(m, "il2cpp_class_get_name", &[class])?;
        let class = m.cstr(name)?;
        let message = self.exception_text(m, exception)?;
        Ok(Outcome::Threw { class, message })
    }

    /// Frees buffers from [`Self::prepare_invoke`] when a call fails before
    /// [`Self::finish_invoke`] can run.
    pub fn free_invoke(&self, m: &mut Machine, prepared: PreparedInvoke) {
        m.dealloc(prepared.list);
        m.dealloc(prepared.thrown);
        for buf in prepared.temps {
            m.dealloc(buf);
        }
    }

    /// Invokes a method; `args` follow `il2cpp_runtime_invoke`.
    pub fn invoke(&self, m: &mut Machine, method: u64, this: u64, args: &[u64]) -> Res<Outcome> {
        let wrapped: Vec<InvokeArg<'_>> = args.iter().copied().map(InvokeArg::Object).collect();
        self.invoke_values(m, method, this, &wrapped)
    }

    /// Invokes a method with typed reference or value-type arguments.
    pub fn invoke_values(
        &self,
        m: &mut Machine,
        method: u64,
        this: u64,
        args: &[InvokeArg<'_>],
    ) -> Res<Outcome> {
        let prepared = self.prepare_invoke(m, method, this, args)?;
        let returned = match m.call(prepared.entry, &prepared.args) {
            Ok(v) => v,
            Err(e) => {
                self.free_invoke(m, prepared);
                return Err(e);
            }
        };
        self.finish_invoke(m, prepared, returned)
    }

    /// Runs the parameterless default constructor of a newly allocated guest object.
    pub fn object_init(&self, m: &mut Machine, object: u64) -> Res<Outcome> {
        if m.has_export("il2cpp_runtime_object_init_exception") {
            let thrown = m.alloc(8)?;
            export(m, "il2cpp_runtime_object_init_exception", &[object, thrown])?;
            let exception = m.r64(thrown)?;
            m.dealloc(thrown);
            if exception == 0 {
                return Ok(Outcome::Returned(0));
            }
            let class = export(m, "il2cpp_object_get_class", &[exception])?;
            let name = export(m, "il2cpp_class_get_name", &[class])?;
            let class = m.cstr(name)?;
            let message = self.exception_text(m, exception)?;
            return Ok(Outcome::Threw { class, message });
        }
        let class = self.class_of(m, object)?;
        if let Some(ctor) = self.method_in_hierarchy(m, class, ".ctor", 0)? {
            self.invoke(m, ctor, object, &[])
        } else {
            Ok(Outcome::Returned(0))
        }
    }

    /// Ensures a class's static constructor has run.
    pub fn class_init(&self, m: &mut Machine, class: u64) -> Res<()> {
        if m.has_export("il2cpp_runtime_class_init") {
            export(m, "il2cpp_runtime_class_init", &[class]).map(drop)
        } else {
            Ok(())
        }
    }

    /// A class by type name in whichever image defines it.
    pub fn class(&self, m: &mut Machine, ns: &str, name: &str) -> Res<Option<u64>> {
        let (ns, name) = (m.new_cstr(ns)?, m.new_cstr(name)?);
        let mut found = 0;
        for (_, image) in &self.images {
            found = export(m, "il2cpp_class_from_name", &[*image, ns, name])?;
            if found != 0 {
                break;
            }
        }
        m.dealloc(ns);
        m.dealloc(name);
        Ok((found != 0).then_some(found))
    }

    /// Finds a class in a specific assembly image (by filename or stem).
    pub fn class_in(
        &self,
        m: &mut Machine,
        assembly: &str,
        ns: &str,
        name: &str,
    ) -> Res<Option<u64>> {
        let assembly = assembly.trim_end_matches(".dll");
        let Some(&(_, image)) = self
            .images
            .iter()
            .find(|(n, _)| n.trim_end_matches(".dll").eq_ignore_ascii_case(assembly))
        else {
            return Ok(None);
        };
        let (ns, name) = (m.new_cstr(ns)?, m.new_cstr(name)?);
        let found = export(m, "il2cpp_class_from_name", &[image, ns, name])?;
        m.dealloc(ns);
        m.dealloc(name);
        Ok((found != 0).then_some(found))
    }

    /// Whether a method is static, and the full name of its result type.
    pub fn shape(
        &self,
        m: &mut Machine,
        class: u64,
        name: &str,
        arity: u64,
    ) -> Res<Option<(bool, String)>> {
        let text = m.new_cstr(name)?;
        let method = export(
            m,
            "il2cpp_class_get_method_from_name",
            &[class, text, arity],
        )?;
        m.dealloc(text);
        if method == 0 {
            return Ok(None);
        }
        let flags = export(m, "il2cpp_method_get_flags", &[method, 0])?;
        let result = export(m, "il2cpp_method_get_return_type", &[method])?;
        let result = self.type_name(m, result)?;
        Ok(Some((flags & 0x10 != 0, result)))
    }

    /// Like [`Self::shape`], disambiguating overloads with the same name and
    /// arity by comparing parameter type names when multiple methods match.
    pub fn shape_for_params(
        &self,
        m: &mut Machine,
        class: u64,
        name: &str,
        param_type_names: &[String],
    ) -> Res<Option<(bool, String)>> {
        self.shape_with_methods(m, class, name, param_type_names, None)
    }

    /// Resolve against a snapshot taken from this exact guest class. If
    /// unavailable (e.g. an inflated type), enumerate the class as usual.
    pub fn shape_with_methods(
        &self,
        m: &mut Machine,
        class: u64,
        name: &str,
        param_type_names: &[String],
        snapshot: Option<&[MethodInfo]>,
    ) -> Res<Option<(bool, String)>> {
        let arity = param_type_names.len();
        if m.has_export("il2cpp_class_get_methods")
            && m.has_export("il2cpp_method_get_name")
            && m.has_export("il2cpp_method_get_param_count")
            && m.has_export("il2cpp_method_get_param")
        {
            let fresh;
            let methods = if let Some(methods) = snapshot {
                methods
            } else {
                fresh = self.methods(m, class)?;
                &fresh
            };
            let mut candidates: Vec<&MethodInfo> = methods
                .iter()
                .filter(|meth| meth.name == name && meth.param_count as usize == arity)
                .collect();
            if candidates.len() > 1 {
                for meth in &candidates {
                    let mut all_match = true;
                    for (&pt, expected) in meth.param_types.iter().zip(param_type_names) {
                        let actual = self.type_name(m, pt)?;
                        if !param_type_matches(&actual, expected) {
                            all_match = false;
                            break;
                        }
                    }
                    if all_match {
                        let result = self.type_name(m, meth.return_type)?;
                        return Ok(Some((meth.flags & 0x10 != 0, result)));
                    }
                }
            } else if let Some(meth) = candidates.pop() {
                let result = self.type_name(m, meth.return_type)?;
                return Ok(Some((meth.flags & 0x10 != 0, result)));
            }
        }
        self.shape(m, class, name, arity as u64)
    }

    pub fn new_object(&self, m: &mut Machine, class: u64) -> Res<u64> {
        export(m, "il2cpp_object_new", &[class])
    }

    pub fn class_name(&self, m: &mut Machine, class: u64) -> Res<String> {
        let ptr = export(m, "il2cpp_class_get_name", &[class])?;
        if ptr == 0 {
            return Ok(String::new());
        }
        m.cstr(ptr)
    }

    pub fn class_namespace(&self, m: &mut Machine, class: u64) -> Res<String> {
        let ptr = export(m, "il2cpp_class_get_namespace", &[class])?;
        if ptr == 0 {
            return Ok(String::new());
        }
        m.cstr(ptr)
    }

    /// Full CLR-style name (`Namespace.Outer+Inner`).
    pub fn class_full_name(&self, m: &mut Machine, class: u64) -> Res<String> {
        let mut chain = Vec::new();
        let mut cur = class;
        for _ in 0..32 {
            chain.push((self.class_namespace(m, cur)?, self.class_name(m, cur)?));
            match self.class_declaring_type(m, cur)? {
                Some(outer) if outer != cur => cur = outer,
                _ => break,
            }
        }
        chain.reverse();
        let mut out = String::new();
        for (i, (ns, name)) in chain.into_iter().enumerate() {
            if i == 0 {
                if !ns.is_empty() {
                    out.push_str(&ns);
                    out.push('.');
                }
                out.push_str(&name);
            } else {
                out.push('+');
                out.push_str(&name);
            }
        }
        Ok(out)
    }

    pub fn class_parent(&self, m: &mut Machine, class: u64) -> Res<Option<u64>> {
        let parent = export(m, "il2cpp_class_get_parent", &[class])?;
        Ok((parent != 0).then_some(parent))
    }

    pub fn class_declaring_type(&self, m: &mut Machine, class: u64) -> Res<Option<u64>> {
        if !m.has_export("il2cpp_class_get_declaring_type") {
            return Ok(None);
        }
        let outer = export(m, "il2cpp_class_get_declaring_type", &[class])?;
        Ok((outer != 0).then_some(outer))
    }

    pub fn class_image(&self, m: &mut Machine, class: u64) -> Res<u64> {
        export(m, "il2cpp_class_get_image", &[class])
    }

    pub fn class_flags(&self, m: &mut Machine, class: u64) -> Res<u32> {
        Ok(export(m, "il2cpp_class_get_flags", &[class])? as u32)
    }

    pub fn class_is_valuetype(&self, m: &mut Machine, class: u64) -> Res<bool> {
        Ok(export(m, "il2cpp_class_is_valuetype", &[class])? & 0xff != 0)
    }

    pub fn class_is_enum(&self, m: &mut Machine, class: u64) -> Res<bool> {
        Ok(export(m, "il2cpp_class_is_enum", &[class])? & 0xff != 0)
    }

    pub fn class_is_interface(&self, m: &mut Machine, class: u64) -> Res<bool> {
        if !m.has_export("il2cpp_class_is_interface") {
            return Ok(self.class_flags(m, class)? & 0x20 != 0);
        }
        Ok(export(m, "il2cpp_class_is_interface", &[class])? & 0xff != 0)
    }

    pub fn class_enum_basetype(&self, m: &mut Machine, class: u64) -> Res<Option<u64>> {
        if !m.has_export("il2cpp_class_enum_basetype") {
            return Ok(None);
        }
        let ty = export(m, "il2cpp_class_enum_basetype", &[class])?;
        Ok((ty != 0).then_some(ty))
    }

    pub fn class_is_assignable_from(
        &self,
        m: &mut Machine,
        class: u64,
        other: u64,
    ) -> Res<bool> {
        Ok(export(m, "il2cpp_class_is_assignable_from", &[class, other])? & 0xff != 0)
    }

    pub fn class_interfaces(&self, m: &mut Machine, class: u64) -> Res<Vec<u64>> {
        if !m.has_export("il2cpp_class_get_interfaces") {
            return Ok(vec![]);
        }
        let cursor = m.alloc(8)?;
        let mut out = vec![];
        loop {
            let iface = export(m, "il2cpp_class_get_interfaces", &[class, cursor])?;
            if iface == 0 {
                break;
            }
            out.push(iface);
        }
        m.dealloc(cursor);
        Ok(out)
    }

    pub fn class_instance_size(&self, m: &mut Machine, class: u64) -> Res<u32> {
        Ok(export(m, "il2cpp_class_instance_size", &[class])? as u32)
    }

    pub fn class_value_size(&self, m: &mut Machine, class: u64) -> Res<(u32, u32)> {
        let align = m.alloc(4)?;
        let size = export(m, "il2cpp_class_value_size", &[class, align])? as u32;
        let alignment = m.r32(align)?;
        m.dealloc(align);
        Ok((size, alignment))
    }

    pub fn class_type(&self, m: &mut Machine, class: u64) -> Res<u64> {
        export(m, "il2cpp_class_get_type", &[class])
    }

    pub fn class_from_type(&self, m: &mut Machine, ty: u64) -> Res<u64> {
        if m.has_export("il2cpp_class_from_type") {
            export(m, "il2cpp_class_from_type", &[ty])
        } else {
            export(m, "il2cpp_class_from_il2cpp_type", &[ty])
        }
    }

    /// Resolves a guest `System.Type` (`Il2CppReflectionType*`) to its `Il2CppClass*`.
    pub fn class_from_system_type(&self, m: &mut Machine, type_obj: u64) -> Res<Option<u64>> {
        if type_obj == 0 {
            return Ok(None);
        }
        if m.has_export("il2cpp_class_from_system_type") {
            let class = export(m, "il2cpp_class_from_system_type", &[type_obj])?;
            return Ok((class != 0).then_some(class));
        }
        // Fallback: `Il2CppReflectionType` stores `const Il2CppType* type` right
        // after the object header (`_impl` / `type` field).
        let header = self.object_header_size(m)?;
        let il2cpp_type = m.r64(type_obj + header)?;
        if il2cpp_type == 0 {
            return Ok(None);
        }
        let class = self.class_from_type(m, il2cpp_type)?;
        Ok((class != 0).then_some(class))
    }

    /// Inflated generic parents are absent from the image class list.
    /// Ask the player for their runtime argument types without relying on
    /// version-specific Il2CppClass or Il2CppGenericClass offsets.
    pub fn generic_arguments(&self, m: &mut Machine, class: u64) -> Res<Option<Vec<u64>>> {
        if !m.has_export("il2cpp_class_is_inflated")
            || export(m, "il2cpp_class_is_inflated", &[class])? & 0xff == 0
        {
            return Ok(None);
        }
        self.reflected_arguments(m, class).map(Some)
    }

    /// System.Type.GetGenericArguments returns the parameter types in
    /// declaration order on a definition and concrete arguments on an instance.
    pub fn reflected_arguments(&self, m: &mut Machine, class: u64) -> Res<Vec<u64>> {
        let obj = self.type_object(m, class)?;
        if obj == 0 {
            return bad("IL2CPP generic class lacks a reflection type");
        }
        let runtime_type = self.class_of(m, obj)?;
        let Some(method) = self.method_in_hierarchy(m, runtime_type, "GetGenericArguments", 0)? else {
            return bad("guest runtime lacks Type.GetGenericArguments");
        };
        let array = match self.invoke(m, method, obj, &[])? {
            Outcome::Returned(array) if array != 0 => array,
            Outcome::Returned(_) => return bad("GetGenericArguments returned null"),
            Outcome::Threw {class,message} => return bad(format!("GetGenericArguments: {class}: {message}")),
        };
        let root = self.retain(m, array)?;
        let result = (|| {
            let (start, count, width) = self.array(m, array)?;
            if width != 8 || count > 0xffff {return bad("invalid guest System.Type[]");}
            let mut types = Vec::with_capacity(count as usize);
            for i in 0..count {
                let value = m.r64(start + i*8)?;
                let Some(arg) = self.class_from_system_type(m,value)? else {
                    return bad("null System.Type generic argument");
                };
                types.push(self.class_type(m,arg)?);
            }
            Ok(types)
        })();
        self.release(m,root)?;
        result
    }

    pub fn class_element_class(&self, m: &mut Machine, class: u64) -> Res<u64> {
        export(m, "il2cpp_class_get_element_class", &[class])
    }

    pub fn array_class(&self, m: &mut Machine, element_class: u64, rank: u32) -> Res<u64> {
        export(m, "il2cpp_array_class_get", &[element_class, u64::from(rank)])
    }

    pub fn type_name(&self, m: &mut Machine, ty: u64) -> Res<String> {
        let ptr = export(m, "il2cpp_type_get_name", &[ty])?;
        if ptr == 0 {
            return Ok(String::new());
        }
        let text = m.cstr(ptr)?;
        if m.has_export("il2cpp_free") {
            export(m, "il2cpp_free", &[ptr])?;
        }
        Ok(text)
    }

    /// The ECMA-335 `Il2CppTypeEnum` tag (`ELEMENT_TYPE_*`) of `ty`.
    pub fn type_kind(&self, m: &mut Machine, ty: u64) -> Res<u32> {
        Ok(export(m, "il2cpp_type_get_type", &[ty])? as u32)
    }

    pub fn type_is_byref(&self, m: &mut Machine, ty: u64) -> Res<bool> {
        Ok(export(m, "il2cpp_type_is_byref", &[ty])? & 0xff != 0)
    }

    pub fn type_class_or_element_class(&self, m: &mut Machine, ty: u64) -> Res<u64> {
        if m.has_export("il2cpp_type_get_class_or_element_class") {
            export(m, "il2cpp_type_get_class_or_element_class", &[ty])
        } else {
            self.class_from_type(m, ty)
        }
    }

    /// All fields declared directly on `class`.
    pub fn fields(&self, m: &mut Machine, class: u64) -> Res<Vec<FieldInfo>> {
        let cursor = m.alloc(8)?;
        let mut out = vec![];
        loop {
            let field = export(m, "il2cpp_class_get_fields", &[class, cursor])?;
            if field == 0 {
                break;
            }
            let name_ptr = export(m, "il2cpp_field_get_name", &[field])?;
            let name = if name_ptr == 0 {
                String::new()
            } else {
                m.cstr(name_ptr)?
            };
            let ty = export(m, "il2cpp_field_get_type", &[field])?;
            let flags = export(m, "il2cpp_field_get_flags", &[field])? as u32;
            let offset = export(m, "il2cpp_field_get_offset", &[field])? as u32;
            out.push(FieldInfo {
                ptr: field,
                name,
                ty,
                flags,
                offset,
            });
        }
        m.dealloc(cursor);
        Ok(out)
    }

    /// All methods declared directly on `class`.
    pub fn methods(&self, m: &mut Machine, class: u64) -> Res<Vec<MethodInfo>> {
        let cursor = m.alloc(8)?;
        let mut out = vec![];
        loop {
            let method = export(m, "il2cpp_class_get_methods", &[class, cursor])?;
            if method == 0 {
                break;
            }
            let name_ptr = export(m, "il2cpp_method_get_name", &[method])?;
            let name = if name_ptr == 0 {
                String::new()
            } else {
                m.cstr(name_ptr)?
            };
            let flags = export(m, "il2cpp_method_get_flags", &[method, 0])? as u32;
            let param_count = export(m, "il2cpp_method_get_param_count", &[method])? as u32;
            let return_type = export(m, "il2cpp_method_get_return_type", &[method])?;
            let mut param_types = Vec::with_capacity(param_count as usize);
            for i in 0..param_count {
                param_types.push(export(m, "il2cpp_method_get_param", &[method, u64::from(i)])?);
            }
            out.push(MethodInfo {
                ptr: method,
                name,
                flags,
                param_count,
                return_type,
                param_types,
            });
        }
        m.dealloc(cursor);
        Ok(out)
    }

    /// Nested classes with their simple names, in declaration order.
    pub fn nested(&self, m: &mut Machine, class: u64) -> Res<Vec<(String, u64)>> {
        let cursor = m.alloc(8)?;
        let mut out = vec![];
        loop {
            let nested = export(m, "il2cpp_class_get_nested_types", &[class, cursor])?;
            if nested == 0 {
                break;
            }
            let name = export(m, "il2cpp_class_get_name", &[nested])?;
            out.push((m.cstr(name)?, nested));
        }
        m.dealloc(cursor);
        Ok(out)
    }

    /// The `System.Type` object of a class; the runtime keeps it alive.
    pub fn type_object(&self, m: &mut Machine, class: u64) -> Res<u64> {
        let ty = export(m, "il2cpp_class_get_type", &[class])?;
        export(m, "il2cpp_type_get_object", &[ty])
    }

    pub fn class_of(&self, m: &mut Machine, object: u64) -> Res<u64> {
        export(m, "il2cpp_object_get_class", &[object])
    }

    pub fn object_header_size(&self, m: &mut Machine) -> Res<u64> {
        Ok(export(m, "il2cpp_object_header_size", &[])? & 0xffff_ffff)
    }

    /// A field's offset from the start of a boxed object, or `None` when absent.
    pub fn field_offset_opt(&self, m: &mut Machine, class: u64, name: &str) -> Res<Option<u64>> {
        let text = m.new_cstr(name)?;
        let field = export(m, "il2cpp_class_get_field_from_name", &[class, text])?;
        m.dealloc(text);
        if field == 0 {
            return Ok(None);
        }
        Ok(Some(export(m, "il2cpp_field_get_offset", &[field])? & 0xffff_ffff))
    }

    /// A field's offset from the start of a boxed object.
    pub fn field_offset(&self, m: &mut Machine, class: u64, name: &str) -> Res<u64> {
        match self.field_offset_opt(m, class, name)? {
            Some(offset) => Ok(offset),
            None => bad(format!("guest class has no field {name}")),
        }
    }

    /// A field's offset within a value type stored without its box.
    pub fn value_offset(&self, m: &mut Machine, class: u64, name: &str) -> Res<u64> {
        let header = self.object_header_size(m)?;
        match self.field_offset(m, class, name)?.checked_sub(header) {
            Some(offset) => Ok(offset),
            None => bad(format!("guest field {name} lies in the object header")),
        }
    }

    /// Boxes `bytes` into a new guest heap object of value-type `class`.
    pub fn box_value(&self, m: &mut Machine, class: u64, bytes: &[u8]) -> Res<u64> {
        let buf = m.alloc(bytes.len().max(8) as u64)?;
        if !bytes.is_empty() {
            m.write(buf, bytes)?;
        }
        let boxed = export(m, "il2cpp_value_box", &[class, buf])?;
        m.dealloc(buf);
        Ok(boxed)
    }

    /// Pointer to the unboxed payload of a boxed value-type guest object.
    pub fn unbox(&self, m: &mut Machine, object: u64) -> Res<u64> {
        export(m, "il2cpp_object_unbox", &[object])
    }

    pub fn new_array(&self, m: &mut Machine, element: u64, length: u64) -> Res<u64> {
        export(m, "il2cpp_array_new", &[element, length])
    }

    /// Allocate a zero-based rectangular array. NewFull takes an array class
    /// (unlike New), and two vectors of native-sized integers.
    pub fn new_rect_array(&self, m: &mut Machine, element: u64, dims: &[usize]) -> Res<u64> {
        let rank = dims.len();
        if !(2..=32).contains(&rank)
            || dims.iter().any(|&d| d > i32::MAX as usize)
            || dims.iter().try_fold(1usize, |a, &d| a.checked_mul(d))
                .is_none_or(|n| n > i32::MAX as usize)
        {
            return Err(crate::Stop::Error("invalid rectangular array extent".into()));
        }
        let class = self.array_class(m, element, rank as u32)?;
        if class == 0 {
            return Err(crate::Stop::Error("guest rectangular class missing".into()));
        }
        let lengths = m.alloc(rank as u64 * 16)?;
        let lower = lengths + rank as u64 * 8;
        let result = (|| {
            for (i, &d) in dims.iter().enumerate() {
                m.w64(lengths + 8 * i as u64, d as u64)?;
                m.w64(lower + 8 * i as u64, 0)?;
            }
            export(m, "il2cpp_array_new_full", &[class, lengths, lower])
        })();
        m.dealloc(lengths);
        result
    }

    /// x64 Il2CppArrayBounds contains a size_t length, int32 lower bound
    /// and padding. The position of the bounds pointer comes from the image.
    pub fn rect_dims(&self, m: &mut Machine, array: u64, rank: usize, count: u64) -> Res<Vec<usize>> {
        let class = self.class_of(m, array)?;
        if !(2..=32).contains(&rank)
            || export(m, "il2cpp_class_get_rank", &[class])? as u32 != rank as u32
        {
            return Err(crate::Stop::Error("wrong rectangular array rank".into()));
        }
        let offset = export(m, "il2cpp_offset_of_array_bounds_in_array_object_header", &[])? as u32;
        let bounds = m.r64(array.checked_add(offset.into())
            .ok_or_else(|| crate::Stop::Error("invalid array header".into()))?)?;
        if bounds == 0 || bounds.checked_add(16 * rank as u64).is_none() {
            return Err(crate::Stop::Error("invalid array bounds pointer".into()));
        }
        let mut dims = Vec::with_capacity(rank);
        let mut product = 1u64;
        for i in 0..rank as u64 {
            let length = m.r64(bounds + 16 * i)?;
            if length > i32::MAX as u64 || m.r32(bounds + 16 * i + 8)? != 0 {
                return Err(crate::Stop::Error("unsupported array dimension or lower bound".into()));
            }
            product = product.checked_mul(length)
                .ok_or_else(|| crate::Stop::Error("array dimension overflow".into()))?;
            dims.push(length as usize);
        }
        if product != count {
            return Err(crate::Stop::Error("rectangular array count mismatch".into()));
        }
        Ok(dims)
    }

    /// Address of the first element, element count and element size.
    pub fn array(&self, m: &mut Machine, array: u64) -> Res<(u64, u64, u64)> {
        let class = self.class_of(m, array)?;
        let size = export(m, "il2cpp_array_element_size", &[class])? & 0xffff_ffff;
        let length = export(m, "il2cpp_array_length", &[array])? & 0xffff_ffff;
        let header = export(m, "il2cpp_array_object_header_size", &[])? & 0xffff_ffff;
        Ok((array + header, length, size))
    }

    /// Stores a reference inside `owner` so that the collector sees it.
    pub fn set_reference(&self, m: &mut Machine, owner: u64, slot: u64, value: u64) -> Res<()> {
        export(m, "il2cpp_gc_wbarrier_set_field", &[owner, slot, value]).map(drop)
    }

    /// Keeps an object the host remembers alive: the collector scans guest
    /// stacks, not host variables.
    pub fn retain(&self, m: &mut Machine, object: u64) -> Res<Handle> {
        // 32 bits wide until Unity 2023, a pointer since.
        Ok(Handle(export(m, "il2cpp_gchandle_new", &[object, 0])?))
    }

    /// Non-resurrecting weak reference, used by native controls pointing back
    /// to their managed owner. Release even if the target has been collected.
    pub fn weak(&self, m: &mut Machine, object: u64) -> Res<Handle> {
        Ok(Handle(export(m, "il2cpp_gchandle_new_weakref", &[object, 0])?))
    }

    pub fn target(&self, m: &mut Machine, handle: Handle) -> Res<u64> {
        export(m, "il2cpp_gchandle_get_target", &[handle.0])
    }

    pub fn release(&self, m: &mut Machine, handle: Handle) -> Res<()> {
        export(m, "il2cpp_gchandle_free", &[handle.0]).map(drop)
    }

    /// Invokes a delegate that takes no arguments.
    pub fn invoke_delegate(&self, m: &mut Machine, delegate: u64) -> Res<Outcome> {
        let class = self.class_of(m, delegate)?;
        let name = m.new_cstr("Invoke")?;
        let method = export(m, "il2cpp_class_get_method_from_name", &[class, name, 0])?;
        m.dealloc(name);
        if method == 0 {
            return bad("guest delegate without a parameterless Invoke");
        }
        self.invoke(m, method, delegate, &[])
    }

    /// Constructs a guest managed exception from namespace, class name and message.
    /// Searches loaded images for `(ns, name)` first and falls back to `corlib`.
    pub fn exception_from_name_msg(
        &self,
        m: &mut Machine,
        ns: &str,
        name: &str,
        message: &str,
    ) -> Res<u64> {
        let image = if ns != "System" && m.has_export("il2cpp_class_get_image") {
            let Some(cls) = self.class(m, ns, name)? else {
                // A stripped exception is not defined in corlib either.
                // Let the caller choose the managed exception fallback.
                return Ok(0);
            };
            self.class_image(m, cls)?
        } else {
            export(m, "il2cpp_get_corlib", &[])?
        };
        let (ns_ptr, name_ptr, msg_ptr) = (m.new_cstr(ns)?, m.new_cstr(name)?, m.new_cstr(message)?);
        let exc = export(
            m,
            "il2cpp_exception_from_name_msg",
            &[image, ns_ptr, name_ptr, msg_ptr],
        )?;
        m.dealloc(ns_ptr);
        m.dealloc(name_ptr);
        m.dealloc(msg_ptr);
        Ok(exc)
    }

    /// Transfers control from a paused import stub into `il2cpp_raise_exception`
    /// as a Win64 tail call so SEH/C++ unwinding walks straight into the guest
    /// caller's `try/catch` or `il2cpp_runtime_invoke`'s catch handler.
    pub fn tail_raise_exception(&self, m: &mut Machine, exception: u64) -> Res<crate::Out> {
        let raise = Self::export_addr(m, "il2cpp_raise_exception")?;
        m.set(1, exception);
        m.vm.cpu.write_pc(raise);
        Ok(crate::Out::Jumped)
    }

    /// The text of an exception, with its stack trace when it has one.
    pub fn exception_text(&self, m: &mut Machine, exception: u64) -> Res<String> {
        let text = m.alloc(4096)?;
        let result = (|| {
            let mut out = String::new();
            let mut current = exception;
            let mut seen = Vec::new();
            while current != 0 && seen.len() < 8 && !seen.contains(&current) {
                seen.push(current);
                export(m, "il2cpp_format_exception", &[current, text, 4096])?;
                if current != exception {
                    out.push_str("\n  caused by: ");
                }
                out.push_str(&m.cstr(text)?);
                if m.has_export("il2cpp_format_stack_trace") {
                    m.write(text, &[0])?;
                    export(m, "il2cpp_format_stack_trace", &[current, text, 4096])?;
                    let trace = m.cstr(text)?;
                    if !trace.trim().is_empty() {
                        out.push('\n');
                        out.push_str(trace.trim_end());
                    }
                }
                if !m.has_export("il2cpp_class_get_field_from_name")
                    || !m.has_export("il2cpp_field_get_offset")
                    || !m.has_export("il2cpp_object_get_class")
                {
                    break;
                }
                let class = export(m, "il2cpp_object_get_class", &[current])?;
                let Some(offset) = self.field_offset_opt(m, class, "_innerException")? else {
                    break;
                };
                current = m.r64(current.checked_add(offset)
                    .ok_or_else(|| crate::Stop::Error("invalid exception field".into()))?)?;
            }
            Ok(out)
        })();
        m.dealloc(text);
        result
    }

    pub fn new_string(&self, m: &mut Machine, text: &str) -> Res<u64> {
        let units = m.new_wstr(text)?;
        let s = export(
            m,
            "il2cpp_string_new_utf16",
            &[units, text.encode_utf16().count() as u64],
        )?;
        m.dealloc(units);
        Ok(s)
    }

    pub fn string(&self, m: &mut Machine, s: u64) -> Res<String> {
        let length = export(m, "il2cpp_string_length", &[s])? as u32 as usize;
        let chars = export(m, "il2cpp_string_chars", &[s])?;
        let units: Vec<u16> = m
            .read(chars, 2 * length)?
            .chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect();
        Ok(String::from_utf16_lossy(&units))
    }
}

fn export(m: &mut Machine, name: &str, args: &[u64]) -> Res<u64> {
    m.call(Il2Cpp::export_addr(m, name)?, args).map_err(|err| match err {
        crate::Stop::Error(detail) => crate::Stop::Error(format!("{name}({args:x?}): {detail}")),
        crate::Stop::Jumped => crate::Stop::Jumped,
    })
}

fn param_type_matches(actual: &str, expected: &str) -> bool {
    if actual == expected {
        return true;
    }
    actual.replace('/', "+") == expected.replace('/', "+")
}
