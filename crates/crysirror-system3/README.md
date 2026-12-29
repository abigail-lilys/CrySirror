# crysirror-system3

Mode: **adopt** (ADR 0102). AliceSoft's System 1, 2 and 3.0, the engines of its games from *Rance* to
*Mugen Houyou*: one interpreter for the three versions of the bytecode, with the ways of single titles
beside it. System 3.5 and later are `crysirror-system35`, whose host side this crate uses.

## Playing

`crysirror play path/to/game` recognises a folder with a scenario volume `ADISK.DAT`
(`crysirror-launch/src/detect/system3.rs`). The checksum of the first 256 bytes tells one of 67 releases.
Any other game is played by the common rules of the version whose commands fit most of its pages. A
file of that name that fits no version is left to other engines. Nothing is unpacked, and nothing is
written to the game folder.

| Key in the client config | Meaning |
|---|---|
| `root` | game folder inside the asset mount |
| `fonts` | font aliases, `default`; only the first one is used |
| `encoding` | `sjis`, `gbk` or `utf8`; also set by `--nls` |
| `title` | a title from the [wiki page](../../docs/wiki/engines/system3.md), for a changed copy |
| `typing` | show text letter by letter |

Music is the FM music of `AMUS.DAT`. Where the script names a disc track, `playlist.txt` or
`_inmm.ini` gives the file: the first line is for the data track, then one line for each track.

Keys: arrows, Enter or the left button, Space or the right button, Esc and Tab. Ctrl runs through text.
The pointer also moves menus that knew only arrow keys.

## Boundary

| Part | Source | Shared service |
|---|---|---|
| Volumes | `src/services.rs` | `ClientStorage::open_read`, read in parts |
| Scenario, commands | `src/script.rs`, `src/commands.rs`, `src/engine.rs` | |
| Titles and what they do alone | `src/title.rs`, `src/titles.rs`, `src/field/` | |
| Pictures | `src/engine.rs` selects the layout and palette policy | `crysirror-indexed::alice` for GL3, VSP, 200-line VSP and PMS, shared picture service for BMP |
| Picture on screen | `src/screen.rs` controls the front and back surfaces | `crysirror-indexed` for drawing, clipping, coverage and fades, then `present_surface` on change |
| Text | `src/window.rs` | `FontLibrary` glyph cells through `crysirror-system35::text` |
| Music | `src/music.rs` turns a tune into register writes | the OPNA synthesizer of `crysirror-audio`, given a packed register score |
| Sounds | `src/audio.rs` | `PlayResident` |
| Saves | `src/save.rs`, `src/field/save.rs` | `system3/` in the save mount; a save of the Windows version in the game folder is read when there is none yet |
| Window, input, clock, random numbers | `crysirror-system35::adapter` | |

The core needs nothing but the standard library and can be tested with `--no-default-features`.
Framework snapshots are not implemented and are refused. The crate has no platform code.

## Features

| Feature | State | What is missing |
|---|---|---|
| Expressions, blocks, jumps, calls, strings, variable sets | done | |
| Commands of the three versions | done but for the gaps in the [developer reference](../../docs/native-api/system3.md) | the reference implementation lacks the same ones |
| Menus, verbs and objects, windows, name entry | done | |
| Pictures, palettes, fades, copies | indexed and opaque RGB bitmap pages | direct-colour BMP transparency |
| FM music with marks and repeats | done | MIDI and MDA versions of the tunes, rhythm samples |
| Disc tracks, sampled sounds | done | a real disc |
| Map walking of *Nise Naguri* and *Gakuen King* | done | |
| Openings and endings that System 1 titles hold in their program | done for the titles the reference covers | |

A command whose length is unknown stops the game with its page and place. A known one without an
implementation reads its operands, is logged once and does nothing. A missing picture, tune or sound is
logged once and left out.

## Unconfirmed

Everything was tested with constructed files only; no owned game has been run yet. By this crate's own reading:

- the vibrato of the FM chip is written to its register; the reference leaves it out
- a number of repeats set with `Y 19` also counts for FM music; the reference only heeds it for others
- text is smoothed towards the closest colour of the palette
- a changed game is judged by how many of its pages read to their end

## Checking an owned copy

```
cargo run --release -p crysirror-system3 --example system3_inspect -- report path/to/game > system3-report.txt
cargo run --release -p crysirror-system3 --example system3_inspect -- extract path/to/game ACG.DAT 12 picture
```

`report` names the title, decodes every scenario page, picture and tune, and runs the scenario four times
with keys pressed by chance. It prints formats, numbers of failing entries, the pages reached and every
command that was left out, but no text of the game. `extract` writes one entry as it is stored.

## Sources

The implementation is this project's own. Behaviour was learned from
[system3-sdl2](https://github.com/kichikuou/system3-sdl2) by kichikuou, a port of System3 for Win32 by
Takeda Toshiya, GPL-2.0-or-later, which is why this crate has that licence too. `SOURCE.json` has
the revision.
