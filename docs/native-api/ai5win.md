# elf AI5, AI5WIN, AIWIN and AI6WIN developer reference

[All engines](README.md)

Mode: `adopt`.

## ABI and host contract

An archive `*.ARC` begins with the number of its entries. An entry has a name of 12 to 32 bytes, a size and a
place, each under a key that is constant in the file; the keys follow from the fact that the entries stand one
after the other. Six titles have an index of their own: see `Scheme` in `formats/archive.rs`. Scripts and data
are packed with LZSS, AIWIN packs them by bits.

A script is a row of statements. A statement is one byte and its values. A value is an expression in reverse
Polish order that ends with `FF`: up to `7F` a small number, `F1` and `F2` numbers of 16 and 32 bits, `80` and
above variables, `E0` to `F0` operators, `F3` to `F9` flags, words and longs. The numbers of the statements and
of some operators differ between seven kinds of code, `Code` in `profile.rs`:

| Code | Titles |
| --- | --- |
| `Classic` | YU-NO - The Girl that Chants Love at the Edge of the World, SHANGRLIA |
| `Usual` | Isaku, Doukyuusei, Doukyuusei 2, Kakyuusei, Ai Shimai ~Futari no Kajitsu~, Be-Yond ~Kurodaishou ni Mirareteru~, ELLE, Koihime, Ashita no Yukinojou |
| `Marked` | Masaru: Ashita no Yukinojou 2, Refrain Blue: read marks, places for texts |
| `Stacked` | Hyakki ~Inmoku Sareta Haikyo~: procedures that are put aside |
| `Subroutines` | Elf All Stars Datsui Jan 2, the older Nonomura Byouin no Hitobito: arguments and subroutines |
| `Remake` | the remakes from 2003 on: choices in groups |
| `Aiwin` | AIWIN: drawing and sound are statements |

Variables are one block of memory with the name of the script, flags, 26 words, 26 longs and system variables
for the engine, then the data that scripts and pictures are loaded to. `Layout` in `profile.rs` has their places
for each title. A save is the first part of this block.

| Native area | CrySirror implementation | Return / completion |
| --- | --- | --- |
| Jumps, procedures, other scripts | `script.rs`, `aiwin.rs` | The next place. |
| Calls that wait | futures in `engine.rs`, polled once for each host step | The step ends; the call goes on in the next one. |
| Busy loops | 10,000 statements in one step | The step ends. |
| `System` 0 to 35: pointer, animation, saves, sound, files, colours, pictures, copies, input | `games/mod.rs` and the file of the title | At once, but for changes of the picture. |
| `Util`: what a title does alone | the file of the title | Long 18 or word 18 has the answer. |
| Letters | `FontLibrary` cells through `Io::glyph_wants` | The text goes on when the cells are there. |
| Animations | `anim.rs`, one step for each frame of the title | On their own; a script can wait for a slot. |
| Sounds | `PlayResident` | Waits end when the host reports the end. |

An operator that is not known stops with the script and its place. A call that is not known is reported once
and answers zero.

## Titles

| Title | What it does alone | Source implementation |
| --- | --- | --- |
| YU-NO - The Girl that Chants Love at the Edge of the World, SHANGRLIA | columns of eight pixels, the map of the A.D.M.S. | `games/classic.rs`, `map.rs` |
| Isaku | a dungeon, a window over the picture | `games/isaku.rs`, `games/dungeon.rs` |
| Doukyuusei, Doukyuusei 2, Kakyuusei | towns, calendars, names, colours by the time of day | the files of their names |
| Ai Shimai ~Futari no Kajitsu~ to Masaru: Ashita no Yukinojou 2 | lists of saves, dungeons, notes | `games/modern.rs` |
| Refrain Blue | letters and a backlog of its own, waves, layers | `games/refrain_blue.rs` |
| Elf All Stars Datsui Jan 2, Hyakki ~Inmoku Sareta Haikyo~ | layers, two pictures at once | `games/datsuijan2.rs` |
| The remakes | windows over the screen, settings, libraries of scripts | `games/remakes.rs` |
| AIWIN titles | menus, clocks, short films | `games/aiwin.rs` |

## Windows utility switches for YU-NO - The Girl that Chants Love at the Edge of the World

Both AI5WIN and AI5CHS dispatch these calls in the classic interpreter. Each
takes one numeric argument (zero disables, nonzero enables), without writing a
result register or changing the current frame. Neither is part of a FLAG save.

- `Util 100` (0x40a785) copies the green channel to all three components on
  palette load and on `System 9` palette application or fade.
- `Util 213` (0x40ab76) enables the menu wait. At a host poll the original
  event pump (0x4216e4) waits while the pointer is above the client area.
  Hosts that only supply the unknown position (-1, -1) keep running.

## Windows area pointer

In AI5WIN.EXE and AI5CHS.EXE, `System 22` (0x4081f0) takes a mode and a
slot number from 0 to 8. Mode 0 registers the third argument as the callback
type and hides the slot. Modes 1 and 2 show and hide a registered slot.
Mode 3 requests a repaint of a visible slot. In modes 1 to 3 the low words
of the remaining arguments describe the invalidated rectangle (x, y, width,
height). CrySirror republishes the entire frame when the overlay changes.

`Util 101(x, y, style)` (0x40a79c) hides slot 0 at its old position, changes
the position and style, then shows and refreshes it. Coordinates are pixels
even when the script uses eight-pixel columns elsewhere. Repeating a position
waits for 32 ticks of the 15 ms timer (0x41c390). The initial position is
(16, 16) with style 0. The slots and position live outside FLAG saves.

Only callback type 0 draws (0x40ebb0, 0x40ec00). Its 32 by 32 tile comes
from surface 4, with palette index 8 transparent. Style 2 uses tile (0, 0).
Other styles select the row directly. For the column, 0x40ed70 finds the
first inclusive rectangle containing the pointer in the list at DATA plus
system long 6, without changing the script result. Add one to the high byte
of the area ID modulo 256. A miss (`ffff`) selects column 0. The overlay is
clipped to the 640 by 400 frame and leaves the script surfaces intact.

## NANPA2 Traditional Chinese edition

The Traditional Chinese edition of [Doukyuusei 2](https://vndb.org/v2337) ships with
a 704,512-byte Windows executable. The program uses an earlier AI5 script layout.
Keep it separate from the AI5WIN `doukyuusei2` profile. The addresses below
refer to that executable loaded at 0x400000.

- The loader at 0x401050 reads FLAG files from the root and other game data
  from `DATA`. It expands GP4 and ANI streams at 0x4075f0 using adaptive
  Huffman codes and backward copies. MES files go directly into memory.
- At 0x4060d4 the VM loads `START.MES` at 0x435e78. Its first little-endian
  word is the entry offset in bytes. ESI holds the byte offset for dispatch
  at 0x40616e. Opcode 0x0d (0x4064f8) reads a one-byte variable selector,
  an index expression and a value expression, then writes a 16-bit word.
  Expressions end in 0x03. A 0x02 separator continues at the next word.
- Opcode 0x04 takes a one-byte system selector. Selector 0x1c loads data,
  and 0x1d (0x406e11) draws a picture. The latter reads four little-endian
  words for x, y, width and height, followed by 256 palette words. The
  indexed rows begin at byte 0x208. The selected surface receives the
  pixels in groups of eight (0x406e20). AI5WIN's ordinary GP4 decoder
  expects a different header and a 16-colour palette.
- The first 16 colours are GRB444. The other 240 use RGB555. If opening
  a picture fails, the native loader leaves the previous sheet in place.
  The adapter reports the missing file and reuses that sheet. A corrupt
  stream or an invalid picture header stops execution.
- The menu calls (0x13 and 0x14) use procedures 32 through 40 for input,
  initialisation, polling and the choice list. The script draws its own UI.
  Opcode 0x15 formats numbers with the high byte of system word 20.
  The formatter at 0x4069fd chooses ASCII or Big5 digits and a field width.
- Selector 0x21 (0x4070d5) transfers a 3,072-byte FLAG record. Its first
  32 bytes hold the script name. Mode 0 loads that script, mode 1 saves,
  and other modes restore the record while retaining the current name.
  Installed slots are read-only. New records take precedence in the save mount.
- Selector 0x26 (0x403a70) addresses bank 1 at system word 5. The script
  supplies the viewport and scroll margins. The C5 tables point to poses,
  movement programs, 16-byte actors, event rectangles and entrances.
  The MAP data starts with two dimensions and contains 16-bit tile IDs.
  Bit 15 blocks movement. At 0x403eff each 16-pixel tile combines a
  background from surface 2 with up to three actor tiles from surface 3.
  Bit 3 protects foreground scenery or marks transparency in actor pixels.
  The script selects day and night colours from tables set up in `START.MES`.
  The event query at 0x405216 returns an actor index, a region ID plus 50,
  or 0xffff. The menu rectangle in 0x4051c2 returns 0xfffe.

## Dragon Knight 4 (2007)

In this build of `AI5WIN.EXE`, the dispatcher at 0x43db20 sends statement
`0x1f` to 0x43d920, which consumes a four-byte line marker. The utility
switch at 0x42ec40 sends `Util(31,...)` to 0x42cda0.

- Selector 0 positions the logo at (0, 16) when the intro ends.
- Selector 1 selects a page. Pages 0 and 1 use `TITLE_00.A6` and page 2
  uses `TITLE_01.A6`. Records are five little-endian words (row index and
  inclusive corners), terminated by index 0xffff.
- The button constructor at 0x4cacd0 tests flags relative to the end of
  the 128-byte script name. 0x4cb3c0 selects a 320 × 36 sprite from
  `TITLE_P.MMO` on surface 4 for each state. The atlas extends through
  the cursor ornaments below the buttons. 0x4cb8d0 returns the selected
  row plus one in word 18.

The game-specific system dispatcher at 0x40df30 routes `System 31` to the
picture manager at 0x498820. Its clients use different destination rectangles.
The full-screen client covers 800 × 600, the wide client copies 800 × 380
to (0, 60), and the small client copies 416 × 380 to (192, 26). Source rows
outside those rectangles may still contain earlier artwork. `System 32`
at 0x460530 controls an independent colour layer. `Util 203` at 0x401c20
positions or fades a separate 416 × 380 image from surface 4.

`Util 10` at 0x42e3a0 selects a message window. The window sets the
text bounds and pen on surface 6. Its screen offset is applied only when
showing the text. Phase 3 waits for input. For `System 7` at 0x463210 and
0x465220, selector 2 queues a voice, 3 consumes it, 4 checks playback and
5 checks for a queued voice. The message wait also consumes pending voices.

`System 23` at 0x466620 opens loose VSD1 movies. Selectors 0, 1 and
2 start, stop and wait. Bit 0x4000 enables skipping. Word 18 is zero on
start and one after interruption. Selector 3 changes repeat mode, 4 sets
the inclusive frame range and 5 replaces the end frame. The host converts
frame numbers to media time using the decoder's reported frame duration.

`System 24` at 0x464210 manages a separate save record table. Selectors
0 and 1 clear the table or remove a record type. Selectors 2 and 3 read
or write a little-endian count and room for 60 records. Each 270-byte
record holds a 16-bit type, 256 bytes for a terminated name and six 16-bit
arguments. Selector 4 appends. Selectors 5 through 7 query by row index.
The host stores the table under the slot basename.

`Util 21` at 0x490fb0 displays a party notification for up to six seconds.
The row starts at y = 124 + 32 × index in Dialog11.mmo. `Util 204` at
0x470b60 combines item_get.mmo with the numbered item message and waits
up to five seconds. Items 31 through 38 have a separate count field.
`Util 205/0` at 0x492bd0 assigns a candidate to one of two slots.
Selector 1 at 0x492a50 returns the original one-based slot in word 18
or 3 on cancellation. The script updates the roster and inventory.

`Util 202` at 0x42cf70 selects the town name, compass and alternate button
from TOWN01.MMO. The adapter presents the settled overlay positions.
`Util 400` builds the road from repeated X model sections. `Util 10000/10`
initializes 28 party records of 40 bytes at flag 2500 using 132-byte
StatusP.dat rows. Selector 20 applies level growth.

Selector 0 reads the stage number from the low five bits at 1038 and
the difficulty at 1036. The loader at 0x480710 reads three 32-bit words
(version, width and height) followed by ten bytes per cell. 0x4c1270
reads the DAT record stream up to the first 0xff. Record 0 has a 44-byte
payload, 1 has ten bytes and 10, 11, 100 and 101 have 72 bytes each.
The last four kinds use payload byte 2 as the difficulty filter.
The adapter reads the initial units and skips deferred event records.

0x47d710 calls the stage MES with word 18 set to 10 and then 9.
During the briefing, selectors 1 and 2 query active units, 5 controls
indicators and 6 through 8 set the camera target and yaw. Util 23 selects
the MapTop overlay. The deployment panel stores twelve bytes at 1178,
with the ID in the low seven bits and the command mode in the high bit.
Cell tags 200 through 211 place party members. The adapter stops before
resolving actions or writing a battle outcome.

The map loader at 0x42d630 dispatches `Util(11000,0,...)` to 0x4dd650.
For 3DM version `0x10005`, 0x4da8f0 reads six little-endian words
of 32 bits, then 1040-byte objects, 268-byte object links, 288-byte
event regions and a collision byte per cell. Each axis has 20 cells per
map unit. Position conversion at 0x4d9ab0 uses `cell * 0.1 + 0.05`.
The X reader expands MSZIP blocks and associates inline textures with
triangulated faces. The adapter resolves texture stems in the MMO
archive. Selector 1 waits for input and returns an event in word 21.
Selectors 9 and 10 retain and restore town objects across interior visits.
Selector 201 reads a saved town into the same staging area. The loader
checks the 1321-byte objects, model names, links, cell dictionary and
markers before changing the staged state. Selector 5 controls interaction
and visibility independently. Selectors 8 and 39 move an object, 11 and
12 move the player, and 19 queues walks that start together at 20.
Selectors 24, 26 and 27 control turning to the player and restoring the
previous angle. Selectors 29 through 31 and 35 manage world and player
markers. Selector 38 selects an AnimationSet by ordinal.
Selector 32 attaches an AX marker to an object and 33 removes it. The
first AX program follows 320 little-endian offsets and 28-byte sprite
records. It selects regions of an MMO sheet and advances on a timer.
Camera target, angles and distance have independent restore operations
(101, 103 or 106, and 108). The adapter applies the resulting transforms
without reproducing every intermediate animation.

## AI6WIN execution and archive inspection

The Windows 10 edition of WORDS WORTH has an `AI6WIN.INI` with a
`[SCRIPT]` archive name and a `STARTUP` entry. Check that the named MES
exists in the counted archive. The 272-byte record layout also occurs
in AI5WIN games and cannot identify the VM on its own.

The inspector uses the section's `ENCODE` setting to validate stored or
LZSS-decoded lengths. A 32-byte AKB with a zero update rectangle represents
a solid canvas in the header's background colour. Media checks read only
the first four bytes of each entry.

The following mappings come from the script call sites and resource
layouts in this edition. The startup, library and scenario pages share
a stack interpreter. MES starts with a little-endian message count and
a four-byte offset per message. Integer literals and jump targets use
big-endian words. Branches are relative to the first code byte.
Opcode `0x16` declares a procedure, `0x17` calls it, `0x18` dispatches
a native service and `0x1a` registers a choice body.
Opcodes `0x02` through `0x09` read a byte flag, a word, a typed
variable, a typed parameter, a local argument, a global byte, a global
word or a global double word. Stores `0x0c` through `0x13` use the
same order. Numeric stores narrow to the destination width. `0x0b`
appends text and `0x1b` selects newline or cursor reset. `0x19`
publishes the message ID in variable 48. `0x39` takes a signed bound
and uses the VM's random state. A nonpositive bound yields zero.
Service 25 packs the read flags least significant bit first in
`onemes.dat`. Service 26 writes user settings to `WWUSER.INI`.

Within service 31, selector 14 inserts the default protagonist name
without clearing the surrounding text. Selector 26 asks for confirmation
before quitting. Selector 40 updates variable 21 when switching between
the main and extra menus. Selector 35 lists the music archive in index
order and releases the music channel on exit.

Selectors 37 and 38 consume two arguments. SCMODE and CGMODE dispatch
the resulting group in variable 15, with -1 for cancel. Both use
variable 21 for the branch and CGMODE also uses variable 13 for the
item. The CG selector reads the flag comparisons from the numbered
scripts. Replay availability is approximate. It requires all art flags
written by the corresponding branch, with a separate set of nine flags
starting at 3500 for the last group. Selector 39 returns 0 to leave,
1 to advance within a sequence or 2 to advance to the next item.

Service 24 opens a VSD1 entry with selector 0, closes it with 2 and
waits with 3. The reader skips the eight-byte header, the declared
prologue and any zero alignment padding before the MPEG pack start.
The host owns the media clock, picture layer and audio. Completion,
skip and teardown release the client media handle. Service 31/110
uses 30 by 30 MP grids of 16-byte cells. Four edge words precede
the event number. Position and facing occupy parameters 22 through 24.
Selectors 5 through 8 script forward and backward movement and turns.
Intermediate squares do not reenter the floor event handler. Selector
9 sets the direction. Selectors 10 and 20 place and remove actors.
Selector 12 takes the destination from parameters 22 through 24.
Selector 21 loads TOWN.MP and 22 switches to a named MP. Selectors
24 and 25 register and remove enemy resources by slot.

Service 31/15 resolves an actor stem to its AKB picture, animation sheet
and A8 program. Services 31/17 and 31/18 present save and load choices.
Service 14/2 writes a WWPAGE checkpoint. Its FLAG prefix contains a
260-byte page name followed by counted variables, byte flags, words,
parameters and global bytes. Tagged values have a 32-bit type, value
and text length. The host extension preserves the random state and the
remaining global integer banks. Service 14/1 reads a host checkpoint or
falls back to a native FLAG file and restarts the page with variable 17
set for floor reentry. FLAGINI.MES denotes an unused slot. Selectors
3 through 10 transfer ranges without replacing unrelated banks.

## Gaps

- Dragon Knight 4 logo animation, camera paths, model animation, some story windows, tactical turns and battle saves
- WORDS WORTH multi-actor composition, combat, full original save compatibility and remaining floor modes
- the game of tiles, the shop and the town of Elf All Stars Datsui Jan 2 and Elf All Stars Datsui Jan 3
- `Util` 14 and 15 of Shuusaku, and the windows that its keys Space and F1 open
- `System` 3 of Ashita no Yukinojou and Masaru: Ashita no Yukinojou 2, their animations
- films outside the supported VSD1 and Shuusaku formats
