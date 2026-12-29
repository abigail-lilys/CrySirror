# CrySirror .NET

The default library reads ECMA-335 metadata and evaluates constant initializers.
The `managed-runtime` Cargo feature adds `crysirror_dotnet::clr` for explicit
managed execution. Unity and CM3D2 metadata readers can use the default library
without linking the interpreter.

## Runtime source

The owner's three Downloads archives contain 56 numbered chunks of
`unity-clr-0.2.0-dev.36-runtime-source-stored.zip`. Reassembled size
5,870,040,768 bytes, SHA-256
`f25aa390a03a7f25ba56b6f3664b45e88eceeb102bb22b881ace00a81c1d9e5a`.
The Rust execution core, std-only CLI, target configuration and source notices
live in [clr](clr). The workspace builds the runtime with Rust 2024. Unity
Mono field signatures in the StandAloneSig table are retained as typed metadata.

The delivery's [progress](dev36/DEV36_PROGRESS.md), [open clauses](dev36/DEV36_NEXT_WORK.md) and archived `DEV36_SCOPE.json`
record 31 verified clauses and 131 open clauses in the original non-JIT scope.
These are the author's historical acceptance results. The full original test
corpus, reference toolchains, previous versions and compiled tools remain in
the download. The focused workspace suite uses the author's small managed test
assemblies and includes their C# sources.

## Interpreter

The portable interpreter is the default on every platform and the only
execution path on iOS. It decodes each
body once into a table of common instructions and runs them in one loop that
also enters and leaves managed frames. Every other instruction, and every
operand combination the loop does not recognize, runs through the complete
instruction implementation, which alone resolves metadata, initializes types
and raises errors about invalid programs.

Instructions with a metadata operand own an inline cache per method
instantiation. An entry records what the complete implementation already
resolved for that site: a field position, a prepared callee, up to four
receiver types with their targets, a host binding, or an intrinsic member
such as a `List<T>` index or a single-target delegate call. Registering a
host binding discards all entries. Accounting for steps, scheduling quanta
and collection safepoints is the same on both paths.

The [regression](clr/tests/inline_caches.rs) compares changing receivers,
exceptions, value types, indirect access and storage widths with Mono, also
under collection stress:

```sh
cargo test --release -p crysirror-clr --test inline_caches -- --include-ignored
```

## Native compilation of managed bodies

Native compilation is optional and off by default: its helpers do not use the
interpreter's inline caches and run object code more slowly. With
`CRYSIRROR_CLR_BASELINE=1`, game domains on macOS, Windows, Linux and Android
target ARM64 or x86-64 native code. The baseline compiler emits a control-flow
graph per method with calls to CLR helpers specialized by operation family.
Generic instantiations supply their own types. The scheduler manages calls,
returns, switches, exception handling and GC roots. Apple Silicon macOS
also has an LLVM optimizer for selected leaves and expression regions,
enabled separately with `CRYSIRROR_CLR_LLVM_CACHE=1`.

Each domain budgets 240 MiB for eager code and tables and 16 MiB for
methods compiled on first use. The latter cache evicts only idle mappings.
If neither path can compile a requested method, execution reports the
assembly and token. Native imports,
metadata, serialization and AssetBundle reads still need runtime services.

On Apple Silicon macOS the private disk cache stores code, operands and
continuation maps under a SHA-256 identity derived from the assembly and
code ABI. The loader authenticates the payload and checks instruction
templates and branch destinations. Publication stops at 512 MiB. A missing
cache or optimizer does not disable native baseline execution.

Use `CRYSIRROR_CLR_LLVM_REPORT=1` for counters. Set
`CRYSIRROR_CLR_LLVM_EAGER=0` to compile baseline methods on demand,
`CRYSIRROR_CLR_LLVM_CACHE=0` for a memory-only baseline, or an absolute path
to relocate the cache and enable LLVM.

## Embedded delegate callbacks

The game profile resolves generic and non-generic Marshal delegate conversions
through a domain-owned table. Opaque handles cannot enter arbitrary machine
code. The managed caller must keep its delegate alive for the entire period of
use. Host consumers root retained delegates explicitly. A callback created
with `Runtime::register_game_callback` is rooted until the domain is dropped.

## Portable DLL components

A game CLR domain resolves registered native imports using the caller's
ECMA-335 ImplMap library, entry point and signature. DLL names are compared
case-insensitively with an optional Windows suffix. Export names are exact.
`Runtime::register_native_component` installs additional Rust scalar exports
in one domain. The CLR also links validated IL2CPP import wrappers through
`Runtime::bind_component_i32`. The bundled libOni exports include `MakePhase`,
`GetGroupFromPhase`, `GetFlagsFromPhase` and `GetMaxSystemConcurrency`.
The processor count uses the host’s available parallelism for a Windows
processor group. Phase operations accept the original
32-bit enum parameter in the shipped Obi assembly. Other plugin functions
require their own implementations. The standalone CLR keeps its existing
native import policy.

## Managed base library

Standalone and embedded CLR domains share implementations for weak references,
conditional weak tables, reference tuples, packed bit arrays, Unicode
normalization and Base64. Both domains implement the classic `Nullable<T>`
value operations and `Nullable.Compare`, `Equals` and `GetUnderlyingType`.
The fixture checks boxing, missing values, the open generic type, and
comparison and equality supplied by a managed struct.
The embedded domain also dispatches managed arrays,
sorted collections, encodings, bit conversion, decimal arithmetic, TimeSpan,
GC controls and synchronous MemoryStream operations to the core runtime.
Intrinsic streams accept byte-span Read, Write, ReadExactly and ReadAtLeast
through the same storage and position as byte-array IO. MemoryStream's
TryGetBuffer returns an ArraySegment over the visible backing storage,
including its origin, or clears the output for hidden buffers.
Member signatures and host capabilities still determine which calls can run.

The intrinsic network value types include IPAddress, IPEndPoint, DnsEndPoint,
SocketAddress and WebUtility. They parse values in memory and never perform
name resolution or open sockets. The embedded Windows profile serializes
Windows socket headers. The standalone profile uses the platform layout for
IPv4 and IPv6.

The shared numeric parser accepts string, UTF-16 span and UTF-8 span input
for the fixed-width primitive integers, native integers, Single and Double.
The parser covers 204 public .NET 8 signatures. Embedded Mono can construct strings
from terminated or ranged UTF-16 data in CLR-tracked memory.

The heap is generational. Every mutable access path (`get_mut`,
`replace_data`, native mirror write-back) is a write barrier that adds an
old object to a remembered set. A minor collection marks only objects
allocated since the last collection, from the VM roots, registered roots and
remembered objects. It reclaims the unreachable ones and promotes the rest.
Weak targets, ephemeron entries, GC handles, pinned objects, finalizable
objects and loader-owned values survive a minor collection, so weak clearing
and finalization keep full-collection semantics. At interpreter safe points
a minor collection runs after 65,536 young objects or 64 MiB of young payload.
A full collection runs when the old generation doubled since the last full
one (objects, or payload from 256 MiB), and always for `GC.Collect`; GC
stress runs a minor then a full collection. Arrays of primitive or
reference-free value types (the runtime records element types as arrays are
created) are not traced, and reclaimed storage is freed on a worker thread
when native threads exist.

`CRYSIRROR_CLR_METHOD_PROFILE=<file>` records per-method call counts and
inclusive/self wall time of interpreted frames and writes the table, sorted
by self time, when the domain is dropped.

Hosts construct
and enumerate `Queue<T>`, `Stack<T>` and `HashSet<T>` through
`Runtime::new_collection`/`collection_values`, and DateTime/TimeSpan and
Version values through `new_time_value`/`time_value_parts`/
`datetime_utc_ticks` and `parse_version`/`version_string`.

The [managed fixture](tests/fixtures/ManagedFoundation.cs) exercises target
replacement and collection, weak table key removal, packed bits, endianness,
malformed Base64, UTF-8 fallback, Unicode normalization, tuple access,
overflow, ordered collection duplicates, overlapping array copies and stream
lifetime. The [CLR regression](clr/tests/managed_foundation.rs) executes the
same IL in both host profiles. It also checks that a rejected MemoryStream
allocation preserves the previous capacity. To exercise assembly identity
with installed Mono profile metadata as well, use a profile directory
containing `mscorlib.dll`, `System.dll` and `System.Core.dll`.

```sh
CLR_REFERENCE_PROFILE=/path/to/mono/4.5 cargo test --release -p crysirror-clr --test managed_foundation -- --include-ignored
```

The [sequence and exception fixture](tests/fixtures/ManagedSequences.cs)
compares lazy and indexed iteration, disposal on early return and on a
throwing callback, grouping, joins, aggregation and sequence ordering.
It also exercises the integer compare/exchange used by compiled C# iterators,
bitwise floating-point compare/exchange, volatile storage, and exception
messages and chains. The [runner](clr/tests/managed_sequences.rs) invokes
the same assembly in both CLR modes, under GC stress, and with installed
Mono framework metadata. Its CIL references 39 distinct Enumerable overloads
across 34 operator names and 13 Interlocked overloads. These counts describe
the fixture. It can be run alongside the foundation suite by
adding `--test managed_sequences` before `--` in the command above.

## Execution

```sh
cargo build --release -p crysirror-clr --bin crysirror-clr
target/release/crysirror-clr inspect path/to/Managed/Assembly-CSharp.dll
target/release/crysirror-clr invoke path/to/Managed/Assembly-CSharp.dll --no-probe TYPE STATIC_METHOD
cargo test --release -p crysirror-dotnet --features managed-runtime
```

The CLR CLI operates on local files. The Unity managed-domain command accepts
an installed `*_Data` directory, including an `smb://` or `nfs://` source
through CrySirror's read-only network providers. With no method argument it
prepares the dependency graph. With an explicit static method it executes that
method in the local interpreter. The command uses the assembly's IL and
accepts integer method arguments.

```sh
cargo build --release -p crysirror-unity --features managed-cli --bin crysirror-unity-managed
target/release/crysirror-unity-managed path/to/Game_Data
target/release/crysirror-unity-managed path/to/Game_Data Namespace.Type Method 1 2
```

For an engine session, enable
`crysirror-unity/managed-runtime` and call
`crysirror_unity::managed_runtime::load_script_domain` on an asset worker with
the game's scoped opener. It loads IL and resolves exact assembly identities
within the selected Managed directory. The host supplies resource limits and
drives execution. `unity::TestHost` binds the original project's fixture only.
Running a player scene also requires object deserialization, lifecycle dispatch
and UnityEngine native bindings. For supported IL2CPP methods the
[independent Rust frontend](../crysirror-il2cpp/README.md) translates the installed native body and registers checked CIL
with `Runtime::define_scalar_il`. These methods execute through regular
`Runtime::invoke` and remain private to the guest domain.

## Workspace verification

On macOS arm64, the release build passed the two metadata tests, eight dev36
Unity bridge tests and two scoped assembly-loader tests. In the installed
Unity 2018.2.21f1 AI-Syoujyo Data folder, the managed-domain command loaded
80 assemblies and invoked the original `AIProject.MathExtension.IsInsideRange`
method. Arguments `5 2 7` returned 1 and `8 2 7` returned 0.
The scope here is execution of a real game method, before scene startup.

A loopback NFSv3 export containing the author's two generated fixture DLLs
returned 579 from `Fixtures.UnityCases.RunManagedOnly` through the same binary.
The temporary SMB test servers did not complete negotiation or authentication
with the existing SMB client. A read from an actual SMB game share remains
unverified. Windows x64 passed a release cross-check of the managed-runtime
library; execution was tested on macOS only.
