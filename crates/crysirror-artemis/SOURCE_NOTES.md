# Source notes and attribution

Prior work this adapter reuses, the evidence that pins it, and what remains
open. Both references are MIT-licensed; their notices are kept beside the
ported code (`src/pfs.LICENSE`, `src/script.LICENSE`) and the adopted parts are
narrower than the upstream files.

## GARbro — `pf8` archives

- Source: `GARbro` `ArcFormats/Artemis/ArcPFS.cs`, Copyright (C) 2016-2017
  morkt, MIT.
- Pinned commit: `b09ee4570ccb1daf6ac56710ee8934dc0b8baeb0`.
- Adopted: the version-8 directory layout (magic `pf8`, `u32` at 0x03 = first
  record offset − 7, `u32` at 0x07 = entry count, records of
  `u32 name length / name / u32 reserved / u32 offset / u32 size`), the
  `key = SHA1(index)` rule where `index` is the file range `[7, 7 + u32@3)`,
  and the repeating-XOR payload transform.
- Not adopted: the version 2/4/5/6/9 branches (no sample evidence), the
  `.ipt` image decoders, and the GUI/tooling around them.
- The reader never stores a pad constant: `derive_pad` hashes the volume index
  at run time, and the magic check rejects every other `pf` version by name.

### Pad evidence: SHA-1(index) matches 4/4 volumes

The W0 probe recovered each 20-byte pad from known plaintext inside the volume
(PNG IEND trailer, Vorbis identification header, `OggS` page chains) and then
compared it with `SHA-1(index)` computed from the volume alone:

| Volume | Entries | Recovered pad = SHA-1(index) |
| --- | ---: | --- |
| `root.pfs` | 658 | yes |
| `root.pfs.000` | 2,234 | yes |
| `root.pfs.001` | 10,111 | yes |
| `root.pfs.002` | 292 | yes |

All four match byte for byte, including the patch volume whose `.002` entries
override 292 names from `root.pfs`. This is why no key material is embedded in
the adapter and why the rule also holds for a volume that contains no
self-identifying entry.

## VNTranslationTools — `.asb` containers

- Source: `VNTranslationTools`, `VNTextPatch.Shared/Scripts/Artemis/`,
  Copyright (C) arcusmaximus, MIT.
- Pinned commit: `36fbe909d02f2e9bb187443e03e2df595f56bfec`.
- Adopted: the `.asb` reading rules only (`ReadFile`/`ReadItem`/`ReadString`:
  `ASB\0\0` header, `i32` item count, `i32` type 0 = command / 1 = label,
  `i32` length + UTF-8 + NUL strings).
- Not adopted: its text extraction and patch write-back, and its `.ast`/`.art`
  parsers (the `.iet` line grammar is cross-checked against the byte evidence
  instead). The private Lua parser in that repository is deliberately not
  reused: script execution belongs to the shared `crysirror-lua`.

## Pluto — reimplemented from the stub binary

- Source: `launcher.exe` only (5,285,592 bytes, unmodified). `pluto` is not a
  pack member (13,003 published names, none contains `pluto`) and is not a
  loadable module: it is a C library baked into the executable and registered
  from the static module table at VA `0x89411c` (module string `"pluto"` at VA
  `0x802094`, reference VA `0x5bc3fc`):
  - `persist` name VA `0x802060` → entry VA `0x641110`;
  - `unpersist` name VA `0x802054` → entry VA `0x642ac0`.
  The `.rdata` block around `0x801f84`–`0x802094` carries the diagnostics the
  entry points raise (`__persist`, `Type not literally persistable by
  default`, `Attempt to persist a C function`, `Metatable forbade
  persistence`, `Can't persist currently running thread`), which is how the
  entries above were tied to the value serializer.
- Adopted: the wire format recovered from the disassembly (type tags, object
  indices, table markers, metatable ordering, the nil/integer head) and the
  sample evidence under `savedata/`. The grammar and the addresses of every
  rule are in `src/pluto.rs`.
- Not adopted: no C source, no vendored Pluto source, no third-party
  implementation is translated or linked. Only observable format facts from
  the binary are used, so the licence of the original Pluto library is not
  engaged; the Rust in `src/pluto.rs` is original to this crate.
- Oracle: the shipped `savedata/saveg.dat` (10,413 B) and `system.dat`
  (5,684 B) are `BOWG`/`BOWX` containers (4-byte tag, `u32` 1003, inflated
  length, zlib). `saveg.dat` carries three Pluto values — `g.config`
  (2,266 B), `g.system` (2,113 B) and `g.script` (60,365 B), 64,744 B total —
  and every one re-encodes to the identical bytes. `system.dat` carries no
  Pluto value: its records are the `s.*` string variables (`s.engineversion =
  "3083"` …), stored as length-prefixed bytes rather than as Pluto strings.

## Open items

- **`.mp4` plaintext exception.** `pa/movie/ed.mp4` is stored as a plaintext
  ISO-BMFF box while every other sampled payload is pad-obfuscated. The engine
  image contains no `mp4`/`ftyp`/`encrypt`/`decrypt` string, so the native rule
  is not established. The reader fails that entry visibly with both readings
  (exempt entry vs. wrong pad) instead of returning decrypted garbage.
- **Six duplicate tag names.** `goto`, `stop`, `jump`, `call`, `wait` and
  `trans` exist in both the native catalogue and `tags.*`. The interim order
  dispatches the native entry; the original precedence is in the
  reference's Dynamic dispatch section.
- **Unknown native denominator.** `macroadd`/`macrodel` and luabind register at
  run time, so the 152 native tags (146 contiguous + `var`, `skip`, `lua`,
  `print`, `rp`, `font` registered separately by constructor RVA 0x148a70) and
  49 `CLua` methods are a lower bound.
  Contract state per name is `src/host_map.rs`.
- **Native save schema.** `BOWG`/`BOWX` values (version 1003, zlib-inflated
  payload) are a `[u32 name length][name][u32 length][value]` record stream.
  The Pluto value grammar inside the records is recovered (above), and
  `saveg.dat`'s three values round-trip byte for byte. The stream header that
  precedes the first record in `saveg.dat` (60 bytes: a script name,
  `system/first.iet`, and nine words) and the footer (the last 32 bytes, ending
  in an offset back into itself) are observed but not established, so the
  adapter still refuses native save/load as a whole; the variable map and the
  serializer are available to the `var`/save work when that record layout is
  settled.
- **`lyshader`.** D3DX9 pixel/vertex effects have no shared equivalent yet.
- **Shared Lua 5.1 escape gap (resolved elsewhere, ships with this PR).** The
  shared `crysirror-lua` lexer rejected a Lua 5.1 dialect escape (`\!`) in
  `system/adv/system.lua:84`. the fix
  (`lua: keep unknown string escapes in the 5.1 and LuaJIT dialects`) is part
  of this branch's one `crysirror-lua` commit; the adapter still neither
  rewrites nor normalizes script bytes.
