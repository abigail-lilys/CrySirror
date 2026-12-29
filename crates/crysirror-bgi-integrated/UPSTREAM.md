# BGI upstream integration

Mode: `integrated`. The desktop Git revision for `ethornell-vm` is pinned in
[Cargo.lock](../../Cargo.lock). The import records below document the
retained workspace port. See [desktop updates](../../docs/INTEGRATED_ENGINES.md).

| Item | Recorded value |
| --- | --- |
| Repository | [https://github.com/xmoezzz/ethornell-rs](https://github.com/xmoezzz/ethornell-rs) |
| Complete-runtime base | `28c5294b80d554e6c7e6d49f6d16d9994b6bc66d` |
| Source record | [SOURCE.json](SOURCE.json) |

Previous synchronized revision: `011a4495ec29a5bc140636baa724cf6ba7de5205`.

This [upstream range](https://github.com/xmoezzz/ethornell-rs/compare/011a4495...28c5294b)
adds WaveMaster audio, per-window message state, localized archive selection,
shortened BP string pools and versioned BP dispatch. The standalone macOS
folder picker, CLI and Android launcher are outside the integrated session.
The host selects explicit scripts and owns input, presentation and PCM.

## Changes retained in CrySirror

- Select system glyph fallback after loading the session primary face on macOS, Linux and Windows, independently of the standalone window feature.

- CrySirror-owned session worker, immutable completed frames and session-owned 48 kHz stereo PCM. The host output queue uses the upstream independent scene/movie schedule.
- Keep host-selected bootstrap, font, input/dialog handling and installed-resource view. Launch detection uses the retained BP image bounds and language-tag policy.
- Primary-root native writes use the existing private user overlay; this subsumes the upstream BGI.gdb alias while keeping the resource directory read-only. Upstream test cases that require its narrower writable-name whitelist are not imported.
- Upstream mobile audio route recovery remains behind the optional non-host backend; integrated sessions retain CrySirror-owned devices and PCM.
- Keep existing GPU namespace, file-policy/platform seams and MPEG codec boundary; no standalone upstream launcher or audio device is enabled.

When updating, compare the new upstream revision with the source record and
retain the host changes above. Update this record and SOURCE.json together.
Later selected imports, rendering/output paths and platform boundaries are in
[the integration reference](../../docs/INTEGRATED_ENGINES.md).

Latest synchronization: 2026-12-22 validation.
