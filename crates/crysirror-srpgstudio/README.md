# crysirror-srpgstudio

SRPG Studio (`game.exe` 1.316, SapphireSoft) container readers, script host and
player port: `SDTS`/`SRTS`/`SDAT` containers, the per-record CryptoAPI transform,
the game's own JavaScript host and the `root.*`/`ScriptCall_*` surface.

Mode: **adopt**. The engine has no bytecode — its logic is the game's own
JavaScript — so the port implements the native semantics over CrySirror's shared
capabilities instead of hosting a second engine.

## Mode and entry point

- `adopt` under [ADR 0102](../../docs/adr/0102-engine-adoption-and-runtime-integration.md): the
  port keeps native semantics and resources, and takes drawing, audio, text,
  image decoding and the file capability root from CrySirror. It carries no
  private codec, renderer or second JavaScript interpreter: the interpreter is
  the workspace's pinned `boa_engine = "=0.21.1"`, the one `Cargo.lock` holds.
- Entry point: `crysirror_srpgstudio::adapter::register` links engine id
  `srpgstudio` into the player's `AdapterRegistry`. `crysirror-launch` calls it
  from `adapter_registry`, and
  `crysirror_launch::detect::srpgstudio::detect` builds the launch plan from the
  copy's two container headers.
- Client config: `{"game_dir": "/abs/path", "screen": [width, height],
  "language": "japanese"?}`. `game_dir` is the host's absolute directory of the
  installed copy; `screen` is the game area the port asks the host to present;
  `language` is validated against the engine's own name list and then unused
  because the text tables are not read yet. Unknown fields are rejected.
- Boot: one phase opens `data.dts` read-only and walks the store run, the next
  evaluates every `.js` unit in store order, the next decrypts the data section,
  and the last addresses its first event page. A phase that outlives the tick's
  allowance yields `BudgetExhausted`; once ready, each frame boundary (`WaitUntil`)
  runs one enter or move call of the addressed page (the page is not yet chosen by
  the engine's own loader sequence).

## ABI profiles

| Profile ID | Where it lives | State |
| --- | --- | --- |
| `srpg-exe-1.316` | `docs/native-api/srpgstudio.md` (VERSIONINFO, PE32, imports). The port never loads the executable; the census reads it for `ScriptCall_*` names. | Recognised; release compiled; behaviour of the executable itself not observed (it is never run) |
| `srpg-dts-v1` | `src/archive/sdts.rs`: header, group table, named store run, per-record transform (`src/crypto.rs`). | Implemented, release compiled; header and store walk observed on the retail copy |
| `srpg-rts-v10` | `src/archive/srts.rs`: header, 33 pool pointers, table, unnamed records and divisions. | Implemented, release compiled; index and 628 records observed on the retail copy |
| `srpg-sdat-v0` | `src/archive/sdat.rs`: `SDAT` + version + 16-byte body carried verbatim. | Implemented, release compiled; bytes observed, body role open |
| `srpg-script-store-v1` | `src/script_js.rs`: `u32 count` then `{u32 name_len, UTF-16LE name+NUL, u32 data_len, data}`, exact end alignment. | Implemented, release compiled; 255 units / 274 records observed |
| `srpg-js-host` | `src/host_api.rs`, `src/event.rs`, `src/script_js.rs`: `IRootItem` member rows, 27 hooks, 32 event-command classes, the pinned Boa context. | Implemented (98 root rows, 39 answering); release compiled; the store load observed, the host surface itself not observed at run time |

## Mounts

No shared archive mount. The port addresses the two containers itself: `data.dts`
is opened through its own read-only `std::fs` handle below `game_dir`, and
`runtime.rts` is read the same way by the media path. `system.dat`,
`localization.dat` and `language.dat` are addressed the same way. The copy is
never mounted writable and no byte of it is copied into the repository.

## Writable namespace

The client's `Save` mount only, and nothing is written to it yet:
`save%02d.sav`/`interruption.sav` are registered as the original save shape and
both directions report `Unsupported` until the envelope is established. The
installed copy stays read-only.

## Encoding

Script units are UTF-16LE and are decoded verbatim: no lossy code-page step and
no second interpreter. Names inside `SDTS` and `SRTS` are UTF-16LE too, and the
store walk requires exact end alignment. `game.ini` is UTF-8 without BOM; text
tables (`localization.dat`, `language.dat`) are not read yet.

## Remaining limits

- One addressed page runs; a scenario does not play. Boot decrypts the data
  section after the store run, checks its key copy against `system.dat[8..24]`,
  addresses the first structurally complete event page list, and runs its
  commands one enter or move call per frame. The page list is found by scanning
  because the loader's own class sequence is not decoded, so which page the engine would run
  first is not established. `root.getEventCommandObject()` answers the running
  `MessageShow` record; the wrapper interfaces of the other command types are
  unread. Nothing is drawn.
- `root.*` keeps its declared surface but 59 of the 98 rows are `Open`: those calls fail by name. The 39 answering rows
  read session state (pointer, game area, random stream, the running command) —
  the drawing, text and audio members reach no host service yet.
- `root.getRandomNumber` answers from a fixed-seed session stream because the
  retail range and seed are unestablished.
- The game area is the launch plan's placeholder, not the project's own record.
- The declared host denominator is unknown; 98 exercised members are a lower
  bound.
- Ogg, MP3, and WAV streams from both `runtime.rts` (set B slots 0/1) and
  `data.dts` (bulk groups 30/31, decrypted on demand) open through the shared
  `crysirror-audio` service.
- Original saves are neither read nor written; session snapshots are
  `Unsupported`.
- Copies served over `smb://`/`nfs://` are refused at detection: the container
  handle is a local file.

## Platform matrix

| Platform | not connected | source implemented | release compiled | behaviour observed |
| --- | --- | --- | --- | --- |
| macOS (desktop host) | — | containers, script host, port registration | yes (this branch, `cargo check/test --release`) | containers, the 255-unit store and one event page run on one retail copy; no rendering, no save access |
| Windows / Linux desktop | — | same source | not built on this branch | not connected |
| PS Vita / Switch | not connected | — | — | — |
| Web / wasm | not connected (the port opens a local file) | — | — | — |

`—` in the first column means the platform is connected; every other `—` means
the cell does not apply yet. The native contract is in
[`docs/native-api/srpgstudio.md`](../../docs/native-api/srpgstudio.md).
