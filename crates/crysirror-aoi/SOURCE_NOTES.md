# Source notes: crysirror-aoi

## Provenance

The container layouts below were cross-checked against the GARbro project's
`ArcVFS.cs` reader (MIT licence) as a *reference description*, not as code: no
GARbro source is vendored, translated or linked here, and every fact below was
re-measured against the retail copy named by `AOI_CENSUS_GAME` before it was
used. The intake did not record which GARbro revision was consulted, so **no
commit id is claimed**; a future revision comparison must pin one.

Native behavior comes from static reads of `Dragon.exe` and `AGS.dll`; commit ids
and symbol names of those binaries are not published here because they are game
data. Evidence lives as addresses in `docs/native-api/aoi.md`.

## Facts that the adapter depends on

| Fact | Evidence |
| --- | --- |
| VFS header `VF` + version u16 + count u16 + stride u16 + data start u32 + file length u32 | 19/19 archives, declared length matches the on-disk size |
| VFS row: 19-byte Shift-JIS name, offset u32, size u32, unpacked u32, packed u8 (stride 32) | same 19 archives; `packed = 0` in every row of this copy |
| BOX8 header `AOIBOX8\0` + count u32 + 4 zero bytes (16 bytes) | 40/40 containers |
| BOX8 row: 16-byte plaintext name + offset u32 + size u32 (24 bytes) | 352/352 rows match `[A-Za-z0-9_]+\.txt` |
| BOX8 bodies are XOR `0x5F` ciphertext | 352/352 bodies decrypt to the `AOIEV8` header, plus a native witness at `0x4026b1`/`0x4026ed` |
| Script header `AOIEV8\0\0` + code length u32 + string count u32, then the string heap | 352/352 scripts; the declared string count matches the heap in every one |
| `AoiOgg` wrapper is 44 bytes before `OggS` | `AA0001.aog` reads `AoiOgg\0\0` with `OggS` at offset 44 |

The six-byte XOR evidence mentioned in the change tasks is the plaintext magic
`41 4f 49 45 56 38` (`AOIEV8`) recovered from all 352 bodies; the key is the
profile constant `BOX8_XOR_KEY = 0x5F`, not a table.

## Open items

The `AoiOgg` header fields after the magic are unread; whether any
`.aog` payload is not Vorbis is unread; the 205 names carried by both `etc.vfs`
and `ev.vfs` resolve only through `Mount::read_in`, because the native precedence
is not established.
