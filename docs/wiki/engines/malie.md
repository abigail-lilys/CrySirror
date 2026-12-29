# Malie

[Engine Wiki](../README.md) · Adapter ID: `malie`

## Translation patches

Place unencrypted LIBP files ending in `-loc.pack` next to `data1.dat`.
The suffix is case-insensitive. CrySirror mounts the original archives first,
then patches in ascending filename order. The last matching file wins.
An unreadable or empty patch stops loading and reports its filename.

## Game status

| Game or project | Status and evidence | What the test reached |
| --- | --- | --- |
| [Silverio Ragnarok](https://vndb.org/v26785) | Story | New Game reached label `r_1a_a2`. Some effects and extra screens remain unverified. |

<!-- vndb:begin -->

## Unverified games (61)

[VNDB catalog](../README.md#vndb-catalog) · 2026-12-15 · Malie

At least one release uses the listed engine. **Unverified** means this page has no CrySirror run result for that game.

- [Aki Uso -The Only Neat Thing To Do-](https://vndb.org/v19604)
- [Angel Crown](https://vndb.org/v7902)
- [Ars:Magna!](https://vndb.org/v819)
- [Bluelight Magic](https://vndb.org/v4159)
- [Boukyaku Shitsuji to Koi Suru Ojou-sama no Memoir](https://vndb.org/v21534)
- [Danzai no Maria -The Exorcism of Maria-](https://vndb.org/v992)
- [Dear My Friend](https://vndb.org/v519)
- [Deep Love Diary -Koibito Nikki-](https://vndb.org/v19719)
- [Dies irae &#126;Acta est Fabula&#126;](https://vndb.org/v548)
- [Dies irae Also sprach Zarathustra](https://vndb.org/v32116)
- [Dies irae &#126;Interview with Kaziklu Bey&#126;](https://vndb.org/v18685)
- [Dokidoki Sister Paradise 2](https://vndb.org/v2268)
- [Don-chan ga Kyuu](https://vndb.org/v1656)
- [Electro Arms -Realize Digital Dimension-](https://vndb.org/v12487)
- [Furu Uso -Complete Four Seasons-](https://vndb.org/v22170)
- [Fu'un to Kou'un to Koi Uranai no Tarot](https://vndb.org/v19943)
- [Fuyu Uso -Snow World End-](https://vndb.org/v21161)
- [Gunjou no Sora o Koete](https://vndb.org/v1069)
- [Hare Uso -Original Harem Story-](https://vndb.org/v23024)
- [Haru Uso -Passing Memories-](https://vndb.org/v17978)
- [Hatsukoi &#42; Syndrome](https://vndb.org/v20432)
- [Imitation Lover](https://vndb.org/v1074)
- [Kajiri Kamui Kagura](https://vndb.org/v5844)
- [Kimi to Hajimeru Dasanteki na Love Come](https://vndb.org/v22583)
- [London Detective Mysteria](https://vndb.org/v8243)
- [Luna Sora](https://vndb.org/v586)
- [Luna x Luna](https://vndb.org/v69642)
- [Majino Complex](https://vndb.org/v4350)
- [Matsushima Biwako wa Kaizou Ningen de Aru.](https://vndb.org/v5615)
- [Natsu Uso -Ahead of the Reminiscence-](https://vndb.org/v18873)
- [Nuigurumer](https://vndb.org/v6442)
- [Omega Vampire](https://vndb.org/v19455)
- [Omertà &#126;Chinmoku no Okite&#126;](https://vndb.org/v5243)
- [Omertà Code:Tycoon](https://vndb.org/v10279)
- [Paradise Lost](https://vndb.org/v1951)
- [PO•PO•TAN](https://vndb.org/v196)
- [R.U.R.U.R &#126;Kono Ko no Tame ni, Semete Kirei na Hoshizora o&#126;](https://vndb.org/v418)
- [Sacrifice &#126;Seifuku Gari&#126;](https://vndb.org/v10302)
- [Sakashiki Hito ni Miru Kokoro](https://vndb.org/v1672)
- [Sengoku☆Maria](https://vndb.org/v43578)
- [Shin'en no Hitomi wa Koi no Iro](https://vndb.org/v14847)
- [Shiokaze no Kieru Umi ni](https://vndb.org/v609)
- [Shiro no Pikapika Ohoshi-sama](https://vndb.org/v11070)
- [Shopan!](https://vndb.org/v608)
- [Silverio Trinity](https://vndb.org/v19223)
- [Silverio Vendetta](https://vndb.org/v16134)
- [Sono Hana ga Saitara, Mata Boku wa Kimi ni Deau](https://vndb.org/v23244)
- [Soranica Ele](https://vndb.org/v3866)
- [Sora no Baroque](https://vndb.org/v21524)
- [Soushuu Senshinkan Gakuen: Bansenjin](https://vndb.org/v16131)
- [Soushuu Senshinkan Gakuen: Hachimyoujin](https://vndb.org/v12455)
- [Tapestry -you will meet yourself-](https://vndb.org/v1378)
- [Tenmon Dokei no Aria](https://vndb.org/v18376)
- [Triangle Love -Apricot Fizz-](https://vndb.org/v19445)
- [Tsumi Koi x 2/3](https://vndb.org/v19307)
- [Uso Series Ninki Touhyou Kinen SS](https://vndb.org/v22618)
- [Vermilion -Bind of Blood-](https://vndb.org/v5843)
- [Waitress Paradise -Stay with me-](https://vndb.org/v4100)
- ["Yourou" &amp; "Baroque" Crossover Scenario](https://vndb.org/v26907)
- [Zettai Meikyuu Grimm &#126;Nanatsu no Kagi to Rakuen no Otome&#126;](https://vndb.org/v1970)
- [Zettai Meikyuu Himitsu no Oyayubi-hime](https://vndb.org/v15248)

<!-- vndb:end -->

## Implementation and references

- [Adapter guide](../../../crates/crysirror-malie/README.md)
- [Implementation](../../../crates/crysirror-malie/src)
- [Installed-game detector](../../../crates/crysirror-launch/src/detect/malie.rs)

