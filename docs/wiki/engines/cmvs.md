# CMVS / CVNS

[Engine Wiki](../README.md) · Adapter ID: `cmvs`

## Game status

| Game or project | Status and evidence | What the test reached |
| --- | --- | --- |
| [Haruiro Ouse](https://vndb.org/v859) | Title | The integrated runtime displayed the animated menu in the 2008 build. |
| [Amatsutsumi](https://vndb.org/v18852) | Title | The integrated 2016 profile displayed the animated menu. A separate earlier adapter run reached dialogue. |
| [Kunado Chronicles](https://vndb.org/v32021) | Story | New Game reached the first dialogue and the in-game HUD. The same data directory survived a restart. |
| [HAPYMAHER](https://vndb.org/v10957) (Regret End) | Title | The integrated runtime displayed the HD menu and played audio. An earlier adapter run reached dialogue. |
| [Primitive Link](https://vndb.org/v658) | Blocked | The 2007 disc copy stopped at the startup dialog before the title. |
| Unidentified 2004 CVNS release | Startup | The integrated path displayed the publisher logo. The earlier CVNS run reached choices and settings. |

The two runtime paths have separate test records. The integrated adapter is the desktop default.

<!-- vndb:begin -->

## Unverified games (19)

[VNDB catalog](../README.md#vndb-catalog) · 2026-12-15 · CMVS / CVNS

At least one release uses the listed engine. **Unverified** means this page has no CrySirror run result for that game.

- [Akiiro Ouka &#126;Akiiro Renka Fandisc&#126;](https://vndb.org/v1210)
- [Akiiro Renka](https://vndb.org/v530)
- [Alto](https://vndb.org/v1209)
- [Aoi Tori](https://vndb.org/v21523)
- [Ashita no Kimi to Au Tame ni](https://vndb.org/v423)
- [Ashita no Nanami to Au Tame ni &#126;Ashita no Kimi to Au Tame ni&#126; Fandisc](https://vndb.org/v1190)
- [ChronoClock](https://vndb.org/v16208)
- [HAPYMAHER: Fragmentation Dream](https://vndb.org/v13108)
- [Hatsukoi Sacrament](https://vndb.org/v4495)
- [Majipuri -Wonder Cradle-](https://vndb.org/v187)
- [Majipuri -Wonder Cradle- Fandisc](https://vndb.org/v984)
- [Memoria](https://vndb.org/v1657)
- [Miharu - Alto Another Story](https://vndb.org/v1211)
- [Mirai Nostalgia](https://vndb.org/v6747)
- [Natsu ni Kanaderu Bokura no Uta](https://vndb.org/v2955)
- [Realive](https://vndb.org/v24725)
- [Seishun Fragile](https://vndb.org/v28304)
- [Shiawase Kazoku-bu](https://vndb.org/v9096)
- [The Princess, the Stray Cat, and Matters of the Heart 2](https://vndb.org/v19841)

<!-- vndb:end -->

## Implementation and references

- [Adapter guide](../../../crates/crysirror-cmvs-integrated/README.md)
- [Technical reference](../../native-api/cmvs.md)
- [Implementation](../../../crates/crysirror-cmvs-integrated/src)
- [Installed-game detector](../../../crates/crysirror-launch/src/detect/cmvs.rs)

## Known gaps

- **X64 dispatch.** Recover and implement every unresolved instruction, operand form, syscall, subselector, error and wait for this profile. The inventory retains the current branch-specific gaps, including image/draw state, native saves and the previously connected syscall paths with open behavior.
- **20211007 profile.** Dispatch reports unsupported for `0x2002` (the CMainFrameWnd counter and latch are recovered, while their host scheduling is unresolved) and, in the 2016 profile only, the render targets `0x2300`/`0x2301` with the draw groups 8 and 9 and record +6200 (`0x202b`) that sample them. The 2016 registration checks `0x22c0`/`0x22c1` report unregistered: they validate a machine-bound `comap.dat` this host cannot reproduce.
- **20040515 profile.** Review the script members that fail a linear scan and check the remaining instruction, expression and resource variants against the 2004 ABI. Verify the remaining story routes.
- **20221105 profile.** The VM reuses the reviewed 2021 dispatch table. Audit every selector this build actually executes and close the same 2021 gaps against this executable.
- **Software playback clock.** Match the original playback cursor observation, including the first-buffer gate, accumulated buffer count and the half-block lead in `0x1400877b0`. The shared mixer reports elapsed output frames since activation.
- **20070119 profile.** Connected the startup executable, PS2A loader, CPZ3 resource reader and profile-specific no-effect dispatch. The original installation renders its disc-check dialog.
