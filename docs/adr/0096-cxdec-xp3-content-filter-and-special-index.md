# ADR 0096: CXDEC XP3 content filter and indirect Special filename index

Status: accepted.

## Source and ownership

The owner's MIT-licensed xp3-brute revision
c82cb14302138125640478556723705aa720007b supplies the reviewed algorithms:
the parameterized CXDEC content core, static PE parameter recognizers, the
bit-permutation self-decoder, embedded `internal module` extraction, the
complemented ChaCha8 Special cipher, `setupArchiveData` SHAKE256/BLAKE2s
derivation and Special name records/tokens. They are adapted into the shared
`kirikiri/xp3` ArchiveFormat (`crates/crysirror-formats-arc/src/xp3/cxdec/`,
NOTICE-MIT there; file hashes in `crates/crysirror-formats-arc/audit/cxdec-source-audit.json`). Not imported:
Unicorn/x86 initialization snapshots, SteamStub unwrapping, tjs2dec symbolic
execution, CLI, GPU code, published per-title parameter tables or control-block
binaries. No game module code runs; no title value is embedded.

## Resource profile

```json
{"parameters": {"kirikiri/xp3": {"cxdec_modules": ["game.exe", "plugin/game.tpm"]}}}
```

Names are capability-relative companions read through `DecodeContext`
(`open_sibling`), at most 16 modules of 64 MiB each. Static facts per module
(including embedded and statically self-decoded images) are memoized by
SHA-256 in-process. An indirect Special descriptor (16-byte `offset, original,
stored` root record) without this profile, or a profile whose modules show no
generator evidence, fails the archive open.

## Nana startup input

The Nana `$` bootstrap obtains the first line of the executable's sibling
`.key` through `Array.load` and passes that string to `Storages.setupArchiveData`.
The observed initializer takes the exact UTF-16LE units, derives a 4,096-byte
SHAKE256 table, and hashes the same input with SipHash-2-4 keyed by the first
16 bytes of that table. The low digest word determines the filter mask and
offset. The first six words of the table are XORed alternately with the low
and high digest words to populate the name-stream state. The numeric
procedure differs from the legacy BLAKE2s derivation above. The adapter's
startup callback still accepts the single verified string and completes
without an external wait. The format reader checks the supplied startup input
against the mounted archive profile before publishing that callback contract
(`crates/crysirror-formats-arc/src/xp3/cxdec/nana_profile.rs`).

## Unsupported

Modules needing runtime initialization (Unicorn path upstream), packed
executables, Special layouts other than the 16-byte descriptor, multiple
Special descriptors, and generations whose parameters are not statically
materialized fail visibly.
