# 0046 — Native image resources through the shared engine

Status: accepted.

## Implementation

The complete pinned arc_unpacker image inventory contains 96 decoder IDs.
All 96 now have registered Rust implementations/adapters in the optional
`crysirror-formats-arc` crate: A21, B37, C32, D5 and the reused CBG CPU decoder.
The image ledger records 80 ported and 16 partial implementations. Combining
these with the initial five archive decoders gave 101 implementations at that
image-pipeline checkpoint. The other 188 subsequently received implementations
under ADR 0065, with explicit variant limits. The inventory tool
retains all 289 original registrations and the 870-file source hash manifest.

`crysirror-image` owns the safe CPU `ImageFormat`/`ImageDecodeContext` contract,
registration, content recognition and path hints. More specific native wrappers
outrank a generic embedded codec; weak extension hints do not override a strong
PNG/JPEG signature. Identical raw layouts use known extensions or an explicit
format ID. Equal-priority ambiguous matches fail visibly.

Runtime owns the registered decoders. Bitmap, text icons, retained-layer upload,
transition masks and the renderer all call `Assets.decode_image`. The CPU PBR
loader accepts an injected image decoder, preserving native glTF texture bytes,
material color-space decisions and engine mip generation. No native VM,
original whole-frame compositor or tool executable is introduced here.

Optional bases, masks, palettes and references resolve relative to the image
through one client's capability VFS. Only typed NotFound becomes an absent
optional dependency; denied/corrupt reads remain errors. Traversal, recursion,
encoded/decoded size limits and surface validation are enforced at the common
boundary. Keys come from the shared client-scoped `KeyProvider`. Native
FC01/MCG and Majiro/RCT password algorithms use caller bytes; no per-title key
tables are embedded. Transient decoded pixels and key material are not new save
fields, native executable pointers or GPU handles.

The reflected Resources class adds `imageFormats`, `probeImage` and
`decodeImage(slot, asset, {format?,profile?})`. Existing `Bitmap.load` calls use
the same pipeline. TypeScript declarations and machine-readable API docs are
generated from this live registry.

## Remaining boundaries

The per-format [support ledger](../../tools/data/arc-image-support.json) is authoritative.
It includes ASCII-only filename-derived BJR/Cronus keys, scoped dependency
discovery limits, explicit unsupported headers/flags, and the reused CBG
decoder's evidence boundary. Original unsafe partial reads and uninitialized
tables are replaced by visible errors. TLG/PB3/ERI support is bounded by named
layouts and decoded-memory limits, not a claim that every existing game image
is accepted.

These APIs return static RGBA surfaces matching the source decoder's image
contract. Native VM cuts, pivots, message pages, animations, waits and original
saves remain adapter policy. This work does not register RealLive/AVG32 VMs,
claim all 289 formats are complete, or establish another operating system's
GPU behavior.
