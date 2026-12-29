# BGI integrated runtime

Mode: `integrated`. CrySirror registers `bgi` and uses `ethornell-vm`
with `embedded, flash` on Windows, Linux and macOS.
Desktop playback uses the upstream HostRuntime with CrySirror resource and save callbacks. The workspace runtime remains available on other platforms.

The host indexes resources and restores the save overlay before boot. A session holds an exclusive writer lock. The index allows 100,000 entries per tree, depth 64 and 256 MiB of restored user files.

See the [desktop update procedure](../../docs/INTEGRATED_ENGINES.md) and
[retained source provenance](UPSTREAM.md).

## Host boundary

`adapter.rs` creates and drives the runtime on a session worker. CrySirror owns
the window/event loop, presentation and audio device. The default
`crysirror-host` path returns immutable completed RGBA frames and
session-owned Kira stereo float PCM at 48 kHz. It does not enable the original
standalone desktop event loop or CPAL device. PCM is drained between bounded
clock catch-up slices; the native buffer rejects more than two seconds of
undrained audio. Input, focus, close requests and native dialogs cross the
existing host bridge. Native canvas dimensions remain separate from presentation.

The host injects canonical resource/save roots, bootstrap name and optional font.
Original archives stay in place, including the installed `Install/` view.
Native writes to the logical primary root use a private writable overlay;
subsequent native reads see that overlay before read-only installed resources.
This includes `BGI.gdb` and keeps the existing broader configuration/save policy.
The injected user store opts into the installation-root overlay.
Native saves remain runtime-owned; framework snapshots are unsupported.
NLS follows the native profile, optional host `gbk` policy and native UTF-8 mode
selectors. No game data, game-specific key or font is bundled.

## Standalone Flash movies

Mode: `integrated`. [`crysirror-flash`](../crysirror-flash/src/lib.rs) registers a second adapter,
`flash`, over the Ruffle player this runtime embeds for its ActiveX Flash
controls (`native_app/graph_flash.rs`; Ruffle pin `f64085ef`). `crysirror play
movie.swf` (or a folder that no engine claims and that holds an SWF, the
largest one) plays the movie directly. Ruffle runs on a session worker with a
private offscreen wgpu device; each tick returns the read-back RGBA frame,
presented as one dynamic surface, and 48 kHz stereo PCM from Ruffle's software
mixer (`audio` feature). The host owns the window and devices. The SWF is read
through the client's scoped asset storage; Ruffle gets no navigator, network,
local-storage or external-interface backend (their defaults), and framework
snapshots are unsupported. Pointer buttons and the mapped CrySirror keys are
forwarded as Ruffle events; text-entry IME is not. Console targets do not
build this adapter (graph_flash's console variant has no player).

## Upstream synchronization

The current source pin is `28c5294b80d554e6c7e6d49f6d16d9994b6bc66d`.
The publisher's language selection applies to the canonical system bootstrap.
A loose BP entry is read through the session's resource policy. Named archive
entries use their requested archive. WaveMaster BW codec 2 is supported for
short effects and streaming audio. See the release checks.

The runtime selects the `getchar` result layout from BGI version evidence.
For ambiguous scripts, the optional `[game]` setting `api-set` in `config.toml`
must name a supported profile compatible with the game's BP modules. A
confirmed native profile takes precedence. The player never writes this
configuration into the installation.

The runtime includes native string/formatting and multilingual text fixes, NVL page and
paragraph retention, native version/ABI selection, background transitions and
camera panning. Movie playback now includes MP4/H.264, VP9 and AV1 with AAC-LC
audio, and BGM intro/loop streams can use different sampling rates. Scene and
global movie samples retain independent presentation schedules.

CrySirror preserves its existing frame/PCM, custom bootstrap, private storage,
network capability, input/dialog and console output seams. Bootstrap detection
uses the retained runtime's declared image bounds (including trailing bytes)
and language tags. Explicit loose/custom BP startup remains available.
Previous complete-runtime pin: `011a4495ec29a5bc140636baa724cf6ba7de5205`.
The optional non-host mobile backend retains upstream audio route recovery;
`crysirror-host` still uses session PCM and CrySirror-owned output devices.
The frame/PCM adapter is compiled only with `crysirror-host`; non-host consumers
retain the direct `HostRuntime` entry point.

## Platform evidence

| Target | Current boundary / evidence |
| --- | --- |
| macOS desktop | Release checks for integrated/network and optional native desktop output are recorded separately. |
| Windows / Linux | Shared desktop source retained; this update did not compile or run these targets. |
| iOS / Android | Retained native session/platform paths; this update did not validate target compilation or device lifecycle. |
| Browser | Upstream hosted-file/output modules retained; CrySirror integrated browser support is not established by this update. |
| Vita | Original GXM driver, two Cg/GXP programs and callback bridge retained behind optional `vita-gxm`; full console host/output connection remains incomplete. |
| Switch | Original native GPU modules retained; CrySirror host/output connection remains incomplete. |

The [Vita output module](native/vita/README.md) reuses the original shaders and
native draw implementation. It is not enabled by the default desktop player.

The current default host profile uses local or OS-mounted directories. Remote
provider integration and other target/device behavior require their own work
and evidence. See the update validation
and [the engine guide](../../docs/BGI.md).

## Optional network resources

`nfs` and `smb` are off by default. The desktop forwards its matching features.
The session worker receives the existing client-scoped storage capability and
performs resource reads there; the host event loop never reconnects or reads
native resources during a VM tick. Native file cursors share bounded block
caches without staging game data. Save data remains in the local user root.
Network gameplay and latency were not exercised against a real server in this
change.
The network resource binding uses the existing Unix descriptor or Windows capability save policy. Only the macOS branch was compiled in this session.
