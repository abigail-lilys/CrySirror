//! Deterministic assembly binding for an embedded interpreter.
//!
//! The default policy is exact full-identity matching for both strongly and
//! weakly named assemblies. This is a unity-clr host policy, not an emulation
//! of every .NET Framework, Mono or AssemblyLoadContext version-unification
//! rule. Hosts can explicitly redirect versions before managed execution or
//! typed managed state creation.
//! Public-key tokens identify metadata identities; no RSA signature or trust
//! verification is performed here.

use super::*;
use std::fmt;

/// Recognizing a framework identity selects an explicit intrinsic subset. It
/// does not certify compatibility with all APIs in the requested version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntrinsicAssemblyProfile {
    CoreLibrary,
    FrameworkFacade,
}

impl fmt::Display for IntrinsicAssemblyProfile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::CoreLibrary => "core-library intrinsic subset",
            Self::FrameworkFacade => "framework-facade intrinsic subset",
        })
    }
}

/// A read-only explanation of the selected dependency binding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AssemblyBinding {
    Loaded {
        requested: AssemblyIdentity,
        effective: AssemblyIdentity,
        assembly: usize,
        redirected: bool,
    },
    Intrinsic {
        requested: AssemblyIdentity,
        effective: AssemblyIdentity,
        profile: IntrinsicAssemblyProfile,
    },
}

impl AssemblyBinding {
    pub fn requested(&self) -> &AssemblyIdentity {
        match self {
            Self::Loaded { requested, .. } | Self::Intrinsic { requested, .. } => requested,
        }
    }
    pub fn effective(&self) -> &AssemblyIdentity {
        match self {
            Self::Loaded { effective, .. } | Self::Intrinsic { effective, .. } => effective,
        }
    }
    pub fn assembly_id(&self) -> Option<usize> {
        match self {
            Self::Loaded { assembly, .. } => Some(*assembly),
            Self::Intrinsic { .. } => None,
        }
    }
    pub fn is_intrinsic(&self) -> bool {
        matches!(self, Self::Intrinsic { .. })
    }
}

const ECMA_TOKEN: [u8; 8] = [0xb7, 0x7a, 0x5c, 0x56, 0x19, 0x34, 0xe0, 0x89];
const MICROSOFT_TOKEN: [u8; 8] = [0xb0, 0x3f, 0x5f, 0x7f, 0x11, 0xd5, 0x0a, 0x3a];
const CORELIB_TOKEN: [u8; 8] = [0x7c, 0xec, 0x85, 0xd7, 0xbe, 0xa7, 0x79, 0x8e];
const CONTRACT_TOKEN: [u8; 8] = [0xcc, 0x7b, 0x13, 0xff, 0xcd, 0x2d, 0xdd, 0x51];

/// Classify only explicitly recognized neutral framework identities. No broad
/// `System.*` name wildcard is used. Versions are deliberately not gated: old
/// Framework/Mono and modern .NET (including .NET 11) can request the same
/// identity family, while individual unsupported methods still fail normally.
/// This token comparison is not strong-name signature verification.
/// Types of a selected managed facade that other assemblies still bind to
/// the runtime's own implementation: their framework IL depends on raw
/// pointers into managed strings.
fn intrinsic_preferred(name: &str) -> bool {
    matches!(name, "System.Uri" | "System.UriKind" | "System.UriComponents" | "System.UriFormat"
        | "System.UriPartial" | "System.UriHostNameType" | "System.UriBuilder" | "System.UriFormatException")
        || name.starts_with("System.Text.RegularExpressions.")
}

/// Types without an intrinsic implementation that the player's `System.Core`
/// defines in plain IL; games derive from them.
fn facade_il(name: &str) -> bool {
    matches!(name, "System.Runtime.CompilerServices.StrongBox`1" | "System.Runtime.CompilerServices.IStrongBox")
}

pub fn intrinsic_assembly_profile(identity: &AssemblyIdentity) -> Option<IntrinsicAssemblyProfile> {
    if (!identity.culture.is_empty() && !identity.culture.eq_ignore_ascii_case("neutral"))
        || identity.content_type != 0
    {
        return None;
    }
    let name = identity.name.to_ascii_lowercase();
    let (token, profile) = match name.as_str() {
        "mscorlib" => (ECMA_TOKEN, IntrinsicAssemblyProfile::CoreLibrary),
        "system.private.corelib" => (CORELIB_TOKEN, IntrinsicAssemblyProfile::CoreLibrary),
        "system" | "system.core" | "system.numerics" | "system.xml"
        | "system.io.compression" | "system.io.compression.zipfile"
        | "system.io.compression.brotli" | "system.io.compression.filesystem" => {
            (ECMA_TOKEN, IntrinsicAssemblyProfile::FrameworkFacade)
        }
        "netstandard"
        | "system.memory"
        | "system.buffers"
        | "system.text.json"
        | "system.private.xml"
        | "system.threading.channels"
        | "system.io.pipelines"
        | "system.runtime.intrinsics"
        | "system.threading.tasks.extensions" => {
            (CONTRACT_TOKEN, IntrinsicAssemblyProfile::FrameworkFacade)
        }
        "system.private.uri"
        | "system.net.primitives"
        | "system.runtime"
        | "system.runtime.loader"
        | "system.runtime.extensions"
        | "system.runtime.serialization.formatters"
        | "system.runtime.interopservices"
        | "system.runtime.interopservices.runtimeinformation"
        | "system.runtime.compilerservices.unsafe"
        | "system.collections"
        | "system.collections.nongeneric"
        | "system.collections.specialized"
        | "system.collections.concurrent"
        | "system.collections.immutable"
        | "system.objectmodel"
        | "system.console"
        | "system.linq"
        | "system.linq.expressions"
        | "system.reflection"
        | "system.reflection.extensions"
        | "system.reflection.emit.lightweight"
        | "system.reflection.emit.ilgeneration"
        | "system.reflection.primitives"
        | "system.reflection.typeextensions"
        | "system.threading"
        | "system.threading.thread"
        | "system.threading.threadpool"
        | "system.threading.tasks"
        | "system.threading.timer"
        | "system.globalization"
        | "system.globalization.extensions"
        | "system.diagnostics.debug"
        | "system.diagnostics.tools"
        | "system.diagnostics.tracing"
        | "system.diagnostics.stacktrace"
        | "system.io"
        | "system.io.filesystem"
        | "system.io.filesystem.primitives"
        | "system.text.encoding"
        | "system.text.encoding.codepages"
        | "system.text.encoding.extensions"
        | "system.text.regularexpressions"
        | "system.xml.readerwriter"
        | "system.xml.xmlserializer"
        | "system.security.cryptography"
        | "system.security.cryptography.algorithms"
        | "system.security.cryptography.primitives"
        | "system.security.cryptography.encoding"
        | "system.security.cryptography.csp"
        | "system.security.cryptography.cng"
        | "system.security.cryptography.x509certificates"
        | "system.runtime.numerics"
        | "system.numerics.vectors" => (MICROSOFT_TOKEN, IntrinsicAssemblyProfile::FrameworkFacade),
        _ => return None,
    };
    (identity.public_key_token == Some(token)).then_some(profile)
}

fn canonical_identity(identity: &AssemblyIdentity) -> Result<AssemblyIdentity> {
    if identity.name.is_empty()
        || identity
            .name
            .chars()
            .any(|character| matches!(character, '\0' | '/' | '\\'))
    {
        return Err(Error::TypeLoad(
            "invalid assembly simple name in binding identity".into(),
        ));
    }
    let mut identity = identity.clone();
    identity.name.make_ascii_lowercase();
    identity.culture.make_ascii_lowercase();
    if identity.culture == "neutral" {
        identity.culture.clear();
    }
    Ok(identity)
}

impl Runtime {
    /// Select an already host-loaded framework implementation or forwarding
    /// assembly instead of the intrinsic facade for its exact full identity.
    /// Loading an image alone remains metadata inspection and does not opt in.
    ///
    /// This does not certify that all methods of the image are executable.
    /// Managed IL uses the ordinary interpreter; missing internal calls still
    /// require explicit host bindings. Core-library replacement is deliberately
    /// excluded because primitive and intrinsic object layouts belong to this
    /// runtime. The policy is frozen with the existing typed-state boundary.
    /// Execute the named core-library types (and their nested types) from
    /// the loaded `mscorlib` image's IL. Every other core-library type,
    /// method and field the IL refers to keeps the runtime's implementation,
    /// so primitives, strings and arrays retain one identity.
    pub fn select_core_library_types(&mut self, assembly: usize, names: &[&str]) -> Result<()> {
        if self.binding_frozen {
            return Err(Error::Host("core-library types must be selected before execution".into()));
        }
        let image = self.assembly(assembly)?;
        let identity = canonical_identity(&image.identity()?)?;
        let compact = identity.name == "mscorlib"
            && identity.version == [2, 0, 5, 0]
            && identity.public_key_token == Some(CORELIB_TOKEN)
            && self.assembly_identities.get(&identity) == Some(&assembly)
            && self.managed_loading.is_default_host_image(assembly)
            && image.original_unity3_compact_role() == Some(true);
        if !compact
            && !matches!(intrinsic_assembly_profile(&identity), Some(IntrinsicAssemblyProfile::CoreLibrary))
        {
            return Err(Error::TypeLoad("core-library types require the core library image".into()));
        }
        self.original_compact_corlib = compact.then_some(identity);
        self.corlib_il = Some(assembly);
        self.corlib_il_types.extend(names.iter().map(|n| (*n).to_owned()));
        Ok(())
    }

    pub(crate) fn corlib_il_allowed(&self, name: &str) -> bool {
        // Namespaces the runtime does not implement (Mono.*, …) run from IL.
        if self.corlib_il.is_some() && !name.starts_with("System.") && !name.starts_with("Microsoft.") && name.contains('.') {
            return true;
        }
        self.corlib_il_types.iter().any(|t| {
            name == t || name.strip_prefix(t.as_str()).is_some_and(|rest| rest.starts_with('/') || rest.starts_with('+'))
        })
    }

    /// The exact compact profiles keep these assemblies as ordinary, loaded
    /// implementations. They are not modern intrinsic framework facades.
    pub fn is_original_unity3_managed_facade(&self, assembly: usize) -> Result<bool> {
        let image = self.assembly(assembly)?;
        if image.original_unity3_compact_role() != Some(false)
            || !self.managed_loading.is_default_host_image(assembly)
        {
            return Ok(false);
        }
        Ok(self.assemblies().any(|(id, a)| {
            a.name == "mscorlib"
                && self.managed_loading.is_default_host_image(id)
                && a.original_unity3_compact_role() == Some(true)
        }))
    }

    pub fn select_managed_framework_assembly(&mut self, assembly: usize) -> Result<()> {
        if self.binding_frozen {
            return Err(Error::Host(
                "managed framework assemblies must be selected before managed execution or typed state creation; create a new Runtime to change the binding policy".into(),
            ));
        }
        let image = self.assembly(assembly)?;
        let identity = canonical_identity(&image.identity()?)?;
        match intrinsic_assembly_profile(&identity) {
            Some(IntrinsicAssemblyProfile::FrameworkFacade) => {}
            Some(IntrinsicAssemblyProfile::CoreLibrary) => return Err(Error::Unsupported(
                "managed core-library replacement is not supported; primitive types and intrinsic layouts remain owned by the runtime".into(),
            )),
            None => return Err(Error::TypeLoad(
                "only a recognized framework facade needs explicit managed selection; ordinary assemblies already use their loaded definitions".into(),
            )),
        }
        if self.assembly_identities.get(&identity) != Some(&assembly)
            || !self.managed_loading.is_default_host_image(assembly)
        {
            return Err(Error::Host(
                "a managed framework selection requires a host-loaded Default assembly, not an image owned by another load context".into(),
            ));
        }
        if image.has_custom_attribute(0x2000_0001,
            "System.Runtime.CompilerServices.ReferenceAssemblyAttribute")? {
            return Err(Error::Unsupported(format!(
                "'{}' is a reference assembly for metadata inspection, not a managed framework implementation", image.name,
            )));
        }
        if image.cli_flags & 0x0000_0002 != 0 && usize::BITS != 32
            || image.pe_magic == 0x020b && usize::BITS != 64
        {
            return Err(Error::Unsupported(
                "the managed framework image requires another process pointer width".into(),
            ));
        }
        self.managed_framework_assemblies.try_reserve(1)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        self.managed_framework_assemblies.insert(identity);
        Ok(())
    }

    /// Configure an explicit version redirect. Name, culture, public-key token
    /// and content type must remain identical. Policies are frozen when a
    /// managed object/value is created, a type is initialized, or invocation
    /// begins, so existing typed state cannot silently change its identity.
    /// Targets may be loaded later; discovery never loads files or executes code.
    pub fn add_assembly_redirect(
        &mut self,
        from: AssemblyIdentity,
        to: AssemblyIdentity,
    ) -> Result<()> {
        if self.binding_frozen {
            return Err(Error::Host(
                "assembly redirects must be configured before managed execution or typed state creation; create a new Runtime to change the binding policy".into(),
            ));
        }
        let from = canonical_identity(&from)?;
        let to = canonical_identity(&to)?;
        if from.name != to.name
            || from.culture != to.culture
            || from.public_key_token != to.public_key_token
            || from.content_type != to.content_type
        {
            return Err(Error::TypeLoad(
                "an assembly version redirect cannot change name, culture, public-key token or content type".into(),
            ));
        }
        if from == to {
            return Err(Error::TypeLoad(
                "an assembly cannot redirect to itself".into(),
            ));
        }
        if let Some(previous) = self.assembly_redirects.get(&from) {
            return if previous == &to {
                Ok(())
            } else {
                Err(Error::TypeLoad(format!(
                    "a redirect for '{from}' is already configured"
                )))
            };
        }
        let mut cursor = to.clone();
        let mut seen = HashSet::default();
        loop {
            if cursor == from || !seen.insert(cursor.clone()) || seen.len() > 128 {
                return Err(Error::TypeLoad(
                    "cyclic or excessively deep assembly redirect chain".into(),
                ));
            }
            match self.assembly_redirects.get(&cursor) {
                Some(next) => cursor = next.clone(),
                None => break,
            }
        }
        self.assembly_redirects.insert(from, to);
        Ok(())
    }

    /// Resolve an actual AssemblyRef metadata token (0x23xxxxxx). The call is
    /// read-only and therefore suitable for dependency/compatibility reports.
    pub fn resolve_assembly_reference(
        &self,
        requester: usize,
        reference_token: u32,
    ) -> Result<AssemblyBinding> {
        if reference_token >> 24 != 0x23 || reference_token & 0x00ff_ffff == 0 {
            return Err(Error::TypeLoad(
                "expected a non-null AssemblyRef metadata token".into(),
            ));
        }
        let assembly = self.assembly(requester)?;
        let reference = assembly
            .references
            .get((reference_token & 0x00ff_ffff) as usize - 1)
            .filter(|reference| reference.token == reference_token)
            .ok_or_else(|| {
                Error::TypeLoad(format!(
                    "invalid AssemblyRef token 0x{reference_token:08x} in '{}'",
                    assembly.name
                ))
            })?;
        let requested = reference.identity()?;
        let resolved = self.resolve_assembly_identity(&requested);
        // Unity 3.2/3.3 Win32 shipped desktop UnityEngine plus compact Boo and
        // UnityScript. Only those original requesters can share this player's
        // loaded desktop framework. Never change the domain's identity lookup,
        // an exact match, or the policy for guest-loaded assemblies.
        if resolved.is_err()
            && requested.version == [2, 0, 5, 0]
            && requested.public_key_token == Some(CORELIB_TOKEN)
            && requested.content_type == 0
            && requested.culture.is_empty()
            && !self.assembly_redirects.contains_key(&requested)
            && matches!(requested.name.as_str(), "mscorlib" | "system")
            && self.managed_loading.is_default_host_image(requester)
            && self.is_unity3_language_module(assembly)
        {
            let mut desktop = requested.clone();
            desktop.version = [2, 0, 0, 0];
            desktop.public_key_token = Some(ECMA_TOKEN);
            if let Some(&id) = self.assembly_identities.get(&desktop)
                && self.managed_loading.is_default_host_image(id)
                && let Ok(mut target) = self.resolve_assembly_identity(&desktop)
                && target.effective() == &desktop
            {
                match &mut target {
                    AssemblyBinding::Intrinsic { requested: from, .. } => *from = requested,
                    AssemblyBinding::Loaded { requested: from, redirected, .. } => {
                        *from = requested;
                        *redirected = true;
                    }
                }
                return Ok(target);
            }
        }
        resolved.map_err(|error| match error {
            Error::TypeLoad(message) => {
                Error::TypeLoad(format!("'{}' requests {message}", assembly.name))
            }
            other => other,
        })
    }

    // Module GUIDs are stored in CLI byte order. Pair both original releases
    // so mixing the support directory of one with the other's engine fails.
    fn is_unity3_language_module(&self, image: &Assembly) -> bool {
        let engine = match (image.name.as_str(), u128::from_be_bytes(image.module_version_id)) {
            ("Boo.Lang", 0xccccf204f2f8bd4ba258b74be66a990d)
            | ("UnityScript.Lang", 0x9987e1e76bb0bd4e96cec003a8424af0) => 0xdd1f2145f9be1b43b627ee5c78ef37dbu128,
            ("Boo.Lang", 0x0a86b8529ed9f34fb2cfe82b07f1a644)
            | ("UnityScript.Lang", 0x3de0e7a0ecff4a4b8cb4d24de07386e9) => 0x79d54d17933d9949985a2ab330e49a4bu128,
            _ => return false,
        };
        self.assemblies().any(|(id, a)| {
            a.name == "UnityEngine" && u128::from_be_bytes(a.module_version_id) == engine
                && self.managed_loading.is_default_host_image(id)
        })
    }

    /// Exact identity matching is the default for weak as well as strong names.
    /// There is no highest-version fallback and no implicit filesystem probing.
    /// Recognized framework identities select intrinsics unless the host has
    /// explicitly selected this exact loaded facade with
    /// `select_managed_framework_assembly`. Merely inspecting a DLL never
    /// replaces primitive types or the intrinsic class-library profile.
    pub fn resolve_assembly_identity(
        &self,
        requested: &AssemblyIdentity,
    ) -> Result<AssemblyBinding> {
        let requested = canonical_identity(requested)?;
        let mut effective = requested.clone();
        let mut seen = HashSet::default();
        while let Some(next) = self.assembly_redirects.get(&effective) {
            if !seen.insert(effective.clone()) || seen.len() > 128 {
                return Err(Error::TypeLoad(
                    "cyclic or excessively deep assembly redirect chain".into(),
                ));
            }
            effective = next.clone();
        }
        // Unlike the stock intrinsic fallback, this requires prior explicit
        // selection of the exact already-loaded original file. A missing
        // compact dependency or an identity redirect is not synthesized.
        if requested == effective
            && self.original_compact_corlib.as_ref() == Some(&effective)
        {
            return Ok(AssemblyBinding::Intrinsic {
                requested,
                effective,
                profile: IntrinsicAssemblyProfile::CoreLibrary,
            });
        }
        if let Some(profile) = intrinsic_assembly_profile(&effective) {
            if self.managed_framework_assemblies.contains(&effective) {
                let assembly = *self.assembly_identities.get(&effective).ok_or_else(||
                    Error::TypeLoad(format!("selected managed framework assembly '{effective}' is no longer loaded")))?;
                return Ok(AssemblyBinding::Loaded {
                    redirected: requested != effective,
                    requested, effective, assembly,
                });
            }
            return Ok(AssemblyBinding::Intrinsic {
                requested,
                effective,
                profile,
            });
        }
        if let Some(&assembly) = self.assembly_identities.get(&effective) {
            return Ok(AssemblyBinding::Loaded {
                redirected: requested != effective,
                requested,
                effective,
                assembly,
            });
        }
        let mut candidates = self
            .assembly_identities
            .keys()
            .filter(|identity| identity.name == effective.name)
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        candidates.sort();
        let candidates = if candidates.is_empty() {
            "no assembly with this simple name is loaded".to_owned()
        } else {
            format!(
                "loaded identities with the same name: {}",
                candidates.join("; ")
            )
        };
        Err(Error::TypeLoad(format!(
            "'{requested}'{}; no exact full-identity match ({candidates}). Load the matching dependency or configure an explicit version redirect before execution",
            if requested != effective { format!(" redirected to '{effective}'") } else { String::new() },
        )))
    }

    /// Resolve a definition or an ExportedType forwarder, including chained
    /// forwarding and nested types. `find_type` remains definition-only.
    pub fn resolve_named_type(&mut self, assembly: usize, name: &str) -> Result<TypeHandle> {
        self.resolve_named_type_inner(assembly, name, &mut HashSet::default(), 0)
    }

    pub(crate) fn resolve_named_type_inner(
        &mut self,
        assembly: usize,
        name: &str,
        active: &mut HashSet<(usize, String)>,
        depth: usize,
    ) -> Result<TypeHandle> {
        if depth > 128 || !active.insert((assembly, name.to_owned())) {
            return Err(Error::TypeLoad(format!(
                "cyclic or excessively deep type-forwarder chain for '{name}'"
            )));
        }
        let result = (|| {
            if let Ok(ty) = self.find_type(assembly, name) {
                return Ok(ty);
            }
            let source = self.assembly(assembly)?;
            let mut candidates = Vec::new();
            for export in &source.exported_types {
                if source.exported_type_name(export.token)? == name {
                    candidates.push(export.clone());
                }
            }
            let export = match candidates.as_slice() {
                [export] => export.clone(),
                [] => {
                    return Err(Error::TypeLoad(format!(
                        "type '{name}' is neither defined nor forwarded by '{}'",
                        source.name
                    )))
                }
                _ => {
                    return Err(Error::BadImage(format!(
                        "duplicate ExportedType records for '{name}'"
                    )))
                }
            };
            match export.implementation >> 24 {
                0x23 => {
                    if !export.is_forwarder() {
                        return Err(Error::BadImage(format!("ExportedType '{name}' references an assembly without the Forwarder flag")));
                    }
                    let binding = self.resolve_execution_assembly_reference(assembly, export.implementation)?;
                    self.type_from_assembly_binding(binding, name, active, depth + 1)
                }
                0x27 => {
                    let parent_name = self.assembly(assembly)?.exported_type_name(export.implementation)?;
                    let parent = self.resolve_named_type_inner(assembly, &parent_name, active, depth + 1)?;
                    self.resolve_nested_type(&parent, &export.name)
                }
                0x26 => Err(Error::Unsupported(format!(
                    "ExportedType '{name}' is in another module of the same assembly; multi-module assembly loading is not implemented",
                ))),
                _ => Err(Error::BadImage(format!("invalid ExportedType implementation for '{name}'"))),
            }
        })();
        active.remove(&(assembly, name.to_owned()));
        result
    }

    pub(crate) fn type_from_assembly_binding(
        &mut self,
        binding: AssemblyBinding,
        name: &str,
        active: &mut HashSet<(usize, String)>,
        depth: usize,
    ) -> Result<TypeHandle> {
        match binding {
            AssemblyBinding::Loaded { assembly, effective, .. }
                if self.managed_framework_assemblies.contains(&effective) && intrinsic_preferred(name) =>
            {
                let _ = assembly;
                Ok(self.builtin_type(name))
            }
            AssemblyBinding::Loaded { assembly, .. } => {
                self.resolve_named_type_inner(assembly, name, active, depth)
            }
            AssemblyBinding::Intrinsic { effective, profile, .. }
                if matches!(profile, IntrinsicAssemblyProfile::CoreLibrary)
                    && self.corlib_il.is_some()
                    && self.original_compact_corlib.as_ref().is_none_or(|id| *id == effective)
                    && self.corlib_il_allowed(name) =>
            {
                let _ = effective;
                let corlib = self.corlib_il.expect("checked");
                self.resolve_named_type_inner(corlib, name, active, depth)
            }
            // `netstandard` forwards to the same class-library definitions.
            AssemblyBinding::Intrinsic { profile: IntrinsicAssemblyProfile::FrameworkFacade, .. }
                if self.original_compact_corlib.is_none()
                    && self.corlib_il_allowed(name)
                    && let Some(corlib) = self.corlib_il
                    && self.find_type(corlib, name).is_ok() =>
            {
                self.resolve_named_type_inner(corlib, name, active, depth)
            }
            // `netstandard` and `System.Core` references mean the same type.
            AssemblyBinding::Intrinsic { .. } if self.game_host && facade_il(name)
                && let Some(core) = self.assembly_identities.iter().filter(|(id, _)| id.name == "system.core").map(|(_, &a)| a).min() =>
            {
                self.resolve_named_type_inner(core, name, active, depth)
            }
            AssemblyBinding::Intrinsic { effective, .. } => {
                if name.starts_with("System.") || name.starts_with("Microsoft.") {
                    Ok(self.builtin_type(name))
                } else {
                    Err(Error::TypeLoad(format!(
                        "type '{name}' is outside the intrinsic namespaces for '{effective}'"
                    )))
                }
            }
        }
    }

    pub(crate) fn resolve_nested_type(
        &mut self,
        parent: &TypeHandle,
        name: &str,
    ) -> Result<TypeHandle> {
        if parent.is_builtin() {
            return Ok(self.builtin_type(&format!("{}+{name}", self.type_name(parent)?)));
        }
        let assembly = self.assembly(parent.assembly)?;
        let mut found = None;
        for &(nested, owner) in &assembly.nested_types {
            if owner == parent.token && assembly.type_def(nested)?.name == name {
                if found.is_some() {
                    return Err(Error::BadImage(format!("duplicate nested type '{name}'")));
                }
                found = Some(TypeHandle::new(parent.assembly, nested));
            }
        }
        found.ok_or_else(|| {
            Error::TypeLoad(format!(
                "nested type '{name}' is not defined by '{}'",
                assembly.type_name(parent.token).unwrap_or_default(),
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_managed_bcl_internal_calls_never_fall_back_by_type_name() {
        let mut vm = Runtime::new();
        let numerics = vm.load_assembly(include_bytes!(
            "../../tests/fixtures/dev35-bcl-binding/System.Runtime.Numerics.dll")).unwrap();
        vm.select_managed_framework_assembly(numerics).unwrap();
        // Deliberately replace one real MethodDef's IL with an unimplemented
        // InternalCall declaration. This is a malformed/unsupported execution
        // boundary test, not a claim about Microsoft's unmodified image.
        let image = Arc::make_mut(&mut vm.assemblies[numerics]);
        let owner = image.types.iter().find(|t| t.name == "Complex").unwrap().token;
        let method = image.methods.iter_mut().find(|m| m.owner == owner && m.name == "get_Real").unwrap();
        method.body = None;
        method.impl_flags |= 0x1000;
        let consumer = vm.load_assembly(include_bytes!(
            "../../tests/fixtures/dev35-bcl-binding/BclAssemblyConsumerDev35.dll")).unwrap();
        let error = vm.invoke_static(consumer, "Dev35BclBinding.Cases", "ComplexIL", &[]).unwrap_err();
        assert!(matches!(error, Error::Unsupported(message)
            if message.contains("get_Real") && message.contains("explicit host binding")));
    }

    #[test]
    fn vectors_and_rank_one_multidimensional_types_have_distinct_shapes() {
        let mut runtime = Runtime::new();
        let assembly = runtime
            .load_assembly(include_bytes!(
                "../../tests/fixtures/binding/v1/SharedDep.dll"
            ))
            .unwrap();
        let element = runtime.find_type(assembly, "Shared.Outer").unwrap();
        let vector = runtime
            .resolve_sig(
                assembly,
                &TypeSig::SzArray(Box::new(TypeSig::Class(element.token))),
                &[],
                &[],
            )
            .unwrap();
        let multidimensional = runtime
            .resolve_sig(
                assembly,
                &TypeSig::Array(Box::new(TypeSig::Class(element.token)), 1),
                &[],
                &[],
            )
            .unwrap();
        assert_ne!(vector, multidimensional);
        assert_eq!(runtime.type_name(&vector).unwrap(), "Shared.Outer[]");
        assert_eq!(
            runtime.type_name(&multidimensional).unwrap(),
            "Shared.Outer[*]"
        );
        // Distinct reflected type identities still admit the CLI vector-to-MD1
        // conversion, independently observed by ArrayCompletionFixture.
        assert!(runtime.type_assignable(&vector, &multidimensional).unwrap());
        assert!(!runtime.type_assignable(&multidimensional, &vector).unwrap());
    }

    #[test]
    fn typeref_module_and_null_scopes_do_not_guess_other_assemblies() {
        let mut runtime = Runtime::new();
        let consumer = runtime
            .load_assembly(include_bytes!(
                "../../tests/fixtures/binding/ConsumerV1.dll"
            ))
            .unwrap();
        let token = {
            // Mutate a parsed descriptor to exercise scope rules independently
            // of a compiler's choice to emit direct TypeDef tokens locally.
            let assembly = Arc::make_mut(&mut runtime.assemblies[consumer]);
            let reference = &mut assembly.type_refs[0];
            reference.name = "Consumer".into();
            reference.namespace = "BindingFixtures".into();
            reference.scope = 1;
            reference.token
        };
        assert_eq!(
            runtime.resolve_type(consumer, token, &[], &[]).unwrap(),
            runtime
                .find_type(consumer, "BindingFixtures.Consumer")
                .unwrap()
        );
        Arc::make_mut(&mut runtime.assemblies[consumer]).type_refs[0].scope = 0;
        assert!(
            matches!(runtime.resolve_type(consumer, token, &[], &[]), Err(Error::TypeLoad(message)) if message.contains("ExportedType"))
        );
        {
            let assembly = Arc::make_mut(&mut runtime.assemblies[consumer]);
            assembly.module_refs.push("another.netmodule".into());
            assembly.type_refs[0].scope = 0x1a00_0001;
        }
        assert!(
            matches!(runtime.resolve_type(consumer, token, &[], &[]), Err(Error::Unsupported(message)) if message.contains("another.netmodule"))
        );
    }

    #[test]
    fn null_scope_typeref_resolves_the_export_manifest_and_checks_forwarder_flag() {
        let mut runtime = Runtime::new();
        let facade = runtime
            .load_assembly(include_bytes!("../../tests/fixtures/binding/Facade.dll"))
            .unwrap();
        runtime
            .load_assembly(include_bytes!("../../tests/fixtures/binding/Middle.dll"))
            .unwrap();
        let target = runtime
            .load_assembly(include_bytes!("../../tests/fixtures/binding/Target.dll"))
            .unwrap();
        let token = {
            let assembly = Arc::make_mut(&mut runtime.assemblies[facade]);
            let reference = &mut assembly.type_refs[0];
            reference.name = "Thing".into();
            reference.namespace = "Forwarding".into();
            reference.scope = 0;
            reference.token
        };
        assert_eq!(
            runtime
                .resolve_type(facade, token, &[], &[])
                .unwrap()
                .assembly,
            target
        );
        Arc::make_mut(&mut runtime.assemblies[facade]).exported_types[0].flags &= !0x0020_0000;
        assert!(
            matches!(runtime.resolve_named_type(facade, "Forwarding.Thing"), Err(Error::BadImage(message)) if message.contains("Forwarder flag"))
        );
    }
}
