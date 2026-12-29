# Architecture decision records

ADRs record design choices, ownership boundaries and their evolution. Retained
IDs and filenames stay stable; removed obsolete IDs are not reused. An
implemented ADR remains useful design documentation.

Current interfaces are indexed in [the documentation guide](../README.md).

## Active decisions and implementation profiles

| ADR | Decision |
| --- | --- |
| [0001](0001-service-boundary.md) | data-driven core, engine-specific compatibility frontends |
| [0002](0002-modern-engine-and-optional-typescript.md) | a modern 3D engine with independent compatibility frontends |
| [0004](0004-object-model-and-lifecycle.md) | engine object model, lifecycle and plugins |
| [0005](0005-script-hosts.md) | pluggable script hosts — JS/TS by default, native VMs as peers |
| [0006](0006-virtual-filesystem.md) | virtual filesystem providers and mount tables |
| [0007](0007-modern-rendering-and-assets.md) | modern rendering features and Blender/glTF assets |
| [0010](0010-aaa-renderer.md) | AAA rendering: physically based HDR pipeline and showcase ports |
| [0012](0012-animation-physics-input.md) | skeletal animation, physics/character control and input actions |
| [0015](0015-engine-materials-transparency.md) | Engine material data and transparent PBR rendering |
| [0016](0016-shader-effects.md) | Preset effects and developer surface shaders |
| [0018](0018-local-lights.md) | Clustered local lights |
| [0019](0019-height-fog-auto-exposure.md) | Exponential height fog and auto exposure |
| [0020](0020-video-service.md) | Engine video service over the Siglus decoders |
| [0021](0021-siglus-2d-layer-filters.md) | Siglus-style 2D layer filters |
| [0022](0022-screen-transitions.md) | Screen transitions (Siglus wipe compositor) |
| [0023](0023-screen-space-reflections.md) | Screen-space reflections |
| [0024](0024-reflection-probes.md) | Box-projected reflection probes |
| [0025](0025-authored-probes-gow3-cubemaps.md) | Authored reflection probes and GoW III environment cubemaps |
| [0026](0026-cluster-lod.md) | Cluster LOD (virtualized geometry, step 1) |
| [0027](0027-virtual-shadow-maps.md) | Virtual shadow maps for the sun (step 1) |
| [0028](0028-irradiance-volume-gi.md) | Dynamic diffuse GI with rasterized irradiance probes (step 1) |
| [0029](0029-puppets.md) | 2D deformable puppets (engine rig format, PuppetSource, eluna bridge) |
| [0030](0030-audio-mixer-and-music.md) | Shared SFX, spatial audio and streaming music |
| [0031](0031-rich-text-shaping-and-sdf.md) | Shared rich text shaping, layout, reveal and CPU SDF atlases |
| [0032](0032-input-rebinding-gamepads.md) | Runtime action rebinding and desktop gamepads |
| [0033](0033-localization-rich-text-surfaces.md) | Localization catalogs and shaped text surfaces |
| [0038](0038-shared-bitmap-operations.md) | native image operations become shared Bitmap capabilities |
| [0040](0040-level-sequences.md) | Level sequences |
| [0043](0043-arcade-vehicles.md) | Arcade vehicle controller |
| [0044](0044-archive-format-resource-plugins.md) | Capability archive resources and explicit format plugins |
| [0045](0045-rapier-shared-physics.md) | Persistent shared Rapier physics |
| [0046](0046-native-image-resource-pipeline.md) | Native image resources through the shared engine |
| [0047](0047-engine-api-capability-extraction.md) | Engine API capability extraction |
| [0048](0048-reallive-vm-engine-apis.md) | original RealLive VM calls shared engine APIs |
| [0049](0049-multithreaded-tasks-and-async-assets.md) | Bounded engine workers and asynchronous resources |
| [0050](0050-engine-wide-async-execution.md) | Asynchronous, multithreaded execution across the entire engine |
| [0051](0051-hardware-ray-query.md) | Hardware ray queries with capability-based backend selection |
| [0052](0052-frame-pipeline-streaming-and-profiling.md) | Frame extraction graph, profiling, streamed cells and mesh RT instances |
| [0053](0053-krkr-tjs2-adapter.md) | KiriKiri (TJS2) adapter over engine Layer/Canvas services |
| [0054](0054-fbx-pmx-vrm-import.md) | FBX, PMX and VRM model import through the glTF pipeline |
| [0055](0055-rt-gpu-geometry-dynamic-blas-alpha.md) | RT from renderer GPU streams; dynamic BLAS; alpha-tested casters |
| [0056](0056-rt-soft-shadows-denoising.md) | Soft ray-traced sun shadows with temporal/spatial denoising |
| [0057](0057-rt-local-light-shadows.md) | Ray-traced point/spot light shadows |
| [0058](0058-rt-reflections-material-atlas.md) | Ray-traced reflections; material atlas and corner attributes |
| [0059](0059-rt-irradiance-probes.md) | Ray-traced irradiance probe updates |
| [0060](0060-glossy-and-per-pixel-ray-lighting.md) | Glossy reflections and per-pixel ray-traced diffuse GI |
| [0061](0061-siglus-plain-message-engine-apis.md) | Siglus plain message commands through shared text APIs |
| [0063](0063-native-font-measurement.md) | Native font callbacks use engine text measurement |
| [0064](0064-modular-vfx-cpu-gpu.md) | Engine-owned modular VFX on asynchronous CPU and resident GPU paths |
| [0065](0065-native-resource-codecs-and-async-decode.md) | Shared native resource codecs and owner-polled decode work |
| [0066](0066-awaitable-services-and-native-plugin-facades.md) | Awaitable services and native plugin facades |
| [0067](0067-shared-acoustics-and-cpu-bvh.md) | Shared acoustic geometry and asynchronous direct sound |
| [0068](0068-hrtf-resources-and-binaural-voices.md) | Engine HRTF resources and worker-prepared binaural voices |
| [0069](0069-worker-audio-decoding-and-playback.md) | Worker-owned audio decoding and owner-published playback |
| [0070](0070-native-channel-audio-readiness.md) | Native channel audio readiness and shared capability streams |
| [0071](0071-canonical-audio-worker-bridge.md) | Canonical SceneState audio worker bridge |
| [0072](0072-worker-prepared-media-pcm.md) | worker-prepared media PCM and bounded decoder lifetimes |
| [0073](0073-shared-parametric-reverb-buses.md) | shared worker-prepared late-reverb buses |
| [0074](0074-captured-geometric-early-reflections.md) | captured geometric early reflections |
| [0075](0075-tracked-reflection-plans.md) | tracked reflection plans and persistent sample history |
| [0076](0076-shared-audio-transport-and-siglus-bgm.md) | shared audio transport and original Siglus BGM |
| [0077](0077-prepared-audio-resources-and-native-replay.md) | immutable audio resources and native retained-source replay |
| [0078](0078-mix-groups-and-siglus-pcm-se.md) | shared gain groups, playback age and Siglus PCM/SE |
| [0079](0079-worker-final-audio-frames.md) | exclusive worker DSP frames and owner publication |
| [0080](0080-async-output-worker-and-bounded-pcm-transfer.md) | asynchronous output worker and bounded PCM transfer |
| [0081](0081-prepared-voice-compression-and-siglus-koe.md) | prepared PCM voice compression and original global Siglus KOE |
| [0082](0082-acoustic-instance-snapshots.md) | reusable acoustic mesh BVHs and moving instance snapshots |
| [0083](0083-shared-transport-and-siglus-pcmch.md) | shared transport clocks and original Siglus PCMCH |
| [0084](0084-kinematic-doppler-and-motion-capture.md) | shared direct Doppler and owner motion capture |
| [0085](0085-owner-clock-cue-programs.md) | Owner-clock cue programs and dependency receipts |
| [0086](0086-native-pcmevent-and-portable-cue-cursors.md) | Native PCMEVENT over shared cue programs |
| [0087](0087-logical-input-journals-and-native-continuations.md) | Logical input journals and native audio continuations |
| [0088](0088-kag3-semantic-adapter-and-shared-prerequisites.md) | KAG3 semantic adapter and shared engine prerequisites |
| [0089](0089-shared-opna-and-pmd-sources.md) | Shared OPNA synthesis and bounded PMD sources |
| [0090](0090-shared-worker-image-resources.md) | Shared worker image resources and native effect facades |
| [0091](0091-authenticated-hxv4-resources-and-bootstrap.md) | Authenticated HXV4 resources and explicit executable bootstrap |
| [0092](0092-shared-documents-and-native-json-facade.md) | Shared document grammar and native JSON facade |
| [0093](0093-shared-vector-and-native-draw-facade.md) | Shared vector geometry and native LayerExDraw facade |
| [0094](0094-isolated-layer-subtree-crossfades.md) | Isolated retained-layer subtree crossfades |
| [0095](0095-avg32-installed-games-shared-raster.md) | Installed AVG32 games over a shared raster device |
| [0096](0096-cxdec-xp3-content-filter-and-special-index.md) | CXDEC XP3 content filter and indirect Special filename index |
| [0098](0098-client-scoped-gpu-mesh-frame-history.md) | Client-scoped GPU mesh frame history |
| [0099](0099-staged-original-save-restore.md) | Staged original-save restoration |
| [0100](0100-browser-host-and-capability-runtime.md) | Browser host and injected Runtime capabilities |
| [0101](0101-native-host-packages-and-console-seams.md) | Native packages and console host seams |
| [0102](0102-engine-adoption-and-runtime-integration.md) | Engine adoption and runtime integration |
| [0103](0103-game-space-ui.md) | Game-space UI, controls and presentation boundaries |
| [0104](0104-n2system-slot-checkpoint.md) | N2System non-zero slots use a CrySirror checkpoint version |
| [0106](0106-shared-translation-artifacts.md) | Shared translation artifacts and client-scoped text overrides |
| [0107](0107-console-engine-modules.md) | On-demand engine images and package selection on PS Vita and Switch |

## Requirement backlog

Engine requirements and the ADRs that address them.

| ID | Requirement | ADR |
|---|---|---|
| R1 | General-purpose (Unity-like) engine; VN engines are clients, not the core | 0002, 0004 |
| R2 | Extract shared features (world, transforms, scaling, text, UI) into CrySirror | 0004 |
| R3 | Everything reachable through an OOP API (classes, properties, methods) | 0004 |
| R4 | Engine lifecycle abstracted (init/start/update/fixed/late/pause/stop) | 0004 |
| R5 | Not script-centric, but can export OOP API to scripts | 0004, 0005 |
| R6 | Default scripting: Rust-implemented TS/JS | 0005 |
| R7 | Other VMs (siglus_rs SceneVm, RFVP) plug in as script hosts | 0005, 0047, 0048, 0061, 0095 |
| R8 | Abstract filesystem; native engines keep their own FS semantics | 0006 |
| R9 | Load Blender models | 0007, 0010 |
| R10 | Ray tracing | 0007, 0051, 0055–0060 |
| R11 | DLSS-class upscaling | 0007 |
| R12 | Asynchronous/multithreaded execution across every engine subsystem | 0049, 0050, 0052 |
