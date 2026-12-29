# CMVS / CVNS integrated runtime

Mode: `integrated`. The default player registers this crate as `cmvs`.
`crysirror-cmvs-native` maintains the complete native CMVS/CVNS runtime imported from `Shizuku-in/cmvs-rs` (`4f893928b0147a3424cccb299d87a56bfbf47a32`, `MIT OR Apache-2.0`); the preserved `adopt` crate `crysirror-cmvs` remains intact in the workspace and inactive in the default player.

## Host boundary

| Boundary | Owner | Notes |
| --- | --- | --- |
| Window, event loop, focus, input capture | CrySirror host | `crysirror-cmvs-integrated` opens no window and runs no `winit` loop. |
| Session execution & VM state | `crysirror-cmvs-integrated` worker / console session | One dedicated session worker thread on desktop; direct console session on Switch/Vita. |
| Assets (local, NFS, SMB) | CrySirror `ClientStorage` (`Mount::Asset`) | Exposed read-only at `/game` via `ClientStorageHostFs` using random-access `AssetReader` streams; zero local staging for remote shares. |
| Native saves & config overlay | CrySirror `ClientStorage` (`Mount::Save` under `cmvs/`) | `ProfileSystemSave` persists `system.dat`, `saveNNN.dat`, and `cmvs.cfg` atomically via `write_atomic` and `acquire_lease`. Original game folders are never written. |
| Framework snapshots | Rejected visibly | `snapshot()` / `restore()` return `Error::Unsupported`; native game saves remain runtime-owned. |
| Fonts | CrySirror host | Bound via `--font` / `project.fonts` / system Japanese font (`font_file`) or asset-relative `default_font` (bounded to 256 MiB). No bundled fonts are redistributed. |
| Desktop frame presentation | CrySirror host | Worker composites offscreen via `cmvs-wgpu` (`wgpu-renderer` feature) with explicit CPU fallback when no GPU adapter is present, then publishes RGBA8 logical frames via `present_surface`. Full-frame CPU readback remains an explicit integration gap. |
| Audio output device | CrySirror host | `cmvs-audio` runs pull-only (`rodio` without `playback` feature) and emits 48 kHz stereo PCM to `host.submit_pcm` (desktop) or host audio pull callbacks (`pull_pcm` on Switch/Vita). No second OS audio device is opened. |
| Console graphics (Switch / Vita) | Native GPU (`deko3d` / `GXM`) | Switch shares `gpu.c`'s `DkDevice` / `DkQueue` / `DkSwapchain` (`platform/switch/runtime/source/cmvs_gpu.c`, `cmvs_*.dksh` in romfs). Vita owns `vita2d` / GXM (`native/vita/gpu.c`, offline `.gxp` shaders) for the active session. Never OpenGL/vitaGL. |

## Configuration (`Config`)

- `root`: optional client-relative asset directory inside `Mount::Asset`.
- `profile`: optional explicit CMVS/CVNS profile ID (e.g. `cmvs-20160201`); when omitted, `Registry::builtin()` identifies the build automatically across 26+ built-in CMVS/CVNS profiles.
- `encoding`: optional text encoding override (`auto`, `shift-jis`/`sjis`, `gbk`, `utf-8`/`utf8`), wired to CrySirror's `--nls` flag.
- `default_font` / `font_file` / `font_face_index`: scoped asset font or host-bound font path (never script-chosen).
- `screen`: optional declared logical canvas size `[width, height]` (bounded to 8,388,608 pixels).
- `remote`: set only by `integrated_roots::bind_network` for `nfs://` and `smb://` sources; gated on the `nfs`/`smb` crate features.

## Platform capability status


| Platform | Implementation status | Notes / Gaps |
| --- | --- | --- |
| Linux desktop (`x86_64`) | Source connected; desktop GPU (`wgpu` offscreen) + CPU fallback + pull PCM | Desktop GPU path performs full-frame readback to RGBA before `present_surface`; eliminating the CPU round trip remains future work. Interactive comment-input dialogs currently cancel cleanly rather than presenting a modal desktop IME widget. |
| Windows / macOS desktop | Portable worker, `wgpu`, pull PCM, and `ClientStorage` source connected | Not compiled or executed in this Linux session. |
| Nintendo Switch (`deko3d`) | Native `deko3d` compositor (`cmvs_gpu.c` + `cmvs_*.dksh`) and console session connected | Physical hardware / emulator runtime behavior must be validated separately from compilation. |
| PlayStation Vita (`GXM`) | Native `GXM` compositor (`native/vita/gpu.c` + offline `.gxp`) and console session connected | Physical hardware / Vita3K runtime behavior must be validated separately from compilation; CVNS builds precomposite onto GXM because the bundled GXM shader targets CMVS layers. |
| iOS / Android / Browser (`wasm32`) | Not connected | Mobile/Web packaging, worker lifecycle, and output bindings are not implemented by this integration. |
