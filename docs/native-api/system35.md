# AliceSoft System 3.5 to 3.9 developer reference

[All engines](README.md)

Mode: `adopt`.

## ABI and host contract

A game is a set of ALD archives. Each entry of `*SA.ALD` is one scenario page: a four-byte
tag (`S350`, `S351`, `153S`, `S360`, `S380`), the offset of its first command, its size and
number, its source name, then commands. A command is one or two letters, some with a
selector byte after them, or `2F` and a number. Operands follow in place:

| Operand | Form |
| --- | --- |
| value | an expression in reverse Polish order that ends with `7F`; 16-bit unsigned variables, results that do not fit are clamped or wrapped as the operator demands |
| variable | the same encoding with one variable or array element, given to the command to write or to begin a range |
| address | 32-bit little-endian offset in the page; a page number before it is 16-bit and one-based |
| string | bytes up to `:`, or up to `00` in the `2F` forms; some constant strings are stored with the halves of each byte swapped |
| message | text bytes between the commands, in the game's own encoding |

System 3.9 adds `System39.ain`: messages by number (`2F7C`), names of functions
(`2F66` to `2F69`) and the extension modules of `2F60`, with the module's number, the
function's number and the operands that the function's declaration lists.

| Native area | CrySirror service / implementation | Return / completion |
| --- | --- | --- |
| Jumps, calls, stacks, loops, tables | `script.rs`, `commands.rs` | The next page and offset. |
| Commands that wait | futures in `engine.rs`, polled once for each host step | The step ends; the command goes on in the next one. |
| Busy loops that poll keys or a clock | `Pace` in `engine.rs` | The step ends after a repeated poll without a change. |
| Pictures | `images_a::alice_planes` over `ald_catalog` | The surface at once, shown by `present_surface`. |
| Pixel and shadow copies | The VM clips each origin using the command rules. `crysirror_indexed::raster::copy_plane_within` preserves raw words or bytes during overlap. | The destination is readable by the next instruction. |
| Letters | `FontLibrary` cells through `Io::glyph_wants` | The message goes on when the cells are there. |
| Sound | `AudioRequest` on one channel for each slot | Position and end from `audio_info`. |
| Saves | `SaveStore` over the save mount | `RND` holds the original's result code. |

`RND`, the first variable, holds the results of commands that have no operand for them.

With a parsed `System39.ain`, numeric `QE` and `2F2A` overwrite the first
N little-endian words of the current data file. They grow a short file
and preserve any bytes past the last word, including an odd trailing byte.
This follows the System39.exe behavior documented in xsystem35
`src/savedata.c` at `save_vars_to_file`. A bare `S380` page retains the
earlier replacement behavior. Text writes also replace the file.
`RND` receives 0 on success and 255 if the update fails. A short numeric
`LE` or `2F24` copies only complete words and returns success.

The CD device remembers the number selected by `SS`. Archive playback
uses the numbered BGM voice. As in `music_cdrom.c` and `cdrom.bgm.c`,
`SC` and `SR` have no position until the matching voice completes a
10 ms tick. `SC` reports four 999s in that case. Playlist playback
uses millisecond precision. Both paths report the frame within a second
at 75 frames per second.

SACT and channel zero of S3xMusic use the number passed to the command
or chosen by `Prepare`, respectively. Preparing another number leaves
the previous track playing. Position, gain changes and stops apply only
to the matching voice. `MusicGetPos` counts elapsed mixer transport in
10 ms ticks. `MusicGetLength` divides the requested BGI length by 441
and returns zero for an absent record, following `bgm.sdlmixer.c`.
`MusicWait` takes a timeout in ticks from SACT 1.1 onwards. The 1.0
form takes just the number. Zero returns immediately. A fade-out
leaves the number observable until the mixer finishes or another track
takes the voice. S3xMusic `FadeVolume` rounds down to 10 ms on channel
zero and keeps full milliseconds on the second PCM channel.

As in `modules/S3xMusic/S3xMusic.c`, the second channel loads music
archive entry `no - 1` in native PCM slot 128 (adapter slot 129).
The slot retains its source until replacement or `Unprepare`. Ordinary
effects that reuse it still use the effects bus. Both music tracks
stream on separate mixer channels. The shared `PreparedAudioChannels` tracker
keeps each preparation’s latest
requested gain ramp and pause state until its ticket is ready. Failure,
replacement or stop discards those controls.

`S3xMusic.WaitEnd(channel, IWinMsg)` is a stub in the reference.
CrySirror uses the same track selection as `IsPlay` and yields to the
host for events and background updates. It consumes the second argument
without invoking a Windows callback. A pending decoder keeps the script
waiting. Failure or silence releases it. Finite playback waits for the
last pass, including any stop fade. For endless playback CrySirror uses
the PCM wait rule and resumes after the first pass without stopping the
loop. Once a stop fade is requested, even an endless track waits for
the mixer to retire the voice.

The reference leaves the second `GetPlayPos` and both `IsFade` results
at zero and omits the second fade-in. CrySirror extends these paths.
`GetPlayPos` writes hours, minutes, seconds and milliseconds. Channel
zero has 10 ms resolution. Channel one uses the full elapsed PCM clock
without the 65535 ms limit of the ordinary wave command. A pending or
stopped track reports zero. Both channels use the `FadePlay` volume and
10 ms fade-in units. `IsFade` observes queued fades, remaining incoming
envelope frames, gain ramps and stop fades. Hosts without incoming
envelope inspection fall back to duration against mixer transport. A newly selected number on channel zero cannot see the old track's
fade.

For looping music the runtime consults `crysirror_resource::wave_forward_loop`
on the encoded track. It converts the inclusive WAVE `smpl` end to the
exclusive mixer boundary and preserves the script or BGI pass count.
Using the BGI range when no usable sampler loop is present is a CrySirror
extension. Single-pass requests ignore loop markers.

Wave positions count mixer transport time across passes. A pending voice reports
1 ms. A stopped voice reports zero. `2F0E` treats both zero and the saturated
position 65535 as false. `2F2F` and SACT sound waits follow the mixer through
preparation and all finite passes. An endless loop releases the wait at the
first rendered endpoint and keeps playing. `2F2D` samples the playing flag
once and then waits for the requested interval. The length query `2F30` is
independent of playback.

An unknown number stops with page and place. A command in the lists below as a gap
reads its operands, is logged once and changes nothing.

Source: [SOURCE.json](../../crates/crysirror-system35/SOURCE.json). Behavior: constructed files.

## Commands

| Command | Purpose | Source implementation | Gap |
| --- | --- | --- | --- |
| `!`, `10` to `17` | assignment and its arithmetic forms | `commands.rs` | |
| `{`, `<`, `>`, `@`, `\`, `%`, `&`, `~` | condition, loop, jump, call, return, page jump and page call, far call with result | `commands.rs` | |
| `#`, `F`, `2F2C`, `2F80` to `2F84` | data tables in a page | `commands.rs` | other `F` selectors |
| `$`, `]`, `2F31` to `2F34`, `2F45` to `2F47`, `2F63`, `2F75` to `2F79` | choices | `message.rs` | |
| `A`, `R`, `T`, `X`, `H`, `B*`, `Z*`, `2F00` to `2F09`, `2F21`, `2F22` | message windows, frames, sizes, colours, fonts, numbers | `message.rs`, `commands.rs` | |
| `C*`, `E*`, `W*`, `J`, `2F36`, `2F43`, `2F4C`, `2F54`, `2F55`, `2F5C`, `2F5E` | copies, fills, transitions, areas, screen modes | `draw.rs`, `effects.rs` | `CX6`, `CK2`, `CE54`, `CE1000`, `CD` beyond the cursor forms, `2F37`, `2F42`, `2F5D` |
| `P*` | palettes, brightness, fades | `draw.rs` | `PN` |
| `G`, `GS`, `GX`, `J*`, `LC`, `2F23` | pictures | `cg.rs` | |
| `D*` | arrays | `commands.rs` | |
| `N*` | arithmetic on ranges, 32-bit and 64-bit numbers | `commands.rs` | `NDM`, `NDA`, `NDH` |
| `M*`, `2F26` to `2F28`, `2F3C`, `2F3D`, `2F57` to `2F59` | strings, entry of text and numbers | `commands.rs`, `message.rs`, `dialog.rs` | |
| `I*`, `Y*`, `ZT*`, `2F38`, `2F39`, `2F4A`, `2F4B` | keys, pointer, wheel, waits, timers | `input.rs`, `misc.rs` | `IK` beyond 0 to 6 |
| `V*` | unit maps | `map.rs` | `VE` with flag 1, `VIP`, `VJ` |
| `Q*`, `LD`, `LP`, `LT`, `LE`, `QE`, `2F24`, `2F2A`, `2F6D` | save files and loose files | `save.rs`, `commands.rs` | `LXG`, `LXO`, `LXC`, `LXL`, `LXS`, `LXP`, `LXR`, `LXW`, `LL1` |
| `S*`, `2F0A` to `2F20`, `2F2D` to `2F30`, `2F35`, `2F6E`, `2F6F`, `2F73` | tracks, tunes, effects, fades | `sound.rs`, `midi.rs` | `SD`, `SO`, 3D sound |
| `U*`, `2F66` to `2F6B`, `2F8C` | page calls, stack, functions, restart | `commands.rs`, `script.rs` | `UP` (starting programs) |
| `K*` | network play | | all; reads its operands |
| `2F25`, `2F2B`, `2F48`, `2F49`, `2F4D` to `2F51`, `2F56`, `2F61`, `2F62`, `2F72`, `2F89`, `2F8A` | registry, web pages, Windows menus, archives beside the game, own characters | | all; reads its operands |

## Extension modules

A function that is not known is skipped by the operands of its declaration and logged
once as `Module.Function`.

| Module | Purpose | Source implementation | Gap |
| --- | --- | --- | --- |
| `SACT` | sprites, their events and moves, key waits, messages on sprites, sounds, backlog | `modules/sact.rs`, `modules/sprites.rs` | `Maze_*`, `Encrypt`, `Decrypt*`, `MusicWaitPos` |
| `Gpx` | 256 off-screen sheets with masks | `modules/gpx.rs` | functions the reference marks as unused |
| `ShArray`, `ShCalc`, `Math`, `RandMT` | array and number work | `modules/numbers.rs` | |
| `ShGraph`, `oujimisc` | drawing helpers, a tile map | `modules/anime.rs` | |
| `ShString`, `ShSound`, `ShPort`, `S3xMusic`, `MsgSkip`, `Confirm` | strings, sound, music, skipping, dialogs | `modules/tools.rs` | S3xMusic sample positions, repeat edits, `Play`, `Restart`, `StopFade`, `sleep` |
| `dDemo` | 13 scenes of an opening | `modules/stage.rs` | |
| `tDemo`, `NightDemonDemo` | films of JPEG pictures (`.alk`) | `modules/demos.rs` | |
| `nDEMO`, `nDEMOE`, `oDEMO`, `eDemo`, `eeDemo`, `AliceLogo` | other opening films | | `Run` |
