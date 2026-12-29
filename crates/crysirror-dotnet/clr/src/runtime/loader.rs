use super::*;
impl Runtime {
    pub(crate) fn is_vector_type(&self, ty: &TypeHandle) -> bool {
        matches!(
            self.compound_elements.get(ty),
            Some((_, CompoundTypeKind::Vector))
        )
    }

    pub(crate) fn builtin_type(&mut self, name: &str) -> TypeHandle {
        let token = if let Some(t) = self.builtins.get(name) {
            *t
        } else {
            let t = self.next_builtin;
            self.next_builtin += 1;
            self.builtins.insert(name.into(), t);
            self.builtin_names.insert(t, name.into());
            t
        };
        TypeHandle::builtin(token)
    }
    pub(super) fn compound_type(
        &mut self,
        element: TypeHandle,
        kind: CompoundTypeKind,
    ) -> Result<TypeHandle> {
        self.check_type_nesting(&element, 1)?;
        let key = (element.clone(), kind);
        if let Some(ty) = self.compound_types.get(&key) {
            return Ok(ty.clone());
        }
        let suffix = match kind {
            CompoundTypeKind::Vector => "[]".into(),
            CompoundTypeKind::Array(1) => "[*]".into(),
            CompoundTypeKind::Array(rank) if (2..=32).contains(&rank) => {
                format!("[{}]", ",".repeat(rank - 1))
            }
            CompoundTypeKind::Array(rank) => {
                return Err(Error::Unsupported(format!(
                    "array rank {rank}; supported range is 1..=32"
                )))
            }
            CompoundTypeKind::ByRef => "&".into(),
            CompoundTypeKind::Pointer => "*".into(),
        };
        let name = format!("{}{suffix}", self.type_name(&element)?);
        // Display names intentionally do not participate in identity. The same
        // namespace/type name can originate in different versions or signers.
        let token = self.next_builtin;
        self.next_builtin = token
            .checked_add(1)
            .ok_or_else(|| Error::TypeLoad("intrinsic type identity space exhausted".into()))?;
        let ty = TypeHandle::builtin(token);
        self.builtin_names.insert(token, (name).into());
        if let CompoundTypeKind::Vector | CompoundTypeKind::Array(_) = kind {
            let rank = match kind {
                CompoundTypeKind::Array(rank) => rank,
                _ => 1,
            };
            self.array_types.insert(ty.clone(), (element, rank));
        }
        self.compound_types.insert(key.clone(), ty.clone());
        self.compound_elements.insert(ty.clone(), key);
        Ok(ty)
    }
    pub fn type_name(&self, ty: &TypeHandle) -> Result<String> {
        if let Some(parameter) = self.generic_parameter_info(ty)? {
            return Ok(parameter.name);
        }
        let name = if ty.is_builtin() {
            self.builtin_names
                .get(&ty.token)
                .cloned()
                .ok_or_else(|| Error::TypeLoad(format!("unknown built-in type {}", ty.token)))?
        } else {
            (self.assembly(ty.assembly)?.type_name(ty.token)?).into()
        };
        if ty.generic_args.is_empty() {
            Ok((name).into())
        } else {
            Ok(format!(
                "{}[{}]",
                name,
                ty.generic_args
                    .iter()
                    .map(|t| self.type_name(t))
                    .collect::<Result<Vec<_>>>()?
                    .join(",")
            ))
        }
    }
    #[inline]
    pub(crate) fn base_type_name(&self, ty: &TypeHandle) -> Result<crate::value::TypeName> {
        // An intrinsic (builtin) generic parameter identity is registered in
        // `builtin_names` under its parameter name, so only metadata generic
        // parameters need the parameter lookup.
        if !ty.is_builtin() && ty.token >> 24 == 0x2a {
            if let Some(parameter) = self.generic_parameter_info(ty)? {
                return Ok(parameter.name.into());
            }
        }
        if ty.is_builtin() {
            self.builtin_names
                .get(&ty.token)
                .cloned()
                .ok_or_else(|| Error::TypeLoad("unknown builtin".into()))
        } else {
            self.assembly(ty.assembly)?.type_name_shared(ty.token).map(Into::into)
        }
    }
    pub fn find_type(&self, assembly: usize, name: &str) -> Result<TypeHandle> {
        let a = self.assembly(assembly)?;
        a.type_def_by_name(name)
            .map(|t| TypeHandle::new(assembly, t))
            .ok_or_else(|| Error::TypeLoad(format!("{name} in {}", a.name)))
    }
    pub fn find_method(
        &self,
        assembly: usize,
        type_name: &str,
        name: &str,
        param_count: usize,
    ) -> Result<MethodHandle> {
        let ty = self.find_type(assembly, type_name)?;
        let a = self.assembly(assembly)?;
        let def = a.type_def(ty.token)?;
        let found = def
            .methods
            .iter()
            .filter_map(|t| a.method(*t).ok())
            .filter(|m| m.name == name && m.signature.params.len() == param_count)
            .collect::<Vec<_>>();
        match found.as_slice() {
            [m] => Ok(MethodHandle::new(assembly, m.token)),
            [] => Err(Error::MissingMethod(format!(
                "{type_name}::{name}/{param_count}"
            ))),
            _ => Err(Error::MissingMethod(format!(
                "ambiguous overload {type_name}::{name}; use find_method_by_signature"
            ))),
        }
    }
    pub fn find_method_by_signature(
        &mut self,
        ty: &TypeHandle,
        name: &str,
        parameters: &[TypeHandle],
    ) -> Result<MethodHandle> {
        let mark = self.transient_roots.len();
        self.transient_roots.push(Value::Token(RuntimeToken::Type(ty.clone().into())));
        self.transient_roots.extend(parameters.iter().cloned().map(|ty| Value::Token(RuntimeToken::Type(ty.into()))));
        let result = self.find_method_by_signature_rooted(ty, name, parameters);
        self.transient_roots.truncate(mark);
        result
    }
    fn find_method_by_signature_rooted(
        &mut self,
        ty: &TypeHandle,
        name: &str,
        parameters: &[TypeHandle],
    ) -> Result<MethodHandle> {
        if ty.is_builtin() {
            return Err(Error::MissingMethod(
                "builtin methods require a member reference".into(),
            ));
        }
        let methods = self
            .assembly(ty.assembly)?
            .type_def(ty.token)?
            .methods
            .clone();
        for token in methods {
            let m = self.assembly(ty.assembly)?.method(token)?.clone();
            if m.name != name
                || m.signature.generic_arity != 0
                || m.signature.params.len() != parameters.len()
            {
                continue;
            }
            let sig = m
                .signature
                .params
                .iter()
                .map(|s| self.resolve_sig(ty.assembly, s, &ty.generic_args, &[]))
                .collect::<Result<Vec<_>>>()?;
            if sig == parameters {
                return Ok(MethodHandle {
                    assembly: ty.assembly,
                    token,
                    type_args: (ty.generic_args.clone()).into(),
                    method_args: (vec![]).into(),
                });
            }
        }
        Err(Error::MissingMethod(format!(
            "{}::{name}",
            self.type_name(ty)?
        )))
    }
    /// Resolve a metadata token in its declaring assembly and generic context.
    pub fn resolve_type(
        &mut self,
        a: usize,
        token: u32,
        ta: &[TypeHandle],
        ma: &[TypeHandle],
    ) -> Result<TypeHandle> {
        let key = (a, token, ta.to_vec(), ma.to_vec());
        if let Some(ty) = self.resolved_types.get(&key) {
            return Ok(ty.clone());
        }
        let ty = self.resolve_type_depth(a, token, ta, ma, 0)?;
        if self.binding_frozen {
            self.resolved_types.insert(key, ty.clone());
        }
        Ok(ty)
    }
    fn resolve_type_depth(
        &mut self,
        a: usize,
        token: u32,
        ta: &[TypeHandle],
        ma: &[TypeHandle],
        depth: usize,
    ) -> Result<TypeHandle> {
        if depth > 128 {
            return Err(Error::TypeLoad("cyclic type resolution".into()));
        }
        // Only Rust-created intrinsic descriptors use the impossible guest
        // assembly index. Their Class/GenericInst tokens name registered
        // intrinsic types, not rows in a guest metadata image.
        if a == usize::MAX && self.builtin_names.contains_key(&token) {
            return Ok(TypeHandle::builtin(token));
        }
        match token >> 24 {
            2 => {
                self.assembly(a)?.type_def(token)?;
                if self.corlib_il == Some(a) {
                    let name = self.assembly(a)?.type_name(token)?;
                    if !self.corlib_il_allowed(&name) {
                        return Ok(self.builtin_type(&name));
                    }
                }
                Ok(TypeHandle::new(a, token))
            }
            1 => {
                let index = (token & 0xffffff)
                    .checked_sub(1)
                    .ok_or_else(|| invalid("zero TypeRef"))? as usize;
                let tr = self
                    .assembly(a)?
                    .type_refs
                    .get(index)
                    .cloned()
                    .ok_or_else(|| invalid("invalid TypeRef"))?;
                let name = self.assembly(a)?.type_name(token)?;
                match tr.scope >> 24 {
                    0x23 => {
                        let binding = self.resolve_execution_assembly_reference(a, tr.scope)?;
                        self.type_from_assembly_binding(
                            binding,
                            &name,
                            &mut HashSet::default(),
                            depth + 1,
                        )
                    }
                    0x01 => {
                        if !tr.namespace.is_empty() {
                            return Err(Error::BadImage(
                                "a nested TypeRef must not declare a namespace".into(),
                            ));
                        }
                        let parent = self.resolve_type_depth(a, tr.scope, ta, ma, depth + 1)?;
                        self.resolve_nested_type(&parent, &tr.name)
                    }
                    0x00 if tr.scope == 1 => self.find_type(a, &name),
                    0x00 if tr.scope == 0 => {
                        // ECMA-335 II.22.38: a null ResolutionScope resolves
                        // through this assembly's ExportedType manifest.
                        let source = self.assembly(a)?;
                        let mut exported = false;
                        for export in &source.exported_types {
                            if source.exported_type_name(export.token)? == name {
                                exported = true;
                                break;
                            }
                        }
                        if !exported {
                            return Err(Error::TypeLoad(format!(
                                "null-scope TypeRef '{name}' has no matching ExportedType record"
                            )));
                        }
                        self.resolve_named_type(a, &name)
                    }
                    0x1a => {
                        let index = (tr.scope & 0x00ff_ffff)
                            .checked_sub(1)
                            .ok_or_else(|| Error::BadImage("null ModuleRef scope".into()))?
                            as usize;
                        let module = self
                            .assembly(a)?
                            .module_refs
                            .get(index)
                            .ok_or_else(|| Error::BadImage("invalid ModuleRef scope".into()))?;
                        Err(Error::Unsupported(format!(
                            "TypeRef '{name}' names module '{module}' in the same assembly; multi-module assembly loading is not implemented",
                        )))
                    }
                    _ => Err(Error::BadImage(format!(
                        "invalid TypeRef resolution scope 0x{:08x}",
                        tr.scope
                    ))),
                }
            }
            27 => {
                let idx = (token & 0xffffff).wrapping_sub(1) as usize;
                let sig = self
                    .assembly(a)?
                    .type_specs
                    .get(idx)
                    .cloned()
                    .ok_or_else(|| invalid("bad TypeSpec"))?;
                self.resolve_sig(a, &sig, ta, ma)
            }
            _ => Err(invalid(format!("invalid type token {token:08x}"))),
        }
    }
    pub(crate) fn resolve_sig(
        &mut self,
        a: usize,
        s: &TypeSig,
        ta: &[TypeHandle],
        ma: &[TypeHandle],
    ) -> Result<TypeHandle> {
        let primitive = match s {
            TypeSig::Void => Some(1),
            TypeSig::Bool => Some(2),
            TypeSig::Char => Some(3),
            TypeSig::I1 => Some(4),
            TypeSig::U1 => Some(5),
            TypeSig::I2 => Some(6),
            TypeSig::U2 => Some(7),
            TypeSig::I4 => Some(8),
            TypeSig::U4 => Some(9),
            TypeSig::I8 => Some(10),
            TypeSig::U8 => Some(11),
            TypeSig::R4 => Some(12),
            TypeSig::R8 => Some(13),
            TypeSig::String => Some(14),
            TypeSig::I => Some(24),
            TypeSig::U => Some(25),
            TypeSig::Object => Some(28),
            _ => None,
        };
        if let Some(p) = primitive {
            return Ok(TypeHandle::builtin(p));
        }
        match s {
            TypeSig::Class(t) | TypeSig::ValueType(t) => self.resolve_type(a, *t, &[], ma),
            TypeSig::Var(i) => ta
                .get(*i as usize)
                .cloned()
                .ok_or_else(|| invalid(format!("unbound type generic !{i}"))),
            TypeSig::MVar(i) => ma
                .get(*i as usize)
                .cloned()
                .ok_or_else(|| invalid(format!("unbound method generic !!{i}"))),
            TypeSig::GenericInst { base, args, .. } => {
                let mut t = self.resolve_type(a, *base, &[], ma)?;
                t.generic_args = (args
                    .iter()
                    .map(|s| self.resolve_sig(a, s, ta, ma))
                    .collect::<Result<Vec<_>>>()?).into();
                self.validate_constructed_type(&t)?;
                Ok(t)
            }
            TypeSig::SzArray(e) | TypeSig::Array(e, _) => {
                let kind = match s {
                    TypeSig::Array(_, rank) => CompoundTypeKind::Array(*rank),
                    _ => CompoundTypeKind::Vector,
                };
                let element = self.resolve_sig(a, e, ta, ma)?;
                self.compound_type(element, kind)
            }
            TypeSig::ByRef(e) | TypeSig::Ptr(e) => {
                let t = self.resolve_sig(a, e, ta, ma)?;
                let kind = if matches!(s, TypeSig::ByRef(_)) {
                    CompoundTypeKind::ByRef
                } else {
                    CompoundTypeKind::Pointer
                };
                self.compound_type(t, kind)
            }
            TypeSig::Pinned(e) | TypeSig::Modified { ty: e, .. } => self.resolve_sig(a, e, ta, ma),
            TypeSig::FnPtr(_) => Ok(self.builtin_type("System.IntPtr")),
            TypeSig::TypedByRef => Ok(self.builtin_type("System.TypedReference")),
            _ => Err(Error::Unsupported(format!("type signature {s:?}"))),
        }
    }
    pub(crate) fn resolve_method(
        &mut self,
        a: usize,
        token: u32,
        ta: &[TypeHandle],
        ma: &[TypeHandle],
    ) -> Result<CallTarget> {
        if let Some(target) = self.async_continuation_target(a, token, ta) {
            return Ok(target);
        }
        let key = (a, token, ta.to_vec(), ma.to_vec());
        if let Some(target) = self.resolved_methods.get(&key) {
            return Ok(target.clone());
        }
        let target = self.resolve_method_uncached(a, token, ta, ma)?;
        if self.binding_frozen {
            self.resolved_methods.insert(key, target.clone());
        }
        Ok(target)
    }
    fn resolve_method_uncached(
        &mut self,
        a: usize,
        token: u32,
        ta: &[TypeHandle],
        ma: &[TypeHandle],
    ) -> Result<CallTarget> {
        match token >> 24 {
            6 if self.corlib_il == Some(a) && {
                let m = self.assembly(a)?.method(token)?;
                let owner = self.assembly(a)?.type_name(0x0200_0000 | (m.owner & 0x00ff_ffff))?;
                // Unity Mono ships an identity body for messages embedded
                // directly in mscorlib (ldarg.0; ret). Keep that exact IL,
                // without exposing any host environment operation.
                let literal_message = owner == "System.Environment"
                    && m.name == "GetResourceString"
                    && !m.signature.has_this && m.signature.generic_arity == 0
                    && m.signature.params == [TypeSig::String]
                    && m.signature.return_type == TypeSig::String
                    && m.body.as_ref().is_some_and(|body| body.code == [0x02, 0x2a]
                        && body.exception_clauses.is_empty());
                !literal_message && !self.corlib_il_allowed(&owner)
            } =>
            {
                // A core-library member outside the selected IL types is the
                // runtime's own implementation.
                let m = self.assembly(a)?.method(token)?.clone();
                let generic = self.assembly(a)?.generic_params.iter().any(|p| p.owner == m.owner);
                let owner_name = self.assembly(a)?.type_name(0x0200_0000 | (m.owner & 0x00ff_ffff))?;
                let mut owner = self.builtin_type(&owner_name);
                if generic {
                    owner.generic_args = (ta.to_vec()).into();
                }
                Ok(CallTarget::External(std::sync::Arc::new(ExternalMethod {
                    owner,
                    name: m.name.clone(),
                    signature: m.signature.clone(),
                    assembly: a,
                    method_args: vec![],
                    method_token: None,
                })))
            }
            6 => {
                let m = self.assembly(a)?.method(token)?;
                let type_args = if self
                    .assembly(a)?
                    .generic_params
                    .iter()
                    .any(|p| p.owner == m.owner)
                {
                    ta.to_vec()
                } else {
                    vec![]
                };
                Ok(CallTarget::Managed(MethodHandle {
                    assembly: a,
                    token,
                    type_args: (type_args).into(),
                    method_args: (Vec::new()).into(),
                }))
            }
            43 => {
                let index = (token & 0xffffff).wrapping_sub(1) as usize;
                let spec = self
                    .assembly(a)?
                    .method_specs
                    .get(index)
                    .cloned()
                    .ok_or_else(|| invalid("bad MethodSpec"))?;
                let args = spec
                    .args
                    .iter()
                    .map(|s| self.resolve_sig(a, s, ta, ma))
                    .collect::<Result<Vec<_>>>()?;
                match self.resolve_method(a, spec.method, ta, ma)? {
                    CallTarget::Managed(mut m) => {
                        m.method_args = (args).into();
                        self.validate_method_constraints(&m)?;
                        Ok(CallTarget::Managed(m))
                    }
                    CallTarget::External(mut e) => {
                        std::sync::Arc::make_mut(&mut e).method_args = args;
                        Ok(CallTarget::External(e))
                    }
                }
            }
            10 => {
                let member = self.assembly(a)?.member_ref(token)?.clone();
                let sig = match member.signature {
                    MemberRefSig::Method(s) => s,
                    _ => return Err(invalid("field used as method")),
                };
                if member.parent >> 24 == 6 {
                    return self.resolve_method(a, member.parent, ta, ma);
                }
                let owner = self.resolve_type(a, member.parent, ta, ma)?;
                if !owner.is_builtin() {
                    let mut sig = sig;
                    if sig.calling_convention == 5 && let Some(first) = sig.sentinel.take() {
                        sig.params.truncate(first);
                    }
                    // MemberRef overload selection uses the declaration's open
                    // signature. Closing I<T> with T=int must not merge the
                    // distinct Pick(!0) and Pick(int32) metadata slots.
                    let reference_type_context = self.reflection_type_context(
                        &TypeHandle::new(owner.assembly, owner.token),
                    )?;
                    let mut declaration_type_context = reference_type_context.clone();
                    let mut current = Some(owner.clone());
                    let mut seen = HashSet::default();
                    while let Some(t) = current {
                        if !seen.insert(t.clone()) {
                            return Err(Error::TypeLoad("cyclic method inheritance".into()));
                        }
                        if t.is_builtin() {
                            break;
                        }
                        let def = self.assembly(t.assembly)?.type_def(t.token)?.clone();
                        // Conversion operators may differ in nothing but the
                        // return type.
                        let mut other_result = None;
                        for mt in def.methods {
                            let candidate = self.assembly(t.assembly)?.method(mt)?.clone();
                            if candidate.name == member.name
                                && candidate.signature.calling_convention == sig.calling_convention
                                && candidate.signature.params.len() == sig.params.len()
                                && candidate.signature.generic_arity == sig.generic_arity
                                && candidate.signature.has_this == sig.has_this
                                && self.declaration_signatures_match(
                                    a,
                                    &sig,
                                    &reference_type_context,
                                    &MethodHandle {
                                        assembly: t.assembly,
                                        token: mt,
                                        type_args: (declaration_type_context.clone()).into(),
                                        method_args: (Vec::new()).into(),
                                    },
                                )?
                            {
                                let target = CallTarget::Managed(MethodHandle {
                                    assembly: t.assembly,
                                    token: mt,
                                    type_args: t.generic_args.clone().into(),
                                    method_args: (vec![]).into(),
                                });
                                if !member.name.starts_with("op_")
                                    || self.return_types_match(a, &sig.return_type, &reference_type_context, t.assembly, &candidate.signature.return_type, &declaration_type_context)
                                {
                                    return Ok(target);
                                }
                                other_result.get_or_insert(target);
                            }
                        }
                        if let Some(target) = other_result {
                            return Ok(target);
                        }
                        current = match def.extends {
                            Some(b) => {
                                declaration_type_context = (self.resolve_type(
                                    t.assembly, b, &declaration_type_context, &[],
                                )?.generic_args).into();
                                Some(self.resolve_type(t.assembly, b, &t.generic_args, ma)?)
                            }
                            None => None,
                        };
                    }
                    return Err(Error::MissingMethod(format!(
                        "{}::{} {:?}",
                        self.type_name(&owner)?,
                        member.name,
                        sig.params
                    )));
                }
                Ok(CallTarget::External(std::sync::Arc::new(ExternalMethod {
                    owner,
                    name: member.name,
                    signature: sig,
                    assembly: a,
                    method_args: vec![],
                    method_token: None,
                })))
            }
            _ => Err(invalid(format!("invalid method token {token:08x}"))),
        }
    }
    fn return_types_match(&mut self, a: usize, left: &TypeSig, lt: &[TypeHandle], b: usize, right: &TypeSig, rt: &[TypeHandle]) -> bool {
        match (self.resolve_sig(a, left, lt, &[]), self.resolve_sig(b, right, rt, &[])) {
            (Ok(x), Ok(y)) => x == y,
            _ => false,
        }
    }
    fn declaration_signatures_match(
        &mut self,
        reference_assembly: usize,
        reference: &MethodSig,
        reference_type_context: &[TypeHandle],
        declaration: &MethodHandle,
    ) -> Result<bool> {
        let signature = self.assembly(declaration.assembly)?.method(declaration.token)?.signature.clone();
        // Method generic parameters are compared by their declaration
        // positions, even when the caller happens to have method arguments.
        let (type_context, method_context) = self.reflection_method_context(declaration)?;
        self.signatures_match(
            reference_assembly, reference, reference_type_context, &method_context,
            declaration.assembly, &signature, &type_context, &method_context,
        )
    }
    fn signatures_match(
        &mut self,
        a: usize,
        left: &MethodSig,
        lt: &[TypeHandle],
        lm: &[TypeHandle],
        b: usize,
        right: &MethodSig,
        rt: &[TypeHandle],
        rm: &[TypeHandle],
    ) -> Result<bool> {
        if left.params.len() != right.params.len() {
            return Ok(false);
        }
        for (x, y) in left.params.iter().zip(&right.params) {
            if matches!((x,y),(TypeSig::MVar(i),TypeSig::MVar(j)) if i==j) {
                continue;
            }
            // Open generic methods are compared structurally until MethodSpec supplies arguments.
            let lx = self.resolve_sig(a, x, lt, lm);
            let ry = self.resolve_sig(b, y, rt, rm);
            match (lx, ry) {
                (Ok(x), Ok(y)) if x == y => {}
                (Err(_), Err(_)) if x == y => {}
                _ => return Ok(false),
            }
        }
        Ok(true)
    }
    /// `resolve_method` in the generic context of the frame method `serial`.
    pub(crate) fn site_method(&mut self, serial: u64, method: &MethodHandle, token: u32) -> Result<CallTarget> {
        if let Some(SiteEntry::Method(target)) = self.site_cache.get(&(serial, token)) {
            return Ok(target.clone());
        }
        let target = self.resolve_method(method.assembly, token, &method.type_args, &method.method_args)?;
        // Synthetic bridge tokens resolve dynamically.
        if self.binding_frozen && method.assembly != usize::MAX {
            self.site_cache.insert((serial, token), SiteEntry::Method(target.clone()));
        }
        Ok(target)
    }
    pub(crate) fn site_field(&mut self, serial: u64, method: &MethodHandle, token: u32) -> Result<FieldHandle> {
        if let Some(SiteEntry::Field(field)) = self.site_cache.get(&(serial, token)) {
            return Ok(field.as_ref().clone());
        }
        let field = self.resolve_field(method.assembly, token, &method.type_args, &method.method_args)?;
        if self.binding_frozen {
            self.site_cache.insert((serial, token), SiteEntry::Field(field.clone().into()));
        }
        Ok(field)
    }
    pub(crate) fn site_type(&mut self, serial: u64, method: &MethodHandle, token: u32) -> Result<TypeHandle> {
        if let Some(SiteEntry::Type(ty)) = self.site_cache.get(&(serial, token)) {
            return Ok(ty.clone());
        }
        let ty = self.resolve_type(method.assembly, token, &method.type_args, &method.method_args)?;
        if self.binding_frozen {
            self.site_cache.insert((serial, token), SiteEntry::Type(ty.clone()));
        }
        Ok(ty)
    }
    pub(crate) fn resolve_field(
        &mut self,
        a: usize,
        token: u32,
        ta: &[TypeHandle],
        ma: &[TypeHandle],
    ) -> Result<FieldHandle> {
        let key = (a, token, ta.to_vec(), ma.to_vec());
        if let Some(field) = self.resolved_fields.get(&key) {
            return Ok(field.clone());
        }
        let field = self.resolve_field_uncached(a, token, ta, ma)?;
        if self.binding_frozen {
            self.resolved_fields.insert(key, field.clone());
        }
        Ok(field)
    }
    /// A field named by a MemberRef (or a core-library FieldDef of an
    /// intrinsic owner) on its resolved owner.
    pub(crate) fn resolve_member_field(
        &mut self,
        a: usize,
        m: MemberRef,
        owner: TypeHandle,
        ta: &[TypeHandle],
        ma: &[TypeHandle],
    ) -> Result<FieldHandle> {
        let _ = ta;
        if !matches!(m.signature, MemberRefSig::Field(_)) {
            return Err(invalid("method used as field"));
        }
        if owner.is_builtin() {
            if let MemberRefSig::Field(signature) = &m.signature
                && let Some(field) = self.mono_list_field(&owner, &m.name, signature)?
            {
                return Ok(field);
            }
            if let Some((field, expected)) = self.cryptography_field(&owner, &m.name)? {
                let MemberRefSig::Field(signature) = &m.signature else { unreachable!() };
                let correct_marker = if expected == TypeHandle::builtin(8) { *signature == TypeSig::I4 }
                    else { *signature == TypeSig::SzArray(Box::new(TypeSig::U1)) };
                if !correct_marker || self.resolve_sig(a, signature, &owner.generic_args, ma)? != expected {
                    return Err(Error::MissingField(format!("{}::{} has an incompatible signature", self.type_name(&owner)?, m.name)));
                }
                return Ok(field);
            }
            if let Some(expected) =
                self.reflection_completion_field_type(&owner, &m.name)?
            {
                let MemberRefSig::Field(signature) = &m.signature else {
                    unreachable!()
                };
                // Resolution normalizes class/value markers. Preserve
                // the declaration distinction before singleton creation;
                // generated OpCodes fields are real value-type fields.
                let marker_matches = if self.is_value_type(&expected)? {
                    matches!(signature,TypeSig::ValueType(_))
                } else {match signature {
                    TypeSig::Object | TypeSig::Class(_) => true,
                    TypeSig::SzArray(element) => {
                        matches!(element.as_ref(), TypeSig::Class(_))
                    }
                    _ => false,
                }};
                if !marker_matches
                    || self.resolve_sig(a, signature, &owner.generic_args, ma)? != expected
                {
                    return Err(Error::MissingField(format!(
                        "{}::{} has an incompatible signature",
                        self.type_name(&owner)?,
                        m.name
                    )));
                }
                let (field, _) = self
                    .reflection_completion_field(&owner, &m.name)?
                    .ok_or_else(|| {
                        invalid(
                            "reflection field declaration changed during initialization",
                        )
                    })?;
                return Ok(field);
            }
            let MemberRefSig::Field(signature) = &m.signature else {
                unreachable!()
            };
            if let Some(field) = comparers::resolve_intrinsic_field(self, &owner, &m.name, a, signature, ma)? {
                return Ok(field);
            }
            if let Some(field) =
                self.numeric_simd_field(&owner, &m.name, a, signature, ma)?
            {
                return Ok(field);
            }
            if let Some(field) =
                self.numeric_complex_field(&owner, &m.name, a, signature, ma)?
            {
                return Ok(field);
            }
            if let Some(expected) = self.buffer_intrinsic_field_type(&owner, &m.name)? {
                let MemberRefSig::Field(signature) = &m.signature else {
                    unreachable!()
                };
                if !matches!(
                    signature,
                    TypeSig::ValueType(_)
                        | TypeSig::GenericInst {
                            is_value_type: true,
                            ..
                        }
                ) || self.resolve_sig(a, signature, &owner.generic_args, ma)? != expected
                {
                    return Err(Error::MissingField(format!(
                        "{}::{} has an incompatible signature",
                        self.type_name(&owner)?,
                        m.name
                    )));
                }
                return self
                    .buffer_intrinsic_field(&owner, &m.name)?
                    .ok_or_else(|| {
                        invalid("buffer field declaration changed during initialization")
                    });
            }
            if let Some((field, expected)) =
                immutable_collections::intrinsic_field(self, &owner, &m.name)?
            {
                let MemberRefSig::Field(signature) = &m.signature else {
                    unreachable!()
                };
                if self.resolve_sig(a, signature, &owner.generic_args, ma)? != expected {
                    return Err(Error::MissingField(format!(
                        "{}::{} has an incompatible signature",
                        self.type_name(&owner)?,
                        m.name
                    )));
                }
                return Ok(field);
            }
            if let Some(field) =
                regex::resolve_intrinsic_field(self, &owner, &m.name, a, signature, ma)?
            {
                return Ok(field);
            }
            if let Some(field) =
                safe_handles::resolve_intrinsic_field(self, &owner, &m.name, a, signature, ma)?
            {
                return Ok(field);
            }
            if let Some((field, expected)) = guid::intrinsic_field(self, &owner, &m.name)? {
                if self.resolve_sig(a, signature, &owner.generic_args, ma)? != expected {
                    return Err(Error::MissingField(format!("Guid::{} has an incompatible signature", m.name)));
                }
                return Ok(field);
            }
            if let Some((field, expected)) = net_primitives::intrinsic_field(self, &owner, &m.name)? {
                if self.resolve_sig(a, signature, &owner.generic_args, ma)? != expected {
                    return Err(Error::MissingField(format!("{}::{} has an incompatible signature", self.type_name(&owner)?, m.name)));
                }
                return Ok(field);
            }
            if let Some((field, expected)) = uri::intrinsic_field(self, &owner, &m.name)? {
                if self.resolve_sig(a, signature, &owner.generic_args, ma)? != expected {
                    return Err(Error::MissingField(format!(
                        "{}::{} has an incompatible signature", self.type_name(&owner)?, m.name)));
                }
                return Ok(field);
            }
            if let Some((field, expected)) = self.bit_converter_field(&owner, &m.name)? {
                let MemberRefSig::Field(signature) = &m.signature else {
                    unreachable!()
                };
                if self.resolve_sig(a, signature, &owner.generic_args, ma)? != expected {
                    return Err(Error::MissingField(format!(
                        "{}::{} has an incompatible signature",
                        self.type_name(&owner)?,
                        m.name
                    )));
                }
                return Ok(field);
            }
            if let Some((field, expected)) =
                self.decimal_intrinsic_field(&owner, &m.name)?
            {
                let MemberRefSig::Field(signature) = &m.signature else {
                    unreachable!()
                };
                if self.resolve_sig(a, signature, &owner.generic_args, ma)? != expected {
                    return Err(Error::MissingField(format!(
                        "{}::{} has an incompatible signature",
                        self.type_name(&owner)?,
                        m.name
                    )));
                }
                return Ok(field);
            }
            if let Some((field, expected)) = self.time_intrinsic_field(&owner, &m.name)? {
                let MemberRefSig::Field(signature) = &m.signature else {
                    unreachable!();
                };
                if self.resolve_sig(a, signature, &owner.generic_args, ma)? != expected {
                    return Err(Error::MissingField(format!(
                        "{}::{} has an incompatible signature",
                        self.type_name(&owner)?,
                        m.name
                    )));
                }
                return Ok(field);
            }
            if let Some((field, expected)) = self.io_intrinsic_field(&owner, &m.name)? {
                let MemberRefSig::Field(signature) = &m.signature else {
                    unreachable!();
                };
                if self.resolve_sig(a, signature, &owner.generic_args, ma)? != expected {
                    return Err(Error::MissingField(format!(
                        "{}::{} has an incompatible signature",
                        self.type_name(&owner)?,
                        m.name
                    )));
                }
                return Ok(field);
            }
            if let Some((field, expected)) = self.modern_field(&owner, &m.name)? {
                let MemberRefSig::Field(signature) = &m.signature else {
                    unreachable!();
                };
                if self.resolve_sig(a, signature, &owner.generic_args, ma)? != expected {
                    return Err(Error::MissingField(format!(
                        "{}::{} has an incompatible signature",
                        self.type_name(&owner)?,
                        m.name
                    )));
                }
                return Ok(field);
            }
            // Core readonly fields are genuine per-runtime statics.
            // Keeping one handle also makes ldsflda reads and string
            // interning consistent across assemblies and collections.
            let owner_name = self.base_type_name(&owner)?;
            let core_static = match (owner_name.as_str(), m.name.as_str()) {
                ("System.String", "Empty") => Some((14, 1, "")),
                ("System.Boolean", "FalseString") => Some((14, 1, "False")),
                ("System.Boolean", "TrueString") => Some((14, 2, "True")),
                ("System.IntPtr", "Zero") => Some((24, 1, "")),
                ("System.UIntPtr", "Zero") => Some((25, 1, "")),
                _ => None,
            };
            if let Some((element, slot, text)) = core_static {
                let expected = TypeHandle::builtin(element);
                let signature = match &m.signature {
                    MemberRefSig::Field(signature) => signature,
                    _ => unreachable!(),
                };
                if self.resolve_sig(a, signature, ta, ma)? != expected {
                    return Err(Error::MissingField(format!(
                        "{owner_name}::{} has an incompatible signature",
                        m.name
                    )));
                }
                let key = FieldHandle::new(usize::MAX, 0xfe00_0000 | slot, owner);
                if !self.statics.contains_key(&key) {
                    let value = if element == 14 {
                        let units: Vec<_> = text.encode_utf16().collect();
                        let string = match self.interned.get(&units) {
                            Some(object) => *object,
                            None => {
                                let object = self.string_utf16(units.clone())?;
                                self.interned.insert(units, object);
                                object
                            }
                        };
                        Value::Object(string)
                    } else {
                        Value::NativeInt(0)
                    };
                    self.statics.insert(key.clone(), value);
                }
                return Ok(key);
            }
            return Err(Error::Unsupported(format!(
                "native field {}::{}",
                self.type_name(&owner)?,
                m.name
            )));
        }
        let wanted = match &m.signature {
            MemberRefSig::Field(s) => self.resolve_sig(a, s, &owner.generic_args, ma)?,
            _ => unreachable!(),
        };
        let mut current = Some(owner);
        let mut seen = HashSet::default();
        while let Some(t) = current {
            if t.is_builtin() {
                if self.game_host {
                    break;
                }
                let MemberRefSig::Field(signature) = &m.signature else {
                    unreachable!()
                };
                if let Some(field) =
                    regex::resolve_intrinsic_field(self, &t, &m.name, a, signature, ma)?
                {
                    return Ok(field);
                }
                if let Some(field) =
                    safe_handles::resolve_intrinsic_field(self, &t, &m.name, a, signature, ma)?
                {
                    return Ok(field);
                }
                break;
            }
            if !seen.insert(t.clone()) {
                return Err(Error::TypeLoad("cyclic field inheritance".into()));
            }
            let def = self.assembly(t.assembly)?.type_def(t.token)?.clone();
            for ft in def.fields {
                let f = self.assembly(t.assembly)?.field(ft)?.clone();
                if f.name == m.name
                    && self.resolve_sig(t.assembly, &f.ty, &t.generic_args, ma)? == wanted
                {
                    return Ok(FieldHandle::new(t.assembly, ft, t));
                }
            }
            current = match def.extends {
                Some(b) => Some(self.resolve_type(t.assembly, b, &t.generic_args, ma)?),
                None => None,
            };
        }
        Err(Error::MissingField(m.name))
                }
    fn resolve_field_uncached(
        &mut self,
        a: usize,
        token: u32,
        ta: &[TypeHandle],
        ma: &[TypeHandle],
    ) -> Result<FieldHandle> {
        match token >> 24 {
            4 if self.corlib_il == Some(a) && {
                let f = self.assembly(a)?.field(token)?;
                let owner = self.assembly(a)?.type_name(0x0200_0000 | (f.owner & 0x00ff_ffff))?;
                !self.corlib_il_allowed(&owner)
            } =>
            {
                let f = self.assembly(a)?.field(token)?.clone();
                let owner_token = 0x0200_0000 | (f.owner & 0x00ff_ffff);
                let owner_name = self.assembly(a)?.type_name(owner_token)?;
                let mut owner = self.builtin_type(&owner_name);
                if !ta.is_empty()
                    && self.assembly(a)?.generic_params.iter().any(|p| p.owner == owner_token)
                {
                    owner.generic_args = (ta.to_vec()).into();
                }
                // Only the selected corlib's own instance FieldDefs may
                // project MonoString fields. Guest MemberRefs never gain
                // an address to a Rust object or to a fabricated header.
                if owner == TypeHandle::builtin(14) && f.flags & 0x10 == 0
                    && matches!((f.name.as_str(), &f.ty),
                        ("m_firstChar", TypeSig::Char) | ("m_stringLength", TypeSig::I4))
                {
                    return Ok(FieldHandle::new(a, token, owner));
                }
                let m = MemberRef { token, parent: 0x0200_0000 | (f.owner & 0x00ff_ffff), name: f.name.clone(), signature: MemberRefSig::Field(f.ty.clone()) };
                self.resolve_member_field(a, m, owner, ta, ma)
            }
            4 => {
                let f = self.assembly(a)?.field(token)?;
                let owner = TypeHandle {
                    assembly: a,
                    token: f.owner,
                    generic_args: if self
                        .assembly(a)?
                        .generic_params
                        .iter()
                        .any(|p| p.owner == f.owner)
                    {
                        (ta.to_vec()).into()
                    } else {
                        (vec![]).into()
                    },
                };
                Ok(FieldHandle::new(a, token, owner))
            }
            10 => {
                let m = self.assembly(a)?.member_ref(token)?.clone();
                let owner = self.resolve_type(a, m.parent, ta, ma)?;
                self.resolve_member_field(a, m, owner, ta, ma)
            }
            _ => Err(invalid("invalid field token")),
        }
    }
    pub(crate) fn external_key(&mut self, e: &ExternalMethod) -> Result<Arc<MethodKey>> {
        use std::hash::{Hash, Hasher};
        let mut h = crate::fast_hash::FxHasher::default();
        (e.assembly, &e.owner, &e.name, &e.signature, &e.method_args).hash(&mut h);
        let hash = h.finish();
        if let Some(bucket) = self.external_keys.get(&hash)
            && let Some((_, key)) = bucket.iter().find(|(id, _)| {
                id.0 == e.assembly && id.1 == e.owner && id.2 == e.name && id.3 == e.signature && id.4 == e.method_args
            })
        {
            return Ok(key.clone());
        }
        let key = Arc::new(self.external_key_uncached(e)?);
        if self.binding_frozen {
            let id = (e.assembly, e.owner.clone(), e.name.clone(), e.signature.clone(), e.method_args.clone());
            self.external_keys.entry(hash).or_default().push((id, key.clone()));
        }
        Ok(key)
    }
    fn external_key_uncached(&mut self, e: &ExternalMethod) -> Result<MethodKey> {
        let parameters = e
            .signature
            .params
            .iter()
            .map(|s| {
                self.resolve_sig(e.assembly, s, &e.owner.generic_args, &e.method_args)
                    .and_then(|t| self.type_name(&t))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(MethodKey {
            type_name: (self.base_type_name(&e.owner)?).into(),
            name: e.name.clone(),
            parameter_types: parameters,
            is_static: !e.signature.has_this,
        })
    }
    /// Parameter count, `this` and non-void return of a call target.
    pub(crate) fn target_shape(&self, t: &CallTarget) -> Result<(usize, bool, bool)> {
        let sig = match t {
            CallTarget::Managed(m) => &self.assembly(m.assembly)?.method(m.token)?.signature,
            CallTarget::External(e) => &e.signature,
        };
        Ok((sig.params.len(), sig.has_this, !sig.return_type.is_void()))
    }
    pub(crate) fn target_signature(&self, t: &CallTarget) -> Result<MethodSig> {
        match t {
            CallTarget::Managed(m) => Ok(self
                .assembly(m.assembly)?
                .method(m.token)?
                .signature
                .clone()),
            CallTarget::External(e) => Ok(e.signature.clone()),
        }
    }
    pub(crate) fn target_owner(&self, t: &CallTarget) -> Result<TypeHandle> {
        match t {
            CallTarget::Managed(m) => Ok(TypeHandle {
                assembly: m.assembly,
                token: self.assembly(m.assembly)?.method(m.token)?.owner,
                generic_args: (m.type_args.clone()).into(),
            }),
            CallTarget::External(e) => Ok(e.owner.clone()),
        }
    }
    pub(crate) fn target_name(&self, t: &CallTarget) -> Result<String> {
        match t {
            CallTarget::Managed(m) => Ok(self.assembly(m.assembly)?.method(m.token)?.name.clone()),
            CallTarget::External(e) => Ok(e.name.clone()),
        }
    }
    fn target_contract(
        &self,
        target: &CallTarget,
    ) -> Result<(usize, MethodSig, Vec<TypeHandle>, Vec<TypeHandle>)> {
        Ok(match target {
            CallTarget::Managed(m) => (
                m.assembly,
                self.assembly(m.assembly)?
                    .method(m.token)?
                    .signature
                    .clone(),
                (m.type_args.clone()).into(),
                (m.method_args.clone()).into(),
            ),
            CallTarget::External(e) => (
                e.assembly,
                e.signature.clone(),
                (e.owner.generic_args.clone()).into(),
                e.method_args.clone(),
            ),
        })
    }
    pub(crate) fn same_slot(&mut self, a: &CallTarget, b: &CallTarget) -> Result<bool> {
        if self.target_owner(a)? != self.target_owner(b)?
            || self.target_name(a)? != self.target_name(b)?
        {
            return Ok(false);
        }
        let (aa, sa, ta, ma) = self.target_contract(a)?;
        let (ab, sb, tb, mb) = self.target_contract(b)?;
        if sa.has_this != sb.has_this || sa.generic_arity != sb.generic_arity {
            return Ok(false);
        }
        self.signatures_match(aa, &sa, &ta, &ma, ab, &sb, &tb, &mb)
    }
    /// Resolve a reuse-slot method to the declaration that introduced its slot.
    /// A same-named newslot in an intermediate base class is a boundary: a
    /// derived override of that method must not replace an older base slot.
    pub(crate) fn class_virtual_slot(
        &mut self,
        target: &CallTarget,
        external_slot: &CallTarget,
    ) -> Result<CallTarget> {
        if matches!(target, CallTarget::External(_)) {
            return Ok(target.clone());
        }
        let mut slot = target.clone();
        let mut current = self.target_owner(target)?;
        let mut current_type_context = self.reflection_type_context(
            &TypeHandle::new(current.assembly, current.token),
        )?;
        let mut slot_type_context = current_type_context.clone();
        let mut seen = HashSet::default();
        loop {
            let method = match &slot {
                CallTarget::External(_) => return Ok(slot),
                CallTarget::Managed(m) => self.assembly(m.assembly)?.method(m.token)?.clone(),
            };
            if method.flags & 0x100 != 0 || method.flags & 0x40 == 0 {
                return Ok(slot);
            }
            if current.is_builtin() {
                return Ok(slot);
            }
            if seen.len() >= 128 || !seen.insert(current.clone()) {
                return Err(Error::TypeLoad(
                    "cyclic or excessively deep virtual hierarchy".into(),
                ));
            }
            let def = self
                .assembly(current.assembly)?
                .type_def(current.token)?
                .clone();
            let (_, _, _, method_args) = self.target_contract(&slot)?;
            let Some(base) = def.extends else {
                return Ok(slot);
            };
            let base_type_context = self.resolve_type(
                current.assembly, base, &current_type_context, &[],
            )?.generic_args;
            let base =
                self.resolve_type(current.assembly, base, &current.generic_args, &method_args)?;
            let (slot_a, slot_sig, slot_ta, slot_ma) = self.target_contract(&slot)?;
            if base.is_builtin() {
                // Synthetic core types do not have metadata vtables. The
                // external declaration supplies the known root slot here.
                if let CallTarget::External(external) = external_slot {
                    if method.name == external.name
                        && slot_sig.has_this == external.signature.has_this
                        && slot_sig.generic_arity == external.signature.generic_arity
                        && self.type_assignable(&base, &external.owner)?
                        && self.signatures_match(
                            slot_a,
                            &slot_sig,
                            &slot_ta,
                            &slot_ma,
                            external.assembly,
                            &external.signature,
                            &external.owner.generic_args,
                            &external.method_args,
                        )?
                    {
                        return Ok(external_slot.clone());
                    }
                }
                return Ok(slot);
            }
            let methods = self
                .assembly(base.assembly)?
                .type_def(base.token)?
                .methods
                .clone();
            for token in methods {
                let candidate = self.assembly(base.assembly)?.method(token)?.clone();
                if candidate.name != method.name
                    || candidate.flags & 0x40 == 0
                    || candidate.flags & 0x10 != 0
                    || candidate.signature.has_this != slot_sig.has_this
                    || candidate.signature.generic_arity != slot_sig.generic_arity
                {
                    continue;
                }
                if self.declaration_signatures_match(
                    slot_a,
                    &slot_sig,
                    &slot_type_context,
                    &MethodHandle {
                        assembly: base.assembly,
                        token,
                        type_args: (base_type_context.clone()).into(),
                        method_args: (Vec::new()).into(),
                    },
                )? {
                    slot = CallTarget::Managed(MethodHandle {
                        assembly: base.assembly,
                        token,
                        type_args: (base.generic_args.clone()).into(),
                        method_args: (slot_ma.clone()).into(),
                    });
                    slot_type_context = (base_type_context.clone()).into();
                    break;
                }
            }
            current_type_context = (base_type_context).into();
            current = base;
        }
    }
    fn intrinsic_class_interface_body(
        &mut self,
        target: &CallTarget,
        owner: &TypeHandle,
    ) -> Result<Option<CallTarget>> {
        if let Some(mapped) = self.arraylist_intrinsic_interface_body(target, owner)? {
            return Ok(Some(mapped));
        }
        let CallTarget::External(external) = target else {
            return Ok(None);
        };
        if !owner.is_builtin()
            || self.base_type_name(owner)? != "System.Collections.Generic.Dictionary`2"
            || owner.generic_args.len() != 2
            || !external.owner.is_builtin()
            || !external.owner.generic_args.is_empty()
            || !external.signature.has_this
            || external.signature.explicit_this
            || external.signature.calling_convention != 0
            || external.signature.sentinel.is_some()
            || external.signature.generic_arity != 0
            || !external.method_args.is_empty()
            || external.signature.return_type != TypeSig::Void
        {
            return Ok(None);
        }
        let declaring = self.base_type_name(&external.owner)?;
        let expected = match (declaring.as_str(), external.name.as_str()) {
            ("System.Runtime.Serialization.ISerializable", "GetObjectData") => vec![
                self.builtin_type("System.Runtime.Serialization.SerializationInfo"),
                self.builtin_type("System.Runtime.Serialization.StreamingContext"),
            ],
            ("System.Runtime.Serialization.IDeserializationCallback", "OnDeserialization") => {
                vec![TypeHandle::builtin(28)]
            }
            _ => return Ok(None),
        };
        if external.signature.params.len() != expected.len() {
            return Ok(None);
        }
        for (signature, expected) in external.signature.params.iter().zip(expected) {
            if !self.linq_signature_type_kind(external, signature, 0)
                || self.resolve_sig(external.assembly, signature, &[], &[])? != expected
            {
                return Ok(None);
            }
        }
        let mut body = external.clone();
        std::sync::Arc::make_mut(&mut body).owner = owner.clone();
        Ok(Some(CallTarget::External(body)))
    }
    /// Interface maps belong to the class that declares (or re-declares) the
    /// interface. Search exact slots before variant slots at each class level;
    /// a derived variant map precedes an exact map inherited from a base class.
    /// A newslot in a subclass that does not re-declare the interface leaves
    /// the inherited map intact.
    pub(crate) fn interface_implementation(
        &mut self,
        target: &CallTarget,
        actual: &TypeHandle,
    ) -> Result<Option<CallTarget>> {
        let declared = self.target_owner(target)?;
        let (_, _, _, method_args) = self.target_contract(target)?;
        let mut current = Some(actual.clone());
        let mut seen = HashSet::default();
        while let Some(ty) = current {
            if ty.is_builtin() {
                return self.intrinsic_class_interface_body(target, &ty);
            }
            if seen.len() >= 128 || !seen.insert(ty.clone()) {
                return Err(Error::TypeLoad(
                    "cyclic or excessively deep interface hierarchy".into(),
                ));
            }
            // A MethodImpl may implement an inherited interface without an
            // additional InterfaceImpl row on this class.
            if let Some(body) = self.explicit_interface_body(target, &ty, &method_args)? {
                return Ok(Some(body));
            }
            let interfaces = self.declared_interface_closure(&ty)?;
            if interfaces.contains(&declared) {
                if let Some(body) = self.interface_body_for_declared_slot(target, &ty)? {
                    return Ok(Some(body));
                }
            }
            // Remap the slot onto the actually implemented constructed
            // interface before matching class signatures. Comparing, e.g.,
            // IConsumer<string>.Put(string) directly to Put(object) discards
            // a valid contravariant implementation and loses MethodSpec args.
            for interface in &interfaces {
                if interface == &declared {
                    continue;
                }
                if let Some(slot) = self.variant_interface_slot(target, interface)? {
                    if let Some(body) = self.interface_body_for_declared_slot(&slot, &ty)? {
                        return Ok(Some(body));
                    }
                }
            }
            let definition = self.assembly(ty.assembly)?.type_def(ty.token)?.clone();
            current = match definition.extends {
                Some(token) => Some(self.resolve_type(
                    ty.assembly, token, &ty.generic_args, &method_args,
                )?),
                None => None,
            };
        }
        Ok(None)
    }

    /// Interfaces introduced by one class, in metadata order, including their
    /// nominal parents. Class bases are intentionally handled by the caller.
    pub(crate) fn declared_interface_closure(
        &mut self,
        owner: &TypeHandle,
    ) -> Result<Vec<TypeHandle>> {
        let mut pending = Vec::new();
        if owner.is_builtin() {
            for interface in self.builtin_supertypes(owner)?.into_iter().rev() {
                if self.generic_type_is_interface(&interface)? {
                    pending.push((interface, 0usize));
                }
            }
        } else {
            let definition = self.assembly(owner.assembly)?.type_def(owner.token)?.clone();
            for token in definition.interfaces.into_iter().rev() {
                pending.push((
                    self.resolve_type(owner.assembly, token, &owner.generic_args, &[])?,
                    0usize,
                ));
            }
        }
        let mut seen = HashSet::default();
        let mut interfaces = Vec::new();
        while let Some((interface, depth)) = pending.pop() {
            if !seen.insert(interface.clone()) {
                continue;
            }
            if depth >= 128 {
                return Err(Error::TypeLoad("interface hierarchy exceeds 128 levels".into()));
            }
            interfaces.push(interface.clone());
            let parents = if interface.is_builtin() {
                self.builtin_supertypes(&interface)?
            } else {
                let definition = self.assembly(interface.assembly)?.type_def(interface.token)?.clone();
                definition.interfaces.into_iter().map(|token|
                    self.resolve_type(interface.assembly, token, &interface.generic_args, &[])
                ).collect::<Result<Vec<_>>>()?
            };
            for parent in parents.into_iter().rev() {
                if self.generic_type_is_interface(&parent)? {
                    pending.push((parent, depth + 1));
                }
            }
        }
        Ok(interfaces)
    }

    /// The declaration token defines a slot independently of its constructed
    /// generic arguments. Keep the method instantiation while substituting the
    /// actual interface instantiation, after validating CLI variance.
    pub(crate) fn variant_interface_slot(
        &mut self,
        target: &CallTarget,
        implemented: &TypeHandle,
    ) -> Result<Option<CallTarget>> {
        let declared = self.target_owner(target)?;
        if declared.assembly != implemented.assembly
            || declared.token != implemented.token
            || declared.generic_args.is_empty()
            || declared.generic_args.len() != implemented.generic_args.len()
            || !self.type_assignable(implemented, &declared)?
        {
            return Ok(None);
        }
        let mut slot = target.clone();
        match &mut slot {
            CallTarget::Managed(method) => method.type_args = (implemented.generic_args.clone()).into(),
            CallTarget::External(method) => std::sync::Arc::make_mut(method).owner = implemented.clone(),
        }
        Ok(Some(slot))
    }

    pub(crate) fn same_declared_slot(&mut self, left: &CallTarget, right: &CallTarget) -> Result<bool> {
        match (left, right) {
            // Distinct declarations can have the same closed signature after
            // generic substitution. MethodImpl identifies the metadata slot,
            // not merely a matching display name and closed parameter list.
            (CallTarget::Managed(left), CallTarget::Managed(right)) => Ok(left == right),
            _ => self.same_slot(left, right),
        }
    }

    fn explicit_interface_body(
        &mut self,
        target: &CallTarget,
        owner: &TypeHandle,
        method_args: &[TypeHandle],
    ) -> Result<Option<CallTarget>> {
        let assembly = self.assembly_arc(owner.assembly)?;
        for implementation in assembly.method_impls.iter().filter(|m| m.class == owner.token) {
            let mut declaration = self.resolve_method(
                owner.assembly, implementation.declaration, &owner.generic_args, method_args,
            )?;
            match &mut declaration {
                CallTarget::Managed(method) => method.method_args = (method_args.to_vec()).into(),
                CallTarget::External(method) => std::sync::Arc::make_mut(method).method_args = method_args.to_vec(),
            }
            if self.same_declared_slot(&declaration, target)? {
                let mut body = self.resolve_method(
                    owner.assembly, implementation.body, &owner.generic_args, method_args,
                )?;
                match &mut body {
                    CallTarget::Managed(method) => method.method_args = (method_args.to_vec()).into(),
                    CallTarget::External(method) => std::sync::Arc::make_mut(method).method_args = method_args.to_vec(),
                }
                return Ok(Some(body));
            }
        }
        Ok(None)
    }

    /// Retain the interface's symbolic instantiation as introduced by the
    /// map-owning class. Closed I<int>.Pick(!0) and Pick(int32) remain separate
    /// slots, including when the implementation is inherited from a base.
    fn interface_slot_type_context(
        &mut self,
        declared: &TypeHandle,
        map_owner: &TypeHandle,
        map_context: &[TypeHandle],
    ) -> Result<Vec<TypeHandle>> {
        let open_owner = TypeHandle {
            assembly: map_owner.assembly,
            token: map_owner.token,
            generic_args: (map_context.to_vec()).into(),
        };
        let mut pending = vec![(map_owner.clone(), open_owner, 0usize)];
        let mut seen = HashSet::default();
        while let Some((closed, open, depth)) = pending.pop() {
            if !seen.insert((closed.clone(), open.clone())) {
                continue;
            }
            if &closed == declared {
                return Ok((open.generic_args).into());
            }
            if depth >= 128 {
                return Err(Error::TypeLoad("interface hierarchy exceeds 128 levels".into()));
            }
            let parents = if closed.is_builtin() {
                self.builtin_supertypes(&closed)?.into_iter()
                    .zip(self.builtin_supertypes(&open)?)
                    .collect::<Vec<_>>()
            } else {
                let definition = self.assembly(closed.assembly)?.type_def(closed.token)?.clone();
                let mut parents = Vec::new();
                for token in definition.interfaces {
                    parents.push((
                        self.resolve_type(closed.assembly, token, &closed.generic_args, &[])?,
                        self.resolve_type(open.assembly, token, &open.generic_args, &[])?,
                    ));
                }
                parents
            };
            for (closed, open) in parents.into_iter().rev() {
                if self.generic_type_is_interface(&closed)? {
                    pending.push((closed, open, depth + 1));
                }
            }
        }
        Err(invalid("interface map has no declaration context"))
    }

    fn interface_body_for_declared_slot(
        &mut self,
        target: &CallTarget,
        map_owner: &TypeHandle,
    ) -> Result<Option<CallTarget>> {
        let name = self.target_name(target)?;
        let (decl_a, decl_sig, decl_ta, decl_ma) = self.target_contract(target)?;
        // Private runtime bridges encode already resolved parameter types in
        // MVar slots despite having zero method generic parameters. Those
        // descriptors are impossible for guest metadata (assembly == MAX),
        // and their explicit substitution vector must remain constructed.
        let internal_substitution_bridge = match target {
            CallTarget::External(method)
                if method.assembly == usize::MAX
                    && method.method_token.is_none()
                    && method.signature.generic_arity == 0
                    && !method.method_args.is_empty() =>
            {
                let mut substituted = false;
                let mut valid = true;
                for signature in decl_sig.params.iter().chain(std::iter::once(&decl_sig.return_type)) {
                    if let TypeSig::MVar(index) = signature {
                        substituted = true;
                        valid &= (*index as usize) < decl_ma.len();
                    }
                }
                substituted && valid
            }
            _ => false,
        };
        let declared = self.target_owner(target)?;
        let mut owner_type_context = self.reflection_type_context(
            &TypeHandle::new(map_owner.assembly, map_owner.token),
        )?;
        let declaration_type_context = self.interface_slot_type_context(
            &declared, map_owner, &owner_type_context,
        )?;
        let mut current = Some(map_owner.clone());
        let mut seen = HashSet::default();
        while let Some(owner) = current {
            if owner.is_builtin() {
                return self.intrinsic_class_interface_body(target, &owner);
            }
            if seen.len() >= 128 || !seen.insert(owner.clone()) {
                return Err(Error::TypeLoad(
                    "cyclic or excessively deep interface implementation search".into(),
                ));
            }
            if let Some(body) = self.explicit_interface_body(target, &owner, &decl_ma)? {
                return Ok(Some(body));
            }
            let assembly = self.assembly_arc(owner.assembly)?;
            let definition = assembly.type_def(owner.token)?.clone();
            for token in definition.methods {
                let method = assembly.method(token)?;
                if method.name != name
                    || (method.flags & 0x10 == 0) != decl_sig.has_this
                    || method.flags & 7 != 6
                    || method.signature.has_this != decl_sig.has_this
                    || method.signature.generic_arity != decl_sig.generic_arity
                {
                    continue;
                }
                let matches = if internal_substitution_bridge {
                    self.signatures_match(
                        decl_a, &decl_sig, &decl_ta, &decl_ma,
                        owner.assembly, &method.signature, &owner.generic_args, &decl_ma,
                    )?
                } else {
                    self.declaration_signatures_match(
                        decl_a, &decl_sig, &declaration_type_context,
                        &MethodHandle {
                            assembly: owner.assembly,
                            token,
                            type_args: (owner_type_context.clone()).into(),
                            method_args: (Vec::new()).into(),
                        },
                    )?
                };
                if matches {
                    return Ok(Some(CallTarget::Managed(MethodHandle {
                        assembly: owner.assembly,
                        token,
                        type_args: (owner.generic_args.clone()).into(),
                        method_args: (decl_ma.clone()).into(),
                    })));
                }
            }
            current = match definition.extends {
                Some(token) => {
                    owner_type_context = (self.resolve_type(
                        owner.assembly, token, &owner_type_context, &[],
                    )?.generic_args).into();
                    Some(self.resolve_type(owner.assembly, token, &owner.generic_args, &decl_ma)?)
                }
                None => None,
            };
        }
        Ok(None)
    }
    /// `callvirt` at one call site: a monomorphic cache keyed by the
    /// calling method's serial and the call token, checked against the
    /// receiver's exact type before the general (target, type) cache.
    pub(crate) fn virtual_target_at(
        &mut self,
        serial: u64,
        token: u32,
        target: CallTarget,
        receiver: &Value,
    ) -> Result<CallTarget> {
        if !self.binding_frozen {
            return self.virtual_target(target, receiver);
        }
        let actual = match receiver {
            Value::Object(o) => match self.heap.get(*o)? {
                ObjectData::Array { .. } => None,
                data => Some(self.object_type_data(data)),
            },
            _ => None,
        };
        if let Some(actual) = &actual
            && let Some((seen, resolved)) = self.virtual_sites.get(&(serial, token))
            && seen == actual
        {
            return Ok(resolved.clone());
        }
        let resolved = self.virtual_target(target, receiver)?;
        if let Some(actual) = actual {
            self.virtual_sites.insert((serial, token), (actual, resolved.clone()));
        }
        Ok(resolved)
    }
    pub(crate) fn virtual_target(
        &mut self,
        target: CallTarget,
        receiver: &Value,
    ) -> Result<CallTarget> {
        let recv = self.deref(receiver)?;
        if matches!(recv, Value::Null) {
            return Err(managed(
                "System.NullReferenceException",
                "null virtual receiver",
            ));
        }
        let actual = self.value_type(&recv)?;
        let key = (target, actual);
        if let Some(resolved) = self.virtual_targets.get(&key) {
            return Ok(resolved.clone());
        }
        let (target, actual) = key;
        let resolved = self.virtual_target_uncached(target.clone(), receiver, actual.clone())?;
        if self.binding_frozen {
            self.virtual_targets.insert((target, actual), resolved.clone());
        }
        Ok(resolved)
    }
    fn virtual_target_uncached(
        &mut self,
        target: CallTarget,
        receiver: &Value,
        actual: TypeHandle,
    ) -> Result<CallTarget> {
        let name = self.target_name(&target)?;
        if let Some(forwarded) = self.scalar_virtual_target(&target, &actual)? {
            return Ok(forwarded);
        }
        if actual.is_builtin() {
            if actual == TypeHandle::builtin(14) {
                if let CallTarget::External(e) = &target {
                    let string_override = (e.name == "GetHashCode" && e.signature.params.is_empty()
                        && e.signature.return_type == TypeSig::I4)
                        || (e.name == "Equals" && e.signature.params == [TypeSig::Object]
                            && e.signature.return_type == TypeSig::Bool);
                    if e.owner == TypeHandle::builtin(28) && string_override
                        && e.signature.has_this && !e.signature.explicit_this
                        && e.signature.calling_convention == 0 && e.signature.sentinel.is_none()
                        && e.signature.generic_arity == 0 && e.method_args.is_empty()
                    {
                        let mut e=e.clone();std::sync::Arc::make_mut(&mut e).owner=actual.clone();return Ok(CallTarget::External(e));
                    }
                }
            }
            if let Some(forwarded) = self.cryptography_virtual_target(&target, &actual)? { return Ok(forwarded); }
            if let Some(forwarded) = self.legacy_policy_virtual_target(&target, &actual)? { return Ok(forwarded); }
            if let Some(forwarded) = self.custom_attribute_virtual_target(&target, &actual)? {
                return Ok(forwarded);
            }
            if let CallTarget::External(external) = &target {
                if external.owner == TypeHandle::builtin(28)
                    && external.signature.has_this
                    && !external.signature.explicit_this
                    && external.signature.calling_convention == 0
                    && external.signature.sentinel.is_none()
                    && external.signature.generic_arity == 0
                    && external.method_args.is_empty()
                    && matches!(
                        self.base_type_name(&actual)?.as_str(),
                        "System.Globalization.CultureInfo"
                            | "System.Globalization.CompareInfo"
                            | "System.Globalization.SortKey"
                            | "System.OrdinalStringComparer"
                            | "System.CultureAwareStringComparer"
                    )
                    && match external.name.as_str() {
                        "Equals" => {
                            external.signature.params == [TypeSig::Object]
                                && external.signature.return_type == TypeSig::Bool
                        }
                        "GetHashCode" => {
                            external.signature.params.is_empty()
                                && external.signature.return_type == TypeSig::I4
                        }
                        "ToString" => {
                            external.signature.params.is_empty()
                                && external.signature.return_type == TypeSig::String
                        }
                        _ => false,
                    }
                {
                    let mut forwarded = external.clone();
                    std::sync::Arc::make_mut(&mut forwarded).owner = actual.clone();
                    return Ok(CallTarget::External(forwarded));
                }
            }
            if let Some(target) = self.text_primitives_virtual_target(&target, &actual)? {
                return Ok(target);
            }
            if let Some(target) = self.thread_local_virtual_target(&target, &actual)? {
                return Ok(target);
            }
            if let Some(target) = self.big_integer_virtual_target(&target, &actual)? {
                return Ok(target);
            }
            if let Some(target) = self.decimal_virtual_target(&target, &actual)? {
                return Ok(target);
            }
            if let Some(target) = self.time_virtual_target(&target, &actual)? {
                return Ok(target);
            }
            if let Some(target) = self.modern_virtual_target(&target, &actual)? {
                return Ok(target);
            }
            if let Some(target) = reference_tuple::virtual_target(self, &target, &actual)? {
                return Ok(target);
            }
            return Ok(target);
        }
        if let CallTarget::Managed(m) = &target {
            if self.assembly(m.assembly)?.method(m.token)?.flags & 0x40 == 0 {
                return Ok(target);
            }
        }
        let declared = self.target_owner(&target)?;
        let interface = self.generic_type_is_interface(&declared)?;
        if interface {
            if let Some(implementation) = self.interface_implementation(&target, &actual)? {
                let owner = self.target_owner(&implementation)?;
                if owner.is_builtin() {
                    if self.generic_type_is_interface(&owner)? {
                        return Ok(implementation);
                    }
                    return self.virtual_target(implementation, receiver);
                }
                if self.assembly(owner.assembly)?.type_def(owner.token)?.flags & 0x20 != 0 {
                    return Err(invalid("interface MethodImpl body is not a class method"));
                }
                return self.virtual_target(implementation, receiver);
            }
            if let Some(implementation) = self.default_interface_implementation(&target, &actual)? {
                return Ok(implementation);
            }
            return Ok(target);
        }
        let (decl_a, decl_sig, decl_ta, decl_ma) = self.target_contract(&target)?;
        let target_slot = self.class_virtual_slot(&target, &target)?;
        let mut current = Some(actual);
        let mut seen = HashSet::default();
        while let Some(ty) = current {
            if ty.is_builtin() {
                if let Some(forwarded) = reference_tuple::virtual_target(self, &target, &ty)? { return Ok(forwarded); }
                if let Some(forwarded) = self.cryptography_virtual_target(&target, &ty)? { return Ok(forwarded); }
                if let Some(forwarded) = self.legacy_policy_virtual_target(&target, &ty)? { return Ok(forwarded); }
                if let Some(forwarded) = self.custom_attribute_virtual_target(&target, &ty)? {
                    return Ok(forwarded);
                }
                if let Some(forwarded) = self.safe_handles_virtual_target(&target, &ty)? {
                    return Ok(forwarded);
                }
                break;
            }
            if seen.len() >= 128 || !seen.insert(ty.clone()) {
                return Err(Error::TypeLoad(
                    "cyclic or excessively deep virtual hierarchy".into(),
                ));
            }
            let a = self.assembly_arc(ty.assembly)?;
            let def = a.type_def(ty.token)?.clone();
            for mi in a.method_impls.iter().filter(|i| i.class == ty.token) {
                let mut decl =
                    self.resolve_method(ty.assembly, mi.declaration, &ty.generic_args, &decl_ma)?;
                match &mut decl {
                    CallTarget::Managed(method) => method.method_args = (decl_ma.clone()).into(),
                    CallTarget::External(method) => std::sync::Arc::make_mut(method).method_args = decl_ma.clone(),
                }
                let slot = self.class_virtual_slot(&decl, &target)?;
                let matches = self.same_declared_slot(&slot, &target_slot)?;
                if matches {
                    let mut body =
                        self.resolve_method(ty.assembly, mi.body, &ty.generic_args, &decl_ma)?;
                    if let CallTarget::Managed(m) = &mut body {
                        m.method_args = (decl_ma.clone()).into();
                    }
                    return Ok(body);
                }
            }
            for token in def.methods {
                let m = a.method(token)?;
                if m.name != name
                    || m.flags & 0x10 != 0
                    || m.signature.generic_arity != decl_sig.generic_arity
                {
                    continue;
                }
                if m.flags & 0x40 == 0 {
                    continue;
                }
                if !self.signatures_match(
                    decl_a,
                    &decl_sig,
                    &decl_ta,
                    &decl_ma,
                    ty.assembly,
                    &m.signature,
                    &ty.generic_args,
                    &decl_ma,
                )? {
                    continue;
                }
                let candidate = CallTarget::Managed(MethodHandle {
                    assembly: ty.assembly,
                    token,
                    type_args: (ty.generic_args.clone()).into(),
                    method_args: (decl_ma.clone()).into(),
                });
                let slot = self.class_virtual_slot(&candidate, &target)?;
                if !self.same_declared_slot(&slot, &target_slot)? {
                    continue;
                }
                return Ok(candidate);
            }
            current = match def.extends {
                Some(t) => Some(self.resolve_type(ty.assembly, t, &ty.generic_args, &[])?),
                None => None,
            };
        }
        Ok(target)
    }
    /// A core-library TypeDef handle of a natively implemented type, as the
    /// intrinsic type of the same name (arguments canonicalized as well).
    pub(crate) fn canonical_corlib_type(&mut self, ty: &TypeHandle) -> Result<TypeHandle> {
        let args = ty.generic_args.iter().map(|a| self.canonical_corlib_type(a)).collect::<Result<Vec<_>>>()?;
        if ty.is_builtin() || self.corlib_il != Some(ty.assembly) || ty.token >> 24 != 2 {
            return Ok(TypeHandle { generic_args: (args).into(), ..ty.clone() });
        }
        let name = self.assembly(ty.assembly)?.type_name(ty.token)?;
        if self.corlib_il_allowed(&name) {
            return Ok(TypeHandle { generic_args: (args).into(), ..ty.clone() });
        }
        let mut builtin = self.builtin_type(&name);
        builtin.generic_args = (args).into();
        Ok(builtin)
    }
    /// The formal generic parameters of a type definition, in order.
    pub(crate) fn formal_generic_args(&self, ty: &TypeHandle) -> Result<Vec<TypeHandle>> {
        let assembly = self.assembly(ty.assembly)?;
        let mut params: Vec<_> = assembly.generic_params.iter().filter(|p| p.owner == ty.token).collect();
        params.sort_by_key(|p| p.number);
        Ok(params.into_iter().map(|p| TypeHandle::new(ty.assembly, p.token)).collect())
    }
    pub fn is_value_type(&mut self, ty: &TypeHandle) -> Result<bool> {
        if let Some(&known) = self.value_type_kinds.get(ty) {
            return Ok(known);
        }
        if let Some(parameter) = self.generic_parameter_info(ty)? {
            return Ok(parameter.flags & 8 != 0);
        }
        let known = self.is_value_type_uncached(ty)?;
        if self.binding_frozen {
            self.value_type_kinds.insert(ty.clone(), known);
        }
        Ok(known)
    }
    fn is_value_type_uncached(&mut self, ty: &TypeHandle) -> Result<bool> {
        if self.compound_elements.contains_key(ty) {
            return Ok(false);
        }
        if ty.is_builtin() {
            if let Some(value_type) = self.reflection_supplemental_value_type(ty) {
                return Ok(value_type);
            }
            if matches!(self.base_type_name(ty)?.as_str(), "System.TypedReference" | "System.RuntimeTypeHandle" | "System.ArgIterator" | "System.RuntimeArgumentHandle") {return Ok(true);}
            return Ok(matches!(ty.token, 2..=13 | 24 | 25)
                || self.corlib_value_type(ty)
                || self.modern_value_type(ty)?
                || tasks::is_task_value_type(&self.base_type_name(ty)?)
                || time::is_time_record_type(&self.base_type_name(ty)?)
                || gc_control::is_value_type(&self.base_type_name(ty)?)
                || self.base_type_name(ty)? == standard_format::NAME
                || numeric_types::is_value_type(&self.base_type_name(ty)?)
                || immutable_collections::is_value_type(&self.base_type_name(ty)?)
                || regex::is_value_type(&self.base_type_name(ty)?)
                || custom_attributes::is_value_type(&self.base_type_name(ty)?)
                || serialization_info::is_serialization_value_type(&self.base_type_name(ty)?)
                || json::is_value_type(&self.base_type_name(ty)?)
                || text_primitives::is_text_primitive_value_type(&self.base_type_name(ty)?)
                || self.base_type_name(ty)? == "System.Numerics.BigInteger"
                || self.base_type_name(ty)? == "System.Decimal"
                || self.base_type_name(ty)? == "System.Guid"
                || self.base_type_name(ty)? == "System.Reflection.ParameterModifier"
                || execution_context::is_context_value_type(&self.base_type_name(ty)?)
                || collections_extra::is_collection_value_type(&self.base_type_name(ty)?)
                || ordered_collections::is_ordered_value_type(&self.base_type_name(ty)?)
                || linked_priority::is_linked_priority_value_type(&self.base_type_name(ty)?)
                || dictionary::is_dictionary_value_type(&self.base_type_name(ty)?)
                || self.base_type_name(ty)? == "System.Collections.Generic.List`1+Enumerator"
                || self.base_type_name(ty)? == "System.Runtime.InteropServices.GCHandle"
                || matches!(
                    self.base_type_name(ty)?.as_str(),
                    "System.Threading.SpinLock" | "System.Threading.SpinWait"
                )
                || matches!(
                    self.base_type_name(ty)?.as_str(),
                    "System.DateTimeKind"
                        | "System.IO.SeekOrigin"
                        | "System.Net.Sockets.AddressFamily" | "System.DayOfWeek"
                        | "System.Threading.ThreadState"
                        | "System.Threading.ThreadPriority"
                        | "System.Threading.ApartmentState"
                        | "System.Threading.EventResetMode"
                        | "System.Threading.LockRecursionPolicy"
                        | "System.Reflection.ResourceLocation"
                        | "System.Reflection.BindingFlags"
                        | "System.Reflection.CallingConventions"
                        | "System.Globalization.UnicodeCategory"
                        | "System.Buffers.OperationStatus"
                        | "System.StringSplitOptions"
                    | "System.Base64FormattingOptions"
                    | "System.Collections.Specialized.NotifyCollectionChangedAction"
                        | "System.Threading.Tasks.TaskCreationOptions"
                        | "System.Threading.Tasks.TaskContinuationOptions"
                        | "System.Threading.Channels.BoundedChannelFullMode"
                        | "System.Text.RegularExpressions.RegexOptions"
                        | "System.Text.RegularExpressions.RegexParseError"
                        | "System.Reflection.AssemblyNameFlags"
                        | "System.Reflection.AssemblyContentType"
                        | "System.Reflection.ProcessorArchitecture"
                        | "System.Configuration.Assemblies.AssemblyHashAlgorithm"
                        | "System.Configuration.Assemblies.AssemblyVersionCompatibility"
                        | "System.Reflection.GenericParameterAttributes"
                        | "System.AttributeTargets"
                        | "System.Reflection.FieldAttributes"
                        | "System.Reflection.MemberTypes"
                        | "System.Reflection.ParameterAttributes"
                        | "System.Reflection.PropertyAttributes"
                        | "System.Reflection.EventAttributes"
                        | "System.Globalization.CompareOptions"
                        | "System.Globalization.CultureTypes"
                        | "System.StringComparison"
                        | "System.Runtime.InteropServices.GCHandleType"
                    | "System.Runtime.InteropServices.DllImportSearchPath"
                        | "System.Threading.Tasks.ConfigureAwaitOptions"
                        | "System.Threading.Tasks.Sources.ValueTaskSourceStatus"
                        | "System.Threading.Tasks.Sources.ValueTaskSourceOnCompletedFlags"
                        | "System.MidpointRounding"
                        | "System.Globalization.NumberStyles"
                        | "System.TypeCode"
                ));
        }
        let def = self.assembly(ty.assembly)?.type_def(ty.token)?.clone();
        match def.extends {
            None => Ok(false),
            Some(t) => {
                let base = self.resolve_type(ty.assembly, t, &ty.generic_args, &[])?;
                let n = self.base_type_name(&base)?;
                Ok(base.is_builtin() && (n == "System.ValueType" || n == "System.Enum"))
            }
        }
    }
    /// Unboxing preserves the exact integral storage type of an enum. It does
    /// not perform numeric conversions or change isinst/assignability rules.
    pub(crate) fn boxed_types_compatible(
        &mut self,
        actual: &TypeHandle,
        target: &TypeHandle,
    ) -> Result<bool> {
        if actual == target {
            return Ok(true);
        }
        let left = self.enum_storage_type(actual)?;
        let right = self.enum_storage_type(target)?;
        Ok((left.is_some() || right.is_some())
            && left.as_ref().unwrap_or(actual) == right.as_ref().unwrap_or(target))
    }

    /// The underlying managed integer type for an enum definition.
    /// Memoized: the answer depends only on loaded metadata.
    pub fn enum_storage_type(&mut self, ty: &TypeHandle) -> Result<Option<TypeHandle>> {
        if let Some(v) = self.enum_storage.get(ty) {
            return Ok(v.clone());
        }
        let v = self.enum_storage_type_uncached(ty)?;
        self.enum_storage.insert(ty.clone(), v.clone());
        Ok(v)
    }
    fn enum_storage_type_uncached(&mut self, ty: &TypeHandle) -> Result<Option<TypeHandle>> {
        if ty.is_builtin() {
            if gc_control::is_enum(&self.base_type_name(ty)?) { return Ok(Some(TypeHandle::builtin(8))); }
            if let Some(storage)=self.reflection_supplemental_enum_storage(ty) {return Ok(Some(storage));}
            if let Some(token) = json::enum_storage(&self.base_type_name(ty)?) {
                return Ok(Some(TypeHandle::builtin(token)));
            }
            return Ok(matches!(
                self.base_type_name(ty)?.as_str(),
                "System.DateTimeKind"
                    | "System.Net.Sockets.AddressFamily" | "System.DayOfWeek"
                    | "System.Threading.ThreadState"
                    | "System.Threading.ThreadPriority"
                    | "System.Threading.ApartmentState"
                    | "System.Threading.EventResetMode"
                    | "System.Threading.LockRecursionPolicy"
                    | "System.Runtime.Serialization.StreamingContextStates"
                    | "System.Reflection.ResourceLocation"
                    | "System.Reflection.BindingFlags"
                    | "System.Reflection.CallingConventions"
                    | "System.Globalization.UnicodeCategory"
                    | "System.Buffers.OperationStatus"
                    | "System.StringSplitOptions"
                    | "System.Base64FormattingOptions"
                    | "System.Collections.Specialized.NotifyCollectionChangedAction"
                    | "System.Threading.Tasks.TaskCreationOptions"
                    | "System.Threading.Tasks.TaskContinuationOptions"
                    | "System.Threading.Channels.BoundedChannelFullMode"
                    | "System.Text.RegularExpressions.RegexOptions"
                    | "System.Text.RegularExpressions.RegexParseError"
                    | "System.Reflection.AssemblyNameFlags"
                    | "System.Reflection.AssemblyContentType"
                    | "System.Reflection.ProcessorArchitecture"
                    | "System.Configuration.Assemblies.AssemblyHashAlgorithm"
                    | "System.Configuration.Assemblies.AssemblyVersionCompatibility"
                    | "System.Reflection.GenericParameterAttributes"
                    | "System.AttributeTargets"
                    | "System.Reflection.FieldAttributes"
                    | "System.Reflection.MemberTypes"
                    | "System.Reflection.ParameterAttributes"
                    | "System.Reflection.PropertyAttributes"
                    | "System.Reflection.EventAttributes"
                    | "System.Globalization.CompareOptions"
                    | "System.Globalization.CultureTypes"
                    | "System.StringComparison"
                    | "System.Runtime.InteropServices.GCHandleType"
                    | "System.Runtime.InteropServices.DllImportSearchPath"
                    | "System.Threading.Tasks.ConfigureAwaitOptions"
                    | "System.Threading.Tasks.Sources.ValueTaskSourceStatus"
                    | "System.Threading.Tasks.Sources.ValueTaskSourceOnCompletedFlags"
                    | "System.MidpointRounding"
                    | "System.Globalization.NumberStyles"
                    | "System.TypeCode"
            )
            .then(|| TypeHandle::builtin(8))
            .or_else(|| self.corlib_enum_storage(ty)));
        }
        let definition = self.assembly(ty.assembly)?.type_def(ty.token)?.clone();
        let Some(base) = definition.extends else {
            return Ok(None);
        };
        let base = self.resolve_type(ty.assembly, base, &ty.generic_args, &[])?;
        if !base.is_builtin() || self.base_type_name(&base)? != "System.Enum" {
            return Ok(None);
        }
        for field in definition.fields {
            let field = self.assembly(ty.assembly)?.field(field)?.clone();
            if field.name == "value__" && field.flags & 0x10 == 0 {
                let storage = self.resolve_sig(ty.assembly, &field.ty, &ty.generic_args, &[])?;
                if !storage.is_builtin() || !matches!(storage.token, 4..=11) {
                    return Err(Error::TypeLoad(
                        "enum has an invalid integral storage type".into(),
                    ));
                }
                return Ok(Some(storage));
            }
        }
        Err(Error::TypeLoad(
            "enum has no underlying value__ field".into(),
        ))
    }

    pub(crate) fn default_for_sig(
        &mut self,
        a: usize,
        s: &TypeSig,
        ta: &[TypeHandle],
        ma: &[TypeHandle],
    ) -> Result<Value> {
        if matches!(s, TypeSig::ByRef(_) | TypeSig::Ptr(_) | TypeSig::FnPtr(_)) {
            return Ok(Value::NativeInt(0));
        }
        let ty = self.resolve_sig(a, s, ta, ma)?;
        self.default_value(&ty)
    }
    pub fn default_value(&mut self, ty: &TypeHandle) -> Result<Value> {
        if let Some(template) = self.default_values.get(ty) {
            return Ok(template.clone());
        }
        let mut value = self.default_value_uncached(ty)?;
        // Only reference-free defaults are shareable templates.
        let mut shared = true;
        value.visit_object_refs(|_| shared = false);
        if shared && self.binding_frozen {
            // Arrays can contain thousands of identical nested zero values.
            // Share immutable field tables until the first store (including
            // writes through ldelema/ldflda). Keep exact budget accounting.
            if !self.heap.payload_limited() && let Value::Struct(s) = &mut value {
                s.fields.freeze();
            }
            self.default_values.insert(ty.clone(), value.clone());
        }
        Ok(value)
    }
    fn default_value_uncached(&mut self, ty: &TypeHandle) -> Result<Value> {
        let mark = self.transient_roots.len();
        self.transient_roots.push(Value::Token(RuntimeToken::Type(ty.clone().into())));
        let result = (|| {
            self.validate_runtime_instantiation(ty)?;
            // Even an unboxed struct returned to the host retains its policy.
            self.binding_frozen = true;
            self.default_value_depth(ty, 0)
        })();
        self.transient_roots.truncate(mark);
        result
    }
    fn default_value_depth(&mut self, ty: &TypeHandle, depth: usize) -> Result<Value> {
        if matches!(self.compound_elements.get(ty),Some((_,CompoundTypeKind::Pointer))) {
            return Ok(Value::NativeInt(0));
        }
        if depth > 128 {
            return Err(Error::TypeLoad("recursive value type layout".into()));
        }
        if ty.is_builtin() {
            if matches!(self.base_type_name(ty)?.as_str(), "System.Guid" | "System.UriCreationOptions") {
                return Ok(Value::Struct(Box::new(StructValue::new(ty.clone()))));
            }
            if self.base_type_name(ty)? == "System.Security.Cryptography.RSAParameters" {
                return Ok(cryptography::rsa_parameters_default(ty.clone()));
            }
            if self.base_type_name(ty)? == "System.Security.Cryptography.HashAlgorithmName" {
                return Ok(Value::Struct(Box::new(StructValue::new(ty.clone()))));
            }
            if let Some(value) = self.reflection_completion_default_value(ty) {
                return value;
            }
            if matches!(self.base_type_name(ty)?.as_str(), "System.TypedReference" | "System.RuntimeTypeHandle" | "System.ArgIterator" | "System.RuntimeArgumentHandle") {return Ok(Value::Struct(Box::new(StructValue::new(ty.clone()))));}
            if let Some(value) = self.text_primitives_default_value(ty)? {
                return Ok(value);
            }
            if let Some(value) = self.serialization_info_default_value(ty)? {
                return Ok(value);
            }
            if let Some(value) = regex::default_value(self, ty)? {
                return Ok(value);
            }
            if let Some(value) = immutable_collections::default_value(self, ty)? {
                return Ok(value);
            }
            if let Some(value) = json::default_value(self, ty)? {
                return Ok(value);
            }
            if let Some(value) = self.spin_default(ty) {
                return Ok(value);
            }
            if let Some(value) = self.custom_attributes_default(ty) {
                return value;
            }
            if self.base_type_name(ty)? == "System.Numerics.BigInteger" {
                return Ok(self.big_integer_default(ty.clone()));
            }
            if self.base_type_name(ty)? == "System.Decimal" {
                return Ok(self.decimal_default(ty.clone()));
            }
            if execution_context::is_context_value_type(&self.base_type_name(ty)?) {
                return Ok(Value::Struct(Box::new(StructValue::new(ty.clone()))));
            }
            if let Some(value) = self.gc_handle_default_value(ty)? {
                return Ok(value);
            }
            if let Some(value) = self.dictionary_default_value(ty)? {
                return Ok(value);
            }
            if let Some(value) = self.list_default_value(ty)? {
                return Ok(value);
            }
            if let Some(value) = self.collections_extra_default_value(ty)? {
                return Ok(value);
            }
            if let Some(value) = self.ordered_collections_default_value(ty)? {
                return Ok(value);
            }
            if let Some(value) = self.linked_priority_default_value(ty)? {
                return Ok(value);
            }
            if self.base_type_name(ty)? == standard_format::NAME { return Ok(standard_format::default_value(ty)); }
            if let Some(value) = self.numeric_types_default(ty)? {
                return Ok(value);
            }
            if time::is_time_record_type(&self.base_type_name(ty)?) {
                return Ok(self.time_default(ty.clone()));
            }
            if matches!(
                self.base_type_name(ty)?.as_str(),
                "System.DateTimeKind"
                    | "System.Net.Sockets.AddressFamily" | "System.DayOfWeek"
                    | "System.Threading.ThreadState"
                    | "System.Threading.ThreadPriority"
                    | "System.Threading.ApartmentState"
                    | "System.Threading.EventResetMode"
                    | "System.Threading.LockRecursionPolicy"
                    | "System.Reflection.ResourceLocation"
                    | "System.Reflection.BindingFlags"
                    | "System.Reflection.CallingConventions"
                    | "System.Globalization.UnicodeCategory"
                    | "System.Buffers.OperationStatus"
                    | "System.StringSplitOptions"
                    | "System.Base64FormattingOptions"
                    | "System.Collections.Specialized.NotifyCollectionChangedAction"
                    | "System.Threading.Tasks.TaskCreationOptions"
                    | "System.Threading.Tasks.TaskContinuationOptions"
                    | "System.Threading.Channels.BoundedChannelFullMode"
                    | "System.Text.RegularExpressions.RegexOptions"
                    | "System.Text.RegularExpressions.RegexParseError"
                    | "System.Reflection.AssemblyNameFlags"
                    | "System.Reflection.AssemblyContentType"
                    | "System.Reflection.ProcessorArchitecture"
                    | "System.Configuration.Assemblies.AssemblyHashAlgorithm"
                    | "System.Configuration.Assemblies.AssemblyVersionCompatibility"
                    | "System.Reflection.GenericParameterAttributes"
                    | "System.AttributeTargets"
                    | "System.Reflection.FieldAttributes"
                    | "System.Reflection.MemberTypes"
                    | "System.Reflection.ParameterAttributes"
                    | "System.Reflection.PropertyAttributes"
                    | "System.Reflection.EventAttributes"
                    | "System.Globalization.CompareOptions"
                    | "System.Globalization.CultureTypes"
                    | "System.StringComparison"
                    | "System.Runtime.InteropServices.GCHandleType"
                    | "System.Runtime.InteropServices.DllImportSearchPath"
                    | "System.Threading.Tasks.ConfigureAwaitOptions"
                    | "System.Threading.Tasks.Sources.ValueTaskSourceStatus"
                    | "System.Threading.Tasks.Sources.ValueTaskSourceOnCompletedFlags"
                    | "System.MidpointRounding"
                    | "System.Globalization.NumberStyles"
                    | "System.TypeCode"
            ) {
                return Ok(Value::I32(0));
            }
            if let Some(value) = self.modern_default_value(ty)? {
                return Ok(value);
            }
            if tasks::is_task_value_type(&self.base_type_name(ty)?) {
                return Ok(Value::Struct(Box::new(StructValue::new(ty.clone()))));
            }
            return Ok(match ty.token {
                2..=9 => Value::I32(0),
                10 | 11 => Value::I64(0),
                12 => Value::F32(0.0),
                13 => Value::F64(0.0),
                24 | 25 => Value::NativeInt(0),
                _ => Value::Null,
            });
        }
        if !self.is_value_type(ty)? {
            return Ok(Value::Null);
        }
        let mut fields = HashMap::default();
        let def = self.assembly(ty.assembly)?.type_def(ty.token)?.clone();
        if let Some(base) = def.extends {
            let base = self.resolve_type(ty.assembly, base, &ty.generic_args, &[])?;
            if base.is_builtin() && self.base_type_name(&base)? == "System.Enum" {
                let underlying = def
                    .fields
                    .iter()
                    .filter_map(|f| self.assembly(ty.assembly).ok()?.field(*f).ok())
                    .find(|f| f.name == "value__")
                    .map(|f| f.ty.clone())
                    .ok_or_else(|| {
                        Error::TypeLoad("enum has no underlying value__ field".into())
                    })?;
                let t = self.resolve_sig(ty.assembly, &underlying, &ty.generic_args, &[])?;
                return self.default_value_depth(&t, depth + 1);
            }
        }
        for ft in def.fields {
            let f = self.assembly(ty.assembly)?.field(ft)?.clone();
            if f.flags & 0x10 == 0 {
                let t = self.resolve_sig(ty.assembly, &f.ty, &ty.generic_args, &[])?;
                fields.insert(
                    FieldHandle::new(ty.assembly, ft, ty.clone()),
                    self.default_value_depth(&t, depth + 1)?,
                );
            }
        }
        Ok(Value::Struct(Box::new(StructValue {
            ty: ty.clone(),
            fields: fields.into(),
        })))
    }
    pub fn new_object(&mut self, ty: &TypeHandle) -> Result<ObjectRef> {
        let mark = self.transient_roots.len();
        self.transient_roots.push(Value::Token(RuntimeToken::Type(ty.clone().into())));
        let result = self.new_object_rooted(ty);
        self.transient_roots.truncate(mark);
        result
    }
    fn new_object_rooted(&mut self, ty: &TypeHandle) -> Result<ObjectRef> {
        // Only a successful allocation can publish a layout. An exact TypeDef
        // has immutable metadata until its context retires. Clone the fields
        // (including nested structs), never a constructed object or a handle.
        if !ty.is_builtin() && ty.generic_args.is_empty()
            && let Some(fields) = self.direct_zero_templates.get(ty).cloned()
        {
            return self.allocate_instance(ty, fields, false, false);
        }
        self.validate_runtime_instantiation(ty)?;
        self.binding_frozen = true;
        if self.is_mono_list(ty)? {
            return self.list_new_values(ty, Vec::new(), 0);
        }
        if ty.is_builtin() {
            let name = self.base_type_name(ty)?;
            let task = matches!(
                name.as_str(),
                "System.Threading.Tasks.Task" | "System.Threading.Tasks.Task`1"
            );
            let thread = name == "System.Threading.Thread";
            self.reserve_object_admission(task, thread)?;
            if name.ends_with("Exception") {
                return self.heap.allocate(ObjectData::Exception {
                    ty: ty.clone(),
                    message: String::new(),
                    inner: None,
                    stack_trace: vec![],
                });
            }
            let object = self.heap.allocate(ObjectData::Instance {
                ty: ty.clone(),
                fields: crate::value::FieldMap::new(),
            })?;
            self.commit_object_admission(object, task, thread);
            if managed_loading::is_context_finalizer(self, ty)? {
                self.register_allocated_finalizer(object, ty)?;
            }
            return Ok(object);
        }
        let mut fields = HashMap::default();
        let mut task = false;
        let mut thread = false;
        let mut direct_object = false;
        let mut current = Some(ty.clone());
        let mut seen = HashSet::default();
        while let Some(t) = current {
            if t.is_builtin() {
                let name = self.base_type_name(&t)?;
                task = matches!(
                    name.as_str(),
                    "System.Threading.Tasks.Task" | "System.Threading.Tasks.Task`1"
                );
                thread = name == "System.Threading.Thread";
                direct_object = name == "System.Object" && seen.len() == 1;
                break;
            }
            if !seen.insert(t.clone()) {
                return Err(Error::TypeLoad("cyclic base class".into()));
            }
            let def = self.assembly(t.assembly)?.type_def(t.token)?.clone();
            for ft in def.fields {
                let f = self.assembly(t.assembly)?.field(ft)?.clone();
                if f.flags & 0x10 == 0 {
                    let v = self.default_for_sig(t.assembly, &f.ty, &t.generic_args, &[])?;
                    fields.insert(FieldHandle::new(t.assembly, ft, t.clone()), v);
                }
            }
            current = match def.extends {
                Some(base) => Some(self.resolve_type(t.assembly, base, &t.generic_args, &[])?),
                None => None,
            };
        }
        let fields: crate::value::FieldMap = fields.into();
        let cached = (direct_object
            && ty.token >> 24 == 2
            && ty.generic_args.is_empty()
            && ty.assembly != scalar_il::ASSEMBLY
            && !fields.is_empty() && fields.len() <= 32
            && {
                let mut remaining = 128usize;
                fields.values().all(|v| Self::small_zero_field(v, &mut remaining, 0))
            }).then(|| fields.clone());
        let object = self.allocate_instance(ty, fields, task, thread)?;
        self.register_allocated_finalizer(object, ty)?;
        if let Some(defaults) = cached && !self.has_registered_finalizer(object) {
            let cache = &mut self.direct_zero_templates;
            if cache.len() >= 256 && let Some(old) = cache.keys().next().cloned() {
                cache.remove(&old);
            }
            let mut defaults = defaults;
            defaults.freeze();
            cache.insert(ty.clone(), defaults);
        }
        Ok(object)
    }

    fn allocate_instance(
        &mut self, ty: &TypeHandle, fields: crate::value::FieldMap, task: bool, thread: bool,
    ) -> Result<ObjectRef> {
        self.reserve_object_admission(task, thread)?;
        let object = self.heap.allocate(ObjectData::Instance { ty: ty.clone(), fields })?;
        self.commit_object_admission(object, task, thread);
        Ok(object)
    }

    fn small_zero_field(value: &Value, remaining: &mut usize, depth: usize) -> bool {
        if *remaining == 0 || depth > 12 { return false; }
        *remaining -= 1;
        match value {
            Value::Null | Value::I32(0) | Value::I64(0) | Value::NativeInt(0) => true,
            Value::F32(v) => v.to_bits() == 0,
            Value::F64(v) => v.to_bits() == 0,
            Value::Struct(s) => s.fields.values().all(|v| Self::small_zero_field(v, remaining, depth + 1)),
            _ => false,
        }
    }

    /// Resolves an instance field from the most-derived declaration. A
    /// `Namespace.DeclaringType::Field` selector can address a hidden base field.
    /// Metadata order, rather than randomized HashMap order, determines lookup.
    pub(crate) fn instance_field_handle(
        &mut self,
        object: ObjectRef,
        selector: &str,
    ) -> Result<FieldHandle> {
        let ty = match self.heap.get(object)? {
            ObjectData::Instance { ty, .. } => ty.clone(),
            _ => return Err(invalid("object has no instance fields")),
        };
        self.type_instance_field_handle(&ty, selector)
    }

    pub(crate) fn type_instance_field_handle(
        &mut self,
        ty: &TypeHandle,
        selector: &str,
    ) -> Result<FieldHandle> {
        let mut current = Some(ty.clone());
        let (declaring, name) = match selector.rsplit_once("::") {
            Some((owner, name)) => (Some(owner), name),
            None => (None, selector),
        };
        let mut visited = HashSet::default();
        while let Some(ty) = current {
            if ty.is_builtin() {
                break;
            }
            if !visited.insert(ty.clone()) {
                return Err(Error::TypeLoad("cyclic base class".into()));
            }
            let definition = self.assembly(ty.assembly)?.type_def(ty.token)?.clone();
            if declaring.is_none() || declaring == Some(self.type_name(&ty)?.as_str()) {
                for token in &definition.fields {
                    let field = self.assembly(ty.assembly)?.field(*token)?;
                    if field.flags & 0x10 == 0 && field.name == name {
                        return Ok(FieldHandle::new(ty.assembly, *token, ty));
                    }
                }
            }
            current = definition
                .extends
                .map(|base| self.resolve_type(ty.assembly, base, &ty.generic_args, &[]))
                .transpose()?;
        }
        Err(Error::MissingField(selector.into()))
    }

    pub(crate) fn field_is_thread_static(&self, field: &FieldHandle) -> Result<bool> {
        if field.owner.is_builtin() {
            return Ok(false);
        }
        let assembly = self.assembly(field.assembly)?;
        let definition = assembly.field(field.token)?;
        Ok(definition.flags & 0x10 != 0
            && assembly.has_custom_attribute(field.token, "System.ThreadStaticAttribute")?)
    }

    /// Resolve the storage once. In particular ldsflda captures the current
    /// managed thread instead of reselecting TLS whenever the address is read.
    pub(crate) fn static_field_address(&mut self, field: &FieldHandle) -> VmResult<ManagedByRef> {
        self.ensure_initialized(&field.owner)?;
        if !self.field_is_thread_static(field)? {
            return Ok(ManagedByRef::Static(field.clone().into()));
        }
        let thread_id = self.thread_id;
        if !self
            .thread_statics
            .get(&thread_id)
            .is_some_and(|fields| fields.contains_key(field))
        {
            let default = self
                .thread_static_defaults
                .get(field)
                .cloned()
                .ok_or_else(|| invalid("thread-static field has no initialized default"))?;
            self.thread_statics
                .entry(thread_id)
                .or_default()
                .insert(field.clone(), default);
        }
        Ok(ManagedByRef::ThreadStatic {
            thread_id,
            field: field.clone().into(),
        })
    }

    pub(crate) fn read_static_field(&mut self, field: &FieldHandle) -> VmResult<Value> {
        let address = self.static_field_address(field)?;
        Ok(self.read_byref(&address)?)
    }

    pub(crate) fn write_static_field(&mut self, field: &FieldHandle, value: Value) -> VmResult<()> {
        let value = if field.assembly == scalar_il::ASSEMBLY {
            let word = value.as_i32()?;
            match self.assembly(field.assembly)?.field(field.token)?.ty {
                TypeSig::U1 => Value::I32(i32::from(word as u8)),
                TypeSig::I4 => Value::I32(word),
                _ => return Err(invalid("unsupported scalar IL static field type").into()),
            }
        } else { value };
        // Initialization may invoke managed code or park on another thread's
        // cctor. Keep the value rooted even after an IL stsfld popped its stack.
        let mark = self.transient_roots.len();
        self.transient_roots.push(value.clone());
        let result = self
            .static_field_address(field)
            .and_then(|address| self.write_byref(&address, value).map_err(Trap::from));
        self.transient_roots.truncate(mark);
        result
    }

    pub fn get_field(&mut self, object: ObjectRef, name: &str) -> Result<Value> {
        let field = self.instance_field_handle(object, name)?;
        self.read_byref(&ManagedByRef::Field { object, field: field.into() })
    }
    pub fn set_field(&mut self, object: ObjectRef, name: &str, value: Value) -> Result<()> {
        let field = self.instance_field_handle(object, name)?;
        self.write_byref(&ManagedByRef::Field { object, field: field.into() }, value)
    }
    pub(crate) fn object_type_data(&self, data: &ObjectData) -> TypeHandle {
        match data {
            ObjectData::Instance { ty, .. }
            | ObjectData::Boxed { ty, .. }
            | ObjectData::Delegate { ty, .. }
            | ObjectData::Exception { ty, .. }
            | ObjectData::Reflection { ty, .. } => ty.clone(),
            ObjectData::String(_) => TypeHandle::builtin(14),
            ObjectData::Array { .. } => self
                .builtins
                .get("System.Array")
                .copied()
                .map(TypeHandle::builtin)
                .unwrap_or(TypeHandle::builtin(28)),
        }
    }
    pub(crate) fn value_type(&mut self, v: &Value) -> Result<TypeHandle> {
        Ok(match v {
            Value::Token(RuntimeToken::Type(_)) => self.builtin_type("System.RuntimeTypeHandle"),
            Value::I32(_) => TypeHandle::builtin(8),
            Value::I64(_) => TypeHandle::builtin(10),
            Value::F32(_) => TypeHandle::builtin(12),
            Value::F64(_) => TypeHandle::builtin(13),
            Value::NativeInt(_) => TypeHandle::builtin(24),
            Value::Struct(v) => v.ty.clone(),
            Value::Object(o) => {
                // Read only the identity; cloning the object would copy its fields.
                let data = self.heap.get(*o)?;
                if let ObjectData::Array {
                    element_type,
                    lengths,
                    lower_bounds,
                    ..
                } = data
                {
                    let kind = if lengths.len() == 1 && lower_bounds.as_slice() == [0] {
                        CompoundTypeKind::Vector
                    } else {
                        CompoundTypeKind::Array(lengths.len())
                    };
                    let element_type = element_type.clone();
                    self.compound_type(element_type, kind)?
                } else {
                    self.object_type_data(data)
                }
            }
            Value::ByRef(r) => {
                let x = self.read_byref(r)?;
                self.value_type(&x)?
            }
            _ => return Err(invalid("value has no runtime type")),
        })
    }
    /// Whether a location of type `to` can hold `value`, interfaces included.
    pub fn is_assignable(&mut self, value: &Value, to: &TypeHandle) -> Result<bool> {
        self.assignable(value, to)
    }
    pub(crate) fn assignable(&mut self, value: &Value, to: &TypeHandle) -> Result<bool> {
        if matches!(value, Value::Null) {
            return Ok(!self.is_value_type(to)?);
        }
        if let (Some(inner), Value::Object(object)) = (self.nullable_inner(to)?, value) {
            return Ok(
                matches!(self.heap.get(*object)?, ObjectData::Boxed { ty, .. } if ty == &inner),
            );
        }
        let actual = self.value_type(value)?;
        self.type_assignable(&actual, to)
    }
    pub fn type_assignable(&mut self, actual: &TypeHandle, to: &TypeHandle) -> Result<bool> {
        if actual == to {
            return Ok(true);
        }
        let key = (actual.clone(), to.clone());
        if let Some(&known) = self.assignable_cache.get(&key) {
            return Ok(known);
        }
        let result = self.assignable_types_inner(actual, to, &mut HashSet::default(), 0)?;
        if self.binding_frozen {
            self.assignable_cache.insert(key, result);
        }
        Ok(result)
    }
    fn assignable_types_inner(
        &mut self,
        actual: &TypeHandle,
        to: &TypeHandle,
        active: &mut HashSet<(TypeHandle, TypeHandle)>,
        depth: usize,
    ) -> Result<bool> {
        if actual == to {
            return Ok(true);
        }
        if [actual, to].iter().any(|ty| {
            matches!(
                self.compound_elements.get(*ty),
                Some((_, CompoundTypeKind::ByRef | CompoundTypeKind::Pointer))
            )
        }) {
            return Ok(false);
        }
        if to == &TypeHandle::builtin(28) {
            return Ok(true);
        }
        if depth > 128 {
            return Err(Error::TypeLoad(
                "assignability nesting exceeds 128 levels".into(),
            ));
        }
        let pair = (actual.clone(), to.clone());
        if !active.insert(pair.clone()) {
            return Ok(false);
        }
        let result = (|| {
            let wanted = self.base_type_name(to)?;
            let mut work = vec![(actual.clone(), 0usize)];
            let mut seen = HashSet::default();
            while let Some((t, hierarchy_depth)) = work.pop() {
                if !seen.insert(t.clone()) {
                    continue;
                }
                if hierarchy_depth > 128 {
                    return Err(Error::TypeLoad(
                        "cyclic or excessively deep assignability hierarchy".into(),
                    ));
                }
                if &t == to || self.variant_type_match(&t, to, active, depth + 1)? {
                    return Ok(true);
                }
                if let Some((element, rank)) = self.array_types.get(&t).cloned() {
                    if to.is_builtin()
                        && to.generic_args.is_empty()
                        && [
                            "System.Array",
                            "System.Collections.IEnumerable",
                            "System.Collections.ICollection",
                            "System.Collections.IList",
                            "System.ICloneable",
                            "System.Collections.IStructuralComparable",
                            "System.Collections.IStructuralEquatable",
                        ]
                        .contains(&wanted.as_str())
                    {
                        return Ok(true);
                    }
                    if let Some((dest, dest_rank)) = self.array_types.get(to).cloned() {
                        let actual_kind = self.compound_elements.get(&t).map(|(_, kind)| *kind);
                        let target_kind = self.compound_elements.get(to).map(|(_, kind)| *kind);
                        if rank == dest_rank
                            && (actual_kind == target_kind
                                || actual_kind == Some(CompoundTypeKind::Vector)
                                    && target_kind == Some(CompoundTypeKind::Array(1)))
                            && (self.array_reduced_type_match(&element, &dest)?
                                || self.variance_reference_type(&element)?
                                    && self.variance_reference_type(&dest)?
                                    && self.assignable_types_inner(
                                        &element,
                                        &dest,
                                        active,
                                        depth + 1,
                                    )?)
                        {
                            return Ok(true);
                        }
                    }
                    // CLI vector arrays expose these interfaces using their
                    // covariant array conversions, even for invariant IList<T>.
                    if self.compound_elements.get(&t).map(|(_, kind)| *kind)
                        == Some(CompoundTypeKind::Vector)
                        && to.is_builtin()
                        && to.generic_args.len() == 1
                        && [
                            "System.Collections.Generic.IEnumerable`1",
                            "System.Collections.Generic.IReadOnlyCollection`1",
                            "System.Collections.Generic.IReadOnlyList`1",
                            "System.Collections.Generic.ICollection`1",
                            "System.Collections.Generic.IList`1",
                        ]
                        .contains(&wanted.as_str())
                    {
                        let dest = &to.generic_args[0];
                        if self.array_reduced_type_match(&element, dest)?
                            || self.variance_reference_type(&element)?
                                && self.variance_reference_type(dest)?
                                && self.assignable_types_inner(&element, dest, active, depth + 1)?
                        {
                            return Ok(true);
                        }
                    }
                    continue;
                }
                if self.is_generic_parameter(&t) {
                    work.extend(
                        self.generic_parameter_constraints(&t)?
                            .into_iter()
                            .map(|parent| (parent, hierarchy_depth + 1)),
                    );
                    if self.is_value_type(&t)? {
                        work.push((self.builtin_type("System.ValueType"), hierarchy_depth + 1));
                    }
                } else if t.is_builtin() {
                    work.extend(
                        self.builtin_supertypes(&t)?
                            .into_iter()
                            .map(|parent| (parent, hierarchy_depth + 1)),
                    );
                } else {
                    let def = {
                        let d = self.assembly(t.assembly)?.type_def(t.token)?;
                        struct Parents { interfaces: Vec<u32>, extends: Option<u32> }
                        Parents { interfaces: d.interfaces.clone(), extends: d.extends }
                    };
                    // An open generic definition's parents name its own
                    // formal parameters (List<> implements IList<T>, not IList<>).
                    let args = if t.generic_args.is_empty() { self.formal_generic_args(&t)? } else { (t.generic_args.clone()).into() };
                    for interface in def.interfaces {
                        work.push((
                            self.resolve_type(t.assembly, interface, &args, &[])?,
                            hierarchy_depth + 1,
                        ));
                    }
                    if let Some(base) = def.extends {
                        work.push((
                            self.resolve_type(t.assembly, base, &args, &[])?,
                            hierarchy_depth + 1,
                        ));
                    }
                }
            }
            Ok(false)
        })();
        active.remove(&pair);
        result
    }
    fn variance_reference_type(&mut self, ty: &TypeHandle) -> Result<bool> {
        if self.is_generic_parameter(ty) {
            return self.generic_parameter_is_reference(ty);
        }
        if ty.is_builtin() {
            let name = self.base_type_name(ty)?;
            if name == "System.Collections.Generic.KeyValuePair`2"
                || name.contains("+Enumerator")
                || name.starts_with("System.Nullable`")
            {
                return Ok(false);
            }
        }
        Ok(!self.is_value_type(ty)?)
    }
    fn variant_type_match(
        &mut self,
        actual: &TypeHandle,
        to: &TypeHandle,
        active: &mut HashSet<(TypeHandle, TypeHandle)>,
        depth: usize,
    ) -> Result<bool> {
        if actual.assembly != to.assembly
            || actual.token != to.token
            || actual.generic_args.len() != to.generic_args.len()
            || actual.generic_args.is_empty()
        {
            return Ok(false);
        }
        let mut variance = vec![0u16; actual.generic_args.len()];
        if actual.is_builtin() {
            let name = self.base_type_name(actual)?;
            match name.as_str() {
                "System.Collections.Generic.IEnumerable`1"
                | "System.Collections.Generic.IEnumerator`1"
                | "System.Collections.Generic.IReadOnlyCollection`1"
                | "System.Collections.Generic.IReadOnlyList`1"
                | "System.Collections.Generic.IAsyncEnumerable`1"
                | "System.Collections.Generic.IAsyncEnumerator`1"
                | "System.Threading.Tasks.Sources.IValueTaskSource`1"
                | "System.IObservable`1"
                | "System.Linq.IOrderedEnumerable`1"
                | "System.Linq.IGrouping`2" => variance.fill(1),
                "System.Collections.Generic.IComparer`1"
                | "System.Collections.Generic.IEqualityComparer`1"
                | "System.IComparable`1"
                | "System.IObserver`1"
                | "System.Predicate`1"
                | "System.Comparison`1" => variance.fill(2),
                "System.Converter`2" if variance.len() == 2 => {
                    variance[0] = 2;
                    variance[1] = 1;
                }
                n if n.starts_with("System.Action`") => variance.fill(2),
                n if n.starts_with("System.Func`") => {
                    variance.fill(2);
                    if let Some(last) = variance.last_mut() {
                        *last = 1;
                    }
                }
                _ => {}
            }
        } else {
            let def = self
                .assembly(actual.assembly)?
                .type_def(actual.token)?
                .clone();
            let delegate = if let Some(base) = def.extends {
                let base = self.resolve_type(actual.assembly, base, &actual.generic_args, &[])?;
                base.is_builtin()
                    && matches!(
                        self.base_type_name(&base)?.as_str(),
                        "System.Delegate" | "System.MulticastDelegate"
                    )
            } else {
                false
            };
            if def.flags & 0x20 != 0 || delegate {
                for param in &self.assembly(actual.assembly)?.generic_params {
                    if param.owner == actual.token {
                        let flag = param.flags & 3;
                        if flag == 3 {
                            return Err(Error::TypeLoad("invalid generic variance flag".into()));
                        }
                        let slot = variance.get_mut(param.number as usize).ok_or_else(|| {
                            Error::TypeLoad("generic variance arity mismatch".into())
                        })?;
                        *slot = flag;
                    }
                }
            }
        }
        for ((from, to), flag) in actual
            .generic_args
            .iter()
            .zip(&to.generic_args)
            .zip(variance)
        {
            if from == to {
                continue;
            }
            if flag == 0
                || !self.variance_reference_type(from)?
                || !self.variance_reference_type(to)?
            {
                return Ok(false);
            }
            let compatible = if flag == 1 {
                self.assignable_types_inner(from, to, active, depth + 1)?
            } else {
                self.assignable_types_inner(to, from, active, depth + 1)?
            };
            if !compatible {
                return Ok(false);
            }
        }
        Ok(true)
    }
    fn builtin_supertypes(&mut self, ty: &TypeHandle) -> Result<Vec<TypeHandle>> {
        if let Some(parents) = self.reflection_supplemental_parents(ty)? {
            return Ok(parents);
        }
        let name = self.base_type_name(ty)?;
        let args = &ty.generic_args;
        let mut parents: Vec<(&str, Vec<TypeHandle>)> = Vec::new();
        parents.extend(numeric_types::parents(&name, ty));
        parents.extend(immutable_collections::parents(self, &name, ty)?);
        parents.extend(tasks::channel_parents(&name, ty));
        parents.extend(regex::parents(self, &name, ty));
        parents.extend(tasks::buffer_parents(&name, ty));
        parents.extend(tasks::pipeline_parents(&name, ty));
        parents.extend(core_identity::parents(&name, ty));
        parents.extend(safe_handles::parents(&name, ty));
        parents.extend(comparers::parents(self, &name, ty));
        if gc_control::is_enum(&name) && args.is_empty() {
            parents.push(("System.Enum", vec![]));
        }
        if name == "System.Buffers.MemoryHandle" {
            parents.push(("System.IDisposable", vec![]));
        }
        if matches!(
            name.as_str(),
            "System.Memory`1" | "System.ReadOnlyMemory`1" | "System.SequencePosition"
        ) {
            parents.push(("System.IEquatable`1", vec![ty.clone()]));
        }
        if name == "System.Threading.Tasks.ValueTask" && args.is_empty()
            || name == "System.Threading.Tasks.ValueTask`1" && args.len() == 1
        {
            parents.push(("System.IEquatable`1", vec![ty.clone()]));
        }
        if let Some(parent) = custom_attributes::parent(&name) {
            parents.push((parent, vec![]));
        }
        if let Some(parent) = json::parent(&name) {
            parents.push((parent, vec![]));
        }
        if matches!(
            name.as_str(),
            "System.Type"
                | "System.Reflection.MemberInfo"
                | "System.Reflection.ParameterInfo"
                | "System.Reflection.Assembly"
                | "System.Reflection.Module"
        ) {
            parents.push(("System.Reflection.ICustomAttributeProvider", vec![]));
        }
        if name == "System.Type" {
            parents.push(("System.Reflection.MemberInfo", vec![]));
        }
        match name.as_str() {
            "System.Runtime.Serialization.Formatters.Binary.BinaryFormatter" => {
                parents.push(("System.Runtime.Serialization.IFormatter", vec![]));
            }
            "System.Security.PermissionSet" => {
                parents.push(("System.Collections.ICollection", vec![]));
                parents.push(("System.Collections.IEnumerable", vec![]));
                parents.push(("System.Runtime.Serialization.IDeserializationCallback", vec![]));
                parents.push(("System.Security.ISecurityEncodable", vec![]));
                parents.push(("System.Security.IStackWalk", vec![]));
            }
            "System.AppDomain" | "System.Runtime.Remoting.ObjectHandle" => {
                parents.push(("System.MarshalByRefObject", vec![]));
            }
            "System.OrdinalStringComparer" | "System.CultureAwareStringComparer" => {
                parents.push(("System.StringComparer", vec![]))
            }
            "System.StringComparer" => {
                parents.push((
                    "System.Collections.Generic.IComparer`1",
                    vec![TypeHandle::builtin(14)],
                ));
                parents.push((
                    "System.Collections.Generic.IEqualityComparer`1",
                    vec![TypeHandle::builtin(14)],
                ));
                parents.push(("System.Collections.IComparer", vec![]));
                parents.push(("System.Collections.IEqualityComparer", vec![]));
            }
            "System.Globalization.CultureInfo" => {
                parents.push(("System.IFormatProvider", vec![]));
                parents.push(("System.ICloneable", vec![]));
            }
            "System.Decimal" => {
                parents.push(("System.ValueType", vec![]));
                parents.push(("System.IComparable", vec![]));
                parents.push(("System.IComparable`1", vec![ty.clone()]));
                parents.push(("System.IEquatable`1", vec![ty.clone()]));
                parents.push(("System.IFormattable", vec![]));
                parents.push(("System.ISpanFormattable", vec![]));
                parents.push(("System.IUtf8SpanFormattable", vec![]));
                parents.push(("System.IConvertible", vec![]));
            }
            "System.ISpanFormattable" => {
                parents.push(("System.IFormattable", vec![]));
            }
            "System.Threading.Tasks.ThreadPoolTaskScheduler"
            | "System.Threading.Tasks.SynchronizationContextTaskScheduler" => {
                parents.push(("System.Threading.Tasks.TaskScheduler", vec![]));
            }
            "System.Reflection.ParameterModifier" => {
                parents.push(("System.ValueType", vec![]));
            }
            "System.Runtime.InteropServices.GCHandle" => {
                parents.push(("System.ValueType", vec![]));
                parents.push(("System.IEquatable`1", vec![ty.clone()]));
            }
            "System.Threading.AsyncFlowControl" => {
                parents.push(("System.ValueType", vec![]));
                parents.push(("System.IDisposable", vec![]));
                parents.push(("System.IEquatable`1", vec![ty.clone()]));
            }
            "System.Threading.AsyncLocalValueChangedArgs`1" => {
                parents.push(("System.ValueType", vec![]))
            }
            "System.Threading.ExecutionContext"
            | "System.Threading.SemaphoreSlim"
            | "System.Threading.ManualResetEventSlim"
            | "System.Threading.CountdownEvent"
            | "System.Threading.ReaderWriterLockSlim"
            | "System.Threading.Barrier" => parents.push(("System.IDisposable", vec![])),
            "System.Threading.ThreadLocal`1" if args.len() == 1 => {
                parents.push(("System.IDisposable", vec![]))
            }
            "System.Threading.ManualResetEvent" | "System.Threading.AutoResetEvent" => {
                parents.push(("System.Threading.EventWaitHandle", vec![]))
            }
            "System.Threading.EventWaitHandle"
            | "System.Threading.Semaphore"
            | "System.Threading.Mutex" => parents.push(("System.Threading.WaitHandle", vec![])),
            "System.Threading.WaitHandle" => {
                parents.push(("System.MarshalByRefObject", vec![]));
                parents.push(("System.IDisposable", vec![]));
            }
            "System.Threading.Timer" => {
                parents.push(("System.MarshalByRefObject", vec![]));
                parents.push(("System.Threading.ITimer", vec![]));
            }
            "System.TimeProvider+SystemTimeProviderTimer" => {
                parents.push(("System.Threading.ITimer", vec![]));
            }
            "System.Threading.ITimer" => {
                parents.push(("System.IDisposable", vec![]));
                parents.push(("System.IAsyncDisposable", vec![]));
            }
            "System.TimeProvider+SystemTimeProvider" => {
                parents.push(("System.TimeProvider", vec![]));
            }
            "System.DateTimeKind"
            | "System.Net.Sockets.AddressFamily" | "System.DayOfWeek"
            | "System.MidpointRounding"
            | "System.Globalization.NumberStyles"
            | "System.TypeCode"
            | "System.Threading.ThreadState"
            | "System.Threading.ThreadPriority"
            | "System.Threading.ApartmentState"
            | "System.Threading.EventResetMode"
            | "System.Threading.LockRecursionPolicy"
            | "System.Runtime.Serialization.StreamingContextStates"
            | "System.Reflection.ResourceLocation"
            | "System.Reflection.BindingFlags"
            | "System.Reflection.CallingConventions"
            | "System.Globalization.UnicodeCategory"
            | "System.Buffers.OperationStatus"
            | "System.StringSplitOptions"
                    | "System.Base64FormattingOptions"
                    | "System.Collections.Specialized.NotifyCollectionChangedAction"
            | "System.Threading.Tasks.TaskCreationOptions"
            | "System.Threading.Tasks.TaskContinuationOptions"
            | "System.Threading.Channels.BoundedChannelFullMode"
            | "System.Text.RegularExpressions.RegexOptions"
            | "System.Text.RegularExpressions.RegexParseError"
            | "System.Reflection.AssemblyNameFlags"
            | "System.Reflection.AssemblyContentType"
            | "System.Reflection.ProcessorArchitecture"
            | "System.Configuration.Assemblies.AssemblyHashAlgorithm"
            | "System.Configuration.Assemblies.AssemblyVersionCompatibility"
            | "System.Reflection.GenericParameterAttributes"
            | "System.AttributeTargets"
            | "System.Reflection.FieldAttributes"
            | "System.Reflection.MemberTypes"
            | "System.Reflection.ParameterAttributes"
            | "System.Reflection.PropertyAttributes"
            | "System.Reflection.EventAttributes"
            | "System.Globalization.CompareOptions"
            | "System.Globalization.CultureTypes"
            | "System.StringComparison"
            | "System.Runtime.InteropServices.GCHandleType"
                    | "System.Runtime.InteropServices.DllImportSearchPath"
            | "System.Threading.Tasks.ConfigureAwaitOptions"
            | "System.Threading.Tasks.Sources.ValueTaskSourceStatus"
            | "System.Threading.Tasks.Sources.ValueTaskSourceOnCompletedFlags" => {
                parents.push(("System.Enum", vec![]))
            }
            "System.Text.Rune" => {
                parents.push(("System.IFormattable", vec![]));
                parents.push(("System.ISpanFormattable", vec![]));
                parents.push(("System.IUtf8SpanFormattable", vec![]));
                parents.push(("System.ValueType", vec![]));
                parents.push(("System.IComparable", vec![]));
                parents.push(("System.IComparable`1", vec![ty.clone()]));
                parents.push(("System.IEquatable`1", vec![ty.clone()]));
            }
            "System.Text.StringRuneEnumerator" => {
                let rune = self.builtin_type("System.Text.Rune");
                parents.push(("System.ValueType", vec![]));
                parents.push((
                    "System.Collections.Generic.IEnumerable`1",
                    vec![rune.clone()],
                ));
                parents.push(("System.Collections.Generic.IEnumerator`1", vec![rune]));
                parents.push(("System.Collections.IEnumerable", vec![]));
                parents.push(("System.Collections.IEnumerator", vec![]));
                parents.push(("System.IDisposable", vec![]));
            }
            "System.Numerics.BigInteger" => {
                parents.push(("System.ValueType", vec![]));
                parents.push(("System.IComparable", vec![]));
                parents.push(("System.IComparable`1", vec![ty.clone()]));
                parents.push(("System.IEquatable`1", vec![ty.clone()]));
                parents.push(("System.IFormattable", vec![]));
                parents.push(("System.ISpanFormattable", vec![]));
                parents.push(("System.IUtf8SpanFormattable", vec![]));
                parents.push(("System.IParsable`1", vec![ty.clone()]));
                parents.push(("System.ISpanParsable`1", vec![ty.clone()]));
                parents.push(("System.IUtf8SpanParsable`1", vec![ty.clone()]));
                // Assignability is distinct from executable static slots. Only
                // selected Parse/TryParse slots have an intrinsic dispatch;
                // every other generic-math slot remains explicitly unsupported.
                parents.push(("System.Numerics.INumberBase`1", vec![ty.clone()]));
            }
            "System.ISpanParsable`1" if args.len() == 1 => {
                parents.push(("System.IParsable`1", (args.clone()).into()));
            }
            "System.Guid" => {
                parents.push(("System.ValueType", vec![]));
                parents.push(("System.IComparable", vec![]));
                parents.push(("System.IComparable`1", vec![ty.clone()]));
                parents.push(("System.IEquatable`1", vec![ty.clone()]));
                parents.push(("System.IFormattable", vec![]));
                parents.push(("System.ISpanFormattable", vec![]));
                parents.push(("System.IUtf8SpanFormattable", vec![]));
                parents.push(("System.ISpanParsable`1", vec![ty.clone()]));
                parents.push(("System.IParsable`1", vec![ty.clone()]));
            }
            "System.TimeSpan" | "System.DateTime" | "System.DateTimeOffset"
            | "System.DateOnly" | "System.TimeOnly" => {
                parents.push(("System.ValueType", vec![]));
                parents.push(("System.IComparable", vec![]));
                parents.push(("System.IComparable`1", vec![ty.clone()]));
                parents.push(("System.IEquatable`1", vec![ty.clone()]));
                parents.push(("System.IFormattable", vec![]));
                if matches!(self.base_type_name(ty)?.as_str(), "System.DateOnly" | "System.TimeOnly") {
                    parents.push(("System.ISpanFormattable", vec![]));
                    parents.push(("System.IUtf8SpanFormattable", vec![]));
                    parents.push(("System.ISpanParsable`1", vec![ty.clone()]));
                    parents.push(("System.IParsable`1", vec![ty.clone()]));
                }
            }
            "UnityClr.LinqOrdered`1" if args.len() == 1 => {
                parents.push(("System.Linq.IOrderedEnumerable`1", (args.clone()).into()));
            }
            "System.Linq.IOrderedEnumerable`1" if args.len() == 1 => {
                parents.push(("System.Collections.Generic.IEnumerable`1", (args.clone()).into()));
            }
            "UnityClr.LinqGrouping`2" if args.len() == 2 => {
                parents.push(("System.Linq.IGrouping`2", (args.clone()).into()));
                parents.push(("System.Collections.Generic.IList`1", vec![args[1].clone()]));
            }
            "System.Linq.IGrouping`2" if args.len() == 2 => {
                parents.push((
                    "System.Collections.Generic.IEnumerable`1",
                    vec![args[1].clone()],
                ));
            }
            "UnityClr.LinqLookup`2" if args.len() == 2 => {
                parents.push(("System.Linq.ILookup`2", (args.clone()).into()));
            }
            "System.Linq.ILookup`2" if args.len() == 2 => {
                let mut grouping = self.builtin_type("System.Linq.IGrouping`2");
                grouping.generic_args = args.clone();
                parents.push(("System.Collections.Generic.IEnumerable`1", vec![grouping]));
            }
            "UnityClr.LinqComparer`1" if args.len() == 1 => {
                parents.push(("System.Collections.Generic.Comparer`1", (args.clone()).into()));
            }
            "System.Collections.Generic.Comparer`1" if args.len() == 1 => {
                parents.push(("System.Collections.Generic.IComparer`1", (args.clone()).into()));
                parents.push(("System.Collections.IComparer", vec![]));
            }
            "UnityClr.LinqEnumerable`1" if args.len() == 1 => {
                parents.push(("System.Collections.Generic.IEnumerable`1", (args.clone()).into()))
            }
            "UnityClr.LoadContextAllIterator" if args.is_empty() => {
                let element = self.builtin_type("System.Runtime.Loader.AssemblyLoadContext");
                parents.push(("System.Collections.Generic.IEnumerable`1", vec![element.clone()]));
                parents.push(("System.Collections.Generic.IEnumerator`1", vec![element]));
            }
            "UnityClr.BlockingAsyncEnumerable`1" if args.len() == 1 => {
                parents.push(("System.Collections.Generic.IEnumerable`1", (args.clone()).into()))
            }
            "UnityClr.BlockingAsyncEnumerator`1" if args.len() == 1 => {
                parents.push(("System.Collections.Generic.IEnumerator`1", (args.clone()).into()))
            }
            "UnityClr.TypedArrayEnumerator`1" if args.len() == 1 => {
                parents.push(("System.Collections.Generic.IEnumerator`1", (args.clone()).into()));
            }
            "UnityClr.TypedArrayEnumerator"
            | "System.Runtime.Serialization.SerializationInfoEnumerator" => {
                parents.push(("System.Collections.IEnumerator", vec![]));
            }
            "System.Runtime.Serialization.FormatterConverter" => {
                parents.push(("System.Runtime.Serialization.IFormatterConverter", vec![]));
            }
            "System.DBNull" => {
                parents.push(("System.IConvertible", vec![]));
            }
            "System.DefaultBinder" => {
                parents.push(("System.Reflection.Binder", vec![]));
            }
            "System.Runtime.CompilerServices.CustomConstantAttribute"
            | "System.Runtime.CompilerServices.DecimalConstantAttribute" => {
                parents.push(("System.Attribute", vec![]));
            }
            "System.Runtime.CompilerServices.DateTimeConstantAttribute" => {
                parents.push((
                    "System.Runtime.CompilerServices.CustomConstantAttribute",
                    vec![],
                ));
            }
            "UnityClr.LinqEnumerator`1" if args.len() == 1 => {
                parents.push(("System.Collections.Generic.IEnumerator`1", (args.clone()).into()))
            }
            "System.Threading.CancellationTokenRegistration" => {
                parents.push(("System.ValueType", vec![]));
                parents.push(("System.IDisposable", vec![]));
                parents.push(("System.IAsyncDisposable", vec![]));
                parents.push(("System.IEquatable`1", vec![ty.clone()]));
            }
            "System.Threading.CancellationToken" => {
                parents.push(("System.ValueType", vec![]));
                parents.push(("System.IEquatable`1", vec![ty.clone()]));
            }
            "System.Threading.CancellationTokenSource" => {
                parents.push(("System.IDisposable", vec![]))
            }
            "System.Threading.Tasks.Task" => {
                parents.push(("System.IDisposable", vec![]));
                parents.push(("System.IAsyncResult", vec![]));
            }
            "System.Collections.Concurrent.BlockingCollection`1" if args.len() == 1 => {
                parents.push(("System.Collections.Generic.IEnumerable`1", (args.clone()).into()));
                parents.push((
                    "System.Collections.Generic.IReadOnlyCollection`1",
                    (args.clone()).into(),
                ));
                parents.push(("System.Collections.ICollection", vec![]));
                parents.push(("System.IDisposable", vec![]));
            }
            "System.Collections.Concurrent.BlockingCollection`1+<GetConsumingEnumerable>d__68"
                if args.len() == 1 =>
            {
                parents.push(("System.Collections.Generic.IEnumerable`1", (args.clone()).into()));
                parents.push(("System.Collections.Generic.IEnumerator`1", (args.clone()).into()));
            }
            "System.Runtime.CompilerServices.ICriticalNotifyCompletion" => {
                parents.push(("System.Runtime.CompilerServices.INotifyCompletion", vec![]));
            }
            "System.Collections.Generic.IAsyncEnumerator`1" if args.len() == 1 => {
                parents.push(("System.IAsyncDisposable", vec![]));
            }
            n if tasks::is_task_value_type(n) => {
                parents.push(("System.ValueType", vec![]));
                if n.contains("Awaiter") {
                    parents.push((
                        "System.Runtime.CompilerServices.ICriticalNotifyCompletion",
                        vec![],
                    ));
                }
            }
            "System.Resources.RuntimeResourceSet" => {
                parents.push(("System.Resources.ResourceSet", vec![]));
            }
            "System.Resources.ResourceSet" => {
                parents.push(("System.IDisposable", vec![]));
                parents.push(("System.Collections.IEnumerable", vec![]));
            }
            "System.Resources.ResourceReader" => {
                parents.push(("System.Resources.IResourceReader", vec![]));
            }
            "System.Resources.IResourceReader" => {
                parents.push(("System.IDisposable", vec![]));
                parents.push(("System.Collections.IEnumerable", vec![]));
            }
            "UnityClr.ResourceEnumerator" => {
                parents.push(("System.Collections.IDictionaryEnumerator", vec![]));
            }
            "System.Runtime.CompilerServices.ConditionalWeakTable`2" if args.len() == 2 => {
                let mut pair = self.builtin_type("System.Collections.Generic.KeyValuePair`2");
                pair.generic_args = args.clone();
                parents.push(("System.Collections.Generic.IEnumerable`1", vec![pair]));
            }
            "System.Runtime.CompilerServices.ConditionalWeakTable`2+Enumerator"
                if args.len() == 2 =>
            {
                let mut pair = self.builtin_type("System.Collections.Generic.KeyValuePair`2");
                pair.generic_args = args.clone();
                parents.push(("System.Collections.Generic.IEnumerator`1", vec![pair]));
            }
            "System.Reflection.RuntimeAssembly" => {
                parents.push(("System.Reflection.Assembly", vec![]))
            }
            "UnityClr.ManifestResourceStream" => {
                parents.push(("System.IO.UnmanagedMemoryStream", vec![]))
            }
            "UnityClr.ZipEntryStream" | "UnityClr.ZipBoundedStream" | "UnityClr.ZipOutputStream" => {
                parents.push(("System.IO.Stream", vec![]))
            }
            "System.IO.UnmanagedMemoryStream" => parents.push(("System.IO.Stream", vec![])),
            "System.Runtime.CompilerServices.ConditionalWeakTable`2+CreateValueCallback"
                if args.len() == 2 =>
            {
                parents.push(("System.MulticastDelegate", vec![]));
            }
            "System.Collections.Concurrent.ConcurrentQueue`1"
            | "System.Collections.Concurrent.ConcurrentStack`1"
            | "System.Collections.Concurrent.ConcurrentBag`1"
                if args.len() == 1 =>
            {
                parents.push((
                    "System.Collections.Concurrent.IProducerConsumerCollection`1",
                    (args.clone()).into(),
                ));
                parents.push((
                    "System.Collections.Generic.IReadOnlyCollection`1",
                    (args.clone()).into(),
                ));
            }
            "System.Collections.Concurrent.IProducerConsumerCollection`1" if args.len() == 1 => {
                parents.push(("System.Collections.Generic.IEnumerable`1", (args.clone()).into()));
                parents.push(("System.Collections.ICollection", vec![]));
            }
            "System.Collections.Concurrent.ConcurrentDictionary`2" if args.len() == 2 => {
                parents.push(("System.Collections.Generic.IDictionary`2", (args.clone()).into()));
                parents.push((
                    "System.Collections.Generic.IReadOnlyDictionary`2",
                    (args.clone()).into(),
                ));
                parents.push(("System.Collections.IDictionary", vec![]));
            }
            "UnityClr.ConcurrentSnapshotEnumerator`1" if args.len() == 1 => {
                parents.push(("System.Collections.Generic.IEnumerator`1", (args.clone()).into()));
            }
            "System.Collections.Concurrent.ConcurrentBag`1+Enumerator" if args.len() == 1 => {
                parents.push(("System.Collections.Generic.IEnumerator`1", (args.clone()).into()));
            }
            "System.Text.Json.JsonDocument" => parents.push(("System.IDisposable", vec![])),
            "System.Text.Json.JsonValueKind"
            | "System.Text.Json.JsonCommentHandling"
            | "System.Text.Json.JsonSerializerDefaults"
            | "System.Text.Json.Serialization.JsonIgnoreCondition"
            | "System.Text.Json.Serialization.JsonNumberHandling" => {
                parents.push(("System.Enum", vec![]))
            }
            "System.Text.Json.JsonCamelCaseNamingPolicy" => {
                parents.push(("System.Text.Json.JsonNamingPolicy", vec![]))
            }
            "System.Text.Json.JsonReaderException" => {
                parents.push(("System.Text.Json.JsonException", vec![]))
            }
            "System.Text.Json.JsonElement+ArrayEnumerator" => {
                let element = self.builtin_type("System.Text.Json.JsonElement");
                parents.push((
                    "System.Collections.Generic.IEnumerable`1",
                    vec![element.clone()],
                ));
                parents.push(("System.Collections.Generic.IEnumerator`1", vec![element]));
            }
            "System.Text.Json.JsonElement+ObjectEnumerator" => {
                let element = self.builtin_type("System.Text.Json.JsonProperty");
                parents.push((
                    "System.Collections.Generic.IEnumerable`1",
                    vec![element.clone()],
                ));
                parents.push(("System.Collections.Generic.IEnumerator`1", vec![element]));
            }
            "UnityClr.ConcurrentDictionaryEnumerator`2" if args.len() == 2 => {
                let mut pair = self.builtin_type("System.Collections.Generic.KeyValuePair`2");
                pair.generic_args = args.clone();
                parents.push(("System.Collections.Generic.IEnumerator`1", vec![pair]));
            }
            "UnityClr.ConcurrentDictionaryObjectEnumerator`2" if args.len() == 2 => {
                parents.push(("System.Collections.IDictionaryEnumerator", vec![]));
            }
            "UnityClr.ConcurrentSnapshotCollection`1" if args.len() == 1 => {
                parents.push(("System.Collections.Generic.IList`1", (args.clone()).into()));
                parents.push(("System.Collections.Generic.IReadOnlyList`1", (args.clone()).into()));
                parents.push(("System.Collections.IList", vec![]));
            }
            "System.Threading.Tasks.Task`1" => {
                parents.push(("System.Threading.Tasks.Task", vec![]))
            }
            "System.Threading.Tasks.TaskCanceledException" => {
                parents.push(("System.OperationCanceledException", vec![]))
            }
            "System.IO.MemoryStream" | "System.IO.FileStream" => {
                parents.push(("System.IO.Stream", vec![]))
            }
            "System.IO.UnmanagedMemoryStreamWrapper" => {
                parents.push(("System.IO.MemoryStream", vec![]))
            }
            "System.IO.Stream" => {
                parents.push(("System.MarshalByRefObject", vec![]));
                parents.push(("System.IDisposable", vec![]));
                parents.push(("System.IAsyncDisposable", vec![]));
            }
            "System.Net.IPEndPoint" | "System.Net.DnsEndPoint" => parents.push(("System.Net.EndPoint", vec![])),
            "System.Net.SocketAddress" => parents.push(("System.IEquatable`1", vec![ty.clone()])),
            "System.IO.StreamReader" => parents.push(("System.IO.TextReader", vec![])),
            "System.IO.StreamWriter" => parents.push(("System.IO.TextWriter", vec![])),
            "System.IO.TextReader" | "System.IO.TextWriter" => {
                parents.push(("System.MarshalByRefObject", vec![]));
                parents.push(("System.IDisposable", vec![]));
            }
            "System.IO.DirectoryInfo" => parents.push(("System.IO.FileSystemInfo", vec![])),
            "System.IO.FileSystemInfo" => parents.push(("System.MarshalByRefObject", vec![])),
            "System.IO.FileNotFoundException"
            | "System.IO.DirectoryNotFoundException"
            | "System.IO.EndOfStreamException"
            | "System.IO.PathTooLongException" => parents.push(("System.IO.IOException", vec![])),
            "System.IO.IOException" => parents.push(("System.SystemException", vec![])),
            "System.ObjectDisposedException" => {
                parents.push(("System.InvalidOperationException", vec![]))
            }
            "System.Text.EncoderFallbackException" | "System.Text.DecoderFallbackException" => {
                parents.push(("System.ArgumentException", vec![]))
            }
            "System.Text.UTF8Encoding"
            | "System.Text.UnicodeEncoding"
            | "System.Text.ASCIIEncoding"
            | "System.Text.UTF32Encoding"
            | "System.Text.Latin1Encoding"
            | "System.Text.SBCSCodePageEncoding" => parents.push(("System.Text.Encoding", vec![])),
            "System.Text.Encoding" => parents.push(("System.ICloneable", vec![])),
            "System.Text.EncoderNLS" => parents.push(("System.Text.Encoder", vec![])),
            "System.Text.DecoderNLS" => parents.push(("System.Text.Decoder", vec![])),
            "System.Text.EncoderReplacementFallback"
            | "System.Text.EncoderExceptionFallback"
            | "System.Text.EncoderLatin1BestFitFallback"
            | "System.Text.InternalEncoderBestFitFallback" => {
                parents.push(("System.Text.EncoderFallback", vec![]))
            }
            "System.Text.DecoderReplacementFallback" | "System.Text.DecoderExceptionFallback" => {
                parents.push(("System.Text.DecoderFallback", vec![]))
            }
            "System.Text.EncoderReplacementFallbackBuffer"
            | "System.Text.EncoderExceptionFallbackBuffer"
            | "System.Text.EncoderLatin1BestFitFallbackBuffer"
            | "System.Text.InternalEncoderBestFitFallbackBuffer" => {
                parents.push(("System.Text.EncoderFallbackBuffer", vec![]))
            }
            "System.Text.DecoderReplacementFallbackBuffer"
            | "System.Text.DecoderExceptionFallbackBuffer" => {
                parents.push(("System.Text.DecoderFallbackBuffer", vec![]))
            }
            "System.Text.CodePagesEncodingProvider" => {
                parents.push(("System.Text.EncodingProvider", vec![]))
            }
            "System.Collections.Generic.List`1"
            | "System.Collections.ObjectModel.Collection`1"
            | "System.Collections.ObjectModel.ReadOnlyCollection`1"
                if args.len() == 1 =>
            {
                for name in [
                    "System.Collections.Generic.IList`1",
                    "System.Collections.Generic.IReadOnlyList`1",
                    "System.Collections.IList",
                ] {
                    parents.push((
                        name,
                        if name.contains('`') {
                            (args.clone()).into()
                        } else {
                            vec![]
                        },
                    ));
                }
            }
            "System.Collections.ObjectModel.ObservableCollection`1"
            | "System.Collections.ObjectModel.ReadOnlyObservableCollection`1" if args.len() == 1 => {
                parents.push((if name == "System.Collections.ObjectModel.ObservableCollection`1" {
                    "System.Collections.ObjectModel.Collection`1"
                } else { "System.Collections.ObjectModel.ReadOnlyCollection`1" }, (args.clone()).into()));
                parents.push(("System.Collections.Specialized.INotifyCollectionChanged", vec![]));
                parents.push(("System.ComponentModel.INotifyPropertyChanged", vec![]));
            }
            "System.Collections.ArrayList" => {
                parents.push(("System.Collections.IList", vec![]));
                parents.push(("System.ICloneable", vec![]));
            }
            "System.Collections.Stack" | "System.Collections.Queue" => {
                parents.push(("System.Collections.ICollection", vec![]));
                parents.push(("System.ICloneable", vec![]));
            }
            "System.Collections.Stack+StackEnumerator" | "System.Collections.Queue+QueueEnumerator" => {
                parents.push(("System.Collections.IEnumerator", vec![]));
                parents.push(("System.ICloneable", vec![]));
            }
            "System.Collections.ObjectModel.ObservableCollection`1+SimpleMonitor" => {
                parents.push(("System.IDisposable", vec![]));
            }
            "System.Collections.Specialized.ReadOnlyList"
            | "System.Collections.Specialized.SingleItemReadOnlyList"
            | "System.Collections.ArrayList+ReadOnlyList"
            | "System.Collections.ArrayList+FixedSizeList"
            | "System.Collections.ArrayList+SyncIList" => {
                parents.push(("System.Collections.IList", vec![]));
            }
            "System.Collections.ArrayList+ReadOnlyArrayList"
            | "System.Collections.ArrayList+FixedSizeArrayList"
            | "System.Collections.ArrayList+SyncArrayList"
            | "System.Collections.ArrayList+IListWrapper"
            | "System.Collections.ArrayList+Range" => {
                parents.push(("System.Collections.ArrayList", vec![]));
            }
            "System.Collections.ArrayList+ArrayListEnumerator"
            | "System.Collections.ArrayList+ArrayListEnumeratorSimple" => {
                parents.push(("System.Collections.IEnumerator", vec![]));
                parents.push(("System.ICloneable", vec![]));
            }
            "System.Collections.Specialized.NotifyCollectionChangedEventArgs"
            | "System.ComponentModel.PropertyChangedEventArgs" => {
                parents.push(("System.EventArgs", vec![]));
            }
            "System.Collections.Specialized.NotifyCollectionChangedEventHandler"
            | "System.ComponentModel.PropertyChangedEventHandler" => {
                parents.push(("System.MulticastDelegate", vec![]));
            }
            "System.Collections.Generic.Queue`1" | "System.Collections.Generic.Stack`1"
                if args.len() == 1 =>
            {
                parents.push(("System.Collections.Generic.IEnumerable`1", (args.clone()).into()));
                parents.push((
                    "System.Collections.Generic.IReadOnlyCollection`1",
                    (args.clone()).into(),
                ));
                parents.push(("System.Collections.ICollection", vec![]));
            }
            "System.Collections.Generic.HashSet`1" | "System.Collections.Generic.SortedSet`1"
                if args.len() == 1 =>
            {
                parents.push(("System.Collections.Generic.ISet`1", (args.clone()).into()));
                parents.push(("System.Collections.Generic.IReadOnlySet`1", (args.clone()).into()));
                if name == "System.Collections.Generic.SortedSet`1" {
                    parents.push(("System.Collections.ICollection", vec![]));
                }
            }
            "System.Collections.Generic.ISet`1" if args.len() == 1 => {
                parents.push(("System.Collections.Generic.ICollection`1", (args.clone()).into()))
            }
            "System.Collections.Generic.IReadOnlySet`1" if args.len() == 1 => parents.push((
                "System.Collections.Generic.IReadOnlyCollection`1",
                (args.clone()).into(),
            )),
            "System.Collections.Generic.LinkedList`1" if args.len() == 1 => {
                parents.push(("System.Collections.Generic.ICollection`1", (args.clone()).into()));
                parents.push((
                    "System.Collections.Generic.IReadOnlyCollection`1",
                    (args.clone()).into(),
                ));
                parents.push(("System.Collections.ICollection", vec![]));
            }
            "System.Collections.Generic.PriorityQueue`2+UnorderedItemsCollection"
            | "System.Collections.Generic.PriorityQueue`2+UnorderedItemsCollection+Enumerator"
                if args.len() == 2 =>
            {
                let mut pair = self.builtin_type("System.ValueTuple`2");
                pair.generic_args = args.clone();
                if name.ends_with("+Enumerator") {
                    parents.push(("System.ValueType", vec![]));
                    parents.push(("System.Collections.Generic.IEnumerator`1", vec![pair]));
                } else {
                    parents.push((
                        "System.Collections.Generic.IReadOnlyCollection`1",
                        vec![pair],
                    ));
                    parents.push(("System.Collections.ICollection", vec![]));
                }
            }
            "System.Collections.Generic.Queue`1+Enumerator"
            | "System.Collections.Generic.List`1+Enumerator"
            | "System.Collections.Generic.LinkedList`1+Enumerator"
            | "System.Collections.Generic.Stack`1+Enumerator"
            | "System.Collections.Generic.HashSet`1+Enumerator"
            | "System.Collections.Generic.SortedSet`1+Enumerator"
                if args.len() == 1 =>
            {
                parents.push(("System.ValueType", vec![]));
                parents.push(("System.Collections.Generic.IEnumerator`1", (args.clone()).into()));
            }
            "System.Collections.Generic.EqualityComparer`1" if args.len() == 1 => {
                parents.push((
                    "System.Collections.Generic.IEqualityComparer`1",
                    (args.clone()).into(),
                ));
                parents.push(("System.Collections.IEqualityComparer", vec![]));
            }
            "System.Collections.Generic.Dictionary`2"
            | "System.Collections.Generic.SortedDictionary`2"
            | "System.Collections.Generic.SortedList`2"
                if args.len() == 2 =>
            {
                parents.push(("System.Collections.Generic.IDictionary`2", (args.clone()).into()));
                parents.push((
                    "System.Collections.Generic.IReadOnlyDictionary`2",
                    (args.clone()).into(),
                ));
                parents.push(("System.Collections.IDictionary", vec![]));
                if name == "System.Collections.Generic.Dictionary`2" {
                    parents.push(("System.Runtime.Serialization.ISerializable", vec![]));
                    parents.push((
                        "System.Runtime.Serialization.IDeserializationCallback",
                        vec![],
                    ));
                }
            }
            "System.Collections.Generic.Dictionary`2+Enumerator"
            | "System.Collections.Generic.SortedDictionary`2+Enumerator"
            | "System.Collections.Generic.SortedList`2+Enumerator"
                if args.len() == 2 =>
            {
                let mut pair = self.builtin_type("System.Collections.Generic.KeyValuePair`2");
                pair.generic_args = args.clone();
                parents.push(("System.ValueType", vec![]));
                parents.push(("System.Collections.Generic.IEnumerator`1", vec![pair]));
                parents.push(("System.Collections.IDictionaryEnumerator", vec![]));
            }
            "System.Collections.Generic.Dictionary`2+KeyCollection"
            | "System.Collections.Generic.Dictionary`2+ValueCollection"
            | "System.Collections.Generic.Dictionary`2+KeyCollection+Enumerator"
            | "System.Collections.Generic.Dictionary`2+ValueCollection+Enumerator"
            | "System.Collections.Generic.SortedDictionary`2+KeyCollection"
            | "System.Collections.Generic.SortedDictionary`2+ValueCollection"
            | "System.Collections.Generic.SortedDictionary`2+KeyCollection+Enumerator"
            | "System.Collections.Generic.SortedDictionary`2+ValueCollection+Enumerator"
                if args.len() == 2 =>
            {
                let element = args[usize::from(name.contains("+ValueCollection"))].clone();
                if name.ends_with("+Enumerator") {
                    parents.push(("System.ValueType", vec![]));
                    parents.push(("System.Collections.Generic.IEnumerator`1", vec![element]));
                } else {
                    parents.push((
                        "System.Collections.Generic.ICollection`1",
                        vec![element.clone()],
                    ));
                    parents.push((
                        "System.Collections.Generic.IReadOnlyCollection`1",
                        vec![element],
                    ));
                    parents.push(("System.Collections.ICollection", vec![]));
                }
            }
            "System.Collections.Generic.SortedList`2+KeyList"
            | "System.Collections.Generic.SortedList`2+ValueList"
                if args.len() == 2 =>
            {
                let element = args[usize::from(name.ends_with("ValueList"))].clone();
                parents.push(("System.Collections.Generic.IList`1", vec![element]));
                parents.push(("System.Collections.ICollection", vec![]));
            }
            "System.Collections.Generic.SortedList`2+KeyList+Enumerator"
            | "System.Collections.Generic.SortedList`2+ValueList+Enumerator"
                if args.len() == 2 =>
            {
                let element = args[usize::from(name.contains("+ValueList"))].clone();
                parents.push(("System.ValueType", vec![]));
                parents.push(("System.Collections.Generic.IEnumerator`1", vec![element]));
            }
            "System.Collections.IDictionaryEnumerator" => {
                parents.push(("System.Collections.IEnumerator", vec![]))
            }
            "System.Collections.Generic.IList`1" if args.len() == 1 => {
                parents.push(("System.Collections.Generic.ICollection`1", (args.clone()).into()))
            }
            "System.Collections.Generic.IReadOnlyList`1" if args.len() == 1 => parents.push((
                "System.Collections.Generic.IReadOnlyCollection`1",
                (args.clone()).into(),
            )),
            "System.Collections.Generic.ICollection`1"
            | "System.Collections.Generic.IReadOnlyCollection`1"
                if args.len() == 1 =>
            {
                parents.push(("System.Collections.Generic.IEnumerable`1", (args.clone()).into()))
            }
            "System.Collections.Generic.IDictionary`2"
            | "System.Collections.Generic.IReadOnlyDictionary`2"
                if args.len() == 2 =>
            {
                let mut pair = self.builtin_type("System.Collections.Generic.KeyValuePair`2");
                pair.generic_args = args.clone();
                parents.push((
                    if name == "System.Collections.Generic.IDictionary`2" {
                        "System.Collections.Generic.ICollection`1"
                    } else {
                        "System.Collections.Generic.IReadOnlyCollection`1"
                    },
                    vec![pair],
                ));
            }
            "System.Collections.Generic.IEnumerable`1" if args.len() == 1 => {
                parents.push(("System.Collections.IEnumerable", vec![]))
            }
            "System.Collections.Generic.IEnumerator`1" if args.len() == 1 => {
                parents.push(("System.Collections.IEnumerator", vec![]));
                parents.push(("System.IDisposable", vec![]));
            }
            "System.Collections.IList" | "System.Collections.IDictionary" => {
                parents.push(("System.Collections.ICollection", vec![]))
            }
            "System.Collections.ICollection" => {
                parents.push(("System.Collections.IEnumerable", vec![]))
            }
            "System.Array" => {
                parents.push(("System.Collections.IList", vec![]));
                parents.push(("System.ICloneable", vec![]));
                parents.push(("System.Collections.IStructuralComparable", vec![]));
                parents.push(("System.Collections.IStructuralEquatable", vec![]));
            }
            "System.String" => {
                parents.push((
                    "System.Collections.Generic.IEnumerable`1",
                    vec![TypeHandle::builtin(3)],
                ));
                parents.push(("System.IComparable`1", vec![ty.clone()]));
                parents.push(("System.IEquatable`1", vec![ty.clone()]));
                for parent in [
                    "System.IComparable",
                    "System.IConvertible",
                    "System.ICloneable",
                ] {
                    parents.push((parent, vec![]));
                }
            }
            "System.Enum" => {
                for parent in [
                    "System.ValueType",
                    "System.IComparable",
                    "System.IConvertible",
                    "System.IFormattable",
                    "System.ISpanFormattable",
                ] {
                    parents.push((parent, vec![]));
                }
            }
            "System.MulticastDelegate" => parents.push(("System.Delegate", vec![])),
            "System.Delegate" => {
                parents.push(("System.ICloneable", vec![]));
                parents.push(("System.Runtime.Serialization.ISerializable", vec![]));
            }
            n if n == "System.Action"
                || n == "System.AsyncCallback"
                || n == "System.Runtime.InteropServices.DllImportResolver"
                || n == "System.Threading.ThreadStart"
                || n == "System.Threading.ParameterizedThreadStart"
                || n == "System.Threading.WaitCallback"
                || n == "System.Threading.TimerCallback"
                || n == "System.Threading.ContextCallback"
                || n == "System.Threading.SendOrPostCallback"
                || n.starts_with("System.Action`")
                || n.starts_with("System.Func`")
                || n.starts_with("System.Predicate`")
                || n.starts_with("System.Comparison`")
                || n.starts_with("System.Converter`") =>
            {
                parents.push(("System.MulticastDelegate", vec![]))
            }
            "System.ArgumentNullException"
            | "System.ArgumentOutOfRangeException"
            | "System.Globalization.CultureNotFoundException"
            | "System.DuplicateWaitObjectException" => {
                parents.push(("System.ArgumentException", vec![]))
            }
            "System.OverflowException"
            | "System.DivideByZeroException"
            | "System.NotFiniteNumberException" => {
                parents.push(("System.ArithmeticException", vec![]))
            }
            "System.MissingMethodException" | "System.MissingFieldException" => {
                parents.push(("System.MissingMemberException", vec![]))
            }
            "System.DllNotFoundException" | "System.EntryPointNotFoundException" => {
                parents.push(("System.TypeLoadException", vec![]))
            }
            "System.Reflection.TargetException" | "System.Reflection.TargetInvocationException" => {
                parents.push(("System.ApplicationException", vec![]))
            }
            "System.PlatformNotSupportedException" => {
                parents.push(("System.NotSupportedException", vec![]))
            }
            "System.SystemException"
            | "System.ApplicationException"
            | "System.Threading.LockRecursionException"
            | "System.Threading.BarrierPostPhaseException"
            | "System.AggregateException"
            | "System.Text.Json.JsonException"
            | "System.Threading.Tasks.TaskSchedulerException" => {
                parents.push(("System.Exception", vec![]))
            }
            "System.Exception" => {}
            n if n.ends_with("Exception") => parents.push(("System.SystemException", vec![])),
            "System.IntPtr" | "System.UIntPtr" if args.is_empty() => {
                parents.push(("System.IComparable", vec![]));
                parents.push(("System.IComparable`1", vec![ty.clone()]));
                parents.push(("System.IEquatable`1", vec![ty.clone()]));
            }
            _ if matches!(ty.token, 2..=13) => {
                parents.push(("System.ValueType", vec![]));
                parents.push(("System.IComparable", vec![]));
                parents.push(("System.IConvertible", vec![]));
                parents.push(("System.IComparable`1", vec![ty.clone()]));
                parents.push(("System.IEquatable`1", vec![ty.clone()]));
                if ty.token >= 4 {
                    parents.push(("System.IFormattable", vec![]));
                }
            }
            _ => {}
        }
        // Every intrinsic value type, including ValueTuple and Nullable, has
        // ValueType as a supertype even when it needs no bespoke interface arm.
        if self.is_value_type(ty)? && !parents.iter().any(|(name, _)| *name == "System.ValueType") {
            parents.push(("System.ValueType", vec![]));
        }
        // A class with no special CLR dispatch rules still inherits its
        // declared base. Do not infer attribute identity from a name suffix.
        if parents.is_empty() && args.is_empty() && !name.contains('`')
            && let Some(base) = self.intrinsic_declared_base(ty)
            && let Some(parent) = base?
        {
            return Ok(vec![parent]);
        }
        let mut result = Vec::with_capacity(parents.len());
        for (name, args) in parents {
            let mut parent = self.builtin_type(name);
            parent.generic_args = (args).into();
            result.push(parent);
        }
        Ok(result)
    }
}
