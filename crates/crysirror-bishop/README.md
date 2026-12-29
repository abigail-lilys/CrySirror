# crysirror-bishop

Bishop / `BSXX` engine surface for CrySirror.

Mode: `adopt`. The crate implements the engine's own semantics — archive index,
image decode, Lua start-up, native dispatch policy, save envelope — over
CrySirror's shared capabilities. It carries no second interpreter, renderer,
mixer, window or event loop.

Reference: [`docs/native-api/bishop.md`](../../docs/native-api/bishop.md)
(ABI, execution order, denominator, dynamic dispatch, evidence).

## Profile

| Profile ID | Recognition evidence | Reference identity | State |
| --- | --- | --- | --- |
| `bishop-bsa-v3` | header `BSArc` + `c` @4, version i16 @8 = 3, index at the tail with 12-byte entries and a NUL-terminated name area | all 15 sample `data/*.bsa` | read path implemented |
| `bishop-bsa-v1` | version 1, 0x28-byte entries with fixed 0x20-byte names (GARbro `ArcBSA.cs`) | no retail archive | read path implemented, never reached |
| `bishop-bsa-v2` | version 2, the same 0x28-byte entries as version 1 (`snskdl.exe` 0x47D330, 0x47D3DC) | `sesys.bsa` of [Sansha Mendan ~Rensa Suru Chijoku Choukyou no Gakuen~](https://vndb.org/v6357), [Gakuen 3 ~Karei Naru Etsujoku~](https://vndb.org/v5033) and [Silicon☆Magic ~Umareru Mae Kara Anata Sen'you?!~](https://vndb.org/v9892), read by bsxx-rs | read path implemented |
| `bishop-bsx-3.3` | header `BSXScript 3.3\0`, payload at the declared offset | `data/bsxx.dat`, 4,573,162 B | container opens; instruction effects `Open` |
| `bishop-packed` | six all-zero section names with `0xE0000040` characteristics, entry RVA inside `.data`, entropy 7.9949 | `kkmp.exe` / `kkmp.exe.org` | recognised; the engine registry is unreadable, so the denominator comes from the unpacked image (private analysis output) |
| `bishop-canvas-d3d9` | `Canvas.dll` exports `InitDIB`/`Render`/`ResizeScreen`, delay-loads `d3d9.dll` | `data/Canvas.dll` | boundary recognised; the host owns the window and the GPU |

There is no per-title profile: `bsxx.ini` carries the title identity, and the
engine binary is title-independent. `Config::validate` therefore checks the
mount list and the canvas, not a title name.

## Entry

Launch detection reads the folder only, and never the executable name:

| Gate | Value |
| --- | --- |
| Layout | `bsxx.ini` ∧ `data/*.bsa`; `data/embed.bsa`, when present, opens as `bishop/bsa` with a `boot.lua` entry (the 2014 to 2020 programs have no Lua and ship none) |
| Container | `data/bsxx.dat` begins with `BSXScript 3.1\0`, `3.2\0` or `3.3\0` (`script::SUPPORTED_PROFILES`) |
| Names | `bootstrap::BISHOP_SIGNATURES` = `bsxx.ini`, `data/embed.bsa`, `data/bsxx.dat` |

Installs without a boot volume start directly from `data/bsxx.dat`. In the
3.3 reference build, the shared `FormatRegistry` mounts `data/embed.bsa`
first. The shared `crysirror_lua` VM runs `boot.lua` in
[`Dialect::Lua51`](src/vm.rs). It seeds the random generator, defines the
key constants and data helpers, then requests six `LoadExScript` units.
The reference install lacks those units, so boot stops with the missing
unit's name before scenario execution.

## Rewritten title scene

Since 02.10g/h (design §02.10.8) the four `0x37` engine-entry bodies hand off
to an adapter-owned scene manager, keyed by the staged name operand (command
28, 0x40E489, reads `arg1`; 0x44AA64 only advances the pc). The `title`
handoff shows the
**rewritten title scene — not a restoration** ([`title_scene`](src/title_scene.rs)): the
six readable `Graphics.bsa` `system/title/title_menu_*.bsg` entries name the
items, the captions are the adapter's own string table (开始/读取/设置/博物馆/
开场/退出), the background decodes from `system/title/title_base.bsg` and draws
through the shared `Visual::Sprite`, and the title confirm resumes the script at the title
handoff's recorded continuation (the `opening` body). `opening` is a named skip
that continues at its own continuation; `staffroll`/`map_main` stay named `Open`. The layout, order,
wording, input and behaviour are the rewrite's own; nothing here reconstructs
the retail title UI.

## Rewritten game-scene execution

Since 02.10.9 (design §02.10.9) the Game scene runs the runtime operator
semantics (`Machine::begin_game_execution`, turned on by
`SceneManager::start_game` and the declared text start):
**rewritten game-scene execution — not a restoration**. The 2026-12-09 runtime
dump recovered the interpreter (design §02.10.9.6: `CScript::Fetch` VA
0x44A090, opcode table 0x44AB14): `0x1B`/`0x1C` step their script variable by
±1 and mirror it into the three-dword temp file; the comparison forms
(`0x0C`–`0x11`) read `>` `<` `>=` `<=` `!=` `==` from the handler's setcc
bodies; the arithmetic/logic family (`0x13`–`0x19`/`0x3A`–`0x3C`) computes
into `temp[destTemp]`; `0x1A`/`0x3D` are neg/not; `0x05`/`0x06` branch on
`temp[0]`; and `0x12` source kind 5 reads the temp file. Since the
2026-12-10 batch the select family also runs: `0x33` stages one option and
`0x34` surfaces the menu and waits, the pick is written through the
container's API-variable alias table (id 1000 → `#select_type` in the
sample), and the script-variable file starts from the measured engine state
(cell 0 `#day` `-1`, every other cell `0`), so a variable the program never
writes reads as `0`. Each executed definition notes its site once
(`diagnostics.game_execution_notes`). The compact commands stay recorded
no-ops (the runtime command table is recovered only at the opcode→vtable
level), and every form outside the table keeps its named stop; so do unset
temp cells, null variables a restored session carries, and the native `idiv`
fault cases.

Read-only retail evidence (`BISHOP_CENSUS_GAME`, re-run 2026-12-10): the flow
from `prologue` crosses `main` → `morning` → `L07_001`'s seven lines →
`L02_000`'s first line (one scene crossing, 8 lines, 441 notes), and the
6,000-step continuation reaches no named stop — the 2026-12-09 stop at
`#idea` unset (pc 0x1b05) disappeared with the measured variable-file start
(`#idea = 0 > 0` now evaluates). The seven `L07_001` lines still lead into
the next story segment, so the rewrite's execution face is pinned by the
`bishop_game_execution_*` tests and the gated
`bishop_retail_game_flow_crosses_a_scene`; the retail scene selection itself
is still not reconstructed.

## Rewritten save

Since 02.10.10 (design §02.10.10) the save face is the adapter's own:
**rewritten save — not a restoration**. The native container's body layout is
still unread, so a session is saved as a schema-1
`SessionSnapshot` under `bishop/rewrite/no000`..`no026` on the client Save
mount — the script-variable table, argument/engine registers, return stack,
the temp[0] condition predicate, Game-scene switch, started-text flag, displayed
line and wait flag, pc, current label, scene and title cursor. The envelope is
`magic "BSXSAVE1" | schema | payload length | FNV-1a checksum | JSON payload`;
reads validate every field before touching the session, and writes use
`ClientStorage::write_atomic` (temporary file, fsync, rename). Corrupt, absent
and wrong-schema slots fail by name and leave the session
untouched.

The title 读取 item is implemented: it lists the first slot, a second confirm
restores the snapshot into the Game scene and removes the title layers, and a
missing save is a named diagnostic. The Game scene has an in-game entry too:
`F5` saves and `F9` loads slot 0 through the same helper/store path; the keys
are consumed before the script sees the frame, a failed write leaves the
previous slot untouched and a corrupt slot is a named `last_error` diagnostic.
The script surface is `boot.lua`'s own `StoreCommonData`/`RestoreCommonData`
helpers: `OutputData`/`InputData` record one request and the adapter applies it
at the tick boundary (slot = the helper's `_out`/`_in`, integer or decimal
string; the data table is not interpreted).
`export_original_save`/`import_original_save` still refuse the **native**
container.

## Mounts

| Mount | Contents | Access |
| --- | --- | --- |
| `Mount::Asset` (game folder) | `data/*.bsa` (opened by the shared `bishop/bsa` index reader), `data/bsxx.dat`, `data/embed.bsa`, `bsxx.ini`, `bsxx.cfg` | read-only |
| `Mount::Save` (client namespace) | native `save/common.dat`, `save/no000`..`no026` (kept opaque); rewritten `bishop/rewrite/no000`..`no026` | writable, one atomic blob per write |

The boot volume and the script pack are read as whole files (1,274 B and
4.6 MB); the fifteen retail archives are never read whole — an index is three
bounded reads (header, entry array, name area) and the payload is a subrange.
The installation directory is never written and no other mount is a
destination.

## Writable namespace

`HostServices::storage(ClientId)` plus `write_atomic` on `Mount::Save`
(`crysirror-core::service`), through [`save`](src/save.rs). A native save file is
a 32-byte ASCII-hex title prefix plus an opaque body; the body's field layout is
not established, so it is carried byte for byte and a field-level read fails by
name.

The rewritten save writes only `bishop/rewrite/no###`; the native
`save/no###` files are never touched. The **native** original container has no
recovered body layout, so `export_original_save`/`import_original_save` still
refuse by name rather than writing a guessed
container. `snapshot`/`restore` refuse one level up — the shared Lua VM exposes
no state serialisation; the rewritten save is not a VM
snapshot.

## Encoding policy

Per resource, byte-verified; there is no global encoding:

| Resource | Encoding |
| --- | --- |
| `bsxx.ini` | UTF-16LE (`INGK2DL@BISHOP` plus the title strings) |
| `bsxx.cfg`, `map/date/*.txt` | CP932 (the CP932-only `対応表.txt` name is the witness) |
| `boot.lua`, `*.layout`, `*_anim_sc.txt` | UTF-8 |
| BSA entry names | CP932 |
| `data/bsxx.dat` names and text | UTF-16LE inside the container |

The adapter decodes a name only where it must (`archive` entry names); layout
and animation text is parsed as UTF-8 and refused otherwise, and no Shift-JIS
fallback exists. Message text stays bytes until the shared text service shapes
it.

## Open ledger (M2)

## Limits and remaining gaps

- **The retail boot runs on rewritten units.** The six `LoadExScript` unit
  bodies are in no shipped `data/` file, so the crate serves its own rewritten
  bodies ([`units`](src/units)); the retail boot chain then reaches the title
  handoff (`bishop_rewritten_units_reach_title_frame`). These units are the
  adapter's rewrite, not the engine's scripts, and nothing here is a playable
  title.
- **The native denominator is static.** 638 native targets: 580 distinct `op
  0x60` immediate targets, 53 variable-operand records and 5 named host entries.
  5 are `Handled` (the three byte-verified string contracts and the two save
  bindings), 633 are source-`Open` under ten gaps, none is `Partial`. Under the
  Game-scene execution policy the retail flow out of `prologue` reaches
  `L07_001`'s seven lines and crosses into `L02_000` (2026-12-09 gate,
  §02.10.9.6 semantics); outside the policy the Game scene's first line is a
  declared start at the program's first `0x1D` site (retail `#msg:0`).
- **No behaviour over the retail copy.** No screen, frame or sound from the
  original program was observed; anything not exercised is not observed.
- The engine image is never executed, and the private unpacking output (image,
  OEP report, per-target tables) stays outside every repository.

## Platform matrix

States per cell: **not connected** (no host path), **source implemented** (code
exists in this crate), **release compiled** (`cargo test -p crysirror-bishop
--release` builds it), **behavior observed** (a run over the retail copy
produced it).

| Target | VM + dispatch | Shared image/layout | Host registration |
| --- | --- | --- | --- |
| Desktop (macOS, local toolchain) | release compiled | release compiled | source implemented |
| Desktop (Windows) | release compiled | release compiled | source implemented |
| Desktop (Linux) | release compiled | release compiled | source implemented |
| PS Vita | not connected | not connected | not connected |
| Switch | not connected | not connected | not connected |
| Headless replay | release compiled | release compiled | not connected |

No cell is `behavior observed`: the retail runs are the read-only census
(`examples/bishop_census.rs`) and the read-only script-flow gate
(`bishop_retail_game_flow_crosses_a_scene`), both against an installed copy and
neither a host/window run.

The adapter owns no window, device, pixel decoder, PCM decoder, shader or clock:
archives mount through `crysirror_resource`, `boot.lua` runs on
`crysirror-lua`, `.bsg`/`.gsa` frames decode through `crysirror-image`,
animation steps on `crysirror_scene::animation::FrameSequenceClock`, and text,
audio and video come from `crysirror-text`, `crysirror-audio` and
`crysirror-video`. No pixel or PCM decoder exists in this crate.
