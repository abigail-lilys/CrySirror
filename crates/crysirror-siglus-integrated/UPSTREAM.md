# Siglus upstream integration

Mode: `integrated`. The desktop Git revision for `siglus_scene_vm` is pinned in
[Cargo.lock](../../Cargo.lock). The import records below document the
retained workspace port. See [desktop updates](../../docs/INTEGRATED_ENGINES.md).

| Item | Recorded value |
| --- | --- |
| Repository | [https://github.com/xmoezzz/siglus_rs](https://github.com/xmoezzz/siglus_rs) |
| Complete-runtime base | `1d9a4781fe11cb8ef88e0ffc50bd3cc7c2ebc2f7` |
| Source record | [SOURCE.json](SOURCE.json) |

## Synchronized source

The upstream VM and asset sources are maintained inside this crate. The
DirectX parser and scene model now live together in `native_vm::xfile`.
The prior collection, counter and save-layout imports are part of this
baseline. [SOURCE.json](SOURCE.json) hashes the original upstream inputs,
before module path changes and CrySirror adaptations. The separately pinned
asset helper retains the previous revision recorded on its file entry.

The player supplies controller samples, cursor movement, frames and audio.
Only the upstream button and axis mapping is used from the desktop controller
module. The standalone device loop, tools, launcher and notification helpers
are excluded. Achievement commands update VM state and emit a local log event.

CrySirror keeps its transactional save operations and history stream, including
nested selection and rewind points. Button callbacks park their caller's wait.
A message choice accepts a keyboard decision on the matching release. Its
layout retains wrapped and vertical rows, and message timing uses host ticks.

## Changes retained in CrySirror

- Apply comment and flag edits to the current slot bytes to preserve unrelated fields across the three local header layouts.
- Read native slots, headers and mutable thumbnails through client storage. Stage save and image changes together, check quick-slot bounds and restore prior files on a failed operation.

- Drive message windows, reveal, automatic paging and counters from the session's host ticks. Keep stage window identities across focus changes.
- Preserve native window fields when writing unrelated configuration changes. Keep temporary script controls separate from player preferences.
- Map desktop buttons and extended keys directly to VM keys. Preserve raw script key queries when shortcuts are disabled and respect the script's history recording switch.
- Drain immediate streaming stops on the final pull before the session mixer disappears.
- Read the typographic ascent of the host-provided system face. Tests inject a local CJK face through the host and support TTC collections.
- Keep digit-prefixed exporter node names intact when lexing DirectX text models.

- Maintain complete VM/assets/archive source as internal workspace modules; rewrite crate paths without an engine Git dependency.
- Create and own each complete runtime on a bounded session worker; register the integrated factory in the default native player.
- Add offscreen native backbuffer production and CPU readback for CrySirror-owned presentation; retain ordinary, wipe and effect shader paths.
- Use a session-owned Kira pull backend producing stereo float PCM at 48000 Hz; CrySirror owns the output device.
- Inject host resource, writable-save and font roots; use upstream resource-pair material recovery without writing caller game data.
- Route message copies through the client desktop provider. Forward host keyboard, pointer, focus and modal message-box results, preserve native key policy and global/native save handling.
- Use the project icon and caller font fallback, including injected byte fonts and face index; no upstream font or proprietary game resources are copied.
- Resolve script font queries, menu families and glyph selection against the session's project directories, including `dat`. Use CrySirror's shared outline storage and apply native font settings to the running session.
- Preserve the current Vita GXM shader paths and Switch host-owned PCM backend.
- Correct Vita display captures to libvita2d's 960-pixel pitch. The CrySirror PSV player constructs the complete session on one explicitly sized 2 MiB owner thread; retain this startup stack requirement when changing console hosts.

When updating, compare the new upstream revision with the source record and
retain the host changes above. Update this record and SOURCE.json together.
Rendering, output paths and platform boundaries are in
[the integration reference](../../docs/INTEGRATED_ENGINES.md).
