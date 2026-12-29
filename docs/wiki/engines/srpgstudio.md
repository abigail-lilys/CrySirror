# SRPG Studio

[Engine Wiki](../README.md) · Adapter ID: `srpgstudio`

## Game status

| Game or project | Status and evidence | What the test reached |
| --- | --- | --- |
| Unidentified 1.316 release | Startup | The adapter ran one event page. The report does not establish normal scenario playback. |

<!-- vndb:begin -->

## Unverified games (5)

[VNDB catalog](../README.md#vndb-catalog) · 2026-12-15 · SRPG Studio

At least one release uses the listed engine. **Unverified** means this page has no CrySirror run result for that game.

- [Estolia Saga](https://vndb.org/v27026)
- [Heartium](https://vndb.org/v23104)
- [Hunting Melody &#126;The Phantom Penis&#126;](https://vndb.org/v25909)
- [Kuon no Kanata](https://vndb.org/v31812)
- [Mahou Shoujo](https://vndb.org/v19011)

<!-- vndb:end -->

## Implementation and references

- [Adapter guide](../../../crates/crysirror-srpgstudio/README.md)
- [Technical reference](../../native-api/srpgstudio.md)
- [Implementation](../../../crates/crysirror-srpgstudio/src)
- [Installed-game detector](../../../crates/crysirror-launch/src/detect/srpgstudio.rs)

## Known gaps

- **Host denominator.** The declared total is established: the embedded `MyScriptLib` type library parses as an MSFT library with 169 type infos, and interface `IRootItem` (IID `{936AF951-DAA3-40E5-B20A-16E6B0233778}`, DISPATCH kind) declares 131 functions, each with its DISPID, its vtable slot and its parameter list. `DENOMINATOR` now carries that number, and `ROOT_MEMBERS` holds the 98 members this copy's 255 units reach.
- **Root open.** Five non-gameplay M2 rows stay `Open` with complete type-library shapes:
- **Base data lists.** The base-data object answers `getCommandLayoutList` from the structurally addressed layout run. Two families it also answers are placeholders.
- **Scene table.** The controller interface is `[0x5032A0]` (handler `0x426540`, AddRef'd). The interface has 16 members in type-library order (wrapper vtable `0x4DFFA8` slots 7..22); member 0 `initializeMetaSession` is now answered behind the title gate (see that gap for its unread tables).
- **Battle frame.** The frame-level residue is the boundary: the screen fade (`draw::screen_effect`) and `root.drawAsyncEventData` are state-only/no-op roots with no `Visual` variant; `IScriptUnit.getParamValue` answers the decoded class parameter tables (`src/class_list.rs`) and `joinGuestUnit` is tracked as a session flag.
- **Meta session tables.** The answered part is the difficulty selection: `0x416360` stores the difficulty's id at `[0x502FB4]+4`, which `MetaSession.getDifficulty` (`0x425080`) matches against the runtime difficulty records at `[0x503270]+0x230` (record id `+8`, cached wrapper `+0x34`, unmatched id falls back to the first record). The unread part: `0x416B70` called with `[0x503270]+0x36C`, the `+0x384` list whose nodes' `+0xC` selects class-201 records to copy into the `[0x502FB4]+0x1FC` runtime list (`+8` id, `+0x184` option bits, `0x41E1D0(..., 2)`), the clear of the `[0x502FB4]+0x571EC` vector (`0x496A80`), the emptied list at `[0x502FB4]+0x57140` and the zeroed `[0x503178]`.
- **Project fields.** Eleven members read the project record through `[0x503270]+offset` (large-face `+0x6B0`/`+0x6B4`/`+0x6B8`, message black-out `+0x6C4`, fixed window `+0x6C8`, character chip `+0x6F8`/`+0x6FC`, icon `+0x700`/`+0x704`, map chip `+0x708`/`+0x70C`) and one reads its opening-skip flag at `+0x5F4` behind the console gate. The record itself is not decoded: it lives in the addressed bulk of `data.dts`, whose per-record transform 06.2 recovered but whose record layout is unread.
- **Event params.** Core gameplay command classes (`MessageShow`, `MessageErase`, `MessageTerop`, `StillMessage`, `MessageScroll`, `MessageTitle`, `InfoWindow`, `ChoiceShow` including its `0xD5` item list, `ScreenScroll`, `BackgroundChange`, `MusicPlay`/`MusicStop`/`SoundPlay`/`SoundStop`/`VideoPlay`, `SwitchAction`, `SceneChange`, `VictoryMap`, `SaveCall`, `ScriptExecute` and the 36-type `ICommand*` wrapper table in `script_js.rs`) are decoded and verified against `game.exe`. Only the six unread map-walker-priced classes (`UnitMove`, `UnitInfoChange`, `MapInfoChange`, `UnitCapacityChange`, `UnitAllCommand`, `PositionChoose`) remain deferred to M2 and fail visibly by name.
- **Event loader sequence.** The native loader reaches the event records through a fixed sequence of data-class lists (`0x45CE5A` onward), and that sequence is not decoded. The port therefore scans the section from the loaders' cursor and accepts the first list whose pages, tagged command lists and event-record tail all parse, with the following word in `1..=4096`.
- **Random number.** The step and the range are established: the handler at `0x426F40` advances the state at `[0x503118]` with `state = state * 0x343FD + 0x269EC3` and answers `(state >> 16) & 0x7FFF`, which is the C library's linear congruential generator followed by the usual high-bit mask, so the answer is an integer in `[0, 32767]`. What is still open is the *seed*: the state field is zero-filled at load and this copy's first call was not observed, so whether the engine seeds it (and from what) is not established.
- **Game area.** The project's own size record sits inside the encrypted `data.dts` bulk whose record layout is unread, so the launch plan carries a placeholder `640×480` and the port answers the same value. Nothing renders yet, so the value only sizes the window; a copy with another project size would be presented at the wrong shape once frames exist.
- **Project config.** The block itself is decoded: six texts, the `ConfigInfo` numeric block (8 options, 7 max values, 11 max parameters, 4 battle values, resolution index) and the 41-word `UserExtension` run, with the gate defaults of `0x483540`. Three boundaries stay open:
- **Project graphics.** A resolved record builds a picture object whose `getName` answers the record name, but the referenced `runtime.rts` division is not measured or decoded, so `getWidth`/`getHeight`/`draw`/`drawStretch` fail by name. Closing the entry requires reading the set-A pool division for the matched record (the shared media layer already classifies the payload), its pixel measure, and the asset path the host resolves; then the members answer like the native wrapper (`0x423CB0`, object `0x463400`).
