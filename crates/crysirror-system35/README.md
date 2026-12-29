# crysirror-system35

Mode: **adopt** (ADR 0102). AliceSoft's System 3.5, 3.6, 3.8 and 3.9, the engines of its
Windows games from *Kichikuou Rance* to the last ones before System 4: an interpreter for
the original scenario pages, with drawing, message, map, sound and save rules of its own
and every device behind a shared service. System 1 to 3.0 have another bytecode and
are `crysirror-system3`, which uses the host side of this crate (`src/adapter.rs`, `src/text.rs`,
`src/services.rs`, `src/survey.rs`). System 4 is `crysirror-system4`.

## Playing

`crysirror play path/to/game` recognises a folder, or its `GAMEDATA` subfolder, with a
scenario archive `*SA.ALD` (or `ADISK.ALD`) whose first page carries one of the tags
`S350`, `S351`, `153S`, `S360` and `S380` (`crysirror-launch/src/detect/system35.rs`).
Nothing is unpacked, and nothing is written to the game folder.

The text encoding is judged from the scenario. `--nls sjis`, `gbk` or `utf8` sets it, for a
translated release that was judged wrong. The other settings are in the client config:

| Key | Meaning |
|---|---|
| `root` | game folder inside the asset mount |
| `fonts` | aliases for the gothic and the mincho face, both `default` |
| `encoding` | `auto`, `sjis`, `gbk` or `utf8` |
| `quirk` | `toushin2` for a *Toushin Toshi II* whose title was changed; other quirks follow from the title that the script sets |

Music: a disc track is played from the music archive `*BA.ALD`, from the files named in
`playlist.txt` or `_inmm.ini` (first line for the data track, then one file for each track
from the second on), or from the wave archive where the game does so. A plain disc is
not read. Keep the game's `.bgi` file alongside the archives. SACT reads
the track length and repeat count from it. For looping music, the runtime
uses the first forward sampler loop in the WAVE file when available and
otherwise keeps the table's range.

S3xMusic can stream two archive tracks at once. Channel zero uses the
number selected by `Prepare`. Channel one keeps its own PCM slot and
plays on the music bus. Both expose elapsed playback across loop passes.
Gain and pause requests issued during preparation follow that track only.
Replacing or stopping it discards its pending controls.
`WaitEnd` waits for the selected channel through preparation, finite
repeats and stop fades. An endless track continues after the first pass
releases the script.

Keys go to the scenario as they are: mouse, Enter, Space, arrows, Esc, Ctrl, Shift, Tab
and Page Up and Down. What they do is the game's choice.

## Boundary

This crate owns the interpreter (`src/script.rs`, `src/commands.rs`), the
surface depth and palette policy, command coordinates, the timed transition
sequence, messages and choices, unit maps, extension modules and save format.
The interpreter uses the standard library and `crysirror-indexed` and can
be tested with `--no-default-features`. The runtime connects the following
services through `src/services.rs` and `src/adapter.rs`.

Custom hosts supply `GameFiles::demo_frames` for the numbered pictures used
by `dDemo`, `tDemo` and `NightDemonDemo`. The runtime keeps the client’s ALK
directory open and reads one requested entry at a time. The per-entry limit
applies to each encoded picture. Empty slots keep their numbers. Timed films
hold the previous frame for missing pictures and use the original 33 ms tick.

For partial writes, hosts with fallible storage must implement
`SaveStore::load_for_update` and `GameFiles::loose_for_update`. Return
`Ok(None)` only for an absent file. The runtime checks the client's save
area first and only consults the installation when the save is absent.
A read error aborts the update before publication.

| Part | Shared service |
|---|---|
| Archives | `crysirror-formats-arc` `ald_catalog` and `alk::AlkCatalog` over `ClientStorage::open_read`, read in parts |
| Pictures | `crysirror-formats-arc` `images_a::alice_planes` (VSP, PMS, BMP, QNT with their palettes and masks) and `crysirror-image` for JPEG |
| Raster operations | `crysirror-indexed::raster` for word images, overlapping copies of pixels and shadow planes, RGB565 conversion, shape drawing, scaling, blending and transition filters |
| Saves | `system35/` in the save mount, `write_atomic`; a save of the original in the game folder is read when there is none yet |
| Picture on screen | one `present_surface` of the game's own window when it changed; the window's size follows the scenario |
| Text | `FontLibrary` glyph cells and `crysirror-indexed::Coverage` for the 8-bit surface |
| Sound | streamed `Play` for music, `PlayResident` for effects, one channel for each of the engine's slots; `PlayMidiStream` with messages from the crate's own sequencer |
| Text entry | host text input session |
| Pointer | standard shapes, or the game's own `.ani`/`.cur` pictures |
| Clock, random numbers | civil time of the host, `begin_session_seed` |

The engine reads its screen back, cycles palettes and mixes text with pictures on one
surface, so the CPU composes that surface at the game's size (640x480 as a rule). The
shared presenter scales it.

Framework snapshots are not implemented and are refused, as in other `adopt` adapters.
Every target uses the shared host services above.

## Features

| Feature | State | What is missing |
|---|---|---|
| Expressions, branches, calls, labels, stacks, arrays, strings | done | |
| Commands `A` to `Z` and `2F 00` to `2F 8C` | done but for the gaps in the [developer reference](../../docs/native-api/system35.md) | the reference implementation lacks the same ones |
| 8-bit, 15/16-bit and 24-bit surfaces, copies, blends, fades, transitions | done | |
| Messages, choices, ruby, number and string entry, backlog, skipping | done | |
| Unit maps (`V`) | done | |
| Music, effects, voices, MIDI, fades | done | a real disc |
| Original save files | read and written | |
| Modules `SACT`, `Gpx`, `ShArray`, `ShCalc`, `Math`, `RandMT`, `ShGraph`, `ShString`, `ShSound`, `ShPort`, `S3xMusic`, `MsgSkip`, `oujimisc`, `Confirm`, `dDemo`, `tDemo`, `NightDemonDemo` | done but for the gaps in the developer reference | |
| Opening films `nDEMO`, `nDEMOE`, `oDEMO`, `eDemo`, `eeDemo`, `AliceLogo` | skipped, logged once | their drawing, which no source describes |
| Movies, printing, network play, 3D sound | skipped, logged once | |

An unknown command number stops the game with its page and place, because its length
is unknown. A known command without an implementation reads its operands, is logged once
and does nothing. A missing picture or sound is logged once and left out.

## Unconfirmed

Everything was tested with constructed files only; no owned game has been run yet. By this crate's own reading:

- the functions of `ShArray`, `ShCalc` and `ShString` that the reference leaves out follow
  the pattern of their siblings; `ShGraph.ChangeEquColor` and `Gpx.FillAMapUnderBorder`
  follow from their names and neighbours
- argument types 0 (variable) and 18 (constant string) in `System39.ain`, used to skip
  a function that is unknown
- `VB` fills blocks of a unit map
- lengths of the sound fades of `SACT` are hundredths of a second
- unknown transition numbers of `SACT` and `Gpx` are drawn as a cross-fade and logged

## Checking an owned copy

```
cargo run --release -p crysirror-system35 --example system35_inspect -- report path/to/game > system35-report.txt
cargo run --release -p crysirror-system35 --example system35_inspect -- extract path/to/game G 12 picture
```

`report` decodes every entry of the archives, lists the modules that the game declares,
and runs the scenario four times with keys pressed by chance. It prints formats, numbers of
failing entries, the pages reached and every command and function that was left out, but
no text of the game. `extract` writes one entry as it is stored.

## Sources

The implementation is this project's own. Behaviour was learned from
[xsystem35-sdl2](https://github.com/kichikuou/xsystem35-sdl2) by kichikuou and
xsystem35 by Masaki Chikama, GPL-2.0-or-later, which is why this crate has that licence
too. `SOURCE.json` has the revision and the files.
