# Aoi / AGS

[Engine Wiki](../README.md) · Adapter ID: `aoi`

## Game status

| Game or project | Status and evidence | What the test reached |
| --- | --- | --- |
| Unidentified BOX8 release | Title | The installed script reached the title task and waited for input in an adapter test. |

<!-- vndb:begin -->

## Unverified games (10)

[VNDB catalog](../README.md#vndb-catalog) · 2026-12-15 · SystemAoi

At least one release uses the listed engine. **Unverified** means this page has no CrySirror run result for that game.

- [Akuma Musume no Kanban Ryouri](https://vndb.org/v16413)
- [Bunny Black](https://vndb.org/v3947)
- [Bunny Black 2](https://vndb.org/v8192)
- [Bunny Black 3](https://vndb.org/v12186)
- [Daisounan](https://vndb.org/v1196)
- [Shinobi Ryuu](https://vndb.org/v2684)
- [Suzukuri Dragon](https://vndb.org/v1086)
- [Suzukuri Dungeon: Karin in the Mountain](https://vndb.org/v26238)
- [Wafers &#126;Ohime-sama wa Kyou mo Kiken deshita&#126;](https://vndb.org/v2686)
- [Wizard's Climber](https://vndb.org/v783)

<!-- vndb:end -->

## Implementation and references

- [Adapter guide](../../../crates/crysirror-aoi/README.md)
- [Technical reference](../../native-api/aoi.md)
- [Implementation](../../../crates/crysirror-aoi/src)
- [Installed-game detector](../../../crates/crysirror-launch/src/detect/aoi.rs)

## Known gaps

| # | Item | Evidence | Done when |
| --- | --- | --- | --- |
| 2 | `dragon.dat`/`dragon.red` payload fields | the containers are read (`save::RecordContainer`/`save::RedSave`: 13-byte header, block stream, `ARead8\0\0` magic, no `0x94` XOR) and import/export round-trips the stored and raw-copy forms atomically; the retail payloads use block sub-codes 1/2 (233 bytes → `0x339c`, 1548 bytes → `0x1b80`), whose bodies are the unported 03.15 gate, so the field layout inside those payloads is still unread and the retail files fail by name | the sub-code bodies are ported (03.15) and a decoded retail payload is validated against a copy |
| 6 | 135 unreached `AGS.dll` exports | only 63 of the 198 exports are reachable from the instruction handlers; the rest have no script path in this profile | a script in this profile reaches one of them |
| 9 | Console hosts | PS Vita and Switch are `not connected` in the README matrix: no host path exists for this adapter | a console host registers the factory and runs a scripted boot |

Ledger verdicts: #2 is `unsupported` (`save::SlotContainer::decode` fails by
name on the retail sub-code 1/2 blocks, and `VmAdapter::export_original_save`/
`import_original_save` refuse via `Error::Unsupported` instead of synthesising
unread fields); #6 is `unreachable` (PE export census: 198 names, 63 reached,
135 with zero reachable call sites); #9 is `unsupported` (console platform
boundary, PS Vita and Switch `not connected`).

Retired in M2 (2026-12-15): #7, the missing `tools/native_api_inventory.py`
`aoi` profile. The generator now carries `TITLES["aoi"]` and `_aoi_catalogue`
and `--engine aoi --check` is clean;

Retired in 03.3/03.4 (2026-12-12): the sprite slot/x-table and transition
catalogue; the tick conversion; every captured opcode; the five-row
`MonsterSucceed`/card/point tables behind the menu family. `0x63`, `0x64` and
`0x65` stay defined but unused by this game, and `0x51` keeps its open operand
meaning; neither is a captured opcode.

Retired in 03.5 (2026-12-12): the cutscene frame gap. `0xe1`
(`_CTaskMoviePlay@16`) now drives shared `HostServices::media_reader` /
`media_info` / `media_frame` / `media_request`, so the picture and its audio
come from the shared media service; `pc2android`'s staging step transcodes each
loose Indeo 5 `.avi` into an Ogg/Theora+Vorbis `<stem>.ogv` companion
(`transcode_aoi_iv50_movies`) and `crysirror-aoi` opens that companion first.
A raw Indeo 5 AVI that bypasses packaging is refused by the shared AVI reader
and the adapter fails by name; no frame is fabricated and the script never
pretends the cutscene ended.
