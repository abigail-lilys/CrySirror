# Siglus

[Engine Wiki](../README.md) · Adapter ID: `siglus`

The desktop uses the upstream host for the standard Scene.pck and Gameexe.dat pair. Explicit localized pairs, nonstandard bootstrap paths and console sessions retain the workspace port.

## Localized Steam releases

For *Summer Pockets*, select the extracted game directory or a member of a
matching pair. The directory prefers `SceneZH.pck` with `GameexeZH.dat`, then
`SceneEN.pck` with `GameexeEN.dat`. Select `SceneEN.pck` explicitly for English
when both languages are installed. A standard `Scene.pck` takes precedence
during directory discovery. The localized pairs use separate project identities
and do not use `Scene-loc.pck`. When the pair declares title-specific
protection, the launcher requires an authorized `key.toml` for that edition.
The host stores new saves under its own user root. Opening the directory
does not import the original game's `savedata_zh` files.

Keep the game's fonts in `dat` alongside the other resources. Siglus reads
the bundled Japanese and Chinese faces directly, including for script font
queries and the font menu. If a selected face lacks a character, the player
looks for that glyph in the other project fonts and the host fallback.
Reopen the game after replacing a font file.

## Importing desktop saves

Select the native save directory for the language and edition you want to
play. Use a new directory under an existing parent for `--data-dir`.

```sh
crysirror import-siglus-saves "/games/Summer Pockets/savedata_zh" --data-dir ./summer-zh
crysirror play "/games/Summer Pockets/SceneZH.pck" --data-dir ./summer-zh
```

The offline importer checks numbered slots, `config.sav`, `global.sav`,
`read.sav` and paired PNG or BMP thumbnails before publishing them. It
preserves the original bytes. It skips launcher settings and unrelated
images. An existing destination, a linked save file or a malformed save
stops the import. Use separate data directories for different releases.
Resuming a slot still requires the matching scene pack and game configuration.
Editing a comment or save flags leaves the rest of the native file intact.
The save menu reads the latest thumbnail each time it creates a preview.
Copying, moving or deleting a slot updates its pictures when thumbnails
are enabled. If the storage provider refuses a change, the player attempts
to restore the previous files before returning failure to the script.
If a confirmed load fails while reading the slot or resolving its continuation,
dismiss the error to continue from the previous script. Automatic loads
without a confirmation report the error to the host.

## Desktop controls

| During dialogue | Action |
| --- | --- |
| Enter, X or left click | Reveal or advance the line |
| Space | Hide or restore the message window |
| P | Copy the message or the highlighted history row on desktop |
| PageUp or wheel up | Open history or move to an older entry |
| PageDown | Move to a newer history entry or advance dialogue |
| Escape, Z or right click | Close history or request the game's cancel menu |

Game scripts can disable shortcuts. A click while the message window is
hidden restores it and leaves the current line waiting.

In the desktop player's confirmation dialogs, use the arrow keys or Tab
to select a button and Enter or Space to activate it. Escape and right
click choose the last button, such as No or Cancel. Switching windows
while holding a key or mouse button cancels the press. Press again after
returning to make a choice, replay a line or skip a movie.

Instant display reveals the line immediately. Turn on auto mode to
advance pages automatically. Opening history or hiding the message
window pauses the page timer. Returning resumes the remaining delay.

A focused native text field accepts keyboard and IME input. Switching
windows preserves confirmed text and cancels unfinished composition.
In a headless input track, schedule `text` after the field receives focus.

Script screenshots and their flag files live under `captures/` in the
player's save directory. The offline slot importer leaves them alone.

## Translation patches

Place `Scene-loc.pck` beside the original `Scene.pck`. Keep both files.
CrySirror uses the original for startup and the translated pack for playback.
Each selected append uses its own pair. The patch replaces the full scene
pack. A malformed scene index stops loading and identifies the patch.

## Known gaps

A save and its thumbnail are separate files. The player cannot recover a
multi-file operation interrupted by process termination or power loss.

The localized Steam scripts require edition-specific authorization material.
For *Summer Pockets*, the original title flow and prologue continuation
remain unverified. Slot 0000 has two active `_stage_action` callbacks
on background object 1. The slot supplies each callback's object reference,
counter and integer arguments. The original script bodies determine the
motion curves. With those callbacks inactive the background sits about
25 pixels low at 354 × 199.

The original selection scripts and button templates remain unverified.
The Steam edition’s history button assignments, custom EX_BTN actions,
held scroll repeat timing and line endings with the original English and
Chinese fonts still need comparison with the game.
Long choices, vertical spacing, focus colors and animation timing still
need comparison against the game. Slots from earlier CrySirror
builds may contain a selection point after the decision and cannot
reconstruct its original input list.

During play, a nested inner save keeps the choices and pending STACK_SELPOINT
candidate from its own savepoint. History jumps and returns to a choice
restore those inner slots. After reopening a file, only the outer selection
table is available. If unrelated inner slots refer to different choices
with the same millisecond ID, the file gives no per-slot ordering to
distinguish them. Missing child records and uncommitted STACK_SELPOINT
candidates cannot yet be restored from disk.

The Steam save contains screen mode 2. CrySirror preserves that value
until an explicit mode change. Its exact desktop presentation and the
priority of simultaneous script animation overrides remain unverified.

The Steam edition’s original transitions into and out of the opening movie, sound
timing, wipe patterns, order of `LOAD_AFTER_CALL` relative
to fade-in and original callback body still need native comparison.

## Game status

| Game or project | Status and evidence | What the test reached |
| --- | --- | --- |
| [anemoi](https://vndb.org/v47937) | Title | The trial displayed its title menu after 6,000 host ticks. Menu input was outside that run. |
| [Summer Pockets](https://vndb.org/v20424) (Steam, Chinese) | [Harness](../../../crates/crysirror-siglus-integrated/tests/voice_session.rs) | The original slot 0000 restored a 1920 × 1080 stage. The harness substitutes diagnostic code at the saved prologue, FARCALL return and two background callbacks. It compares frames after reloading a new slot and checks that a diagnostic post-load scene returns through both saved scenes. |

<!-- vndb:begin -->

## Unverified games (96)

[VNDB catalog](../README.md#vndb-catalog) · 2026-12-15 · SiglusEngine

At least one release uses the listed engine. **Unverified** means this page has no CrySirror run result for that game.

- [3-nin Iru! &#126;Happy Wedding in Livingroom&#126;](https://vndb.org/v12161)
- [Ai Suru Musuko no Shitsukekata &#126;Mama-tachi no Otoko no Ko M Ka Kyouiku&#126;](https://vndb.org/v12133)
- [Akumu &#126;Aoi Kajitsu no Sanka&#126;](https://vndb.org/v2026)
- [Amase-Jima wa Irokoi Zakari](https://vndb.org/v45092)
- [Anastasia to 7-nin no Himegami &#126;Inmon no Rakuin&#126;](https://vndb.org/v22288)
- [Angel Beats! -1st beat-](https://vndb.org/v13774)
- [Chicchakunai Mon! &#126;School Bus de Omukae Chu Chu♥&#126;](https://vndb.org/v17088)
- [Einstein Yori Ai o Komete](https://vndb.org/v24987)
- [Einstein Yori Ai o Komete: Apollo Crisis](https://vndb.org/v31436)
- [Enkou JK Bitch Gyaru - Oji-san to Nama Pako Seikatsu](https://vndb.org/v20363)
- [Enkou Shoujo 2 &#126;JK Idol Marin no Baai&#126;](https://vndb.org/v21663)
- [Enkou Shoujo &#126;Rikujoubu Yukkii no Baai&#126;](https://vndb.org/v17048)
- [Floral Flowlove](https://vndb.org/v18842)
- [for elise &#126;Elise no Tame ni&#126;](https://vndb.org/v1863)
- [FORTUNE×WORLD &#126;Bokura ga Game o Tsukuru Riyuu&#126;](https://vndb.org/v48838)
- [Gakuen Heaven 2 &#126;Double Scramble!&#126;](https://vndb.org/v7769)
- [Gakuen Heaven: Boy's Love Scramble!](https://vndb.org/v850)
- [Game (=Eroge) Mitai na, Suteki na Koi ga Shitai!](https://vndb.org/v31045)
- [Gin'iro, Haruka](https://vndb.org/v18778)
- [Hanasaki Work Spring!](https://vndb.org/v16070)
- [Harem x Shangri-La](https://vndb.org/v39985)
- [Harmonia](https://vndb.org/v16510)
- [Hatsukoi 1/1](https://vndb.org/v9124)
- [Hatsuyuki Sakura: White Graduation](https://vndb.org/v7302)
- [Hoshi Ori Yume Mirai](https://vndb.org/v14265)
- [Hoshi Ori Yume Mirai - Rikka to Anata no 1-Shuunen Kinen, Icha Love Birthday](https://vndb.org/v28160)
- [Houkago Counseling Room](https://vndb.org/v64791)
- [Ikinari Succubus &#126;Icha Love Sakusei Life&#126;](https://vndb.org/v29749)
- [Imosapo! &#126;Genkin de Low na Kyonyuu Imouto ni, Oppai Momasete Moraimashita&#126;](https://vndb.org/v28539)
- [Imouto o Kegashita Kioku](https://vndb.org/v22156)
- [Imouto wa Namaiki Kasshoku Maid-san.](https://vndb.org/v49271)
- [Inmon Tougi Toshi Sodom &#126;Daikanshuu no Mae de Kyousei Jutai Saserareru Seisenki&#126;](https://vndb.org/v52801)
- [Izayoi no Fortuna](https://vndb.org/v9913)
- [Jimikko Muchimuchi Iinchou to Dosukebe Choukyou Seikatsu](https://vndb.org/v24647)
- [Juurin Oukoku - Elf Oukoku wa Kyodai Naedoko ni](https://vndb.org/v36156)
- [Kamimachi Sana-chan](https://vndb.org/v22553)
- ["Kareshi Inai Reki = Nenrei" Ja, Doushite Ikenai no yo!? &#126;Sei Torea Gakuen Ren'ai Kinshi Rei&#126;](https://vndb.org/v11180)
- [Karumaruka &#42; Circle](https://vndb.org/v12476)
- [Kinkoi: Golden Loveriche](https://vndb.org/v21852)
- [Kisaragi Gold ★ Star](https://vndb.org/v4851)
- [Kousai Toshi](https://vndb.org/v48532)
- [LAMUNATION!](https://vndb.org/v18344)
- [LO-Angle!!](https://vndb.org/v11725)
- [LOOPERS](https://vndb.org/v29445)
- [Love - Destination](https://vndb.org/v27068)
- [Love Replica](https://vndb.org/v9877)
- [Low na Imouto ni Succubus ga Toritsuita node Tanetsuke Yoyuu deshita.](https://vndb.org/v30895)
- [Low Rise!!!](https://vndb.org/v15909)
- [Low Spec!? &#126;Ore to Toshishita Kanojo to Seikyouiku!&#126;](https://vndb.org/v18875)
- [LUNARiA -Virtualized Moonchild-](https://vndb.org/v29444)
- [Mahou Shoujo Karen -Ingoku no Coliseum ni Kieta Akuochi Shimai-](https://vndb.org/v51674)
- [Mahou Shoujo Konoka Ishu Shokushu Mugen Rengoku](https://vndb.org/v17084)
- [Mashiro Summer](https://vndb.org/v7722)
- [Ma Shoujo &#126;M-Otoko Zecchou Jigoku&#126;](https://vndb.org/v12820)
- [Mikotonori! &#126;Imouto Miko to Nakadashi Jorei&#126;](https://vndb.org/v44902)
- [Minarai Onna Touzoku Aria no Ero Trap Dungeon](https://vndb.org/v44864)
- [Mosaic no Tenshi](https://vndb.org/v63318)
- [Naisho no Naisho!](https://vndb.org/v10926)
- [Nanami to Konomi no Oshiete ABC](https://vndb.org/v1620)
- [Natsuiro Asagao Residence](https://vndb.org/v10123)
- [Nemureru Hana wa Haru o Matsu. -Spring Come-](https://vndb.org/v6715)
- [Ore no Kanojo ga Gachi Hentai Sugiru](https://vndb.org/v22165)
- [Pakomane - Watashi, Kyou Kara Meimon Yakyuu-bu no Seishori Gakari ni Narimasu...](https://vndb.org/v20938)
- [planetarian &#126;Dream of Little Star&#126;](https://vndb.org/v34)
- [planetarian: Snow Globe](https://vndb.org/v27747)
- [Prima Doll: Ceremony of the Unknown](https://vndb.org/v49954)
- [Prima Doll: Winter Sky Fireworks / Snowflake Patterns](https://vndb.org/v29761)
- [Ren'ai Katei Kyoushi Rurumi ★ Coordinate!](https://vndb.org/v7101)
- [Rewrite](https://vndb.org/v751)
- [Rewrite: Cradles Tale](https://vndb.org/v21644)
- [Rewrite Harvest festa!](https://vndb.org/v8020)
- [Rewrite: Oka-ken Katsudou Kiroku Gaiden](https://vndb.org/v19611)
- [Sayagatari - Youtou no Yakusoku -](https://vndb.org/v64038)
- [Sayonara o Oshiete &#126;Comment te Dire Adieu&#126;](https://vndb.org/v1200)
- [Seihou no Prismgear](https://vndb.org/v12372)
- [Sei Shoujo &#126;Seido Ikusei Gakuen&#126;](https://vndb.org/v12431)
- [Seiso de Majime na Kanojo ga, Saikyou Yaricir ni Kan'yuu Saretara…?](https://vndb.org/v19165)
- [Seraphim Spiral -Shounen no Ori-](https://vndb.org/v3432)
- [Shinkyoku Soukai Polyphonica &#126;Farewell Song&#126;](https://vndb.org/v7727)
- [Shion no Ketsuzoku &#126;Kono Futashika na Sekai to Tenshi-tachi no Rondo&#126;](https://vndb.org/v7081)
- [Shoujo Meikyuu &#126;Inwai Shimai no Dansei Choukyou Shihaiki&#126;](https://vndb.org/v11426)
- [Shuki Shuki Daishuki!!](https://vndb.org/v13233)
- [Sokubaku Jouzu na Koakuma Musume ♪](https://vndb.org/v59022)
- [Sokubaku Suru Ane](https://vndb.org/v10355)
- [Sousouki Reginald](https://vndb.org/v7726)
- [Stella of The End](https://vndb.org/v29443)
- [Summer Pockets Sunnyside Stories](https://vndb.org/v69324)
- [Tekkai Jousai no Haika](https://vndb.org/v64068)
- [The God of Death](https://vndb.org/v2352)
- [Tsuki no Kanata de Aimashou](https://vndb.org/v24803)
- [Tsuki no Kanata de Aimashou: SweetSummerRainbow](https://vndb.org/v26485)
- [Tsumi naru Rasen no Ori -Whispers of Iscariot-](https://vndb.org/v16370)
- [Wake Ari JK Juuzoku Gakuen](https://vndb.org/v40006)
- [Yamiiro no Snow Drops](https://vndb.org/v6684)
- [Yuki no Yoru, Ore wa Imouto o Hadaka ni Suru.](https://vndb.org/v25593)
- [Zetsubou &#126;Aoi Kajitsu no Sanka&#126;](https://vndb.org/v2027)

<!-- vndb:end -->

## Implementation and references

- [Adapter guide](../../../crates/crysirror-siglus-integrated/README.md)
- [Technical reference](../../INTEGRATED_ENGINES.md)
- [Implementation](../../../crates/crysirror-siglus-integrated/src)

