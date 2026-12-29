# elf AI5, AI5WIN, AIWIN and AI6WIN

[Engine Wiki](../README.md) · Adapter ID: `ai5win`

This adapter covers elf's Windows engines from 1997 through the 2008 remakes. A separate interpreter handles the Windows 10 edition of [WORDS WORTH](https://vndb.org/r57582).

An AI5WIN installation typically has `MES.ARC` or `MES.DAT` (scripts), `BG.ARC` (pictures) and `DATA.ARC`, as a rule with
`AI5WIN.INI`. All files belong in one folder; disc images are not read. Use `--nls gbk` or `utf8` when a
translated release shows wrong letters.

## Game status

"Described" marks the titles whose own rules
are described by a public player, "common" those that go by the rules of the closest title.

| Game | Title in the settings | Rules |
| --- | --- | --- |
| [YU-NO - The Girl that Chants Love at the Edge of the World](https://vndb.org/v1377) | `yuno` | described |
| [YU-NO - The Girl that Chants Love at the Edge of the World](https://vndb.org/v1377) (English) | `yuno-eng` | described |
| [SHANGRLIA](https://vndb.org/v3182) | `shangrlia` | described |
| [SHANGRLIA2](https://vndb.org/v3183) | `shangrlia2` | described |
| [Isaku](https://vndb.org/v2340) | `isaku` | described |
| [Doukyuusei](https://vndb.org/v185) (Windows 95) | `doukyuusei` | described |
| [Doukyuusei](https://vndb.org/v185) (2008) | `doukyuusei-2008` | described |
| [Doukyuusei 2](https://vndb.org/v2337) (AI5WIN, including download edition) | `doukyuusei2` | described |
| [Doukyuusei 2](https://vndb.org/v2337) (Traditional Chinese Windows edition) | `nanpa2` | loose AI5 scripts, Big5 text |
| [Kakyuusei](https://vndb.org/v2341) | `kakyuusei` | described |
| [Kakyuusei 2](https://vndb.org/v1083) | `kakyuusei2` | described; its AI6WIN edition is another program |
| [Ai Shimai ~Futari no Kajitsu~](https://vndb.org/v1836) | `aishimai` | described |
| [Be-Yond ~Kurodaishou ni Mirareteru~](https://vndb.org/v1973) | `beyond` | described |
| [Elf All Stars Datsui Jan](https://vndb.org/v2339) | `allstars` | common |
| [Elf All Stars Datsui Jan 2](https://vndb.org/v2295) | `datsuijan2` | story only |
| [Elf All Stars Datsui Jan 3](https://vndb.org/v2296) | `datsuijan3` | story only |
| [ELLE](https://vndb.org/v2293) | `elle` | described |
| [Koihime](https://vndb.org/v2347) | `koihime` | described |
| [Ashita no Yukinojou](https://vndb.org/v2342) | `yukinojou` | described, without animations |
| [Masaru: Ashita no Yukinojou 2](https://vndb.org/v2344) | `yukinojou2` | described, without animations |
| [Refrain Blue](https://vndb.org/v203) | `refrain-blue` | described |
| [Hyakki ~Inmoku Sareta Haikyo~](https://vndb.org/v2364) | `hyakki` | described |
| [Shuusaku](https://vndb.org/v1130) | `shuusaku` | described |
| [Kisaku](https://vndb.org/v1131) | `kisaku` | described |
| [Kisaku](https://vndb.org/v1131) (animated edition) | `kisaku-anim` | common |
| [Hagesaku](https://vndb.org/v33026) | `hagesaku` | described |
| [Kawarazaki-ke no Ichizoku](https://vndb.org/v2351) | `kawarazakike` | described |
| [Nonomura Byouin no Hitobito](https://vndb.org/v2346) | `nonomura` | described |
| [Nonomura Byouin no Hitobito](https://vndb.org/v2346) (remake) | `nonomura-2008` | described |
| [Dragon Knight 4](https://vndb.org/v498) (2007) | `dragon-knight4` | Title and difficulty menus, opening narration and dialogue. VSD1 playback, town maps, movement, interior transitions, tactical briefings and party selection. |
| [WORDS WORTH](https://vndb.org/r57582) (Windows 10) | `words-worth` | AI6WIN title, new game, VSD1 movies, dialogue, choices, floor events, read markers, FLAG import and CrySirror checkpoints. |
| [Hana to Hebi](https://vndb.org/v2365) | `hanatohebi` | described |
| [Lime Iro Senkitan ~Meiji Nippon, Otome Sakimorisu.~](https://vndb.org/v1314) | `raimuiro-senkitan` | described |
| [Lime Iro Ryuukitan X ~Koi, Oshiete Kudasai.~](https://vndb.org/v2345) | `raimuiro-ryuukitan-x` | described |
| [WORDS WORTH](https://vndb.org/v315) (early Windows editions), [Tousaku](https://vndb.org/v47667) and others | `unknown-gp4`, `-gp8`, `-g16`, `-g24`, `-aiwin` | common |

In [Dragon Knight 4](https://vndb.org/v498), use the mouse or arrow keys
and Enter to select an enabled title button. Advance dialogue with a click,
Enter or Space. Some window styles, transitions and status controls are
incomplete. Use the arrow keys to move in town and Enter to interact.
Town scenes support scripted walks, turns, model changes and animated
markers. Camera paths, walking poses and teleport effects are approximate.
At the deployment screen, select a portrait to change members. MT and AT
choose the command mode. Use the arrow keys and wheel in the field
preview, then press Escape to return. The settings panel offers audio
levels. **Starting combat stops at the first tactical action.** The turn
controller, combat results and battle resume are missing.

The [Windows 10 edition of WORDS WORTH](https://vndb.org/r57582) uses AI6WIN.
Click or press Enter to skip a movie, advance text or select a choice.
The fourth title option opens the extra menu. The replay, CG and music
lists use numbered entries. Replay availability is approximate. In the
CG viewer, Enter advances and Right moves to the next item. In the music
room, select a track again to stop it. Escape returns to the previous menu.
In the dungeon, Left and Right turn, Up moves forward and Down steps back.
Use the in-game diary choices to save or load a CrySirror checkpoint.
The panel has ten pages of ten slots. Escape or right-click cancels.
The player can import a native FLAG slot and restart its scenario page.
It does not restore the original call stack or SaveData preview. Writes
stay in the host save directory. Dungeon materials, actor replacement,
town transitions and trap effects are approximate. Combat, some native
services and the remaining floor modes are incomplete. Other AI6WIN editions
require their own identification and script checks.
Use [ai5win_inspect](../../../crates/crysirror-ai5win/README.md#checking-an-owned-copy)
to check the archives.

For the Traditional Chinese edition of [Doukyuusei 2](https://vndb.org/v2337), open the folder
containing `nanpa2.exe`, `DATA`, `MUSIC` and `SPEECH`. The player detects the
[earlier AI5 format](../../native-api/ai5win.md#nanpa2-traditional-chinese-edition)
from the startup script and uses Big5. Choose characters with the mouse and
click **END** to confirm the name. Press Enter or click to advance dialogue.
The player writes the original 3,072-byte FLAG records in its save mount.
On the town and school maps, use the arrow keys or click in the direction
of travel. Right-click a destination to walk there. Route selection and
collision handling at corners may differ from the original. The opening
`LOGO.AVI` is skipped.

The voice edition of [YU-NO - The Girl that Chants Love at the Edge of the World](https://vndb.org/v1377) runs the Japanese scripts when both launchers name
the same `vMES.ARC` and the translation requires `AI5CHS.DLL` and `mes_chs.bin`.
The player does not load Windows DLLs. Translated script archives can use GBK.

At startup, select the first line (`このディスプレイはカラー表示`) for colour.
Press Enter during the opening to skip ahead. Choose `最初から始める` for a
new game, select a save area and click `OK` to keep the default name.

Films are skipped except for the short ones in *Shuusaku*. *Shuusaku* lacks its timetable, its list of
things and its gallery of scenes. The remakes, *Kisaku* and *Kawarazaki-ke no Ichizoku* ask for choices, names and saves on
plain pages. The right-click menu of *Isaku* is not there; its keys are Space, S, L and Tab.

## Implementation and references

- [Adapter guide](../../../crates/crysirror-ai5win/README.md)
- [Developer reference](../../native-api/ai5win.md)
- [Implementation](../../../crates/crysirror-ai5win/src)
- [Installed-game detector](../../../crates/crysirror-launch/src/detect/ai5win.rs)
