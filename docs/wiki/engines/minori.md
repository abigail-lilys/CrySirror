# minori

[Engine Wiki](../README.md) · Adapter ID: `minori`

## Game status

| Game or project | Status and evidence | What the test reached |
| --- | --- | --- |
| [Wind -a breath of heart-](https://vndb.org/v35) (Re:gratitude) | Story | Entered A001. The initial run stopped on a panel effect. |
| [ef - a fairy tale of the two.](https://vndb.org/v88) (The First Tale) | Story | Passed the opening snow effect and reached transition 17 in scene 102_04. |
| [ef - a fairy tale of the two.](https://vndb.org/v88) (The Latter Tale) | Story | Played the opening movie and reached input in pre001. |
| [Eden* They Were Only Two, On The Planet](https://vndb.org/v1286) | Story | Advanced to scene C008 in the extended replay. |
| [Tenshi no Nichiyoubi “ef - a fairy tale of the two.” Pleasurable Box.](https://vndb.org/v4189) | Story | New Game reached FD_01 after the settings check. |
| [Supipara - Alice the magical conductor.](https://vndb.org/v6700) (Story 01) | Story | Reached input in A00_01. |
| [Natsuzora no Perseus](https://vndb.org/v10597) | Story | New Game reached K01 after the settings check. |
| [Soreyori no Prologue](https://vndb.org/v15637) | Story | New Game reached K01 after the settings check. |
| [Tsumi no Hikari Rendezvous](https://vndb.org/v17872) | Story | Reached K18 in the unpaced replay and waited for a movie. |
| [Trinoline Genesis](https://vndb.org/v21295) | Story | Selected one route and reached input in FDA00. Other routes remain unverified. |

<!-- vndb:begin -->

## Unverified games (13)

[VNDB catalog](../README.md#vndb-catalog) · 2026-12-15 · Musica

At least one release uses the listed engine. **Unverified** means this page has no CrySirror run result for that game.

- [ANGEL TYPE](https://vndb.org/v162)
- [Eve of the 12 Months](https://vndb.org/v12562)
- [Hajimete no Novel Game](https://vndb.org/v19594)
- [Haru no Ashioto](https://vndb.org/v179)
- [Mashiroiro Symphony HD -Love is Pure White-](https://vndb.org/v1552)
- [Riddle Garden](https://vndb.org/v2994)
- [Sakura no Sakukoro -Haru no Ashioto Pleasurable Box-](https://vndb.org/v591)
- [Sono Hi no Kemono ni wa,](https://vndb.org/v23458)
- [Soyokaze no Okurimono -Wind Pleasurable Box-](https://vndb.org/v592)
- [Steal My Heart &#126;Rhapsody of Moonlight&#126;](https://vndb.org/v4421)
- [Tenshi no Nichiyoubi "Zoku, Princess Summer" Angel's Holiday - another story, for BugBug.](https://vndb.org/v20275)
- [Trinoline](https://vndb.org/v19644)
- [Tsumi no Hikari Rendezvous: Mikan Blossom](https://vndb.org/v37380)

<!-- vndb:end -->

## Implementation and references

- [Adapter guide](../../../crates/crysirror-minori/README.md)
- [Implementation](../../../crates/crysirror-minori/src)
- [Installed-game detector](../../../crates/crysirror-launch/src/detect/minori.rs)

## Known gaps

- **Ef presentation.** **Location** [VM](src/vm.rs), [host adapter](src/lib.rs) and [presentation](src/presentation.rs).
- **Native saves.** **Location** [globals](src/globals.rs) and [adapter](src/lib.rs).
- **Eden runtime.** **Location** [profiles](../crysirror-formats-arc/src/minori/profiles.rs), [factory](src/lib.rs).
- **Paz verification.** **Location** [shared PAZ reader](../crysirror-formats-arc/src/minori.rs) and [detection](../crysirror-launch/src/detect/minori.rs).
