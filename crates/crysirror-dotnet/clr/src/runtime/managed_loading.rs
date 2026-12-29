//! Managed loading uses a distinct identity cache for each load context. Images
//! retain unique indices, so existing TypeHandle/static/dispatch keys preserve
//! isolation without rewriting or merging metadata. The embedding API keeps its
//! pre-existing exact-identity policy. Collectible image owners participate in
//! the heap mark/finalization graph; retired assembly IDs are never reused.
use super::*;
use std::path::{Path, PathBuf};

#[cfg(test)]
mod tests;
mod type_loading;
mod enumeration;
mod reclamation;
#[cfg(test)]
mod dev28_tests;
#[cfg(test)]
mod dev27_tests;

const ALC: &str = "System.Runtime.Loader.AssemblyLoadContext";
const DEFAULT_ALC: &str = "System.Runtime.Loader.DefaultAssemblyLoadContext";
const INDIVIDUAL_ALC: &str = "System.Runtime.Loader.IndividualAssemblyLoadContext";
const ASSEMBLY: &str = "System.Reflection.Assembly";
const ASSEMBLY_NAME: &str = "System.Reflection.AssemblyName";
const STREAM: &str = "System.IO.Stream";
const ID: u32 = 0xfcc7_0001;
const NAME: u32 = 0xfcc7_0002;
const COLLECTIBLE: u32 = 0xfcc7_0003;
const RESOLVING: u32 = 0xfcc7_0004;
const UNLOADING: u32 = 0xfcc7_0005;
const CONTEXT_ROOT: u32 = 0xfcc7_0006;

pub(super) fn is_context_finalizer(vm: &Runtime, ty: &TypeHandle) -> Result<bool> {
    Ok(ty.is_builtin() && ty.generic_args.is_empty()
        && matches!(vm.base_type_name(ty)?.as_str(), ALC | DEFAULT_ALC | INDIVIDUAL_ALC))
}

pub(super) fn finalize_context(vm: &mut Runtime, object: ObjectRef) -> VmResult<()> {
    let receiver = Value::Object(object);
    let mark = vm.transient_roots.len();
    vm.transient_roots.push(receiver.clone());
    let result = (|| {
    // A constructor failure can leave the allocation registered but without
    // any committed context identity. Such an object's base finalizer is inert.
    if !matches!(get(vm, &receiver, ID)?, Value::I64(_)) {
        return Ok(());
    }
    let id = context_id(vm, &receiver)?;
    if get(vm, &receiver, COLLECTIBLE)?.as_i32()? != 0 {
        // ReRegisterForFinalize may deliberately invoke this base finalizer
        // after an earlier Unload. Newly subscribed Unloading handlers still
        // run; initiate_unload guards only the already-created release owner.
        initiate_unload(vm, &receiver, id)?;
    }
    Ok(())
    })();
    vm.transient_roots.truncate(mark);
    result
}

#[derive(Default)]
pub(super) struct State {
    contexts: Vec<ObjectRef>,
    caches: Vec<HashMap<String, usize>>,
    assembly_contexts: HashMap<usize, usize>,
    unloading: HashSet<usize>,
    references: HashMap<(usize, AssemblyIdentity), AssemblyBinding>,
    resolving: Vec<(usize, String)>,
    file_contexts: HashMap<PathBuf, usize>,
    shared_profiles: HashSet<(usize, String)>,
    collectible: Vec<bool>,
    loader_owners: HashMap<usize, ObjectRef>,
    pub(super) retired: HashSet<usize>,
    tombstone: Option<Arc<Assembly>>,
    exception_metadata: HashMap<ObjectRef, Vec<MethodHandle>>,
}

impl State {
    pub(super) fn is_default_host_image(&self, assembly: usize) -> bool {
        !self.retired.contains(&assembly)
            && self.assembly_contexts.get(&assembly).is_none_or(|context| *context == 0)
    }
}

#[derive(Clone)]
pub(crate) struct Request {
    pub name: String,
    pub version: Option<[u16; 4]>,
    pub culture: String,
    pub token: Option<[u8; 8]>,
    pub content_type: u32,
}
impl Request {
    fn matches(&self, identity: &AssemblyIdentity) -> bool {
        self.name.eq_ignore_ascii_case(&identity.name)
            && self
                .version
                .is_none_or(|version| identity.version >= version)
            && self.culture.eq_ignore_ascii_case(&identity.culture)
            && self
                .token
                .is_none_or(|token| identity.public_key_token == Some(token))
            && self.content_type == identity.content_type
    }
    fn from_identity(identity: &AssemblyIdentity) -> Self {
        Self {
            name: identity.name.clone(),
            version: Some(identity.version),
            culture: identity.culture.clone(),
            token: identity.public_key_token,
            content_type: identity.content_type,
        }
    }
}

fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "managed loading method {} {:?}",
        e.name, e.signature
    ))
    .into()
}
fn argument(vm: &mut Runtime, ty: &str, parameter: Option<&str>) -> Trap {
    vm.reflection_instantiation_error(ty, "Invalid managed loading argument.", parameter)
}
fn exception(ty: &str, message: &str) -> Trap {
    managed(ty, message).into()
}
fn field(vm: &mut Runtime, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, vm.builtin_type(ALC))
}
fn get(vm: &mut Runtime, value: &Value, token: u32) -> Result<Value> {
    let key = field(vm, token);
    let ObjectData::Instance { fields, .. } = vm.heap.get(value.as_object()?)? else {
        return Err(invalid("load context receiver is not an instance"));
    };
    Ok(fields.get(&key).cloned().unwrap_or(Value::Null))
}
fn put(vm: &mut Runtime, value: &Value, entries: &[(u32, Value)]) -> Result<()> {
    let keys = entries
        .iter()
        .map(|(key, value)| (field(vm, *key), value.clone()))
        .collect::<Vec<_>>();
    let object = value.as_object()?;
    let mut data = vm.heap.get(object)?.clone();
    let ObjectData::Instance { fields, .. } = &mut data else {
        return Err(invalid("load context instance required"));
    };
    for (key, value) in keys {
        fields.insert(key, value);
    }
    vm.heap.replace_data(object, data)
}
fn text(vm: &mut Runtime, value: &str) -> Result<Value> {
    let value = Value::Object(vm.string(value)?);
    vm.transient_roots.push(value.clone());
    Ok(value)
}
fn context_id(vm: &mut Runtime, value: &Value) -> Result<usize> {
    let id = usize::try_from(get(vm, value, ID)?.as_i64()?)
        .map_err(|_| invalid("invalid load context id"))?;
    if vm.managed_loading.contexts.get(id).copied() != Some(value.as_object()?) {
        return Err(invalid("uninitialized load context"));
    }
    Ok(id)
}
fn handlers(vm: &Runtime, value: &Value) -> Result<Option<(TypeHandle, Vec<DelegateTarget>)>> {
    if matches!(value, Value::Null) {
        return Ok(None);
    }
    match vm.heap.get(value.as_object()?)? {
        ObjectData::Delegate { ty, invocations } => Ok(Some((ty.clone(), invocations.clone()))),
        _ => Err(invalid("event handler must be a delegate")),
    }
}
fn initialize(vm: &mut Runtime, receiver: &Value, name: Value, collectible: bool) -> Result<usize> {
    let id = vm.managed_loading.contexts.len();
    vm.managed_loading
        .contexts
        .try_reserve(1)
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    vm.managed_loading
        .caches
        .try_reserve(1)
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    vm.managed_loading.collectible.try_reserve(1)
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    vm.statics
        .try_reserve(1)
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    if !collectible {
        vm.reserve_finalizer_suppression()?;
    }
    put(
        vm,
        receiver,
        &[
            (ID, Value::I64(id as i64)),
            (NAME, name),
            (COLLECTIBLE, Value::I32(i32::from(collectible))),
        ],
    )?;
    if !collectible {
        let owner = vm.builtin_type(ALC);
        vm.statics
            .insert(FieldHandle::new(id, CONTEXT_ROOT, owner), receiver.clone());
        vm.commit_finalizer_suppression(receiver.as_object()?);
    }
    // The identity vector is weak. Images have a separate loader owner; a
    // live assembly or instance does not suppress the context's finalizer.
    vm.managed_loading.contexts.push(receiver.as_object()?);
    vm.managed_loading.caches.push(HashMap::default());
    vm.managed_loading.collectible.push(collectible);
    Ok(id)
}
fn default_context(vm: &mut Runtime) -> Result<Value> {
    if let Some(&object) = vm.managed_loading.contexts.first() {
        return Ok(Value::Object(object));
    }
    let ty = vm.builtin_type(DEFAULT_ALC);
    let value = Value::Object(vm.new_object(&ty)?);
    vm.transient_roots.push(value.clone());
    let name = text(vm, "Default")?;
    initialize(vm, &value, name, false)?;
    Ok(value)
}
fn individual_context(vm: &mut Runtime) -> Result<usize> {
    default_context(vm)?;
    let ty = vm.builtin_type(INDIVIDUAL_ALC);
    let value = Value::Object(vm.new_object(&ty)?);
    vm.transient_roots.push(value.clone());
    let name = text(vm, "Assembly.Load(byte[], ...)")?;
    initialize(vm, &value, name, false)
}
fn alive(vm: &Runtime, context: usize) -> VmResult<()> {
    if vm.managed_loading.unloading.contains(&context) {
        return Err(exception(
            "System.InvalidOperationException",
            "The load context is unloading.",
        ));
    }
    Ok(())
}
fn work(vm: &mut Runtime, count: usize) -> Result<()> {
    vm.steps = vm
        .steps
        .checked_add(count as u64)
        .ok_or_else(|| Error::ResourceLimit("managed loading work overflow".into()))?;
    if vm.config.max_steps.is_some_and(|n| vm.steps > n) {
        return Err(Error::ResourceLimit(
            "managed loading execution budget".into(),
        ));
    }
    Ok(())
}
fn bytes(vm: &Runtime, value: &Value) -> Result<Vec<u8>> {
    let object = value.as_object()?;
    match vm.heap.get(object)? {
        ObjectData::Array {
            element_type,
            elements,
            lengths,
            lower_bounds,
        } if *element_type == TypeHandle::builtin(5)
            && lengths.len() == 1
            && lower_bounds == &[0] =>
        {
            elements
                .iter()
                .map(|v| v.as_i32().map(|n| n as u8))
                .collect()
        }
        _ => Err(invalid("byte[] required for managed loading")),
    }
}
fn stream_bytes(vm: &mut Runtime, stream: &Value) -> VmResult<Vec<u8>> {
    let len = vm
        .linq_interface(
            stream.clone(),
            STREAM,
            vec![],
            "get_Length",
            vec![],
            TypeSig::I8,
            &[],
        )?
        .ok_or_else(|| invalid("Stream.Length returned void"))?
        .as_i64()?;
    let pos = vm
        .linq_interface(
            stream.clone(),
            STREAM,
            vec![],
            "get_Position",
            vec![],
            TypeSig::I8,
            &[],
        )?
        .ok_or_else(|| invalid("Stream.Position returned void"))?
        .as_i64()?;
    let size = usize::try_from(
        len.checked_sub(pos)
            .ok_or_else(|| invalid("stream size overflow"))?,
    )
    .map_err(|_| {
        exception(
            "System.BadImageFormatException",
            "Invalid assembly stream size.",
        )
    })?;
    // Reading a cached image does not admit another image or charge resident
    // metadata. The aggregate checks belong to install after identity lookup.
    crate::resource_limits::check_limit(
        "single managed stream bytes",
        vm.resource_limits().max_metadata_image_bytes,
        size,
    )?;
    work(vm, size)?;
    if size > i32::MAX as usize {
        return Err(Error::ResourceLimit("managed image stream exceeds Int32 range".into()).into());
    }
    vm.heap.check_array_allocation(size, 1, &Value::I32(0))?;
    let buffer = Value::Object(vm.make_array(TypeHandle::builtin(5), vec![Value::I32(0); size])?);
    vm.transient_roots.push(buffer.clone());
    let mut read = 0usize;
    while read < size {
        work(vm, 1)?;
        let count = vm
            .linq_interface(
                stream.clone(),
                STREAM,
                vec![],
                "Read",
                vec![
                    TypeSig::SzArray(Box::new(TypeSig::U1)),
                    TypeSig::I4,
                    TypeSig::I4,
                ],
                TypeSig::I4,
                &[
                    buffer.clone(),
                    Value::I32(read as i32),
                    Value::I32((size - read) as i32),
                ],
            )?
            .ok_or_else(|| invalid("Stream.Read returned void"))?
            .as_i32()?;
        if count <= 0 {
            return Err(exception(
                "System.IO.EndOfStreamException",
                "Assembly stream ended early.",
            ));
        }
        if count as usize > size - read {
            return Err(invalid("Stream.Read returned more bytes than requested").into());
        }
        read += count as usize;
    }
    bytes(vm, &buffer).map_err(Into::into)
}
fn install(
    vm: &mut Runtime,
    context: usize,
    data: &[u8],
    origin: Option<PathBuf>,
) -> VmResult<usize> {
    install_with_symbols(vm, context, data, origin, None)
}
fn install_with_symbols(
    vm: &mut Runtime,
    context: usize,
    data: &[u8],
    origin: Option<PathBuf>,
    symbols: Option<&[u8]>,
) -> VmResult<usize> {
    alive(vm, context)?;
    crate::resource_limits::check_limit(
        "single metadata image bytes",
        vm.resource_limits().max_metadata_image_bytes,
        data.len(),
    )?;
    work(vm, data.len())?;
    let mut image = Assembly::parse_for_execution(data)
        .map_err(|e| exception("System.BadImageFormatException", &e.to_string()))?;
    // Validate this exact byte image before either a cache hit or publication.
    // A matching name/token must never substitute for signature verification.
    let verification_limit = vm.config.max_steps.map_or(vm.config.strong_name_max_work, |limit|
        vm.config.strong_name_max_work.min(limit.saturating_sub(vm.steps)));
    let verification = image.enforce_strong_name_policy(vm.config.strong_name_policy, verification_limit);
    let verification_work = usize::try_from(image.strong_name_verification.work)
        .map_err(|_| Error::ResourceLimit("strong-name verification work exceeds host address space".into()))?;
    work(vm, verification_work)?;
    verification.map_err(|error| match error {
        Error::ResourceLimit(_) => Trap::Error(error),
        _ => exception("System.IO.FileLoadException", &error.to_string()),
    })?;
    let identity = image
        .identity()
        .map_err(|e| exception("System.BadImageFormatException", &e.to_string()))?;
    let name = identity.name.clone();
    if let Some(&id) = vm.managed_loading.caches[context].get(&name) {
        if vm.assembly(id)?.identity()? == identity {
            return cached_install(vm, id, symbols);
        }
        return Err(exception(
            "System.IO.FileLoadException",
            "An assembly with the same simple name is already loaded.",
        ));
    }
    // Existing host images in Default remain available to managed callers.
    if context == 0 {
        if let Some(id) = vm
            .assemblies
            .iter()
            .enumerate()
            .filter(|(i, _)| !vm.managed_loading.assembly_contexts.contains_key(i))
            .find_map(|(id, a)| a.identity().is_ok_and(|i| i.name == name).then_some(id))
        {
            if vm.assembly(id)?.identity()? == identity {
                return cached_install(vm, id, symbols);
            }
            return Err(exception(
                "System.IO.FileLoadException",
                "An assembly with the same simple name is already loaded.",
            ));
        }
    }
    vm.check_metadata_admission(data.len())?;
    let id = vm.assemblies.len();
    vm.assemblies
        .try_reserve(1)
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    vm.managed_loading.caches[context]
        .try_reserve(1)
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    vm.managed_loading
        .assembly_contexts
        .try_reserve(1)
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    if origin.is_some() {
        vm.app_context_host
            .locations
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    }
    if context == 0 {
        vm.assembly_identities
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    }
    vm.reserve_metadata_admission()?;
    // Assembly descriptor and loader ownership are committed together below.
    // Reserve before publishing metadata or its conditional descriptor cache.
    vm.statics.try_reserve(2).map_err(|e| Error::ResourceLimit(e.to_string()))?;
    let prepared_symbols = match symbols {
        Some(symbols) => match vm.prepare_portable_pdb_for_image(id, &image, symbols) {
            Ok(prepared) => Some(prepared),
            Err(error @ Error::ResourceLimit(_)) => return Err(error.into()),
            // CLR LoadFromStream ignores malformed optional symbol images.
            Err(_) => None,
        },
        None => None,
    };
    let prepared_owner = reclamation::prepare_owner(vm, context)?;
    let (assembly_cache, assembly_value) = vm.prepare_resource_assembly_object(id)?;
    let context_owner = vm.builtin_type(ALC);
    let context_root = FieldHandle::new(context, CONTEXT_ROOT, context_owner);
    let context_object = vm.managed_loading.contexts[context];
    // Everything below is a commit to already reserved containers. In
    // particular, returning the Assembly wrapper cannot fail after admission.
    vm.managed_loading.caches[context].insert(name, id);
    vm.managed_loading.assembly_contexts.insert(id, context);
    if context == 0 {
        vm.assembly_identities.insert(identity, id);
    }
    if let Some(origin) = origin {
        vm.app_context_host.locations.insert(id, origin);
    }
    #[cfg(all(any(target_arch = "aarch64", target_arch = "x86_64"), any(target_os = "macos", target_os = "windows", target_os = "linux", target_os = "android")))]
    if let Some(cache) = &mut vm.leaf_jit { cache.assembly(id, data, &image); }
    vm.assemblies.push(Arc::new(image));
    vm.commit_metadata_admission(data.len());
    vm.statics.insert(assembly_cache, assembly_value);
    if let Some(owner) = prepared_owner { vm.managed_loading.loader_owners.insert(context, owner); }
    if !vm.managed_loading.collectible[context] {
        vm.statics.insert(context_root, Value::Object(context_object));
    }
    if let Some(prepared) = prepared_symbols {
        vm.commit_prepared_symbols(prepared);
    }
    legacy_policy::notify_assembly_loaded(vm, id)?;
    Ok(id)
}
fn cached_install(vm: &mut Runtime, id: usize, symbols: Option<&[u8]>) -> VmResult<usize> {
    // A pre-existing image remains committed even if a descriptor or optional
    // symbol update fails; no new metadata has been admitted on this path.
    context_assembly(vm, id)?;
    if let Some(symbols) = symbols {
        if let Err(error @ Error::ResourceLimit(_)) = vm.attach_portable_pdb(id, symbols) {
            return Err(error.into());
        }
    }
    Ok(id)
}
fn context_assembly(vm: &mut Runtime, id: usize) -> Result<Value> {
    vm.resource_assembly_object(id)
}
fn cached(vm: &Runtime, context: usize, request: &Request) -> Result<Option<usize>> {
    if let Some(&id) = vm.managed_loading.caches[context].get(&request.name.to_ascii_lowercase()) {
        return Ok(request.matches(&vm.assembly(id)?.identity()?).then_some(id));
    }
    if context == 0 {
        for (id, image) in vm.assemblies.iter().enumerate() {
            if vm
                .managed_loading
                .assembly_contexts
                .get(&id)
                .is_some_and(|context| *context != 0)
            {
                continue;
            }
            if request.matches(&image.identity()?) {
                return Ok(Some(id));
            }
        }
    }
    Ok(None)
}
fn validate_resolved(vm: &mut Runtime, value: Value, request: &Request) -> VmResult<Option<usize>> {
    if matches!(value, Value::Null) {
        return Ok(None);
    }
    let id = vm.reflected_resource_assembly(&value).map_err(|_| {
        exception(
            "System.IO.FileLoadException",
            "A resolver must return a runtime assembly.",
        )
    })?;
    if !request.matches(&vm.assembly(id)?.identity()?) {
        return Err(exception(
            "System.IO.FileLoadException",
            "The resolved assembly identity does not match the request.",
        ));
    }
    Ok(Some(id))
}
// Native assembly resolution is an exception boundary. Guest first-pass filters
// must see the binder's new exception only after the callback's finally blocks.
// The original object remains InnerException, including file/bad-image failures
// for which CoreCLR creates another exception of the same built-in family.
fn resolver_callback<T>(
    vm: &mut Runtime,
    action: impl FnOnce(&mut Runtime) -> VmResult<T>,
) -> VmResult<T> {
    let result = vm.with_exception_boundary(action);
    match result {
        Ok(value) => Ok(value),
        Err(error) => match vm.normalize_trap(error) {
            Trap::Exception(inner) => {
                let _root = vm.heap.root(inner)?;
                let actual = vm.exception_details(inner)?.0;
                let missing = vm.builtin_type("System.IO.FileNotFoundException");
                let bad_image = vm.builtin_type("System.BadImageFormatException");
                let name = if vm.type_assignable(&actual, &missing)? {
                    "System.IO.FileNotFoundException"
                } else if vm.type_assignable(&actual, &bad_image)? {
                    "System.BadImageFormatException"
                } else {
                    "System.IO.FileLoadException"
                };
                let ty = vm.builtin_type(name);
                let object = vm.heap.allocate(ObjectData::Exception {
                    ty,
                    message: "The assembly resolution callback threw an exception.".into(),
                    inner: Some(inner),
                    stack_trace: Vec::new(),
                })?;
                Err(Trap::Exception(object))
            }
            // Host resource/capability failures are not managed binder errors.
            other => Err(other),
        },
    }
}
fn resolution_scope<T>(
    vm: &mut Runtime,
    context: usize,
    request: &Request,
    action: impl FnOnce(&mut Runtime) -> VmResult<T>,
) -> VmResult<T> {
    // Reentering the same name is legal: a callback can stop recursion itself.
    // Bound the work and native scope depth with the host's existing limits,
    // instead of rejecting the first repeated (context, name) pair.
    work(vm, 1)?;
    let depth = vm.managed_loading.resolving.len();
    if depth >= vm.config.max_frames {
        return Err(
            Error::ResourceLimit("maximum assembly resolution depth reached".into()).into(),
        );
    }
    vm.managed_loading
        .resolving
        .try_reserve(1)
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    vm.managed_loading
        .resolving
        .push((context, request.name.to_ascii_lowercase()));
    let result = action(vm);
    vm.managed_loading.resolving.truncate(depth);
    result
}
fn load_override(vm: &mut Runtime, context: usize, name: &Value) -> VmResult<Value> {
    let receiver = Value::Object(vm.managed_loading.contexts[context]);
    let name_type = vm.builtin_type(ASSEMBLY_NAME);
    let assembly_type = vm.builtin_type(ASSEMBLY);
    resolver_callback(vm, |vm| {
        vm.linq_interface(
            receiver,
            ALC,
            vec![],
            "Load",
            vec![TypeSig::Class(name_type.token)],
            TypeSig::Class(assembly_type.token),
            &[name.clone()],
        )
    })?
    .ok_or_else(|| invalid("AssemblyLoadContext.Load returned void").into())
}
fn load_name(vm: &mut Runtime, context: usize, name: &Value) -> VmResult<usize> {
    let request = core_identity::loading_request(vm, name)?;
    if let Some(id) = cached(vm, context, &request)? {
        return Ok(id);
    }
    resolution_scope(vm, context, &request, |vm| {
        let receiver = Value::Object(vm.managed_loading.contexts[context]);
        let resolved = load_override(vm, context, name)?;
        if let Some(id) = validate_resolved(vm, resolved, &request)? {
            return Ok(id);
        }
        if context != 0 {
            if let Some(id) = cached(vm, 0, &request)? {
                return Ok(id);
            }
        }
        let handler = get(vm, &receiver, RESOLVING)?;
        if let Some((_, entries)) = handlers(vm, &handler)? {
            vm.transient_roots.push(handler);
            for entry in entries {
                let (target, args) =
                    vm.reflection_delegate_target(&entry, &[receiver.clone(), name.clone()])?;
                let resolved = resolver_callback(vm, |vm| vm.invoke_target(target, args))?
                    .ok_or_else(|| invalid("Resolving handler returned void"))?;
                if let Some(id) = validate_resolved(vm, resolved, &request)? {
                    return Ok(id);
                }
            }
        }
        Err(exception(
            "System.IO.FileNotFoundException",
            &format!("Could not load assembly '{}'.", request.name),
        ))
    })
}
fn known_framework(request: &Request) -> Option<String> {
    let (name, token) = match request.name.to_ascii_lowercase().as_str() {
        "system.private.corelib" => (
            "System.Private.CoreLib",
            [0x7c, 0xec, 0x85, 0xd7, 0xbe, 0xa7, 0x79, 0x8e],
        ),
        "system.runtime" => (
            "System.Runtime",
            [0xb0, 0x3f, 0x5f, 0x7f, 0x11, 0xd5, 0x0a, 0x3a],
        ),
        "system.runtime.loader" => (
            "System.Runtime.Loader",
            [0xb0, 0x3f, 0x5f, 0x7f, 0x11, 0xd5, 0x0a, 0x3a],
        ),
        _ => return None,
    };
    let identity = AssemblyIdentity {
        name: name.to_ascii_lowercase(),
        version: [8, 0, 0, 0],
        culture: String::new(),
        public_key_token: Some(token),
        content_type: 0,
    };
    if !request.matches(&identity) {
        return None;
    }
    let token = token.iter().map(|b| format!("{b:02x}")).collect::<String>();
    Some(format!(
        "{name}, Version=8.0.0.0, Culture=neutral, PublicKeyToken={token}"
    ))
}

// Explicit host policy is exact-identity policy even when ordinary managed
// load contexts allow an equal-or-newer version. A partial Assembly.Load name
// must identify only one selected image; HashSet iteration is never a tie-break.
fn selected_framework(vm: &Runtime, request: &Request) -> Result<Option<usize>> {
    let mut selected = None;
    for identity in &vm.managed_framework_assemblies {
        if request.name.eq_ignore_ascii_case(&identity.name)
            && request.version.is_none_or(|version| version == identity.version)
            && request.culture.eq_ignore_ascii_case(&identity.culture)
            && request.token.is_none_or(|token| identity.public_key_token == Some(token))
            && request.content_type == identity.content_type
        {
            let id = *vm.assembly_identities.get(identity)
                .ok_or_else(|| Error::TypeLoad("selected managed framework image is no longer loaded".into()))?;
            if selected.replace(id).is_some() {
                return Err(Error::TypeLoad(
                    "partial assembly name matches multiple selected managed framework images; specify the full identity".into(),
                ));
            }
        }
    }
    Ok(selected)
}

fn selected_framework_object(vm: &mut Runtime, context: usize, name: &Value, id: usize) -> VmResult<Value> {
    alive(vm, context)?;
    let request = core_identity::loading_request(vm, name)?;
    // A shared Default dependency is not a successful custom-context cache
    // insertion. Repeated explicit LoadFromAssemblyName calls must still run
    // Load; actual AssemblyRef resolution has its separate references cache.
    resolution_scope(vm, context, &request, |vm| {
        let resolved = load_override(vm, context, name)?;
        if !matches!(resolved, Value::Null)
            && vm.reflected_resource_assembly(&resolved).ok() != Some(id)
        {
            return Err(exception("System.IO.FileLoadException",
                "Framework assembly resolution must return the host-selected implementation or null."));
        }
        context_assembly(vm, id).map_err(Into::into)
    })
}

fn load_name_object(vm: &mut Runtime, context: usize, name: &Value) -> VmResult<Value> {
    let request = core_identity::loading_request(vm, name)?;
    if let Some(id) = selected_framework(vm, &request)? {
        return selected_framework_object(vm, context, name, id);
    }
    if let Some(identity) = known_framework(&request) {
        let key = (context, request.name.to_ascii_lowercase());
        if key.1 == "system.private.corelib" || vm.managed_loading.shared_profiles.contains(&key) {
            return core_identity::loading_profile_object(vm, &identity).map_err(Into::into);
        }
        return resolution_scope(vm, context, &request, |vm| {
            let resolved = load_override(vm, context, name)?;
            // Root the callback result before constructing the canonical
            // Default identity, which can allocate and trigger collection.
            let mark = vm.transient_roots.len();
            vm.transient_roots.push(resolved.clone());
            let selected = core_identity::loading_profile_object(vm, &identity);
            vm.transient_roots.truncate(mark);
            let selected = selected?;
            if !matches!(resolved, Value::Null) && resolved != selected {
                return Err(exception(
                    "System.IO.FileLoadException",
                    "Framework assembly resolution returned another identity.",
                ));
            }
            vm.managed_loading
                .shared_profiles
                .try_reserve(1)
                .map_err(|e| Error::ResourceLimit(e.to_string()))?;
            vm.managed_loading.shared_profiles.insert(key);
            Ok(selected)
        });
    }
    let id = load_name(vm, context, name)?;
    context_assembly(vm, id).map_err(Into::into)
}
fn load_path(vm: &mut Runtime, context: usize, path: &Path) -> VmResult<usize> {
    alive(vm, context)?;
    crate::platform::require_filesystem()?;
    let image_limit = vm.resource_limits().max_metadata_image_bytes;
    let work_limit = vm
        .config
        .max_steps
        .map(|max| usize::try_from(max.saturating_sub(vm.steps)).unwrap_or(usize::MAX));
    let read_limit = match (image_limit, work_limit) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    let data = vm.io_read_file_bounded(path, read_limit)?;
    let origin = std::fs::canonicalize(path).map_err(Error::from)?;
    install(vm, context, &data, Some(origin))
}
fn add_event(
    vm: &mut Runtime,
    receiver: &Value,
    handler: &Value,
    token: u32,
    remove: bool,
) -> VmResult<()> {
    let old = get(vm, receiver, token)?;
    let e = ExternalMethod {
        owner: vm.builtin_type("System.Delegate"),
        name: if remove { "Remove" } else { "Combine" }.into(),
        assembly: usize::MAX,
        method_token: None,
        method_args: vec![],
        signature: MethodSig {
            has_this: false,
            explicit_this: false,
            generic_arity: 0,
            calling_convention: 0,
            sentinel: None,
            params: vec![TypeSig::Object, TypeSig::Object],
            return_type: TypeSig::Object,
        },
    };
    let value = vm
        .delegate_call(&e, &[old, handler.clone()])?
        .ok_or_else(|| invalid("delegate combination returned void"))?;
    put(vm, receiver, &[(token, value)])?;
    Ok(())
}
fn unload(vm: &mut Runtime, receiver: &Value, id: usize) -> VmResult<()> {
    if get(vm, receiver, COLLECTIBLE)?.as_i32()? == 0 {
        return Err(exception(
            "System.InvalidOperationException",
            "This context is not collectible.",
        ));
    }
    vm.reserve_finalizer_suppression()?;
    vm.commit_finalizer_suppression(receiver.as_object()?);
    initiate_unload(vm, receiver, id)
}

fn initiate_unload(vm: &mut Runtime, receiver: &Value, id: usize) -> VmResult<()> {
    let event = get(vm, receiver, UNLOADING)?;
    put(vm, receiver, &[(UNLOADING, Value::Null)])?;
    if let Some((_, entries)) = handlers(vm, &event)? {
        vm.transient_roots.push(event);
        for entry in entries {
            let (target, args) = vm.reflection_delegate_target(&entry, &[receiver.clone()])?;
            vm.invoke_target(target, args)?;
        }
    }
    if !vm.managed_loading.unloading.contains(&id) {
        vm.managed_loading.unloading.try_reserve(1)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        // After unload initiation the loader owner holds the context, not the
        // reverse. Live instances/metadata keep the owner alive. The normal
        // finalizer queue releases this edge only after those users disappear.
        let owner = match vm.managed_loading.loader_owners.get(&id).copied() {
            Some(owner) => owner,
            None => reclamation::prepare_owner(vm, id)?.expect("collectible owner"),
        };
        let owner_type = vm.builtin_type("UnityClr.LoadContextReleaseOwner");
        let mut fields = HashMap::default();
        fields.try_reserve(1).map_err(|error| Error::ResourceLimit(error.to_string()))?;
        fields.insert(FieldHandle::new(usize::MAX, CONTEXT_ROOT, owner_type.clone()), receiver.clone());
        vm.heap.replace_data(owner, ObjectData::Instance { ty: owner_type, fields: fields.into() })?;
        vm.register_load_context_release(owner)?;
        vm.managed_loading.loader_owners.insert(id, owner);
        vm.managed_loading.unloading.insert(id);
    }
    let owner = vm.builtin_type(ALC);
    vm.statics.remove(&FieldHandle::new(id, CONTEXT_ROOT, owner));
    Ok(())
}

fn signature(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> VmResult<(Vec<String>, String)> {
    if e.signature.explicit_this
        || e.signature.calling_convention != 0
        || e.signature.sentinel.is_some()
        || e.signature.generic_arity != 0
        || !e.method_args.is_empty()
        || args.len() != e.signature.params.len() + usize::from(e.signature.has_this)
        || !e.owner.generic_args.is_empty()
        || !e
            .signature
            .params
            .iter()
            .chain(std::iter::once(&e.signature.return_type))
            .all(|s| vm.linq_signature_type_kind(e, s, 0))
    {
        return Err(unsupported(e));
    }
    let mut names = Vec::new();
    for s in e
        .signature
        .params
        .iter()
        .chain(std::iter::once(&e.signature.return_type))
    {
        let ty = vm.resolve_sig(e.assembly, s, &[], &[])?;
        fn intrinsic(vm: &Runtime, ty: &TypeHandle) -> bool {
            if let Some((element, _)) = vm.compound_elements.get(ty) {
                return intrinsic(vm, element);
            }
            ty.is_builtin() && ty.generic_args.iter().all(|t| intrinsic(vm, t))
        }
        if !intrinsic(vm, &ty) {
            return Err(unsupported(e));
        }
        names.push(vm.type_name(&ty)?);
    }
    let returned = names.pop().unwrap();
    Ok((names, returned))
}

pub(crate) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    if let Some(result) = enumeration::call(vm, e, args) {
        return Some(result);
    }
    if !e.owner.is_builtin() {
        return None;
    }
    let owner = vm.base_type_name(&e.owner).ok()?;
    let assembly_api = matches!(
        owner.as_str(),
        ASSEMBLY | "System.Reflection.RuntimeAssembly"
    ) && matches!(
        e.name.as_str(),
        "Load"
            | "LoadFrom"
            | "LoadFile"
            | "GetTypes"
            | "GetReferencedAssemblies"
            | "get_ReflectionOnly"
            | "GetExportedTypes"
            | "GetType"
            | "get_IsCollectible"
    );
    let context_api = matches!(owner.as_str(), ALC | DEFAULT_ALC | INDIVIDUAL_ALC);
    let object_string = owner == "System.Object"
        && e.name == "ToString"
        && args
            .first()
            .is_some_and(|value| get(vm, value, ID).is_ok_and(|v| matches!(v, Value::I64(_))));
    if !assembly_api && !context_api && !object_string {
        return None;
    }
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend_from_slice(args);
    let result = (|| {
        let (parameters, returned) = signature(vm, e, args)?;
        let p = parameters.iter().map(String::as_str).collect::<Vec<_>>();
        let r = returned.as_str();
        if assembly_api {
            return assembly_call(vm, e, args, &p, r);
        }
        if !e.signature.has_this {
            return match(e.name.as_str(),p.as_slice(),r) {
                ("get_Default",[],ALC)=>Ok(Some(default_context(vm)?)),
                ("get_All",[],"System.Collections.Generic.IEnumerable`1[System.Runtime.Loader.AssemblyLoadContext]")=>{
                    Ok(Some(enumeration::new(vm, -2)?))
                }
                ("GetLoadContext",[ASSEMBLY],ALC)=>{
                    if matches!(args[0],Value::Null){return Err(argument(vm,"System.ArgumentNullException",Some("assembly")));}
                    default_context(vm)?;
                    if core_identity::profile_only_assembly(vm,&args[0]){return Ok(Some(default_context(vm)?));}
                    let id=vm.reflected_resource_assembly(&args[0])?;
                    let context=*vm.managed_loading.assembly_contexts.get(&id).unwrap_or(&0);
                    let object = vm.managed_loading.contexts[context];
                    Ok(Some(if vm.heap.is_live(object) { Value::Object(object) } else { Value::Null }))
                }
                _=>Err(unsupported(e))
            };
        }
        if e.name == ".ctor" {
            let (name, collectible) = match (p.as_slice(), r) {
                ([], "System.Void") => (Value::Null, false),
                (["System.Boolean"], "System.Void") => (Value::Null, args[1].as_i32()? != 0),
                (["System.String", "System.Boolean"], "System.Void") => {
                    (args[1].clone(), args[2].as_i32()? != 0)
                }
                _ => return Err(unsupported(e)),
            };
            default_context(vm)?;
            initialize(vm, &args[0], name, collectible)?;
            return Ok(None);
        }
        if e.name == "Finalize" && p.is_empty() && r == "System.Void" {
            finalize_context(vm, args[0].as_object()?)?;
            return Ok(None);
        }
        let id = context_id(vm, &args[0])?;
        match (e.name.as_str(), p.as_slice(), r) {
            ("get_Name", [], "System.String") => Ok(Some(get(vm, &args[0], NAME)?)),
            ("get_IsCollectible", [], "System.Boolean") => {
                Ok(Some(get(vm, &args[0], COLLECTIBLE)?))
            }
            ("ToString", [], "System.String") => {
                let name = get(vm, &args[0], NAME)?;
                let name = if matches!(name, Value::Null) {
                    String::new()
                } else {
                    vm.get_string(name.as_object()?)?
                };
                let ty = vm.value_type(&args[0])?;
                let type_name = vm.type_name(&ty)?;
                Ok(Some(text(vm, &format!("\"{name}\" {type_name} #{id}"))?))
            }
            (
                "get_Assemblies",
                [],
                "System.Collections.Generic.IEnumerable`1[System.Reflection.Assembly]",
            ) => {
                let ids = (0..vm.assemblies.len())
                    .filter(|id| !vm.managed_loading.retired.contains(id))
                    .filter(|i| *vm.managed_loading.assembly_contexts.get(i).unwrap_or(&0) == id)
                    .collect::<Vec<_>>();
                let mut values = Vec::new();
                for id in ids {
                    let value = context_assembly(vm, id)?;
                    vm.transient_roots.push(value.clone());
                    values.push(value);
                }
                let ty = vm.builtin_type(ASSEMBLY);
                Ok(Some(Value::Object(vm.make_array(ty, values)?)))
            }
            ("Load", [ASSEMBLY_NAME], ASSEMBLY) => Ok(Some(Value::Null)),
            ("LoadFromAssemblyName", [ASSEMBLY_NAME], ASSEMBLY) => {
                if matches!(args[1], Value::Null) {
                    return Err(argument(
                        vm,
                        "System.ArgumentNullException",
                        Some("assemblyName"),
                    ));
                }
                Ok(Some(load_name_object(vm, id, &args[1])?))
            }
            ("LoadFromStream", [STREAM], ASSEMBLY)
            | ("LoadFromStream", [STREAM, STREAM], ASSEMBLY) => {
                if matches!(args[1], Value::Null) {
                    return Err(argument(
                        vm,
                        "System.ArgumentNullException",
                        Some("assembly"),
                    ));
                }
                let bytes = stream_bytes(vm, &args[1])?;
                if bytes.is_empty() {
                    return Err(exception(
                        "System.BadImageFormatException",
                        "Assembly stream is empty.",
                    ));
                }
                // The CLR ignores invalid optional symbol images. Valid portable
                // PDB integration is handled separately by the existing host API.
                let symbols = if args.len() == 3 && !matches!(args[2], Value::Null) {
                    Some(stream_bytes(vm, &args[2])?)
                } else {
                    None
                };
                let assembly = install_with_symbols(vm, id, &bytes, None, symbols.as_deref())?;
                Ok(Some(context_assembly(vm, assembly)?))
            }
            ("LoadFromAssemblyPath", ["System.String"], ASSEMBLY) => {
                if matches!(args[1], Value::Null) {
                    return Err(argument(
                        vm,
                        "System.ArgumentNullException",
                        Some("assemblyPath"),
                    ));
                }
                let path = vm.get_string(args[1].as_object()?)?;
                if !Path::new(&path).is_absolute() {
                    return Err(argument(
                        vm,
                        "System.ArgumentException",
                        Some("assemblyPath"),
                    ));
                }
                let assembly = load_path(vm, id, Path::new(&path))?;
                Ok(Some(context_assembly(vm, assembly)?))
            }
            ("Unload", [], "System.Void") => {
                unload(vm, &args[0], id)?;
                Ok(None)
            }
            (
                name,
                ["System.Func`3[System.Runtime.Loader.AssemblyLoadContext,System.Reflection.AssemblyName,System.Reflection.Assembly]"],
                "System.Void",
            ) if matches!(name, "add_Resolving" | "remove_Resolving") => {
                add_event(
                    vm,
                    &args[0],
                    &args[1],
                    RESOLVING,
                    name.starts_with("remove_"),
                )?;
                Ok(None)
            }
            (
                name,
                ["System.Action`1[System.Runtime.Loader.AssemblyLoadContext]"],
                "System.Void",
            ) if matches!(name, "add_Unloading" | "remove_Unloading") => {
                add_event(
                    vm,
                    &args[0],
                    &args[1],
                    UNLOADING,
                    name.starts_with("remove_"),
                )?;
                Ok(None)
            }
            _ => Err(unsupported(e)),
        }
    })();
    vm.transient_roots.truncate(mark);
    Some(result)
}

fn assembly_call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[&str],
    r: &str,
) -> VmResult<Option<Value>> {
    if !e.signature.has_this {
        if e.name == "Load" && matches!(p, ["System.String"] | [ASSEMBLY_NAME]) && r == ASSEMBLY {
            if matches!(args[0], Value::Null) {
                return Err(argument(
                    vm,
                    "System.ArgumentNullException",
                    Some(if p == ["System.String"] {
                        "assemblyName"
                    } else {
                        "assemblyRef"
                    }),
                ));
            }
            default_context(vm)?;
            let context = vm
                .frames
                .last()
                .and_then(|frame| {
                    vm.managed_loading
                        .assembly_contexts
                        .get(&frame.method.assembly)
                })
                .copied()
                .unwrap_or(0);
            let name = if p == ["System.String"] {
                core_identity::loading_name_from_string(vm, &args[0])?
            } else {
                args[0].clone()
            };
            vm.transient_roots.push(name.clone());
            return Ok(Some(load_name_object(vm, context, &name)?));
        }
        if matches!(e.name.as_str(), "LoadFrom" | "LoadFile")
            && p == ["System.String"]
            && r == ASSEMBLY
        {
            let parameter = if e.name == "LoadFile" {
                "path"
            } else {
                "assemblyFile"
            };
            if matches!(args[0], Value::Null) {
                return Err(argument(
                    vm,
                    "System.ArgumentNullException",
                    Some(parameter),
                ));
            }
            let path = vm.get_string(args[0].as_object()?)?;
            if path.is_empty() {
                return Err(argument(vm, "System.ArgumentException", Some("path")));
            }
            if e.name == "LoadFile" && !Path::new(&path).is_absolute() {
                return Err(argument(vm, "System.ArgumentException", Some("path")));
            }
            default_context(vm)?;
            if e.name == "LoadFrom" {
                let id = load_path(vm, 0, Path::new(&path))?;
                return Ok(Some(context_assembly(vm, id)?));
            }
            crate::platform::require_filesystem()?;
            let origin = std::fs::canonicalize(&path).map_err(|_| {
                exception(
                    "System.IO.FileNotFoundException",
                    "Assembly file was not found.",
                )
            })?;
            if let Some(id) = vm.managed_loading.file_contexts.get(&origin).copied() {
                return Ok(Some(context_assembly(vm, id)?));
            }
            vm.managed_loading
                .file_contexts
                .try_reserve(1)
                .map_err(|e| Error::ResourceLimit(e.to_string()))?;
            let context = individual_context(vm)?;
            let id = load_path(vm, context, &origin)?;
            vm.managed_loading.file_contexts.insert(origin, id);
            return Ok(Some(context_assembly(vm, id)?));
        }
        if e.name == "Load"
            && matches!(p, ["System.Byte[]"] | ["System.Byte[]", "System.Byte[]"])
            && r == ASSEMBLY
        {
            if matches!(args[0], Value::Null) {
                return Err(argument(
                    vm,
                    "System.ArgumentNullException",
                    Some("rawAssembly"),
                ));
            }
            let data = bytes(vm, &args[0])?;
            if data.is_empty() {
                return Err(exception(
                    "System.BadImageFormatException",
                    "Assembly image is empty.",
                ));
            }
            let context = individual_context(vm)?;
            let symbols = if args.len() == 2 && !matches!(args[1], Value::Null) {
                Some(bytes(vm, &args[1])?)
            } else {
                None
            };
            let id = install_with_symbols(vm, context, &data, None, symbols.as_deref())?;
            return Ok(Some(context_assembly(vm, id)?));
        }
        return Err(unsupported(e));
    }
    let id = vm.reflected_resource_assembly(&args[0])?;
    if e.name == "get_ReflectionOnly" && p.is_empty() && r == "System.Boolean" {
        // Every image admitted by this runtime is an execution assembly.
        return Ok(Some(Value::I32(0)));
    }
    if e.name == "GetReferencedAssemblies" && p.is_empty() && r == "System.Reflection.AssemblyName[]" {
        let image = vm.assembly_arc(id)?;
        let mut names = Vec::with_capacity(image.references.len());
        for reference in &image.references {
            let name = core_identity::loading_name_from_reference(vm, reference)?;
            vm.transient_roots.push(name.clone());
            names.push(name);
        }
        let ty = vm.builtin_type("System.Reflection.AssemblyName");
        return Ok(Some(Value::Object(vm.make_array(ty, names)?)));
    }
    if e.name == "get_IsCollectible" && p.is_empty() && r == "System.Boolean" {
        let value = if let Some(context) = vm.managed_loading.assembly_contexts.get(&id).copied() {
            get(
                vm,
                &Value::Object(vm.managed_loading.contexts[context]),
                COLLECTIBLE,
            )?
        } else {
            Value::I32(0)
        };
        return Ok(Some(value));
    }
    if e.name == "GetType"
        && matches!(
            p,
            ["System.String"]
                | ["System.String", "System.Boolean"]
                | ["System.String", "System.Boolean", "System.Boolean"]
        )
        && r == "System.Type"
    {
        if matches!(args[1], Value::Null) {
            return Err(argument(vm, "System.ArgumentNullException", Some("name")));
        }
        let name = vm.get_string(args[1].as_object()?)?;
        if name.is_empty() {
            return Err(argument(vm, "System.ArgumentException", Some("name")));
        }
        let throw = args
            .get(2)
            .is_some_and(|v| v.as_i32().is_ok_and(|n| n != 0));
        let ignore = args
            .get(3)
            .is_some_and(|v| v.as_i32().is_ok_and(|n| n != 0));
        let found = (|| -> Result<Option<TypeHandle>> { if ignore {
            let names = vm
                .assembly(id)?
                .types
                .iter()
                .map(|t| Ok((t.token, vm.assembly(id)?.type_name(t.token)?)))
                .collect::<Result<Vec<_>>>()?;
            let requested = name.encode_utf16().collect::<Vec<_>>();
            let mut found = None;
            for (token, candidate) in names {
                if vm.globalization_ordinal_ignore_case_units(
                    &candidate.encode_utf16().collect::<Vec<_>>(),
                    &requested,
                ).map_err(|error| vm.transport_error(error))? {
                    found = Some(TypeHandle::new(id, token));
                    break;
                }
            }
            Ok(found)
        } else {
            match vm.resolve_named_type(id, &name) {
                Ok(ty) => Ok(Some(ty)),
                Err(Error::TypeLoad(_)) => Ok(None),
                Err(error) => Err(error),
            }
        }} )().and_then(|found| {
            if let Some(ty) = &found {
                // Type identity lookup alone is insufficient: CoreCLR loads
                // the base/interface graph before returning RuntimeType.
                type_loading::prepare(vm, ty)?;
            }
            Ok(found)
        });
        let found = match found {
            Ok(found) => found,
            Err(error) if !throw && error.managed_type_name() == Some("System.IO.FileNotFoundException") => None,
            Err(error) => return Err(error.into()),
        };
        return match found {
            Some(ty) => Ok(Some(Value::Object(
                vm.reflection_object(RuntimeToken::Type(ty.into()))?,
            ))),
            None if !throw => Ok(Some(Value::Null)),
            None => Err(exception(
                "System.TypeLoadException",
                &format!("Could not load type '{name}'."),
            )),
        };
    }
    if matches!(e.name.as_str(), "GetTypes" | "GetExportedTypes")
        && p.is_empty()
        && r == "System.Type[]"
    {
        let image = vm.assembly(id)?;
        let exported = e.name == "GetExportedTypes";
        fn visible(image: &Assembly, mut token: u32) -> bool {
            // Untrusted NestedClass rows may form a multi-node cycle. Bound
            // traversal by the number of types instead of recursing natively.
            for _ in 0..image.types.len() {
                let Ok(t) = image.type_def(token) else {
                    return false;
                };
                match t.flags & 7 {
                    1 => return true,
                    2 => match image
                        .nested_types
                        .iter()
                        .find(|(nested, _)| *nested == token)
                    {
                        Some((_, parent)) => token = *parent,
                        None => return false,
                    },
                    _ => return false,
                }
            }
            false
        }
        let tokens = image
            .types
            .iter()
            .filter(|t| t.name != "<Module>" && (!exported || visible(image, t.token)))
            .map(|t| t.token)
            .collect::<Vec<_>>();
        let mut values = Vec::new();
        for token in tokens {
            let value = Value::Object(
                vm.reflection_object(RuntimeToken::Type(TypeHandle::new(id, token).into()))?,
            );
            vm.transient_roots.push(value.clone());
            values.push(value);
        }
        let ty = vm.builtin_type("System.Type");
        return Ok(Some(Value::Object(vm.make_array(ty, values)?)));
    }
    Err(unsupported(e))
}

impl Runtime {
    pub(crate) fn resolve_execution_assembly_reference(
        &mut self,
        requester: usize,
        token: u32,
    ) -> Result<AssemblyBinding> {
        let Some(context) = self
            .managed_loading
            .assembly_contexts
            .get(&requester)
            .copied()
        else {
            return self.resolve_assembly_reference(requester, token);
        };
        if token >> 24 != 0x23 || token & 0xffffff == 0 {
            return self.resolve_assembly_reference(requester, token);
        }
        let reference = self
            .assembly(requester)?
            .references
            .get((token & 0xffffff) as usize - 1)
            .cloned()
            .ok_or_else(|| invalid("invalid AssemblyRef"))?;
        let identity = reference.identity()?;
        let key = (context, identity.clone());
        if let Some(binding) = self.managed_loading.references.get(&key) {
            return Ok(binding.clone());
        }
        let mark = self.transient_roots.len();
        let result = (|| -> VmResult<AssemblyBinding> {
            let name = core_identity::loading_name_from_reference(self, &reference)?;
            self.transient_roots.push(name.clone());
            let request = Request::from_identity(&identity);
            // Host-selected framework images are shared Default dependencies.
            // Resolve the exact host policy before a context's equal-or-newer
            // cache or intrinsic fallback can silently change the type owner.
            if binding::intrinsic_assembly_profile(&identity).is_some() {
                if let AssemblyBinding::Loaded { assembly, .. } = self.resolve_assembly_identity(&identity)? {
                    selected_framework_object(self, context, &name, assembly)?;
                    return self.resolve_assembly_identity(&identity).map_err(Into::into);
                }
            }
            if let Some(id) = cached(self, context, &request)? {
                if binding::intrinsic_assembly_profile(&identity).is_none() {
                    return Ok(AssemblyBinding::Loaded {
                        requested: identity.clone(),
                        effective: self.assembly(id)?.identity()?,
                        assembly: id,
                        redirected: false,
                    });
                }
            }
            // Framework references still run the custom context's Load override
            // before using the canonical intrinsic identity from Default.
            if let Some(profile) = binding::intrinsic_assembly_profile(&identity) {
                if known_framework(&request).is_some() {
                    // Explicitly returning the same canonical Default assembly
                    // is legal, as is returning null to request that fallback.
                    load_name_object(self, context, &name)?;
                } else {
                    resolution_scope(self, context, &request, |vm| {
                        let resolved = load_override(vm, context, &name)?;
                        if !matches!(resolved, Value::Null) {
                            return Err(exception(
                                "System.IO.FileLoadException",
                                "Framework identities cannot be replaced by a custom context.",
                            ));
                        }
                        Ok(())
                    })?;
                }
                return Ok(AssemblyBinding::Intrinsic {
                    requested: identity.clone(),
                    effective: identity.clone(),
                    profile,
                });
            }
            let id = load_name(self, context, &name)?;
            Ok(AssemblyBinding::Loaded {
                requested: identity.clone(),
                effective: self.assembly(id)?.identity()?,
                assembly: id,
                redirected: false,
            })
        })();
        self.transient_roots.truncate(mark);
        let result = result.map_err(|e| self.transport_error(e))?;
        self.managed_loading.references.insert(key, result.clone());
        Ok(result)
    }
}
