# SRPG Studio / DTS developer reference

[All engines](README.md)

Mode: `adopt`.

Status: W0 static probe, the container readers, the script host and the port.
The port registers engine id `srpgstudio`, boots the record store and the 255
script units, runs the title, event and map layers and answers the `root.*`
surface; the tables below are readings of one retail copy, and the rows marked
`Handled` are backed by the readers under
[`crates/crysirror-srpgstudio/src`](../../crates/crysirror-srpgstudio/src) .
Dated sections below are historical records and may name retired ids (`battle
setup`, `-map-info`, `-map-list`, `-title-surface`, `-scenario-driver`) or the
closed `project UI`, all adjudicated in that ledger. Fields marked ✅ were read
from the bytes or the loader; marked ⚠️ are the most plausible reading and
remain unverified; marked ❓ are open.

## ABI and host contract

The engine is SRPG Studio (`game.exe`, VERSIONINFO `SRPG Studio Game Engine`,
CompanyName `SapphireSoft`, FileVersion `1.316`, `Copyright (c) 2015
SapphireSoft.`, language `0411`/`04b0`). The binary is a 32-bit Windows PE with
standard sections and is not packed (see `srpg-exe-1.316` below), which is why
the host vocabulary could be read out of `.rdata` and the resource type library.

Scripts are JavaScript text, not engine bytecode: `data.dts` carries 255
UTF-16LE JavaScript sources in one plaintext store, the script host is the
Windows JScript engine (`jScript` plus two CLSIDs and embedded helper functions
in `game.exe`), and the host object is described by the embedded `MyScriptLib`
type library (interface `IRootItem`) whose members the scripts reach as `root.*`.

| Native area | CrySirror service / implementation | Return / completion |
| --- | --- | --- |
| `data.dts` (SDTS v1) header and stores | Adapter container reader; store walk below | Whole record bodies; record payloads are RC4 under the `system.dat` key (`bulk:decryptable`, see 06.2) |
| `runtime.rts` (SRTS v10) media pool | Shared `ImageDecoder` (PNG/JPEG) and `crysirror-audio` (Ogg/MP3/WAV) | Address is record/offset driven; 1,308 PNG + 79 JPEG + 157 Ogg divisions in this copy; `data.dts` bulk groups 30/31 carry project MP3/Ogg/WAV audio, all decoded by `crysirror-audio` (2026-12-12) |
| 255 JavaScript units (`base/`, `attack/`, `eventcommand/`, … `OT_*`) | The adapter's own `boa_engine` 0.21.1 context (`src/script_js.rs`), the workspace's single pinned interpreter | Units are decoded from UTF-16LE and evaluated in store order. The original Boa 0.20 corpus run evaluated 254 of 255 units (see 06.4). A retail rerun on 0.21.1 is pending. |
| `MyScriptLib` / `IRootItem` host API | Adapter dispatch over that context (`root` proxy plus `RootDispatch`) | 101 distinct `<root>.<name>` strings in this game's scripts (98 outside comments); total declared members unknown |
| `ScriptCall_*` engine→script hooks | Adapter late-bound globals | 27 names in `game.exe`; the store defines 26 of them (`ScriptCall_Save` is engine-only) |
| Event commands (`BaseEventCommand` cycle) | Adapter event cycle over the shared script host | 32 `eventcommand-*.js` classes in this copy; parameters come from data records |
| `system.dat` (SDAT v0), `environment.evs`, `localization.dat`, `language.dat` | Adapter readers; scoped mounts | Unknown until the record transform is identified |
| Saves (`save%02d.sav`, `interruption.sav`) | Client Save mount only | Format unobserved |
| Window/GPU/input | CrySirror desktop host | The original uses GDI/USER32 + DInput8/DSound; no d3d/ddraw import |

### ABI profiles

| Profile ID | Recognition evidence | Reference identity | State |
| --- | --- | --- | --- |
| `srpg-exe-1.316` | PE32 i386, 5 sections (`.text/.rdata/.data/.rsrc/.reloc`), entry RVA `0x9B31E` inside `.text`, 252 imports from 14 DLLs, no exports, no CLR directory, whole-file entropy 6.4257, RT_VERSION strings above | `game.exe` 1,558,600 B, SHA-256 `af4038e9dcc53dd9fd0ef2055c4312337453060f7dfd1989327ffabb4f40d23e` | Recognised ✅ (not packed) |
| `srpg-dts-v1` | `SDTS` @0, version u32 1 @4, field table below | `data.dts` 610,358,052 B, SHA-256 `07da783eb66fdc9fcd3d9da13e4dacb238566c665b41bbeee07c85ee0bf35d38` | Header/store walk verified ✅; bulk transform recovered ✅ (RC4, 06.2) |
| `srpg-rts-v10` | `SRTS` @0, version u32 `0xA` @4, end u32 `0x378A01C` @8, 33 pool pointers `0x0C..=0x8F` in three runs | `runtime.rts` 58,236,960 B, SHA-256 `ce72039deb7b152b65900b1f44d16abaadb36b71672377ee520956a08e8b1286` | Container and index semantics verified ✅ (`0x90..=0x97` open ❓) |
| `srpg-sdat-v0` | `SDAT` @0, u32 0 @4, 16-byte digest @8 | `system.dat` 24 B, SHA-256 `da3f8d257e84005707d9502f679e4b574ff6012af3d52a875d5d2b5680ef5052` | Bytes read ✅; the 16-byte body is the `data.dts` record key material ✅ (06.2) |
| `srpg-script-store-v1` | `u32 count` then records `{u32 name_len, UTF-16 name+NUL, u32 data_len, data}`; exact end alignment at 0x230DF2B6 | 255 JS + 19 PNG records, both stores in `data.dts` | Verified ✅ |
| `srpg-js-host` | Type library `MyScriptLib` (MSFT, 162,616 B, LCID 1033, imports `stdole2.tlb`), interface `IRootItem`; `.rdata` literals `jScript`, `{F414C260-6AC0-11CF-B6D1-00AA00BBBB58}`, `{16D51579-A30B-4C8B-A276-0FF4DC41E755}`; embedded prelude functions `sys_getObjectFromString`, `sys_isCondition`, `sys_executeCode`, `sys_inputArray` | `game.exe` resources + `.rdata` | Recognised ✅; argument contracts open ❓ |

The two CLSIDs are recorded as literals. The first is the published
`CLSID_JScript` GUID (⚠️ knowledge, not verified against a registry on this
machine); the second's role is unassigned.

## Container formats

### `data.dts` (SDTS, version 1)

Header (file offsets):

| Offset | Bytes / value | Reading |
| --- | --- | --- |
| `0x00` | `SDTS` | magic ✅ |
| `0x04` | u32 `1` | version ✅ |
| `0x08` | u32 `0x524` | unassigned ⚠️ |
| `0x0C` | u32 `1` | unassigned ⚠️ |
| `0x10` | u32 `0x3F` (63) | unassigned count ⚠️ |
| `0x14` | u32 `0x2312D986` | checksum/hash candidate ⚠️ |
| `0x18` | u32 `0` | unassigned |
| `0x1C..=0xA4` | 35 × u32, strictly increasing `0x16ED6E` … `0x22B9BD20` | candidate group offsets ⚠️; the last entry lands `0xA8` bytes before the plaintext store run |
| `0xA8` | u32 `0x11` (17) | count candidate ⚠️ |
| `0xAC` | u32 `0x48` | unassigned ⚠️ |
| `0xB0..=0xEF` | 16 × u32 `0x21565` … `0x16DF2F` | candidate sub-offsets, all below the first `0x1C` entry ⚠️ |
| `0xF0` | u32 `22` | byte length of the following UTF-16 name ✅ |
| `0xF4` | UTF-16LE `genndai32W\0` | only plaintext name in the header ✅ |
| `0x10A..=0x11F` | zero padding, then `01 00 00 00`, `F3 14 02 00`, `52 3C 0B BB` | unassigned |
| `0x120..` | high-entropy payload (7.960 mean over 64 KiB probes per MiB) | opaque ⚠️ |

There is no plaintext file-name table for the bulk. The readable part of the
file is a run of stores at `0x22B9BDC8..0x2312DA2E`; the last table entry at
`0x1C..=0xA4` (`0x22B9BD20`) sits 168 bytes before that run.

Store record format (verified by walking every record and landing exactly on the
next store):

```
store  := u32 count, count × record
record := u32 name_len (bytes), UTF-16LE name + NUL, u32 data_len (bytes), data
```

| Store | Offset | Count | Payload | Bytes |
| --- | --- | ---: | --- | ---: |
| Scripts | `0x22B9BDC8` | 255 | UTF-16LE JavaScript source | 5,503,002 |
| Images | `0x230DF2B6` | 19 | PNG files (e.g. `CursorEx\cursor.png`, `PyonPyon\number.png`) | 320,204 |

The remaining ≈583 MB before the store run and ≈20 MB after it is one RC4
keystream per record (see 06.2 below): global entropy 7.960, no PNG/Ogg/JPEG/zlib
magic, and raw-inflate decoding fails within 17 input bytes at the four offsets
tried. The first sign was one 16-byte run (`0e970ab8c4a3422fae8ea3d585a240de`)
recurring in at least 71 records between `0x2014EBA` and `0x2FDD6BF`; 06.2 shows
that it is repeated *plaintext* under a restarted stream keystream, not a block
cipher. `game.exe` imports `CryptEncrypt`, `CryptDecrypt`, `CryptDeriveKey`,
`CryptCreateHash`, `CryptHashData`, `CryptAcquireContextW` and
`CryptGetHashParam`, and ships the 24-byte `system.dat` whose body keys it.

Script sources are plain JavaScript with CRLF line endings:
`base\base-top.js` begins `\r\nif (!Array.indexOf) {`; event commands are
classes built with `defineObject(BaseEventCommand, { enterEventCommandCycle,
moveEventCommandCycle, … })`. Directory groups in this copy: `base` 4,
`attack` 7, `constants` 2, `eventcommand` 32, `executive` 6, `item` 20, `map` 8,
`scene` 8, `screen` 25, `singleton` 15, `utility` 17, `window` 13, root 76,
`OT_AddStatus` 3, `OT_ExtraConfigSkill` 10, `OT_ExtraItem` 2, `OT_NGSortie` 2,
`OT_skill` 5. The `OT_*` groups and the Japanese-named root scripts are the
title's own plugins.

### `runtime.rts` (SRTS, version 10)

The loader maps the file, compares the first four bytes with the `SRTS` literal
at `0x4E25B0` (VA `0x492EBD`) and walks three pointer runs back to back from
header `0x0C`:

| Run | Header base | Slots | Walk entry and bound |
| --- | --- | ---: | --- |
| A | `0x0C` | 16 | VA `0x492F20`, `cmp eax, 0x10` at `0x492FC0` |
| B | `0x4C` | 2 | VA `0x492A40`, `cmp ecx, 2` at `0x492B93` |
| C | `0x54` | 15 | VA `0x492BF3`, `cmp eax, 0xf` at `0x492D5A` |

Header (file offsets):

| Offset | Bytes / value | Reading |
| --- | --- | --- |
| `0x00` | `SRTS` | magic ✅ |
| `0x04` | u32 `0xA` | version; the walk above compares only the magic, so the reader's version check is adapter policy ✅ |
| `0x08` | u32 `0x378A01C` | end of the last division: the walk lands exactly here (58,236,956 = file length − 4) ✅ |
| `0x0C` | 16 × u32, strictly increasing | run A pool pointers ✅ |
| `0x4C` | 2 × u32 | run B pool pointers ✅ |
| `0x54` | 15 × u32 | run C pool pointers ✅ |
| `0x90..=0x97` | u32 `0x378A01C` twice | not read by the walk; meaning open ❓ |
| `0x98` | first run-A pool table | `u32 7`, then 7 × u32 relative offsets |

Pool and record layout, from the walk at `0x492F42` and the record arithmetic
at `0x492ABD..0x492ACA`:

```
pool   := u32 count, count × u32 relative
record := u32 name_len (bytes, terminator included), UTF-16LE name + NUL,
          12 unassigned bytes, u16 division_count, u16 pad,
          division_count × u32 length, then the divisions
```

`record offset := pool offset + relative`, and the divisions of one record
follow its length table back to back. The 33 pools tile the whole buffer: this
copy holds 628 records and 1,308 PNG + 79 JPEG + 157 Ogg divisions, and the
last division ends exactly on the `0x08` value. The four bytes after it are
zero pad.

The first run-A record sits at `0xB8`, is named `sheet_outdoor`, and holds one
division at `0xD2`: the 320×1408 8-bit palette PNG.

Records carry UTF-16LE names (`sheet_outdoor`, `sheet_indoor`, `sheet_props`, a portrait name, …), so a
resource is addressable by record name; the pool is not anonymous.

A whole-file signature scan finds 1,308 PNG, 122 JPEG, 1,424 `OggS` and 3 `ID3`
runs, but only the division starts are resource counts: the other 43 JPEG runs
sit inside PNG (7) and Ogg (36) payloads, all 3 `ID3` runs sit inside payloads
(2 PNG, 1 Ogg), and the 1,424 `OggS` runs are pages of the 157 Ogg streams
(9.1 pages per stream on average). No signature falls in the structural gaps
between divisions. Entropy stays 6.577–7.996 across the file, i.e. the bodies
are already-compressed media, not ciphertext.

The resource *class* of a slot is not proved: the three runs feed three
different loader consumers, and this copy's composition is A → PNG/JPEG,
B → Ogg, C → PNG only. A reader therefore classifies divisions by signature and
treats the run split as structure, not as a type tag.

### `system.dat` and the opaque text files

`system.dat` is 24 bytes: `SDAT`, u32 `0`, then
`b70ad216c0ac8360c78bc3c3ca238425`. The 16-byte body is digest-sized (MD5
width); whether it is a hash, a key or a licence ticket is unproven, so the
reader carries it verbatim and never uses it as key material.

`environment.evs` (344 B, entropy 7.318), `localization.dat` (4,998,880 B,
entropy 8.000) and `language.dat` (47,400 B, entropy 7.996) start with
ciphertext-density bytes and carry no magic. `game.exe` resolves all three by
name and the type library exposes `getLanguageCode`/`getLocalizationFolder`;
the language list in `.rdata` is `english japanese schinese spanish french
german italia tchinese thai vietnam`. `option.dat`, `gamemenu.dat`, `suser`
paths and `ISRPG`/`SAVS`/`SUPO`/`SOPT`/`SMNU` magics appear as strings; none of
those files exist in this copy.

## Execution

Recorded from static evidence only:

1. `game.exe` reads `game.ini` with `GetPrivateProfileStringW`/
   `GetPrivateProfileIntW` (keys `HighPerf`, `WindowMode`,
   `HardwareAcceleration`, `HardwareFullScreen`, `GamePadDInput`,
   `NonActiveMusicPlay`, `ResourceErrorNotify`, `ScriptErrorTerminate`,
   `NonActiveAnimationPlay`, `ConfirmGameExit`, `MemoryErrorNotify`; this copy's
   `game.ini` carries Simplified-Chinese comments and UTF-8 without BOM).
2. It then opens `system.dat`, `data.dts`, `runtime.rts` and the language files;
   the four container magics `SDTS`/`SRTS`/`SDAT`/`ISRPG` appear as UTF-16
   literals in `.rdata` and are compared with SSE 8-byte moves in `.text`
   (`0x45C748` reads `[0x4E25BC]`, the `SDTS` literal; `0x4919AA` reads the same
   address again from a second loader path).
3. Scripts are handed to the Windows Script Host: `CoCreateInstance` with the
   recorded JScript CLSID, the prelude functions installed as globals, and the
   type-library object published as `root`. Script errors are formatted with
   `%s Line %u: %s %s` and `<PATH>`/`<LINE>` tokens.
4. The event layer drives script classes: each event command is a JS object
   derived from `BaseEventCommand` with `enterEventCommandCycle` and
   `moveEventCommandCycle`; the native side calls the 27 `ScriptCall_*` globals
   (`Initialize`, `Enter`, `Move`, `Draw`, `Setup`, `Backup`, `Retry`, `Load`,
   `Save`, `Reset`, `DebugAction`, `CheckDebugAction`, `CheckInput`,
   `GetWeapon`, `CheckItem`, `isItemReused`, `GetUnitAttackRange`,
   `GetUnitMoveCource`, `GetSimulationFilterFlag`, `GetMoveCostArray`,
   `AppearEventUnit`, `TurnEnd`, `DisableTurnSkip`, `CheckGameAcceleration`,
   `NewCustomRenderer`, `GetFriendDirectoryName`, `EraseMessage`).
5. Event "execute code" commands evaluate JS through `sys_executeCode` /
   `sys_isCondition` (`eval`); the title's plugin scripts document exactly this
   usage. This game's 255 scripts contain no `eval`, `new Function`,
   `ActiveXObject` or `WScript` use of their own.
6. Arguments and results cross as `IDispatch`/VARIANT values; `oleaut32` is
   imported by ordinal only, and `root.*` returns opaque handles
   (`createResourceHandle`, `createStateInvocation`) that other members consume.
   Return shapes and pending/waits were not observed.

## Shared services

| Shared capability | Used for | Boundary kept in the adapter |
| --- | --- | --- |
| Script host (`crysirror-script-js`, ADR 0005) | Not usable as this engine's host | Its `Context` is private, its natives are internal and its hook set is fixed, so `root`/`ScriptCall_*`/`sys_*` cannot be expressed through it. The adapter builds its own context on the same workspace-pinned `boa_engine` (06.4), exactly as `crysirror-tyrano` and `crysirror-cocos2d` do. |
| `crysirror_core::service::{HostServices, FileSystem}` | The answers behind `root.*` | Member dispatch stays adapter-side; the host only supplies drawing, audio, input, files and the clock. |
| `crysirror_image::{ImageDecoder, DecoderRegistry}` | `runtime.rts` PNG/JPEG pool and the 19 `data.dts` PNGs | Decode only; frame composition stays engine-side. |
| `crysirror_audio` (Ogg Vorbis/Opus path) | 1,424 Ogg streams; 3 MP3 streams are a codec gap | Channel/cue policy stays native. |
| `crysirror_text` / GlyphRun / retained UI | Message windows, menus, 320×1408 palette atlas resources | Glyph layout only; window placement is data-driven. |
| `crysirror_resource` archives/mounts | `data.dts` and `runtime.rts` as scoped readers | Mount order and record addressing stay native. |
| Client Save mount | `save%02d.sav`, `interruption.sav` | Native container only; nothing read or written yet. |

## Adapter API table

The port itself: what the player calls, what it answers with and what stays open.
A row that says *not observed* has fixtures but no run on a copy.

| Native API | Purpose | Profile | CrySirror API | Connected behaviour | Remaining gap |
| --- | --- | --- | --- | --- | --- |
| `registry:link` | Make engine id `srpgstudio` selectable | `srpg-exe-1.316` | `crysirror_srpgstudio::adapter::register`, called from `crysirror_launch::core::adapter_registry` | Linked at player start-up; a duplicate link is refused | — |
| `detect:containers` | Recognise an installed copy | `srpg-dts-v1` + `srpg-rts-v10` | `crysirror_launch::detect::srpgstudio::detect` | Source implemented, release compiled; not observed on a copy | A copy served over `smb://`/`nfs://` is refused: the container handle is a local file |
| `config:port` | Name the copy and its game area | — | `adapter::Config` (`game_dir`, `screen`, optional `language`), unknown fields rejected | Five invalid shapes refused by name | `language` is validated and then unused until the text tables are read |
| `boot:store` | Open `data.dts` and walk its store run | `srpg-dts-v1` | `archive::sdts::{read_header, read_store_run}` in boot phase 1 | Observed on the retail copy: 274 records, exact end alignment | Bulk records are not turned into game data |
| `boot:scripts` | Evaluate every `.js` unit in definition order | `srpg-script-store-v1` | `script_js::Js` on the pinned `boa_engine`, boot phase 2 | Observed: 255 units, 254 evaluated, one named invalid unit | The JScript/ES3 edges the store needs are recorded under 06.4, not re-verified here |
| `root:surface` | Answer `root.<member>` calls | `srpg-js-host` | `host_api::ROOT_MEMBERS` with `host_api::call_root`, published by `script_js::Js` | 98 exercised rows: 93 are `Handled`; 5 rows answer by named refusal (`Status::Open`) | The five `getDataEditor`/`getGlobalCustomRenderer`/`getObjectGenerator`/`getResourceProfiler`/`getVideoManager` rows fail by name |
| `hook:ScriptCall_*` | Call the engine→script hooks | `srpg-js-host` | `host_api::HOOKS` with `host_api::call_hook`, `script_js::Js::call_hook` | 27 rows declared: 25 `Handled`, 2 `OriginalNoop`, no `Open` row; `ScriptCall_Save` and the `Enter`/`Move`/`Draw` frame hooks dispatch from the save and frame paths | Unused hooks are declared and dispatchable but not called by the port |
| `data:section` | Read and decrypt the data section after the store run | `srpg-dts-v1` + `srpg-crypto-dynamic` | `archive::sdts::read_data_section`, `crypto::derive_data_schedule`, `event::DataSection` (boot phase 3) | Observed on the retail copy: 21,919,990 plaintext bytes, the section's first 16 bytes equal `system.dat[8..24]`, leading word 238, loaders at `0x14` | Nothing maps a list to its class, so no list of a copy is addressed |
| `event:records` | Decode a command class's records | `srpg-dts-v1` | `event::{COMMAND_CLASSES, decode_record_list}` | Five classes (`MessageErase` 1, `StillMessage` 3, `MessageScroll` 100, `MessageTitle` 101, `ChoiceShow` 103 prefix) decoded from fixtures; an unread or unknown type fails by name with its id and offset | Type `0` and every id without a read `load` |
| `event:BaseEventCommand` | Enter/move cycle per command | `srpg-script-store-v1` | `event::{EVENT_COMMANDS, Cycle, Machine}` | 32 classes described; `Machine` runs one cycle call per frame over a decoded list, deterministically | Only hand-built lists run: no copy's list is addressable yet |
| `frame:boundary` | Hand the host one frame, then park | — | `adapter::SrpgVm::step` (`BudgetExhausted` → `WaitUntil` → `WaitForInput`) | Observed through the port on the retail copy: boot decrypts the section and reaches `WaitForInput` with `data_section_bytes: 21919990` | No frame is drawn |
| `save:original` | Native save envelope | — | `VmAdapter::{export,import}_original_save`, client `Save` mount | Both directions report `Unsupported` | `save%02d.sav` is unread |
| `media:mp3` | Decode pooled/project MPEG & WAV audio | `srpg-rts-v10` + `srpg-dts-v1` | `media::open_audio` into `crysirror-audio` | Closed 2026-12-12: `crysirror-audio` (`symphonia`) decodes MP3, Ogg, and WAV payloads to PCM | — |
| `root:random` | `root.getRandomNumber` stream | `srpg-js-host` | `adapter::Session::random` | A fixed-seed session stream in `[0, 1)` | Range and seed unestablished |
| `screen:game-area` | Game area the host presents | — | launch plan `canvas` and `Config::screen` | A placeholder value, answered to the script layer | The project's own record is unread |

## Implementation tables

### Native API denominator

Denominator: unknown. Three measured facts bound it, and none of them
is a complete catalogue:

1. There is no native opcode dispatcher to count. `game.exe` contains no
   bytecode loop: the script layer is JavaScript text and the event layer is 32
   JS classes; the only native numeric dispatch evidence is the `no command %d`
   error string, whose table lives in the data side.
2. The declared host surface is the `MyScriptLib` type library (162,616 B). Its
   name records are stored in the MIDL compressed form; a record scan recovered
   125 printable names (81 verb-prefixed), and a whole-file string census
   returns 1,847 printable runs whose suffix-compression artifacts are not fully
   stripped. The exact `FUNCDESC` total is therefore not asserted.
3. The exercised surface is measurable: the 255 scripts name 101 distinct
   `root.*` members by literal scan, 98 of them outside comments and string
   literals (06.4). That is game coverage, not the declared total.

The rows below are a lower bound seeded from this copy. Status vocabulary:
`Handled` (executable source branch exists), `Open` (named refusal kept in the
source), `OriginalNoop` (confirmed empty native entry). Rows become `Handled`
only when the adapter source branch exists.

| Native API id | Purpose | Evidence (RVA / file offset) | Status |
| --- | --- | --- | --- |
| `container:SDTS` | Parse header, group table, stores | `data.dts` `0x00..0x11F`, stores `0x22B9BDC8`/`0x230DF2B6`; [`src/archive/sdts.rs`](../../crates/crysirror-srpgstudio/src/archive/sdts.rs) | Handled |
| `bulk:decryptable` | Recover the per-record transform of the ≈583 MB bulk | `data.dts` `0x120..0x22B9BDC8`, `0x2312DA2E..EOF`; CryptoAPI imports; `system.dat` @`0x08`; [`src/crypto.rs`](../../crates/crysirror-srpgstudio/src/crypto.rs) | Handled: RC4 keyed by `MD5(system.dat[8..24])` (06.2) |
| `container:SRTS` | Parse index and address the media pool | `runtime.rts` `0x00..0x97`; loader VA `0x492E50`, runs at `0x492F20`/`0x492A40`/`0x492BF3`; [`src/archive/srts.rs`](../../crates/crysirror-srpgstudio/src/archive/srts.rs) | Handled |
| `container:SDAT` | Read/ignore the 24-byte system record | `system.dat` `0x00..0x17`; [`src/archive/sdat.rs`](../../crates/crysirror-srpgstudio/src/archive/sdat.rs) | Handled |
| `store:script` | Load a named UTF-16 JavaScript unit | `data.dts` `0x22B9BDC8`, 255 records; [`src/script_js.rs`](../../crates/crysirror-srpgstudio/src/script_js.rs) | Handled: decoded verbatim, evaluated in store order |
| `store:image` | Load a named PNG resource | `data.dts` `0x230DF2B6`, 19 records | Adjudicated `unsupported`: the store run is walked and aligned by `archive::sdts::read_store_run`; named `data.dts` image loading is not a draw path of the port (UI pictures resolve through the project graphics lists to `runtime.rts` pools) |
| `lang:localization` | Load `localization.dat`/`language.dat` tables | `localization.dat` @`0x00`, `language.dat` @`0x00` | Adjudicated `unsupported`: the tables are unread; `Config::language` is validated and unused and strings answer the decoded native text |
| `host:IRootItem.*` | 98 exercised members (06.4 correction; 131 declared) | Type library @`.rsrc` file `0x1457C0`; call sites in every script | `Handled`: 93 rows answer, 5 `Status::Open` rows fail by name |
| `host:executeCode` | Evaluate script text from an event command | `.rdata` prelude `sys_executeCode`, `sys_isCondition`; [`src/script_js.rs`](../../crates/crysirror-srpgstudio/src/script_js.rs) | Handled: `eval_code` plus the prelude helpers; argument contracts unrecorded |
| `hook:ScriptCall_*` | 27 engine→script callbacks listed under Execution | `.rdata` hook names; bodies in `executive\executive-scriptcall.js` and `OT_*` | `Handled`: 27 rows (25 `Handled`, 2 `OriginalNoop`) |
| `event:BaseEventCommand` | Per-command enter/move cycle and parameters | `eventcommand\eventcommand-*.js` (32 classes) | `Handled`: 32 classes described; `event::Machine` runs one cycle call per frame over a decoded list |
| `save:save%02d.sav` | Native save/load slot envelope | `.rdata` `save%02d.sav`/`save%03d.sav`/`interruption.sav` (`0x4DAD38`/`0x4DAD54`/`0x4DAD70`); writer `0x416EC0` / reader `0x4171C0`; 0x28-byte header `SAVS` + project fingerprint + `0x524`; `LoadSaveManager` dispatch below | Handled: the native header plus the port's `PSV1` record over the client's Save mount (`src/save.rs`, 2026-12-12); native body layers are refused by name rather than guessed |

### Opcode catalogue ownership

There is no opcode list to own. The language surface belongs to the shared
script crate: if the adapter adopts `crysirror-script-js`, the JS dialect profile
(Boa today; JScript/ES3 compatibility where the scripts need it) is documented
there, **not** in `crysirror-lua` — this is JavaScript, not Lua, and no Lua
profile applies. What stays in this reference and in `crysirror-srpgstudio` is the
title/version-specific host catalogue (`MyScriptLib`/`IRootItem`), the
`ScriptCall_*` hook set, the event-command classes shipped in this game's
script store, and the container profiles.

## Dynamic dispatch

Lookup is name-based in five separate namespaces; they are not merged:

| Namespace | Shape | Sample | Count |
| --- | --- | --- | ---: |
| Host object members | `root.<name>` resolved through `IDispatch`, CamelCase | `getCurrentSession`, `getMetaSession`, `queryTextUI`, `getEventCommandObject`, `queryCommand`, `getGameAreaWidth`, `getRandomNumber` | 101 exercised |
| Engine→script hooks | Global `ScriptCall_<Name>` functions the native side looks up | `ScriptCall_Initialize`, `ScriptCall_GetUnitMoveCource`, `ScriptCall_CheckGameAcceleration` | 27 |
| Event command classes | Global constructor per command, registered with `defineObject` | `ChoiceShowEventCommand`, `BackgroundChangeEventCommand`, `DamageHitEventCommand` | 32 |
| Script-defined data ids | Author-mode lookup by name; `OT_*` plugins re-wrap globals (`alias12 = ScriptCall_AppearEventUnit`) | Japanese-named root scripts (e.g. the difficulty plugin) | 22 `OT_*` units |
| Record paths | Backslash-separated, UTF-16, per store | `base\base-top.js`, `CursorEx\cursor.png` | 274 records |

Rules that follow from the evidence:

- `root` is a singleton host object; the scripts never construct a second one.
  `executive\executive-scriptcall.js` notes that `ScriptCall_Initialize` "cannot
  refer to the root", so the hook namespace must be callable without a host
  object bound.
- Event command behaviour is per class, not a numeric switch: any numeric
  command id in the data resolves to a class through the data records, and a
  missing class is a visible error (`no command %d`).
- The `OT_*` and Japanese-named units re-assign engine globals (`var alias12 =
  ScriptCall_AppearEventUnit; ScriptCall_AppearEventUnit = function(unit){…}`),
  so hook registration is late-bound and must keep definition order.
- `data.dts` store paths are per-store namespaces: the same basename may occur in
  two stores, and lookups must not deduplicate by name across stores.

## Key derivation and the record key

Appended 2026-12-05, rewritten 2026-12-06 by task 06.2: the first pass stopped at
"falsified" because it never tested the key that the record payloads actually
use. Everything below is static evidence plus read-only plaintext checks.
`game.exe` and the data files are only read, nothing is executed or emulated, and
nothing under the game root is written. Addresses are virtual addresses (image
base `0x400000`). The Rust mirror is `crates/crysirror-srpgstudio/src/crypto.rs`.

Reproduce: `python3 ~/.pc2android/analysis/srpgstudio-crypto/bulk_stop.py`
(analysis scripts stay outside the repository by design).

### Import slots

`CryptAcquireContextW` `0x4C5018`, `CryptCreateHash` `0x4C5004`,
`CryptHashData` `0x4C500C`, `CryptDeriveKey` `0x4C5008`, `CryptDecrypt`
`0x4C5028`, `CryptEncrypt` `0x4C5000`, `CryptDestroyKey` `0x4C501C`,
`CryptDestroyHash` `0x4C5010`, `CryptReleaseContext` `0x4C5020`.

### Chain, with call sites

| Step | Address | Operands |
| --- | --- | --- |
| `CryptAcquireContextW` | `0x4912D0` (again at `0x45DC02`, `0x496B26`) | `prov = 1` (`PROV_RSA_FULL`), `flags = 0xF0000000` (`CRYPT_VERIFYCONTEXT`) |
| key from a wide string | `0x4912F0` | `CryptCreateHash(CALG_MD5 = 0x8003)` `0x49133D`, `CryptHashData(s, lstrlenW(s))` `0x491352`, derive `0x491371` |
| key from a 16-byte buffer | `0x491390` | same shape, `CryptHashData(buf, 0x10)` `0x4913E3`, derive `0x491402` |
| `CryptDeriveKey` | `0x491371`, `0x491402` | `Algid = 0x6801` (`CALG_RC4`) when the selector is `-1`, else `0x6602` (`CALG_RC2`) (`0x491358`..`0x49136C`); `dwFlags = 0` |
| `CryptDecrypt` | `0x4915F1`, `0x49164B`, `0x4916E9` | `hHash = 0`, `Final = TRUE`, `dwFlags = 0`: one call per buffer, in place, no per-record counter |

`lstrlenW` returns UTF-16 characters while `CryptHashData` takes a byte count, so
the string path hashes only the first half of a wide literal; with
`dwFlags = 0` the MD5 digest is the 128-bit key.

### Key 1: whole-file envelopes (`_dummy`, RC2)

`_dummy` (`0x4E2650`) reaches the string path from `0x495A30` (provider default),
`0x495B77` (selector `0`) and `0x495C4E` (selector `2`). The latter two also mask
the first 16 stored bytes with the `xorps` constants at `0x495B3C`
(`5494c158f44c921bade09e3a49d1c992`) and `0x495C10` (byte 12 = `48`).

`environment.evs` (344 B) decrypts under `key = MD5(5f 00 64 00 75 00) =
5d18c0f6b9d2b5f0decc1c54cac30428`, RC2-CBC, all-zero IV, PKCS#7, mask above:

```text
5355504f 24050000 00000000 07000000  SUPO, tag 0x524, 0, 7
b70ad216c0ac8360c78bc3c3ca238425      == system.dat[8..24]
...
{"isInitialStartup":false}            UTF-16 JSON
```

`environment.evs`, `language.dat` and `localization.dat` load through that helper.

### Key 2: `data.dts` record payloads (`system.dat` body, RC4)

`0x495CB0` builds a key with selector `-1` (`CALG_RC4`) from the 16 bytes at
`[0x503270]`, caches it at `0x510570`, and decrypts the buffer through the
`CryptDecrypt` wrapper. It is called from the media loaders (`0x406DE0`,
`0x41176D`, `0x495DB7`), i.e. the record path; the record parser itself never
touches the provider.

The material is the body of `system.dat` (`SDAT` + `u32` version + 16 B): the
loader at `0x45D060` reads the file through `0x496D00`, checks the `SDAT` magic
and compares the 16-byte body with an in-binary constant. ⚠️ The instruction that
stores the body into `[0x503270][0..16]` was not located; the link rests on the
plaintext below, not on that store.

Decrypting with `MD5(system.dat[8..24])` turns every non-empty offset-indexed
group into standard media — all 20 of them in this copy:

| Group | Name sample | Form |
| --- | --- | --- |
| 0 | a portrait record name | PNG; part 0 ends with `IEND` exactly at 2,597 B |
| 1, 13 | a face-graphics record name, `unit_type_a` | PNG |
| 8, 9 | two background record names | JPEG; part 0 ends with `FFD9` at 139,962 B |
| 30, 31 | `am_white`, an effect record name | MPEG-1 Layer III frames (`FFFB`) |
| 32 | `LGBaseFont`, an embedded font record name | font data (`00 01 00 00`, `OTTO`) |

One keystream covers all parts of a record, so the part lengths slice the
plaintext exactly and `read_record` returns the concatenated payload.

### `bulk:decryptable`

`bulk:decryptable` — the ≈583 MB addressed by the 35-entry group table is RC4
under the `system.dat` body. The trailing store run stays plaintext: 274 records
(255 `.js`, 19 `.png`) end exactly at `0x2312DA2E`, which is the `u32` at `0x14`
plus `0xA8`. The ≈20 MB after that point has no header entry, so its form stays
open.

### Correction to the 06.1 reading

The 06.1 paragraph took the recurring 16-byte run for a block-cipher artifact. It
is not: the run sits at payload-relative offset 13 in 25 of the first 40 records
of group 9, whose absolute offsets cover every residue mod 8 (`0`..`7`), so no
8-byte boundary is shared. RC4 restarted per record explains the same bytes as
identical plaintext under one keystream, and the recovered plaintext confirms it.

## The script host

The scripts are JavaScript text handed to the
Windows script engine, so the host question is which engine runs them. The registration
surface uses a self-owned context: `crysirror-script-js`
keeps its `Context` private (`JsHost::context`, `lib.rs:233`), registers natives
only internally (six `__cs_*` entries: `call`, `get`, `set`, `async_start`,
`async_poll`, `async_cancel`), fixes its lifecycle hooks to eight names
(`HOOKS`, `lib.rs:221`), caps a host at 256 pending units (`lib.rs:476`) and each
unit at `crysirror_author::MAX_SOURCE_BYTES` (1 MiB), so `root`, `sys_*` and the
27 `ScriptCall_*` names cannot be expressed through it. The adapter therefore
depends on the workspace-pinned `boa_engine = "=0.21.1"` (`Cargo.lock` carries a
single `boa_engine`) and builds its own `Context`, the pattern
`crysirror-tyrano/src/js.rs` and `crysirror-cocos2d/src/js/mod.rs` already use.
The Rust mirror is `crates/crysirror-srpgstudio/src/script_js.rs`; no shared crate
changed.

### The engine's prelude

`game.exe` embeds its prelude as one UTF-16LE text run at file offsets
`0xDBF80..0xDC608` (836 characters), followed by the hook name table. Four
helpers are published as globals before any game unit:

| Helper | Contract as the engine implements it |
| --- | --- |
| `sys_getObjectFromString` | Evaluates the argument as an expression (`new Function("return " + argument)`) and returns the value |
| `sys_isCondition` | Evaluates the argument with `eval` and returns the value (callers use it as a condition) |
| `sys_executeCode` | Evaluates the argument with `eval` and returns the value; this is the event "execute code" path |
| `sys_inputArray` | Walks an object graph; each string-valued leaf takes the next element of the value array, sharing one counter stored on `array.index`, recursing into object leaves |

The same run also installs `WScript = {}` and replaces `ActiveXObject` with a shim
that only constructs XMLHTTP objects. Those are platform escapes, not script
semantics: this host does not install them, and the 255 units never name them
(0 uses of `ActiveXObject`, `WScript`, `uneval` or `@cc_on`). Event code that did
would fail by name instead of silently returning an object.

`defineObject` is **not** an engine helper (`game.exe` has 0 occurrences of the
name): `base\base-top.js` defines it as `F.prototype = base; new F()` plus a
`for in` copy of every further argument's enumerable properties, and every
`defineObject` call in the store resolves to that global. The host presets an
equivalent helper so text evaluated before that unit (event code) derives objects
the same way; the store's own unit then replaces it, and a unit that runs after
it sees its definition (asserted in
`srpg_js_loads_all_script_units_in_definition_order`).

### Dialect differences

One row per measured difference between JScript 5.8 plus that prelude and
`boa_engine` 0.21.1. The same table is `script_js::DIALECT` in the crate.

| Feature | Original engine | Boa 0.21.1 | Handling here | Measured in this copy |
| --- | --- | --- | --- | --- |
| `Array.prototype.indexOf` | Absent from the ES3 core; `base\base-top.js` installs a `for in` shim behind `if (!Array.indexOf)` | Present (ES5) | None: the guard makes both branches agree | 8 call sites, 1 guard |
| `forEach`, `map`, `filter`, `Object.keys`, `JSON`, `String.prototype.trim` | Absent | Present | None needed: never called | 0 uses each |
| `parseInt` radix | ES3: a leading zero is octal, so `parseInt('08')` is 0 | ES5: decimal, 8 | Boa's reading kept; no call passes a leading-zero string | 38 calls, 0 leading-zero literals |
| Script mode | ES3 grammar; `class`/`let` usable as names | Sloppy by default, but both words are reserved | Units run sloppy; neither word is used as a name | 51/2 occurrences, all in comments or strings |
| Regular expression literals | ES3 expressions | ES2015+ expressions | None: only ES3 syntax occurs | 61 literals |
| `try`/`catch` | JScript 5 supports it | Supported | None | 6 blocks |
| `switch`, labelled `break` | Supported | Supported | None | 47 switches, 96 labels |
| Getter/setter literals | Absent | Present | None needed: plain `function` members only | 0 uses |
| Trailing comma in an object or array literal | ES3 grammar disallows it, JScript tolerated it | Tolerated | None | 0 in code (8 textual matches sit in comments) |
| JScript conditional compilation (`@cc_on`) | Accepted | Absent | Not installed; a unit using it fails at load with its unit name | 0 uses |
| `ActiveXObject`, `WScript`, `uneval` | Prelude shims, listed beside the `sys_*` table | Absent | Not installed | 0 uses |
| `eval`, `new Function` | Prelude only | Supported | Prelude keeps the contract; `eval_code` is the event-code entry | 0 uses inside the units |
| Line endings | CRLF | CRLF and LF | None: units are decoded verbatim, never re-encoded | 107,416 CRLF pairs |

### Counts and one invalid unit

| Measure | Value | Instrument |
| --- | ---: | --- |
| `.js` records | 255 | store walk |
| Units that evaluate | 254 | `Js::load_store`, failures recorded per unit |
| `<root>.<name>` strings | 101 | literal scan of the decoded text, comments included |
| `<root>.<name>` accesses | 98 | lexical scan, comments and string literals skipped |
| Members reached outside function bodies | 0 | same scan; nothing calls `root` while loading |
| `ScriptCall_*` names in `game.exe` | 27 | UTF-16LE literal scan of the image |
| `ScriptCall_*` names the store defines | 26 | unit scan; `ScriptCall_Save` is engine-only |

The single failure is a generated unit-list script (unit 219 of 255): line 673 reads
`var i、unit, dataList;`, an ideographic comma where a separator belongs. No
ECMAScript grammar accepts it, so the unit cannot load in the original engine
either; this copy sets `ScriptErrorTerminate=0` in `game.ini`, the engine formats
script errors as `%s Line %u: %s %s` and continues, and the 36 units after it in
store order define and evaluate. The loader reports `(unit, error)` per unit and
keeps going for the same reason: a broken plugin disables itself, not the game.

## The data section after the store run

Appended 2026-12-06 by task 06.7. `game.exe` and the data files are only read;
nothing is executed and nothing under the game root is written. Addresses are
virtual addresses (image base `0x400000`). The read-only probes live outside the
repository (`~/.pc2android/analysis/srpgstudio-scenario/`), as the design's
"static analysis scripts stay outside the repository" ruling requires.

The ≈21.9 MB that 06.2 left as "no header entry, so its form stays open" is the
game's own data. It decrypts as one RC4 buffer and carries the project's records:
default data names, scenario text, and one record list per data class.

### Where it sits and how the loader reaches it

| Step | Evidence | Reading |
| --- | --- | --- |
| Store-run pointer | `0x45C9A2`..`0x45C9AD` | `reader+0x1C = mapped base + 0xA8 + group[34]`; the 35th header entry addresses the plaintext store run |
| Region length | `0x45CD04`..`0x45CD18` | `filesize - header[0x14] - 0xA8`: `reader+0x44` is the `GetFileSize` result (`0x45C93D`), `reader+0x60` is header `0x14` (the header copy starts at `reader+0x4C`) |
| Decision to read it | `0x45CBC8`..`0x45CBD4`, `0x45CBF7` | The section is mapped when `(flags & 0x10) != 0 || version == 1`; the length is the value above. This copy is version 1 and its flag word is `0x3F` |
| Long region path | `0x45CBF7`..`0x45CC47`, `0x45CC60` | Aligned second `MapViewOfFile` from `payload_end` to the file end; the same reader object serves the short path |
| Decryption | `0x45CD93`..`0x45CDCA` | The region is copied out and decrypted in place through the provider's `CreateKey(selector = -1, name = "_dynamic")` and `CryptDecrypt`, then the key is destroyed |
| Plaintext hand-off | `0x45CE23`..`0x45CE57` | The first 16 bytes are copied to `[0x503270]`; a `u32` record/class count follows, one more word is skipped when that value is `0xFF`, and the cursor is handed to the per-class loaders |

For this copy: `610,358,052 - 588,437,894 - 168 = 21,919,990 B` (`0x14E78F6`),
i.e. `filesize - 0x2312DA2E`.

`_dynamic` sits at `0x4DC6E4` as a UTF-16LE literal. The provider's string path
hashes `lstrlenW` *characters* as a byte count (06.2), so the key is
`MD5(5f 00 64 00 79 00 6e 00) = 004e8ec9234705fbaeb7452cab2e70e5`. The `_dummy`
envelope key obeys the same rule (`MD5(5f 00 64 00 75 00) = 5d18c0f6…`, 06.2),
which is the cross-check that the rule and not the name is what is being hashed.

### Plaintext self-proof (this copy, read only)

Decrypting `0x2312DA2E..0x24615324` with that key yields:

| Offset | Bytes / value | Reading |
| --- | --- | --- |
| `0x00` | `b70ad216c0ac8360c78bc3c3ca238425` | `system.dat[8..24]` exactly — the material that `MD5`s to the 06.2 record key ✅ |
| `0x10` | `238, 169, 149, 20, 15, 5, 0, 0` | leading record counts, one per data class ⚠️ |
| `0x0A20` | `map_new` | the copy's default map record ✅ |
| `0x0A7C` | `switch_new` | default switch record ✅ |
| `0x0B0E` | `event_new` | default event record ✅ |
| `0x4366` | a scenario message | scenario message text ✅ |
| `0x458C` | the first scenario message text | scenario message text ✅ |

The section is therefore not opaque and not compressed: it is a record stream in
plaintext once the `_dynamic` keystream is removed.

### Record grammar

A class list is `u32 count` followed by `count × { u32 index, <class fields> }`.
`loadDataList` at `0x48F120` reads the count, then per record reads one `u32`
into the object's `+8` (`0x48F18B`..`0x48F199`) and calls the object's vtable slot
2 = `load` (`0x48F19F`). The class is fixed for the whole list; the factory comes
from the class id through `0x45D7C0`.

Command classes are keyed by the *command type*: the script-visible factory at
`0x485690` switches on the type id and builds a per-type object with its own
vtable and its own `load`. Cases read from the switch: `0x01`, `0x02`, `0x03`,
`0x64`..`0x67`, `0xC8`..`0xCC`, `0x12C`..`0x130`, `0x190`..`0x195`,
`0x1F4`..`0x1FF`, `0x3E8`..`0x3EB`, `0x44C`..`0x44F`, `0x4B0`..`0x4B3`,
`0x514`/`0x515`, `0x578`..`0x57C`, `0x5DC`..`0x5E0`, `0x640`..`0x648`, `0x6A5`,
`0x708`. An id outside the cases leaves the factory at `0x486A1B` with the
literal `no command %d` (`0x4E0D44`) — the named failure the port already quotes.

The per-type field order is that class's `load`. Five were read in full:

| Type | Class | `load` | Fields, in read order |
| ---: | --- | --- | --- |
| 1 | `MessageErase` | `0x486B80` | three `u32`, no text |
| 3 | `StillMessage` | `0x486C50` | two `u32`, one more `u32` when `[0x503268] >= 0x40F`, then one text |
| 100 | `MessageScroll` | `0x486A60` | four `u32`, then one text |
| 101 | `MessageTitle` | `0x486AF0` | one text (`+0xC`), three `u32` (`+0x18`/`+0x10`/`+0x14`), then a `0x10`-byte block (`+0x20`) |
| 103 | `ChoiceShow` | `0x486DC0` | see the unit body for the accessor set; the read order starts with two `u32` |

A text field is `u32 byte length` followed by that many UTF-16LE bytes
(`0x48EFD0`: it frees the previous pointer, reads the length, allocates and
copies). `[0x503268]` is the tag from header `0x08` (`0x524` in this copy), so
the third field of type 3 is version-gated, not unconditional.

### The command vocabulary comes from the store

`executive\executive-eventcommandmanager.js` declares `EventCommandType` (68
named ids, `0`..`1701`) and `_getEventCommandContainer`, which maps every id to
its script class or to `null` for the ids the EXE implements alone. ⚠️ No native
copy of the numbering was found in the image, so the numbers are the store's own;
`game.exe` is consistent with them (the factory's case ids are exactly the
store's ids for the classes it builds) but does not print them.

`executive\executive-scriptcall.js` shows the engine's own frame order:
`ScriptCall_Enter(sceneType, commandType)` → enter,
`ScriptCall_Move(sceneType, commandType)` → move, with
`root.getEventCommandType()` deciding enter versus back,
`ScriptCall_Draw(sceneType, layerNumber, commandType)` → draw at
`layerNumber > 1`, and `ScriptCall_CheckInput(reason)` → input detection with
`reason` 0 select, 1 system, 2 start.

### Corrections to earlier readings

- Header `0x10` (`0x3F` here) is not an "unassigned count": it is the flag word
  that selects which section tables the reader parses (`test byte ptr [esi+0x10]`
  against `1`, `2`, `4`, `8`, `0x20` at `0x45CAA5`, `0x45CABB`, `0x45CB1A`,
  `0x45CB5C`, `0x45CB92`).
- The ≈20 MB after the store run is not "open": it is the data section described
  above. 06.2's statement stands only as the record of what was known then.

## The event container and the command object

Appended 2026-12-06 by task 06.9. Same copy (`game.exe` 1.316), same read-only
rule: the image is only read, nothing is executed and nothing under the copy is
written. Addresses are virtual addresses (image base `0x400000`).

### The container: page, command record, type tag

| Step | Evidence | Reading |
| --- | --- | --- |
| Data class of a page | `0x48A760` (page `load`) | one `u32` condition flag at `+0x10`; a nonzero value loads the `0x300`-byte condition structure through `0x48B1D0`; then `loadDataList(0x1F6)` into `+0xC` (`0x48A7A8..0x48A7B2`) |
| Data class of a command record (502) | `0x4856D0` (its `load`) | `+0xC` = command type (`0x4856DB..0x4856E3`); then a `u32` flag word, a text at `+0x20` when `flags >> 16 == 1` (`0x485709`), a `u32` condition at `+0x14` (nonzero → `0x300`-byte structure via `0x48B1D0`), a `u32` into the factory object's `+8` (`0x485762..0x48576B`), then the class's `load` through `call [eax+8]` (`0x485777`) |
| List framing | `0x48F120` (`loadDataList`) | `u32 count`, then per record a `u32` into the object's `+8` (`0x48F18B..0x48F199`) and the object's `load` through vtable slot 2 (`0x48F19F`); the object comes from slot 0 |
| Per-record class | `0x4857E0` (factory) | switches on the type: type `0` is the `test ecx, ecx` branch (`0x4857F3..0x4857F5`), `cmp ecx, 1/2/3` at `0x485847`/`0x4858C0`/`0x485915`; outside every case the literal `no command %d` (`0x4E0D44`, referenced at `0x486A1B`) |
| Event record (pages at `+0x4C`) | `0x489A20` (its `load`) | `+0x20` event type and `+0x5C`; per-type payload; eight bytes at `+0x50`/`+0x54`; `loadDataList(0x1F5)` into `+0x4C` (`0x489FBB..0x489FD6`); name text at `+0x58` (`0x489FDE`); eight bytes at `+0x10`/`+0x14`; event name at `+0x18` (`0x48A003`); tail at `+0x1C` (`0x48A00D`) |

The container is therefore the **per-record type tag** form, not a page index
into per-type lists: a page owns one tagged command list and every record names
its own class. That is what lets one page mix command classes, and it is the
shape `src/event.rs` reads.

### The command object behind `root.getEventCommandObject()`

| Step | Evidence | Reading |
| --- | --- | --- |
| Gate | `0x427900..0x42792b` | unless the top scene record's type (`[0x502FB4]+idx*36+0x56FB8`) is `0x0A`, the handler writes a null out-param and answers `0` |
| Command type | `0x42792b..0x427941` | reads the scene record's `+0x56FC4` (the running command object) and its `+0xC`; a null pointer answers `-1` |
| Wrapper lookup | `0x427941..0x427951`, `0x470DB0` | `[0x503234]+0xC` is the wrapper table: type `0` → slot 0, `0x65` → `+4`, `2` → `+8`, `0x64` → `+0xC`, …; a type with no case answers `0` (null) |
| Table build | `0x46FB80` | allocates the wrappers; the type-0 entry gets vtable `0x4E012C` (`0x46FBC1`), the type-2 entry `0x4E11E8` |
| `MessageShow` wrapper | vtable `0x4E012C`, slots 7..12 = `0x429A30`, `0x429A60`, `0x429A90`, `0x429AC0`, `0x429B30`, `0x429BA0` | `getText` → command `+0xC`; `getTextPosValue` → `+0x10`; `getSpeakerType` → `+0x14`; `getUnit` → null unless the speaker type is `0`, else `+0x20` or `+0x18` through `0x429BD0`; `getNpc` → null unless the speaker type is `1`, else `+0x24` or `+0x18` through `0x429D60`; `getFacialExpressionId` → `+0x1C` |

The accessor offsets are exactly the words `MessageShow`'s `load` writes, which
is the self-proof that the record layout and the wrapper belong together.
`CommandObject` in `src/event.rs` answers those accessors and refuses the unit or
NPC object with its name, because the tables at `+0x18`/`+0x20`/`+0x24` are not
decoded.

### Corrections to 06.7

- The script-visible factory is `0x4857E0`, not `0x485690`. `0x485690` is a
  different constructor (object `+0..+0x20`, vtable `0x4E1944`) and has no
  command switch.
- Type `0` is not a missing case: it is the `test ecx, ecx` branch, and its `load`
  is `0x486A60` — four `u32` at `+0x10`, `+0x14`, `+0x18`, `+0x1C`, then one text
  at `+0xC`. Type `0x64` (`MessageScroll`) has its own vtable (`0x4E1368`) but the
  same `load`.
- Type `2` (`MessageTerop`, `0x486BC0`) reads two `u32`, then three `u32` under
  the `[0x503268] >= 0x40F` gate (`+0x1C`, `+0x20`, `+0x18`), then one text.
  Type `1` (`MessageErase`, `0x486B80`) and type `3` (`StillMessage`,
  `0x486C50`) confirm the earlier readings.

## The title scene and the frame driver

Appended 2026-12-07 by task 06.10. Same copy (`game.exe` 1.316), same read-only
rule. Addresses are virtual addresses (image base `0x400000`).

### The event layer: the third draw

`0x404C60` is not three flat calls: after the layer-0 call at `0x404CD7` it
loops over the scene stack (`0x404DAF..0x404EA1`, record stride `0x24`, count at
`[ebx+0x57120]`) and gives each record layer number `index + 1`:

| Step | Evidence | Reading |
| --- | --- | --- |
| Layer 0 | `0x404CC4..0x404CD7`: `push -1`, `push 0`, `push [ebx+0x56FB8]`, `call 0x46F140` | `ScriptCall_Draw(sceneType, 0, -1)` — the map layer |
| Per-record layer | `0x404DE0..0x404E24`: record type `edi`, command word `esi` (`[+0xC]` of `[+0x56FC4]`, or `-1`), a type jump table (`cmp edi, 9`, `lea eax, [edi-0x14]; cmp eax, 0xC33C`), `push -1`, `push ecx`, `push edi`, `call 0x46F140` | `ScriptCall_Draw(scene, index + 1, command)` — the scene manager layer |
| Event layer gate | `0x404E2F..0x404E3D`: `cmp edi, 0x0A`, `cmp [ebx+0xEF8], 0` | only a record of type `0x0A` (EVENT) with the transient `+0xEF8` flag clear |
| Event layer call | `0x404E3D..0x404E4A`: `push 0`, `push ecx`, `push edi`, `call 0x46F140` | `ScriptCall_Draw(0x0A, index + 1, 0)` — command type **0** (`MessageShow`) |
| Message-stay second call | `0x404E4F..0x4050C3`: the command word is tested against a set (`2`, `3`, `100`..`103`, `0xCB`, `0x1F5`, `0x1FA`, `0x44C`…`0x44F` …, jump tables at `0x4050DC`/`0x4051B0`), then `push esi`, `push [ebp-0x1C]`, `push 0x0A`, `call 0x46F140` at `0x404E83` | `ScriptCall_Draw(0x0A, index + 1, commandType)` — the views that stay drawn while a later command runs |

The script side of the third call is `executive\executive-scriptcall.js`'s
`else` branch: `EventCommandManager.drawEventCommandManagerCycle(commandType)` →
`EventCommandController.drawEventCommandControllerCycle` →
`eventContainer.drawEventCommandCycle()`. For `MessageShow`
(`eventcommand\eventcommand-messageshow.js`) that draws
`this._messageView.drawMessageView()` only while `_messageView` exists — the
enter call builds it — and `MessageView.drawMessageView`
(`utility\utility-messageview.js`) returns early while
`MessageViewControl.isHidden()`.

The port reads this as the frame's third step (`adapter.rs::event_layer`):
when the top scene record is the event scene, one `Machine::step` cycle call
runs (the event move the script container would take), the record is published
as the top scene command and `root.getEventCommandObject()`, and the
`MessageShow` line is drawn through `DrawState` — the record's verbatim text in
the bottom band, white, with the `srpg-default` 16 px face the `TextUI.getFont`
answer already uses, resolved through the host font library at commit. The
window's hidden flag is read from the store's `MessageViewControl` singleton in
the script realm, so a menu that calls `setHidden` is honoured without a second
copy of the flag.

| Port decision | Why |
| --- | --- |
| The event move is the machine's cycle call, not `ScriptCall_Move` | the script `EventCommandManager` container holds `MessageShowEventCommand` objects whose enter builds `FaceView` and reads `getDefaultMessageLayout` (`Handled`); the machine is the port's container |
| The `MessageShow` move answers `CONTINUE` until the select edge | `MessageView.moveMessageView` waits for the player's confirm; the port answers `MOVE_END` on the frame whose action word carries BTN1 (`Machine::step_with_confirm`; superseded the 2026-12-08 "no confirm path" note) |
| The line is drawn by the port, not `FaceView` | the message layout (`project+0x6CC`, `getDefaultMessageLayout` `0x4275E0`) is undecoded; only the placement band is a placeholder, the text is verbatim |
| The event starts when the battle-setup entry returns | the native start is `EventChecker.moveEventChecker` → `event.startEvent()` → `0x46EF50(0x0A, command)`; the map event records are retained as counts only |

What stays open from this layer: the message-stay second call and the windows
of `MessageTerop`/`StillMessage`/`MessageScroll`/`ChoiceShow`, and the
`FaceView`/`MessageLayout` body — all registered under
`event command body`. The confirm path (`moveMessageView`)
landed with the 2026-12-10 title-menu leaf; see the last section.

### The retail title path

Booting the installed copy through `SrpgVm::step` reaches the addressed event
page as before, but the 06.10 frame driver then enters the title scene:
`ScriptCall_Enter(0, -1)` runs the stock dispatcher, whose first step
`SceneManager.enterSceneManagerCycle` → `TitleScene.setSceneData` →
`SceneManager.setEffectAllRange` calls `root.getScreenEffect()`. That row is
`Open`, so the frame stops there by name:

```
srpgstudio: ScriptCall_Enter failed: srpg: ScriptCall_Enter: Error: srpg:
root.getScreenEffect: srpgstudio host_api: root member "getScreenEffect" is
Open
```

The stock title script is not defective; the port has not established the
members the title needs. Tracing the stock units (`scene\scene-title.js`,
`executive\executive-scenemanager.js`, `executive\executive-scriptcall.js`)
gives the order the title reaches them:

| Step | Call | Port state |
| --- | --- | --- |
| Enter | `root.getScreenEffect().setAlpha/setRange` | `Open`; state-only object, no `Visual` variant for the full-screen fade |
| Enter | `root.getMediaManager().setSoundVolume(0)` (via `DemoFlowEntry`) | Handled (`src/audio.rs`, 2026-12-12) |
| Enter | `root.openMap(0)` (via `DemoMapEvent`) | `Open`; the port opens no map |
| Enter | `root.getSceneController().getSceneBackgroundImage(0)` | `Open`; the project scene table is not decoded |
| Enter | `root.getLoadSaveManager().getSaveFileCount()` | `Handled` |
| Enter | `root.getBaseData().getCommandLayoutList(0)` (via `CommandMixer`) | `Open`; the command layout table is not decoded |
| Move | `root.querySoundHandle('titlemusic')` | Handled (`src/sound.rs` + `src/audio.rs`, 2026-12-12: class `0x2BE` table decoded, `titlemusic` is `0x20000` unassigned in this copy) |
| Draw layer 0 | `MapLayer.drawMapLayer` → `root.getCurrentSession()` else `getGraphicsManager().fill(0x0)` | `Open`; with no map the stock layer 0 is a black fill, which has no `Visual` variant |
| Draw layer 1 | `SceneManager.drawSceneManagerCycle` → `_drawBackground`/`_drawLogo`/`_drawScrollbar` → `root.queryUI('gamelogo_frame')`, `root.queryTextUI(...)`, cache `drawParts` | `Open`/named failure; the UI and text UI tables are not decoded and `drawParts` pixel semantics are unread |
| Draw layer 1 | `root.drawAsyncEventData()` (`0x426810`) | `Open`; its handler draws the screen effect and the async event list, neither of which the port models |

### The data-section layout tables

The loaders after `0x45CE5A` fill `[0x503270]` from the section in a fixed order;
the tail of the section (last ~0x10000 bytes of the 21,919,990-byte plaintext)
carries the tables the title needs. Structural probes (read only, outside the
repository) show:

- the graphics-name table holds this copy's runtime picture names (`sheet_sea` at
  section `0x1477f20`, the `!`/`#` scroll prefixes `ScrollBackground` tests);
- the sound table holds display/key pairs (`title BGM`/`titlemusic` at
  `0x1485f64..0x1485f90`, index `1`, followed by `further BGM pairs` etc.);
- the command layout table holds the title command labels (`label_1`
  at `0x1484f6a` and the `the title layout` layout name at `0x14889c8` region);
- the project UI table holds 169 keyed records (`mapcursor`, `command_selectcursor`,
  `gamelogo_frame`, `default_window`, ...; keys at `0x1486b08..` on) with a
  Japanese display name per record, and `root.queryUI` resolves a record's
  picture through `0x48E740` — the record packs `(type, index)` in the words at
  object `+0x18`/`+0x1C` and addresses the project graphics-list array
  (`project + ecx*4 + 0x520`, type-0; `+0x55C`, type-1), whose lists are the
  `loadDataList(0x12E)` class (`0x45CF90`). The per-class `load` field order and
  the picture-index-to-`runtime.rts` record mapping are not decoded.

### The setup surface and the session objects

`present` now runs `ScriptCall_Setup` before the scene reset: the native
start-up calls it at `0x44B486`, the stock `SetupControl.setup`
(`executive\executive-scriptcall.js:9`) sizes the graphics formats and
initialises the singleton controls, and the map layer's `UnitRangePanel`
initializes through `MapLayer.prepareMapLayer` and asks the current session for
a map simulator before any map exists. `root.getCurrentSession` (`0x426660`,
`Status::Handled`) answers that session interface (`0x409F3F`, wrapper vtable
`0x4DEB70`) with no map open: `createMapSimulator` answers the configuration
setters (`disableMapUnit`/`disableTerrain`/`disableRestrictedPass`/
`disableMove` record flags; `startSimulation` fails by name — the cost
computation is not decoded), `getCurrentMapInfo` answers null, and
`drawMapSet`/`drawMapGrid`/`drawUnitSet` consume their native argument shapes;
`drawMapSet` answers `undefined` while map state 0 is clear (`0x403FCE`) and
refuses by name once it is set, `drawMapGrid` refuses for an installed record,
and an empty unit list is the native empty state. The scroll, turn
and unit members of the map scene fail by name. `root.getMaterialManager`
(`0x426620`) answers `createImage` as an opaque image handle (the material
tables are not decoded) and its voice entry points fail by name.
`root.getHpDecoration`/`getSymbolDecoration`/`getIconDecoration`
(`0x426C80`/`0x426CF0`/`0x426D60`) answer the configuration half of the
decoration objects; nothing rasterises because the port presents no map. The
handler texts and the status flip are in `ROOT_MEMBERS`; the counts re-derive
to 57 answered / 41 open.

The retail title path now completes `Setup`, `Enter(0, -1)` and the 16 ms
`Move(sceneType, commandType)` boundaries; the first stock `ScriptCall_Draw`
stops by name at `root.queryUI('gamelogo_frame')` because the project UI table
is not decoded. That is the next blocker for the retail frame; the UI/text UI
record grammar and the picture-index-to-`runtime.rts` mapping stay open
(`root open`, the `queryUI`/`queryTextUI` rows). The synthetic
frame driver in `tests/title.rs` remains the committed behaviour evidence for
the frame driver itself.

## The project-config block

Appended by task 06.11a. Same copy (`game.exe` 1.316), same read-only static
rule. Addresses are virtual addresses (image base `0x400000`). This section
records the write points of the two `root` interfaces' data
(`getConfigInfo`/`getUserExtension`), the gate defaults, and the addressing
boundary the port keeps.

### Where the block is written

| Project offset | Section read | Write point |
| --- | --- | --- |
| `+0x2D8..+0x2EC` | six texts | `0x49437E..0x4943B0`: six `call 0x48EFD0` (`u32` byte length, then that many UTF-16LE bytes); the first three are `getWindowTitle`/`getGameTitle`/`getStaffRollString` |
| `+0x2F0..+0x30F` | 8 `u32` | `0x4943C2..0x4943D1`: two `movups` copies, `0x20` bytes, unconditional |
| `+0x310..+0x32B` | 7 `u32` | `0x4943D5..0x4943F1`: `movups`/`movq`/`mov`, `0x1C` bytes, unconditional |
| `+0x32C..+0x357` | 11 `u32` | `0x4943F5` → `0x474860`: eleven words at `[0x503268] >= 0x418`; otherwise nine words and `+0x350`/`+0x354` default to `0x1E` |
| `+0x368` | 1 `u32` | `0x494403..0x494412`: one word, unconditional, read **before** the battle block |
| `+0x358..+0x367` | 4 `u32` | `0x494416..0x494425`: one `movups`, `0x10` bytes, unconditional |
| `+0x36C..+0x380` | 4 `u32`, one gated, `0x195` list | `0x494429` → `0x4834B0`: four words; one more at `[0x503268] >= 0x43D` (closed branch writes `0`); then `loadDataList(0x195)` |
| `+0x384` | `0x9C4` list | `0x49443B`: `loadDataList(0x9C4)` (`0x47DDF0`, one `u32` per record) |
| `+0x388..+0x42C` | voice text, gated `u32` run | `0x49444A` → `0x483540` |

❓1 of this section's design gate is resolved: the `ConfigInfo` numeric block is
written by 128-bit `movups` copies plus the `0x474860` call, not by
`mov [mem+disp32]` scalar stores, which is why a byte-level scan for
`89/c7 <modrm> disp32`, `8d <modrm> disp32` and `f3 a5` found no writer. The
block is one flat `u32` run, not a bitmap: `isGameOptionOn` tests
`+0x2F0 + idx*4` nonzero (`0x429280`), `getMaxValue` reads `+0x310 + idx*4`
(`0x4291A0`), `getMaxParameter` reads `+0x32C + idx*4` with the (unwritten)
`[0x503080]` override (`0x4291E0`), `getBattleValue` reads `+0x358 + idx*4`
(`0x429240`) and `getResolutionIndex` reads `+0x368` (`0x4292B0`).

### The gate and its defaults

`[0x503268]` is the SDTS header word at `0x08` (`0x524` in this copy).
`0x483540` reads the `UserExtension` run group by group; a closed group is
absent from the section and the native branch writes the default below
("none" = the constructor's zero stands).

| Gate | Words | Project offsets | Closed-branch default |
| --- | --- | --- | --- |
| `0x3EA` | voice text + 4 | `+0x388..+0x398` | no text, no words |
| `0x3EE` | 3 | `+0x39C..+0x3A4` | none |
| `0x3EF` | 1 | `+0x3A8` | none |
| `0x3F0` | 1 | `+0x3AC` | none |
| `0x3F1` | 2 | `+0x3B0`, `+0x3B4` | none |
| `0x3F3` | 1 | `+0x3B8` | none |
| `0x3F9` | 1 | `+0x3BC` | none |
| `0x3FB` | 1 | `+0x3C0` | none |
| `0x3FE` | 3 | `+0x3C4..+0x3CC` | none |
| `0x401` | 3 | `+0x3D0..+0x3D8` | none |
| `0x404` | 1 | `+0x3DC` | none |
| `0x409` | 1 | `+0x3E0` | 0 |
| `0x40F` | 1 | `+0x3E4` | 0 |
| `0x413` | 1 | `+0x3E8` | 1 |
| `0x415` | 1 | `+0x3EC` | none for `+0x3EC`; the closed branch **rewrites `+0x3E8` to 1** |
| `0x418` | 3 | `+0x3F0..+0x3F8` | 1, 0, 0 |
| `0x42B` | 2 | `+0x3FC`, `+0x400` | 100, 100 |
| `0x431` | 3 | `+0x404..+0x40C` | 1, 1, 1 |
| `0x437` | 1 | `+0x410` | 1 |
| `0x43D` | 1 | `+0x414` | 1 |
| `0x441` | 1 | `+0x418` | 0 |
| `0x446` | 1 | `+0x41C` | 0 |
| `0x477` | 1 | `+0x420` | 0 |
| `0x489` | 1 | `+0x424` | 0 |
| `0x4A6` | 1 | `+0x42C` | 1 |
| `0x4D2` | 1 | `+0x428` | 0 |

The last two groups are written out of offset order: `0x4A6` fills `+0x42C`
and `0x4D2` fills `+0x428`, so a reader that fills the run sequentially by gate
order misplaces those two words. The run is 41 words (`+0x38C..=+0x42C`).
`isUserOptionOn` (`0x4293F0`) indexes a 27-entry pointer table over the run:
`+0x390,394,39C,3A8,3B4,3B8,3BC,3C0,3C4,3C8,3CC,3DC,3E0,3E4,3E8,3F0,3F4,
3F8,404,408,40C,410,414,41C,420,3EC,428`.

### Addressing the block

The 0x45CE5A chain walks the whole section from its first byte; in the retail
copy the six window texts sit at `0x148432E` of the 21,919,990-byte plaintext,
after ≈21.4 MB of project cells whose `load` bodies the port does not decode.
The port therefore addresses the block by its own grammar (as it does
for the page list and the command-layout tables): the six texts, the numeric
block, the `0x195`/`0x9C4` lists and the full gated extension run must all
decode, and exactly one candidate may remain. On the retail copy the grammar
with a non-empty first text leaves 8 candidates; adding the editor value
domains (options `0/1`, nonzero bounded max values and max parameters,
`resolution <= 63`, bounded battle values) leaves 2; adding the display-text
rule (no interior NUL, non-empty window title) leaves exactly the real block:

```
grammar + non-empty first text       = 8
+ editor domains                     = 2
+ display texts                      = 1  -> 0x148432E..0x14844E2
```

The second candidate was a run of NUL-only text fields; the first remains a
32-bit-all-ones table. The decode after addressing is exact — each read is the
next write point above, and truncation or an odd text length fails by name
(`project config` records the undecoded prefix and the unnamed
words). The form of the two out-of-order words is visible in `tests/project.rs`:
the `0x4A6` seed lands at `+0x42C` and the `0x4D2` seed at `+0x428`; in the
retail segment those fields hold `0` and `1`.

### What the retail copy carries

`tests/project.rs` (`SRPG_CENSUS_GAME`) decodes the block read-only:

```
project_config_strings=3
user_options=27
project_config_segment=0x148432e
project_config_max_parameters=11
project_config_options=[1, 1, 0, 0, 0, 0, 0, 1]
project_config_resolution=1
```

The six texts are `the title screens` (window and game title, both `0x0E` bytes with
the trailing NUL the loader stores), an empty staff-roll string, one 60-byte
script-config text and two empty texts. Max values are
`999999,999999,20,8,250,200,50`; max parameters
`9999,999×7,99,99,30`; battle values `5,1,40,20`.

### Interface signature note

`DataSection` carries the section bytes, the key copy and the leading word, but
not the SDTS header tag. The decode therefore takes the tag as a second
argument (`decode_project_config(section, tag)`); the adapter has the parsed
header (`SrpgVm::read_data`). The design gate's one-argument sketch omitted
this input.

### The two host objects

`root.getConfigInfo()` and `root.getUserExtension()` answer Boa objects built
fresh from the session's decoded block on every call (no global singleton).
Every declared member is a method; the object's `get` trap refuses a name
outside its interface's table with the interface name, so a typo cannot read
as `undefined`. Index arguments are the script's `long` (Boa numbers are
truncated, as the engine's IDispatch does). `Session::read_data` decodes the
block once with the SDTS header tag; a copy whose block does not decode still
boots, and the two members fail with the decoder's named reason.

`IScriptConfigInfo` (vtable `0x4DEF94`, 15 entries: IUnknown/IDispatch 7 + 8
methods at slots 7..14):

| Slot | Member | Answer |
| ---: | --- | --- |
| 7 | `getWindowTitle()` | text `+0x2D8`, verbatim (stored NUL included) |
| 8 | `getGameTitle()` | text `+0x2DC` |
| 9 | `getStaffRollString()` | text `+0x2E0` |
| 10 | `getMaxValue(idx)` | `+0x310+idx*4`; `idx` outside `0..=6` answers `0` (the native out-of-range branch) |
| 11 | `getMaxParameter(idx)` | `+0x32C+idx*4` (the unwritten `[0x503080]` override table does not change the answer, ❓8); outside `0..=0xA` answers `0` |
| 12 | `getBattleValue(idx)` | `+0x358+idx*4`; outside `0..=3` answers `0` |
| 13 | `isGameOptionOn(idx)` | `+0x2F0+idx*4 != 0`; only `0..=7` is answered — the native read has no bound, so a higher (or negative) index fails by name (❓4) |
| 14 | `getResolutionIndex()` | `+0x368` |

`IScriptUserExtension` (vtable `0x4DF144`, 40 entries: 7 + 33 methods at slots
7..39), all from the decoded extension block:

| Slot | Member | Answer |
| ---: | --- | --- |
| 7 | `getVoiceCategoryName()` | text `+0x388` |
| 8, 9, 10, 11, 12, 14, 15, 16 | `getVoiceExtIndex` / `getCriticalFactor` / `getEffectiveFactor` / `getSupportRange` / `getExperienceRate` / `getDemoMapId` / `getLowExperienceFactor` / `getHighExperienceFactor` | numbers `+0x38C`, `+0x3A0`, `+0x3A4`, `+0x3AC`, `+0x42C`, `+0x3D0`, `+0x3FC`, `+0x400` |
| 13, 18..24, 27..39 | the 21 named boolean getters (`isDemoMapSoundEnabled`, `isMotionGraphicsEnabled`, `isWeaponInfinity`, `isGuestTradeEnabled`, `isFullItemTransportable`, `isFixedExperience`, `isClassLimitEnabled`, `isSkillInvocationBonusEnabled`, `isLeaderGameOver`, `isWeaponLostDisplayable`, `isDropTrophyLinked`, `isAggregationVisible`, `isSkillAnimeEnabled`, `isMessageUnitNameDisplayable`, `isAllyBattleFixed`, `isFullDopingEnabled`, `isWeaponLevelDisplayable`, `isBuildDisplayable`, `isAIDamageZeroAllowed`, `isAIHitZeroAllowed`, `isTurnDamageFinishAllowed`) | `word != 0`, the native `neg`/`sbb` VARIANT_BOOL |
| 17 | `isUserOptionOn(idx)` | `0x4293F0`'s 27-slot table (`+0x390,394,39C,3A8,3B4,3B8,3BC,3C0,3C4,3C8,3CC,3DC,3E0,3E4,3E8,3F0,3F4,3F8,404,408,40C,410,414,41C,420,3EC,428`); outside `0..=0x1A` answers FALSE |
| 25 | `isUnitCommandMovable(id)` | **Open per member**: the `+0x298` linked list is not decoded (❓5); the call fails by name |
| 26 | `isCounterattackAllowed()` | constant TRUE (`0x429680` reads no field) |

The retail caller is `DataConfig.initSingleton` (`singleton\singleton-wrapper.js`),
run from `SetupControl.setup` inside `ScriptCall_Setup`: it reads eight game
options, 27 user options, seven max values, 11 max parameters, four battle
values and the named extension getters. `tests/host_api.rs`
(`SRPG_CENSUS_GAME`) runs that store function against the retail units and the
decoded block read-only and prints `config_info_answers=67`.

## The project UI and text-UI tables

Appended by the title-draw leaf. Same copy (`game.exe` 1.316), same read-only
static rule. Addresses are virtual addresses (image base `0x400000`).

### Where the records are written

`0x45CE5A`'s load chain fills `[0x503270]+0x444` through `+0x460` from eight
class lists (`0x4946A0`: `0x2BC, 0x2BE, 0x2BD, 0x2BF, 0x2C0, 0x2C1, 0x2C2,
0x2C2`). `root.queryUI`'s table is `+0x450` (class `0x2BF`); `root.queryTextUI`'s
is `+0x454` (class `0x2C0`).

| Class | Record size (factory) | Vtable / load | Section record |
| --- | --- | --- | --- |
| `0x2BF` UI | `0x28` (`0x48DB0E`) | `0x4E1458` / `0x481620` | `{id, image, graphics, group, display text, key text}` |
| `0x2C0` text UI | `0x30` (`0x48DB43`) | `0x4E2170` / `0x4816C0` | `{id, font, color, image group, image, option, display text, key text}` |

The generic list loader `0x48F120` reads the table count, then per record the
id (`+0x8`) and calls the class's load. The UI load reads two words into
`+0x18`/`+0x1C`, one into `+0x20`, then the display text (`+0x0C`) and the key
(`+0x10`). The text-UI load reads `+0x14`, `+0x18`, a `+0x20`/`+0x24` pair,
`+0x28`, then the two texts; it byte-swaps the `+0x18` word (R/B swap).

On the retail copy the UI table starts at section `0x1486ADC` (count 30,
records `mapcursor`..`gamelogo_frame`) and the text-UI table at `0x148730E`
(count 42, records `default_window`..). Record ids equal their index.

### How the resolver reads a UI record

`0x4272D0` resolves the key through `0x427140` and calls `0x423CB0` with the
record's `+0x18` (`arg1`), `+0x1C` (`arg2`) and `+0x20` (list group), which
calls `0x48E740`: `arg2 >> 16` selects `project+group*4+0x520` (0) or `+0x55C`
(1), `arg2 & 0xFFFF` indexes that class-`0x12E` list, and any other selector
answers null. `arg1 >> 16` then picks the picture inside the graphics record.
`gamelogo_frame`'s record is `{id 29, image 0, graphics 0x00020000, group 14,
display game-logo}` — selector 2, so the native call answers null and the
title's null branch draws no logo.

`0x427320` answers the interface at text-UI record `+0x2C` (type library
`IScriptInteropTextUI`: `getFont`, `getColor`, `getUIImage`).

## The project graphics lists

Appended by the graphics-list leaf. Same copy (`game.exe` 1.316), same
read-only static rule. Addresses are virtual addresses (image base
`0x400000`). This section closes the class-`0x12E` half of the project-drawing
residual that `project UI` recorded.

### The class and its records

| Piece | Evidence | Reading |
| --- | --- | --- |
| Class `0x12E` factory | `0x48D731`: `push 0x28; call 0x49ADC7; call 0x47DEA0; mov [esi], 0x4E19BC; mov [esi+0x24], 0x64` | record size `0x28`, constructor `0x47DEA0`, final vtable `0x4E19BC` |
| Record load (vtable+8) | `0x47EB80`: word → `+0x10`, text → `+0xC` (`0x48EFD0`), word → `+0x24` | `{id (generic loader `0x48F120`, stored at `+0x8`), kind, name, category}` |
| Category getter (vtable+0x14) | `0x4722D0`: `mov eax, [ecx+0x24]; ret` | the `0x430CF0` name-list index, bounded `<= 0xF` (`0x430D1A`) |
| Picture wrapper | `0x423CB0` → `0x47E320` (per-selector slot list at record `+0x1C`, object `0x463400`, size `0x44`) | width/height from the loaded image (`vtable+0x34`/`+0x38` at `0x423CF4`/`0x423D05`) |

The generic list loader stores the section's per-record id word at `+0x8` and
appends the record in section order; the load then reads `kind` (`+0x10`),
`name` (`+0xC`) and `category` (`+0x24`).

### The two selector arrays and what fills them

`root.queryUI`'s resolver `0x48E740` selects `project + group*4 + 0x520` for
`arg2 >> 16 == 0` and `+0x55C` for `1` (`0x48E75D..0x48E775`), searches the
list by `arg2 & 0xFFFF` with a sign-extended 16-bit key (`movsx` at
`0x48E786`), and asks the found record's vtable+`0x18` (`0x47EC10`) with the
picture selector `arg1 >> 16`. A miss answers null.

- The project constructor `0x45E140` creates **fifteen class-`0x12E` lists per
  selector**: `lea esi, [project+0x55C]`, then per iteration one list into
  `[esi-0x3C]` (`+0x520`) and one into `[esi]` (`+0x55C`) (`0x45E1C1..
  0x45E1EF`). Both arrays therefore exist (the resolver does not
  pointer-check them) and start empty.
- The section loader `0x495250` (called from `0x492220`'s chain at
  `0x4922F1`/`0x49242A`, base `project+0x490`) reads 16×`0x12C`, 2×`0x12D`
  and 15×`0x12E` lists into `+0x490`, `+0x510` and `+0x520`; the older chain
  at `0x45CF90` reads the same 15×`0x12E` run. **Only `+0x520` is filled from
  the section.**
- No writer fills `+0x55C`: the only static references to the displacement are
  the resolver read (`0x48E765`) and the constructor's zero loop (`0x492048`).
  The selector-1 array stays empty for the whole run, so every selector-1
  record answers null natively.
- The retail section (21,919,990-byte plaintext) stores no complete
  fifteen-list class-`0x12E` run: a full two-byte-offset scan accepting
  `{id == index, kind <= 3, non-empty display text, category <= 15}` finds no
  run of fifteen consecutive lists, so the selector-0 arrays are empty too.
  This copy's UI graphics resolve to null everywhere; only a Mod-provided
  graphics store could populate either array.

### The picture-to-`runtime.rts` mapping

The picture wrapper's loader `0x430CF0` resolves a record:

1. category = record `+0x24` (`vtable+0x14`, `0x4722D0`), bounded `<= 0xF`;
2. it indexes `[0x5030B0 + category*4]` — the sixteen name lists built by
   `0x430B30` — and finds the list record whose name (`+0xC`, compared through
   `[0x4C5244]`) equals the graphics record's name (`+0xC`);
3. it builds the fallback file path from `project+0x9A8` (install dir),
   `[0x48ECF0](category)` (the folder-name table at `0x4E0DB0..`) and the
   extension selected by `+0x10`: `0x4E0D60` `png`, `0x4E0D68` `jpg`,
   `0x4E0D70` `bmp`, `0x4E0D78` `mas`;
4. the resource manager loads that image for the wrapper.

The sixteen lists are `runtime.rts`'s set-A pools (`srts.rs`'s 16 slots): the
retail pool carries exactly sixteen slots (`0..=15`) with the section's
picture names (`sheet_outdoor`, `sheet_sea`, `a transition picture`, …), and the graphics records' names
match those record names. So a record maps to `runtime.rts` set-A
`[category]` record `name`, and its division is the picture payload.

### `menu_selectCursor`

The retail UI table (`0x1486ADC`) record is
`{id 3, image 0, graphics 0x00010000, group 10, display menu-cursor,
key menu_selectCursor}`: selector 1, index 0, group 10, picture selector 0.
`0x48E740` reads `project+0x55C + 10*4`, finds the constructor-empty list,
scans no node, and answers null; `0x423CB0` is not reached. The stop the port
reported was its own refusal, not a native picture.

## The input action family

Appended 2026-12-08 by the input-action leaf. Same copy (`game.exe` 1.316),
same read-only rule: the image is only read, nothing is executed and nothing
under the copy is written.

### The handlers and the tables

| Member | Handler | Table | What one entry answers |
| --- | --- | --- | --- |
| `isInputAction(value)` | `0x425CE0` forwards to the device vtable `+0x28` (`0x458600`) and stores `EAX != 0` | action table, 15 dwords at device source `+0x40`; the poll `0x458060` clears it each tick and the pad sources set an entry only on an up->down transition (`0x45827e`, `0x458352`) | a press this tick |
| `isInputState(value)` | `0x425CB0` forwards to `+0x24` | state table (held word) | a held key |
| `isMouseAction(value)` | `0x425600` forwards to `+0x30` (`0x4586e0` reads the backend action table at `+0x58`) | mouse action table; the poll `0x458ae0` clears it each tick, sets index 0 on a movement event (`0x458c54`), 1..=3 from the button events/latches (`0x458b18`) and 4/5 from the wheel sign (`0x458bac`) | a press or the movement event this tick |
| `isMouseState(value)` | `0x4255D0` forwards to `+0x2C` (`0x4586a0` reads the backend state table at `+0x1c`) | mouse state table; 1..=3 from the DirectInput button bits, index 0 and the wheel entries 4/5 latch on the first movement/wheel event until device re-activation (`0x458440` zeroes the table) | a held button or a latched event |

### The id space comes from the store

`singleton\singleton-inputcontrol.js:1` declares `InputType` with twelve ids:
`LEFT`/`UP`/`RIGHT`/`DOWN` `0..=3`, `BTN1`/`BTN2` `4/5`, `BTN3`..`BTN8`
`6..=11` (`NONE -1`, `MOUSE -2` are script-side values). Its wrappers cover
every query shape: `isSelectAction` = `isInputAction(BTN1)` or
`isMouseAction(LEFT)`, `isCancelAction` = `isInputAction(BTN2)` or
`isMouseAction(RIGHT)`, `isOptionAction`/`isOptionAction2` = BTN3/BTN4,
`isLeftPadAction`/`isRightPadAction` = BTN5/BTN6, `isSystemState` =
`isInputState(BTN7)` and `isStartAction` = `isInputAction(BTN8)` behind the
skip gate. `singleton\singleton-mouse.js:1` declares `MouseType` with
`MOV`/`LEFT`/`RIGHT`/`CENTER`/`DOWNWHEEL`/`UPWHEEL` `0..=5`; the scrollbar and
bar controls test `MOV`, `LEFT` and the two wheel entries, and
`MouseControl.moveAutoMouse` runs from `ScriptCall_Move` after the scene move.

### The port's answers

- `isInputAction` reads the running frame's action word: the up->down
  transition against the previous frame's held word (the poll sees the
  transition itself, so a key held across a boundary answers once), the
  frame's `buttons_pressed` and the wheel edges queued since the previous
  frame; ids `0..=5` map onto LEFT/UP/RIGHT/DOWN/ENTER/ESCAPE and
  `BTN3`..`BTN8` read false (the device's id table above index 5 is unread).
- `isInputState` reads `Session.buttons`, the admitted frame's
  `buttons_down`; a key the host never holds answers false, which is the
  query's own meaning.
- `isMouseAction` index 0 answers the pointer delta between admitted steps;
  1..=3 and 4/5 answer the same action word (`DOWNWHEEL` is index 4, `UPWHEEL`
  index 5, the `MouseType` order).
- `isMouseState` 1..=3 answers the held word; 0/4/5 answer latches set on the
  first movement/wheel event. The port has no device re-activation path
  (`0x458440` is never reached), so the latches hold for the session.

## The solid fill and the interactive title

Appended 2026-12-08 by the fill/draw-chain leaf. Same copy (`game.exe` 1.316),
same read-only rule: the image is only read, nothing is executed and nothing
under the copy is written.

### Corrections to 06.10

- `fill`/`fillRange` no longer fail by name: both draw through the shared
  sprite path below. The 06.10 table row "Draw layer 0 … `Open`; … no `Visual`
  variant" and the two "no `Visual` variant" bullets at the end of 06.10 are
  superseded.
- `title surface`, named at the end of 06.10, was never opened
  as an entry. The remaining draw-side gaps are the cache pixel effects under
  `project UI`, and the base-data lists under the new
  `base data lists`.

### The call surface (read from this copy's units)

| Call | Call sites | Reading |
| --- | --- | --- |
| `fill(color)` | `singleton\singleton-currentmap.js:198` (no-map map layer), `scene\scene-title.js:599/832`, `scene\scene-ending.js:174`, `scene\scene-battleresult.js:535`, `attack\attack_realbattle.js:1833/2271` | the whole game area in `color`, opaque; the game area is the value `root.getGameAreaWidth/Height` answer (`Config::screen`) |
| `fillRange(x, y, width, height, color, alpha)` | `utility\utility-object.js:248` (`FadeTransition.drawTransition`), `utility\utility-anime.js:481`, `utility\utility-panel.js:46`, `attack\attack_realbattle.js:2376` (inside a render cache) | one solid rect; `color` is the shared `0xRRGGBB` word, `alpha` 0..=255; `scene-title.js:782`'s own commented-out call confirms the shape |

### How the port draws it

The shared scene model has no solid-fill variant and the adapter adds none.
`fill`/`fillRange` append an `Op::Fill { bounds, color }` to the frame's draw
list; `DrawState::commit` uploads one adapter-owned 1×1 opaque white RGBA PNG
(68-byte constant, `srpgstudio-fill.png`, slot `0x53464C00`) through
`HostServices::upload_encoded_image` on the first fill of the session, keeps
the returned asset path, and submits `Visual::Sprite { asset, bounds,
tint: color }`. The shared sprite path stretches the texel over the bounds and
multiplies it by the tint, so the visible value is the call's colour and alpha
— a composition of shared capabilities, not a second renderer. The upload is
per session, not per frame (the retail transition draws one fill every frame).
The host's decoder answers the size and opacity; a constant that is not the
claimed 1×1 opaque white fails by name instead of tinting an unexpected texel.

Both calls land on the current render target, so a fill inside a cache is
shifted by `cache.draw` like every other operation, and the existing clip rule
still refuses an operation that leaves its cache. A `drawStretchParts` over a
cache whose only content is a fill has no observed call site and stays the
named mixed-content failure.

### The interactive title on the retail copy

Observed through `tests/title.rs::srpg_title_real_copy_enter_draws_the_transition_fill`
(read only). At the time of that test the demo entry was still expected to
enter; it does not on this port: `root.openMap` answers false, so
`DemoFlowEntry` is `NOTENTER` and the title goes straight to `BLACKIN` →
`SELECT` with the scrollbar active (the 2026-12-10 section corrects this).
One press then selects the default entry — `NewGame` while no save exists
(`_setFirstIndex`) — and its black-out runs `FadeTransition.drawTransition` →
`fillRange(0, 0, 640, 480, color, alpha)` every frame through the shared
sprite path:

```
title_enter_frames=91
title_fill_alphas=[0, 10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120, 130, 140, 150, 160, 170, 180, 190, 200, 210, 220, 230, 240, 250]
title_stop=I/O: srpgstudio: ScriptCall_Move failed: srpg: ScriptCall_Move: Error: P2A-sm-move: Error: P2A-ts-move: Error: P2A-sf-enter: TypeError: srpgstudio: BaseData.getDifficultyList is Open; the difficulty data class is not decoded entries=2 ...
```

The step after the fade is `DifficultyFlowEntry._createDifficultyArray`, which
reads `root.getBaseData().getDifficultyList()`. (The quoted stop text predates
the class-201 location below; the current build still refuses by name, now
naming the located class and its open field mapping.) The difficulty data
class is located (below) but its `IScriptDifficulty` field mapping is not
decoded, so the member fails by name
instead of answering an empty list — an empty list would tell the stock flow
there is no difficulty, a value the undecoded table does not establish. The
next layer is that field mapping and `SceneController.initializeMetaSession`.
Erratum (2026-12-08): the record grammar and the wrapper contract are now
decoded and the member answers the empty container; see "The class-201 list
answers empty and the next new-game stop" at the end of this file.

### The difficulty data class

Read statically from the same copy; nothing executed. Addresses are virtual.

| Step | Evidence | Reading |
| --- | --- | --- |
| Interface | type library `IScriptDifficulty` (`MyScriptLib`): `getId`, `getName`, `getDescription`, `getIconResourceHandle`, `getBaseExperience`, `getDifficultyOption`, `getFusionReferenceList`, `isGlobalSwitchOn`, `custom` | the object behind the list exposes nine members |
| Getter | `IScriptBaseData::getDifficultyList` is dispatch vtable `0x003C`; the implementation (base-data vtable `0x4DF1E8`, slot 15) at `0x428530` copies cell `+0x3C` with AddRef | the list is the base-data collection's cell `+0x3C` |
| Loader | the section walker `0x45CE5A` calls `0x494160` with `ecx = [0x503270]+0x1F8` (`0x45CE7F..0x45CE85`); that loader runs `loadDataList(0xC9)` into `[ebx+0x3C]` (`0x494287..0x494291`) | the difficulty data class is **201 (`0xC9`)** |
| Record class | factory case `0xC9` (`0x48CCA2`) builds a `0x18`-byte record with vtable `0x4E1548`; its `load` (`0x47B960`) reads one text (`0x48EFD0`) into `+0x10`, then `loadDataList(0xCA)` into `+0xC` | a difficulty record is `{index, text, sub-list 0xCA}` |
| Sub-record | class `0xCA` (`0x47B9E0`): one `u32` at `+0xC`, a `0x30`-byte field block (`0x28` below header `0x418`), a structure through `0x4747C0` at `+0x40`, and a class-`0x9C6` list at `+0x70` | the sub-list is not a plain id table |

This establishes the class id, the loader call and the record prefix. It does
not establish how `IScriptDifficulty`'s name/description/icon/base-experience/
option/switch members map onto the record and its sub-list, nor the section
address of the class-201 list, so `getDifficultyList` keeps failing by name
rather than answering an empty or guessed list.

## The difficulty wrapper contract

Appended by the difficulty-wrapper leaf. Same copy (`game.exe` 1.316), same
read-only static rule. Addresses are virtual addresses (image base `0x400000`).
This section closes the `IScriptDifficulty` half of the class-201 debt; the
list's section address stays open.

### The script wrapper

The wrapper class behind `list.getData(i)` for a class-201 list is
`CScriptDifficulty`: QueryInterface at `0x465FE0` matches the `IScriptDifficulty`
IID `{878AF25A-DAA3-40E5-B20A-16E6B023377C}` (copy at `0x4E35AC`), AddRef is
`0x45F610`, Release `0x4660A0`, and the member slots start at vtable `0x1C`
(`0x4E0064`). The wrapper keeps its source object at `+4`; the source is the
record the boot pass wrapped, not the list container.

| Member | Slot body | Source |
| --- | --- | --- |
| `getId` | `0x42BB90` — `[source+0x8]` | the record index `loadDataList` stores |
| `getName` | `0x432290` | localization on (`[0x5102D0] != 0`): `SysAllocString(*(source+0x18))`; off: dictionary `[0x503364]` looked up by `source+0x8`, empty constant `0x4CA430` when unset or missing |
| `getDescription` | `0x432320` | same pattern at `+0x1C` |
| `getIconResourceHandle` | `0x42D9E0` | reads `+0x2?` through the handle wrapper (not read line-by-line) |
| `getBaseExperience` | `0x42FD90` — `[source+0x20]` | one stored word |
| `getDifficultyOption` | `0x42DB10` — `[source+0x24]` | one stored word (`DifficultyFlag` bitmask) |
| `getFusionReferenceList` | `0x4323B0` — `[source+0x3C]`, AddRef'd when non-null | a list object |
| `isGlobalSwitchOn` | `0x4323E0` — `0x423FA0([source+0x2C])`, `neg/sbb` to VARIANT_BOOL | the global-switch query for the stored switch id |
| `custom` | `0x432410` — `[source+0x38]`, AddRef'd when non-null | a custom object |

The generic list wrapper (`CScriptDataList`, vtable `0x4DF424`) answers
`getData` at `0x438920`: it walks the container's linked nodes, bounds the index
by the node count and answers null out of range. The per-class item factory it
calls (`0x438B50`) reads the container's class id at `+8`; case `0xC9`
(`0x438DA1`) answers the script object cached at `record+0x14`, so every
class-201 record carries its prebuilt script object and the getters above read
the wrapped source through that cache.

### The class-201 list is not located

The class-201 grammar is fixed (record loader `0x47B960`: index, one text, one
`loadDataList(0xCA)` sub-list; sub-list load `0x47B9E0`: index, one word, a
`0x30`-byte block, a second `0x30`-byte block through `0x4747C0`, one
`loadDataList(0x9C6)` id list). Structural scans of the 21,919,990-byte retail
section for that grammar (full-name and empty-name variants, every byte offset)
find no matching record run; the only consistent shape is an empty list. The
walker order before it (`0xCF`, ten `0xD0`, `0x196`, `0xC9`, `0xCE`, `0xC8`,
`0xCC`, ...) is not decoded, so no boundary anchors the class-201 cell.
`getCount` of an empty container answers 0 and `getData(0)` answers null; the
stock `DifficultyFlowEntry` tolerates that (`_isDifficultyEnabled` is false,
`_startSession(0)` passes null to `initializeMetaSession`), but the copy's list
length is not established by this evidence, so the port does not answer 0.

## The class-201 list answers empty and the next new-game stop

Appended by the scene-table leaf (the batch after the difficulty-wrapper leaf).
Same copy (`game.exe` 1.316), same read-only static rule. Addresses are virtual
addresses (image base `0x400000`). This section turns the located-but-unplaced
class-201 list into an answer and records the next stop of the retail
`NewGame` chain.

### The class-201 grammar, completed

| Step | Evidence | Reading |
| --- | --- | --- |
| Record | `0x47B960` (`0xC9` load) | one text through `0x48EFD0` (a `u32` byte length; `0` stores null, otherwise that many UTF-16LE bytes), then `loadDataList(0xCA)` |
| Sub-record | `0x47B9E0` (`0xCA` load) at tag `0x524` | one word at `+0xC`; a `0x30`-byte block at `+0x10..+0x3C`; the fixed `0x30`-byte `0x4747C0` block at `+0x40..+0x6F` (tag `>= 0x4F9` is a plain copy; the closed `0x418` branch normalises a stored `3` to `4` in its twelve words); one class-`0x9C6` list at `+0x70` |
| Id list | `0x47DDF0` (`0x9C6` load, same body as `0x9C4`) | one `u32` per record after the framing index |

With this the whole record is a byte grammar; nothing in the class-201 chain
needs a runtime object.

### The list is empty in this copy

The grammar above was run over every byte offset of the 21,919,990-byte
retail section by the wrapper leaf (empty and non-empty names; the strict
form additionally requires the nested `0xCA` records to parse). No class-201
record run matches; the permissive form (empty names, empty sub-lists) only
matches chance shapes, and this batch's re-check found nothing stronger. The
only consistent shape is an empty container. The list's byte address
remains unidentified because the stream around it is not decoded end to end:
the base-data prefix — classes `0..5`, `0x64` twice, `0xCF`, ten `0xD0`,
`0x196`, the cells before `+0x3C` in `0x494160` — has record loads that are
unread, and the suffix between the list and the project texts still has unread
pieces (the `0xE2` tail through `0x483F60` is unread). So no boundary anchors
the cell.

### Behaviour: `getDifficultyList` answers the empty container

- `getCount` answers 0; `getData(i)` and `getDataFromId(i)` answer null (the
  generic list wrapper `0x438920` bounds by the node count, and an empty
  container has none).
- `getCollectionData`, `getCollectionDataFromId` and `exchangeUnit` still fail
  by name: their bodies are unread and the stock flow does not reach them.
- Stock flow (`scene\scene-title.js:663`): count 0 skips the loop, then
  `list.getData(0)` answers null, so `_difficultyArray` is `[null]`;
  `_isDifficultyEnabled` is false and `_startSession(0)` passes null on.

### The new stop sequence (retail title, `NewGame`)

1. `getDifficultyList().getCount()` — **answered** this batch (empty container).
2. `list.getData(0)` — answered null this batch; the array holds the null.
3. `root.getSceneController().initializeMetaSession(null)` — **new stop**: the
   row fails by name (the session tables behind
   it are unread).

Evidence classes: 1 and 2 are proven (loader decode plus the synthetic test
below); 3 is unproven.

### The tables `0x494460` loads before the project block

The call before the project texts (`0x49436F` → `0x494460`) reads, at this
copy's tag `0x524`. Its `this` is the **`+0x1F8` sub-block** (`0x45CE7F` loads
`[0x503270]+0x1F8` into `ecx`), so the cells below are sub-block relative: add
`0x1F8` for the project offset (the `+0xA0` row is project `+0x298`, not the
map list at project `+0xA0`).

| Sub-block cell | Project offset | Class | Grammar (record) |
| --- | --- | --- | --- |
| `+0x7C..+0x90`, six cells | `+0x274..+0x288` | `0xD4` (`0x482530`) | two words at `+0x10`/`+0x14`, texts at `+0x18`/`+0x1C`, three words at `+0x20`/`+0x24`/`+0x28` |
| `+0x94` | `+0x28C` | `0x196` (`0x47DD70`) | one text at `+0xC` |
| `+0x98`, two cells | `+0x290` | `0xE3` (`0x4822E0`) | one text at `+0xC`; tag `>= 0x505`: one word at `+0x10` |
| `+0xA0` | `+0x298` | `0x9C6` (`0x47DDF0`) | one word per record |
| `+0xA4` | `+0x29C` | `0xDD` (`0x47C0B0`) | text at `+0x20`, two words at `+0x10`/`+0x14`, texts at `+0x18`/`+0x1C` |

Gate shapes: six `0xD4` cells at tag `>= 0x3F5`, five at `0x3F4`, none below
`0x3F4`; the `0xDD` list at tag `>= 0x41D` (`0xD7` at `+0x23C` from `0x404`
instead); then a `0xDA` list at `+0xA8` and a `0xDB` list at `+0xAC` at tag
`>= 0x418`; a `0x67` list at `+0xB0` at tag `>= 0x441` (two texts); two words
at `+0x240`/`+0x244` at tag `>= 0x446` (closed branch: 2 and 0); ten `0xE2`
lists at `+0xB4..` at tag `>= 0x49F`; a final `0x196` list at `+0xDC`; then the
loader returns to `0x494374`. The `0xE2` record (`0x47C180`) reads a text, two
words, two texts, then `0x47C2F0`: five words, two words, six words, one word
plus a `0x9C6` list, and — when that word's high half is nonzero and the tag
reaches `0x4FD` — a gated sub-structure through `0x483F60`; its tail is not
read. Whether `getSceneBackgroundImage` reads the six `0xD4` lists is not
established (the controller member's own implementation address is unread), so
they are recorded as candidates, not as the scene table; the port keeps the
stock null answer there.

## The title's `initializeMetaSession` and the meta-session difficulty chain

Appended by the meta-session leaf (the batch after the scene-table leaf). Same
copy (`game.exe` 1.316), same read-only static rule. Addresses are virtual
addresses (image base `0x400000`). This section turns the retail
`SceneController.initializeMetaSession` stop into an answer and records the
next stop.

### The interface and its handlers

The type-library name run for `IScriptSceneController` (`.tlb` offset
`0x11628`) lists the members in declaration order, and the wrapper vtable
`0x4DFFA8` implements them at slots 7..22 in the same order: 16 members,
ending with `getSceneBackgroundImage`. The member-0/1 handlers are read below;
the remaining handlers read the scene record (`+0x56FB8` top, `+0x56FB4`
index), the session cells `+0x56FA4`/`+0x56FA8`/`+0x56FAC`, the battle ids
`+0x4F158..+0x4F164` and the event-test cell `+0x5713C`, and their bodies stay
under `scene table`.

| Member | Handler | Reading |
| --- | --- | --- |
| 0 `initializeMetaSession` | `0x438F50` → `0x416360` | this section |
| 1 `newGame` | `0x438F80` → `0x416530` | pushes the rest scene (6) or, after the start-map preparation, the battle-setup scene (3); see below and the point-shop section |
| 2..15 (`getNextMapId` … `getSceneBackgroundImage`) | `0x438FA0..0x4394B0` | named by the type-library order; bodies mostly unread |

### `initializeMetaSession`

1. The handler `0x438F50` reads the base scene record's type at
   `[0x502FB4]+0x56FB8` and returns S_OK without a call when it is not the
   title (0). Only the title runs the body.
2. The body is `0x416360`, called with the difficulty's id (the thunk reads
   `[arg+4]+8`; the `CScriptDifficulty` contract places the id at `+8`). The
   routine stores the id at `[0x502FB4]+4` — the cell
   `MetaSession.getDifficulty` compares against — then rebuilds the
   difficulty-related session list `[0x502FB4]+0x1FC` from the project list
   `[0x503270]+0x384` (each node's `+0xC` is matched against the class-201
   records' `+8` at `[0x503270]+0x1F8`; the created record copies the id to
   `+8` and the matched record's option bits (`+0x24 & 4`) to `+0x184`, then
   `0x41E1D0(..., 2)`), calls `0x416B70` with `[0x503270]+0x36C` on entry,
   clears the vector at `[0x502FB4]+0x571EC` (`0x496A80`), empties the list at
   `[0x502FB4]+0x57140` and zeroes `[0x503178]`. What these cells carry
   script-side is not decoded.

`MetaSession.getDifficulty` (`0x425080`) walks the runtime difficulty records
at `[0x503270]+0x230`; a record whose `+8` equals the stored id is answered as
its cached `+0x34` wrapper (`CScriptDifficulty`), and an unmatched id falls
back to the first record. The stock call on this copy passes the empty
class-201 list's `getData(0)` — null — so the selected id is the null/0 id and
the answer is the record table's first entry; the port answers the stored
selection (null) instead because the runtime record table is not decoded.

### The next stop after the answered call

The stock flow resumes in `ClearPointFlowEntry.enterFlowEntry`
(`scene\scene-title.js:802`): `_isScreenDisplayable` asks
`root.getBaseData().getPointShop()` and `getShopItemArray()` before the
`root.getMetaSession().getDifficulty()` comment at line 963. The point-shop
record table is not decoded, so `BaseData.getPointShop` is the next named stop.

## The title's point shop and `newGame`'s start-map branch

Appended by the point-shop leaf (the batch after the meta-session leaf). Same
copy (`game.exe` 1.316), same read-only static rule. Addresses are virtual
addresses (image base `0x400000`). This section turns the retail
`BaseData.getPointShop` stop into an answer, corrects the `newGame` scene
numbers, and records the last step before the first scene frame.

### The `IScriptBaseData` slot calibration

The base-data wrapper vtable `0x4DF1E8` carries eight entries before the first
declared member: the seven IUnknown/IDispatch slots and one more. Two anchors
fix that offset, so member index = vtable entry − 8:

| Member (type-library run `.rdata 0x151d2c`..) | Entry | Implementation | Cell |
| --- | --- | --- | --- |
| 7 `getDifficultyList` | 15 (`+0x3C`) | `0x428530` | base-data `+0x3C` (class 201) |
| 40 `getPointShop` | 48 | `0x428D60` | the static record `0x5105A0` |
| 41 `getClearPointType` | 49 | `0x428E80` | project `+0x43C` |

The name run lists each member as `[u32 flags][u32 offset][u16 length][u16
hash][name]`, with parameter names marked by flags `0xFFFFFFFF`; the run is
therefore the declaration order. Entry 48 builds `IScriptShopData` (wrapper
vtable `0x4E07EC`), whose entries 8..11 are `getShopItemArray` (`0x43E4D0`),
`getInventoryNumberArray` (`0x43E530`), `getShopLayout` (`0x42D9E0`) and
`isShopDisplayable` (`0x43E590`) — exactly the four names of the interface's own
run (`.rdata 0x1500E5`). Entry 49's project-word read matches a project-wide
enum, not a base-data cell, which is why it is not a fifth list.

### `BaseData.getPointShop` (`0x428D60`) and the empty shop

1. The handler allocates a `0x14`-byte wrapper, sets vtable `0x4E07EC` and
   points it at the static record `0x5105A0`; a guard at `0x5105E0` makes the
   record's construction lazy (`0x47C850`).
2. That record is data class `0xE1`: the class factory case is `0x48D014`
   (`cmp ecx, 0xE1`, `0x40`-byte record, ctor `0x47C850`, vtable `0x4E1F60`),
   and its loader `0x47C8B0` reads one word (`+0x20`), a table text (`+0x24`),
   one word (`+0x28`), a `loadDataList` at `+0x2C` when that word is non-zero,
   a blob (`+0x30`), two words (`+0x10`, `+0x14`), then two blobs (`+0x18`,
   `+0x1C`); `0x48EFD0` is the blob reader (`u32` byte length, then that many
   bytes).
3. The record sits in the zero-filled tail of `.data`: `0x5105A0` is past the
   section's raw end (`0x102600`), so it starts as zeros. Its only writer is
   that ctor, which clears `+0x10..+0x38` and copies project `+0x438` into
   `+0x20` and project `+0x430` into `+0x24` on every call. Nothing writes
   `+0x18` or `+0x1C`.
4. `getShopItemArray` (`0x43E4D0`) and `getInventoryNumberArray` (`0x43E530`)
   convert the record's `+0x18`/`+0x1C` blob through `0x41E940` (class `0x2328`
   when the record is not in the project's shop collection at `+0x730`, `0x2329`
   when it is) and `[0x4C5284]`. With both blobs zero the conversion yields no
   elements, so **both arrays are empty on this copy** — not a placeholder.

What stays open: the blob element conversion itself (class 9000/9001), the
layout wrapper `0x42D9E0` (it reads `+0x10`/`+0x14`), and
`isShopDisplayable` (`0x43E590` looks the record's `+0x20` up in the project
table at `+0x6D4`). `getBonusNumberArray` is not a member of
`IScriptShopData` — it belongs to `IScriptRestShop` (`.rdata 0x1516A4`) — so
`ClearPointFlowEntry._createScreenParam`'s call to it is dead on the point
shop; only `_isScreenDisplayable` is on this path.

### `newGame` (`0x438F80` → `0x416530`)

1. `[0x503270]+0x374` is stored at `[0x502FB4]+0x56FA4`.
2. When `[0x503270]+0x37C` is non-zero: the session mode cell `+0x56FA8` is set
   to 2, `[0x503108]`/`[0x503110]` are reloaded from `[0x50310C]`/`[0x503104]`,
   `+0x571FC` is cleared, the stack resets to one record (`0x449B60`, count 1,
   base type 0, top **6**) and `0x46EF50(6, -1)` runs — `SceneType.REST`.
3. Otherwise the start map is prepared first: `0x418A50` → `0x45A730` looks the
   id up in the project map list at `+0xA0` (nodes keyed by `+8`, their cached
   tables built by `0x480260`/`0x480370`), `0x47F270` allocates the map object
   and `0x418E00` installs it; then the same stack reset with top **3** and
   `0x46EF50(3, -1)` — `SceneType.BATTLESETUP`. The earlier "scene 6 (battle
   setup) or 3" reading is corrected here: 6 is the rest scene.
4. This copy's project config reads `tail_words = [0, 0, 1, 0, 0]`, so `+0x374`
   is 1 and `+0x37C` is 0 — the map branch. The map record table is not
   decoded, so `newGame` stops by name at that preparation, before any scene is
   pushed: the native order prepares the map first, so pushing scene 3 without
   it would present a scene this copy's engine never enters.

## The project map list: `getMapList`, class `0x190`

Appended by the map-list leaf. One retail copy (`game.exe` 1.316, data.dts tag
`0x524`), read-only static evidence; addresses are virtual addresses (image
base `0x400000`).

### Where the list lives

The project loader `0x45CE40` reads the block in one cursor order: 16 bytes into
`project+0x00`, one word, then `0x494CE0` with `ecx = project+0xA0` (`0x45CE5B`)
and `0x495110` with `+0x130`, `0x494160` with `+0x1F8` (the base-data lists and
the config texts), then `+0x6B0` and the cells behind it. `0x494CE0` loads, at
this copy's tag:

| Project cell | Class | Write point |
| --- | --- | --- |
| `+0xA0` | `0x190` | `0x494CF8..0x494CFF`: `push 0x190`; `lea edx,[ebx]`; `call 0x48F120` |
| `+0xA4`, `+0xA8` | `0x384` | `0x494D04..0x494D1D` |
| `+0xAC` | `0x385` | `0x494D38` (tag `>= 0x4FE`) |
| `+0xB0` | `0x1F4` | `0x494D5D` (tag `>= 0x3F9`; below it `0x45D7C0(0x1F4)` builds an empty container) |

`getMapList` is therefore project `+0xA0` — a **`loadDataList` container of
records, not a pointer array**: `0x45D7C0` allocates the `0x30`-byte container
(vtable `0x4E276C`, class id at `+8`, head sentinel at `+4` whose `+8` is `-1`),
`0x48F120` reads a `u32` count and per record a `u32` list index (into the
record's `+8`) followed by the record's loader, and links the records through
their `+4` word. The record is the `0x320`-byte object of factory case
`0x48D7D7` (`cmp ecx,0x190`: `push 0x320`; ctor `0x47F270`; vtable `0x4E1350`),
so every record is one object with the list index at `+8`.

### The record grammar (`0x47FA80`, vtable `0x4E1350` slot 2)

Reads, in this order (tag `0x524`: every gate below passes):

1. `+0x20` width, `+0x24` height, `+0x28` `n`, then `n*8` bytes copied to
   `+0x30`.
2. `+0x2C`, `+0x1E0`, `+0x1C0`, `+0x1C4` — the last one's cursor advance is the
   `0x47FB21..0x47FB2A` block, so there is no extra skipped word.
3. `+0x1C8` (tag `>= 0x406`, else `1`), `+0x1CC`/`+0x1D0` (tag `>= 0x43D`, else
   `0`/`-1`).
4. `+0x1D8`/`+0x1DC`, then `0x38` bytes at `+0x1E8`.
5. `width*height*4` bytes into a fresh array at `+0x220`, and again into
   `+0x224`.
6. Two texts `+0x28C`/`+0x290`, two words `+0x10`/`+0x14`, the **name**
   `+0x18`, the **description** `+0x1C`.
7. Six sub-lists: `0x196` → `+0x280`, `0x196` → `+0x284`, `0xCE` → `+0x260`,
   `0` → `+0x228`, `0` → `+0x230`, and (tag `>= 0x3EE`) `0` → `+0x294` — below
   that gate an empty container through `0x45D7C0`.
8. When `[0x510554]` is set and its `+0x34` is non-zero (an editor session),
   the record copies `+0x22C`..`+0x254` from the sibling `0x45A730(record+8)`.

`0x45A730` is the lookup `newGame` runs: it walks `[0x503270]+0xA0` comparing
each record's `+8` with the requested id, lazily builds the record's `+0x30C`
cache (`0x480260`) and `+0x308` cache (`0x480370`), and hands
`+0x228`/`+0x22C`/`+0x230`/`+0x234`/`+0x254`/`+0x294`/`+0x298` to `0x45C040`.

### The start-map install

`SceneController.newGame` (`0x438F80` → `0x416530`) pushes project `+0x374` (the
start map id; `1` on this copy) and `ecx = session+0x250` into `0x418A50`, which
looks the id up (`0x45A730`), allocates `0x320`, runs the map-object ctor
`0x47F270`, copies the record's id into `+8`, calls the object's first vtable
entry with the record, and copies the object's `+0x228`/`+0x230` into
`session+0x250+0x3C`/`+0x40`. `0x418E00` then installs it, the scene stack
resets with top **3** (`0x449B60`, count 1) and `0x46EF50(3, -1)` enters
`SceneType.BATTLESETUP`.

### The block starts at the section start

The framing walk is the container hand-off, and the port already implements it.
`0x45C6F0` copies the container's `0xA8`-byte header to `reader+0x4C`
(`0x45C84C..0x45C856`), so `reader+0x60` — the cell `0x45CCC0` adds `0xA8` to
for its cursor (`0x45CD04..0x45CD37`) — is header word `+0x14`. On this copy
that word plus `0xA8` is the **first byte of the plaintext section**, and the
remaining length (`0x45CD11`, `[reader+0x44] - [reader+0x60] - 0xA8`) is the
whole section. The project loader then reads, in order:

1. `0x45CE2E..0x45CE34`: 16 bytes into `project+0x00`;
2. `0x45CE3D..0x45CE49`: one leading word (`0xFF` selects one more skipped
   word, `0x45CE4C..0x45CE57`);
3. `0x45CE5A` → `0x494CE0(project+0xA0)` → `0x48F120(0x190, project+0xA0)`
   (`0x494CF8`), the map list.

Steps 1 and 2 are `DataSection`'s key-material copy and leading word, so the
map list's count is at `DataSection::cursor()` (`0x14`, leading word `238`).
The six texts at `0x148432E` are *inside* the same block, which is why the
grammar scan reached them while the list at the block's start was unread.

### The map list, measured

| Fact | Value |
| --- | --- |
| List offset | `0x14` (`DataSection::cursor()`) |
| Declared count | **169** |
| Record 1 | index `149`, `20x15`, `+0x28` count `5` (the sortie-position count), name `map_new`, empty description, sub-lists `3/0/0/1/0/2` |
| Walk reached | `0` records: record 1's six lists end at `0xA9E` and its tail (`0x47FEDC`) is unread — **corrected: 169 of 169**, ending `0xB91FEE` (§"The 169-record walk and the start-map install" below) |

Record 1's own fields decode exactly through the `0x47FA80` order above; its two
`20*15*4` cell arrays occupy `0xAC..0xA0C`, both `+0x28C`/`+0x290` texts are
empty, `+0x10`/`+0x14` are `0`/`0x20000`, the name carries the engine default
`map_new`, the description is empty, and the six counts sit at `0xA30`.
The six sub-lists are **interleaved** — each `0x48F120` call reads its own
count and records (`0x47FD05..0x47FD74`), so the stream is `count, records` six
times, not six counts up front. On the retail copy those six lists are
`3/3/1/0/0/0` and they end at `0xA9E`, where the class-`0` placement lists
(`+0x22C`, `+0x234`, `+0x298`) and the `0x1F4`×6, `0x192`, `0x197` run follows
(`0x47FEDC`) — so `0xA9E` is the measured end of the decoded part of record 1.
`src/map_list.rs` reproduces that decode **and the class-`0` record**; the port
now walks record 1 to its measured end (§"The class-`0` prefix" below). The
class-`0` record (`0x475940`, vtable `0x4E1800` slot 2) reads a `0x50`-byte
block, a `0x28`-byte block, the `0x429`/`0x46B` gated words and two texts before
its own `0x9C6`/`0x1F4`/`0x194`/`0x27010`/`0xD3`/`0x9CC` lists, and `getMapList`
answers the records the walk finished; `newGame` looks start map `1` up in that
same set and names the lookup when the id is not in it.

## The map record's tail: `0x47FEDC` and the record classes it calls

Appended by the map-list tail leaf. Same copy (`game.exe` 1.316, `data.dts` tag
`0x524`), read-only static evidence; addresses are virtual addresses (image base
`0x400000`). The tail's **list run is now read end to end**; the walk still does
not reach record 2, and the open point is named at the end.

### Every record starts with its list index

`0x48F120` stores the record's `u32` list index at `+8` **before** calling the
class's `load` (`0x48F191`..`0x48F19F`), so a record's stream is
`u32 index` then the class fields. The previous round's sub-list and tail counts
were priced without that word; the retail record 1's six-list run (`0xA30`..
`0xA9E`) and its tail are therefore unaffected, but the class-`0` and `0x191`
lists are not: `+0x254` and the class-`0` list inside `0x191` carry one record
each once the index is counted.

### The tail run (`0x47FEDC`, player path)

`0x47FD98`..`0x47FEDC` is the editor branch: it copies `+0x22C`..`+0x304` from
the sibling record `0x45A730(record+8)` when `[0x510554]` is set and its `+0x34`
is non-zero, and a player run jumps straight to `0x47FEDC`. In order:

| # | Class | Cell | Code |
| ---: | ---: | --- | --- |
| 1 | `0` | `+0x22C` | `0x47FEDC`..`0x47FEE6` |
| 2 | `0` | `+0x234` | `0x47FEEB`..`0x47FEF5` |
| 3 | `0` | `+0x298` | `0x47FF09`..`0x47FF13` (tag `>= 0x3EE`; the gate's `jl` arm replaces `+0x294`, not `+0x298`) |
| 4..9 | `0x1F4` ×6 | `+0x238`, `+0x23C`, `+0x240`, `+0x244`, `+0x248`, `+0x24C` | `0x47FF37`..`0x47FF9E` |
| 10 | `0x192` | `+0x250` | `0x47FFA3`..`0x47FFB0` |
| 11 | `0` | `+0x254` | `0x47FFB5`..`0x47FFBF` |
| 12 | — | `+0x258` | one inline word, `0x47FFC4`..`0x47FFDF` |
| 13 | `0x191` | `+0x25C` | `0x47FFCF`..`0x47FFE3` |
| 14 | — | `+0x264` | inline `0x4834B0`, `0x47FFEB`..`0x47FFF2` |
| 15 | `0x197` | `+0x27C` | `0x47FFF7`..`0x480004` |
| 16 | `0xD6` | `+0x288` | `0x480018`..`0x480025` (tag `>= 0x404`) |
| 17 | `0x9C6` | `+0x2A0` | `0x480039`..`0x480059` (tag `>= 0x48A`) |

Entry 17's **count word is also the field source**: `+0x29C` is its low `u16`
(`0x48005C`), and its high `u16`, at tag `>= 0x4FD`, gates the `0x483F60` block
at `+0x2A4` (`0x48005F`..`0x480080`). There is no register-passed class in this
run: every `0x48F120` call pushes an immediate, and the only non-immediate class
in the tail is the container rebuild `0x45D7C0` inside the two `0x3EE` gate arms.

### The inline blocks

| Routine | Reads | Source |
| --- | --- | --- |
| `0x4834B0` (`+0x264`) | four words, one skipped word, tag `>= 0x43D` one word, one `0x195` list | `0x4834BA`..`0x483525` |
| `0x483A10` (`+0xC` of a `0` record) | nine words, one skipped word, tag `>= 0x418` two words = `0x30` bytes — **erratum 2026-12-08: there is no skipped word and the block is `0x2C`** | `0x483A1A`..`0x483AF7` |
| `0x483B50` (`+0xB0` of a `0` record) | one word; **only when it is zero** an `0x2C`-byte block follows (eleven words); non-zero leaves the target zeroed | `0x483B73`..`0x483C84` |
| `0x483F60` (`+0x2A4`) | tag `>= 0x418` `0x30` bytes, then `0x4747C0` copies `0x30` more at tag `>= 0x4F9`, then tag `>= 0x41B` one word | `0x483F60`..`0x484001` |
| `0x48A800` (a `0x300`-byte object) | one **flags** word, then only the bits set read anything (bit 0: one word + one `0x9C6` list, bit 1 …); zero flags read nothing else | `0x48A81B`..`0x48AEAC` |

### The class-`0` record (`0x475940`, vtable `0x4E1800` slot 2)

Player path (`[0x510554]` null), in read order; `C` is the cursor after the
index:

1. `+0x48`, `+0x4C`, `+0x50`, `+0x54` — four words.
2. Skip one word, copy `0x50` bytes from `C+0x10` (the `+0x58` block).
3. Copy `0x28` bytes from `C+0x60`, then skip `0x28`, and read two words
   (`+0x104`/`+0x108`) at `C+0x88`.
4. Skip `8`; `+0xA8`; `+0xAC`; `+0xDC`; `+0xE4`; one skipped word.
5. Tag `>= 0x429` one **`u16`** into `+0xE8` (else `-1`); tag `>= 0x46B` one word
   into `+0xEC` (else `0`). **Erratum 2026-12-08: the `+0xE8` read is two
   bytes, so the cursor leaves the four-byte grid from `C+0xA0` on.**
6. `+0xE0`, then `+0xF0`/`+0xF4`, `+0xF8`/`+0xFC`, `+0x100`, `+0x38`/`+0x3C`
   with the `0x475B41` advances.
7. Two texts `+0x40`/`+0x44`.
8. Ten words: `+0x168`, `+0x16C`, `+0x178`, `+0x17C`, `+0x180`, `+0x184`,
   `+0x18C`, `+0x170`, `+0x174`, `+0x190`, then one skipped word.
9. `0x483A10` at `+0xC`, `0x483B50` at `+0xB0`, a text `+0x134`, one `0x9C6`
   list `+0x144`, then `0xD3` → `+0x148`, `0x9CC` → `+0x150`, `0x9C6` →
   `+0x154`, `0x1F4` → `+0x13C`, `0x194` → `+0x138`, `0x9C6` → `+0x140`.
   **Erratum 2026-12-08: the six lists between `+0x144` and `+0x1F4` are read by
   `0x4760C0` on the player path, not at `0x475C86` (that is the editor arm); the
   player order also carries `0x9D2`, `0xD8`, three more `0x9CC` lists and the
   `+0x198`/`+0x19C`/`+0x1A4` pair. See the class-`0` prefix section.**

The twenty-entry id table and the `0x2710` list at `0x475E80`/`0x475EF8` are
inside the editor arm, so a player run never reads them.

### The sub-record classes

| Class | Load | Reads |
| ---: | --- | --- |
| `0x9C6` | `0x47DDF0` | one word |
| `0xD6` | `0x47DAF0` | one word; tag `>= 0x462` one `0x195` list |
| `0x195` | `0x482120` | two words; tag `>= 0x43D` one word + one `0x9C6` list; tag `>= 0x4F3` one `0x1FE` list |
| `0x197` | `0x47D3C0` | two words |
| `0x191` | `0x482030` | one `0` list |
| `0x192` | `0x482730` | two words + one `0x193` list |
| `0x193` | `0x4827A0` | five words, one skipped word, tag `>= 0x446` one word, two words, and when the second is non-zero one `0x48A800` block (tag `>= 0x432`) |
| `0x194` | `0x482E00` | two words, and when the second is non-zero one `0x48A800` block, then one word |
| `0x1F4` | `0x489A20` | the type word, one word `+0x5C`, the type's body, two words `+0x50`/`+0x54`, one `0x1F5` list `+0x4C`, one text `+0x58`, two words `+0x10`/`+0x14`, the name `+0x18`, the description `+0x1C` |
| `0x1F5` | `0x48A760` | one condition word; when set one `0x48A800` block; one `0x1F6` list `+0xC` |
| `0x1F6` | `0x4856D0` | the type word `+0xC`, one word, a text `+0x20` when that word's high half is `1`, `+0x10` = its low half, one word `+0x14` (when set one `0x48A800` block), one word into the command object's `+8`, then that command class's own `load` (`0x4857E0`) |

`0x1F4` type bodies: type `0` three words into the `+0x24` object, skip one,
`0x14` bytes, the embedded `0xD6` at `+0x38` loading its `0x195` list
(`0x489BDD`), then two words, skip `8` + one word, a counted blob (`u32 n` then
`n` bytes), tag `>= 0x3F7` two words, tag `>= 0x4D2` three words; types `1`,
`4`, `5` no body; type `2` three words, tag `>= 0x3F7` one word, tag `>= 0x42D`
one word; type `3` two words (**erratum 2026-12-08: two, not three**), tag `>= 0x3F6` a text, tag `>= 0x469` a text;
type `6` one word; type `7` tag `>= 0x406` `0x20` bytes; type `9` tag `>= 0x455`
`0x1C` bytes; type `12` one word, `-1` leaves the defaults, otherwise `0x18`
bytes.

### Measured on this copy (record 1, index 149)

| Offset | Fact |
| --- | --- |
| `0xA30` | the six record lists, decoded: `3/3/1/0/0/0`, ending at `0xA9E` |
| `0xA9E` | the tail: three empty class-`0` lists, then the six `0x1F4` counts `0/0/0/1/0/0` |
| `0xAB6` | the one event's list: record at `0xABA`, index `0` |
| `0xABE` | the event's type `4` and its `+0x5C` word `1` |
| `0xAC6` | two zero words, then the page list at `0xACE` (count `1`) |
| `0xAD2` | the page: index `0`, condition `0`, command list at `0xADA` (count `1`) |
| `0xADE` | the command: index `0`, type `0x579`, second word `1`, `+0x14` `0`, object id `0` |
| `0xAF2` | the `0x579` load (`0x486B80`: three words), ending at `0xAFE` |
| `0xAFE` | the event's `+0x58` text (empty), two words `0`/`0x20000` at `0xB02`/`0xB06` |
| `0xB0A` | the event's name `event_new` (`0x0E` bytes at `0xB0E`..`0xB1C`), description empty, event ends `0xB20` |
| `0xB20` | the `0x1F4` lists 5/6 empty; `0x192` `0`; class-`0` `0`; the inline word `0` |
| `0xB34` | `0x191` = 1: one `0` list at `0xB3C` = 1, so one class-`0` record at `0xB40` |
| `0xB54` | the class-`0` record's `0x50`-byte block is the `-1` run `0xB70`..`0xBA4`, its `0x28`-byte block sits at `0xBA4` |

## The class-`0` prefix, re-derived instruction by instruction

Appended by the class-`0` prefix leaf. Same copy (`game.exe` 1.316, `data.dts` tag
`0x524`), read-only static evidence. Three advances in the earlier tables above
were mispriced; this section replaces them. Record 1's class-`0` record now
walks through its `+0x134` script and all nine of its own tail lists, so its
field extent is measured up to `0xED4` and its tail extent up to `0x1058`.

### The prefix, with cursor `C` = the byte after the list index

`0x475940` receives the reader in `ebx`; `[ebx]` is the file base and `[ebx+4]`
the cursor. Two idioms recur and both were misread before: a read that does
**not** advance leaves the cursor on its own word, and the following `add
dword [ebx+4],4` is the step *past that word*, not past a skipped one. The
prefix is therefore fully contiguous.

| Cursor | Field | Code |
| --- | --- | --- |
| `C+0x00`, `+4`, `+8`, `+C` | `+0x48`, `+0x4c`, `+0x50`, `+0x54` | `0x47595b`..`0x47599c` |
| `C+0x10`, `0x50` bytes | `+0x58` | `0x47599f`..`0x4759d2` (the `+4` at `0x4759a4` is the step past `+0x54`) |
| `C+0x60`, `0x28` bytes | `+0x10C` | `0x4759d9`..`0x475a01` |
| `C+0x88`, `+0x8C` | `+0x104`, `+0x108` | `0x475a09`..`0x475a21` |
| `C+0x90` | `+0xa8` | `0x475a27` (the `+8` at `0x475a2c` steps past the two words above) |
| `C+0x94` | `+0xac` | `0x475a3b` |
| `C+0x98` | `+0xdc` | `0x475a4f` |
| `C+0x9C` | `+0xe4` | `0x475a63`..`0x475a77` |
| `C+0xA0`, **2 bytes** | `+0xe8` | `0x475aa4` (`mov ax, word ptr [edx+eax]`) + `0x475aaf` (`add [ebx+4],2`), tag `>= 0x429` |
| `C+0xA2` | `+0xec` | `0x475ac0`, tag `>= 0x46B` |
| `C+0xA6` | `+0xe0` | `0x475ae3` (read, no advance) |
| `C+0xAA`, `+0xAE` | `+0xf0`, `+0xf4` | `0x475af1` |
| `C+0xB2`, `+0xB6` | `+0xf8`, `+0xfc` | `0x475b0f` |
| `C+0xBA` | `+0x100` | `0x475b2d` |
| `C+0xBE`, `+0xC2` | `+0x38`, `+0x3c` | `0x475b41`..`0x475b5e` |
| `C+0xC6` | text `+0x40`, then text `+0x44` | `0x475b62`, `0x475b6c` |
| then `0x28` | ten words `+0x168`..`+0x190` | `0x475b71`..`0x475c37` |
| then `0x2C` | `0x483a10` (`+0xC`) | `0x475c3b` |
| then 4 | the `0x483b50` flag (`+0xB0`) | `0x475c47` |
| then `0x2C` when that flag is zero | eleven words | `0x483be2`..`0x483c84` |
| then | text `+0x134` | `0x475c54` |
| then | one `0x9c6` list `+0x144` | `0x475c66` |
| then | `0x4760c0`, then `0x1f4`/`0x194`/`0x9c6` lists | `0x475e1a`, `0x475e2c`..`0x475e50` |

### The three corrections

1. **`+0xe8` is a 16-bit field.** `0x475aa4` loads `ax` and `0x475aaf` advances
   the cursor by two, so the earlier table's "one word" is wrong and the stream
   is two-byte granular from `C+0xA0` on. This is why the gate "landed two bytes
   off the grid": it does not; the format is `u16` there. `C = 0xB44` puts the
   `+0xe0` word at `0xBEA` — an offset `2 (mod 4)` — exactly as measured.
2. **`0x483a10` consumes `0x2C`, not `0x30`.** Its nine words end at `P+0x24`;
   `0x483a9c`..`0x483aa7` then store `P+0x24` into the cursor and `0x483ac7`
   reads through that same live `ecx`, so the two tag-gated words sit at `P+0x24`
   and `P+0x28`. There is no skipped word in this routine (`P` = entry cursor,
   tag `>= 0x418`; below the tag it is `0x28`).
3. **A player run calls `0x4760c0`.** The `+0xd3`/`+0x9cc`/`+0x9c6` run behind
   `0x475c86` is the *editor* arm and copies from the sibling record
   `0x45c3a0` without touching the stream; the earlier step 9 mixed that arm into
   the player order. `0x4760c0` instead reads, in order: a `0xd3` list (`+0x148`,
   tag `>= 0x3ef`), a `0x9cc` list (`+0x150`, tag `>= 0x3f1`), a `0x9c6` list
   (`+0x154`, tag `>= 0x446`), a `0x9d2` list (`+0x158`, tag `>= 0x491`), a
   `0xd8` list (`+0x14c`, tag `>= 0x406`), three `0x9cc` lists (`+0x15c`,
   `+0x160`, `+0x164`, tag `>= 0x43f`), then tag `>= 0x4a4` a word `+0x198` and
   a text `+0x19c`, and tag `>= 0x4a5` a word `+0x1a4`.

### The loaders those reads reach (vtable slot 2)

| Class | `load` | Reads |
| ---: | ---: | --- |
| `0x9CC` | `0x484370` | two words |
| `0x9CE` | `0x47DE60` | two words |
| `0x9D2` | `0x4771C0` | three `0x9CC` lists |
| `0xD8` | `0x47D7D0` | word, word, then tag `>= 0x41F` two words |
| `0xD3` | `0x47D600` | one word; `0x483E60` (six words, then a tag `>= 0x4EC` word, contiguous); a `0x9C6` list; tag `>= 0x4CE` a `0x1FE` list |
| `0x1FE` | `0x4828C0` | word, word, `0xC` bytes, `0xC` bytes, word, `0xC` bytes, word, then tag `>= 0x4D5` word = `0x3C` |
| `0x1F4` | `0x489A20` | type word, `+0x5C` word, the type body, two words, a `0x1F5` list, a text, two words, the name, the description |
| `0x194` | `0x482E00` | two words; an `0x48A800` block when the second is non-zero; a type sub-record (`0`/`1`: one word, `2`: `0x10` bytes + a tag word, `0x64`: a text); a word; a `0x9C6` list; a word; tag `>= 0x424` a word + a `0x9C6` list (+ `0x483F60` when its high half is set); tag `>= 0x40D` a word + a `0x9CE` list |

`0x1F4` type `3` is two words and then (tag `>= 0x3F6`) a text and (tag
`>= 0x469`) a text; the earlier table's "three words" was one word too many.

### Measured on this copy

| Offset | Fact |
| --- | --- |
| `0xB44` | the class-`0` record's `C` (index `0` at `0xB40`) |
| `0xB54`, `0xBA4` | its `0x50`-byte block (the `-1` run `0xB70`..`0xBA0`) and its `0x28`-byte block |
| `0xBEA` | `+0xe0`, at `2 (mod 4)` because of the `+0xe8` `u16` |
| `0xC0A` | `+0x40` = `speaker_probe` (`0x0E` bytes) |
| `0xC1C` | `+0x44` = `the description text` (`0x22` bytes) |
| `0xC96` | the `0x483b50` flag, `0`; its eleven words run `0xC9A`..`0xCC6` |
| `0xCC6` | `+0x134` = a `522`-byte script, `{ stateGuardNo:0,\r\nUnitCommandNoWait:['(taunt)',…` |
| `0xED8` | the `0xd3` list = `2` records |
| `0xF3C` | the `0x9cc` list = `20` records with sequential indices `0`..`19`, ending `0x1030` |

The two texts at `0xC0A`/`0xC1C` and the script at `0xCC6` are the check: they
decode as a name, a description and an object script, which a mispriced prefix
cannot produce.

## The `0x48A800` bit arms and record 1's measured end

Appended by the bit-arms leaf. Same copy (`game.exe` 1.316, `data.dts` tag
`0x524`), read-only static evidence; addresses are virtual addresses. The
`0x300`-byte condition object's bit arms are now read, and with them record 1
of the map list walks to a measured end at `0x136C`.

### `0x48A800`, bit by bit (`0x48A81B`..`0x48AEAC`)

The routine first reads one flags word (`0x48A81B`..`0x48A829`) and allocates
the objects it always needs, then walks the bits in order, each bit reading
only its own fields. The tag gates below select the `>= 0x502` arm of bit 0 and
the `>= 0x4CE` arm of bit 2; this copy takes both.

| Bit | Reads | Code |
| ---: | --- | --- |
| `0x1` | one word, one word, a `0x9C6` list | `0x48A970`..`0x48A994` |
| `0x2` | the `0x1F7` object (`0x487590`, vtable `0x4E2140`) load: three `0x1F7` lists | `0x48A9D6`..`0x48A9FC`, `0x487660` |
| `0x4` | a `0x1FE` list (tag `>= 0x4CE`) | `0x48AA14`..`0x48AA1D` |
| `0x8` | two words | `0x48AADC`..`0x48AAF1` |
| `0x10` | `0x14` bytes | `0x48AAFA`..`0x48AB0C` |
| `0x20` | `0x14` bytes | `0x48AB15`..`0x48AB27` |
| `0x40` | `0xC` bytes | `0x48AB30`..`0x48AB44` |
| `0x80` | a `0x1F9` list | `0x48AB4C`..`0x48AB56` |
| `0x100` | a `0x1FA` list | `0x48AB69`..`0x48AB73` |
| `0x200` | `0x14` bytes, two `0x1FC` lists, a `0x484050` block (tag `>= 0x442`) | `0x48AB86`..`0x48ABD2` |
| `0x400` | `0xC` bytes, a `0x9C6` list, two words, a `0x9C6` list, a `0x484050` block, one word (tag `>= 0x4FE`) | `0x48ABF7`..`0x48AC9A` |
| `0x800` | `0x14` bytes, a `0x9C6` list, a `0x484050` block (tag `>= 0x487`) | `0x48ACA6`..`0x48ACEA` |
| `0x1000` | `0x10` bytes | `0x48ACFA`..`0x48AD09` |
| `0x2000` | `0x4C` bytes | `0x48AD15`..`0x48AD5B` |
| `0x4000` | `0xC` bytes | `0x48AD67`..`0x48AD81` |
| `0x8000` | two words | `0x48AD8D`..`0x48ADA8` |
| `0x10000` | two words | `0x48ADB4`..`0x48ADCF` |
| `0x20000` | one word, a `0x9C6` list | `0x48ADDB`..`0x48ADFA` |
| `0x40000` | one word, one text | `0x48AE0D`..`0x48AE27` |
| `0x80000` | one word, one word, a `0x9C6` list | `0x48AE37`..`0x48AE6A` |
| `0x100000` | `0x10` bytes, a `0x484050` block | `0x48AE7D`..`0x48AE97` |

`0x484050` is itself one word (low `u16` count into `+0`, read at `0x484067`), a
`0x9C6` list (call at `0x484073`) and, when the word's high half is set at tag
`>= 0x4FD`, one `0x483F60` block (`0x48408C`..`0x484098`). `0x483F60` is
`0x30` bytes at tag `>= 0x418`, `0x30` more through `0x4747C0` at tag
`>= 0x4F9`, then one word at tag `>= 0x41B` = `0x64` bytes on this copy.

### The `0x1FA` record (`0x482A40`, vtable `0x4E1C94`)

In read order: `+0xC`, `+0x10`, `+0x14`, `+0x18`, `+0x1C`, `+0x20` (tag
`>= 0x488`), `+0x24` — seven words; one `0x483F60` block (`+0x28`); `+0xFC`,
`+0x100`, `+0x104`, `+0xF8`; one **count word** whose low half is stored at
`+0x8C` and whose high half gates a `0x483F60` at `+0x94`; a `0x9C6` list
(`+0x90`) at tag `>= 0x41D`; and at tag `>= 0x442` two words `+0x108`/`+0x10C`.
The branch below tag `0x41D` builds the same fields from a fixed `0x38`-byte
run and reads the `0x9C6` list through `0x4966D0`, so the counted blob is the
older framing only.

### Errata to the two tables above

1. **`0x4834B0` has no skipped word.** `0x4834BA`..`0x4834EE` read four words,
   each advancing after its own read; `0x4834F1` is the step past the fourth.
   The tag word of the `0x43D` gate is at `P+0x10` and the `0x195` list follows
   at `P+0x14`, so the routine is `0x14` bytes plus that list. The map tail's
   entry 14 is therefore five words, not six.
2. **The `0x194` record is its whole run, not two words and a word.** `0x482E0A`
   reads `+0xC` (the type), `0x482E15` reads `+0x10` (and `0x48B1D0` when it is
   set), the type object's slot-1 load follows (`0`/`1`: one word, `2`: `0x10`
   bytes then one word at tag `>= 0x3F1`, `0x64`: a text), then one word `+0x30`, a `0x9C6` list
   `+0x2C`, one word `+0x34`, the `0x424` word with its `0x9C6` list, and the
   `0x40D` word with its `0x9CE` list. For type `0` that is `0x2C` bytes.

### Measured on this copy

| Offset | Fact |
| --- | --- |
| `0x1054` | the class-`0` record's `0x1F4` list, `2` records |
| `0x105C` | the first record, type `3`, text `taunt` (`0x6311 0x767A`) plus a NUL |
| `0x1082` | its `0x1F5` page list, `1` page; condition `1`, flags `0x100` |
| `0x1092` | the bit-`0x100` `0x1FA` list, `1` record: seven words, one `0x483F60`, four words, count word `3`, a `0x9C6` list of `1`, two words |
| `0x1142` | the page's `0x1F6` list, `2` commands: type `0x12E` and type `0x644` |
| `0x11A2` | the event's name `taunt`; the second event at `0x11B4` is `taunt-off` |
| `0x1310` | the class-`0` record's `0x194` list, `1` record of type `0`, `0x2C` bytes |
| `0x1344` | the class-`0` record ends (start `0xB44`, `0x800` bytes) |
| `0x1344`..`0x136C` | the map tail: `0x4834B0` (`0x14`), the `0x195`, `0x197`, `0xD6` lists, one word, the `0x9C6` list |
| `0x136C` | **record 1 ends**; record 2 begins (index `90`, `26x22`, no sortie positions) |

Record 2 decodes as a real map — name `map_name_probe`, tile text `tile_text_probe`,
four `0x196` records `objective_a`/`objective_b`/`objective_c`/`objective_d` —
which is the check that `0x136C` is a boundary and not a lucky stop.

### The six-byte type-`3` text is genuine

`0x106C` decodes as `taunt` (`U+6311 U+767A`) followed by a NUL. The same record's
`+0x134` script lists `UnitCommandNoWait:['(taunt)','(taunt-off)']`, and the two
`0x1F4` records of the list carry the names `taunt` and `taunt-off` at
`0x11A2`/`0x12FE`. The page head before it is therefore **not** one advance too
long: the `0x1F5` count at `0x1082` and its condition word at `0x108A` fall on
the words the earlier section measured.

## The record-class table, and record 1's end reproduced in the port

Appended by the map-list port leaf. Same copy (`game.exe` 1.316, data.dts tag
`0x524`), read-only. The port now carries the whole documented grammar, and its
walk reproduces the measured end of record 1 (`0x136C`).

### Two id spaces, one number

`0x48F120` builds its container through `0x45D7C0`, which resolves the class in
the **general object factory** `0x48D7D7`; a command object is built by the
**command factory** `0x4857E0`. The two id spaces overlap, so one number can
name two objects. `0x1F7` is the case that matters here:

| Where | Vtable | Slot 2 (load) | Reads |
| --- | ---: | ---: | --- |
| list element `0x1F7` (general factory) | `0x4E1560` | `0x47D3C0` | two words — the `0x197` grammar |
| command type `0x1F7` (command factory) | `0x4E2140` | `0x487660` | three `0x1F7` lists |

`0x48A800`'s bit `0x2` arm (`0x48A9D6..0x48A9FC`) builds the *command* object, so
the three lists it reads have `0x1F7` **elements** of the `0x197` grammar: an
index plus two words, twelve bytes. Reading them as three more `0x1F7` commands
recurses without end. The other classes resolve one-to-one:

| Class | Vtable | Load |
| ---: | ---: | ---: |
| `0x190` | `0x4E1350` | `0x47FA80` |
| `0x191` | `0x4E1200` | `0x482030` |
| `0x192` | `0x4E2068` | `0x482730` |
| `0x193` | `0x4E1D6C` | `0x4827A0` |
| `0x194` | `0x4E1CDC` | `0x482E00` |
| `0x195` | `0x4E1518` | `0x482120` |
| `0x196` | `0x4E1620` | `0x47DD70` |
| `0x197` | `0x4E17B8` | `0x47D3C0` |
| `0xCE` | `0x4E2338` | `0x482690` |
| `0x9C6` | `0x4E18FC` | `0x47DDF0` |
| `0x9CC` | `0x4E1E2C` | `0x484370` |
| `0x1F4` | `0x4E195C` | `0x489A20` |
| `0x1F5` | `0x4E1F18` | `0x48A760` |
| `0x1F6` | `0x4E1944` | `0x4856D0` |
| `0x1FA` | `0x4E1C94` | `0x482A40` |
| `0x1FE` | `0x4E1CAC` | `0x4828C0` |
| `0x3EA` (command) | `0x4E1C1C` | `0x481410` |

### The `0x1F4` type-`0` body has no `8`-byte skip

`0x489C06..0x489C29` reads two words, then **one** word `+0x28`; the earlier
"two words, skip `8` + one word" priced twelve bytes where the copy carries
eight. With that fixed the event at `0xABA` still ends at `0xB20`, so record 1
does not move; the type-`0` arm only appears in record 2's events.

### The `0x3EA` command, exactly

`0x488A70`, at tag `0x524`: `+0xC`, `+0x10`, `+0x14`, `+0x18`, `+0x1C` (five
words), then a blob of `(+0x1C)*4` bytes copied through `0x49F770`; then `+0x2C`,
`+0x24`, tag `>= 0x47F` `+0x28`; then `+0x30`, `+0x40`, `+0x44`; tag `>= 0x431`
`+0x48`, `+0x4C` and `0x10` bytes; then, when `+0x44` is `1`, a nested `0x3E8`
body (`0x4E1578`, seven words); then one word that, when set, selects a nested
`0x3E9` body (`0x4E2350`); then tag `>= 0x503` `+0x60`.

### Measured on this copy, with the port

| Offset | Fact |
| --- | --- |
| `0x136C` | record 1 ends; the port's walk reports `map_list_record=1 at=0x18 end=0x136c index=149 20x15 n=5 name=map_new` |
| `0x2696`, `0x2876` | record 2's first two placement records, each named `unit_type_a` at `+0x40` |
| `0x42CA` | the `0x3EA` command the previous leaf stopped on; its body starts `0x42D6` |
| `0x43AA` | the walk's current stop: the `0x1FA` record's `0x9C6` list count does not decode there |

## The `0x1F7` list element, and record 2 walked clear of the command page

Appended by the map-list continuation leaf. Same copy (`game.exe` 1.316,
`data.dts` tag `0x524`), read-only. Addresses are virtual addresses, read from a
PE RVA → file-offset map of `game.exe` with the Capstone disassembler.

### `0x1F7` is one id in two factories

The port read every `0x1F7` list element as the *command* object, so each element
consumed three more lists and the walk could not pass a single one. The two
objects are distinct, and the general factory is the one `0x48F120` builds its
elements through:

| Where | Factory case | Vtable | Slot 2 (`load`) | Reads |
| --- | ---: | ---: | ---: | --- |
| list element `0x1F7` | general factory `0x48D7D7` case `0x48DE77` (`0x14` bytes) | `0x4E1560` | `0x47D3C0` | two words — the `0x197` grammar |
| command type `0x1F7` | per-record factory `0x4857E0` case `0x487590` (`0x24` bytes) | `0x4E2140` | `0x487660` | three `0x1F7` lists |

The `0x4E1560` element has no lists at all, so the three lists `0x487660` reads
hold `index` + two words (twelve bytes) each.

Measured on this copy: the command at `0x3296` is type `0x1F7`; its first list
counts `1` at `0x32A6`, the element's index is `0` at `0x32AA`, and its two words
are `30` at `0x32AE` and `0` at `0x32B2`; the second and third lists count `0` at
`0x32B6`/`0x32BA`, so the command ends at `0x32BE`. From there the stream is the
event's tail: an empty `+0x58` text, `0` at `+0x10`, `0x20000` at `+0x14`
(`0x32C6` — the same word the event at `0xAFE..0xB06` carries), the name `on-death`
(`8` bytes at `0x32CA`) and an empty description, ending `0x32DA`. Reading
`0x32AE` as a list count reports a `131072`-record `0x1F7` list at `0x32C6`,
which is that `+0x14` word.

### The command bodies the continuation needed

| Type | Class (factory case) | `load` | Reads |
| ---: | --- | ---: | --- |
| `0x515` | vtable `0x4E1A40`, `0x38` bytes (`0x48646B`) | `0x488F40` | `+0xC`, `+0x10`, `+0x14`, `+0x18`, `+0x20` (five words), a `0x1FB` list `+0x24`, a `0x1FB` list `+0x28`, tag `>= 0x418` one word `+0x2C` |
| `2` | vtable `0x4E11E8`, `0x30` bytes (`0x4858C0`) | `0x486BC0` | two words, tag `>= 0x40F` **three** words (`+0x1C`, `+0x20`, `+0x18`), one text `+0xC` |
| `0x57A` | vtable `0x4E12A8`, `0x20` bytes (`0x4864FF`) | `0x4890D0` | five words `+0xC`..`+0x1C`, no text |
| `0x66` | vtable `0x4E1530`, `0x30` bytes (`0x4859EA`) | `0x486D20` | one word `+0xC`, one text `+0x10`, three words `+0x14`..`+0x1C`, `0x10` bytes `+0x20` |

The list element `0x1FB` is the general factory's `0x10`-byte object
(`0x48DDF4`, vtable `0x4E2050`) and its `load` is `0x47DDF0` — one word, the
load class `0x9C6` already carries. `0x48F120` takes the element class on the
stack and the destination on `edx`, which is what makes the two `push 0x1FB` at
`0x488F4A`/`0x488FA4` the element class of those two lists.

The type-`2` arm of `map_list.rs` read two gated words, contradicting §06.7's
"Corrections to 06.7" and `src/event.rs`'s `COMMAND_CLASSES` row, which both
record three. It is three: with two, the next record's index falls on the
`0x4588` length word of the message text the first scenario message text, and the walk
reads a flags word out of the text body (`0x77AC306F` at `0x4598`).

### Measured on this copy now

| Offset | Fact |
| --- | --- |
| `0x136C` | record 1 ends — unchanged, because record 1 carries no `0x1F7` construct |
| `0x32A6`..`0x32BE` | the `0x1F7` command: one-element first list, two empty lists |
| `0x32BE`..`0x32DA` | the event tail that ends with the name `on-death` |
| `0x44D4`..`0x4504` | a `0x515` command body; its two `0x1FB` lists count `1` each, then the `0x418` word is `-1` |
| `0x4588` | the type-`2` message text: `42` bytes at `0x458C`, ending `0x45B6` |
| `0x4880` | the first event page's last command (24 of 24, index `21`), type `0x66` |
| `0x4EE0` | the fourth map-tail event's page: a `0x1F6` list of `116` commands |
| `0x4FF6` | the walk's stop: that list's record 5 (index `135`) carries type `0x44C` |

## The 169-record walk and the start-map install

Appended by the map-list completion leaf. Same copy (`game.exe` 1.316), same
read-only static rule. Addresses are virtual addresses (image base `0x400000`).
This section closes the record-table debt the previous two sections left open
and records the first scene the title's Enter hands over to.

### The walk completes, and the alignment is a digest

`src/map_list.rs` walks all 169 records the list declares and ends at
`0xB91FEE`. The independent model (`walk28.py`, `~/.pc2android/analysis/residue`,
reading the same decrypted section with its own grammar) reports the same 169
records: identical start, end, `+8` index, width, height, `+0x28` count and name
for every record, so the port's per-class ends are the model's and not a
coincidence of one record. The command and list spans the earlier leaves left
open (`0x44C`..`0x44F`, `0x4B0`..`0x4B3`, `0x5DC`..`0x5E0`, `0x640`..`0x648`,
`0x6A5`, `0x708`, the `0x1F8`/`0x1F9`/`0x1FC`/`0x1FD`/`0x1FF` and `0xD5`
classes) are priced in that completion: each record's end is one the grammar
predicts from the record before it.

`tests/project.rs` `srpg_map_list_real_copy_walks_all_records` pins the whole
list with one FNV-1a digest over `(index, width, height, `+0x28` count, end,
name)` in walk order — `0x271571013E62242E` — plus record 1 (`0x136C`), record 2
(`0x987C`, `tile_text_probe`, `map_name_probe`), the last record (`0xB91FEE`,
`last_map_name_probe`) and the list's own end. A port that drifts by one byte
anywhere in the 169 records changes the digest.

The walk *retains* each record's header, its two `+0x28C`/`+0x290` texts, the
`+0x10`/`+0x14` words, name, description and the six sub-list counts. The
bodies it walks — placement records, events, pages, commands — are priced and
discarded, so `map list` now covers that retention gap only,
not the walk.

### `newGame` runs the start-map branch

1. Project `+0x37C` is `0`, so `0x416530` takes the map branch: `0x418A50` →
   `0x45A730` looks project `+0x374` (`1`) up in the project map list at
   `+0xA0`, and the walked table answers record 63 — `+8` index `1`, `25x18`,
   `+0x28` count `0`, name `OP`, sub-lists `4/4/1/1/0/0`, end `0x4587AC`.
2. `0x47F270` builds the `0x320`-byte map object and `0x418E00` installs it.
   The port stores the record at `Session::installed_map`: the cells
   `+0x3C`/`+0x40` receive the record's third and fourth sub-list containers
   (`+0x228`/`+0x230`), whose counts are the walk's `sub_lists[3]`/`sub_lists[4]`
   — the elements inside them are walked but not retained.
3. The stack resets with top **3** (`0x449B60`, count 1) and `0x46EF50(3, -1)`
   runs `ScriptCall_Enter(3, -1)` — `SceneType.BATTLESETUP`. The native call
   happens inside the title's `ScriptCall_Move`, which a JS native cannot
   re-enter; the driver drains the request right after the frame's `Move`, and
   the two draw layers of that same frame read the reset record
   (`0x404CD7`/`0x404E24` each read the stack).

`SceneController.newGame` therefore answers `undefined` on this branch instead
of a refusal; the rest branch (`+0x37C` non-zero) and a map id the walk does not
carry still fail by name.

### The stop: the map object's custom object

`ScriptCall_Enter(3, -1)` → `SceneManager.enterSceneManagerCycle(3)` →
`BattleSetupScene.setSceneData` → `SceneManager.resetCurrentMap` →
`session.getCurrentMapInfo()` → `CurrentMap.prepareMap` →
`mapInfo.getMapWidth()` (`:15`) / `getMapHeight()` (`:16`). Both answer the
record's own `+0x20`/`+0x24`, so `prepareMap` finishes and the entry runs on to
the map's custom object: `SortieSetting.isNGForceSortie`
(`OT_NGSortie\MapNGSortie.js:130`) reads `mapInfo.custom.OT_NGSortie`, and the
record's custom block is not decoded. The port answers the twelve members whose
native getters read record cells and keeps the refusal for every other name.

The record-cell answer is the engine's own: `0x445B50` bounds a chip index by
`[+0x24] * [+0x20]` and then indexes a `0x24`-byte element array, so a
`getMapWidth`/`getMapHeight` that answered anything but those cells would
disagree with the engine's bound check.

The tables that stop the BATTLESETUP first frame, named:

| Table | Evidence | Members the frame reads |
| --- | --- | --- |
| The map object's script interface (`IScriptMapInfo` over the `0x320`-byte class-`0x190` record, vtable `0x4E1350`) | record class `0x190` factory case `0x48D7D7`; the wrapper is `0x4DEFF8`, the record's `+0x30C` cache `0x480260` builds | answered: `getId` `+8`, `getName` `+0x18`, `getMapName` `+0x28C`, `getMapWidth`/`getMapHeight` `+0x20`/`+0x24`, `getChapterNumber` `+0x2C`, `getSortieMaxCount` `+0x28`, `getSortiePosX`/`getSortiePosY` the `+0x30` pairs, `getMapType` `+0x1C4`, `isBattleSetupScreenDisplayable` `+0x1C0`, `isMapScroll` `+0x1C8`; the list/member batch of 2026-12-12 also answers `custom`, `getDescription`, `getIconResourceHandle`, `getFixedBackgroundImage`, the reinforcement positions and pages, the forced sorties, the sortie aggregation, the local-switch table, the victory/defeat condition lists, the shop-data list, `getListFromUnitGroup` and `getMapColorIndex` from the decoded record cells and the project `+0xAC` table |
| The session's unit and player tables | the session object `0x426660` (interface built at `0x409F3F`); the record loader behind its members is unread | `joinGuestUnit`, `getOpeningEventList`, `setStartEndType`, `PlayerList`/`SortieSetting` |
| The map chip graphics and the map layer's drawing | `MapLayer.drawMapLayer` `:192`/`:194`, `drawUnitLayer` `:215`; the session handlers are unread | the record's two `width*height*4` cell arrays (`+0x220`/`+0x224`, walked and discarded) and the chip graphics set the pool carries |

Behind them the map preparation chain `0x480260`/`0x480370` (the record's
lazy `+0x30C`/`+0x308` caches `0x45A730` builds) stays unread.

## The battle-setup entry: the driver chain, the first frame, and the text surface

Appended by the scene-3 leaf. Same copy (`game.exe` 1.316), same read-only
static rule. Addresses are virtual addresses (image base `0x400000`). This
section closes the driver-chain question the previous leaf left open, records
where the battle setup stops, and lists the tables the first drawn frame needs
before anything can be committed.

### The driver chain is pinned, not inferred

`SceneController.newGame`'s map branch runs entirely inside the title's
`ScriptCall_Move`, which a JS native cannot re-enter, so the driver drains the
request after that move (`src/adapter.rs` `drain_new_game`). The order it
performs is the native order: the `0x45A730` lookup, the `0x418E00` install
into `session+0x250+0x3C`/`+0x40`, the stack reset to top 3 (`0x449B60`, count
1) and `0x46EF50(3, -1)` → `ScriptCall_Enter(3, -1)`.

Both facts the driver leaves behind are readable without a log line, so a
driver that pushed the scene without the install (or the reverse) cannot pass:
`VmAdapter::diagnostics` reports `scene` (the stack's top type, `-1` as no
command), `scene_command` and `installed_map` (`index`, `width`, `height`,
`name`, `end`).

### The stop is the map object's custom object

`ScriptCall_Enter(3, -1)` → `SceneManager.enterSceneManagerCycle(3)` →
`BattleSetupScene.setSceneData` → `SceneManager.resetCurrentMap` →
`session.getCurrentMapInfo()` → `CurrentMap.prepareMap`
(`singleton\singleton-currentmap.js:9`) → `mapInfo.getMapWidth()`
(`:15/16`). Both size members answer the record's `+0x20`/`+0x24`, so
`prepareMap` finishes; the entry then reaches the sortie setting
(`_completeSceneMemberData` → `startSortieSetting` →
`SortieSetting.isNGForceSortie`, `OT_NGSortie\MapNGSortie.js:130`), which reads
`mapInfo.custom.OT_NGSortie`. That cell is the record's custom block, which is
not decoded, so the retail run stops with

```
srpgstudio: ScriptCall_Enter failed: ... srpgstudio: IScriptMapInfo.custom
is Open; the installed start map is record index 1
(25x18, name "OP", sortie positions 0, sub-lists [4, 4, 1, 1, 0, 0], end 0x4587ac) ...
```

The line references above are measured: the two size reads sit at
`singleton\singleton-currentmap.js:15/16`, three lines below the `:12/13` the
earlier table and the refusal used to cite (`:12` is `MapLayer.resetMapLayer`),
so both are corrected here. The save/date in the refusal is the `+0x28` word,
the sortie-position count the loader copies `count*8` bytes for.

`custom` is the map's per-map extension object: the `OT_NGSortie` extension
stores its `OT_NGSortie` and `OT_NGSortieList` keys on it, and the battle-result
screen reads `this._map.custom.fog` (`:0x231e99` of the store). An empty object
answer is not measured for this copy, so the member stays a named refusal rather
than a guessed `null` that would make `custom.OT_NGSortie` throw on `null`.

Past that member the entry finishes `prepareMap`: `prepareDivisionAreaArray`
(pure JS, `getCol`/`getRow` from `root.getGameAreaWidth`/`Height`),
`MapLayer.prepareMapLayer`
(`UnitCounter`/`UnitRangePanel`/`MapChipLight`/`MarkingPanel`), then
`MouseControl.prepareMouseControl` and `_checkMapBoundaryValue(true)` →
`session.setMapBoundaryValue(1)` when `DataConfig.isMapEdgePassable()` is
false. `_completeSceneMemberData` (`scene\scene-battlesetup.js:106`) then reads
`SceneController.isActivatedFromSaveFile`, calls
`session.setStartEndType`, builds `SetupEdit`/`MapEdit` and the two
`StraightFlow`s, and `enterStraightFlow` enters `OpeningEventFlowEntry`, which
asks `root.isOpeningEventSkip`, `SceneManager.getActiveScene()
.getSortieSetting().startSortieSetting(true)` (→ `FilterControl
.getAliveListArray` → the player lists), `RetryControl.register` and
`session.getOpeningEventList()`.

### Why no battle-setup frame can be committed yet

`ScriptCall_Draw` (`executive\executive-scriptcall.js:108`) runs layer 0 and
layer 1 per frame. For scene 3 the first frame's whole drawing is:

| Layer | Call | What it draws natively | Port state |
| --- | --- | --- | --- |
| 0 | `MapLayer.drawMapLayer` → `session.drawMapSet(0, 0)` (+ `drawMapGrid(0, 64)` when the system setting is on) | the visible map chips through the layer's scroll/cursor state; the grid body `0x43DDD0` draws one line per visible cell row/column with the call's colour/alpha | `drawMapSet` consumes the native argument shape and answers `undefined` while map state 0 is clear (`0x403FCE`); with the state set it draws the chip sheets decoded from `runtime.rts` set-A slot 0 through the shared draw state (32x32 cells, the cell word's column in `bits 0..8` and row in `bits 8..16`). `drawMapGrid` refuses for any installed record (its line positions need the project chip size and the scroll origin), and the cell word itself is decoded (`MapCell`: chip id `bits 16..27`, selector `bits 28..31`) |
| 1 | `SceneManager.drawSceneManagerCycle` → `BattleSetupScene.drawSceneCycle` (mode `BEFORESETUP`) → `MapLayer.drawUnitLayer` → `session.drawUnitSet(true, true, true, i, i2)` | the units, marking panel, range panel and chip light; the unit renderer body `0x43DF90` → `0x404190` places each unit's chip at `cell * chip-size - scroll + unit+0x29C/+0x2A0` and looks it up in the unit chip set the class pair's selector names | `drawUnitSet` walks the record's enemy/ally/guest lists through the shared draw state: the decoded class list resolves each unit, the class pair's low half selects the original char-chip record decoded from `data.dts` bulk group 0, the unit-type colour index selects the division and the 3x5 grid selects the 64-pixel cell centred on the map cell. An empty unit list is the native empty state; an unresolved class, graphics set 1 (`[0x503270]+0x4D0`, which no loader fills in this image) or an unsliceable grid fails by name |
| 1 | `root.drawAsyncEventData` (`0x426810`) | the screen effect and the async event list | `Handled` with no output |

`BattleSetupScene.setSceneData` calls `SceneManager.setEffectAllRange(true)`
before any of this, which is `root.getScreenEffect().setAlpha(255)` +
`.setRange(EffectRangeType.ALL)` (`executive\executive-scenemanager.js:135`).
The port stores both and draws nothing. The frame's other calls draw from state
the port does not carry (the marking panel, the range panel and the chip light
all need a unit or a cursor, and the straight flow draws only in its `FADEIN`
mode), so no operation reaches `DrawState::commit` and the frame could not be
committed even with the entry complete.

The tables in front of a drawn frame, named:

| Table | Evidence | Members the entry/frame reads |
| --- | --- | --- |
| The map object's script interface (`IScriptMapInfo`) | record class `0x190`, ctor `0x47F270`, vtable `0x4E1350`, wrapper `0x4DEFF8` (the `+0x30C` cache `0x480260` builds) | answered from record cells: `getMapWidth`/`getMapHeight`, `getId`, `getName`, `getMapName`, `getChapterNumber`, `getSortieMaxCount`, `getSortiePosX`/`getSortiePosY`, `getMapType`, `isBattleSetupScreenDisplayable`, `isMapScroll`, and (2026-12-12) `custom`, `getDescription`, `getIconResourceHandle`, `getFixedBackgroundImage`, the reinforcement/forced-sortie/switch/shop/condition/aggregation lists and `getListFromUnitGroup` |
| The map chip draw path | `session.drawMapSet` (`0x43DDC0` → `0x403FC0` → `0x4062D0`), `drawMapGrid` (`0x43DDD0`, the cell grid through the device's line slot) and `drawUnitSet` (`0x43DF90` → `0x404190`, the unit chips); the record's two `width*height*4` cell arrays (`+0x220`/`+0x224`) are walked and discarded, and the chip asset set lives in the pool | the layer's scroll origin, the chip index per cell, the chip graphics |
| The session's unit/player tables | the session interface built at `0x409F3F` | `setStartEndType`, `setMapBoundaryValue`, `getOpeningEventList`, `joinGuestUnit`, `PlayerList`/`SortieSetting` behind `FilterControl` |
| The screen effect's drawing | `setEffectAllRange(true)` → alpha 255 / range `ALL`; the drawing sits in `0x426810` | the effect colour, its range, the per-frame fill |

Two measurements for the next leaf:

- The map object's own `+0x20`/`+0x24` are its dimensions, not only the record
  stream's fields: `0x445B50` reads `[0x502FB4]+0x264` (the current map), bounds
  an index by `[+0x24] * [+0x20]` (`imul ecx, dword ptr [eax+0x20]`) and then
  indexes a `0x24`-byte element array at `[+4]` → `[+4]` by `index*0x24`. The
  two answered getters read those same cells, so they agree with the engine's
  own bound check by construction (`map_info_member`).
- The three "field getter" sites near it (`0x445C43`, `0x445C93`, `0x445F93`)
  are **not** map getters: each sits inside a function that switches on
  `[ecx+0x10]` (a type word) and then reads `[ecx+4]`, `[ecx+8]` or `[ecx+0xC]`
  (a variant's three payloads) into an out-pointer. They are the shared
  typed-property accessor family.
- Both member names are in the resource type library `MyScriptLib`: the ANSI
  strings `getMapWidth` (`0x560A60`) and `isBattleSetupScreenDisplayable`
  (`0x560E20`) sit in `.rsrc`, so the interface's member order can be read from
  the typelib resource instead of by chasing code.

### The text surface a translation layer can bind to

`tests/project.rs` `srpg_project_text_surface_real_copy_lists_keys` reads the
same section the port's decode reads, so these keys name stored fields:

| Key family | Stored field | This copy |
| --- | --- | --- |
| `srpgstudio:data.dts#project:window_title` | `+0x2D8`, `getWindowTitle` (`0x428EA0`) | one of the six texts |
| `srpgstudio:data.dts#project:game_title` | `+0x2DC`, `getGameTitle` (`0x428F50`) | one of the six texts |
| `srpgstudio:data.dts#project:staff_roll_string` | `+0x2E0`, `getStaffRollString` (`0x4290B0`) | one of the six texts |
| `srpgstudio:data.dts#project:other_text_0..2` | `+0x2E4`/`+0x2E8`/`+0x2EC`, no getter was read | stored, but nothing draws them yet |
| `srpgstudio:data.dts#textui:<key>` | text-UI record `+0x0C` (display) / `+0x10` (key), loader `0x4816C0` | 42 records, 356 characters of display text |
| `srpgstudio:data.dts#ui:<key>` | UI record display/key | 30 records |

Reachability: `root.queryTextUI(key)`/`root.queryUI(key)` resolve by name from
the same decoded tables, and the title path already answers its own keys. The
battle setup's command list asks for `setupcommand_title`
(`scene\scene-battlesetup.js`), which resolves on this copy, but the list is
only drawn once the entry above completes. `SetupCommand` mixes
`CommandLayoutType.BATTLESETUP` through `CommandMixer.mixCommand`, so that
layout list is the next text source behind the command labels.

## The session interface's members, and the stop at the enemy list

Appended by the cell-array batch. Same copy (`game.exe` 1.316), same read-only
static rule. Addresses are virtual addresses (image base `0x400000`). This
section decodes the game-session interface's member table, records the two
session words the battle-setup entry stores, and moves the measured stop from
the map's custom object to the current map object's enemy list.

### The member table, read from the type library

`IScriptGameSession` is one name table in the `MyScriptLib` typelib resource
(`game.exe` file offset `0x14C764`, 65 records, ending where `IScriptRestSession`
starts at `0x14CEB0`). Each record is `<tag u32><offset u32><length u8><kind
u8><hash u16><name><descriptor>`: `kind 0x38` marks an interface, `kind 0` a
member, `tag 0xFFFFFFFF` a property and `tag 0xC8` a method. Eleven of the 65
are properties (`mapInfo`, `isLayer`, `terrain`, `name`, `isPlayer`, `isEnemy`,
`isAlly`, `indexAnime`, `indexAnime2`, `state`, `simulator`), so 54 methods
share the wrapper vtable at `0x4DEB70`: slots `0..5` are the interface
plumbing (`0x46AC10`, `0x457690`, `0x46ACD0`, `0x45F1A0`, `0x45F390`,
`0x45F3B0`, `0x45F3D0`) and slot `7 + index` is the `index`-th method in table
order. The mapping is checkable by the pairs it produces: `getMapBoundaryValue`
(slot 19, `0x43D670`) reads `+0x4F200` and `setMapBoundaryValue` (slot 20,
`0x43D690`) writes it; `getStartEndType` (slot 44, `0x43D7A0`) reads `+0x56F70`
and `setStartEndType` (slot 45, `0x43D7C0`) writes it.

The members the entry and the first frame reach:

| Member | Slot | Body | Reads / writes |
| --- | --- | --- | --- |
| `getPlayerList` | 7 | `0x43D370` | session `+0x1FC` |
| `getEnemyList` | 8 | `0x43D3A0` | current map `+0x28C`, null without a map |
| `getAllyList` | 9 | `0x43D3D0` | current map `+0x290`, null without a map |
| `getGuestList` | 10 | `0x43D400` | current map `+0x294`, null without a map |
| `getPlaceEventList` … `getCommunicationEventList` | 11..16 | `0x43D430`…`0x43D570` | the same object, null without a map; the talk list is `+0x240` and the opening list `+0x244` (`0x43D4B0`/`0x43D4F0` reach `0x43D4CD`/`0x43D50D`) |
| `getMapCommonEventList` | 17 | `0x43D5B0` | session `+0x56F88` → `[+0]` → `+0x1C` |
| `getCurrentMapInfo` | 18 | `0x43D630` | session `+0x264` |
| `getMapBoundaryValue` | 19 | `0x43D670` | `+0x4F200` |
| `setMapBoundaryValue` | 20 | `0x43D690` | `+0x4F200 = max(value, 0)` (`xor ecx, ecx; test eax, eax; cmovg ecx, eax`) |
| `drawMapSet` | 29 | `0x43DDC0` | forwards `(x, y)` to `0x403FC0`, which returns unless map state 0 is set (`0x403FCE`) and a record is installed |
| `drawMapGrid` | 31 | `0x43DDD0` | the cell grid: one line per visible row and column through the graphics device's line slot (`[edx+0x38]` at `0x43DEF3`/`0x43DF4D`), with the call's two arguments as colour and alpha |
| `drawUnitSet` | 32 | `0x43DF90` | the unit renderer `0x404190`: the call's two animation indices are bounded by `[0x50302C]` (default `4`) and published at `session+0x56F4C`/`+0x56F50`; each unit's chip resolves through `[0x503270]+0x4D0` |
| `getStartEndType` | 44 | `0x43D7A0` | `+0x56F70` |
| `setStartEndType` | 45 | `0x43D7C0` | `+0x56F70 = value` (no range check) |
| `setMapState` | 49 | `0x43E000` | `[session + 4*index + 0x268] = (value == -1)`, `index <= 8` |
| `isMapState` | 50 | `0x43E030` | that word: `-1` clear, `0` set; `-1` for `index > 8` |
| `createMapSimulator` | 55 | `0x43D610` | the `[0x5032F8]` singleton, or null |
| `getMapChipGraphicsHandle` | 56 | `0x43DC20` | declared by the typelib; the body allocates, no cell read yet |
| `setMapChipGraphicsHandle` | 57 | `0x43D990` | declared by the typelib; the body is unread |
| `joinGuestUnit` | 58 | `0x43DAB0` | five arguments, bounds them by the map's `+0x20`/`+0x24` and indexes `y*width+x` |

The constructor's two values are measured: `0x402305` writes `7`
(`StartEndType.NONE`) into `[session+0x56F70]` and `0x401251` writes `0` into
`[session+0x4F200]`. `StartEndType` is `MAP_START 0, PLAYER_START 1, PLAYER_END
2, ENEMY_START 3, ENEMY_END 4, ALLY_START 5, ALLY_END 6, NONE 7`
(`constants\constants-enumeratedtype.js:337`).

### The two session words, and the empty unit list

`scene\scene-battlesetup.js:111` stores `session.setStartEndType(
StartEndType.NONE)` and `singleton\singleton-currentmap.js:170` stores
`session.setMapBoundaryValue(1)` when `DataConfig.isMapEdgePassable()` is false.
The port models both words next to the screen effect's state and re-seeds them
to `7`/`0` when a script host loads (`script_js::reset_session_scalars`).

`PlayerList.getMainList()` is `root.getMetaSession().getTotalPlayerList()`
(`singleton\singleton-unitlist.js:98`), and every `AllUnitList.*` reader walks
the answer with `getCount`/`getData`. A bare array therefore breaks the chain
inside `_checkUnitParameter` with an unattributed `not a callable function`
(`list.getCount` is `undefined`). The empty state the game itself builds for a
session without a list is `StructureBuilder.buildDataList()` plus
`setDataArray([])` — the stock `EnemyList`/`AllyList` fallbacks do exactly that
at `singleton\singleton-unitlist.js:120`/`:144` — so the port answers that
object. A session that never loaded an original save holds no unit, and this
port never loads one (`export_original_save`/`import_original_save` answer
`Unsupported`).

### The stop is the current map object's enemy list

With the empty player list answered, `FilterControl.getAliveListArray`
(`singleton\singleton-unitlist.js:272`) bundles `PlayerList.getAliveList`,
`EnemyList.getAliveList` and `AllyList.getAliveList`. `EnemyList.getMainList`
guards with `typeof session.getEnemyList === 'undefined'` — a proxy `get` trap
fires on that `typeof`, so a declared-and-refusing member is correct behaviour —
and the retail run stops there:

```
srpgstudio: ScriptCall_Enter failed: srpg: ScriptCall_Enter: TypeError:
srpgstudio: game session does not declare "getEnemyList"; the object answers
only its type-library interface's members
```

`getEnemyList` reads `[session+0x28C]` and wraps the value through `0x423E20`
against the cache cell `0x50330C`; the ally getter reads `[session+0x290]` and
`getGuestList` reads `[[session+0x264]+0x294]`, so the guest list is a record
cell rather than a map-object cell. **Corrected below** (2026-12-11): the cell
that guards all of them, `[session+0x264]`, is the installed `0x320`-byte record
itself, and `session+0x28C`/`+0x290` are the map object's `+0x3C`/`+0x40` — the
record's `+0x228`/`+0x230` list pointers, which `0x418A50` copies there. The
`+0x28C`/`+0x290` text cells belong to the record, not to the map object, so the
two reads never shared a layout.

### Why no battle-setup frame can be committed yet

Unchanged in kind, and now named at its two inputs:

- `MapLayer.drawMapLayer` → `session.drawMapSet(0, 0)` draws the visible map
  chips. `0x43DDC0` forwards to `0x403FC0`; behind it sit the record's cell
  words and the chip lists. **Superseded 2026-12-11:** the cell word decodes
  (`chip = bits 16..27`, `selector = bits 28..31`) and the selector picks one
  of the sixteen class-`0x12C` lists at `[0x503270]+0x490`; what stays open is
  the `0x12C` record's own picture layout, not the cell. `0x403FC0` also gates
  on map state 0 (`0x403FCE`), which `setMapState` writes. The chip graphics
  handle `getMapChipGraphicsHandle` (slot 56) only allocates a search object
  (`0x43DC20`) and is not a pool record.
- `root.drawAsyncEventData` (`0x426810`) is **not** the screen effect: it sets
  the draw layer to 2 (`0x448710(&session+0x56F74, 2)`), then draws the async
  event object `session+0x56F68` twice through `0x448FB0`, once at
  `session+0x56F30`/`+0x56F34` on layer 1 and once at the map scroll origin
  `session+0x258`/`+0x25C` on layer 0, with an optional blend block
  (`[session+0x571FC]` non-zero and `[0x503270]+0x410` non-zero →
  `0x41BD60` + vtable `+0x60`). The full-screen fade is JS-side
  (`MapLayer._drawColor` → `_effectMotion.drawScreenColor()`, guarded by
  `_effectMotion === null`), not this handler. `setEffectAllRange(true)`
  stores alpha `255` / range `ALL` (`executive\executive-scenemanager.js:135`)
  and the port stores both. What stays unbuilt is the async event object, not
  a `Visual` variant.

`drawUnitSet` is the unit renderer behind the five-argument member (see
"### The unit draw member" below): `_checkUnitParameter` runs before any unit
exists; the units' char-chip cells draw from the original char-chip block
(`data.dts` bulk group 0, `crate::unit_chip`), while `MapLayer.drawUnitLayer`
also draws the marking/range/light panels from unit and cursor state the port
does not carry, so those panels stay unbuilt.

### Corrections to the earlier sections

- The stop recorded as `IScriptMapInfo.custom` (2026-12-10, first section) is
  passed: the start record's `+0x290` text is zero length, so `custom` answers
  the empty extension object and `SortieSetting.isNGForceSortie` sees
  `undefined`. A record whose text is not empty still fails by name.
- The stop after that, `session.setStartEndType`, is now answered; the run
  reaches `session.getEnemyList` instead.
- The `P2A-*` wrapper patch is gone and the ten traces are `log::debug!`
  (`RUST_LOG=debug`), so the stop lines quoted above lose their `P2A-enter:`
  prefix and the `P2A-MAP`/`P2A-SHOP`/`P2A-DIFF` prints of the earlier runs no
  longer appear on stderr.

## The map object's cell layout, and the ten list members

Same copy (`game.exe` 1.316), same read-only static rule. Addresses are virtual
addresses (image base `0x400000`). This section resolves the question the
previous section left open — which object `[session+0x264]` holds — and answers
the nine record-backed list members from their measured counts.

### `[session+0x264]` is the installed record, and `session+0x250` is the map object

`0x418A50` is called with `ecx = [session+0x250]` at every one of its five call
sites (`0x41668B`, `0x416AA1`, `0x417434`, `0x427B9B`, `0x4392DB`; two of them
written out as `lea ecx, [esi + 0x250]`), so its `this` is the map object that
sits inline in the session at `+0x250`, and its `[this+0x3C]`/`[this+0x40]`
writes land on `session+0x28C`/`+0x290`. The reset `0x418730` zeroes the same
object's `+0x3C`/`+0x40` and clears `[this+0x14]`, which is `session+0x264`.

The install writes, in this order (`0x418A50`):

| Map-object cell | Session cell | Written from | Meaning |
| --- | --- | --- | --- |
| `+0x14` | `+0x264` | the record `0x47F270`/`0x47FCxx` builds, `+8` = the list index | the current `0x320`-byte class-`0x190` record |
| `+0x3C` | `+0x28C` | `[record+0x228]` | the enemy list (`getEnemyList` `0x43D3A0`) |
| `+0x40` | `+0x290` | `[record+0x230]` | the ally list (`getAllyList` `0x43D3D0`) |
| `+0x44` | `+0x294` | copied from `[record+0x238]` via `0x418D80` | a map-object copy of the place-event list |
| `+0x48`…`+0x54` | `+0x298`…`+0x2A4` | `[record+0x23C]`…`[record+0x248]` | the same for the other five event lists |

`0x418D80(ecx = source, edx = destination)` clears the destination list and
appends a fresh element per source element (`[edi+4]` is walked, `[ebx+4]` is
cleared and refilled), which is why the map object holds copies rather than
pointers there.

`getGuestList` (`0x43D400`) does **not** read the map object: it reloads
`edx = [session+0x264]` and reads `[edx+0x294]`, so the guest list is the
record's own cell. The six event members likewise read the record, not the map
object: `getPlaceEventList` `0x43D430` reads `[record+0x238]` and
`getCommunicationEventList` `0x43D570` reads `[record+0x24C]`. The guard every
one of them shares is the null check on `[session+0x264]`; a null record answers
a null out-parameter, which is the null the stock `EnemyList`/`AllyList`
fallbacks test with `typeof … === 'undefined'`.

### The nine members, one record cell each

The member table is in the `IScriptGameSession` name table (see the section
above). Ordered, the list members are: `getPlayerList` (7, the meta session's
total list), `getEnemyList` (8), `getAllyList` (9), `getGuestList` (10),
`getPlaceEventList` (11), `getAutoEventList` (12), `getTalkEventList` (13),
`getOpeningEventList` (14), `getEndingEventList` (15),
`getCommunicationEventList` (16) and `getMapCommonEventList` (17). The previous
table omitted `getEndingEventList` and so mislabelled `+0x248`/`+0x24C`.

| Member | Slot | Body | Reads |
| --- | --- | --- | --- |
| `getEnemyList` | 8 | `0x43D3A0` | `[session+0x28C]` = record `+0x228` |
| `getAllyList` | 9 | `0x43D3D0` | `[session+0x290]` = record `+0x230` |
| `getGuestList` | 10 | `0x43D400` | `[record+0x294]` |
| `getPlaceEventList` | 11 | `0x43D430` | `[record+0x238]` |
| `getAutoEventList` | 12 | `0x43D470` | `[record+0x23C]` |
| `getTalkEventList` | 13 | `0x43D4B0` | `[record+0x240]` |
| `getOpeningEventList` | 14 | `0x43D4F0` | `[record+0x244]` |
| `getEndingEventList` | 15 | `0x43D530` | `[record+0x248]` |
| `getCommunicationEventList` | 16 | `0x43D570` | `[record+0x24C]` |
| `getMapCommonEventList` | 17 | `0x43D5B0` | `[[session+0x56F88]+0] + 0x1C`, not a record cell |

The per-member cache cells (`0x50330C` enemy, `0x503310` ally, `0x503314`
guest, `0x503318`…`0x50332C` the six event lists) are **not** interface ids:
`0x423E20(ecx = cache cell, edx = native list)` lazily builds one 16-byte holder
(vtable `0x4DF424`, refcount `+8`, payload `+0xC`) and registers it with the
script engine's template `0x4E34EC` and the script manager `[0x50323C]`. The
answer is therefore the engine's generic list object, which every
`AllUnitList.*` reader walks with `getCount`/`getData`
(`singleton\singleton-unitlist.js:65`).

### The six event lists are the record's `+0x238`..`+0x24C`

`0x47FF3C..0x47FF9E` reads six class-`0x1F4` lists into `+0x238`, `+0x23C`,
`+0x240`, `+0x244`, `+0x248`, `+0x24C` in that order, immediately after the
three class-0 lists `+0x22C`, `+0x234`, `+0x298` (`0x47FEDE`, `0x47FEED`,
`0x47FF0B`). That order is the order the six event members above read them in,
so the walk can keep the six counts and know which member each one serves.

### The cell words, measured

The start map (`+8` index 1, the `OP` map, end `0x4587AC`, `25x18`) carries
`width * height = 450` words in each of its two arrays. The words are one
ascending low-half id plus a constant high half: cell 1 is `0x2002_0001` and
cell 25 is `0x2002_0100`, so the low `u16` is the chip id. The second array is
the same word with the high half `0x3002`, i.e. the two arrays differ only in
that bit. This is a measurement of the values, not of the renderer: `0x403FC0`
→ `0x4060B0` → `0x4062D0` is a scroll-aware blitter that also reads
`session+0xF08`/`+0xF0C` (chip width/height), `session+0x258`/`+0x25C` (the
scroll origin) and `[0x503108]`/`[0x503110]`, and the chip picture behind it is
still the unread set.

**Erratum 2026-12-11 (supersedes the low-half reading above).** The blitter's
own decode (`0x40672A..0x406740`, the same at `0x4064A6..0x4064BD`) is
`ecu = word >> 16`, `chip = ecx & 0xFFF`, `selector = (ecx >> 12) & 0xF`. The
low `u16` is not read on this path at all, so the start map's ascending low
half is a terrain-like id, not the chip picture. The selector routes the cell:

| Selector | List | `+0x224` pass |
| --- | --- | --- |
| `0`/`1` | `[0x503270]+0x4D0` | `1` skips (`0x4064F9`) |
| `2`/`3` | `[0x503270]+0x490` | `3` skips |
| `4`/`5` | none — the cell is skipped (`0x4064E1`/`0x4064EB`, `0x4067CC`) | — |

The chosen list is a node list; the blitter loads its head (`0x4067B2` for the
`+0x224` pass, `0x4064A6`'s block for `+0x220`) and walks it comparing
`[node+8]` with the chip id (`0x4067C0`). An empty list or a missed id skips
the cell, so a map whose chip lists are empty draws nothing and answers
`undefined`.

The start map measures selector `2` in its first array and `3` in its second
(`0x2002_xxxx` / `0x3002_xxxx`), so both arrays read the `+0x490` list. The
lists themselves are project-side: `0x492020`/`0x49202B` zero sixteen pointers
at `+0x490` and sixteen at `+0x4D0`, and the section loader `0x495250` fills
sixteen class-`0x12C` lists at `+0x490` (then two class-`0x12D` at `+0x510`,
fifteen class-`0x12E` at `+0x520`, class-`0x12F` at `+0x598` and class-`0x130`
at `+0x5A0`). No loader in this image fills the `+0x4D0` block, so selector
`0`/`1` cells have no list here. The `0x12C` node carries the chip id at `+8`,
a name at `+0xC`, a frame list at `+0x1C` and sheet words at
`+0x28`/`+0x2C`/`+0x30` (read by `0x4068B0`), and the chip graphics handle
`getMapChipGraphicsHandle` (slot 56, `0x43DC20`) allocates a fresh `0x3C`-byte
search object rather than returning a pool record.

The map blit's own gate is map state 0: `0x403FC0` returns before either array
when `[0x502FB4]+0x268` is clear (`0x403FCE`, repeated at `0x4060F4`), and
`setMapState(index, value)` (slot 49, `0x43E000`) is that word's only writer —
`[session + 4*index + 0x268] = (value == -1)` for `index <= 8`. `isMapState`
(slot 50, `0x43E030`) answers `-1` for a clear word and `0` for a set one.
`drawMapGrid` (`0x43DDD0`) has no such gate either: it draws the cell grid
through the device's line slot whenever a record is installed, with the call's
two arguments as colour and alpha (`drawMapGrid(0x0, 64)` is a semi-transparent
black). The unit member `drawUnitSet` (`0x43DF90`) also ignores the map state;
it is described in the next subsection.

### The unit draw member (`drawUnitSet`, `0x43DF90`)

The three draw members are distinguished by the script dispatch's argument
convention: the engine pushes `(argc, arguments...)` and each body pops `argc`
plus its declared arguments. `0x43DDD0` pops `argc` + 2 and uses its two
arguments as the line colour and alpha, which is `drawMapGrid(0x0, 64)`'s
semi-transparent black grid; `0x43DF90` pops `argc` + 5 and reads exactly the
two animation indices `drawUnitSet(true, true, true, index, index2)` passes
(`[ebp+0x18]`/`[ebp+0x1C]`, bounded by `[0x50302C]`); `0x43DF70` pops `argc`
alone and reads no argument, so it is an internal helper no script member
reaches. The earlier assignment of `0x43DDD0` to `drawUnitSet` (2026-12-11)
contradicted those shapes and is corrected here.

`drawUnitSet` publishes the two indices at `session+0x56F4C`/`+0x56F50` and runs
the unit renderer `0x404190`, which walks the session's four lists (player
`+0x1FC`, enemy `+0x28C`, ally `+0x290`, guest `+0x294`; the guest list joins
only in the four-list arm `0x4041FE`). The per-unit placement
(`0x4044F5..0x404558`, repeated for the team passes) is

```text
xPixel = [session+0xF08] * unit+0x48 - [session+0x258] + unit+0x29C + [0x5102C8] - 8
yPixel = [session+0xF0C] * unit+0x4C - [session+0x25C] + unit+0x2A0 + [0x5102CC] - 8
```

with `session+0xF08`/`+0xF0C` the chip cell size, `session+0x258`/`+0x25C` the
scroll origin and `[0x5102C8]`/`[0x5102CC]` the blitter's window offset
(`0x405D70` re-applies the same sum before its cull test).

The sprite: the class record's `+0x10`/`+0x14` graphics pair is passed through
`0x405D10`, which substitutes the unit's `u16` `+0xE8` keyword into the low
word when it is not `0xFFFF`; `0x48E660` searches the unit chip graphics block
`[0x503270]+0x4D0`'s list `1` for the record whose `+8` matches. The
class-`0x12C` record carries the sheet words `+0x28`/`+0x2C`/`+0x30`, the
row/column frame tables `+0x304`/`+0x3FC` and the frame list `+0x1C` the
blitter `0x4068B0` slices into the cell rect. **This copy's data section
carries no class-`0x12C` chip block at all**: the header `+0x10` bit-0 arm
`0x45CF2F` routes the retail chain around the sixteen-list read, a scan of the
section between the map list's end (`0xB91FEE`) and the base-data block finds
no sixteen-list run with named records, and the store run carries scripts and
UI PNGs only. The lookup therefore answers null for every unit on this copy —
the native empty state — and no sprite sheet exists for the port to upload. The port implements the walk, the placement and
the lookup inputs, and names that missing block; the unit cells the renderer
also reads (`+0x29C`/`+0x2A0` slide offsets, `+0x1A4`/`+0x1C0`/`+0x27C` draw
guards) are not retained by the map walk yet.

### Measured on this copy

The start map's cells, and the two list counts the battle-setup entry walks:

```
map_list_start_lists=sub_lists[4, 4, 1, 1, 0, 0] tail_events[0, 3, 0, 1, 0, 0]
```

so the entry meets one enemy, no ally and no guest, and the opening event list
carries one entry. `tests/project.rs` pins both arrays.

### The unit element's own cells, measured

The three class-0 lists answer their elements through the `IScriptUnit` wrapper
(table `0x14E044`, 102 methods, vtable `0x4DFB04`; `[wrapper+4]` is the element),
and each member reads one cell: `getParamValue` (`0x42CAF0`, slot 43) answers
`element + 0xC + i*4` for `i <= 0xA` — the eleven words the `0x483A10` loader
reads into the record at tag `>= 0x418` (`0x28` bytes below it, where the
eleventh word is never written) — and `getItem(i)` (`0x42C3B0`, slot 45) reads
the runtime pointer at `element + 0x1FC + 4*i` for `i <= 0x13`. The save writer
(`0x475390`) stores each pointer's id into the record's `+0x58` block
(`0x50` bytes, twenty words, `-1` for a null slot), so that block is the
item-id array; the player-mode loader zeroes the runtime pointers
(`0x475FDF..0x476005`) and never resolves the ids. `saveMhp` (`0x42BE50`,
slot 41) writes the `+0x2B8` cache and `getClass` (`0x42C4C0`, slot 14)
resolves the `+0x54` class id through the session class list at
`[0x503270]+0x1FC` (`[node+8]` id, `[node+0x144]` object).

On this copy the start map's one enemy (`unit_name_probe`, `10,9`, class id `0`)
carries item ids `[16, -1 x19]` and parameter words
`[23, 18, 18, 14, 10, 7, 5, 4, 7, 1, 6]` (MHP matches the `+0x168` hp cell).
`tests/project.rs` pins both arrays; `tests/host_api.rs` pins the members over a
synthetic element.

## The class record behind `IScriptUnit.getClass`

Appended by the narrow forensic probe for the battle-setup stop. Same copy
(`game.exe` 1.316), same read-only static rule. Addresses are virtual addresses
(image base `0x400000`). The probe disassembler is
`~/.pc2android/analysis/srpg-getclass/disasm.py` (PE section mapping plus
capstone 5; it lives outside this repository and writes nothing).

### What `0x42C4C0` reads

The function is the unit member that resolves the element's class id in the
session class list. Its whole body:

```
0042C4C0  push ebp
0042C4C1  mov ebp, esp
0042C4C3  mov ecx, [ebp + 8]        ; arg0: IScriptUnit wrapper
0042C4C6  mov ecx, [ecx + 4]        ; wrapper+4: the unit element
0042C4C9  call 0x401090             ; eax = effective class id
0042C4CE  mov ecx, [0x503270]       ; base data singleton
0042C4D4  mov ecx, [ecx + 0x1FC]    ; the class list (class-1 records)
0042C4DA  mov ecx, [ecx + 4]        ; list sentinel
0042C4DD  mov edx, [ecx + 4]        ; first node
0042C4E0  mov ecx, edx
0042C4E2  test ecx, ecx
0042C4E4  je 0x42C4F2
0042C4E6  cmp [ecx + 8], eax        ; node+8 == class id?
0042C4E9  je 0x42C4F4
0042C4EB  mov ecx, [ecx + 4]        ; node+4: next
0042C4EE  test ecx, ecx
0042C4F0  jne 0x42C4E6
0042C4F2  mov ecx, edx               ; unmatched: fall back to the head node
0042C4F4  push esi
0042C4F5  mov esi, [ecx + 0x144]    ; the IScriptClass object
0042C4FB  test esi, esi
0042C4FD  je 0x42C505
0042C4FF  mov eax, [esi]
0042C501  push esi
0042C502  call [eax + 4]            ; AddRef
0042C505  mov eax, [ebp + 0xC]      ; arg1: out pointer
0042C508  mov [eax], esi
0042C50A  xor eax, eax               ; S_OK
0042C50C  pop esi
0042C50D  pop ebp
0042C50E  ret 8
```

| Read | Width | Meaning |
| --- | --- | --- |
| `[arg0+4]` | 4 | the unit element |
| `[element+0x54]` | 4 | class id, via `0x401090` |
| `[element+0x288]`, `[element+0x280]` | 4 | when `+0x288 != 0` and `+0x280 != -2`, `0x401090` rewrites the id from the `project+0x2A4` list (`[node+8] == element+0x280`, answer `[node+0x20]`) |
| `[0x503270]+0x1FC` | 4 | the class list object |
| `[list+4]`, `[node+4]` | 4 | list sentinel and next links |
| `[node+8]` | 4 | record id compared with the class id |
| `[node+0x144]` | 4 | the `IScriptClass` object; AddRef'd and returned through arg1 |

`0x42C4C0` reads **no other class-record field**. In particular it does not
read `+0xC`, `+0x1C`, `+0x28` or `+0x304`; those belong to other objects (see
the corrections below). The vtable entry is `0x4DFB04+0x48`, i.e. slot 18 of
the `IScriptUnit` function table: seven COM prologue entries plus method 11.
The earlier "slot 14" in this document was a miscount.

### Which records the list holds

`0x494160` loads the base-data list block. Its first calls pin the offsets:

```
push 0      ; class 0 -> project+0x1F8
push 1      ; class 1 -> project+0x1FC
push 2      ; class 2 -> project+0x200
```

so `[0x503270]+0x1FC` is the **class-1 data list**, not a class-0 container.
`0x48C98C` is the class-1 case of the record factory: it allocates `0x168`
bytes, sets vtable `0x4E1D0C` and zeroes the tail. The record's `load` is
vtable slot 2 = `0x477240`.

### The class-1 record (`0x168` bytes, load `0x477240`)

Every entry below is a store performed by the load; a "list N" entry is a
`loadDataList` call (`0x48F120`) with class id N, and a "text" entry is
`0x48EFD0`.

| Offset | Width | Meaning | Load site |
| --- | --- | --- | --- |
| `+0x08` | 4 | record id; the list key `0x42C4C0` matches | `0x48F194` |
| `+0x10`, `+0x14` | 4 + 4 | graphics handle pair; constructor defaults `0`, `0x20000` | `0x4773F5..0x47740B` |
| `+0x18` | text | first text | `0x47740E` |
| `+0x1C` | text | second text | `0x477413` |
| `+0x20` | 4 | class type; `0x414F88` accepts only `0`, `1` and `2` | `0x477257` |
| `+0x24` | 4 | variant/tag; `0x477430` rewrites `0 -> 1 -> 2 -> 4` while moving the motion pair | `0x477266` |
| `+0x28` | 4 | third leading word (a flag or option word) | `0x477275` |
| `+0x30`, `+0x34` | 4 + 4 | motion/anime pair candidate; defaults `0`, `0x20000` | `0x477288` |
| `+0x48`, `+0x4C` | 4 + 4 | two words; `getMaxLv` candidates | `0x47729A`, `0x4772A9` |
| `+0x50` | 4 | version-gated word; `getBonusExp` candidate | `0x477312` |
| `+0x54` | list `0x9CA` | one reference list | `0x47736F` |
| `+0x58`, `+0x5C` | list `0x9C6` | two reference lists | `0x47731D`, `0x47732C` |
| `+0x60` | list `0x9C6` | third reference list, version `>= 0x461` | `0x4772BF` |
| `+0x64` | 4 | word; `getClassOption` candidate | `0x47735A` |
| `+0x6C` | 11 x 4 | parameter base table | `0x47733E` -> `0x483B50` |
| `+0x98` | 11 x 4 | parameter growth table | `0x477348` -> `0x483B50` |
| `+0xC4`, `+0xC8`, `+0xCC` | list `0x9D0` | three reference lists, version `>= 0x43F`; older copies build three arrays instead (`0x476AA0`) | `0x476AA0` |
| `+0xD0` | 4 | object created and loaded here; `getPrototypeInfo` candidate | `0x47737E..0x4773DA` |
| `+0xD4` | 11 x 4 | maximum-parameter table | `0x477430` -> `0x474860` |
| `+0x130` | text | third text | `0x4773E5` |
| `+0x144` | 4 | `IScriptClass` object pointer; the constructor zeroes it and the load does not write it, the binder `0x4778D0` creates it after the load (see below) | `0x48CA09` |

### The parameter tables

Three 11-word (`0x2C`-byte) tables, indexed `0..10` in the same order as
`IScriptUnit.getParamValue` (`element+0xC+4*i`):

* `+0x6C` - base parameters. `0x483B50` first reads a presence word: a
  non-zero word stores eleven zeros (`0x483B91..0x483BD6`), zero reads the
  eleven words. `0x45D860` takes the sign of each entry into the ceiling for
  that index: non-negative uses `+0xD4[i]`, negative uses `unit[i] - entry`
  (`0x45D901..0x45D936`). `0x45DAB0` applies the table to the unit's
  `+0xC..+0x34`, adding the entry or its negation depending on its flag
  argument (`0x45DB41..0x45DB5C`).
* `+0x98` - the same 11-word encoding and reader (`0x483B50`). The consumer is
  not located; by position and by the interface list it is the growth array.
* `+0xD4` - maximum parameters. `0x474860` copies `0x2C` bytes from the
  section; for version `< 0x418` it copies only nine words and writes `0x1E`
  (30) to indices 9 and 10 (`0x4748B9..0x4748C0`). `0x45D860` clamps each of
  the unit's eleven stats to this table, flooring the first at 1 and the rest
  at 0 (`0x45D971..0x45DA9C`).

Every entry is a signed 32-bit integer: the clamp compares with `jns/jl`,
divides with `idiv`, and the base table's sign selects add versus subtract.
No string or boolean lives in these tables; the flag-like words are the
leading `+0x20` (`0/1/2`), `+0x24` (tag) and `+0x64`/`+0x50` words. The
eleven kinds follow the unit's `getParamValue` order; index 0 is the measured
MHP cell (`+0x168` on the unit), the remaining kind names are not proven by
this probe.

### Members the returned object can answer

The `IScriptClass` descriptor list (file offset `0x14EC74`, interface hash
`0x0F3C`) names sixteen members: `getEquipmentWeaponTypeReferenceList`,
`getClassMotionFlag`, `getClassType`, `isClassTypeMatched`, `getClassOption`,
`getBonusExp`, `getRaceReferenceList`, `getClassRank`, `getParameterBonus`,
`getClassAnime`, `getMotionIdCollection`, `getMaxParameter`, `getMaxLv`,
`getPrototypeInfo`, `getPrototypeGrowthArray`, `getCharChipLoopType`.

| Member | Offset | Evidence and status |
| --- | --- | --- |
| `getClassType` | `+0x20` | field is loaded (`0x477257`) and `0x414F88` accepts exactly `0/1/2`; binding to the member name is inferred |
| `isClassTypeMatched` | `+0x20` | same comparison family as `0x414F88`; inferred |
| `getParameterBonus(i)` | `+0x6C + 4*i` | table proven as the stat modifier by `0x45D860`/`0x45DAB0`; member binding inferred |
| `getMaxParameter(i)` | `+0xD4 + 4*i` | table proven as the stat ceiling by `0x45D860`; member binding inferred |
| `getPrototypeGrowthArray(i)` | `+0x98 + 4*i` | eleven-word table with the same reader; name-to-offset binding not proven |
| `getPrototypeInfo` | `+0xD0` | object field and its `load`; member binding not proven |
| `getBonusExp` | `+0x50` | only version-gated scalar left unclaimed; inferred |
| `getMaxLv` | `+0x48` or `+0x4C` | one of the two words; which one is not proven |
| `getClassOption` / `getClassMotionFlag` / `getClassRank` | `+0x64`, `+0x28`, `+0x24` | candidate words only; not proven |
| `getClassAnime` | `+0x30/+0x34`, `+0x38/+0x3C`, `+0x40/+0x44` | slot 22 (`0x42DBE0`) reads the three pairs indexed by its argument and resolves the packed id in the base-data lists at `[0x503270]+0x130`/`+0x138`; that resolution is not decoded |
| `getMotionIdCollection` | - | no candidate cell; the `+0x58`/`+0x5C`/`+0x60` `0x9C6` id lists feed the three reference lists instead |
| `getEquipmentWeaponTypeReferenceList` / `getRaceReferenceList` | `+0x150` / `+0x158` | the binder `0x4778D0` builds both as `CScriptReferenceList`s over the `+0x5C`/`+0x60` id lists (classes `0xCB`/`0xDD`); which is which is not proven (the `+0x154` list over `+0x58` is the class-4 skill list) |
| `getCharChipLoopType` | - | no candidate field yet |

No `name` member appears in the `IScriptClass` typelib list, but the wrapper
itself answers `getName`/`getDescription` from the `+0x18`/`+0x1C` texts (slots 8
and 9, `0x42D8C0`/`0x42D950`; retail reads them on class objects). The typelib
table is therefore not the wrapper's full member set — see "The class wrapper's
`getSkillReferenceList`" below.

### Corrections to the earlier stop note

* `+0xC` is not a class-1 field. Neither `0x48C98C` nor `0x477240` touches it;
  it belongs to the class-`0x12C` chip record, a different data class.
* `+0x1C` **is** a field, but it is a length-prefixed text (`0x477413` ->
  `0x48EFD0`), not a frame list. The frame list at `+0x1C` belongs to the
  class-`0x12C` chip record.
* `+0x28` is a single 32-bit word of this record (`0x477275`).
* `getEquipmentWeaponTypeReferenceList`/`getRaceReferenceList` are **not** over
  the `+0xC4`/`+0xC8`/`+0xCC` `0x9D0` lists. The binder `0x4778D0` creates three
  `CScriptReferenceList` objects at `+0x150`/`+0x154`/`+0x158` over the
  `+0x5C`/`+0x58`/`+0x60` `0x9C6` id lists; which of `+0x150`/`+0x158` is which
  member remains unproven, and the class-4 list at `+0x154` is the class's
  skill list (see "The class wrapper's `getSkillReferenceList`" below).
* `+0x304` is a **session** field, not a record field. `0x4068F3` and
  `0x430432` form it as `[0x502FB4]+0x304` and pair it with
  `[session+0x270]`; the class-1 record is only `0x168` bytes.

## The skill reference list behind `IScriptUnit.getSkillReferenceList`

Appended by the narrow probe for the battle-setup stop that followed
`getParameterBonus`. Same copy (`game.exe` 1.316), same read-only static rule.
Addresses are virtual addresses (image base `0x400000`); the disassembler is
`~/.pc2android/analysis/srpg-getclass/disasm.py`.

### The member

`IScriptUnit.getSkillReferenceList` is slot 45 of the wrapper vtable
(`0x4DFB04`) and its body is `0x42D2F0`:

```
0042D2F0  push ebp
0042D2F1  mov ebp, esp
0042D2F3  mov eax, [ebp + 8]        ; arg0: IScriptUnit wrapper
0042D2F7  mov eax, [eax + 4]        ; the class-0 element
0042D2FA  mov esi, [eax + 0x1B4]    ; the IScriptReferenceList object
0042D300  test esi, esi
0042D302  je 0x42D30A
0042D304  mov eax, [esi]
0042D306  push esi
0042D307  call [eax + 4]            ; AddRef
0042D30A  mov eax, [ebp + 0xC]      ; arg1: out pointer
0042D30D  mov [eax], esi
0042D30F  xor eax, eax               ; S_OK
0042D311  pop esi
0042D312  pop ebp
0042D313  ret 8
```

so the member answers the element cell `+0x1B4` (null when the cell is null),
exactly like `getClass` answers `[node+0x144]`.

### The object at `+0x1B4`

The class-0 constructor `0x4767C0` builds it next to the two wrappers it also
stores on the element:

| Element cell | Object | Constructor site |
| --- | --- | --- |
| `+0x1A8` | a 0x14-byte `IScriptUnit` wrapper (vtable `0x4DFB04`, `[object+4] = element`) | `0x4767E8..0x476839` |
| `+0x1B0` | a 0x3C-byte wrapper (vtable `0x4DEF38`, `[object+4] = element+0xB0`) | `0x47683A..0x47688E` |
| `+0x1B4` | the 0x248-byte reference list (vtable `0x4E02DC`) | `0x47688E..0x47690E` |

The reference-list constructor stores:

| Cell | Value |
| --- | --- |
| `+0x234` | `[[0x503270]+0x10]` — the **class-4** data list (`0x494160` loads class 4 into base-data `+0x10` = project `+0x208`) |
| `+0x238` | `[element+0x144]` — the element's own `0x9C6` id list |
| `+0x23C` | `4` — the data class the list resolves in |
| `+0x240` | `1` |
| `+0x244` | a script object built through `[0x50323C]` slot `0x18` (vtable `0x4E2D1C`) |

### `IScriptReferenceList`

The typelib table at file offset `0x155140` (`tag 0x39D0`) declares exactly
three methods, in order: `getTypeData`, `getTypeCount`, `getHiddenCount`. The
bodies live on the `0x4E02DC` vtable; slots 8, 9 and 10 are `0x428060`,
`0x428220` and `0x428280`:

- `0x428060` (`getTypeData(i)`): bounds `i` by the `+0x238` node count, walks
  to the i-th node, reads the id at `node+0xC` (low 16 bits; `node+0xE` is the
  high word the `+0x23C == 0xCB` branch uses), resolves `[node+8] == id` in the
  class-4 list (`+0x234`, or `[0x503270]+0x220+4*high` for `0xCB`) and answers
  that record's **`+0x1A8`** script object, AddRef'd; a null list, an
  out-of-range index or an unresolved id answers null. When `+0x23C == 0` it
  instead resolves the id through `0x40D040` and the class-0 list
  (`[0x503270]+0x1F8`), also answering `[node+0x1A8]`.
- `0x428220` (`getTypeCount`): counts the `+0x238` node list (`+0x234`'s nodes
  only when `+0x238` is null).
- `0x428280` (`getHiddenCount`): for `+0x23C` in `{4, 5}` it walks the same
  ids, resolves each record and counts the entries the record hides.

### Measured on this copy

The start map's one enemy (record 63, `unit_name_probe`, class id `0`) carries an
**empty** `+0x144` `0x9C6` list, so `getTypeCount` answers 0 and the retail
`_pushSkillValue` loop never reaches `getTypeData`. `tests/project.rs` pins the
count (`PlaceUnit::skill_reference_count`); `tests/host_api.rs` pins the member
over a synthetic element with a non-zero count (and the named `getTypeData`
refusal).

### The class wrapper's `getSkillReferenceList` (slot 21)

`unit.getClass()` answers `[class node+0x144]`. The writer is now located: the
post-load pass `0x4596A5..0x4596C1` walks the class-1 list
`[0x503270]+0x1FC` and calls `0x4778D0` on every record. That function is the
class-1 record's script binder; it creates, in order:

| Record cell | Object | Constructor site |
| --- | --- | --- |
| `+0x144` | 0x10-byte `CScriptClass` wrapper (vtable `0x4DEACC`, `[+4]` = record, `+8 = 1`, `+0xC` script template `0x4E362C`) | `0x4778F8..0x47793D` |
| `+0x148` | 0x3C-byte `CScriptParameter` (vtable `0x4DEF38`) over the base table `+0x6C` | `0x477943..0x47798E` |
| `+0x14C` | the same parameter wrapper over the growth table `+0x98` | `0x477994..0x4779E2` |
| `+0x150` | `CScriptReferenceList` (vtable `0x4E02DC`): `+0x234 = [[0x503270]+0x220]`, `+0x238 = [record+0x5C]`, `+0x23C = 0xCB` | `0x477A04..0x477A39` |
| `+0x154` | the same list: `+0x234 = [[0x503270]+0x208]` (**class 4, skills**), `+0x238 = [record+0x58]`, `+0x23C = 4` | `0x477A52..0x477AB1` |
| `+0x158` | the same list: `+0x234 = [[0x503270]+0x29C]`, `+0x238 = [record+0x60]`, `+0x23C = 0xDD` | `0x477AD0..0x477B31` |
| `+0x15C` | the `0x46F8C0` object over the `+0x130` text | `0x477B4C..0x477B6E` |

The wrapper's vtable is identified by its RTTI complete object locator:
`[0x4DEAC8] = 0x4F2500`, whose type descriptor reads
`.?AVCScriptClass@@` (the same walk gives `.?AVCScriptUnit@@` for `0x4DFB04`,
`.?AVCScriptReferenceList@@` for `0x4E02DC` and `.?AVCScriptParameter@@` for
`0x4DEF38`). Its class hierarchy is `IUnknown`, `IDispatch`, `IScriptClass`,
and the `IScriptClass` methods start at slot 7. Slot 21 (`0x42DBB0`) answers
`[record+0x154]` AddRef'd — the class-side analogue of `0x42D2F0`
(`[element+0x1B4]`). The neighbouring reference-list slots are 11 (`0x42DAE0`,
`+0x150`) and 17 (`0x42DB80`, `+0x158`); slot 29 (`0x42E040`) answers the
`+0x15C` object, which is not a reference list.

The `IScriptClass` typelib table (`0x14EC5C`) does not name this member, but
the wrapper implements more than the table names: retail reads `getName`
(`+0x18`, slot 8 `0x42D8C0`) and `getDescription` (`+0x1C`, slot 9 `0x42D950`)
the same way (`singleton\singleton-rendercontrol.js`,
`screen\screen-unitmenu.js`), and `_pushObjectSkill`'s `ObjectType.CLASS` arm
calls `getSkillReferenceList` on the class object
(`singleton\singleton-skillcontrol.js:280`). Of the three reference lists,
`+0x154` is the only one resolving the class-4 (skill) data list and the one
built over `+0x58`, so slot 21 is the class's skill list; `+0x150`/`+0x158`
remain the unproven weapon-type/race pair.

Measured on this copy: the enemy's `+0x54` id is `0`, which resolves to class
record 0; that record carries an empty `+0x58` list, so `getTypeCount`
(`0x428220`) answers 0 and the retail `_pushSkillValue` loop does not reach
`getTypeData` on the class either. `tests/host_api.rs` pins the count and the
named `getTypeData` refusal over a synthetic class record.

Corrections: the `+0x58`/`+0x5C`/`+0x60` `0x9C6` lists are the id sources of
the three reference lists above, not anime/motion lists; the three `0x9D0`
lists at `+0xC4`/`+0xC8`/`+0xCC` are built as arrays by `0x476AA0` and are not
these reference-list objects.

### Erratum: the measured member slots

Reading the `0x4DFB04` table directly (slot 18 = `0x42C4C0` `getClass`, 33 =
`0x42BD90` `getLv`, 35 = `0x42BDD0` `getExp`, 37 = `0x42BE10` `getHp`, 60 =
`0x42D070` `getClassUpCount`, 63 = `0x42BE70` `getMapX` all match) puts three
earlier slot numbers off by a few entries: `saveMhp` is slot **39**
(`0x42BE50`), `setParamValue` **41** (`0x42CB60`), `getParamValue` **40**
(`0x42CAF0`), `setItem` **43**, `clearItem` **44** and `getItem` **42**
(`0x42C3B0`) — the bodies are the ones the earlier sections name, only the
counts were off. `getSkillReferenceList` is slot 45 (`0x42D2F0`).

## The turn-state list behind `IScriptUnit.getTurnStateList`

Appended by the narrow probe for the battle-setup stop that followed the
class object's `getSkillReferenceList`. Same copy (`game.exe` 1.316), same
read-only static rule; addresses are virtual (image base `0x400000`).

### The member

`getTurnStateList` is the 79th `IScriptUnit` method in the typelib table at
`0x14E044` and vtable slot 85 of `0x4DFB04`; its body is `0x42D320`:

```
0042D320  push ebp
...
0042D345  mov eax, [ebp + 8]        ; arg0: IScriptUnit wrapper
0042D348  push 0x10
0042D34A  mov eax, [eax + 4]        ; the class-0 element
0042D34D  mov ebx, [eax + 0x24C]    ; the turn-state list
0042D353  call 0x49ADC7             ; operator new(0x10)
0042D358  mov edi, eax
0042D367  lea ecx, [edi + 0xC]
0042D36A  mov dword ptr [edi], 0x4DF424   ; CScriptDataList
0042D370  mov dword ptr [edi + 8], 1
0042D377  mov dword ptr [ecx], 0
0042D37D  mov edx, [0x50323C]       ; the script engine
0042D384  push 0x4E34EC              ; the list's script template
0042D38C  call [esi + 0x18]
0042D392  mov [edi + 4], ebx         ; the wrapper's payload cell
0042D395  mov [eax], edi             ; arg1: out pointer
```

The body builds a fresh `CScriptDataList` (`0x10` bytes, vtable `0x4DF424`,
`+4` = `[element+0x24C]`, `+8 = 1`, `+0xC = 0`) on every call; it does not
answer a cached cell the way `getSkillReferenceList` answers `+0x1B4`.

### The list at `+0x24C`

The class-0 unit record is `0x320` bytes (`0x48C6A0`'s class-0 branch). Its
initializer `0x474A60` creates every one of the record's lists with the tag
factory `0x45D7C0`; the turn-state one is created empty here:

```
00474D8C  mov ecx, 0x271D            ; TURNSTATEDATA
00474D97  call 0x45D7C0
00474DA1  mov [esi + 0x24C], eax     ; +0x24C
00474DA7  call 0x45D7C0              ; (0x9CC -> +0x250, 0x9C6 -> +0x254)
```

`0x45D7C0` allocates the generic 0x30-byte data list: `+0` = a function table
whose first entry is `0x4966C0` (`mov ecx, [ecx+8]; jmp 0x48C6A0`, i.e. build
a record of the list's tag class), `+4` = a sentinel record (`[+8] = -1`),
`+8` = the tag, `+0xC = 1`. `0x48F120` is the stream reader that fills such a
list (count word, then per record: `+8` from a word, then the class's body
reader); it is the same routine the class-0 and class-1 lists use.

The only stream fill of the unit's `+0x24C` list is `0x476310`, which reads
tag `0x271D` into `+0x24C`, `0x9CC` into `+0x250` and `0x9C6` into `+0x254`.
`0x476310` is called once, at `0x475F0E`, from inside the player-mode tail
behind the gate at `0x475E58`:

```
00475E58  mov eax, [0x510554]       ; the engine's player/game object
00475E5D  test eax, eax
00475E5F  je 0x475FDF                ; skip the tail
00475E65  cmp dword ptr [eax + 0x34], 0
00475E69  je 0x475FDF
...
00475F0B  mov ecx, edi
00475F0D  push ebx
00475F0E  call 0x476310
```

The map walk this port implements prices the three list reads at
`0x475E1A..0x475E50` and does not enter the gated tail, so every unit it
builds carries the empty list the initializer created. `[0x510554]` is
created by `0x45E2CD` with `+0x34 = 0`.

The element class is `TURNSTATEDATA` (`0x271D`, `0x24` bytes, vtable
`0x4E1638`). Its fields, from the factory `0x48C6A0` and the reader
`0x48C0E0`:

| Cell | Value |
| --- | --- |
| `+4` | next list node |
| `+8` | list id |
| `+0xC` | first serialized word |
| `+0x10` | third word (default `1` below tag `0x48E`) |
| `+0x14` | second word — the **state data id** the wrapper resolves |
| `+0x18` | an object built from the `+0x1C` text (`0x46F8C0`) |
| `+0x1C` | a text |
| `+0x20` | the cached `CScriptTurnState` wrapper (binder `0x48C1B0`) |

### `IScriptDataList`

The typelib table at `0x155040` (`tag 0x396C`) declares `getData`,
`getDataFromId`, `getCollectionData`, the `collectionIndex` property,
`getCollectionDataFromId`, `getCount`, `exchangeUnit`, and the `dataSrc` /
`dataDest` properties. The bodies on the `0x4DF424` vtable use the same
slot rule as the other wrappers (interface method *i* = slot `7 + i`):

- `getData(i)` (slot 7, `0x438920`): counts the nodes under `[list+4]+4`;
  an index outside the count stores null in the out pointer (`0x43898F`).
  In range it walks to node `i` and calls `0x438B50`, whose branch for class
  `0x271D` answers `[node+0x20]` AddRef'd — the `CScriptTurnState` wrapper.
- `getCount` (slot 11, `0x438EC0`): counts the same nodes.

`0x438B50` covers the whole family of list element tags this data uses; the
tag lives at `[list+8]`, not on the node.

### The element wrapper and `getState`

`0x48C1B0` builds the `CScriptTurnState` wrapper at `node+0x20`: `0x14`
bytes, vtable `0x4E0270`, `+8` = the TURNSTATEDATA record, `+0xC = 1`, and a
second object built over the record's `+0x1C` text through `0x46F8C0`.

The typelib (`0x154F20`) names `setTurn`, `getRemovalCount`,
`setRemovalCount`, `setLocked`, `locked` and `isLocked`, but the wrapper
implements more than the table names. Retail's `_pushObjectSkill`
(`singleton\singleton-skillcontrol.js:307`) calls `list.getData(i).getState()`,
which is slot 11 (`0x43B5F0`):

```
0043B5F0  mov eax, [0x503270]
0043B5F8  mov eax, [eax + 0x20C]    ; the class-5 (state) data list
0043B60C  mov eax, [ebp + 8]        ; the wrapper
0043B60F  mov eax, [eax + 8]        ; the record
0043B612  mov eax, [eax + 0x14]     ; the state data id
0043B615  cmp [ecx + 8], eax        ; find [node+8] == id
...
0043B635  mov esi, [ecx + 0x94]     ; the state record's script object
```

So the `ObjectType.STATE` arm resolves each turn-state entry's `+0x14` id in
the class-5 data list at `[0x503270]+0x20C` (`base + 0x14`, the class the
`0x494160` loader reads with tag 5) and answers that record's `+0x94`
wrapper. The same id list is what the class-5 branch of `0x438B50` wraps as
`[record+0x94]`, so the two paths agree.

The neighbouring getters are the wrapper's own cells: slot 7 (`0x43B570`)
answers `[record+0xC]`, slot 8 (`0x43B590`) writes it, slot 9 (`0x43B5B0`)
answers `[record+0x10]`, slot 10 (`0x43B5D0`) writes it. Slot 12
(`0x43B660`) is the larger member the table's `setTurn`-area names cover.

### Measured on this copy

The start map's enemy (record 63, `unit_name_probe`) is built by the class-0
initializer, so its `+0x24C` list is present and empty: `getCount` answers
0 and `_pushObjectSkill`'s state loop never reaches `getData`. The retail
run confirms it by continuing to the `ObjectType.TERRAIN` arm. The port
answers `getTurnStateList` with a `CScriptDataList`-shaped object whose
`getCount` is 0 and whose `getData(i)` is the native miss arm's null; the
retained `PlaceUnit` has no turn-state entries to build
(`battle setup` covers the unit-body debt).

## The session terrain member, and the stop at its undecoded tables

Same copy (`game.exe` 1.316), same read-only static rule. Addresses are virtual
addresses (image base `0x400000`). This section decodes the member the
battle-setup entry stopped at after the turn-state list, and moves the measured
stop onto the base-data tables behind it.

### The member is slot 24, and the body is `0x43D8E0`

`PosChecker.getTerrainFromPos` (`singleton\singleton-system.js:455`) forwards
`session.getTerrainFromPos(x, y, true)`; `getTerrainFromPosEx` (`:465`) forwards
`(x, y, false)`. In the `IScriptGameSession` name table (`0x14C764`, ending where
`IScriptRestSession` starts at `0x14CEB0`) the member is the record with the name
`getTerrainFromPos` (`0x14C9A0`); the records before it hold seventeen methods and
one property (`mapInfo`), so it is method 17 and its wrapper slot is
`7 + 17 = 24`: the vtable at `0x4DEB70` holds `0x43D8E0` at `+0x60`, and the
body is the terrain lookup above. The record order also places the neighbouring
members where the vtable holds them: `getMapBoundaryValue` 19 (`0x43D670`
reads `+0x4F200`) and `setMapBoundaryValue` 20 (`0x43D690`, the `cmovg`
clamp), `getPassableDirectionFlag` 25 (`0x43D940`), `getUnitFromPos` 26
(`0x43D840` -> `0x403D10`).

```
0043D8E0  push ebp
0043D8E1  mov  ebp, esp
0043D8E3  mov  ecx, [0x502FB4]        ; the session singleton
0043D8E9  xor  eax, eax
0043D8EB  cmp  word [ebp+0x14], -1    ; the third argument as a VARIANT_BOOL
0043D8F0  push 0
0043D8F2  push 0
0043D8F4  sete al                     ; arg3 == -1
0043D8F7  push eax
0043D8F8  push [ebp+0x10]             ; y
0043D8FB  push [ebp+0xC]              ; x
0043D8FE  call 0x403990
0043D903  test eax, eax
0043D905  je   0x43D924               ; null helper answer -> null out
0043D908  mov  esi, [eax+0x114]       ; the terrain record's script wrapper
0043D90E  test esi, esi
0043D910  je   0x43D918
0043D912  mov  eax, [esi]
0043D914  push esi
0043D915  call [eax+4]                ; AddRef
0043D918  mov  eax, [ebp+0x18]
0043D91B  mov  [eax], esi             ; the out-parameter
```

So the script's `true` (IDispatch `VARIANT_TRUE` = -1) is the one value that
selects the second cell array; every other third argument selects the first.

### `0x403990`: the bounds, then `0x48ED80`

The helper's null returns are its first five guards, which are the port's null
arms:

| Guard | Address | Condition |
| --- | --- | --- |
| no installed record | `0x4039A8` | `[[0x502FB4]+0x264] == 0` |
| negative x | `0x4039B3`/`0x4039B5` | `x < 0` |
| negative y | `0x4039BE`/`0x4039C0` | `y < 0` |
| x past the edge | `0x4039C8..0x4039CD` | `x > [record+0x20] - 1` |
| y past the edge | `0x4039D2..0x4039D5` | `y > [record+0x24] - 1` |

The array is `[record+0x224]` when the flag is non-zero and `[record+0x220]`
otherwise (`0x4039E1..0x4039EA`), indexed `word = array[y * width + x]`
(`0x4039D7`/`0x4039DA`). A cell whose index equals `-1` is the last null
(`0x4039DC`/`0x4039DF`), which the bounds already exclude.

`0x48ED80(ecx = word, edx = &out_table, [ebp+8] = &out_record, [ebp+0xC] =
&out_index)` splits the word the way the blitter does (`eax = word >> 16`;
`chip = eax & 0xFFF`, `selector = (eax >> 12) & 0xF`, `0x48EDA2..0x48EDD3`) and
routes the selector:

| Selector | List |
| --- | --- |
| `0`/`1`/`4`/`5` | `[[0x503270]+0x4D0]` |
| `2`/`3` | `[[0x503270]+0x490]` |
| `6`..`15` | `al` reads the uninitialised local byte at `[ebp-0x205]` (`0x48EDFF`); the binary's own route is undefined there |

The list is walked as `[node+8] == chip` (`0x48EE30`..`0x48EE3A`). The chip
node's `+0x14` picks the terrain table: a **zero** word searches
`[[0x503270]+0x210]` by name (`[candidate+0x24]` against `[chip+0xC]`,
`0x48EEC6`), a **non-zero** word searches `[[0x503270]+0x214]` by id
(`[candidate+8]` against `[chip+8]`, `0x48EEBE`). A chip miss falls back to the
`+0x214` head (`0x48EE3C`..`0x48EE4C`); a miss on both is the decoder's own
error arm (`0x48EE52`).

The terrain table record then turns the cell's low `u16` into a terrain id
(`0x48EEE8..0x48EF25`): `index = (low >> 8) * [table+0xC] + (low & 0xFF)` and
`id = i16 [[table+0x18] + index*2]`. The answer is the first node of the list
at `[table+0x20]` whose `[node+8]` equals that id, with the list head as the
fallback. `0x403990` answers that record, and `0x43D8E0` answers its `+0x114`.

One retry sits between the decode and the return: when the resolved record's
`[+0x14]` bits 16..31 equal 3 (`0x403A15..0x403A29`; the 64-bit shift of
`[+0x10]`/`[+0x14]` by 32, then `shr eax, 0x10`, `cmp ax, 3`), the helper
redoes the whole lookup on the `+0x220` array with the flag cleared
(`0x403A2B..0x403A3C`). The port resolves no record, so it does not model the
retry.

### What the port answers

The member is declared with its native three-argument shape. The null arms are
the helper's own, so they answer null: no installed record, a negative
coordinate and a coordinate outside the record's `+0x20`/`+0x24` size. An
in-bounds cell needs the sixteen class-`0x12C` chip lists (`+0x490`; no loader
fills `+0x4D0`), the two terrain tables (`+0x210`/`+0x214`) and the terrain
records behind them, none of which this port decodes, so that state names them
under `map scene` instead of inventing a terrain.

### Measured on this copy

The battle-setup entry reaches the arm with the enemy's map position
`(10, 9)`; the `+0x224` word there is `0x3002090A` (selector 3, chip `0x090`,
terrain map cell `0x090A` — x 10 in the low byte and y 9 in the high byte, the
position the unit stands on). The stop is:

```
game session.getTerrainFromPos(10, 9, true) resolves the installed map
1/25x18 cell word 0x3002090A through the class-0x12C chip lists at
[0x503270]+0x490/+0x4D0 (0x48ED80) and the terrain tables at +0x210/+0x214,
then answers [terrain record+0x114] (0x43D8E0)
```

The earlier section's "`session.getTerrainFromPos` ... the port does not
declare" is superseded: the member is declared, and the stop is now the
undecoded base-data tables it reads.

### Erratum to the earlier member table

The earlier section lists `getStartEndType`/`setStartEndType` at slots 44/45.
The vtable holds them at slots **45/46** (`0x43D7A0` reads `+0x56F70`, `0x43D7C0`
writes it); slots 43/44 are `getTurnType`/`setTurnType` (`0x43D760` reads
`+0x57130`, `0x43D780` writes it) and slots 41/42 are
`getTurnCount`/`setTurnCount` (`0x43D720` reads `[session+8]`, `0x43D740` writes
it). So one of the property records after `name` (records 29..33) owns a vtable
slot, and `7 + method index` runs one low from that record on. It stays exact
through slot 31 (`drawMapSet` 29, `drawMapGrid` 30, `drawUnitSet` 31), which is
why the members in this port's walk (slots 7..24) are unaffected.

**Erratum 2026-12-10 (corrects the slot rows above).** The draw entries'
argument shapes identify their bodies: slot 30's body (`0x43DF70`) pops `argc`
alone and reads no argument, slot 31's (`0x43DDD0`) pops `argc` + 2 and uses
the call's two arguments as the grid's colour/alpha, and slot 32's (`0x43DF90`)
pops `argc` + 5 and runs the unit renderer `0x404190` with the two animation
indices. The script members are therefore `drawMapGrid` = slot 31 and
`drawUnitSet` = slot 32; the extra slot sits at 30 (an internal helper no
script member reaches). The port's `drawMapGrid`/`drawUnitSet` follow the
bodies, not the earlier numbering.

## The fusion-attack member behind `IScriptUnitStyle.getFusionAttackData`

Appended by the probe for the battle-setup stop that followed the terrain
tables. Same copy (`game.exe` 1.316), same read-only static rule; addresses
are virtual (image base `0x400000`), typelib arguments are file offsets.

### The member and its vtable

`unit.getUnitStyle()` (`0x42D5B0`) allocates a `0x10`-byte wrapper over the
element with vtable `0x4DE2A0`. That vtable carries the seven
IUnknown/IDispatch slots and **18** method slots (entries 7..24):

| Slot | Body | Cell | Member |
| ---: | ---: | --- | --- |
| 7 | `0x434A10` | `[element+0x1A8]` AddRef'd | undeclared accessor (the element's own `IScriptUnit` wrapper) |
| 8 | `0x434A40` | `+0x274` | `getFusionParent` |
| 9 | `0x434AB0` | `+0x278` | `getFusionData` |
| 10 | `0x434B00` | `+0x27C` | `getFusionChild` |
| 11..14 | `0x434B50`, `0x434B70`, `0x434C00`, `0x434C30` | writes `+0x274`, `+0x278`, `+0x27C`; clears all | `setFusionParent`, `setFusionData`, `setFusionChild`, `clearFusionInfo` |
| 15 | `0x434C70` | writes `+0x1BC` | `startFusionAttack` |
| 16 | `0x434C90` | `+0x1BC = -2` | `endFusionAttack` |
| 17 | `0x434CB0` | reads `+0x1BC` | **`getFusionAttackData`** |
| 18..22 | `0x434D20`, `0x434D90`, `0x434DC0`, `0x434DF0`, `0x434E10` | `+0x280`, `+0x284` | `getMetamorphozeData`, `setMetamorphozeData`, `clearMetamorphozeData`, `getMetamorphozeTurn`, `setMetamorphozeTurn` |
| 23 | `0x434E30` | `element+0x54` via `[0x503270]+0x1FC` -> `[node+0x144]` | `getSourceClass` |
| 24 | `0x434E80` | writes `+0x288` | `enableMetamorphozeData` |

The typelib run at `0x153E24` declares 15 names (records 1..15: `getFusionChild`,
`getFusionParent`, `setFusionData`, `setFusionChild`, `setFusionParent`,
`clearFusionInfo`, `startFusionAttack`, `endFusionAttack`,
`getFusionAttackData`, `setMetamorphozeData`, `clearMetamorphozeData`,
`getMetamorphozeTurn`, `setMetamorphozeTurn`, `getSourceClass`,
`enableMetamorphozeData`). `getFusionData` and `getMetamorphozeData` are absent
from that run although `singleton\singleton-fusioncontrol.js` calls both, and
the run order is **not** the vtable order (`setFusionData` is record 3 but its
body is vtable slot 12). The table above is fixed by the cell pairing: each
setter writes the cell its getter reads.

### `getFusionAttackData` (`0x434CB0`)

```
00434CB0  push ebp
00434CB3  mov eax, [0x503270]        ; project / base-data singleton
00434CB8  mov eax, [eax + 0x2A0]     ; the list getFusionParent also walks
...
00434CCC  mov eax, [ebp + 8]
00434CCF  mov eax, [eax + 4]         ; the element
00434CD2  mov eax, [eax + 0x1BC]     ; the fusion-attack id
00434CD8  cmp [ecx + 8], eax         ; walk nodes by id
...
00434CF8  mov esi, [ecx + 0x2C8]     ; the hit node's reference
00434CFD..CC05  AddRef (vtable +4)
00434D08  mov [out], esi
```

A miss (empty list, or no node whose `+8` equals the id) writes the null out
pointer at `0x434CE7` and returns. The id is `-2` on every unit the map walk
builds: the class-0 initializer stores it with the fusion sentinels —

```
0048C89C  mov dword ptr [esi + 0x274], 0xFFFFFFFF   ; parent
0048C8A6  mov dword ptr [esi + 0x278], 0xFFFFFFFE   ; fusion data
0048C8B0  mov dword ptr [esi + 0x27C], 0xFFFFFFFE   ; child
0048C8BA  mov dword ptr [esi + 0x280], 0xFFFFFFFE   ; metamorphoze data
0048C914  mov dword ptr [esi + 0x1BC], 0xFFFFFFFE   ; fusion-attack data
```

— and only `startFusionAttack` (`0x434C70`: `[thisElement+0x1BC] =
[argElement+8]`) rewrites it; `endFusionAttack` (`0x434C90`) restores `-2`.
`-2` never matches a list index, so the member answers null.

### The caller

`FusionControl.getLastValue` (`singleton\singleton-fusioncontrol.js`) is the
parameter read's path: `getFusionData()` answers null, then
`getFusionAttackData()` is asked; null leaves the parameter unchanged.
`MetamorphozeControl.getLastValue` then asks `getMetamorphozeData` (vtable slot
18, cell `+0x280 = -2` from `0x48C8BA`).

## The metamorphoze member behind `IScriptUnitStyle.getMetamorphozeData`

Appended by the probe for the battle-setup stop that followed
`getFusionAttackData`. Same copy (`game.exe` 1.316), same read-only static rule;
addresses are virtual (image base `0x400000`).

### The member and its cell

`getMetamorphozeData` is vtable slot 18 of the `IScriptUnitStyle` vtable at
`0x4DE2A0` (body `0x434D20`), and its cell is the element's `+0x280`:

```
00434D20  push ebp
00434D23  mov  eax, [ebp + 8]
00434D26  mov  eax, [eax + 4]        ; the element
00434D29  mov  ecx, [eax + 0x280]    ; the metamorphoze-data id
00434D2F  cmp  ecx, -2
00434D32  je   0x434D5C              ; sentinel: null out
00434D34  mov  eax, [0x503270]
00434D39  mov  eax, [eax + 0x2A4]    ; the metamorphoze-data list
00434D3F  test eax, eax
00434D41  je   0x434D5C
00434D43  mov  eax, [eax + 4]
00434D46  mov  eax, [eax + 4]
00434D50  cmp  [eax + 8], ecx        ; walk nodes by id
00434D53  je   0x434D6B
00434D55  mov  eax, [eax + 4]
00434D5A  jne  0x434D50
00434D5C  mov  eax, [ebp + 0xC]
00434D5F  mov  dword ptr [eax], 0    ; null out
...
00434D70  mov  esi, [eax + 0x230]    ; the hit node's reference
00434D7A..7D  AddRef (vtable +4)
00434D83  mov  [out], esi
```

The class-0 initializer writes the sentinel at `0x48C8BA`
(`mov dword ptr [esi + 0x280], 0xFFFFFFFE`), and the interface's own pair is
the only writer the interface declares: `setMetamorphozeData` (slot 19,
`0x434D90`) stores the argument record's `+8` id into `+0x280` (`0x434DA3`)
and notifies through `0x434EA0`; `clearMetamorphozeData` (slot 20,
`0x434DC0`) notifies the outgoing record through `0x435110` and restores `-2`
(`0x434DDB`).

### The caller

`MetamorphozeControl.getLastValue` (`singleton\singleton-fusioncontrol.js:371`)
asks `getMetamorphozeData(unit)` — the object's own wrapper reads
`unit.getUnitStyle().getMetamorphozeData()` — and a null leaves the parameter
unchanged. `ParamGroup.getLastValue` calls it right after
`FusionControl.getLastValue` (`:124`, `:126`). On this copy's battle-setup walk
no metamorphoze data is set, so the sentinel arm answers and the parameter read
finishes.

## The unit's `custom` property behind `IScriptUnit.custom`

Appended by the probe for the battle-setup stop that followed
`getMetamorphozeData`. Same copy (`game.exe` 1.316), same read-only static
rule; addresses are virtual (image base `0x400000`).

### The member, its cache and its text

`IScriptUnit.custom` (`0x42D0B0`) is a data property, not a method: the body
reads the element's `+0x1E8` object and answers it AddRef'd.

```
0042D0B0  push ebp
0042D0B3  mov  eax, [ebp + 8]
0042D0B6  mov  eax, [eax + 4]        ; the element
0042D0BA  mov  esi, [eax + 0x1E8]    ; the custom-data object
0042D0C2  je   0x42D0CA              ; null stays null
0042D0C7  call [eax + 4]             ; AddRef
0042D0CD  mov  [out], esi
```

The class-0 constructor `0x4767C0` fills that cache from the record's `+0x134`
text:

```
00476964  push dword ptr [ebx + 0x134]
0047696D  call 0x46F8C0              ; sys_getObjectFromString
00476975  mov  [ebx + 0x1E8], eax
```

`sys_getObjectFromString` (`0x46F8C0`) is a `ParseScriptText` of the text: a
null text takes the same arm as an empty one (`test esi, esi` / `lstrcmpW(text,
L"")` at `0x46F913`), so an empty `+0x134` parses the empty string.

Measured on this copy's map list: the `OP` start map's enemy (`unit_name_probe`,
25x18, record `+8` index 1) carries a **zero-length** `+0x134`, while 2645 of
the list's 3347 place units carry text — `{stateGuardNo:11\r\n}` on map 99,
`{ OT_EP : { Value:4}\r\n}` on maps 106..112, and other extension blocks. The
port therefore answers the empty object for an empty text and refuses by name for a text it does not evaluate; the native
would run the text in the engine that built the record, the same rule the map's
`+0x290` custom text follows.

### The caller

`OT_AddStatus\UnitEP.js` is this copy's EP extension. `OT_SetNowEP` writes
`unit.custom.tmpNowEp`/`tmpEpChange` and `OT_SetMaxEP` writes
`unit.custom.tmpMaxEp`; `OT_isEPCustom` (`:126`) reads `obj.custom.OT_EP`. The
battle-setup entry's `_checkUnitParameter` override (`:916`) runs the EP pass
right after the parameter read, and its writes go through the property.

## The save manager and its temporary interruption data

Appended by the probe for the BATTLESETUP stop that followed
`unit.getClass().custom`. Same copy (`game.exe` 1.316), same read-only static
rule; addresses are virtual (image base `0x400000`).

### The object and its dispatch

`root.getLoadSaveManager` (`0x4267C0`) answers the interface at `[0x5032F4]`
AddRef'd. That cell is written at `0x40A29F`, after the 12-byte object is built
at `0x40A24F`:

```
0040A24F  push 0xc
0040A257  call 0x49ADC7            ; operator new(0xC)
0040A25F  mov  edi, eax
0040A26E  mov  dword ptr [edi], 0x4DE398
0040A274  mov  dword ptr [edi+4], 1
0040A29F  mov  dword ptr [0x5032F4], edi
```

The type library's `IScriptLoadSaveManager` (DISPATCH
`{1024F932-DAA3-40E5-B20A-16E9B0233778}`) declares fourteen members at vtable
offsets `0x1C..0x50`; the object's vtable `0x4DE398` carries them at indices
7..20 (the seven `IUnknown`/`IDispatch` entries first):

| idx | slot | member | body |
| --- | --- | --- | --- |
| 7 | `0x1C` | `saveFile(index, step, mapId, obj)` | `0x446780` |
| 8 | `0x20` | `loadFile(index)` | `0x446820` |
| 9 | `0x24` | `getSaveFileCount()` | `0x446890` |
| 10 | `0x28` | `getSaveFileInfo(index)` | `0x4468B0` |
| 11 | `0x2C` | `copyFile(srcIndex, destIndex)` | `0x4468E0` |
| 12 | `0x30` | `deleteFile(index)` | `0x446950` |
| 13 | `0x34` | `saveInterruptionFile(step, mapId, obj)` | `0x4469B0` |
| 14 | `0x38` | `loadInterruptionFile()` | `0x446B30` |
| 15 | `0x3C` | `deleteInterruptionFile()` | `0x446B90` |
| 16 | `0x40` | `isInterruptionFileLoadable()` | `0x446BD0` |
| 17 | `0x44` | `getInterruptionFileInfo()` | `0x446C20` |
| 18 | `0x48` | `setTemporaryInterruptionData(step, mapId, obj)` | `0x446A30` |
| 19 | `0x4C` | `syncSaveFile()` | `0x446C50` |
| 20 | `0x50` | `syncInterruptionFile()` | `0x446C70` |

`getSaveFileCount` answers `[[0x502FB4]+0x56F94]+8`, and `getSaveFileInfo`
returns the cached record at `[[0x502FB4]+0x56F94] + 0x2C + index*0x28` — the
file header's size is also the cached record's stride. `syncSaveFile`
(`0x41A100`) rescans `save%02d.sav` for slots `0..N` and `syncInterruptionFile`
(`0x41A220`) refreshes the `interruption.sav` record.

### `setTemporaryInterruptionData` (`0x446A30`)

The member writes no file. It serializes the current game state with the same
serializer the save writer uses and keeps the bytes in the session:

```
00446A34  mov  edi, [0x502FB4]        ; the session
00446A3A  mov  eax, [edi+0x56FB8]    ; top scene record's type
00446A40  cmp  eax, 3 / 4 / 6        ; savable scenes
00446A4F  add  eax, -0x14
00446A52  cmp  eax, 0xC33C
00446A57  ja   0x446B1B              ; not a savable scene
00446A5D  mov  eax, [0x510500]
00446A62  cmp  dword ptr [eax+8], 0
00446A66  jne  0x446B1B              ; restart disabled
00446A6E  push 0x218                 ; builder header
00446A84  push 0x3700000             ; 57,671,680-byte snapshot buffer
00446A96  push dword ptr [ebp+0x14]  ; obj
00446A9D  push dword ptr [ebp+0x10]  ; mapId
00446AA7  push dword ptr [ebp+0xc]   ; step
00446AB4  push ebx
00446ABF  call 0x416EC0              ; the save serializer
00446B00  mov  eax, [ebx+4]
00446B03  mov  [edi+0x2C8], eax      ; serialized length
00446B0A  mov  [edi+0x2CC], [ebx]    ; data pointer
```

The 0x218-byte descriptor is `{data, offset, ..., +0x210 callback, +0x214 auto}`;
the setter frees the previous `+0x2CC` buffer, stores the new one, and frees the
descriptor. The scene gate accepts types 3, 4 and 6, and any type in
`[0x14, 0xC350]`; `saveFile` uses the same gate plus 2 and 5. The
`[0x510500]+8` word is the restart switch the script comment calls `Reload`
(this copy's `game.ini` carries `ScriptErrorTerminate=0`; which key writes the
word is not established).

### The stream (`0x416EC0`)

`0x416EC0` writes the save payload; the opener/closer pair is `0x496C80`
(0x300000-byte memory stream) and `0x496DC0` (`CreateFileW` `0x4C51EC`,
`WriteFile` `0x4C5208`). The 0x28-byte header:

| offset | bytes |
| --- | --- |
| `0x00` | `SAVS` (the four ASCII bytes packed out of the UTF-16 literal at `0x4E2574`) |
| `0x04` | 16-byte project fingerprint, `[[0x503270]..+0xF]` |
| `0x14` | 16 bytes from session `+0x571EC` |
| `0x24` | `u32 0x524` (the 1.316 version; the reader's minimum gate is `0x455`) |

The body: `0x417690` writes the `mapId` argument, `[0x503178]`, the session
words `+4/+8/+0xC/+0x10/+0x14`, the map record `+8` id and its UTF-16 name
(`u32` byte count + bytes) through `0x46F9D0`/`0x4C5240`, the 0x190 bytes at
session `+0x18`, `[0x503118]`, the lists `+0x1FC`/`+0x200`, six lists
`+0x224..+0x238`, `[0x502FEC]`, and two writers at `+0x240`. The `obj` argument
becomes a length-prefixed UTF-16 text through the script engine's `uneval`
(`0x46F9D0`, name literal `0x4DD790`). Back in `0x416EC0` the step/scene word
(`step == 6` writes 0), `[session+0x4F1E0]`, `[session+0x56FA4]`, session
`+0x250..+0x260`, the 0x24 bytes `+0x268..+0x288`, the current map id and eight
lists `+0x294..+0x2B0` follow, the lists through `0x4966D0`.

### The save files and the reader

`saveFile` stores the slot index at `[session+0x571C4]`, builds the path with
`0x41A5A0` (`[0x503270]+0x9A8` + `Save` + `save%02d.sav`, `save%03d.sav` from
slot 0x63), and calls `0x416DF0(path, step, mapId, obj)`; `saveInterruptionFile`
builds `interruption.sav` with `0x41A670` and calls the same `0x416DF0`.
`loadFile` and `loadInterruptionFile` open the same paths through `0x496D00`
(GENERIC_READ, whole file) and call `0x4171C0`. That reader takes the 0x28-byte
header, compares stream`[4..0x13]` with the project's first 16 bytes, copies
stream`[0x14..0x23]` to session `+0x571EC`, resets the session, restores the map
and the lists, evaluates the stored custom text with `sys_getObjectFromString`
(`0x46F8C0`) and invokes the hook named at `0x4DCD1C`, `ScriptCall_Retry`, with
the object.

The script-error path (`0x46E576..0x46E636`) uses the in-memory copy: with the
same `[0x510500]+8` gate open and `[session+0x2CC]` non-null it shows a
MessageBox (`0x4C5380`, caption `SRPG Studio` at `0x4DAB34`, type `0x34` =
`MB_YESNO|MB_ICONWARNING`) and, on `IDYES` (6), wraps the stored pointer in a
builder and calls the same `0x4171C0` — the "restart a game" branch the script
comment describes.

### The caller

`singleton\singleton-wrapper.js` (`RetryControl.register`, `:38`) is the only
setter call site:

```js
// Save the temporary save data inside.
// If the temporary save data exists when there is a script error, it will be loaded and restart a game.
// If "Reload" is disabled in game.ini, this function does nothing.
root.getLoadSaveManager().setTemporaryInterruptionData(root.getBaseScene(), mapInfo.getId(), this._getCustomObject());
```

`scene\scene-battlesetup.js:323` calls `RetryControl.register()` in
`_completeMemberData`, after `_checkUnitParameter()` and
`startSortieSetting(true)`, and `map\map-playerturn.js:433` calls it at a turn
start. `executive\executive-scriptcall.js:22` declares
`ScriptCall_Retry(customObject)` → `RetryControl.start(customObject)`, the hook
the reader invokes with the parsed object.

### Verdict

The setter is the engine's in-memory checkpoint, but its bytes are the save-file
stream: the same `0x416EC0` writer that `saveFile`/`saveInterruptionFile` use,
and the same `0x4171C0` reader that `loadFile`/`loadInterruptionFile` and the
script-error restart use. Answering it therefore needs the save format, not a
bounded scene flag.

### The port's answer

`crate::save` answers all fourteen members over the client's Save mount. The
stream keeps the native 0x28 header (`SAVS`, the project's 16-byte fingerprint,
the 16-byte stamp, the `0x524` version word, with the reader's `0x455` minimum
and the fingerprint compare enforced), and its body is a `PSV1` record: map id
and the map record's id/UTF-16 name, the scene word, elapsed time,
gold/bonus/turn count, the custom object as parsed JSON (the native `uneval`
text and `sys_getObjectFromString` round trip are not reproduced), the
variable/switch/environment tables, and the unit/party lists as JSON.

- `saveFile`/`saveInterruptionFile` write `save%02d.sav`/`interruption.sav`
  through a temp file and a no-replace rename, falling back to the capability's
  atomic replace (`save::commit`). `0x416DF0`'s `ScriptCall_Save(path)`
  dispatch is `call_script_call_save`: one path argument, result ignored.
- `loadFile`/`loadInterruptionFile` read the record back, restore the meta
  session cells and queue the map/scene install (`save::request_restore`).
- `getSaveFileCount`/`getSaveFileInfo`/`getInterruptionFileInfo` answer the
  cached folder scan; a missing or corrupt file answers the zeroed record, and
  `syncSaveFile`/`syncInterruptionFile` drop the cache and rescan.
- `setTemporaryInterruptionData` keeps the scene/restart gate
  (`0x446A40..0x446A66`) and stores the same record in the interruption cell.

The native body layers this probe left unread — the list grammar behind
`0x4966D0` (six `+0x224` lists, eight `+0x294` lists, `0x417830`), the 0x190
table at session `+0x18`, the cells `[0x503178]`/`[0x503118]`/`[0x502FEC]`/
`[0x502FF4]` — are not reproduced: a native `SAVS` file whose body is not the
port's `PSV1` record fails by name instead of being decoded as a guess
(`srpg_save_native_body_is_refused_by_name`).

## The map-record event element and the battle-setup event checker

Same copy (`game.exe` 1.316, SHA-256 `af4038e9…f40d23e`), same read-only
static rule; addresses are virtual (image base `0x400000`). The trigger is the
battle-setup entry's `EventCommonArray.createArray(session.getOpeningEventList(),
EventType.OPENING)` (`data.dts` `utility\utility-event.js`, UTF-16LE at
`~0x22F0478A`): `root.getBaseScene()` is 3 there, so the second arm runs, the
session's map-common list is filtered by `getCommonEventInfo()` and the opening
list's own elements are appended unchanged; `EventChecker._checkEvent` then
reads each element's `getExecutedMark()`, `isEvent()` and, through
`CapsuleEvent`, `getAssociateRecollectionEvent()`, `setExecutedMark()`,
`useCachedEventPage(true)` and `startEvent()`
(`~0x22F051BE`..`~0x22F05800` in the same store).

### The wrapper and the typelib table

The per-element binder `0x48A290` allocates a `0x14`-byte wrapper
(`vtable 0x4DD930`), stores the record at `+4` and caches the wrapper at the
record's `+0x68`. The type library `MyScriptLib` (embedded, 162,616 B) declares
`IScriptEvent` (typeinfo 66) with 23 members; its vtable offsets are
`0x1C + 4*i` after the seven `IUnknown`/`IDispatch` slots:

| Slot | Vtable | Member | Body reads |
| --- | ---: | --- | --- |
| 0 | `0x1C` | `getId` | `[record+8]` (`0x42BB90`) |
| 1 | `0x20` | `getName` | `[record+0x18]` (`0x443820`) |
| 2 | `0x24` | `getDescription` | `[record+0x1C]` (`0x443850`) |
| 3 | `0x28` | `getIconResourceHandle` | `[record+0x10]`/`[+0x14]` into a 0x18 wrapper `0x4DF854` (`0x42D9E0`) |
| 4 | `0x2C` | `getEventType` | `[record+0x20]` (`0x42FD90`) |
| 5 | `0x30` | `getExecutedMark` | `0x415EC0` (below) |
| 6 | `0x34` | `setExecutedMark` | `0x415EC0` with the set flag |
| 7 | `0x38` | `isEvent` | `[record+0x5C]`, then `0x416200` (`0x4438E0`) |
| 8 | `0x3C` | `startEvent` | `0x416200`, then `[page+0xC]`'s first command to `0x412350` (`0x443A50`) |
| 9 | `0x40` | `isBattleEvent` | type-3 gate + `0x415A60`; caches `[record+0x64]` (`0x443970`) |
| 10 | `0x44` | `isBattleEventEx` | type-3 gate + `0x415B30`; caches `[record+0x64]` (`0x4439D0`) |
| 11 | `0x48` | `startBattleEvent` | type-3 gate + `0x415D00` (`0x443AF0`) |
| 12 | `0x4C` | `useCachedEventPage` | `[record+0x60] = (arg == -1)` (`0x443B30`) |
| 13 | `0x50` | `getAssociateRecollectionEvent` | type 8 / `[+0x50] == 0` → null, else `[0x503270]+0x440` by `[+0x54]` (`0x443B50`) |
| 14 | `0x54` | `isEnabled` | `[record+0x5C] != 0` (`0x443A30`) |
| 15..21 | `0x58`..`0x70` | `getPlaceEventInfo` … `getRestEventInfo` | the object wrappers the binder hangs at `+0x6C`, `+0x74`, `+0x80`, … (`0x443BF0`…) |
| 22 | `0x74` | `custom` | `0x443BC0` |

Reproduce the table with
`python3 ~/.pc2android/analysis/srpgstudio-host/rootitem.py extract <game.exe> /tmp/myscriptlib.tlb`
and `harness/target/release/examples/dump /tmp/myscriptlib.tlb`: typeinfo 66
lists the 23 members in exactly this order.

### The executed mark and the page selection

`getExecutedMark`/`setExecutedMark` (`0x443880`/`0x4438B0`) call `0x415EC0`
with the record and its type word. Per type the body picks the record's own
list and a session registry: type 0 `+0x238`/`+0x294`, 1 `+0x23C`/`+0x298`,
2 `+0x240`/`+0x29C`, 4 `+0x244`/`+0x2A0`, 5 `+0x248`/`+0x2A4`, 6 `+0x24C` /
`[0x502FEC]`, 7 `[0x503270]+0x440`/`+0x571E0`, 9 `[0x503270]+0xB0`/`+0x204`.
The registry is the map install's copy: `0x418A50` calls `0x418D80` per tail
list, which clears the destination and appends one node per source element with
`[node+0xC] = 0` and `[node+0x10] = [element+8]` (`0x418DE2..0x418DEF`). The
lookup returns `[node+0xC]`, and `1` when no node matches; the install seed
makes a fresh element answer `FREE = 0` (`EventExecutedType` in
`constants\constants-enumeratedtype.js`).

`isEvent` (`0x4438E0` → `0x416200`) returns false when `[record+0x5C]` is zero;
otherwise it walks the `+0x4C` page list. A page with a non-zero
`[page+0x10]` goes through `0x4127C0(condition, ...)` (`[page+0x14]`) and is
skipped when the answer is false; every condition-free page replaces the
candidate, so the last one is the selected page. `startEvent` selects the page
the same way and, when one exists, pushes the first command node
(`[page+0xC]`'s list) to `0x412350` — the command machine start.

### The measured opening element (record 63, the `OP` start map)

Record 63 (`0x44A0FA`, end `0x4587AC`) carries one opening element at
`+0xAB6`: index `0`, type `4`, `+0x5C = 1`, `+0x50 = +0x54 = 0`, one page
(index `0`, condition `0`), one command (type `0x579`, three-word body from
`0x486B80`), name `event_new`. The port keeps exactly the cells this table
documents; a page with a condition or a command of another class stays a named
refusal.

```
python3 ~/.pc2android/analysis/srpg-getclass/disasm.py 0x48A290 40
python3 ~/.pc2android/analysis/srpg-getclass/disasm.py 0x443880 40
python3 ~/.pc2android/analysis/srpg-getclass/disasm.py 0x416200 60
python3 ~/.pc2android/analysis/srpg-getclass/disasm.py 0x418D80 40
```

## The title menu's command list and the boot-to-game flow

Appended by the title-menu/story leaf. Same copy (`game.exe` 1.316), same
read-only rule. Two questions drove it: what starts `newGame` after the title
(the device round saw the first story line without a menu press), and whether
the three-row menu the earlier notes describe is the list this copy runs.

### Nothing auto-starts the game; the ENTER on the default row does

The device round's step evidence is `/tmp/p2a-delivery-srpgstudio`: the title
frame is `title.png` / `11-control-enter-before1.png` (four translated labels:
the four title command labels), and `11-control-enter-after.png`
(first line 「the first line」) is the frame after the only press between them.
The logcat translation counter is cumulative per record
(`translation: matched <key>`), so `matched=4` at the title steps is the four
menu labels and `matched=5` after the press is the first line — the press is
what started the game, not a background auto-start.

The stock unit's flow agrees. `TitleScene.setSceneData` prepares the scrollbar
and the straight flow (`scene\scene-title.js:17-23, 82-104`) and enters
`TitleSceneMode.FLOW`; `_moveFlow` ends the flow when `moveStraightFlow`
answers END (`scene\scene-title.js:144-152`). The only pushed entries are the
demo (`scene\scene-title.js:244-246`) and the plugin's first-startup entry
(the startup-values plugin (`:116-121`)). In the port `root.openMap` answers false
(`host_api.rs` slot 26 row; `adapter.rs` `answer` arm `"openMap"`), so
`DemoMapEvent.enterDemoMapEvent` returns `NOTENTER`,
`DemoFlowEntry._completeMemberData` runs its end action and returns `NOTENTER`
(`scene\scene-title.js:515-526`); the plugin entry returns `NOTENTER` when the
copy is not on first startup (the startup-values plugin (`:118-121`)). With no entry
entered the straight flow ends, `_moveFlow` switches to `BLACKIN`
(`scene\scene-title.js:154-158`), and the title settles in `SELECT` with the
scrollbar active. No script calls `newGame` on that path.

### The menu list is the project's TITLE layout, four rows on this copy

`_configureTitleItem` pushes three commands (`Initially from the start`,
`Continue`, `EndGame`; `scene\scene-title.js:234-242`), but
`CommandMixer.mixCommand` iterates `root.getBaseData().getCommandLayoutList(0)`
— the project's `CommandLayoutType.TITLE` list — and matches each record
against the pushed action types (`utility\utility-commandlayout.js:18-67`).
A layout record with no pushed command gets `_inheritBaseObject(baseObject)`
plus its screen launcher (`utility\utility-commandlayout.js:30-47`). This
copy's list carries four records, so the rows are:

| Index | Label (`TitleMenu.names`) | Command | Action |
| --- | --- | --- | --- |
| 0 | label_0 | `TitleCommand.NewGame` (pushed) | NEWGAME |
| 1 | label_1 | `TitleCommand.Continue` (pushed) | CONTINUE, `getSaveFileCount() > 0` (`scene-title.js:446-448`); this copy has no save, so it is Disabled |
| 2 | label_2 | `BaseTitleCommand` + `ConfigScreenLauncher` (inherited, not pushed) | CONFIG |
| 3 | label_3 | `TitleCommand.EndGame` (pushed) | ENDGAME (`root.endGame`, `host_api.rs` `endGame` row) |

`tests/title.rs::srpg_menu_direction_moves_the_title_selection_index` reads the
four names and moves the index with DOWN/UP. The earlier notes' three-label
reading counted the pushed commands, not the list the mixer walks.

### The input split the port already carries

`BaseScrollbar.moveInput` turns the frame's BTN1 action into
`ScrollbarInput.SELECT` (`base-scrollbar.js:31-37`) and otherwise runs
`CommandCursor.moveCursor`, whose direction read is
`InputControl.getDirectionState` → `root.isInputState`
(`utility-cursor.js:33-57`, `singleton\singleton-inputcontrol.js:101-173`).
The port answers the held word for `isInputState` and the transition/action
word for `isInputAction` (`adapter.rs` `Session::answer` arms), so UP/DOWN move
the scrollbar index and ENTER selects, with no new input surface.

ENTER on row 0 runs `TitleCommand.NewGame.openCommand`, whose black-out flow
ends in `root.getSceneController().newGame()` (`scene-title.js:413-418`); the
port drains that request into the start-map install, `SceneType.BATTLESETUP`
and the opening event (`adapter.rs::drain_new_game`). Measured:
`srpg_menu_enter_on_the_default_item_starts_the_new_game` reaches the event
scene 25 frames after the one press and installs map `OP` (+8 index 1,
25x18). The disabled Continue row opens nothing: that test is
`srpg_menu_enter_on_the_disabled_continue_item_keeps_the_title` (scene stays 0,
no map installed, index stays 1).

### The selection has no sprite; the published index is the surface

`BaseScrollbar.drawScrollbar` draws the cursor with `this.drawCursor`
(`base-scrollbar.js:117-121`), `CommandCursor.drawCursor` returns immediately
when its picture is null (`utility-cursor.js:59-66`), and this copy's
`root.queryUI('menu_selectCursor')` answers null (no class-`0x12E` graphics
run; the project UI table section above). `TitleScene._drawSelect` is empty
(`scene-title.js:197-198`). So UP/DOWN changes no pixel. The port publishes
the script's own scrollbar state instead: `title_menu` in
`VmAdapter::diagnostics` (`adapter.rs::observe_title_menu`, `script_js::title_menu`),
with `mode`, `index`, `count`, `active`, `screens` and `names`, read only while
the title is the top scene and cleared once it changes. A host judges the
selection from that object; a drawn placeholder is not landed because the
copy does not auto-start (the condition for one), and the honest engine state
is the index.

### The story line advances on the select edge

`MessageShowEventCommand.moveEventCommandCycle` ends only when
`this._messageView.moveMessageView()` answers non-CONTINUE
(`eventcommand\eventcommand-messageshow.js:16-21`), and the view waits in
`MessageViewControl`/the analyzer until the player confirms; the select edge is
`InputControl.isSelectAction` → `root.isInputAction(BTN1)`
(`singleton\singleton-inputcontrol.js:43-45`). The port now hands that edge to
the machine (`Machine::step_with_confirm`, answered `MOVE_END` on a
`MessageShow` in `Move`; `adapter.rs::event_layer` reads
`session.frame_action & buttons::ENTER`). Measured on the retail page:
`srpg_story_enter_advances_the_drawn_line` draws `THE_FIRST_LINE` (record 0,
`0xB140`), one ENTER edge advances to
the second line (record 1);
`srpg_story_held_enter_does_not_advance_the_next_line` keeps record 1 while
ENTER stays down, because the action table has no second up→down transition.

What stays open here: the cursor picture (class-`0x12E` graphics store);
the menu's visible highlight; the title's demo map (`root.openMap`, the map
scene) — the port's false answer removes the native pre-menu demo, which is
why one press selects rather than one press ending a demo and a second one
selecting; and the config row's `ConfigScreen` input routing (row 2 opens a
screen the port does not step).
