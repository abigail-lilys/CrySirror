# crysirror-kid

Mode **adopt** (ADR 0102). KID uses a scenario VM with per-edition
instruction tables. The [engine guide](../../docs/wiki/engines/kid.md)
lists installation layouts and controls. MAGES. uses a separate adapter.

## Playing

`crysirror play path/to/game` recognises the PC releases of *Ever17 -out of infinity-* and *Never 7 - The End of Infinity* by the
`LNK` index of `script.dat`, their start scenario and their voice archive
(`crysirror-launch/src/detect/kid.rs`). Other games of the engine are not claimed.
`--nls gbk`, `big5` or `western` (the English *Ever17 -out of infinity-*) sets the text of releases that are
not plain Shift-JIS.

For *Never 7 - The End of Infinity*, `src/append.rs` compiles the bundled
SCRIP-400 text scenarios into VM blocks. The entry file supplies the register
order and constants shared by its continuation files. Script changes can
invalidate the offsets recorded in a save.

An instruction of unknown or unconfirmed meaning stops the game with its number and place.
To go on past those and have each kind logged once, set `lenient` in a project file next
to the game's folder:

```
crysirror play ./Ever17 --detect-only \
  | jq '.project | .assets = "Ever17" | .clients[0].config.lenient = true' > ever17.json
crysirror run ever17.json
```

Keys: click, Enter or Space to go on; right click or Esc for the menu; Ctrl skips; F1 is
automatic mode; F2 hides the text box; wheel and arrows move in menus.

`CRYSIRROR_KID_NATIVE=1` (or `native` in the client config) runs *Ever17 -out of infinity-* with its own
startup script, title menu and system threads. The host typesets dialogue,
choices, review lines, music titles and credits.

## Boundary

This crate owns the script machine, the profiles, the menus and the save format.
CrySirror owns everything else, through `src/adapter.rs`:

| Part | Shared service |
|---|---|
| Archives | `ClientStorage::open_read`, read in parts from the asset mount; nothing is unpacked or mounted |
| Saves | `kid/*.kid` in the save mount, `write_atomic` |
| Picture | `upload_rgba` and retained layers, 800x600; a blended picture is one `snapshot` layer; the program's presentation uploads its whole screen as one picture |
| Text | `glyph_run` layers on a half-width grid, `text_measurement` |
| Sound | `PlayResident` on channels 0 (music), 1 (repeating), 2 (sound), 4 (voice), each on its bus |
| Movies | `media_reader` with an AVI reader or the restored first byte of a KID MPEG-1 stream |
| Random numbers | `begin_session_seed` |

The crate has no platform code; every target uses the shared host services above.

Framework snapshots are not implemented and are refused, as in other `adopt` adapters.

## Execution

The default player starts at `op.scr` or `op00.scr`. The profiles define
the semantic operations shared by both. Groups `80` and `81` override the operand
widths of specific entries in `00` and `01`. Both `fd` and `ff` introduce a
little-endian conversation index. Group `90` shares all handlers with `10`
in *Never 7 - The End of Infinity*. In *Ever17 -out of infinity-* it has
its own table with non-advancing entries. For those entries CrySirror
yields a tick and leaves the bytecode position unchanged.
Where a game only borrows a layout, the decoder can list the operands but
the VM cannot infer the action. Unknown instructions stop strict execution.

The Windows editions have different group `10` tables. The 2008 release
uses CD track numbers, a separate title and album controller, and paired
character sprites. The download release uses music names from `bgm.dat`,
map markers and thread-owned surfaces. Its optional program mode reads
captions and credit rows from bounded data tables in the installed executable.
A program checkpoint captures the VM at a dialogue boundary. A load takes
effect after the current scheduler tick, before surface replay.

VM saves include caller slots and modified SC3 event data. Version 8
loads version 7 saves, resolving older call frames by script name. Stores
through `2a` use byte offsets and `2e` uses four-byte indices. They update
the loaded copy shared by threads in that slot. Archive files are read-only.

See [known limitations](../../docs/wiki/engines/kid.md#known-limitations)
for differences from the original programs.

## Checking an owned copy

```
CRYSIRROR_KID_GAME=path/to/game cargo test --release -p crysirror-kid -- --ignored --nocapture
cargo run --release -p crysirror-kid --example kid_inspect -- report path/to/game > kid-report.txt
cargo run --release -p crysirror-kid --example kid_inspect -- path/to/script.dat out
```

The first one decodes every script, image and sound, and plays the story twelve times
with changing choices. `report` counts what is not understood yet, with the operands but
without any text of the game. The last one lists an `LNK` or `AFS` archive or a single
file and writes decoded images, sound and scenario listings to the output folder; put
`never7` in front of the path for *Never 7 - The End of Infinity*, and `english`, `gbk` or `big5` for text that
is not plain Shift-JIS.

## Sources

The implementation uses format and instruction descriptions from the
following sources.

- `Never7win_3d.exe` from the 2008 Windows edition. Groups `10` and `90` start at
  `0x434a68` and `0x434b70`, effect tables at `0x4349e0` and `0x4349a8`. Addresses in
  `src/machine/never7.rs` and its submodules refer to this release.

- `Ever17PC.exe` of the download release of *Ever17 -out of infinity-* (the game program sits inside its
  launcher), read without running it: the dispatcher at `0x426de0`, its handler tables
  at `0x44dac4`, `0x44db8c`, `0x44c620`, `0x44c6e8`, `0x44ccb0` and `0x44cdd8`, the
  expression reader at `0x4018a0` and the effect tables at `0x44d378` and `0x44d328`.
  Addresses in the code refer to it.

- [e17p](https://github.com/uyjulian/e17p) by Sebastian Hagen and Svein Ove Aas (a
  mirror kept by uyjulian), commit f6b24f46009464b6d918ecb44f47aa4ade76947b,
  GPL-2.0-or-later: formats, instruction lengths and meanings of both games. "The
  reference" in the comments.
- [ever17-web](https://github.com/crytropy/ever17-web), the crytropy fork of
  [Empathy117/ever17-web](https://github.com/Empathy117/ever17-web) (copyright
  Empathy117), commit 537e3297c9e78aaebef2ebb3dfaea61b339243e0 of the fork,
  GPL-2.0-or-later: meanings, modes, effect names, music names, text tokens and movies
  of *Ever17 -out of infinity-*, from the Chinese (GBK) PC release.
- [Ever17 Scenario Scripts](https://github.com/arsym-dev/Ever17-Scenario-Editor), commit
  76955333988340f8f606c129e2c044836c13f55d, Apache-2.0: text tokens of the English
  *Ever17 -out of infinity-*, among them page end, large text and the length of a pause.
- [impacto](https://github.com/CommitteeOfZero/impacto), commit
  f1804e776748de7e8b228d822243be7979a8d918, ISC: instruction numbers, operands and
  meanings of the descendant in *Memories Off 6*, and how its threads work. Only what has
  the same number and operands in KID's scripts was used. Its movies, screens and saves
  belong to the later engine and do not fit.
- [Infinity-PSP-TL](https://github.com/bibarub/Infinity-PSP-TL), a fork of
  [dreambottle/R11-psp-english](https://github.com/dreambottle/R11-psp-english), commit
  62a7a6dfcb338eae1bd9bd9416d943393fe2c54d: tile images and `CNT` lists of the PSP
  releases. Its code has no licence; the one licence file covers only its Russian
  translation text (non-commercial, no derivatives), which is not used here.
- [MAGES. Engine Compendium](https://github.com/CommitteeOfZero/compendium), commit
  b87b68be2982016d35b3bb845e4902ec99d40c88, no licence stated: the descendant engine's
  operators, jumps and memory. Unconfirmed for KID where no other source agrees.
- `ADX` follows the public description on Wikipedia.
