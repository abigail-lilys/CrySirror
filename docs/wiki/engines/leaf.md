# Leaf

[Engine Wiki](../README.md) · Adapter ID: `leaf`

Two generations of Leaf's engine for Windows: the one with `LSCR` scripts, as in the PC
release of *White Album 2*, and the one before it with `LF` scripts, as in *ToHeart2* for
the PC.

The folder of *White Album 2* has `script.pak`, `bak.pak`, `char.pak`, `grp.pak`, `fnt.pak`, `BGM.PAK`,
`SE.PAK` and `VOICE.PAK`, the movies `mv*.pak`, and the archives of the first part in `IC`.
The Chinese edition adds `ck-gal.pak` and `fon.pak`, which are used when they are there;
`--nls sjis` asks for the Japanese text.

*ToHeart2* has `sdt.pak`, `bak.pak`, `char.pak`, `grp.pak`, `bgm.pak`, `se.pak` and
`voice.pak`, next to the program or in the folder `pak`, and its movies in `mov`.

## ToHeart2 progress

CrySirror imports the installation's `Sys.sav` on first use and writes its
own copy to `leaf/Sys.sav` in the save folder. CGs, replays, game flags
and mapped read blocks update during play. The installation stays unchanged.
Older JSON profiles carry forward. Keep `leaf/system.json` for settings,
names and entries without a native mapping.

The save menu starts in JSON mode. Choose **PC保存へ** to save a novel
message, choice or map wait to PC01–PC100 (`leaf/save_00.sav` through
`leaf/save_99.sav`). Esc cancels a pending save. **JSON保存へ** switches
back, and F5 always saves to JSON. Additional load pages distinguish
installed story saves (元) from the player's own PC slots (PC).
If the executable lacks readable music or scenario tables, the
[adapter guide](../../../crates/crysirror-leaf/README.md#toheart2-saves-and-tables)
describes the optional table file.

## Game status

| Game or project | Status and evidence | What the test reached |
| --- | --- | --- |
| White Album 2 (PC) | Unverified | The game itself was not tried. The real player, headless, runs a small constructed game with files of the same formats: title, movie, characters, text, transitions, shaking, snow, petals and rain, animated, turned and blended images, a movie inside of the picture, choice, event picture and saving. |
| ToHeart2 (PC) | Unverified | The game itself was not tried. The real player, headless, runs a small constructed game with files of the same formats: title, text, characters, transitions, petals, a movie inside of the picture, bent pictures, a picture out of parts, the reader's name, choice, clock, map, calendar, the bar at the side, menus and saving. |

Known gaps: nothing was compared with an original program.

- *White Album 2*: shaking, transitions, weather, animated images and movies inside of a
  picture follow the published sources of Leaf's older engines; the title, menus, album,
  date card and saves use their own look and format.
- *ToHeart2* still needs original Windows interoperability checks for
  system progress and story slots. PC export requires a host thumbnail
  and local time. Animated slots, chip scenes and some active effects
  still require JSON. The PC thumbnail excludes dialogue and menus.
  Its exact capture timing and filtering need comparison with Windows.
  Some transitions and the lens flare differ from the original.

A script function without a known meaning stops the game with its name and place; the
adapter guide says how to go on past it.

## Implementation and references

- [Adapter guide](../../../crates/crysirror-leaf/README.md)
- [Implementation](../../../crates/crysirror-leaf/src)
- [Installed-game detector](../../../crates/crysirror-launch/src/detect/leaf.rs)
