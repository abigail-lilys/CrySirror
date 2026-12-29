# RPG Maker 2000 / 2003

[Engine Wiki](../README.md) · Adapter ID: `rpg2k`

## Game status

| Game or project | Status and evidence | What the test reached |
| --- | --- | --- |
| RPG Maker 2000 and 2003 test projects | Harness | Both projects exercised map events, save and reload, and battle results. |

[Browse games listed only as RPG Maker](../games/rpg-maker.md). VNDB does not specify the generation for those releases.

## Which files does the player look for?

Keep `RPG_RT.ldb` and `RPG_RT.lmt` together in the game folder.
The database must be in LCF format; `RPG_RT.ini`, when present, is read
from the same installation.

## What has been tested?

The macOS release verified menus, scripted movement, saving, fresh-process
loading and battles in authored 2000/2003 test projects. The report did not test
an original commercial game.

<!-- vndb:begin -->

## Unverified games (2)

[VNDB catalog](../README.md#vndb-catalog) · 2026-12-15 · RPG-Maker 2000

At least one release uses the listed engine. **Unverified** means this page has no CrySirror run result for that game.

- [Danganronpa Another: Another Despair Academy](https://vndb.org/v31661)
- [Luke no Otsukai Daibouken](https://vndb.org/v61867)

<!-- vndb:end -->

## Implementation and references

- [Adapter guide](../../../crates/crysirror-rpg2k/README.md)
- [Implementation](../../../crates/crysirror-rpg2k/src)
- [Installed-game detector](../../../crates/crysirror-launch/src/detect/rpg2k.rs)

