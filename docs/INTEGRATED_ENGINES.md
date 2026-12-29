# Integrated engines: versions, changes and rendering

## Desktop dependencies

The workspace owns registration, storage, input, presentation and PCM output.
The four desktop libraries use separate Git sources with default features
disabled. [Cargo.lock](../Cargo.lock) pins each repository revision.

| Engine | Package | Enabled features | Host boundary |
| --- | --- | --- | --- |
| Siglus | `siglus_scene_vm` | `embedded` | [Standard pair](../crates/crysirror-siglus-integrated/src/adapter/embedded.rs), [bootstrap selection](../crates/crysirror-siglus-integrated/src/adapter.rs) |
| RFVP | `rfvp` | `host-session` | [Session selection](../crates/crysirror-rfvp-integrated/src/embedded.rs), [extended calls](../crates/crysirror-rfvp-integrated/src/extended.rs) |
| SoftPAL | `pal-vm`, `pal-asset`, `pal-script` | `host-gpu`, `host-storage`, `host-audio` on the VM | [Adapter](../crates/crysirror-softpal/src/adapter.rs) |
| BGI | `ethornell-vm` | `embedded`, `flash` | [Adapter](../crates/crysirror-bgi-integrated/src/adapter.rs), [storage](../crates/crysirror-bgi-integrated/src/adapter/storage.rs) |

Update one package with `cargo update -p pal-vm` or advance all four together.
Cargo advances packages sharing the same Git source together.

```sh
cargo update -p siglus_scene_vm -p rfvp -p pal-vm -p ethornell-vm
cargo build --release --locked -p crysirror-desktop --bin crysirror
CRYSIRROR_BIN=target/release/crysirror python3 -m unittest discover -s tests -p test_embedded_engines.py
```

The player tests require a GPU and a local TrueType font for RFVP.
Set `CRYSIRROR_TEST_FONT` if the system font is elsewhere. Review the lockfile
and commit it with any necessary adapter changes. CMVS and the retained
platform ports use the source import procedure below.

## Retained source baselines

| Engine | Per-engine update record |
| --- | --- |
| Siglus | [UPSTREAM.md](../crates/crysirror-siglus-integrated/UPSTREAM.md) |
| BGI | [UPSTREAM.md](../crates/crysirror-bgi-integrated/UPSTREAM.md) |
| SoftPAL | [UPSTREAM.md](../crates/crysirror-softpal/UPSTREAM.md) |
| RFVP | [UPSTREAM.md](../crates/crysirror-rfvp-integrated/UPSTREAM.md) |
| CMVS / CVNS | [UPSTREAM.md](../crates/crysirror-cmvs-integrated/UPSTREAM.md) |


| Engine | Upstream | Recorded base | Later selected imports | Source record |
| --- | --- | --- | --- | --- |
| Siglus | [siglus_rs](https://github.com/xmoezzz/siglus_rs) | [`1d9a4781`](https://github.com/xmoezzz/siglus_rs/commit/1d9a4781fe11cb8ef88e0ffc50bd3cc7c2ebc2f7) | Included in the recorded baseline | [SOURCE.json](../crates/crysirror-siglus-integrated/SOURCE.json) |
| BGI | [ethornell-rs](https://github.com/xmoezzz/ethornell-rs) | [`28c5294b`](https://github.com/xmoezzz/ethornell-rs/commit/28c5294b80d554e6c7e6d49f6d16d9994b6bc66d) | Included in the recorded baseline | [SOURCE.json](../crates/crysirror-bgi-integrated/SOURCE.json) |
| SoftPAL | [sena-rs](https://github.com/xmoezzz/sena-rs) | [`5ea58b0a`](https://github.com/xmoezzz/sena-rs/commit/5ea58b0a02bd591b0267c8b48b6969147c76ccd3) | [Vita driver provenance](../crates/crysirror-softpal/native/vita/README.md) | [SOURCE.json](../crates/crysirror-softpal/SOURCE.json) |
| RFVP | [rfvp](https://github.com/xmoezzz/rfvp) | [`9f07adef`](https://github.com/xmoezzz/rfvp/commit/9f07adef2eb5d559777f9bf59a67b756875cb24f) | Network readers: `91ef488` | [SOURCE.json](../crates/crysirror-rfvp-native/SOURCE.json) |
| CMVS / CVNS | [cmvs-rs](https://github.com/Shizuku-in/cmvs-rs) | [`4f893928`](https://github.com/Shizuku-in/cmvs-rs/commit/4f893928b0147a3424cccb299d87a56bfbf47a32) | Included in the recorded baseline | [SOURCE.json](../crates/crysirror-cmvs-native/SOURCE.json) |

The December 22 BGI update covers the host bootstrap and audio paths.
The December 12 update covers BGI and Siglus.
Siglus, BGI and SoftPAL were synchronized together in the December 10 update.

| Siglus console component | Recorded upstream revision | Record |
| --- | --- | --- |
| Vita Cg/GXP shader set | `d34d98021bec19ce4c9fa533df507f37079454bd` | [Shader source record](../crates/crysirror-siglus-integrated/src/native_vm/render/vita/shaders/README.md) |
| Vita player structure | `19066ea7f36b92fdecaea240a223c9bef14efd2c` | [Player source](../platform/psv/player/src/main.rs) |
| Switch build/shell structure | `19066ea7f36b92fdecaea240a223c9bef14efd2c` | [Build source](../platform/switch/runtime/Makefile) |

These component revisions do not replace the recorded complete-runtime base.

## Rendering in the default desktop integration

The default integrated player must use GPU composition. Uploading an already
composed CPU screen does not meet that requirement. The CPU composition and
full-frame readback paths below remain integration work. These are the current
code paths, not performance results.

| Engine | Composition | Transfer to CrySirror | Work remaining |
| --- | --- | --- | --- |
| Siglus | Original wgpu shaders on the GPU | Full-frame GPU readback to RGBA, then host texture upload | Remove the full-frame CPU round trip. |
| BGI | Host wgpu target, software fallback | Completed RGBA frame uploaded by the host | Remove the full-frame CPU round trip. |
| SoftPAL | Host wgpu target, software fallback | Completed RGBA frame uploaded by the host | Remove the full-frame CPU round trip. |
| RFVP | CPU composition through `SoftRaster` | Completed RGBA frame uploaded by the host | Connect GPU composition to the integrated host. |
| CMVS / CVNS | Original `cmvs-wgpu` WGSL shaders on the GPU (CPU fallback when headless without GPU adapter) | Full-frame GPU readback to RGBA, then host texture upload | Remove the full-frame CPU round trip. |

Siglus on Switch/Vita has a separate console session. It calls the native
deko3d/GXM renderer directly, rather than the desktop readback adapter. The
console path must be measured separately. See [console session dispatch](../crates/crysirror-console-player/src/session.rs)
and [Siglus console session](../crates/crysirror-siglus-integrated/src/console.rs).
Retained platform modules alone do not establish working console output.
The Anemoi Switch startup comparison
records one measured emulator run and its limits.

## Siglus: changes made during integration

| Area | CrySirror change | Inspect when updating |
| --- | --- | --- |
| Source layout | The shared driver supports the upstream host and the local platform port. | [Module exports](../crates/crysirror-siglus-integrated/src/lib.rs) |
| Lifecycle/input | A session worker drives the desktop runtime and forwards host input, focus and dialog results. | [Adapter](../crates/crysirror-siglus-integrated/src/adapter.rs) |
| Graphics | Desktop renders offscreen and reads back the final opaque frame. Console sessions use their native renderer directly. | [Embedded renderer](../crates/crysirror-siglus-integrated/src/adapter/embedded.rs), [console](../crates/crysirror-siglus-integrated/src/console.rs) |
| Audio | A host pull backend returns 48 kHz stereo PCM. The integrated runtime opens no separate audio device. | [PCM collection](../crates/crysirror-siglus-integrated/src/adapter/embedded.rs) |
| Files/fonts/saves | Injected game/save/font roots, read-only game resources, local native saves and optional network capabilities. The upstream session accepts a host font override. | [Embedded session](../crates/crysirror-siglus-integrated/src/adapter/embedded.rs), [retained host scope](../crates/crysirror-siglus-integrated/src/host_scope.rs) |
| Snapshots | CrySirror framework snapshots are rejected. Native game saves remain runtime-owned. | [Adapter](../crates/crysirror-siglus-integrated/src/adapter.rs) |

Behavior evidence: Siglus validation.
Source synchronization and compilation: 2026-11-14 update.

## BGI: changes made during integration

| Area | CrySirror change | Inspect when updating |
| --- | --- | --- |
| Source layout | Desktop builds use `ethornell-vm`. Other platforms retain the internal modules. | [Module exports](../crates/crysirror-bgi-integrated/src/lib.rs), [source normalization](../crates/crysirror-bgi-integrated/SOURCE.json) |
| Lifecycle/input | A session worker drives the runtime. Window, input, dialogs and output devices belong to CrySirror. | [Adapter](../crates/crysirror-bgi-integrated/src/adapter.rs) |
| Graphics | The worker attaches the host GPU and submits the retained scene through `render_to`. | [Host renderer](../crates/crysirror-bgi-integrated/src/adapter.rs) |
| Audio | Session-owned 48 kHz stereo PCM is drained between bounded clock steps. No standalone CPAL device is enabled. | [PCM collection](../crates/crysirror-bgi-integrated/src/adapter.rs) |
| Files/configuration | Host-selected bootstrap/font/GBK policy and `Install/` resource view. Native primary-root writes use a private writable overlay, read before installed resources. | [Desktop storage](../crates/crysirror-bgi-integrated/src/adapter/storage.rs) |
| Saves | Native saves stay runtime-owned. CrySirror framework snapshots are rejected. | [Adapter](../crates/crysirror-bgi-integrated/src/adapter.rs) |



## SoftPAL: changes made during integration

| Area | CrySirror change | Inspect when updating |
| --- | --- | --- |
| Source layout | Desktop builds re-export the upstream asset, script and VM crates. | [Module exports](../crates/crysirror-softpal/src/lib.rs) |
| Lifecycle/input | A session worker owns PAL state and translates host input, window requests and aspect modes. | [Adapter](../crates/crysirror-softpal/src/adapter.rs) |
| Graphics | The worker encodes `FrameScene` with `HostRenderer` and publishes RGBA. | [Adapter](../crates/crysirror-softpal/src/adapter.rs), [retained GPU backend](../crates/crysirror-softpal/src/native_vm/renderer/wgpu_backend.rs) |
| Audio | Native mixing publishes PCM through the host backend instead of opening its own output device. | [PCM collection](../crates/crysirror-softpal/src/adapter.rs) |
| Files/NLS | Host resource/save/font roots and optional network resources. `nls`, native `lang` and four presentation aspect modes remain distinct settings. | [Configuration and worker](../crates/crysirror-softpal/src/adapter.rs) |
| Vita | Optional `vita-gxm` retains the original scene driver and borrowed texture/draw ABI. | [Native output contract](../crates/crysirror-softpal/native/vita/README.md) |



## RFVP: changes made during integration

| Area | CrySirror change | Inspect when updating |
| --- | --- | --- |
| Source layout | The shared session driver hosts upstream RFVP and the workspace extension port. | [Native source record](../crates/crysirror-rfvp-native/SOURCE.json), [adapter](../crates/crysirror-rfvp-integrated/src/lib.rs) |
| Lifecycle/input | One worker owns mutable runtime state, clock, input and shutdown. Previously global state is scoped to its session/thread. | [Adapter](../crates/crysirror-rfvp-integrated/src/lib.rs) |
| Graphics | The integrated host selects `SoftRaster` and publishes full straight RGBA8 frames. | [Renderer selection and frame output](../crates/crysirror-rfvp-integrated/src/session.rs) |
| Audio/movies | Native mixing produces 48 kHz stereo PCM. Shared streaming codecs decode audio, and native BIN/loose readers feed host movie decoding. | [Audio bridge](../crates/crysirror-rfvp-integrated/src/audio.rs), [adapter](../crates/crysirror-rfvp-integrated/src/lib.rs) |
| Files/saves | Scoped read-at resources and optional network access. Native slots use the local `rfvp/` save namespace. Framework snapshots are rejected. | [Storage](../crates/crysirror-rfvp-integrated/src/session.rs) |
| Console output | Optional Vita GXM and Switch software-framebuffer modules remain separate from the default desktop worker. The latter is CPU rendering. | [Platform contracts](../crates/crysirror-rfvp-integrated/README.md) |

## CMVS / CVNS: changes made during integration

| Area | CrySirror change | Inspect when updating |
| --- | --- | --- |
| Source layout | Upstream `cmvs-core`, `cmvs-font`, `cmvs-audio` (mixer-only), `cmvs-video`, `cmvs-wgpu` (`wgpu-renderer` feature), portable `cmvs-host`, and portable `cmvs-console` modules are maintained in `crysirror-cmvs-native` (MIT OR Apache-2.0); `crysirror-cmvs-integrated` supplies the CrySirror host adapter and console sessions. `crysirror-cmvs` remains preserved and inactive. | [Native source record](../crates/crysirror-cmvs-native/SOURCE.json), [adapter](../crates/crysirror-cmvs-integrated/src/adapter.rs) |
| Lifecycle/input | One session worker drives `HostSession` and translates CrySirror `InputFrame` (0x140056780 key codes), focus, window title, and custom cursors. | [Adapter](../crates/crysirror-cmvs-integrated/src/adapter.rs), [input mapping](../crates/crysirror-cmvs-integrated/src/input.rs) |
| Graphics | Desktop renders offscreen via `cmvs-wgpu` and reads back logical RGBA8 frames (CPU raster fallback when no GPU adapter exists). Console sessions drive native Switch `deko3d` and Vita `GXM` compositors directly. | [Adapter](../crates/crysirror-cmvs-integrated/src/adapter.rs), [console](../crates/crysirror-cmvs-integrated/src/console.rs) |
| Audio | Pull-only `NativeAudio::pull_with_fs` (no OS playback device) submits 48 kHz stereo PCM through `host.submit_pcm` (desktop) and `pull_pcm` (Switch/Vita). Movie audio reads through `HostFs`. | [Native audio](../crates/crysirror-cmvs-native/src/cmvs_audio/native.rs) |
| Files/saves/network | `ClientStorageHostFs` maps read-only `/game` onto `Mount::Asset` (streaming local, NFS, and SMB archives with zero local staging) and writable `/save` onto `Mount::Save` (`cmvs/`). Framework snapshots are rejected. | [Storage](../crates/crysirror-cmvs-integrated/src/storage.rs), [detection](../crates/crysirror-launch/src/detect/cmvs.rs) |
| Console output | Switch shares `gpu.c`'s `DkDevice` / `DkQueue` / `DkSwapchain` (`platform/switch/runtime/source/cmvs_gpu.c`, `cmvs_*.dksh` in romfs). Vita uses `native/vita/gpu.c` with offline `.gxp` shaders on `vita2d`'s GXM context. | [Console session](../crates/crysirror-cmvs-integrated/src/console.rs), [adapter README](../crates/crysirror-cmvs-integrated/README.md) |

Behavior and build evidence: CMVS integrated validation.

## Updating retained source imports

1. Compare the recorded base with the selected upstream commit. Account for
   later selected imports separately.
2. Check each local-change row above before merging. Preserve the host's
   window/device ownership, storage roots, input, output and save behavior.
3. Update the source record and this version table together. A source
   import does not by itself prove frame rate, hardware or whole-game behavior.
