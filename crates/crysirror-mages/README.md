# crysirror-mages

Mode: **adopt** (ADR 0102). The engine of MAGES. (5pb.) with `SC3` scripts, which descends
from KID's. The first and so far only game is the PC release of *Memories Off 6 ~T-Wave~*:
its archives, script machine, scenes, text, menus and saves. What was built was tested
with constructed files only; no file of the game has been seen.

The scripts and most of the screen flow belong to the engine. What belongs to the game is
in `src/mo6tw` (character table, font widths, lengths of its scripts, album) and in the
sprites and layouts of `src/ui`. Another game of the engine needs its own tables, menus
and list of instructions, since the later groups of instructions differ between games.

## Playing

`crysirror play path/to/game` recognises a folder with `SCRIPT`, `BG`, `CHARA`, `MASK`,
`SYSTEM`, `BGM` and `SE`, each either as `.CPK` or as a `.cls` list next to a folder of
loose files, whose scripts are those of the game: most sampled SC3 chapters must match
the known release’s string counts (`crysirror-launch/src/detect/mages.rs`). `VOICE` and `MOVIE` may be
missing. Other games of the engine are not claimed.

Each line in a `.cls` list identifies a file number. A blank line reserves
that number. Relative paths may use either slash convention and must stay
within the matching directory.

A project file may name a folder of the assets in the client's `root`:
`{"adapter": "mages", "config": {"root": "data"}}`.

| Key | |
|---|---|
| Click, Enter, Space | go on, choose |
| Right click, F3 | menu |
| Right click, Esc, Backspace | back in the menus; Esc hides the text box while text is shown |
| Ctrl, E | skip while held |
| 1, F4 | skip mode, automatic mode |
| Wheel up, Z | backlog |
| Q, E, wheel | pages of the menus |

An instruction that is not in the tables below stops the game with its script and place.
One whose operands are known and whose effect is not, or is missing, is logged once and
passed over, as the reference does.

## Boundary

This crate owns the script machine, the scenes, the text layout, the menus and the save
format. CrySirror owns everything else, through `src/adapter.rs`:

| Part | Shared service |
|---|---|
| Archives | `ClientStorage::open_read` and the shared `cri/cpk` reader; nothing is unpacked or mounted |
| Pictures | `crysirror-image` for DDS; the consoles' plain pictures are read here |
| Picture | `upload_rgba` and retained layers, 1280x720: `projected_mesh` for runs of one picture, `snapshot` with a mask filter for masked and captured pictures, `image` for movies. [`WaveGrid` and `ScreenFilter`](../crysirror-scene/src/layer/filters.rs) produce the background mesh and snapshot filter programs. SC3 controls the 160×90 sampling grid, phase updates and blur pass count. Only layers that changed are sent |
| Sound | Music streams with `Play` on channel 7. `PlayResident` handles effects on 0 to 2, voices on 3 to 5 and backlog replay on 6 |
| Movies | `media_reader` for two players; which formats play is the host's matter |
| Saves | `mages/SYSTEM.DAT`, `mages/pictures.bin` and `mages/options.json` in the save mount, `write_atomic` |
| Clock, random numbers | `begin_civil_time`, `begin_session_seed` |

The adapter uses the client's [PreparedAudioChannels](../crysirror-core/src/service/audio_channels.rs)
to cancel replaced preparations and release outstanding tickets on exit or fault.
Pending controls belong to the preparation ticket. The host receives the
latest gain and pause requests when polling reports readiness. On decoder
failure the adapter stops the affected channel and continues on the others.

The adapter reads each compressed archive entry in full. For type 3 ADX,
`crysirror_audio::adx` validates the header and supplies loop points before
submission. The worker decodes the original bytes without a WAV conversion.
The music stream keeps predictor checkpoints for seeks to arbitrary loop
frames. As a compatibility assumption, `00 40` waits only while the mixer
is completing a requested music stop fade. Replacing the track ends this
wait even if the new music loops. The reference leaves this opcode empty.

When voice synchronization is enabled, a voiced line follows the matching
dialogue source on channel 3. Preparation and pause hold text progression.
The reader can still reveal the line. A missing or failed source falls back
to the configured text speed. Mouth levels use the low two bits first at
six ticks per second, bounded by each voice’s declared little-endian tick
count and the next data offset. Only channels 3 through 5 animate speakers.

Entry points: `adapter::register` for the launcher, `host::Session` for a host of its own,
`engine::Engine` for a frame's list of things to draw and play, `survey` for the report.

| Target | State |
|---|---|
| Windows, Linux, macOS | through the shared host; run in the player on Linux, without a window, with a made-up game |
| iOS, Android, browser | no code of its own is needed; keys for skipping and the backlog have no touch gesture; not run |
| PS Vita, Switch | not built; decoded pictures may take up to 128 MB beyond what is shown |

## State

| Feature | State | What is missing |
|---|---|---|
| Archives, scripts, expressions, text tokens | done | a check on an owned game |
| Threads, labels, calls, waits, flags | done | |
| Text with ruby, names, colors, voice pace, tips, backlog, automatic mode, skipping | done | |
| Choices | done | |
| Backgrounds: placing, scaling, turning, fades, masks, links, waves, shattering | done | effects of `10 36` *; a captured picture is drawn flat when it shatters |
| Effects on the screen: blur, squares, waves, a captured picture as a mask | done | |
| Characters with eyes and mouths | done | moving them by a table (`10 0D`) *, waves * |
| Music, sounds, voices | done | two tracks at once (`00 3A`) *; sounds of the interface *, for which the game has no archive |
| Movies, loaded ahead or not, and pausing them | done through the shared media path | |
| Restart from a script | done | |
| Title, system menu, options, save files, album, movies, music, voices, tips, records | done, with the game's sheets | the slider for a television's picture size, which changes nothing * |
| Saves | the game's own `SYSTEM.DAT` layout as far as the reference knows it | the original's file for the pictures of saves is unknown; they are in one of this crate's, and options in another |
| Framework snapshots | refused, as in other `adopt` adapters | |

\* The reference has no more either: it reads the operands and does nothing with them, or
marks the place as not written yet.

## Instructions

`Connected` means that the instruction does what the reference does with it. Numbers are
hexadecimal. `80` in the group byte makes `00 18` take plain numbers.

### Save ownership

The 48 quick slots and 48 full slots keep their physical IDs, including gaps.
The thumbnail file uses the same IDs and dates. A failed mount blocks writes
until the next successful mount. A damaged thumbnail file stays untouched
while readable native slots remain available. The save checker inspects a
detached copy and does not replace the current entries. On load the VM checks
the story thread, script buffer numbers and live call stack before changing
game variables. The game's scripts subsequently reload the script buffers.

### Group 00: machine, sound, saves

| Code | Purpose | Service | State | Remaining |
|---|---|---|---|---|
| 00 to 03 | end, create, end another, yield a thread | `vm` | connected | |
| 04, 1B | load a script, and go to it | `cri/cpk` | connected | |
| 05, 33 | wait frames, or until all text is skipped | `vm` | connected | |
| 06, 19, 1A | pause, control groups, own number | `vm` | connected | |
| 07, 08, 0A, 0B to 0E | jump, by table, on a value, call, far, return | `vm` | connected | |
| 09 | address of a label | | passed over | its operands, if any |
| 0F | loop | `vm` | connected | |
| 10 to 14, 55 | test, wait for, set, clear, copy a flag; return on one | `vars` | connected | |
| 15 to 17 | test or wait for keys, with a time limit | `input` | connected | |
| 18, 28 | set or copy a thread's words | `vm` | connected | |
| 1C, 1D | end of a frame, unused | | connected | |
| 1E | unknown | | passed over | its meaning |
| 1F, 20 | switch and case | `vm` | connected | |
| 21, 22, 2C | play, stop music, mark it as heard | `Play` | connected | second track of kind 2 |
| 23, 24 | play, stop a sound | `PlayResident` | connected | |
| 25, 4E | rumble | | passed over, as in the reference | what its three numbers mean, for `set_controller_rumble` |
| 26, 27 | sounds of the interface | | passed over, as in the reference | the archive |
| 29, 2B, 2D to 30, 32, 35, 36, 3D, 42, 49 to 4B, 4F | loading states, achievements, devices of the consoles | | connected, nothing to do | |
| 2A | saves: system data, slots, writing, reading | `ClientStorage` | connected | |
| 31 | mouth movements of voices | `cri/cpk` | connected | |
| 34 | quit | host | connected | |
| 37, 38 | play, stop a voice | `PlayResident` | connected | |
| 39, 3C | voice and sound waits | | channel consumed and logged | wait conditions |
| 3A | two tracks to change between | | marks them as heard; the reference plays neither | playing them |
| 3B | pause sounds | `AudioRequest::Pause` | connected | |
| 3E, 3F | reset sounds, stop loads | | logged | effects |
| 40 | wait for music stop | mixer channel 7 | retries during a stop fade | original wait condition unverified |
| 41, 52 to 54 | unknown | | passed over | their meaning |
| 43 | system messages | `ui::boxes` | connected | |
| 44 | system menu | `ui::system` | connected | |
| 45 | clock | `begin_civil_time` | connected | |
| 46 | asks for states: voice, skipping, automatic mode | | connected for 1, 5, 10, 11 | other numbers keep the word |
| 47, 48 | restart, reload the scripts | `vm` | connected; the reference does nothing or waits for ever | |
| 4D | system voices | | passed over, as in the reference | the archive |
| 50, 51 | icon of a save, fades of a system message | `ui::icons` | connected | |

### Group 01: surfaces, text, movies

| Code | Purpose | Service | State | Remaining |
|---|---|---|---|---|
| 00, 01, 03 | create and release surfaces | | connected | |
| 02 | load a picture | `upload_rgba` | connected | menu sheets load by themselves |
| 04 | fill a surface | layers | connected | |
| 0A | sines, scaling, easing | `vars` | connected for 0 to 6 | other kinds |
| 0B | MesVoiceWait | | logged | wait condition |
| 0C, 0D | show a line and wait for the reader | `text`, `page` | connected | |
| 0E, 0F, 21 | text modes, characters for line ends, tables | `text` | connected | |
| 10, 25 | open the backlog, add to it | `ui::backlog` | connected | |
| 11 | text box | `page` | connected | |
| 12, 13 | choices | `ui::choice` | connected | |
| 14, 15, 1F, 2D | unknown, the first two a choice of the system | | passed over | their meaning |
| 20 | capture the picture | `snapshot` layer | connected | |
| 22, 23, 27, 28, 2C | play and follow movies | `media_reader` | connected | |
| 24, 29 | load a movie ahead | | connected, only its number | |
| 26, 2A | play the movie loaded ahead | `media_reader` | connected; the reference only reads the operands | |
| 2B | pause movies | `MediaRequest::Pause` | connected; the reference only reads the operand | |

### Group 10: the game

| Code | Purpose | Service | State | Remaining |
|---|---|---|---|---|
| 00 | set everything back | `vars` | connected | |
| 01, 02, 07 | load, swap, copy backgrounds | layers | connected | |
| 03 | background of one color | layers | connected | |
| 04 | link two backgrounds | layers | connected | |
| 05, 06, 08, 0B | load, swap, copy characters | layers | connected | |
| 0D, 16 | move characters by a table | | passed over, as in the reference; `0D 4` says that none moves | the table |
| 0E to 11, 37 to 3A | unknown, the last four of later games | | passed over | their meaning |
| 09, 0A, 0C, 12 to 15, 1C to 21, 2D to 2F | menus, which follow the shared words | `ui` | connected | |
| 17 | shatter a background | `projected_mesh` | connected | |
| 1B, 23, 24, 34 | manual, save files, loading, title | `ui` | connected | |
| 22 | quick saves | `save` | connected | |
| 27, 33 | tips | `ui::tips` | connected | |
| 28, 29 | set skipping and automatic mode, open an album picture | | connected | |
| 2A | cut-ins | | passed over, as in the reference | what they look like |
| 30 | waves | `projected_mesh`, `filter.program` | connected for backgrounds and the screen | character settings are retained separately, drawing remains unresolved |
| 32 | names by number | | connected, the lines bring theirs | |
| 36 | effects on backgrounds | | passed over, as in the reference | what they look like |

## Unconfirmed

The reference plays the game without these, so they are this crate's own reading:

- a colored surface of `10 03` and `01 04`, the captured picture of `01 20` and of the two
  captures that backgrounds can show
- the words for the squares, the blur, the waves of the screen and the captured mask: the
  profile of this game does not name them, so their numbers are those of a later game,
  *Chaos;Head Love Chu☆Chu!*, with which 105 of the 111 other words agree
- a movie loaded ahead plays when `01 2A` asks for it, `01 2B 0` lets a paused one go on,
  and `00 47` and `00 48` both begin with the first script and keep saves and options
- waves of the screen are found for each pixel by four steps of approximation, at most
  two pixels off; the reference bends a grid instead
- threads ended by `00 02` in the middle of a frame
- waves of backgrounds are worked out at every second point of the grid
- the order and names of the options, and which switch belongs to whose voice
- how a choice is marked, how the save files are paged, their play time and date
- the order in which the music menu goes on
- which modes repeat a movie of the second player
- the right mouse button as the button of the menu

Read lines are kept by the script's number, a single letter under a ruby is centred, a
division by zero gives the largest number and a menu row past the last quick save is empty; the
reference does otherwise there, by mistake as far as can be told.

## Checking an owned copy

```
cargo run --release -p crysirror-mages --example mages_inspect -- report path/to/game > mages-report.txt
cargo run --release -p crysirror-mages --example mages_inspect -- extract path/to/game BG 12 bg.dds
```

`report` decodes every file, then plays the story four times without a picture, with keys
pressed by chance, and lists what stopped it, what was passed over and which instructions
ran. It holds none of the game's text and writes nothing to the game's folder. A smaller
number of frames after the folder makes the runs shorter.

## Sources

- [impacto](https://github.com/CommitteeOfZero/impacto), commit
  827b57b3d9a6417bfbf62de3972b9ba5d8f51261, ISC: "the reference". Instructions, operands
  and behaviour follow its sources, and the tables of the game come from its profile. Its
  licence is in `LICENSE-impacto`.
- [MAGES. Engine Compendium](https://github.com/CommitteeOfZero/compendium), commit
  b87b68be2982016d35b3bb845e4902ec99d40c88, no licence stated: facts about the machine,
  to check the operands against. Nothing was copied.
- `ADX` follows the public description on Wikipedia.
