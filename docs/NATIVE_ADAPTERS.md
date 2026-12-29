# Installed games and adapter notes

CrySirror opens original game directories and reads their scripts and resources
in place. Game detection, archive mounting and startup are automatic.

A missing or undecodable asset (image, animation, voice, music, sound effect,
movie or data file) degrades only the native object that requested it: the
object stays empty, the sound is skipped, the movie ends, and the adapter logs
one diagnostic while the script keeps running. This policy is shared with the
engine services: a failed media decoder fails only its own resource slot, and a
font without a glyph draws its missing-glyph box. Script-semantic failures,
unsupported formats/opcodes and save writes still fail visibly.

Implementation details: [opcode and syscall lists](native-api/README.md).
For Siglus, BGI, SoftPAL, RFVP and CMVS, use the
[upstream versions and integration changes](INTEGRATED_ENGINES.md).

## Installed-game launch

```sh
./target/release/crysirror play "/path/to/game"
```

You can also select a file inside the game directory. Keep the original directory
layout, patch archives, executable and companion files together: some games use
them to identify or decode their resources.

Use `--font /path/to/font.ttc` to choose a font, `--no-audio` to mute playback,
and `--data-dir /path/to/user-data` to choose where saves and settings are stored.
The [desktop guide](DESKTOP_API.md) lists the available launch options.

## Find an engine

Use the [Engine Wiki](wiki/README.md) for individual adapter pages. The notes
below are technical background, not a current game-coverage matrix.

[Silky](../crates/crysirror-silky/README.md) supports the reviewed
Kimagure Temptation patch (`kimaten_patch.exe`). The profile includes
the opening, settings, slots, portrait viewer, investigations, notebook,
nested scenarios, dynamic CG, staff playback and six ending routes.
CrySirror checkpoints restore pending input. Permanent unlocks survive
slot loads and restarts. CG, Scene and Music link to one another.
Movie playback requires the corresponding assets.

The [Fuyukuru 1.01 profile](../crates/crysirror-silky/FUYUKURU.md) uses the same
MES interpreter for the opening and first choice. Its checkpoints replay
validated movie and selection inputs in a separate store. They cannot import
the original game's saves.

## KiriKiri

KiriKiri 2, KiriKiri Z and KAG3 games use their original TJS scripts and XP3
resources. Support includes custom cursors, layer effects, menus, video and
several extended KAG parsers.

Plug-ins differ between games. See the [KiriKiri compatibility guide](KIRIKIRI.md)
for supported DLL interfaces, image effects, transitions and plug-in restrictions.

## Siglus

Reads the original Gameexe and Scene files, graphics, voice banks, music and
movies. Character composition, message windows, effects, animation and native
save files use the game's original runtime behaviour.

Decoding material is resolved from the installed Gameexe/Scene pair where
available. An explicit `key.toml` can supply game-specific material. Keep patch
files and any existing key file with the installation.

## RealLive

Reads Gameexe.ini, Seen scenarios and the original resource directories. Text
windows, names, choices, save/load menus, backlog, music, sound and voice use
the game's own scenario and configuration data. Native cursors and window
settings are supported.

Resource naming and text encoding follow the selected game. Use the launch
options in the [desktop guide](DESKTOP_API.md) for a font or encoding override.

## AVG32

Supports PDT10/11 images, message windows, choices, menus, backlog, name entry,
music, sound and voice. Original `SAVE.INI` save slots are supported.

AVI playback supports Cinepak video. AVI files using other video codecs or
compressed audio are outside this playback format.

## BGI and SoftPAL

Both engines open their original resources directly and keep their native text,
graphics, audio and save behaviour.

BGI also recognizes game data under `Install/`. Installed-game configuration and
save writes go to a writable user directory, with later reads seeing those files
first. See [BGI / Ethornell](BGI.md) for directory and launch details.

SoftPAL preserves the game's sprite positioning, aspect-mode choices and native
save layout. Window resizing changes presentation without changing game
coordinates.

## RFVP

Runs original FAVORITE View Point HCB scenarios with BIN archives and loose
resources. Features include native graphics and text composition, transitions,
streaming audio, custom cursors and original game saves. Movies can be read from
native archives as well as loose files.

## CMVS / CVNS

Runs Purple Software CMVS (`cmvs.cfg`, PS2/PS3, CPZ1–CPZ7) and CVNS (`cvns.cfg`,
PSS) installations through the integrated `crysirror-cmvs-native` runtime.
Profile detection selects the matching build automatically; features include
offscreen GPU scene composition, OpenType text layout, transitions, pull-mode
streaming audio, pure-Rust MGV1/Theora and CMV video playback, custom cursors,
and native save slots (`system.dat`, `saveNNN.dat`, `cmvs.cfg` overlay). Use
`--nls sjis|gbk|utf8` to override script text encoding when needed.

## NScripter

Supports SAR/NSA archives and original text scenarios, numeric/string/array
variables, calls and loops, sprites and sprite animation, ruby, selections,
buttons, menus, backlog, skip/auto, audio and movies. Loose files take precedence
over archives; numbered NSA patches take precedence over the base archive.

Saves created by CrySirror are not interchangeable with original NScripter
`.dat` save files. Native DLL calls, Lua execution and `drawsp3` are unavailable.

## Circus

DC1 ADV_TXT, DC2PC, DC3, DC3 With You and DC4 Plus Harmony use separate native
execution paths. See the [profile and opcode tables](native-api/circus.md) for
their command mappings. Features include dialogue, menus, CRXG images, XPCM
PCM/Ogg audio, transitions, falling sprite effects, native save slots and thumbnails.

The older DC4 MES format can be recognized but cannot be played. XPCM spectral
audio formats are unavailable.

ADV32 MES `0xA6B9` is recognized and runs through the DC4 Plus Harmony executor
after its native +3 opcode and operand shift is normalized. Save and full-game
acceptance for that profile are separate and not claimed here.

DC4 MES `0xAAB6` uses the shared native dispatcher with its own operand
boundaries. ADV32 MES `0x9E97` uses the earlier classic opcode remap without
the `0x9F9A` retiming. Neither profile has a commercial-title acceptance claim
here.

ADV32 MES `0x9F9A` (Dal Segno) maps the classic opcode set onto the same
executor at parse time, including the `0x6a` continuation and the dialogue-only
`+0x20` byte shift. Dal Segno boots to the title screen and plays the opening
movie with subtitles. The installation-key dialog is native DRM, not an MES
compatibility path; local engine validation can build with the off-by-default
`validation-bypass-license` feature. Save and full-game acceptance are separate.

## CatSystem2

Reads INT archives, automatically decodes supported FWP-wrapped resources, and
loads HG3 images. KCS/FES/CST scenarios use the game's text, image, animation,
input and menu definitions. E-mote character animation and image filters are
included.

Game-specific classes and script extensions affect compatibility. An unsupported
class or command is reported by name rather than skipped.

## QLIE

Reads original FilePack resources in game/patch order, including supported
embedded keys and encrypted resources. Features include ABMP animation, DPNG
images, formatted text and ruby, collision buttons, image filters, transitions,
audio, movies and save thumbnails.

CrySirror save files retain a separate state body. Saves and SystemData files
created by the original player are not imported. The retired Twitter posting
service is unavailable.

## Majiro

Supports MJO scripts and ARC resources, RCT/RC8 images, picture blending and
masks, sprite animation, text and choices, music/sound/voice, message history and
save/load menus.

Saves use CrySirror's own format. Original Majiro save files cannot be loaded.
Movie playback, save thumbnails and backlog voice replay are unavailable.

## AliceSoft System 4

Recognizes System40.ini installations and reads AIN v5 scenarios, ALD/ALK
resources and QNT images. SACT2 and other game libraries have game-specific
interfaces; unsupported library functions are reported when used.

Original game-save import and export are unavailable.

## System-NNN

Supports the Legacy1000 resource and script family, including SPT scenarios,
Black Cyc archives, DWQ images, VAW audio, text, selection regions, music, sound,
voice and picture effects.

Music supports MML segment playlists and nested loops. Text includes inline
colours, player-name substitutions, ruby and image glyphs from the game's own
font sheet. Native `dataN.sav` quick-save/load supports notifications, thumbnails
and pre-load screen capture.

Original saves restore message and ordinary/timed selection states, including
Cutin row records and configured ChartMenu selection/road extensions. Omake
includes CG catalogues, differences, frame animations, scrolling and tiled
pictures, delayed replay voices, scene-film replay, music and movies. Some
gallery transitions, ChartMenu's map interface, game-specific save extensions
and other native mode variants remain unavailable.

## SugarPot

Supports the 2012 Tsukumo no Tsuki script and resource format. Features include
AOS2/SCR loading, ABM frame animation, sprites, text pagination, choices,
background music, sound, voice, movies, screen fades and the H-scene gallery.

Settings, global flags and read-history files use their original formats.
Save-slot restoration is unavailable. Other games using similar LiLiM/AOS2
containers may use a different scenario language.

## N-System

Supports the 2015 *A Kiss For The Petals - The New Generation!* build (HANANYU.EXE).
Features include MSD decryption with the build's title key, layers, the
original transitions (fade, rule wipe, rotate, bound, door flip), message
window with name plates and glyph images, choices, scroll actions, BGM, voice,
sound effects, the logo/opening-movie/title sequence and route endings.

Save/load (including quick save), options, the extras screen (CG viewer,
scene replay, music), backlog, skip and auto use the original screens.
GAMEnn.SAV, CONFIG.SAV and Novel.ini keep their original formats in
CrySirror's save directory; copy existing files there to use them. Other
N-System builds need their own profile. See [native-api/nsystem.md](native-api/nsystem.md).

## Aoi / AGS

Aoi (the AGS engine family) is an `adopt` integration under ABI profile
`aoi-win32-x86-box8`: VFS version `0x0101`, BOX8 bodies as XOR-`0x5F`
ciphertext, `AOIEV8` event scripts. The crate is
[`crysirror-aoi`](../crates/crysirror-aoi/README.md).

* Archives mount through the shared `aoi/vfs` reader; BOX8 containers are parsed
  in the adapter because they are engine-specific.
* Images go to the shared `aoi/iph`/`aoi/agf` decoders, audio to the shared
  `aoi/aog` transform. The adapter owns no decoder, renderer or mixer.
* The title frame is a native task (`0x409d51`), not a script draw; scripts
  never reference a `tit_*` entry. `native::boot_title` reproduces that task over
  the shared decoder, and the adapter runs it once when `GameStart` ends and then
  waits for input instead of ending the session.
* The syscall surface is the 63 `AGS.dll` exports the instruction handlers
  reach, each with one status: 9 handled, 48 recorded, 1 open (Indeo 5 movies), 5 original no-ops.
* Native saves (`dragon.sav/dragon.dat` + `dragon.red`) are read-only in this
  state: the field layout is not established, so no save is written.

## SRPG Studio

Onboarding only, not a playable port yet. `data.dts` (`SDTS`, version 1) and
`runtime.rts` (`SRTS`, version 10) are read in place: the record stores
(255 UTF-16LE JavaScript units plus the image store), the per-record transform
(RC4 under the `system.dat` key) and the unnamed media pool (1,308 PNG, 79 JPEG
and 157 Ogg divisions in the tested copy). The game's own scripts run on the
workspace's pinned Boa context with the `sys_*` prelude and the declared `root.*`
surface.

Engine id `srpgstudio` registers with the player, and the folder is recognised
from the two container headers. The data section after the store run decrypts
under its `_dynamic` key, its key copy is checked against `system.dat`, and the
command-record grammar and five command classes are decoded; the frame machine
runs the enter/move cycle over a decoded list. The event driver locates the retail record list, and
`root.getEventCommandObject()` exposes the running command's decoded fields.
Of the 98 exercised `root.*` members, 59 are still open and fail by name.
Saves are refused in both directions. See
[native-api/srpgstudio.md](native-api/srpgstudio.md) for the contract.

## Artemis

Artemis Engine titles keep everything in `root.pfs` and its `root.pfs.NNN`
patch volumes: `pf8` archives whose 20-byte payload pad is `SHA-1` of the
volume's own index, so nothing is hard-coded and a later volume overrides an
earlier name. The adapter mounts the volumes through the client's asset
capability (network directories work the same as local ones), reads the pack's
`system.ini` for the stage and boot script, and executes the original tag
streams. `CLua` and `tags.*` run on the shared Lua 5.1 engine; the game's own
Lua framework is data and is never rewritten.

Native saves (`BOWG`/`BOWX`), video frames, custom shaders, network and
platform calls are explicit refusals rather than silent fallbacks, and the
static native surface has an unknown denominator. Profile, mounts, gaps and the
platform matrix are in the
[adapter README](../crates/crysirror-artemis/README.md); the per-name contract
is [native-api/artemis.md](native-api/artemis.md).

## Bishop

An adoption of the `BSXX` engine's own formats and Lua start-up. Detection reads
the folder only: `bsxx.ini`, the `data/*.bsa` volumes, a `data/embed.bsa` that
opens as `bishop/bsa` and carries its `boot.lua`, and a `data/bsxx.dat` that
begins with `BSXScript 3.3`. The packed engine image is never named and never
executed.

Supported: BSA index reads (versions 1–3, index at the tail, three bounded
reads), BSG and GSA pixel decoding with `BSS-Composition` layer spans, the
`BSXScript 3.3` container, `boot.lua` on the shared Lua 5.1 VM, `.layout` panels
and `*_anim_sc.txt` playlists over the shared frame clock, and the native save
envelope.

Not yet: the retail boot stops at `LoadExScript`, because the six unit bodies it
requests are in no shipped `data/` file, and every BSXScript record fails by name
with its program counter because the instruction effects are not recovered. 3 of
the 638 native targets are `Handled` and 635 are `Open` under ten registered
keys. The engine image is stored and read for analysis only, never run: the
copy carries no licence file, so the packer's self-check blocks even the
emulated runtime. See [native-api/bishop.md](native-api/bishop.md), the
[adapter README](../crates/crysirror-bishop/README.md).

## Pasture
`Pasture` is the private engine; `Prison` / `cabi` is its first implemented
title archive. A native-logic port rather than a VM adoption: the archive carries
no script carrier, so its behaviour is reimplemented against the shared services
from static analysis of `game.exe`. Detection is two-layered. The engine is
recognised from the folder structure (`system/system.dat` plus `pic/**/*.tad`
plus `Shaders/*.hlsl` plus `game.exe`, no archive container), and the
executable's SHA-256 then selects the title archive whose RVA tables the port
implements. A structurally matching folder with an unknown digest fails as
`unsupported Pasture title archive <digest>` with the implemented archives
listed, instead of running under foreign offsets. Second-hand evidence (⚠️
forum posts, not re-measured) reports other パスチャーソフト titles sharing the
`system.dat`/`.tad` format layer; no second archive is implemented.

Supported: `.tad` containers decoded through the shared PNG decoder, the
UTF-16LE text pool rebuilt from the user's own executable at boot, `system.dat`
read and written byte-for-byte, the original `system.dat` as an importable and
exportable save, the day counter with its capped autosave, the record block, the
shop/economy, trust, dark-web, outbreak, roll, action and gallery rules, the
`DAY   %d` HUD through the shared text layout, and the three `sound\{bgm,se,voice}`
channel groups.

Not yet: the per-scene dialogue flow that supplies pool segment ids, the
examination flow, and the per-record update at `0x29480`. The original
`save.dat` is imported byte-for-byte as 21 × `0xC18` records through
`save::import_original`; mapping those records into the port state remains
`save import`. The original program is never executed; see
[native-api/pasture.md](native-api/pasture.md).

## LiveMaker

LiveMaker 2 and 3 games (RuneWorks LiveMaker / LiveNovel) are detected from
the archive appended to the game executable, or from `*.dat`/`*.ext` files.
The archive is read in place. `live.lpb` names the first chart.

Charts run with their variables, branches, loops, calls, image, box and
message objects, typed text with page breaks and sounds. Transitions (`Flip`),
movies, menus, saves, LiveNovel text events and many functions are not
available yet; the game stops with the command name when it reaches one. No
LiveMaker title has been tested, so support is incomplete. See the
[command list](native-api/livemaker.md).

## Network storage

Game paths can use SMB or NFS:

```sh
./target/release/crysirror play 'smb://server/share/game'
./target/release/crysirror play 'nfs://server/export/game'
```

Resources are read on demand; saves remain local. Siglus, BGI, SoftPAL and RFVP
network access requires the matching optional `smb` or `nfs` build feature.
See [SMB](DESKTOP_API.md#games-on-an-smb-share) and
[NFS](DESKTOP_API.md#games-on-an-nfs-export) for credentials and server options.

## Fonts, windows and menus

`--font` selects the player-provided font. Games can also select fonts from
their own resources. Fonts are not bundled with CrySirror.

The game canvas keeps its original coordinates when the window is resized.
On macOS the application menu is at the top of the screen; Windows uses the
window menu bar. Linux uses the engine menu interface. Windowed games retain
their title bar unless borderless mode is explicitly enabled.
