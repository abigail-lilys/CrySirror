# Desktop architecture and data ownership

Engine onboarding follows [ADR 0102](adr/0102-engine-adoption-and-runtime-integration.md).
`adopt` VMs translate native operations into shared APIs and engine-owned state.
`integrated` runtimes may retain native composition/mixing and publish bounded
frames/PCM through CrySirror-owned host services. Siglus, BGI, Softpal, RFVP and CMVS use this mode;
their native state stays on a session owner worker, with event loops and output
devices owned by the host. Other current adapters retain their `adopt` boundary
unless explicitly migrated. See [the onboarding contracts](ENGINE_ONBOARDING.md)
for documentation, output, lifecycle and platform requirements.

Dated source/validation sections below describe their recorded profiles. Consult
[the documentation index](README.md), [Engine Wiki](wiki/README.md) and dated
validation reports when reviewing later implementation changes.

## Modules

| Crate | Role |
|---|---|
| crysirror-io | Shared capability read-at to standard I/O cursor; no codecs or device dependencies |
| crysirror-core | no_std + alloc service contracts, logical state, save envelope, VM port |
| crysirror-compat | Legacy path/behavior profiles and command translation boundary |
| crysirror-host | Original in-memory reference host for contract tests |
| crysirror-cli | Original schema-1 replay CLI, binary crysirror-contract |
| crysirror-runtime | Schema-2 data, capability VFS/assets, factories, scheduler, snapshots |
| crysirror-image | Shared safe CPU surfaces, content/extension decoder registry, scoped dependency/key contexts and bitmap operations; explicit native pixel-math profiles |
| crysirror-resource | CPU archive/file/audio contracts, bounded decode tasks and streams, transform/key/companion capabilities, WAVE containers and VFS mounts |
| crysirror-formats-arc | GPL Rust format plugins, linked by the desktop; pinned arc_unpacker inventory and variants are recorded in the resource support ledgers; explicit partial-format ledger (ADR 0065) |
| crysirror-physics | Persistent Rapier 3D CPU backend; rigid bodies, CCD, joints, queries, event queues and scoped handles (ADR 0045) |
| crysirror-wgpu | GPU uploads, clipped/blended 2D/text, extracted dynamic 3D and readback |
| crysirror-gamepad | Shared controller event types and optional asynchronous desktop discovery, mapping and hotplug |
| crysirror-input-settings | Per-device ActionMap profiles, capture/conflicts and atomic persistence; separate AppKit, Win32 and GTK host widgets |
| crysirror-desktop | winit lifecycle/input, audio sink, CLI and persistent state location |
| crysirror-author | Optional Oxc TS/JS compiler + Boa offline project builder; no player dependency |
| crysirror-siglus | Native G00 resource frontend and metadata policies; default complete runtime lives in crysirror-siglus-integrated |
| crysirror-acoustics | Device-free acoustic meshes/materials, default Parry and optional obvhs BVH2, volume visibility/direct propagation and SOFA/HRIR resources with worker-prepared convolution, standalone FunDSP late-reverb DSP, and worker-prepared first-order image-source paths/sparse echoes (ADR 0067/0068/0073/0074/0075) |
| crysirror-audio | Engine voice scheduling/buses, shared canonical SceneState bridge, worker-owned buffered decoders, exact seek completion and client reverb bus sends/returns; worker-owned final DSP and PcmOutput lifecycle, optional CPAL and compatibility rodio output |
| crysirror-text | Engine CPU fonts, shaping/bidi, rich layout/ruby/vertical text, fixed-cell layout, synchronous font-resource measurement handles, reveal and CPU SDF data |
| crysirror-scene | Safe CPU World/Layer/UI state, migrated input/animation/projection, transactional mutations and frame extraction |
| crysirror-reallive | Original RealLive bytecode VM and thin semantic/syscall adapter; retained Canvas/Layer/GlyphRun/UI and engine audio/Media services, no hosted renderer |
| crysirror-krkr | KiriKiri adapter, linked by the desktop: CrySirror TJS2 VM (crysirror-tjs2) and KAG parser (crysirror-kag), with native KAG3 classes mapped onto shared Layer/Canvas/Text/UI/audio/clock/storage (ADR 0053/0088) |
| crysirror-avg32 | xmoezzz's AVG32 interpreter maintained in the workspace running installed games; PDT raster on shared `crysirror_image::avg32`, text/menus as engine GlyphRun/solid layers, audio channels, storage and save mount (ADR 0095) |
| crysirror-rfvp-vm | First-class HCB interpreter and native syscall/primitive/wait/save policy; per-instance globals, shared text/font/image kernels, no original software renderer/mixer or private pixel-storage implementation |
| crysirror-codec-{omv,theora,mpeg,wmv,emote} | First-class CPU format/codec libraries used by shared Video/Puppet services; no original standalone players, windows or renderers |
| crysirror-rfvp | Preserved extraction adapter over shared image/text/mesh/audio services; not registered by the default desktop |
| crysirror-rfvp-native / crysirror-rfvp-integrated | Complete maintained RFVP native modules with original software composition and mixing; the `rfvp` session worker publishes RGBA/PCM through host services, with scoped streaming resources and optional NFS/SMB |
| crysirror-cmvs-native / crysirror-cmvs-integrated | Complete maintained CMVS/CVNS native runtime (imported from `Shizuku-in/cmvs-rs`, MIT OR Apache-2.0); the `cmvs` session worker publishes offscreen wgpu/CPU RGBA frames and pull-mode 48 kHz PCM over scoped `ClientStorage` (local, NFS, SMB), plus Switch deko3d and Vita GXM console sessions |
| crysirror-cmvs | Preserved CMVS capability-extraction adapter over shared engine services; not registered by the default desktop player |
| crysirror-bgi-integrated | Complete BGI implementation in one workspace crate; session worker publishes native frames and PCM through CrySirror, which owns the window/input/output devices |
| crysirror-softpal | Complete SoftPAL implementation in one workspace crate; original asset/script/VM modules and native saves, session worker with frame/PCM output |
| crysirror-bgi-vm / crysirror-bgi | Preserved capability-extraction implementation; not registered by the default desktop player |
| crysirror-nscripter | GPL-2.0-or-later native text-script interpreter, linked by the desktop; shared Layer/GlyphRun/UI, resource workers, audio and cyclic XOR; no ONScripter runtime or renderer linked |
| crysirror-circus | First-class bounded DC4PH MES native interpreter and semantic/resource/wait adapter for ABI0xabb6; shared Image/Layer/UI/Audio/VFX own presentation. Bounded original save/checkpoint/restore paths exist; the `0xAAB6` profile has parser/dispatch coverage, not full-game verification |
| crysirror-catsystem2 | First-class original KCS v2 and FES semantic/resource/wait policy; shared scoped INT/HG3/Image/Canvas/Layer/Input/Audio workers, real KCS pose/root completion and reviewed module/resource guards. Remaining native classes, complete CST/dialogue/input and original saves remain incomplete |
| crysirror-qlie | First-class native `.s` interpreter and FilePack/ABMP resource policy over shared image, text, UI, audio and media services; remaining profiles are documented in the adapter crate |
| crysirror-siglus-integrated | Complete maintained Siglus VM/assets/renderer/runtime modules; a session worker publishes opaque frames and native mixed PCM through CrySirror. The player registers this as `siglus` |
| crysirror-siglus-vm | Preserved capability-extraction VM for explicit reference consumers, including the plain TEXT/NAME profile (ADR 0061); not registered by the default player |
| crysirror-engine | Unity-style public API: reflective classes/objects, App lifecycle, behaviours, plugins, ScriptHost contract (ADR 0004/0005) |
| crysirror-script-js | Default JS/TS script host (Boa + Oxc) bound to the class registry; always linked by the desktop binary (ADR 0005) |
| crysirror-asset | Device-free importers; glTF 2.0/GLB/VRM, binary FBX and PMX (converted to GLB in memory) into world entities and PBR models (ADR 0007, 0054) |

Layering for engine users (ADR 0004): `App` (crysirror-engine) owns a `Runtime`
and drives it from lifecycle hooks. Rust behaviours, the JS/TS host and future
tools reach every service through one class registry. Native VMs stay
`VmAdapter` peers inside the runtime and appear as `Client` objects. Filesystem
providers mount per client (ADR 0006). Decisions and the requirement backlog
are in [docs/adr](adr/README.md).

The core depends on `serde` with alloc support and default features disabled;
it remains safe `no_std + alloc`. Runtime can execute traces without
creating a window/device. The renderer depends on the shared runtime's asset
store and scene description, not on original engine VM internals. The desktop
frontend alone creates windows and surfaces.

Offline native scene frontends translate title-specific formats into glTF/PNG
and shared project data. Generic bounded topology decoding lives in
crysirror-asset::indices; DDS decoding lives in crysirror-image. Both are safe CPU
code. Client systems can initialize `environment` data through the existing
validated World command; project cameras and scene entities need no JS/TS boot
script. Native bind/animation semantics remain the importer's responsibility.

[ENGINE_SYSTEMS.md](ENGINE_SYSTEMS.md) is the engine-first ownership specification
for Audio/SFX, Text, UI, Layer and World. Audio/text implementations now live in
engine crates. CPU font resources belong to Runtime Assets; desktop and wgpu
only connect the services to lifecycle and output. World/Layer/UI now execute in
crysirror-scene and are installed, ticked, extracted and saved by Runtime.

The modern 3D product direction and data/VM/optional-script ownership decisions
are in [ADR 0002](adr/0002-modern-engine-and-optional-typescript.md). The executed
TS/JS authoring profile is documented in [AUTHORING.md](AUTHORING.md). The offline `crysirror-author` recipe tool is separate from the runtime
`crysirror-script-js` host. The desktop links Boa/Oxc gameplay scripting and
drives init/start/fixed/update/late-update callbacks through the engine App.
Data-only projects need no script evaluation, while ClientSpec.systems owns
dynamic World/Layer/UI declarations. Original native VMs remain independent.

Shared runtime and renderer
code dispatches through image services; it does not own G00 layout or VM policy.

## Canonical state

[ADR 0066](adr/0066-awaitable-services-and-native-plugin-facades.md) adds bounded
Text/Resources/Save preparation and JS/TS Promise subscriptions. CPU/I/O workers
own immutable inputs/results; the engine owner publishes surfaces and atomically
commits prepared saves. Native VM checkpoints remain ordered. Shared UI menus
own their logical trees, input and paint; native MenuItem handles are adapters.
See [ASYNC_SERVICES](ASYNC_SERVICES.md) for ticket lifetime and migration rules.

Shared retained service state is logical: namespaced IDs, asset paths, text,
rectangles, tint and voice settings. One `(ClientId, local_id)` pair identifies
a visual or voice. Each client has a capability directory under the asset root;
project fonts use a separate namespace. A relative symlink cannot intentionally
route a client's asset read into another client's root through this API.

Per-client save/cache roots use adapter and game identity. Two instances of the
same adapter/game intentionally see that game's persistent storage. Object and
asset cache identities are instance-scoped. No arbitrary native Rust module is
sandboxed by these conventions: linked code remains trusted.

Installed-game launch lives in the desktop detection/launch modules. A named
boot worker inspects bounded content evidence through the shared Resource
`sniff::FileDetector` (immutable embedded pure-Rust magic rules), then native
metadata/archive parsers select the actual profile. MIME detection does not
establish decoder or VM compatibility. The owner consumes the completed plan
before VM execution. Typed Resources indexing jobs prepare archives on engine
workers, and owner publication installs client-scoped mounts before startup.
This boot fence currently waits before creating the window; it is not a claim
of an interactive asynchronous loading screen. No bootstrap script is needed.

The engine retains menu trees, checked/radio state and activation events.
Desktop presenters mirror menu bars into AppKit on macOS and HWND menus on
Windows; Linux currently uses the engine fallback. Native callbacks validate
owner/item identity and activate that same retained model. Headless captures
omit OS menu bars, and cannot verify physical OS menu clicks. Native window
requests remain logical state; the desktop's default title-bar preference is
applied separately, including after state restoration.

Project.scene3d provides a base camera/mesh scene. ClientSpec.systems adds a
dynamic typed World, retained Layer and UI. They live in EngineSystems, separate
from the old SceneState command enum. `Require3d` in that old contract still
rejects unsupported legacy service access. Rapier physics/character control, glTF skins/animation and gameplay systems are
covered by ADR 0012/0014. There is no general query ECS or implicit native-VM
translation.

## Scheduling and input

The desktop converts physical window input to logical canvas coordinates and
an InputFrame. Runtime routes retained UI first (consuming owned button input),
updates World on fixed 16 ms steps independently of VM halt, advances its
millisecond clock and calls each VM
with an instruction budget. The data VM batches service operations until a
wait, halt or budget boundary. Failed batch submission leaves its PC unchanged.
One input edge cannot pass two sequential waits in the same VM tick.

Service batches are atomic at the SceneState boundary. A complete frame across
multiple independently executing VMs is **not** a global transaction. A fatal
VM error terminates the current host run rather than claiming complete rollback
of earlier sessions or filesystem writes. Resource acquisition and decode
failures are not VM errors: adapters degrade the owning object locally (an
empty image slot, a silent voice, a stopped movie, the font's missing-glyph
box), log the gap once and retain it in VM diagnostics; shared media failures
fail only their own resource slot. Unsupported VM/script semantics remain
fatal and visible.

## Rendering

wgpu owns the GPU pipelines and caches; it is independent of winit. Desktop
owns the event loop/window. The PBR raster path imports glTF, shades in linear
HDR with IBL and cascaded sun shadows, and applies SSAO, TAA, bloom and tonemap.
Shared retained Layer/UI/Text overlays composite afterward. Readback produces
RGBA8 sRGB PNGs through the same renderer used for desktop frames.

Material data lives in safe CPU `crysirror-scene::material`, shared by projects,
Rust commands, `Entity.setMaterial`, snapshots and importers. String texture paths
are client-scoped; model materials use logical image indices. Opaque/mask and
transparent draws have separate depth/shadow policies. Sorted alpha/additive/
premultiplied draws composite against read-only opaque depth **after opaque TAA
and before bloom/tonemap**, without depth writes or shadow casting. Unlit,
independent opacity, shared UV0 transforms and soft depth intersections are
engine features. A versioned engine-owned glTF extras envelope carries those
fields from external importers. Source-specific material conversion stays in
tools/profiles. See ADR 0015 for the contract and measured behavior; center
sorting, single-sample transparency and source shader approximations remain limits.

Preset/custom shader effects extend that shared material data (ADR 0016).
WGSL source is a separate client code asset; projects/saves retain a path and
parameters. ABI v1 supplies surface inputs and accepts color/opacity, emission
and PBR factors. Color/depth/shadow variants run the same hook. Naga validates
all assembled stages on the CPU; renderer pipeline errors carry source context.
The shader-check CLI and MCP shader_validate do not create a GPU. Custom modules
cannot declare entry points or global resource bindings. Vertex/post/compute
replacement, hot reload and global/volumetric fog remain outside this interface.

The optional compute-raytrace path traces primary and directional shadow rays
against the extracted transformed triangles and composites the same overlays afterward.
Native hardware ray queries are a separate capability, negotiated through actual
Vulkan/DX12/Metal adapter features and limits (ADR 0051). The renderer builds
BLAS/TLAS for opaque triangles and offers simple primary/hard-shadow rays or
hybrid PBR sun visibility. PBR uses the same world transforms, current skin pose
and material ownership; immutable CPU snapshots are prepared on bounded workers.
The AO/visibility texture preserves the existing material binding budget.
Changed positions rebuild the AS, material metadata updates do not, and removed
geometry clears it. Only successful submission commits the cache build state.
Since ADR 0055 BLAS read the renderer's own GPU vertex/index streams, skinned/morphed instances own GPU-skinned dynamic BLAS, MASK casters are alpha-tested by re-tracing against a baked alpha atlas and blended surfaces do not cast; custom fragment-discard shaders fail visibly.
ADR 0060 adds GGX glossy reflections, per-pixel single-bounce diffuse GI and
local-light shading at reflection/GI hits. Reflection and pixel irradiance
share a two-layer array at the existing SSR sampled binding. Probe updates
read an immutable history copy to avoid cross-workgroup write/read races.
Hit lighting requires six storage-buffer bindings, negotiated against actual
device limits. This remains an opaque/alpha-tested approximation: hit shading
uses the material atlas and geometric normals; dedicated glossy/GI denoising,
transmission and full path tracing are not implemented.
Raster/compute remain independent selections and need no experimental RT opt-in.
Selection is explicit in CLI/host state; a VM/save never stores device-specific
handles. Native API eligibility, enabled device features, encoded commands and
physically verified pixels are separate evidence. See ADR 0051 for native RT
limits.

The legacy service text contract accepts simple-horizontal-v1 and an explicit
unwrapped variant; synchronous immutable font measurement handles share those
metrics (ADR 0063). The newer engine
Text API uses shared shaping/bidi, rich styles, ruby/vertical layout and reveal
to publish client-scoped RGBA surfaces (ADR 0031/0033). CPU SDF atlas data exists;
its GPU/3D sampling path remains pending. Native windows require explicit
mapping: Siglus supports bounded plain TEXT/NAME through shared grid layout,
GlyphRun and reveal state, while AVG32 keeps the characters its original
interpreter draws onto buffer 0 as a retained GlyphRun (ADR 0061, 0095). Unmapped native page/read/wait/save
policies fail visibly. See NATIVE_ADAPTERS.md for executable coverage.

Textures and assets are bounded. Unsupported dimensions/formats/layouts report
errors. Scoped image/model reads and imports now run asynchronously on engine workers
(ADR 0049). Demand-paged streaming and device-loss rebuild beyond surface
reconfiguration remain unimplemented. These are implementation boundaries,
not whole-engine performance claims.

## Save and restore

Runtime snapshots serialize shared service state and each VM's private bytes.
Restore validates envelope/identity, EngineSystems and registered client scopes,
checks render extraction, reconstructs a new scene and every new VM,
and swaps live state only after all stages succeed. Factories must construct
dormant VMs without filesystem/audio/device side effects. Original native VM
implementations must honor that contract before registration.

The save identity hashes serialized project data, including content_revision.
It does not hash every external asset. Bump content_revision when asset semantics
change. GPU handles, font override contents, native device state and audio sample
positions are not serialized. Audio restarts at sample zero after restore.
CRC is corruption detection, not authentication. Native save formats are not
imported or claimed compatible.

## AI boundary

The Python stdio MCP server operates on one selected project. Read-only by
default, it optionally validates and atomically replaces project JSON with an
expected-hash guard, or invokes a configured executable for capture/packaging.
This is a single-writer tool, not cross-process compare-and-swap. Captures start
a new process; they do not inspect a live native VM. There is no shell tool.

An eventual live transport should use the same validated runtime operations,
not expose arbitrary memory writes or parallel bypasses around the scheduler.

## RealLive VM API bridge (2026-10-26)

The new `crysirror-reallive` dependency direction is VM/semantic adapter to
shared engine services. It does not restore the removed RealLive hosted engine.
The source pin and excluded engine modules are in
the workspace VM and adapter modules. Original
bytecode/value/call semantics stay in the VM; pending Command/Text events are
acknowledged only after the corresponding engine calls succeed.

Shared capabilities added for this bridge are usable without RealLive:

- `CanvasSystem` owns logical drawing surfaces and immutable copy-node
  snapshots. Presentation expands them into ordinary Layer nodes. This does
  not consume a scene composed by another engine's framebuffer renderer.
- `Paint::GlyphRun` stores explicit positions and styles; shared `GlyphReveal`
  and TextSystem own reveal state, glyph metrics and cached glyph rendering.
- Shared UI widgets/events own choices, editing, title and cursor requests.
- Shared native audio sources and channel/mixer services own decoding/output.
- `MediaManager` owns scoped incremental MPEG workers, bounded queues, media
  clocks and errors. Each decoded picture updates a distinct media texture;
  a video Layer is one engine scene object, not the entire native scene.
- Public Canvases/Media classes and existing Layer/UI/audio APIs reach the same
  services as native syscalls. Client-scoped queries expose the logical state.

The adapter retains native DC numbers, resource naming, grid/markup and
wait/selection policies, rather than a second general-purpose engine. Unsupported
operations fail instead of reviving a private engine implementation. Native
save files/snapshots, DLLs, complete-game behavior and other platform/device
results remain outside current claims. See [ADR 0048](adr/0048-reallive-vm-engine-apis.md)
and [native-api/reallive.md](native-api/reallive.md) for current limits and separated evidence.

## Multithreaded tasks and asynchronous loading (2026-10-26)

`crysirror-tasks` owns bounded worker pools and wakeable Rust task Futures.
Assets captures only scoped storage, immutable bytes and CPU decoders for its
background reads/imports; the owner thread publishes completed resources.
Desktop image/model rendering defers pending resources. Offline capture waits
explicitly. PBR character poses run in bounded parallel batches, with results
collected in stable instance order before owner-thread GPU writes. World, VM,
script and fixed-step physics state retain their ordered execution.

See [ADR 0049](adr/0049-multithreaded-tasks-and-async-assets.md) for cancellation,
backpressure, revision invalidation, API usage and remaining synchronous paths.

## Engine-wide asynchronous execution requirement (2026-10-26)

[ADR 0050](adr/0050-engine-wide-async-execution.md) is the accepted target for
all engine subsystems, including World, physics, rendering, text/UI, audio/video,
scripts/native VMs, save/restore and MCP. The current worker pools and asset/pose
paths are stage one. Present owner-thread limitations are migration work, not
permanent exemptions. Thread affinity and native ordering remain explicit graph
dependencies/commit boundaries.

## Frame pipeline, profiling and streamed cells (2026-10-26)

[ADR 0052](adr/0052-frame-pipeline-streaming-and-profiling.md) adds a bounded
dependency graph for immutable PBR/simple/layer extraction. Desktop polls one
pending snapshot and retains one ready snapshot while owner simulation advances.
Restore and resource-store identity invalidate stale snapshots. Simulation/VM
ordering remains on its owner; this is partial progress on ADR 0050.

Streaming cells prepare entity hierarchies and PBR resources on workers, publish
at most two ready cells per frame, and use resource leases for cancellation and
unload. Offline tools have an explicit readiness fence without another logical
tick. GPU uploads and collision cooking still need asynchronous budgets.

The shared Profiler exports bounded CPU traces, stage percentiles and optional
completed GPU durations with separate clocks. Native PBR RT now shares local
mesh BLAS across TLAS instances and retains unchanged CPU geometry. See
[FRAME_PIPELINE.md](FRAME_PIPELINE.md) for public showcase commands and limits.

## Modular visual effects (2026-10-26)

`crysirror-vfx` owns reusable effect definitions, compilation, deterministic CPU
simulation and GPU tick planning. `VfxRuntime` schedules bounded worker jobs and
publishes immutable products into the existing render-extraction DAG. The wgpu
backend owns resident GPU simulation, submission receipts, per-view culling,
sorting and Sprite/Mesh/Ribbon drawing; it no longer simulates legacy CPU
particles. Data projects, JS/TS `Vfx`/`Entity` APIs and future VM adapters use
these same resources and operations. Interactive updates poll completions;
offline capture has an explicit clock-preserving readiness fence.

[ADR 0064](adr/0064-modular-vfx-cpu-gpu.md) specifies typed modules, event routing,
budgets, timeline backpressure and remaining Niagara gaps. GPU capacity and
submission work are not reported as measured live counts. Save/restore retains
declarations and resets derived visuals rather than claiming exact particle
checkpoint persistence. No Unreal runtime or source was copied or hosted.

## Native resource conversion and scheduling (2026-10-26)

The optional arc resource plugin now supplies every named decoder in the pinned
inventory through shared archive/image/file/audio registries. It contains native
layouts and codecs, without hosting another engine. `crysirror-resource` owns
key aliases, transforms, bounds, companion capabilities, WAVE serialization and
`ResourceTasks`; `crysirror-image` owns masks/pixel operations and PNG output.
`Resources.beginDecode` submits immutable inputs to the bounded engine CPU pool;
owner polling and VFS publication retain client/profile/resident ownership.
Offline synchronous conversion is rejected in realtime hosts. Lazy mounted
entries still use normal async Assets loading. See [ADR 0065](adr/0065-native-resource-codecs-and-async-decode.md)
and [RESOURCES](RESOURCES.md) for boundaries and the reviewed partial-format ledger.


## Tracked acoustic reflection plans (2026-10-27)

[ADR 0075](adr/0075-tracked-reflection-plans.md) extends captured echoes with
bounded automatic source/listener tracking after entity/camera updates. Workers
prepare immutable geometry/tap snapshots; the mixer owns fixed-capacity sample
history and two-plan crossfades. Initial short sources wait for HRTF then echoes.
Scene/latency changes mute obsolete taps until a compatible replacement arrives.
Scopes, completion, fair admission, coalescing, residency leases and source-EOF
versus echo-drain boundaries are explicit; final mixing/output remains owner work.


## Shared source transport and Siglus BGM (2026-10-27)

[ADR 0076](adr/0076-shared-audio-transport-and-siglus-bgm.md) adds exact-frame,
paused and crossfaded channel publication plus source/output-clock inspection
and scheduled resume. Workers prepare sources; the owner publishes an already
prepared cursor; the mixer owns samples, delay counters and transport fades.
Native Siglus BGM translates those operations through HostServices while retaining
its original VM command until preparation commits. Gallery flags and native wait/
save/value policies remain VM state, without a second audio engine. Restore queues
derived declarations after candidate commit; source/device history is not saved.

## Prepared audio resources (ADR 0077)

Native/media ChannelAudio and the modern Audio API share AudioResources:
client-scoped immutable encoded snapshots, owner-published preparation receipts,
and independent worker-created decoder leases. Releasing a handle blocks future
lookup; admitted/live playback keeps encoded storage charged until its last lease
drops. Restore clears capabilities without resetting outstanding byte charges.
Core owns only plain contracts. No resource handles or decoder/device pointers
enter VM saves. Siglus stopped/EOF replay now submits the same PlayResource API;
stopped snapshot reconstruction prepares a resource without starting a voice.
See [ADR 0077](adr/0077-prepared-audio-resources-and-native-replay.md) for budgets,
read races, metadata limits and remaining native/async boundaries.

## Audio control hierarchy and native SFX (ADR 0078)

Mixer owns bounded client-scoped named gain groups, compiled parent ordering and
output-clock interpolation. VoiceSpec/AudioParameters only carry logical group
names; publication resolves dense indices. Voice, group, fixed bus and Master
remain separate gain stages. Shared late-reverb history belongs to its return
bus after source/group sends, not to a native player. Source positions and
publication age in output frames are distinct reusable observations.

Native PCM/global SE translates opcode/value/resource/wait/save policy onto the
same resource, channel and group APIs. Cross-category semantic queues retain
original call order; workers never own a borrowed VM/host. Siglus runtime payload
schema is now 4 (ADR 0081); original file layouts are unchanged. PCMCH, full
KOE/MWND, exact legacy timing
and an independent audio/device clock remain open. Final mix/output workers
are covered by ADR 0079/0080. Details: ADR 0078/0081.

## Worker final audio frames (ADR 0079)

Live App and plain/scripted desktop coordinate final pooled/canonical and
native/media DSP through shared bounded MixFrame jobs. Workers exclusively own
mixer histories; owner slots retain readonly published observations. Completion
restores matching leases and publishes combined PCM once. Admission backpressure
does not repeat simulation/input; restore/clear cancels obsolete audio. Public
Audio.rendering includes prepared frames awaiting capacity. Runtime.begin_tick
and App.begin_frame expose nonblocking completion; their synchronous counterparts
remain explicit offline paths. See [ADR 0079](adr/0079-worker-final-audio-frames.md)
for ownership, cancellation and the still-synchronous device queue/lifecycle.

## Device worker and PCM transfer (ADR 0080)

The modern desktop PCM endpoint opens/starts/destroys a CPAL stream on a dedicated
worker. Shared bounded stereo packets, epochs and callback signals replace the
CrySirror PCM mutex/refill buffer. OutputWatch reports readiness, retained failure
and actual worker close completion; platform resources never enter VM/project
state. Desktop gates startup time/input on device opening and polls failures even
without new PCM. Explicit retry isolates sessions. CPU fake backends and a real
silent-level device probe exercise the same endpoint. Final DSP remains frame-
dependent; CPAL internals, clock independence and portability limits are in
[ADR 0080](adr/0080-async-output-worker-and-bounded-pcm-transfer.md).


## Prepared voice processing (ADR 0081)

Shared audio resources can bake the bounded Siglus JITAN PCM16 profile on their
preparation worker through AudioSourcePrepareSpec.transform. Core declares the
transform; crysirror-audio owns capability reads, decoder layout, PCM conversion,
processing, WAVE bytes, memory charges and resource publication. Percent 100
preserves the original encoded snapshot. Modern scripts and original native
channels use independent decoder leases from the same bank.

The Siglus global KOE/EXKOE adapter retains only native identity/config/wait/save
policy and up to 24 engine resource handles. Native snapshot schema 4 rebuilds
these derived resources; original save-file layouts are unchanged. This profile
requires explicit koe/{number} aliases. MWND, mouth tables, full routing/ducking
and native archive discovery remain open; see ADR 0081 and NATIVE_ADAPTERS.md.


## Moving acoustic geometry (ADR 0082)

Acoustic scenes now retain immutable local mesh BVHs and shared world-surface
pages. Parry Qbvh indexes world instance bounds above the selected Parry/obvhs
local backend. Pose/enabled batches rebuild only the instance index and changed
surface pages on CPU workers; old query snapshots remain immutable. Stable
triangle offsets survive disable/enable. Geometry stats report actual local BVH
reuse/work counters, not measured bytes or speed.

Audio.updateAcousticsAsync exposes explicit atomic commits. bindAcousticMesh
captures a same-client World Entity and its hierarchy/optional visibility,
coalescing poses into one bounded job/client with 50 ms minimum submissions.
Missing entities disable their geometry with diagnostics; invalid poses retain
the old mesh. Unbind/clear/restore cancel derived work. Full scene replacement
changes scene_generation; pose-only commits change revision. Automatic direct/
tracked echo work may publish a completed older pose revision and then refresh,
with geometry_stale/age visible. Whole-scene and HRTF-latency changes retain
strict invalidation. See ADR 0082 for limits and remaining deformation/refit work.


## Shared transport and PCMCH (ADR 0083)

AudioPlaybackInfo separates publication age, running transport frames and decoded
position. Delayed resume can freeze input immediately or preserve its current
pause fade until the deadline. Stop completion remains observable after input
EOF, separate from source and processing tails. All counters/envelopes/scheduled
actions execute in the shared mixer and its worker frame publication boundary.
Original Siglus PCMCH uses scoped prepared resources and channels 4+index; native
code retains only cue/volume/mode/wait/save policy. Runtime payload schema is 5;
original file codecs/layouts retain their native contract. See ADR 0083 for
explicit routing, timing, restore and channel-budget limits.


## Direct Doppler and motion capture (ADR 0084)

Opt-in Spatial.doppler and explicit world velocities feed a bounded shared radial
model. Mixer applies an independent smoothed multiplier to source resampling;
source/transport clocks, user pitch and downstream DSP histories stay distinct.
App captures automatic Entity global/camera motion once per owner frame using
shared MotionTracker gap/teleport policy. Full scoped voice identities own source
history. A final DSP worker owns rate progression and immutable observations
freeze while pending. Audio.dopplerVoice exposes desired/installed state and reset
reasons; native spatial mappings and retarded-time/per-reflection physics remain
open. See ADR 0084 and doppler-source-audit.json for scope and source decisions.

## Owner-clock cue programs (ADR 0085)

Core's AudioSequence contract is implemented by the shared audio scheduler bank,
owned by ChannelAudio. SharedHost and Audio's six cue-sequence methods access the
same scoped state. An explicit owner supplies game/real time; selection produces
an idempotent serial that waits for resource/voice publication before interval
acknowledgement. Pending dependencies freeze time. Once/loop/weighted programs,
reset/carry timing and bounded immediate-cue draining are usable without any VM.
Final DSP gates controls; info stays frozen. Clear/restore invalidates identities.
See ADR 0085 for shared limits; ADR 0086 adds the native PCMEVENT mapping below.

## Portable scheduling and native PCMEVENT (ADR 0086)

Core validates shared cue declarations/cursors for snapshot staging without a VM
importing audio code. SharedHost and Audio capture/restore scheduling state into a
fresh identity; no outstanding dependency or voice/device handle is serialized.
Siglus now maps PCMEVENT declarations/waits/sources onto that same bank and the
existing resource/channel pipeline. Runtime payload 6 preserves portable pre-cue
cursors and native frame continuation intent, so async source restoration does not
repeat the frame or random draw. Original files retain their distinct restart
policy. See ADR 0086 for timing, routing, discovery and save boundaries.

## Logical input journals (ADR 0087)

Core's input buffer owns framed normalization, bounded admission, immutable leased
prefixes and owner receipts. Scene supplies one portable serde transport. Opt-in
public Input journals and the native Siglus InputInbox share this engine kernel;
no input replay algorithm lives privately in a VM. App ingress preflights enabled
clients atomically. Siglus captures before audio readiness checks and preserves
its script/event continuation, consuming one ordered input at a fresh owner pass.
Runtime payload 7 saves logical intents; original files discard pre-load backlog.
See ADR 0087 for exact JSON u64 transport and remaining raw/callback boundaries.

## KAG3 prerequisites and native owner phases (ADR 0088)

Core DeferredDispatch and RegionMap own notification ordering/turn fences and
nonvisual interaction regions independently of VMs. Shared font resources expose
simple scalar placements to public Text and native GlyphRun drawing. Requested
window policy/fullscreen are logical client state consumed by the winit owner;
they contain no OS/GPU handles. Shared VFS workers commit capability-scoped atomic
writes and publish retained poll completion. Native saveStruct keeps the original
serializer rather than creating another persistence format.

The optional KAG3 facade translates the unchanged original parser and TJS native
classes onto these shared services plus existing retained canvases, menus and
prepared audio. Its exclusive/input/normal/continuous/idle owner phase resumes
after dependency completion without replaying input or callback dispatch. Nested
Rust callbacks that cannot retain a TJS continuation fail on async admission.
Source reads/metadata still include synchronous paths; full engine async remains
an ADR 0050 requirement. See ADR 0088 for native save, hit testing, media/effect
and plugin limits. There is no second general-purpose engine in this adapter.

## Shared synthesis and asynchronous image products (ADR 0089–0090)

`crysirror-audio::synth` is an independent decoder source for finite YM2608
register scores and a bounded PMD-M profile. It reuses prepared resources,
decoder workers, voices, buses and worker final mixing; native VMs do not own a
second music engine/output. ROM/ADPCM and unsupported driver modes fail visibly.

`crysirror-image` owns pixel effects, tiny-skia vector paths, projective sampling,
mask/blur transitions and native-compatible sine row copying. Core exposes safe
immutable image inputs/resources and pollable processing contracts. Runtime uses
the existing asset CPU pool with bounded processing memory. Public Bitmap jobs
add client/epoch/destination-revision publication checks and awaitable JS bindings.
KiriKiri only translates parameters and parks/resumes its original TJS stack.
Images are ordinary engine resources, never a hosted legacy composed screen.
Asset content fingerprints keep worker mutations tied to the image observed by a
native load. These are CPU resource operations; GPU shader equivalents and
arbitrary Canvas readback remain separate work. Shared image operations and
native effect profiles are described in ADR 0090.

## Authenticated resource containers and native plugin authoring (ADR 0091–0093)

The existing shared XP3 format now owns a bounded HXV4 Special/index/bootstrap
profile over scoped companion readers. Authenticated hash lookup stays in the
archive provider; KiriKiri only resolves native names through its normal VFS.
Original/decoded entry checksums are verified incrementally, then read-at filters
retain random-access semantics without a second complete file buffer. Optional
PE RCDATA startup bytes are a labelled derived resource, never a replacement for
an archive's own startup. This static path executes no EXE/DLL.

Shared JSON document parsing/writing lives in Runtime; vector shape construction,
affine Append math and bounds live in Image and its Runtime facade. json.dll and
the layerExDraw-family plug-ins translate native values/lifetimes onto
those APIs and shared image/atomic-write workers. Their presence does not mean
all shipped native DLLs or every JSON/GDI convention is supported. Source pins,
bounded native profiles and validation are recorded by ADR 0092/0093. Current
user-facing plug-in compatibility is listed in docs/KIRIKIRI.md. Core read-only streams and provider directory queries
are independent of VM, window and GPU dependencies.

The game-kr continuation adds engine-owned isolated subtree transitions
(ADR 0094), reusable M2 motion resources/worker sampling, validated dynamic puppet
frames and mesh clipping. VM-specific layer exchange, plugin names and callbacks
stay in the adapter. Storage line encoding and capability metadata are shared
Runtime/Core contracts. MP4 AVC/HEVC/AV1 CPU decoding belongs to crysirror-video
and the existing bounded Media workers; the unused crysirror-mp4 prototype was
retired. MP4 audio and hardware video decoding are not part of this profile.


## Scoped host capabilities added during native adapter extraction

Native Output and `Engine.log` append to one bounded client log; `Engine.logs`
reads that canonical ring. The pre-existing App deque is only a derived view.
Append completion is an owner-committed receipt, not external device/file output.
Logical keyboard locks are client session state with revisions; physical state
is unknown unless imported, and physical control remains unsupported. Successful
Runtime restore resets logical locks; a rejected restore does not.

Host local civil time is a separate cancellable worker dependency, recording its
actual Unix instant, local UTC offset and calendar fields. It never substitutes
virtual simulation time. Shared image workers may publish immutable ImageResource
leases under unique client-scoped paths without owner-side PNG encoding or pixel
copies. Frozen frames retain those leases after explicit path release. Runtime
save/restore rejects live publications until reconstruction is supported.
Arbitrary RGB LUT processing lives in crysirror-image; RealLive retains only TCC,
filename, region and pending-opcode policy. These services are usable without
any native VM; native success still requires their actual completion.

## Browser presenting host

`crysirror-web` runs the shared Runtime and `crysirror-wgpu` in a dedicated
browser worker. Host-provided project/client storage capabilities enter through
`Runtime::with_storage`; native constructors still use DiskVfs. The initial
profile supports retained 2D/PBR data projects, immutable imported files and
transactional browser snapshots. Core remains safe `no_std + alloc`.
The default browser build dispatches bounded CPU jobs to shared-memory Workers;
a cooperative build is explicit. This executor does not complete every
subsystem migration in ADR 0050. See [ADR 0100](adr/0100-browser-host-and-capability-runtime.md)
for supported services, limits and ownership boundaries.

Native host crates and boundaries are described in [ADR 0101](adr/0101-native-host-packages-and-console-seams.md) and [native packaging](NATIVE_PACKAGING.md).
