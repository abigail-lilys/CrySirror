# Silky MES

[Engine Wiki](../README.md) · Adapter ID: `silky`

## Game status

| Game or project | Status and evidence | What the test reached |
| --- | --- | --- |
| `kimaten_patch.exe` revision (profile `kimaten-patch-title`) | Ending | Title, opening, investigations, choices and nested scenarios through all six endings; slots, portrait viewer, CG, Scene and Music collections. |
| [Fuyukuru. - Winter winds, adieu? -](https://vndb.org/v30012) (Japanese, `fuyukuru-101`) | Story / Gameplay | Windows x64 Release, [reviewed 1.01 installations](../../../crates/crysirror-silky/FUYUKURU.md). New game through the first choice in `FK004`. The first answer reaches two lines of `FK005`, the second returns to the title via `FK004B` and `FK004C`. |

Only reviewed revisions are supported. The second answer's return to the title
does not establish an ending. The two games use separate CrySirror save stores.

## Implementation and references

- [Adapter guide](../../../crates/crysirror-silky/README.md)
- [MES contract](../../../crates/crysirror-silky/ROOM_MES.md)
- [Implementation](../../../crates/crysirror-silky/src)
- [Installed-game detector](../../../crates/crysirror-launch/src/detect/silky.rs)
