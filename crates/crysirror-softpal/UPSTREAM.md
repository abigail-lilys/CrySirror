# SoftPAL upstream integration

Mode: `integrated`. The desktop Git revision for `pal-vm` is pinned in
[Cargo.lock](../../Cargo.lock). The import records below document the
retained workspace port. See [desktop updates](../../docs/INTEGRATED_ENGINES.md).

| Item | Recorded value |
| --- | --- |
| Repository | [sena-rs](https://github.com/xmoezzz/sena-rs) |
| Complete-runtime base | `5ea58b0a02bd591b0267c8b48b6969147c76ccd3` |
| Selected Vita driver import | `7f633dbb89408297827d6c1857eb8e97dc363dff` |
| Runtime source record | [SOURCE.json](SOURCE.json) |
| Component source record | [Vita driver provenance](native/vita/README.md) |

## Changes retained in CrySirror

- Maintain the complete asset/script/VM implementation as internal workspace modules.
- Use a CrySirror-owned session worker, input and managed frame/PCM output.
- Inject resource, writable save and font roots; retain native NLS/aspect/save policy.
- Preserve the native Vita scene-driver boundary as a separate platform component.

The original import did not record a full revision. At that import, 104 of
113 mapped runtime modules matched `7f633db` after normalizing module paths
and whitespace. This synchronization records all 113 modules against
`5ea58b0a`. It includes localization, native save snapshot release and
inherited sprite crossfade state. The embedded font and standalone player
are outside the host integration.

The audio mixer lives in [src/mixer](src/mixer) and uses the upstream vendored Kira 0.12.1. Its StreamingSound destructor
signals the decoder worker to stop when the mixer releases a stream.
See the [upstream patch record](https://github.com/xmoezzz/sena-rs/blob/5ea58b0a02bd591b0267c8b48b6969147c76ccd3/vendor/kira/UPSTREAM.md)
and integration validation.
