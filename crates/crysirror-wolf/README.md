# WOLF RPG Editor

Onboarding mode is **adopt** (ADR 0102). The adapter reads the original
project files and implements `Game.exe`'s runtime in Rust: the event
command interpreter, variables, databases and XY arrays, maps and
characters, pictures and their effects, messages and choices, sound,
transitions and files. Menus, battles and most game systems of WOLF games
are common events in the game's own data (the Base System), so they run
through the interpreter rather than being reimplemented. CrySirror owns
the window, clock, input and text input, image decoding and the shared
colour/blur helpers, glyph rasterization, layer presentation (including
frozen-screen transitions), the PCM mixer and save storage.

## Sources

| Part | Original | Module |
| --- | --- | --- |
| Data files | `Game.exe` of the official editor packages (below); layouts cross-checked with WolfTL (Sinflower, MIT, `bfc38fc2735ab4f7f7ddbec8d57b7fef65f0712f`) and Wolf Trans (`dcf5d7625868e38597e161bf1e3f383841785de1`) | `src/data` |
| Command semantics | `Game.exe` 3.739 (IDA 9.0 decompilation of the dispatcher `0xA0DCF0` and its handlers), the editor's display templates in `Editor.exe`, and the official manuals (2.x CHM, current online manual) | `src/interp.rs`, `src/host*.rs`, `src/movement.rs`, `src/picfx.rs`, `src/sysvars.rs`, `src/textlayout.rs` |

Packages analysed (official downloads, kept in `local/reference/wolf`,
never committed):

| Version | Archive SHA-256 | `Game.exe` build |
| --- | --- | --- |
| 2.00 | `151c527530d26d39…` | 2011-10-15 |
| 2.2961 | `1288ab7bb954658d…` | 2022-08-08 |
| 3.06 | `dcf23da5a0db26aa…` | 2022-11-24 |
| 3.739 | `a9ebff8eb5ab8951…` | 2026-12-10 |

## Command coverage

All file-level commands of the 3.739 dispatcher are handled. The six-digit
codes `Game.exe` also dispatches (111001–6, 171000, 176000, 179000,
210000–210041, 250001–250101, 255001–255304) are compiled fast paths it
creates at load time for 111/121/171/176/179/210/250/255 with precomputed
jumps; the base commands implement their semantics.

| Code | Command | Handler (3.739) | Notes |
| --- | --- | --- | --- |
| 101/102 | message, choice | `0xA0FBE0`, `0xA0FFC0` | display codes and timing in `textlayout`; choice cancel, left/right key (100/101) and forced-stop (102) cases |
| 103/99 | comment, checkpoint | — | no operation |
| 104/105 | force-stop message / choice | `0xA10060`, `0xA10070` | raise a flag the waiting message/choice consumes |
| 106/107 | debug text, clear | `0xA10080`, `0xA12590` | logged |
| 111/112 | number / string conditions | `0xA12600`, `0xA12850` | string operator 6 is a regular expression |
| 121/122 | variables / strings | `loc_A130B0`, `0xA15850` | results saturate at ±2000000000, flag 2 computes in real numbers; all 23 string operations and the hidden codes (`0xA351B0`) |
| 123–126 | key input, variable+, automatic input, input ban | `0xA19FE0`, `0xA1A090`, `0xA1DDC0`, `0xA1DFB0` | keyboard codes are DirectInput scan codes + 100 |
| 130 | teleport | `0xA1E190` | transfers with transition modes 1/2 capture the screen first |
| 140/141 | sound / speech | `0xA1E570`, `0xA1E8C0` | speech was removed in 2.00 and does nothing, as in `Game.exe` |
| 150/151 | picture, screen colour | `0xA1EA30`, `0xA20D30` | delays, erase fades, easy windows and shapes, text pictures at Sys11 speed |
| 160–162 | transitions | `0xA21080`… | rule images from system database type 11 |
| 170–180 | flow control, erase, title, end, freeze, wait | `0xA211B0`… | 172 ends only the running event (`0xA21570`); a caller resumes |
| 201/202 | move route, wait for moves | `0xA219A0`, `0xA21A80` | route codes in `movement` (`0xA031C0`) |
| 210–213, 300 | common events, reservation, labels | `0xA21F40`, `0xA23160`, `0xA24300`, `0xA232E0` | targets ≥ 600000 are relative to the running common event |
| 220–222 | save/load, save values | `0xA24AD0`, `0xA253D0`, `0xA25C40` | see Saves |
| 230/231 | moves during events on/off | | |
| 240–242 | chip passability, chipset, chip overwrite | `0xA25FD0`, `0xA26060`, `0xA26270` | autotiles re-patterned by the editor's rule |
| 250–252 | database, database CSV, data insert/remove/copy/sort | `0xA267E0`, `0xA2BAF0`, `0xA2CAE0` | |
| 255–257 | XY arrays: cells, CSV, data operations | `0xA2DA40`, `0xA2EFF0`, `0xA2FB70` | |
| 260 | download | `0xA31200` | fails visibly (no network service) |
| 270 | party | `0xA31BE0` | |
| 280/281 | map shake, scroll | `0xA32D30`, `0xA32DB0` | |
| 290 | effects (pictures, characters, map, Pro masks) | `loc_A32FD0`, `0x9A1310` | Pro masks/filters are logged, not drawn |
| 401/402/420/421/498/499 | branch and loop markers | `0xA34AC0`… | |
| 1000 | Pro commands | | fail visibly |

## Contracts

- Data: `data::game_dat::GameDat`, `data::common_event::CommonEvents`,
  `data::database::Database` (`.project` + `.dat`), `data::map::Map`
  (layers stored top first) and `data::tileset::Tilesets` read every
  version of the sample projects to their end: 2.x seeded XOR encryption,
  Shift_JIS or (3.x flag byte 0x55) UTF-8 strings, LZ4-packed bodies and
  the 3.5 per-command blocks. Pro protected files fail by name; `.wolf`
  archives and `Data.wolf` are reported as unsupported by detection.
- Variables are evaluated by the operand ranges of manual `06valueget`
  (confirmed in `0x9E3D90`/`0x9DE360`/`0xA0A810`); system variables and
  strings follow manual `06systemvalue` with `Game.exe` defaults
  (`0x95F0E0`) and computed reads (`0x9E9230`), see `sysvars`.
- Game.dat settings used: 0 tile size, 1 character directions, 2 movement
  directions, 4 fps, 7 animation patterns, 8 step width, 10 character
  spacing, 11 line spacing, 12 choice line spacing.
- Rendering follows the manual's picture behaviour Ver2 bands (pictures
  numbered by band, Z order within a band), panorama and fog (system
  database type 13, Sys61–68), the 151 screen colour on the map and
  negative pictures, characters (8-direction sheets, `T`/`TX`/`$` names,
  overlays and linked pictures) and the map zoom.
- Files written by the game (`122` file output, CSV export, hidden PNG
  output) go to a user overlay in the save mount; reads see it first.
- Unknown commands, operations and parameters log a warning with the
  command; nothing is silently treated as success.

## Saves

220–222 name a save by file, as `Game.exe` does: an integer slot n is
`Save/SaveData%02i.sav`, and a string variable gives the file name (the
Base System 3.30+ uses `Save/System.sav` and `Save/SaveDataNN.sav`).
Each name maps to a versioned CrySirror JSON record (`src/save.rs`) in
the save mount: every variable, map and common self variables, the three
databases, XY arrays, the player's position and graphic, the party, the
pictures at rest and the screen tone. 221 reads values (database cells
included, flag 1 for an address held in a variable) from a record,
Sys24 reports existence, and 222 writes values into one. A load parses
the whole record before changing the live play. The original `.sav`
body is not implemented, so original saves cannot be imported; the wiki page's known gaps record the
native formats and why 3.x saves stay unsupported.

## Platforms

| Platform | Status |
| --- | --- |
| Desktop (wgpu + winit) | builds; samples of 2.00, 2.2961, 3.06 and 3.739 boot and play headless |
| iOS, Android, browser, PS Vita, Switch | not built for WOLF yet; no platform-specific code |

Tests: `cargo test --release -p crysirror-wolf` (plus `-- --ignored` with
the local packages: every sample parses, and every stored autotile
matches the recomputation rule).
