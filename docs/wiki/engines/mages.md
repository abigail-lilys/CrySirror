# MAGES.

[Engine Wiki](../README.md) · Adapter ID: `mages`

The engine of MAGES. (5pb.) with `SC3` scripts, for the PC release of
*Memories Off 6 ~T-Wave~*. It descends from [KID](kid.md)'s engine. The early PC releases
of *Chaos;Head* and *Steins;Gate* use [N2System](n2system.md) instead.

The game folder needs `SCRIPT`, `BG`, `CHARA`, `MASK`, `SYSTEM`, `BGM` and `SE`.
`VOICE` and `MOVIE` are optional. Each can be a `.CPK` archive or a `.cls` list
next to a folder of loose files. Detection compares SC3 string counts in
sampled chapters with the game's profile. Other releases need their own
tables, menus and instruction sets.

## Save files

SC3 uses `mages/SYSTEM.DAT` under the client save root. A failed mount
preserves the existing file and blocks subsequent writes until a successful
mount. Quick saves retain empty slots. CrySirror stores thumbnail drawing
commands in `mages/pictures.bin` and matches each picture by slot and date.
A damaged thumbnail file does not prevent loading a readable slot.

## Game status

| Game or project | Status and evidence | What the test reached |
| --- | --- | --- |
| Memories Off 6 ~T-Wave~ (PC) | Unverified | Only constructed files were tested: a small made-up story runs from its first script through text, a choice, a save and its loading to the end, and all menus take keys pressed by chance. In the player, without a window, the effects, a Theora movie, the text, the menus, the pictures of saves and a restart showed as intended. |

Known gaps: moving characters by a table (`10 0D`), drawing character waves (`10 30` stores the parameters), effects
on backgrounds (`10 36`), cut-ins (`10 2A`), two music tracks at once (`00 3A`), rumble,
system voices and sounds of the interface, and the slider for a television's picture size.
The public reference has none of these either. The pictures of saves and the options are
kept in files of their own, and framework snapshots are refused. Movies play as far as the
shared media path knows their format.

With voice sync enabled, text waits for the matching dialogue decoder and
follows playback. Music streams from the compressed entry. The shared
ADX decoder preserves predictor history at loop points. The player treats
`00 40` as a wait for a pending music stop fade. The original game's
condition remains unverified.

The separate sound commands `00 39`, `00 3C`, `00 3E`, `00 3F`
and `01 0B` lack verified wait or reset behavior. The VM reports them once
and consumes their operands.

Some instructions have no known meaning; they are logged once and passed over. One that is
not in the list of the game stops it with its script and place. The
[adapter guide](../../../crates/crysirror-mages/README.md) lists all instructions with
their state, what is unconfirmed, and how to make a report on an owned copy.
