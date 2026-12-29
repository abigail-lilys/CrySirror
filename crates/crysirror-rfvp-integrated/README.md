# RFVP integrated runtime

Mode: `integrated`. CrySirror registers `rfvp` and uses `rfvp`
with `host-session` on Windows, Linux and macOS.
The desktop selects the upstream host session before boot. An ANI file or an HCB declaration for movies, cursor control or audio state selects the workspace extension port.

The extension port supplies the movie decoder bridge, cursor commands and source completion feedback. Both paths share the same clock, storage, input, mixer driver and frame delivery. Diagnostics report the chosen backend.

See the [desktop update procedure](../../docs/INTEGRATED_ENGINES.md) and
[retained source provenance](UPSTREAM.md).

`Config` selects the client-relative resource `root`, required `default_font`,
`nls` (`sjis`, `gbk`, `utf8`) and native `screen`. HCB, BIN packs and loose
resources use scoped read-at handles; saves keep the existing `rfvp/` namespace
on the local save mount. Resources are read-only. Original game slots are
native; framework snapshots explicitly fail.

One worker owns native state, software composition and native audio mixing.
CrySirror owns the window, original-canvas input, cursor resources, movie decode through native pack/loose-file readers,
GPU presentation and audio device. Frames are full, straight RGBA8 with native
size and tightly packed rows. A single tick may be in flight; bounded mailboxes
retain the last complete picture during loading. The native canvas is limited
to 8,388,608 pixels; resizing the host window does not resize it.

Native mixed stereo PCM is published at 48 kHz in 10 ms blocks, at most 100 ms
per admitted tick. Shared codecs decode seekable WAV/Vorbis/MP3/FLAC resources
on the worker. Source completion returns to the native audio state before its
next tick. The native software mixer admits 24 simultaneous voices (2 BGM,
16 SE per-kind limits); loaded PCM/encoded bytes are bounded to 256 MiB total. Focus loss pauses native ticks and audio mixing; shutdown flushes global saves
on the owner without waiting on the window thread. Disconnected outputs retire
the session and its resources on that worker. No second audio device is opened.

`nfs` and `smb` are opt-in features, both off by default. The desktop forwards
these features to all four integrated backends. Network games retain the same
CLI, e.g. `crysirror play nfs://host/export/game`; network credentials stay in the
host provider. Native VM/config/save data contains no URL credentials. No game
resource tree is copied locally. The standalone RFVP `host_api::network` provides
an optional read-only directory/filesystem with separately injected save storage.

| Platform | Current boundary |
| --- | --- |
| macOS | Release compiled; scoped offscreen evidence is recorded separately |
| Windows / Linux | Portable worker/CPU/storage source connected; not compiled in this session |
| iOS / Android / browser | Native packaging, worker lifecycle and host output not connected by this change |
| Vita | Original native GXM renderer and vita2d shader bindings retained behind optional `vita-gxm`; integrated console session/output selection remains incomplete |
| Switch | Original RFVP software renderer retained behind optional `switch-framebuffer`, with host-selected output dimensions; full console session/output connection remains incomplete |

`vita-gxm` forwards to the maintained native crate's
[original Vita output](../crysirror-rfvp-native/native/vita/README.md). It is off
by default and does not replace the current software-rendered worker session.

`switch-framebuffer` exposes the original Switch renderer through `horizon`.
It is off by default and does not change the desktop worker. The console host
creates `HorizonRenderer::new(width, height)` with its actual output surface
size, and calls `resize_output` between completed presentations when that size
changes, including dock/undock. There is no fixed 720p output or assumed dock
resolution. Native game coordinates and textures survive output resizing.
The output admission limit is 8,388,608 pixels.

After native frame completion, `copy_to_framebuffer` copies RGBA_8888 words
into a host-borrowed linear framebuffer using libnx's byte pitch. It checks
the target size and preserves row padding; it retains no device/buffer pointer.
The host owns framebuffer acquisition/release, vblank, input, audio and the
common console lifecycle. This path reuses RFVP's software rasterizer and
requires no shader or OpenGL. The original standalone Switch app is not linked.
The source migration has not been compiled or executed in CrySirror.

Hardware presentation, audible playback, real-server latency and whole-game
compatibility require their own execution evidence. Software composition is an
explicit CPU path; this change makes no GPU rendering or fixed-FPS guarantee.
