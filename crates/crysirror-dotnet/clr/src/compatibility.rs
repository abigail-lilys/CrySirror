//! Read-only assembly/dependency preflight for the implemented runtime subset.
//!
//! A successful report does not certify execution or framework compatibility.
//! Metadata can identify required dependencies and some known requirements; it
//! cannot prove that every reachable IL instruction or BCL overload is supported.
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::{self, Write};

use crate::metadata::{AssemblyIdentity, FrameworkFamily, FrameworkInfo};
use crate::runtime::AssemblyBinding;
use crate::{Assembly, Result, Runtime};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// A known image restriction or an unresolved declared dependency.
    Blocker,
    Warning,
    Information,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Blocker => "blocker",
            Self::Warning => "warning",
            Self::Information => "information",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Finding {
    pub assembly: usize,
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct DependencyReport {
    pub reference_token: u32,
    pub requested: AssemblyIdentity,
    pub binding: Option<AssemblyBinding>,
    pub error: Option<String>,
}

/// A metadata reference to a facility with incomplete coverage. Evidence does
/// not establish that the facility is reached by a particular entry point.
#[derive(Clone, Debug)]
pub struct ApiRequirement {
    pub category: &'static str,
    pub current_coverage: &'static str,
    pub evidence: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct AssemblyReport {
    pub assembly: usize,
    pub identity: AssemblyIdentity,
    pub framework: FrameworkInfo,
    pub cli_flags: u32,
    pub reference_only: bool,
    pub dependencies: Vec<DependencyReport>,
    pub api_requirements: Vec<ApiRequirement>,
}

#[derive(Clone, Debug)]
pub struct CompatibilityReport {
    pub root: usize,
    pub host_pointer_bits: u32,
    /// Host-selected conversion behavior, never inferred from target framework metadata.
    pub big_integer_float_mode: &'static str,
    /// Explicit integer Sum order, never inferred from target-framework metadata.
    pub linq_integer_sum_mode: &'static str,
    /// Root first, followed by reachable loaded user assemblies. Intrinsic
    /// facade references are recorded as dependencies, not scanned BCL bodies.
    pub assemblies: Vec<AssemblyReport>,
    pub findings: Vec<Finding>,
}

const SCOPE: &str = "Metadata and declared-dependency preflight only. This preflight did not execute managed code; IL reachability and complete BCL coverage were not verified. Intrinsic binding exposes only unity-clr's implemented subset, not the referenced framework implementation.";
const BINDING_POLICY: &str = "Exact assembly identity for user assemblies, including weak names; explicit redirects only. This is unity-clr host policy, not complete .NET Framework, CoreCLR AssemblyLoadContext, GAC, deps.json or runtimeconfig policy.";

impl Runtime {
    /// Analyze the root and its already-loaded dependency graph without running
    /// initializers, allocating guest objects, loading files, or binding native
    /// libraries. Missing references are findings rather than suppressed errors.
    pub fn compatibility_report(&self, root: usize) -> Result<CompatibilityReport> {
        self.assembly(root)?;
        let mut report = CompatibilityReport {
            root,
            host_pointer_bits: usize::BITS,
            big_integer_float_mode: match self.config.big_integer_float_mode {
                crate::BigIntegerFloatMode::LegacyTruncate => "legacy-truncate",
                crate::BigIntegerFloatMode::NearestEven => "nearest-even",
            },
            linq_integer_sum_mode: self.config.linq_integer_sum_mode.as_str(),
            assemblies: Vec::new(),
            findings: Vec::new(),
        };
        let mut pending = VecDeque::from([root]);
        let mut seen = BTreeSet::new();
        while let Some(id) = pending.pop_front() {
            if !seen.insert(id) {
                continue;
            }
            let assembly = self.assembly(id)?;
            let framework = assembly.framework_info()?;
            let reference_only = assembly.has_custom_attribute(
                0x2000_0001,
                "System.Runtime.CompilerServices.ReferenceAssemblyAttribute",
            )?;
            if reference_only {
                report.add_finding(id, Severity::Blocker, "reference-assembly",
                    "This image is a reference assembly. Its metadata may be inspected, but its method stubs must not be executed.");
            }
            if assembly.cli_flags & 2 != 0 && usize::BITS != 32 {
                report.add_finding(id, Severity::Blocker, "requires-32-bit",
                    "The image sets CLI 32BITREQUIRED. This host uses 64-bit native integers and rejects managed execution of that image.");
            }
            if assembly.pe_magic == 0x020b && usize::BITS != 64 {
                report.add_finding(
                    id,
                    Severity::Blocker,
                    "requires-64-bit",
                    "The PE32+ image requires a 64-bit host.",
                );
            }
            if assembly.cli_flags & 1 == 0 {
                report.add_finding(id, Severity::Warning, "not-il-only",
                    "ILONLY is not set. Only available managed IL and explicitly supported host/native imports can execute; native image code is not implemented.");
            }
            if assembly.cli_flags & 0x10 != 0 {
                report.add_finding(id, Severity::Warning, "native-entry-point",
                    "The CLI entry point is native. The managed run command cannot execute that entry point; individual IL methods require separate validation.");
            }
            match &framework.target_framework {
                None => report.add_finding(id, Severity::Warning, "target-unknown",
                    "TargetFrameworkAttribute is absent. The CLR metadata string and core-library assembly version do not establish an exact target framework."),
                Some(target) => {
                    if target.family == FrameworkFamily::NetStandard {
                        report.add_finding(id, Severity::Information, "api-contract-target",
                            ".NET Standard is an API contract, not a runtime version. This declaration does not certify that the entire contract is implemented.");
                    }
                    if matches!(target.family, FrameworkFamily::Other | FrameworkFamily::Silverlight | FrameworkFamily::Portable) {
                        report.add_finding(id, Severity::Warning, "unverified-framework-family",
                            format!("The declared framework family '{}' has no complete compatibility implementation in unity-clr.", target.identifier));
                    }
                    if let Some(profile) = &target.profile {
                        report.add_finding(id, Severity::Warning, "unverified-framework-profile",
                            format!("The declared framework profile '{profile}' has not been certified as an API surface."));
                    }
                }
            }
            let mut dependencies = Vec::with_capacity(assembly.references.len());
            for reference in &assembly.references {
                let requested = reference.identity()?;
                let (binding, error) = match self.resolve_assembly_reference(id, reference.token) {
                    Ok(binding) => {
                        if let Some(target) = binding.assembly_id() {
                            pending.push_back(target);
                        }
                        (Some(binding), None)
                    }
                    Err(error) => {
                        let error = error.to_string();
                        report.add_finding(id, Severity::Blocker, "unresolved-dependency", &error);
                        (None, Some(error))
                    }
                };
                dependencies.push(DependencyReport {
                    reference_token: reference.token,
                    requested,
                    binding,
                    error,
                });
            }
            report.assemblies.push(AssemblyReport {
                assembly: id,
                identity: assembly.identity()?,
                framework,
                cli_flags: assembly.cli_flags,
                reference_only,
                dependencies,
                api_requirements: requirements(assembly)?,
            });
        }
        Ok(report)
    }
}

impl CompatibilityReport {
    pub fn has_blockers(&self) -> bool {
        self.findings
            .iter()
            .any(|finding| finding.severity == Severity::Blocker)
    }

    /// Neither outcome means fully compatible: even an unblocked dependency
    /// graph requires actual entry-point and workload tests.
    pub fn status(&self) -> &'static str {
        if self.has_blockers() {
            "blocked"
        } else {
            "unverified-subset"
        }
    }

    pub fn add_finding(
        &mut self,
        assembly: usize,
        severity: Severity,
        code: &'static str,
        message: impl Into<String>,
    ) {
        self.findings.push(Finding {
            assembly,
            severity,
            code,
            message: message.into(),
        });
    }

    /// Stable schema-versioned JSON, emitted without an external JSON crate.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        let _ = write!(out, "{{\"schema_version\":1,\"runtime_version\":{},\"root\":{},\"host_pointer_bits\":{},\"host_platform\":{},\"big_integer_float_mode\":{},\"linq_integer_sum_mode\":{},\"status\":{},\"execution_verified\":false,\"full_framework_compatibility\":false,\"scope\":{},\"binding_policy\":{},\"assemblies\":[",
            json(env!("CARGO_PKG_VERSION")), self.root, self.host_pointer_bits, crate::HostPlatform::current().to_json(), json(self.big_integer_float_mode), json(self.linq_integer_sum_mode), json(self.status()), json(SCOPE), json(BINDING_POLICY));
        for (index, assembly) in self.assemblies.iter().enumerate() {
            comma(&mut out, index);
            let _ = write!(
                out,
                "{{\"id\":{},\"identity\":{},\"target_framework\":",
                assembly.assembly,
                identity_json(&assembly.identity)
            );
            if let Some(target) = &assembly.framework.target_framework {
                let _ = write!(out, "{{\"raw\":{},\"identifier\":{},\"family\":{},\"version\":{},\"profile\":{},\"display_name\":{}}}",
                    json(&target.raw), json(&target.identifier), json(family_name(&target.family)), json(&target.version.to_string()), optional_json(target.profile.as_deref()), optional_json(target.display_name.as_deref()));
            } else {
                out.push_str("null");
            }
            let info = &assembly.framework;
            let _ = write!(out, ",\"metadata_version\":{},\"cli_runtime_version\":[{},{}],\"pe_machine\":{},\"pe_magic\":{},\"cli_flags\":{},\"reference_only\":{},\"unity_references\":[",
                json(&info.metadata_version), info.cli_runtime_version[0], info.cli_runtime_version[1], info.pe_machine, info.pe_magic, assembly.cli_flags, assembly.reference_only);
            for (index, name) in info.unity_reference_names.iter().enumerate() {
                comma(&mut out, index);
                out.push_str(&json(name));
            }
            out.push_str("],\"dependencies\":[");
            for (index, dependency) in assembly.dependencies.iter().enumerate() {
                comma(&mut out, index);
                let _ = write!(
                    out,
                    "{{\"reference_token\":{},\"requested\":{},\"binding\":",
                    dependency.reference_token,
                    identity_json(&dependency.requested)
                );
                match &dependency.binding {
                    Some(AssemblyBinding::Loaded {
                        effective,
                        assembly,
                        redirected,
                        ..
                    }) => {
                        let _ = write!(out, "{{\"kind\":\"loaded\",\"effective\":{},\"assembly\":{},\"redirected\":{}}}", identity_json(effective), assembly, redirected);
                    }
                    Some(AssemblyBinding::Intrinsic {
                        effective, profile, ..
                    }) => {
                        let _ = write!(
                            out,
                            "{{\"kind\":\"intrinsic-subset\",\"effective\":{},\"profile\":{}}}",
                            identity_json(effective),
                            json(&format!("{profile:?}"))
                        );
                    }
                    None => out.push_str("null"),
                }
                let _ = write!(
                    out,
                    ",\"error\":{}}}",
                    optional_json(dependency.error.as_deref())
                );
            }
            out.push_str("],\"api_requirements\":[");
            for (index, requirement) in assembly.api_requirements.iter().enumerate() {
                comma(&mut out, index);
                let _ = write!(
                    out,
                    "{{\"category\":{},\"current_coverage\":{},\"evidence\":[",
                    json(requirement.category),
                    json(requirement.current_coverage)
                );
                for (index, evidence) in requirement.evidence.iter().enumerate() {
                    comma(&mut out, index);
                    out.push_str(&json(evidence));
                }
                out.push_str("]}");
            }
            out.push_str("]}");
        }
        out.push_str("],\"findings\":[");
        for (index, finding) in self.findings.iter().enumerate() {
            comma(&mut out, index);
            let _ = write!(
                out,
                "{{\"assembly\":{},\"severity\":{},\"code\":{},\"message\":{}}}",
                finding.assembly,
                json(finding.severity.as_str()),
                json(finding.code),
                json(&finding.message)
            );
        }
        out.push_str("]}");
        out
    }
}

impl fmt::Display for CompatibilityReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Preflight: {} (host native integer width: {} bits)",
            self.status(),
            self.host_pointer_bits
        )?;
        writeln!(f, "{}", crate::HostPlatform::current())?;
        writeln!(f, "{SCOPE}")?;
        writeln!(f, "Binding policy: {BINDING_POLICY}")?;
        writeln!(f, "Integer LINQ Sum policy: {}", self.linq_integer_sum_mode)?;
        for assembly in &self.assemblies {
            writeln!(f, "\n[{}] {}", assembly.assembly, assembly.identity)?;
            writeln!(
                f,
                "  Declared target: {}",
                assembly
                    .framework
                    .target_framework
                    .as_ref()
                    .map(|target| target.raw.as_str())
                    .unwrap_or("unknown (no TargetFrameworkAttribute)")
            )?;
            writeln!(f, "  CLR metadata: {:?}; CLI header: {}.{}; PE machine: 0x{:04x}; PE magic: 0x{:04x}; CLI flags: 0x{:08x}",
                assembly.framework.metadata_version, assembly.framework.cli_runtime_version[0], assembly.framework.cli_runtime_version[1], assembly.framework.pe_machine, assembly.framework.pe_magic, assembly.cli_flags)?;
            for dependency in &assembly.dependencies {
                let status = match &dependency.binding {
                    Some(AssemblyBinding::Loaded {
                        assembly,
                        redirected,
                        ..
                    }) => format!(
                        "loaded assembly {assembly}{}",
                        if *redirected {
                            " (explicit redirect)"
                        } else {
                            ""
                        }
                    ),
                    Some(AssemblyBinding::Intrinsic { .. }) => "intrinsic subset only".into(),
                    None => "UNRESOLVED".into(),
                };
                writeln!(f, "  Dependency: {} -> {status}", dependency.requested)?;
                if let Some(binding) = &dependency.binding {
                    if binding.effective() != binding.requested() {
                        writeln!(f, "    Effective identity: {}", binding.effective())?;
                    }
                }
            }
            for requirement in &assembly.api_requirements {
                writeln!(
                    f,
                    "  Requirement {}: {}",
                    requirement.category, requirement.current_coverage
                )?;
                for evidence in &requirement.evidence {
                    writeln!(f, "    {evidence}")?;
                }
            }
        }
        for finding in &self.findings {
            writeln!(
                f,
                "\n{} [{} / assembly {}]: {}",
                finding.severity.as_str(),
                finding.code,
                finding.assembly,
                finding.message
            )?;
        }
        Ok(())
    }
}

fn requirements(assembly: &Assembly) -> Result<Vec<ApiRequirement>> {
    let mut groups: BTreeMap<&'static str, (&'static str, BTreeSet<String>)> = BTreeMap::new();
    let mut add = |category, coverage, evidence: String| {
        groups
            .entry(category)
            .or_insert_with(|| (coverage, BTreeSet::new()))
            .1
            .insert(evidence);
    };
    for reference in &assembly.type_refs {
        let name = assembly.type_name(reference.token)?;
        let requirement = if name.starts_with("System.Threading.Tasks.")
            || name.starts_with("System.Runtime.CompilerServices.Async")
            || matches!(
                name.as_str(),
                "System.Threading.CancellationToken"
                    | "System.Threading.CancellationTokenSource"
                    | "System.Threading.CancellationTokenRegistration"
                    | "System.Threading.Timer"
                    | "System.Threading.ITimer"
                    | "System.TimeProvider"
            ) {
            Some((
                "async-tasks",
                "Selected Task/ValueTask, compiler async builders, linked cancellation, TimeSpan waits, enumerable combinators and Task.Run overloads are implemented. Source-backed ValueTask, ManualResetValueTaskSourceCore, managed custom awaiters, async iterators and configured async enumeration/disposal are implemented for the documented CoreCLR 8 contracts. Task.Run and pool continuations execute on real OS workers while managed IL is serialized by a shared-domain gate; host-owned async work also supports explicit pumping. WaitAsync, ConfigureAwaitOptions, TimeProvider-backed Task/CTS operations, Timer/ITimer, CancelAsync/TryReset, cancellation WaitHandle and ToBlockingEnumerable have documented CoreCLR 8 contracts. Selected ExecutionContext/AsyncLocal flow, SynchronizationContext capture, TaskFactory construction/StartNew and real AttachedToParent completion are implemented. Custom managed TaskScheduler queue/inline/dequeue callbacks, Current/HideScheduler, direct ContinueWith overloads and scheduler capture for Task await, Yield and source-backed ValueTask use the documented CoreCLR 8 contracts. TaskFactory ContinueWhenAll/ContinueWhenAny and FromAsync implement all 81 selected CoreCLR 8 public overloads with managed continuations, callbacks and registered wait state. CPU-parallel managed execution, pending mutex-backed APM waits, derived Task lifecycle and the complete async library remain incomplete.",
            ))
        } else if matches!(
            name.as_str(),
            "System.WeakReference"
                | "System.WeakReference`1"
                | "System.Runtime.CompilerServices.ConditionalWeakTable`2"
        ) {
            Some(("weak-references", "Selected short/long WeakReference and ConditionalWeakTable contracts use GC ephemeron fixed points, finalization-aware clearing, identity keys and reentrant factories. Weak targets are not strong roots. CWT weak-cursor enumeration, selected default constructors and net10 GetOrAdd/Remove overloads are implemented. WeakReference serialization and the complete API/version surface are not implemented."))
        } else if name.starts_with("System.Collections.Concurrent.") {
            Some(("concurrent-collections", "Selected ConcurrentQueue, ConcurrentStack, ConcurrentDictionary and ConcurrentBag contracts use traced managed storage and atomic commits under the shared-domain gate. Managed callbacks can yield to real OS threads; GetOrAdd/AddOrUpdate recheck their results before publishing. ConcurrentBag uses managed per-thread deques, local LIFO/remote FIFO removal and stable snapshot enumeration; interface CopyTo, derived managed bags and GC roots follow the fixed reference. Snapshot and dictionary enumeration follow their documented contracts. BlockingCollection provides bounded/unbounded producer-consumer storage, cancellation, timeout, completion, consuming enumeration and Any operations through real shared waits. Immutable/frozen collections, lock-free progress and the complete concurrent API surface remain incomplete."))
        } else if matches!(
            name.as_str(),
            "System.Reflection.ManifestResourceInfo" | "System.Reflection.ResourceLocation"
        ) || name.starts_with("System.Resources.")
        {
            Some(("assembly-resources", "Embedded ManifestResource metadata, resource names/info and independent read-only seekable streams are implemented. AssemblyRef forwarding uses already loaded exact assembly identities with cycle detection. Explicit host-registered File/netmodule resource bytes and selected ResourceManager/ResourceSet/ResourceReader v2 payloads with loaded satellite fallback are implemented. Automatic filesystem probing, native stream pointers and the complete resource API are not implemented."))
        } else if name == "System.ThreadStaticAttribute"
            || name.starts_with("System.Threading.ThreadLocal")
        {
            Some(("thread-local-storage", "ThreadStatic fields and selected ThreadLocal<T> constructors, factories, Value/IsValueCreated, tracked Values snapshots, disposal and real-thread cleanup are implemented with GC roots and generic type identity. Type initialization has thread ownership, waits and cached failures. Selected AsyncLocal<T> and ExecutionContext flow are implemented separately. Native host-thread exit publishes a nonblocking TLS marker; domain entry and GC safepoints retire abandoned attachment roots and synchronization ownership. Derived ThreadLocal<T> and the complete thread-local API surface are not implemented."))
        } else if matches!(
            name.as_str(),
            "System.Threading.Monitor"
                | "System.Threading.Interlocked"
                | "System.Threading.Volatile"
                | "System.Threading.SynchronizationLockException"
        ) {
            Some(("managed-synchronization", "Selected Monitor ownership/reentrancy, Enter/TryEnter/Exit, Wait/Pulse/PulseAll, Interlocked and Volatile operations are implemented across real OS managed threads. Managed heap access is serialized by a shared-domain gate. Selected unnamed WaitHandle/event/Mutex/Semaphore and SemaphoreSlim operations are implemented separately. Named OS handles and the complete synchronization surface are not implemented."))
        } else if name == "System.Threading.SemaphoreSlim" {
            Some(("semaphore-slim", "Selected SemaphoreSlim count/max constructors, synchronous Wait, event-driven WaitAsync, int/TimeSpan timeouts, cancellation, Release, CurrentCount, AvailableWaitHandle and disposal are implemented. Pending async waits do not occupy blocked workers. Managed IL is serialized by the shared domain. Native SafeWaitHandle interoperability, a fairness guarantee and thread-safe concurrent Dispose are not implemented."))
        } else if matches!(
            name.as_str(),
            "System.Threading.ManualResetEventSlim"
                | "System.Threading.CountdownEvent"
                | "System.Threading.ReaderWriterLockSlim"
                | "System.Threading.Barrier"
        ) {
            Some(("synchronization-slim", "Selected ManualResetEventSlim, CountdownEvent, ReaderWriterLockSlim and Barrier contracts use traced state and real OS-thread parking. Timeout/cancellation, read/write/upgrade ownership and recursion, phase participation, captured-context post-phase callbacks and their exceptions are implemented. Managed IL remains serialized. SpinLock/SpinWait, native handle interoperation, full version/fairness guarantees and the complete threading surface are not implemented."))
        } else if matches!(
            name.as_str(),
            "System.Threading.ExecutionContext"
                | "System.Threading.SynchronizationContext"
                | "System.Threading.AsyncFlowControl"
                | "System.Threading.ContextCallback"
                | "System.Threading.SendOrPostCallback"
        ) || name.starts_with("System.Threading.AsyncLocal")
        {
            Some(("execution-context", "Selected immutable ExecutionContext snapshots, AsyncLocal<T> values/notifications, flow suppression, safe/unsafe queue isolation and derived SynchronizationContext Post/Send continuation capture are implemented with GC roots. Complete security/principal/culture/LogicalCallContext flow, platform dispatchers and the complete context API are not implemented."))
        } else if matches!(
            name.as_str(),
            "System.Threading.WaitHandle"
                | "System.Threading.EventWaitHandle"
                | "System.Threading.ManualResetEvent"
                | "System.Threading.AutoResetEvent"
                | "System.Threading.Semaphore"
                | "System.Threading.Mutex"
                | "System.Threading.EventResetMode"
                | "System.Threading.AbandonedMutexException"
                | "System.Threading.SemaphoreFullException"
        ) {
            Some(("wait-handles", "Selected unnamed events, Semaphore, recursive owner-affine Mutex, WaitOne/WaitAny/WaitAll/SignalAndWait, timeout, disposal and abandonment are implemented across real OS threads using serialized domain ownership. Selected SemaphoreSlim is implemented separately. Named cross-process objects, SafeWaitHandle interoperability, platform STA/COM waiting and the complete wait API are not implemented."))
        } else if name.starts_with("System.Threading.") {
            Some(("managed-threading", "Selected Thread creation/start/join/sleep/identity APIs and reusable ThreadPool OS workers are implemented. Each thread has its own managed stack and exception state; managed IL is serialized by a shared-domain gate. Selected ExecutionContext/AsyncLocal flow and SynchronizationContext are implemented separately. CPU-parallel managed execution, Thread.Abort/Interrupt and the complete threading surface are not implemented."))
        } else if name.starts_with("System.Reflection.Emit.") {
            Some((
                "reflection-emit",
                "Dynamic assembly/method emission is not implemented.",
            ))
        } else if name.starts_with("System.Text.Json.") {
            Some(("json", "A managed CoreCLR 8-compatible JSON subset implements documents/elements, strict parsing, raw text, property/array enumeration, numeric/Base64 access, object/collection serialization and deserialization, UTF-8/character spans and buffered synchronous streams. Selected naming, inclusion, ignore, ordering and numeric attributes use real metadata identity and virtual accessors. Depth, execution and managed-allocation budgets are enforced without native pointers or a Rust JSON dependency. Reference preservation/cycle ignoring, managed custom reference resolvers, parameterized constructors and invariant DateTime/DateTimeOffset/TimeSpan wire formats are implemented. Local and numeric-offset JSON time values use the selected Unix time-zone backend and retain ambiguous daylight occurrences. Custom converter/Utf8JsonReader/Utf8JsonWriter protocols, generated type metadata, asynchronous streaming and the complete System.Text.Json surface remain incomplete."))
        } else if name.starts_with("System.Xml.") {
            Some(("xml-streaming", "Selected synchronous XmlReader/XmlWriter, settings, namespaces, attributes, text escaping and StringReader/StringWriter/stream endpoints are implemented with managed ownership and explicit disposal. DOM, LINQ-to-XML, XPath, schema validation, external entity resolution, asynchronous XML and the complete XML library are not implemented. See the dev29 supported-member and rejection contracts; preflight does not execute the document or its callbacks."))
        } else if matches!(name.as_str(),
            "System.Security.Cryptography.AesGcm"
                | "System.Security.Cryptography.AesCcm"
                | "System.Security.Cryptography.ChaCha20Poly1305") {
            Some(("authenticated-encryption", "AES-GCM, AES-CCM and ChaCha20-Poly1305 constructors, byte-array/span encryption and authenticated decryption, size properties and disposal are implemented in portable Rust. Authentication failure clears the requested plaintext destination. Host work and allocation limits apply. Asymmetric cryptography, X.509, TLS and the complete cryptographic library are not implemented."))
        } else if matches!(name.as_str(),
            "System.Collections.ObjectModel.Collection`1"
                | "System.Collections.ObjectModel.ObservableCollection`1"
                | "System.Collections.ObjectModel.ReadOnlyObservableCollection`1"
                | "System.Collections.Specialized.INotifyCollectionChanged"
                | "System.Collections.Specialized.NotifyCollectionChangedEventArgs"
                | "System.Collections.Specialized.NotifyCollectionChangedEventHandler"
                | "System.ComponentModel.INotifyPropertyChanged") {
            Some(("observable-collections", "Selected Collection<T>, ObservableCollection<T> and ReadOnlyObservableCollection<T> contracts implement backed storage, interface forwarding, virtual mutation hooks, property/collection notifications and reentrancy checks. The documented CoreCLR 8 cases include managed callbacks and GC. Complete collection serialization and the full object-model collection library are not implemented."))
        } else if name == "System.Collections.ArrayList" {
            Some(("array-list", "Selected ArrayList storage, mutation, enumeration, range and wrapper contracts are implemented with traced object elements. See dev29 for the verified overloads and wrapper behavior; the complete nongeneric collection library is not implemented."))
        } else if name.starts_with("System.IO.") {
            Some(("file-stream-io", "Selected synchronous Path/File/Directory, memory/file streams and text readers/writers are implemented. The complete System.IO API, async OS I/O and all platform sharing rules are not covered."))
        } else if name.starts_with("System.Net.") {
            Some((
                "networking",
                "The networking class libraries and their platform services are not implemented.",
            ))
        } else if matches!(
            name.as_str(),
            "System.Collections.Generic.Queue`1"
                | "System.Collections.Generic.Stack`1"
                | "System.Collections.Generic.HashSet`1"
                | "System.Collections.Generic.SortedSet`1"
                | "System.Collections.Generic.SortedDictionary`2"
                | "System.Collections.Generic.SortedList`2"
                | "System.Collections.Generic.LinkedList`1"
                | "System.Collections.Generic.LinkedListNode`1"
                | "System.Collections.Generic.PriorityQueue`2"
        ) {
            Some(("generic-collections", "Selected Queue, Stack, bucket-based HashSet, AVL SortedSet/SortedDictionary/SortedList, doubly linked LinkedList/Node and quaternary PriorityQueue contracts are implemented with traced storage, comparers and versioned enumeration. Selected concurrent, immutable and observable collection contracts are documented separately. Complete live range views, serialization, newer PriorityQueue overloads and the complete collection API surface are not implemented."))
        } else if name.starts_with("System.Linq.") {
            Some((
                "linq",
                "Selected LINQ-to-Objects lazy filters/projections, SelectMany, sequence operations, Distinct, materialization and integer/floating/Decimal/nullable aggregates are implemented. Selected stable OrderBy/ThenBy, GroupBy/ToLookup, Join/GroupJoin, Reverse, SequenceEqual, TakeWhile/SkipWhile, Cast/OfType, selector Zip, Append/Prepend, Union/Intersect/Except and ToHashSet are implemented. Selected Chunk, By operators, tuple Zip, Index/Range, TakeLast/SkipLast, explicit defaults and .NET 10 LeftJoin/RightJoin are also implemented. Order/OrderDescending, CountBy/AggregateBy/Index, TryGetNonEnumeratedCount, ToDictionary and documented List/ICollection materialization paths are implemented; net10 array Reverse and Shuffle have separate reference cases. Ordinal StringComparer is available; default string culture collation, the complete overload surface, IQueryable, expression trees and PLINQ are not implemented.",
            ))
        } else if name == "System.TimeZoneInfo" {
            Some(("time-zones", "Selected UTC/local/IANA zone lookup, bounded Unix TZif parsing with POSIX future rules, fixed custom zones, offset/conversion/gap/fold/DST queries and cache refresh are implemented. System localized names, custom adjustment-rule construction, CLR rule reconstruction, Windows zone mappings and other host backends remain explicit gaps."))
        } else if matches!(name.as_str(), "System.Globalization.Calendar" | "System.Globalization.GregorianCalendar"
            | "System.Globalization.ThaiBuddhistCalendar" | "System.Globalization.KoreanCalendar"
            | "System.Globalization.TaiwanCalendar" | "System.Globalization.JapaneseCalendar") {
            Some(("calendars", "Selected Gregorian and ThaiBuddhist/Korean/Taiwan/Japanese solar-calendar contracts implement date parts, eras, leap queries, arithmetic, week rules, two-digit years, read-only/clone state and managed override callbacks against fixed CoreCLR 8 evidence. Other calendars, all culture/era-name integration and future era data remain incomplete."))
        } else if name.starts_with("System.Globalization.")
            || name.starts_with("System.Text.RegularExpressions.")
        {
            Some((
                "globalization-regex",
                "Full culture, collation and regular-expression APIs are not implemented.",
            ))
        } else if matches!(
            name.as_str(),
            "System.Runtime.InteropServices.GCHandle"
                | "System.Runtime.InteropServices.GCHandleType"
        ) {
            Some(("gc-handles", "Normal/Pinned roots, weak and resurrection-tracking handles, stale identity rejection and native pinned mirrors for documented blittable layouts are implemented. Arbitrary managed-reference layouts, full SafeHandle semantics and all native platforms are not implemented."))
        } else if name == "System.BitConverter" {
            Some(("bit-converter", "Native-endian Boolean/Char/integer/Single/Double byte arrays and managed byte spans, exact floating bit conversions and hex formatting are implemented. All four Half bit reinterpretation entry points use explicit 16-bit payloads. Pointer-backed spans, BinaryPrimitives and a complete cross-platform numeric library are not implemented."))
        } else if matches!(
            name.as_str(),
            "System.Half" | "System.Int128" | "System.UInt128"
        ) {
            Some(("numeric-types", "Explicit managed Half/Int128/UInt128 values implement checked and unchecked arithmetic/conversion, parsing and formatting on strings and managed char/UTF-8 spans, integer bit/endian operations and selected static generic math. Half bit conversions preserve IEEE binary16 payloads. The 876-entry API catalog is a signature admission inventory, not a claim that every listed member is implemented. General user-defined/BigInteger numeric conversion negotiation, advanced Half transcendental functions, arbitrary culture formats and native/pinned layout remain incomplete."))
        } else if name == "System.Numerics.BigInteger" {
            Some((
                "big-integer",
                "Arbitrary-precision integer arithmetic, bitwise operations, selected conversions, parsing/formatting and number-theory operations are implemented. Floating output follows the explicit host BigIntegerFloatMode, not the target-framework label. Exact Decimal conversions, signed/unsigned managed byte spans with explicit byte order, character-span parsing/formatting and selected real UTF-8/default-interface parsing paths are implemented. Separate Half/Int128/UInt128 intrinsics provide the documented value, arithmetic, parsing/formatting and selected generic-math contracts. Remaining generic-math operations, arbitrary culture/custom formatting and the complete API surface are not implemented.",
            ))
        } else if name == "System.Decimal" {
            Some((
                "decimal",
                "Exact 96-bit Decimal arithmetic, comparison, rounding, GetBits, integer conversions and selected invariant parsing/formatting are implemented. CoreCLR 8 binary floating-point conversions, managed Int32-span bits, character/UTF-8 span parsing/formatting and boxed/constrained span formatting are implemented. Complete culture/custom formatting, the remaining generic-math operations and the complete API surface are not implemented.",
            ))
        } else if matches!(
            name.as_str(),
            "System.TimeSpan"
                | "System.DateTime"
                | "System.DateTimeOffset"
                | "System.Diagnostics.Stopwatch"
        ) {
            Some(("time", "Tick-based TimeSpan, DateTime, DateTimeOffset and monotonic Stopwatch have selected implemented APIs. The CoreCLR 8 profile includes selected string/span Parse/TryParse/ParseExact/TryParseExact overloads, culture providers, styles and format arrays; Unix local time conversion, ambiguous daylight identity, binary/file-time conversion and local formatting are implemented. The general parser grammar, optional non-Gregorian culture formatting, other host timezone backends and the complete API/version surface remain incomplete."))
        } else if name.starts_with("UnityEngine.") || name.starts_with("UnityEditor.") {
            Some(("unity-engine", "Engine operations require explicit host bindings; loading a Unity assembly does not supply the engine runtime."))
        } else if name.starts_with("System.Span`")
            || name.starts_with("System.ReadOnlySpan`")
            || name == "System.Runtime.CompilerServices.Unsafe"
        {
            Some(("unsafe-memory", "Selected array-backed Span/ReadOnlySpan operations are implemented. Arbitrary native memory, pointer-backed spans, stackalloc and full byref-like lifetime verification are not implemented."))
        } else {
            None
        };
        if let Some((category, coverage)) = requirement {
            add(category, coverage, name);
        }
    }
    for import in &assembly.impl_maps {
        add("native-interop", "Only the documented scalar/string/byref P/Invoke signatures are implemented. This preflight does not load libraries or check native symbols.", format!("{}!{} (metadata token 0x{:08x})", import.module_name, import.import_name, import.member));
    }
    for method in &assembly.methods {
        if method.impl_flags & 0x1000 != 0 {
            add(
                "internal-calls",
                "Internal calls require an implemented intrinsic or an explicit host binding.",
                format!("{}::{}", assembly.type_name(method.owner)?, method.name),
            );
        }
    }
    Ok(groups
        .into_iter()
        .map(|(category, (current_coverage, evidence))| ApiRequirement {
            category,
            current_coverage,
            evidence: evidence.into_iter().collect(),
        })
        .collect())
}

fn family_name(family: &FrameworkFamily) -> &'static str {
    match family {
        FrameworkFamily::NetFramework => "net-framework",
        FrameworkFamily::NetCoreApp => "net-core-app",
        FrameworkFamily::NetStandard => "net-standard-contract",
        FrameworkFamily::Silverlight => "silverlight",
        FrameworkFamily::Portable => "portable",
        FrameworkFamily::Unity => "unity",
        FrameworkFamily::Other => "other",
    }
}

fn identity_json(identity: &AssemblyIdentity) -> String {
    let token = identity.public_key_token.map(|token| {
        token
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    });
    format!("{{\"display_name\":{},\"name\":{},\"version\":[{},{},{},{}],\"culture\":{},\"public_key_token\":{},\"content_type\":{}}}",
        json(&identity.to_string()), json(&identity.name), identity.version[0], identity.version[1], identity.version[2], identity.version[3], json(&identity.culture), optional_json(token.as_deref()), identity.content_type)
}

fn comma(out: &mut String, index: usize) {
    if index != 0 {
        out.push(',');
    }
}
fn optional_json(value: Option<&str>) -> String {
    value.map(json).unwrap_or_else(|| "null".into())
}
fn json(value: &str) -> String {
    let mut out = String::from("\"");
    for character in value.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            character if character <= '\u{1f}' => {
                let _ = write!(out, "\\u{:04x}", character as u32);
            }
            character => out.push(character),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn json_escapes_control_data_without_losing_unicode() {
        assert_eq!(
            super::json("\"\\\n\t\r\u{0}\u{08}\u{0c}版本🦀"),
            "\"\\\"\\\\\\n\\t\\r\\u0000\\b\\f版本🦀\""
        );
    }
}
