# CMVS/CVNS upstream integration

Mode: `integrated`.

| Item | Recorded value |
| --- | --- |
| Repository | [https://github.com/Shizuku-in/cmvs-rs](https://github.com/Shizuku-in/cmvs-rs) |
| Complete-runtime base | `4f893928b0147a3424cccb299d87a56bfbf47a32` |
| Upstream license | `MIT OR Apache-2.0` (preserved in `crates/crysirror-cmvs-native/LICENSE-{MIT,APACHE}` and `THIRD_PARTY_NOTICES.txt`) |
| Source records | [native SOURCE.json](../crysirror-cmvs-native/SOURCE.json), [adapter SOURCE.json](SOURCE.json) |

## Changes retained in CrySirror

- `crysirror-cmvs-native` combines `cmvs-core`, `cmvs-font`, `cmvs-audio` (pull-mode mixer only, no OS playback device), `cmvs-video`, `cmvs-wgpu` (optional `wgpu-renderer` feature), portable `cmvs-host`, and portable `cmvs-console` helpers as a first-class workspace crate.
- `NativeAudio::pull_with_fs` and `PcmOutput::fill_f32` route all audio and MGV movie-audio reads through `HostFs` (supporting scoped `ClientStorage` over local disk, NFS, and SMB without OS paths).
- `crysirror-cmvs-integrated` owns one desktop session worker per client with scoped `/game` (read-only `Mount::Asset`) and `/save` (writable `Mount::Save` under `cmvs/`) virtual roots, bounded input queueing, offscreen `cmvs-wgpu` composition with explicit CPU fallback, pull-mode 48 kHz stereo PCM submission, and explicit rejection of framework snapshots.
- Nintendo Switch (`switch-deko3d`) shares CrySirror's `gpu.c` `DkDevice` / `DkQueue` / `DkSwapchain` (`platform/switch/runtime/source/cmvs_gpu.c`) and loads CMVS DKSH shaders from `romfs:/shaders/cmvs_*.dksh`.
- PlayStation Vita (`vita-gxm`) embeds the offline-compiled GXP shaders (`native/vita/shaders/scene_{v,f}.gxp`) and drives `vita2d`/GXM (`native/vita/gpu.c`) for the lifetime of the console session.

When updating, compare the new upstream revision with the source records above and retain the CrySirror host boundaries. Update this file, `SOURCE.json`, and [docs/INTEGRATED_ENGINES.md](../../docs/INTEGRATED_ENGINES.md) together.
