# RPG Maker MV / MZ

[Engine Wiki](../README.md) · Adapter ID: `rmmv`

## Game status

| Game or project | Status and evidence | What the test reached |
| --- | --- | --- |
| Oasis | Title | The MV project rendered its title after the shared host changes. |
| MV and MZ test projects | Harness | Both projects reached New Game, saved and restored the same map in a fresh process. |

[Browse games listed only as RPG Maker](../games/rpg-maker.md). VNDB does not specify the generation for those releases.

## How do I tell MV and MZ apart?

Pass the project directory. The game can keep `index.html` at its root
or under `www/`. The detector uses `js/rpg_core.js` for MV and
`js/rmmz_core.js` for MZ.

## What has been tested?

The two test projects use standard scripts. Compatibility with third-party plug-ins varies by game.

<!-- vndb:begin -->

## Unverified games (1)

[VNDB catalog](../README.md#vndb-catalog) · 2026-12-15 · RPG Maker MV

At least one release uses the listed engine. **Unverified** means this page has no CrySirror run result for that game.

- [Tranniversary Death Drive](https://vndb.org/v68499)

<!-- vndb:end -->

## Implementation and references

- [Adapter guide](../../../crates/crysirror-rmmv/README.md)
- [Implementation](../../../crates/crysirror-rmmv/src)
- [Installed-game detector](../../../crates/crysirror-launch/src/detect/rmmv.rs)

