# Unity

[Engine Wiki](../README.md) · Adapter ID: `unity`

## Game status

| Game or project | Status and evidence | What the test reached |
| --- | --- | --- |
| AI Shoujo | Menu | Accepted the default world name and selected the first character. The player picker showed nine cards. A large library caused multi-minute pauses. World entry remains unverified. |
| Emotion Creators | Menu | The editor showed character cards. Loading a preset changed the current name. The 3D preview was missing with program draws both enabled and disabled. |
| Koikatsu Sunshine | Rendered | Captured the player at 1,100 frames. Progress beyond that capture is unverified. |
| Room Girl | Tutorial | Windows x64 IL2CPP, Unity 2020.3.33f1. New Game opened Home. Both dialog buttons completed the fade. No opened the tutorial and a click advanced its text. Yes opened the help panel and the next arrow advanced the page. General gameplay and windowed rendering remain unverified. |
| Summer Vacation Scramble | Startup | The Windows x64 guest ran 640 muted, headless frames. The confirmation dialog appeared, with two exceptions during localization. Title input and gameplay remain unverified. |
| [CUSTOM ORDER MAID 3D2](https://vndb.org/v26900) | Separate adapter | Use the [dedicated adapter](com3d2.md) for the tested release. Generic Unity playback is unverified. |

### Room Girl checks

Use fresh storage with `crysirror play GAME_DIRECTORY --headless --no-audio --data-dir QA_DIRECTORY`.
The 1920 × 1080 test pressed Space on frame 1390 and clicked New Game
at (167, 565) on frames 1584–1588. On frames 1860–1863 it clicked one of
two controls. The original failure occurred at release on frame 1863.

- (1070, 634) opened the tutorial. A message window received 31 non-finite
  anchored positions during its entrance. The previous valid position
  survived. Clicking (1013, 998) on frames 2380–2384 changed the rendered
  message by frame 2550. The entrance motion still needs comparison.
- (847, 634) opened the help panel. A click at (1760, 540) previously
  hit the backdrop. After the nested canvas sorting fix, the image changed
  from `sp_rg_help_09_00` to `sp_rg_help_09_01`. Release playback advanced,
  returned to the first page and advanced again. Both repeated page crops
  matched the earlier captures. Closing opened the confirmation dialog.

For the character editor, press Space on frame 1390, click (182, 721)
on frames 1584–1588 and (202, 622) on frames 1710–1714. On frame 1779
(zero-based), the canvas originally submitted 5,465,549 bytes in one
call. A trace after the fix showed five operations in two packets of
1,790,709 and 2,795,406 bytes in that same tick. The host limit remains
4 MiB. Later frames also exercised shader property lookup and object
finalization during guest string allocation.

For the other editor entry, use (202, 688) instead. Advance the five
help pages at (1760, 540) on frames 2160, 2220, 2280 and 2340.
Click (960, 951) on frame 2440 and confirm at (848, 577) on frame 2530.
Each click holds for four frames. On the second route in dev-release,
the confirmation dialog appeared on frame 2445, the help panel disappeared
by 2542 and the dialog closed by 2562. Clicking (180, 114) on frame 2710
switched the Hair tab from `OffImage` to `OnImage` by 2716. The camera
reported four static renderers and no skinned renderers. A separate 2,100-frame trace found 18 active, linked skinned renderers
that passed layer and LOD checks. HDRP reported missing compute shader
support and submitted none of them through its render pipeline. The
visible editor controls do not establish a working character preview.

On the first editor route, two 2,790-frame Apple M4 Max release runs used
the same input and warm guest cache. Both reached the Hair tab and produced
the same final PNG hash. Polling the CLR at the frame boundary reduced
live objects at the final lifecycle sample from 9,949,740 to 902,859.
Process peak RSS fell from 12.10 to 7.18 GB. A macOS allocator sample in
the second run showed 3.0 GiB allocated and 914.6 MiB of fragmentation.
These figures describe different measurements and cannot be added together.
Elapsed time increased from 125.55 to 212.14 seconds. The second run included
diagnostic sampling. An unsampled repeat with concurrent compiler activity
took 196.22 seconds, reached 7.25 GB peak RSS and matched the same final
image. Across the last 998 retained engine ticks, median / P95 / P99 were
56.78 / 72.44 / 145.01 ms before and 63.44 / 203.68 / 310.63 ms in the
repeat. The runs do not establish a speed improvement or isolate GC cost.
The 1,580-frame menu check separately took
42.00 seconds with 2.67 GB peak RSS. These checks used headless playback
without audio. They do not measure interactive window frame rates.

## Which file do I open?

Select the game's `.exe` if the folder also contains Studio or a second
Unity player. Keep the matching `<name>_Data` directory next to it. The
detector distinguishes Mono via `Managed/Assembly-CSharp.dll` and IL2CPP
via `GameAssembly.dll` plus `il2cpp_data/Metadata/global-metadata.dat`.

```sh
./target/release/crysirror play "/path/to/Game.exe" --detect-only
```

## Does a bound Unity API mean it works in the game?

No. The Windows Mono 2018.2.21f1 audit
found a dispatch binding for all 6,449 audited internal calls. That audit
did not launch a game or establish handler parity. The separate bootstrap
and rendering tests cover named titles and scenes. Check the report for
your game and backend before treating an API or feature as verified.

The installed Mono cross-version audit
also records the exact 2017.4 Emotion Creators and 2019.4 Koikatsu Sunshine
manifests and the behavior checked for new bindings.

### What the pre-6 checks exercise

The Mono inventory covers 40 sets of assemblies from 39 player versions.
After deduplication by version, target, backend, module identity and method
token, 146,659 internal calls include 145,130 binding candidates, 1,099
unavailable in the reference player and 430 unbound. The same files
had 509 unbound before the latest API changes. Candidate counts include 251
typed-zero returns, 27 constants and 27,052 serialized-state entries.
They need individual behavior checks. Some samples contain only the
CoreModule. Neither desktop Unity 1.0 nor iPhone 1.0 is represented here.

- The [instance lookup tests](../../../crates/crysirror-unity/src/native/bind/core/instance_pointer.rs)
  exercise `Object.GetPtrFromInstanceID` through ten original Linux Mono
  wrappers from 2023.1–2 and 6000.0–7. The adapter validates the expected
  type and returns the current native receiver. Checks include a wrong type,
  a destroyed object, a stale EntityId, a republished asset and the script
  object flag. The native reference for that flag is the Linux 6000.7.0f1
  player at offset `0x2d42360`. The harness checks the other managed
  signatures without claiming a native differential on all ten players.
- The [Baselib socket harness](../../../crates/crysirror-unity/src/native/bind/runtime_services/sockets/tests.rs)
  runs the Linux x64 Mono CoreModule wrappers from 2020.3.49f1,
  2021.3.45f2, 2022.3.62f3, 2023.1.22f1, 2023.2.22f1 and the eight
  Unity 6 samples. It checks TCP connect, accept, transfer, poll and
  disconnect, batched UDP, truncation and two-way traffic between
  ordinary and registered sockets. Both interfaces share a player-local
  address space. Releasing pages or deregistering their buffer invalidates
  pending slices. The [registered network contract](https://github.com/Unity-Technologies/UnityCsReference/blob/6000.3/External/baselib/baselib/CSharp/BindingsUnity/Baselib_RegisteredNetwork.gen.binding.cs)
  reserves 28 bytes per endpoint even when the public address takes 20
  or 24 bytes. The [ordinary socket API](https://github.com/Unity-Technologies/UnityCsReference/blob/6000.3/External/baselib/baselib/CSharp/BindingsUnity/Baselib_Socket.gen.binding.cs)
  also exposes IPv4 fragmentation flags in the 6000.2–6000.7 samples.
  Tests cover the flag state and errors. They do not exercise IP
  fragmentation. External peers, scoped IPv6 and idle waits longer
  than one second are outside the implementation. These tests use
  original managed wrappers with CrySirror's transport and do not
  establish native OS socket parity.
- The [managed Mesh buffer tests](../../../crates/crysirror-unity/src/native/bind/mesh/buffers/managed_views.rs)
  use the Linux 2022.3.62f3 instance calls and 2023.1.22f1 injected
  calls. Both return GraphicsBuffer objects. The tests read authored
  vertex and index data, check absent and populated skin weights, then
  check blend shape ranges, buffer bytes, disposal and invalidation
  after mesh replacement. The PerShape test calls the buffer bridge
  directly because the public overload checks general compute support.
  The two module sets went from 112 to 108 and from 69 to 64 unbound
  calls, respectively. The 2023.1 scan covers only CoreModule.
- The [skinned buffer harness](../../../crates/crysirror-unity/src/native/render/static_world/skinned_root_bone_tests.rs)
  runs the original GetVertexBuffer and GetPreviousVertexBuffer methods.
  In the 2023.1.22f1 CoreModule the injected calls take a native receiver
  and return a managed GraphicsBuffer. Detecting the return type lowered
  that module's unbound count from 49 to 47. The sharedMesh getter now
  resolves the mesh object directly. The same harness exercises the
  pointer returns on 2023.2 and eight Unity 6 releases. It checks vertex
  positions and normals, repeated updates within a frame, previous-frame
  data, motion-vector toggling and storage release on renderer destruction.
  It supplies a one-joint mesh and does not exercise HDRP submission.
- The [empty texture test](../../../crates/crysirror-unity/src/native/bind/material/empty_texture.rs)
  calls the original Texture2D(0, 0) constructor on 2023.1, 2023.2 and
  eight Unity 6 releases. The texture starts with one mip and no pixels.
  An invalid image leaves it empty. A two-pixel PNG upload preserves the
  object identity and all eight color bytes. The test also rejects a second
  constructor call on a live texture. Together with the skinned buffer
  changes, this took the 2023.1 set from 49 to 46 unbound calls and the
  combined 2023.2 set from 436 to 435.
- The [IMGUI queue tests](../../../crates/crysirror-unity/src/native/bind/imgui/event/queue.rs)
  exercise the managed Event argument on 2022.3.62f3 and the pointer
  arguments on 2023.2.22f1 and eight Unity 6 builds. They check filtered
  event types, copied values, FIFO order and the newer indexed read.
  A separate GUI harness verifies a queued key, mutation of its source,
  consumption inside a GUI pass, layout, repaint and window geometry.
  The GUI harness uses the 2019.4.9f1 base library with each version's
  own Unity modules. The 2022.3 queue test also passes without that library.
- On 2019.1 and 2019.2 the [experimental VFX checks](../../../crates/crysirror-unity/src/native/bind/vfx/spawner/population.rs)
  exercise CPU particle counts, reset and camera culling for a constant
  spawner with manual bounds. Further tests cover padding updates on
  2021.3–2023.2 and data recreation with retained overrides on 2022.3
  and 2023.2. GPU event generation, arbitrary kill logic
  and particle drawing are outside these checks.
- On 2023.2 and eight Unity 6 versions, the [terrain tests](../../../crates/crysirror-unity/src/native/bind/terrain/scatter.rs)
  check mode changes, detail coverage and prototype snapshots. The native
  placement algorithm for individual detail transforms remains unbound.
  The [DataPlayableOutput tests](../../../crates/crysirror-unity/src/native/bind/playables/data_output.rs)
  check type rejection, stream lifetime across collection, delayed
  connection changes and player reassignment. The sampled assemblies
  lack a concrete internal IDataPlayer for testing Release and Bind.
- On 2023.1 and 2023.2 the [Playable graph checks](../../../crates/crysirror-unity/src/native/bind/playables/edges.rs)
  connect two nodes twice on distinct ports. Looking up the reverse edge
  returns the first matching input. Disconnecting it exposes the other
  connection. Out-of-range and disconnected ports return -1.
- Original Linux Mono wrappers from 2020.3.49f1, 2021.3.45f2, 2022.3.62f3
  and 2023.2.22f1 exercise [camera scene masks](../../../crates/crysirror-unity/src/native/bind/camera.rs),
  including two cameras with different types, clearing overrides and masks
  with both high and low bits set. The same checks exercise material array
  destinations and controller name matching. A name match alone cannot
  establish support for a physical controller.
- The 2021.3 and 2022.3 TextCore checks pass authored font tables through
  the original array overloads. They cover single positioning, contextual
  substitution and chaining, including a retry with a larger output buffer.
  The 2021.3 contact pair getters resolve both colliders and the associated
  rigidbody. A static contact has no body ID. This does not exercise a
  complete physics simulation with user contact modification callbacks.
- On 2020.3, 2021.3, 2022.3, 2023.2 and the eight Unity 6 profiles,
  original Time accessors exercise smoothed frame deltas, the reset after
  a scene load, frame counters and the particle step limit. Each session
  owns its limit. A separate [script particle test](../../../crates/crysirror-unity/src/native/bind/particles/script.rs)
  checks both the final and penultimate positions after four equal substeps.
  GPU particle paths have separate timing.
- [Managed references](../../../crates/crysirror-unity/src/native/bind/managed_references.rs)
  on 2022.3, 2023.1–2 and eight Unity 6 profiles retain 64-bit IDs per
  host. Tests cover duplicate assignments, collisions, restoration from
  serialized data and reuse after collection. Non-development players
  can reject diagnostic switch enumeration with NotSupportedException.
  Those failure paths do not exercise switch instances.
- [UIElements VisualManager](../../../crates/crysirror-unity/src/native/bind/visual_manager.rs)
  on Linux Mono 2023.2.22f1 and 6000.0 through 6000.4 runs the original
  class initializer. All 52 declarations are exercised on a second manager.
  Tests cover child order, a parent cycle, disabled ancestors, class names,
  reentrant callbacks, panel and property pointers, and inline child data
  growing into a separately allocated vector. The tests do not establish
  pixel equivalence, inherited language changes or all pseudo-state events.
- The [hierarchy checks](../../../crates/crysirror-unity/src/native/bind/hierarchy.rs)
  cover 2023.2.22f1 and the eight Unity 6 profiles. The 2023.2 player binds
  the managed owner after allocation, publishes flat rows of 24 bytes, and
  checks its time budget at each incremental step. Its HasFlags search
  accepts any common bit. Tests read back the original indexer and check
  that the previous snapshot remains readable during a rebuild. Search
  query parsing and custom node type handlers remain separate gaps.
- On 2022.3, 2023.2 and the eight Unity 6 profiles the [object dispatcher](../../../crates/crysirror-unity/src/native/bind/object_dispatcher.rs)
  reports changed and destroyed objects, local transforms and world matrices.
  The ID arrays use eight-byte elements from 6000.5 onwards.
  The change tracker observes mutable object access and can over-report
  changes. Reentrant callbacks and scene unload still need comparison.

- On Windows x64 IL2CPP 2020.3.33f1, the [device and player tests](../../../crates/crysirror-unity/src/player_il2cpp/engine_calls/installed_devices.rs)
  exercise camera failure callbacks, XR record layouts, paths, preferences,
  scene lookup and Burst shared memory. Installing player services connects
  the last seven of 3,103 calls in this particular executable. This count
  excludes stripped functions. No camera, XR hardware or Burst compiler
  was exercised. Nested serialized records use the guest's field offsets
  and write barriers for object references. The guest tests also check
  object identity and untouched array tails for shared materials and particle
  meshes, plus embedded nulls and unpaired UTF-16 surrogates in strings.
- The Windows x64 2020.3.33f1 IL2CPP callback tests exercise ref and out
  writeback for floats, vectors and colors. They pass arrays through
  Min and Max, check six frustum planes and verify that a short destination
  survives a managed exception unchanged. Arrays containing managed
  references require their own marshaling path.
- On 2023.2.22f1 and 6000.7.0f1 Linux players, the native accessibility
  backend rejects node creation and focus queries. Tests check that
  limitation. They do not establish screen reader support. The 2023.2
  action wrapper also exercises labels, IDs and disposal.
- The [compute tests](../../../crates/crysirror-unity/src/native/bind/compute/kernel.rs)
  checked thread group dimensions against the D3D11 bytecode of 215 default
  variants in 94 assets. Kernel lookup also runs through the Win64 guest.
  The [software dispatch tests](../../../crates/crysirror-dxbc/src/compute.rs)
  check the outputs of 19 of those 215 default variants, up from 14.
  All kernels come from one Windows 2020.3.33f1 installation. The harness
  runs each with the Linux Mono wrappers from 2020.3.49f1, 2021.3.45f2,
  2022.3.62f3, 2023.1.22f1, 2023.2.22f1 and eight 6000.0–6000.7 samples.
  The two buffer kernels clear a structured counter and copy raw words
  across a 64-thread boundary. Indirect dispatch honors a nonzero byte
  offset. A recorded copy leaves the target intact until submission.
- The [texture tests](../../../crates/crysirror-unity/src/native/bind/compute/textures/tests.rs)
  check exposure reset, application, fixed and manual camera exposure,
  GTAO history copy, manual depth-of-field CoC and NaN removal. Five
  depth-of-field mip kernels generate four levels in one dispatch. The
  harness checks each texel against an independent reduction of the source
  across two array slices, including the optional full-resolution copy.
  DepthOfFieldMipSafe checks [explicit LOD sampling](https://learn.microsoft.com/en-us/windows/win32/direct3dhlsl/sample-l--sm4---asm-)
  at centers and clamped edges. CloudCompositor tests compare two-layer
  shadow and reflection colors and the mean reflection distance.
  ExpanseCommon checks a repeat seam and all four phases of an amortized
  interpolation. Each dispatch must preserve every untargeted pixel.
  The [Win64 IL2CPP tests](../../../crates/crysirror-unity/src/player_il2cpp/engine_calls/installed_buffers.rs)
  cover three of the same kernels through the installed imports. They
  check the raw copy, exposure reset and four mip levels of a constant
  color field. The other 196 default variants lack output comparisons.
- [Group execution](../../../crates/crysirror-dxbc/src/compute/groups.rs)
  keeps per-lane registers across [SM5 barriers](https://learn.microsoft.com/en-us/windows/win32/direct3dhlsl/sync--sm5---asm-)
  and rejects divergent barriers. CPU tests exercise raw and structured
  shared storage and [atomic operations](https://learn.microsoft.com/en-us/windows/win32/direct3dhlsl/atomic-iadd--sm5---asm-).
  A separate [authored shader probe](../../../crates/crysirror-unity/src/native/bind/compute/modern.rs)
  increments a hidden counter, writes two elements and checks CopyCount
  and the neighboring word. The same 13 Mono assemblies exercise the
  distinct Raw, Append and Counter flags on ComputeBuffer and GraphicsBuffer.
  [Sine and cosine](https://learn.microsoft.com/en-us/windows/win32/direct3dhlsl/sincos--sm4---asm-)
  and [conditional swap](https://learn.microsoft.com/en-us/windows/win32/direct3dhlsl/swapc--sm5---asm-)
  tests cover paired outputs that alias the input registers.
  Further tests cover [switch](https://learn.microsoft.com/en-us/windows/win32/direct3dhlsl/switch--sm4---asm-)
  labels, [immediate constants](https://learn.microsoft.com/en-us/windows/win32/direct3dhlsl/dcl-immediateconstantbuffer),
  relative indexing across barriers and [gather4](https://learn.microsoft.com/en-us/windows/win32/direct3dhlsl/gather4--sm5---asm-)
  tap order on a 2D array. The [sampler tests](../../../crates/crysirror-dxbc/src/compute/images/sampling.rs)
  check addressing, array slices and interpolation between mip levels.
  The static opcode scan found unsupported instructions in 16 of 215
  default variants, down from 90. The other 199 can still require unsupported
  resources or operand forms. The tests do not establish GPU dispatch,
  comparison sampling or full HDRP rendering. The player still reports
  general compute support as unavailable.
  To repeat the tests, pass the Unity library test binary, version
  and matching Linux Managed directory to
  [test_linux_mono.py](../../../crates/crysirror-unity/tools/test_linux_mono.py).
  Use `--compute-data PATH` with the original data directory, or
  `--managed-mesh` for the two older GraphicsBuffer ABIs.
  Use `--core-only` for counters and sockets across all 13 releases, threaded batches
  from 2022.3, skinned buffers and empty textures from 2023.1 and extended page operations
  from 2023.2. Use `--render-only`
  with matching player assemblies and Mono's netstandard facade to
  exercise the C# culling callback on 2022.3, 2023.2 and Unity 6.
- Linux Mono AudioClip checks on 2020.3, 2021.3, 2022.3, 2023.2 and
  6000.0–6000.7 cover interleaved PCM wraparound, a repeated buffer
  write, an edit while a mixer snapshot is held and a failed constructor.
  Playback retains the earlier snapshot. Hardware output and streaming
  PCM callbacks are unverified.
- The [batch renderer test](../../../crates/crysirror-unity/src/native/bind/batch_renderer_group.rs)
  checks culling bounds through the original 2019.4, 2020.3 and 2021.3
  Mono modules. The two later checks use the 2019.4 base library and
  exercise the rendering layer mask, inverted winding state, a second
  visibility stream and per-instance scalar, vector and matrix storage.
  Separate [legacy batch tests](../../../crates/crysirror-unity/src/native/bind/batch_renderer_group/legacy.rs)
  on 2020.3.49f1 and 2021.3.45f2 cover low-bit flag changes, property
  metadata replacement, clearing and invalid indices. The CPU draw path
  resolves per-buffer words by property name. The visual effect of the
  native flags has not been verified.
- On Linux Mono 2022.3.62f3, 2023.2.22f1 and the eight Unity 6 samples,
  the [direct culling harness](../../../crates/crysirror-unity/tests/fixtures/BatchRendererLifecycle.cs)
  registers meshes and materials and uses the public threaded context
  to add a batch and replace its graphics buffer. The harness overwrites
  the original metadata, checks two visible instances' transforms and
  colors, removes the batch, then checks an undersized buffer window.
  A separate [CoreModule test](../../../crates/crysirror-unity/src/native/bind/batch_renderer_group/direct.rs)
  also covers 2023.1.22f1. It verifies that two groups can use independent
  batches and that copying metadata outlives the caller's allocation.
  The 2022.3 instance-ID path also checks duplicate registration and
  final release. The completion callback is present in the Unity 6
  samples only. These checks inspect draw data before GPU rasterization.
- Mono file tests on Linux player modules from 2021.3 to 2023.2 exercise
  offset reads and writes, completion queues and refusal to modify the
  original installation. These tests run against isolated storage.
  [Content tests](../../../crates/crysirror-unity/src/native/bind/runtime_services/content/tests.rs)
  check file offsets across UnityFS blocks, one content file referencing
  another, and automatic and manual scene integration in 2022.3 and 2023.2.
  The player schedules integration on the VM thread. Worker timing,
  deadline preemption and non-default physics scenes remain unverified.
- The [volume readback test](../../../crates/crysirror-unity/src/native/bind/readback.rs)
  exercises five Linux Mono CoreModules from 2020.3 to 2023.2. It switches
  between two runtime-owned 3D texture handles, checks the mip bytes after
  Apply, and rejects a mismatched depth without losing the old binding.
  Foreign GPU pointers from native plug-ins are not supported.
- The Rust CLR's string and numeric checks include reference comparisons
  with .NET 8. A reference comparison does not exercise an original UWP
  player or a .NET Native executable.

### 2018.1.9f2 Windows x64 Mono

The original CoreModule (MVID `b44fd21d-6d27-420e-bf31-8fe55aef0978`)
declares 2,504 internal calls. In the same-module audit the unbound count
fell from 17 to 0. The audit still classifies 146 entries as unavailable
on this platform and 366 as serialized property access. Other modules,
startup in a complete 2018.1 player and editor behavior remain unverified.

Five focused tests exercise the 17 entries through the original module.
They check sprite dimensions and pivot, independent color and depth buffer
actions, probe interpolation and occlusion, reflection requests, cube face
selection and mip contents, shader tier flags, event queue identity and
standalone behavior. Some tests use a 2018.2 Mono base library because
the 2018.1 input contains only CoreModule. The cube capture uses the shared
CPU offscreen mesh and sky passes and RGBA8 storage up to 2048 per side.
HDR precision, MSAA, skinned draws and plugin access to GPU handles have
no parity result from these tests.

The [Win64 Mono player](https://unity.com/releases/editor/whats-new/2018.1.9f2)
registers the three RuntimeUndo calls and the LightProbeGroup positions setter
at the same immediate return. The hierarchy test verifies that requesting
an undoable parent change leaves both transforms untouched. See the
[probe positions contract](https://docs.unity3d.com/2018.1/Documentation/ScriptReference/LightProbeGroup-probePositions.html)
and the [reserved preview layer](https://docs.unity3d.com/2018.1/Documentation/Manual/Layers.html).

### Unity 6 Linux x64 Mono

The same eight sets of modules contain 85,630 internal calls. Unbound
entries fell from 5,008 to 4,697. The other 80,933 candidates include
843 typed-zero returns, 64 constants, 10,876 serialized-state entries
and 240 disabled virtual texturing paths. Module selection varies by
version. The inventory includes test interfaces and does not measure
API behavior on IL2CPP or CoreCLR.

Run the [API state harness](../../../crates/crysirror-unity/tools/test_linux_mono.py)
with the Unity library test binary, exact player version and its Managed
directory. The harness selects the relevant tests for each version and
checks the number executed. For example, with the matching files locally:

```sh
python3 crates/crysirror-unity/tools/test_linux_mono.py "$UNITY_TEST_BIN" 6000.7.0f1 "$UNITY_FRAMEWORK_DIR" --api-state
```

For the additional managed callbacks, build the probes in
[tools](../../../crates/crysirror-unity/tools) against the DLLs from the
same version. Set `UNITY_HIERARCHY_PROBE`, `UNITY_ANIMATION_INFO_PROBE`
and `UNITY_DATA_PLAYABLE_PROBE` to the compiled probe paths and
`UNITY_TEST_FONT` to a local TrueType font. The harness skips optional
tests when their inputs are absent.

- [SortingGroup](../../../crates/crysirror-unity/src/native/bind/sorting/tests.rs)
  resolves layer IDs through the active layer table and packs two signed
  16-bit values. Tests cover negative layers, truncation and separate
  root and 3D flags. The original BatchFilterSettings getter distinguishes
  its default mask from zero and a mask with an explicit high bit.
- [IMGUI text layout](../../../crates/crysirror-unity/src/native/bind/imgui/font/text_rect.rs)
  measures the text rectangle with padding, icon scaling, spacing,
  alignment and content offset. Nine managed profiles run the style API.
  A separate check compares 108 layouts with the original 6000.7 Linux
  helper before GUIClip transforms. This does not compare final glyphs.
- [Collider geometry](../../../crates/crysirror-unity/src/native/bind/physics/holder.rs)
  checks the original generic GetGeometry method for scaled boxes,
  spheres and capsules on 2023.2 and all eight Unity 6 samples. The
  holder format changed in 6000.3. Disabled shapes return an invalid
  tag and the managed method throws. Mesh and terrain payloads are
  outside this path. The [CLR harness](../../../crates/crysirror-dotnet/clr/tests/typed_object.rs)
  compares multi-field loads and stores with Mono, then separately
  checks the CLR rejects a short source or destination.
- [Articulation tests](../../../crates/crysirror-unity/src/native/bind/physics/body/articulation/lts_tests.rs)
  exercise a two-link system on three LTS and nine newer Linux profiles.
  They distinguish the returned acceleration buffer on newer players
  from the older joint force values. Native code was checked on 2023.2
  and 6000.7. This does not establish full solver parity.
- [Low-level 2D physics](../../../crates/crysirror-unity/src/native/bind/physics2d/low_level/dynamics/definition/drawing.rs)
  checks per-world drawing settings, individual overrides, selection
  and invalid IDs. Drawing state does not establish delivery of debug
  primitives to a camera. The [polygon harness](../../../crates/crysirror-unity/src/native/bind/physics2d/geometry/tests.rs)
  checks area, winding, normals, transforms and buffer lifetime. Exact
  partition order and diagonals may differ from the player.
- [U2D polygon tests](../../../crates/crysirror-unity/src/native/bind/sprite_data/clipper.rs)
  exercise both Clipper entry points and paired cleanup on ten Linux
  Mono profiles. Input quantization, independent fill rules, winding,
  holes, empty results and offsets use the original method layouts.
  The integer solver uses clipper2-rust. Vertex order and tessellation
  of round joins still need direct comparison with Clipper 6.
- [VFX manager tests](../../../crates/crysirror-unity/src/native/bind/vfx/spawner/population/standalone.rs)
  cover the no-readback result for bounds, immediate camera XR state
  and ray tracing requests. GPU batch bounds, SRP culling results,
  delayed command execution and hardware ray tracing remain unverified.
  Six 6000.7 profiling calls reproduce the disabled Linux release behavior.
- [Request stream tests](../../../crates/crysirror-unity/src/native/bind/web/streams.rs)
  use the original upload and download handlers in 6000.5–7. They send
  data in pieces, signal close, consume a short final read and release
  the handlers through the public request properties. The scoped HTTP
  service submits the whole upload after close and buffers the reply.
  The test uses a local response job. The 6000.7 native protocol test
  separately verifies setter errors after send and the profiler byte.
  The current transport rejects forced HTTP/1.0 and HTTP/2.
- [Audio control tests](../../../crates/crysirror-unity/src/native/bind/audio/control_context.rs)
  cover configuration, manual mixing of a graph without processors and
  stale handles on 6000.3–7. On 6000.7 the [processor harness](../../../crates/crysirror-unity/src/native/bind/audio/control_context/processors.rs)
  covers resident PCM generation, queue flushes, immediate and scheduled
  seeks, returning data to the control side and handle reuse. AddData
  accepts the observed seek frame pair. Streaming, arbitrary processors
  and nested formats remain outside this check.
  The random container tests check gain, pitch,
  independent source settings and list notifications on nine profiles.
- [Core string tests](../../../crates/crysirror-unity/src/native/bind/binding_spans/core_string.rs)
  invoke the original array construction and conversion wrappers from
  CoreModule in 6000.5 and ScriptingModule in 6000.6–7. They check the
  31-byte inline limit, UTF-8 length, embedded NULs, clearing only the
  requested bytes and disposal of nested allocations. The 40-byte
  stride was checked against the 6000.7 Linux x64 binary.
- Audio tests use the output of a CPU mixer. They distinguish the PCM
  position from graph time, check nonzero samples and stop the channel.
  Nested mixer tests exercise two instances of the same clip, weighted
  inputs, cursor continuity and removing one input during playback.
  The data playable probe records managed delegates on explicit evaluation
  and at Update and PostLateUpdate. It does not establish automatic
  DirectorRenderImage delivery.
- Terrain tests exercise the explicit instance layout, terrain detail
  scatter, layer indexing, seeds and truncation. The slope and holes
  tests use height patches, triangle interpolation and neighboring cells.
  Texture prototypes and non-instanced rendering need separate coverage.
- The [IL2CPP bridge test](../../../crates/crysirror-unity/src/player_il2cpp/tests.rs)
  uses a synthetic x64 PE. Sprite uploads pass through the guest call
  boundary, including the fifth stack argument and indirection to matrix
  data. The test checks skinned vertices after releasing the source
  buffer and rejects stale object pointers. It does not load a retail game.
- The Linux player wrappers for `SimulateTouch` are editor-conditional.
  Tests check that invoking them leaves player input unchanged. This
  result says nothing about a mobile touch device. Likewise, tests of
  unavailable ray tracing paths check the reported capability and
  failures, without exercising hardware dispatch.
- [UnityCurl](../../../crates/crysirror-unity/src/native/bind/web/curl.rs)
  shares the player HTTP and storage services. The managed tests cover
  copied, transferred and borrowed uploads, cancellation, invalidated
  buffers, HTTP status and chunked reads of the buffered response. The
  host supplies a complete reply and normalized headers. Intermediate
  response callbacks, raw header spelling and per-request redirect
  limits are not verified. The Linux 6000.7 `linux_player_curl_reference`
  test runs the original getters and abort function on controlled memory.
- Graphics tests cover the 2023.1 and later `GraphicsTexture` descriptor
  layouts, 2D color mip uploads, non-owning texture views and disposal.
  The tests do not cover compressed or multisampled uploads. Graphics
  state collection tests use authored shader metadata and original DLLs
  to check variant selection, copying, merging and mesh state. Hardware
  shader warmup and a GPU trace are outside these checks.
- Sprite mask queries use active owners and enabled renderers. The
  Linux 2023.2 reference at `0x830380` tests scene presence. The 2022.3
  range test at `0x8c1bf0` checks each custom endpoint separately using
  sorting layer values. These checks do not exercise stencil rendering.
- Shader tests cover the lifetime of constant buffer ranges, graphics
  buffer handles, acceleration structure bindings, instancing checks and
  per-asset keyword spaces as the APIs appear across releases. These
  checks exercise resource state. Hardware ray dispatch remains unavailable.
- VFX tests cover batch allocation and reuse, the exact empty-frame
  expiry boundary, per-system capacity, bounds padding and data recreation.
  The separate `linux_player_batch_reference` test calls the original
  6000.7 Linux functions with controlled records. CPU batch storage does
  not measure the GPU memory of an original effect.
- UnityFS and content tests use small authored files with the original
  assemblies. They cover namespace isolation, loading, scene integration,
  dependency failure and unload. The optional CAH mount, unsafe dependency
  records and separate physics scenes remain unsupported.
- Hierarchy tests cover queries, deferred edits, node types, and handler
  construction and disposal. Set `UNITY_HIERARCHY_PROBE` to a build of
  [HierarchyNodeTypeProbe.cs](../../../crates/crysirror-unity/tools/HierarchyNodeTypeProbe.cs)
  against the corresponding player assemblies. The 2023.2 build uses
  `-define:LEGACY`. State serialization still needs verification. The
  accessibility tests cover managed tree operations, lock ownership and
  the 6000.7 native data record. Linux has no platform screen reader
  integration in these tests.

The [SpriteRenderer user value test](../../../crates/crysirror-unity/src/native/bind/sprite_data/shader_value.rs)
runs the original 6000.3–6000.7 U2D wrappers and inspects the packed draw
uniform. The [URP shader input](https://github.com/Unity-Technologies/Graphics/blob/6000.3/staging/Packages/com.unity.render-pipelines.universal/ShaderLibrary/UnityInput.hlsl)
reads the rendering layer mask and renderer user value as two independent
32-bit words. Two renderers retain distinct values, including NaN bit
patterns, without converting the user value to a numeric float. The test
checks null handling and constant bytes. It does not compare GPU output.

Eight module sets from 6000.0.85f2 to 6000.7.0f1 exercise the original
Texture2D constructor with a zero extent, a later PNG upload and its
pixel data. Mesh tests on these versions and 2023.2.22f1 check inclusive shape ranges and the bytes of the
single-frame [PerShape layout](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Rendering.BlendShapeBufferLayout.PerShape.html).
PerVertex and multi-frame buffer layouts remain unsupported. Direct
buffer tests do not establish GPU compute support.

The standalone SimulateTouch wrapper leaves input unchanged in all eight
assemblies. Only 6000.7.0f1 also has a verified Linux native entry for
the injected call. These tests do not cover the Editor or touch hardware.

### Unity 7 Linux x64 CoreCLR

The [7000.0.0b2 bridge](../../../crates/crysirror-unity/src/native/bind/coreclr7.rs)
recognizes generated native function table calls by module identity, leaf
IL, signature and field. The original public IL remains in the managed
runtime. Of 12,121 table entries across 73 modules, 62 have
[behavior checks](../../../crates/crysirror-unity/src/native/bind/coreclr7/tests.rs).
These exercise Quaternion (11/11), Time (29/32), Input (12/49), Cursor
(4/5), Application (4/61) and Screen (2/28). The other 12,059 table
entries are unverified. One unbound traditional internal call, 34 native
imports and 175 indirect calls outside the tables are counted separately.

To rerun with the original Linux CoreCLR support package, set
`UNITY_FRAMEWORK_DIR` to its `Variations/coreclr/Managed` directory.
Use a new output path each time.

```sh
UNITY_FRAMEWORK_BACKEND=coreclr UNITY_FRAMEWORK_TARGET=linux64 \
UNITY_FRAMEWORK_VERSION=7000.0.0b2 UNITY_FRAMEWORK_OUT="$PWD/target/coreclr7-audit" \
cargo test --locked --profile dev-release -p crysirror-unity --features il2cpp-guest --lib -- \
  --ignored --test-threads=1 coreclr7::tests:: mono_inventory::standalone_coreclr
```

The input tests supply host input frames. The render counter test separates
simulation updates from presentation markers. Time smoothing and the
maximum particle simulation step remain unverified. No full CoreCLR player,
physical input, window, other platform or IL2CPP game is covered by these
checks.

## Early standalone Mono

The three examined Mac frameworks have a binding candidate for every
internal call. Unity 1.2.2 declares 694, 1.6.1 declares 929 and 1.6.2
declares 925. The [Unity harness](../../../crates/crysirror-unity/README.md)
exercises selected behaviors through the original DLLs, including animation,
texture frames, camera clears and sampled border pixels. Authored scenes
also boot on 2.0.0, 2.1.0, 2.5.1 and 2.6.1.

The [Unity 2–4 checks](../../validation/unity-2-4-mono-2026-12-24.md)
cover 17 specific Mono frameworks. Their 36,505 internal-call declarations
all have binding candidates. Selected behavior tests include terrain height
edits, Animator parameters, callback dispatch and camera clears.

## Unity 5 standalone Mono

The [Win64 binding and behavior checks](../../validation/unity-early-mono-2026-12-24.md)
count declarations by module, MVID and MethodDef for each player. A
candidate has a handler. The unavailable column covers Android JNI
methods absent from the standalone registration tables. CrySirror raises
a managed exception for those methods. Hardware and player-specific
limitations are listed below.

| Framework | Declarations | Candidates | Unbound | Unavailable |
| --- | ---: | ---: | ---: | ---: |
| 5.0.4f1 | 3,392 | 3,392 | 0 | 0 |
| 5.1.5f1 | 3,542 | 3,542 | 0 | 0 |
| 5.2.5f1 | 3,790 | 3,790 | 0 | 0 |
| 5.3.8f2 | 4,325 | 4,179 | 0 | 146 |
| 5.4.6f3 | 4,541 | 4,395 | 0 | 146 |
| 5.5.6f1 | 4,991 | 4,845 | 0 | 146 |
| 5.6.2f1 | 5,466 | 5,320 | 0 | 146 |
| 5.6.7f1 | 5,471 | 5,325 | 0 | 146 |

The [framework tests](../../../crates/crysirror-unity/src/native/bind/early_objects_tests.rs)
exercise clip and mixer graph state, 2D forces, billboard material blocks,
local service settings, terrain emission and instance submission where
available. The [startup harness](../../../crates/crysirror-unity/src/player_legacy3_tests.rs)
uses authored scenes. All eight profiles reached the world upload with
the built-in cube. Final pixels and commercial game progression remain unverified.

## Known gaps

- Commercial game playback on the early standalone path remains unverified.
  GooLattice deformation, full joint simulation, fixed-function shader
  combinations and synchronous HTTP remain incomplete. The five GooBall
  calls require an authorized publisher service for live operation.
- Early terrain LOD transitions, cloth tearing and shader execution remain
  incomplete. Unity 2.0 curve editing and signed cache authorization require
  trusted host verification.
- Unity 5.1–5.3 cloud tests use isolated storage and controlled HTTP
  replies. Compatibility with live analytics servers remains unverified.
  The Windows player has no mobile ad delivery or active VR device.
- Unity 5.2–5.6 render events support live managed callbacks with the
  expected signature. Mesh views expose guest copies of software buffer
  data. Native graphics plug-ins, writable GPU mappings and compute shader
  execution remain outside that path.
- Unity 5 UNet supports in-process loopback. Terrain emission uses a
  single-bounce approximation. Legacy Director tests cover seek, state,
  frame preparation and stop. Complex playback graphs, per-instance
  properties, shadows, joint constraints and particle shaders need further work.
- The early standalone path requires a matching framework and embedded type trees. Web Player archives and editor projects do not boot through that path.
- Desktop Unity 1.0 and iPhone 1.0 each lack an original test assembly.
  Mono module inventories do not establish CoreCLR or IL2CPP support.
- Desktop builds on x86-64 and ARM64 macOS, Linux and Windows automatically
  run Windows x64 IL2CPP players through the experimental x64 guest. Run
  `crysirror play GAME_DIRECTORY` without a backend switch. Selection checks
  both the PE machine and the optional header of `GameAssembly.dll`. Errors
  propagate directly to the player. The previous translator remains available
  for other image formats and builds without the guest. Mono is unchanged.
  Guest DLLs execute in emulated memory, never as native host libraries.
  Script deserialization reuses instance field offsets within a player,
  keyed by the concrete guest class. Field values and GC writes remain
  per object. Closed generic signatures, Burst AOT plug-ins and serialized managed
  reference registries remain incomplete.
- The Win64 IL2CPP bridge reads zero-based rectangular terrain arrays
  with the rank and bounds supplied by the guest. Mesh vertex descriptors,
  VFX system names, events and exposed properties write into the caller's
  lists. Particle curve getters preserve guest AnimationCurve references.
  When a guest allocation triggers finalization inside an IL2CPP export,
  RectOffset, AnimationCurve, GUIStyle, Coroutine and AsyncOperation can
  release their native handles
  without borrowing the active CLR again. The bridge reuses the CLR's
  per-runtime CIL layout cache for reference-free value transfers. Each
  call reads its own field values and validates the image size.
  Array arguments with matching contiguous field layouts transfer in bulk.
  The Win64 harness changes a middle `Vector3` through `System.Array`
  and checks the surrounding guest bytes, including signed zero and a
  NaN payload. A second check changes one `Color32` in a guest array with
  an overlaid four-byte field. Layouts must agree on each field and cover
  the full element before the CLR can copy packed data. Fixed buffers and
  padded layouts use the field codec.
- CPU particle systems resolve plane and 3D world contacts during motion.
  The main emitter uses the same surviving particles for rendering and
  script queries. With collision messages enabled, scripts on both objects
  receive one notification per pair per frame. `GetCollisionEvents` reads
  that frame's contacts, including hits that killed particles. The
  [managed harness](../../../crates/crysirror-unity/tools/ParticleContacts.cs)
  exercises lists, bounded arrays and collider identity. World 2D contacts,
  trigger volumes, reaction forces on bodies and matching Unity's voxel
  cache and random curve sampling remain unverified or unsupported.
- `AsyncGPUReadback` uses published texture mips and CPU-backed buffer
  contents. A command buffer records the destination and samples the
  source on execution. Completion invokes the original Mono or Win64
  IL2CPP delegate on the next frame or at an explicit wait. Disposing
  a destination invalidates pending writes even if its address is reused.
  This path cannot supply results from unexecuted GPU kernels.
  [ReadbackCommands.cs](../../../crates/crysirror-unity/tools/ReadbackCommands.cs)
  is the Mono harness. Compile it against the matching CoreModule and set
  `UNITY_READBACK_HARNESS` to the DLL path for `original_command_readback_callbacks`.
- The desktop Windows x64 guest JIT uses the process's available logical
  CPU count by default. Set `CRYSIRROR_GUEST_CPUS=1` to compare with
  cooperative scheduling or give a smaller CPU budget. Win64 processor
  groups, affinity masks and Unity SystemInfo report the configured capacity.
  The [scheduler](../../../crates/crysirror-guest-x64/src/machine/vcpus.rs)
  creates secondary CPUs on demand for runnable guest threads. Each CPU
  owns its VM, JIT, registers and private copies of guest pages. At a slice
  boundary the owner validates every input page before applying any writes.
  Conflicts and missing memory discard the speculative slice. Threads still
  make progress in rotation on the owner, which handles imports, waits,
  thread exits and nested callbacks. Short calls share a scheduling budget
  so a run of metadata queries cannot indefinitely delay a signalled worker.
  `CRYSIRROR_GUEST_MEMORY_REPORT=1` prints the number of threads, committed
  secondary instructions, conflicts and overlapping VM execution intervals.
  These intervals measure concurrent work, not physical core residency.
  This does not divide one sequential guest thread into parallel jobs.
  The Unity Jobs producer bridge still invokes its producer synchronously.
  Use `tools/test_guest_cache.py PLAYER GAME --compare-cpus` from the Unity
  crate to compare one guest CPU with automatic capacity at fixed JIT settings.
  For a CPU-only comparison, run `cargo test --profile dev-release -p crysirror-guest-x64 --lib x64_guest_compute_scaling -- --ignored --nocapture`
  once with `CRYSIRROR_GUEST_CPUS=1` and once without it. Both runs execute
  the same number of x64 threads and check every output. This measures
  independent integer loops, not the speed of a Unity game.
- The x64 guest JIT on macOS and Linux can reuse relocatable Cranelift
  output across processes. It still reads the original player files, lifts
  guest instructions and resolves the current process's addresses. Each
  GameAssembly image has a separate authenticated pack of up to 256 MiB
  under the user's CrySirror cache. The v4 [store](../../../crates/crysirror-guest-x64/src/machine/cache.rs)
  groups adjacent stencils into 64 KiB batches with at most 128 entries.
  Larger stencils occupy their own batch. One worker compresses, authenticates
  and appends batches through a bounded queue. Shutdown waits for the writer
  before releasing the file lock. Reads verify the whole group before LZ4
  decoding and retain at most eight decoded groups. The first v4 run builds
  a new pack and leaves older v3 files untouched.
  A busy or inaccessible pack leaves the
  JIT running without persistence. Set `CRYSIRROR_GUEST_CACHE=0` to disable
  persistence or give an absolute private directory for testing. Set
  `CRYSIRROR_GUEST_CACHE_REPORT=1` to log hits, misses and rejected records.
  Each VM also keeps a bounded [instruction optimizer cache](../../../crates/crysirror-guest-x64/src/machine/lift_cache.rs)
  in memory. It compares the lifted operations after instruction pointer
  rewriting, including resolved branch targets and relative addresses.
  Set `CRYSIRROR_GUEST_LIFT_CACHE=0` to disable this layer alone, or
  `CRYSIRROR_GUEST_LIFT_CACHE=verify` to recompute and check every hit.
  [The comparison harness](../../../crates/crysirror-unity/tools/test_guest_cache.py)
  measures startup and compares the last frame across five launches using
  fresh save directories. With eight frames, both tail percentiles are
  the slowest startup frame. To compare builds, add `--baseline /path/to/old/crysirror`.
  The harness primes a separate cache per build and measures four warm runs
  in baseline, candidate, candidate, baseline order. `metrics.json` includes
  the slowest frame and every frame taking at least 250 ms.
  On macOS and Linux the x64 JIT can recompile frequently dispatched
  loops on [worker threads](../../../vendor/icicle-jit/src/background.rs).
  By default one logical processor is reserved for foreground execution
  and the remaining processors are available to the compiler.
  The guest runs the existing code during compilation. Only the VM owner
  installs a finished group, after checking its original entries and
  compilation IDs. A long call polls for results at intervals of up to
  4,194,304 guest instructions. First-use compilation is still synchronous.
  Set `CRYSIRROR_GUEST_JIT_WORKERS=1` for one worker or `0` for synchronous
  joins at host calls. `CRYSIRROR_GUEST_HOT_LOOPS=0` disables joining entirely.
  `CRYSIRROR_GUEST_MEMORY_REPORT=1` reports worker count and pending, published
  and stale groups. The harness accepts `--compare-workers 2` and an optional
  `--input-track`. It checks that the selected path actually ran, compares
  final pixels and keeps each configuration's persistent cache separate.
- `Shader.Find` checks live shader names before the player catalog and built-in
  files. It indexes serialized names in file order and retries unresolved type
  trees. Missing post-processing programs can still leave passes undrawn.
- IMGUI windows use the managed `GUI.CallWindowDelegate` for per-window
  layout and skin changes. The [two-window harness](../../../crates/crysirror-unity/tests/fixtures/GuiWindow.cs)
  checks callback order, clipping offsets, control sizes and mouse capture
  on the three 2017.4–2019.4 Mono samples, 2023.2.22f1 and 6000.0–6000.7.
  The 2023 and Unity 6 tests use the 2019.4.9f1 core library with their
  original Unity modules. In 6000.7, the player uses EventIMGUIBindings
  for event selection and the zero-argument EndGUI for layout.
  The Windows IL2CPP check covers delegate identity, without exercising
  a complete window. Window stacking and drag behavior remain incomplete.
- The built-in camera path collects UI Toolkit intermediate renderers,
  copies registration data, filters world-space nodes by layer, scene and
  frustum, and dispatches add, execute and cleanup callbacks. The
  [camera harness](../../../crates/crysirror-unity/tests/fixtures/CameraUIR2021.cs)
  checks geometry, callback order and recovery after a managed exception.
  The Windows x64 IL2CPP 2021.3.33f1 check covers argument transfer only.
  Shadow passes are unsupported. Custom render pipelines and full-game
  world-space panels have not been verified.
- CanvasGroup alpha writes now use the same clamping rules on instance
  and static bindings. The [fade test](../../../crates/crysirror-unity/src/native/bind/ui/canvas_group_native/tests.rs)
  calls the original 2017.4, 2018.2 and 2019.4 Mono accessors with nested
  groups. Negative and positive infinity select the low and high endpoints.
  CrySirror retains the previous value for NaN. RectTransform rejects an
  invalid vector as a unit and keeps the previous layout. The
  [layout test](../../../crates/crysirror-unity/src/native/bind/core/modern_mono_rect_tests.rs)
  exercises all five vector setters on 2019.4.9f1, 2023.2.22f1 and the
  eight tested Unity 6 players. These are compatibility checks on CrySirror
  using original wrappers. Native player parity for invalid input is unverified.
- Nested canvases with `overrideSorting` off now report the sorting order
  of their owning canvas to uGUI raycasters. Previously a visible child
  button could lose pointer events to its own backdrop. The
  [sorting test](../../../crates/crysirror-unity/src/native/bind/ui/canvas_sort_native/tests.rs)
  exercises the instance accessors in 2017.4.24f1, 2018.2.21f1 and 2019.4.9f1.
- ShaderLab property queries can read a declaration when another variant
  lacks a constant buffer register. The [shader reader](../../../crates/crysirror-unity/src/shader.rs)
  merges shared parameters with each variant before linking. Selecting an
  unresolved program for rendering still reports its missing binding.
- Unity [layer submission](../../../crates/crysirror-unity/src/native/session/layer_batch.rs)
  preserves the runtime's 4 MiB packet and 4,096 command limits. Ordered
  canvas draws can span multiple packets in one tick. An oversized 2D
  layer splits between parts or triangles. Depth-dependent geometry cannot
  be split across private depth attachments. Submission is atomic per
  packet. A test submits a 54,000-vertex part between two smaller ones
  and checks vertex attributes in index order, then shrinks the canvas and
  checks that retained layers were removed.
- [IL2CPP finalizers](../../../crates/crysirror-unity/src/player_il2cpp/engine_calls/installed_buffers.rs)
  can run inside an allocation when the bridge already borrows the VM.
  Coroutine wrappers release their handles independently of running
  coroutines. Async operations and material property blocks use their own
  handle tables. The installed tests invoke finalizer thunks with no
  parked CLR and check handle lifetimes.
- The [x64 guest frame boundary](../../../crates/crysirror-unity/src/player_il2cpp.rs)
  now checks the CLR allocation thresholds before retiring the guest
  handles of dead proxies. Guest machine code can allocate objects through
  bindings for many frames without entering the CIL interpreter. A test
  creates rooted and unrooted mirrors, generates allocation pressure and
  verifies the surviving CLR object and guest handle.
- [Transform inverses](../../../crates/crysirror-unity/src/native/world.rs)
  handle collapsed axes at each level of the hierarchy. The Windows x64
  2020.3.33f1 player (RVAs 0x806a77 and 0x1751f4) and Linux x64 6000.7.0f1
  player use zero reciprocal scale when the magnitude is below 1e-9.
- The [RectTransform layout test](../../../crates/crysirror-unity/src/native/bind/core/modern_mono_rect_tests.rs)
  also exercises `SetPivotWithCounterAdjust`, `IsCoplanarWith`,
  `FitInsideCoplanarRectTransform` and `TryFitInsideCoplanarRectTransform`
  through the Linux Mono 6000.6.12f1 and 6000.7.0f1 assemblies. It checks
  pivot compensation, movement, shrinking, null arguments and all six fit
  results. The [implementation](../../../crates/crysirror-unity/src/native/bind/core/rect_fit.rs)
  follows the 6000.7 Linux player for the comparison thresholds. Degenerate
  transforms and arbitrary nonuniform parent scales still need direct
  native comparisons.
- A [GenericBindingUtility harness](../../../crates/crysirror-unity/tools/GenericProperties.cs)
  exercises the original AnimationModule wrappers on Linux Mono 2023.2.22f1
  and eight builds from 6000.0 through 6000.7. It checks curve and field
  discovery, binding, indexed and sequential read/write, object identity,
  integer precision and release. In 6000.2 and later the test uses the
  separate EntityId stream and selects the occupied float slot from the
  wrapper's larger allocation. The harness uses an authored clip and script.
  Full field discovery, SerializeReference paths, native script identifiers
  and the unused tail of mixed channel buffers remain unverified.
- The Linux Mono 2022.3.62f3 direct `CanvasRenderer.GetMesh` call
  returns a lazy view of submitted vertices with recalculated bounds.
  The [mesh probe](../../../crates/crysirror-unity/src/native/bind/ui/canvas_renderer_native/tests.rs)
  mutates the source before the first read, then checks view identity,
  resubmission, clearing and retention of the source mesh.
- In the tested Linux Mono 6000.0–6000.7 builds, `CanvasRenderer.GetMesh`
  returns a separate view of the submitted geometry. Repeated reads reuse
  the same view until replacement or clearing. The canvas harness checks
  the original managed calls, view lifetime and clipped draw packet.
- Linux Mono 6000.6 and 6000.7 expose the combined mesh's entity ID through
  `Renderer.staticBatchIndex` while a MeshRenderer has a live MeshFilter
  mesh and a nonempty static batch range.
- Linux Mono 6000.2–6000.7 supports procedural triangle mesh LOD ranges and
  selection curves through Mesh and MeshData, including read-only snapshots,
  writable copies, application and disposal. Renderer.forceMeshLod selects
  a level for scene and translated shader draws. Desktop pixel tests cover
  scene geometry. Automatic screen-relative selection and imported level
  tables are missing from this path. Shader-path pixels remain unverified.
- On Linux Mono, Unity 6000.6 and 6000.7 can read the name, description,
  flags, type, four default components and texture dimension together from a
  ShaderLab property. In 6000.7, material and global change tracking expose
  separate property and keyword lists. Reading one clears only that list.
  The tracking switch controls future writes and preserves pending entries.
  Integer material and global shader parameters keep their signed 32-bit
  values through constant upload. Custom GPU programs and all command-buffer
  side effects are outside the scope of these checks.
- `Shader.FindTextureStack` reads ShaderLab texture attributes, including
  explicit layer indices. The material test invokes the original public
  method against authored properties on Linux Mono 2023.1.22f1, 2023.2.22f1
  and eight 6000.0–6000.7 builds. The 2021.3.33f1 Windows x64 IL2CPP test
  exercises the installed binding and guest output slots directly. These
  checks cover metadata queries only. They do not exercise virtual texture
  page streaming or GPU sampling.
- Linux Mono 6000.0–6000.7 supports TextCore generation handles. From
  6000.3 onward, temporary handles are retired together at repaint.
  In 6000.3–6000.7, TextLib can shape plain text with a single published
  FontAsset, report UTF-16 and glyph counts, and preserve visual order
  across bidirectional runs. In 6000.5–6000.7, parsed UTF-16 views stay valid
  until the next successful shape, measurement or retirement of their handle.
  The [measurement harness](../../../crates/crysirror-unity/src/native/bind/text_edit/shape/measure.rs)
  compares fixed-point widths, heights, line counts and width limits with
  the Linux 6000.7.0f1 player using authored glyph advances and break tables.
  The eight tested 6000.0–6000.7 Mono modules can measure plain text using
  one published font. The early three use the WhiteSpace enum. Later modules
  use a wrap flag. In 6000.2–6000.4, GetTextRenderingIndices maps glyphs
  to mesh and element indices. A space without ink has neither.
  In 6000.5–6000.7, GetNumCharactersThatFitWithinWidth
  counts UTF-16 units against a fixed-point limit, resetting accumulated
  width on a soft wrap. In 6000.6 and 6000.7, GetLineCount reads the last layout.
  Shaping alone produces no lines.
  [TextLib mesh generation](../../../crates/crysirror-unity/src/native/bind/text_edit/shape/mesh.rs)
  uses the same measurements. In 6000.0–6000.2, the caller receives managed
  arrays. In 6000.3–6000.7, the generation handle owns the mesh and glyph
  records. The managed atlas pass can update the unit UVs in place. A
  changed layout retires that storage. Glyph queries in 6000.5–6000.7
  include UTF-16 ranges and mesh indices. Earlier modules query line height
  through TextSelectionService. TextGenerationInfo exposes line metrics
  from 6000.6 and line start offsets from 6000.7.
  The [native mesh harness](../../../crates/crysirror-unity/src/native/bind/text_edit/shape/mesh/native.rs)
  supplies a single shaped run, authored breaks and font extents to the
  Linux 6000.7.0f1 player. It compares the vertex data before atlas lookup,
  line metrics, character indices and edits across soft wraps. Managed
  tests use an installed font. Neither test verifies final atlas sampling
  or rendered pixels. Independent style overrides, preprocessing, basic font
  feature mode, visibility limits, auto-sizing and ellipsis remain unsupported.
  In 6000.6 and 6000.7, the edit buffer supports UTF-16 selection replacement,
  deletion, alternate cursor moves and composition preview. Selection reads
  the last successfully shaped text, including after disposal of the input
  buffer. Logical offsets and glyph indices account for shared clusters
  and the end caret. The [caret harness](../../../crates/crysirror-unity/src/native/bind/text_edit/shape/navigation.rs)
  checks direction, cluster boundaries, selection collapse and paragraph
  commands. Unity 6000.0–6000.5 passes paragraph endpoints by reference,
  while 6000.6–6000.7 stores them on the generation handle and returns
  change flags. Cut uses the player's isolated GUI copy buffer. Tests
  compare plain UTF-16 runs and authored paragraph descriptors against
  managed calls and isolated 6000.7.0f1 Linux x64 player routines.
  In 6000.0–6000.5, `SelectCurrentWord` returns UTF-16 bounds. In 6000.6
  and 6000.7, `ComputeWordBounds` performs that query, and selection,
  movement and deletion by word update the editor state. The
  [word navigation code](../../../crates/crysirror-unity/src/native/bind/text_edit/shape/navigation/words.rs)
  handles whitespace, punctuation and the paragraph direction.
  `MoveLineStart` and `MoveLineEnd` use the paragraph containing the cursor
  and exclude its line terminator. The caret comparison supplies break tables
  to the native player and checks navigation on those tables.

  TextLib can load little-endian ICU common data, including a package with an
  eight-byte prefix. In 6000.5–6000.7, `TryLoadICUData` can retry after a failed
  load. The first successful package remains active for that guest. A layout
  keeps the break rules selected at shaping time. The [shared text reader](../../../crates/crysirror-text/src/font_face/icu.rs)
  uses the root char, word and line forward tables from ICU 73.2. It still
  uses ICU4X for dictionary refinement. Custom dictionary files, locale
  resource overrides, big-endian packages and other ICU data formats have
  not been verified.

  To reproduce the comparison on macOS, unpack `icudt73l.dat` from the
  [ICU 73.2 release](https://github.com/unicode-org/icu/releases/tag/release-73-2)
  and run `python3 crates/crysirror-unity/tools/textcore_breaks.py /path/to/icudt73l.dat target/icu26 --reference`.
  The [harness](../../../crates/crysirror-unity/tools/textcore_breaks.py)
  generates a second package with POSIX word and loose line rules. Set
  `ICU_PACKAGE` to each generated .dat and `ICU_BREAK_CASES` to its .dat.tsv
  for the ignored `reference_break_vectors` test in crysirror-text with
  `dictionary-segmentation` enabled. The 3,174 vectors use the macOS system
  ICU as the reference. The 6000.7.0f1 guest test checks the player's package
  registration independently. Set `UNITY_ICU_POSIX` to the variant.dat path
  when running the original managed font catalogue test.
  In 6000.6 and 6000.7, graphical line commands move the caret, extend
  selections and delete to the start of a wrapped row. The
  [pointer harness](../../../crates/crysirror-unity/src/native/bind/text_edit/shape/mesh/native.rs)
  checks cursor positions and hits against advances on plain left-to-right
  rows, including clicks exactly on a midpoint or selection endpoint.
  [Vertical selection](../../../crates/crysirror-unity/src/native/bind/text_edit/shape/mesh/vertical.rs)
  uses the generated advances and baseline distances. In 6000.0–6000.5
  the caller supplies the index and can retrieve a UTF-16 substring.
  In 6000.6–6000.7 the handle tracks the selection and the initial drag
  range for snapping to whole words or paragraphs. Page movement and
  borrowed word ranges are available in 6000.7. The latter use the raw
  word boundaries and omit segments containing only punctuation or space.
  With the Linux 6000.7.0f1 player, 25 layouts exercise 1,552 highlight
  ranges, 4,840 vertical actions and 3,231 drag steps. These comparisons
  use single-run left-to-right text. In 6000.0–6000.5 the managed parser
  supplies resolved [link spans](../../../crates/crysirror-unity/src/native/bind/text_edit/shape/mesh/links.rs).
  In 6000.6–6000.7 the [native parser](../../../crates/crysirror-unity/src/native/bind/text_edit/shape/rich.rs)
  handles `<link>`, `<a href>`, `<br>` and `<noparse>`. Link records
  expose the attribute value, ID and hyperlink flag. Generated glyphs
  carry IDs and hyperlink vertex colors. The [parser harness](../../../crates/crysirror-unity/src/native/bind/text_edit/shape/rich/native.rs)
  compares 24 inputs against the 6000.7.0f1 player, including nested
  links and UTF-16 surrogate pairs.
  FindIntersectingLink returns the ID of the first glyph containing
  the point. The player comparison covers 2,004 points with supplied
  spans, including shared edges and gaps between lines. In 6000.5–6000.7
  adjacent links share a rectangle until a line break or unlinked glyph.
  In 6000.7 GetIntersectingLinkText returns the displayed text from the
  first continuous run of that ID. Hover decoration and independent font
  styles are unsupported. Mixed-direction hit testing, desktop IME events
  and the final UI draw remain unverified.
- TextCore system font discovery is limited to outline faces published to
  the current client. Returned paths identify faces inside the player.
  Native desktop font directories remain private. Font substitution order,
  weight and italic fallback chains, and advanced line layout can differ
  from the original player.
- The eight Linux Mono 6000.0–6000.7 samples read OpenType single
  positioning records in design units. Both shared and per-glyph values
  preserve input order and duplicate glyphs. A zero glyph ends the list.
  The 6000.3, 6000.6 and 6000.7 samples also draw individual glyphs into a
  texture using a separate font handle. The harness checks the edited
  pixels against the selected face before publication, including stale
  handle and undersized target errors. Pixel parity with the native
  rasterizer, device corrections and variable positioning are unverified.
  Run `original_font_system_catalogue` with `UNITY_FRAMEWORK_DIR`,
  `UNITY_FRAMEWORK_VERSION` and `UNITY_TEST_FONT` set to the matching
  managed directory, its version and a local TrueType face with GPOS.
  The Linux x64 `original_single_positioning` harness uses
  `UNITY_TEXT_LINUX` pointing to the 6000.7.0f1 player. It supplies the
  font handle and tests the player's lookup parser and marshalling code.
- In the 6000.3–6000.7 Linux Mono samples, TextCore can query mark-to-ligature
  attachments by ligature, by pair, by lookup, or across the loaded face.
  Components retain their own anchor coordinates. In 6000.4 and 6000.5
  the original list overload fills a scratch buffer read by the array
  overload. The `original_ligature_positioning` harness exercises both
  population paths in the 6000.7.0f1 player. Missing component anchors
  remain unsupported. Tests use authored lookup tables in memory.
- TextCore also exposes contextual and chaining substitution records.
  The [shared GSUB reader](../../../crates/crysirror-text/src/font_face/layout/context.rs)
  expands glyph, class and coverage rules. A filtered query tests the
  first input position. Backtrack, input and lookahead sequences stay
  separate. The [managed and player tests](../../../crates/crysirror-unity/src/native/bind/font_engine/context.rs)
  check glyph alternatives, sequence numbers and lookup indices.
  The current-face character map on 6000.4 and 6000.5 uses the same
  Unicode mapping as the handle-based variant.

  Across the eight Linux Mono samples below, all 819 FontEngine internal
  calls have binding candidates. The three sets of positioning and
  substitution tests exercise 89 newly bound entries across versions.
  Ten previously bound queries now return the actual rules for the loaded
  face. The tests do not establish parity for all 819 entries. Counts refer
  to MethodDefs in these specific modules. The two rightmost columns
  include all audited engine modules for each build.

  | Linux Mono sample | FontEngine entries | Newly bound | Empty queries fixed | Unbound before | Unbound after |
  | --- | ---: | ---: | ---: | ---: | ---: |
  | 6000.0.85f2 | 92 | 6 | 2 | 705 | 699 |
  | 6000.1.17f1 | 92 | 6 | 2 | 733 | 727 |
  | 6000.2.15f1 | 92 | 6 | 2 | 751 | 745 |
  | 6000.3.30f1 | 113 | 15 | 0 | 978 | 963 |
  | 6000.4.12f1 | 101 | 13 | 2 | 990 | 977 |
  | 6000.5.11f1 | 101 | 13 | 2 | 1165 | 1152 |
  | 6000.6.12f1 | 114 | 15 | 0 | 1288 | 1273 |
  | 6000.7.0f1 | 114 | 15 | 0 | 1451 | 1436 |

  To run the managed checks, supply the matching framework, its supporting
  assemblies including `Unity.Scripting.dll` when present, and a local
  font with GPOS and GSUB tables. For the guest checks also set
  `UNITY_TEXT_LINUX` to the Linux x64 6000.7.0f1 `UnityPlayer.so`.

  ```sh
  cargo test --locked --offline --profile dev-release -p crysirror-unity --lib --features il2cpp-guest -- --ignored --nocapture original_font_system_catalogue original_single_positioning original_ligature_positioning original_contextual_substitution
  ```

- Explicitly stepped low-level 2D worlds in 6000.3–6000.7 support attached
  shapes, discrete collision response, contact queries and polling contact,
  hit and trigger events. Face contacts can carry two points with separate
  feature IDs, persistence and impulses. In 6000.7, contact and trigger
  events track the first overlap and last separation of shape groups.
  Open and closed chains expose segment handles, material changes and
  queries. Chains can update vertices in place from 6000.5. Worlds, bodies,
  shapes, chains and joints track owner objects and separate public and owner
  data. Distance, fixed, hinge, slider, wheel and relative joints apply
  impulses at the two anchor frames. Ignore joints suppress collisions.
  The solver supports polling force and torque threshold events. The
  6000.7 definitions can align anchors and axes at creation. The harness
  checks motion, off-centre impulses, force limits and handle lifetimes.
  Results may differ from Unity in coupled contacts and long joint chains.
  Body update events can be polled after simulation. World queries include
  filtered overlaps, ray and convex casts, and capsule moves with velocity
  clipping. The PhysicsCoreBodies harness exercises these queries, pair
  manifolds and two-body time of impact through the 6000.3–6000.7 managed
  assemblies. Unsorted hit order, bounds near the broad-phase margin and
  chain seams can differ from Unity. Time-of-impact queries are explicit.
  FixedUpdate and Update worlds advance in the corresponding player loop
  phases. Script worlds advance on explicit simulation. The harness checks
  both the built-in loop and a loop installed through PlayerLoop.SetPlayerLoop.
  It checks parent order, projection, disabled writes, recycled handles,
  interpolation and extrapolation through the original managed modules.
  From 6000.5 it also checks pre-script synchronization, custom planes and
  tween callbacks. In 6000.7, batch pose writes skip stale handles and
  reject duplicate or missing transforms and mixed worlds before changing
  poses. `GetOwnedTransforms` collects body transforms and transforms of
  shape and joint components, keeping each once in traversal order.
  In 6000.5–6000.7, the original managed transform watcher receives batched
  changes and separate parent hierarchy notifications. Tests check duplicate
  subscriptions, inherited changes, reentrant writes, unregistering and all
  four delivery modes. The harness sets nondefault modes in the host.
  Native dirty flags for animation and reparent operations need further
  player comparisons.

  During Mono startup the adapter resolves the project's low-level settings
  from Physics2DSettings in 6000.3–6000.4 or PhysicsCoreProjectSettings2D
  from 6000.5. It snapshots the world, body, shape, chain and joint
  definitions. Explicit constructors with `useSettings=false` retain the
  built-in defaults. Project contact filtering applies to both CanContact
  and simulation unless a world overrides it. Disabling automatic simulation
  leaves explicit stepping available.

  Reading a world definition returns current settings. Assigning one
  updates the existing world, retaining its handles, callback targets
  and simulation time. In 6000.7 a plane change listener sees the new
  transform plane before gravity changes. The extension-only write used
  by snapshot restoration preserves the solver state. Complete snapshot
  creation and restoration remain unsupported. Draw settings can travel
  in a definition, but debug geometry submission still needs a renderer.

  A body definition reads back the current pose and velocities. Writing
  the full definition preserves attached shapes and joints, invalidates
  old contacts and reapplies motion constraints. In 6000.7 the stored
  mass configuration is independent of the mass computed from shapes.
  An extension-only write can change the mass overrides and transform
  write mode without moving the body or replacing the current contact.

  `simulationWorkers` limits parallel work in the integration and pose
  update stages. Small worlds run serially. Joint, contact and managed
  event processing stay ordered. Run `tools/test_physics_core.py` from
  the Unity crate with `--workers 1` and `--workers 2` to check the
  effective count and motion of 517 bodies under both pool limits.

  The project length scale controls linear slop, speculative distance,
  the AABB margin and the large-world limit. The chain vertex check and
  capsule mover projection also scale their tolerances. A project with
  2.5 units per metre rejects a 0.008-unit edge accepted at unit scale.

  Safety locks default to enabled. World and member calls take per-world
  read or write guards. Mixed spans conservatively guard all live worlds.
  A simulation callback can read its own world. Turning the switch off
  leaves Rust storage synchronization in place. Tests exercise the managed
  switch, concurrent reader and writer exclusion, and cleanup on errors.
  Exact worker scheduling, contended callback ordering and native behavior
  on other platforms remain unverified. The 6000.7 harness also exercises
  world names, owner-key rejection, UTF-16 truncation and empty names.

  In 6000.5–6000.7, standalone PhysicsHandle values use a separate pool
  with world ID 65535. Single and batch creation share a free list.
  Destroying a handle increments its generation. Releasing a NativeArray
  leaves the handles it contained valid. The harness checks reuse order,
  stale and duplicate releases, invalid counts and allocator rejection.

  Tests decode authored manager records and exercise settings constructed
  by each original managed module, including a custom layer above 31.
  The two paths still need a combined test with a shipped project that
  references a custom asset. The default draw palette and scales use the
  6000.7 Linux player as reference. Earlier native players, debug rendering
  output and actual worker counts remain unverified. Transform jobs use
  a single executor. Platform-specific capacity limits remain unverified.
  Run [test_physics_core.py](../../../crates/crysirror-unity/tools/test_physics_core.py)
  with the Unity lib test binary, full player version and Managed directory.
  Transform targets set the center-of-mass velocity and angular velocity
  for the requested time interval. Explosions apply a signed impulse per
  unit of projected width, with distance falloff and off-center torque.
  Tests cover sleeping bodies, compound shapes and the 6000.7 trigger
  option. The native reference for these operations is the 6000.7 Linux
  player. Earlier builds were checked through their managed assemblies.
  Wind applies drag to circles, capsules and polygons, with lift on capsules
  and polygon edges. Off-centre loads exert torque. From 6000.6, wind and
  buoyancy accept shapes, bodies and bounds. Buoyancy uses the submerged
  area and centroid, with flow and damping limits per body. WakeTouching
  wakes sleeping contact neighbours even with reporting disabled. Trigger
  overlaps do not transfer wake. In 6000.7, mass, centre and inertia overrides
  survive a rebuild from shapes. Standalone chain segments can be built
  from 6000.5 and updated in place from 6000.7.
  Explicit steps invoke managed pre/post simulation hooks. Bodies, joints,
  contacts and triggers deliver events to weak callback targets. Scripts can
  reject contacts before solving. From 6000.7 they can also edit manifold
  points and normals. The harness checks changes to the physical response,
  unbinding a target during dispatch and collecting unreachable targets.
  Continuous collision detection clips fast dynamic bodies against static
  shapes. Enabling fast collisions on a body includes moving targets except
  other fast-collision bodies. The next step solves the clipped contact
  before integrating again. The 6000.3–6000.7 harness checks thin walls,
  one-sided edges, rotating capsules, moving barriers, rejected callbacks,
  swept triggers and per-body thresholds. Reset clears events and simulation
  time only when the world is empty and keeps its settings. The native
  reference was the 6000.7 Linux player. The harness runs the original
  managed assemblies against CrySirror.
  Contact recycling preserves the reference normal and projects the moving
  anchors onto it until the relative travel or rotation exceeds the limit.
  The world controls the distance. From 6000.5 either body can opt out.
  From 6000.3, contact frequency and damping control overlap recovery per
  substep. Contact speed caps the separation bias. Static contacts double
  the frequency after the substep cap. In 6000.7, bounce iterations revisit
  the contact graph and bounce propagation includes non-elastic neighbours.
  The harness checks resting compression, live tuning and a three-body
  collision. CrySirror reconstructs starting separation from the normal
  speed after advancing the bodies. Rotating, multi-point impacts can
  differ from the native solve.
  Warm starting uses the previous impulses for contacts and joint rows.
  The harness checks cumulative drift, rotation, separation, a stack and a
  hanging chain with warm starting on and off. Numerical comparisons
  with the native solvers are still pending. Joint debug drawing,
  project-specific settings and automatic scene updates still have gaps.
- Manual sub-emitters support immediate bursts. Delayed and repeating
  bursts, automatic events triggered by script, and exact parent curve
  sampling and random sequences still need work.
- ParticleSystem per-particle trails retain circular histories. The
  [Mono harness](../../../crates/crysirror-unity/src/native/bind/particles/trails.rs)
  checks SetTrails, GetTrails, Clear, three Simulate steps and both
  BakeTrailsMesh overloads on 2023.2.22f1 and eight 6000.0–6000.7 module
  sets with the 2019.4.9f1 core library. The Windows x64 2021.3.33f1
  [IL2CPP harness](../../../crates/crysirror-unity/src/player_il2cpp/engine_calls/lists/trails.rs)
  checks list identity and snapshot transfer. A separate comparison with
  the [player update function](../../../crates/crysirror-unity/src/native/bind/particles/trails/history.rs)
  checks all four slots through 11 steps and 63 seed and ratio cases.
  History sampling occurs at observed simulation steps and presentation.
  Intermediate substeps in a large time jump, detached trails after death,
  ribbon mode, dynamic texture offsets, randomized curves and gradients,
  and direct display of trail materials still need work. Baked geometry
  tests use authored points and do not establish game pixel parity.
- The [particle texture harness](../../../crates/crysirror-unity/src/native/bind/particles/texture_bake.rs)
  uses the original 2023.2.22f1 and 6000.0–6000.7 managed methods with
  the 2019.4.9f1 core library. It bakes a position stream with and without
  indices, switches between per-vertex and per-particle output, reads
  negative and above-one coordinates through GetPixel and checks texture
  reuse. It also compares a trail's coordinates and indices with the baked
  mesh. Isolated arithmetic blocks from the 6000.7.0f1 Linux x64 player
  provide 144 texture dimension cases and 12 billboard index cases.
  Stretched billboards, custom streams, complete mesh particle semantics,
  trail texture choice under all flags and float precision in GPU shaders
  remain unverified or incomplete. These tests exercise CPU readback.
- [Profiler memory counters](../../../crates/crysirror-unity/src/native/bind/instrument.rs)
  use the CLR's allocation charges for objects in the nursery and the old
  generation. Mono queries include object slots and reserved heap capacity.
  The total queries also include loaded metadata and runtime native buffers.
  These figures do not cover all renderer, asset and driver allocations or
  represent process RSS. The counters track object charges at allocation,
  so later changes in the size of host field maps are outside this measure.
  [GetTotalFragmentationInfo](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Profiling.Profiler.GetTotalFragmentationInfo.html)
  counts recycled slots, the unused contiguous slot tail and retained no-GC
  buffers. A short output array collects overflow in its last bin.
  [ProfilerMemory.cs](../../../crates/crysirror-unity/tools/ProfilerMemory.cs)
  exercises the original managed methods through the runtime with an array
  kept across a minor collection, a native buffer and an explicit full collection.
  Of 44 Mono module sets checked, 36 expose these calls. The tests exercise
  81 unsigned 32-bit and 124 signed 64-bit native entries across those sets,
  including the ten fragmentation entries in 2023.1–2 and 6000.0–7.
  The eight earlier samples through 3.1 contain none of these queries.
  Run [test_profiler_memory.py](../../../crates/crysirror-unity/tools/test_profiler_memory.py)
  with the Unity libtest binary, version, target and Managed directory.
  It reads the actual method declarations with `monodis` and compiles the
  matching harness with `mcs`. Use `--netstandard` for newer modules and
  `--player` to check the native registration for 2019.1.15f1 Win64.
  On Win64 nondevelopment Mono players, `TakeSnapshotInternal` in
  2019.1.15f1 and 2019.2.23f1 and `StartOperation` in 2019.3.17f1
  return without completing the request. The original managed wrapper
  cancels duplicates while retaining the first delegate. The
  [2019.2 and 2019.3 tests](../../../crates/crysirror-unity/src/native/bind/instrument/snapshot19.rs)
  check both PE registrations and exercise duplicate requests, collection
  and explicit completion through the managed modules. Snapshot file
  creation and development players remain unverified.
- On Linux x64 Unity 6 Mono, the [Baselib file event queue](../../../crates/crysirror-unity/src/native/bind/runtime_services/file_io/event_queue.rs)
  delivers callbacks for the application's worker to invoke. Open, positional
  reads and deferred close use domain-local handles. Each completion carries
  the original request tag. Queue shutdown wakes a waiter without replacing
  its output rows. The [Linux player comparison](../../../crates/crysirror-unity/src/native/bind/runtime_services/file_io/player_tests.rs)
  drives the 6000.7.0f1 player routines with in-memory file operations.
  This check covers callback order and results, not parallel I/O throughput.
- Unity 6 [virtual texturing](../../../crates/crysirror-unity/src/native/bind/virtual_texturing.rs)
  calls that require a provider raise the player's disabled-device exception.
  The inventory records this path separately as `vt-disabled`. The
  [resolver harness](../../../crates/crysirror-unity/src/native/bind/virtual_texturing/player.rs)
  checks allocation, resize, release, feedback recording and layer
  sizes. Four request functions per profile have only validation and
  error handling (`vt-request-validation`). Valid procedural stacks,
  tile streaming and GPU feedback execution still need a provider.
- [Player log callbacks](../../../crates/crysirror-unity/src/native/bind/runtime/log_callbacks.rs)
  use the managed `Application.CallLogCallback` dispatcher. The
  [event harness](../../../crates/crysirror-unity/tests/fixtures/PlayerLog.cs)
  checks repeated Unicode messages, severity, subscriber removal and the
  main-thread filter. The worker test changes the recorded thread identity.
  It does not exercise parallel managed execution. A log with no supplied
  trace delivers an empty stack string.
  For the 2023.1–2 and 6000.0–7 Mono samples, the harness also exercises
  eight [ShaderKeywordSet operations](../../../crates/crysirror-unity/src/native/bind/shader_keywords.rs)
  outside an editor shader preprocessing callback. These report an error
  without changing runtime keywords. Queries return false or a typed empty
  keyword array. The Linux 6000.7.0f1 player test checks diagnostic selection
  at the native formatter and registration of the log callback. Other
  versions use the matching CoreModule wrappers without a native player
  comparison. This does not implement editor preprocessing.
- [Graphics device settings](../../../crates/crysirror-unity/src/native/bind/device_settings.rs)
  read the project's initial depth mode and preserve subsequent writes.
  Forced mode and automatic mode have separate effective policies.
  The renderer preserves depth between passes, so automatic mode keeps
  stored depth. The mode query does not verify transient GPU allocation.
  The [CoreModule tests](../../../crates/crysirror-unity/src/native/bind/device_settings/framebuffer_tests.rs)
  cover depth and the two debug floats in 2019.2–4, 2023.1–2 and
  6000.0–7 samples. The 2019.3–4 tests also exercise the project
  upgrade flag and paper-white setting. The 2023 and 6000 tests check
  [SDR display queries](../../../crates/crysirror-unity/src/native/bind/device_settings/hdr.rs)
  and managed exceptions for unavailable HDR properties. Native comparisons
  use Linux 6000.7.0f1 player code with controlled settings and display
  records. Real HDR output, XR and graphics-job scheduling remain unverified.
- [Experimental VFX camera buffers](../../../crates/crysirror-unity/src/native/bind/vfx/camera.rs)
  record the main camera and combine the active effects' buffer requests
  before simulation. The 2019.1.15f1 Win64 player supplied the reference
  for the request loop and three texture slots. The managed harness
  covers 2019.1.15f1 and 2019.2.23f1 with authored graph records. It checks
  tag changes across frames, inactive objects, paused effects, invalid
  flags and clearing individual bindings. The original `get_culled`
  getter on both builds reads the visibility of the VFXRenderer on the
  same object through the adapter. The harness publishes visibility
  directly. GPU graph execution, camera processing and live particle
  counts remain unverified. The 2019.2 buffer loop was not compared.
- [VFX graph queries](../../../crates/crysirror-unity/src/native/bind/vfx/systems.rs)
  read system names, particle and spawn system names, output events and
  exposed coordinate spaces from the assigned asset. Tests call the
  original 2023.2.22f1 and eight 6000.0–6000.7 managed module sets with
  the 2019.4.9f1 core library and authored graph records. They check name
  order, duplicates, list reuse, missing IDs, null arguments and asset
  detachment. These queries do not establish simulation, computed bounds,
  GPU execution or rendering of VFX Graph systems.
- Unity 6 particle force fields expose nine parameter curves through the
  managed conversion routines. Applying those forces to live particle
  trajectories remains unsupported.
- Windows Mono 2019.1.15f1 and 2019.2.23f1 UIElements store the transform
  index, clip index and flags as three floats in each 36-byte vertex.
  The [UIR device](../../../crates/crysirror-unity/src/native/bind/uir/device.rs)
  snapshots upload ranges before the caller releases their storage.
  A fence retires only earlier writes. Draws and synchronization drain the queue.
  The [managed harness](../../../crates/crysirror-unity/tools/UIR2019.cs)
  uses the original modules to submit indexed geometry. The
  `managed_early_uir_pipeline` test checks both scissor origins, the 2019.1
  clipping buffer and 2019.2 pixel clip rectangles, and verifies callback
  order across subscription and removal. With `CRYSIRROR_UNITY_TEST_PLAYER`
  set to the desktop binary, it also checks pixels inside and outside
  the resulting clipped shape in an offscreen render.
  Device release and recreation are simulated. Physical resets, edge and
  SVG shading, and in-game panels on these two builds remain unverified.
- The Windows Mono 2019.1.15f1 and 2019.2.23f1 Experimental U2D
  `SetDeformableBuffer` takes a vertex count. The byte overload belongs
  to the later API. The [sprite harness](../../../crates/crysirror-unity/tools/SpritePositions2019.cs)
  supplies a `NativeArray<Vector3>` view to the original managed method.
  The `experimental_2019_renderer_positions` test uses a quad and a
  test material. It checks missing sprites, a wrong length, live changes
  to a vertex, unchanged UVs and indices, expired storage and deactivation.
  It reads the geometry submitted for drawing. The native position mask
  was checked only for 2019.1. Imported meshes, atlases and on-screen
  animation in games on those versions remain unverified.
- The Windows Mono 2019.1.15f1 AudioModule uses
  `Unity.Experimental.Audio`. Its graph handle is 16 bytes. Nodes and
  command blocks also carry the graph's handle. Manual graphs mix a full
  buffer per call, and `ReadMix` takes the total number of floats across
  channels. The default graph is driven by the player's audio tick.
  [Graph and provider tests](../../../crates/crysirror-unity/src/native/bind/dsp/legacy.rs)
  use the original module with controlled buffers. The Windows guest test
  maps only the native query routines and checks them against a constructed
  graph and provider. Set `UNITY_FRAMEWORK_DIR` to the Managed directory
  and `UNITY_AUDIO_PLAYER` to that build's Mono UnityPlayer.dll. Run
  `native::bind::dsp::legacy` and `original_2019_1_imported_provider`
  with `--include-ignored` and the `il2cpp-guest` feature.
  The clip harness uses authored PCM in the imported clip cache. The
  original UInt8 and SInt16 DSP reads raise `UnityException`. Float reads
  consume whole frames.
  The [2019.1 job harness](../../../crates/crysirror-unity/tools/DspGraph2019_1.cs)
  uses the original managed audio job producer with authored jobs and
  providers. Build it as `Unity.Audio.Tests.dll` against the same Core,
  SharedInternals and Audio modules. Set `UNITY_AUDIO_HARNESS` to its path
  and run the ignored `original_job_pipeline` test once per
  `UNITY_AUDIO_CASE` (`Run`, `Curves`, `Providers`). Omit this test when
  running the module tests without the harness. All 26 remaining audio
  entries in this sample were called. Checks include individual stereo
  samples, per-frame gain and attenuation, queued updates, fence state
  across a mix, callbacks, releasing nodes and removing a provider.
  Four native request queries were also tested on controlled memory.
  Mixing runs synchronously. Waiting on a pending update before its mix,
  worker scheduling, physical output and a retail game using this ABI
  remain outside the verified path.
- Linux Mono 2020.3, 2021.3 and 2022.3 share the CPU DSP mixer when
  the player ABI and the layouts of the handle, node and execution record
  match. A failed buffer write leaves unread PCM in the provider. Clip
  providers can loop back to the start of the clip or to the initial
  offset. The legacy video manager can feed an AudioSource or direct
  output and updates the pull texture on frame changes. Hardware output
  timing, multiple simultaneous tracks and split alpha need separate tests.
- The [Linux Mono harness](../../../crates/crysirror-unity/tools/test_linux_mono.py)
  takes a Unity library test binary, exact version and matching player
  Managed directory. It generates a one-second stereo WebM with FFmpeg
  and checks the texture, track metadata, playback events and provider
  samples. The graph command and PCM probes require the earlier handle
  layout, through 6000.2. In 6000.3 and later the graph probe checks
  clocks, validity and buffers only. These tests run managed calls against
  CrySirror and do not compare samples with the native player mixer.
  The three LTS builds also exercise motion stream copying and articulation
  drives. The file tests on 2021.3 and 2022.3 use the virtual filesystem.
  Pass `--render-only` to run batch rendering and GUI checks separately.
  For 2022.3 and later, provide a base library in the harness directory
  and use `--netstandard /path/to/netstandard.dll` if required by `mcs`.
  The harness checks the number of tests actually run.
  Full root motion extraction and multi-axis PhysX parity remain unverified.
- `AudioSettings` keeps its configuration in the player session. A new
  player reads the serialized AudioManager when a modern type tree is
  available. DSP hooks use the selected buffer size, and disabling audio
  silences active sources and stops provider and hook output rings.
  In Unity 6 the native channel query and the managed `ChannelCount`
  helper differ on invalid modes. The native query returns zero and the
  managed helper throws. The driver's mode sets the speaker cap.
- The 6000.5–6000.7 enhanced configuration retains the distinction between
  DeviceNative and explicit stereo at 48 kHz. CrySirror currently accepts
  these two output settings and rejects enhanced requests that would need
  another layout or sample rate. The original device reopen path, surround
  playback, device change events and voice-limit enforcement remain unverified.
  The [audio settings harness](../../../crates/crysirror-unity/tools/lifecycle_smoke/audio_settings.py)
  takes a libtest binary, exact release and Managed directory. It uses
  authored manager fields and checks PCM before, during and after disabling
  audio. The eight 6000.0–6000.7 Linux Mono runs cover both the classic
  configuration and the enhanced calls where present. Across those builds
  14 previously unbound entries were exercised (four distinct signatures).
  `original_speaker_mode_native` also executes the 6000.7.0f1 Linux player
  routines with controlled manager memory and no physical audio driver.
- AudioMixer snapshot transitions apply per-parameter curves for a single
  destination and normalize nonnegative weights for linear snapshot blends.
  Repeating the same single destination retains transition progress.
  If the start reference cannot resolve, the first serialized snapshot
  slot selects the initial state by GUID, even if the constant table has
  a different order. A null first slot leaves the mixer without a target.
  This does not establish the separate `HasValidSnapshots` status flag.
  The seven curve modes match 385 numeric samples from the Windows x64
  2021.3.33f1 player. Linux Mono 6000.0–6000.7 tests call the original
  managed APIs with test snapshots and check group gain and pitch. These
  tests do not exercise a physical audio device.
- Audio random-container metering uses the mixer PCM window. Meter decay
  and smoothing have not been matched against a hardware audio device.
- Early standalone builds use the CLR’s built-in core types. The 2.0–2.5 core libraries examined have a public key without the PublicKey flag and cannot be loaded directly.
- Experimental 5.6 SRP supports selected unlit draws, camera setup, light culling and submission. Later SRP paths cover selected 2017.4, 2018.2 and 2019.4.9 versions.
- The Universal Render Pipeline of 2019.4–2022.3 and 6000.0–6000.6 runs its own managed code; the shared renderer draws the scene it selects. The sun's shadows come from the renderer's screen-space mask, so transparent surfaces receive none. Of its post effects, bloom, tonemapping, colour adjustments, vignette, bokeh depth of field and the lookup table are shown; white balance, hue shift, the other grading curves, Gaussian depth of field, motion blur, lens distortion, chromatic aberration and grain are not. Shadows of additional lights and the clustered lights of Forward+ are not shown, and commands that render meshes into project textures are skipped with a warning. HDRP has no renderer path.
- The 2019.4 batch renderer uses the original v1 visibility arrays.
  The newer v2 ABI uses draw commands. Indirect and procedural submissions,
  non-camera culling views and arbitrary shader metadata remain unsupported.
- `GraphicsStateCollection` (6000.0–6000.7), VFX Graph (2019.1–6000.7 CPU state/spawner APIs), `RayTracingAccelerationStructure`/`RayTracingShader` (`Experimental.Rendering` and `Rendering` namespaces), `AudioRandomContainer`/`AudioSource.resource`, `ArticulationBody` (including analytical dense Jacobian, gravity and drive-force queries), `TextureMipmapLimitGroups`, selected `LowLevelPhysics2D` geometry queries (6000.3+) and desktop-safe `AndroidJNI` stubs are bound; GPU compute shader execution, hardware DXR ray tracing and HDRP remain outside the software/CPU player path. Any remaining unbound call raises an error that names it.

<!-- vndb:begin -->

## Unverified games (3,107)

[VNDB catalog](../README.md#vndb-catalog) · 2026-12-15 · Unity

At least one release uses the listed engine. **Unverified** means this page has no CrySirror run result for that game.

| Browse by title | Games |
| --- | ---: |
| [10 Days with My Devil – Change your image](../games/unity/01.md) | 400 |
| [Changye de Bianji – Fain Inbuden &#126;Uruwashiki](../games/unity/02.md) | 400 |
| [Fairy Boyfriend Otome Ro – Intou Yobanashi &#126;Ai to S](../games/unity/03.md) | 400 |
| [Intoxicant – Mercury Elopement Syndro](../games/unity/04.md) | 400 |
| [Merry Bunny Garden – Project Stormwatch's 202](../games/unity/05.md) | 400 |
| [Prolegomena To a Hyperdi – Spiritual Bond ～Breaking](../games/unity/06.md) | 400 |
| [Spiritus Sanctus – Traveler - The AI Story](../games/unity/07.md) | 400 |
| [Travel through the adult – Zvychajnyj den'](../games/unity/08.md) | 307 |

<!-- vndb:end -->

## Implementation and references

- [Adapter guide](../../../crates/crysirror-unity/README.md)
- [Implementation](../../../crates/crysirror-unity/src)
- [Installed-game detector](../../../crates/crysirror-launch/src/detect/unity.rs)
- [Managed runtime (.NET) guide](../../../crates/crysirror-dotnet/README.md)
- [IL2CPP compatibility guide](../../../crates/crysirror-il2cpp/README.md)

