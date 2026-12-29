# crysirror-il2cpp

CrySirror's adopted IL2CPP frontend is written in Rust. It reads the game's
global metadata and original Windows i386 PE32 or AMD64 PE32+ image. The default feature set
only reads metadata. The `runtime` feature enables registration lookup, method
translation and execution through the workspace CLR.

`LoadedModule::load(metadata, image)` owns both files for the life of a
session. It identifies the v27, v29 or v31 metadata layout, checks the PE and
recovers the native type registration. Calling a static method by assembly
and name or assembly and MethodDef token looks up its signature and code
pointer. The first invocation translates its supported reachable paths to CIL.
Subsequent invocations reuse the compiled method and the module's mutable
state. Two loaded modules have independent CLR domains and field caches.

On Apple Silicon macOS, `CRYSIRROR_CLR_LLVM_CACHE=1` recompiles eligible hot
integer expressions through LLVM, including both lifted IL2CPP and managed
assemblies. It is off by default. The private cache is
`$HOME/Library/Caches/CrySirror/llvm-v1`; specify an absolute private host
directory outside guest mounts instead of `1` to relocate it. Set
`CRYSIRROR_CLR_LLVM_REPORT=1` for per-domain counters at shutdown.
Missing developer tools, unavailable executable mappings or an unusable
cache root leave the interpreter in control. Original PE and metadata
loading, linking, and method validation still run on a cache hit. See the
cache contract and measurements.

For the Unity 2021.3 AMD64 player with a wrapped v29 table directory, the
loader identifies the reader in the supplied PE and interprets its directory
in memory. It validates ranges, record widths and the four corlib type
registrations before linking methods. Both the native image and its matching
metadata are required. This profile uses the same method and field tables as
the standard loader.

The scalar frontend translates register arithmetic, cdecl or Windows x64
argument passing, selected stack loads and stores, forward comparisons,
image-byte guards and direct calls across the image's registered managed
assemblies. The target must identify a unique method. The x86 decoder tracks
ESP, EBP, locals and callee-saved
registers. The AMD64 decoder accounts for home space and register saves.
The CLR owns each translated method and its image bytes across calls.
Reads of an undefined value, overlapping instruction boundaries and writes
to read-only sections fail during translation.

On v27 AMD64, the runtime also recognizes the generated static-delegate
publication sequence. It resolves TypeInfo, MethodDef and closed MethodRef
usages using the loaded registration. Ordinary translated calls to the verified
metadata helper publish their slot through a domain-local CLR action on the
executed branch. The generated Burst path validates the generic delegate types
and stores strong references to the original method targets in the domain.
The portable runtime selects Burst's managed fallback using the original
disable-compilation option. Generated direct-call initializers run each class
constructor against its registered target and assign its deferred pointer
field according to that option. Calling arbitrary published delegate targets,
general instance method dispatch, virtual calls, exception handling and Unity
native methods have separate execution requirements.

In the Unity 2020.3 AMD64 profile, class loads resolve to domain-local
metadata identities. The translator follows validated class initialization
guards and checks scalar static field offsets, types and widths against the
registration. A static constructor runs once on first guarded access. A
recursive call within the same constructor can see the current state and
a failed constructor retains its failure. Separate players have separate
managed fields and class initialization state. The v27 literal initializer
resolves length-delimited UTF-8 entries to rooted CLR strings with UTF-16
code units and reuses each installation literal's identity within its domain.

For 64-bit static copies the v27 AMD64 frontend checks the live field
layout. It supports signed and unsigned 64-bit fields and inline values
whose entire payload is one such field. This includes the ticks in
`TimeSpan` and excludes aggregates and managed references of the same size.
It preserves all 64 bits through immediate stores, field copies and scalar
XMM/GPR transfers from backed read-only image constants.

For constant finite arguments to the v27 mscorlib
`TimeSpan.FromMilliseconds(double)`, the frontend checks the wrapper, the
nested `Interval` implementation, its NaN predicate and the installed
rounding constants. It executes both original metadata and class guards
before publishing the 64-bit tick result. This path includes
`BitConverter.IsLittleEndian` and `Double.NegativeZero` initialization.
Dynamic floating-point arguments and managed exception construction for
invalid intervals still require support.

The same profile reads the Regex default timeout from its live CLR
AppDomain. A missing value selects the constructor's fallback field.
A boxed TimeSpan is accepted for the infinite sentinel or the positive
range through MaximumMatchTimeout. Range and type failures use their
original exception constructors and the installed diagnostic text.

For v27 Windows AMD64, a direct call to the registered instance overload
`Regex(string, RegexOptions)` constructs a rooted regex in the shared Rust CLR
using the original class's default timeout. The guest retains its own receiver,
pattern, options, timeout and capture count. `Regex.IsMatch(string)` uses that
same compiled pattern. The guest can observe the compiled option bit. The Rust CLR executes
the pattern with its existing matcher. Other instance overloads and direct accesses to the regex runner's
private reference fields are outside this bridge.

For v27 Win64, the reference-shared `HashSet<string>()` and `Add(string)`
calls resolve their MethodSpec against the receiver's closed type. The class
generic context selects the default equality comparer, the comparer constructor
and the insertion method. The shared Rust CLR retains the comparer and set
contents. The guest receives the insertion result and observes the original
count, last-used index, free-list sentinel and modification count. Direct
access to the native hash-table buckets requires an additional storage binding.

The v27 AMD64 lifter can also compile ordinary, direct instance constructors
with an authenticated receiver and zero arguments or one exact reference-class
argument. Immediate byte and 32-bit integer writes check the declared
instance field. Inline primitive `Nullable<T>` storage follows the closed
element width and the installed sequential layout.

The same profile supports allocation of ordinary, verified reference-class
layouts. Objects have domain-owned identities, zero-initialized instance
fields and GC roots. Their references can be stored in compatible instance
and static fields. A checked `Array.Empty<T>` call returns one shared empty
vector per closed reference element type per domain. The verified
`il2cpp_array_new_specific` call creates a fresh zero-based reference
array, including for length zero. Element writes use the allocated array's
runtime element type for covariance checks. Generated element accesses
check bounds and retain references in traced CLR array storage. The
allocation table retains published objects until domain teardown and
enforces per-domain count and memory limits. For array-backed inputs,
the v27 System.Core bridge validates the closed `Enumerable.Concat<T>`
and `ToArray<T>` method registrations. Enumeration sees mutations made
before materialization and returns a separate array in source order.

For the Unity 2020.3 HDRP startup path the domain keeps the active render
pipeline object, subsystem class map and registered XR displays. The Unity
adapter supplies the pipeline selected by the player's serialized settings.
The v27 AMD64 frontend checks the generated initializer and its call targets
before applying the original display settings. The desktop host currently
starts with an empty XR display registry.

Original-installation tests cover Unity 2020.3 v27 and Unity 6 v31.
Validation and commands


For the verified v29 Windows AMD64 P/Invoke wrapper layouts, the loader
checks the native resolver call, library and symbol, cache, original parameter
and return types, and the forwarding instructions. It links signed 32-bit
scalar imports with zero to two parameters through the same Rust components
used by the Mono game CLR. A signed Int32-backed guest enum is accepted after
checking its original declaration. Unregistered exports remain unresolved.
