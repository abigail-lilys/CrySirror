# crysirror-leaf

Mode: **adopt** (ADR 0102). Two generations of Leaf's engine for Windows: archives, images,
text, scripts, playback and menus.

- **`LSCR` scripts**, as in the PC release of *White Album 2*. Scripts name the engine's
  functions in the game's own `.fnc` tables, and this crate goes by those names. What
  belongs to one game (start scripts, character names, places, the album) is data in
  `src/profile.rs`; another game of the engine needs a profile there.
- **`LF` scripts**, as in *ToHeart2* for the PC, in `src/lf`. Their functions have fixed
  numbers, which differ from game to game. What belongs to one game is the profile in
  `src/lf/game.rs` and the table in `src/lf/functions.rs`.

Archives, images, animations, layers, transitions, weather and the host's side
(`src/host.rs`, `src/adapter.rs`) are the same for both.

## Playing

`crysirror play path/to/game` recognises *White Album 2* by `script.pak` (or the Chinese
edition's `ck-gal.pak`) with one of its start scripts
(`crysirror-launch/src/detect/leaf.rs`). Both parts are on the title screen when their
files are there; the first part's archives stay in the folder `IC`. *ToHeart2* is
recognised by `sdt.pak`, next to the program or in the folder `pak`, with the script of the
first morning. Other games of the engine are not claimed.

The Chinese text of `ck-gal.pak` is used when its font `fon.pak` is there too. `--nls sjis`
asks for the Japanese text, `--nls gbk` for the Chinese one.

A function that this crate does not know stops the game with its name, number and place.
To go on past those and have each logged once, set `lenient` in a project file next to the
game's folder:

```
crysirror play ./WA2 --detect-only \
  | jq '.project | .assets = "WA2" | .clients[0].config.lenient = true' > wa2.json
crysirror run wa2.json
```

Keys: click, Enter or Space to go on; right click or Esc for the menu; Ctrl skips; F1 is
automatic mode; F2 hides the text; F5 saves quickly and F9 loads that; wheel up or arrow
up opens the backlog. In *ToHeart2* a click in the backlog plays the voice of the page,
and the bar at the right side has the backlog, saving, loading, automatic mode, skipping,
hiding the text and the darkness of the window. The settings show it always, on the
screens of the backlog only, or never.

### ToHeart2 saves and tables

The installation stays read-only. The save menu opens on the ten JSON
pages in `leaf/saveNN.json`. F5 always writes the first JSON slot.
Choose **PC保存へ** to switch to the ten PC pages or **JSON保存へ** to
switch back. The page arrows wrap within the selected format.
The load menu lists the JSON pages first, then occupied installed
`save_00.sav` through `save_99.sav` as 元01 through 元100 and client
copies in `leaf/save_NN.sav` as PC01 through PC100.
Files with the same number in different roots remain separate. A running
film or distorted picture may be absent on import.

The PC save prompt defaults to keeping an existing file. While saving,
Esc cancels and returns to the PC page. The story remains at its wait.
The host samples local time and renders both story planes into an 80 × 60
detached snapshot without the menu or dialogue. A worker encodes the
record. The session owner checks its revision and publishes it only after
the shared progress files succeed. A missing clock, unavailable presenter
or unsupported scene leaves the slot untouched. Switch to JSON to save
such a scene.

`lf::Player::export_original(slot, time, thumbnail)` writes a PC slot
in the client save mount. Call it with a zero-based index, a sampled
`CivilTime` and an 80 × 60 RGBA story image. The player checks the last
observed client slot before saving progress and again before publishing
the slot. Each replacement receives a fresh thumbnail ID.

The version 1 record is 30,952 bytes. It resumes the current novel message,
selection or map. The PC re-executes the waiting instruction, so an
`AddMessage2` record stores only the preceding text. The script block
addresses are one-based and the instruction pointer is zero-based. The
process pointer and movie handles are cleared. Static bitmap slots retain
their script coordinates and use the pixel dimensions from image decoding
when no crop was specified. Unavailable dimensions, active movie slots,
chip scenes, unsupported effects, missing wait metadata in older JSON
and fields that do not fit the PC layout cause an export error. Regular
JSON saves still work in those cases.

The player loads `leaf/Sys.sav` for native system flags and combines unlocks
and read blocks with `leaf/system.json`. The latter also stores settings, names
and progress without a native mapping. A JSON-only profile seeds the native
banks on its next save. With neither file present the player imports the
installation's `Sys.sav` if available. A malformed local native file stops
loading so it cannot be overwritten with a blank profile.

The PC system file has a 93,112-byte layout. The reader also accepts a shorter
file ending after the game flags or a complete scenario row. The writer retains
unknown rows and trailing bytes. The bit numbering follows `STD_SetBit` in
`my_inc2/MM_std.cpp`. The bank offsets follow `GM_Avg.cpp` in the pinned
[AQUAPLUS reference](SOURCE.json).

| Byte offset | Field |
| --- | --- |
| 0 and 12,500 | Two 100,000-bit CG banks, V then H, most significant bit first |
| 25,000 | 16 replay bytes, unlocked at 1 |
| 25,016 | 1,024 signed little-endian 32-bit game flags |
| 29,112 | 1,000 scenario rows of 512 read bits each |

`AVG_PlayBGM` unlocks the corresponding music-room entry at flag 128 plus
its zero-based table position, up to flag 167. The two auxiliary streams
use `AVG_PlayMusic` and leave these flags alone. Script names with the same
numeric scenario ID share the first matching read row.

The player looks for map positions, music order and scenario IDs in the
installed executable. An edition with unavailable tables can supply them
in `crysirror-leaf.txt` next to the archives. Keep all table positions,
including tracks absent from the local audio archive. Without a matching
table the music screen uses numeric order and read blocks remain local to
the script in JSON.

```
# Map field and coordinates, one row for each of the 22 places
place 0 400 300
# Track IDs in music-room order
music 5 2 7
# Numeric scenario IDs in native row order
scripts 301 302 303
```

Each player coalesces new marks by byte. A bounded task prepares one image
at a time. The owner checks the last observed file before publishing it.
Explicit saves cancel pending work and encode the full profile. Native
progress, JSON and the story slot are individually atomic, in that order.
If a later write fails, retrying uses the last successful revision. A
changed system file interrupts the save and leaves the story slot alone.

## Boundary

This crate owns the script machine, the profiles, the menus and the save format.
CrySirror owns everything else, through `src/adapter.rs`:

| Part | Shared service |
|---|---|
| Archives | `ClientStorage::open_read`, read in parts from the asset mount; nothing is unpacked or mounted |
| Saves | `leaf/*.json` and LF `leaf/Sys.sav` and `leaf/save_NN.sav` in the save mount, `write_atomic` |
| Picture | `upload_rgba` and retained layers, 1280x720 or, for `LF` scripts, 800x600; each side of a transition is one `snapshot` layer, patterns are its `mask` |
| Text | the game's own characters as images in `glyph_run` layers; without them and in menus the host's font, `text_measurement` |
| Sound | `PlayResident`, with `intro` for music in two parts, on channels 0 to 3 (music), 4 to 11 (voices), 16 to 47 (numbered by scripts) and 64 to 71 (single), each on its bus |
| Movies | `media_reader`, over the whole screen or, without their sound, as the image of a layer |
| Bent pictures | LSCR and LF select the effect and advance its phase. Shared [`Displacement`](../crysirror-scene/src/layer/filters.rs) builds the layer’s `filter.program` for the selected canvas. |
| Typing a name | `open_text_input_session`, only while a name is selected; without one the usual names can be used |
| Random numbers | `begin_session_seed` |

The adapter uses the client's [PreparedAudioChannels](../crysirror-core/src/service/audio_channels.rs)
to cancel replaced preparations and release outstanding tickets on exit or fault.
While a channel is preparing, the tracker keeps the latest gain and pause
requests for that ticket. It applies them on readiness and discards them
on replacement, stop or failure.
Leaf reports a decoder failure to the host and stops the script.

The crate has no platform code; every target uses the shared host services above.

Framework snapshots are not implemented and are refused, as in other `adopt` adapters.

## Features

| Feature | State | What is missing, and what it needs |
|---|---|---|
| Archives (`KCAP` with 44-byte entries, `LAC`), `TGA`, `BMP`, colour curves (`AMP`) | done | a check on an owned game; the older `KCAP` layouts are in `crysirror-formats-arc` only |
| Scripts, function tables, global variables | done; what is unknown stops with its place | a check on an owned game |
| Text with readings, pauses, small letters, both editions' fonts | done | the 24-pixel font is not used |
| Backgrounds, event pictures, characters, tones, brightness, flashes | done | a recording to compare with |
| Transitions: fade, patterns with soft edges, zooms, slides | done, with the curves of older engines | a recording; the two bits that change a pattern's speed (`0x200`, `0x400`) |
| Shaking: waves, jumps, pulses, turning | done as in an older engine | a recording; which numbers the game uses is in the report of `leaf_inspect` |
| Weather: snow, petals, sparks, rain | moves as in older engines, own look | the original images; the older engines count drops of rain but never draw them, so how rain falls and looks is this crate's own |
| Image slots of scripts, with turning, mirroring and blending | done | a recording |
| Movies in slots | done as in an older engine, without sound, as there; while one picture becomes another they lie in front of both, since the host's snapshots take no pictures that change | the arguments in an owned game |
| Animations (`.ani`, tagged `INAS`) | done after the loaders of two older engines | a check on an owned game; images in `.bbm` files |
| Scrolling and zooming (`S`, `Z`) | done as in the older engine when the function tables fit it | the function tables of an owned game |
| `CM`, `LogOut` | left out and logged | their arguments; wa2port found only `LogOut` in the scripts of *White Album 2* |
| Music, sound effects, voices | done | |
| Movies | done through the shared media path | a check on an owned game |
| Choices, shared flags, automatic mode, skipping read text, backlog with voices | done | |
| Text over the whole screen | done, own look | |
| Title, menus, saving, settings, date card | done, own look | the original screens are drawn by the program, not by scripts, and those of the older engines are of other games |
| Album, music and scene collections | done, own look | |
| Saves | own format, 23 slots and a quick one | original format: a save file from an owned game; those of the older engines are copies of their programs' own memory and do not help |
| Adapter, registration, game detection | done; the player runs a small constructed game | a run with an owned game |

### `LF` scripts

These come from the published source of the PC engine of *ToHeart2*, so what is done here
is known and not guessed. "Own" marks what this crate does in another way on purpose.

| Feature | State | What is missing |
|---|---|---|
| Archives (`KCAP` with 36-byte entries), `BMP`, `TGA`, `AMP`, `.ani` | done | a check on an owned game |
| Scripts: 43 instructions, 234 functions | done; an unknown number stops with its place | a check on an owned game |
| Text: names, colours, sizes, pauses, readings, pages; free text at any place | done, in the host's font; the reader's own name, typed before the story begins and kept in the settings and in each slot | voices that say the usual name are silent only where the scripts ask for that |
| Backgrounds by time of day and weather, event pictures, moving over them, tones | done | |
| Characters: coming, going, poses, places, brightness, opacity | done | |
| Transitions: through black, fade, 9 wipes, zooms, slides, closing, turning, patterns with their speeds | done; lines, noise, rings and the turning page (15 and 20 to 22) have an own look | a recording |
| Fading by patterns, flashes, shaking, noise, petals, the sun in the lens | done; the sun has the places of the original's spots in own sizes and colours | patterns that turn stand still |
| Days: parts of a day, holidays, cherry trees, calendar page, clock, map | done; the map has its fields with arrows between them, labels and people at the original's places when the program or `crysirror-leaf.txt` says them, and a list otherwise | |
| Choices, those that lead to scripts, shared flags, endings | done | |
| Music in three streams, sounds, voices with the names of their files | done | |
| Movies, also in slots | done through the shared media path | |
| Title, menu, saving with 10 pages of 10, extras: album, music, scenes; the bar at the side | done, with the original images and places where there are any; slots show the whole picture as it was | the album is in the order of its numbers, from which the original's differs in two pictures; the bar's handle goes where it is clicked and is not dragged |
| Settings | the original's choices, own look | |
| Pictures put together from parts (`...Chip...`, 29 functions), with moving figures and sounds in their animations | done | no scene of the game is known to use them |
| Waves (`WE`, `SetWavEffect`), the lens (`SetWarp`), the sinking picture (`SetRippleLost`) | done | traces behind the lens; the original counts rings on water (`SetRipple`) but never draws them, and so does this crate; where drops fall is chance, as there |
| Films of the engine's own format in slots (`SetBmpAnime`) | done | a check on an owned game |
| Saves | 100 JSON story slots, PC import, 100 client PC slots for supported waits and native system progress | a check on a save of an owned game |

### Other games with `LF` scripts

The published sources hold three more. All have the same script file and the same 43
instructions; the functions and the program around them differ.

| Game | What this crate would need |
|---|---|
| *Kusari* | an own table of functions: 213 of about 220 have names that *ToHeart2* has too, but only the first 46 have the same numbers; its rooms, chapters, items and staff roll; its own screens |
| *Aruruu to Asobo!!*, the bonus scenario of *Routes* and the launcher | the same: 206 of 211 names, 46 numbers; staff roll and wallpapers |
| *Tears to Tiara* | an own table: about 160 of 200 names, no number the same, and arguments that differ, such as layers for weather; its own screens, 1280 across. That would run the story. Some 40 functions load maps, move people on them and start battles; those are a game of their own in 3D and out of reach of this crate |

## Functions of `LSCR` scripts

"By an older engine" means that the name and arguments fit a function of an earlier Leaf
engine and that its behaviour was taken from there. "By its name" means that no source has
it, and that its name and whether the game's table has it wait say what it does. Each of
both is logged once as unconfirmed. Functions that are left out are logged once as well,
and the story goes on.

| Functions | Purpose | Connected | Through | Gap |
|---|---|---|---|---|
| `SLoad` | goes to another script | yes | none: the script machine | |
| `SCall` | runs another script and comes back | yes | none: the script machine | |
| `call` | runs a labelled block of the script | yes | none: the script machine | |
| `run` | marks the start of a script | yes | none: the script machine | |
| `print` `printEx` `printEx2` | text for the developers | yes | none: the script machine | |
| `ret` | leaves a script or block | yes | none: the script machine | |
| `int` | makes a whole number | yes | none: the script machine | |
| `float` | makes a fraction | yes | none: the script machine | |
| `rand` | a random number below the argument | yes | `begin_session_seed` for the first number | |
| `sin` | sine of degrees | yes | none: the script machine | |
| `cos` | cosine of degrees | yes | none: the script machine | |
| `tan` | tangent of degrees | yes | none: the script machine | |
| `asin` | arc sine in degrees | yes | none: the script machine | |
| `acos` | arc cosine in degrees | yes | none: the script machine | |
| `atan` | arc tangent in degrees | yes | none: the script machine | |
| `atan2` | angle of a point in degrees | yes | none: the script machine | |
| `pow` | power | yes | none: the script machine | |
| `sqrt` | square root | yes | none: the script machine | |
| `time` | milliseconds | yes | the tick count | |
| `SetMessage` `SetMessageE` `SetMessage2` | shows a line of text | yes | `glyph_run` layers | |
| `EndMessage` `WaitMessage2` | waits for the reader | yes | host input | |
| `K` | waits for a key | yes, by an older engine | host input | |
| `SetDemoMode` | lines go on by themselves | yes, by an older engine | host clock | |
| `W` | opens the message window, as the next line does | yes, by an older engine | | its arguments: the older engines have who speaks, ticks and a look, or only one |
| `WR` | closes the message window | yes | `glyph_run` layers | |
| `WN` `WNS` `WN2` `WNS2` | name of the speaker | yes | `glyph_run` layers | |
| `NevelMode` | text over the whole screen, or in the window | yes | `glyph_run` layers | |
| `NB` `NBR` | starts a page of text over the whole screen | yes, by its name | `glyph_run` layers | its arguments |
| `VI` | script number in the names of voices | yes | none: the script machine, voice bus | |
| `VV` | voice of the next line | yes | resident audio, voice bus | arguments 2 to 4 are volume, repeating and channel, by an older engine |
| `VX` | voice of the next line, from another script | yes | resident audio, voice bus | arguments 4 to 6 as in `VV` |
| `VA` | voice, on a channel next to that of the line | yes, by an older engine | resident audio, voice bus | |
| `VS` | stops the voice | yes | resident audio, voice bus | |
| `VW` | waits for the voice to end | yes, by an older engine | resident audio, voice bus | |
| `VXV` | volume of voices | yes, by an older engine | resident audio, voice bus | argument 3 is read as the channel |
| `B` `B2` | background without characters | yes | retained layers, `snapshot` groups, masks | argument 5 is read as the softness of a pattern's edge, 6 to 9 as the visible part; argument 10 of `B2` and `V2` is not used |
| `BC` `BC2` | background behind the characters | yes | retained layers, `snapshot` groups, masks | |
| `V` `V2` | event picture | yes | retained layers, `snapshot` groups, masks | |
| `H` `H2` | event picture | yes | retained layers, `snapshot` groups, masks | |
| `SetShake` `SetShake2` | shakes the screen | yes | retained layers, `snapshot` groups, masks | the numbers of the kinds are those of one older engine |
| `StopShake` | ends the shaking | yes | retained layers, `snapshot` groups, masks | |
| `StopSZR` | ends scrolling and zooming | yes, by its name | retained layers, `snapshot` groups, masks | |
| `WSZ` | waits for scrolling and zooming | yes, by its name | retained layers, `snapshot` groups, masks | its arguments, if any |
| `F` | to a colour and back | yes | retained layers, `snapshot` groups, masks | |
| `FB` | brightness of the picture | yes | retained layers, `snapshot` groups, masks | |
| `S` | scrolls the picture | yes, by an older engine | retained layers, `snapshot` groups, masks | arguments after the fourth |
| `Z` | zooms into the picture | yes, by an older engine | retained layers, `snapshot` groups, masks | arguments after the sixth |
| `R` | rain: wind, speed, amount | yes, by an older engine | `glyph_run` layers | whether this game means the same by it; with other arguments than three or four numbers it is left out and logged; the look is own |
| `C` `CS` | shows a character and waits | yes | retained layers, `snapshot` groups, masks | coming in from a side (argument 4) is a fade; argument 5 is the order, by an older engine |
| `CW` | shows a character with the next change | yes | retained layers, `snapshot` groups, masks | |
| `CR` | removes a character and waits | yes | retained layers, `snapshot` groups, masks | |
| `CRW` `CRW2` | removes a character with the next change | yes | retained layers, `snapshot` groups, masks | |
| `CM` | moves a character | left out | | arguments |
| `SetTimeMode` | picks the version of backgrounds and the tone of characters | yes | retained layers, `snapshot` groups, masks | |
| `SetChromaMode` | how much colour pictures keep | yes, by an older engine | retained layers, `snapshot` groups, masks | whether 255 and 256 are neutral |
| `SetEffctMode` | colour curves for pictures | yes | retained layers, `snapshot` groups, masks | |
| `SetWeather` `SetWeather2` | snow, petals, sparks or rain | yes | `glyph_run` layers | the bits from 256 on; the look of rain |
| `ChangeWeather` | wind, speed and amount | yes, by an older engine | `glyph_run` layers | |
| `ResetWeather` | ends the weather and waits for the last of it | yes | `glyph_run` layers | |
| `Calender` | a card with the date, in an own look | yes | retained layers, `snapshot` groups, masks | the original card |
| `LoadBmp` | puts an image into a slot | yes | `upload_rgba`, image layers | argument 4 is read as whose tone it takes; argument 8 is not used |
| `LoadBmpAnime` | puts an animation into a slot and plays it | yes, by an older engine | `upload_rgba`, image layers | arguments after the sixth |
| `SetBmpAnimePlay` | plays a sprite of an animation | yes, by an older engine | `upload_rgba`, image layers | |
| `WaitBmpAnime` | waits for an animation to end | yes, by an older engine | host clock | |
| `ResetBmpAnime` | empties a slot | yes, by an older engine | `upload_rgba`, image layers | |
| `ReleaseBmp` | empties a slot | yes | `upload_rgba`, image layers | |
| `SetBmpDisp` | shows or hides a slot | yes, by an older engine | `upload_rgba`, image layers | |
| `SetBmpLayer` | order of a slot | yes, by an older engine | `upload_rgba`, image layers | |
| `SetBmpParam` | blending and opacity of a slot | yes, by an older engine | `upload_rgba`, image layers | |
| `SetBmpBright` | brightness of a slot | yes, by an older engine | `upload_rgba`, image layers | |
| `SetBmpAlpha` | opacity of a slot | yes | `upload_rgba`, image layers | |
| `SetBmpMove` | place of a slot | yes | `upload_rgba`, image layers | |
| `SetBmpPos` | place and part of a slot | yes, by an older engine | `upload_rgba`, image layers | |
| `SetBmpZoom` | place and size of a slot | yes, by an older engine | `upload_rgba`, image layers | |
| `SetBmpZoom2` | enlarges a slot around a point | yes, by an older engine | `upload_rgba`, image layers | |
| `SetBmpRevParam` | mirrors a slot | yes, by an older engine | `upload_rgba`, image layers | |
| `SetBmpRoll` | turns a slot around a point | yes, by an older engine | `upload_rgba`, image layers | |
| `SetBmpAvi` | a movie in a slot | yes, by an older engine | `media_reader`, image layers | its arguments are read as those of `LoadBmp`: slot, name, order |
| `WaitBmpAvi` | waits for it to end | yes, by an older engine | `media_reader` | |
| `M` `M2` | plays music | yes | resident audio | |
| `MS` | stops music | yes | resident audio | |
| `MP` | holds music, or lets it go on | yes, by an older engine | resident audio | |
| `MV` | volume of music | yes | resident audio | |
| `MW` | waits for the volume of music | yes, by an older engine | host clock | |
| `MLW` | waits for music to end | yes, by an older engine | resident audio | |
| `SE` | plays a sound | yes | resident audio | |
| `SEP` | plays a sound on a channel | yes | resident audio | |
| `SES` | stops a channel | yes | resident audio | |
| `SEV` | volume of a channel | yes | resident audio | |
| `SEW` | waits for a channel to end | yes, by an older engine | resident audio | |
| `SEVW` | waits for a channel's volume | yes, by an older engine | resident audio | |
| `SetMovie` | plays a movie | yes | `media_reader` | an owned copy |
| `Wait` `Wait2` | waits for sixtieths of a second | yes | host clock and input | |
| `runEX` | waits for the next picture | yes | host clock and input | |
| `StartTimer` | sets the timer to zero | yes | host clock and input | |
| `WaitTimer` | waits until the timer has a value | yes | host clock and input | |
| `GetTimer` | milliseconds of the timer | yes | host clock and input | |
| `GetSkip` `GetSkip2` | whether the reader is skipping | yes | host clock and input | |
| `IfSkip` | stops skipping of unread text before a choice | yes | host clock and input | |
| `SkipOFF` `SkipOff` `StopSkip` | stops skipping | yes | host clock and input | |
| `GetClick` | whether the reader pressed | yes | host clock and input | |
| `GoTitle` | back to the title | yes | save mount, menus | |
| `GetGameFlag` | a flag that all playthroughs share | yes | save mount, menus | |
| `SetGameFlag` | sets such a flag | yes | save mount, menus | |
| `V_Flag` | marks an event picture as seen | yes | save mount, menus | |
| `H_Flag` | marks an event picture as seen | yes | save mount, menus | |
| `SetSelectMess` | adds a choice | yes | save mount, menus | |
| `SetSelect` | lets the reader choose | yes | save mount, menus | the original look |
| `EroMode` | a mark for some scenes, without effect here | yes | save mount, menus | |
| `GetReplayMode` | number of the replayed scene, or 0 | yes | save mount, menus | |
| `LogOut` | for the developers | left out | | |

## Functions of `LF` scripts

The numbers count from 64 on and are those of *ToHeart2*.

| Number | Function | Purpose | Connected | Through |
|---|---|---|---|---|
| 64 | `B` | shows a background: change, number, version, time, place, softness of the edge | yes | retained layers |
| 65 | `BT` | the same without a frame before it | yes | retained layers |
| 66 | `BC` | a background behind the characters that are there | yes | retained layers |
| 67 | `BCT` | the same without a frame before it | yes | retained layers |
| 68 | `BD` | takes the background away at once | yes | retained layers |
| 69 | `BR` | a background without characters, at the usual speed | yes | retained layers |
| 70 | `BF` | a background behind the characters, with a time | yes | retained layers |
| 71 | `V` | shows an event picture | yes | retained layers |
| 72 | `H` | shows a picture of the other set of event pictures | yes | retained layers |
| 73 | `S` | moves over the picture: place, time, ease | yes | retained layers |
| 74 | `Z` | moves and zooms to a part of the picture | yes | retained layers |
| 75 | `FI` | fades in from a colour | yes | retained layers |
| 76 | `FIF` | the same with a time | yes | retained layers |
| 77 | `FO` | fades out to black | yes | retained layers |
| 78 | `FOF` | the same with a time | yes | retained layers |
| 79 | `FB` | fades to a colour | yes | retained layers |
| 80 | `PFI` | opens from black by a pattern | yes | retained layers |
| 81 | `PFO` | closes to black by a pattern | yes | retained layers |
| 82 | `PWI` | opens from white by a pattern | yes | retained layers |
| 83 | `PWO` | closes to white by a pattern | yes | retained layers |
| 84 | `Q` | shakes the picture, the text or both | yes | retained layers |
| 85 | `F` | flashes in a colour | yes | retained layers |
| 86 | `C` | shows a character: who, pose, place, way in, layer, brightness, opacity, time | yes | retained layers |
| 87 | `CR` | takes a character away | yes | retained layers |
| 88 | `CP` | changes a character's pose | yes | retained layers |
| 89 | `CL` | moves a character to another place | yes | retained layers |
| 90 | `CY` | puts a character on another layer | yes | retained layers |
| 91 | `CB` | changes a character's brightness | yes | retained layers |
| 92 | `CA` | changes a character's opacity | yes | retained layers |
| 93 | `CW` | a character that comes with the next background | yes | retained layers |
| 94 | `CRW` | a character that leaves with the next background | yes | retained layers |
| 95 | `W` | nothing; an older window | yes |  |
| 96 | `WR` | nothing; an older window | yes |  |
| 97 | `KW` | how long a line stays when it goes on by itself | yes | retained layers |
| 98 | `K` | waits for the reader | yes | `glyph_run` layers, host input |
| 99 | `M` | plays music: piece, fade, whether it repeats, volume | yes | resident audio |
| 100 | `MS` | stops the music | yes | resident audio |
| 101 | `MP` | holds the music, or lets it go on | yes, not quite the same | resident audio |
| 102 | `MV` | changes the volume of the music | yes | resident audio |
| 103 | `MW` | waits until the volume of the music has changed | yes | resident audio |
| 104 | `SE` | plays a sound | yes | resident audio |
| 105 | `SEP` | plays a sound in a channel | yes | resident audio |
| 106 | `SES` | stops a channel | yes | resident audio |
| 107 | `SEW` | waits for a channel to end | yes | resident audio |
| 108 | `SEV` | changes the volume of a channel | yes | resident audio |
| 109 | `SEVW` | waits until the volume of a channel has changed | yes | resident audio |
| 110 | `SetVolumeVoiceChar` | the volume of a character's voice | yes | resident audio |
| 111 | `SetVolumeVoiceScript` | the volume of all voices | yes | resident audio |
| 112 | `SV` | a voice by the names of another game | yes | resident audio |
| 113 | `SVEX` | the same with all parts of the name | yes | resident audio |
| 114 | `VV` | a voice: who, volume, whether it repeats, line, channel | yes | resident audio |
| 115 | `VA` | the same | yes | resident audio |
| 116 | `VB` | the same | yes | resident audio |
| 117 | `VC` | the same, silent when the player has another name and no recording fits | yes | resident audio |
| 118 | `VX` | a voice of another scenario | yes | resident audio |
| 119 | `VW` | waits for a voice | yes | resident audio |
| 120 | `VS` | stops a voice | yes | resident audio |
| 121 | `VI` | the scenario that the next voices belong to | yes | script machine |
| 122 | `R` | rain, which this engine has never drawn | yes | `glyph_run` layers |
| 123 | `RC` | changes wind, speed and amount of what falls | yes | `glyph_run` layers |
| 124 | `RR` | ends what falls and waits for that | yes | `glyph_run` layers |
| 125 | `LF` | the sun in the lens: side, direction, time | yes | retained layers |
| 126 | `WE` | bends the background in waves: strength, time, 0 up and down or 1 like water | yes | `filter.program` on a layer |
| 127 | `WER` | ends the waves | yes | `filter.program` on a layer |
| 128 | `SetFlag` | sets a flag of the story; 50 to 99 are kept for all stories | yes | script machine, saves |
| 129 | `GetFlag` | reads one | yes | script machine, saves |
| 130 | `SetGameFlag` | sets a flag that all stories share | yes | script machine, saves |
| 131 | `GetGameFlag` | reads one | yes | script machine, saves |
| 132 | `LoadScript` | goes on in another script | yes | script machine, saves |
| 133 | `GameEnd` | ends the story and shows the title | yes | script machine, saves |
| 134 | `CallFunc` | calls into the program, which has nothing there | left out, logged |  |
| 135 | `ViewClock` | turns the clock to a time of the day | yes | retained layers |
| 136 | `SetWeatherMode` | rainy versions of the backgrounds | yes | `glyph_run` layers |
| 137 | `SetTimeMode` | time of day and an effect on all colours | yes | retained layers |
| 138 | `SetTimeBack` | the same for backgrounds alone | yes | retained layers |
| 139 | `SetTimeChar` | the same for characters alone | yes | retained layers |
| 140 | `SetMatrix` | a look for tests | left out, logged |  |
| 141 | `ShowChipBack` | shows a picture out of parts: change, time | yes | retained layers |
| 142 | `PoseChipBack` | holds it and hides it | yes | retained layers |
| 143 | `PlayChipBack` | lets it go on | yes | retained layers |
| 144 | `SetChipBack` | begins a picture out of parts: its number, and the place and size of the view | yes | retained layers |
| 145 | `SetChipParts` | puts a part there: number, place, size, distance and count of copies, depth, transparency, layer, blending | yes | retained layers |
| 146 | `SetChipScroll` | moves the view: place, time, ease | yes | retained layers |
| 147 | `SetChipScroll2` | moves it by a distance | yes | retained layers |
| 148 | `SetChipScrollSpeed` | keeps it moving: speed, time to get there | yes | retained layers |
| 149 | `WaitChipScroll` | waits until the view stands still | yes | host clock |
| 150 | `WaitChipScrollSpeed` | waits until it has its speed | yes | host clock |
| 151 | `SetChipCharCash` | reads a figure ahead; here files are read when they are needed | yes |  |
| 152 | `ResetChipCharCash` | forgets those | yes |  |
| 153 | `SetChipChar` | puts a figure there: who, pose, place, rounds of the animation, layer | yes | retained layers |
| 154 | `SetChipCharAni` | changes its pose | yes | retained layers |
| 155 | `ResetChipChar` | takes it away | yes | retained layers |
| 156 | `SetChipCharParam` | how it blends; what bends or cuts it up is drawn plain | yes, not quite the same | retained layers |
| 157 | `SetChipCharBright` | its brightness | yes | retained layers |
| 158 | `SetChipCharMove` | moves it: place, time | yes | retained layers |
| 159 | `SetChipCharMove2` | moves it by a distance | yes | retained layers |
| 160 | `SetChipCharMoveSpeed` | keeps it moving: speed, time to get there | yes | retained layers |
| 161 | `GetChipCharMove` | where it is | yes | host clock |
| 162 | `GetChipCharMoveSpeed` | how fast it is | yes | host clock |
| 163 | `CopyChipCharPos` | puts one figure where another is | yes | retained layers |
| 164 | `SetChipCharRev` | mirrors it | yes | retained layers |
| 165 | `ThroughChipCharAni` | leaves the stretch of the animation that repeats | yes | retained layers |
| 166 | `WaitChipCharRepeat` | waits for the end of such a stretch | yes | host clock |
| 167 | `WaitChipCharAni` | waits for the animation; the source never stops waiting | yes, not quite the same | host clock |
| 168 | `WaitChipCharAniLoop` | the same after one more round | yes, not quite the same | host clock |
| 169 | `WaitChipCharMove` | waits until it stands still | yes | host clock |
| 170 | `GetBack` | keeps the whole screen as the background; the parts stay parts here | yes, not quite the same | retained layers |
| 171 | `SetBack` | shows a background by its whole number | yes | retained layers |
| 172 | `SetBack2` | the same with a place and a time | yes | retained layers |
| 173 | `SetCg` | shows an event picture by its whole number | yes | retained layers |
| 174 | `SetCg2` | the same with a place | yes | retained layers |
| 175 | `SetBackPos` | the part of the picture that shows | yes | retained layers |
| 176 | `SetBackPosZ` | the same with a size | yes | retained layers |
| 177 | `SetBackScroll` | moves over the picture | yes | retained layers |
| 178 | `SetBackScrollZ` | moves and zooms | yes | retained layers |
| 179 | `SetBackCScope` | nothing; a wide frame that the source no longer has | yes |  |
| 180 | `WaitBackCScope` | nothing | yes |  |
| 181 | `LockBackCScope` | nothing | yes |  |
| 182 | `SetBackFadeIn` | fades in | yes | retained layers |
| 183 | `SetBackFadeOut` | fades out | yes | retained layers |
| 184 | `SetBackFadeRGB` | fades to a colour | yes | retained layers |
| 185 | `SetShake` | shakes, with a speed | yes | retained layers |
| 186 | `StopShake` | ends shaking | yes | retained layers |
| 187 | `SetFlash` | flashes | yes | retained layers |
| 188 | `SetChar` | shows a character without waiting | yes | retained layers |
| 189 | `ResetChar` | takes a character away without waiting | yes | retained layers |
| 190 | `SetCharPose` | changes a pose without waiting | yes | retained layers |
| 191 | `SetCharLocate` | moves a character without waiting | yes | retained layers |
| 192 | `SetCharLayer` | puts a character on another layer | yes | retained layers |
| 193 | `WaitChar` | waits for a character | yes | retained layers |
| 194 | `SetBlock` | marks a part of the script as read | yes | `glyph_run` layers, host input |
| 195 | `SetWindow` | nothing; an older window | yes |  |
| 196 | `ResetWindow` | nothing; an older window | yes |  |
| 197 | `SetMessage` | a line of text | yes | `glyph_run` layers, host input |
| 198 | `SetMessage2` | a page of text: text, how it ends, its number | yes | `glyph_run` layers, host input |
| 199 | `SetMessageEx` | a line of text at a place | yes | `glyph_run` layers, host input |
| 200 | `SetChipMessage` | a line of text without waiting | yes | `glyph_run` layers, host input |
| 201 | `AddMessage` | goes on with the text | yes | `glyph_run` layers, host input |
| 202 | `AddMessage2` | goes on with the page of text | yes | `glyph_run` layers, host input |
| 203 | `SetMessageWait` | how long a line stays when it goes on by itself | yes | `glyph_run` layers, host input |
| 204 | `ResetMessage` | takes the text away | yes | `glyph_run` layers, host input |
| 205 | `WaitKey` | waits for the reader | yes | `glyph_run` layers, host input |
| 206 | `SetSelectMes` | a choice: text, two numbers that nothing uses, delay | yes | `glyph_run` layers, host input |
| 207 | `SetSelectMesEx` | a choice that goes on in another script | yes | `glyph_run` layers, host input |
| 208 | `SetSelect` | lets the reader choose | yes | `glyph_run` layers, host input |
| 209 | `SetSelectEx` | lets the reader choose the next script | yes | `glyph_run` layers, host input |
| 210 | `PlayBgm` | plays music | yes | resident audio |
| 211 | `PlayBgmEx` | plays music in one of three streams | yes | resident audio |
| 212 | `StopBgm` | stops the music | yes | resident audio |
| 213 | `StopBgmEx` | stops a stream | yes | resident audio |
| 214 | `SetVolumeBgm` | changes the volume of the music | yes | resident audio |
| 215 | `SetVolumeBgmEx` | changes the volume of a stream | yes | resident audio |
| 216 | `PlaySe` | plays a sound | yes | resident audio |
| 217 | `PlaySeEx` | plays a sound in a channel | yes | resident audio |
| 218 | `StopSeEx` | stops a channel | yes | resident audio |
| 219 | `SetVolumeSe` | changes the volume of a channel | yes | resident audio |
| 220 | `SetWeather` | 0 rain, 1 petals: kind, wind, speed, amount | yes | `glyph_run` layers |
| 221 | `ChangeWeather` | changes wind, speed and amount | yes | `glyph_run` layers |
| 222 | `ResetWeather` | ends what falls and waits for that | yes | `glyph_run` layers |
| 223 | `SetLensFrea` | the sun in the lens | yes | retained layers |
| 224 | `SetWavEffect` | bends the background in waves, with numbers of the engine's own | yes | `filter.program` on a layer |
| 225 | `ResetWavEffect` | ends the waves | yes | `filter.program` on a layer |
| 226 | `SetWarp` | a lens on the background: kind, level, time, times, direction, place, traces, which are not drawn | yes, not quite the same | `filter.program` on a layer |
| 227 | `ResetWarp` | ends the lens after so many times | yes | `filter.program` on a layer |
| 228 | `WaitFrame` | waits so many frames | yes | host clock |
| 229 | `SetBmp` | an image in a slot: slot, depth, name, layer, transparency, curves, colour, brightness, archive | yes | retained layers |
| 230 | `SetBmpEx` | the same in the colours of the background or of characters | yes | retained layers |
| 231 | `SetBmp4Bmp` | nothing; the source leaves it empty | yes |  |
| 232 | `SetBmpPrim` | a plain area in a slot, which the source sets up wrongly | left out, logged |  |
| 233 | `ResetBmp` | empties a slot | yes | retained layers |
| 234 | `ResetBmpAll` | empties all slots | yes | retained layers |
| 235 | `SetBmpAnime` | a film of the engine's own format in a slot: slot, name, layer, transparency, rounds | yes | `upload_rgba`, image layers |
| 236 | `ResetBmpAnime` | empties a slot | yes | retained layers |
| 237 | `WaitBmpAnime` | waits for that film | yes | host clock |
| 238 | `SetTitle` | shows the title | yes | script machine, saves |
| 239 | `SetEnding` | plays the movie of an ending | yes | `media_reader` |
| 240 | `SetOpening` | plays the opening movie | yes | `media_reader` |
| 241 | `SetAvi` | a movie in a slot: movie, slot, size, name | yes | `media_reader` |
| 242 | `ResetAvi` | ends the movie in a slot | yes | `media_reader` |
| 243 | `WaitAvi` | waits for the movie in a slot | yes | `media_reader` |
| 244 | `SetAviFull` | nothing; the source leaves it empty | yes |  |
| 245 | `WaitAviFull` | nothing | yes |  |
| 246 | `SetBmpDisp` | shows or hides a slot | yes | retained layers |
| 247 | `SetBmpLayer` | the layer of a slot | yes | retained layers |
| 248 | `SetBmpParam` | how a slot blends; what bends or cuts it up is drawn plain | yes, not quite the same | retained layers |
| 249 | `SetBmpRevParam` | mirrors a slot | yes | retained layers |
| 250 | `SetBmpBright` | brightness of a slot | yes | retained layers |
| 251 | `SetBmpMove` | moves a slot | yes | retained layers |
| 252 | `SetBmpPos` | part and place of a slot | yes | retained layers |
| 253 | `SetBmpZoom` | place and size of a slot | yes | retained layers |
| 254 | `SetBmpZoom2` | zooms a slot around a point | yes | retained layers |
| 255 | `SetDemoFlag` | goes on by itself | yes | `glyph_run` layers, host input |
| 256 | `SetSceneNo` | nothing; the source leaves it empty | yes |  |
| 257 | `SetEndingNo` | nothing; the source leaves it empty | yes |  |
| 258 | `SetReplayNo` | a scene can be seen again from the title | yes | script machine, saves |
| 259 | `SetSoundEvent` | sounds for an event in the animation of a figure: who, event, up to four sounds, by chance | yes | resident audio |
| 260 | `SetSoundEventVolume` | how loud they are | yes | resident audio |
| 261 | `SetPotaPota` | red drops on the picture, of an older game: size, amount, time | yes, not quite the same | retained layers |
| 262 | `GetTime` | milliseconds | yes | host clock |
| 263 | `WaitTime` | waits until such a time | yes | host clock |
| 264 | `SetTextFormat` | size, place, spacing and pace of free text | yes | `glyph_run` layers, host input |
| 265 | `SetTextSync` | puts free text below another | yes | `glyph_run` layers, host input |
| 266 | `SetText` | free text | yes | `glyph_run` layers, host input |
| 267 | `SetTextEx` | free text below the last | yes | `glyph_run` layers, host input |
| 268 | `ResetText` | takes free text away | yes | `glyph_run` layers, host input |
| 269 | `WaitText` | waits for free text | yes | `glyph_run` layers, host input |
| 270 | `ResetTextAll` | takes all free text away | yes | `glyph_run` layers, host input |
| 271 | `SetDemoFadeFlag` | nothing; the source leaves it empty | yes |  |
| 272 | `Mov2` | a register gets a number | yes | script machine, saves |
| 273 | `Sin` | sine of tenths of a degree, times 4096 | yes | script machine, saves |
| 274 | `Cos` | cosine of that | yes | script machine, saves |
| 275 | `Abs` | a number without its sign | yes | script machine, saves |
| 276 | `SetCutCut` | a look for tests | left out, logged |  |
| 277 | `SetNoise` | noise over the picture: on, strength, time | yes | retained layers |
| 278 | `T` | time of day and an effect on all colours | yes | retained layers |
| 279 | `SetUsoErr` | a false message of Windows, as a joke | left out, logged |  |
| 280 | `LoadScriptNum` | goes on in a script by its number | yes | script machine, saves |
| 281 | `SetRipple` | a ring on water, which the source counts but never draws | yes | host clock |
| 282 | `SetRippleSet` | many of them | yes | host clock |
| 283 | `WaitRipple` | waits until they are gone | yes | host clock |
| 284 | `SetRippleLost` | the background sinks under falling drops; where they fall is chance | yes, not quite the same | `filter.program` on a layer |
| 285 | `MLW` | waits for the music to end | yes | resident audio |
| 286 | `VT` | an event picture without a frame before it | yes | retained layers |
| 287 | `HT` | a picture of the other set without a frame before it | yes | retained layers |
| 288 | `SetMapEvent` | someone to meet on the map: who, where, clothes, script | yes | retained layers |
| 289 | `VIB` | nothing; a game pad | yes |  |
| 290 | `ViewCalender` | shows the calendar page of a day | yes | retained layers |
| 291 | `SetSakura` | petals: amount, whether to begin at once, whether to go on | yes | `glyph_run` layers |
| 292 | `StopSakura` | ends the petals | yes | `glyph_run` layers |
| 293 | `SkipDate` | the day that comes after this one | yes | script machine, saves |
| 294 | `SetMovie` | plays a movie: 0 opening, 1 ending, 2 trailer, 3 the maker's | yes | `media_reader` |
| 295 | `DebugBox` | nothing; a message for the makers | yes |  |
| 296 | `VHFlag` | marks an event picture as seen | yes | script machine, saves |
| 297 | `GetSystemTime` | hour, day, month and year, without the time zone | yes, not quite the same | host clock |

## Unconfirmed

Nothing here was compared with an original program. For *White Album 2*, besides the
functions marked above:

- the kinds, curves and directions of shaking, zooming and sliding, and how weather
  moves, are those of older engines; where two of them differ, the one of *Tears to Tiara*
  counts, which has more in common with the function tables of this game
- patterns start with their dark parts, as wa2port has it; the engine of *Tears to Tiara*
  and the text of the game's own shader speak for the bright ones. If transitions run the
  wrong way round, `bright_first` in `Engine::way` is the place
- lengths of -1 and -2 ticks stand for 15 and 30, so `FB` without a length is not at once
- images of scripts on layers below 5 lie behind the characters, the others in front of
  them, and all stay when the picture changes
- a background number of -1 takes the background away; other negative ones keep it, and
  the characters
- shaking moves all of the picture alike; an older engine moves characters half as far
- the message window stays during changes of the picture until `WR` closes it
- defaults in the function tables are read wherever there is room for them, whatever the
  record's flag says, since the two descriptions of it disagree
- a voice goes on over the next line until another voice or `VS`
- music that starts unlocks flag 100 plus its number
- sounds, voices and animations that a script waits for are not waited for when they repeat

For `LF` scripts the behaviour is that of the published source, which may differ from the
version on a disc. These are choices of this crate:

- a script that does not say that its part of the day is over ends it all the same; the
  original would run it again without end
- after the last day that has a script the story is over
- `GetBack` changes nothing, since the picture is drawn from its parts anyway
- a click in the menus never writes over a slot or loads one without a question
- `WaitChipCharAni` waits for the end of the animation; in the source its condition is
  turned round, so that it would wait for ever
- the volumes of single characters' voices are those of the scripts; the original's
  settings for them are not there

## Checking an owned copy

```
CRYSIRROR_LEAF_GAME=path/to/game cargo test --release -p crysirror-leaf --test scenario -- --ignored --nocapture
CRYSIRROR_LEAF_OLDER_GAME=path/to/toheart2 cargo test --release -p crysirror-leaf --test older -- --ignored --nocapture
cargo run --release -p crysirror-leaf --example leaf_inspect -- report path/to/game > leaf-report.txt
cargo run --release -p crysirror-leaf --example leaf_inspect -- list path/to/game out
```

The first two decode every script, image and animation, and play the story four times with
changing choices: *White Album 2* in both parts, and *ToHeart2*. `report` does the same and prints the function tables with their
arguments, which values scripts pass, and all that is guessed, left out or missing, but
none of the game's text. `list` lists all archives and, with an output folder, unpacks
them. Saves of the original can be tried by loading them.

## Sources

Facts only; no code was copied from any of them.

- [wa2port](https://github.com/codescv/wa2port), commit
  85f8402eb5a2c4a800e9d6c2d3ff98feb2c14afd, MIT, copyright (c) 2026 wa2port contributors:
  the formats, the bytecode, the functions and the tables of *White Album 2*, from its two
  documents and its player. The tables in `src/profile.rs` come from there; their licence
  is `src/profile.LICENSE`. The libraries that it comes with were not used.
- [Aquaplus's published sources](https://github.com/jeeb/aquaplus-sources), a mirror kept by
  jeeb, commit a791523b087ae5388bba029509df69ed528bbb51, GPL-2.0-or-later, copyright (C)
  2005 AQUAPLUS. For `src/lf`, the engine of *ToHeart2*: the script format, the numbers,
  arguments and effects of its functions, how days follow each other, the names of files
  and flags, and where things are on the screen. For *White Album 2*, which is not among
  them: how the older engines of *ToHeart2* and *Tears to Tiara* do what functions of the
  same name ask for, and the layout of `.ani` files; every such use is marked "by an older
  engine" or listed as unconfirmed. This crate was designed and written anew. Lists that
  the source has as tables without need for the format were not taken: the order of the
  album and of the music, the places on the map, the numbers of scripts, and the stops of
  the clock. `src/lf/tables.rs` knows only their shape.
