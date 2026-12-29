# Engine onboarding

[ADR 0102](adr/0102-engine-adoption-and-runtime-integration.md) defines two
accepted modes. This guide describes what an engine integration needs.

## Find the relevant contract

Start with the [Engine Wiki](wiki/README.md) for an existing adapter. For an
unfamiliar game, identify the edition and build from the installation.

| Changing | Read |
| --- | --- |
| Native calls, opcodes or profiles | [Native API references](native-api/README.md) |
| Shared API declarations | [API compatibility and regeneration](api/README.md) |
| Archive formats or asset transforms | [Resources](RESOURCES.md) |
| Remote game sources | [Network storage](NETWORK_STORAGE.md) |
| Memory or resource lifetime | [Memory management](MEMORY_MANAGEMENT.md) |
| Original save and restore lifecycle | [Staged restore](adr/0099-staged-original-save-restore.md) |
| Platform packaging and build boundaries | [Native packaging](NATIVE_PACKAGING.md) |

Use matching official material where it exists, then the shipped program and
data for undocumented behavior. Old notes and unofficial ports are leads.
Record the exact disagreement and distinguish an intentional compatibility
extension from behavior of the original. Keep original assets and private
analysis data out of the repository.

## Choose and record the boundary

| Question | `adopt` | `integrated` |
| --- | --- | --- |
| Starting point | New implementation from reviewed native evidence, or maintainable original VM/parser source | Existing runtime behind a workspace adapter |
| VM policy | Original opcodes, values, syscalls, waits and saves | Original runtime semantics and session policy |
| Rendering/text/UI/effects | Shared CrySirror capabilities with thin native mappings | Native composition may remain internal; declared frame output goes to the host |
| Audio | Shared engine decoding/mixing/channel capabilities | Native audio may remain internal; declared PCM output goes to managed engine audio |
| Window/event loop/devices | CrySirror host | CrySirror host |
| Completion claim | Which shared capabilities and native semantics are implemented | Which runtime/host/output/platform contracts are connected |

Put the mode in the crate README, with entry points, native profile, mounts,
writable namespace, encoding policy and remaining limitations. Source
availability alone does not choose a mode. Continue an existing engine's mode
unless the task explicitly changes it; default new unclassified work to `adopt`.
Do not turn a difficult syscall into an undeclared runtime fallback.

## Adopt and reverse implementation

Start native engine work by establishing the supported ABI profiles, version
and architecture differences, and evidence used to select them. Use stable
profile IDs and record binary/source identities as provenance. Share a
profile across releases where their contracts are compatible. Keep distinct
encodings or semantics behind explicit versioned profiles. Then recover and
document opcode, operand, syscall and subselector semantics and map the
reviewed contracts to existing capabilities. Assess API compatibility
before extending shared services. Integrated engines retain their complete dispatch
catalogues and host seam while following the same contract-first analysis.

Inspect complete relevant dispatchers and helper/lifecycle bodies at the
recorded source revision or binary digest. Reuse existing evidence when its
identity and scope still match. Follow state writes, error branches and
subselectors before implementing hooks; fixing the first failing call does not
establish surrounding semantics.

Keep original opcode/value/resource/wait/save behavior in the VM. Extract
generic image, glyph/layout, composition, UI, effect and audio mechanisms into
shared crates. Original slot bytes and CrySirror snapshots require separate
restoration policy; native memory layouts are not portable framework saves.

Maintain an inventory near the implementation: opcode IDs, syscall IDs,
subselectors, original no-ops, implemented/unsupported paths and unknown
denominators. Complete integration requires reverse evidence and implementation
for every operation in each supported profile, including ones absent from
sample games. Cover valid operand forms, returns, waits, failure branches
and dependencies. Evidence-backed aliases, no-ops and reserved entries retain
their original behavior. Report unresolved and partial entries as open until
their contracts are covered. Measure game exercise coverage separately.

Partial implementations are allowed. Mark what is still missing with a short
comment at the code (what is missing and what completes it), and list the
engine's unimplemented items on its [wiki page](wiki/README.md). Do not keep a
separate debt or adjudication ledger.

Present the inventory as a readable API table: native API/opcode, purpose,
profile, corresponding CrySirror API, connected behavior and remaining gap.
Keep implementation history out of that table.
Use the [opcode and syscall lists](native-api/README.md) as the entry point.

Each developer reference must include:

| Section | Required information |
| --- | --- |
| ABI | Native profile/version, complete command identity, operand/value forms and PC units. |
| Execution | Argument/result ownership, return/branch behavior, pending work, waits and error/default paths. |
| Shared services | Native operation family, corresponding CrySirror service and completion boundary. |
| Implementation tables | Opcode/syscall/export IDs or names, purpose, source implementation, argument guards and explicit gaps. |
| Dynamic dispatch | Receiver/class/module scope, overloads, conditional ranges, aliases, registration loops and caller-defined namespaces. |
| Provenance | Source and binary identities. Unknown native totals remain explicit. |

Maintain the ABI/service contract above each reference's generated marker.
Regenerate source tables after dispatch changes. Preserve full guards and
fallbacks; an allowlist is not an implementation and a registered callback that
returns an error is unsupported. Keep proven native no-ops distinct from empty
handlers. Replace obsolete summaries when consolidating documentation, repair
their incoming links and retain source provenance, licence notices and native
findings beside the code. Current reference material must not depend on a
handoff log.

Preserve user originals and keep derived outputs private and ignored.

## Integrated runtime contracts

Maintain the adapter in the workspace, with a documented host seam.
The [four desktop integrations](INTEGRATED_ENGINES.md) use upstream embedded
libraries pinned by Cargo.lock. Retain platform ports inside workspace crates. Remove standalone launcher/device ownership from the default integration
path. Define these contracts at that seam:

| Area | Required contract |
| --- | --- |
| Session/lifecycle | One mutable owner; startup failure, readiness, cancellation, pause/resume, restart and shutdown. Workers retire before resources disappear; no unbounded process-global game state. |
| Graphics | Native canvas, format, dimensions, stride, alpha/color space, dirty/full-frame policy, ownership and memory/queue bounds. Retain frames through presentation completion. Resize presentation independently of native game resolution. |
| GPU path | Supported backend/device identity, synchronization and loss/recreation behavior. Native renderer code stays outside core/compat. Readback or device interop is an explicit path with measured costs. |
| Audio | PCM format/rate/channels, timestamps and clock owner; bounded queue/backpressure, underrun/EOF, pause, flush, seek, drain and teardown. Use managed output; do not open a second device or feed audio through two mixers. |
| A/V scheduling | Advance the native clock once per admitted tick; specify audio/presentation deadlines. Loading waits, skipped presentation, mute and suspended views must not advance the VM twice. |
| Input/UI | Original-canvas coordinates, press/release, focus, repeat and modal ownership; explicit touch mapping and host dialog/menu behavior. |
| Resources/NLS | Scoped bounded readers and writable storage, seek/read-at providers, encoding, archive priority, case policy and dependent resources. Do not require every provider to become an OS path. |
| Saves | Original-save and framework-snapshot support separately; reconstruct pending resources, audio, motion and input before publishing the restored session. |

Opaque native frames/audio are permitted for this mode; they do not count as
newly extracted shared APIs. Unsupported output paths fail before boot or at the actual
operation; they cannot silently become ignored commands.

The default integrated player must use GPU composition. CPU asset decoding and
glyph rasterization are separate from full-screen composition. Uploading a
CPU-composed screen is not GPU composition. Record existing CPU composition or
per-frame GPU readback as integration work in the version/change table.

## Platform capability matrix

Use the [memory contract](MEMORY_MANAGEMENT.md) and source-specific
[PS Vita](../platform/psv/PLATFORM.md) / [Switch](../platform/switch/PLATFORM.md)
notes for memory domains, shader/backend limitations and completion ownership.
Maintain one table in the adapter README for targets affected by the task,
including unimplemented targets as explicit gaps.

| Target | Review separately |
| --- | --- |
| Windows / Linux / macOS | Build/link dependencies, storage, winit lifecycle, GPU backend, audio output, dialogs, encoding and save locations. One OS does not validate the other two. |
| iOS / Android | Native packaging, view generations, touch, suspend/audio interruption, surface/device replacement, storage permissions and process-death/save policy. Keep desktop dialogs/winit assumptions outside portable runtime code. |
| Browser | wasm dependencies, injected resources, asynchronous reads, workers/atomics, audio activation and GPU/readback limits. Native threads, local paths and dynamic libraries do not automatically translate. |
| Vita / Switch | Native GXM/deko3d rendering, audio, storage and task backends. No desktop GL/wgpu/window assumption or desktop RT guarantee. |

An initial scoped implementation need not claim every target. Keep platform
code behind host/backend boundaries so missing services can be connected
deliberately. Record real canvas, memory, codec, thread and rendering limits.

## Documentation ownership

Integrated crates record upstream revisions and host changes in
`UPSTREAM.md`. Adopted VMs and shared
components use source comments, `SOURCE.json` or focused `SOURCE_NOTES.md` for
native findings and attribution; they do not maintain an `UPSTREAM.md`.

For integrated engines, maintain a concise upstream-version and local-change
table in [the integration reference](INTEGRATED_ENGINES.md). Record the complete
base commit, later selected imports and files changed for the host. State the
actual default rendering path: GPU composition, CPU composition or GPU readback.
Do not describe
uploading a CPU-composed screen as GPU composition.

| Location | Maintained content |
| --- | --- |
| Adapter `README.md` | Current mode, module entry points, launch/configuration, host contracts, platform matrix and actual gaps. |
| `SOURCE.json`, licence/notice files | Source URL/revision/digest, provenance, adopted parts and local changes; no invented pins or proprietary payloads. |
| Source comments / focused module notes | Native call/field mappings, original no-op evidence, assumptions and unresolved branches beside their implementation. |
| Shared API reference / ADR / guide | Public contracts, architectural decisions and user-facing operation. Regenerate docs/api and its fingerprint log when the public API changes. |

Use the [Engine Wiki](wiki/README.md) to route readers to the owning crate,
native reference and known gaps. Keep each fact in its owning document
rather than restating it in a global log. Remove contradicted current claims,
repair links when retiring a document, and preserve provenance and licences.

## Verification

Use local release checks appropriate to the changed boundary. Do not add superficial tests, run unrelated whole-workspace
regressions or create debug artifacts. For a new
risky semantic/output boundary, choose the smallest check capable of exposing
an incorrect state transition or lifetime; existing fixtures may suffice.
