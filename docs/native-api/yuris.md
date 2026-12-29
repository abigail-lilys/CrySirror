# YU-RIS / ERIS loose-source contracts

Profiles: Firstia ERIS 0.92 loose authoring layout, the ERIS β4 loose
authoring layout, and compiled `ysbin` projects (see the last section).
Runtime claims are scoped to the evidence matrix.
The instruction identity is the uppercased macro name (or a bare-text
dialogue line). Program counters are bounded indices into source
statements, excluding labels/comments, not original executable byte
addresses. The ERIS adapter does not execute arbitrary YST libraries;
compiled programs are lowered as described in the last section. The denominator of all ERIS operations is unknown.

| Input | Accepted form | CrySirror service / completion | Open |
| --- | --- | --- | --- |
| System entry | `SYSTEM_START` selects `GO[#=es.ERIS]` (β4) or `GOSUB[#=es.ERISMAIN]` (0.92), then `SCENARIO_START` | Bounded CP932 source worker publishes indexed scenario to owner; nested .txt files remain under the source root | General boot and library calls |
| Title | β4 design group and `TITLE(@L(n),-1)`; 0.92 `BTNDEF`/off-and-over images, authored `TITLE.STARTLABEL` and `TITLE.BGM` | Shared images/layers and input; β4 Start returns authored value to local, 0.92 Start selects its authored label from the fresh menu, End halts | Native load/options/hotkeys, timeout, pre-existing original persistent state |
| Branch | `GO(label)`, equality `GO.IF(@L(n)==integer,label)`, `GO.TITLE` | Resolve authored label before moving program counter | Other condition and return forms; native title reset semantics |
| Select | `SEL.GO(labels…)` then `SEL(text…)`; 0.92 basic `SEL.E` existence masks with literals or initial globals, and `AUTOCRP` with prompt terminator | Validated equal counts, shared button image/text, advance to selected source label; absent choices are not admitted | General dynamic state, timed, image, scrolling, hover or return-value forms |
| Dialogue | Simple text, one line per page | Shared text layer and next input edge | Full ERIS text-window, inline syntax, layout, backlog and animation parity |
| Background/effects | `BG`, zero `BG.CMXYZ`, `FOUT`, `FIN` | Scoped loose image, shared transition and masks, logical wait | Color/wait subselectors, 3D background depth and exact mask/timing parity not measured |
| Time/end | Bounded `WA`, `END` | Simulation clock, allowed advance edge, host halt | Complete input-skip policy |
| Audio | 0.92 title music and basic BGM/SE; β4 BGM, SE, EBGM, ESE, E2BGM, E2SE, SBGM, SSE, S2BGM, S2SE, their slots 1–4 and bounded volume/fade/loop/stop forms | Literal `$T(38,n)` directories for supported β4 banks, scoped Ogg/WAV to shared channel admission, release and stop | Track definitions, VO, asynchronous end waits, original mixer and exact timing |
| Save | Stable title, choice and text waits | Framework snapshot; reload verifies matching CP932 source before owner restore | Original save UI, physical slot bytes, effect/transient/audio restore parity |

In the β4 profile, the original background macro’s second argument is Z
depth. The stock startup logo’s depth 200 is shown flat, not as projected
equivalence. The 0.92 macro instead uses positional fade time and rule
number for its second and third operands. Transition number 0 uses a
crossfade even when its definition includes the β4.8 placeholder image.

Source evidence: [vendor manual](https://yu-ris.net/manual/manual.html) and
loose scripts in the packages listed in the
release matrix. No third-party
script bodies or data are redistributed.

## Compiled `ysbin` projects

Adapter `yuris-yst` with `config.compiled = "ysbin"`. The launcher selects it
when `ysbin/yst_list.ybn` parses as a script index, either loose, inside a
root-level or `pac/` `.ypf`, or inside a YPF appended to a root-level executable
(`yuris/ypf-exe`, located by the 16-byte aligned `YSER` block in the PE
overlay). Packages mount at the asset root in shadowing order: the
executable package, other `.ypf` files, then `update1.ypf`–`update9.ypf`
as loaded by 0.466 and later engines. `ysbin/yscfg.ybn` supplies the screen
size and is required. Compiled scripts are lowered to the same YST
statements as loose sources, so command semantics stay in the shared YST
runtime. Execution enters at `SYSTEM_START` when present, otherwise at the
first compiled script.

For YPF and executable YPF mounts, an exact path wins. Failing that, the
reader accepts a unique ASCII case-insensitive match. The 0.238 scripts
supply mixed-case image and sound names for lowercase directory entries.
Two entries differing only in case keep their original names and have no
ambiguous alias. This lookup leaves the host filesystem and save paths alone.

### Early beta-2

The CLOCKUP trial of *Kaketa Tsuki wa Modoranai* carries version 220 in
both `yst.ybn` and the YSTB headers. Its executable registers 76 command
names at 0x43215c. The 117 compiled scripts exercise 61 ordinals in the
decoder. This count says nothing about execution of unvisited branches.

- `YSCF0001` carries dimensions at 0x14. The one-based source list includes
  macro files without a YSTB. The untagged YSL index uses byte offsets
  and 32-byte labels. YSV holds sparse IDs and typed array initializers.
- Inline arguments occupy 16 bytes and point to CP932 postfix expressions.
  At 0x4290dc, `RETURNCODE` consumes a complete descriptor with a line
  ordinal. In manual mode the task clears its completed line on wake
  (0x404179 and 0x4381f4). A hidden resize source leaves the destination
  visibility unchanged (0x41a764 and 0x41b650).
- The 0.220 scheduler at 0x403ee0 visits each priority once per engine
  frame. When a lower-priority task resumes a parked higher-priority task,
  the latter must wait for the next engine frame. Two host ticks can map
  to the same engine frame and must not consume two dialogue lines.
- `SAVE` replaces one numbered block at a time in a sequential YSSD file
  (0x4291a0 and 0x4299d8). `LOAD` checks the revision (0x4264d4). The
  block stream carries raw values and padded BGR thumbnails. Task positions
  use a CrySirror record. Retail save interchange remains unverified.
- PRODUCT (early dispatcher 0x42e698; slots COM, LET, PINT..PINT8, PSTR):
  2000–2002 open the program's own property dialogs `IDD_OPT1/2/3_DIALOG`
  (0x42f1d4, 0x42f584, 0x42f9a0) as shared UI over the array named by
  PINT: OPT1 checkboxes ↔ elements 321/322/323/324/644, OPT2 trackbars
  0–200 ↔ 641/642 (readouts `%3d `, `50·n+500` as `%4d `) and the font
  radio ↔ 643, OPT3 checkboxes ↔ 961–963 and trackbars 0–256 ↔ 964–966,
  with live volume commands to sound layers BGM.1–2, SE.11–22 and VO.1–8
  (unchecked groups are muted; Cancel restores the opening positions).
  OK writes the elements, Cancel or Escape leaves them. Layouts follow the
  dialog templates at 1.5 px per dialog unit. 50 writes the 800×600 frame
  as the program's bottom-up 24-bit BMP into the save namespace (bfSize
  holds 'M' and uninitialized bytes there, zero here); 99991 copies the
  selected pad's button bits to PINT(1..16) (CrySirror's normalized
  button order); 99994 selects pad PINT (0–15); 99993 stores "\\";
  99992 and 99995–100001 synthesize Ctrl+V, Up, Down, Left, Right, Ctrl+Z,
  Ctrl+Y and Enter as key presses to the game itself. Without PINT the
  program reuses the last referenced variable; that case fails visibly.
- External program launches are outside the verified path. No guest
  program runs on the host.

The [publisher history](https://yu-ris.net/history/index_b2.html) records
256-character labels in 0.224 and `WINDOW` / `WINDOWINFO MINIMIZE` in 0.225.
The experimental 225 reader assumes a 256-byte label field, the early
descriptors and the later stock placement of `MINIMIZE` before `CLOSEMODE`.
Only a synthetic script tests that combination. No original 225 script or
save has confirmed the binary layout.

### Compact 0.238 index

The *Inakoi! Fan Disc* disc has version 238 in the YPF, YSTL, YSCM and
YSTB headers. The six YPF directories use four-byte record trailers and
contain 9,340 entries altogether. The YSTL list ends each record at FILETIME.
Its 255 source names include seven macro files without an instruction stream.
The reader keeps their source indices. The 248 compiled scripts lower to
84,261 statements using the supplied 85-command YSCM table.

The system table has 530 populated slots. Before binding, the reader checks
the type and dimensions of every slot against the 0.255 layout without the
two drop-file entries, the two aggregate pad arrays or the pad key codes.
For example the original string dispatch at 0x412e54 uses slots 34 and 38
for the string argument and return arrays and 60 for character conversion.

In 0.238, the SIZE handler at 0x41ad98 clamps the source corners to the
image. The resampler at 0x41bd88 replaces destination pixel buffers and
dimensions while preserving its visibility and Z. ERIS draws a hidden
source into a visible background with SIZE and then flattens the set
with COPY2. Inheriting visibility from the source drops that background.
The 0.220 and 0.238 SWAP handlers (0x42202c and 0x422d4c) exchange the
names and the X, Y and Z fields. In the name-indexed adapter the layer
contents therefore exchange places while each slot retains its position
and depth. This keeps the new scene above the opaque old buffer at the
end of a dissolve.
For early profiles, visible image jobs in window 0 share a bounded
completion wait before publication. A moving background can replace its
graph every tick, so publishing an empty group until a future tick can
leave the image invisible throughout the effect. Hidden staging sets
can finish asynchronously.

Both early engines allocate an inverted mask on the first text draw to
a blank canvas. RECTPAINT fills that mask from the high byte of SET
(0x4213a4 in 0.220 and 0x421fc8 in 0.238). The adapter stores the
corresponding alpha with its text bitmap. Sibling references in CG paths
resolve inside the client asset root before the image and model probes.

Compiled MOVIE and MOVIE2 use client-local media slots 0 and 1. The
full-screen compositing layer has a separate ID.

### Later compiled layouts

| Container | Accepted form | Source of the contract |
| --- | --- | --- |
| YSTB layout | 0.238 and 0.255–0.299: 32-byte header (command size, expression size, expression offset = 32 + command size), inline commands of opcode, argc, u32 line and 12-byte descriptors. 0.300 and later: header with count; 4-byte commands, 12-byte descriptors, expression bytes and u32 line numbers | 0.285 and 0.292 loaders; 0.466/0.479/0.495 loaders |
| Descriptors | Attribute id, type (low two bits: integer, float or string result), assignment operator index 0–8 (`=`, `+=`, `-=`, `*=`, `/=`, `%=`, `&=`, `|=`, `^=`), size, offset. Every value except `WORD` text is expression bytecode. IF/ELSE with three descriptors and LOOP with two carry branch targets after the first; plain ELSE has none | 0.495 LET handler, IF/ELSE/LOOP handlers; MIT reference below |
| `RETURNCODE` | Inline: 4-byte record (8 bytes in 0.290). Its size field 1 places `PREP[TEXTVAL=1]` before the next statement; 0 is nothing. Text fragments on one source line form one dialogue statement | 0.285/0.292 loaders; reference |
| Encryption | One 4-byte XOR key restarting at 0 in each section, recovered from the first descriptor's zero offset field. All scripts must decode and lower under one candidate | Loaders; 0.495 derives the key from a per-build string |
| `ysc.ybn` (YSCM) | Opcode table in command order with attribute names; otherwise a stock table for the release | `YSCom.ycd` order equals engine opcodes: GO=24 (0.285, 0.292), 28 (0.466, 0.479), 43 (0.495) |
| YSTB version | The SDK release number hardcoded by each YSCom, even where `YSCom.ycd` carries a shared format version (283 for 0.285, 481 for 0.481–0.493) | Nine stock YSCom.exe builds |
| `ysl.ybn` (YSLB) | Name, hash, position (byte offset before 0.300, instruction index after), script, IF and LOOP depth. MurmurHash2 (length seed), Adler-32 or CRC-32; one function must verify every record | 0.495 `sub_451E90`; real 0.255 and 0.494 projects |
| `ysv.ybn` (YSVR) | u16 count; scope (1 global, 2 static, 3 folder), a save-group byte from 0.481, script, id, type (0 = undefined compiler variable), dimensions, initial value (i64, f64 or u16-sized expression). Ids below 1000 are compiler (system) variables; the compiler reuses their undefined slots for locals | 0.292/0.466/0.479/0.495 loaders |
| `yst_list.ybn` (YSTL) | Index, CP932 path, FILETIME, then from 0.255 variable and label counts, and a text count from 0.470. A negative variable count marks a source with no compiled script | Real projects; reference |
| `yscfg.ybn` (YSCF) | Screen size at 0x14 before 0.300 and at 0x10 afterwards | 0.292 and 0.466+ loaders; real projects |
| Variables | `@`/`$` plus `$@` (numeric as text, before 0.300), `&$` and `&@` (references, 0.300+); a lone final `&` is a reference argument | Reference; real projects |
| Static, folder and suffixed global declarations | Runtime no-ops in compiled projects; YSVR supplies them. `IFBLEND`, `DEBUGLIST`, `PREP`, `LABEL`, `RETURNBREAK` are no-op stubs | 0.495 handler table (`sub_4634D8` returns 0) |
| Labels | Case-sensitive in compiled projects; computed GO/GOSUB targets are string expressions | 0.495 `strcmp` label lookup; ERIS button code |

Name tables are generated by
`python3 -I tools/yuris_ycd_tables.py crates/crysirror-yuris/src/ybn_tables.rs yu-ris_0NNN_MMM/.../YSCom.ycd...`
and keyed by release. Witnessed SDKs: 0.255, 0.285, 0.292, 0.466 and every
release from 0.479 to 0.495 (45 revisions); 0.481–0.493 share one table.
A release without a witness uses a table only if its nearest witnessed
releases share it, or, failing that, if every type-and-dimension record of
its own `ysv.ybn` matches the table. Otherwise a system variable fails when
first lowered.

The runtime evaluates with exact 64-bit integers and doubles, the nine
assignment operators, bitwise operators and N-dimensional arrays.
Commercial 0.555 projects ship their own `ysc.ybn`; their system-variable
ids are resolved by the YSVR match above.

YPF name lengths are stored as the inverted length byte passed through a
swap table, and names are XORed by one byte. The reader tries the four stock
tables (including the version-500 one) first. A title-specific table is
recovered from the index itself: each encoded byte maps to one length
(a bijection), and a length is accepted only when the rest of the record is
consistent (compression flag 0/1, raw entries with equal sizes, data after the
records and inside the file) and the records end at the declared index size,
which version-500 files count from the file start and older ones from 0x20.
The search backtracks within a fixed step budget and fails visibly when no
consistent table exists. The name key is voted from file extensions. On the
three Whirlpool 0.555 titles, the recovered tables reproduce the stock
version-500 listing for all 29 archives.

## Commercial 0.555 runtime (compiled ERIS)

Compiled programs (`Program::compiled`) address layers by ID path and route
the layer, save, window, font, sound, task, movie, variable and `PRODUCT`
families to dedicated modules (`yst_cg*.rs`, `yst_save.rs`, `yst_window.rs`,
`yst_font.rs`, `yst_sound.rs`, `yst_tasks.rs`, `yst_movie.rs`,
`yst_vars.rs`, `yst_product.rs`). Behaviour follows the 0.495 manual and,
where the manual is silent, the release program `nekonin_spin.exe`
(addresses below are that build; evidence stays local).

| Area | Contract | Evidence |
| --- | --- | --- |
| Layers | Root `/`, window sets `/W0/`…; only the set bound to window 0 (`WINDOW[NO=0 CGID]`, default `/W0/`) is presented. Missing image files become a 1×1 0x808080 image; `FILE=""` is black, 1×1 or SX×SY when SX/SY are given (0.5xx text canvases; the 0.495 manual limits SX/SY to sets); CG attributes, CGINFO and CGACT on a missing layer are ignored (CGINFO returns 0). Positions beyond ±1e6 are clamped (off screen either way) | ERIS probes optional parts; host limits |
| CGINFO ONMOUSE* | Without SET/SET2 the cursor position is tested; a layer or ancestor with E=0 or A=0 is not hit | Title fade layer must pass clicks |
| CGACT ranges | X/Y/X2/Y2 (inclusive) default to the layer bounds when partly given; FX…/FSX… are 1/100 px. MERGE X/Y place the source in the destination. SIZE, SIZE2–SIZE5 = nearest, bilinear, bicubic (a = −1), end-aligned linear, Lanczos-2 (`0x43456c` modes 10/21/31/41/51) | `0x426080`, `0x43456c`, `0x465d04` |
| Input | Mouse counters: press 1, +1 per held frame, release −1, then −1 per idle frame; script writes set the counter. Counters advance once per host frame. `WAIT[FRAME]` resumes within half a frame of its deadline | `0x45c8a8`–`0x45c8f8` |
| Tasks | `TASK[ID # Z E TINT… RESTART]`, `@_TINT(n)`; `E=0` parks a task; TASKINFO EXIST/E/Z/FILE/LINE/FILENO/…; TASKEND | Manual + 0.5xx ysc |
| Saves (YSSD) | Revision 0x1E0, 0x400-entry table, zlib or Snappy blocks (Snappy when `YSSnp.dll` ships). `SAVE[MEM=99999]` packs memory slots into DNO 1024. Image blocks (`SAVE/LOAD[ID]`): u32 1680, u32 w·h·4, the 1680-byte layer record (width +136, height +140, other fields written as zero), BGRA pixels. Writes are queued asynchronously; reads of a pending path see its bytes | `0x44b78c`, `0x44cc39`, `0x44d0dc` |
| `TEXT[FILE LET=$A()]` | File + CR LF; every line ends with CR (CR LF, CR or LF); lines fill the declared array without resizing, then the tail and one empty element | `0x452974` |
| `PRODUCT[COM=n]` | 1 → 502; 12 copy; 15 write line; 21 directory list and 24 package entries by 9-byte prefix in table order → `$_DROPFILE`; 22 scenario lexer (classes 0x0b/0x0c/0x10/0x1f/0x20/0x33–0x39, CR in the start state is 0x10, `-=`/`*=`/`/=` never match); 23 element lengths; 29 packed flag; 34 free space (fixed 1 TiB, no host query); 56/57 update-check mode in `yscfg.dat` u32[23]; 80/81, 27/28, 20011/20012 flags; 20013/20014 pause `@_OS_TIME(1..4)`. 10/30/31 show the release program's "COM:n Deleted." system-modal box; 38 reports no administrator rights; 10102–10105 create, close, set and read the single-line edit control (14 px, 256 characters, PINT..PINT4 rectangle) and 20005/20006 focus or blur it; 10201/10205 the `IDD_YSC` comment box and its text; 21000 and 25/26 folder and save pickers (a platform without pickers answers as cancelled, LET = ""). Unknown numbers are ignored like the release program | `0x4595d8`, `0x45a934`, `0x45c33c` |
| CG MODE | 0–18. The Direct3D renderer (0x40ceac) has states for 0–3, 5–7 and 9 (normal, add, reverse subtract d−s, multiply, screen, max, min, exclusion); 4, 8 and 10–18 exist only in the software compositor (0x404a51) and use its 256×256 byte tables (0x462470, identical in 0.292) through the shared `ByteTableBlend` stored-byte blend, weighted by the 0..256 layer opacity. CGACT graphs and set screenshots compose every mode 1–18 with the tables. Layer images are treated as having alpha (the record's +168 flag is not tracked), so opaque images differ only in difference rounding at partial opacity | `0x40ceac`, `0x404a51`, `0x462470` |
| `MATH3D[INT FLT]` | Sprite projection into FLT[31..34] | `0x446e50` |
| References | `&@X`/`&$X(i)` handles are `(slot << 32) | element`; `$_STR(h,i)`, `@_INT(h,i)` read relative elements | Release lexer writers |
| Clocks and time | `@_OS_TIME(1..4)` exclude stopped (`SYSTEM[TIMECOUNT…]`) and paused time; `@_TIME(0|1,i)` from a host local-time sample refreshed every tick | `0x448308` |
| Sound / movie | SOUND layers map to shared audio channels prepared with `begin_audio`; MOVIE plays through the shared media service above all layers until MOVIEEND | Manual |
| DIALOG | Message box of STR (CR breaks lines) with OK/OKCANCEL/YESNO/YESNOCANCEL, LET = button position (Yes 1, No 2, Cancel 3). INPUT is the `IDD_YSI` box: caption, prompt STR, one edit field (DEFSTR, INPUTLIMIT), OK only; LET = 1, LETSTR = text. FILEOPEN returns at once; STR2–STR8, CHECKBOX, SLIDER, A*, E*, CHECK*, FILEEXT, FOLDER and NOWAIT are never read; ICON only picks the system icon | `0x43cd50`, `0x43d5f8` |
| CGACT filters | Shared `crysirror_image::bitmap_filter`: SAIDO (mean-based saturation, gain capped per channel, SET ≤ 256), MEIDO (per-channel `0xRRGGBB` lightness tables), SEPIA (fixed-point luma), DIFFUSION (2×2 shuffles from a 24-entry permutation table, MSVC `rand()`), GRADATION (alpha ramps, modes 1/2), RASTER/2/3 (amplitude SET, phase SET2, degrees), WHIRLPOOL (strength SET/10 degrees, falling to the corners) | `0x406b28`, `0x406848`, `0x433f84`, `0x432e70`, `0x42e694`, `0x42def4`, `0x434120` |
| CGACT geometry | ROTATION=1/2 and ROTATION2 rotate by SET degrees about the centre into a same-size result (ID2 when given) with 16.16 inverse mapping: 1 floors and clears outside, 2 truncates and keeps the destination, ROTATION2 is bilinear with 8-bit weights (quarter turns nearest); a region is refused. TRIM crops to alpha > SET2 on the sides in SET (8 top, 4 bottom, 2 left, 1 right). XOR/AND compare 32-bit pixels at X/Y: equal → 0 / kept, else source / 0. TEXCOPY gives ID2 ID's image and keeps ID2's attributes; TEXSSCOPY renders ID at its position into a backbuffer-sized image. Z2 is never read; BNO selects the FONT buffer for CGACT TEXT | `0x435a6c`, `0x437d18`, `0x43a395`, `0x43a04c`, `0x43a1f0`, `0x43aa84`, `0x43ab1c` |
| FONT buffers | `FONT[BNO=n]` edits buffer n and then selects buffer 0 again; buffer 0 is also the message font; FONTINFO with BNO queries that buffer | `0x441784`, `0x4039d0` |
| CG tone | SD (saturation, neutral 128) and MD (lightness, neutral 0x808080) are layer attributes applied when drawing, MD then SD, cached per (image, tone). SLX/SLY/SCX/SCY/RZ/RLX/RLY/RCX/RCY/SIP/RIP and MFILE are declared but never read. RID shares another layer's image (a missing layer stops the script) | `0x404a51`, CG handler |
| CGINFO on sets | NUM = children; NO = n counts from the top of the draw order; NAME/LSET give that child's name / whether it is a set; SEARCH from NO finds a child whose LINT (and LINT2) match, −1 when none. TRIM=1/2/3/4 → top/bottom/left/right of alpha > SET2, −1 when empty | `0x43b450` |
| FILEACT / FILEINFO | `FILEACT[ID FILE]` writes the layer: BMP=1 24-bit BMP, PNG default (SET 0–9, default 5), JPG quality 1–100 (default 90), WEBP 0–101 (default 90; written lossless, the shared encoder has no lossy mode); the extension is appended when missing. SOUNDCASH is never read; PARAM belongs to EXEC (host programs are not started). `FILEINFO[SOUNDFILE]` uses the SOUND extension search | `0x43de4c` |
| WINDOW | MAXMODE/MINMODE gate a title-bar maximize/minimize request (otherwise only `_WINDOW_EXEC_MAX/MIN` is set). The host offers games no such buttons, so the values are stored and reported; their initial value (0 here) is not confirmed | `0x45d54c` |
| FLASH | ENDFRAME is stored for `FLASHINFO[ENDFRAME]` (0 without a movie) and does not stop playback | FLASH/FLASHINFO handlers |

Older-release keys without a program to check them: CG FRAME and CGINFO
FRAME/TOTALFRAME/GIFLOOP/GIFWAIT use the shared GIF decoder with frames
counted from 0 and delays in milliseconds; MNO/TNO number mask/texture
layers like NO; VARINFO UTF8CODE (0.495) packs the first character's UTF-8
bytes like SJISCODE. These follow the keyword names only. CG ME/MX/MY/MLINK
(0.255 masks), TEXT CLICKBUTTON…/SKIPBUTTON…/WAIT/PAGE/RETURN (≤ 0.495,
stored without effect), VARACT REDIM, MOVIE METHOD and SYSTEM SCREEN_*
(0.255–0.292) still lack evidence; the CG keys fail visibly.

### Task turns and manual text

Compiled tasks resume on one engine-frame grid and are visited in
priority order once per frame. A task's enable flag is read when its turn
comes, not when the frame starts: ERIS `es.TX.101` (main task) pauses the
scenario task with `TASK[E=0]` before the scenario resumes from
RETURNCODE, and `es.TX.Final` resumes it in the same frame so that it
empties the finished line before the main task reads `$_TEXT` again.
A task runs until it waits. The per-call statement cap only returns
control to the host: the rest of the frame's turns wait until that task
reaches its wait, so lower-priority tasks never observe a half-finished
turn (SPIN compacts its button table and refreshes each button layer's
`LINT2` index in one SYSTEM turn of more than 50 000 statements).

With manual output (`TEXT[OUTPUTMODE=0]`) RETURNCODE queues `E`, the line
is finished, and the task's next wake empties `$_TEXT`/`$_TEXT_FLAG`.
ERIS 0.285 to 0.495 inserts `Z` after `E` in its own copy and
`es.TX.OUTPUT.Z` resets every read position to 1, so a buffer kept across
lines is read again from its start.

### E-mote layers

`CG[FILE=….psb]` creates an E-mote layer drawn by the shared player. The
key is derived from the file: header-encrypted PSBs from their first two
header words, and plain v2 headers over an encrypted body (0.480 titles,
whose `emotedriver.dll` keys differ per product) from the name-table
array that opens the body, filtered by the root object tag and confirmed
by a full parse (about 0.1 s). The 0.495 SDK key remains the fallback.
The decryptor draws a new keystream word whenever the remaining bytes of
the current word are zero, so the stream is walked byte by byte.

## Script version 119 (2003 `sydxmm.exe`)

Adapter `yuris-ys119`, module `crates/crysirror-yuris/src/ys119`. The
launcher selects it when a `pac/*.ypf` package (YPF version 118, `update1`
first) holds `ysbin/yst.dat` with script version 119 and `ysbin/yscfg.dat`.
The packages mount at the asset root as fallbacks below loose files, which
is the engine's lookup order (loose file, `pac\update1.ypf`, named package).
This generation predates the `ysbin/*.ybn` layout above and has its own
fixed command set, so it is a separate VM, not a lowering to YST.

| Item | Contract | Source |
| --- | --- | --- |
| YPF 118 | `YPF\0`, version, count, then 288-byte records: 256-byte plain name, u32 zlib flag (0/1, others fail), size, stored size, offset | `sub_468870` |
| Project files | `yst.dat` (count < 512, entry and global script, version 119); `yscfg.dat` (`YSCF0001`, mode, size, screen mode, title); `yscom.dat` (60 commands, checked against the built-in order); `ysh.dat` (globals: id, kind int/double/int64, dimensions, value) | `sub_467988`, boot |
| YSTB 119 | Header: code size, data size, data offset = 32 + code size. Instruction: u32 opcode, argc, 16-byte arguments (attribute, kind, assignment op 0–4, size, offset); expression text in the data section. GO/GOSUB carry (script, byte offset, IF depth); IF carries comparison, ELSE and ENDIF targets | `dword_573740` handlers |
| Expressions | Integer (i64), float (scalar reads through f32) and index-list parsers; `@0NNNN` ids; ids below 1000 are keys, mouse edges, wheel and movie state; division by zero is ignored | expression parsers |
| Layers | 256 × 384 grid of X, Y, W, H, mask (black opaque), A (0..256), transition rule (T, TA), blend mode, visibility; composited bottom-up over black. Masks and rules map to the shared mask filter in source space | `sub_42E5E8` |
| Text | One glyph queue; the typewriter advances double-byte w−2, single-byte w/2−1, lines h+3, with the engine's kinsoku sets and margins (0, 352). RETURNCODE marks kidoku per script, appends the line to the backlog ring and runs the TEXT line-end GOSUB | `sub_429910`, `sub_439D54` |
| Backlog | 128 slots of 512 text bytes and kinds; the line count of a slot accrues while the *next* slot is written, so slot i holds the height of entry i−1. The log page walks back from y 320 to y 80 and draws 20 px glyphs clipped to rows 40–430 | `sub_42BCCC` |
| Native screens | Mode 1 title, 2 side menu, 3 hidden window, 4 options, 5 choices, 6/7 save/load, 8 extras, 9 sound room, 10 backlog, 12 extra scenarios, 13 CG gallery, 14/15 scene galleries. They use grid rows of their own and talk to the scripts through `@01000`–`@01050`. Mode 11 (ZZZ_SHIFT) never leaves its wait state and no script calls it; it fails visibly | `sub_405F8C`, `sub_421C10`, `sub_422B7C`, `sub_425540`, `sub_426D00` |
| Saves | `save/NNN.dat`, slot = page·5 − 4 + plate (100): version 120, 80×60 BGR thumbnail (8×8 average of the scene with menus hidden), day, plate text, program state (pc, script, IF and GOSUB stacks), line mark, SELECT point, the text queue, then the story globals at 103544. Layers are not saved; POSITION_003 restores the state (the SELECT point while `@01040` is set) and the scripts rebuild the scene | mode 6/7, `sub_43F018` |
| System files | `yu-ris.dat` (0x3FC bytes, eight options at +0x100, each clamped; 0 or missing reads as 1), `save/pk.dat` (script count, 0x400 kidoku bytes per script), `save/save000.dat` (`@01003`, `@01010`, `@01016`, `@01018`, `@01019`). All three are rewritten together | `sub_467D74`, `sub_429044`, `sub_467F8C` |
| Volumes | Voices and effects play at `32·(2·option−2)`/256 of full scale (option 1 is silent); effects 900–999 and the system sounds use the music option. The music player volume is `@01011(option)`/256, set by the option screen and by BGM fades; BGM attribute 10 sets it directly | `sub_401F0C`, `sub_431810` |
| Faces | Option 5 selects 標準ゴシック (weight 400) or 標準明朝 (weight 700). They are resolved through the host font catalogue as themselves, then as ＭＳ ゴシック/ＭＳ 明朝 (Windows substitutes), then the host default with a log line | `sub_467D74` |

Gaps and deliberate differences:

- The game's encrypted launcher writes `yu-ris.dat`, and the engine refuses
  to start without it. Its first-run values are unknown, and option 1
  mutes both volumes. A missing file therefore starts from CrySirror's
  own block (music 5, voice 5, text speed 3, animation 2, gothic,
  windowed, right click hides the window, skip read text only), which
  the option screen then rewrites.
- The screen-mode option is stored but does not resize the host window.
- The sound room's "previous" with no track selected reads before the
  engine's track table; CrySirror plays nothing in that case.
- CG effects follow `sub_460A2C` on the engine's bottom-up BGR bitmaps:
  SAI is the 0.5xx mean-based saturation, MONO a mean threshold, MOZA
  (block size > 1) four quadrant sweeps of block averages from (w/2, h/2)
  that re-average the shared centre row and column, KAKU (value/2 passes)
  2×2 shuffles drawing the scripts' `rand()` with the start-up table whose
  entries 16 and 17 repeat a pixel. The CG parser always selects mode 0
  of MOZA and KAKU; their other modes are unreachable.
- VWORD (`sub_43C448`) prints its first value with `%I64d` or `%f` and
  queues the full-width (`_mbbtombc`) digits.
- Variable 0 (`sub_42F458`) reads `GetLocalTime` fields 0–7 (year, month,
  day, weekday, hour, minute, second, ms) and the start-up sample at 8–15.
  Here the host sample is refreshed once per tick and the scripts start
  after the first one; a host without local time reads −1.
