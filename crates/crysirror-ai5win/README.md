# crysirror-ai5win

Mode: **adopt** (ADR 0102). This crate covers AI5WIN from *YU-NO - The Girl that Chants Love at the Edge of the World* to *Kakyuusei 2*, and
AIWIN of *Shuusaku*, *Kisaku* and *Kawarazaki-ke no Ichizoku*. The earlier AI5 interpreter for
*Doukyuusei 2* (Traditional Chinese edition) lives in `src/nanpa/`. The AI6WIN interpreter for *WORDS WORTH* (Windows 10 edition) lives in `src/ai6/`. All four share the host in `crysirror-system35`.

## Playing

For [Doukyuusei 2](https://vndb.org/v2337) (Traditional Chinese Windows),
pass the directory containing `nanpa2.exe` and `DATA/START.MES`. The
`nanpa2` profile reads loose AI5 scripts, Big5 dialogue, compressed GP4
and ANI resources, MAP and C5 fields, and numbered FLAG saves. Its VM calls the same surface,
font, input and audio services as the other profiles.

`crysirror play path/to/game` recognises a folder with a script archive `MES.ARC`, or one of its other
names, that holds scripts of the engine (`crysirror-launch/src/detect/ai5win.rs`). The title comes from the
name in `AI5WIN.INI` or its relatives, then from archives that one title has, then from the names of the
files. Any other game is played by the common rules for the kind of pictures that it has. Nothing is
unpacked, and nothing is written to the game folder.

| Key in the client config | Meaning |
|---|---|
| `root` | game folder inside the asset mount |
| `fonts` | font aliases, `default`; only the first one is used |
| `encoding` | `sjis`, `gbk` or `utf8`; also set by `--nls` |
| `title` | a title from the [wiki page](../../docs/wiki/engines/ai5win.md), for a changed copy |

Keys: arrows, Enter or the left button, Esc or the right button. Ctrl runs through text and Shift ends a
change of the picture. *Isaku* also has Space (window), S and L (saves) and Tab (map).

## Boundary

| Part | Source | Shared service |
|---|---|---|
| Archives, packed data | `src/formats/`, `src/files.rs` | `ClientStorage::open_read`, read in parts |
| Titles | `src/title.rs`, `src/games/profiles.rs` | |
| Statements and expressions | `src/script.rs`, `src/aiwin.rs` | |
| Pictures (GP4, GP8, GPX, G16, G24, G32, GPR, GCC, AKB, MMO) | `src/formats/picture.rs` | decoded here, since scripts draw them on their own surfaces |
| Surfaces, changes of the picture | `src/gfx.rs`, `src/effects.rs` | one `present_surface` when it changed |
| Animations | `src/anim.rs` | |
| Text | `src/text.rs` | `FontLibrary` glyph cells through `crysirror-system35::text` |
| Music, sounds, voices | `src/audio.rs` | `PlayResident` |
| What a title does alone | `src/games/` | |
| Saves | `src/save.rs` | `ai5win/` in the save mount |
| Window, input, clock, random numbers | `crysirror-system35::adapter` | |

Surfaces are kept in memory because scripts copy, compare and read back their pixels, and because a title
with 256 colours changes its palette under a picture that stays.

In YU-NO - The Girl that Chants Love at the Edge of the World, `System 22` manages overlay slots and `Util 101` moves the area
pointer. The [native call reference](../../docs/native-api/ai5win.md#windows-area-pointer)
describes how the game selects a tile from surface 4 when publishing a frame.

The interpreter uses the shared System 3.5 and indexed graphics crates. Its tests
can run with `--no-default-features`. Framework snapshots are unsupported.

In YU-NO - The Girl that Chants Love at the Edge of the World, `Util 100` affects palette loads and fades. `Util 213` lets a host that
reports signed pointer coordinates pause the VM over the menu area. The special
position `(-1, -1)` has no direction and does not trigger a pause.

## Features

| Feature | State | What is missing |
|---|---|---|
| Scripts of the seven kinds of code, saves, flags | done | |
| Pictures, animations, changes of the picture | done | animations of *Ashita no Yukinojou* and *Masaru: Ashita no Yukinojou 2* |
| Text, backlog, menus | done | in *Kisaku*, *Hagesaku*, *Kawarazaki-ke no Ichizoku* and the remakes, pages for choices, names, saves and the backlog are plain ones of ours |
| Music, sounds, voices | done | |
| Films | short films in *Shuusaku* and VSD1 program streams in *WORDS WORTH* and *Dragon Knight 4* | other formats |
| Maps and dungeons of *Isaku*, *Doukyuusei*, *Kakyuusei*, *Ai Shimai ~Futari no Kajitsu~* | done | |
| *Shuusaku*: rooms, clock, menus | done | the timetable, the list of things, the gallery of scenes |
| *Dragon Knight 4* | title and difficulty selection, dialogue, 0x10005 towns, scripted walks, stage briefings and party selection | camera paths, character animation, some windows, tactical actions and battle saves |
| *WORDS WORTH* (Windows 10) | AI6WIN startup, title, movies, dialogue, choices, MP floor events, read markers, FLAG import and CrySirror checkpoints | full original save compatibility, combat and further native calls |
| *Elf All Stars Datsui Jan 2* and *Elf All Stars Datsui Jan 3*: story | done | the game of tiles, the shop and the town |

A call that is not known is logged once and answers zero. A broken script stops the game with its name and
place. A missing picture or sound is logged once and left out.

## Unconfirmed

The following title-specific behavior still needs verification:

- the colour tables of *Doukyuusei 2* are looked for in the original program; where they stand is a guess
- the save call of *Elf All Stars Datsui Jan 2* and part of its utility calls
- titles that no source describes (early Windows editions of *WORDS WORTH*, *Tousaku*, the 24-bit *Koihime*) go with the title that is closest

## Checking an owned copy

```
cargo run --release -p crysirror-ai5win --example ai5win_inspect -- report path/to/game > ai5win-report.txt
cargo run --release -p crysirror-ai5win --example ai5win_inspect -- extract path/to/game MES.ARC START.MES start.bin
```

`report` names the title, lists the archives, decodes every picture, and runs the scripts four times with keys
pressed by chance. It prints formats, names of failing files, the number of scripts reached and every call that
was left out, but no text of the game. `extract` writes one entry as it is stored.

For AI6WIN installations such as *WORDS WORTH* (Windows 10 edition), `report`
checks script and data lengths, decodes AKB layers and reads media signatures.
The inspection command omits interactive runs. Use `crysirror play` on the
installation directory for the `words-worth` profile. The player streams
VSD1 movies from the archive. Click or press Enter to skip playback.

## Sources

The implementation is this project's own. Behaviour was learned from
[ai5-sdl2](https://github.com/nunuhara/ai5-sdl2) and [libai5](https://github.com/nunuhara/libai5) by nunuhara,
GPL-2.0-or-later, which is why this crate has that licence too, and from the larger copy of them in
[ElfHub](https://github.com/Plastic-time/elfhub). `SOURCE.json` has the revisions.
