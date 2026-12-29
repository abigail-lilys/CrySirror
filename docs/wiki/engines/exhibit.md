# ExHibit

[Engine Wiki](../README.md) · Adapter ID: `exhibit`

## Game status

| Game or project | Status and evidence | What the test reached |
| --- | --- | --- |
| [Fami☆Spi!! ~Familiar Spirits!!~](https://vndb.org/v627) | [Story](../../../crates/crysirror-exhibit/README.md) | The v1 build reached dialogue 52 and wrote two autosaves. Playback stopped at the viewport command. |
| [Endless Jade Sea -Midori no Umi-](https://vndb.org/v7238) | Blocked | The 2011 replay stopped before the title at settings action 250. Later parser checks did not replay this path. |
| [Stray Sheep](https://vndb.org/v61288) (Volumes 1 and 2) | Blocked | Each volume stopped in the prelude at action 288. Later static coverage does not confirm a title screen. |

## How can I identify the build?

Open the folder containing `ExHIBIT.ini` and keep its script and resident
files beside it. Detection distinguishes the v1 path and the later
`resident.dll` path. When a script is rejected, record the detected ABI,
title revision and operation instead of assuming all ExHibit releases share it.

## What was actually tested?

The December 2 report records native operation tests and parser counts from
Famisupi v1 and Midori 2011. That report did not run those games. The table above links to the earlier playback reports.

<!-- vndb:begin -->

## Unverified games (43)

[VNDB catalog](../README.md#vndb-catalog) · 2026-12-15 · ExHibit

At least one release uses the listed engine. **Unverified** means this page has no CrySirror run result for that game.

- [Bakuon no Sedai, Chinmoku no Sekai](https://vndb.org/v9795)
- [Bishoku Joshou &#126;Hentai Goshujin-sama no Shokushu na Nichijou&#126;](https://vndb.org/v8184)
- [Clear](https://vndb.org/v467)
- [Demon Busters &#126;Ecchi na Ecchi na Demon Taiji&#126;](https://vndb.org/v15492)
- [Harukazedori ni, Tomarigi o. &#126;Futatsu no Omoi&#126;](https://vndb.org/v27999)
- [Hitozuma Netori Sharing &#126;Yamete Otto no Mae de Kore Ijou wa...&#126;](https://vndb.org/v22533)
- [Honoguraki Toki no Hate Yori](https://vndb.org/v19974)
- [Hoshizora Tea Party](https://vndb.org/v19659)
- [Icha Pri! &#126;Ojou-sama to Icha Love Ecchi na Mainichi&#126;](https://vndb.org/v2717)
- [Imouto Paradise!](https://vndb.org/v5295)
- [Imouto Paradise 2](https://vndb.org/v11920)
- [Imouto Paradise 3](https://vndb.org/v21766)
- [KAGITORI -BIRD IN THE CAGE HIDING THE KEY-](https://vndb.org/v25670)
- [Kara no Shoujo - Bishoujo Gakuen 1 -](https://vndb.org/v27654)
- [Kouyoku no Soleil -VII's World-](https://vndb.org/v9636)
- [Love Love ♥ Princess &#126;Ohime-sama ga Ippai! Motto Ecchi na Harem Seikatsu!!&#126;](https://vndb.org/v16657)
- [Love Sweets](https://vndb.org/v14269)
- [Magical Marriage Lunatics!!](https://vndb.org/v12559)
- [Natsu no Iro no Nostalgia](https://vndb.org/v16069)
- [Nyan Café Macchiato &#126;Sexy Times at the Cat Café&#126;](https://vndb.org/v12505)
- [Please Praise the SR Girls](https://vndb.org/v55256)
- [Primary &#126;Magical★Trouble★Scramble&#126;](https://vndb.org/v1475)
- [Primary &#126;Magical★Trouble★Scramble&#126; Gaiden Prim](https://vndb.org/v16029)
- [Princess Evangile](https://vndb.org/v6710)
- [Princess Evangile W Happiness](https://vndb.org/v8900)
- [Sakuranomori Dreamers](https://vndb.org/v18760)
- [Sakura no Mori † Dreamers 2](https://vndb.org/v20264)
- [Sei no Shoujo - Bishoujo Gakuen 3 -](https://vndb.org/v27656)
- [Sora-iro no Organ](https://vndb.org/v962)
- [Sora o Tobu, 3tsu no Houhou.](https://vndb.org/v764)
- [Succubus Sessions: Mami Mamiya’s Sweet Slice of Hell](https://vndb.org/v33130)
- [Summer's Ark 1](https://vndb.org/v49542)
- [Summer's Ark 2](https://vndb.org/v49543)
- [Summer's Ark 3](https://vndb.org/v49544)
- [The logic of the miniature garden](https://vndb.org/v14924)
- [The S-tier Hotties of Yunagi-so](https://vndb.org/v37083)
- [Tsuki no Shoujo - Bishoujo Gakuen 2 -](https://vndb.org/v27655)
- [Uchikano: Living With My Girlfriend](https://vndb.org/v22658)
- [Uchikano: Living With My Lovers](https://vndb.org/v22726)
- [Uchikano: Living With My Sister](https://vndb.org/v22725)
- [WanNyan ☆ a la mode! &#126;Which Girl Will You Choose? An Erotic Cat &amp; Dog Cafe Experience!&#126;](https://vndb.org/v17997)
- [Welcome to a Sexy, Open World](https://vndb.org/v25942)
- [Yuunagi-sou no S-kyuu no Kanojo-tachi 2](https://vndb.org/v47110)

<!-- vndb:end -->

## Implementation and references

- [Adapter guide](../../../crates/crysirror-exhibit/README.md)
- [Implementation](../../../crates/crysirror-exhibit/src)
- [Installed-game detector](../../../crates/crysirror-launch/src/detect/exhibit.rs)

## Known gaps

- **Rld.** The [ABI inventory](NATIVE_ABI.md) records original dispatch separately from implemented operand forms and static script usage. The v1 interpreter has 44 sample opcode IDs with no handler and additional unsupported forms in its handled IDs.
- **Resources.** The shared [voice bank](../crysirror-resource/src/exhibit_voice.rs) indexes a single companion volume. The [loose voice decoder](../crysirror-resource/src/exhibit_pcm.rs) produces stereo WAV from admitted PCM and IMA pages.
