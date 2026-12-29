# ADR 0106 — Shared translation artifacts and client-scoped text overrides

Status: accepted.

## Context

VNTextPatch extends the script encoding with a game-local character table.
pc2android instead supplies whole translated strings in a UTF-8 TSV. Games can
share source strings such as menu labels across unrelated builds. A table can
be internally consistent and still belong to another game.

## Decision

`crysirror-translation` owns artifact formats, decoding, validation and lookup.
VNTextPatch consumers use its decoder when reading original script bytes.
For pc2android, an embedded host explicitly supplies the TSV path at launch.
The runtime resolves the table's engine to one client, then the translation
crate independently fingerprints that client's mounted assets before installation.
Failure, including ambiguous ownership, preserves the previous table and counters.

The six columns in order are `key`, `source`, `target`, `context`, `terms` and
`build`. Each key carries the engine prefix and each row carries the same
`engine:sha256` build ID. Keys and source strings must be unique.

| Engine | Source containers in fingerprint order |
| --- | --- |
| aoi | Root-level regular files matching `*.vfs`, sorted by file name |
| artemis | `root.pfs`, `root.pfs.000`, `root.pfs.001`, `root.pfs.002` |
| bishop | `data/bsxx.dat` |
| pasture | `game.exe` |
| srpgstudio | `data.dts` |

For each container, feed its UTF-8 relative path, a zero byte and the lowercase
ASCII hex SHA-256 of its contents to the outer SHA-256. This follows the
[producer's fingerprint implementation](https://github.com/SpellingDragon/game-pc2and/blob/1f6ed3a1eb518c9b18098cb7467a6ab4eea70e89/skills/pc2android/scripts/localization_adapters.py).
Asset access uses the client's read capability and streams container bytes.
An additional producer profile needs its container recipe and a matching test vector.

## Runtime behavior and limits

At scene submission the runtime replaces the bound client's exact whole
`Visual::Text` strings. Other clients retain their text. Layout, style and
font selection remain with the engine and shared text services. Match, miss
and glyph-coverage counters advance only after the scene accepts the batch.
The embedded status keeps the original `entries`, `applied` and `missing`
fields alongside the detailed counters.

Composited image text and engine-native drawing outside this submission path
require an adapter-specific interception point. Dynamic formatting, homonyms
and translated line reflow require additional context upstream of this bridge.
A passing mount or glyph check alone cannot establish visual placement in a game.
