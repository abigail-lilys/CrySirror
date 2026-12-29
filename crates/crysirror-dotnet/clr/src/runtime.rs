//! Runtime ownership, host calls and managed invocation.
use crate::heap::{GcStats, Heap, ObjectData, RootedObject};
use crate::metadata::*;
use crate::value::*;
use crate::{Assembly, Error, Result};
use crate::fast_hash::{HashMap, HashSet};
use std::sync::Arc;
mod app_context;
mod builtin_names;
mod initializers;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod leaf_jit;
#[cfg(all(all(any(target_arch = "aarch64", target_arch = "x86_64"), any(target_os = "macos", target_os = "windows", target_os = "linux", target_os = "android")), not(all(target_os = "macos", target_arch = "aarch64"))))]
#[path = "runtime/leaf_jit/native.rs"]
mod leaf_jit;
mod method_profile;
mod arrays;
mod assembly_resources;
mod big_integer;
pub mod binding;
mod bit_converter;
mod bit_operations;
mod standard_format;
mod corlib_reflection;
mod base64;
mod utf8_integers;
mod marshal_layout;
mod builtins;
mod binary_io;
mod buffer;
pub(crate) mod custom_format;
pub mod host_api;
mod environment;
mod collections_extra;
mod concurrent_collections;
mod core_identity;
mod cryptography;
pub(crate) use cryptography::{strong_name_rsa_sha1, strong_name_sha1};
pub use big_integer::BigIntegerFloatMode;
mod decimal;
mod dictionary;
mod encoding;
mod bit_array;
mod bcl_metadata;
mod execution_context;
mod finalization;
mod game_network;
mod game_callbacks;
mod net_primitives;
mod memory_views;
mod native_memory;
pub use native_memory::NativeBufferBorrow;
mod unsafe_memory;
mod typed_references;
mod varargs;
mod type_initialization;
mod symbols;
pub use symbols::{DiagnosticError, ManagedExceptionRecord, ManagedStackFrame, SymbolLimits};
mod reflection_types;
mod safe_handles;
pub use finalization::FinalizerMode;
mod custom_attributes;
mod gc_handles;
mod gc_control;
mod generic_constraints;
mod globalization;
mod guid;
pub use binding::{AssemblyBinding, IntrinsicAssemblyProfile};
mod immutable_collections;
mod interfaces;
mod interpreter;
mod intrinsic_modifiers;
pub mod io;
mod json;
mod linked_priority;
mod linq;
mod list;
mod loader;
mod managed_loading;
mod lazy;
mod legacy_policy;
mod modern;
mod reference_tuple;
mod uri;
mod string_normalization;
mod comparers;
mod native_library;
mod numeric;
mod numeric_types;
mod ordered_collections;
mod ordinal_string_comparer;
mod pinvoke;
pub mod native_components;
mod reflection_completion;
mod regex;
mod random;
mod resource_limits;
mod resource_manager;
mod scalar_contracts;
mod scalar_il;
mod enums;
mod semaphore_slim;
mod serialization_info;
mod synchronization;
mod synchronization_slim;
mod tasks;
mod text_primitives;
mod thread_local;
mod threading;
mod time;
mod wait_handles;
mod weak_references;
mod xml;
mod compression;
mod zip;
pub use threading::SharedRuntime;

/// Explicit integer Enumerable.Sum evaluation order, independent of TFM and CPU flags.
/// Vector modes emulate the CoreCLR 8 lane algorithm without executing SIMD instructions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinqIntegerSumMode {
    /// Sequential checked accumulation, as with disabled hardware intrinsics.
    Scalar,
    /// CoreCLR 8 with 128-bit vectors; long falls back to scalar because it has two lanes.
    CoreClr8Vector128,
    /// CoreCLR 8 with 256-bit vectors: eight int lanes or four long lanes.
    CoreClr8Vector256,
}
impl LinqIntegerSumMode {
    /// Stable name used by the CLI and read-only compatibility report.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Scalar => "scalar",
            Self::CoreClr8Vector128 => "coreclr8-vector128",
            Self::CoreClr8Vector256 => "coreclr8-vector256",
        }
    }
}

#[derive(Clone, Debug)]
pub struct RuntimeConfig {
    /// Optional execution-work budget (IL instructions and metered native arithmetic).
    /// Applied per outermost invocation; no default fuel limit.
    pub max_steps: Option<u64>,
    /// Host-selected limit on the number of active managed frames.
    pub max_frames: usize,
    pub gc_threshold: usize,
    pub gc_stress: bool,
    /// Explicit BigInteger floating-point conversion policy; independent of TFM metadata.
    pub big_integer_float_mode: BigIntegerFloatMode,
    /// Explicit checked integer LINQ Sum order; does not infer a runtime from TFM metadata.
    pub linq_integer_sum_mode: LinqIntegerSumMode,
    /// Select explicit host pumping or a dedicated background finalizer thread.
    pub finalizer_mode: FinalizerMode,
    /// Explicit strong-name admission policy; token matching is not verification.
    pub strong_name_policy: crate::metadata::strong_name::StrongNamePolicy,
    /// Maximum metered work for one strong-name RSA verification.
    pub strong_name_max_work: u64,
}
impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            max_steps: None,
            max_frames: 512,
            gc_threshold: 4096,
            gc_stress: false,
            big_integer_float_mode: BigIntegerFloatMode::LegacyTruncate,
            linq_integer_sum_mode: LinqIntegerSumMode::CoreClr8Vector256,
            finalizer_mode: FinalizerMode::HostPump,
            strong_name_policy: crate::metadata::strong_name::StrongNamePolicy::Skip,
            strong_name_max_work: crate::metadata::strong_name::DEFAULT_MAX_WORK,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MethodKey {
    pub type_name: String,
    pub name: String,
    pub parameter_types: Vec<String>,
    pub is_static: bool,
}
impl MethodKey {
    pub fn new(
        ty: impl Into<String>,
        name: impl Into<String>,
        parameters: &[&str],
        is_static: bool,
    ) -> Self {
        Self {
            type_name: ty.into(),
            name: name.into(),
            parameter_types: parameters.iter().map(|x| x.to_string()).collect(),
            is_static,
        }
    }
}
pub type HostCallback = Arc<dyn Fn(&mut Runtime, &[Value]) -> Result<Option<Value>> + Send + Sync>;
pub type ClosedMethodCallback = Arc<dyn Fn(&mut Runtime, &MethodHandle, &[Value]) -> Result<Option<Value>> + Send + Sync>;
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ExternalMethod {
    pub owner: TypeHandle,
    pub name: String,
    pub signature: MethodSig,
    pub assembly: usize,
    pub method_args: Vec<TypeHandle>,
    /// MethodDef token when this external call originates from a concrete
    /// method definition. MemberRef-only and synthetic runtime calls leave it
    /// unset. P/Invoke uses this identity to locate the ECMA-335 ImplMap row.
    pub method_token: Option<u32>,
}
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CallTarget {
    Managed(MethodHandle),
    /// Shared: call sites and dispatch caches clone targets per call.
    External(Arc<ExternalMethod>),
}
#[derive(Clone, Debug)]
pub(crate) enum Trap {
    Error(Error),
    Exception(ObjectRef),
}
impl From<Error> for Trap {
    fn from(e: Error) -> Self {
        Self::Error(e)
    }
}
pub(crate) type VmResult<T> = std::result::Result<T, Trap>;
pub(crate) type ResolveKey = (usize, u32, Vec<TypeHandle>, Vec<TypeHandle>);
/// Verified instruction offsets and decoded opcodes depend only on the
/// module and MethodDef. Closed generic calls share them, never their locals,
/// resolved types, dispatch caches, or initialization state.
#[derive(Clone)]
pub(crate) struct DecodedBody {
    body: Arc<MethodBody>,
    boundaries: Arc<HashSet<usize>>,
    fast: Arc<[interpreter::fast::FastOp]>,
    /// Metadata token of each instruction with an inline cache, in IL order.
    site_tokens: Arc<[u32]>,
}

/// Immutable execution state of one method instantiation. All its frames
/// share one reference instead of cloning every component per call.
#[derive(Debug)]
pub(crate) struct FrameCode {
    pub(crate) method: Arc<MethodHandle>,
    /// Identity of `method` for per-site token caches.
    pub(crate) serial: u64,
    pub(crate) body: Arc<MethodBody>,
    pub(crate) boundaries: Arc<HashSet<usize>>,
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    pub(crate) leaf: Option<Arc<leaf_jit::Kernel>>,
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    pub(crate) regions: Option<Arc<leaf_jit::Regions>>,
    pub(crate) fast: Arc<[interpreter::fast::FastOp]>,
    pub(crate) site_tokens: Arc<[u32]>,
    /// First entry of this instantiation in `RuntimeDomain::sites`.
    pub(crate) site_base: usize,
    pub(crate) returns: bool,
}

pub(crate) struct PreparedMethod {
    code: Arc<FrameCode>,
    serial: u64,
    definition: MethodDef,
    owner: TypeHandle,
    body: Arc<MethodBody>,
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    leaf: Option<Arc<leaf_jit::Kernel>>,
    fast: Arc<[interpreter::fast::FastOp]>,
    locals: Vec<Value>,
    /// Bodies short enough to run at the call site without a frame.
    trivial: Option<Trivial>,
    initializer: std::sync::OnceLock<Option<initializers::Plan>>,
}
/// Frameless method bodies: `ret`, a constant, `this.field` and
/// `this.field = arg1`. Each has no locals or handlers, so running it
/// inline is observable only as one frame fewer in exception traces.
#[derive(Clone, Debug)]
pub(crate) enum Trivial {
    Nop,
    Const(Value),
    Get(u32),
    Set(u32),
    /// `this.f1 = argA; this.f2 = constant; ...` (constructors of plain
    /// structs and classes), with any `nop`s: the stores in order and the
    /// instruction count.
    SetMany(Vec<(Source, u32)>, u64),
}
impl Trivial {
    fn detect(definition: &MethodDef, body: &MethodBody) -> Option<Self> {
        if !body.exception_clauses.is_empty() || !body.locals.is_empty() {
            return None;
        }
        let sig = &definition.signature;
        let void = sig.return_type.is_void();
        let c = body.code.as_slice();
        let token = |at: usize| c.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
        Some(match c {
            [0x2a] if void => Self::Nop,
            [0x14, 0x2a] if !void => Self::Const(Value::Null),
            [op @ 0x15..=0x1e, 0x2a] if !void => Self::Const(Value::I32(i32::from(*op) - 0x16)),
            [0x1f, n, 0x2a] if !void => Self::Const(Value::I32(i32::from(*n as i8))),
            [0x20, _, _, _, _, 0x2a] if !void => Self::Const(Value::I32(token(1)? as i32)),
            [0x22, _, _, _, _, 0x2a] if !void => Self::Const(Value::F32(f32::from_bits(token(1)?))),
            [0x02, 0x7b, _, _, _, _, 0x2a] if !void && sig.has_this && sig.params.is_empty() => Self::Get(token(2)?),
            [0x02, 0x03, 0x7d, _, _, _, _, 0x2a] if void && sig.has_this && sig.params.len() == 1 => Self::Set(token(3)?),
            _ if void && sig.has_this => {
                // Groups of `ldarg.0; <argument or constant>; stfld`, then
                // `ret`, with `nop`s anywhere.
                let mut stores = Vec::new();
                let mut instructions = 0u64;
                let mut at = 0;
                let skip = |at: &mut usize, n: &mut u64| {
                    while c.get(*at) == Some(&0x00) {
                        *at += 1;
                        *n += 1;
                    }
                };
                loop {
                    skip(&mut at, &mut instructions);
                    match c.get(at) {
                        Some(0x2a) => break,
                        Some(0x02) => {}
                        _ => return None,
                    }
                    at += 1;
                    skip(&mut at, &mut instructions);
                    let (source, len) = match *c.get(at)? {
                        op @ 0x03..=0x05 => (Source::Arg(u16::from(op - 0x02)), 1),
                        0x0e => (Source::Arg(u16::from(*c.get(at + 1)?)), 2),
                        0x14 => (Source::Const(Value::Null), 1),
                        op @ 0x15..=0x1e => (Source::Const(Value::I32(i32::from(op) - 0x16)), 1),
                        0x1f => (Source::Const(Value::I32(i32::from(*c.get(at + 1)? as i8))), 2),
                        0x20 => (Source::Const(Value::I32(token(at + 1)? as i32)), 5),
                        0x22 => (Source::Const(Value::F32(f32::from_bits(token(at + 1)?))), 5),
                        _ => return None,
                    };
                    if let Source::Arg(arg) = source
                        && (arg == 0 || usize::from(arg) > sig.params.len())
                    {
                        return None;
                    }
                    at += len;
                    skip(&mut at, &mut instructions);
                    if c.get(at) != Some(&0x7d) {
                        return None;
                    }
                    stores.push((source, token(at + 1)?));
                    at += 5;
                    instructions += 3;
                }
                if at + 1 != c.len() || stores.is_empty() {
                    return None;
                }
                Self::SetMany(stores, instructions + 1)
            }
            _ => return None,
        })
    }
}
/// The value a `Trivial::SetMany` store takes.
#[derive(Clone, Debug)]
pub(crate) enum Source {
    Arg(u16),
    Const(Value),
}
#[derive(Clone)]
pub(crate) enum SiteEntry {
    Method(CallTarget),
    Field(Arc<FieldHandle>),
    Type(TypeHandle),
}
/// Admitted method whose invocation does not push an IL frame: a host
/// binding, a scalar or closed-generic intrinsic, or a runtime external.
pub(crate) struct PreparedCall {
    definition: MethodDef,
    owner: TypeHandle,
    action: PreparedAction,
}
pub(crate) enum PreparedAction {
    Scalar(HostCallback),
    Closed(ClosedMethodCallback),
    Host(PreparedHost),
    External(ExternalMethod),
}
/// CIL stack floats can have either precision. The native ABI, unlike the
/// evaluation stack, has a fixed width for each by-value floating argument.
/// Cache just those slots, including the receiver offset, when linking a call.
#[derive(Clone)]
pub(crate) struct PreparedHost {
    callback: HostCallback,
    floats: Box<[FloatArgument]>,
}

#[derive(Clone, Copy)]
enum FloatArgument {
    Single(usize),
    Double(usize),
}

impl PreparedHost {
    fn new(callback: HostCallback, signature: &MethodSig) -> Self {
        let floats = signature.params.iter().enumerate().filter_map(|(index, mut ty)| {
            let slot = index + usize::from(signature.has_this);
            while let TypeSig::Modified { ty: inner, .. } = ty {
                ty = inner;
            }
            match ty {
                TypeSig::R4 => Some(FloatArgument::Single(slot)),
                TypeSig::R8 => Some(FloatArgument::Double(slot)),
                _ => None,
            }
        }).collect();
        Self { callback, floats }
    }

    fn invoke(&self, vm: &mut Runtime, args: &mut [Value]) -> Result<Option<Value>> {
        // Both dispatch paths already checked arity. Leave byrefs, boxed
        // values and invalid non-floating operands for the binding to handle.
        for &slot in self.floats.iter() {
            match slot {
                FloatArgument::Single(i) => {
                    if let Value::F64(n) = args[i] {
                        args[i] = Value::F32(n as f32);
                    }
                }
                FloatArgument::Double(i) => {
                    if let Value::F32(n) = args[i] {
                        args[i] = Value::F64(f64::from(n));
                    }
                }
            }
        }
        vm.call_host_binding(&self.callback, args)
    }
}

pub(crate) type ExternalKeyId = (usize, TypeHandle, String, MethodSig, Vec<TypeHandle>);
#[derive(Clone, Debug)]
pub(crate) enum TypeInit {
    Running(u64),
    Ready,
    Failed(Trap),
}
#[derive(Clone, Debug)]
pub(crate) enum CallContinuation {
    ReturnValue(bool),
    ConstructReference(ObjectRef),
    ConstructValue(usize),
}
#[derive(Debug)]
pub(crate) enum ManagedStart {
    Immediate(Option<Value>),
    Frame(u64),
}
#[derive(Clone, Debug)]
pub(crate) struct Frame {
    id: u64,
    code: Arc<FrameCode>,
    pc: usize,
    last_pc: usize,
    args: Vec<Value>,
    optional_types: Box<[TypeHandle]>,
    locals: Vec<Value>,
    stack: Vec<Value>,
    exception: Option<ObjectRef>,
    prefixes: Prefixes,
    continuation: Option<CallContinuation>,
    profile: Option<method_profile::FrameMark>,
}
impl std::ops::Deref for Frame {
    type Target = FrameCode;
    #[inline(always)]
    fn deref(&self) -> &FrameCode {
        &self.code
    }
}
#[derive(Clone, Debug)]
pub(crate) struct ExceptionPlan {
    object: ObjectRef,
    target: Option<(u64, usize)>,
}
#[derive(Clone, Debug, Default)]
pub(crate) struct Prefixes {
    constrained: Option<u32>,
    volatile: bool,
    readonly: bool,
    tail: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum CompoundTypeKind {
    Vector,
    Array(usize),
    ByRef,
    Pointer,
}

/// Shared managed state temporarily owned by one execution context.
///
/// `Runtime` dereferences to this state while it owns the managed execution
/// permit. The whole value moves between OS threads; its heap is never aliased.
pub struct RuntimeDomain {
    // Fixed at domain creation and shared by every managed thread.
    game_host: bool,
    game_callbacks: game_callbacks::Registry,
    game_links: Option<Vec<game_network::Link>>,
    pub config: RuntimeConfig,
    pub heap: Heap,
    #[cfg(all(any(target_arch = "aarch64", target_arch = "x86_64"), any(target_os = "macos", target_os = "windows", target_os = "linux", target_os = "android")))]
    leaf_jit: Option<leaf_jit::Cache>,
    pub(crate) method_profile: Option<Box<method_profile::MethodProfile>>,
    resources: resource_limits::ResourceState,
    pub(crate) assemblies: Vec<Arc<Assembly>>,
    scalar_il: scalar_il::Storage,
    assembly_identities: HashMap<AssemblyIdentity, usize>,
    assembly_redirects: HashMap<AssemblyIdentity, AssemblyIdentity>,
    managed_framework_assemblies: HashSet<AssemblyIdentity>,
    assembly_resource_registry: assembly_resources::AssemblyResourceRegistry,
    managed_loading: managed_loading::State,
    app_context_host: app_context::HostState,
    time_zone_state: time::zone::State,
    memory_view_layouts: HashMap<TypeHandle, Arc<memory_views::MemoryViewLayout>>,
    /// Fields reached through native addresses: offset, owner size, type.
    native_fields: HashMap<FieldHandle, (usize, usize, TypeHandle)>,
    cil_layouts: HashMap<TypeHandle, Arc<crate::heap::NativeValueLayout>>,
    native_memory: native_memory::NativeMemoryState,
    native_import_paths: HashMap<String, String>,
    symbols: symbols::SymbolState,
    span_covariant_elements: HashSet<(TypeHandle, TypeHandle)>,
    binding_frozen: bool,
    pub(crate) builtins: HashMap<String, u32>,
    builtin_names: builtin_names::BuiltinNames,
    /// `RuntimeTypeHandle.Value` of the types asked for.
    type_handle_addresses: HashMap<TypeHandle, isize>,
    next_builtin: u32,
    pub(crate) statics: HashMap<FieldHandle, Value>,
    pub(crate) type_init: HashMap<TypeHandle, TypeInit>,
    next_frame: u64,
    native_components: Vec<&'static native_components::NativeComponent>,
    /// Host implementations of DLL exports by (lower-case library stem, symbol).
    host_exports: HashMap<(String, String), HostCallback>,
    pub(crate) bindings: HashMap<MethodKey, HostCallback>,
    closed_method_bindings: HashMap<(usize, u32), ClosedMethodCallback>,
    external_method_fallback: Option<ClosedMethodCallback>,
    pub(crate) interned: HashMap<Vec<u16>, ObjectRef>,
    reflection_types: HashMap<TypeHandle, ObjectRef>,
    generic_constraints: generic_constraints::GenericConstraintState,
    regex_cache: regex::EngineCache,
    pub(crate) output: String,
    pub(crate) bodies: HashMap<(usize, u32), DecodedBody>,
    /// Successful token resolutions in one generic context. Loaded images are
    /// immutable and binding policy is frozen before execution, so a resolved
    /// token keeps its identity for the domain lifetime.
    pub(crate) resolved_methods: HashMap<ResolveKey, CallTarget>,
    /// Keyed by a hash of the method identity; buckets compare identities.
    pub(crate) external_keys: HashMap<u64, Vec<(ExternalKeyId, Arc<MethodKey>)>>,
    /// Admission results for IL methods without a host binding. Any binding
    /// change clears the cache because a binding takes priority over IL.
    prepared: HashMap<MethodHandle, Arc<PreparedMethod>>,
    /// Admitted non-IL invocations; cleared together with `prepared`.
    pub(crate) prepared_calls: HashMap<MethodHandle, Arc<PreparedCall>>,
    /// Successful virtual dispatch by declared target and exact receiver
    /// type. Both inputs fully determine the slot once binding is frozen.
    pub(crate) virtual_targets: HashMap<(CallTarget, TypeHandle), CallTarget>,
    /// Value/reference classification of non-parameter types.
    pub(crate) value_type_kinds: HashMap<TypeHandle, bool>,
    pub(crate) enum_storage: HashMap<TypeHandle, Option<TypeHandle>>,
    pub(crate) virtual_sites: HashMap<(u64, u32), (TypeHandle, CallTarget)>,
    /// `type_assignable` results once binding is frozen.
    pub(crate) assignable_cache: HashMap<(TypeHandle, TypeHandle), bool>,
    /// Reference-free default values by exact type.
    pub(crate) default_values: HashMap<TypeHandle, Value>,
    // Private to Dictionary<int,int> backing storage, never used for guest arrays.
    numeric_entries: [Option<std::sync::Arc<crate::value::PackedLayout>>; 2],
    // Weak storage images. Only the actual dictionaries trace their arrays.
    empty_dictionary_templates: HashMap<TypeHandle, crate::value::FieldMap>,
    /// Validated field layouts of small ordinary classes without a finalizer.
    /// All field values are reference-free defaults. Cleared on context retirement.
    pub(crate) direct_zero_templates: HashMap<TypeHandle, crate::value::FieldMap>,
    /// Intrinsic types classified as delegates through the installed corlib.
    pub(crate) builtin_delegates: HashMap<u32, bool>,
    /// Declared types of Reflection.Emit FieldBuilder fields.
    pub(crate) emit_field_types: HashMap<FieldHandle, TypeHandle>,
    pub(crate) corlib_reflection: corlib_reflection::CorlibReflection,
    /// Serial numbers of executed method instantiations. A serial names one
    /// exact generic context, so (serial, token) identifies a resolution.
    /// Serial and first inline-cache slot of each prepared instantiation.
    method_serials: HashMap<MethodHandle, (u64, usize)>,
    pub(crate) sites: Vec<interpreter::fast::Site>,
    /// Cleared value vectors of finished frames, reused for arguments,
    /// locals and evaluation stacks.
    pub(crate) value_pool: Vec<Vec<Value>>,
    pub(crate) site_cache: HashMap<(u64, u32), SiteEntry>,
    pub(crate) corlib_il: Option<usize>,
    original_compact_corlib: Option<AssemblyIdentity>,
    pub(crate) corlib_il_types: HashSet<String>,
    pub(crate) host_fs: Option<std::sync::Arc<dyn io::host_fs::HostFileSystem>>,
    named_bindings: HashMap<host_api::NamedKey, HostCallback>,
    pub(crate) resolved_types: HashMap<ResolveKey, TypeHandle>,
    pub(crate) resolved_fields: HashMap<ResolveKey, FieldHandle>,
    pub(crate) array_types: HashMap<TypeHandle, (TypeHandle, usize)>,
    compound_types: HashMap<(TypeHandle, CompoundTypeKind), TypeHandle>,
    compound_elements: HashMap<TypeHandle, (TypeHandle, CompoundTypeKind)>,
    task_scheduler: tasks::TaskScheduler,
    io_state: io::IoState,
    compression_state: compression::CompressionState,
    finalization: finalization::FinalizationState,
    pub(crate) thread_statics: HashMap<u64, HashMap<FieldHandle, Value>>,
    pub(crate) thread_static_defaults: HashMap<FieldHandle, Value>,
    pub(crate) type_init_waits: HashMap<u64, (TypeHandle, u64)>,
    threading: threading::ThreadingState,
    synchronization: synchronization::SynchronizationState,
    wait_handles: wait_handles::WaitHandleState,
    thread_local: thread_local::ThreadLocalState,
    host_contexts: HashMap<u64, (Value, Value)>,
}

/// A managed execution context holding exclusive access to its shared domain.
/// Use `into_shared` for an embedding handle that permits background progress
/// between scoped host calls.
///
/// A context is bound to its current native thread. Share a [`SharedRuntime`]
/// and acquire a context on each host thread instead of moving an active context.
///
/// ```compile_fail
/// let shared = unity_clr::Runtime::new().into_shared();
/// let context = shared.lock().unwrap();
/// std::thread::spawn(move || drop(context));
/// ```
pub struct Runtime {
    thread_affinity: std::marker::PhantomData<std::rc::Rc<()>>,
    domain: Option<RuntimeDomain>,
    thread_gate: Arc<threading::DomainGate>,
    pub(crate) thread_id: u64,
    thread_owner: bool,
    thread_worker: bool,
    thread_pool_worker: bool,
    thread_quantum: u16,
    pub(crate) task_inline_depth: usize,
    pub(crate) execution_context: Value,
    pub(crate) synchronization_context: Value,
    pub(crate) frames: Vec<Frame>,
    pub(crate) steps: u64,
    /// Steps of earlier top-level budgets (finalizer drains restart `steps`).
    retired_steps: u64,
    pub(crate) transient_roots: Vec<Value>,
    pub(crate) pending_exception: Option<ExceptionPlan>,
    pub(crate) filter_boundaries: Vec<(usize, usize)>,
    pub(crate) interpreted_handlers: Vec<reflection_completion::InterpretedHandlerScope>,
}
impl std::ops::Deref for Runtime {
    type Target = RuntimeDomain;
    fn deref(&self) -> &Self::Target {
        self.domain.as_ref().expect("managed domain is parked")
    }
}
impl std::ops::DerefMut for Runtime {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.domain.as_mut().expect("managed domain is parked")
    }
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}
// ECMA-335 I.12.1.3: the evaluation stack carries F. A generic collection
// intrinsic bypasses the managed argument store, so round to the declared
// storage type here. IDictionary object casts must still check boxed identity.
fn typed_collection_argument(value: &Value, ty: &TypeHandle) -> Value {
    match value {
        Value::F64(n) if *ty == TypeHandle::builtin(12) => Value::F32(*n as f32),
        Value::F32(n) if *ty == TypeHandle::builtin(13) => Value::F64(f64::from(*n)),
        _ => value.clone(),
    }
}

impl Runtime {
    pub fn new() -> Self {
        Self::with_config(RuntimeConfig::default())
    }
    pub fn with_config(config: RuntimeConfig) -> Self {
        Self::create_domain(config, false)
    }
    /// Run game IL with host-registered bindings and a small, in-memory CLR
    /// intrinsic surface. Other external methods, including P/Invoke, are denied.
    pub fn with_game_config(config: RuntimeConfig) -> Self {
        Self::create_domain(config, true)
    }
    fn create_domain(config: RuntimeConfig, game_host: bool) -> Self {
        let mut r = Self {
            thread_affinity: std::marker::PhantomData,
            domain: Some(RuntimeDomain {
                game_host,
                game_callbacks: Default::default(),
                game_links: None,
                config,
                heap: Heap::new(),
                #[cfg(all(any(target_arch = "aarch64", target_arch = "x86_64"), any(target_os = "macos", target_os = "windows", target_os = "linux", target_os = "android")))]
                leaf_jit: leaf_jit::Cache::from_env(game_host),
                method_profile: method_profile::MethodProfile::from_env(),
                resources: resource_limits::ResourceState::default(),
                assemblies: Vec::new(),
                scalar_il: scalar_il::Storage::default(),
                assembly_identities: HashMap::default(),
                assembly_redirects: HashMap::default(),
                managed_framework_assemblies: HashSet::default(),
                assembly_resource_registry: assembly_resources::AssemblyResourceRegistry::default(),
                managed_loading: managed_loading::State::default(),
                app_context_host: app_context::HostState::default(),
                time_zone_state: time::zone::State::default(),
                memory_view_layouts: HashMap::default(),
                native_fields: HashMap::default(),
                cil_layouts: HashMap::default(),
                native_memory: native_memory::NativeMemoryState::default(),
                native_import_paths: HashMap::default(),
                symbols: symbols::SymbolState::default(),
                span_covariant_elements: HashSet::default(),
                binding_frozen: false,
                builtins: HashMap::default(),
                builtin_names: Default::default(),
                type_handle_addresses: HashMap::default(),
                next_builtin: 0x100,
                statics: HashMap::default(),
                type_init: HashMap::default(),
                next_frame: 1,
                host_exports: HashMap::default(),
                native_components: if game_host {
                    vec![&native_components::ONI_PARTICLE_PHASES, &native_components::ONI_SYSTEM]
                } else {
                    Vec::new()
                },
                bindings: HashMap::default(),
                closed_method_bindings: HashMap::default(),
                external_method_fallback: None,
                interned: HashMap::default(),
                reflection_types: HashMap::default(),
                generic_constraints: generic_constraints::GenericConstraintState::default(),
                regex_cache: regex::EngineCache::default(),
                output: String::new(),
                bodies: HashMap::default(),
                resolved_methods: HashMap::default(),
                external_keys: HashMap::default(),
                prepared: HashMap::default(),
                prepared_calls: HashMap::default(),
                virtual_targets: HashMap::default(),
                value_type_kinds: HashMap::default(),
                enum_storage: HashMap::default(),
                virtual_sites: HashMap::default(),
                assignable_cache: HashMap::default(),
                default_values: HashMap::default(),
                numeric_entries: [None, None],
                empty_dictionary_templates: HashMap::default(),
                direct_zero_templates: HashMap::default(),
                builtin_delegates: HashMap::default(),
                emit_field_types: HashMap::default(),
                corlib_reflection: Default::default(),
                method_serials: HashMap::default(),
                sites: Vec::new(),
                value_pool: Vec::new(),
                site_cache: HashMap::default(),
                corlib_il: None,
                original_compact_corlib: None,
                corlib_il_types: HashSet::default(),
                host_fs: None,
                named_bindings: HashMap::default(),
                resolved_types: HashMap::default(),
                resolved_fields: HashMap::default(),
                array_types: HashMap::default(),
                compound_types: HashMap::default(),
                compound_elements: HashMap::default(),
                task_scheduler: tasks::TaskScheduler::default(),
                io_state: io::IoState::default(),
                compression_state: compression::CompressionState::default(),
                finalization: finalization::FinalizationState::default(),
                thread_statics: HashMap::default(),
                thread_static_defaults: HashMap::default(),
                type_init_waits: HashMap::default(),
                threading: threading::ThreadingState::default(),
                synchronization: synchronization::SynchronizationState::default(),
                wait_handles: wait_handles::WaitHandleState::default(),
                thread_local: thread_local::ThreadLocalState::default(),
                host_contexts: HashMap::default(),
            }),
            thread_gate: Arc::new(threading::DomainGate::new()),
            thread_id: 1,
            thread_owner: true,
            thread_worker: false,
            thread_pool_worker: false,
            thread_quantum: 0,
            task_inline_depth: 0,
            execution_context: Value::Null,
            synchronization_context: Value::Null,
            frames: Vec::new(),
            steps: 0,
            retired_steps: 0,
            transient_roots: Vec::new(),
            pending_exception: None,
            filter_boundaries: Vec::new(),
            interpreted_handlers: Vec::new(),
        };
        for (name, token) in [
            ("System.Void", 1),
            ("System.Boolean", 2),
            ("System.Char", 3),
            ("System.SByte", 4),
            ("System.Byte", 5),
            ("System.Int16", 6),
            ("System.UInt16", 7),
            ("System.Int32", 8),
            ("System.UInt32", 9),
            ("System.Int64", 10),
            ("System.UInt64", 11),
            ("System.Single", 12),
            ("System.Double", 13),
            ("System.String", 14),
            ("System.IntPtr", 24),
            ("System.UIntPtr", 25),
            ("System.Object", 28),
        ] {
            r.builtins.insert(name.into(), token);
            r.builtin_names.insert(token, name.into());
        }
        r
    }
    pub fn load_assembly(&mut self, bytes: &[u8]) -> Result<usize> {
        let id = self.admit_assembly(bytes)?;
        self.notify_host_assembly_loaded(id)?;
        Ok(id)
    }
    /// Loads a host-constructed metadata-only [`Assembly`] (for example,
    /// reflected from an IL2CPP runtime) into this domain.
    pub fn load_metadata_assembly(&mut self, assembly: Assembly) -> Result<usize> {
        let identity = assembly.identity()?;
        if let Some(&id) = self.assembly_identities.get(&identity) {
            return Err(Error::TypeLoad(format!(
                "assembly '{identity}' already loaded at index {id}; duplicate full identities are not silently merged"
            )));
        }
        let id = self.assemblies.len();
        self.assemblies
            .try_reserve(1)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        self.assembly_identities
            .try_reserve(1)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        self.reserve_metadata_admission()?;
        self.assembly_identities.insert(identity, id);
        self.assemblies.push(Arc::new(assembly));
        self.commit_metadata_admission(0);
        self.notify_host_assembly_loaded(id)?;
        Ok(id)
    }
    /// Installs (or clears) a host fallback for bodyless methods that have no
    /// registered internal-call binding, allowing an external guest runtime
    /// (such as IL2CPP) to execute managed methods invoked by the host.
    pub fn set_external_method_fallback(&mut self, callback: Option<ClosedMethodCallback>) {
        self.external_method_fallback = callback;
        self.reset_prepared();
    }
    fn admit_assembly(&mut self, bytes: &[u8]) -> Result<usize> {
        self.check_metadata_admission(bytes.len())?;
        let mut a = Assembly::parse_for_execution(bytes)?;
        a.enforce_strong_name_policy(
            self.config.strong_name_policy,
            self.config.strong_name_max_work,
        )?;
        let identity = a.identity()?;
        if let Some(&id) = self.assembly_identities.get(&identity) {
            return Err(Error::TypeLoad(format!("assembly '{identity}' already loaded at index {id}; duplicate full identities are not silently merged")));
        }
        let id = self.assemblies.len();
        self.assemblies
            .try_reserve(1)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        self.assembly_identities
            .try_reserve(1)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        self.reserve_metadata_admission()?;
        self.assembly_identities.insert(identity, id);
        #[cfg(all(any(target_arch = "aarch64", target_arch = "x86_64"), any(target_os = "macos", target_os = "windows", target_os = "linux", target_os = "android")))]
        if let Some(cache) = &mut self.leaf_jit { cache.assembly(id, bytes, &a); }
        self.assemblies.push(Arc::new(a));
        self.commit_metadata_admission(bytes.len());
        Ok(id)
    }
    pub fn load_file(&mut self, path: impl AsRef<std::path::Path>) -> Result<usize> {
        use std::io::Read;
        self.check_metadata_admission(0)?;
        let origin = std::fs::canonicalize(path)?;
        let file = std::fs::File::open(&origin)?;
        let declared = usize::try_from(file.metadata()?.len())
            .map_err(|_| Error::ResourceLimit("metadata file exceeds host address space".into()))?;
        self.check_metadata_admission(declared)?;
        let limit = self.metadata_read_limit();
        let mut reader =
            file.take(limit.map_or(u64::MAX, |limit| (limit as u64).saturating_add(1)));
        let mut bytes = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let count = reader.read(&mut chunk)?;
            if count == 0 {
                break;
            }
            let length = bytes
                .len()
                .checked_add(count)
                .ok_or_else(|| Error::ResourceLimit("metadata input size overflow".into()))?;
            self.check_metadata_admission(length)?;
            bytes
                .try_reserve(count)
                .map_err(|error| Error::ResourceLimit(error.to_string()))?;
            bytes.extend_from_slice(&chunk[..count]);
        }
        self.load_assembly_at_origin(&bytes, origin)
    }
    pub fn assembly(&self, id: usize) -> Result<&Assembly> {
        if id == scalar_il::ASSEMBLY {
            return self.scalar_il.image.as_deref().ok_or_else(|| Error::TypeLoad("no scalar IL methods defined".into()));
        }
        if self.managed_loading.retired.contains(&id) {
            return Err(Error::TypeLoad(format!("assembly index {id} has been unloaded")));
        }
        self.assemblies
            .get(id)
            .map(|a| a.as_ref())
            .ok_or_else(|| Error::TypeLoad(format!("invalid assembly index {id}")))
    }
    /// A shared handle to an assembly image (no copy of its metadata).
    pub(crate) fn assembly_arc(&self, id: usize) -> Result<Arc<Assembly>> {
        if id == scalar_il::ASSEMBLY {
            return self.scalar_il.image.clone().ok_or_else(|| Error::TypeLoad("no scalar IL methods defined".into()));
        }
        if self.managed_loading.retired.contains(&id) {
            return Err(Error::TypeLoad(format!("assembly index {id} has been unloaded")));
        }
        self.assemblies.get(id).cloned().ok_or_else(|| Error::TypeLoad(format!("invalid assembly index {id}")))
    }
    pub fn assemblies(&self) -> impl Iterator<Item = (usize, &Assembly)> {
        self.assemblies
            .iter()
            .enumerate()
            .filter(|(i, _)| !self.managed_loading.retired.contains(i))
            .map(|(i, a)| (i, a.as_ref()))
    }
    pub fn bind(
        &mut self,
        key: MethodKey,
        callback: impl Fn(&mut Runtime, &[Value]) -> Result<Option<Value>> + Send + Sync + 'static,
    ) {
        self.bindings.insert(key, Arc::new(callback));
        self.reset_prepared();
    }
    /// Bind the closed instantiations of a specific loaded generic MethodDef.
    /// Normal assembly admission and managed generic constraints still apply.
    pub fn bind_generic_definition(
        &mut self,
        method: &MethodHandle,
        callback: impl Fn(&mut Runtime, &MethodHandle, &[Value]) -> Result<Option<Value>> + Send + Sync + 'static,
    ) -> Result<()> {
        let definition = self.assembly(method.assembly)?.method(method.token)?;
        if definition.signature.generic_arity == 0 || !method.type_args.is_empty() || !method.method_args.is_empty() {
            return Err(Error::InvalidProgram("a generic method definition is required".into()));
        }
        self.closed_method_bindings.insert((method.assembly, method.token), Arc::new(callback));
        self.reset_prepared();
        Ok(())
    }
    fn has_plain_overload(&self, assembly: usize, generic: &crate::metadata::MethodDef) -> Result<bool> {
        let asm = self.assembly(assembly)?;
        Ok(asm.type_def(generic.owner)?.methods.iter().filter_map(|t| asm.method(*t).ok()).any(|m| {
            m.name == generic.name
                && m.signature.generic_arity == 0
                && m.signature.has_this == generic.signature.has_this
                && m.signature.params == generic.signature.params
        }))
    }
    /// Host bindings changed: forget prepared bodies and the inline caches
    /// that hold them. Slots keep their positions; live frames refer to them.
    pub(crate) fn reset_prepared(&mut self) {
        self.prepared.clear();
        self.prepared_calls.clear();
        self.sites.fill_with(Default::default);
    }
    pub fn output(&self) -> &str {
        &self.output
    }
    pub fn take_output(&mut self) -> String {
        std::mem::take(&mut self.output)
    }
    pub fn root(&self, object: ObjectRef) -> Result<RootedObject> {
        self.heap.root(object)
    }
    pub(crate) fn charge_bulk_steps(&mut self, count: u64) -> Result<()> {
        self.steps = self.steps.checked_add(count)
            .ok_or_else(|| Error::ResourceLimit("intrinsic work overflow".into()))?;
        if self.config.max_steps.is_some_and(|limit| self.steps > limit) {
            return Err(Error::ResourceLimit("intrinsic execution budget".into()));
        }
        Ok(())
    }
    /// Executed IL instructions plus charged work from metered numeric intrinsics.
    pub fn steps_executed(&self) -> u64 {
        self.steps
    }
    /// Start a new top-level instruction budget.
    pub(crate) fn reset_step_budget(&mut self) {
        self.retired_steps = self.retired_steps.saturating_add(self.steps);
        self.steps = 0;
    }
    /// Monotonic count of steps on this execution context, across budgets.
    pub fn total_steps(&self) -> u64 {
        self.retired_steps.saturating_add(self.steps)
    }
    pub fn string(&mut self, s: &str) -> Result<ObjectRef> {
        let count = s.encode_utf16().count();
        self.heap.check_string_allocation(count)?;
        let mut text = Vec::new();
        text.try_reserve_exact(count)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        text.extend(s.encode_utf16());
        self.string_utf16(text)
    }
    pub fn string_utf16(&mut self, s: Vec<u16>) -> Result<ObjectRef> {
        self.heap.allocate(ObjectData::String(s))
    }
    pub fn string_value(&self, value: &Value) -> Result<Vec<u16>> {
        match value {
            Value::Object(o) => match self.heap.get(*o)? {
                ObjectData::String(s) => Ok(s.clone()),
                _ => Err(Error::InvalidProgram("expected System.String".into())),
            },
            Value::Null => Err(managed("System.NullReferenceException", "null string")),
            _ => Err(Error::InvalidProgram("expected string reference".into())),
        }
    }
    pub fn get_string(&self, o: ObjectRef) -> Result<String> {
        match self.heap.get(o)? {
            ObjectData::String(s) => Ok(String::from_utf16_lossy(s)),
            _ => Err(Error::InvalidProgram("not a string".into())),
        }
    }
    fn gc_roots(&mut self) -> Result<(Vec<Value>, crate::heap::MetadataRoots)> {
        self.retire_exited_host_threads()?;
        let mut roots = self.thread_roots();
        self.thread_gate.add_parked_roots(&mut roots);
        self.synchronization.roots(&mut roots);
        self.wait_handles.roots(&mut roots);
        self.thread_local.roots(&mut roots);
        for (execution, synchronization) in self.host_contexts.values() {
            roots.push(execution.clone());
            roots.push(synchronization.clone());
        }
        roots.extend(self.interned.values().copied().map(Value::Object));
        let metadata = self.metadata_gc_roots(&mut roots)?;
        Ok((roots, metadata))
    }
    /// A full collection: every unreachable object is reclaimed, weak
    /// references cleared and finalizers queued.
    pub fn collect_garbage(&mut self) -> Result<GcStats> {
        let (mut roots, metadata) = self.gc_roots()?;
        let result = self.collect_with_finalization(&mut roots, &metadata)?;
        self.reclaim_loader_allocations(&metadata);
        self.post_collection()?;
        Ok(result)
    }
    /// A young-generation collection (see `Heap::collect_minor`): objects
    /// with finalizers or weak observers survive until a full collection.
    pub fn collect_garbage_minor(&mut self) -> Result<GcStats> {
        let (roots, metadata) = self.gc_roots()?;
        let retained = self.finalization_retained();
        let result = self.heap.collect_minor(&roots, &retained, &metadata)?;
        self.post_collection()?;
        Ok(result)
    }
    fn post_collection(&mut self) -> Result<()> {
        self.task_release_unreachable_timers()?;
        let domain = self.domain.as_mut().expect("active managed domain");
        domain.threading.prune(&domain.heap);
        domain.wait_handles.release_unreachable(&domain.heap);
        domain.thread_local.release_unreachable(&domain.heap);
        domain.time_zone_state.prune(&domain.heap);
        self.prune_resource_admission();
        Ok(())
    }
    pub fn invoke(&mut self, method: MethodHandle, args: &[Value]) -> Result<Option<Value>> {
        self.invoke_with_error_boundary(method, args, Self::public_error)
    }
    /// Re-enter managed code from a translated call whose caller may catch the
    /// actual exception. The returned error owns a GC root until it is handled.
    pub fn invoke_preserving_exception(&mut self, method: MethodHandle, args: &[Value]) -> Result<Option<Value>> {
        self.invoke_with_error_boundary(method, args, Self::transport_error)
    }
    fn invoke_with_error_boundary(
        &mut self, method: MethodHandle, args: &[Value], boundary: fn(&Self, Trap) -> Error,
    ) -> Result<Option<Value>> {
        self.thread_status_check()?;
        let top = self.frames.is_empty();
        if top {
            self.reset_step_budget();
        }
        // Reentrant serializer callbacks repeatedly pass the receiver and one
        // field. Use the same bounded storage pool as managed call sites.
        let mut arguments = if args.is_empty() { Vec::new() } else { self.pooled_values() };
        arguments.extend_from_slice(args);
        let result = self.invoke_managed(method, arguments);
        let result = result.map_err(|e| boundary(self, e));
        if top {
            self.pending_exception = None;
        }
        result
    }
    pub fn invoke_static(
        &mut self,
        assembly: usize,
        type_name: &str,
        name: &str,
        args: &[Value],
    ) -> Result<Option<Value>> {
        let method = self.find_method(assembly, type_name, name, args.len())?;
        self.invoke(method, args)
    }
    pub fn invoke_entry_point(&mut self, assembly: usize, args: &[String]) -> Result<i32> {
        let token = self.assembly(assembly)?.entry_point;
        if token == 0 {
            return Err(Error::MissingMethod(
                "assembly has no managed entry point".into(),
            ));
        }
        let m = MethodHandle::new(assembly, token);
        let n = self
            .assembly(assembly)?
            .method(token)?
            .signature
            .params
            .len();
        let values = if n == 0 {
            Vec::new()
        } else if n == 1 {
            let values = args
                .iter()
                .map(|s| self.string(s).map(Value::Object))
                .collect::<Result<Vec<_>>>()?;
            let o = self.heap.allocate(ObjectData::Array {
                element_type: TypeHandle::builtin(14),
                lengths: vec![values.len()],
                lower_bounds: vec![0],
                elements: values.into(),
            })?;
            vec![Value::Object(o)]
        } else {
            return Err(Error::InvalidProgram(
                "unsupported entry point signature".into(),
            ));
        };
        self.select_entry_for_invocation(assembly)?;
        Ok(match self.invoke(m, &values)? {
            None => 0,
            Some(Value::I32(n)) => n,
            _ => {
                return Err(Error::InvalidProgram(
                    "entry point return type must be void/int32".into(),
                ))
            }
        })
    }
    pub(crate) fn public_error(&self, e: Trap) -> Error {
        match e {
            Trap::Error(Error::ManagedObject(exception)) => {
                // Flatten only at a host boundary. While the live object is
                // inspected the owned error continues to hold its RAII root.
                self.public_error(Trap::Exception(exception.object()))
            }
            Trap::Error(e) => e,
            Trap::Exception(o) => match self.exception_details(o) {
                Ok((ty, message, _, stack_trace)) => Error::Managed {
                    type_name: self
                        .type_name(&ty)
                        .unwrap_or_else(|_| "System.Exception".into()),
                    message,
                    stack_trace,
                },
                Err(e) => e,
            },
        }
    }
    pub(crate) fn transport_error(&self, e: Trap) -> Error {
        match e {
            Trap::Error(error) => error,
            Trap::Exception(object) => {
                let captured = (|| {
                    let root = self.heap.root(object)?;
                    let (ty, message, _, stack_trace) = self.exception_details(object)?;
                    let type_name = self.type_name(&ty)?;
                    Ok(Error::rooted_managed(root, type_name, message, stack_trace))
                })();
                match captured { Ok(error) | Err(error) => error }
            }
        }
    }
    /// The innermost managed frames as `Type::Method +IL_xxxx` lines.
    pub(crate) fn frame_summary(&self, max: usize) -> String {
        let mut out = String::new();
        for f in self.frames.iter().rev().take(max) {
            let Ok(a) = self.assembly(f.method.assembly) else { continue };
            let Ok(m) = a.method(f.method.token) else { continue };
            let owner = a.type_name(0x0200_0000 | (m.owner & 0x00ff_ffff)).unwrap_or_default();
            out.push_str(&format!("\n  at {owner}::{} +IL_{:04x}", m.name, f.last_pc));
        }
        out
    }
    pub(crate) fn record_exception_trace(&mut self, object: ObjectRef, reset: bool) -> Result<()> {
        if !reset && !self.exception_details(object)?.3.is_empty() {
            return Ok(());
        }
        let trace = self.capture_exception_frames(object, reset)?;
        // Reactive subscribers can consume failures without sending them
        // to a host log. Opt-in, bounded, type and stack only: never dump
        // exception messages, file contents, arguments or object fields.
        static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *TRACE.get_or_init(|| std::env::var_os("CRYSIRROR_CLR_TRACE_THROWS").is_some()) {
            static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            if COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 512
                && let Ok((ty, ..)) = self.exception_details(object)
            {
                eprintln!("CLR throw {} {:?}", self.type_name(&ty).unwrap_or_default(),
                    &trace[..trace.len().min(12)]);
            }
        }
        self.replace_exception_trace(object, Vec::new())?;
        for line in trace {
            self.append_exception_trace(object, line)?;
        }
        Ok(())
    }
    pub(crate) fn normalize_trap(&mut self, e: Trap) -> Trap {
        match e {
            Trap::Error(Error::ManagedObject(exception)) => {
                let object = exception.object();
                // ObjectRef includes the heap identity. Reject foreign or
                // retired objects before exposing them to managed unwinding.
                match self.exception_details(object) {
                    Ok(_) => Trap::Exception(object),
                    Err(error) => Trap::Error(error),
                }
            }
            Trap::Error(Error::Managed {
                type_name,
                message,
                stack_trace,
            }) => {
                let ty = self.builtin_type(&type_name);
                match self.heap.allocate(ObjectData::Exception {
                    ty,
                    message,
                    inner: None,
                    stack_trace,
                }) {
                    Ok(o) => Trap::Exception(o),
                    Err(e) => Trap::Error(e),
                }
            }
            x => x,
        }
    }
    pub(crate) fn call_host_binding(
        &mut self,
        callback: &HostCallback,
        args: &[Value],
    ) -> Result<Option<Value>> {
        self.protected_host_call(|vm| callback(vm, args))
    }
    fn protected_host_call(
        &mut self,
        call: impl FnOnce(&mut Runtime) -> Result<Option<Value>>,
    ) -> Result<Option<Value>> {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| call(self))) {
            Ok(result) => result,
            Err(_) => {
                let message = "host callback panicked; managed domain is closed".to_string();
                self.poison_domain(message.clone());
                Err(Error::Host(message))
            }
        }
    }
    pub(crate) fn invoke_managed(
        &mut self,
        method: MethodHandle,
        args: Vec<Value>,
    ) -> VmResult<Option<Value>> {
        match self.begin_managed(method, args)? {
            ManagedStart::Immediate(value) => Ok(value),
            ManagedStart::Frame(id) => self.execute_frame(id),
        }
    }
    /// Run managed cleanup after an intrinsic operation with CLI two-pass EH.
    /// Callers include any returned managed values and captured cleanup objects
    /// in `roots`: generic Rust results are not implicitly traced by the heap.
    pub(crate) fn complete_with_cleanup<T>(
        &mut self,
        outcome: VmResult<T>,
        roots: &[Value],
        cleanup: impl FnOnce(&mut Runtime) -> VmResult<()>,
    ) -> VmResult<T> {
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(roots);
        let outcome = outcome.map_err(|error| self.prepare_unwind(error));
        let original_plan = self.pending_exception.take();
        let original_root = original_plan
            .as_ref()
            .map(|plan| self.heap.root(plan.object))
            .transpose();
        let original_root = match original_root {
            Ok(root) => root,
            Err(error) => {
                self.pending_exception = original_plan;
                self.transient_roots.truncate(mark);
                return Err(error.into());
            }
        };
        let cleaned = cleanup(self);
        self.transient_roots.truncate(mark);
        match cleaned {
            Ok(()) => {
                self.pending_exception = original_plan;
                drop(original_root);
                outcome
            }
            Err(replacement) => {
                // A cleanup failure replaces the original exception and its plan.
                drop(original_root);
                Err(replacement)
            }
        }
    }

    /// Model a catch boundary implemented by a Rust intrinsic rather than an
    /// IL frame. First-pass searches must not run the caller's filters before
    /// the intrinsic has wrapped/captured the inner exception. Preserve an
    /// existing unwind plan across reentrant managed execution and collection.
    pub(crate) fn with_exception_boundary<T>(
        &mut self,
        action: impl FnOnce(&mut Runtime) -> VmResult<T>,
    ) -> VmResult<T> {
        let saved_plan = self.pending_exception.clone();
        let _saved_root = saved_plan
            .as_ref()
            .map(|plan| self.heap.root(plan.object))
            .transpose()?;
        let boundary_count = self.filter_boundaries.len();
        self.pending_exception = None;
        self.filter_boundaries
            .push((self.frames.len(), self.interpreted_handlers.len()));
        let result = action(self);
        self.filter_boundaries.truncate(boundary_count);
        self.pending_exception = saved_plan;
        result
    }
    /// Prepare a managed frame without recursively executing its IL. The driver
    /// uses Runtime.frames as its call stack, independently of the native stack.
    /// Run a frameless body. `None` leaves the call to an ordinary frame
    /// (intrinsic field owners keep their checked slow path).
    fn run_trivial(
        &mut self,
        trivial: &Trivial,
        serial: u64,
        method: &MethodHandle,
        args: &mut [Value],
    ) -> VmResult<Option<Option<Value>>> {
        let count = |n: u64, vm: &mut Self| -> VmResult<()> {
            vm.steps = vm.steps.saturating_add(n);
            if vm.config.max_steps.is_some_and(|limit| vm.steps > limit) {
                return Err(Error::ResourceLimit("instruction budget exhausted".into()).into());
            }
            Ok(())
        };
        Ok(Some(match trivial {
            Trivial::Nop => {
                count(1, self)?;
                None
            }
            Trivial::Const(v) => {
                count(2, self)?;
                Some(v.clone())
            }
            Trivial::Get(token) => {
                let field = self.site_field(serial, method, *token)?;
                if field.owner.is_builtin() {
                    return Ok(None);
                }
                count(3, self)?;
                Some(self.read_instance_field_value(&args[0], &field)?)
            }
            Trivial::Set(token) => {
                let field = self.site_field(serial, method, *token)?;
                if field.owner.is_builtin() {
                    return Ok(None);
                }
                count(4, self)?;
                let address = self.field_address_value(&args[0], field)?;
                // No fallback or subsequent read after resolving the field.
                // Transfer the owned value, including nested struct fields.
                self.write_byref(&address, std::mem::replace(&mut args[1], Value::Null))?;
                None
            }
            Trivial::SetMany(stores, instructions) => {
                let mut fields = Vec::with_capacity(stores.len());
                for &(_, token) in stores {
                    let field = self.site_field(serial, method, token)?;
                    if field.owner.is_builtin() {
                        return Ok(None);
                    }
                    fields.push(field);
                }
                count(*instructions, self)?;
                for ((source, _), field) in stores.iter().zip(fields) {
                    let value = match source {
                        Source::Arg(arg) => args[usize::from(*arg)].clone(),
                        Source::Const(v) => v.clone(),
                    };
                    let address = self.field_address_value(&args[0], field)?;
                    self.write_byref(&address, value)?;
                }
                None
            }
        }))
    }
    pub(crate) fn begin_managed(
        &mut self,
        method: MethodHandle,
        args: Vec<Value>,
    ) -> VmResult<ManagedStart> {
        self.begin_managed_site(method, args, Box::default())
    }
    fn begin_managed_site(
        &mut self,
        method: MethodHandle,
        mut args: Vec<Value>,
        optional_types: Box<[TypeHandle]>,
    ) -> VmResult<ManagedStart> {
        if method.assembly == scalar_il::ASSEMBLY && !args.iter().all(|v| matches!(v, Value::I32(_))) {
            return Err(invalid("scalar IL requires Int32 arguments").into());
        }
        if self.frames.len() >= self.config.max_frames {
            return Err(Error::ResourceLimit("maximum managed call depth reached".into()).into());
        }
        if let Some(prepared) = self.prepared.get(&method).cloned() {
            let expected = prepared.definition.signature.params.len()
                + usize::from(prepared.definition.signature.has_this);
            if args.len() != expected + optional_types.len() {
                return Err(Error::InvalidProgram(format!(
                    "{} needs {expected} arguments, received {}",
                    prepared.definition.name,
                    args.len()
                ))
                .into());
            }
            if !self.method_init_satisfied(&prepared.owner) {
                let mark = self.transient_roots.len();
                self.transient_roots.extend(args.iter().cloned());
                let init = self.ensure_method_initialized(&prepared.owner, &prepared.definition);
                self.transient_roots.truncate(mark);
                init?;
            }
            if let Some(trivial) = &prepared.trivial
                && let Some(value) = self.run_trivial(trivial, prepared.serial, &method, &mut args)?
            {
                self.recycle_values(args);
                return Ok(ManagedStart::Immediate(value));
            }
            if self.game_host && args.len() == 1 && !self.config.gc_stress
                && self.method_profile.is_none() && prepared.trivial.is_none()
                && let Some(plan) = prepared.initializer.get_or_init(|| {
                    if std::env::var_os("CRYSIRROR_CLR_INITIALIZERS").is_some_and(|v| v == "0") {
                        return None;
                    }
                    initializers::Plan::compile(self, &prepared)
                })
                && plan.apply(self, &args[0], &prepared.owner)?
            {
                self.recycle_values(args);
                return Ok(ManagedStart::Immediate(None));
            }
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            if let Some(leaf_jit::Kernel::Llvm(leaf)) = prepared.leaf.as_deref()
                && let Some(value) = self.invoke_ready_leaf(leaf, &args)?
            {
                self.recycle_values(args);
                return Ok(ManagedStart::Immediate(Some(value)));
            }
            let id = self.next_frame;
            self.next_frame = self
                .next_frame
                .checked_add(1)
                .ok_or_else(|| Error::ResourceLimit("frame id exhausted".into()))?;
            let locals = if prepared.locals.is_empty() {
                Vec::new()
            } else {
                let mut locals = self.pooled_values();
                locals.extend(prepared.locals.iter().cloned());
                locals
            };
            let mut stack = self.pooled_values();
            stack.reserve(usize::from(prepared.body.max_stack));
            self.frames.push(Frame {
                id,
                code: prepared.code.clone(),
                pc: 0,
                last_pc: 0,
                args,
                optional_types,
                locals,
                stack,
                exception: None,
                prefixes: Prefixes::default(),
                continuation: None,
                profile: self.profile_mark(),
            });
            return Ok(ManagedStart::Frame(id));
        }
        if let Some(prepared) = self.prepared_calls.get(&method).cloned() {
            let expected = prepared.definition.signature.params.len()
                + usize::from(prepared.definition.signature.has_this);
            if args.len() != expected + optional_types.len() {
                return Err(Error::InvalidProgram(format!(
                    "{} needs {expected} arguments, received {}",
                    prepared.definition.name,
                    args.len()
                ))
                .into());
            }
            // Host code may re-enter managed execution and collect; the
            // popped arguments stay rooted for the whole call.
            let mark = self.transient_roots.len();
            self.transient_roots.push(Value::MethodPtr(method.clone().into()));
            self.transient_roots.extend(args.iter().cloned());
            let result = if self.method_init_satisfied(&prepared.owner) {
                Ok(())
            } else {
                self.ensure_method_initialized(&prepared.owner, &prepared.definition)
            }
            .and_then(|()| self.run_prepared_call(&prepared, &method, &mut args));
            self.transient_roots.truncate(mark);
            self.recycle_values(args);
            return result;
        }
        let mark = self.transient_roots.len();
        self.transient_roots.push(Value::MethodPtr(method.clone().into()));
        self.transient_roots.extend(args.iter().cloned());
        let result = (|| {
        let image = self.assembly_arc(method.assembly)?;
        let definition = image.method(method.token)?;
        self.validate_method_constraints(&method)?;
        let owner = TypeHandle {
            assembly: method.assembly,
            token: definition.owner,
            generic_args: (method.type_args.clone()).into(),
        };
        self.validate_runtime_instantiation(&owner)?;
        for argument in &method.method_args {
            self.validate_runtime_instantiation(argument)?;
        }
        let expected =
            definition.signature.params.len() + usize::from(definition.signature.has_this);
        if args.len() != expected + optional_types.len() {
            return Err(Error::InvalidProgram(format!(
                "{} needs {expected} arguments, received {}",
                definition.name,
                args.len()
            ))
            .into());
        }
        if image.has_custom_attribute(
            0x2000_0001,
            "System.Runtime.CompilerServices.ReferenceAssemblyAttribute",
        )? {
            return Err(Error::Unsupported(format!(
                "'{}' is a reference assembly for metadata inspection, not executable code",
                image.name
            ))
            .into());
        }
        if image.cli_flags & 0x0000_0002 != 0 && usize::BITS != 32 {
            return Err(Error::Unsupported(format!(
                "'{}' requires a 32-bit process; this interpreter has {}-bit native integers",
                image.name,
                usize::BITS
            ))
            .into());
        }
        if image.pe_magic == 0x020b && usize::BITS != 64 {
            return Err(Error::Unsupported(format!(
                "'{}' is PE32+ and requires a 64-bit process",
                image.name
            ))
            .into());
        }
        // Existing managed values must not change type identity halfway through
        // execution because a host edits the version redirect policy.
        self.binding_frozen = true;
            let owner = TypeHandle {
                assembly: method.assembly,
                token: definition.owner,
                generic_args: (method.type_args.clone()).into(),
            };
            self.ensure_method_initialized(&owner, definition)?;
            let ext = ExternalMethod {
                owner: owner.clone(),
                name: definition.name.clone(),
                signature: definition.signature.clone(),
                assembly: method.assembly,
                method_args: (method.method_args.clone()).into(),
                method_token: Some(definition.token),
            };
            let prepare = |vm: &mut Runtime, action: PreparedAction| {
                let call = Arc::new(PreparedCall {
                    definition: definition.clone(),
                    owner: owner.clone(),
                    action,
                });
                vm.prepared_calls.insert(method.clone(), call.clone());
                call
            };
            if method.assembly == scalar_il::ASSEMBLY {
                if let Some(action) = self.scalar_il.intrinsics.get(&method.token).cloned() {
                    let call = prepare(self, PreparedAction::Scalar(action));
                    return self.run_prepared_call(&call, &method, &mut args);
                }
            }
            if !method.method_args.is_empty() {
                if let Some(callback) = self.closed_method_bindings.get(&(method.assembly, method.token)).cloned() {
                    let call = prepare(self, PreparedAction::Closed(callback));
                    return self.run_prepared_call(&call, &method, &mut args);
                }
            }
            let key = self.external_key(&ext)?;
            // Name/arity bindings implement internal calls only; IL bodies run.
            let binding = if definition.body.is_none() {
                self.host_binding(&key)
            } else {
                // Keys do not tell a generic method from its plain overload,
                // which is the one an exact key names.
                match self.bindings.get(&key).cloned() {
                    Some(_) if definition.signature.generic_arity != 0 && self.has_plain_overload(method.assembly, definition)? => None,
                    binding => binding,
                }
            };
            if let Some(callback) = binding {
                let host = PreparedHost::new(callback, &definition.signature);
                let call = prepare(self, PreparedAction::Host(host));
                return self.run_prepared_call(&call, &method, &mut args);
            }
            if definition.signature.sentinel.is_some()
                || (definition.signature.calling_convention != 5 && !optional_types.is_empty()) {
                return Err(invalid("invalid vararg method definition").into());
            }
            if definition.signature.calling_convention == 5 && definition.body.is_none() {
                return Err(Error::Unsupported("native vararg invocation requires a host binding".into()).into());
            }
            if definition.body.is_none() {
                if let Some(callback) = self.external_method_fallback.clone() {
                    let call = prepare(self, PreparedAction::Closed(callback));
                    return self.run_prepared_call(&call, &method, &mut args);
                }
                let call = prepare(self, PreparedAction::External(ext));
                return self.run_prepared_call(&call, &method, &mut args);
            }
            let key = (method.assembly, method.token);
            let DecodedBody { body, boundaries, fast, site_tokens } = if let Some(decoded) = self.bodies.get(&key) {
                decoded.clone()
            } else {
                let body = Arc::new(definition.body.clone().ok_or_else(|| Error::MissingMethod(definition.name.clone()))?);
                let boundaries = Arc::new(interpreter::validate_code(&body)?);
                let (fast, site_tokens) = interpreter::fast::decode(&body.code, &boundaries);
                let decoded = DecodedBody { body, boundaries, fast, site_tokens };
                self.bodies.insert(key, decoded.clone());
                decoded
            };
            let mut locals = Vec::with_capacity(body.locals.len());
            for sig in &body.locals {
                locals.push(self.default_for_sig(
                    method.assembly,
                    sig,
                    &method.type_args,
                    &method.method_args,
                )?);
            }
            let id = self.next_frame;
            self.next_frame = self
                .next_frame
                .checked_add(1)
                .ok_or_else(|| Error::ResourceLimit("frame id exhausted".into()))?;
            let (serial, site_base) = match self.method_serials.get(&method) {
                Some(&known) => known,
                None => {
                    let known = (self.method_serials.len() as u64 + 1, self.sites.len());
                    self.method_serials.insert(method.clone(), known);
                    let end = known.1 + site_tokens.len();
                    self.sites.resize_with(end, Default::default);
                    known
                }
            };
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            let leaf = self.leaf_jit.as_mut().and_then(|cache| cache.prepare(&method, &definition.signature, &body, &boundaries));
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            let regions = if self.config.gc_stress || self.method_profile.is_some() {
                None
            } else {
                self.leaf_jit.as_ref().and_then(|cache| cache.regions(&method))
            };
            let code = Arc::new(FrameCode {
                method: Arc::new(method.clone()),
                serial,
                body: body.clone(),
                boundaries,
                #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
                leaf: leaf.clone(),
                #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
                regions,
                fast: fast.clone(),
                site_tokens,
                site_base,
                returns: !definition.signature.return_type.is_void(),
            });
            // Locals of reference-free defaults can be reused as a template.
            if locals.iter().all(|v| !matches!(v, Value::Object(_) | Value::ByRef(_))) {
                self.prepared.insert(
                    method.clone(),
                    Arc::new(PreparedMethod {
                        code: code.clone(),
                        serial,
                        // Initialization and arity checks only need metadata.
                        // The IL is already held by the shared decoded body.
                        definition: MethodDef {
                            token: definition.token,
                            owner: definition.owner,
                            flags: definition.flags,
                            impl_flags: definition.impl_flags,
                            name: definition.name.clone(),
                            signature: definition.signature.clone(),
                            body: None,
                        },
                        owner: owner.clone(),
                        body: body.clone(),
                        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
                        leaf: leaf.clone(),
                        fast: fast.clone(),
                        locals: locals.clone(),
                        trivial: Trivial::detect(definition, &body),
                        initializer: Default::default(),
                    }),
                );
            }
            self.frames.push(Frame {
                id,
                code,
                pc: 0,
                last_pc: 0,
                args,
                optional_types,
                locals,
                stack: Vec::new(),
                exception: None,
                prefixes: Prefixes::default(),
                continuation: None,
                profile: self.profile_mark(),
            });
            Ok(ManagedStart::Frame(id))
        })();
        self.transient_roots.truncate(mark);
        result
    }
    fn run_prepared_call(
        &mut self,
        call: &PreparedCall,
        method: &MethodHandle,
        args: &mut [Value],
    ) -> VmResult<ManagedStart> {
        let result = match &call.action {
            PreparedAction::Host(host) => host.invoke(self, args).map_err(Trap::from),
            PreparedAction::Scalar(callback) => {
                self.call_host_binding(callback, args).map_err(Trap::from)
            }
            PreparedAction::Closed(callback) => self
                .protected_host_call(|vm| callback(vm, method, args))
                .map_err(Trap::from),
            PreparedAction::External(ext) => self.call_external(ext, args),
        };
        result.map(ManagedStart::Immediate)
    }
    pub(crate) fn finish_frame(
        &mut self,
        id: u64,
        outcome: VmResult<Option<Value>>,
    ) -> VmResult<Option<Value>> {
        let outcome = outcome.map_err(|e| self.normalize_trap(e));
        if let Err(Trap::Exception(object)) = &outcome {
            let _ = self.record_exception_trace(*object, false);
        }
        let frame = self
            .frames
            .pop()
            .ok_or_else(|| invalid("lost interpreter frame"))?;
        if frame.id != id {
            return Err(invalid("interpreter frame ordering corrupted").into());
        }
        self.release_native_frame(id)?;
        if let Some(mark) = frame.profile {
            self.profile_finish(&frame.method, mark);
        }
        let Frame { args, locals, stack, .. } = frame;
        for v in [args, locals, stack] {
            self.recycle_values(v);
        }
        outcome
    }
    /// An empty value vector, reusing a finished frame's storage.
    #[inline]
    pub(crate) fn pooled_values(&mut self) -> Vec<Value> {
        self.value_pool.pop().unwrap_or_default()
    }
    /// Return a vector's storage to the pool (bounded in count and size).
    #[inline]
    pub(crate) fn recycle_values(&mut self, mut values: Vec<Value>) {
        if self.value_pool.len() < 256 && values.capacity() != 0 && values.capacity() <= 256 {
            values.clear();
            self.value_pool.push(values);
        }
    }
    pub(crate) fn begin_target(
        &mut self,
        target: CallTarget,
        args: Vec<Value>,
    ) -> VmResult<ManagedStart> {
        match target {
            CallTarget::Managed(m) => self.begin_managed(m, args),
            CallTarget::External(e) => {
                let mark = self.transient_roots.len();
                self.transient_roots.extend(args.iter().cloned());
                let result = self.call_external(&e, &args).map(ManagedStart::Immediate);
                self.transient_roots.truncate(mark);
                self.recycle_values(args);
                result
            }
        }
    }
    pub(crate) fn invoke_target(
        &mut self,
        target: CallTarget,
        args: Vec<Value>,
    ) -> VmResult<Option<Value>> {
        match self.begin_target(target, args)? {
            ManagedStart::Immediate(value) => Ok(value),
            ManagedStart::Frame(id) => self.execute_frame(id),
        }
    }
    /// The type (and therefore its module) completed initialization; no
    /// method of it can trigger an initializer any more.
    pub(crate) fn type_initialized(&self, ty: &TypeHandle) -> bool {
        ty.is_builtin() || matches!(self.type_init.get(ty), Some(TypeInit::Ready))
    }
    pub(crate) fn ensure_initialized(&mut self, ty: &TypeHandle) -> VmResult<()> {
        // A completed initializer already passed validation and ran its module
        // initializer first; neither can change afterwards.
        if !ty.is_builtin() && matches!(self.type_init.get(ty), Some(TypeInit::Ready)) {
            return Ok(());
        }
        self.validate_runtime_instantiation(ty)?;
        if ty.is_builtin() {
            return regex::ensure_initialized(self, ty);
        }
        // C# module initializers are emitted as <Module>..cctor. They run once
        // before user methods or static fields in this module are accessed.
        // The ordinary Running/Failed states also cover recursive initialization
        // and cache a module-initializer failure without re-executing its IL.
        if ty.token != 0x0200_0001 {
            let module = TypeHandle {
                assembly: ty.assembly,
                token: 0x0200_0001,
                generic_args: (vec![]).into(),
            };
            self.ensure_initialized(&module)?;
        }
        self.binding_frozen = true;
        let thread_id = self.thread_id;
        loop {
            match self.type_init.get(ty).cloned() {
                Some(TypeInit::Ready) => return Ok(()),
                Some(TypeInit::Running(owner)) if owner == thread_id => return Ok(()),
                Some(TypeInit::Failed(error)) => return Err(error),
                Some(TypeInit::Running(owner)) => {
                    // Waiting on a foreign initializer is required, except when
                    // the implicit cctor locks themselves form a cycle. CLI
                    // permits observing already-zeroed storage to break that
                    // cycle; do not invent a second initializer invocation.
                    let mut at = owner;
                    let mut seen = HashSet::default();
                    while seen.insert(at) {
                        if at == thread_id {
                            return Ok(());
                        }
                        let Some((waiting_type, next)) = self.type_init_waits.get(&at).cloned()
                        else {
                            break;
                        };
                        // A notified waiter may not yet have reacquired the
                        // domain. Its old edge is no longer a dependency once
                        // that exact initializer has completed. Comparing only
                        // the owner would invent cycles after nested cctors.
                        if !matches!(self.type_init.get(&waiting_type), Some(TypeInit::Running(owner)) if *owner == next)
                        {
                            break;
                        }
                        at = next;
                    }
                    self.type_init_waits.insert(thread_id, (ty.clone(), owner));
                    // The OS thread parks with all its frames and native roots
                    // published. A short timed wait also handles completion
                    // without making type initialization depend on a task pump.
                    let waited = self.thread_park(Some(std::time::Duration::from_millis(1)));
                    self.type_init_waits.remove(&thread_id);
                    waited?;
                }
                None => break,
            }
        }
        self.type_init
            .insert(ty.clone(), TypeInit::Running(thread_id));
        let result = (|| {
            let def = self.assembly(ty.assembly)?.type_def(ty.token)?.clone();
            for token in &def.fields {
                let f = self.assembly(ty.assembly)?.field(*token)?.clone();
                if f.flags & 0x10 != 0 {
                    let key = FieldHandle::new(ty.assembly, *token, ty.clone());
                    let mut v = if let Some(c) = f.constant {
                        self.constant_value(c)?
                    } else {
                        self.default_for_sig(ty.assembly, &f.ty, &ty.generic_args, &[])?
                    };
                    if let Some(rva) = f.rva {
                        let field_type=self.resolve_sig(ty.assembly,&f.ty,&ty.generic_args,&[])?;
                        let layout=self.reference_free_value_layout(&field_type)?;
                        let bytes=self.assembly(ty.assembly)?.rva_bytes(rva,layout.size)?;
                        crate::heap::decode_native_value(&layout,bytes,&mut v)?;
                    }
                    if self.field_is_thread_static(&key)? {
                        self.thread_static_defaults
                            .entry(key.clone())
                            .or_insert(v.clone());
                        self.thread_statics
                            .entry(thread_id)
                            .or_default()
                            .entry(key)
                            .or_insert(v);
                    } else {
                        self.statics.entry(key).or_insert(v);
                    }
                }
            }
            let ctor = def.methods.iter().copied().find(|t| {
                self.assembly(ty.assembly)
                    .and_then(|a| a.method(*t))
                    .is_ok_and(|m| m.name == ".cctor")
            });
            if let Some(token) = ctor {
                if let Err(e) = self.with_exception_boundary(|runtime| {
                    runtime.invoke_managed(
                        MethodHandle {
                            assembly: ty.assembly,
                            token,
                            type_args: (ty.generic_args.clone()).into(),
                            method_args: (Vec::new()).into(),
                        },
                        Vec::new(),
                    )
                }) {
                    return match self.normalize_trap(e) {
                        Trap::Exception(inner) => {
                            let object = self.new_type_initialization_exception(ty, inner)?;
                            Err(Trap::Exception(object))
                        }
                        other => Err(other),
                    };
                }
            }
            Ok(())
        })();
        self.type_init.insert(
            ty.clone(),
            match &result {
                Ok(()) => TypeInit::Ready,
                Err(e) => TypeInit::Failed(e.clone()),
            },
        );
        // Remove only dependencies on this initializer. The same thread can
        // still own an outer initializer whose waiters must remain visible.
        self.type_init_waits
            .retain(|_, (waiting_type, _)| waiting_type != ty);
        self.thread_notify();
        result
    }
    pub(crate) fn constant_value(&mut self, c: Constant) -> Result<Value> {
        Ok(match c {
            Constant::Bool(v) => Value::I32(i32::from(v)),
            Constant::Char(v) => Value::I32(v as i32),
            Constant::I1(v) => Value::I32(v as i32),
            Constant::U1(v) => Value::I32(v as i32),
            Constant::I2(v) => Value::I32(v as i32),
            Constant::U2(v) => Value::I32(v as i32),
            Constant::I4(v) => Value::I32(v),
            Constant::U4(v) => Value::I32(v as i32),
            Constant::I8(v) => Value::I64(v),
            Constant::U8(v) => Value::I64(v as i64),
            Constant::R4(v) => Value::F32(v),
            Constant::R8(v) => Value::F64(v),
            Constant::String(v) => Value::Object(self.string_utf16(v)?),
            Constant::Null => Value::Null,
        })
    }
    pub(crate) fn frame(&self, id: u64) -> Result<&Frame> {
        if let Some(top) = self.frames.last()
            && top.id == id
        {
            return Ok(top);
        }
        self.frames
            .iter()
            .find(|f| f.id == id)
            .ok_or_else(|| Error::InvalidProgram("reference to expired stack frame".into()))
    }
    pub(crate) fn frame_mut(&mut self, id: u64) -> Result<&mut Frame> {
        if self.frames.last().is_some_and(|top| top.id == id) {
            return Ok(self.frames.last_mut().expect("top frame"));
        }
        self.frames
            .iter_mut()
            .find(|f| f.id == id)
            .ok_or_else(|| Error::InvalidProgram("reference to expired stack frame".into()))
    }
    /// Read a managed reference; expired frames and stale object handles are errors.
    pub fn read_byref(&self, r: &ManagedByRef) -> Result<Value> {
        if matches!(r, ManagedByRef::Reinterpreted { .. } | ManagedByRef::Native { .. }) {
            return self.extended_address_read(r);
        }
        if matches!(r, ManagedByRef::MemoryView { .. }) {
            return self.memory_view_read(r);
        }
        match r {
            ManagedByRef::Argument { frame, index } => {
                self.frame(*frame)?.args.get(*index).cloned()
            }
            ManagedByRef::Local { frame, index } => self.frame(*frame)?.locals.get(*index).cloned(),
            ManagedByRef::Static(f) => self.statics.get(f).cloned(),
            ManagedByRef::ThreadStatic { thread_id, field } => self
                .thread_statics
                .get(thread_id)
                .and_then(|fields| fields.get(field))
                .cloned(),
            ManagedByRef::Field { object, field } => match self.heap.get(*object)? {
                ObjectData::Instance { fields, .. } => fields.get(field).cloned(),
                _ => None,
            },
            ManagedByRef::ArrayElement { array, index } => match self.heap.get(*array)? {
                ObjectData::Array { elements, .. } => elements.get(*index),
                _ => None,
            },
            ManagedByRef::StringElement { string, index } => match self.heap.get(*string)? {
                ObjectData::String(chars) => chars.get(*index).map(|c| Value::I32(i32::from(*c))),
                _ => None,
            },
            ManagedByRef::MemoryView { .. } => unreachable!("handled byte view"),
            ManagedByRef::Reinterpreted { .. } | ManagedByRef::Native { .. } => unreachable!("handled extended address"),
            ManagedByRef::Boxed(o) => match self.heap.get(*o)? {
                ObjectData::Boxed { value, .. } => Some(value.clone()),
                _ => None,
            },
            ManagedByRef::StructField { parent, field } => {
                if let Some(Value::Struct(v)) = self.byref_slot(parent)? {
                    v.fields.get(field).cloned()
                } else {
                    match self.read_byref(parent)? {
                        Value::Struct(v) => v.fields.get(field).cloned(),
                        _ => None,
                    }
                }
            }
        }
        .ok_or_else(|| Error::InvalidProgram("invalid managed interior reference".into()))
    }
    /// The storage a plain managed reference designates, borrowed. `None`
    /// for references whose value is synthesized (native, views, strings).
    fn byref_slot(&self, r: &ManagedByRef) -> Result<Option<&Value>> {
        Ok(match r {
            ManagedByRef::Argument { frame, index } => self.frame(*frame)?.args.get(*index),
            ManagedByRef::Local { frame, index } => self.frame(*frame)?.locals.get(*index),
            ManagedByRef::Static(f) => self.statics.get(f),
            ManagedByRef::ThreadStatic { thread_id, field } => {
                self.thread_statics.get(thread_id).and_then(|fields| fields.get(field))
            }
            ManagedByRef::Field { object, field } => match self.heap.get(*object)? {
                ObjectData::Instance { fields, .. } => fields.get(field),
                _ => None,
            },
            // Packed elements have no `Value` storage to borrow.
            ManagedByRef::ArrayElement { array, index } => match self.heap.get(*array)? {
                ObjectData::Array { elements, .. } => elements.values().and_then(|v| v.get(*index)),
                _ => None,
            },
            ManagedByRef::Boxed(o) => match self.heap.get(*o)? {
                ObjectData::Boxed { value, .. } => Some(value),
                _ => None,
            },
            ManagedByRef::StructField { parent, field } => match self.byref_slot(parent)? {
                Some(Value::Struct(v)) => v.fields.get(field),
                _ => None,
            },
            _ => None,
        })
    }
    /// Mutable counterpart of `byref_slot` for unrestricted storage.
    fn byref_slot_mut(&mut self, r: &ManagedByRef) -> Result<Option<&mut Value>> {
        Ok(match r {
            ManagedByRef::Argument { frame, index } => self.frame_mut(*frame)?.args.get_mut(*index),
            ManagedByRef::Local { frame, index } => self.frame_mut(*frame)?.locals.get_mut(*index),
            ManagedByRef::Static(f) if !f.owner.is_builtin() => self.statics.get_mut(f),
            ManagedByRef::ThreadStatic { thread_id, field } => {
                self.thread_statics.get_mut(thread_id).and_then(|fields| fields.get_mut(field))
            }
            ManagedByRef::Field { object, field } => match self.heap.get_mut(*object)? {
                ObjectData::Instance { fields, .. } => fields.get_mut(field),
                _ => None,
            },
            ManagedByRef::ArrayElement { array, index } => match self.heap.get_mut(*array)? {
                ObjectData::Array { elements, .. } => elements.values_mut().and_then(|v| v.get_mut(*index)),
                _ => None,
            },
            ManagedByRef::Boxed(o) => match self.heap.get_mut(*o)? {
                ObjectData::Boxed { value, .. } => Some(value),
                _ => None,
            },
            ManagedByRef::StructField { parent, field } => match self.byref_slot_mut(parent)? {
                Some(Value::Struct(v)) => v.fields.get_mut(field),
                _ => None,
            },
            _ => None,
        })
    }
    /// Write through a managed reference. The host must supply a value matching its declared type.
    pub fn write_byref(&mut self, r: &ManagedByRef, v: Value) -> Result<()> {
        // CLI arithmetic uses an internal floating-point stack type. A field,
        // array or box store commits its declared R4/R8 storage precision.
        let v = if matches!(v,Value::F32(_)|Value::F64(_))
            && !matches!(r,ManagedByRef::Local {..}|ManagedByRef::Argument {..}) {
            // A field declared R4/R8 needs no signature resolution.
            let declared = match r {
                ManagedByRef::Field { field, .. } | ManagedByRef::StructField { field, .. } | ManagedByRef::Static(field)
                    if !field.owner.is_builtin() =>
                {
                    match self.assembly(field.assembly)?.field(field.token)?.ty {
                        TypeSig::R4 => Some(TypeHandle::builtin(12)),
                        TypeSig::R8 => Some(TypeHandle::builtin(13)),
                        _ => None,
                    }
                }
                _ => None,
            };
            let declared = match declared {
                Some(ty) => ty,
                None => self.address_element_type(r)?,
            };
            match (declared,v) {
                (ty,Value::F64(value)) if ty==TypeHandle::builtin(12)=>Value::F32(value as f32),
                (ty,Value::F32(value)) if ty==TypeHandle::builtin(13)=>Value::F64(f64::from(value)),
                (_,value)=>value,
            }
        } else {v};
        if matches!(r, ManagedByRef::Reinterpreted { .. } | ManagedByRef::Native { .. }) {
            return self.extended_address_write(r, v);
        }
        if matches!(r, ManagedByRef::MemoryView { .. }) {
            return self.memory_view_write(r, v);
        }
        if matches!(r, ManagedByRef::Static(field) if field.owner.is_builtin()) {
            return Err(invalid("core readonly static field cannot be written"));
        }
        if let ManagedByRef::ArrayElement {array,index}=r {
            self.heap.admit_array_value_update(*array,*index,std::slice::from_ref(&v))?;
        }
        if let ManagedByRef::Field {object,..} | ManagedByRef::Boxed(object) = r {
            if self.heap.payload_limited() {
                let previous=self.read_byref(r)?;
                self.heap.admit_value_update(*object,&previous,&v)?;
            } else {
                // Without payload limits only the stored references are checked.
                self.heap.admit_value_update(*object,&Value::Null,&v)?;
            }
        }
        let slot = match r {
            ManagedByRef::Argument { frame, index } => self.frame_mut(*frame)?.args.get_mut(*index),
            ManagedByRef::Local { frame, index } => self.frame_mut(*frame)?.locals.get_mut(*index),
            ManagedByRef::Static(f) => self.statics.get_mut(f),
            ManagedByRef::ThreadStatic { thread_id, field } => self
                .thread_statics
                .get_mut(thread_id)
                .and_then(|fields| fields.get_mut(field)),
            ManagedByRef::Field { object, field } => match self.heap.get_mut(*object)? {
                ObjectData::Instance { fields, .. } => fields.get_mut(field),
                _ => None,
            },
            ManagedByRef::ArrayElement { array, index } => match self.heap.get_mut(*array)? {
                ObjectData::Array { elements, .. } => match elements {
                    Elements::Packed(_) => return elements.set(*index, v),
                    Elements::Values(e) => e.get_mut(*index),
                },
                _ => None,
            },
            ManagedByRef::StringElement { .. } => {
                return Err(invalid("string elements are readonly"))
            }
            ManagedByRef::MemoryView { .. } => unreachable!("handled byte view"),
            ManagedByRef::Reinterpreted { .. } | ManagedByRef::Native { .. } => unreachable!("handled extended address"),
            ManagedByRef::Boxed(o) => match self.heap.get_mut(*o)? {
                ObjectData::Boxed { value, .. } => Some(value),
                _ => None,
            },
            ManagedByRef::StructField { parent, field } => {
                // Update the parent in place: its boxed record moves out for
                // the field write and back, instead of a copy per level.
                if !self.heap.payload_limited()
                    && matches!(self.byref_slot(parent)?, Some(Value::Struct(s)) if s.fields.contains_key(field))
                {
                    let mut error = None;
                    v.visit_object_refs(|child| {
                        if error.is_none() {
                            error = self.heap.get(child).err();
                        }
                    });
                    if let Some(error) = error {
                        return Err(error);
                    }
                    let slot = self.byref_slot_mut(parent)?.expect("checked parent slot");
                    let mut whole = std::mem::replace(slot, Value::Null);
                    let Value::Struct(s) = &mut whole else { unreachable!("checked struct parent") };
                    let result = self.write_struct_field(s, field, v);
                    *self.byref_slot_mut(parent)?.expect("checked parent slot") = whole;
                    return result;
                }
                let mut whole = self.read_byref(parent)?;
                if let Value::Struct(s) = &mut whole {
                    if s.fields.contains_key(field) {
                        self.write_struct_field(s,field,v)?;
                        return self.write_byref(parent, whole);
                    }
                }
                return Err(Error::InvalidProgram(
                    "struct interior field not found".into(),
                ));
            }
        }
        .ok_or_else(|| Error::InvalidProgram("invalid managed write reference".into()))?;
        *slot = v;
        Ok(())
    }
    pub(crate) fn deref(&self, v: &Value) -> Result<Value> {
        if let Value::ByRef(r) = v {
            self.read_byref(r)
        } else {
            Ok(v.clone())
        }
    }
}
pub(crate) fn managed(ty: &str, message: &str) -> Error {
    Error::Managed {
        type_name: ty.into(),
        message: message.into(),
        stack_trace: Vec::new(),
    }
}
pub(crate) fn invalid(message: impl Into<String>) -> Error {
    Error::InvalidProgram(message.into())
}
