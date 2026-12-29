# RPG Maker XP / VX / VX Ace

[Engine Wiki](../README.md) · Adapter ID: `rgss`

## Game status

| Game or project | Status and evidence | What the test reached |
| --- | --- | --- |
| Knight-Blade | Save / load | XP reloaded map 2 in a new process and entered battle. |
| Legionwood: Tale of the Two Swords | Save / load | VX Final Edition saved at the bed and restored the house on map 4. |
| Crysalis | Save / load | VX Ace saved at the crystal and restored movement on map 19. |
| In Search of Immortality | Title | The VX Ace offline input replay reached the title at frame 6,000. |

[Browse games listed only as RPG Maker](../games/rpg-maker.md). VNDB does not specify the generation for those releases.

## How do I tell XP, VX and VX Ace apart?

Open the directory with `Game.ini`. Keep its `Data` folder or packed
`Game.rgssad`, `Game.rgss2a` or `Game.rgss3a` archive with the game.

## What should I expect?

The December 6 macOS release run tested New Game and fresh-process saves for
Knight-Blade (XP), Legionwood (VX) and Crysalis (VX Ace); XP and Ace battles
were also exercised. A later offline Win32 check reached the title in In Search of Immortality. Check the [edition-by-edition member
inventory](../../../crates/crysirror-rgss/COMPATIBILITY.md) for the scope.

## Implementation and references

- [Adapter guide](../../../crates/crysirror-rgss/README.md)
- [Implementation](../../../crates/crysirror-rgss/src)
- [Installed-game detector](../../../crates/crysirror-launch/src/detect/rgss.rs)

