# RPG Maker 2000 and 2003

Onboarding mode is **adopt**. The adapter reads the original project files and implements the editor's runtime in Rust: the event interpreter, maps and characters, menus, messages and both battle systems. CrySirror owns the window, clock, input, image decoding, glyph rasterization, retained layer presentation, the PCM mixer and per-installation save storage.

```sh
cargo build --locked --release -p crysirror-desktop --bin crysirror
./target/release/crysirror play "/path/to/game"   # folder with RPG_RT.ldb and RPG_RT.lmt
```

| Edition | Detection | Canvas | Battle |
| --- | --- | --- | --- |
| RPG Maker 2000 (incl. 2000 Value) | `RPG_RT.ldb`, `RPG_RT.lmt`, database `ldb_id` ≠ 2003 | 320×240, 60 Hz | Turns: party command, one command per actor, actions by agility |
| RPG Maker 2003 | database `ldb_id` = 2003 | 320×240, 60 Hz | Active time gauges, side-view actors, database battle commands |

## Data

`src/lcf/generated.rs` is produced by [`tools/gen_lcf.py`](tools/gen_lcf.py) from the schema tables of liblcf (EasyRPG project, MIT) at commit `6854310c3432e553fd4ae672ce861899c80c3bd0` (`generator/csv/*.csv`, including the EasyRPG and Maniac extension fields). No liblcf source is copied; the table data defines chunk ids, types, defaults and 2003-only fields. `src/lcf/mod.rs` implements the encoding (BER integers, chunk lists, event/move command records, parameter curves, equipment, the map tree). Strings stay in the project code page as bytes, so saves round-trip without re-encoding. The code page comes from the launcher config, `RPG_RT.ini` (`Encoding=`), or a decode check over database strings (Shift_JIS first).

Runtime state is the original save record (`lcf::Save`): system, screen, pictures, party/vehicle/event locations, actors, inventory, targets, map info, panorama and the interpreter states of the foreground, parallel map events and parallel common events. Saving writes `SaveNN.lsd` into the client save root; loading prefers that slot and otherwise reads an original `SaveNN.lsd` beside the game (read-only). Actor names are written resolved, as RPG_RT does. liblcf's own `lcf2xml` reads the database, map tree, maps and saves this crate writes.

## Runtime

| Area | Implementation |
| --- | --- |
| Interpreter | [`interp.rs`](src/interp.rs): all RPG_RT command codes of 2000 and 2003 (messages, choices, number input, switches/variables with every operand source, timers, party, items, actor parameters, equipment, states, names, graphics, system music/sounds/graphics/transitions, encounters, shop, inn, name entry, teleport, vehicles, event locations, terrain/event queries, screen erase/show/tint/flash/shake/pan/weather, pictures, battle animations, move routes, waits, music, key input, tilesets, panorama, encounter rates, tile substitution, teleport/escape targets, access flags, menus, branches, labels, loops, call event/common event, erase event, game over, title, battle-only commands, 2003 class/battle-command/flee/combo/ATB/fullscreen/load/exit). Call stacks, per-indent branch selections, waits and key input live in `SaveEventExecState`. Patch commands (Maniac Patch, DynRPG, EasyRPG extensions) have no RPG_RT meaning and are skipped with a debug log. |
| Maps | [`map.rs`](src/map.rs): page conditions, passability from chipset flags (with wall autotile and counter rules), event/player/vehicle movement with move frequencies, stop counts, routes, jumps, animation, collision and touch/action/autostart/parallel triggers, scrolling and panning, encounter rates by terrain, boats, ships and the airship. |
| Rendering | [`tiles.rs`](src/tiles.rs) composes water (A), animated (C), terrain (D) autotiles and plain tiles into two view-sized canvases (below/above characters); the 47/50 neighbour variants are derived from edge and inner-corner rules. [`render.rs`](src/render.rs) submits panorama, characters (bush depth, flash, tone), pictures (zoom, rotation, transparency, tint, sprite sheets), weather, battle animations, timers and screen flash as ordered layers. Transitions: fade and wave cross-fade the frozen screen; the block, blind, stripe, border/centre, scroll, division, zoom and mosaic types use generated rule masks over the frozen screen. |
| Text | [`gfx.rs`](src/gfx.rs): glyphs are rasterized by the host font service, fitted to the editor's 6/12-pixel cells and coloured from the system graphic (20 font colours and the shadow). |
| Scenes | Title, map, main menu (2003 menu commands), item, skill, equipment, status, save/load (15 slots), end, shop, inn, name entry and game over ([`app.rs`](src/app.rs), [`menus.rs`](src/menus.rs)); messages with faces, control codes and typewriter timing ([`message.rs`](src/message.rs)). |
| Battle | [`battle.rs`](src/battle.rs): hit, evasion, critical, attack/skill/item effects, attributes and state ranks, variance, defend, charge, self-destruct, escape, transformation, enemy action ratings and conditions, troop page conditions (including the 2003 turn/command conditions), victory rewards. [`battle_scene.rs`](src/battle_scene.rs): the 2000 turn flow and the 2003 active-time flow, battle messages, animations and damage numbers. |
| Audio | [`audio.rs`](src/audio.rs): looping BGM with volume, tempo, balance and fade, pooled sound effects; MIDI goes through the host synthesizer and the GM bank in `CRYSIRROR_MIDI_SOUNDFONT`. A missing file is logged and playback continues, like RPG_RT. |

Shared capabilities added for this engine: palette-preserving PNG/BMP/XYZ decode (`crysirror-image::palette_decode`, slot-0 transparency) and the retained layer presenter moved from RGSS into `crysirror-runtime::layer_presenter`.

## Desktop resources

- Run Time Package: `CRYSIRROR_RPG2K_RTP` (2000) or `CRYSIRROR_RPG2K3_RTP` (2003) names an owner-installed RTP folder (CharSet, ChipSet, Music, …). It is mounted read-only below the game folder unless `RPG_RT.ini` sets `FullPackageFlag=1`.
- Font: the original 12-pixel font is a desktop font the owner supplies with `CRYSIRROR_RPG2K_FONT` (TTF/OTF/TTC path). Without it the host default face is used.
- `CRYSIRROR_RPG2K_NEW_GAME=1` starts a new game without the title (testing).

## Not covered

Movies (Play Movie) are logged and skipped. Japanese/English RTP file-name translation is not applied. Maniac Patch, DynRPG and Destiny patch features are not implemented. Wave-type picture and transition distortion, mosaic and zoom transitions are approximated as described above. Battle presentation follows the editor's layout in general terms; 2003 battler weapon animations, System2 gauge graphics and the alternative/traditional window layouts are simplified. The adapter has not been run against original 2000/2003 games on this machine (none are present).

Behaviour references: EasyRPG Player at commit `f7dc476f919752f01b6e80424e09d012e8ea844b` (GPL) was read for runtime semantics; none of its code is included.

Tests: `cargo test --release -p crysirror-rpg2k`; authored projects and player replays: `python3 -I tests/fixtures/replay.py <crysirror> <make_fixture> <out>` with `make_fixture` from `cargo build --release -p crysirror-rpg2k --example make_fixture`.
