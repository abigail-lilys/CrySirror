# crysirror-aoi

Aoi / AGS engine surface for CrySirror in **`adopt`** mode: the crate implements
the engine's own semantics over CrySirror's shared capabilities instead of
carrying a second renderer, mixer or decoder.

ABI profile: **`aoi-win32-x86-box8`** — the 32-bit Windows AGS build that stores
VFS version `0x0101`, BOX8 bodies as XOR-`0x5F` ciphertext and event scripts as
`AOIEV8` payloads.

## Entry point

`Dragon.exe`'s startup task chain (`0x9d32` -> `0x409d47` -> `0x409d51`)
allocates the native `Title` task without opening a script, and the title menu
is the session's first face. `Dragon.exe` allocates the `GameStart` task at
`0x422ce0` when the poll dispatches it; its frame 2 body `0x422d72` calls
`0x402334(work, "pro.box", 0, 0)`, so `GameStart` opens `box.vfs/pro.box`,
entry `pro00.txt`. `native::game_start` opens exactly that pair and
`adapter::AoiVm::dispatch` implements the three-frame chain: frame 1
(`0x422d0e`) resets the ground block and stores `+0x4704c=0x0a`,
`+0x47298=2`, `+0x475fc=1`; frame 2 opens `pro00`; frame 3 (`0x422d62`)
allocates the `Office` task. A `pro00` script that runs off its code section no
longer ends the session. A configuration that names this `GameStart` script
(the retail detection config) parks it
(`Machine::park_game_start`) so the title starts on the first step; any other
configured script is replayed as a boot stand-in and the title starts on the
step that ends it.

The title is **not** a script draw: `0x409d32` allocates a native `Title` task
whose body loads `tit_a00..a05.iph`, `tit_b00..b21.iph` and `logoani.iph` from
its literal pool, and no script string heap references any of them.
`native::TitleTask` reproduces that task's four-segment chain — scroll
`0x409d92` (640x1440 territory, `PointAdjust(0,n*10)` for 48 frames),
background `0x409eaf`, assembly `0x409f11` (five title buttons and the twelve
`_MTaskAgsexButtonEntrySp` panel slots) and poll `0x40a1a9` (hit entry
dispatch). `adapter::AoiVm::step` drives one segment frame per call, consuming
the host `InputFrame` through `vm::Machine`'s AGS.dll input block.

The `GameStart` poll dispatch runs the `pro00` script task, then allocates
`native::OfficeTask`: init `0x41f1ac` draws the 640×480 `ofc_a00.iph`
territory and binds the `ofc_b00..b09` panel through the shared decoder, and
second frame `0x41f74d` resolves the `0xffff0000` numeric name through the
`0x4a` slot table (`gw+0x3204`, ids 0..29) to `ev0000.box/ev0000.txt`. The
HUD and button poll chain behind it stay open (named in the log). A menu
dispatch either hands the session to `Office` (`GameStart`), ends it
(`_AgsexSystemEnd`) or fails by name.

The first in-game text is a native `MessageWnd` task: `0x30`/`0x32`/`0x33`
fill the message buffer (text, speaker, voice and the `0x33` option table) and
`0x31` allocates the window at `0x407af0` (init `0x407d14`, teardown
`0x407ca4`) with `code_base + cursor - 1` as the restore address.
`native::MessageTask` publishes the buffered rows through the shared text
service and the `0x407dd0` confirmation masks
(`_AgsKeyTrg & 0x1403` / `_AgsKeyCnt & 0x1002`) close it and resume the
script; a `0x31` with no accumulated text fails by name. `0x81` copies a
100-byte status message into `ground+0x3f588`, displayed as a shared-text
node. The frozen first line is `pro00`'s OP question on a new save (options
`0x18e`/`0x1a0`), or `ev0002.txt`'s speaker line when `flag 0x0006` is set.

## Mounts

* `*.vfs` archives are mounted through the shared `aoi/vfs` reader in
  `crysirror-formats-arc`; this crate only enumerates files and indexes entries.
* BOX8 containers (`AOIBOX8\0`, 16-byte header, 24-byte rows) are parsed here;
  entry bodies are XOR-`0x5F` ciphertext and are decrypted on read.
* Entries an archive carries twice (`etc.vfs` and `ev.vfs` both hold 205
  `ev*.iph` names with different bodies) are not resolved silently:
  `Mount::read` refuses and `Mount::read_in` names the archive.
* Image entries go to the shared `aoi/iph`/`aoi/agf` decoders, audio to the
  shared `aoi/aog` transform. No pixel or PCM decoder exists in this crate.
* `0x42` synthesizes `se%03d.wav` from a number rather than a string. A name one
  archive carries is published as `__aoi/<stem>/<entry>`; a name no archive
  carries stays bare for the host root lookup; a name two archives carry is
  refused like `read`.
* `0x38`'s absent container operand means the current script's container: the
  native passes the interpreter state block (`0x4040dc`), whose first `0x18`
  bytes hold the container file name (`0x4028fd`, `0x4399f0`). `0xffff0000`
  numeric names resolve through the `0x4a` slot table (bound 0..29).

## Writable namespace

The only native writer is `dragon.sav`: the slot files and the session pair
`dragon.dat` + `dragon.red`. All three share the 13-byte container
(`save::SlotContainer` / `save::RecordContainer`): slots XOR every byte with
`0x94`, the session pair does not, and `dragon.red` prefixes the container with
the `ARead8\0\0` version marker and two opaque u32 words. Writes go through
`ClientStorage::write_atomic` (`0x408d60`), one artifact per commit, so a
rejected export leaves the previous file intact.

What is established and what is not:

* the container, the `ARead8` marker, the block stream and the raw-copy form
  are read and round-trip (`save::SessionSave`);
* the retail `dragon.dat`/`dragon.red` payloads use block sub-codes 1/2, whose
  bodies are the unported 03.15 gate, so importing them fails by name at the
  block instead of yielding guessed bytes;
* the payload *field* layout is still unread, so
  `VmAdapter::export_original_save`/`import_original_save` stay unsupported:
  they would have to synthesise those unread fields.

## Encoding policy

Script string heaps are kept as raw bytes. The retail copy's non-ASCII strings
are GBK: all 31,273 of them decode with `encoding_rs::GBK` and zero
replacement errors, while Shift-JIS fails on 22,834 (03.13 measurement).
`archive::Script::text` decodes GBK for the shared text service and diagnostics;
resource names are ASCII and are resolved without transcoding. Names are
matched case-insensitively after `\` → `/` normalisation.

## Limits and remaining gaps

* all 47 opcodes the retail scripts use dispatch with a mapped effect. `0xe1`
  (`_CTaskMoviePlay`) is handled: `native::MovieTask` opens the `<stem>.ogv`
  companion staged by `pc2android` `transcode_aoi_iv50_movies` (or the operand's
  own spelling) through
  `HostServices::media_reader`/`media_info`/`media_frame`/`media_request`,
  publishes the cutscene full screen until `Ended`/`Stopped` or skip input, and
  fails by name on a missing file or a decoder `Failed`; a raw Indeo 5 AVI that
  bypasses packaging is refused by name in the shared AVI reader.
  `0x70`/`0x71`/`0x77` act on the title menu's record table and fail by name
  before that table exists.
* `0x52 <file> <slot> <unread> <effect>` creates the sprite and publishes it at
  `x_table[slot] - width` (the nine dwords at `0x406009`); all 2,717 retail
  occurrences are that shape. `0x53 <slot> <effect>` is the same `0x405fec`
  thunk with a 0 name: it reads no string, removes the node the slot holds (all
  ten at -1) and runs `_AgsTerritoryChangeEffect`, whose word is split as `10 *
  family + digit` (family 0xa digit 1 measured; digit 2, the retail 12, modelled
  as its sibling).
* `0x07` is `_CTaskWait@16(v,0x1403,0x2000,2)`: a per-tick predicate, not a
  clock deadline. `vm::Machine` yields `WaitForInput` per frame, wakes on a
  `(Trg&0x1403)||(Cnt&0x2000)||(TrgEx&2)` hit and keeps the budget, masks and
  counter in the `AOIVMS5` snapshot. The `+0x14` input gate lock swallows the
  whole block (keys 0, pointer -1) and `InputFrame` has no `_AgsKeyTrgEx`
  channel, so the third mask never fires. Host keys reach the block through
  `vm::ags_button_bits`, which translates each host key onto its measured
  `_AgsKeyRun` row (`docs/native-api/aoi.md` §Input bit table): arrows at AGS
  bits 4..7, Enter/Space/Esc/Ctrl at bits 10..13, the touch press and back
  gesture as `MK_LBUTTON`/`MK_RBUTTON` (bits 0/1); `TAB`, letters and the page
  keys have no AGS row. The scripts add nothing to that surface: the read-only
  census over all 352 `AOIEV8` bodies (81,548 instruction units, 41,386 heap
  strings) finds no heap entry naming a key API and 244 wait sites in 90 scripts
  whose masks are the same `0x1403`/`0x2000`, so the direction and page rows
  have no script consumer (`docs/native-api/aoi.md` §Script key-code census).
* The title poll `0x40a1a9` is pointer-only, so the port binds the delivery
  frame's D-pad and back key itself (`native::PORT_TITLE_BACK`/`_FORWARD`/
  `_CONFIRM`/`_CANCEL`): a direction edge steps `TitleTask::navigate` over the
  panel's bound rows, Enter or a left press dispatches the selected row and ESC
  dispatches the panel's own `SystemEnd` entry. These are port extensions, not
  engine rows; the state rides `AOIVMS11`.
* The `MessageWnd` row geometry, the `0x33` option hit test and the `0x408816`
  dispatch targets are not decoded: rows are published as a documented
  bottom-strip model, and a confirmation continues at the `0x31` instruction's
  follower. The `0x81` OfficeTarget sprite rectangle is a model too.
* `tools/native_api_inventory.py` carries an `aoi` profile (`TITLES["aoi"]` and
  `_aoi_catalogue`), so the dispatch projection at the end of
  `docs/native-api/aoi.md` is generated from `src/syscalls.rs`/`src/vm.rs`
  (`python3 tools/native_api_inventory.py --engine aoi --check` is clean) while
  the hand-maintained tables above the marker stay cross-checked by
  `tests/adapter.rs`. The repo-wide `--check` still hits the upstream CMVS
  baseline, so the `docs/native-api/README.md` index row is kept in sync by
  hand.

## Platform matrix

States per cell: **not connected** (no host path), **source implemented** (code
exists in this crate), **release compiled** (`cargo test -p crysirror-aoi
--release` builds it), **behavior observed** (a run over the retail copy
produced it).

| Target | VM + syscalls | Shared image/audio | Host registration |
| --- | --- | --- | --- |
| Desktop (macOS, local toolchain) | release compiled, behavior observed | release compiled, behavior observed | source implemented |
| Desktop (Windows) | release compiled (same crate, no per-OS code) | release compiled | source implemented |
| Desktop (Linux) | release compiled (same crate, no per-OS code) | release compiled | source implemented |
| PS Vita | not connected | source implemented | not connected |
| Switch | not connected | source implemented | not connected |
| Headless replay (`RecordingHost`) | release compiled, behavior observed | release compiled, behavior observed | not connected |

"Behavior observed" means the `census`, the sparrow replay and the native title
task ran over one local retail copy that is read-only and never committed. It
does not mean a playable game: `crysirror play` wiring is host-side work outside
this crate.
