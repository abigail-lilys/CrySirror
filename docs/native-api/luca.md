# LUCA System native records

[Adapter](../../crates/crysirror-luca/README.md) · [Engine Wiki](../wiki/engines/luca.md)

## Script dialects

The adapter selects the [opcode dictionary and operand layout](../../crates/crysirror-luca/src/profile/README.md)
explicitly. It indexes original records before executing an entry. Branches,
calls, returns and pending events keep the native byte PC. Crossing scripts
resolves a directory name to its archive ID and validates the target against
that entry's record boundaries.

| Dialects | Header and directory |
| --- | --- |
| `island`, `flowers_psv`, `flowers2_psv`, `flowers3_psv` | Opcode, size in two-byte units and line word. Shift-JIS directory. |
| `cl`, `flowers`, `flowers4_psv`, `tawl` | Byte size, opcode and fixed word count. END discounts one word. LOG count 7 carries three words. Shift-JIS directory except for TAWL. |
| `lb_en`, `sp` | Byte size, opcode and a fixed parameter indicator. A nonzero value supplies one word and values of two or greater supply two. Shift-JIS directory. |
| `air`, `butterflyspoisonbc`, `cartagrahd`, `harmonia`, `kanon`, `loopers`, `lunaria`, `planetariansg`, `summerpocketsrb` | Byte size, opcode and field flags with counted text. UTF-8 directory. |

The direct player uses the common message fields. LB_EN supplies two
NUL-terminated UTF-16 strings. SP supplies one counted string. In the
five-column Planetarian layout the fourth string supplies zh-CN. Missing
language columns fall back to the Japanese column. For older messages
without a voice or control field the adapter uses an unvoiced manual
advance. Text and character indices are never treated as voice IDs.
Missing four-byte message values default to zero in the direct layouts
that omit them. Common SELECT handles plain choices with no history
writes. SP requires three zero option words. LB_EN preserves non-default
options for the choice owner.
The VM reads the original language for expressions on VARSTR_SET data.

## Little Busters! English Edition executable

Addresses here are Win32 VAs in `LITBUS_WIN32.exe` (image base
`0x400000`, file length 5,065,216). The title dispatcher at `0x515190`
precedes the common handlers. Opcode numbers below are the original bytes.

- The dialogue art and system controls have separate owners. `0x546930`
  loads PARTS 64091–64093 (`SS_MW00_A`, `SS_MW00_D`, `SS_MW00_D2`).
  These 1280×188 panels contain no save controls. `task::cSystemMenu`
  at `0x5383F0` resolves `task::SaveLoad`, `task::ConfigWin`,
  `task::Status` and `task::Keyword` at `0x538570`. Its layout at
  `0x538670` uses 160×166 cells from PARTS 64115 (`SYSTEM_ICON`).
  The first two columns in the top row are Save and Load. The two
  rows for each action hold the normal and highlighted images.
- The Win32 fetch at `0x488FE0` advances the byte PC before dispatch.
  EQUV (02), FRAMEON (40), FRAMEOFF (41) and GM (63) have no matching
  case in the common or title switches. EX (57) consumes an optional
  signed word at `0x5164A0` and falls through. The built-in dictionary
  ends with a literal UNKNOWN (6A). Only its empty record follows this
  path. An unlisted byte, a custom UNKNOWN or a trailing payload fails.
- TALKNAME_SET (1A) writes a signed nonnegative slot and a terminated
  UTF-16 name in a separate table (`0x4894A0`, `0x4B9D00`).
  SAYAVOICETEXT (69) supplies a slot below 400 and a Japanese and
  English UTF-16 pair in `_SAYAVOICE` (`0x5E4CD0`). At `0x5E4FF0` and
  `0x5E5080`, voice IDs 38670–38680 select slots 0–10 and 40898–41247
  select slots 11–360. The shooting tasks expand name references when
  preparing the corresponding localized reactions.
- LOG (23) reads an unsigned voice word and two terminated strings
  (`0x48A270`, `0x49C580`). Neither the FHD mode prefix nor a trailing
  control byte is present. LOG_END (25) takes an optional signed word.
  UNDO_CLEAR (5F) resets rollback and skip state at `0x5164A0`. The
  player keeps historical text and drops references to rewind snapshots.
- MOVE2 (30) reads group, slot and mode bytes, a duration word and
  two signed coordinates without alignment padding. A missing axis or
  −32768 inherits the primary coordinate. `0x48E8A0` writes distinct
  secondary coordinates immediately, with no interpolation. The player
  applies these through the layer pose offset, preserving the primary pan.
- FW (42) selects a still with a word, signed opacity byte and reflection
  flags. ID zero removes it. The frame sits at (0, 520) on the 1280×720
  canvas (`0x4AED30`, `0x547760`). Sprite byte +1227 uses bit 0 for X
  reflection and bit 1 for Y (`0x5C7CB0`).
- At `0x4894A0`, EQUN (01) defaults an omitted right operand to zero.
  VARSTR (0B) uses up to eight replacement pairs. ONGOTO (0F) reads
  a NUL-terminated Shift-JIS expression followed by 32-bit byte offsets.
  Nonpositive targets fall through. SHAKELIST_SET (1E) refers to `_QUAKE`.
- FARCALL (15) evaluates up to ten expressions before writing arguments
  to 20011–20020 (table `0x79B260`). The locals 20001–20020 follow call
  depth and inherit the caller's values (`0x44B740`, `0x44B960`,
  `0x44BED0`). A negative return selector clears the stack and continues.
  DEL_CALLSTACK (64) takes a signed depth count, default zero.
- MESSAGE (1F) uses the low control bits for wait, continuation and finish
  (`0x48A270`, `0x491DB0`). Control 5 completes a manual page.
  The VM expands `$(slot,lane)` from the active bilingual VARSTR pair,
  `$V(expr)` and `$v(expr)` into full-width and ASCII digits, and `$d`
  into a line break. Literal line feeds also start a new row.
- SELECT (21, `0x5164A0`) follows two UTF-16 lists with a mode (0 or 1),
  a history cell count and a reserved zero word. At `0x4C4DE0` the
  optional `[show,disable]` prefix omits a row when the first expression
  is false and locks it when the second is true. The answer and history
  keep the source index. Mode 1 gives the player 180 frames before
  returning the original row count. CLOSE_WINDOW (22)
  defaults to 20 ticks. FFSTOP (29) also accepts mode 4.
- LBBG (`0x516FA6`) loads image 225 on slot zero and updates variable
  8001. HAIKEI_SET (`0x516FEA`) reuses the unsigned word there. IDs
  65000 and 65001 select white and black (`0x5139A2`, `0x5139E7`).
  DRAW 10002 uses staggered blinds (`0x4B3A70`, `0x4556A0`).
- SG_QUAKE (4D, `0x48B985`, `0x4903A0`) takes group, slot, mode,
  a period word, signed displacement in tenths of a pixel, axis, hold
  and tail. It starts immediately even if a message precedes the next
  DRAW. Group −1 targets a screen. The player maps 0 to the stage and
  9 to the caption layers. Other groups target individual slots.
  `0x46ADC0` halves the displacement before applying viewport scale.
  Axis 0 starts upward and 2 rightward for positive amplitudes.
  `0x46A950` counts hold + 2 × tail half cycles using the truncated
  half period. Zero period, displacement and counts stop the target.
  The player uses a shared triangle oscillator for modes 1 and 5.
- TASK (5A) uses a one-based word index into the NUL-separated `_TASK`
  table (`0x491580`). Index 21 selects `task::BattleVS` in this build.
  Task numbers must be resolved against the mounted release.
  `task::BattleVS` (`0x5796C0`, `0x579970`, `0x57A6C0`) takes a word,
  reads opponents from 6169 and 6168, uses BATTLE entries 30228–30229
  and cues 201395–201396, and returns through black. `task::Calender`
  (`0x548CD0`, `0x548FF0`) uses month, date and weekday in 6002–6004
  with OTHCG entries 25863–25865. `task::Meigen` (`0x551060`,
  `0x5517E0`) combines OTHCG 25209–25210 with one of seven language
  pairs starting at 25211 and plays cue 201445. The reveal and pan
  use approximate layer transforms. `task::Mission` (`0x551D50`) overlays
  strip 25191 or 25192 and label 25193 + index. Indices 1–3 add cue
  201437 + index. The banner enters over 30 ticks, waits up to 120
  ticks and leaves over 30 ticks without clearing the story layers.
- `task::InfoSelect` (`0x54EC00`, `0x54EE20`) takes a mode from 0 to 4.
  Mode 3 starts on the middle of three buttons. Other modes start on
  the first of two. Confirmation writes the zero-based index to 6001.
  The OTHCG panel is 25171 + 2 × mode + language (0 Japanese, 1 English).
  Buttons use 25183–25190 and navigation and confirmation use SYSSE 3–4.
- `task::MgNA` (`0x592260`, `0x592560`, `0x593250`) has two phases.
  Phase 0 runs two triangular meters. Each cycle lasts 24 + 2 × (draw
  modulo 18) ticks (`0x591C40`). Scoring uses the internal peak of 301
  even though the visible height stops at 300. Stopping the meters writes
  6005. Both at least 270 score 0, otherwise both at least 94 score 1.
  A left level at most 93 with right at least 243 scores 3, and the
  mirror case scores 4. All other combinations score 2. The frozen
  meters remain under the story window until phase 1 uses the score to
  select result frames from OTHCG 25555–25567. The two phases use cues
  201890–201894 with approximate layer timing.
- `task::Anime` (`0x5CE450`, `0x5CE740`) loads frames on the resource
  worker. Mode 1 reads signed x and y words followed by OTHCG ID,
  opacity and hold time in milliseconds, all words. Mode 2 supplies
  zoom percent, screen pivot, tick count and easing. Mode 3 rotates
  around the image centre in tenths of a degree. Mode 4 consumes packed
  opacity bytes and millisecond words. Mode 0 starts playback on the
  host clock. Mode −1 keeps the PC until the running sequence ends.
- `task::Densen` (`0x5CFAC0`, `0x5CFC90`, `0x5D0830`) starts three
  consecutive OTHCG layers ten ticks apart without holding dialogue.
  Base 25985 zooms to 150% in eight ticks. Base 25988 zooms to 200%
  in eighteen ticks with a shared half-turn over twelve ticks.
- `task::Moji` (`0x5527C0`, `0x552B20`, `0x552DF0`) reads a duration
  word in milliseconds, an index byte, optional mode and slot bytes,
  then an optional signed backdrop word. The Japanese OTHCG sheet is
  25669 + twice the index. English uses the following entry. Each has
  sixteen vertical frames. Slot 2 adds a second line. Mode 3 offsets
  the two lines vertically. A zero index clears the pair. Clear mode 2
  waits for the reverse animation, ordinary clear allows the VM to run.
- BTFUNC (5B, `0x515190`) starts with destination and selector words.
  `SEEN8500` and `SEEN8501` begin with a zero length, flag 1 and a
  line word. Selector 0 consumes 142 equipment entries with three
  bytes followed by two NUL-terminated UTF-16 strings per entry.
  Selector 1 consumes 746 pairs of strings. No padding separates
  rows. Each table ends immediately before an ordinary END record.
  Selector 100 weights accessories (`0x5174C0`). Selector 101 reads
  the equipment index from a variable, then copies bytes 1 and 2
  into 6182 and 6183. Direct entry loads `SEEN8500` on demand.
  Selector 102
  (`0x51AB40`, `0x51B250`) uses day 6036 and eligibility data at
  `0x8926C0`. Side decks begin at 22122 + 30 × side and counts at
  6254 + side. Selector 103 reduces the deck. Selector 104 (`0x51B9C0`)
  uses turn order 6226–6227, refreshes bounds (`0x51B8B0`) and rolls
  attacks into 22031–22050 and 22071–22090, flags 317–324 and counters
  22091–22093. Selector 105 (`0x51CFD0`) replaces counts 6244–6245
  and scales damage by five before adding a random bit. Selectors 107
  and 108 shuffle fixed sets and 200 picks an eligible actor.
  Selector 201 (`0x517870`) reads source, recipient and mode through
  three variable IDs. It writes one-based title IDs at 8017 and 8032
  plus the recipient. Each pool normally excludes its previous title.
  Empty pools write zero. Source 6 and source 9 in mode 1 draw both
  halves. Source 10 uses mood and turn count. Sequence counters
  6052–6061 advance only for a selected title in their own range.
  Selector 106 (`0x51D5E0`) updates
  lead, recent damage and mood in 6170–6175. Selector 300 (`0x515884`)
  indexes the dwords at `0x7693B0` with a literal word, even when that
  word looks like a variable number. Reads are limited to the 14 class
  slots and the indices 6168, 6197 and 6199 used by `SEEN8590`.
  The table reader checks
  the Win32 PE layout, timestamp `0x5AB8E714` and file length.
- PT (61) evaluates three narrow NUL-terminated expressions in order
  for the day, lighting and drill. The worker prepares PT.PAK assets.
  The host owns the pitch clock and swing input. Day 20 publishes gains
  without pitching. PTFUNC (60) selector 0 takes the same expressions
  and commits growth directly. At `0x59D090` and `0x59CFF0` the actor
  and stat select weighted growth capped at nine. Each stat occupies
  a 15-slot row starting at 6076. Permanent stats start at 8047.
- `task::PtParameterUp` takes a word 0–2. It displays active players in
  the order at `0x76A150`. The completion receipt applies nonnegative
  gains once and clears the consumed slots, including on fast-forward.
  Day 20 filters by the active roster (`0x5C8620`).
- `task::Popup` (`0x558E50`) reads a mode and tone. Mode 0 supplies a
  pair of UTF-16 strings. Modes 1 and 6 insert equipment names. Modes
  2 and 3 combine title references from 8017 and 8032 plus actor ID.
  Mode 3 resets those references to 721 and −1. Modes 4 and 5 retain
  and update the overlay across waits. A lone mode 5 clears it.
- GMFUNC (62, `0x515190`) uses the match banks for roster, stamina,
  pitching, fielding, steals and runner decisions. Selectors 1–4
  (`0x51E070`–`0x51E7C0`) and 8–29 (`0x51FD30`–`0x522B90`)
  take no expressions. Selector 30 classifies a play once using flag
  372 (`0x522E90`). Selector 100 evaluates two expressions and searches
  batting and fielding order independently (`0x523080`).
- `task::Gm` (`0x57CF40`) controls the board, lineup, announcement,
  portraits, ball and cut-ins. Score cells start at 6168 with five
  innings per side. Totals start at 6166. Selector 230 compares the
  active portrait and writes 22001. Selectors 32 and 210 take the
  native default return. Selector 998 stores the resume point. Confirming
  a concession (`0x580680`) restores it and sets 20001. Selectors −1
  and −2 discard it. `GmMeeting` (`0x5858A0`, `0x585EA0`) edits
  batting and fielding order starting at 6490 and 6508. `BattleRanking`
  and `BtRankWin` display the rank table and individual rank badges.
- `task::Lb` (`0x5D70C0`, `0x5D74E0`) uses coordinates 6073–6074
  and direction 6075. The 20×20 map at `0x5D6A00` has 260 addressable
  rooms. Reads of 24005 and 24006 give the dense index and the byte at
  6076 plus that index. The high nibble blocks movement by direction.
  `LbEventMap`, `LbFloorIO`, `LbKaifuku`, `LbGameStart` and
  `LbGameOver` share the room, health and replay state.
- The shooting tasks `MgGs1` (`0x5E6480`) and `MgGs2` (`0x5EC700`)
  combine word arguments with a 20-byte target list in the latter.
  `MgGsT`, `MgGsN`, `MgGsTK` and `MgGsE` handle tutorial, event,
  challenge and effect scenes. Result receipts update HP at 8003, the
  outcome at 6005 and optional flags 6370–6387. `MgHZ` (`0x58BE10`)
  maps the timing score to a result in 6005.
- Named effects including `Tnr` (`0x55B750`), `VcName` (`0x55C840`),
  episode titles, Moji variants, room effects and ending rolls use
  independent layer groups. Positive `Tnr` modes take a duration in
  milliseconds and an unsigned voice ID. Zero omits the spoken line.
  The resource worker prepares image and voice data.
  The host owns animation time, input and image handles until completion
  or explicit removal. Only the matching VM event can commit a result.
- LBFUNC (66) selectors 0, 1 and 4 query flags, 2, 3 and 5 compare route
  progress, and 6 clears 6076–6345. The two route coordinates come
  from byte tables at `0x79B234` and `0x79B20C` with the alternate
  route 80 bytes earlier.
- BT_ACCESSORY_SELECT (5E, `0x5164A0`) preserves the three slots at
  6411, 6426 and 6441. The 6001 bank stores the low byte. Reads in
  6405–6450 preserve unsigned item IDs and the signed −1 sentinel
  (`0x44BC80`, `0x44BC20`). Values 141 and 255 disable a row. Mode 0 evaluates
  an incoming item expression. Mode 1 adds a cancel row. The choice
  owner writes the original zero-based index to the destination word.
- BATTLE (5C, `0x56C1A0`) owns a scene from selector 1 to signed −1.
  BATTLE and CHARCG provide its images (`0x56FEF0`). The 450-pixel HP
  bars use 8188–8189 over 8190–8191 (`0x5750C0`). Pose tables differ
  for the small and full characters (`0x57B290`, `0x57B3B0`).
  Selectors 2–6 control banners (`0x57ABA0`), 100–103 the log and
  110–114 speech waits and cues. At `0x56C8DE` paired UTF-16 fragments
  alternate with narrow NUL-terminated expressions. Selectors 101–102
  insert bilingual actor names from `0x769770` and 103 inserts numbers.
  The player handles 200–203, 210–215, 220–223, 230–234, 240–245,
  250–253, 260–263 and 300–302 for poses, waits and impacts. The speaker
  indicator uses three rows of 30158 (`0x5760E0`), with 214 neutral.
  Selector 234 falls through the native switch without an action.
  Selector 400 steps stat 8192 + 2 × stat + side (`0x572390`). Selector
  410 refreshes bounds and animates 30419. Selector 420 clamps HP + 1
  to the target and adds one more before writing back, including on the
  final tick. Selector 10 runs two weapon reels from the side decks
  and writes the chosen IDs to 8162–8163. Selector 500 uses 30175–30179
  for the animated sight (`0x5761C0`). Selector 510 uses atlas 30180.
- KOEP (5D, `0x5164A0`) resolves a negative signed channel word through
  its variable before masking to three bits. A positive signed dword
  plays a clip, zero stops with an optional fade and a negative value waits.
- MOVIE (55, `0x48A270`) takes a narrow basename and two control bytes.
  For (0,2) playback ends on black. For (0,1) a word names the end image.
  The player looks in `files/movie/`, preferring the English `_en.webm`
  variant when available. Both streams use the host media service.

Classic numeric PAK directories can omit filenames. Voice IDs below
65000 use `VOICE0.PAK`, higher IDs use `VOICE2.PAK`. An OGGPAK entry
starts with a NUL-terminated signature followed by repeated little-endian
32-bit sample rate and byte length pairs, each with its own Vorbis stream.
The adapter prefers 48 kHz and submits a single stream for decoding.

## Harmonia FHD executable

This profile covers the Windows x64 trilingual *Harmonia Full HD Edition*.
Addresses below are RVAs in the supplied `HarmoniaFHD.exe`. The script
reader and control interpreter use byte PCs. The edition dispatches the
common numeric operations at `0x187780`, title operations at `0x2D9AD0`
and presentation at `0x189E40`. That last switch subtracts 26 from most
opcode numbers. The table uses the bytes in the script.

## Harmonia startup

The cold boot preloader at `0x2DB100` and sequence at `0x2DB540` select
the SYSCG warning and format four logo names with the canvas width.
Entry 60047 has a three-language directory attribute. The FHD player
resolves the Japanese base, English `_en` and Simplified Chinese `_zc`
entries using the same rule as story images.

| Image | SYSCG ID | Hold in ticks | Outgoing fill | Extra hold |
| --- | --- | ---: | --- | ---: |
| warning | 60047–60049 | 540 | 65001 | 0 |
| logo1920_1 | 60029 | 120 | 65000 | 18 |
| logo1920_2 | 60030 | 120 | 65000 | 18 |
| logo1920_3 | 60031 | 120 | 65000 | 18 |
| logo1920_0 | 60028 | 120 | 65001 before completion, 65000 afterwards | 18 |

At `0x2DC1A0` the incoming and outgoing transitions each take 75 ticks.
The hold follows the incoming transition. The extra hold follows the
outgoing one. Fill 65000 is white and 65001 is black. System variable
12013 selects the final fill. The skip callback at `0x2DBDE0` starts
an eight-tick cover toward the outgoing fill. When it completes, the
sequence bypasses pending holds and uses an eight-tick entrance on the
next card. The adapter samples at 60 Hz and consumes advance input in
the startup task. The scenario stays at PC zero throughout.

## Harmonia title

The title preloader at `0x304E80` and menu builder at `0x304F90` test
system variable 12013 (`READ_COMPLETE`). The update at `0x3091B0`
selects the corresponding music ID.

| 12013 | SYSCG background, logo, sheet | Logo origin before CZ trim | Menu origin | Music |
| --- | --- | --- | --- | --- |
| zero | 60038, 60042, 60044 | 460, 8 | 780, 334 | 100006 |
| nonzero | 60039, 60043, 60045 | 48, 0 | 368, 326 | 100002 |

Sheet rows are 360 × 110 pixels, spaced 96 pixels apart on screen.
The first seven rows are Start, Load, Chapter, Options, Extras, Manual
and Exit. The initial layout swaps the display positions of Manual and
Extras. Gallery, Music and Back occupy the remaining three rows and
start at the same origin on a separate page. The first column is the
resting item and the last column is the selected label. The native preloader
also requests 60041 before completion. Its draw path is unconfirmed.

On sheet 60045 the selected row also uses the middle column beneath
the label. The callback at `0x30D420` multiplies this layer's button
opacity by the cursor intensity from `0x232950` and divides by 255
with integer truncation. The title uses the default half-period of
40 ticks set at `0x8C542`. The adapter samples the shared sine signal
with a quarter-cycle offset to reproduce `128 + 127 cos(π t / 40)`.
The label follows the button opacity alone.

### Cold title entrance

The menu setup at `0x3047D0` arms `cStartEffect` at menu offset
`0x5DF8`. The task at `0x307D40` uses 60 Hz ticks. The last card's
fill fades out over ticks 0–120 while the foreground zooms from 1.3
to 1 around (960, 540). The zoom uses mode 2 over 300 ticks.

* Before completion, a second copy of 60038 covers the menu. Logo
  60042 fades in above it over ticks 300–360. The foreground wipes
  away over ticks 300–390. Mode 6 passes remaining ticks from
  `0x11BCC9` to `0x110EE0`. The edge is 300 rows wide at 1080p.
  Its start, measured from the bottom, is
  `trunc(1380 * remaining / 90 - 300)`.
* After completion, 60040 (`title_bg2up`) covers 60039 and 60043.
  White fades back in over ticks 180–240. At tick 240 the close-up
  disappears under the opaque fill, which fades away by tick 360.

The seven button callbacks scheduled at `0x305098` use milliseconds.
They start at 4500 ms, spaced 100 ms apart. Each ramps from 0 to 255
over 1000 ms with integer truncation at `0x30DAD0`. The input gate
at `0x309704` follows effect completion. On the cleared title this
allows input at 6000 ms while the final button fades until 6100 ms.
The adapter consumes a skip after the first 30 ticks and restores
the ordinary menu layer order and full opacity in one batch.

SCRIPT entry 15 names variables 12003–12011 `CLEAR[0]` through
`CLEAR[8]`. Each numbered script sets its own bit at the end. The
player uses these bits for replay from PC zero and the music bitmap
for preview access. Entering either selector leaves the bits unchanged.
MANUAL page names use no prefix in Japanese, `en_` in English and
`zc_` in Simplified Chinese. Each `manualNN_Linkto_I_P` supplies a
localized hover region via CZ placement and points to page P.

## Harmonia system menu

The installed MANUAL pages 02, 03 and 07 document right click, W and
Escape at a dialogue wait. PARTS `system_icon` is a 2640 × 528 sheet of
264 px buttons, with the focused state in the second row. The adapter
uses columns 0–4 for Save, Load, Chapter, Options and Title, then 6–9
for Quick Save, Quick Load, Manual and Exit, and 5 for Back. The separate `system_icon_1920` sheets
have a different item order and count.

The menu shares the title's layer handles and manual reader. During play
it draws at order 9 above MESSAGE and below slot UI. Save and Load select
their own PARTS background and blank-cell artwork. Thumbnail capture stops
before order 8. Menu cues use client channel 26, after the story SE range.
Title return, chapter replay and exit keep the current scenario until the
worker validates a fresh entry and publishes any changed system profile.
The current MESSAGE stays unacknowledged. An existing system file must
still match the session's original revision.

## Scenario

The fetch at `0x17D5D0` reads a little-endian signed 16-bit length,
an opcode byte and a flag byte. A set bit 0 introduces a signed line word.
Bit 1 adds an unsigned point word. Bit 2 is retained in the record flags.
Length includes the header. The next PC rounds up to an even byte.
A zero length extends to the end of the script. The reader rejects negative
lengths and truncated operands.

| Hex | Native operation | Current boundary |
| --- | --- | --- |
| 00, 01 | EQU, EQUN | An expression or signed word. Negative destinations introduce an index expression. |
| 03–09 | ADD, SUB, MUL, DIV, MOD, AND, OR | Update a destination from an expression. DIV and MOD store zero on a zero divisor. MUL, DIV and MOD omit the leading index. |
| 0A | RANDOM | Inclusive expression bounds. Equal bounds consume no draw. |
| 0B | VARSTR | Mode zero sets three language references. Missing or −1 entries repeat the first reference, initially zero. Dynamic modes 1 and 2 take literals and references. |
| 0C | VARSTR_ADD | Append UTF-16 literals or fixed variable references up to the allocated capacity. |
| 0D, 0E | SET, FLAGCLR | Write consecutive unsigned bytes or fill an inclusive range with a signed word defaulting to zero. |
| 0F, 12, 13 | GOTO, IFY, IFN | Absolute little-endian u32 byte target. IFY branches on nonzero and IFN on zero for an integer expression. |
| 10 | ONGOTO | Select a zero-based chapter name and PC pair. Add 256 once to negative indices. An empty name keeps the chapter. An absent entry or negative PC falls through. |
| 11, 16 | GOSUB, FARCALL | Read a signed label and u32 byte target. FARCALL inserts a chapter name before the target. This profile has no call arguments. |
| 14, 17 | RETURN, FARRETURN | Pop the caller and restore its chapter and byte PC. An empty stack ends the scenario. |
| 15, 19 | JUMP, END | Resolve a named chapter with optional absolute start PC, or halt. |
| 18 | JUMPPOINT | Capture the first pending chapter checkpoint until the next complete page. |
| 1A, 1B | Startup begin and end | Enclose the startup assignments. Restore and conditional configuration refresh at `0x2D7620` remain outside ordinary play. |
| 1C | TASKSCRVAR | NUL-terminated task name, selector byte 0–5 and counted string. The six FHD tasks ignore string callbacks. |
| 1D, 1E | VARSTR_SET, VARSTR_ALLOC | Define counted literals from ID 201 or allocate three capacities for a dynamic slot from ID 101. |
| 1F | ARFLAGSET | Check a positive chapter ID and four bank sizes against the registered layout. Nonpositive IDs clear or fill all aligned read banks. |
| 20 | COLORBG_SET | Register an image ID with alpha, red, green and blue bytes from the initialization table. |
| 21, 22 | SPLINE_SET, SHAKELIST_SET | Register a byte list at a word index below 1000. |
| 23 | SCISSOR_TRIANGLELIST_SET | Append a numbered list of triangles with six signed coordinates each. Registration alone does not apply a clip. |
| 24, 2B | MESSAGE, LOG_BEGIN | Yield three language strings, voice ID, control byte and optional message suffix. A log starts with an additional signed byte. |
| 25–27 | MESSAGE_CLEAR, MESSAGE_WAIT, MESSAGE_AR_SET | Clear the page while retaining voice, wait for text feed with a nonpositive count, or mark displayed rows read. The adapter commits each row on completion. |
| 28 | SELECT | Destination, history ID −1, two zero words, three matching lists of labels separated by `$d` and up to two trailing zero words. The selected index starts at zero. |
| 29 | CLOSE_WINDOW | Fade the narration panel and text for the supplied frame count. |
| 2A | FADE_WINDOW | Two signed words set the opacity and duration in frames on an open window. Omitted words default to zero. The script continues during the fade. |
| 2C | LOG_BREAK | Cancel active fast-forward in ordinary play. |
| 2D | LOG_END | Signed mode followed by three optional signed timing words in milliseconds. Missing words default to zero. |
| 2E | VOICE | A nonzero word starts speech with MESSAGE speaker routing. ID zero waits for completion or advance. |
| 2F | VOICE_STOP | Stop voice playback. The epilogue uses the form without operands. |
| 30, 49 | WAIT_COUNT, WAIT_BSKIP | Nonnegative 60 Hz count and optional signed mode. A negative mode prevents early release. |
| 31 | WAIT_TIME | A zero u32 resets a millisecond origin. Positive deadlines are relative to this origin. |
| 32 | WAIT_TEXTFEED | Observe the current text reveal. |
| 33 | COUNTER_WAIT | Mode zero initializes a signed frame counter. Other modes wait for its target or skip. |
| 34 | FFSTOP | Signed byte −1, 0, 1 or 3 stops fast-forward until the player releases the key. Mode 3 also clears held input before EndRoll. |
| 35 | INIT | Stage removal of a signed group and index. Index −1 addresses the entire group. |
| 36 | STOP | Signed group and slot. Screen slot (−1, 0) resets scene motion. |
| 37 | IMAGELOAD | Yield signed slot and mode, unsigned image ID and the remaining native options. |
| 38 | IMAGEUPDATE | Replace a still in place, retaining the active layer's placement and motion. |
| 39 | ARC | A forced half-turn from 0 to 180 degrees offsets a still vertically for the specified frame count. |
| 3A | MOVE | Group, index, lane, mode, frame count and two absolute float coordinates. |
| 3B | MOVE_SKIP | Settle both position tracks without ending opacity or scale motion. |
| 3C | ROT | Signed group and slot, duration word, two zero words and signed Z angle in degrees. |
| 3D | PEND | Screen 1–3, duration and even half-turn count, zero X/Y angles, signed Z angle and optional force word. Count zero repeats. |
| 3E | FADE | Group, index and byte opacity. Optional frame duration, two flags, signed delay and final reset byte. |
| 3F | SCALE | Timed scale with separate horizontal and vertical float factors. |
| 40 | SHAKE | Picture or secondary screen, duration, count and signed X/Y amplitudes. Accept force, zero motor, waveform 0–5, nonnegative delay, default lane and no exclusive flag. |
| 41 | SHAKELIST | Picture or secondary screen, loop word, registered list ID and optional zero motor word. Follow the cumulative durations of the signed coordinate pairs. |
| 42 | BASE | Screen 1–3 and a signed logical pivot pair. |
| 43 | MCMOVE | Repeat the vertical movement of a slot. The script supplies duration, zero mode word and X and Y floats. X must be zero. |
| 44 | MCARC | Duration, two signed degree values, two integral f32 radii and optional pause. Repeat relative to the initial angle. |
| 45 | MCROT | A signed period controls rotation direction. Zero cancels and index −1 selects the group. |
| 46 | MCSHAKE | Repeat a counted oscillation with signed amplitudes, optional pause, zero motor word and waveform 0–5. |
| 47 | MCFADE | Group, index, period word, low and high opacity bytes and pause word. |
| 48 | WAIT | Count nonnegative frames or wait for presentation effects with the default −1. |
| 4A | DRAW | Commit staged changes. Optional frame duration, effect and option. Default effect −1 uses a shared crossfade for positive durations. |
| 4B | WIPE | Mode 13, OTHCG mask ID and duration in frames, each a little-endian word. |
| 4F | SCISSOR | Group −1, plane 1–3 and four words for the clip rectangle in display pixels. |
| 50 | DELAY | Zero delay on a freshly staged slot with no timed tracks. |
| 51 | RASTER | Mode 1 with signed power, positive half wavelength and period. Ramp the wave during the first quarter period. |
| 52 | TONE | Group, index and three binary16 RGB multipliers. Unity restores the base curve. Zero on all channels produces black. |
| 53 | SCALECOSSIN | Oscillate a secondary screen between two percentages with separate periods. Support mode zero, a duration limit and sine or cosine phase. |
| 54 | BMODE | Set a slot to normal (0) or additive (1) blending. |
| 55 | SIZE | Set a secondary screen's logical extent up to 1280 × 720. |
| 56 | SPLINE | Immediate mode applies the last signed pair relative to the destination. |
| 57 | DISP | Change visibility on one slot or all occupied slots of a group. |
| 58 | MASK | Group and slot, optional source index and enable flag. Mode 1 binds the alpha of an aligned still, mode 0 disables it. |
| 59 | FACE | Publish a localized still by u16 ID in the message group without waiting for DRAW. Zero clears it. |
| 5A | SEPIA | Set the amount on a slot, the scene (−1, 0) or a plane (−1, 1–3). Zero clears that override. |
| 5B | SEPIA_COLOR | Set three RGB triples for gain, offset and exponent. |
| 5C | CUSTOMMOVE | Mode 1 stages a flash. Mode 2 adds vertical jitter to an active pan. Mode 3 repeats small displacements on both axes. |
| 5D | SWAP | Exchange static stills or fills, keeping destination draw keys. |
| 5E, 5F | ADDCOLOR, SUBCOLOR | Win64 consumes two selectors and three RGB bytes with zero defaults then returns without a render call. |
| 60, 61 | SATURATION, CONTRAST | Per-slot binary16 desaturation and contrast reduction. |
| 62 | PRIORITY | Signed priority word within a group. Slot order breaks ties. |
| 63 | UVWH | Group, index and four words in texture pixels. Only origin-aligned full-width crops of fills are supported. |
| 64 | EVSCROLL | Preserve the slot's scroll permission in bit 2 of byte 136. |
| 65 | COLORLEVEL | Group and index alone clear the effect. Optional amount and RGB bytes select a target color. |
| 66 | NEGA | Use the low bit of the slot inversion byte. |
| 67 | TONECURVE | Group, index and a curve ID word. Zero removes the lookup. |
| 68, 69 | SKIP_SCOPE_BEGIN, SKIP_SCOPE_END | Latch skip input until the scope ends, then resume held-key state. |
| 6A | QUAKE | Stage screen displacement with a native period and hold and decay counts. |
| 6B, 71 | BGM, SE | Yield u32 source ID and options. SE starts with a signed channel and BGM can carry a signed fade word. An omitted source defaults to zero. |
| 6C | BGM_WAIT_START | Wait for publication independently of the music gain ramp. |
| 6D | BGM_WAIT_FADE | No operands. Keep the event pending during a music fade or pending stop. Fast-forward stops the track. |
| 6E, 6F | BGM_PUSH, BGM_POP | Both return without changing music state in this build. |
| 70 | BGM_ASYNC_FADE_STOP | End the stopping music voices, leaving incoming and steady playback intact. |
| 72 | Stop selected SE | Signed selector word, optional signed fade ticks. The default selector −1 stops temporary effects. |
| 73 | SE_WAIT | Signed channel byte, optional u32 source ID. Wait for matching nonlooping effects. |
| 74 | SE_WAIT_COUNT | Signed channel byte and signed frame count. Advance, timeout or playback end releases the wait without stopping the source. Loops participate. |
| 75 | SE_WAIT_FADE | Signed channel byte, default 0. Wait for a fade or pending stop on the selected persistent effects. Fast-forward stops them. |
| 76 | VOLUME | Bank 0 selects music. Bank 1 selects one persistent effect or all sixteen for a negative index. Apply binary16 gain and optional frame duration independently of group volume. |
| 77 | MOVIE | Counted BGMOVIE name, mode 0, control 3, optional end picture and binary16 gain. Hold the VM until end or skip, then display the end picture. |
| 78 | SETCGFLAG | A little-endian image ID selects a bit via the gallery table. The omitted value defaults to set. |
| 79 | EX | Signed word 998 falls through during ordinary play. The unattended demo branch is outside this profile. |
| 7A | TROPHY | Retain the request ID in diagnostics. The native call through `0x2B62E0` and `0x2B6400` returns without publication when Steam is unavailable. |
| 7B | SETBGMFLAG | A u32 resource ID and optional set byte update the music bitmap. Zero clears the bit. |
| 7C | TASK | `0x1A9B00` resolves a one-based index in the SCRIPT entry `_task`. Tasks 2–6 select SandStorm, SionaHorrorFlash, CollapseNoise, SoftFilter and EndRoll. |
| 7D | PRINTF | Channel word, terminated UTF-16 format, one expression per decimal, unsigned or hex field. Retain the latest result in diagnostics. |
| 7E | DIALOG | Destination word, type word and counted string. Type 0 binds two buttons and type 2 binds one. A button stores its one-based index. Cancel stores zero. Destination zero skips writeback. |
| 7F, 81 | VIB_PLAY, VIB_STOP | Single float intensity and optional signed frame count. Zero strength or STOP cancels both motors. Zero duration holds until stopped. |
| 80, 83, 84 | VIB_FILE, SCENE_REPLAY_END, SAVE_THUMBNAIL | Return success immediately on Win64. |
| 82 | CHAR_VOLUME | Select profile zero from the single empty FHD override table. Speaker settings remain in effect. |
| 85, 86 | TEXTURE_PREFETCH, CLOSE_PRELOAD_FILE | Predecode localized still IDs on the worker and release cached references by ID. Audio has no retained file cache. |
| 87 | EF_001010 | One signed word selects a pair of opening images. This profile accepts indices 0 through 14. |
| 88 | FULLQUAKE_ZOOM | Centered oscillating scale on the screen plane. |

Each row describes specific layouts. The common and presentation switches do
not route EQUV (02) or FRAMEON, FRAMEOFF and FW (4C–4E) in this profile.
These names have no separate command semantics here. The fetch at
`0x17D5D0` sets the next PC to the aligned end of the record before
dispatch. The ordinary loop at `0x1F4E10` continues after a zero return
from `0x189E40`. For these four empty records the owner reports the name,
chapter and PC as `last_undispatched` and continues. Payloads from other
layouts and unknown opcodes still fail.

The common handler at `0x187780` resolves TASKSCRVAR names through
`0x1A3920` with ASCII case folding. Slots 15, 16 and 19 return directly.
Slots 17 and 18 test integer lifecycle codes, which the string argument
does not supply. The extension switch at `0x2D9AD0` checks the demo flag
before stopping or retrying EX 998. Unknown task tables, target names and
extension selectors produce an error.

The integer parser follows the tiers at `0x4526D0`. From low to high they
are logical, bitwise, comparison, shift, addition and multiplication.
Both shift tokens reach a left shift at `0xBE640`. Numeric references accept
a bracketed index. String expressions support `$n.size` in UTF-16 units and
ASCII case-insensitive equality or inequality with another string or a quoted
literal. Arithmetic commands accept a trailing signed displacement. Writes
clamp to the destination bank before readback (`0x101CC0`). The generator
at `0x276BC0` and `0x276C30` uses signed shifts. The adapter uses a fixed
seed for repeatable runs. Windows obtains the seed from the timer.

The wait loop at `0x1F30D0` checks variable 26013 before allowing input
to interrupt a count. The owner holds the scenario receipt until completion
and uses the host simulation clock. In the 140-byte saved image row,
priority is at +92, saturation and contrast at +118 and +120, and the
low two bits at +136 are inversion and visibility. The adapter retains
the half words on save and quantizes them for display using `0x1EF570`
and `0x1EF610`.

The main scenario branch for EF_001010 at `0x2D9AD0` checks both image
IDs before dispatching either load. It loads `EF_001010_%02db` in slot 3,
mode 0, then `EF_001010_%02d` in slot 3, mode 1. The adapter selects
the unsuffixed, `_en` or `_zc` names from `OTHCG.PAK` based on the bank's
naming convention. Native language selection and fallback remain unverified.

The string reader at `0x1AAB70` uses a signed word count. Positive values
count UTF-16LE code units and negative values count narrow bytes, UTF-8 in
this profile. Each nonempty string has a separate terminator of its own
width. Zero consumes only the length word. The three strings are ordered
Japanese, English, Simplified Chinese. The five low control bits are read
least significant first at `0x1AB9D0`. The native names in order are `undo`,
`wait`, `cont`, `finish` and `log`. MESSAGE controls `0x03` and `0x0B` hold
for input. The former retains a trailing newline and previous lines. The
latter finishes the page. In the split form, a voiced `0x05` displays a
caption and continues to the next instruction after voice publication. An
empty `0x0B` with the same trailing dword holds that caption for input. Case
10 commits pending visual changes through `0x194240`. At `0x18DC6D`
the player wraps the numbered voice ID with `0x1ED30` and passes it to
the bank lookup at `0x151390`. Finishing the audio leaves the input
wait intact. CLOSE_WINDOW case 15 calls `0x1D52F0`. A final
option of 1 overlaps the close with script execution.

The 24000 range in `0x101830` dispatches through the title callback
registered at `0x2D4380`. Its case `0x5DC3` at `0x2D6500` calls the
fast-forward predicate `0x94410`. The adapter supplies the effective
skip state at worker dispatch. Other unbound system reads fail.

### Message windows

At `0x339800` the player initializes two PARTS images. The selector at
`0x1D523D` reads scenario word 30009 into the field at offset 8404.
The FHD setting at `0x2D75A7` selects the window binding at `0x33A440`.
The saved scenario word also distinguishes a one-line full-screen page
from ordinary dialogue, even when the MESSAGE control is identical.
In chapter 4 the MESSAGE at byte PC 89398 uses mode 2. In chapter 6
the preceding CLOSE_WINDOW clears the text but leaves mode 1 in force
for the single line at PC 5630.

| 30009 | PARTS image | Canvas rectangle (x, y, width, height) | Vertical text placement |
| ---: | --- | --- | --- |
| 0 | MWIN0 (64116) | 0, 675, 1920, 405 | y = 845 for Japanese and Chinese, 842 for English |
| 1 | NWIN (64139) | 0, 0, 1920, 1080 | y = 159 for Japanese and Chinese, 128 for English |
| 2 | NWIN (64139) | 0, 0, 1920, 1080 | Center one 46 px cell |

`0x33A290` and `0x33A370` compute the text origins. With no camera
displacement, ordinary text starts at x = 253. The host uses the 1410 px
measure for Japanese and Chinese. English uses 1600 px at x = 158 to fit
the translated captions with the selected 40 px strike. Full pages start
at x = 147. The dimensions initialized at `0x2D6660` are 1550 × 761 for
Japanese and Chinese and 1562 × 824 for English.

The MESSAGE path at `0x1CB8D0` calls `0x339C70`. In full-page mode,
`0x339D84` reads the height at `0x160AD70 + 4 * language`. The store
at `0x339D8C` sets window offset `0x10C4 + 0x570 * language`. For mode
1, `0x33A38F` subtracts this fixed height from 1080 before dividing
by two. The height of the current lines from `0x16C690` is separate.
Mode 2 subtracts the first 46 px cell size regardless of language.

The line record stores the cell size at +8 and the gap at +35. At
`0x16A857` and `0x16ABCD` a plain row advances by the height from
`0x177100` plus the gap. Japanese and Chinese use 46 + 19, English
uses 44 + 21. The viewport fits 12 or 13 rows respectively. The host
reserves the trailing gap in the ink clip to retain lower bearings
without including it in the vertical origin calculation.

At `0x33A8B0` the ordinary and page modes
modulate the image with white and the configured alpha. Mode 2 skips
this update. The adapter presents the untinted surface in that mode.

## Playback settings

Harmonia FHD MANUAL 11–12 describes the skip scope, voice continuation,
volume controls and W reset prompt. The executable also names master
volume and system sounds. In title mode the boot worker reads the
client's `config.dat` before installing mix groups. Changes apply live.
Leaving Options schedules a write only if the values differ. The menu
waits for completion before accepting input or a restore. The worker
checks the name and contents against the loaded copy, reserves new
files exclusively and replaces an existing file via atomic write.
A write failure leaves the running scene intact. The check and
replacement are separate storage operations.

Win64 `0x2B001B` / `0x2B0AB0` frame a little-endian u32 length, the
NUL-terminated ASCII name `config`, then a 206-byte block. The block
starts with seed-zero XXH64 of the following 198 bytes. Later task
records lie outside the checksum. The body starts with its own size
and a zero u32. The base writer at `0x8FA70` emits seven u16-length
sections, followed by a title extension byte at `0x5BF40`.

| Body offset, after section length | Bytes | FHD fields |
| --- | --- | --- |
| 10 | 24 | Six u32 gains in effects, music, system sounds, dialogue, preserved gain and master order |
| 36 | 110 | u16 count 27 and 27 u32 voice levels. The menu edits the first five |
| 148 | 24 | Byte 0 selects read-only (0) or all (1). Bytes 1–2 are font styles, 3 is text speed, 4–5 are read marking and color. Bytes 8 and 9 are per-unit and base delay. Byte 10 keeps speech on advance. Bytes 14–15 hold the window alpha |
| 174 | 3 | Language flags |
| 179 | 14 | Additional preferences |
| 195, 197 | 0 | Empty sections |

Updates preserve other bytes including the packed flags, language,
remaining roles, extension and any following records. New records
use the defaults from `0x8F2A0` and `0x5BE30` with the selected language.
The separate `config2.dat` is outside this adapter. Other layouts,
invalid checksums and unsupported slider values fail at boot.

The controls section begins at file offset 167. The font bytes at
168–169 hold the independent zero-based selections. At `0x2EE4B7`
the transparency slider binds to the alpha word at configuration
offset 128. The 17 positions run from solid (256) to clear (0) in
steps of 16. The title initializes 160. As at `0x1D4ACC`, the player
limits the rendered alpha to 255 and retains the full saved word.
The preceding byte at file offset 180 stores the S binding. New
profiles use the value 1 from `0x5BF30`. Edits preserve the binding.

Text Speed at `0x2EF8E9` binds the signed range −17 and step 1 to
configuration +24. The control constructor at `0x4E250` reverses a
negative range and includes both endpoints. `0x901D0` reads this field
for the byte at file offset 170. The initial value is 6. The rightmost
position stores zero and displays the whole caption immediately.

For plain MESSAGE, `0x240340` initializes the cell period to eight
times this value in sixteenths of a 60 Hz tick. Language 1 (English)
uses integer `period * 65 / 100`. `0x2411C0` applies the same conversion
on continuation. `0x1771F0` excludes half-width and full-width spaces
from the count. The display loop at `0x2409A0` also skips U+FF3F.
It exposes completed cells and assigns the leading cell alpha
`min(255, floor((remainder + 1) * 255 / period))`. Row time is the
integer part of `count * period / 16` ticks. The adapter uses the shared
line baselines and the host's elapsed clock. It supports plain text,
without ruby or scripted period overrides. `0x2410B0` completes pending
cell coverage. The player consumes a manual completion edge before
allowing a separate advance. Fast-forward still checks the read marker.

At `0x2EE6CA` and `0x2EEC40` the read marking and palette selectors
bind to configuration offsets 40 and 44. Marking is enabled by zero.
The default is off with color 8 selected. The initializer at
`0x2D4732` builds 20 colors in each language, starting with yellow,
green, blue, purple and red at indices 0, 4, 8, 12 and 16. The
dialogue lookup at `0x1D3E6B` uses the full intensity palette. Script
variables 30011 and 26014 can suppress the tint. The adapter reads
the marker of each original MESSAGE before acknowledging it, including
the voiced record of a split caption. The adapter retains that decision
for each MESSAGE on a spread. Acknowledging a row does not recolor it
when the next row arrives. A restore resolves each saved caption against
the current system profile. Unmarked and unread rows retain white ink.

The client registers `luca.master` and four child mix groups at boot.
Music includes the title, previews and credits. Effects include scripted
SE and thunder. Dialogue includes MESSAGE, voiced logs and history replay.
System sounds include title and in-story menu cues. FHD volume sliders
at `0x2F07C3`–`0x2F0DA6` have 16 intervals. Music and system sounds
advance by 0x400 up to 0x4000. The other sliders advance by 0x800 up
to 0x8000. Master, music, effects, dialogue and system start at steps
13, 7, 5, 14 and 6. The bank bindings at `0x2A2095` and `0x2A21B2`
pass the stored words to `0x151150`. The mixer at `0x152C17` takes
the raw group value and applies the Q15 master at `0x152EDF`. Thus
music and system gain reach 0.5 at step 16. Effects, master and
dialogue reach 1. The host ramps settings over 20 ms. Story saves
retain script gains. A staged restore replaces channels while
retaining the client's mix groups.

With voice continuation enabled, advancing a MESSAGE can leave channel
zero playing across a silent line. A replacement voice, leaving the
scenario or fast-forward at a message boundary stops the prior voice.

Read-only fast-forward uses the point on the current record, never the
inherited event point. An absent point or profile counts as unread.
LOG_BEGIN samples the flag before voice publication can set it, so
LOG_END can still wait on first playback. An unread line inhibits held
Ctrl until release. Manual advance remains available.

### Speaker levels and samples

PARAM entry 991 (`_voice_param`) starts with two little-endian u32
counts, 27 roles and three languages. Each role has NUL-terminated
UTF-8 names in Japanese, English and Simplified Chinese order. The
first five have labels in all three languages. The remaining 22 have
empty Chinese names. The separate `_char_volume` entry in PARAM contains
only the words 1 and 0 in this build. The reader at `0x1F0294` reads
the second word as a byte count. There are no per-speaker level bytes
in that array.

The next two tables cover SYSVOICE (base 65000, six entries) and VOICE
(base 1, 2009 entries). Each begins with the base and count as u32,
one byte per clip and two byte-length-prefixed arrays of four and two
bytes per clip. The lengths are unaligned u32 values. In the VOICE
table the four-byte array gives a single-bit speaker mask for each
referenced clip. The low four bits correspond in order to Shiona,
Tipi, Rei and Madd. Slot 1043 has mask `0xffffffff` and is unreferenced
by the nine chapters. The player rejects attempts to use it.
The loader at `0x9AB70` installs the first array as signed quarter-dB
adjustments in attribute 2. Twenty-one VOICE entries carry nonzero
adjustments. The six SYSVOICE adjustments are zero. The final array
supplies attribute 6, which is zero throughout this build.

The first language supplies the name used at `0x9B0CF` to find a
backslash and at `0x9B230` to look up its prefix. Roles 5–26 all name
role 4 (Misc) as their parent. The UI adjusts the parent. Each child
also retains its own Q15 level from config. The factory factors at
`0x5BE40` are 14/16, 1, 15/16, 1 and 15/16 for the first five roles
and 1 for the remaining roles. The product at `0x152D17` uses the
selected role's factor. For child roles the additional multiplier at
`0x152D50` uses the parent's user level. No story clip names role 4
directly. Each speaker group is a child of the dialogue group.
MANUAL 12 documents Space and clicking
the name to hear a sample. The player resolves SYSVOICE by name
because MD precedes RE in that archive. It alternates the two ETC
samples on successive Misc requests. Sample playback uses the menu's
own channel 27 and ends when the user leaves the speaker page.

A history page may contain several MESSAGE voices from different
speakers. V plays those clips in order on channel zero. The sequence takes
each speaker's level at dispatch and retains the dialogue and master mix
groups for the whole page. A zero level consumes the clip's full duration.

## Auto reading

`0x1C8830` toggles auto independently of the fast-forward test. A normal
advance cancels auto and consumes the input edge. `0x1CB150` counts new
glyphs from the selected language, with integer division by two for
English. The plain text path uses the new UTF-16 units excluding a page
break. A split caption retains this count through its empty finish.

The sliders at `0x2EF430` select a base (0–12) and per-unit factor
(0–15). Initialization at `0x8F2A0` and the override at `0x5BE30` yield
4 for each. The wait is `max(2, 15 * base + floor(12 * factor * units / 16))`
ticks at 60 Hz. The timer runs during speech. Voice playback clamps
the remainder to at least 12 ticks by default (`0x8B920`, `0x2D4380`).
The supplied VOICE archive has no attribute 6 adjustment. The host
starts the final 200 ms minimum at the first observed voice completion,
so a coarse polling interval can add up to one poll of latency.

## Voiced logs

In the presentation switch at `0x189E40`, cases 17 and 19 test system
variable 26021. With a nonzero value and a voice ID, LOG_BEGIN starts
voice playback. LOG_END checks the voice and retries while it is active.
Skip input can stop playback. The timing words belong to the separate
text path at `0x1B49B0`. It converts milliseconds to 60 Hz ticks and uses
configured defaults for zero base and per-unit delays. An opening record
ending in 1000 therefore does not imply a fixed one-second voice wait.
In the epilogue, a zero voice ID and control 0x10 take the same branch
without starting audio. LOG_END mode zero still checks the voice channel.

## Music and sound effects

Presentation cases 81 and 87 route playback through `0x99FD0` and
`0x9A400`. ID zero stops playback, with fades at `0x151F00`. Signed
durations use 60 Hz ticks. SE addresses channels 0–23, with −1 for a
group stop. A negative channel with a positive ID selects the first free
temporary slot from 16 through 23 at `0x1875D0`. If all are busy the VM
continues without taking another channel. Mode 2 loops. The extended unit-gain layout carries a half
float `0x3C00` (conversion at `0x1A9100` and `0x1355B0`). Looping sources
use Vorbis LOOPSTART and LOOPEND in decoded frames. End 0 or −1 selects
the end of the stream.

Music replacements use a spare client channel until the new decoder
publishes. The owner exchanges it with channel 1 and starts the outgoing
fade. At `0x1521D0` and `0x155480` the asynchronous stop selects only
voices already in the stopping state. CHAR_VOLUME uses the profile list
at `0x1F0294`. PARAM entry `_char_volume` contains one profile with zero
role bytes in this build.

Case 88 reads signed words at `0x1A9D60`. A negative selector targets
16–23, 0–23 names one slot and 1000 or greater matches the source ID
across all 24 slots. The intervening range has no target. The fade
defaults to zero and fast-forward forces zero. Case 89 instead reads
a signed byte at `0x1A9DD0` and a little-endian u32 at `0x1A92F0`.
The defaults are channel zero and 0xFFFFFFFF (any source). A negative
channel scans all 24 slots. A match requires active playback (`0x23A20`),
a clear loop flag (`0x1A9970`, copied from the mode-2 test at `0x151420`)
and the requested ID when specified (`0x153030`). Advancing stops only the matches.
A fading source keeps its ID until it stops or is replaced.

Case 91 scans only 0–15 for a negative channel. Both case 91 and
the music wait in case 83 consult `0x1523F0` and stop their active
targets during fast-forward. The adapter observes the mixer’s incoming
envelope, gain ramp and stop deadline separately. Decoder starvation
can hold the incoming envelope while the transport clock advances.

BGM mode 4 uses the single-play branch at `0x99FD0`, `0xA6CC0`
and `0x151420`. A looping replacement with option bytes 02 00 3C 01
uses `0x9A150` and `0x1519A0` to fade out the previous track over 60
ticks. The incoming fade retains its own duration.

### Clip levels

The second binary16 in an extended SE command defaults to zero at
`0x19077A`. The playback request passes it through `0x9A400` and
`0x151420` to the active source at offset 260. Negative values
(including BA00 and BC00) bypass the clip correction at `0x153984`.
The player retains this selector through save and restore.

Otherwise `0x15399A` reads an unsigned word in attribute 1 and a
signed byte in attribute 2. In audio banks the word is a level. The
shared PAK metadata exposes the same raw word as `luca_link` for
image consumers and the optional byte as `luca_attr2`. PARAM supplies
the voice override. The native factor is
`floor(level * 10^(steps / 80) + 0.5) / 32767`.
The worker at `0x27CA70` stores it at offset 580. The volume callback
at `0x155510` multiplies only for positive factors, so an absent or
zero level leaves the signal unchanged. CrySirror applies the factor
through the shared decoder and preserves the authored gain separately.
History combines each clip's factor with the speaker level and keeps
the dialogue and master groups live.

## SandStorm

Task registration at `0x2D7860` assigns the second name in `_task`.
The handler at `0x351880` calls `0x209A80` for the signed group, slot
and optional word, then reads a mode word. The supported request targets
group 0, slot 2 with the default word −1 and mode 2. It follows a load
of transparent image 65005. Clearing or replacing this slot retires its
children.

The setup at `0x3518C0` uses PARTS IDs 64000–64006. The motion helper
at `0x352560` converts periods to 60 Hz ticks. The copy helper at
`0x352730` offsets companions by whole image widths or heights.
The following rows give the eight independent motions in mode 2.

| PARTS ID | X period (ms) | Y period (ms) | Alpha | Tiles |
| --- | ---: | ---: | ---: | ---: |
| 64006 | 40000 | — | 255 | 2 |
| 64006 | 35000 | — | 255 | 2 |
| 64005 | 30000 | — | 255 | 2 |
| 64004 | 25000 | — | 255 | 2 |
| 64001 | 20000 | 20000 | 96 | 4 |
| 64000 | 15000 | 15000 | 96 | 4 |
| 64003 | — | 18000 | 64 | 2 |
| 64002 | 24000 | 16000 | 48 | 4 |

The shared layer service repeats each axis independently. These tracks run
during narration and do not hold a WAIT for finite effects.

## Scene table

The ordinary image table has eight groups of ten entries. INIT at
`0x193B70` accepts a single index or the group sentinel. The native
registration at `0x2D5430` includes white (65000), black (65001), red
(65002), gray (65004), transparent (65005) and off-white (65006).
Case 32 at `0x187780` passes the additional `_colorbg` entries to
`0xC0690`. With no dimensions supplied the fill covers the screen.
Chapter 8 loads 65100 from this table into (6, 0). FADE at `0x1940F0` and `0x1EA6D0` stores
immediate and timed alpha separately. `0x109640` applies the immediate
value before the timed motion. The reset branch at `0x116B50` releases
the layer once the motion finishes at zero.

DRAW at `0x194240` and `0x1EAC10` commits pending presentation. WAIT
and MESSAGE can flush changes without an explicit DRAW. The effect check at
`0x1E9290` visits active entries, so an outstanding layer fade can
outlast a screen transition. The adapter uses 60 ticks per second,
orders the opening by group and index, and delegates the default blend
to the shared screen transition. Exact native ordering and blend curves
still need a compositor comparison.

MOVE at `0x194CD0` and `0x1EB8F0` uses lane zero in the opening.
The position conversion at `0x1A8B30` scales the 1280-wide logical space
to 1920 and truncates toward zero. UVWH at `0x199EA0` instead uses
physical pixels. The MOVE commit at `0x109640` reaches `0x11E910`,
`0x11EAF0` and `0x2D63D0`. Mode 2 uses quadratic ease-out. Fast-forward
retains the duration for linear mode 10 and completes modes 0 and 2.
SCALE at `0x194750`,
`0x1EB460` and `0x120310` uses unit scale as its starting value.
Position, scale and opacity have independent tracks. The adapter centers
the virtual canvas before applying the CZ origin and script offsets.
The precise native pivot and interpolation remain unverified.

The extended SCALE layout with option bytes 0 and 1 stores the second
byte at offset 4008 of the picture. The commit at `0x109640` passes it
to `0x177EC0` to retain duration during fast-forward. The longer layout
with zero center and delay and curve 2 uses quadratic ease-out in
`0x178100`. Scale on both axes uses shared motion tracks.

MCFADE at `0x197280` stages a cycle. At `0x116B50` the opacity rises
linearly to the high byte at half the period, returns to the low byte
and holds during the pause. CUSTOMMOVE mode 3 at `0x2DAB30` chooses
each target offset as `(random % 4 - 2) / 1.25` and interpolates over
`2 + random % 8` ticks. Neither effect blocks dialogue.

At `0x199110` the low nibble of picture byte 135 and bit 3 of byte 136
select the MASK source. The live index reaches the renderer through
`0x109640` and `0x11BF80`. For coincident stills the adapter multiplies
the target alpha by the referenced alpha. FACE calls IMAGELOAD for
group 8, index 0 followed by the message-group commit at `0x1D6F00`.
EVSCROLL at `0x199FF0` changes only the slot flag and its saved bit.

### Screen effects

Secondary screen rows retain the logical BASE coordinates at 40 and 42
(`0x1984A0`), SIZE at 44 and 46 (`0x198550`) and signed MCROT period
at 52 (`0x196C40`). The adapter restarts the rotation clock on load.
PEND starts at rest and takes half a step to reach the first peak.
SCALECOSSIN uses the lower bound for cosine and the midpoint for sine.
A zero Y period leaves the second axis unchanged.


Effect 3, option 0 in `0x1E4CD0` uses the remaining transition time in
`0x111BE0`. The old picture occupies the right part of each 60-pixel
band. Width starts at `92 * (1 - progress) + 2` and falls by 0.8 per
band walking left from the offscreen band at x = 1920. The visible
width is truncated and clamped. For column x the shared hard mask uses
a threshold of `(84 + 10 * (x % 60) + 8 * floor(x / 60)) / 920`. The
1920 × 1 mask stretches vertically. Eight-bit quantization can move a
band edge by one pixel.

IMAGELOAD passes the optional plane byte through `0x192790` and
`0x1E9DD0`. At commit `0x109640` copies it into the active slot and
`0x116B50` indexes a screen transform with a stride of 4688 bytes.
The two rain entries on slot (0, 1) select plane 1.

The image loader at `0x103D60` calls two functions installed by
`0x2D4380`. At `0x2D6230` the sign of the count selects looping
(positive) or one-shot (negative) playback. At `0x2D60D0` the interval
is measured in 60 Hz ticks. Entry 25007 cycles through two images with
four ticks per image. Rain entries 25142 and 25172 cycle through 30
images with two ticks per image. The accumulator at `0x116B50` carries
fractional time and advances through all elapsed frames. These loops
continue during dialogue and do not block WAIT. At `0x2D6230`, entries
25203, 25218 and 25233 return −15. Each plays 15 consecutive OTHCG
frames on slot (0, 1) of plane zero, at two ticks per frame. The
end policy at `0x2D5390` returns −1 for these three bases. The update
at `0x116B50` removes them after tick 30 or on fast-forward. The first
two start with a MESSAGE flush. The third starts with a 30-tick WAIT.
The additive flash on a separate slot has its own clock.

ARC follows `0x1953C0`, `0x1EBC90` and `0x11F5C0`. For the forced
vertical half-turn, subtract the signed vertical radius times
`sin(π × tick / duration)` from the original Y. Restore the original
rectangle when the motion ends. When IMAGEUPDATE shares the same
DRAW, translate the resting rectangle by the old pivot minus the new
pivot and use the new crop dimensions.

ROT at `0x196220` preserves a full turn for `0x1ED460` and
`0x109640` even when the stored end angle wraps to zero. SCISSOR
at `0x197790` binds a screen plane through `0x1EE830` and `0x1EF6F0`.
The clip follows its translation at `0x13D9B0` and `0x13B540`.
MOVE on (−1, plane) applies the 1.5 coordinate scale. The player
groups each plane's pictures under a clipped parent before translating it.

DRAW effect 28 at `0x1E4CD0` uses `0x110440` to fade the previous
frame from full opacity to zero. WIPE replaces the current rule even
when no WAIT separates adjacent requests.
WIPE passes through `0x194240` and `0x1EB1E0` to effect 18.
At `0x1E4CD0` the previous scene is drawn through the rule by
`0x1146A0`. Mode 13 selects shader 6 at `0x267170`. The reverse
mask shader at `0x63F640` gives the old frame opacity
`clamp(3 × (1 − progress) − 2 × level, 0, 1)` for a normalized
mask sample. The upload at `0x28FBB0` uses a separate A8 texture
for the index plane and a 256-entry palette. The mask sampler at
`0x267170` binds the index plane without palette expansion. The shared mask uses this rule and a soft
edge of 128 levels, rounding the native half range up from 127.5.

BMODE 1 maps through `0x1988D0` and `0x109640` to blend mode 2.
The table at `0x453250` and setup at `0x25AC20` select source alpha
plus the unscaled destination. For CUSTOMMOVE mode 1 the callback at
`0x2DAD20` raises opacity to 200 over the supplied ticks (default 3),
holds for variable 8002 and falls to zero over variable 8001. Both
variables count milliseconds truncated to 60 Hz ticks.

Mode 2 goes through `0x2D9F60` to `0x2DAC60`. It starts after DRAW.
Each vertical target is a random integer from −2 to 1 for 2–9 ticks.
Use a pose offset so the MOVE track can continue to change X.

SEPIA_COLOR writes gain and two signed triples at VM offsets 9592,
9596 and 9600. DRAW passes them through `0x1E9D20`, `0x1E0DE0`
and `0x265120`. At `0x263570` the constants are divided by 255 and
the exponent receives a bias of one. The shader `texture_0_sepia_ps`
(FHD Win64 file offset `0x6DA440`) uses
luma weights (0.299, 0.587, 0.114), applies gain and offset before
the per-channel power, then mixes by amount / 255. The screen
target at `0x1991D0` covers scene groups below the dialogue.

TONECURVE at `0x19A250` selects a base table. Harmonia setup at
`0x2B6B00` uses the first 256 bytes of the 1280-byte PARTS entry
`トーンカーブ_dark_bg` for each supported curve. For byte x the output
is `floor(x^power * limit / 255^power)`. The table below lists the
common value before channel adjustment. Curve 10 halves red after truncation.

| ID | Power | Limit |
| --- | ---: | ---: |
| 1 | 0.9 | 255 |
| 10 | 10 | 28 |
| 11 | 1.5 | 64 |
| 12 | 1 | 96 |
| 13, 14 | 1 | 108 |
| 15 | 0.9 | 200 |

TONE at `0x1976B0` writes the three gains at picture offsets 112–117.
In the FHD lookup path `0x1EE540` stages them and `0x109D85` commits
them through `0x120E50`. Each input byte x maps to
`min(255, trunc(x * gain))` in its channel. Three ones release the
local table. While present it takes precedence over the PARTS table
at `0x1480D0` and `0x14D7C0`. The original curve ID survives either way.

COLORLEVEL at `0x19A070` can precede IMAGELOAD in the same DRAW.
With zero effective SEPIA and a nonzero packed COLORLEVEL field,
draw modes 4–7 select a color mix without a lookup. With SEPIA,
modes 21–24 allow `0x267170` to select the combined shader.
It truncates each source component times 255 to index that channel
when a table is present, mixes the result toward the COLORLEVEL
target by amount / 255, then computes luminance and applies SEPIA.
These operations preserve source alpha. The FHD Win64 shader file
offsets are `0x69DC40` for `texture_0_colorlevel_ps`, `0x6E9C40` for
`texture_0_tone_ps` and `0x6EF440` for `texture_0_tone_sepia_ps`.

QUAKE routes through `0x199780`, `0x1EC4C0` and `0x1413A0`. The
commit at `0x13D9B0` starts the signal at `0x150B50`. Modes 1 and 101
use the same sine with different skip tests at `0x14FD60`. Direction
zero starts upward and direction 2 starts rightward. The phase uses
whole 60 Hz ticks. Matching plane 0 and 1 commands share one transform.
An unpaired plane 0 command leaves the rain plane stationary.
The binary16 peak-to-peak distance is halved, held
for the supplied number of cycles, then attenuated over the supplied tail count (zero or two periods).
STOP at `0x196070` and `0x1ECDA0` addresses the screen or an ordinary
slot. The player only accepts an ordinary target without active tracks.

FULLQUAKE_ZOOM at `0x2D9AD0` passes the scale percentage, period,
repeat count twice and center to `0x178FC0`. In `0x178100` the counter
falls from the positive count to its negative. Scale peaks halfway
through each period and returns to unity. The player combines zoom and
displacement on a common parent, excluding the message window. The optional quake vibration remains disabled.
Explicit VIB_PLAY uses the first admitted controller. The config byte at
body offset 166 defaults to 2. Values 0 through 3 select zero, 40%, 70%
and full strength at `0x2761E0`. The adapter supplies equal 16-bit motor
levels as in the dual-motor branch at `0x57330`.

### Picture tasks

`task::SionaHorrorFlash` attaches to group 5, slot 0. The callback at
`0x352C60` sets the first deadline four seconds after activation.
At `0x352D00`, a random value v modulo 191 sets the white additive
pulse to 64 + v. The pulse at `0x353010` fades over 180 ms and the
next delay is 7500 ms plus a random value modulo 5000. SE 200050
alternates between slots 7 and 8 with delay `2 * (191 - v)` ms.
The adapter uses deterministic MT19937 streams for this task and
CUSTOMMOVE mode 3. The native seeds and stream sharing are unknown.

The fourth entry in `_task` selects `task::CollapseNoise`. The table
at `0x487878` dispatches initialization at `0x33F420`, updates at
`0x33F870` and drawing at `0x33FF00`. The draw callback submits two
groups of gray elements and a third group of black elements. The parameter
reader at `0x33F2B0` sets the counts below. Each black rectangle samples
its width and height independently. The upper bound in the native
remainder operation is exclusive.

| Mode | Gray group 1 | Gray group 2 | Black | Black side range |
| --- | ---: | ---: | ---: | --- |
| 0, 1 | 5 | 0 | 20 | 2–5 |
| 2 | 10 | 0 | 20 | 8–11 |
| 4 | 10 | 10 | 20 | 32–63 |
| 10 | 5 | 0 | 0 | — |

Chapter 7 also issues MCMOVE on slot (0, 0). Its path through `0x196650` and
`0x11F890` selects movement type 20 independently of the task.
The counter at `0x11EAF0` samples the offset before incrementing and
resets after the last tick. The task scales slot zero by
`1 + (364 + offset_y) / 11520` and jitters slot one. A negative group
in a density change retains the existing task slot. Clearing that slot
removes its lines and flecks.

The fifth entry, `task::SoftFilter`, selects the horizontal pass at
`0x353180` and `0x353210`. The two extra draws at `0x116150` use
opacity 100 and offsets of ±0.5 display pixels. The observed background
is scaled by two, so the copies use local offsets of ±0.25.

### EndRoll

Task 6 at `0x341B40` clears scene slots, starts music 100024 once
and holds the scenario. At `0x34201B` the task scales music by
0.6875 and normalizes against the default 0x1C00 initialized at
`0x5BEAC`. The player applies the ratio to the credit track while
leaving the user's music group intact. The initial white layer fades away over a
black background. The origin of the 59.94 Hz presentation clock follows
the start of playback. The timeline at `0x342840` and scroll callback
at `0x3430C0` use the following frame positions.

| Frame | Operation |
| --- | --- |
| 300 | Fade the white layer to transparent over 240 ticks. |
| 740 | Fade in OTHCG 25254 centered over 300 ticks and reduce the scale from 1.8 to 1. |
| 1652–7920 | Move the two 4936-pixel strips together over 10952 pixels. The first card follows after 68 pixels. |
| 7905 | Fade in the centered closing card over 195 ticks. |
| 8298 | Fade out the closing card over 150 ticks. |

The strip pair is 25256 and 25258 in Japanese, 25257 and 25259 for
a nonzero language index. The same test selects 25261 or 25262 for
the closing card. The task waits for the presentation and music, sets
variable 12001 to one and returns to the following WAIT.

## Resources

The PAK reader at `0xE6470` reads the header length, count, first ID and
sector size. Six-byte descriptors precede a four-byte-aligned name table
pointer and pairs of sector positions and byte lengths. Flag bit 0 adds
twelve bytes per entry before the names. `0xE6170` binds the zero-terminated
names. The initial profile accepts sectors of 4 or 2,048 bytes. Archive
metadata and image placement require distinct handling from payload bytes.

IMAGEUPDATE at `0x193630` and `0x1E9FF0` uses the base link read at
`0xCBF90`. Attribute 1 (two bytes) identifies the base image. The adapter
composites the patch at the difference of CZ origins using shared alpha
blending. Presentation case 30 preserves the two position components at
−32768 and the trailing word at 32767. Its final flag 1 requires a
live image ID. A preceding INIT resets the placement of an unconditional
update before DRAW. A crop or canvas change repositions the new pivot using
the current layer coordinates. Resizing during a pan is unsupported.
Attribute 3 (one byte) with value 3 marks a localized triplet.
Only a base name followed by the matching `_en` and `_zc` entries selects
a language variant. Explicitly addressed suffixed images remain independent.

The CZ header reader at `0x258C30` takes the absolute value of the signed
depth byte. For type 4 headers of 28 or 36 bytes, signed words at
16 and 18 give the origin. Width and height at 20 and 22 select the
visible portion of the stored surface. Words at 24 and 26 describe the
virtual canvas. The supported layouts use 32-bit pixels or an 8-bit plane with
a 256-entry four-channel palette. CZ0 stores raw pixels. The LZW block
directory at `0x145450` counts 16-bit codes for CZ1, CZ3 and CZ4, and
bytes for the tagged 15/18-bit CZ2 stream. `0x145770` indexes the start of
earlier output spans and appends the following byte. The inverse filter at
`0x25A6D0` combines CZ4 color and alpha planes and restores row differences
independently in three bands for CZ3 and CZ4.

### FHD dialogue fonts

Win64 `0xE8940` sets up the font archives. Under `files`, the Japanese
and English bank uses `font_win32_1920/FONT__INFO.PAK` with entries such
as `info40`. The Simplified Chinese bank uses
`fontzc_win32_1920/FONTZC__INFO.PAK` with entries such as `zc_info40`
and IDs based at 1000. At `0xED200` the corresponding CZ texture ID is
the INFO ID plus `100 * (style + 1)`. The menu at `0x2EDE36` binds
Japanese and English to configuration offset 56. Its styles in order
are GOTHIC1, GOTHIC2, GOTHIC3, MINCHO and MODERN. At `0x2EE03D`
Simplified Chinese binds to offset 60 and offers GOTHIC1, GOTHIC2
and MINCHO. Both default to zero at `0x5BE30`. The configuration
writer reads them at `0x90076` and `0x9012A`. The style changes reach
`0xED200` at `0x44E90` and `0x44FF3`. The adapter registers three strikes per style.
Ordinary dialogue uses 40, history uses 35 and full pages use 46
or 44 according to the active language.

At `0xEDA90` four little-endian u16 values give pixel size N, pitch N+1,
100 columns and the cell count including index zero. Each cell has a
three-byte metric record. The second byte is a signed advance. Zero
selects N and positive values are capped at `N + (4*N + 17)/35` with
integer division. The third byte is a signed vertical offset. The first
byte's role remains unknown. A 65536-entry u16 map follows, indexed by
UTF-16 code unit. Zero indicates a missing glyph. U+FF0D can use U+2212
when absent. The loader leaves a further 128 KiB uninterpreted.

The texture coordinates at `0xEDE20` and drawing at `0x171BA0` use the
cell index modulo and divided by 100, multiplied by the pitch. The
indexed CZ2 surface has a padded width aligned to 64 pixels. Only the
N by N cell contributes alpha. Spaces advance without ink. At
`0xF6EC0` the ASCII space advances by `9*N/33` in English and `15*N/35`
otherwise. The ideographic space advances by N. The adapter exports
these metrics to the shared fixed-size font service. Save files carry
script locations, so a load resolves text and faces in the active language.

## Background movies

MOVIE uses a foreground wait. The worker resolves a named MVT in
BGMOVIE and prepares the selected end image before playback. The owner
plays once, publishes the surface after the first decoded frame and
releases the handle before advancing. The named task at `0x8B8C0`
uses black (65001) for an omitted or zero end image. The remaining
options accept the default −1 word followed by a zero word and two
zero audio IDs.

An IMAGELOAD may target the image bank `BGMOVIE.PAK`. The MVT branch at
`0x28C470` reads little-endian visible width and height at offsets 4 and 6
and destination dimensions at 8 and 10. The supported layout has zero
placement words at 12–19 and a word at 20 retained as a native parameter.
Flags begin at 22. This profile requires the auxiliary stream length at 26
to be zero. A 32-bit length at 30 covers the WebM bytes from offset 34.

The first flag reaches the playback restart branch at `0x58DC0` via
`0x580A0` and `0x58940`. The second selects the picture layout at
`0x598A0`. Mode 1 halves the sampled width. The embedded shaders at
`0x89ACEC` and `0x8A0790` use normalized studio-range BT.709. Mode 1
takes RGB from the right half and alpha from the converted red component
of the left half. The adapter rejects other packed layouts in this profile.

## Gallery mapping

At `0x1E5D0`, PARAM entry 990 (`_cggallery`) supplies page selectors,
NUL-terminated wide labels, variation lists and image bank ranges. A
negative signed selector indexes the variation list by its bitwise
complement. Preview lookup at `0x1EB60` walks variations in stored order.
Each range starts with a u32 first image and a u16 count. Signed words
then map images to zero-based flags, with −1 meaning no flag. The engine
installs the value plus one as image attribute 2 at runtime.

IMAGELOAD (`0x192790`), IMAGEUPDATE (`0x1E9FF0` via `0x76C50`) and
SETCGFLAG (`0x156B20`) consume variable 30022. A nonzero value suppresses
the next unlock and is then cleared. Updates resolve attribute 0 first,
which is absent from this edition's image banks. The player changes a
mapped bit only on successful event completion. The explicit SETCGFLAG
diagnostic remains distinct from the system bitmap.

The FHD gallery has one chapter with 23 selectors covering 73 variations.
The separate image-to-bit table covers 90 IDs, including images outside
those selectors. The host counts the listed variations for its percentage.
Both new and imported profiles map image IDs to bits on command
completion. Opening the gallery reads those bits without altering them.

The grid at `0x6BAF0` uses three columns and two rows, starting at
(89, 225) with steps of (594, 358). The SYSCG2 names
`cggallery_ch01_001` through `cggallery_ch01_023` follow selector order.
Crop the stored 560-pixel width to 554 and keep all 312 rows.
SYSCG supplies the background, 568 × 326 cursor frames, language-specific
completion label and `ext_pt` digit and arrow atlas. Selection opens the
first unlocked variation in EVENTCG. Linked variations use the same base
and keyed patch composition as IMAGEUPDATE. No script event completes
while the browser owns input.

## Native system and story files

The writer at `0x279010` produces `dataNNN.dat` and `dataNNN.info`.
The reader at `0x277820` also checks for a nonempty `.thm` on ordinary
slots. The system uses index 0 and voice collection uses index 255.
Integer fields below are little-endian.

At `0x1DB6D0` the two latest-save searches call `0x1DE8C0` with inclusive
upper bounds 120 and 121. In save mode 2, `0x1DC3C0` calls `0x1DCDB0` with
index 121. In load mode 3, `0x1C1900` selects the same index for
`0x1DDDC0`. The record's number at offset 52 supplies the filename suffix.
The quick slot therefore uses `data121.dat`, `data121.thm` and
`data121.info`. The adapter limits ordinary writes to 001–120. Replacing
an ordinary or quick slot requires confirmation of a readable preview.
The worker rechecks the three file revisions under a per-slot lease
when available and publishes metadata last. Storage commits each file
independently. The separately initialized index 122 has no assigned write
action here.

* The data header contains `SAVEDATA`, a zero byte and the seed-zero
  XXH64 of the remaining bytes. System data is uncompressed. A story
  slot carries a complete word-packed LUCA LZW file. The writer at
  `0x145E20` emits a little-endian u16 per phrase. The dictionary at
  `0x146700` holds 65,534 nodes including its root and 256 literals.
  The first extension uses code 257. On exhausting the dictionary,
  the writer closes the block and retries the unconsumed byte against
  a new dictionary. Each directory pair counts encoded words and
  decoded bytes. Repacking preserves the entire decoded stream.
* `0x2D4380` overrides the default thumbnail dimensions with 368 × 208.
  `0x1DE4A0` and `0x24E130` use a 24-bit bitmap. `0x1DFF10` allocates
  the uncompressed RGB size plus 1024 bytes, and `0x251D80` emits a
  non-interlaced RGB8 PNG. The normal writer at `0x1DEF20` passes the
  resulting buffer to `0x279010`. The host verifies the dimensions,
  color profile and complete stream through IEND before publication.
* The selector at `0x1C1900` uses four columns and three rows with
  a 388 × 228 pitch. PARTS supplies the load background, blank slot,
  broken-data image and cursor. Each 372 × 212 frame has four extra
  padding pixels in storage. The host shows the selected metadata
  above the grid and keeps invalid cells separate from empty ones.
* Metadata starts with a u64 checksum, u32 version 3600 and u16 language
  count 3. The checksum covers everything after the count. The game name
  and three title/description pairs use u16 byte lengths. Local time
  occupies six u16 fields from year through second and u32 milliseconds.
  The buffers at `0x277760` and `0x2776F0` give the game name, title
  and description capacities of 128, 128 and 1024 bytes. The FHD writer
  writes each capacity followed by the entire field. System metadata
  uses the Japanese and English labels from `0x1DCDB0` and the fallback
  at `0x1791A0` supplies the English label for the third language.
* The system routines at `0x156DF0` and `0x1583A0` serialize sized
  variable areas, gallery and music bits, then a u16 script count.
  Each NUL-terminated script name precedes four length-prefixed bitmaps.
  The installed `_varnum` and `_arflag` records constrain their sizes.
  At `0x185DB0` the high two bits select the bank and the low fourteen
  select a bit, least significant first. Only a point on a completed
  record updates its bank. A later event may inherit that point for
  diagnostics without updating the bit again.
* Initialization at `0x156850` clears the system, gallery and music
  flags and builds the read banks from `_arflag`. The default name
  vectors at `0x2D6660` populate element zero. The system writer visits
  the second vector first for each language. This yields UTF-16LE
  `monia`, `Har` and four empty strings with byte-sized byte counts.
  The named task reader at `0x15BC60` stops at size zero. A new host
  profile writes the empty list and the trailing zero word.
* The client worker preserves the original file layout. It changes
  variables 12001 through 12013, read points, gallery bits, music bits indexed from
  100001 and the checksum. The two 6000-byte arrays, per-language names,
  extra flags and named task payloads remain opaque.
* The scenario chunk at `0x17D9A0` begins with a u16 end offset and
  version byte 3. Ten variable buffers from `0x102100` and localized
  string references precede the u16 script ID and u24 byte PC. The
  saved PC addresses the instruction to fetch. The next word is the
  current read point. The reader at `0x1823A0` assigns it to both point
  fields and initializes both byte PCs from the same saved address.

### Trilingual story records

The FHD variable reader at `0x101830` and bit extractor at `0x102E30`
map the disk buffers to the following IDs. The two word banks retain
their low sixteen bits. Bit numbering is least significant first.

| Variable IDs | Native representation |
| --- | --- |
| 1 | Bit zero of the sixth buffer |
| 8001–8002 | Two words in the second buffer |
| 26001–26041 | Six packed bytes in the eighth buffer |
| 28001 | One byte in the ninth buffer |
| 30001–30032 | Thirty-two words in the last buffer |

The string count includes the reserved zeroth entry. Three rows of three
u16 string IDs follow. System bits and host queries are separate. At
`0x187780` cases 17 and 22 push the caller ID, signed label, next PC,
build value and archive tag. The disk layout reserves eight 19-byte
entries followed by an i16 depth. The reader ignores stale entries past
that depth. Cases 20 and 23 share the return path. The adapter rejects
negative host callback labels when preparing an isolated scenario.

Initialization at `0x1EFBA0` reads the language count at the head of
`_build_time` followed by one u32 per script. The second identifier is
the full eight-byte PAK attribute 10 read through `0xCBF90`. Native code
can try a label lookup at `0x187420` on a changed build. CrySirror
requires matching identifiers and valid instruction boundaries for each
saved PC, including active callers in both history rings.

The two sparse scene tables store up to eight plane prefixes of 96 bytes
with indices below 32 and up to 90 picture prefixes of 140 bytes indexed
by group and slot. The corresponding in-memory strides are 116 and 176.
IMAGELOAD at `0x192790` and IMAGEUPDATE at `0x193630` place the image ID
at byte 76 of a picture row. Zero indicates an empty slot. The inspector
excludes generated colors starting at 65000 from archive lookups.
The music index is relative to 100000 with zero for silence. A mode and
binary16 gain follow. At `0x17D9A0` the writer tests sixteen SE records
spaced 176 bytes apart starting at scenario offset 3088. The count
extends through the last populated channel, including empty positions.
Slots 16–23 and exact sample cursors have no fields in this record.
Each row has a u24 ID followed by two mode and binary16 value pairs.
The second pair comes from offsets 152 and 156 in the in-memory
record populated by `0x9A400`. The next three bytes hold the window
index, packed flags and message mode. Each of up to sixteen caption rows
pairs a u24 script string offset with a u16 point. A caption must resolve
to a MESSAGE or LOG_BEGIN operand. No host pointer is serialized.

The primary record ends with the task table described below. The disk
writer at `0x1DCDB0` appends two newest-first rings. The first writer
at `0x1FD320` uses a u16 count up to 30 and emits a second zero word
only for the empty case. The second at `0x1FC750` uses a single u16 count
up to 500. Each nested record starts with its own inclusive size.
The load path at `0x1DBAD0` calls `0x1FD5A0` and `0x1FC970` in that
order before dispatching remaining bytes to native task handlers.
Repacking retains those bytes. No presentation state is published by
the script preparation step.

### FHD picture task records

The Win64 registration routine at `0x2D7860` links six tasks. The
writer at `0x17D9A0` writes a u16 count followed by one scenario bit
and four bits per task, least significant bit first. In the supported
states only the activation bit of a single task can be set. Bits 5, 9,
13 and 17 select SandStorm, SionaHorrorFlash, CollapseNoise and SoftFilter
respectively. The record aligns to
a byte boundary before the task bodies. The body order follows SCRIPT
entry 18 through `0x17CC50`. It matches the registration order here.

| Offset from count | Task | Attachment | Private payload |
| --- | --- | --- | --- |
| 6 | AllOut | None | Empty |
| 8 | SandStorm | Group 0, slot 2 | Empty |
| 14 | SionaHorrorFlash | Group 5, slot 0 | Empty |
| 20 | CollapseNoise | Group 0, slot 2 or 3 | Signed density byte at 26 |
| 27 | SoftFilter | Group 0, slot 0 | Empty |
| 33 | EndRoll | None | Empty |

The attachment flag at task offset 3522 controls whether a signed
group byte, slot byte and word precede the u16 payload length. The
handler at `0x209A80` converts a script word of −1 to the unset sentinel.
`0x1815C0` writes −2 for an unset word. An unused slot byte can also
be 0xCC through the branch at `0x18167C`. The reader at `0x184FF7`
checks the image owner before activating the task. SandStorm and
CollapseNoise attach to transparent fill 65005. SionaHorrorFlash
attaches to still 25251 at unit scale and SoftFilter to background 2
at double scale. The adapter rejects unsupported active tasks, missing
or mismatched parents, unknown payloads and trailing extensions.
Earlier CrySirror slots with a three-byte empty table remain readable.

The save and load callbacks at virtual offsets 384 and 392 are empty
for SandStorm, SionaHorrorFlash (vtable `0x488AE8`) and SoftFilter
(`0x488D80`). The installed script uses SandStorm mode 2 and the
horizontal SoftFilter pass. The player restores the filter copies on
the new owner texture. It restarts the four-second lightning delay
and prepares SE 200050 on the worker, sharing the encoded source with
a restored thunder channel when available. The source counts against
the restore audio budget. At `0x9A400` a positive gain survives even
above unity. The player accepts this boost on one-shot SE 200050 in
slots 7 and 8 up to the maximum from `0x352D00` and its binary16
round trip. The exit handler at `0x353090` stops both thunder channels.

CollapseNoise at
`0x340250` and `0x340270` writes and reads a single byte, including
when idle. Supported active modes are 1, 2 and 4 on slot 2 and 10 on
slot 3. Neither effect stores a particle timer. The player restarts
the effect on its restored parent and recreates its child layers.
The 35-byte task table also belongs to newly captured history frames.

### Restoring an ordinary message

The sparse screen table at `0x17D9A0` starts with a byte count and a
byte stride of 96. Each record starts with its screen index. The active
flag at offset 96 of the 116-byte runtime entry stays in memory. The
reader at `0x1823A0` restores the prefix. The origin and reset routines
at `0x1AC700` and `0x1AC7F0` establish the following layout.

| Screen offset | Field used for static restore |
| --- | --- |
| 36, 38 | Signed logical X and Y words from MOVE at `0x194CD0`, multiplied by 1.5 and truncated toward zero |
| 50 | Opacity, 255 |
| 60–66 | Four u16 SCISSOR coordinates in display pixels, written at `0x197790` |
| 68, 72 | X and Y scale as f32, both one |
| 88, 90 | Reset flag 0x10 and binary16 unity |
| 94 | SEPIA strength at `0x1991D0` |

Screen zero applies a luminance filter to the composed scene below the
dialogue. Screens 1 through 3 carry a clip and translation. At
`0x10FAF0` a nonzero plane strength overrides the local SEPIA amount
on each attached picture. Clearing the plane strength reveals the
local amount again, including on pictures already on screen. Each
child stores only its local value. The reader rejects orphaned children.

Rain is a special use of plane 1. For image 25142 or 25172 at (0, 1),
byte 123 selects the shake target without a SCISSOR record. The
picture ID at byte 76 remains the sequence base. The current frame
and elapsed accumulator sit at offsets 4770 and 4780 in the display
object updated by `0x116B50`, outside the saved picture prefix.
The adapter reconstructs the frame set from the base and starts its
clock at frame zero. No texture index or mask channel enters the file.

After the selection list and five bytes of state, `0x1823A0` restores
three RGB triples at VM offsets 9592, 9596 and 9600. Gain is unsigned.
Offsets and exponent adjustments use signed bytes. Title setup at
`0x2D4380` and reset at `0x17AA80` give the initial nine bytes
`B8 C8 C6 40 14 06 00 00 00`. Keep all nine even when the strength is zero.

The Win64 reset at `0x17D420` and IMAGELOAD at `0x192790` establish
these offsets in the 140-byte serialized prefix. The last 36 bytes of
the in-memory entry are outside this record.

| Offset | Saved picture field |
| --- | --- |
| 0–23 | First motion channel. Type 1 for MCMOVE, 8 for MCFADE |
| 24–47 | Second motion channel, required to be empty |
| 48, 60 | Logical X and Y as f32, before display conversion |
| 52, 56, 64, 68 | Additional displacement channels, zero for this profile |
| 72–75 | COLORLEVEL RGB target and amount at `0x19A070` |
| 76 | u16 image ID |
| 84, 88 | Signed CUSTOMMOVE mode word and 32-bit argument |
| 92 | Signed priority word |
| 94–100 | Four u16 UVWH fields at `0x199EA0`, all zero or (0, 0, 1920, height) for a cropped fill |
| 104, 108 | X and Y scale as f32, reset to one |
| 112–117 | Three finite, nonnegative binary16 TONE gains, kept as original bits |
| 118, 120 | Binary16 saturation and contrast adjustments |
| 122 | Opacity byte |
| 123 | Screen index, zero for direct placement |
| 125 | Local SEPIA strength |
| 134 | BMODE at `0x1988D0` in the upper three bits, 0 normal or 0x20 additive. Low five option bits must be zero |
| 135 | Low nibble stores the MASK source index, 15 for none |
| 136 | Inversion, visibility, scroll permission and mask enable in bits 0–3 |
| 137 | PARTS curve index at `0x19A250`, zero for none |

The first channel holds the type and duration at offsets 8 and 10 as
u16 values. MCMOVE at `0x196650` writes logical X and Y floats at 0
and 4 and mode at 12. The supported vertical cycle has X and mode zero.
MCARC uses type 3, radii at 0 and 4, angles at 12 and 16 and a pause
word at 20. MCSHAKE uses type 7 plus sixteen times the waveform, with
amplitude at 0 and 4, count at 12 and pause at 16. RASTER uses type 11
with mode at 0, half wavelength at 10, power at 12 and period at 16.
MCFADE at `0x197280` writes the pause at 0 and low and high opacity at
12 and 16 as integer-valued floats. The adapter stores the base anchor,
scale and opacity independently of the current sample. It starts the
cycle again at tick zero, including the scale linked to CollapseNoise.

CUSTOMMOVE case 66 stores the argument separately from the mode
written by `0x2D9F60`. The restore path at `0x1F8856` compares the
two fields and installs the matching callback. The supported drifts
use zero for the argument and leave the first 48 bytes empty. Mode 2
keeps the destination of the independent pan. Mode 3 keeps the initial
rectangle before random displacement. The timer and random stream restart
on load. The mode 1 requests in this script include a reset flag. The
call to `0x17D420` at `0x192587` clears the native row, so the temporary
flash contributes no picture to history even while visible.

### Creating a story slot

The adapter writes a version 3 frame at an ordinary MESSAGE wait.
It preserves the pending instruction and stores the script image word
before language selection. For a still image the scene rectangle origin
plus the pivot gives the display anchor. Subtract (960, 540) and divide
by 1.5 to obtain the logical offsets at bytes 48 and 60. The writer
checks that the normal placement rule reproduces the display anchor.
It uses the reset values at `0x17D420` for unused picture fields.
The current frame includes the sparse screen parents, palette and task
table. It has no selection. Inactive return rows are zero.

For metadata the adapter resolves the three IDs in string variable 1
against the `0x1D` records of `_varstr`. It joins the page's MESSAGE
rows in script order for each language and truncates descriptions at
a UTF-8 boundary with space for the terminator. The host captures picture
groups 0 through 7 over black. Shared image services scale the result
to the native thumbnail size and encode RGB8.

At `0x187780`, opcode 18h buffers the first pending JUMPPOINT. Each
Harmonia FHD chapter places one at byte PC 48. Its record holds the
previous distance. The next completed page commits the buffered state
to the 30-entry ring via `0x1FD160`. The disk writer at `0x1FD320` also
includes a pending marker before that page. The adapter keeps the same
newest-first order for both states. A new marker resets the page count.
Version 3 stores the distance at bytes 128–129 and the pending byte at
130, corresponding to scenario offsets 9448 and 9478. The first completed
page after a marker has distance zero. Acknowledgment increments the
count and clears the pending flag. Unchanged imported records retain
their original bytes.

The second ring follows the 500-record capacity at `0x1FBDE0`. Imported
records keep their original bytes independently of text review. A new
supported page stores its variables, callers, caption references, pictures
and audio at acknowledgment. When the imported head already matches the
held page's location, cursor and caption references, acknowledging that complete
page keeps the existing record. Unsupported new pages age out old records
without synthesizing historical task state.

DRAW publishes the destination layers before the shared compositor
finishes a wipe or crossfade. A click during that interval captures the
destination for history without interrupting the compositor. Ordinary
MOVE and FADE set the target position and opacity at `0x194CD0` and
`0x1940F0`. FADE with reset clears the row. DRAW at `0x194240` copies
the scale targets at 148 and 152 to 104 and 108. The history writer
uses those targets, ignoring the temporary quake or zoom parent. A slot
thumbnail still waits for the transition and picture motion to settle.

### Restoring a story slot

The player binds a fresh wait only at a saved MESSAGE byte PC. It compares
caption addresses against that instruction so a repeated string on another
line remains distinct. It retains earlier unfinished lines on the same page.
For a split line the adapter writes one caption offset pointing to the
voiced control 5 MESSAGE. The pending PC points to its empty control 11
finish. All three strings at the finish must be empty, the voice must
be zero and the trailing u32 must match the start. The installed FHD
scripts use four intervening sequences. Each pair below gives the opcode
in hex and its operand length in bytes after line and point fields.

| Cue | Sequence |
| --- | --- |
| Pose change | `48/2 38/4 4A/2` |
| Fades and zoom | `3E/3 3E/10 88/14` |
| Zoom and fades | `88/14 3E/3 3E/10` |
| Shake and draw | `6A/10 4A/0` |

The loader verifies the path between the two record boundaries. It
prepares the voice and localized text from the first record but issues
only the finish receipt. The intervening commands have already affected
the saved scene. This mapping describes CrySirror's write policy.
Native Windows save interoperability still needs confirmation.

Review uses the second ring in chronological order. The current wait
enters review only after acknowledgment. A completed split line contributes
a single page and one replay clip.

The native log jump at `0x1FDAD0` checks the first packed MESSAGE flag
and variable 26008 on the selected record. The five flags starting at
scenario offset 2884 are packed low bit first. Earlier CrySirror slots
with a zero flag byte still require a matching completed MESSAGE PC
or a verified split finish. Page completion clears 26008 and 26001
after capture. The log binds each visible row to its own record,
including repeated visits to the same instruction. Hidden rows still
count toward the distance traversed by `0x1FDE60`.

On confirmation a worker consumes the target and newer records from
a private copy, removing checkpoints as it crosses chapter boundaries.
The adapter supports the single pending marker used here. It passes the
selected state and older records through the ordinary restore path
in memory. The selected page returns to the log on acknowledgment.
Review layers retire with the old scene only on a successful commit.

Presentation case 81 stores the BGM index and mode at runtime offsets
2912 and 2916. The normal mode defaults to 2. The player restarts mode 2
with the source loop range and mode 4 as a single play. It restores SE
modes 0 and 2 on the serialized channels. It restarts the held voice
from VOICE.PAK. These restart and history policies describe the adapter.
Sample-accurate resume and the original menu's transition timing remain
unverified.

The runtime owns the replacement under ADR 0099. The stage submits
retirement and installation in a single layer batch. The mixer stages
a complete channel set, including an empty set for silence.
`PreparedAudioChannels::from_replacement` records channel ownership
without starting playback or fabricating a preparation ticket.
