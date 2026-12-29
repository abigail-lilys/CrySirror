# Aoi / AGS developer reference

[All engines](README.md)

Mode: `adopt`. ABI profile: `aoi-win32-x86-box8`.

## ABI and host contract

The profile is the 32-bit Windows AGS build that stores VFS version `0x0101`,
BOX8 bodies as XOR-`0x5F` ciphertext and event scripts as `AOIEV8` payloads.
Container and script facts below were measured by
[`census`](../../crates/crysirror-aoi/src/census.rs) against a local retail
copy (read-only, never stored in this repository). Nothing in this table is a
runtime behaviour claim: no game has been booted from this crate yet.

| Native area | CrySirror service / implementation | Return / completion |
| --- | --- | --- |
| VFS archives (`*.vfs`, version `0x0101`) | `archive::mount_archives` over the shared `aoi/vfs` reader; 19 archives / 10,599 rows mounted on the retail copy | `open` returns the whole entry body, bounded by `ENTRY_LIMIT` |
| BOX8 containers (`AOIBOX8\0`, 16-byte header, 24-byte index entries) | `archive::BoxArchive`; the XOR `0x5F` also has a native witness at `0x4026b1`/`0x4026ed` | `open` returns the decrypted body; out-of-range rows fail |
| Event scripts (`AOIEV8`) | `archive::Script` splits code and string heap; `vm::Machine` dispatches the 52 listed defined opcodes (49 handled, 3 defined-but-unused open; [§Opcode status (03.4)](#opcode-status-034)) | named error carries opcode, unit and pc |
| Syscall surface | `syscalls::draw_image` for `0x52` (shared `aoi/iph`), BGM `0x40`/stop `0x41`/SE `0x42`; territory `0x50`/`0x51`, the `0x53` slot/effect and the `0x60`..`0x66`/`0x72`..`0x80` tables are adapter state (no scene node is invented) | draw returns a decoded `ImageSurface`; BGM plays channel 0 with the `bgm%02d.ogg` entry and the session level; `0x52` places the sprite at `x_table[slot] - width` |
| Title task and title menu | `native::TitleTask` (scroll/background/assembly/poll), `ui::UiPanel`/`ui::Ground`, `vm::Machine` input block | poll segment dispatches `GameStart` (three-frame chain: ground reset, `pro.box/pro00.txt`, `Office`) or `_AgsexSystemEnd`; `GameSave`/`SystemWnd` open their windows (03.15), `OmkMain` fails by name |
| Office task (in-game screen) | `native::OfficeTask`; `0x41f1ac` territory `ofc_a00.iph` + `ofc_b00..b09` panel + the `ofc_c00/c02/c03` keys, `0x41f74d` numeric slot script, `0x41fbf9`/`0x41fc80` poll | the init frame draws 640×480 through the shared `aoi/iph`; the second frame opens `ev0000.box/ev0000.txt` from slot 0 and runs the `0x41f8ba` tail; the poll dispatches `+0x2c` SystemWnd, `+0x34` save window, `+0x38` load window; HUD and hotspot segments open |
| Native save (`dragon.sav/dragon.dat`, `dragon.sav/dragon.red`) | `save::RecordContainer` / `save::RedSave` / `save::SessionSave`: `dragon.dat` is the 13-byte container alone (retail 233 bytes, header declaring `0x339c`, block sub-code 1); `dragon.red` prefixes it with `ARead8\0\0` and two opaque u32 words (retail 1548 bytes, header declaring `0x1b80`, block sub-code 2); no `0x94` XOR | the container, magic and atomic per-file export are modelled; the retail payloads use unported sub-codes and fail by name, while the raw-copy form round-trips |
| Slot files (`dragon.sav/dragon%02d.dat`) | `save::SlotContainer` (XOR `0x94`, 13-byte header, raw-copy blocks); `native::SaveTask` writes/reads through `HostServices::storage(client)` (`dragon.sav` namespace, read-only mount as fallback) | a save confirm writes the live `0x44450` ground block; a load stages the selected file and `0x4228af` copies it back and runs `GameStart(0)` |

### Denominators

Counts are entries in native tables, not a completeness promise. A number that
could not be obtained statically is written as 未知.

| Denominator | Value | Evidence |
| --- | ---: | --- |
| Defined instruction opcodes | 64 | Dispatcher in `Dragon.exe`: `op - 1 <= 0xE2`, byte map at `0x405476`, 65-entry handler table at `0x405372`, default branch prints an error |
| Instruction units in this game's scripts | 81,548 | `census` segmentation, exact consumption of all 352 code sections |
| Distinct opcodes used by this game | 47 | same run |
| Named `AGS.dll` exports | 198 | PE export table (static read; arity is the `@N` decoration) |
| Syscall → `HostServices` mappings | 63 | [§Syscall inventory (03.5)](#syscall-inventory-035): 16 Handled, 42 Recorded (captured Open), 5 OriginalNoop |
| Script operand semantics per opcode | 未知 | operand *layout* is validated; meaning is not mapped |

### Native dispatch facts

- Opcodes `0x01..=0xE3` hold 64 defined entries and 163 undefined values;
  `0x00` and `0xE4..=0xFF` are undefined as well. Undefined bytes reach the
  dispatcher's error branch. The table is not a dense range:
  `0x08`, `0x09`, `0x0D..0x1F`, `0x2C..0x2F`, `0x36`, `0x37`, `0x3A..0x3F`,
  `0x43..0x49`, `0x4B..0x4F`, `0x54`, `0x56`, `0x57`, `0x5B..0x5F`,
  `0x67..0x6F`, `0x79..0x7F`, `0x82..0xDF` are undefined and fail visibly.
- Operands are tagged values. Tags observed in this game: `0x01` (unit, 1 byte),
  `0x04` (variable reference, u16), `0x10` (immediate, u32), `0x20`/`0x22`
  (name reference, u16), `0x40` (label reference, selector byte + u32), `0x80`
  (name reference, u16) and `0x82` (name reference plus a second tagged
  selector). Every other tag byte is rejected by the native value dispatcher.
- Opcode `0x0A` carries a comparison whose operand layout depends on the first
  operand's tag; the exact rule is recorded in `census::ends`, not assumed.
- The script header is `AOIEV8\0\0` + u32 code length + u32 string count, then
  the code section followed by a NUL-terminated GBK string heap. The
  declared string count matched the heap in 352/352 scripts.
- Message text comes from the script string heap (31,273 non-ASCII GBK
  strings; the 10,113 ASCII strings are resource names such as `ev906a0.iph`).
  A separate text file and a text table in `dragon.sav` were not found: 未知
  for any other source.

### Compilation versus behaviour

Compilation is `cargo test -p crysirror-aoi --release` on the local desktop
toolchain. Behaviour is the `census` run plus the sparrow replay over one local
retail copy (read-only; the directory is byte-identical before and after). They
are separate claims: a green build says nothing about the game, the census
numbers say nothing about a playable adapter, and one decoded draw says nothing
about a playable title screen. Real-device evidence: 未知.

### Unknowns

- 未知: meaning of each opcode and its native wait/return contract.
- 未知: `AGS.dll` export → CrySirror capability mapping and argument arity beyond
  the `@N` decorations.
- 未知: the field layout *inside* `dragon.dat`/`dragon.red`; the container
  (13-byte header, block stream, `ARead8\0\0` magic) is read, the payloads are
  only imported when their blocks are stored or raw copies.
- 未知: the two trailing arguments and native skip poll of `_CTaskMoviePlay@16` (`0xe1`); cutscenes play through shared `HostServices::media_*` over staged Ogg/Theora+Vorbis companions (`<stem>.ogv`) or directly supported streams, while raw untranscoded `iv50` AVIs fail by name in the shared decoder.
- 未知: BOX variants other than `OX8\0` and VFS version `0x200`.

## Sparrow replay: entry script, instruction subset, stop point

The first script-to-screen attempt (SP.1) ran a real directory through
`archive::mount_archives` + `vm::Machine` with a recording host. Evidence
classes are marked: **static** = read out of `Dragon.exe`/`AGS.dll`,
**behaviour** = produced by running this crate over the retail copy,
**unknown** = not established.

### The title frame is not a script draw (static)

- The title is a native task: `0x409d32` → `0x409d47` → `0x409d51` calls
  `_AgsTaskAllocChild@20(work, "Title", 0x60, 0x409d74, &out)` with a 96-byte
  work block; `0x409d74` deletes a territory and calls
  `_AgsTerritoryChangeEffect@8(0xb, 0xffff)`. The startup body (`0x9d32`) only
  calls `0x25049` (engine init) and installs `0x409d47` as the next frame; no
  `0x402334` call exists on that path, so **no script runs before the title**.
  The `Title` init frame (`0x409d92`) itself calls `_AgsTaskGroundWorkGet` and
  `0x22db0` (the ground reset) before painting.
- The title images live in that routine's literal pool
  (`0x469b4`–`0x46b44`): `tit_a00.iph` … `tit_a05.iph`, `tit_b00.iph` …
  `tit_b21.iph`, `logoani.iph`, `NC0101.aog`, `se003.wav`, `se004a.wav`,
  `#FFFFFF`, `CharaRogo`, `Title`.
- Across all 352 scripts, the string heaps contain **zero** references to
  `tit_*`, `logo*` or `Title`. The only `open`-like hit is `pro00.txt` naming
  `open.box`. Scripts therefore cannot draw the title frame; the chain
  `archive → script → title` is falsified at its last step, not at its first.
- `chip.vfs` does contain `tit_a00.iph` (320,336 bytes, `RIFF…IPH\0`) and
  `logoani.iph`, so the native routine loads them by name — the assets exist,
  the script reference does not.

### Entry script (static)

- `0x422ce0` allocates a task: `_AgsTaskAllocChild@20(…, "GameStart", 4, 0x422d0e, &handle)`.
- `0x422d72` (that task's body) calls `0x402334(work, "pro.box", 0, 0)`, the
  shared script-open helper. So the first script the game opens is
  `box.vfs/pro.box`, entry `pro00.txt` — opened by the title menu's
  `GameStart` dispatch, after the startup already chained the `Title` task.
  Recorded as **推断** for the ordering, not for the call itself, which is
  direct.

### Script loader shape (static, matches the census)

`0x4024b7` reads one BOX8 entry: 16-byte header (`AOIBOX8\0`, count u32, 4 zero
bytes), `count × 24`-byte rows (16-byte name XOR `0x5F`, offset u32, size u32),
body XOR `0x5F`, then `code = body + 16` (`0x40282f`), string heap from
`code + code_len`, and a `char*` table with `strcnt` entries filled at
`0x4028a0`. The XOR `0x5F` therefore has a native witness in addition to the
352/352 plaintext magic.

### Value tags (static, `0x40562d`, map `0x405c57`, table `0x405c3b`)

| Tag | Payload | Meaning | Handler |
| --- | --- | --- | --- |
| `0x01` | none | absent; the instruction substitutes its default | `0x405be3` |
| `0x04` | u16 | string table index (bound `ctx->0x28`, base `ctx->0x34`) | `0x405b6b` |
| `0x10` | u32 | immediate | `0x405b1e` |
| `0x20`, `0x22` | u16 (+index) | variable slot; `0x22` adds `value * 4` | `0x40596c` |
| `0x80`, `0x82` | u16 (+index) | variable slot, bank bits `0x8000`/`0x4000` | `0x40570c` |
| `0x40` | selector u8 | label/flag selector; a following u32 is the branch target | `0x405901` |

Every other tag reaches the dispatcher's error branch. `0x04` resolving to the
*string table* (not a variable bank) is what makes `0x52 <string>` a draw call.

### Implemented opcode subset at SP.1 (static evidence per handler)

**Correction (2026-12-05, W3):** this is the SP.1 subset. The full 47-opcode
table, the resolved `0x0a`/`0x38`/`0x39` forms and the corrected `0x05`/`0x06`
handler addresses are in [the 03.4 section](#opcode-status-034).

| Opcode | Handler | Native effect |
| --- | --- | --- |
| `0x01` `0x05` `0x06` | `0x4031c1` `0x403320` `0x40332c` | advance only (accumulator/wait-flag resets; `0x05` is `0x403320`, `0x06` is `0x40332c` — corrected in 03.4) |
| `0x02` `0x0b` | `0x4031c6` `0x403686` | read u32, jump |
| `0x03` / `0x04` | `0x40321b` / `0x4032a2` | push `pc + 4` + jump / pop and jump |
| `0x07` | `0x403338` | evaluate one value, `_CTaskWait@16` (unit: one engine tick — `AGS.dll` `0x10004483` increments `task+0x10` per frame and completes at `counter >= v`) |
| `0x20` | `0x4036ea` | `*op1 = *op2`, op1 must resolve to a slot |
| `0x40` `0x41` `0x42` | `0x40428f` `0x4042be` `0x4042c9` | `_AgsSoundBgmPlay` / `_AgsSoundBgmStop` / `_AgsSoundWavePlayFile("se%03d.wav")` |
| `0x4a` | `0x40422c` → `0x405589` | copy a 24-byte record into script slot `op1` (bound 30, table `gw+0x3204`) |
| `0x50` `0x51` | `0x404340` `0x4043c5` → `0x402c9f` | `0x50`: territory create/change (name + value carried); `0x51` argument meaning unknown |
| `0x52` `0x53` | `0x404415` `0x40454e` → `0x405fec` | `_AgsSpriteCreatFile@16` + `_AgsSpritePossSet@12` (draw), ten-slot table, `x_table[slot] - rect`; `0x53` deletes the slot and runs `_AgsTerritoryChangeEffect` |
| `0x30` `0x32` `0x35` `0x81` | `0x403d7c` … → `0x405d08` | string-buffer append (message/status text); the SP.1 "load a sprite by name" reading is superseded by 03.13 |

**Correction (2026-12-09):** the `0x52` `0x53` row above holds for `0x52` only; `0x40454e` passes 0 where `0x52` passes the string-table pointer, so `0x53` reads two numeric operands (sprite slot + `_AgsTerritoryChangeEffect` id) and creates no sprite. The slot's `Command::RemoveVisual` and the `10 * family + digit` effect split were added in 03.4.

### Stop point at SP.1 (behaviour, superseded by 03.4)

**Correction (2026-12-05, W3):** the stop below is what the SP.1 subset did. `0x0a`
is now decoded from the handler and the entry script runs to its end; see
[the 03.4 section](#opcode-status-034). The paragraph is kept because it is the
record of what was observed then.

`pro.box/pro00.txt`, 32 instructions, stops at **opcode `0x0a`, pc `0x010d`**:

```
aoi sparrow: mounted 19 archives, 10599 rows (10394 distinct names), 40 boxes, 352 scripts
aoi sparrow: executed 32 instructions, 16 script slots, 1 unmapped syscalls
aoi sparrow: stop opcode 0x0a at unit 32 (pc 0x010d) is a conditional branch
whose operand form is not established: the handler at 0x403370 compares either
two label selectors or an immediate against a 0..=5 operator, and the bytes
here fit neither, so the machine refuses to guess
```

Before the stop the run is real work: `0x50 <string 0> 10` — the first
operand resolves to `ev901a0.iph`, so the entry script does name a real image,
for the territory/background syscall (argument meaning still unknown);
`0x40 2` (BGM track 2, recorded, no asset path derivable);
16 × `0x4a imm(slot) str(index)` registering `ev0000.box` … `ev1800.box`
(slots 0–6 and 10–18); and 11 × `0x20` slot writes (`10`, `300`–`305`, `309`–
`311`, `321` zeroed, `286 ← 8`). The two unmapped syscalls are recorded, not
dropped:

```
(0x50, "territory set: name ev901a0.iph value Immediate(10)")
(0x40, "bgm play: track 2 (asset resolution unknown)")
```

Why `0x0a` is not guessed: the handler needs either a `0x40` label first
operand (then compares two selectors) or a `0x10` immediate followed by an
operator byte in `0..=5` then a second value; here the first operand resolves
to a variable slot and the next byte is `0x40`, which is not an operator. Two
readings are possible (variable-bank index `0x3380` versus a mis-aligned
operand), and picking either would fabricate control flow for 143 scripts that
branch this way.

### Draw syscall proven on real data (behaviour)

`setu000.box/setu001.txt` starts `05 52 <string 0> 04 05 12`; string 0 is
`ta06a00.iph`. Two instructions reach a real draw:

```
aoi sparrow: drawn ta06a00.iph 449x480 colours=65 args=[4, 5, 12]
```

The bytes come from `st.vfs`, the surface from the shared `aoi/iph` decoder,
and the recording host receives one `PutVisual`. This proves
`archive → script → image decode → scene command` on retail data; it does not
prove the title, which the section above rules out for scripts.

### Still open at SP.1 (superseded for `0x0a`, `0x38`, `0x39` and `0x07`)

The four items below were closed by 03.4; see
[the 03.4 section](#opcode-status-034). What remains open is listed on the
[wiki page](../wiki/engines/aoi.md#known-gaps).

- ~~未知: `0x0a` conditional form~~ — resolved: two established forms.
- ~~未知: `0x38`/`0x39` script-call convention~~ — resolved: `0x4040dc` passes an integer entry index plus a name pointer; `0x39` reopens the caller (`0x401f90` → `0x402334`).
- ~~未知: `0x50`/`0x51` territory operand meaning, and the three integers `0x52`
  carries~~ — resolved for `0x50` and `0x52`: `0x50` carries a name/value pair; `0x52` carries slot / unread (clamped `0..9`) / effect id, and the slot picks `x_table[slot]`. `0x51` stays open.
- ~~未知: the unit of the `0x07` wait value~~ — 推断 (ms assumed), see 03.4.
- 未知: the 24-byte script-slot record layout beyond its leading name pointer.
- ~~未知: text encoding of the string heap~~ — measured in 03.13: all 31,273
  non-ASCII strings of the 352 scripts decode with `encoding_rs::GBK` and zero
  replacement errors, while Shift-JIS fails on 22,834 of them. `Script::text`
  decodes GBK; the raw bytes stay in `Script::strings`.

## Archive and media layer (SP.2)

Measured 2026-12-05 on the same retail copy, read-only. Classes: **behaviour**
= produced by `cargo test -p crysirror-aoi --release` with `AOI_CENSUS_GAME`
set (the tests only read the directory); **static** = read out of the container
bytes without booting the game; **未知** = not established. No game file is
copied into the repository, and no byte of the retail directory changes.

### VFS index facts (behaviour)

- Every `*.vfs` header declares its own file length and the two agree in 19/19
  archives (`vfs_len_mismatch=0`). A truncated copy therefore shows up as
  declared > on-disk, which `archive::mount_archives` uses to name the entry the
  truncation cut (`entry NAME ends at .. past the 0x..-byte file`) instead of
  mounting a short body.
- The 219 `.ln` and 219 `.pt` entries all live in `link.vfs`, paired by stem
  (`M_A000.ln`/`M_A000.pt` …), 29–330 bytes each. Their bodies are self-sized
  little tables with no name inside them, and no script in the 352 `AOIEV8`
  bodies names either extension (0 references across all string heaps). They
  are ordinary members read by name, not alias/link entries; the mount
  implements no alias resolution and invents none.
- 205 names are carried by two archives each, always `etc.vfs` and `ev.vfs`,
  always `ev*.iph`, and all 205 differ in content (`ev001a0.iph` is 12,896 B in
  `etc.vfs`, 346,812 B in `ev.vfs`). Which mount the native loader prefers is
  未知, so `Mount::read` refuses such a name and names both archives;
  `Mount::read_in(archive, name)` reads the one the caller means. Assets the
  currently proven paths use (`ta06a00.iph`, `ev901a0.iph`, `tit_a00.iph`,
  `logoani.iph`, `NC0101.aog`, `se003.wav`) are unique.
- BOX8 index names are plaintext in 40/40 containers (352/352 rows match
  `[A-Za-z0-9_]+\.txt`); only the entry *bodies* are XOR `0x5F` ciphertext. The
  earlier "16-byte name XOR `0x5F`" note for the loader at `0x4024b7` is
  superseded by this measurement. What that routine XORs before using a name
  (if anything) stays 未知; the stored row is read as it lies.

### Media dispatch (behaviour unless stated)

- Images: `media::load_image` chooses `aoi/iph` or `aoi/agf` by content. The
  retail copy carries 2,071 `.iph` and no `.agf`, so the AGF branch is
  **source implemented (shared), fixture verified, not reached by this game**
  (fixture: `AGF\0`, version 1, command 1 literal + command 2 repeat).
  `ta06a00.iph` decodes through the same entry point the draw syscall uses
  (449×480 in the sparrow run above).
- IPH frames are 16-bit Bgr555 with the `bmp ` subtype marker at `0x38`. A
  container without that marker, and one whose depth is not 16, both fail by
  name (`unknown IPH subtype`, `unsupported IPH bit depth`); neither returns a
  blank surface.
- Audio: `media::open_audio` removes the 44-byte `AoiOgg` header through the
  shared `aoi/aog` transform, which is the retail shape (`AA0001.aog` reads
  `AoiOgg\0\0` … with `OggS` at offset 44). `.ogg` and `.wav` entries pass
  through unchanged. No PCM is produced in the adapter: the stripped bytes are
  the input of the shared decoder (`crysirror-audio` `decoder::open_memory`,
  which probes the container and decodes Vorbis), so no second decoder exists
  here.
- 未知: the `AoiOgg` header fields after the magic (only the magic and the
  44-byte length are established), and whether any `.aog` payload is not
  Vorbis. 未知: native behaviour for the 205 duplicated names.

## Opcode status

Measured 2026-12-05 with `cargo test -p crysirror-aoi --release --test sparrow` over
the same read-only copy. Every opcode the 352 scripts use (47 of the 64 defined
entries; `census` histogram) is decoded with the census operand layout, which
reproduces all 352 code sections exactly. Three statuses keep a gap visible:

* **handled** — the native effect is established from the handler body and is
  dispatched (interpreter state, shared decoder or `HostServices`); `0xe1`
  plays through `HostServices::media_*` (missing files or an undecodable raw
  stream fail by name);
* **open** — a capability gap with no host mapping; where its operand layout is
  established the instruction advances with the request captured in
  `Machine::unmapped()` and warned once per opcode — nothing is invented. No
  opcode the scripts use keeps the fail-by-name form today.

| opcode | handler | status | native effect / record |
| --- | --- | --- | --- |
| `0x01` | `0x4031c1` | handled | advance only |
| `0x02` | `0x4031c6` | handled | read u32, jump (`0x406c34`) |
| `0x03` | `0x40321b` | handled | push `pc + 4`, read u32, jump |
| `0x04` | `0x4032a2` | handled | pop the code stack and jump |
| `0x05` | `0x403320` | handled | accumulator reset (`[ebp-0x18] = 0`), advance |
| `0x06` | `0x40332c` | handled | wait-flag reset (`[ebp-0x34] = -1`), advance |
| `0x07` | `0x403338` | handled | one value → `_CTaskWait@16(v,0x1403,0x2000,2)`: a tick budget the three key masks can cancel; `VmYield::WaitForInput` per tick until the predicate completes |
| `0x0a` | `0x403370` | handled | conditional branch, both established forms (below) |
| `0x0b` | `0x403686` | handled | read u32, jump |
| `0x20` | `0x4036ea` | handled | `*op1 = *op2` |
| `0x21` | `0x403762` | handled | `dest = a + b`, or `dest += a` when the third operand is absent |
| `0x23` | `0x4038c3` | handled | `dest = a * b` (`imul`), same absent form |
| `0x24` | `0x403975` | handled | `dest = a / b` (`idiv`, truncating) |
| `0x25` | `0x403a27` | handled | `dest = a % b` (the `idiv` remainder) |
| `0x26` | `0x403ad9` | handled | flag byte `= 0xff` |
| `0x27` | `0x403b02` | handled | flag byte `= 0` |
| `0x28` | `0x403b2b` | handled | `dest = _AoiRandom(a, b)` (deterministic local generator) |
| `0x30` | `0x403d7c` | handled | `0x405d08`: append `<u>` + line + `\n` to the message buffer |
| `0x31` | `0x403dea` | handled | `0x407af0` allocates the `MessageWnd` task from the accumulated buffer; `code_base+cursor-1` (`0x403df3`) is the restore address, an offset in this script's code |
| `0x32` | `0x403cf5` | handled | speaker into buffer A and the voice reference into the interpreter field |
| `0x33` | `0x403ee7` | handled | u32 restore address + three tagged values into `interp+0xf0`/`+0x11c`/`+0x144` (bound 10); the address is an offset in this script's code; the label joins its own option buffer with `<u>` |
| `0x38` | `0x4040dc` | handled | `0x402334(src, name, entry, 0)` opens a script frame |
| `0x39` | `0x4041e8` | handled | reopen the calling script (`0x401f90` → `0x402334`); the adapter reopens the parent frame's script at pc 0 and keeps the resume pc on the `0x03` stack |
| `0x40` | `0x40428f` | handled | `_AgsSoundBgmPlay@4` → `Command::PlayAudio` channel 0, looping; the track resolves to `bgm%02d.ogg` (`Dragon.exe` `0x46e08`, `wav.vfs` `bgm02.ogg`..`bgm13.ogg`) and the gain is the session BGM level |
| `0x41` | `0x4042be` | handled | `_AgsSoundBgmStop@0` → `Command::StopAudio` channel 0 |
| `0x42` | `0x4042c9` | handled | `_AgsSoundWavePlayFile@8("se%03d.wav")` → `Command::PlayAudio` channel 1; the mount resolves the name to its owning `__aoi/<stem>` |
| `0x4a` | `0x40422c` | handled | copy a record into script slot `op1` (native bound 30) |
| `0x50` | `0x404340` | handled | `0x402c9f` receives a name and one value; the native territory image load is not decoded, so the pair is carried in `ui::Ground` |
| `0x52` | `0x404415` | handled | `_AgsSpriteCreatFile@16` + `_AgsSpritePossSet@12` through `aoi/iph`; the ten-slot `work+0x38` table is indexed by operand 2 (`_AoiMathLimit(v,-1,9)`), operand 3 is clamped to `0..9` and unread, operand 4 is the effect id; the node is placed at `x_table[slot] - width` (nine dwords at `0x406009`), and slot 9 fails by name |
| `0x53` | `0x40454e` | handled | two numeric operands: the sprite slot (`_AoiMathLimit(v,-1,9)`, absent → -1, the whole 10-entry table) and the `_AgsTerritoryChangeEffect` id (absent → 0xa); `0x405fec` gets name 0, so no file is read: the slot node is removed (`Command::RemoveVisual`, all ten at -1) and the effect word is split as `10 * family + digit`; family 0xa digit 1 is the measured ramp, digit 2 (retail 12) is its modelled sibling |
| `0x60` | `0x404852` | handled | `0x4072d0` registers a `_AoiCardInit` row (name + four dwords) in `work+0x47870` (count `+0x47874`) |
| `0x61` | `0x404959` | handled | `0x407264` looks the name up and `0x4070fd` marks the card in the `work+0x3ecc0` visibility list |
| `0x62` | `0x404994` | handled | `0x42354e(string,a,b)`: `__allmul` multiplies the two numbers and `0x423315` adds the 64-bit product to the named row of the five-row table at `work+0x3f308` (total `+0x38`, clamped at 0) |
| `0x63` | `0x404a2f` | open | `0x4237c8(string, a, b)`; defined, unused by this game |
| `0x64` | `0x404aca` | open | `0x4074b2(string, a..e)`; defined, unused by this game |
| `0x65` | `0x404c05` | open | `0x407a25(u32)`; defined, unused by this game |
| `0x66` | `0x404c32` | handled | `0x407a3f(name)` sets the flag byte from the `work+0x3ecc0` visibility list |
| `0x70` | `0x404c9d` | handled | `0x4187c8`: create a ground row (name + three `_AoiMathLimit`-clamped attributes) in `ground+0x33a0`; the adapter refuses by name before the title session exists |
| `0x71` | `0x404d8a` | handled | `0x4188d2`: count the ground rows carrying a name |
| `0x72` | `0x404de8` | handled | `0x41d630` allocates the `MonsterSucceed` task (`0x3e46c`-byte work area, entry `0x41d71e`); the adapter publishes the five-row table as one shared text node |
| `0x73` | `0x404df9` | handled | `0x41ebb2(string)`: copy the named ground row into the five-slot table at `work+0x2a14`; a name the 500-row table does not hold fails by name |
| `0x74` | `0x404e3b` | handled | `0x41ecdf(string)` stores 1/0 for membership in the five-slot table |
| `0x75` | `0x404ead` | handled | `0x41ed84(string)` drops the named row; a null name clears all five |
| `0x76` | `0x404eef` | handled | `0x41eaf4(string)` deletes the first ground row named here; the native's two protected `Dragon.exe` literals are retail text and are not reproduced |
| `0x77` | `0x404f1e` | handled | `0x41894f`: read the three attributes by name (-1 when no row carries it) |
| `0x78` | `0x404fe7` | handled | `0x418a06`: destination 1 accumulates every non-empty row's `+0x18`, destination 2 its `+0x14`, and the optional third destination takes the largest `+0x14`; neither field has a writer in this profile, so the modelled sums are 0 |
| `0x80` | `0x405090` | handled | `0x423809` clears the `work+0x46e2c` table; the adapter clears the five-slot active table and the card visibility marks, then removes the text node it published |
| `0x81` | `0x40509a` | handled | `0x405d08` append, then `0x423a1c` copies the 100-byte status message to `ground+0x3f588` |
| `0xe0` | `0x40513b` | handled | `_AgsTaskFreeChildAll@4(0)` → drop the nested script frames |
| `0xe1` | `0x40514f` | handled | `_CTaskMoviePlay@16(name,0x1002,0,0)`: `native::MovieTask` opens `<stem>.ogv` (staged by `pc2android` `transcode_aoi_iv50_movies`) or the operand's own spelling via `HostServices::media_reader`, publishes the cutscene full screen until `Ended`/`Stopped` or skip input, and fails by name on missing files or decoder `Failed` |
| `0xe2` | `0x405198` | handled | `0x413440(value,name)` allocates `GameLanking`; the window is not decoded, so the pair is carried in `ui::Ground` |
| `0xe3` | `0x4051f5` | handled | `0x423a43(value)` allocates `MarrySelect`; the value is carried in `ui::Ground` |

Status tally over the 52 listed defined opcodes: 49 handled, 3 open
(`0x63`/`0x64`/`0x65`, defined but unused by this game; captured in
`Machine::unmapped()` only if a script reaches them). The remaining defined
opcodes are unused as well, so they decode only if they pass the same layout
table and otherwise fail by name.

### `0x0a` resolved (static)

`0x403370` branches on the *first operand's resolved kind*, which is what
`0x40562d` returns (not the raw tag byte):

* resolved flag (`0x40` or `0x80`/`0x82`) — `0x4033a0` reads the first flag,
  `0x4033c5` reads the second, and `0x403405` compares the two bytes; the
  branch is taken when they are equal. The following u32 is the target
  (`0x405601`).
* resolved number (`0x10`, and every counter form) — `0x4055d5` reads one
  operator byte, `0x403474` bounds it to `0..=5` and the jump table at
  `0x405559` maps it to `== != > < >= <=`; the second value is read next and
  the u32 target follows.

The three shapes in the retail copy agree with this, measured over all 352
scripts (1,365 `0x0a` instructions):

```
0x0a first tag 0x20: 1123   e.g. 0a 20 fc 00 04 10 08 00 00 00 42 01   (counter 0xfc <= 8)
0x0a first tag 0x80:  241   e.g. 0a 80 ec 00 40 00 5a 03 00 00 0a 20   (flag FG0xec == false)
0x0a first tag 0x82:    1   e.g. 0a 82 00 40 20 00 40 40 ff ca 02 00
```

The `0x40` first-operand shape (`census::ends` lays it out as a bare u32) does
not occur in this copy, and the handler disagrees with that layout, so the
machine refuses it by name instead of picking one reading.

### `0x38`/`0x39` calling convention (static + behaviour)

`0x402334(work, name, a, b)` is the shared script opener: when `name` carries
`0xffff0000` it is a numeric id resolved through `0x402472` (`gw+0x3204 +
id*0x18`, `_AoiMathLimit(0x1d,0,id)` accepts 0..29); otherwise
`0x4024b7(work, name, a, out)` walks the BOX8 index at position `a` and returns
the script body. `0x4040dc` passes `(src, op2_name, op1_number, 0)`, so
`0x38 <entry index> <"container.box">` opens a script task.

**Correction (03.12, 2026-12-07):** the absent container operand is not an
unresolvable pointer. `0x4040dc` passes the interpreter state block pointer as
the name when the second operand is `0x01`; that block's first `0x18` bytes
hold the container file name (`0x4028ec` `_AoiFilePathFileName` -> `0x4028fd`
`strncpy` -> `0x4399f0`), copied into the child task's work block by
`0x402334`. So `0x38 <idx> absent` opens **the current script's container**
entry `<idx>`. Evidence chain `0x4040dc` -> `0x402334` -> `0x4024b7` ->
`0x4399f0`; `pro00.txt`'s conditional opens (`pro.box` entries 3/2/1) and
`open00.txt`'s `0x38 1 absent` (`open.box/open01.txt`) really open. The
earlier "the name never resolves" reading is superseded.

A zeroed or `*`-prefixed container name does not open (`0x40239a`–`0x4023b1`),
which is a native no-op, not a fabricated task.

`0x39` (`0x4041e8`) calls `0x401f90(src, ctx)` for the name and reopens it; one
occurrence in the whole copy, recorded.

### The startup chain runs no script

`0x409d32` is the frame the startup installer `0x9bc5` chains
(`_AgsTaskChangeNext(0x409d32)`): it calls `0x25049` and
`_AgsTaskChangeNext(0x409d47)`; `0x409d47` calls `0x409d51`, which allocates
the `Title` task. No `0x402334` (script open) appears on
`0x9d32` → `0x9d47` → `0x9d51`, so `pro.box/pro00.txt` is **not** a startup
script: it is opened by `GameStart` frame 2 (`0x422d72`) after the title menu
dispatches `GameStart`. The adapter's boot configuration names that script
(`native::BOOT_CONTAINER`/`BOOT_ENTRY`) and parks it
(`vm::Machine::park_game_start`): the first `step` hands the session to the
title, and the dispatch runs the script through `begin_new_game`. A
configuration naming any other container/entry is a replay stand-in whose
halt chains the title.

### `0x70` writes the session ground table

`0x404c9d` evaluates `<name> <a1> <a2> <a3>` and calls `0x4187c8`:
`_AgsTaskGroundWorkGet` (IAT `0x4420ec`) → scan the 500 × `0x1e8` rows at
`ground+0x33a0` for the first free occupied byte → `0x167ab` copies the name
into the row (name table `ground+0x47860`; an unknown name zeroes the row and
returns 0, a silent native no-op) → `_AoiMathLimit` clamps the three
attributes into `+0x1d9`/`+0x1da`/`+0x1db` → the visual's `+0x200` display
byte is set. The handler reads no title-panel state; `0x71` (`0x4188d2`)
counts rows by name and `0x77` (`0x41894f`) reads the three attributes (-1
when absent) on the same block. The adapter's `menu_ready` refusal is a
direct-replay guard (a replay that bypasses the native startup has no title
session), not a native precondition of the opcode.

### `GameStart` is a three-frame task chain (static, 03.12)

`0x422ce0(arg)` calls `_AgsTaskAllocChild@20(init=0x422d0e, teardown=0,
size=4, "GameStart", &out)` and stores `arg` in the task block. Frames:

| Frame | RVA | Static behaviour | Adapter |
| --- | --- | --- | --- |
| 1 | `0x422d0e` | `arg != 0` (new game, `-1`): `0x422db0` clears the `0x11114` dwords from `ground+0x33a0` (the 500×`0x1e8` record table and the state behind it), stores `ground+0x4704c=0x0a`, `+0x47298=2`, `+0x475fc=1`, then `_AgsTaskChangeNext(0x422d72)`. `arg == 0` (load): only `+0x475fc=1`, `+0x47602=1`, next `0x422d62` (no script open) | `vm::Machine::begin_new_game` resets the session ground block and stores the three scalars |
| 2 | `0x422d72` | `_AgsTaskGroundWorkGet`, then `0x402334(work, "pro.box", 0, 0)` opens `pro.box/pro00.txt` as a child task (`0x4024b7`, `_AgsTaskAllocChild("Event", 0x204)`), next `0x422d62` | `begin_new_game` replaces the script task with `pro00.txt` |
| 3 | `0x422d62` | `call 0x41f175` allocates `Office`, then `_AgsTaskFree` frees `GameStart` (`0x422d6a`) | `vm::Machine::begin_office` |

`pro00` running off its code section does **not** end the session: the
`Office` task owns it and the ground block stays live. The earlier adapter
model ("GameStart = read `pro00` and run it to `finished`") is superseded.

### `Office` is the in-game main screen (static, 03.12)

`0x41f175` calls `_AgsTaskAllocChild(init=0x41f1ac, teardown=0x41f19b,
size=0x240, "Office", &out)`.

- Init `0x41f1ac`: `_AgsTerritoryCreat(0x280,0x1e0)` (640×480) +
  `_AgsTerritoryActiveSet` + `_AgsTerritoryPaint(..., "ofc_a00.iph")` +
  `_AgsTerritoryChangeEffect(0xb,0xffff)`;
  `_MTaskAgsexButtonInit("se003.wav","se004a.wav",0x80000002)` stored at
  `work+0x1ec`; `ofc_b00..b09` (`0x448438` is `ofc_b%02d.iph`, i ∈ 0..9):
  `_AgsSpriteCreatFile` → `work+4+i*4`, `_AgsSpritePossoffsetSet(sprite,0,0x1e0)`,
  `_MTaskAgsexButtonEntrySp`, `0x4211c0(sprite,i+0x28)`; conditional
  `ofc_c00..c08`/`ofc_a01..a03` state sprites; next `0x41f74d`.
- Second frame `0x41f74d`: `0x42322b` clamps the economy fields
  (`ground+0x46e64`/`+0x46e60` to `0..0xbebc200`, `+0x46e6c` to `0..0x3e8`);
  when `ground+0x47602 == 0` it clears `ground+0x46f1c..` and two `0x50`-dword
  tables; both branches then call `0x402334(ground+0x478b8 处句柄,
  0xffff0000, 0, 0)`. `pro00.txt`'s `0x4a 0 "ev0000.box"` fills slot 0, so this
  frame opens `ev0000.box` entry 0 = `ev0000.txt`. Next `0x41f8ba` (HUD
  `0x422e0a` `%+010d`/`%+10d`, `_CTaskWait(0)`) and the button poll chain
  (`0x41fbf9`→`0x41fc92`, `work+0x2c` → `0x424013(1)` `SystemWnd`).
- `ofc_*` lives in `chip.vfs` (27 names, unique; `ofc_a00.iph` 244,716 B,
  decodes to 640×480 16-bit). This retail copy carries `ofc_b00..b08` but no
  `ofc_b09`, so a missing `ofc_b*` is named and skipped; a missing
  `ofc_a00.iph` fails by name.

Adapter status: the init frame, the numeric-slot second frame and the
`0x41f8ba` tail are implemented; `0x41fbf9`/`0x41fc80` poll the bar every
frame from 03.15 (`vm::Machine::office_step`). The economy clamps, the HUD
numbers and the expand/collapse slide stay open (named in the log).

### `0x07` wait unit (tick, 03.11)

`0x10004420` constructs `_CTaskWait` and `0x10004483` is its per-frame
predicate: while `counter < v || v < 0`, a
`(Trg&m1)||(Cnt&m2)||(TrgEx&m3)` hit wakes the task, otherwise `counter++`;
`v >= 0` with the budget spent completes. `0x403338` passes
`(v, 0x1403, 0x2000, 2)`. The unit is one engine tick, not milliseconds: the
predicate increments a counter and no call site establishes a time factor.
The adapter keeps `v`, the three masks and the counter in `vm::Machine`, yields
`VmYield::WaitForInput` once per tick and re-evaluates the predicate at the top
of every `step`; the state is part of the `AOIVMS5` snapshot. All 244 retail
`0x07` instructions use an immediate, so no variable wait exists in this copy.
The earlier "milliseconds assumed" reading is superseded by this section.

### Message window and first line (static + behaviour, 03.13)

Design gate: leaf 03.13 (frozen 2026-12-07). Classes as above: **static** from
`Dragon.exe`/`AGS.dll`, **behaviour** from a run of this crate over the retail
copy (read-only), **未知** where not established.

- Encoding: all 31,273 non-ASCII string-heap strings of the 352 scripts decode
  with `encoding_rs::GBK` and zero replacement errors; Shift-JIS fails on
  22,834 of them. `archive::Script::text` decodes GBK and the raw bytes stay in
  `Script::strings` (`aoi_real_message_heaps_decode_as_gbk`, gated on
  `AOI_CENSUS_GAME`).
- `0x30 <str>` (`0x403d7c` -> `0x405d08`): append `<u>` + line + `\n` to the
  lazy message buffer (`0x44648c`/`0x446490`; the closing `>` seen in the
  03.13 note is the neighbouring failure string, not a tag). `0x32 <speaker>
  <voice>` (`0x403cf5`): the speaker joins buffer A and the voice reference
  lands in the interpreter field. The retail spelling is `!`-prefixed
  (`!EA0773` in `ev0002.txt`) and `voiceD.vfs` carries `EA0773.aog`;
  `archive::Mount::voice_path` applies that data-measured naming rule
  (loader code not decoded).
- `0x33 <u32 restore address> <str> <v2> <v3>` (`0x403ee7`): the label joins
  its own option buffer (`[ebp-0x10]`, `<u>` + label + `\n` at
  `0x403f26`–`0x403f56`), separate from the `0x30` line buffer
  (`[ebp-0x14]`); the restore address and the two tagged values go onto
  `interp+0xf0`/`+0x11c`/`+0x144` (three parallel arrays, bound 10:
  `0x403ff1` reads `interp+0x118 >= 0x0a`). Absent `v2`/`v3` take 0/1. The
  census layout `0x33 => [W,V,V]` was one tagged value short; both
  `census::layout` and `Machine::layout` now use `[W,V,V,V]`. Retail 306/306
  are `(str, absent, absent)`, so the byte count is unchanged and all 352 code
  sections still segment exactly.
- `0x31` (`0x403dea`): the restore address is `code_base + cursor - 1`
  (`0x403df3`); the interpreter cursor is already past the opcode, so this is
  the `0x31` offset. `0x407af0` allocates the `MessageWnd` task (init
  `0x407d14`, teardown `0x407ca4`, size `0xe4`) and the script task waits.
  Retail `pro00` has the `0x31` at `0x18d`, option targets `0x18e`/`0x1a0` and
  its fall-through at `0x18e`, so the confirmation continues at the follower.
- Address ownership (static, 2026-12-07): both the `0x31` restore and every
  `0x33` target are offsets in the code section of the script task that
  allocated the window (`_AgsTaskAllocChild`'s parent link). The confirmation
  writes the chosen `interp+0xf0[i]` into *that* interpreter's cursor
  (`0x403006`) — not into whichever script happens to be current. The
  `Office` second frame opens the numeric slot script (`0x41f74d` ->
  `ev0000.box`) while `pro00`'s window waits, so the two frames differ in
  the in-game session: applying `0x18e`/`0x1a0` to `ev0000` decodes
  `ev0000[0x191] = 0x40` with value tag `0x00` at `0x192` and the undefined
  opcode `0x00` at `ev0000[0x1a0]` (retail bytes, read-only). The adapter
  keeps the producing frame index in `native::MessageTask` (`owner`) and the
  `AOIVMS8` snapshot serializes it.
- `MessageWnd` (`0x407dd0`): two close readings coexist in the poll — the
  early `_AgsKeyTrg & 0x1403` / `_AgsKeyCnt & 0x1002` pair at `0x407ea5` and
  the `0x408484`–`0x4084aa` pair `_AgsKeyTrg & 0x401` /
  `_AgsKeyCnt & 0x2000` / `_AgsKeyCnt & 0x2`; the adapter accepts the union
  (03.20). The held Ctrl / right-button readings are the whole "skip"
  mechanism — no separate skip state exists. `ground+0x47601` is the "text
  displayed" byte; `ground+7` values 1..4 dispatch through `0x408816`
  (decoded in 03.20 as the four text-speed modes, frame mod 1/2/5/8; the
  reveal cursor is `work+0xe0`, the frame counter `work+0xdc`).
  `native::MessageTask` publishes each
  buffered row through the shared text service (`Visual::Text` under
  `SIMPLE_TEXT_LAYOUT`, face `SimHei` from the CJK face table at
  `AGS.dll:0x10027bf8/0x10027c08`); it does not port the GDI
  `CreateFontA`/`ExtTextOutA` path. The game ships no font asset, so the host
  catalogue supplies the CJK face: `native::resolve_message_face` asks the
  client's font library for `SimHei` and draws an unbound alias with the host
  `default` face after a logged substitution (no metric is invented; the
  shared layout still supplies every advance).
- `0x81 <str>` (`0x40509a`): `0x405d08` append, then `0x423a1c`
  `_AoiStrncpy(ground+0x3f588, ptr, 0x64)`; `OfficeTarget` (`0x420259`/
  `0x420290`) turns it into a `_AgsSpriteCreatText` sprite. The adapter keeps
  the 100-byte string in `ui::Ground` and publishes a shared-text node under
  one scene id.
- Frozen first line (static + behaviour): on a new save (`flag 0x0006` clear)
  `pro00`'s `0x18d` window shows the OP question with options `0x18e`/`0x1a0`;
  with `flag 0x0006` set `ev0002.txt` opens and its first line is the speaker
  "库" line backed by `!EA0773`. `aoi_real_game_start_reaches_the_op_prompt`
  (gated) runs the retail `GameStart` chain into that window: restore `0x18d`,
  options `[0x18e, 0x1a0]`, three rows.
- Model geometry (native 未知): the `MessageWnd` rectangle and its five sprites
  (`work+0x24..0x34`) are not decoded; rows are laid out as a bottom strip
  (x 16, width 608, first row y 336, 24 px per row) and the OfficeTarget strip
  at y 456. This is the adapter's model, like the panel hit extents.
- Still open: the native `mes_b02` row and `mes_b00` sheet rectangles (the
  `_MTaskAgsexButtonRun` hit body stays behind the vtable, 03.11 §7; the
  adapter's rows are a model), the writer of the `ground+7` speed selector
  (the only store found is `0x423e15` in the `dragon.dat` writer, value 2),
  the typewriter reveal itself (`ground+0x47601` is set at open and no
  reveal timer runs), `0x405d08`'s `&`/`s` markup handling, and the voice
  stop at teardown. The `0x408816` jump table is decoded (03.20): values 1..4
  are the four text-speed modes `0x408129`/`0x4081f2`/`0x4082bb`/`0x40837f`,
  which advance the reveal only on frames ≡ 0 mod 1/2/5/8 (`work+0xdc`
  counter, `work+0xe0` reveal cursor).

## Syscall inventory

`AGS.dll` exports 198 names. 63 of them are reached from the instruction
handlers in `Dragon.exe` or from the helpers those handlers call (call sites
listed below); the other 135 are not reachable from the interpreter. Statuses are
`Handled`, `Open` and `OriginalNoop` with the meanings above: captured calls
publish as `Open` with the capture noted in the CrySirror side column, and
`OriginalNoop` marks a call whose effect in the retail build is nothing
observable (debug-only output).

| syscall | native export | call site | purpose | status | CrySirror side | reached by |
| --- | --- | --- | --- | --- | --- | --- |
| `AgsDebugWindowPrintf` | `AgsDebugWindowPrintf` | `0x4040dc` | Debug-window message | OriginalNoop | debug-only output in the retail build | 0x03 0x0a 0x38 |
| `_AgsDebugIs` | `_AgsDebugIs@0` | `0x40562d` | Debug build query | OriginalNoop | the retail build is not a debug build | value dispatcher |
| `_AgsDebugWindowCreate` | `_AgsDebugWindowCreate@16` | `0x401f90` | Open the debug window | OriginalNoop | debug-only window |  |
| `_AgsDebugWindowWorkGet` | `_AgsDebugWindowWorkGet@4` | `0x402c9f` | Read the debug window work block | OriginalNoop | debug-only state | 0x50 0x51 |
| `_AgsDebugWindowWorkSet` | `_AgsDebugWindowWorkSet@8` | `0x4028a0` | Store the debug window work block | OriginalNoop | debug-only state |  |
| `_AgsFileSystemCreateFile` | `_AgsFileSystemCreateFile@8` | `0x4024b7` | Open a game file | Handled | `archive::Mount` over the shared `aoi/vfs` reader | 0x38 |
| `_AgsFileSystemFullPathGet` | `_AgsFileSystemFullPathGet@12` | `0x407af0` | Resolve a game-relative path | Open | path is recorded with the 0x31 asset task | 0x31 |
| `_AgsFreamCountGet` | `_AgsFreamCountGet@0` | `0x4051f5` | Frame counter | Open | no host clock tie-in for 0xe3 yet | 0xe3 |
| `_AgsHinstGet` | `_AgsHinstGet@0` | `0x405fec` | Instance handle | Open | window handle has no VM meaning | 0x52 0x53 |
| `_AgsHwndGet` | `_AgsHwndGet@0` | `0x405fec` | Window handle | Open | window handle has no VM meaning | 0x52 0x53 |
| `_AgsKeyCnt` | `_AgsKeyCnt@0` | `0x407af0` | Key hold count | Handled | `vm::Machine` input block `+0x2c`; the `0x407dd0` MessageWnd confirm and the `+0x14` gate lock read the same word | 0x31 |
| `_AgsKeyTrg` | `_AgsKeyTrg@0` | `0x41ed84` | Key trigger state | Handled | `vm::Machine` input block `+0x28`; the `0x407dd0` MessageWnd confirm and the `+0x14` gate lock read the same word | 0x31 0x75 |
| `_AgsKeyWheel` | `_AgsKeyWheel@0` | `0x407af0` | Wheel delta | Open | `InputFrame` carries no wheel channel; recorded | 0x31 |
| `_AgsSoundBgmPlay` | `_AgsSoundBgmPlay@4` | `0x40428f` | Play a BGM track by number | Handled | `Command::PlayAudio` channel 0, looping; the track resolves to `bgm%02d.ogg` and the gain is the session BGM level | 0x40 |
| `_AgsSoundBgmSet` | `_AgsSoundBgmSet@4` | `0x423a1c` | Set the BGM track | Open | track number has no derivable asset path | 0x81 |
| `_AgsSoundBgmStop` | `_AgsSoundBgmStop@0` | `0x4042be` | Stop BGM | Handled | `Command::StopAudio` channel 0 | 0x41 |
| `_AgsSoundBgmVolumeGet` | `_AgsSoundBgmVolumeGet@4` | `0x423a1c` | Read BGM volume | Open | volume state not modelled | 0x81 |
| `_AgsSoundBgmVolumeSet` | `_AgsSoundBgmVolumeSet@8` | `0x423a1c` | Set BGM volume | Open | `Command::SetAudioGain` exists but the operand meaning is open | 0x81 |
| `_AgsSoundWavePlayFile` | `_AgsSoundWavePlayFile@8` | `0x4042c9` | Play a wave file | Handled | `Command::PlayAudio` channel 1; a `se%03d.wav` one archive carries publishes `__aoi/<stem>/<entry>`, an unbacked name stays bare; the `0x31` MessageWnd plays the `0x32` voice (`!stem` -> `<stem>.aog`) on the same channel | 0x31 0x42 |
| `_AgsSoundWavePlayPermitOff` | `_AgsSoundWavePlayPermitOff@4` | `0x423a1c` | Close the wave play gate | Open | gate state not modelled | 0x81 |
| `_AgsSoundWavePlayPermitOn` | `_AgsSoundWavePlayPermitOn@4` | `0x423a1c` | Open the wave play gate | Open | gate state not modelled | 0x81 |
| `_AgsSoundWaveStop` | `_AgsSoundWaveStop@4` | `0x407af0` | Stop a wave channel | Open | channel ids of the native mixer are not mapped | 0x31 |
| `_AgsSoundWaveVolumeSet` | `_AgsSoundWaveVolumeSet@8` | `0x423a1c` | Set wave volume | Open | volume state not modelled | 0x81 |
| `_AgsSpriteCreatFile` | `_AgsSpriteCreatFile@16` | `0x405fec` | Create a sprite from a file | Handled | shared `aoi/iph` decode through `media::load_image` | 0x30 0x31 0x32 0x33 0x52 0x53 0x62 0x66 0x70 0x72 0x73 0x74 0x75 0x76 0x77 0x80 0x81 0xe2 |
| `_AgsSpriteCreatText` | `_AgsSpriteCreatText@24` | `0x405fec` | Create a sprite from text | Open | the `0x31` message window publishes shared `Visual::Text` nodes; the native GDI sprite call itself and its dialogue-window caller stay open | 0x52 0x53 |
| `_AgsSpriteDelete` | `_AgsSpriteDelete@4` | `0x405fec` | Delete a sprite | Open | no retained scene node to remove yet | 0x52 0x53 |
| `_AgsSpriteDeleteLump` | `_AgsSpriteDeleteLump@8` | `0x405fec` | Delete a sprite range | Open | no retained scene node to remove yet | 0x52 0x53 |
| `_AgsSpriteFullScreen` | `_AgsSpriteFullScreen@4` | `0x423a1c` | Full-screen sprite flag | Open | flag state not modelled | 0x81 |
| `_AgsSpriteGetInfo` | `_AgsSpriteGetInfo@8` | `0x405fec` | Read sprite bounds | Handled | the shared decoder's `ImageSurface` extent | 0x52 0x53 0x62 0x74 0x75 0x76 0x77 0xe2 |
| `_AgsSpritePause` | `_AgsSpritePause@0` | `0x404608` | Pause sprite updates | Open | no sprite scheduler in this profile | 0x55 |
| `_AgsSpritePossSet` | `_AgsSpritePossSet@12` | `0x405fec` | Set sprite position | Open | the three 0x52 operands are not interpreted; the node carries the decoded extent | 0x52 0x53 |
| `_AgsSpriteRectangulChange` | `_AgsSpriteRectangulChange@16` | `0x407af0` | Change a sprite rectangle | Open | rectangle operands open | 0x31 |
| `_AgsSpriteRectangulSet` | `_AgsSpriteRectangulSet@8` | `0x408859` | Set a sprite rectangle | Open | rectangle operands open | 0x31 |
| `_AgsSpriteViewOff` | `_AgsSpriteViewOff@4` | `0x408859` | Hide a sprite | Open | no retained scene node to hide yet | 0x31 |
| `_AgsSpriteViewOn` | `_AgsSpriteViewOn@4` | `0x422def` | Show a sprite | Open | no retained scene node to show yet | 0x07 0x31 |
| `_AgsTaskAllocChild` | `_AgsTaskAllocChild@20` | `0x402334` | Allocate a child task | Handled | `vm::Machine` script frame stack | 0x38 0x39 |
| `_AgsTaskCchildMsg` | `_AgsTaskCchildMsg@0` | `0x402c9f` | Child task message | Open | task messages not modelled | 0x50 0x51 |
| `_AgsTaskChangeNext` | `_AgsTaskChangeNext@4` | `0x402c9f` | Chain the next task | Open | task chaining not modelled | 0x50 0x51 |
| `_AgsTaskChangeRetrace` | `_AgsTaskChangeRetrace@4` | `0x402c9f` | Retrace the task chain | Open | task chaining not modelled | 0x50 0x51 |
| `_AgsTaskDiscipleFree` | `_AgsTaskDiscipleFree@4` | `0x41ed84` | Free subordinate tasks | Open | task tree not modelled | 0x75 |
| `_AgsTaskFree` | `_AgsTaskFree@0` | `0x405fec` | Free the current task | Open | task tree not modelled | 0x52 0x53 |
| `_AgsTaskFreeChildAll` | `_AgsTaskFreeChildAll@4` | `0x40513b` | Free every child task | Handled | `vm::Machine` drops its nested script frames | 0xe0 |
| `_AgsTaskGroundWorkGet` | `_AgsTaskGroundWorkGet@0` | `0x406c34` | Read the ground work block | Handled | `archive::Mount` and `vm::Machine` state replace the work block | 0x02 0x03 0x0a 0x0b 0x38 0x39 |
| `_AgsTaskPearentMsg` | `_AgsTaskPearentMsg@4` | `0x420630` | Parent task message | Open | task messages not modelled |  |
| `_AgsTerritoryActiveGet` | `_AgsTerritoryActiveGet@0` | `0x405fec` | Read the territory flag | Open | territory state not modelled | 0x50 0x51 0x52 0x53 |
| `_AgsTerritoryActiveSet` | `_AgsTerritoryActiveSet@4` | `0x402c9f` | Set the territory flag | Open | territory state not modelled | 0x50 0x51 |
| `_AgsTerritoryChangeBasic` | `_AgsTerritoryChangeBasic@16` | `0x402c9f` | Change a basic territory | Open | operand meaning open (0x50/0x51) | 0x50 0x51 |
| `_AgsTerritoryChangeEffect` | `_AgsTerritoryChangeEffect@8` | `0x402c9f` | Change with a transition effect | Open | transition catalogue not modelled | 0x50 0x51 0x52 0x53 |
| `_AgsTerritoryCreat` | `_AgsTerritoryCreat@8` | `0x413440` | Create a territory | Open | operand meaning open (0x50/0x51) | 0x50 0x51 0xe2 |
| `_AgsTerritoryCreatBasic` | `_AgsTerritoryCreatBasic@0` | `0x402c9f` | Create the basic territory | Open | operand meaning open | 0x50 0x51 |
| `_AgsTerritoryDelete` | `_AgsTerritoryDelete@4` | `0x402c9f` | Delete a territory | Open | territory state not modelled | 0x50 0x51 |
| `_AgsTerritoryPaint` | `_AgsTerritoryPaint@16` | `0x405fec` | Paint into a territory | Open | territory state not modelled | 0x50 0x51 |
| `_CTaskMoviePlay` | `_CTaskMoviePlay@16` | `0x40514f` | Play a movie | Handled | `native::MovieTask`: `0xe1` opens `<stem>.ogv` companion or operand spelling via `HostServices::media_reader`, presents full screen until `Ended`/`Stopped` or skip words, and fails by name on missing or decoder `Failed` | 0xe1 |
| `_CTaskWait` | `_CTaskWait@16` | `0x422def` | Wait on the task clock | Handled | `vm::Machine` tick predicate: `WaitForInput` until the frame budget or a key mask | 0x07 |
| `_DTaskSpriteDirectionA` | `_DTaskSpriteDirectionA@20` | `0x41ed84` | Directional sprite step A | Open | animation state not modelled | 0x75 |
| `_DTaskSpriteDirectionB` | `_DTaskSpriteDirectionB@20` | `0x41ed84` | Directional sprite step B | Open | animation state not modelled | 0x75 |
| `_MTaskAgsexButtonEntrySp` | `_MTaskAgsexButtonEntrySp@8` | `0x407af0` | Button entry spacing | Handled | title menu panel (`ui::UiPanel`) in `vm::Machine` | 0x31 |
| `_MTaskAgsexButtonGet` | `_MTaskAgsexButtonGet@12` | `0x407af0` | Read a button | Open | UI menu state not modelled | 0x31 |
| `_MTaskAgsexButtonInit` | `_MTaskAgsexButtonInit@12` | `0x407af0` | Create a button | Handled | title menu panel (`ui::UiPanel`) in `vm::Machine` | 0x31 0x60 0x70 |
| `_MTaskAgsexButtonRun` | `_MTaskAgsexButtonRun@8` | `0x41ed84` | Run a button | Handled | title menu panel (`ui::UiPanel`) hit test in `vm::Machine` | 0x75 |
| `_MTaskAgsexButtonRunHit` | `_MTaskAgsexButtonRunHit@8` | `0x41ed84` | Run a button hit test | Open | cursor movement and the native hit rectangle stay open | 0x75 |
| `_MTaskAgsexButtonWaitOff` | `_MTaskAgsexButtonWaitOff@8` | `0x407af0` | Close the button wait | Open | `entry+0x30` wait flag stays open | 0x31 |
| `_MTaskAgsexButtonWaitOn` | `_MTaskAgsexButtonWaitOn@8` | `0x407af0` | Open the button wait | Open | `entry+0x30` wait flag stays open | 0x31 |

Status tally: 16 handled, 42 open (all captured), 5 original-noop = 63.

## Title menu and input consumption

Design gate: `03-aoi-adapter` leaf 03.11 (frozen 2026-12-06). Classes as above:
**static** from `Dragon.exe`/`AGS.dll`, **behaviour** from a run of this crate,
**未知** = not established.

### The title is a four-segment task chain (static)

`0x409d51` calls `_AgsTaskAllocChild@20(init=0x409d92, teardown=0x409d74,
0x60, "Title", &out)` and `_AgsTaskChangeNext@4` rewrites the per-frame entry:

| Segment | RVA | Static behaviour | Adapter |
| --- | --- | --- | --- |
| Scroll | `0x409d92` → `0x409e59` | `_AgsSoundBgmPlay(2)`; `_AgsTerritoryCreat(640,1440)` + `_AgsTerritoryActiveSet` + `_AgsTerritoryPaint("tit_a00.iph")`; `_AgsTerritoryChangeEffect(0xb,0xffff)`; `_MTaskAgsexButtonInit("se003.wav","se004a.wav",0x80000002)`; per frame `_AgsTerritoryPointAdjust(0,n*10)` until `_AgsTerritoryPointGetY >= 0x1e0` | one `PutVisual` id repainted with `y = -n*10`, 48 frames to 480 px; BGM track 2 plays `bgm02.ogg` on channel 0; the transition runs and the two panel sounds are recorded without a dispatch |
| Background | `0x409eaf` | `tit_b00/b10/b20.iph` selected by `ground+0x58` (0/1/2), fade `0xa` | one `PutVisual` of `tit_b{scenery}0.iph` at (0,0) |
| Assembly | `0x409f11` | `tit_b01/b11/b21.iph`; `tit_a01..a04` (only `ground+0x19e==0` creates `tit_a02`; only `ground+0x1a1!=0` creates `tit_a05`); seven `<k0s4>*` items only when `_AgsDebugIs()`; 12 × `_MTaskAgsexButtonEntrySp(panel, sprite)` + `0x4211c0(entry,i)` | backdrop node + one node per created button; `ui::UiPanel` materialises the twelve slots (`DataDefault` fills the rest) and binds the sprites in `+0x04`..`+0x14` order |
| Poll | `0x40a1a9` | `_MTaskAgsexButtonRun(panel,&out)` → `out[0]` hit entry dispatches `+0x04` `GameStart` `0x422ce0`, `+0x08` `GameSave` `0x421b10(0)`, `+0x0c` `SystemWnd` `0x424013`, `+0x10` `_AgsexSystemEnd`, `+0x14` `OmkMain` `0x432cab` | pointer hit over the decoded extents plus a `0x1403` trigger dispatches; `GameStart` opens `pro.box/pro00.txt` in the same step, the `+0x08` hit opens the `GameSave(0)` load window (the same `SaveTask` the Office `ofc_c03` key opens; it owns the following frames and a load confirm hands over through `0x4228af`), `_AgsexSystemEnd` ends the session, the other two fail by name |

The twelve `EntrySp` call sites are `tit_a01`..`a04` (4, `a02` conditional),
`tit_a05` (1, conditional) and the seven debug items; a retail boot's zeroed
ground therefore binds four entries and leaves eight `DataDefault` slots. The
order in which the four-byte ground fields (`+0x19e`, `+0x1a1`, `+0x1ce`,
`+0x1cf`) are written upstream is 未知; they are carried as read, never
rewritten, and a session that imports no save starts them zeroed.

**Scene layer ownership (static).** The `tit_*` layers belong to the territory
the `Title` task creates (`0x409d92`: 640×1440); `_AgsTaskFree` on that task
runs its teardown `0x409d74`, which deletes the territory, so the hand-over to
`GameStart`/`Office` **removes** the title's own layers instead of hiding them.
Which entries that single delete covers is 未知; the adapter removes every scene
id the task published (`native::TitleTask::close`).

### Input block (static)

- The only input source is the AGS.dll input block `[0x1002ad4c]+0x13c`.
  `_AgsKeyTrg` reads `+0x28`, `_AgsKeyCnt` `+0x2c`, `_AgsKeyTrgEx` `+0x34`,
  `_AgsKeyMouseX/Y` `+0x18`/`+0x1c`, `_AgsKeyWheel` another slot.
- **Every read checks `+0x14` first and returns 0 (keys) or -1 (pointer) while
  it is non-zero** — the whole block is swallowed. The native writer of `+0x14`
  is not located (未知); `vm::InputState::set_lock` is the adapter's explicit
  lever for the read side.
- `vm::Machine` pumps `InputFrame` once per `step` (`buttons_pressed` → Trg,
  `buttons_down` → Cnt, pointer → MouseX/Y). `InputFrame` has no
  `_AgsKeyTrgEx` channel, so the third wait mask (`2`) never fires from a host
  frame; the key → bit table of `_AgsKeyRun` is frozen in
  [§Input bit table](#input-bit-table-_agskeyrun-static) and
  `vm.rs::ags_button_bits` performs the host translation.
- `0x07` is `_CTaskWait@16(v,0x1403,0x2000,2)`; see
  [the tick section](#0x07-wait-unit-tick-0311). The adapter re-evaluates the
  predicate at the top of every `step` and yields `VmYield::WaitForInput` on a
  frame that does not wake it — halted sessions consume input the same way.

### Panel and record table (adapted, not native geometry)

- `ui::Ground` keeps the record table (`ground+0x33a0`, 500 × `0x1e8`) with the
  fields `0x70`/`0x71`/`0x77` touch: name (`+0x1c8`, exact compare) and the
  three `_AoiMathLimit`-clamped attributes (`+0x1d9`..`+0x1db`). `0x70` creates
  a row, `0x71` counts by name, `0x77` reads the attributes (-1 when absent).
- The record table is the session's **ground work block** (`_AgsTaskGroundWorkGet`),
  not the `Title` task's panel: `0x70`/`0x71`/`0x77` never read panel state
  (see [the `0x70` section](#0x70-writes-the-session-ground-table-static-2026-12-07)).
  The adapter's refusal when no title session has run is its direct-replay
  guard — a replay that bypasses the native startup has no session ground —
  not a native precondition of the opcode.
- `_MTaskAgsexButtonRun`'s hit rectangle was not located (design gate §7), so
  the adapter tests the decoded `ImageSurface` extent stacked in entry order.
  This is a model, not the native geometry.
- Which entry event plays which of the two `Init` sounds is 未知; no sound is
  submitted by the menu.

### Still open (named)

`0x73`–`0x76` semantics, `0x78`, the `+0x14` writer, the panel hit
rectangle, the `entry+0x30` wait flags, the `OmkMain` sub-task and the
`SystemWnd` per-item behaviour stay open; a call that reaches one fails by
name or is captured in `Machine::unmapped()`, never silently skipped. The
title `+0x08` entry and the Office `ofc_c02`/`ofc_c03` keys all open the same
`GameSave` task ([the save-entry section](#in-game-save-entry-and-slot-container-0315));
the `_AgsKeyRun` key → bit table that was open here is frozen there too.

## In-game save entry and slot container

Design gate: `03-aoi-adapter` leaf 03.15 (frozen 2026-12-07). Classes as
above: **static** from `Dragon.exe`/`AGS.dll`, **behaviour** from a run of
this crate, **未知** where not established. 03.15a froze the decode half;
03.15b implements the button-bar poll and `SaveTask`, whose adapter models
are named in the last subsection.

### The script layer has no save UI (static)

`pro00`'s OP prompt sets flag `0x8037` and ends (`0x197` then `06 06`);
`open00.txt` opens `open01.txt` as the current-container entry 1, and
`open01` is 1,390 units of message/choice/sprite commands closing with a
movie. All 352 script string heaps were searched for `sav_*`/`sys_*`/
`dragon.sav` references and the 64 defined opcodes for a save/load op: none
exist. The Office second frame (`0x41f74d`) opens `ev0000.box/ev0000.txt`
from slot 0, and that dispatcher's new-save path jumps to `0xd37` (BGM 2,
end) without a window. The save/load entry is therefore native: the Office
button bar below.

### Office button bar (static, `0x41f1ac`/`0x41f74d`/`0x41f8ba`/`0x41fc80`)

- Init `0x41f1ac` creates `ofc_b00..b08` (170×90) and `ofc_c00` (64×128,
  `work+0x2c`); only when `ground+0x19e == 0` (`0x41f330`) it also creates
  `ofc_c02` (81×62, `work+0x34`, the save key) and `ofc_c03` (82×62,
  `work+0x38`, the load key). `ofc_c04..c08` (`work+0x3c`..`+0x4c`) are
  unconditional. Every sprite starts with `_AgsSpritePossoffsetSet(sprite,
  0, 0x1e0)`, i.e. 480 px below the screen. `0x409a5c` stores 0 into
  `ground+0x19e` at startup; no script write to `0x19e` exists (`26/27` or
  `20/22` with `80|82 9e 01` zero hits in 352 scripts).
- Second frame `0x41f74d` opens the slot script (above). Tail `0x41f8ba`
  clears `ground+0x47602`, shows or hides `ofc_b{i}` per
  `ground+0x47606+i` at `_AgsSpritePossSet(sprite, 0xe, 0xf + i*0x31)`,
  paints the HUD numbers (`0x422e0a`) and then runs the collapse segment
  `0x41fa9f`.
- Poll `0x41fc80`: `_MTaskAgsexButtonRun(panel, &out)` returns the hit
  sprite in `out[0]`. It is compared with `work+4+i*4` for `i<9` (b bar;
  a hit records `work+0x1e4 = i` and chains `0x41fe50`), with `work+0x2c`
  (→ `0x424013(1)` **SystemWnd**), `work+0x34` (→ `0x421b10(1)`
  **GameSave save window**) and `work+0x38` (→ `0x421b10(0)` **GameSave
  load window**), then with `work+0x3c..+0x48` (`ofc_c04..c07`, each chaining
  `0x41fe50` after `work+0x1e8 = i`). The title poll `0x40a1a9` dispatches
  `+0x08` to `0x421b10(0)` (load only) and `+0x0c` to `0x424013(0)`.
- The `work+0x4c` hotspot (`0x41fd99`, gated by `ground+0x47601`):
  `_MTaskAgsexButtonGet(panel, work+0x4c, &rect)` followed by
  `_MTaskAgsexButtonEntryBt(panel, &params)`; a hit on `out[0] == work+0x4c`
  toggles `ground+0x47601`, and the collapsed branch passes the dwords
  `0,0,0,1` after the entry rectangle while the expanded branch passes
  `1,0,1,1`. The rectangle source, the extra dwords and the comparison
  semantics stay 未知.
- Expand `0x41fe50` slides the visible `work+4+i*4` entries with
  `_DTaskSpriteDirectionB@20` (`0x4421a4`) `(entry, 1, duration, 0,
  0x1e0 - y1 + y)` and stores the returned handles at `work+0x1f0+i*4`;
  `work+0x2c` and `work+0x54` are slid with the same call, and `0x422def`
  runs after. Collapse `0x41fa9f` mirrors it with
  `_DTaskSpriteDirectionA@20` (`0x4421d0`). Both read `ground+6`: non-zero
  picks duration 4, zero picks `0xc`. The curve itself is 未知.
- Hit chain (AGS.dll): `_MTaskAgsexButtonRun`/`RunHit`
  (`0x10001794`/`0x100017ed`) → `0x100197df` → `_AgsSpriteHitPoss@12`
  (`0x1001195a`) → rectangle at `0x100119e5` (built as
  `x1/y1/x2=x+w-1/y2=y+h-1` from the sprite's current rectangle) →
  `_AoiRectHitPoss@12` (`0x10009889`): `x1 <= px <= x2 && y1 <= py <= y2`,
  boundaries included. A collapsed bar sprite sits at offset `(0,480)`, so
  its rectangle is off-screen and cannot be hit.
- Entry spelling (measured 2026-12-07, 03.16): all 27 `ofc_*` rows of the
  retail `chip.vfs` carry the `.iph` suffix — `ofc_a00.iph..ofc_a03.iph`,
  `ofc_b00.iph..ofc_b08.iph` (no `ofc_b09.iph`),
  `ofc_c00.iph..ofc_c08.iph`, `ofc_d00.iph..ofc_d02.iph`,
  `ofc_e00.iph..ofc_e01.iph`. The gate text's bare
  `ofc_c00`/`ofc_c02`/`ofc_c03` spellings never occur as entries, so an
  exact-name read of the gate text cannot open a c key. Re-run (read-only
  scan): `strings -a chip.vfs | grep -E 'ofc_[bc]0[0-9]'`.
- Entry spelling for the two windows (measured 2026-12-07, 03.17): the same
  retail `chip.vfs` carries all 28 `sav_*` rows (`sav_a00.iph`,
  `sav_a01.iph`, `sav_b00.iph..sav_b12.iph`,
  `sav_c00.iph..sav_c12.iph`) and all 33 `sys_*` rows (`sys_a00.iph`,
  `sys_b00.iph..sys_b25.iph`, `sys_c00.iph..sys_c02.iph`,
  `sys_d00.iph..sys_d02.iph`) with the suffix. `GameSave` and `SystemWnd`
  therefore share the bounded candidate rule: `native::OFFICE_ENTRY_SUFFIXES`
  (`["", ".iph"]`, first hit wins, no third shape, no directory scan) covers
  every window entry too, and a bare `sav_c00`/`sys_a00` never occurs as an
  entry. Re-run (read-only scan):
  `strings -a chip.vfs | grep -E '^(sav|sys)_'`.

### GameSave task and slot files (static)

`0x421b10(arg)`: `arg != 0` is the save window (reads `'c'`), `arg == 0` the
load window (`'b'`) at `0x421be2`. Sprites (`0x421b66` init): background
`sav_%c00.iph` 640×480 (painted into the 640×480 territory);
`sav_a00.iph` 120×93 → `work+0x444cc` (close key);
`sav_a01.iph` 104×93 → `work+0x444d0` (delete key, id `0x16`);
`sav_%c12.iph` 140×90 → `work+0x444d4` (confirm key, id `0x14` save /
`0x15` load); ten page tabs `sav_%c01..c10.iph` 30×96 → `work+0x444f4+i*4`;
ten row frames `sav_%c11.iph` 312×132 → `work+0x4451c+i*4`, each
`_AgsSpritePossSet(sprite, 0x142, i*0x2b + 0x2a)` (`0x421e59`). The frames
overlap (stride `0x2b` < height 132), so one stride is the row hit band.

State (`0x421f23` refresh): `work+4` page (init -1, reloaded from
`ground+0x34`), `work+8` page-local row (init -1), `work+0xc` selected slot
= `page*10 + row` (init -2, `0x422321`/`0x422354`), `work+0x10..work+0x74`
one occupancy byte per slot (100 bytes: `0` unprobed, `1` file exists,
`0xff` probed missing), `work+0x74` loaded flag. The refresh probes each slot
of the current page with `dragon.sav\dragon%02d.dat` (`0x449288`, the slot
number is `page*10+i`) and stages the file into `work+0x78` through
`0x408f3f`; `0x43a468` builds the timestamp text. `0x422739` polls
`_MTaskAgsexButtonRun`: a page-tab hit stores its index in `ground+0x34`
(`0x4227c6`, page index 0..9), a row hit stores `work+8`, and the refresh
recomputes `work+0xc`; the confirm key chains `0x4228ec` (save, or a
`0x422a37` message box when `work+0x74 == 0`) or `0x4228af` (load), the
delete key asks through `0x422a66` and `DeleteFileA` (`0x4422e8`), and
`0x444cc` frees the window. Return: `_AgsKeyTrg & 0x1002` (`0x42275f`; the
handler simulates a hit on `0x444cc`); SystemWnd uses the same mask at
`0x4244b2`.

Slot files are `dragon.sav\dragon%02d.dat` (`0x4491d8`). Save `0x4228ec`
stores `_AgsTaskGroundWorkGet()+0xc` (a play counter, mod `0x5f5e100`) into
`ground+0x46e2c`/`+0x46e30`, writes `ground+0x38 = work+0xc` (the last saved
slot), sprintf's the name with `work+0xc` and calls
`0x408d60(name, ground+0x33a0, 0x44450)`, then clears the written slot's
occupancy byte and invalidates `work+4`/`work+0xc`. Load of a selected slot
`0x422405` calls `0x408f3f(name, work+0x78, 0x44450)`; confirm `0x4228af`
copies `work+0x78` back into `ground+0x33a0`, frees the child tasks and runs
`GameStart(0)`.

### Slot container (static; adapter `save::SlotContainer`)

The file is the container image XOR-`0x94` over every byte (write
`0x408e38`, read `0x408fca`). The 13-byte header is read at `0x4381aa`:

```text
{ u32 decoded_len; u32 total_len; u32 block_size; u8 flags }
```

- `decoded_len` is the uncompressed length: `0x434e6d` stores the source
  size when encoding and `0x409001` requires it to equal `0x44450` before
  the ground block is copied out.
- `total_len` includes the 13-byte header and must equal the stream length
  (`0x4381c4`).
- `block_size` is the encoder's block size (`0x4352f8`; for the `0x10001f4`
  save level the `0x44450` block yields `ceil(0x44450/501) = 559`, clamped
  up to `0x400` at `0x434d40`). The decoder only uses it to allocate the
  auxiliary buffer when `flags & 2` (`0x438295`).
- `flags` bit0 = stored object: `0x435450` writes `{size, size+13, 0, 1}`
  followed by the raw payload, which the decoder copies wholesale
  (`0x438663`). Bit1 is OR-ed in when a block uses the auxiliary buffer
  (`0x435125`). No other bit is read (`0x4381f1`).

With bit0 clear the payload is a block stream. Each block starts with
`{ u32 payload_len; u8 block_flags }`; bit4 (`0x10`) routes the payload
through the shared auxiliary buffer (an extra u32 follows the 5-byte header
and `0x438730` merges the block into the output), bit5 (`0x20`) selects the
alternate variant of the dispatch, and the low nibble is the sub-code:
0 copies the payload raw (`0x438408`), 1 dispatches `0x438d10`
(alternate `0x438f69`), 2 dispatches `0x438990` (alternate `0x438adf`);
anything else returns `0x201`. The sub-code bodies (LZ plus the Huffman
stage at `0x435610`) are 未知 and not ported.

`save::SlotContainer::decode` reads the stored form and block streams whose
blocks are raw copies; a block using sub-code 1/2, the `0x20` alternate or
the `0x10` auxiliary path fails by name with its block index, and the
header/`0x44450`/`total_len` checks above fail by name as well — no partial
write. `save::SlotContainer::encode` writes what the native encoder starts
from: `0x43550b` seeds every `0x400`-byte block with sub-code 0 and keeps a
shorter sub-code only when one succeeds, so all-raw blocks are a native
encoder output the native decoder accepts. `aoi_save_slot_container_
roundtrips_the_ground_block` covers both forms byte-for-byte;
`aoi_save_slot_container_rejects_foreign_header` names the refusals.

### Adapter status

Implemented in `native`/`vm`/`adapter` (adapter model notes follow each
static fact):

- `native::OfficeTask` builds the three c-bar keys in the init (the
  `ofc_c02`/`ofc_c03` pair only when `ground+0x19e == 0`) and `vm::Machine::
  office_step` runs one poll frame per engine frame once `office_second`
  entered `Waiting`: the `0x41f8ba` tail clears `ground+0x47602`, the
  `0x41fbf9`/`0x41fc80` poll hit-tests the bar, and a hit plus a `0x1403`
  trigger dispatches `+0x2c`/`+0x34`/`+0x38` to `SystemWnd`/`GameSave(1)`/
  `GameSave(0)`. A visible b row (`ground+0x47606+i`) reports `OfficeHit::Bar`
  and stays recorded (the `0x41fe50` slide curve is 未知); the HUD
  (`0x422e0a`), the `work+0x4c` hotspot (`0x41fd99`) and the expand/collapse
  segments are named once in the log.
- Entry lookup is bounded (03.16, shared since 03.17):
  `native::OFFICE_ENTRY_SUFFIXES` is the ordered pair `["", ".iph"]`, and
  `read_entry_candidates` tries the design-gate spelling and then
  `<name>.iph` for the `ofc_b*` panel, the c-bar keys and the
  `GameSave`/`SystemWnd` window entries. The first candidate the mount
  carries wins and its spelling is published; when neither resolves, the
  design-gate name joins the named missing list (Office panel/bar,
  `SystemWnd` optional entries) or the named window failure (`GameSave`, the
  `SystemWnd` background) and no key/panel/entry is created (03.15b
  semantics unchanged). No third shape is tried: no other extension, no
  directory scan, and a case variant is the same spelling because
  `Mount::read` matches case-insensitively. `ofc_a00.iph` keeps its exact
  direct read.
- The c-bar hit geometry is the adapter's model: the decoded extents stacked
  in creation order from `(0,0)` (the native `0x100119e5` rectangle stays
  未知, as it does for the title panel). The b rows use their static
  `(0xe, 0xf + i*0x31)` positions and are only hittable while
  `ground+0x47606+i` shows them; a fresh session writes none of those bytes.
- `native::SaveTask` decodes `sav_a00`/`sav_a01`, the mode background
  (`sav_c00`/`sav_b00`), the `sav_%c12` confirm key, the ten page tabs
  `sav_%c01..c10` and ten copies of the `sav_%c11` row frame through the
  shared `aoi/iph` decoder before publishing any node, so a missing entry
  fails the whole window by name. Each read goes through the shared bounded
  candidates (03.17): the gate text's bare spelling, then the `.iph` spelling
  the retail archive carries; only when both miss does the failure name the
  design-gate entry. Row bands use the static `0x421e59` positions
  `(0x142, 0x2a + i*0x2b)`, one stride tall because the 312×132 frames
  overlap; the page tabs stack in creation order along the top edge and the
  other sprites sit at model positions (native `EntrySp` rectangles 未知).
- The window state follows the frozen fields: the page starts at
  `ground.save_page()` (`0x421f23` reads `ground+0x34`; a page outside the
  ten-page table fails by name), a tab hit stores its index back into
  `ground+0x34` (`0x4227c6`), `work+8` is the page-local row and `work+0xc`
  the selected slot `page*10 + row` (`0x422354`, -2 before a selection). The
  occupancy table is the hundred `work+0x10..work+0x74` bytes and the staged
  `work+0x78` block starts as the live block and is replaced by the selected
  file (`0x422405`: `HostServices::storage(client)` `dragon.sav` namespace
  first, the read-only mount as fallback). A save confirm serialises the live
  ground block (`0x4228ec` passes `ground+0x33a0`) through
  `save::SlotContainer` into `dragon.sav/dragon%02d.dat`, the zero-based
  `page*10 + row` (`0x4228ec` sprintf's `work+0xc` through `0x4491d8`); a
  load confirm (`0x4228af`) copies the staged block back, clears the script
  frames, stores `+0x475fc = 1` and `+0x47602 = 1` (`GameStart(0)` frame 1)
  and allocates a fresh `Office`. Only the save page at `ground+0x34` sits
  outside the copied image (the block starts at `ground+0x33a0`), so it
  survives a load. The history is not outside: its struct base is
  `ground+0x3f5ec` — `0x4010de` is called with that base from `0x408976` and
  `0x407fe2` passes it to `0x401217`; `+4` is the character area, `+0x2fe0`
  the cursor and `+0x2fe4` the 500 offsets. That base lies inside the
  `0x44450` image, so the history is a save field: `0x4228ec` writes the
  lines, `0x4228af` restores the save-time set, and `0x422db0`
  (`GameStart(-1)`) clears it with the record table. `_AgsTaskFreeChildAll(0)`
  frees the whole child tree before the new game start, so an open
  `MessageWnd`/`LogWnd` leaves the scene with its task instead of staying up
  as a stale window. The `0x44450` image carries the modelled
  fields at their documented offsets; bytes the adapter does not model are
  zero on write and the record table's occupied rows are the leading
  non-empty names on read.
- `native::SystemWndTask` shows the `0x424013` entry and first frame
  (`sys_a00` required, `sys_b00..b25`/`sys_c00..c02`/`sys_d00..d02` named
  omissions), keeps the mode (`0x424013(1)` Office / `0x424013(0)` title),
  the three exit sprites and the two proven volume levels, and returns on
  `_AgsKeyTrg & 0x1002` or the `sys_c00` key; every entry resolves through the
  same bounded candidates (03.17), so a retail copy whose `sys_*` rows carry
  `.iph` draws its first frame. `AoiVm::set_system_sound_option` forwards the
  proven BGM/SE volume items (0 = `_AgsSoundBgmVolumeGet/Set(-1, v)`,
  1 = `_AgsSoundWaveVolumeSet(0x80000002, v)`) to `Command::SetAudioGain` on
  channels 0/1 with the native `0..=0xf` clamp (`0x42498a`) and a linear
  `v*1000/0xf` millivolt-style mapping; an unknown code fails by name. The
  `sys_b*` on/off and source items and the `sys_d*` slider rectangles stay
  open (below).
- Adapter models: a pointer press on a row selects it and a second press
  confirms (the `+0x444d4`/`+0x444d0` key ids `0x14`/`0x15`/`0x16` are not
  decoded); the tab and exit rectangles are the adapter's stacked-extent
  model (the native `EntrySp` placement is unknown); the two yes/no message
  boxes (`0x420630`, texts `0x44958c`/`0x4495a4`) are collapsed to the
  button press. The native `0x1002` return is the only return; the host maps
  ESC (bit19→12) and the touch back gesture `MOUSE_RIGHT` (bit17→1) onto it
  (§Input bit table).
- The snapshot schema is `AOIVMS11`: it adds the title panel's port-declared
  key selection (`native::TitleTask::selection`, the row a direction edge
  stepped onto) to the `AOIVMS10` published scene ids (so a restored title
  still removes its own layers when a later hand-over frees it) and to the
  `AOIVMS9` title `GameSave(0)` window state (the `+0x08` load
  window; the same `0x421b10` field set the Office window carries), the
  `AOIVMS8` `MessageWnd` producing script frame (`0x403006`'s `interp`), the
  `AOIVMS7` session history lines (`0x4010de`, outside the `0x44450` save
  block) and open `LogWnd` (top line, visual ids), the `AOIVMS6` hundred-slot
  `GameSave` page state (page, occupancy, ten row bands, ten page tabs), the
  `SystemWnd` mode/volumes/exits and `ground+0x34`; `AOIVMS10` and older are
  refused by name.
  `AoiVm::snapshot_schema` reports 11.

### Input bit table (`_AgsKeyRun`, static)

`_AgsKeyRun` (`0x100077ca`) polls `GetAsyncKeyState` (`0x10023310`) into
`Trg`/`Cnt`: bit0 = `VK_LBUTTON`, bit1 = `VK_RBUTTON`, bits 4..7 =
`VK_UP/DOWN/LEFT/RIGHT`, bit8 = Apps, bit9 = Shift, bit10 = Enter, bit11 =
Space, bit12 = Esc, bit13 = Ctrl, bit14 = Alt, bit16.. = F1... Masks: `0x1403`
= left/right/Enter/Esc (MessageWnd confirm), `0x1002` = right/Esc (window
return), `0x2000` = Ctrl (`0x07` wait mask).

The host word (`crysirror_core::service::buttons`) has its own layout, so
`vm.rs::ags_button_bits` translates every key onto the table row it stands
for instead of passing the word through:

| Host key | Host bit | AGS bit | Engine consumer in this title |
| --- | --- | --- | --- |
| `MOUSE_LEFT` (touch press) | 16 | 0 (`VK_LBUTTON`) | `0x1403` confirm; option-row/text hits |
| `MOUSE_RIGHT` (back gesture) | 17 | 1 (`VK_RBUTTON`) | `0x1403`; `0x1002` return; `Cnt & 0x2` skip |
| `UP` / `DOWN` | 4 / 5 | 4 / 5 | `LogWnd` one-line keys (`0x10`/`0x20`); the port's title selection (`PORT_TITLE_BACK`/`PORT_TITLE_FORWARD`) |
| `LEFT` / `RIGHT` | 2 / 3 | 6 / 7 | no engine row (title/office polls are pointer-driven); the port's title selection |
| `SHIFT` | 11 | 9 | none |
| `ENTER` | 0 | 10 (`VK_RETURN`) | `0x1403`/`0x401` confirm |
| `SPACE` | 1 | 11 | none |
| `ESCAPE` | 19 | 12 (`VK_ESCAPE`) | script `0x07` waits, `0x1403` confirm and `0x1002` return; the port's title exit row (`PORT_TITLE_CANCEL`) |
| `CTRL` | 12 | 12 + 13 | Esc cancel alias + `Cnt & 0x2000` held skip |
| `ALT` | 54 | 14 | none |
| `F1`..`F12` | 35..46 | 16..27 | table rows only |

Unmapped host keys have no AGS row: letters, the editing keys (`TAB`,
`BACKSPACE`, `HOME`/`END`, `INSERT`/`DELETE`) and `PAGE_UP`/`PAGE_DOWN`. The
page keys exist only as the adapter's `LogWnd` `log_a03` model: they stay in
the raw host word, which `Machine::step` passes beside the translated block, so
they turn that window's page only while `0x401217` owns the frame
(`aoi_page_keys_turn_the_open_log_window`).
The script census (§Script key-code census) fixes which rows have a script
consumer: `0x07` waits wake on `0x1403`/`0x2000` only, and no script reads any
other key. The template's `CTRL` is the phone's cancel key and
carries both table bits: the `GameSave`/`SystemWnd` return is `Trg & 0x1002`,
which has no Ctrl row, so a Ctrl-only mapping could never close them.

### Script key-code census: who consumes a key

The delivery round left three control gaps open because it was never established
whether the *scripts* consume the keys. The census walks the whole retail copy,
reading only: every `*.vfs` → `AOIBOX8` → `AOIEV8` body, decoded instruction by
instruction with the table `vm::layout` holds (so the census and the machine
cannot drift apart), plus every string-heap entry of every body.

| denominator | count |
| --- | --- |
| `AOIEV8` scripts | 352 |
| instruction units | 81,548 |
| distinct opcodes used | 47 |
| string-heap entries | 41,386 |
| heap entries naming a key API (`_AgsKeyTrg`, `_AgsKeyCnt`, `IsKeyPressed`, `GetAsyncKeyState`, `VK_`, `SetDefaultTextSLot`) | 0 |
| opcodes whose handler reads the AGS key block | 2 (`0x07` wait, `0x31` `MessageWnd`) |
| `0x75` sites | 4 (`ev1803`), all named or absent — see below |
| `0x07` wait sites | 244, in 90 scripts |

`0x07` is the script-level key surface. Its handler `0x403338` evaluates one
value and calls `_CTaskWait@16(v, 0x1403, 0x2000, 2)`, so a script wait wakes on
`_AgsKeyTrg & 0x1403` (left press bit 0, right press bit 1, `VK_RETURN` bit 10,
`VK_ESCAPE` bit 12) or `_AgsKeyCnt & 0x2000` (`VK_CONTROL` bit 13), and on
nothing else. The other reader is the window itself: `0x31` allocates the
`MessageWnd`, whose `0x407dd0` poll reads the same `0x1403`/`0x1002` words.
Opcode `0x75` also sits in the syscall inventory's `_AgsKeyTrg` row, but only
through its shared call site `0x41ed84` (the export family
`_AgsTaskDiscipleFree`/`_DTaskSpriteDirectionA`/`_DTaskSpriteDirectionB`/
`_MTaskAgsexButtonRun`); its four retail sites are `ev1803[0x193]` and
`[0x1b4]` with an absent operand and `[0x1f0]`/`[0x229]` with the character
names 布拉德/菲, the named task/sprite form, and the handler stays `Open`. Under
either reading the only masks a script can reach are `0x1403`/`0x2000`/`0x1002`,
so the direction rows 4..7, `VK_SPACE` (11), the modifier rows 9/14, the
function rows 16..27 and the page keys have **no script consumer**: no site
tests one and no mask contains one. Wait budgets (the `v` operand): 118 sites
wait 8 ticks, 118 wait 20, 3 wait 10, 2 wait 2, 1 waits 12 and 2 wait 300.

The 229 numeric operands that equal a candidate VK value were then read in
place. None is a key code; each one is a script variable slot, a comparison
value or a branch target:

| value | hits | where they are |
| --- | --- | --- |
| `0x0D` | 177 | 138 `0x40` BGM track numbers (`ev1300[0x0c]`); 19 `0x0a` (18 comparison values + 1 counter index); 10 `0x20` (7 value stores + 3 `counter 0x000d` indices); 4 `0x50` territory operands (`ev0002[0x1ec]`); 2 `0x38` numeric slot names (`ev0000[0x4b2]`); 2 `0x26`/`0x27` flag **indices**; 1 `0x23`; 1 `0x4a` |
| `0x1B` | 10 | 4 `0x0a` comparisons against `counter 0x4000` (`ho1001[0x16a5]`); 3 `0x20` counter-slot indices `0x1b` (`pro01[0xaf]`); 3 `0x26` flag-slot indices `0x1b` (`pro01[0x324]`) |
| `0x20` | 3 | `0x0a` comparisons only (`qize[0xa65]`) |
| `0x21` | 8 | 7 `0x0a` comparisons (`ev0000[0x29b]`: `counter 0x0a == 33`); 1 branch target address |
| `0x22` | 2 | `0x0a` comparisons (`ev1401[0x4f92]`), the second one a target address |
| `0x25` | 8 | 6 `0x20` counter stores of 37 (`pro01[0x224]`, the `0x28` random branch); 1 branch target address |
| `0x26` | 3 | branch target addresses 38 (`ev1100[0x0c]`), 1 comparison |
| `0x27` | 2 | `0x0a` comparisons (`qize[0xc27]`) |
| `0x28` | 16 | 10 `0x0a` comparisons, 3 `0x20` counter stores, 1 `0x0b` jump target, 1 comparison |

So the census splits the three gaps by owner:

* **ENTER / ESC** — an engine row *and* a script row: `0x07` waits wake on bits
  10/12, `MessageWnd` confirms on `0x1403`, and `GameSave`/`SystemWnd`/`LogWnd`
  return on `0x1002` (which carries bit 12). The host's `ESCAPE` already lands
  on bit 12, so the window consumers are engine behaviour, exercised by
  `aoi_escape_closes_the_save_window`.
* **arrows (bits 4..7)** — one engine consumer only: the `LogWnd` poll
  (`0x401bed`/`0x401c11`, one line each). The title and Office polls are
  pointer-driven, so on the title the delivery frame's D-pad had no consumer at
  all. Port-declared, below.
* **page keys** — no AGS row and no script row; the `log_a03` buttons
  (`0x401d7e`/`0x401dbf`, ±`0x14`) are built by the adapter from the raw host
  word and only while `0x401217` owns the frame. The delivery round pressed them
  after the window had closed (a step-order fault, not a consumer gap).

### Port-declared title keys (`native::PORT_TITLE_*`)

The title poll `0x40a1a9` reads the pointer and `_AgsKeyTrg & 0x1403`, and the
census above finds no script or window row for the direction keys, so the
delivery frame's D-pad and back key reached nothing on the title. The port
declares them beside the measured rows rather than inside them:

| Row | AGS bits | Consumer |
| --- | --- | --- |
| `PORT_TITLE_BACK` | `0x50` (`VK_UP`+`VK_LEFT`, 4/6) | `native::TitleTask::navigate(false)` steps the panel selection back one bound row |
| `PORT_TITLE_FORWARD` | `0xA0` (`VK_DOWN`+`VK_RIGHT`, 5/7) | `TitleTask::navigate(true)`, one row forward |
| `PORT_TITLE_CONFIRM` | `0x401` (left press + `VK_RETURN`) | dispatches the selected row through the same `MenuAction` a pointer hit would |
| `PORT_TITLE_CANCEL` | `0x1000` (`VK_ESCAPE` bit 12) | dispatches the panel's own `SystemEnd` entry (`+0x10`, `_AgsexSystemEnd`) |

The engine's pointer row keeps priority: a hovered entry plus any `0x1403` row
(ESC included) still dispatches that entry, so nothing measured changes. The
selection starts empty and only a direction edge fills it, so a tap that misses
every entry still dispatches nothing, and the panel's `DataDefault`/unbound
slots (`UiPanel::actions`) are never selectable. `navigate` wraps, so every
press is one visible move. The state is carried by `AOIVMS11`.

None of these four rows is engine behaviour; the engine reaches every one of
those dispatch entries through a pointer hit only.

### SystemWnd is sound settings, not a save window (static)

`0x424013` init `0x424066` creates `sys_a00` 640×480, `sys_b00..b25`
(26 entries), `sys_c00..c02` 222×135, `sys_d00..d02` 58×464 and six
`EntryBt` rectangles; its poll runs `_AgsSoundBgmGet/Set`,
`_AgsSoundWaveModeGet`, `_AgsSoundWaveVolumeGet/Set`,
`_AgsSoundWavePlayPermitOn/Off` and `_AgsSoundCddaDriveGet`
(`0x424794`–`0x424dd9`). No save/load item exists.
The Office `ofc_c00` (`work+0x2c`, `0x424013(1)`) and the title `+0x0c`
(`0x424013(0)`) both open this sound window.

The three `sys_c00..c02` keys (bound at `0x4241a0`..`0x424296` to
`work+0x80`/`+0x84`/`+0x88`, button ids `0xe2`/`0xe3`/`0xe4`) are the
window's exits: `sys_c00` frees the task (`0x424f81`); `sys_c01` is the
the return-to-title question (`0x44958c`) on an Office-opened window, and
the confirmed answer runs `_AgsTaskFreeChildAll(0)` (`0x42501d`–`0x425032`)
while a title-opened window closes directly at `0x424fbd`; `sys_c02` asks
the end-game confirmation (`0x4495a4`) and the confirmed answer runs
`_AgsexSystemEnd` (`0x425006`). Both questions are native message-box tasks
(`0x420630`, answer through `_AgsTaskCchildMsg`). Volume items: the
`0x42493c`..`0x424aab` BGM slider reads/writes
`_AgsSoundBgmVolumeGet/Set(-1, v)` and the `0x424b82` SE slider
`_AgsSoundWaveVolumeGet/Set(0x80000002, v)`; `0x42498a` clamps to `0..=0xf`.
The `sys_b*` source/on-off items (`_AgsSoundBgmGet/Set(0..2)`,
`_AgsSoundWavePlayPermitOn/Off`) and the voice group (`0x80000001`) stay
named below.

### Still open (named)

`0x100119e5`'s rectangle field semantics (whether possoffset is already
folded into the sprite rectangle) 未知; the `_DTaskSpriteDirectionB`
parameter curve of `0x41fe50`/`0x41fa9f` 未知; the `work+0x4c` EntryBt
hotspot rectangle source and the four-item comparison semantics around
`0x41fd99` 未知; the upstream writer/meaning of `ground+0x19e` beyond
"`0x409a5c` stores 0 at startup and no script writes it" 未知; the container
sub-code bodies and the 13-byte header's second/third field meaning beyond
length/block-size 未知; `dragon.dat`/`dragon.red` field tables 未知.
The `GameSave`/`SystemWnd` return is the native `_AgsKeyTrg & 0x1002` only;
the host maps ESC (bit19→12) and the touch back gesture `MOUSE_RIGHT`
(bit17→1) onto those bits, so a touch-only session can leave the windows.
The slot confirm/cancel key ids (`0x14`/`0x15`/`0x16`) are not decoded: the
adapter model is select-then-confirm over the ten page tabs and the
hundred-slot table above. Both `sav_*` and `sys_*` entry spellings are
measured (the retail rows carry `.iph`, 03.17).

### No quick-save or quick-load entry exists

The delivery path's 快存/快读 step has no native UI to exercise. The
enumeration behind that absence:

- `0x421b10` is the only save/load task, and its decoded dispatch sites are
  exactly two: the title poll `0x40a1a9` entry `+0x08` (`GameSave(0)`, load
  only) and the Office poll `0x41fc80` keys `work+0x34`/`work+0x38`
  (`GameSave(1)`/`GameSave(0)`). No third site, key or auto path dispatches
  it.
- The only other in-game window, SystemWnd `0x424013`, carries sound items
  only (`0x424794`–`0x424dd9`; see above) — no save/load entry.
- The 352/352 script string heaps carry no `sav_*`/`sys_*`/`dragon.sav`
  reference and the 64 defined opcodes include no save/load op (03.15 §1
  measurement), so no script-level quick-save can exist either.
- The `chip.vfs` `sav_*` family is the complete set of save sprites (28 rows,
  03.17) — there is no second quick-slot window hiding in the assets.
- The `_AgsKeyRun` bit table has no dedicated quick-save key path: the save
  windows read `0x1002`/`0x1403` and the poll handlers above branch only on
  the listed keys.

Conclusion: the quick-save/quick-load delivery step is recorded as a named
absence, not a modelled feature. The delivery mapping reuses the nearest
native path (`GameSave` 存/读 via the title `+0x08` load entry or the Office
`ofc_c02`/`ofc_c03` pair) or stays a named skip; no adapter code is added
for it (⊘ 冒充菜单).

### Message window second batch: backlog, skip, choice, page, transition (static + adapted, 03.20)

Static facts (read from the instruction bytes; VA = image base + RVA) and the
adapter's surface for each delivery item of the second batch:

- **backlog (`LogWnd`, `0x401217`)** — `_AgsTaskAllocChild(init=0x4012a3,
  teardown=0x401253, 0x17c4, "LogWnd")` (name at `0x4450b4`); the caller
  `0x407fe2` opens it with `ground+0x3f5ec`. Init `0x4012a3` stores
  `+0x17a8=0`, `+0x17ac=0xa`, `+0x17b0=1`, `+0x17b4=0x14` (20 visible rows)
  and creates `log_a00.iph` twice (`0x445054`/`0x445060`), `log_a01.iph`
  (`0x44506c`), `log_a05.iph` (`0x445078`) and `log_a06.iph` (`0x445084`).
  The history is the ground block's own struct at `ground+0x3f5ec` (the
  base `0x408976`/`0x407fe2` pass on): `0x4010de` keeps 500 line
  offsets at `+0x2fe4` (initialised to `-1` by `rep stosd`), the
  character area starts at `+4`, the write cursor `+0x2fe0`
  wraps at `0x2fda` and invalidates the overwritten rows; because the base
  lies inside the `0x44450` save image, `0x4228ec` saves the lines and
  `0x4228af` restores the save-time set. `0x401000` cuts
  one text into `0x30`-byte pieces (a `<`/`>` depth counter strips markup;
  there is **no** newline split). `0x408859` appends the window's text at
  open: the speaker block (`@` + name + `\n`, `0x4467a8`/`0x4467ac`) plus
  the `0x32` voice reference (`0x40894b`–`0x40895c`) via `0x401000` at
  `0x40897c`, every `0x30` line at `0x408beb`, then the one-space spacer
  `0x446810` at `0x408c3c`. The adapter keeps the same table shape
  (`ui::Ground::append_log`: markup strip, 0x30-unit cut, oldest row
  dropped at 500), splits at `\n` so the speaker marker stays its own row
  and keeps the voice reference out of the visible rows (adapter model; the
  native cut only counts bytes). `native::LogWnd` publishes the visible
  `0x14` rows as shared-text nodes and pages the history.
- **page (`LogWnd` scroll)** — the poll `0x401b19` scrolls the top row
  `work+0x17c0` by: wheel (`_AgsKeyWheel`, `0x401c82`); the `log_a05`/
  `log_a06` button hits `work+0x7e4`/`work+0x7e8` at `0x401ce3`/`0x401d21`
  (one line each, arrow triggers `0x10`/`0x20` at `0x401bed`/`0x401c11`);
  the `log_a03` page hits `work+0x7ec`/`work+0x7f0` at `0x401d63`/`0x401da4`
  (`sub ecx, 0x14` at `0x401d7e`, `add ecx, 0x14` at `0x401dbf`). The
  clamp is `_AgsexScroolBarPoint` (`0x10002f50`, `0..=total-visible`). The
  adapter maps the host `PAGE_UP`/`PAGE_DOWN` to the two page buttons and
  the AGS arrow bits to the one-line buttons (host-to-native key mapping is
  the accepted model; `InputFrame` has no wheel channel). `log_a01`
  (`work+0x7e0`, `0x401cc4`) chains the close animation `0x401e5d`; the
  adapter closes at once. `_AgsKeyTrg & 0x1002` forces the close button hit
  (`0x401bc7`).
- **skip** — `0x408484`–`0x4084aa` (also inlined at `0x408052`–`0x408078`):
  the normal close accepts `_AgsKeyTrg & 0x401` (left/Enter) or a held
  `_AgsKeyCnt & 0x2000` (Ctrl) / `_AgsKeyCnt & 0x2` (right button). There
  is no skip state, speed multiplier or timer: a held key closes each
  window as it opens. The adapter widens `MessageTask::confirmed` by these
  masks and logs nothing extra.
- **choice (`0x4084cd`–`0x4087be`)** — the option labels live in their own
  buffer (`0x33` appends `<u>` + label + `\n` at `0x403f26`–`0x403f56`),
  and the window builds `mes_b00.iph` (`0x44675c`) as the sheet plus one
  `mes_b02.iph` (`0x44676c`) row sprite per label (`work+0x7c[i]`), the
  stack origin from `count*10` clamped `0..=0x1e0` (`0x408533`). A panel
  hit on row `i` sends `i` to the parent (`_AgsTaskPearentMsg(i)`,
  `0x4087e5`); the parent clamps `_AgsTaskCchildMsg` into `0..count-1`
  (`0x402fe7`/`0x402ff1`, 0 when no message arrived) and resumes at
  `interp+0xf0[i]` (`0x403006`). Absent `v2`/`v3` (0/1) write
  `*(interp+0x11c[i]) += interp+0x144[i]` at `0x403051`–`0x40308a`; the
  pointer space is not decoded and retail never uses it, so the adapter
  warns by name instead of applying a delta. The native row rectangles are
  not decoded (the hit body stays behind the vtable, 03.11 §7), so
  `MessageTask::option_rows` is the model: `MESSAGE_WIDTH` wide, one line
  high, stacked under the text rows.
- **transition (`_AgsTerritoryChangeEffect`)** — `0x409d92` (title init) and
  `0x41f1ac` (Office init) install `(0xb, 0xffff)`; `_AgsTerritoryChangeEffect`
  (`0x100101b8`) writes the word pair at `territory+0xd0`/`+0xd2`.
  `_AgsSpriteRun` (`0x1000f22a`) hands a non-zero effect to `0x10011ee0`,
  which splits it as `10*family + digit` (`0x10011ef4`) and dispatches
  family `0xa` to `0x10011fe9`: strength steps by the digit's rate (digit 1
  -> rate 2 from the `0x10011ff1` table), capped at `0xf` (`0x100120a3`),
  with a per-step sleep (30 ms for digit 1, `0x10012158`); `param 0xffff`
  runs the fade to completion. `native::Transition` keeps the strength ramp
  per host frame (no sleep) and paints the territory tint with
  `alpha = strength*255/0xf`; only family `0xa` digit 1 is measured, every
  other family or digit fails by name (`from_effect`). The adapter does not
  model a cross-fade of two captured screens — the title's territory tint
  carries the ramp.

### No auto-advance mode exists

The delivery path's 自动/auto step has no native entry. The enumeration:

- The `MessageWnd` poll `0x407dd0` reads only the ground block, `_AgsKeyTrg`
  (`0x4420e0`), `_AgsKeyCnt` (`0x4420d8`) and `_AgsKeyWheel` (`0x442100`)
  (`0x407dd9`–`0x407dfa`) — no frame clock (`_AgsFreamCountGet`) and no
  timer/auto field; its work block is fully enumerated (sprites
  `+0x24..+0x38`, sheet `+0x40`, line sprites `+0x54`, option rows `+0x7c`,
  panel `+0xd0`, done `+0xd4`, row count `+0xd8`, frame counter `+0xdc`,
  reveal cursor `+0xe0`).
- The five panel sprites `mes_a03..a07` (`work+0x24..+0x34`) dispatch
  exactly five handlers: `mes_a03` toggles the displayed byte
  `ground+0x47601` (`0x407f62`), `mes_a04` runs `_CTaskWait(-1, 0x1c03, 0,
  0)` (`0x407f97`), `mes_a05` opens `LogWnd` (`0x407fe2`), `mes_a06`
  replays the voice (`0x407fff`) and `mes_a07` opens SystemWnd
  (`0x424013(1)`, `0x40801c`) — none advances without input.
- `ground+7` is the typewriter speed selector (`0x408043`/`0x408816`,
  modes 1..4 advancing the reveal on frames ≡ 0 mod 1/2/5/8), not an auto
  mode; its only writer in the image is `0x423e15` (the `dragon.dat`
  writer storing 2), and no script opcode or window writes it.
- The 352/352 script string heaps carry no auto-mode UI string: the
  `自動`/`快进` hits sit inside dialogue sentences (`fe0001`, `ev1401`,
  `ho2003`, `ow0001`, `zz0008`, `zz0052` …), not on a control label.

Conclusion: the auto step is a named absence, like quick-save/quick-load.
The adapter adds no auto state (⊘ 冒充自动模式); the delivery step maps
onto repeated confirmations or stays a named skip.

<!-- BEGIN GENERATED DISPATCH TABLES -->

## Opcode and API implementation tables

`Handled` means an executable source branch exists. It is not a claim that every argument/subselector or a complete game has been audited. Explicit gaps are shown per row.

| Status | Entries |
| --- | ---: |
| Empty handler | 3 |
| Handled | 62 |
| Open | 49 |
| Original no-op | 5 |

These tables cover the checked-in catalogues and explicit dispatch branches. An engine-wide upstream denominator is not inferred from these rows.

## AGS.dll script-reachable syscalls

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `AgsDebugWindowPrintf` | Debug-window message | Original no-op | Guard: RVA 0x4040dc; opcodes 0x03 0x0a 0x38 | [syscalls.rs:111](../../crates/crysirror-aoi/src/syscalls.rs#L111) |
| `_AgsDebugIs` | Debug build query | Original no-op | Guard: RVA 0x40562d; native _AgsDebugIs@0; opcodes value dispatcher | [syscalls.rs:120](../../crates/crysirror-aoi/src/syscalls.rs#L120) |
| `_AgsDebugWindowCreate` | Open the debug window | Original no-op | Guard: RVA 0x401f90; native _AgsDebugWindowCreate@16 | [syscalls.rs:129](../../crates/crysirror-aoi/src/syscalls.rs#L129) |
| `_AgsDebugWindowWorkGet` | Read the debug window work block | Original no-op | Guard: RVA 0x402c9f; native _AgsDebugWindowWorkGet@4; opcodes 0x50 0x51 | [syscalls.rs:138](../../crates/crysirror-aoi/src/syscalls.rs#L138) |
| `_AgsDebugWindowWorkSet` | Store the debug window work block | Original no-op | Guard: RVA 0x4028a0; native _AgsDebugWindowWorkSet@8 | [syscalls.rs:147](../../crates/crysirror-aoi/src/syscalls.rs#L147) |
| `_AgsFileSystemCreateFile` | Open a game file | Handled | Guard: RVA 0x4024b7; native _AgsFileSystemCreateFile@8; opcodes 0x38 | [syscalls.rs:156](../../crates/crysirror-aoi/src/syscalls.rs#L156) |
| `_AgsFileSystemFullPathGet` | Resolve a game-relative path | Open | path is recorded with the 0x31 asset task; Guard: RVA 0x407af0; native _AgsFileSystemFullPathGet@12; opcodes 0x31 | [syscalls.rs:165](../../crates/crysirror-aoi/src/syscalls.rs#L165) |
| `_AgsFreamCountGet` | Frame counter | Open | no host clock tie-in for 0xe3 yet; Guard: RVA 0x4051f5; native _AgsFreamCountGet@0; opcodes 0xe3 | [syscalls.rs:174](../../crates/crysirror-aoi/src/syscalls.rs#L174) |
| `_AgsHinstGet` | Instance handle | Open | window handle has no VM meaning; Guard: RVA 0x405fec; native _AgsHinstGet@0; opcodes 0x52 0x53 | [syscalls.rs:183](../../crates/crysirror-aoi/src/syscalls.rs#L183) |
| `_AgsHwndGet` | Window handle | Open | window handle has no VM meaning; Guard: RVA 0x405fec; native _AgsHwndGet@0; opcodes 0x52 0x53 | [syscalls.rs:192](../../crates/crysirror-aoi/src/syscalls.rs#L192) |
| `_AgsKeyCnt` | Key hold count | Handled | Guard: RVA 0x407af0; native _AgsKeyCnt@0; opcodes 0x31 | [syscalls.rs:201](../../crates/crysirror-aoi/src/syscalls.rs#L201) |
| `_AgsKeyTrg` | Key trigger state | Handled | Guard: RVA 0x41ed84; native _AgsKeyTrg@0; opcodes 0x31 0x75 | [syscalls.rs:211](../../crates/crysirror-aoi/src/syscalls.rs#L211) |
| `_AgsKeyWheel` | Wheel delta | Open | `InputFrame` carries no wheel channel; recorded; Guard: RVA 0x407af0; native _AgsKeyWheel@0; opcodes 0x31 | [syscalls.rs:221](../../crates/crysirror-aoi/src/syscalls.rs#L221) |
| `_AgsSoundBgmPlay` | Play a BGM track by number | Handled | Guard: RVA 0x40428f; native _AgsSoundBgmPlay@4; opcodes 0x40 | [syscalls.rs:230](../../crates/crysirror-aoi/src/syscalls.rs#L230) |
| `_AgsSoundBgmSet` | Set the BGM track | Open | track number has no derivable asset path; Guard: RVA 0x423a1c; native _AgsSoundBgmSet@4; opcodes 0x81 | [syscalls.rs:241](../../crates/crysirror-aoi/src/syscalls.rs#L241) |
| `_AgsSoundBgmStop` | Stop BGM | Handled | Guard: RVA 0x4042be; native _AgsSoundBgmStop@0; opcodes 0x41 | [syscalls.rs:250](../../crates/crysirror-aoi/src/syscalls.rs#L250) |
| `_AgsSoundBgmVolumeGet` | Read BGM volume | Open | volume state not modelled; Guard: RVA 0x423a1c; native _AgsSoundBgmVolumeGet@4; opcodes 0x81 | [syscalls.rs:259](../../crates/crysirror-aoi/src/syscalls.rs#L259) |
| `_AgsSoundBgmVolumeSet` | Set BGM volume | Open | `Command::SetAudioGain` exists but the operand meaning is open; Guard: RVA 0x423a1c; native _AgsSoundBgmVolumeSet@8; opcodes 0x81 | [syscalls.rs:268](../../crates/crysirror-aoi/src/syscalls.rs#L268) |
| `_AgsSoundWavePlayFile` | Play a wave file | Handled | Guard: RVA 0x4042c9; native _AgsSoundWavePlayFile@8; opcodes 0x31 0x42 | [syscalls.rs:277](../../crates/crysirror-aoi/src/syscalls.rs#L277) |
| `_AgsSoundWavePlayPermitOff` | Close the wave play gate | Open | gate state not modelled; Guard: RVA 0x423a1c; native _AgsSoundWavePlayPermitOff@4; opcodes 0x81 | [syscalls.rs:287](../../crates/crysirror-aoi/src/syscalls.rs#L287) |
| `_AgsSoundWavePlayPermitOn` | Open the wave play gate | Open | gate state not modelled; Guard: RVA 0x423a1c; native _AgsSoundWavePlayPermitOn@4; opcodes 0x81 | [syscalls.rs:296](../../crates/crysirror-aoi/src/syscalls.rs#L296) |
| `_AgsSoundWaveStop` | Stop a wave channel | Open | channel ids of the native mixer are not mapped; Guard: RVA 0x407af0; native _AgsSoundWaveStop@4; opcodes 0x31 | [syscalls.rs:305](../../crates/crysirror-aoi/src/syscalls.rs#L305) |
| `_AgsSoundWaveVolumeSet` | Set wave volume | Open | volume state not modelled; Guard: RVA 0x423a1c; native _AgsSoundWaveVolumeSet@8; opcodes 0x81 | [syscalls.rs:314](../../crates/crysirror-aoi/src/syscalls.rs#L314) |
| `_AgsSpriteCreatFile` | Create a sprite from a file | Handled | Guard: RVA 0x405fec; native _AgsSpriteCreatFile@16; opcodes 0x30 0x31 0x32 0x33 0x52 0x53 0x62 0x66 0x70 0x72 0x73 0x74 0x75 0x76 0x77 0x80 0x81 0xe2 | [syscalls.rs:323](../../crates/crysirror-aoi/src/syscalls.rs#L323) |
| `_AgsSpriteCreatText` | Create a sprite from text | Open | the `0x31` message window publishes shared `Visual::Text` nodes; the native GDI sprite call itself and its dialogue-window caller stay open; Guard: RVA 0x405fec; native _AgsSpriteCreatText@24; opcodes 0x52 0x53 | [syscalls.rs:332](../../crates/crysirror-aoi/src/syscalls.rs#L332) |
| `_AgsSpriteDelete` | Delete a sprite | Open | no retained scene node to remove yet; Guard: RVA 0x405fec; native _AgsSpriteDelete@4; opcodes 0x52 0x53 | [syscalls.rs:342](../../crates/crysirror-aoi/src/syscalls.rs#L342) |
| `_AgsSpriteDeleteLump` | Delete a sprite range | Open | no retained scene node to remove yet; Guard: RVA 0x405fec; native _AgsSpriteDeleteLump@8; opcodes 0x52 0x53 | [syscalls.rs:351](../../crates/crysirror-aoi/src/syscalls.rs#L351) |
| `_AgsSpriteFullScreen` | Full-screen sprite flag | Open | flag state not modelled; Guard: RVA 0x423a1c; native _AgsSpriteFullScreen@4; opcodes 0x81 | [syscalls.rs:360](../../crates/crysirror-aoi/src/syscalls.rs#L360) |
| `_AgsSpriteGetInfo` | Read sprite bounds | Handled | Guard: RVA 0x405fec; native _AgsSpriteGetInfo@8; opcodes 0x52 0x53 0x62 0x74 0x75 0x76 0x77 0xe2 | [syscalls.rs:369](../../crates/crysirror-aoi/src/syscalls.rs#L369) |
| `_AgsSpritePause` | Pause sprite updates | Open | no sprite scheduler in this profile; Guard: RVA 0x404608; native _AgsSpritePause@0; opcodes 0x55 | [syscalls.rs:378](../../crates/crysirror-aoi/src/syscalls.rs#L378) |
| `_AgsSpritePossSet` | Set sprite position | Open | the three 0x52 operands are not interpreted; the node carries the decoded extent; Guard: RVA 0x405fec; native _AgsSpritePossSet@12; opcodes 0x52 0x53 | [syscalls.rs:387](../../crates/crysirror-aoi/src/syscalls.rs#L387) |
| `_AgsSpriteRectangulChange` | Change a sprite rectangle | Open | rectangle operands open; Guard: RVA 0x407af0; native _AgsSpriteRectangulChange@16; opcodes 0x31 | [syscalls.rs:396](../../crates/crysirror-aoi/src/syscalls.rs#L396) |
| `_AgsSpriteRectangulSet` | Set a sprite rectangle | Open | rectangle operands open; Guard: RVA 0x408859; native _AgsSpriteRectangulSet@8; opcodes 0x31 | [syscalls.rs:405](../../crates/crysirror-aoi/src/syscalls.rs#L405) |
| `_AgsSpriteViewOff` | Hide a sprite | Open | no retained scene node to hide yet; Guard: RVA 0x408859; native _AgsSpriteViewOff@4; opcodes 0x31 | [syscalls.rs:414](../../crates/crysirror-aoi/src/syscalls.rs#L414) |
| `_AgsSpriteViewOn` | Show a sprite | Open | no retained scene node to show yet; Guard: RVA 0x422def; native _AgsSpriteViewOn@4; opcodes 0x07 0x31 | [syscalls.rs:423](../../crates/crysirror-aoi/src/syscalls.rs#L423) |
| `_AgsTaskAllocChild` | Allocate a child task | Handled | Guard: RVA 0x402334; native _AgsTaskAllocChild@20; opcodes 0x38 0x39 | [syscalls.rs:432](../../crates/crysirror-aoi/src/syscalls.rs#L432) |
| `_AgsTaskCchildMsg` | Child task message | Open | task messages not modelled; Guard: RVA 0x402c9f; native _AgsTaskCchildMsg@0; opcodes 0x50 0x51 | [syscalls.rs:441](../../crates/crysirror-aoi/src/syscalls.rs#L441) |
| `_AgsTaskChangeNext` | Chain the next task | Open | task chaining not modelled; Guard: RVA 0x402c9f; native _AgsTaskChangeNext@4; opcodes 0x50 0x51 | [syscalls.rs:450](../../crates/crysirror-aoi/src/syscalls.rs#L450) |
| `_AgsTaskChangeRetrace` | Retrace the task chain | Open | task chaining not modelled; Guard: RVA 0x402c9f; native _AgsTaskChangeRetrace@4; opcodes 0x50 0x51 | [syscalls.rs:459](../../crates/crysirror-aoi/src/syscalls.rs#L459) |
| `_AgsTaskDiscipleFree` | Free subordinate tasks | Open | task tree not modelled; Guard: RVA 0x41ed84; native _AgsTaskDiscipleFree@4; opcodes 0x75 | [syscalls.rs:468](../../crates/crysirror-aoi/src/syscalls.rs#L468) |
| `_AgsTaskFree` | Free the current task | Open | task tree not modelled; Guard: RVA 0x405fec; native _AgsTaskFree@0; opcodes 0x52 0x53 | [syscalls.rs:477](../../crates/crysirror-aoi/src/syscalls.rs#L477) |
| `_AgsTaskFreeChildAll` | Free every child task | Handled | Guard: RVA 0x40513b; native _AgsTaskFreeChildAll@4; opcodes 0xe0 | [syscalls.rs:486](../../crates/crysirror-aoi/src/syscalls.rs#L486) |
| `_AgsTaskGroundWorkGet` | Read the ground work block | Handled | Guard: RVA 0x406c34; native _AgsTaskGroundWorkGet@0; opcodes 0x02 0x03 0x0a 0x0b 0x38 0x39 | [syscalls.rs:495](../../crates/crysirror-aoi/src/syscalls.rs#L495) |
| `_AgsTaskPearentMsg` | Parent task message | Open | task messages not modelled; Guard: RVA 0x420630; native _AgsTaskPearentMsg@4 | [syscalls.rs:504](../../crates/crysirror-aoi/src/syscalls.rs#L504) |
| `_AgsTerritoryActiveGet` | Read the territory flag | Open | territory state not modelled; Guard: RVA 0x405fec; native _AgsTerritoryActiveGet@0; opcodes 0x50 0x51 0x52 0x53 | [syscalls.rs:513](../../crates/crysirror-aoi/src/syscalls.rs#L513) |
| `_AgsTerritoryActiveSet` | Set the territory flag | Open | territory state not modelled; Guard: RVA 0x402c9f; native _AgsTerritoryActiveSet@4; opcodes 0x50 0x51 | [syscalls.rs:522](../../crates/crysirror-aoi/src/syscalls.rs#L522) |
| `_AgsTerritoryChangeBasic` | Change a basic territory | Open | operand meaning open (0x50/0x51); Guard: RVA 0x402c9f; native _AgsTerritoryChangeBasic@16; opcodes 0x50 0x51 | [syscalls.rs:531](../../crates/crysirror-aoi/src/syscalls.rs#L531) |
| `_AgsTerritoryChangeEffect` | Change with a transition effect | Open | transition catalogue not modelled; Guard: RVA 0x402c9f; native _AgsTerritoryChangeEffect@8; opcodes 0x50 0x51 0x52 0x53 | [syscalls.rs:540](../../crates/crysirror-aoi/src/syscalls.rs#L540) |
| `_AgsTerritoryCreat` | Create a territory | Open | operand meaning open (0x50/0x51); Guard: RVA 0x413440; native _AgsTerritoryCreat@8; opcodes 0x50 0x51 0xe2 | [syscalls.rs:549](../../crates/crysirror-aoi/src/syscalls.rs#L549) |
| `_AgsTerritoryCreatBasic` | Create the basic territory | Open | operand meaning open; Guard: RVA 0x402c9f; native _AgsTerritoryCreatBasic@0; opcodes 0x50 0x51 | [syscalls.rs:558](../../crates/crysirror-aoi/src/syscalls.rs#L558) |
| `_AgsTerritoryDelete` | Delete a territory | Open | territory state not modelled; Guard: RVA 0x402c9f; native _AgsTerritoryDelete@4; opcodes 0x50 0x51 | [syscalls.rs:567](../../crates/crysirror-aoi/src/syscalls.rs#L567) |
| `_AgsTerritoryPaint` | Paint into a territory | Open | territory state not modelled; Guard: RVA 0x405fec; native _AgsTerritoryPaint@16; opcodes 0x50 0x51 | [syscalls.rs:576](../../crates/crysirror-aoi/src/syscalls.rs#L576) |
| `_CTaskMoviePlay` | Play a movie | Handled | Guard: RVA 0x40514f; native _CTaskMoviePlay@16; opcodes 0xe1 | [syscalls.rs:585](../../crates/crysirror-aoi/src/syscalls.rs#L585) |
| `_CTaskWait` | Wait on the task clock | Handled | Guard: RVA 0x422def; native _CTaskWait@16; opcodes 0x07 | [syscalls.rs:597](../../crates/crysirror-aoi/src/syscalls.rs#L597) |
| `_DTaskSpriteDirectionA` | Directional sprite step A | Open | animation state not modelled; Guard: RVA 0x41ed84; native _DTaskSpriteDirectionA@20; opcodes 0x75 | [syscalls.rs:606](../../crates/crysirror-aoi/src/syscalls.rs#L606) |
| `_DTaskSpriteDirectionB` | Directional sprite step B | Open | animation state not modelled; Guard: RVA 0x41ed84; native _DTaskSpriteDirectionB@20; opcodes 0x75 | [syscalls.rs:615](../../crates/crysirror-aoi/src/syscalls.rs#L615) |
| `_MTaskAgsexButtonEntrySp` | Button entry spacing | Handled | Guard: RVA 0x407af0; native _MTaskAgsexButtonEntrySp@8; opcodes 0x31 | [syscalls.rs:624](../../crates/crysirror-aoi/src/syscalls.rs#L624) |
| `_MTaskAgsexButtonGet` | Read a button | Open | UI menu state not modelled; Guard: RVA 0x407af0; native _MTaskAgsexButtonGet@12; opcodes 0x31 | [syscalls.rs:633](../../crates/crysirror-aoi/src/syscalls.rs#L633) |
| `_MTaskAgsexButtonInit` | Create a button | Handled | Guard: RVA 0x407af0; native _MTaskAgsexButtonInit@12; opcodes 0x31 0x60 0x70 | [syscalls.rs:642](../../crates/crysirror-aoi/src/syscalls.rs#L642) |
| `_MTaskAgsexButtonRun` | Run a button | Handled | Guard: RVA 0x41ed84; native _MTaskAgsexButtonRun@8; opcodes 0x75 | [syscalls.rs:651](../../crates/crysirror-aoi/src/syscalls.rs#L651) |
| `_MTaskAgsexButtonRunHit` | Run a button hit test | Open | cursor movement and the native hit rectangle stay open; Guard: RVA 0x41ed84; native _MTaskAgsexButtonRunHit@8; opcodes 0x75 | [syscalls.rs:660](../../crates/crysirror-aoi/src/syscalls.rs#L660) |
| `_MTaskAgsexButtonWaitOff` | Close the button wait | Open | `entry+0x30` wait flag stays open; Guard: RVA 0x407af0; native _MTaskAgsexButtonWaitOff@8; opcodes 0x31 | [syscalls.rs:669](../../crates/crysirror-aoi/src/syscalls.rs#L669) |
| `_MTaskAgsexButtonWaitOn` | Open the button wait | Open | `entry+0x30` wait flag stays open; Guard: RVA 0x407af0; native _MTaskAgsexButtonWaitOn@8; opcodes 0x31 | [syscalls.rs:678](../../crates/crysirror-aoi/src/syscalls.rs#L678) |

## AOIEV8 VM opcodes

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x01` | Execute step branch | Empty handler | Original no-op status not established | [vm.rs:1442](../../crates/crysirror-aoi/src/vm.rs#L1442) |
| `0x02` | Jump | Handled | — | [vm.rs:1450](../../crates/crysirror-aoi/src/vm.rs#L1450) |
| `0x03` | Frame | Handled | — | [vm.rs:1454](../../crates/crysirror-aoi/src/vm.rs#L1454) |
| `0x04` | Jump | Handled | — | [vm.rs:1443](../../crates/crysirror-aoi/src/vm.rs#L1443) |
| `0x05` | Execute step branch | Empty handler | Original no-op status not established | [vm.rs:1442](../../crates/crysirror-aoi/src/vm.rs#L1442) |
| `0x06` | Execute step branch | Empty handler | Original no-op status not established | [vm.rs:1442](../../crates/crysirror-aoi/src/vm.rs#L1442) |
| `0x07` | Operand | Handled | — | [vm.rs:1460](../../crates/crysirror-aoi/src/vm.rs#L1460) |
| `0x0A` | Branch | Handled | — | [vm.rs:1475](../../crates/crysirror-aoi/src/vm.rs#L1475) |
| `0x0B` | Jump | Handled | — | [vm.rs:1450](../../crates/crysirror-aoi/src/vm.rs#L1450) |
| `0x20` | Operand | Handled | — | [vm.rs:1481](../../crates/crysirror-aoi/src/vm.rs#L1481) |
| `0x21` | Operand | Handled | — | [vm.rs:1487](../../crates/crysirror-aoi/src/vm.rs#L1487) |
| `0x22` | Operand | Handled | — | [vm.rs:1487](../../crates/crysirror-aoi/src/vm.rs#L1487) |
| `0x23` | Operand | Handled | — | [vm.rs:1487](../../crates/crysirror-aoi/src/vm.rs#L1487) |
| `0x24` | Operand | Handled | — | [vm.rs:1487](../../crates/crysirror-aoi/src/vm.rs#L1487) |
| `0x25` | Operand | Handled | — | [vm.rs:1487](../../crates/crysirror-aoi/src/vm.rs#L1487) |
| `0x26` | Operand | Handled | — | [vm.rs:1512](../../crates/crysirror-aoi/src/vm.rs#L1512) |
| `0x27` | Operand | Handled | — | [vm.rs:1512](../../crates/crysirror-aoi/src/vm.rs#L1512) |
| `0x28` | Operand | Handled | — | [vm.rs:1517](../../crates/crysirror-aoi/src/vm.rs#L1517) |
| `0x30` | Operand | Handled | — | [vm.rs:1527](../../crates/crysirror-aoi/src/vm.rs#L1527) |
| `0x31` | Frame mut | Handled | — | [vm.rs:1550](../../crates/crysirror-aoi/src/vm.rs#L1550) |
| `0x32` | Operand | Handled | — | [vm.rs:1534](../../crates/crysirror-aoi/src/vm.rs#L1534) |
| `0x33` | Operand | Handled | — | [vm.rs:1595](../../crates/crysirror-aoi/src/vm.rs#L1595) |
| `0x35` | AOIEV8 VM instruction (layout decoded) | Open | Layout recorded only; native handler 0x403e7e effect unimplemented | [vm.rs:481](../../crates/crysirror-aoi/src/vm.rs#L481) |
| `0x38` | Operand | Handled | — | [vm.rs:1622](../../crates/crysirror-aoi/src/vm.rs#L1622) |
| `0x39` | Frame | Handled | — | [vm.rs:1627](../../crates/crysirror-aoi/src/vm.rs#L1627) |
| `0x40` | Play Audio | Handled | — | [vm.rs:1809](../../crates/crysirror-aoi/src/vm.rs#L1809) |
| `0x41` | Stop Audio | Handled | — | [vm.rs:1646](../../crates/crysirror-aoi/src/vm.rs#L1646) |
| `0x42` | Play Audio | Handled | — | [vm.rs:1652](../../crates/crysirror-aoi/src/vm.rs#L1652) |
| `0x4A` | Operand | Handled | — | [vm.rs:1693](../../crates/crysirror-aoi/src/vm.rs#L1693) |
| `0x50` | Operand | Handled | — | [vm.rs:1798](../../crates/crysirror-aoi/src/vm.rs#L1798) |
| `0x51` | AOIEV8 VM instruction (layout decoded) | Open | Layout recorded only; native handler 0x4043c5 effect unimplemented | [vm.rs:489](../../crates/crysirror-aoi/src/vm.rs#L489) |
| `0x52` | Remove Visual | Handled | — | [vm.rs:1709](../../crates/crysirror-aoi/src/vm.rs#L1709) |
| `0x53` | Remove Visual | Handled | — | [vm.rs:1770](../../crates/crysirror-aoi/src/vm.rs#L1770) |
| `0x55` | AOIEV8 VM instruction (layout decoded) | Open | Layout recorded only; native handler 0x404608 effect unimplemented | [vm.rs:492](../../crates/crysirror-aoi/src/vm.rs#L492) |
| `0x60` | Operand | Handled | — | [vm.rs:1841](../../crates/crysirror-aoi/src/vm.rs#L1841) |
| `0x61` | Operand | Handled | — | [vm.rs:1856](../../crates/crysirror-aoi/src/vm.rs#L1856) |
| `0x62` | Operand | Handled | — | [vm.rs:1866](../../crates/crysirror-aoi/src/vm.rs#L1866) |
| `0x63` | Defined AOIEV8 instruction (unused by profile scripts) | Open | Defined in layout; unused in retail scripts | [vm.rs:443](../../crates/crysirror-aoi/src/vm.rs#L443) |
| `0x64` | Defined AOIEV8 instruction (unused by profile scripts) | Open | Defined in layout; unused in retail scripts | [vm.rs:446](../../crates/crysirror-aoi/src/vm.rs#L446) |
| `0x65` | Defined AOIEV8 instruction (unused by profile scripts) | Open | Defined in layout; unused in retail scripts | [vm.rs:437](../../crates/crysirror-aoi/src/vm.rs#L437) |
| `0x66` | Operand | Handled | — | [vm.rs:1880](../../crates/crysirror-aoi/src/vm.rs#L1880) |
| `0x70` | Operand | Handled | — | [vm.rs:1891](../../crates/crysirror-aoi/src/vm.rs#L1891) |
| `0x71` | Operand | Handled | — | [vm.rs:1907](../../crates/crysirror-aoi/src/vm.rs#L1907) |
| `0x72` | Refresh party | Handled | — | [vm.rs:1916](../../crates/crysirror-aoi/src/vm.rs#L1916) |
| `0x73` | Operand | Handled | — | [vm.rs:1924](../../crates/crysirror-aoi/src/vm.rs#L1924) |
| `0x74` | Operand | Handled | — | [vm.rs:1941](../../crates/crysirror-aoi/src/vm.rs#L1941) |
| `0x75` | Operand | Handled | — | [vm.rs:1955](../../crates/crysirror-aoi/src/vm.rs#L1955) |
| `0x76` | Operand | Handled | — | [vm.rs:1973](../../crates/crysirror-aoi/src/vm.rs#L1973) |
| `0x77` | Operand | Handled | — | [vm.rs:2000](../../crates/crysirror-aoi/src/vm.rs#L2000) |
| `0x78` | Operand | Handled | — | [vm.rs:1983](../../crates/crysirror-aoi/src/vm.rs#L1983) |
| `0x80` | Remove Visual | Handled | — | [vm.rs:2023](../../crates/crysirror-aoi/src/vm.rs#L2023) |
| `0x81` | Operand | Handled | — | [vm.rs:2033](../../crates/crysirror-aoi/src/vm.rs#L2033) |
| `0xE0` | AOIEV8 VM instruction (layout decoded) | Open | Layout recorded only; native handler 0x40513b effect unimplemented | [vm.rs:507](../../crates/crysirror-aoi/src/vm.rs#L507) |
| `0xE1` | Operand | Handled | — | [vm.rs:1673](../../crates/crysirror-aoi/src/vm.rs#L1673) |
| `0xE2` | Operand | Handled | — | [vm.rs:2054](../../crates/crysirror-aoi/src/vm.rs#L2054) |
| `0xE3` | Operand | Handled | — | [vm.rs:2066](../../crates/crysirror-aoi/src/vm.rs#L2066) |

## Subselectors and conditional dispatch

Patterns retain their source namespace and guards. `_` is the fallback of that table. Boolean/optional results follow the function's return contract. Call-site names identify the implementation to inspect, including indirect service calls.

### Adapter.rs / AoiVm::set_system_sound_option

```rust
fn set_system_sound_option(
        &mut self,
        host: &mut dyn HostServices,
        code: u32,
        value: u32,
    ) -> crysirror_core::Result<u16>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under result=Ok(gain)` | `code == crate::native::SYSTEM_VOLUME_ITEMS[0].0` | self.machine.set_bgm_level | Handled | [179](../../crates/crysirror-aoi/src/adapter.rs#L179) |

### Census.rs / ends

```rust
fn ends(code: &[u8], at: usize) -> Option<usize>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `opcode == 0x0a` | Local state/value operations | Handled | [493](../../crates/crysirror-aoi/src/census.rs#L493) |

### Census.rs / layout

```rust
fn layout(opcode: u8) -> Option<&'static [Operand]>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `opcode` | `0x01 \| 0x04 \| 0x05 \| 0x06 \| 0x0c \| 0x31 \| 0x39 \| 0x41 \| 0x51 \| 0x55 \| 0x59 \| 0x72 \| 0x80 \| 0xe0` | Local state/value operations | Handled | [444](../../crates/crysirror-aoi/src/census.rs#L444) |
| `opcode` | `0x02 \| 0x03 \| 0x0b` | Local state/value operations | Handled | [446](../../crates/crysirror-aoi/src/census.rs#L446) |
| `opcode` | `0x07 \| 0x26 \| 0x27 \| 0x2b \| 0x30 \| 0x35 \| 0x40 \| 0x42 \| 0x61 \| 0x65 \| 0x73 \| 0x75 \| 0x76 \| 0x81 \| 0xe1 \| 0xe3` | Local state/value operations | Handled | [447](../../crates/crysirror-aoi/src/census.rs#L447) |
| `opcode` | `0x20 \| 0x2a \| 0x32 \| 0x34 \| 0x38 \| 0x4a \| 0x50 \| 0x53 \| 0x66 \| 0x71 \| 0x74 \| 0xe2` | Local state/value operations | Handled | [449](../../crates/crysirror-aoi/src/census.rs#L449) |
| `opcode` | `0x33` | Local state/value operations | Handled | [452](../../crates/crysirror-aoi/src/census.rs#L452) |
| `opcode` | `0x21 \| 0x22 \| 0x23 \| 0x24 \| 0x25 \| 0x28 \| 0x29 \| 0x5a \| 0x62 \| 0x63 \| 0x78` | Local state/value operations | Handled | [453](../../crates/crysirror-aoi/src/census.rs#L453) |
| `opcode` | `0x52 \| 0x70 \| 0x77` | Local state/value operations | Handled | [454](../../crates/crysirror-aoi/src/census.rs#L454) |
| `opcode` | `0x58 \| 0x60` | Local state/value operations | Handled | [455](../../crates/crysirror-aoi/src/census.rs#L455) |
| `opcode` | `0x64` | Local state/value operations | Handled | [456](../../crates/crysirror-aoi/src/census.rs#L456) |
| `opcode` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [457](../../crates/crysirror-aoi/src/census.rs#L457) |

### Media.rs / load_image

```rust
fn load_image(name: &str, bytes: &[u8]) -> Result<ImageSurface>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `crysirror_formats_arc::images_c::probe("aoi/iph", name, bytes)` | Local state/value operations | Handled | [56](../../crates/crysirror-aoi/src/media.rs#L56) |
| `condition` | `crysirror_formats_arc::images_c::probe("aoi/agf", name, bytes)` | Local state/value operations | Handled | [58](../../crates/crysirror-aoi/src/media.rs#L58) |

### Native.rs / MovieTask::tick

```rust
fn tick(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        input: &InputState,
    ) -> Result<MovieTick>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(frame) = host .media_frame(client, self.media) .with_context(\|\| format!("movie '{}' ({})", self.name, self.entry))?` | Local state/value operations | Handled | [3231](../../crates/crysirror-aoi/src/native.rs#L3231) |

### Native.rs / OfficeKey::from_code

```rust
fn from_code(code: u8) -> Option<Self>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `code` | `1` | Local state/value operations | Handled | [764](../../crates/crysirror-aoi/src/native.rs#L764) |
| `code` | `2` | Local state/value operations | Handled | [765](../../crates/crysirror-aoi/src/native.rs#L765) |
| `code` | `3` | Local state/value operations | Handled | [766](../../crates/crysirror-aoi/src/native.rs#L766) |
| `code` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [767](../../crates/crysirror-aoi/src/native.rs#L767) |

### Native.rs / OfficePhase::from_code

```rust
fn from_code(code: u8) -> Option<Self>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `code` | `0` | Local state/value operations | Handled | [860](../../crates/crysirror-aoi/src/native.rs#L860) |
| `code` | `1` | Local state/value operations | Handled | [861](../../crates/crysirror-aoi/src/native.rs#L861) |
| `code` | `2` | Local state/value operations | Handled | [862](../../crates/crysirror-aoi/src/native.rs#L862) |
| `code` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [863](../../crates/crysirror-aoi/src/native.rs#L863) |

### Native.rs / SaveMode::from_code

```rust
fn from_code(code: u8) -> Option<Self>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `code` | `1` | Local state/value operations | Handled | [1276](../../crates/crysirror-aoi/src/native.rs#L1276) |
| `code` | `2` | Local state/value operations | Handled | [1277](../../crates/crysirror-aoi/src/native.rs#L1277) |
| `code` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [1278](../../crates/crysirror-aoi/src/native.rs#L1278) |

### Native.rs / SystemExit::from_code

```rust
fn from_code(code: u8) -> Option<Self>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `code` | `1` | Local state/value operations | Handled | [1830](../../crates/crysirror-aoi/src/native.rs#L1830) |
| `code` | `2` | Local state/value operations | Handled | [1831](../../crates/crysirror-aoi/src/native.rs#L1831) |
| `code` | `3` | Local state/value operations | Handled | [1832](../../crates/crysirror-aoi/src/native.rs#L1832) |
| `code` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [1833](../../crates/crysirror-aoi/src/native.rs#L1833) |

### Native.rs / SystemMode::from_code

```rust
fn from_code(code: u8) -> Option<Self>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `code` | `0` | Local state/value operations | Handled | [1797](../../crates/crysirror-aoi/src/native.rs#L1797) |
| `code` | `1` | Local state/value operations | Handled | [1798](../../crates/crysirror-aoi/src/native.rs#L1798) |
| `code` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [1799](../../crates/crysirror-aoi/src/native.rs#L1799) |

### Native.rs / SystemWndTask::set_sound_option

```rust
fn set_sound_option(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        code: u32,
        value: u32,
    ) -> Result<u16>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `code` | `0` | Local state/value operations | Handled | [2074](../../crates/crysirror-aoi/src/native.rs#L2074) |
| `code` | `_` | Local state/value operations | Handled | [2075](../../crates/crysirror-aoi/src/native.rs#L2075) |

### Native.rs / TitlePhase::from_code

```rust
fn from_code(code: u8) -> Option<Self>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `code` | `0` | Local state/value operations | Handled | [178](../../crates/crysirror-aoi/src/native.rs#L178) |
| `code` | `1` | Local state/value operations | Handled | [179](../../crates/crysirror-aoi/src/native.rs#L179) |
| `code` | `2` | Local state/value operations | Handled | [180](../../crates/crysirror-aoi/src/native.rs#L180) |
| `code` | `3` | Local state/value operations | Handled | [181](../../crates/crysirror-aoi/src/native.rs#L181) |
| `code` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [182](../../crates/crysirror-aoi/src/native.rs#L182) |

### Ui.rs / MenuAction::from_code

```rust
fn from_code(code: u8) -> Option<Self>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `code` | `1` | Local state/value operations | Handled | [959](../../crates/crysirror-aoi/src/ui.rs#L959) |
| `code` | `2` | Local state/value operations | Handled | [960](../../crates/crysirror-aoi/src/ui.rs#L960) |
| `code` | `3` | Local state/value operations | Handled | [961](../../crates/crysirror-aoi/src/ui.rs#L961) |
| `code` | `4` | Local state/value operations | Handled | [962](../../crates/crysirror-aoi/src/ui.rs#L962) |
| `code` | `5` | Local state/value operations | Handled | [963](../../crates/crysirror-aoi/src/ui.rs#L963) |
| `code` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [964](../../crates/crysirror-aoi/src/ui.rs#L964) |

### Vm.rs / arithmetic

```rust
fn arithmetic(opcode: u8, destination: i32, value: i32, unit: u32, pc: usize) -> Result<i32>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `opcode` | `0x21` | Local state/value operations | Handled | [3251](../../crates/crysirror-aoi/src/vm.rs#L3251) |
| `opcode` | `0x22` | Local state/value operations | Handled | [3252](../../crates/crysirror-aoi/src/vm.rs#L3252) |
| `opcode` | `0x23` | Local state/value operations | Handled | [3253](../../crates/crysirror-aoi/src/vm.rs#L3253) |
| `opcode` | `0x24` | Local state/value operations | Handled | [3254](../../crates/crysirror-aoi/src/vm.rs#L3254) |
| `opcode` | `_` | Local state/value operations | Handled | [3255](../../crates/crysirror-aoi/src/vm.rs#L3255) |

### Vm.rs / handler

```rust
fn handler(opcode: u8) -> u32
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `opcode` | `0x01` | Local state/value operations | Handled | [459](../../crates/crysirror-aoi/src/vm.rs#L459) |
| `opcode` | `0x02` | Local state/value operations | Handled | [460](../../crates/crysirror-aoi/src/vm.rs#L460) |
| `opcode` | `0x03` | Local state/value operations | Handled | [461](../../crates/crysirror-aoi/src/vm.rs#L461) |
| `opcode` | `0x04` | Local state/value operations | Handled | [462](../../crates/crysirror-aoi/src/vm.rs#L462) |
| `opcode` | `0x05` | Local state/value operations | Handled | [463](../../crates/crysirror-aoi/src/vm.rs#L463) |
| `opcode` | `0x06` | Local state/value operations | Handled | [464](../../crates/crysirror-aoi/src/vm.rs#L464) |
| `opcode` | `0x07` | Local state/value operations | Handled | [465](../../crates/crysirror-aoi/src/vm.rs#L465) |
| `opcode` | `0x0a` | Local state/value operations | Handled | [466](../../crates/crysirror-aoi/src/vm.rs#L466) |
| `opcode` | `0x0b` | Local state/value operations | Handled | [467](../../crates/crysirror-aoi/src/vm.rs#L467) |
| `opcode` | `0x20` | Local state/value operations | Handled | [468](../../crates/crysirror-aoi/src/vm.rs#L468) |
| `opcode` | `0x21` | Local state/value operations | Handled | [469](../../crates/crysirror-aoi/src/vm.rs#L469) |
| `opcode` | `0x22` | Local state/value operations | Handled | [470](../../crates/crysirror-aoi/src/vm.rs#L470) |
| `opcode` | `0x23` | Local state/value operations | Handled | [471](../../crates/crysirror-aoi/src/vm.rs#L471) |
| `opcode` | `0x24` | Local state/value operations | Handled | [472](../../crates/crysirror-aoi/src/vm.rs#L472) |
| `opcode` | `0x25` | Local state/value operations | Handled | [473](../../crates/crysirror-aoi/src/vm.rs#L473) |
| `opcode` | `0x26` | Local state/value operations | Handled | [474](../../crates/crysirror-aoi/src/vm.rs#L474) |
| `opcode` | `0x27` | Local state/value operations | Handled | [475](../../crates/crysirror-aoi/src/vm.rs#L475) |
| `opcode` | `0x28` | Local state/value operations | Handled | [476](../../crates/crysirror-aoi/src/vm.rs#L476) |
| `opcode` | `0x30` | Local state/value operations | Handled | [477](../../crates/crysirror-aoi/src/vm.rs#L477) |
| `opcode` | `0x31` | Local state/value operations | Handled | [478](../../crates/crysirror-aoi/src/vm.rs#L478) |
| `opcode` | `0x32` | Local state/value operations | Handled | [479](../../crates/crysirror-aoi/src/vm.rs#L479) |
| `opcode` | `0x33` | Local state/value operations | Handled | [480](../../crates/crysirror-aoi/src/vm.rs#L480) |
| `opcode` | `0x35` | Local state/value operations | Handled | [481](../../crates/crysirror-aoi/src/vm.rs#L481) |
| `opcode` | `0x38` | Local state/value operations | Handled | [482](../../crates/crysirror-aoi/src/vm.rs#L482) |
| `opcode` | `0x39` | Local state/value operations | Handled | [483](../../crates/crysirror-aoi/src/vm.rs#L483) |
| `opcode` | `0x40` | Local state/value operations | Handled | [484](../../crates/crysirror-aoi/src/vm.rs#L484) |
| `opcode` | `0x41` | Local state/value operations | Handled | [485](../../crates/crysirror-aoi/src/vm.rs#L485) |
| `opcode` | `0x42` | Local state/value operations | Handled | [486](../../crates/crysirror-aoi/src/vm.rs#L486) |
| `opcode` | `0x4a` | Local state/value operations | Handled | [487](../../crates/crysirror-aoi/src/vm.rs#L487) |
| `opcode` | `0x50` | Local state/value operations | Handled | [488](../../crates/crysirror-aoi/src/vm.rs#L488) |
| `opcode` | `0x51` | Local state/value operations | Handled | [489](../../crates/crysirror-aoi/src/vm.rs#L489) |
| `opcode` | `0x52` | Local state/value operations | Handled | [490](../../crates/crysirror-aoi/src/vm.rs#L490) |
| `opcode` | `0x53` | Local state/value operations | Handled | [491](../../crates/crysirror-aoi/src/vm.rs#L491) |
| `opcode` | `0x55` | Local state/value operations | Handled | [492](../../crates/crysirror-aoi/src/vm.rs#L492) |
| `opcode` | `0x60` | Local state/value operations | Handled | [493](../../crates/crysirror-aoi/src/vm.rs#L493) |
| `opcode` | `0x61` | Local state/value operations | Handled | [494](../../crates/crysirror-aoi/src/vm.rs#L494) |
| `opcode` | `0x62` | Local state/value operations | Handled | [495](../../crates/crysirror-aoi/src/vm.rs#L495) |
| `opcode` | `0x66` | Local state/value operations | Handled | [496](../../crates/crysirror-aoi/src/vm.rs#L496) |
| `opcode` | `0x70` | Local state/value operations | Handled | [497](../../crates/crysirror-aoi/src/vm.rs#L497) |
| `opcode` | `0x72` | Local state/value operations | Handled | [498](../../crates/crysirror-aoi/src/vm.rs#L498) |
| `opcode` | `0x73` | Local state/value operations | Handled | [499](../../crates/crysirror-aoi/src/vm.rs#L499) |
| `opcode` | `0x74` | Local state/value operations | Handled | [500](../../crates/crysirror-aoi/src/vm.rs#L500) |
| `opcode` | `0x75` | Local state/value operations | Handled | [501](../../crates/crysirror-aoi/src/vm.rs#L501) |
| `opcode` | `0x76` | Local state/value operations | Handled | [502](../../crates/crysirror-aoi/src/vm.rs#L502) |
| `opcode` | `0x77` | Local state/value operations | Handled | [503](../../crates/crysirror-aoi/src/vm.rs#L503) |
| `opcode` | `0x78` | Local state/value operations | Handled | [504](../../crates/crysirror-aoi/src/vm.rs#L504) |
| `opcode` | `0x80` | Local state/value operations | Handled | [505](../../crates/crysirror-aoi/src/vm.rs#L505) |
| `opcode` | `0x81` | Local state/value operations | Handled | [506](../../crates/crysirror-aoi/src/vm.rs#L506) |
| `opcode` | `0xe0` | Local state/value operations | Handled | [507](../../crates/crysirror-aoi/src/vm.rs#L507) |
| `opcode` | `0xe1` | Local state/value operations | Handled | [508](../../crates/crysirror-aoi/src/vm.rs#L508) |
| `opcode` | `0xe2` | Local state/value operations | Handled | [509](../../crates/crysirror-aoi/src/vm.rs#L509) |
| `opcode` | `0xe3` | Local state/value operations | Handled | [510](../../crates/crysirror-aoi/src/vm.rs#L510) |
| `opcode` | `_` | Local state/value operations | Handled | [511](../../crates/crysirror-aoi/src/vm.rs#L511) |

### Vm.rs / layout

```rust
fn layout(opcode: u8) -> Option<&'static [bool]>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `opcode` | `0x01 \| 0x04 \| 0x05 \| 0x06 \| 0x0c \| 0x31 \| 0x39 \| 0x41 \| 0x51 \| 0x55 \| 0x59 \| 0x72 \| 0x80 \| 0xe0` | Local state/value operations | Handled | [434](../../crates/crysirror-aoi/src/vm.rs#L434) |
| `opcode` | `0x02 \| 0x03 \| 0x0b` | Local state/value operations | Handled | [436](../../crates/crysirror-aoi/src/vm.rs#L436) |
| `opcode` | `0x07 \| 0x26 \| 0x27 \| 0x2b \| 0x30 \| 0x35 \| 0x40 \| 0x42 \| 0x61 \| 0x65 \| 0x73 \| 0x75 \| 0x76 \| 0x81 \| 0xe1 \| 0xe3` | Local state/value operations | Handled | [437](../../crates/crysirror-aoi/src/vm.rs#L437) |
| `opcode` | `0x20 \| 0x2a \| 0x32 \| 0x34 \| 0x38 \| 0x4a \| 0x50 \| 0x53 \| 0x66 \| 0x71 \| 0x74 \| 0xe2` | Local state/value operations | Handled | [439](../../crates/crysirror-aoi/src/vm.rs#L439) |
| `opcode` | `0x33` | Local state/value operations | Handled | [442](../../crates/crysirror-aoi/src/vm.rs#L442) |
| `opcode` | `0x21 \| 0x22 \| 0x23 \| 0x24 \| 0x25 \| 0x28 \| 0x29 \| 0x5a \| 0x62 \| 0x63 \| 0x78` | Local state/value operations | Handled | [443](../../crates/crysirror-aoi/src/vm.rs#L443) |
| `opcode` | `0x52 \| 0x70 \| 0x77` | Local state/value operations | Handled | [444](../../crates/crysirror-aoi/src/vm.rs#L444) |
| `opcode` | `0x58 \| 0x60` | Local state/value operations | Handled | [445](../../crates/crysirror-aoi/src/vm.rs#L445) |
| `opcode` | `0x64` | Local state/value operations | Handled | [446](../../crates/crysirror-aoi/src/vm.rs#L446) |
| `opcode` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [447](../../crates/crysirror-aoi/src/vm.rs#L447) |

### Vm.rs / Area::from_code

```rust
fn from_code(code: u8) -> Result<Self>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `code` | `0` | Local state/value operations | Handled | [215](../../crates/crysirror-aoi/src/vm.rs#L215) |
| `code` | `4` | Local state/value operations | Handled | [216](../../crates/crysirror-aoi/src/vm.rs#L216) |
| `code` | `8` | Local state/value operations | Handled | [217](../../crates/crysirror-aoi/src/vm.rs#L217) |
| `code` | `other` | Local state/value operations | Unsupported: snapshot holds bank code {other} | [218](../../crates/crysirror-aoi/src/vm.rs#L218) |

### Vm.rs / Machine::branch

```rust
fn branch(&mut self, opcode: u8, unit: u32, pc: usize) -> Result<Option<usize>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `operator; under first=Operand::Number(_)` | `0` | Local state/value operations | Handled | [2280](../../crates/crysirror-aoi/src/vm.rs#L2280) |
| `operator; under first=Operand::Number(_)` | `1` | Local state/value operations | Handled | [2281](../../crates/crysirror-aoi/src/vm.rs#L2281) |
| `operator; under first=Operand::Number(_)` | `2` | Local state/value operations | Handled | [2282](../../crates/crysirror-aoi/src/vm.rs#L2282) |
| `operator; under first=Operand::Number(_)` | `3` | Local state/value operations | Handled | [2283](../../crates/crysirror-aoi/src/vm.rs#L2283) |
| `operator; under first=Operand::Number(_)` | `4` | Local state/value operations | Handled | [2284](../../crates/crysirror-aoi/src/vm.rs#L2284) |
| `operator; under first=Operand::Number(_)` | `_` | Local state/value operations | Handled | [2285](../../crates/crysirror-aoi/src/vm.rs#L2285) |

### Vm.rs / Machine::record_layout

```rust
fn record_layout(&mut self, opcode: u8, unit: u32, pc: usize) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `opcode == 0x30 \|\| opcode == 0x32 \|\| opcode == 0x33` | self.frame, self.loaded.push | Handled | [2105](../../crates/crysirror-aoi/src/vm.rs#L2105) |

### Vm.rs / Machine::step

```rust
fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
        mount: &Mount,
        client: ClientId,
    ) -> Result<VmYield>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `opcode; under opcode=0x21 \| 0x22 \| 0x23 \| 0x24 \| 0x25 / right=other` | `0x21` | Local state/value operations | Handled | [1502](../../crates/crysirror-aoi/src/vm.rs#L1502) |
| `opcode; under opcode=0x21 \| 0x22 \| 0x23 \| 0x24 \| 0x25 / right=other` | `0x22` | Local state/value operations | Handled | [1503](../../crates/crysirror-aoi/src/vm.rs#L1503) |
| `opcode; under opcode=0x21 \| 0x22 \| 0x23 \| 0x24 \| 0x25 / right=other` | `0x23` | Local state/value operations | Handled | [1504](../../crates/crysirror-aoi/src/vm.rs#L1504) |
| `opcode; under opcode=0x21 \| 0x22 \| 0x23 \| 0x24 \| 0x25 / right=other` | `0x24` | Local state/value operations | Handled | [1505](../../crates/crysirror-aoi/src/vm.rs#L1505) |
| `opcode; under opcode=0x21 \| 0x22 \| 0x23 \| 0x24 \| 0x25 / right=other` | `_` | Local state/value operations | Handled | [1506](../../crates/crysirror-aoi/src/vm.rs#L1506) |
| `condition; under opcode=0x26 \| 0x27` | `opcode == 0x26` | Local state/value operations | Handled | [1515](../../crates/crysirror-aoi/src/vm.rs#L1515) |
| `opcode` | `other` | self.record_layout | Handled | [2076](../../crates/crysirror-aoi/src/vm.rs#L2076) |
