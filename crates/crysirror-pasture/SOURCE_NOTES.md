# Pasture source notes

**No upstream project is imported.** Every line in this crate is CrySirror
code written from static analysis of one user-supplied installation. There is no
`*-upstream` package, no engine Git dependency and no vendored engine source, so
there is no third-party code here to license.

## Reference

| Fact | Value |
| --- | --- |
| Reference artifact | `game.exe`, 926,720 B, supplied by the installation owner |
| Identity | SHA-256 `9c5f86d6448d4767ce56bd10c10f85fc30f4ca23be909268f28445fb4bd5da67` |
| Engine ABI profile | `pasture-i386-2026-06` (`text::PROFILE_ID`) |
| Title archive | `pasture-title-2026-06` (`text::TITLE_PROFILE`, the only implemented archive) |
| Debug identity | PDB path `<project>\Release\<project>.pdb`, GUID `b4e8672d…cbe1b8`, age 721 |
| Format | PE32 GUI i386, image base `0x400000`, entry RVA `0x4a59f`, 6 sections |

The reference was never executed. No debugger, tracer, emulator, screen capture
or audio capture was used; findings come from the executable's bytes, its
header tables, its string pool and its import address table.

## What is recorded, and what is not

- Evidence is expressed as RVAs plus short literal excerpts, in code comments
  and in [`docs/native-api/pasture.md`](../../docs/native-api/pasture.md). That
  reference holds the ABI, the section census, the pool census and the behaviour
  inventory; this crate cites it rather than restating it.
- **No game data is stored**: no `game.exe`, no `.tad`, no `.wav`, no `.hlsl`,
  no `system.dat`, no `save.dat`, and no extracted or derived copy of any of
  them. Tests use synthetic fixtures only.
- **No game text is stored**: no pool segment, no `.trstr` patch segment and no
  derived text file. Code addresses segments by RVA; the table is rebuilt at
  runtime from the user's own executable (`text::scan_pool`).
- No disassembly listing is kept. The analysis was done in a local reverse
  engineering tool and only its conclusions (addresses, sizes, thresholds) were
  carried into the source.

## Boundary of the claim

This is a logic port written against one title archive of the Pasture engine.
Another release, or another Pasture title, is a new archive: the RVA tables, the
pool ids and the sizes measured here must be re-derived, not reused. The port
therefore refuses an unknown executable digest by name at launch and at boot
(and an unknown ABI profile in `Config::validate`) instead of running against
offsets from a different build. The engine-level facts (structural fingerprint,
format layer) are shared; the shared-engine evidence is second-hand (⚠️) and
recorded in the native reference.

Static analysis alone establishes the code sites and the constants. It does not
establish that the ported arithmetic reproduces the original program's observed
behaviour: that comparison would require running the original, which this change
does not do.
