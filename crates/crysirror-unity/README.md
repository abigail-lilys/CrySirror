# crysirror-unity

Bounded readers for Unity 4.x player data (serialized file format 9 without
type trees), producing engine-owned data: object tables, GameObject/Transform
hierarchies, MonoScript names, Texture2D level 0 (Alpha8, ARGB4444, RGB24,
RGBA32, ARGB32, DXT1, DXT5), Material properties, Font TrueType data, Sprite
rects, uncompressed Mesh vertex/index data, renderer material lists, shader
names, `ResourceManager` paths and `BuildSettings` levels. `managed.rs`
decodes MonoBehaviour fields under a consumer-supplied schema (see
`tools/unity_managed_schema.py`); `gltf.rs` assembles hierarchies into GLB for
the world renderer. The default asset reader opens serialized data without executing scripts.

## Unity 1.x assets

The serialized reader supports the big-endian format 5 files found in
Unity 1.5 Web Player builds and the Unity 1.6.1 macOS standalone player.
It reads the recursive type trees and 32-bit object references from the
original files. The original Web Player ZIP supplies the build version
through `Data/version.plist`.

The `legacy-web` feature builds a tool that inventories serialized objects
and imports static scenes through CrySirror's shared GLB pipeline.

```sh
cargo build --release -p crysirror-unity --features legacy-web --bin crysirror-unity-assets
target/release/crysirror-unity-assets inspect ShaderMatrix.unityweb
target/release/crysirror-unity-assets scene ShaderMatrix.unityweb shader-matrix-scene
target/release/crysirror-unity-assets scene GooBall.app/Contents/Data/level3 gooball-scene
```

The scene import uses the highest mesh LOD and the available material
textures. ShaderLab materials use the shared shader mapping, which may
approximate the original. This static importer is independent of the
standalone Mono path below.

The asset reader also handles the recursive formats observed in Unity 2.x
and 3.x and the framed type trees used in Unity 6.6, 6.7 and 7.0 beta.
UnityFS 9 archives use the per-block storage offsets recorded by the writer.
See the format and Mono validation.

The static importer also loads the format-6 Island projects supplied with
Unity 2.1.0f5, 2.5.1 and 2.6.1. For an Editor project use
`crysirror-unity-assets scene "$project/Assets/Islands.unity" "$output" --asset-root "$project"`
so the references can resolve through its `Assets` and `Library` directories.
See the Unity 2.x asset validation.

The original Unity 3.2.0f4 and 3.3.0f4 Bootcamp projects use format-8
geometry. Supply their project directory with `--asset-root` and the original
Player's `unity default resources` with `--stock-resources`. See the
Bootcamp asset validation.
The AngryBots asset validation
covers the original Unity 3.4.2f3 and 3.5.7f6 projects and stock resources.

## Standalone player bootstrap (adopt)

The desktop `crysirror play` registry tries this adapter after specialized game
adapters. It matches a Windows executable to its sibling `*_Data`, checks the
build managers, first level and scripting backend, and reads assets through
the client storage capability. Select the executable if a directory contains
multiple complete Unity players.

For pre-versioned standalone builds select the macOS `.app` directory
(`Contents/Data/mainData` and `Contents/Resources/UnityEngine.dll`) or a
Windows executable with `mainData` and `Managed/UnityEngine.dll` in its
data folder. The framework's module identity selects the ABI. Format 5 is
paired with 1.2.2, 1.6.1 and 1.6.2, format 6 with 2.0.0, 2.1.0, 2.5.1 and
2.6.1. The MonoManager identifies script modules by file and language key.
The loaded assembly manifest supplies the type identity. The first scene
shares `mainData` with the managers, and the next one uses `level0`.
The original Web Player, editor projects and unrecognized framework builds
are outside this boot path.

In the 1.x ABI, class 150 is GooLattice. Its seven scalar settings,
enabled state, up basis and local force accumulation are implemented.
The force solver and mesh deformation remain unavailable. Later profiles
retain their own mapping for PreloadData. Class 33 maps the old LodMesh
reference to the shared MeshFilter path. Frame selection in animated
textures accounts for the whole mip chain of preceding images.

The format 5 tests exercise the original managed wrappers. Set
`UNITY_FRAMEWORK_DIR` to the directory containing the original
`UnityEngine.dll` and set `UNITY_FRAMEWORK_VERSION` to its matching version.
Run the publisher test only for the 1.6.1 framework that declares it.

```sh
export UNITY_FRAMEWORK_BACKEND=mono UNITY_FRAMEWORK_TARGET=macos
export UNITY_FRAMEWORK_OUT="$PWD/target/unity-bindings-$UNITY_FRAMEWORK_VERSION"
cargo test --release -p crysirror-unity --features player --lib \
  mono_inventory::standalone_framework -- --ignored
for check in original_format5_components original_format5_graphics \
  original_format5_mesh_and_web original_lattice_settings original_legacy_animation
do
  cargo test --release -p crysirror-unity --features player --lib "$check" -- --ignored
done
```

The inventory records candidate callbacks per module identity and method
token. The immediate GL path supports one texture stage and a subset of
application blend pairs. Setting the texture environment color preserves
state, but arbitrary fixed-function combiners are unavailable. Pixel light
queries use enabled lights and bounds, without the original hardware ranking.
Synchronous WWW.GetURL accepts scoped file URLs. Network transfers still
require asynchronous WWW. Standalone LoadUnityWeb issues the player warning.

The 1.6.1 GooBall extension uses `player::register_with_legacy_services` for
per-client publisher services. Without an authorized provider, identity,
registration and update-page requests fail explicitly and the version
poll reports no available record. The harness tests dispatch with a test
provider. It never opens a browser, registers a product or contacts a server.

The [Unity 2–4 validation record](../../docs/validation/unity-2-4-mono-2026-12-24.md)
lists 17 standalone Mono module identities with binding candidates for all
36,505 internal calls. The legacy terrain renderers share height edits with
terrain sampling, geometry and patch queries. Static shader parameter
storage alone does not execute the original GPU programs.

In 2.0.0, `AnimationClip.SetKey` submits the credential to the client's
`LegacyServices::verify_curve_key`. Without verification, `SetCurve` logs
an error and leaves the clip unchanged. `Caching.Authorize` forwards
the original request to `LegacyServices::verify_cache_request`. Failure
leaves the current cache unchanged. Verified namespaces use the same
bounded, client-local in-memory cache. No publisher trust provider is
installed by default.

To exercise the local harness, provide a matching UnityEngine.dll and
Mono's C# compiler. No Unity binaries are distributed. This example uses
the 1.6.1 Mac profile. For Windows 2.5.1 use `--format 6` without `--mac`.

```sh
export UNITY_EARLY_BOOT="$PWD/target/early-unity-harness"
python3 crates/crysirror-unity/tests/fixtures/early/build.py \
  /path/to/UnityEngine.dll "$UNITY_EARLY_BOOT" --format 5 --mac
cargo test --release -p crysirror-unity --features player --lib \
  original_early_boot_and_script -- --ignored
cargo test --release -p crysirror-launch --features unity-player --lib \
  detect_pre_versioned_player -- --ignored
```

The harness supplies its own scenes and C# code. A successful run checks
callback order, level replacement and return, coroutine ownership, camera
clear commands and rejection of an unresolved script. It does not establish
playability of a commercial game. The optional `UNITY_FRAMEWORK_WITH_CORELIB=1`
inventory pass uses the matching `mscorlib.dll` beside the module for the
compact 3.0/3.1 profiles. Compare its results separately from a framework-only
scan.

For Mono builds the adapter loads the game's own managed assemblies into the
CrySirror Rust CLR. The build's startup lists determine the callback order.
The first build scene provides active objects, script identities, execution
order and serialized component fields. Supported field shapes are restored
before dispatching `Awake`, `OnEnable`, `Start` and per-frame `Update`.
Application identity comes from the installation and frame timing from the
host. Both SceneUtility queries use the ordered paths in BuildSettings.
Managed execution uses the game CLR profile with explicit Unity bindings.
For Unity 2017.4 through 2019.4, see the Mono player validation for installed-game runs, original managed API checks and remaining coverage.

A handler is written once for an operation and registered through
`native/bind/mod.rs`, which finds the declaration this framework really has:
the verified 1.x relay (`early_wrappers.rs`), the by-reference or returning
form of 2.x–2022 (`native_forms.rs`), or the generated managed wrapper of
2023.1 and later (`generated_wrappers.rs`). Calls that were renamed or took
other operands are arranged in `historical_calls/`, `historical_names.rs` and
`modern_calls.rs`. A callee that cannot be identified stays unbound, and an
unbound call fails with its name.

### Mono player native subsystems

These Unity 2017.4–2019.4 internal-call families are adopt-mode
implementations over CrySirror capabilities (`src/native/bind`):

- `unet.rs` binds the Windows Mono low-level networking configuration and
  transport generations separately. Hosts communicate inside one managed
  domain. Connection and topology snapshots outlive their source wrappers.
  Transport polls deliver delayed events and broadcast discovery. The CLR
  invokes callbacks outside the transport lock. Local messages have no UDP
  headers. No host sockets, remote relay, TLS or native plug-ins are opened.
  See the LLAPI harness
  for tested paths, unbound entries and limits.
- `video.rs`: VideoPlayer/VideoClip. The clip's external resource (or a
  scoped `url`) is decoded by `crysirror-video`, advanced with game time ×
  `playbackSpeed`, and published to the RenderTexture target; the other
  render modes use a player-owned Texture2D (`texture`): MaterialOverride
  sets it on the target renderer's `targetMaterialProperty` through the
  renderer property block, and camera far/near planes are screen layers
  just behind/in front of the target camera's world view, fitted by
  `aspectRatio` and faded by `targetCameraAlpha`. Prepare, start, frame,
  loop-point, seek and error hooks call the managed
  `Invoke*Callback_Internal` methods. The first embedded audio track is
  decoded by `crysirror-audio` (AAC/MP4 through Symphonia) on a worker and
  plays as a runtime AudioClip on the track's target AudioSource or, for
  Direct output, on a player-owned source, following Play/Pause/Stop.
  These two output modes limit tracks to ten minutes. APIOnly in 2018.2
  and 2019.4 feeds a bounded AudioSampleProvider from the first mono or
  stereo track, driven by the video clock. Other tracks are unsupported.
- `audio/mixer.rs` resolves group trees and snapshot IDs, interpolates
  default transitions and applies exposed parameter overrides. Source
  output follows group gain, pitch, mute and solo. AudioRenderer records
  stereo and optional group taps via the shared mixer. See the
  audio harnesses and limitations.
- `terrain.rs`: Terrain/TerrainData heightmaps (16-bit samples over 32766),
  splat alphamaps from the alpha textures, detail layers, tree/prototype
  arrays, `SampleHeight` (two triangles per cell) and interpolated normals.
  Script edits are kept per asset.
- Camera picking reads the two vectors of a managed Ray and returns the
  owner of the nearest eligible collider. The 2017 and 2018 Camera methods
  and 2019 CameraRaycastHelper share that path. A 2D pick intersects the
  ray with each collider's world Z before testing its footprint. The 2018
  three-argument `LinecastAll_Internal_Injected` has no scene prefix.
  Ordinary 2019 scenes share the default PhysicsScene2D. Separate local
  physics worlds are outside this support.
- `physics2d.rs`: Physics2D queries over world-space 2D primitives
  (polygons, circles, capsules, edges; ear-clipped polygon paths) with
  ContactFilter2D trigger/layer/depth filtering. Rigidbody2D runs in a
  separate `crysirror-physics` world with shapes extruded along z and
  z/tilt locked. Results write back x/y and z rotation only. Contact
  messages are not dispatched, the same as 3D physics.
- `culling.rs`: CullingGroup frustum and distance-band states. Each frame
  reads the managed BoundingSphere array, and changes raise `onStateChanged`.
- `compute.rs`: ComputeBuffer and (2019.4) GraphicsBuffer data round-trips
  on the CPU; `SetData(NativeArray)` keeps raw element bytes until GetData
  reads them as the destination element type. Compute kernels are not
  executed: `supportsComputeShaders` is false and Dispatch warns once per
  shader. Native buffer pointers are 0.
- `animation/stream.rs`: animation C# jobs and script-built animation
  graphs (2018.2 Experimental and 2019 namespaces). Animators keep
  stream/scene transform and property bindings under a version that
  unbinding bumps; `AnimationStream` values name native streams of
  animated local TRS and float properties with read masks (absent entries
  read the scene). Playing graphs (and `PlayableGraph.Evaluate`) evaluate
  each AnimationPlayableOutput: clip playables sample generic curves,
  mixers blend with the remainder on the default pose, layer mixers
  override/add, script playables mix inputs when processing them and run
  the job's `ProcessAnimation` through its reflection producer on a copy
  of the playable's job storage; the result is written to the Animator at
  the output weight. Not modelled: humanoid muscle curves/retargeting (the
  human stream keeps values; `SolveIK` reported), avatar masks, root
  motion, AnimatorControllerPlayable inputs (default pose, reported).
- `nav_settings/query.rs`: Experimental NavMeshWorld/NavMeshQuery over the
  baked surfaces. PolygonIds pack the surface instance key and polygon
  index; path searches finish in `BeginFindPath` (A* over polygons with
  area costs) and return the polygon corridor; locations map by extents
  box and move by an XZ walk through shared edges (Detour-style raycast);
  portals, edges/neighbours and polygon matrices come from the surface.
  Off-mesh links are not polygons (every polygon reports Ground).
- `cloth.rs`: Cloth over the shared `crysirror_physics::cloth` solver
  (position-based; NvCloth-style stiffness/damping rates). Particles are
  the SkinnedMeshRenderer mesh welded by position, simulated in renderer
  space towards the skinned pose under the serialized coefficients,
  sphere/capsule colliders, tethers, virtual particles and
  self-collision; the world velocity scale keeps that share of the motion
  in world space. After LateUpdate the simulated mesh replaces the skinned
  draw (re-uploaded each frame). Approximations: a finite
  collision-sphere distance is a backstop plane; acceleration scale,
  continuous collision and collision mass scale are not modelled; virtual
  particles come only from scripts or serialized data.
- `custom_render_texture.rs`: CustomRenderTexture (class 86, a
  RenderTexture) with serialized-style update/initialization state.
  Texture-and-colour `Initialize` fills the pixels; material
  initialization and `Update` passes are shader programs that are not
  executed (contents kept, shader reported once, as for `Graphics.Blit`).
- `particles/legacy.rs`: legacy particles (≤ 2017.4 Ellipsoid/Mesh
  emitters, ParticleAnimator, ParticleRenderer; class ids 12/15/26/76/87/88
  are components). Emitters keep Unity `Particle`s on the CPU, advanced to
  the clock when presented or read (rate or one-shot emission, animator
  force/random force/damping/rotation axes/size growth/colour keys,
  autodestruct) and are drawn as explicit particles of a VFX CPU emitter
  with the renderer's sheet animation and billboard mode. Ellipsoid radii,
  random ranges, damping/growth rates and rotation-axis units are
  documented approximations; custom `uvTiles` and `maxParticleSize` do not
  affect drawing.
- `yoga.rs`: `UnityEngine.Yoga.Native` (UIElements layout) over the shared
  `crysirror_flex` Yoga 1.x layout. Node/config pointers are opaque
  handles; a node refers weakly to its managed `YogaNode`, and measure and
  baseline run the managed `YGNodeMeasureInvoke`/`YGNodeBaselineInvoke`
  trampolines with a scratch return address. Native calls made from inside
  a measure callback during layout fail visibly. `YGNodePrint` logs.
- `lines.rs`: Line/TrailRenderer positions and colour gradients,
  SpriteRenderer sprite. Renderer arrays (`Set*ArrayImpl`) keep their
  values for materials and property blocks.
- Audio: `GetOutputData`/`GetSpectrumData` tap the playing clip at the voice
  cursor, post-volume, through a per-clip seeking decoder. The spectrum is a
  radix-2 FFT with Unity's FFTWindow shapes.
- NavMesh: triangulation and `FindClosestEdge` over baked DNAV surfaces.
  Runtime links (`AddLink`) join surfaces during path planning. Path corners
  come from a funnel over portals oriented by the step between polygon
  centres.
- Runtime NavMesh building (`NavMeshBuilder`, `crate::navmesh::build`):
  `CollectSources` gathers enabled render meshes and terrains, or box,
  sphere, capsule, mesh and terrain colliders (no triggers), by layer and
  root or bounds, with the innermost markup's area/ignore.
  `BuildNavMeshData`/`UpdateNavMeshData` (async completes before
  returning) then build in the data's local frame:
  - voxelize the sources, Recast-style: spans walkable by agent slope and
    merged within the climb height;
  - filter low-hanging obstacles and spans without agent clearance;
  - link cells within the climb height and erode them by the agent radius;
  - drop regions smaller than `minRegionArea`;
  - mark modifier boxes' areas;
  - merge cells into rectangle polygons with portals.

  Every registered instance of that data then uses the result. Edges follow
  the voxel grid (no contour simplification). Spheres are tessellated and
  capsules approximated by their boxes. Builds larger than 4M cells use
  coarser voxels.
- Texture2DArray reuses the Texture3D volume storage, with slices kept across
  mips. `Texture2D.ReadPixels` reads the active RenderTexture. With none
  active it reads the latest presented frame: a host frame capture served
  at the host's next present (`bind/capture.rs`). Each read requests a newer
  capture, so a read after a pause gets an older frame, and the first read
  before any capture leaves the texture unchanged (reported once).
  `ScreenCapture.CaptureScreenshot` writes the next captured frame
  (super-size by pixel repetition) to the guest file system; a refused write
  is reported. Host frame captures include the 3D world and PBR views
  (`crysirror-launch` renders the presenter's full snapshot for them).
- `auto.rs` maps unbound accessors of composite Unity value types (joint
  limits and similar) field by field to their serialized structs.
- `font_engine.rs`: TextCore `FontEngine` over the shared
  `crysirror_text::font_face` (one face at a point size; FreeType-style
  pixel metrics at 72 dpi; GPOS/`kern` pairs; MaxRects packing with the
  five Unity heuristics over the caller's free/used rectangles; smooth,
  monochrome and distance-field glyph rendering into Texture2D atlases or
  byte buffers). Fonts come from Font assets with embedded data, byte
  arrays or game files; OS fonts without data report `Invalid_File`.
  Generation is synchronous. Installed test: `installed_kks_font_engine_*`
  (UNITY_KKS_DATA, UNITY_QA_STATE, CRYSIRROR_TEST_FONT).
- `web.rs`: UnityWebRequest over guest `file:` URLs and the host HTTP
  service. Unity 5.2–5.6 uses instance handles and returns AsyncOperation.
  Versioned HTTP AssetBundle GETs without custom headers share a per-player
  LRU with WWW in those releases. It retains up to 64 validated encoded
  bodies within 16 MiB, sharing the loader's backing. This limit excludes
  in-flight requests, decoder scratch and live assets. Cache hits repeat
  CRC checks. Other versions fetch on demand. No disk cache is written.
  Download handlers include buffer, AssetBundle, Texture (PNG/JPEG decoded on request into a
  new Texture2D), AudioClip/`WWW` audio (decoded whole into a resident
  stereo clip), File (written to the guest save/cache mount on completion,
  optionally appended, removed on abort when asked) and Script (the
  handler's `ReceiveContentLength(Header)`/`ReceiveData`/`CompleteContent`
  run at completion, splitting delivery into chunks when a preallocated
  buffer is supplied). Upload handlers include raw and file. Certificate
  handlers are stored, but TLS is validated by the host's HTTP service;
  redirects follow its policy; there is no shared cookie store; MovieTexture
  fails visibly. Installed test: `installed_texture_and_file_download_handlers`.
- `runtime_services.rs` and `jobs/schedule.rs`: profiler samplers are
  named handles over the marker registry (the profiler is not enabled, so
  nothing is recorded); the GC mode/slice are kept while the collector
  keeps running (an incremental collection is a full one); frame timing
  statistics are not captured; the Burst service is uninitialized so
  compiled delegates fall back to managed code; `AsyncReadManager` reads
  complete when issued. Jobs run synchronously on the main thread (one
  logical worker): combining or batch-completing handles completes the
  inputs; deferred parallel-for takes the list length at scheduling.
  Installed test: `installed_kks_samplers_and_gc_mode`.
- 2019.4 completion pass (contracts recovered from the KKS player's
  registered native bodies): `srp/modern.rs` carries the 2019 scriptable
  pipeline ABI over the 2018 CPU cull model — fixed-buffer culling
  parameters with the original defaults, native `CullingResults` rows owned
  by the render loop, light/probe index maps, shadow split data, and draws,
  shadow draws, passes, stereo and OnRenderObject recorded until Submit;
  automatic 2019 routing runs when GraphicsSettings names a pipeline.
  `device_settings.rs` keeps the GfxDevice sync points, debug sleeps,
  memoryless mode and paper white; `Diagnostics.Utils` asserts compile out,
  errors/warnings log, ForceCrash ends the session. The integrated subsystem
  registry is empty (no provider manifests ship). Baselib pages
  (`runtime_services/pages_2019.rs`) validate like Windows (4096-byte pages)
  but do not fault on NoAccess. Coverage reports disabled. Remote-config
  helpers only ever see the null map. `VFXExpressionMesh` reads the mesh's
  vertex image under its reported layout; sphere/capsule/box cast batches
  reuse the physics sweeps. The second pass binds the rest of 2019.4:
  DSPGraph (`bind/dsp.rs`, package 0.1.0-preview.5 ABI), clip sample
  providers, UIR, ray tracing (no device support), BatchRendererGroup,
  SpriteShape, TextNative, video audio tracks, bundle recompression and
  `Collider2D.CreateMesh` (lyon non-zero tessellation in place of the
  player's Clipper/libtess2). See the 2019 completion
  notes.
- `devices.rs`: absent devices behave as absent — gyroscope/compass
  disabled with identity/zero readings, location never enabled, no webcam
  devices (a WebCamTexture stays 16×16, `Play` fails visibly), `Ping`
  never completes (no ICMP capability; time −1), no cluster (local cluster
  input values read back), Android permissions granted, no on-screen
  keyboard area. Installed test: `installed_kks_absent_devices`.
- Rigidbody mass distribution: script-set `centerOfMass`/`inertiaTensor`
  (and rotation) become a `crysirror_physics::MassOverride` (colliders keep
  their shapes, the mass sits in the given frame) until `ResetCenterOfMass`
  / `ResetInertiaTensor`; `SetDensity` sets mass = density × collider
  volume. Joints are serialized state only, so `Joint.GetCurrentForces` is
  zero.
- `core_rest.rs` and the smaller bindings beside each subsystem: contact
  collider lookup, static-batching/culling-mask constants, Application
  unload/authorization/licence (`m_HasPROVersion` of BuildSettings),
  diagnostic switches (none registered), RenderSettings object lookup,
  Flare/2017 TextAsset construction, RectTransform drivers, NativeArray
  image encoders (results in Persistent allocations), mesh bone-weight
  native views (kept per skin revision), UV distribution metric, LODGroup
  bounds recalculation, reflection-probe bounds and render completion,
  sprite renderer bounds, `Sprite.OverrideGeometry` (queries only; the
  renderer still draws the quad) and per-instance probe SH/occlusion
  arrays on property blocks (`unity_SH*Array`, `unity_ProbesOcclusionArray`).

- Particles: each active ParticleSystem with an enabled renderer becomes
  an engine VFX entity (`crysirror_vfx`), converted by
  `particles::convert_pass` from its serialized modules plus script-assigned
  module values (`bind/particles.rs effective_fields`). Playback maps to
  the system's enable/pause flags; Clear and clearing Stop restart it.
  Conversions are cached per input revision, and modules or shaders
  without an engine equivalent are reported per system. The CPU emitter
  accumulates distance across fixed steps, applies velocity inheritance
  in world space and samples grid animation by each particle's lifetime.
  Desktop camera billboards use the original forward shader when the
  D3D11 programs and vertex inputs are supported. They stream position,
  normal, color, grid UV and next-frame UV/blend into a client-owned
  program draw. Transparent passes may read opaque color and reversed
  depth. This is a single opaque snapshot, so refracting earlier
  transparent passes is still unsupported. SubModule
  birth/collision/death children become event emitters of the parent
  system (each spawns its total burst count once per event; a birth child
  does not keep emitting over the parent's life); trigger/manual children
  are reported. Script reads (`GetParticles`, `particleCount`) replay the
  presented system on a CPU mirror to its elapsed time (catch-up bounded to
  30 s); `SetParticles` replaces the presented particles until playback
  restarts (they are not simulated further); `Emit(count)` spawns with the
  system's own initial values (EmitParams overrides are reported).
- Shaders: `shader.rs` decodes a Shader's parsed form into passes
  (fixed-function state, keyword variants, constant buffer, texture and
  sampler tables, property default textures; tag keys are stored
  upper-case) and extracts each variant's D3D11 DXBC program for
  `crysirror-dxbc`. The reader accepts flat and segmented D3D11 blobs and
  merges indices for global and local keywords. ShaderLab Color and
  Gamma-tagged material values use the project color space. Global shader
  vectors and colors pass through unchanged. A variant matches the most enabled
  keywords, then with the fewest others, then the first listed; the pixel
  variant is chosen against the vertex variant's keywords.
- Camera skies on the Mono world path use the enabled camera Skybox's
  `m_CustomSkybox` or the active scene's RenderSettings material. Additive
  loads and active-scene switches preserve per-instance render and lightmap
  settings until unload. With sky clear flags the selected world camera
  submits the custom sphere's D3D11 passes through the shared program
  renderer, independently of the mesh program switch. The pass order,
  material/global constants, sampler slots and blending come from the
  original shader. Six-sided skies use one inward-facing quad per face,
  selected by the sampler declared by each pass. Incomplete layouts are
  diagnosed. Extra shader stages and GrabPass skies remain unsupported.
  Only one screen world camera is selected.
- Authored RGBA8, RGBAHalf, BC1, BC3, unsigned BC6H and BC7 cubemaps carry
  six face-major mip chains
  in a generated program resource. The wgpu backend uses native BC sampling
  when available, otherwise it expands one face level at a time within the
  asset limit. Program references keep the resource alive during staged
  uploads and while bound. BC6H expansion on devices without BC support
  clamps samples to 8 bits and reports this limitation.
- Forward programs and closest-probe queries share the renderer's probe
  usage, importance and bounds. Two baked/custom probes can supply distinct
  textures, box projection uniforms, HDR intensity and an overlap weight.
  Scene reflection is used outside local volumes or for the remaining
  contribution of a single probe in BlendProbesAndSkybox mode. The sky's
  source mip chain can stand in for missing generated reflection, without
  specular convolution. Captured realtime probes cannot feed these bindings.
- Cubemap.Apply publishes a new chain for the next program upload.
  DynamicGI.UpdateEnvironment projects cubemap or six-sided sky radiance
  into scene-local diffuse SH. It also handles flat, gradient and custom
  ambient values. Arbitrary procedural sky shader output is not captured.
- Built-in camera messages run for the selected world view and synchronous
  camera targets. Camera.current and the previous render target are restored
  after a nested pass. Script-controlled mirrors can use oblique clipping,
  reversed GPU projection and GL.invertCulling. Offscreen rendering uses
  shared CPU clipping and sampling for opaque and cutout static meshes.
  Complex lit materials use a diagnosed base-color approximation. See the
  runtime checks and limitations.
- PBR and translated passes share the strongest active scene directional
  light, project color conversion and quality shadow switch. The world
  receives a mirrored ray direction and separate intensity. Forward shaders
  receive a direction toward the light and a color scaled by intensity.
  The draw report includes the actual WorldLighting sun and ambient.
- The verified `Enviro/ShadowCookie` blit samples the weather map's red
  channel and applies the script's shadow intensity to all four channels
  of the destination. Generating the cookie alone does not project it
  onto the scene or implement volumetric clouds.
- Desktop Windows, Linux and macOS enable translated material draws by
  default for Mono 2017.4, 2018.2 and 2019.4. Set `CRYSIRROR_UNITY_PROGRAMS=0` for the PBR
  comparison path or `=1` to opt in on other profiles. The switch leaves
  the independent sky pass alone. Cloth and lightmap atlas receivers keep
  their existing draw paths. See the offscreen validation and limits.
  Static program textures decode into staging buffers on demand. A
  shadow-only companion keeps the alpha source for masked materials
  without allocating a second copy of every lighting map.
- Program draws (`render/static_world/programs.rs`): a MeshRenderer or
  SkinnedMeshRenderer whose every submesh
  material has a ForwardBase (else unlit) pass with a translatable
  vertex/pixel pair is drawn by those original programs as an engine
  `Geometry::Program`. The adapter fills Unity's constant buffers by name
  (object/camera matrices with Direct3D reversed-depth projection, time,
  brightest scene directional light, flat or trilight ambient as L0/L1
  SH, fog, colour-space constants, material and global properties,
  register-strided scalar, vector and matrix arrays,
  `_ST`/`_TexelSize`), binds Texture2D pixels bottom row first as Unity's
  Direct3D textures are laid out, maps `_CameraDepthTexture`,
  `_GrabTexture`/GrabPass targets and `_CameraOpaqueTexture` to the
  renderer's opaque depth (reversed) and colour with screen-sized texel
  uniforms and clamped addressing, and converts the pass
  state and queue. Unset textures use the property's declared default
  (`white`/`black`/`gray`/`bump`/`red`), undeclared ones gray; unbound
  reflection cubemaps fall back to the flat ambient colour. Resolved draws are cached
  per (mesh, submesh, deformed, material) and only constants are rebuilt
  per frame; uploads are bounded per frame by bytes. Shaders that cannot
  be translated or linked are reported once and drawn by the PBR
  approximation.
  - SpeedTree reads four lanes of each serialized vertex UV channel.
    Active WindZone components drive the per-renderer Tree asset's
    strength curves and vertex shader constants. A zero wind quality
    leaves the tree still. See wind and post-processing validation
    for the measured scope and simulation limits.
  - Skinned renderers deform before the vertex program, as Unity's
    skinning does: the package carries joints, weights and blend-shape
    frame deltas (`ProgramSkin`), each frame supplies the bone palette
    `root⁻¹ · bone · bindpose` and active frame weights (interpolated as
    the PBR path does), and `unity_ObjectToWorld` is the root bone (the
    renderer without bones).
  - Shadows: when the brightest directional light casts shadows, the
    quality level enables them and the renderer receives shadows,
    variants are selected with
    `SHADOWS_SCREEN`; `_ShadowMapTexture` is the engine's screen-space
    sun shadow mask (strength applied) and `_LightShadowData` is
    `(1 − strength, 0, 0, 0)` (no distance fade; the engine's cascades
    end the shadows). Casting uses the renderer's PBR form as a
    shadow-only entity (`ShadowCasting::Only`), so cast shadows follow the
    PBR geometry and alpha cutoff, not the original ShadowCaster pass.
    `Renderer.shadowCastingMode` maps Off/On/TwoSided/ShadowsOnly to
    Off/On/On/Only for all renderers.
  - Renderer property blocks (per material slot, else renderer-wide) are
    merged over the material for constants and textures, as on the PBR
    path.
  - Not yet: additional-light (ForwardAdd) and deferred passes, light
    probes beyond the ambient term, reflection probes and lightmaps,
    ShadowCaster passes.

`GetComponentFastPath`/`TryGetComponentFastPath` stay unbound. The generic
`GetComponent<T>`/`TryGetComponent<T>` definitions are bound directly, and
their CastHelper address has no reference-free native layout.

The standalone player loads Windows i386 and AMD64 IL2CPP images through
[`crysirror-il2cpp`](../crysirror-il2cpp/README.md). The loaded module stays
alive through the player session. Metadata v27 and v31 each have installed
AMD64 method execution tests. A generated PE32 player module exercises 32-bit
registration and cdecl calls. For Windows Unity 2020.3 players, the adapter
resolves the selected quality level's render pipeline or the graphics default
from `globalgamemanagers`, follows the serialized asset and MonoScript
references, and passes the actual asset type and identity to the domain.
Scene construction with IL2CPP object receivers and
Unity native API calls still requires additional implementation.

To invoke one installed method by name, build the managed CLI with
`cargo build --release -p crysirror-unity --features managed-cli --bin crysirror-unity-managed`.
For example, from the project root:

```sh
./target/release/crysirror-unity-managed --il2cpp ~/Downloads/game-illusion-Room-Girl \
  RoomGirl_Data mscorlib System.Array CombineHashCodes 7 11
```

## Unity 3.0 and 3.1 standalone player (serialized format 8)

The Windows x86 Mono profiles for **3.0.0f5** and **3.1.0f4** use
`mainData` for player settings and the first scene. Later build slots use
`level0`, `level1`, and so on. The adapter selects the original engine
module and compact Mono profile, then uses CrySirror's scene, input,
rendering, audio and save services. The format-8 path supports a subset
of native object types, including cameras, stock static meshes, materials,
text assets and inline PCM16 WAV or Ogg Vorbis clips.

See Unity 3.x standalone validation
for fixture setup and the scope of the tested behavior.

## Unity 3.5 and 4.7 standalone player (serialized format 9)

The Windows x64 Mono profiles for **3.5.7f6** and the **4.7.2f1 development
player** still start from `mainData`. Each profile supplies its own
manager and stripped object layouts. Scene messages, typed component
queries, keyboard input, camera clears and saved preferences travel through
CrySirror's native session. See the 3.5 evidence
and 4.7 evidence
for the exact original managed modules and fixture scope.

The 4.0.1f2, 4.1.5f1, 4.2.2f1 and 4.3.4f1 templates and the 4.5.5f1,
4.6.9f1 and 4.7.2f1 development templates project rigid uncompressed stock
meshes into the shared world renderer. The
stock geometry validation
records the serialized layouts, managed accessors and world submission.

## Unity 5.0 and 5.1 Win64 Mono player (serialized format 15)

The original nondevelopment 5.0.4f1 and 5.1.5f1 Win64 Players store their
first scene in `mainData` and later scenes in `level0`, `level1`, and so on.
The mainData startup validation
records the exact original framework and the tested scene, resources and callbacks.

The verified original Unity 5.0–5.6 Win64 Mono profiles populate their rigid
stock meshes from the separate format-15 or format-17 resource file. The
stock geometry validation
records the original accessors, model submission and desktop raster runs.

## Unity 5.6 player data (serialized format 17)

The COM3D2 5.6.4p2 profile reads object tables with 64-bit path IDs and
32-bit relative offsets, Texture2D level zero from embedded or sibling
`.resS` data, material texture bindings, and uncompressed static mesh
channels. The COM3D2 startup validation
uses these readers on the retail title scene.

## Unity 2019 serialized resources

The shared serialized reader accepts the inline headers used by formats
18–21. Format 20 reference type rows end after their optional type tree,
and format 21 adds the reference identity strings. An ignored fixture test
opens the original Win64 support packages' default resource files for
2019.1.15f1, 2019.2.23f1 and 2019.3.17f1. It resolves the built-in Cube
record in format 19, 20 and 21 respectively. The files contain 72, 77 and
78 objects. The test sets `UNITY_2019_STOCK_ASSETS` to the directory
containing the three extracted release directories. This evidence covers
resource envelopes and object lookup.

The Win64 Mono startup tests
also run the original 2019.1 through 2019.3 managed wrappers through
initialization, scene loading and scene unloading.

## Unity 2020+ data (serialized format 22, UnityFS)

- `bundle.rs`: UnityFS archives (formats 6–8; LZ4/LZ4HC, LZMA and stored
  blocks; block info at the start or end, 16-byte padding). Directory nodes
  are random-access readers that decompress only the touched blocks (a small
  per-bundle cache); stored blocks are read in place.
- `SerializedFile::open` reads format 22 metadata: serialized types with
  script ids and type trees, 64-bit object offsets, script types, externals
  and `[SerializeReference]` reference types.
- `typetree.rs`: blob type trees (local and Unity common strings) and a
  generic decoder to `managed::Fields` (aligned fields, arrays, strings,
  `TypelessData`, PPtrs, `ManagedReferencesRegistry`). A decode must consume
  every byte of the object.
- `TreeRegistry`: trees harvested from bundles of the same player for files
  built without trees (player `level*`/`*.assets`), by class id and by the
  MonoBehaviour script id.
- `managed_gen.rs`: MonoBehaviour trees derived from managed metadata
  (ECMA-335 assemblies through `crysirror-dotnet`; for IL2CPP players the
  metadata-only assemblies regenerated by Cpp2IL with its attribute
  processors) under Unity's serializer rules, for scripts no bundle carries.
- `classes::resource_container_64`: `ResourceManager` with 64-bit path ids.

The Unity 7 format-28 asset tests
decode the stripped built-in textures from the original Linux CoreCLR
Player support package through the shared image decoder.

The Mono line and trail tests
exercise explicit trail points, endpoint widths and colors, and shared CPU
mesh baking on three original Linux standalone profiles.

Owner-corpus evidence (Amanatsu Location, Unity 6000.0.65f1):
`UNITY6_BUNDLES=<game> UNITY6_DATA=<game>/AmanatsuLocation_Data UNITY6_ASSEMBLIES=<cpp2il dummy dir> cargo test --release -p crysirror-unity --test unity6_bundles -- --ignored`.
All 392 `lib/` bundles (358,891 objects) and the Addressables bundles decode
byte-exactly; player files decode through the registry and generated trees
except editor-only assets (`UnityEditor.ShaderGraph.SubGraphAsset`),
MonoBehaviours without a script, `UniversalRenderPipelineGlobalSettings`
and the `globalgamemanagers` settings singletons (no trees; `BuildSettings`
and `ResourceManager` have fixed readers).

## Unity 2020+ assets, scenes and UI

- `unity6.rs`: `Texture2D` (inline or streamed `.resS` data; BCn through
  `crysirror-image`), `Mesh` vertex streams (skin weights, blend shapes,
  sub-meshes), `Sprite` render data including `SpriteAtlas` packing.
- `scene6.rs`: GameObject/Transform/RectTransform hierarchies with every
  decoded component (MonoBehaviours named by their script class);
  `subtree` instantiates one prefab root as its own scene.
- `ugui.rs`: uGUI layout of a `Scene6` into draw items and raycast targets —
  `Canvas`/`CanvasScaler`, RectTransform anchors/pivot/scale, layout groups,
  `LayoutElement`, `ContentSizeFitter`, `Image` (simple, sliced, filled),
  `TextMeshProUGUI` runs, `CanvasGroup` alpha and its `blocksRaycasts` /
  `interactable` inheritance (`ignoreParentGroups`; a group on a root Canvas
  object applies to the whole canvas). Per-node `NodeState` overrides carry
  runtime changes (including runtime images for `Image`/`RawImage`).
  `GridLayoutGroup` (cell size, spacing, start corner/axis, constraint,
  alignment); `Scene6::clone_subtree` instantiates templates at runtime.
- `world6.rs`: 3D content for the world renderer — `Material` +
  shader name → engine material (URP Lit/Simple Lit, Standard, ILLGAMES
  `AL/Map`: base colour/map, cutout/transparent, cull, metallic/smoothness
  and `_MetallicGlossMap` → glTF roughness/metal, `UnpackNormalmapRGorAG`
  normals, occlusion, emission; SpeedTree 8 foliage; unlit; particles and
  NatureManufacture water approximated; Lux FX volumes, skyboxes and
  `Hidden/` shaders skipped), MeshFilter/MeshRenderer hierarchies as GLB
  chunks under the engine's 64 MiB model limit (LOD 0 only, static batches
  from their combined mesh, shared meshes per chunk, renderers grouped by
  material), a prepared-texture budget (`fit_textures` halves the largest
  textures first), `Light` components with culling masks and
  `RenderSettings` ambient/fog; `SkinnedMeshRenderer` as glTF skins
  (`m_Bones` joints, bind poses mirrored `S·M·S`, joints/weights), with
  `Scene6::graft` parts (per-node file keys) and `Scene6::alias_bones`
  name-based rebinding onto another skeleton; a consumer `material_hook`
  (per renderer file) for runtime-composed textures, colours, alpha and
  hiding. Lightmaps, reflection probes, terrain, particle systems, blend
  shapes and shader-graph effects are not converted.
  Generic `AnimationClip` transform curves become glTF animations
  (`clip_tracks` + `scene_glb_animated`); a hook toon ramp/outline selects the
  engine toon model in its ramp-shaded mode (`cast_shadow_ramp`: cast shadows
  and outlines follow the ramp, `toon_ambient` scales the ambient);
  `gltf::image_plane_glb` places a camera-space image
  (canvas backgrounds) in the 3D view.
  `scene_lights` reports Unity lights (kind, colour, intensity, range,
  culling mask, spot angles, shadow type, bake type); `gradient` evaluates a
  serialized `UnityEngine.Gradient`.
  MagicaCloth 2 BoneCloth and BoneSpring components become spring-bone
  chains in the GLB (`magica_bone_cloths`: gravity, damping, angle
  restoration, angle limit, radius, spring power and distance limit, and
  `MagicaCapsuleCollider`/`MagicaSphereCollider` entries of `colliderList`
  resolved through bone aliases; depth curves, inertia, self collision and
  MeshCloth are not converted). `managed::Fields::set` rewrites a decoded
  field by dotted path, so adapters can apply runtime parameter changes
  before export.
- `msgpack.rs`: bounded MessagePack decoding (MessagePack-CSharp payloads).
  The native `MessagePackSerializer` binding (`native/bind/msgpack.rs`)
  covers the 1.x built-in formatters these games reach: primitives,
  strings, enums, Nullable, List/Dictionary/HashSet/Queue/Stack, one- to
  four-dimensional arrays, Unity vectors and colours, DateTime (timestamp
  extension, UTC), TimeSpan (ticks) and Version (string); other types fail
  visibly.
- `memorypack.rs`: Cysharp MemoryPack reading/writing (varints, object
  headers, version-tolerant member tables, UTF-8/UTF-16 strings, arrays).
- `animator.rs`: Mecanim without Unity — `AnimationClip` muscle clips
  (streamed cubic segments, dense samples, constants) with their generic
  bindings, `AnimatorController` layers, states, exit-time transitions and
  cross-fades, `Animator.Play(state)`; path/attribute CRC-32 resolution onto
  uGUI properties (GameObject active, CanvasGroup alpha, Graphic/TMP colour,
  anchored position, size delta, local scale, fill amount). Parameter
  conditions, blend trees beyond a single motion, root motion and humanoid
  muscles are not evaluated.
- Blend shapes: `GlbOptions.morph_targets` exports skinned meshes' blend
  shapes as named glTF morph targets (position deltas of each shape's
  full-weight frame; normal deltas and in-between frames are not exported).
- `timeline.rs`: Unity Timeline assets — the `TimelineAsset` track tree
  (`m_Tracks`, `m_Children`, `m_Muted`), each track's `TimelineClip`s
  (start, duration, clip-in, time scale, playable asset) and the timeline
  duration. Track/clip playable semantics (animation, activation, custom
  tracks), bindings from a `PlayableDirector` and blending are left to the
  consumer.
- `events.rs`: `UnityEvent` persistent calls (target, method, argument mode)
  for the consumer to invoke.

- `GraphicsStateCollection` (`bind/graphics_state_collection.rs`, 6000.0–6000.7): CPU-side variant/state registry, trace/warmup queries and JSON save/load through client storage for both `Experimental.Rendering` and `Rendering` namespaces.
- `BatchRendererGroup` (`bind/batch_renderer_group.rs`, 2019.4–6000.7): v1 instanced batches and 2022.2–6000.7 v2 mesh/material registration, draw-command batches, bounds and constant-buffer limit queries.
- `RayTracing` (`bind/ray_tracing.rs`, 2019.3–6000.7): acceleration structure and shader validation/lifecycle across both `Experimental.Rendering` and `Rendering` namespaces (`supportsRayTracing` stays false).
- `AudioRandomContainer` (`bind/audio/random_container.rs`, 2023.2–6000.7): `AudioSource.resource` / `generatorObject` clip and container playback with Sequential/Shuffle selection, `avoidRepeatingLast`, and volume/pitch randomization.
- `ArticulationBody` (`bind/physics/body/articulation.rs`, 2020.1–6000.7): shared 6-axis link simulation plus analytical `GetDenseJacobian`, `GetJointGravityForces`, `GetDriveForces`, reduced-space queries and anchor matching.
- `LowLevelPhysics2D` (`bind/physics2d/low_level.rs`, 6000.3+): handle-based 2D worlds, bodies, shapes, joints, Euler stepping, point overlap and raycasts.
- `TextureMipmapLimitGroups` (`bind/release2023.rs`, 2022.2–6000.7): group creation/removal/listing and `QualitySettings` mipmap limit settings round-tripping.

## Unity 2017.4 procedural materials

With the player feature, SubstanceArchive, ProceduralMaterial and
ProceduralTexture use the workspace CPU evaluator. Generated textures
share the regular material and texture registries.
