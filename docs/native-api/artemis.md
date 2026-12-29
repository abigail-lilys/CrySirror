# Artemis / pf8 developer reference

[All engines](README.md)

Mode: `adopt`.

Hand-maintained reference: the body below records a static probe of one
installed title plus the contract the adapter enforces per name. A generated
projection of `crates/crysirror-artemis/src/host_map.rs` (from
`tools/native_api_inventory.py --engine artemis`) is appended at the end of this
file, starting at the dispatch-tables marker. An `Open` row is a source-level
contract that fails visibly, not a behaviour claim. The crate directory name
`crysirror-artemis` follows the pack format; the engine itself is Artemis (see
below), and a crate rename is proposed separately.

## ABI and host contract

The engine image is **Artemis Engine Rev.3083** by Daiju Hanaoka (Mikage); the
sample is an iMel-built Windows build. Identity strings in `launcher.exe`:
`**** Artemis Engine Rev.3083 ****`,
`Copyright (C)2009 Daiju Hanaoka (Mikage) All rights reserved.`,
`Thu Oct 6 02:52:54 2022`, and the debug record
`C:\Users\mikage\Documents\MyDevEnv\Projects\Win32\Artemis\Release_dx9\Artemis_dx9.vs2017.pdb`.
`system/info.txt` (CP932) reads
`**** Script System (Artemis Script and Lua) **** / Copyright (c)2018 iMel Inc.`.
The title identity comes from `system/csv_android.tbl` (UTF-8):
`game_title` and `game_author` (shipped values elided),
`game_developer = "iMel Inc."`, `game_year = 2018`, `platform = "pc"`.

The installed title is a single x86 PE32 image beside four pack archives and a
`savedata/` directory; no separate launcher, DLL or conversion tool ships in
the game root. `system.ini` (UTF-8) is the start-up contract:
`WIDTH = 1280`, `HEIGHT = 720`, `FPS = 60`, `CHARSET = UTF-8`,
`BOOT = system/first.iet`, `SAVEPATH = savedata`, `FRAMELESS = 0`,
`RESIZABLE = 1`, `FIXED_ASPECT_RATIO = 1`, `SIDECUT = 0`, `SHADER = 0`.
A second `[ANDROID]` section keeps the same stage and boot key plus
`FONT_CACHE_SIZE = 8388608` and the comment
`/mnt/sdcard/Android/data/com.ies-net.artemis/root.pfs`.

The executable is **not packed**: 5 sections with normal names
(`.text`, `.rdata`, `.data`, `_RDATA`, `.rsrc`), entry RVA `0x29D05C` inside
`.text`, 12 imported DLLs, an `RSDS` debug record and a 10,456-byte
Authenticode certificate in the overlay. Section table (raw pointer, raw size,
Shannon entropy): `.text` 0x400/3,147,776/6.6207; `.rdata` 0x300C00/1,582,592/4.8645;
`.data` 0x483200/117,760/4.3340; `_RDATA` 0x49FE00/1,536/4.6805;
`.rsrc` 0x4A0400/424,448/6.1955. Imports: `KERNEL32`, `USER32`, `GDI32`,
`SHELL32`, `ole32`, `WINMM`, `DINPUT`, `WS2_32`, `IMM32`, `DSOUND`, `d3d9`,
`ADVAPI32`. There is no export directory.

| Native area | CrySirror service / implementation | Return / completion |
| --- | --- | --- |
| `pf8` archives and per-entry offsets | Shared `crysirror_resource::{ArchiveFormat, Archive, FormatRegistry}` | Read-only mount; entries addressed by stored offset, never by a cumulative walk. |
| Artemis Script `.iet`/`.asb` | Adapter `vm` over a native-script dispatcher | Tag stream with `[wait]` and label jumps; exact wait model open. |
| Lua 5.1 framework and `.ast` tables | Shared `crysirror-lua` (`compile`, `Dialect::Lua51`) plus `Host` | Native `e:*` methods dispatch through the host; no second interpreter allowed. |
| Layers, text, sprites, transitions | Shared retained Layers / GlyphRun / animation | `lyc`/`lydel`/`lyprop`/`lytween` map onto layer state; property vocabulary below. |
| `.png`/`.jpg`/`.psd` images | Shared `crysirror_image` decoders | Native `CPng`, `CJpg`, `CPsdLoader` are the reference decoders. |
| `.ogg` (Vorbis) and `.ogv` (Theora) | Shared `crysirror_audio` / `crysirror_video` | `CVorbis`/`CWave` and `CTheora` are the native decoders; `DSOUND` output is reference only. |
| `savedata/saveg.dat`, `system.dat` | Client Save mount only | `BOWG`/`BOWX` + zlib; native slot layout below. |
| 1280×720 D3D9 stage | CrySirror host window/GPU boundary | `d3d9.dll`/D3DX9 effects are native; the host owns the OS window. |

### ABI profiles

| Profile ID | Recognition evidence | Reference identity | State |
| --- | --- | --- | --- |
| `artemis-pf8-v1` | Magic `pf8` at 0x00; u32 @0x03 = data start − 7; u32 @0x07 = entry count; records from 0x0B = u32 name length, name bytes, u32 reserved (always 0), u32 offset, u32 size | 4 archives, 13,003 unique names, 292 patch overrides | Recognised ✅ |
| `artemis-pf8-pad20` | Every sampled payload except one `.mp4` is XOR-obfuscated by a repeating **20-byte pad** that is constant per archive; decryption yields `\x89PNG`, `\x00\x01\x00\x00` (sfnt), `OggS`, `ASB\0` and Lua source | one pad per archive; all four recovered (table below) | Recognised ✅ |
| `artemis-iet-v1` | Text script: `*label`, `[tag key="value"]`, `[lua] … [/lua]`, `//` comments, UTF-8 | `system/first.iet`, 1,912 B | Labels/tags/Lua blocks parsed ✅ (07.3); tag semantics open ❓ |
| `artemis-asb-v1` | Binary token stream beginning `41 53 42 00` (`ASB\0`) followed by length-prefixed names (`save`, `saving`, `calllua`, `sv.save`, `se_saveok`) | `system/save.asb` 333 B, `system/script.asb` 7,253 B, `system/ui.asb` 12,739 B | Grammar verified ✅ (07.3, VNTranslationTools rules); accepted command set open-ended |
| `artemis-ast-lua51` | Lua 5.1 source defining `ast = { <blocks>, [n] = { … }, label = { … } }`; LF in `root.pfs`, CRLF in the `.002` patch; inline UTF-8 message text | 277 files, 7,447,910 B | Recognised ✅; command vocabulary below |
| `artemis-lua51-luabind` | `Lua 5.1`, `Copyright (C)1994-2012 Lua.org, PUC-Rio.`, `**** luabind ****`, `__luabind_class_map`, `LuaSocket 2.0.2`, `luaopen_%s`, `LUA_PATH`/`LUA_CPATH` | `CLua` class plus 44 bound methods | Recognised ✅; full registry unknown ❓ |
| `artemis-save-bow-v1003` | `BOWG`/`BOWX` + u32 version 1003 + u32 inflated size + zlib stream (`78 DA`) | `savedata/saveg.dat`, `savedata/system.dat` | Container recognised ✅; value schema partial ❓ |
| `artemis-dx9-rev3083` | `d3d9.dll!Direct3DCreate9`, `Direct3DCreate9`, D3DX9 effect-compiler strings, `ps_`/`vs_` profiles, `is not a valid instruction in this shader version` (file 0x314485), `lyshader` tag | `launcher.exe`, 5,285,592 B | Boundary recognised ✅; GPU path unobserved |

### Pack layout

`pf8` is a flat archive with an inline directory. Measured layout for all four
sample archives:

- 0x00: ASCII `pf8`.
- 0x03: u32 = first entry offset − 7 (29,313 / 99,162 / 525,071 / 13,418).
  The value is consistent across all four archives; its intended meaning is
  open, but it is a reliable header check.
- 0x07: u32 entry count.
- 0x0B: entry records. Each record is u32 name length, name bytes (ASCII,
  backslash separators, case preserved), u32 reserved (0 in every sampled
  record), u32 data offset, u32 data size. Records are contiguous with no
  padding; the directory ends immediately after the last record.
- After the directory: an auxiliary block of `(count + 1) * 8 + 8` bytes:
  u32 `count + 1`, u32 34 for `root.pfs`, then 8-byte records whose second u32
  begins at 70 and increases in 36-byte steps, ending at
  `directory_end − 7`. Its purpose is not established and extraction does not
  need it; it is recorded here so a later task does not mistake it for data.
- Entry offsets are absolute within the archive and the data area starts at the
  header value + 7. There is no cross-volume offset space: each volume covers
  its own tails exactly.

| Archive | Size | Entries | Σ entry sizes | Data start | Data area | Uncovered gaps |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `root.pfs` | 528,535,173 | 658 | 528,505,853 | 29,320 | 528,505,853 | 0 |
| `root.pfs.000` | 1,684,407,950 | 2,234 | 1,679,047,790 | 99,169 | 1,684,308,781 | 5,260,991 |
| `root.pfs.001` | 760,654,591 | 10,111 | 760,129,513 | 525,078 | 760,129,513 | 0 |
| `root.pfs.002` | 40,011,307 | 292 | 39,997,882 | 13,425 | 39,997,882 | 0 |

The 5,260,991 uncovered bytes are only in `.000` (largest single hole
526,221 B), so readers must seek by the recorded offset rather than assume a
dense stream. Merged across the four volumes the pack holds 13,003 unique
names totalling 2,993,564,438 bytes: `.ogg` 10,232 / 808,895,664;
`.png` 1,858 / 1,648,381,909; `.ipt` 424 / 70,258; `.ast` 277 / 7,447,910;
`.ogv` 158 / 409,334,643; `.lua` 44 / 461,960; `.asb` 3 / 20,325;
`.tbl` 2 / 191,171; `.ttf` 1 / 27,462,932; `.mp4` 1 / 91,294,151;
`.ini` 1 / 2,443; `.iet` 1 / 1,912; `.txt` 1 / 160.

### Payload obfuscation

Payload bytes are XORed with one repeating 20-byte pad per archive; the pad is
the same for every entry of a volume and independent of entry offset or name.
The sample `.mp4` (`pa/movie/ed.mp4`, 91,294,151 B) is stored **plaintext** —
its raw bytes are a valid `ftyp` box while every other sampled container is
obfuscated. Pads recovered from known plaintext inside each archive (PNG IEND
trailer `00 00 00 00 49 45 4E 44 AE 42 60 82` at `size − 12`; Vorbis
identification header `\x01vorbis\x00\x00\x00\x00` for the Ogg-only volume;
`OggS` page chains used as the acceptance check):

| Archive | Pad (hex, 20 bytes) |
| --- | --- |
| `root.pfs` | `1b3f285af1ab601052d424c06eb5d3aef4d1f920` |
| `root.pfs.000` | `853a1cfa2db660a042fe9d06eaf64a6c97e40b05` |
| `root.pfs.001` | `7aacdba8c5547efc7d4bd8235f85ddeeee0622b7` |
| `root.pfs.002` | `169020cb082637d71227c0a8519cf3fe3bd9d814` |

Verification: decryption yields `\x89PNG\r\n\x1a\n` + IHDR (e.g. 1280×720),
`\x00\x01\x00\x00` sfnt and `FFTM`, `OggS\0\x02…` with sequential page numbers
(`0,1,2,…` and per-file serials 18546, 18547, …), `ASB\0`, and UTF-8 Lua
source. The engine's key material was not found in the executable as a byte
sequence; `CArtemisKeyConfig` RTTI exists, so the program carries a key
configuration. A reader must re-derive the pad from self-identifying entries and
fail visibly when no known-plaintext entry exists.

### Script containers

| Container | Form | Count | Bytes | Form evidence |
| --- | --- | ---: | ---: | --- |
| `.iet` | Artemis Script text (`*label`, `[tag …]`, `[lua]` blocks, `//` comments), UTF-8 | 1 | 1,912 | `system/first.iet` head |
| `.asb` | Binary token stream, magic `ASB\0`, length-prefixed tag/name records | 3 | 20,325 | `system/save.asb`, `script.asb`, `ui.asb` |
| `.ast` | Lua 5.1 source defining the `ast` table; block list, `label` map, inline message strings | 277 | 7,447,910 | `script/00_pro.ast` … |
| `.lua` | Lua 5.1 framework source (ADV, media, UI, extra) | 44 | 461,960 | `system/init.lua`, `system/adv/*.lua`, … |
| `.ipt` | Lua source UI tables (`ipt = { … }`) with C-ish comments | 424 | 70,258 | `pa/ui/dialog.ipt` |

No compiled Lua chunk exists in the sample: `\x1bLua`, `\x1bLua\x51`,
`\x1bLua\x53` and `\x1bLJ` occur 0 times across all 746 script files, so every
script is source text. 744 scripts decode as UTF-8; the two exceptions are
`pa/ui/dialog.ipt` and `pa/ui/save/no.ipt`, whose comments are CP932 while the
code is ASCII. `system/info.txt` is CP932; `system.ini` and the `.tbl` files are
UTF-8, matching `CHARSET = UTF-8`.

## Execution

Static boot chain (no execution observed):

1. `launcher.exe` resolves `GameDataPath`/`ApplicationPath` and appends
   `\root.pfs` (strings `\root.pfs`, `.pfs`, `GameDataPath`).
2. The four `pf8` archives are mounted; `.002` is a pure patch volume — all 292
   of its names already exist in the other volumes, so later volumes override.
3. `system.ini` selects `BOOT = system/first.iet`. That text script defines
   `system_initlua(engine)` inside `[lua]`, assigns the luabind event object
   `e = engine`, then calls `[calllua function="system_initlua"]` and
   `system_loadinglua`, `system_dataloading`, `system_initialize`,
   `system_starting`, each followed by `[wt]`, and ends in `[stop]` with a
   `[jump label="top"]` failure return.
4. `system_loadinglua` (`system/init.lua`) `e:include`s the 42 files of its framework list under
   `system/adv`, `system/media`, `system/extend`, `system/ui`, `system/extra`,
   then reads `game.os`, `game.width`, `game.height` through the `var` tag
   (`screen_width`/`screen_height`), and optionally includes
   `debug/lua/index.lua`.
5. Scene scripts are `.ast` Lua tables: `readScript`/`readScriptFile`
   (`system/adv/mainloop.lua`) load the file, keep `scr.ip` = file/block/count
   and start native flow with `e:tag{"jump", file="system/script.asb",
   label="main"}`.
6. `.ast` commands are one-element tables whose first string is a tag name
   (`{"bg", file="bg99a", id=3, lv=3, path=":bg/", sync=1, time=1000, …}`).
   Most are Lua-side `tags.*` handlers (`system/extend/script.lua` defines 112
   of them); a subset is native, and both share one dispatch surface.
7. Save/load writes `BOWG`/`BOWX` containers; `system/adv/fileio.lua` notes
   `saveconv(true) -- pluto`, and the inflated payload is a length-prefixed
   variable record stream (`system/first.iet`, `g.config`,
   `s.engineversion = "3083"`, `s.savedataversion = "1003"`).

| Aspect | Evidence | Level |
| --- | --- | --- |
| Platform | `d3d9.dll!Direct3DCreate9`, D3DX9 effect strings, `DINPUT`, `DSOUND`, `IMM32` | ✅ |
| Canvas | `system.ini` 1280×720; `csv_android.tbl` `game_scale = {1280,720}` | ✅ |
| Boot entry | `BOOT = system/first.iet`; `[calllua]` chain above | ✅ |
| Mount order | `.002` overrides 292/292 existing names; ascending order inferred | ⚠️ |
| Waits | `[wt]` in `first.iet`; the `wait` handler (0x15c480) reads `input`/`se`/`time`/`video`/`scenario` and engages one engine cell plus the script status (`1` for `input=1`, else `4`); the per-frame tick 0x1507d4 clears the status when the predicate holds; `e:getScriptWaitReason` (0x1c1830) reports the cells as `time`/`textTween`/`textClearTween`/`sound`/`video`; `@` is the sibling click wait (0x15c320) | ✅ handler / ✅ SE id per shared channel / ⚠️ wait-reason table empty / ❓ tween and video sources |
| Message text | Inline UTF-8 strings inside `.ast`, not a separate text archive | ✅ |
| Message container | `chgmsg` handler RVA 0x162590 compares only `stack` (file 0x3de4ec), `id` (0x3de38c) and `layered` (0x3de820), then publishes `s.current_message_layer`; geometry, face and text area are written by the layer and text tags, not by this handler (`/chgmsg` RVA 0x162ba0 pops the container stack) | ✅ selection / ❓ layout |
| Message transitions | `scetween` handler RVA 0x15e2c0 parses `mode` (`init`/`add`), `type` (`in`/`out`/`show`/`hide`/`backlog_*`), `param` (`left`/`top`/`alpha`/`xscale`/`yscale`/`rotate`, each with an `entire` prefix), `ease` (31 names), `diff`, `time` (falling back to `msec`), `delay` and `randomdelay`; tracks land in the per-container maps `[engine+0x3550]`..`+0x3568` (keyed by the container id `[engine+0x3450]`) and the renderer backlog vectors `[[engine+0x6c]+0x2bc]`..`+0x2e0` | ✅ parse / ❓ draw |
| Save schema | `BOWG`/`BOWX` header (version 1003) + zlib + `[name][length][value]` records; Pluto value grammar recovered and oracle-verified (64,744 B in `saveg.dat`, 0 in `system.dat`); stream header/footer open | ✅ serializer / ❓ record stream |
| Custom shaders | `lyshader` tag; D3DX9 compiler strings `ps_`/`vs_`/`is not a valid instruction in this shader version` | ✅ string / ❓ semantics |

### Frame drive model

One function, `0x14f510`, advances the engine each frame. Its script part:

| Range | Action |
| --- | --- |
| `0x14f644..0x14f67a` | Walk the 0x20-byte registrations `[engine+0x8c]..[engine+0x90]`, calling `[entry+4]` |
| `0x14f68c` | Fire `onEnterFrame` (slot `[engine+0x3970]`) |
| `0x14f807..0x14f812` | Dispatch on the script status `[engine+0xb60]` through the 15-entry table `0x151080` (0 → `0x14f819`; 1, 3, 4 → `0x14fc16`; 2 → `0x1509e9`; 5–8 → `0x150aa8`/`0x150b80`/`0x150ce5`/`0x150d78`; 9–13 → `0x1503bb`; 14 → `0x14f7c5`, exit) |

- **Queue.** The tag queue at `engine+0xb0c` (deque of 0x40-byte entries,
  size at `+0xb1c`) is consumed only in status 0: `0x14f819` jumps to
  `0x14fb57`, which copies the front entry, destroys it, pops it and
  dispatches the copy through the tag dispatcher `0x154e70`, then returns to
  the status dispatch. The queue therefore empties before the script stream
  advances by one item in a tick.
- **`e:tag` versus `e:enqueueTag`.** `tag` (body `0x1c0620`) converts the
  table and dispatches at once (`0x1c0691 call 0x154e70`); `enqueueTag`
  (body `0x1c06c0`) pushes onto the queue (`0x1c072b call 0x17ef40`). The
  framework's `eq` field only chooses between them
  (`system/adv/func.lua`: `if p.eq then e:enqueueTag(p) else e:tag(p) end`).
- **`[stop]`** (handler `0x157690`) hides the window layer set, saves the
  status in `[engine+0xb64]` and sets status 3 unless it is 13, and leaves the
  queue untouched. The stream stops; frames, input and queued or immediate
  `jump` tags still run, so a later `e:tag{"jump"}` moves the cursor.
- **`@` click wait** (handler `0x15c320`) releases only on a push in the
  current frame: a host press edge, or an `e:overrideKey{status=32}` push
  (the writer `0x143680` stores `(status & 0x3e) | 1`; status 32 stores
  `0x21`, an engine-generated push, which `adv_click` uses through
  `flg.exclick = 124`). The status writer `0x1558a0` fires `onClickWaitOut`
  on leaving the wait.

## Shared services

Each row names the shared service the adapter calls and the boundary that stays
in the adapter; per-name state is in the implementation tables below.

| Shared capability | Used for | Boundary kept in the adapter |
| --- | --- | --- |
| `crysirror_resource` archive mount | `pf8` directories, four-volume mount and override order | Offsets are archive-local; `.000` holes forbid cumulative walking. |
| `crysirror_image` decoders | `.png`, `.jpg`, `.psd` payloads (`CPng`, `CJpg`, `CPsdLoader`) | Payload obfuscation is unpacked before decoding; native PNG comments read through `e:loadPngComments`. |
| `crysirror_audio` (Vorbis/WAV) | 10,232 `.ogg` entries (`CVorbis`, `CWave`) | Channel/volume tags (`splay`, `sfadein`, `sfadeout`, `seplay`, `span`) map to shared channel state. |
| `crysirror_video` (Theora/MPEG) | 158 `.ogv` entries (`CTheora`), one plaintext `.mp4` | `video` plays through `HostServices::media_*` (`Route::Media`); `setonvideofinish`/`delonvideofinish` are `Route::Control` callbacks (`video`, resolved 2026-12-12). |
| `crysirror_text` / GlyphRun | Layer text (`CFont`, `CFontRenderer`, `CTextLayer`, `CFontProperty`, `CSystemFont`) | Property vocabulary below; native glyph cache (`restoreFontCache`, `font_cache`). |
| Retained Layers / animation | `lyc`, `lydel`, `lyrename`, `lyprop`, `lytween`, `anime`, `trans`, `flip`; `CArtemisLayer`, `CGpuLayer`, `CLayerSet` | Layer ids, clip rectangles and `layermode` blend names stay in the adapter. |
| `crysirror_lua` | the 43 loaded framework files (44 `.lua` exist; `system/adv/vita.lua` is commented out) and 277 `.ast` tables | `Dialect::Lua51`; every `CLua` method becomes a host call, not a second interpreter. |
| Input / window | `CArtemisInput`, `CMultiTouch`, `IMM32` IME, `windowmax` script | Key/mouse/touch events only; the host owns the loop. |
| Client Save mount | `savedata/saveg.dat`, `system.dat`, `autosave.dat` | `BOWG`/`BOWX` container only; game data stays read-only. |

Layer/text property vocabulary recovered from the executable (font and layer
attribute name table at file 0x3D6C00–0x3D6DF0): `left`, `top`, `width`,
`height`, `alpha`, `rotate`, `size`, `shadow`, `outline`, `rubysize`,
`rubyshadow`, `rubyoutline`, `spacetop`, `spacemiddle`, `spacebottom`,
`kerning`, `rubykerning`, `overflow`, `entirexscale`, `entireyscale`, `xscale`,
`yscale`, `color`, `shadowcolor`, `outlinecolor`, `face`, `rubyface`,
`anchorcenter`, `visible`, `vertical`, `hung`, `layermode` with `normal`,
`add`, `screen`, `multiply`, `align` with `center`, `right`, `equalize`, and
`style` with `single`, `outline_shadow`.

## Implementation tables

### Native API denominator

**未知分母 / 分母未知 (denominator unknown).** Three static avenues were tried
and none yields the complete registered surface:

1. The native script tag parser has a fixed catalogue of 146 names at file
   0x3D7058–0x3D76B3 (below), but `macroadd`/`macrodel` register caller-defined
   tags at run time and the Lua layer adds 112 `tags.*` names of its own, so the
   accepted command set is open-ended.
2. luabind builds its class and method registry at run time in `.data`. Only one
   bound-method name table is contiguous (44 `CLua` methods at 0x3E0308–0x3E05D1);
   the rest of the registry cannot be separated from the general string pool.
   RTTI gives 102 unique `artemis`-namespace classes, which is not the exposed
   subset.
3. No original binary was executed (see Evidence), so registration loops cannot
   be observed.

The engine constructor (RVA 0x148a70) registers every native tag with its
handler function pointer, and it registers **152** names: the contiguous
146-name table plus six literals pushed beside it (`var` → 0x178380, `skip` →
0x165a20, `lua` → 0xb7ee0, `print` → 0x15ccb0, `rp` → 0x15d5a0, `font` →
0x15dca0). The rows below are the static lower bounds: 223 rows = 146 + 5
native tag names (`var`, `skip`, `rp`, `print`, `font`) + 49 `CLua` bound
methods (44 static + 5 the static table omits) + 23 `.ast` commands; the sixth
extra name (`lua`) keeps no row because the corpus never issues it as a tag
(the `.iet` `[lua]` block is parser-level). Batch 2 added the `rp`/`print`/
`font` rows after the framework sources showed `tag{"rp"…}`/`tag{"print"…}`/
`tag{"font"…}` calls in `system/adv` and `system/ui`. The `Connected behaviour` and `Remaining gap` columns come from the
row's route in `crates/crysirror-artemis/src/host_map.rs` (backfilled
2026-12-05 with leaf 07.6), where each row is exactly one of:

| Adapter state | Meaning | Call behaviour |
| --- | --- | --- |
| `Handled` | The adapter implements the native semantics and forwards the capability to a shared service. | Dispatched; an attribute outside the established vocabulary fails visibly. |
| `Unsupported` | A deliberate refusal with a recorded reason (`lyshader`, network, external process, platform service, host contract; pinned in `UNSUPPORTED_WHITELIST`). | Fails visibly; opens no socket and no process. |
| `Open` | The contract is not established. | Fails visibly with file, label, item index, tag name and reason. |

The capability mapping is per route:

| Route | Shared capability |
| --- | --- |
| image/layer | `mount_asset_provider` (pack entries) + `HostServices::submit` scene commands; `begin_canvas_image` / `begin_layer_prefix_image` / `begin_frame_capture` for captures |
| audio | `begin_encoded_audio_resource` + `audio_resource_preparation` + `AudioRequest::PlayResource`; `audio_playing` / `audio_info` for transport; immediate channel controls (`SetPan`/`FadeGain`/`Stop`) go through `submit_audio` — the prepared path admits Play-family requests only |
| text | `font_library` (faces) and `text_measurement` (metrics); the adapter never shapes glyphs |
| input | `InputFrame` only |
| native save | `ClientStorage` `Mount::Save`: `BOWS`/`BOWG`/`BOWX` containers under `SAVEPATH` (`src/save.rs`, `write_save`/`load_save`); `export_original_save`/`import_original_save` move the `BOWS` slot transactionally (`Error::Unsupported` only before boot) |

### Policy refusal whitelist

Every `Route::Unsupported` row is pinned bidirectionally by
`UNSUPPORTED_WHITELIST` + `validate_unsupported_whitelist` in
`crates/crysirror-artemis/src/host_map.rs`; the policy label and rationale
below are the pinned text:

| Native API id | Policy | Rationale |
| --- | --- | --- |
| `goto` | `shadowed-unreachable` | shadowed by the framework's own `tags.goto` (system/extend/script.lua:109 returns 1 unconditionally); the native body 0x157230 is unreachable from the framework path and no corpus site queues `goto` |
| `dialog` | `host-contract` | handler 0x1590d0 builds a modal text-field dialog (attributes `varname`, `textfield`, `textfieldsize`, `message`, `title`); HostServices publishes no modal dialog surface |
| `openbrowser` | `external-process` | external browser process |
| `scein` | `platform-api` | PS Vita SCE platform API |
| `sceout` | `platform-api` | PS Vita SCE platform API |
| `lyshader` | `host-contract` | D3DX9 custom shader profile has no shared shader path |
| `lydrag` | `host-contract` | handler 0x16b940 resolves `id` and calls the node method at vtable +0x88 (the native editor's drag handle); the adapter has no pointer-drag editor surface, and both corpus sites are commented out |
| `lyedit` | `host-contract` | handler 0x16ba90 reads `id` and hands the tag map to the node method at vtable +0x110, which consumes `mode` (add/multiply/negative) and `color`; the shared sprite carries one multiply tint, so no blend-mode or layer-colour destination exists |
| `vibrate` | `host-contract` | device vibration outside the host contract |
| `file` | `host-contract` | handler 0x17d550 dispatches on `command`: `copy` (`src`, `dst`), `delete` (`target`), cache clear; the corpus uses `delete` only (system/adv/fileio.lua:91,276), and deleting under the game install is outside the service contract -- ClientStorage is the only write authority |
| `httpget` | `network` | network request |
| `httppost` | `network` | network request |
| `purchase` | `storefront` | storefront platform service |
| `trophy` | `storefront` | trophy platform service |
| `e:setHttpResponse` | `network` | network response injection |
| `e:callShellExecute` | `external-process` | external process |
| `e:initNis` | `middleware` | NIS middleware |
| `e:writeClipboard` | `host-contract` | host clipboard write outside the service contract |
| `e:callOeAPI` | `platform-api` | platform API |

| Native API id | Purpose | Profile | Evidence | CrySirror API | Connected behaviour | Remaining gap |
| --- | --- | --- | --- | --- | --- | --- |
| `backlog` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7058 | — | Dispatched | the `allow`/`includefont`/`messagelayer`/`layer`/`hide`/`clear` fields are stored; the backlog reader/draw consumer stays Open with the backlog model |
| `goto` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7061; handler RVA 0x157230 | — | Fails visibly (Unsupported) | shadowed by the framework's own `tags.goto` (`system/extend/script.lua:109` returns `1` unconditionally after `gotoScript`), so the native body is unreachable from the framework path; no corpus site queues `goto` |
| `tag` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7068; handler 0x157300; splits the command text on `\` (0x3d5ff8) and `,` (0x3d7d60) and resolves the first field in the engine registry (`+0xa70`) | adapter control flow: each parsed command joins the `e:tag` queue (`Machine::enqueue_native_tag`) | Dispatched | the text comes from `data` or the positional key `0`; `key=value` fields keep their names and bare fields become positional indices. The registry rows the target resolves to are the native table itself |
| `stop` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d706c | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `jump` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7074 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `call` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d707c; handler 0x157ad0 reads `file` (0x7d8a68) and `label` (0x7de200) | adapter control flow over shared `crysirror-lua` | Dispatched | `file` loads the other container and enters its label (the boot pre-caches the three ASB scripts, `system/first.iet:213-215`); without `file` the caller's stream is reused |
| `return` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7084 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `exit` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d708c | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `calllua` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7094; handler 0x158080 reads `function` (0x7de284) only and hands the tag's attribute map to the Lua call as its table argument; the name is a **dotted table path** (the call helper 0x1bc7a0 splits on `.`, literal file 0x3d1f90) | adapter control flow over shared `crysirror-lua` | Dispatched | the queued `trans_clear` enqueue's `sys`/`wait`/`skip` (`system/extend/image_sys.lua:91`) are the function's own `p` fields, and `eq` is exempt at the queue seam for every tag; a `tags.<name>` dispatch (`system/adv/mainloop.lua:186-190`) hands the command's own table over, so its keys are transport, while any other name keeps the closed list and an unlisted key still fails by name |
| `callnative` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d709c | — | Fails visibly (Open) | native function registry lives in .data and cannot be separated statically |
| `debug` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d70a8 | — | Fails visibly (Open) | debug channel semantics not established |
| `debugprint` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d70b0 | — | Fails visibly (Open) | debug channel semantics not established |
| `debugreload` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d70bc | — | Fails visibly (Open) | debug channel semantics not established |
| `dialog` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d70c8; handler RVA 0x1590d0 (0x630 bytes); reads `varname` (0x15911f), `textfield` (0x15918c), `textfieldsize` (0x159361), `message` (0x1594ae), `title` (0x1594d9) | — | Fails visibly (Unsupported) | the handler builds a modal text-field dialog through the window object; `HostServices` publishes no modal dialog surface. Both corpus sites are notifications passing `title`/`message` only (`system/init.lua:149`, `system/ui/title.lua:191`) |
| `caption` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d70d0 | engine log through `HostServices::append_log` | Dispatched | the host publishes no window-title surface, so `data=` goes through the engine log as the recorded equivalent; the five `varname`/`textfield`/`textfieldsize`/`message`/`title` literals belong to `dialog` |
| `statusbar` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d70d8 | — | Dispatched | the handler is the shared platform stub 0xb7ee0 (`ret 8`): it reads no attribute |
| `openbrowser` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d70e4 | — | Refused visibly | external browser process |
| `keyconfig` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d70f0 | — | Dispatched | the `role`→`keys` map at `[engine+0x40]` is stored; the input pump that consumes it is not modelled |
| `mouse` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d70fc | `HostServices::warp_pointer` (window vtable `+0x70`) | Dispatched | `hide`/`autohide` are adapter state: the host publishes no cursor-visibility surface |
| `rclick` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7104 | — | Dispatched | `allow`/`file` stored at `[engine+0xb93]`/`+0xb94`; the right-click menu consumer is not modelled |
| `avoid` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d710c | adapter VM state: the input-suppression window (`Machine::input_avoid_until`) | Dispatched | `time` is the window in milliseconds (one frame when absent); the pump reads no event while it runs, and a positive window yields `WaitUntil`. The handler body is not isolated |
| `autosave` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7114 | — | Dispatched | the `allow=0/1/2` mode cell `[engine+0xbb4]` is stored; it is a flag setter, not a save (native save stays `native save`) |
| `save` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7120 | `ClientStorage` `Mount::Save` (`src/save.rs` `BOWG`/`BOWX` + `BOWS` slot; `export_original_save`/`import_original_save`) | Dispatched | writes the named `BOWS` slot plus `saveg.dat`/`system.dat` under `SAVEPATH`, never the game install; the `saveg.dat` script-position frame words and container tails are unestablished (named in `load_save`) |
| `load` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7128 | `ClientStorage` `Mount::Save` (`src/save.rs` + `src/vm.rs` `load_save`) | Dispatched | reads the named `BOWS` slot plus `saveg.dat`/`system.dat`, parsing every container before installing any record and firing `onLoad`; frame words and unrecognized tails are named in `load_save` |
| `unison` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7130 | adapter VM state: the frame barrier (`Machine::unison_deadline`) | Dispatched | reads no attribute; waits for the last running tween's end (one frame when only workers are pending) and re-checks the barrier each step. The handler body is not isolated |
| `reset` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7138; handler RVA 0x15afe0 (0x50 bytes, `ret 8`), reads no attribute | adapter VM state: the variable store's temporary class | Dispatched | three calls, all identified: (1) `[engine+0x74]` is the save manager and `0x1cd3c0(0, 1, "")` (0x15b013) takes the 0x1cd5df branch, which rebuilds the save-slot map at `[engine+0xaa0]` and never reaches the `onSave` slot at `[engine+0x88]+0x39c8` — a discard, not a write; (2) `0x14dcb0(1)` reloads the `ini.Boot` record (key built at 0x14dd01); (3) `[engine+0x64]` vtable +0x1c (0x15b026) is the **variable store** — the constructor 0x13eca0 installs vtable 0x7d6b74 onto a 0x50-byte object created at 0x148c72, and the native `var` handler reaches the same cell at 0x17845e/0x17846a. Slot 0x13f880 walks the store and erases every record whose key does not begin with `g.` (0x7d8304) or `s.` (0x7d8308): the temporary `t.` class and unprefixed names. Only that call has an adapter substrate — the save family is a deliberate refusal and `Boot` is read once — so the first two are named in the handler arm, not fabricated. Retail sites: `system/adv/func.lua:95` via `system/adv/system.lua:156` (quick return to title), `system/first.iet:66` (Android resume) |
| `slider` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7140 | adapter VM state: the widget record (`Machine::sliders`), bound to its layer node | Dispatched | `id` names the layer and `value` is the 0..=1000 position; a press inside the layer's stage rectangle maps the pointer x across it. The shared scene has no widget style/value surface, so the record is VM state |
| `uidel` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7148 | `HostServices::submit` (`RemoveVisual`) through the `lydel` path | Dispatched | `id` names the widget layer; the subtree is erased and the slider/backlog records bound to it are dropped. The handler body is not isolated |
| `@` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7150; handler 0x15c320; status writer 0x1558a0 | adapter VM state: click wait enters script status 1, fires `onClickWaitIn` and yields `WaitForInput`; the resume leaves 1 and fires `onClickWaitOut` | Dispatched | the handler reads no attribute for an immediate click (the script queue supplies `time` separately) |
| `wait` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7154; handler 0x15c480 | adapter VM state: the clock wait (`time` → deadline `[engine+0xacc]`, resumed at the host clock) with status 1/4 by `input`; the `se` wait holds while the id recorded on its shared channel (by `seplay` id) is still preparing or playing (`Machine::se_ids`/`SeWait`); `video` and `scenario=1/2` engage their cells and complete at the first tick (their substrates are Unsupported/Open) | Dispatched | the `input=2` engine-byte gate and the tick's pending-voice prolongation gate `[engine+0x1b]` |
| `rt` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d715c; handler RVA 0x15d3a0 (0x200 bytes); reads `omitblankline` (0x7de4c4) only | `crysirror-artemis` `Machine::break_text_line` | Dispatched | the message-text line break (`改行`; `system/adv/message.lua:166-168` `rt2()`, `system/adv/adv.lua:487-489`). `omitblankline` text is compared with `"0"` (0x4aa770 against 0x7d7f1c) and negated (0x15d457) into `[engine+0x10]+0x5c` vtable +0xd4; on the immediate path (second dispatcher argument zero, 0x15d4fb) the body also copies its own 0x40-byte tag (vtable 0x7d7148) into `[[engine+0x74]+4][[engine+0x3450]]`. The flag's consumer is the view's own fitting/draw path, still Open |
| `scein` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7160 | — | Refused visibly | PS Vita SCE platform API |
| `sceout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7168 | — | Refused visibly | PS Vita SCE platform API |
| `fontdefault` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7170 | adapter VM state: the default text sheet and the face stack's bottom (`Machine::default_font`) | Dispatched | accepts the `font` record vocabulary, applies it to the selected container and clears that container's stack; `/font` falls back to it. The native default-face/cache binding is not isolated |
| `fontinit` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d717c | `font_library` / `text_measurement` | Dispatched | loads `file` under `name`; the retail boot never calls it (no `fontinit` in any `.iet`/`.asb`, one Lua call: the attribute-less `e:tag{"fontinit"}` at `system/ui/config.lua:230`, which needs the native default-face reset before it can be handled) |
| `/font` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7188 | adapter VM state: the per-container sheet stack (`Machine::font_stacks`) | Dispatched | pops the sheet the matching `font` replaced, or the `fontdefault` sheet; with neither it logs and leaves the sheet unchanged. The native face-stack form is not isolated |
| `scetween` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7190; handler RVA 0x15e2c0; reads `mode`/`type`/`param`/`ease`/`diff`/`time`/`msec`/`delay`/`randomdelay` only | adapter VM state: per-container transition tracks (`in`/`out`/`show`/`hide` maps `[engine+0x3550]`..`+0x3568`, keyed by the current container id) and renderer backlog tracks (`backlog_down_in`/`backlog_down_out`/`backlog_up_in`/`backlog_up_out` at `[[engine+0x6c]+0x2bc]`..`+0x2e0`) | Dispatched | the draw path that plays the tracks is Open; an absent or unknown `ease` leaves the native ordinal slot uninitialized (only written on a match), so that branch fails by name |
| `prohibit` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d719c | — | Dispatched | `head`/`foot` are stored on the current message container `[engine+0x3450]`; the text-layer consumer stays Open with the layout |
| `indent` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d71a8 | — | Dispatched | `pair`/`nest`/`logicalrange`/`range` are stored per container; the text-layer consumer stays Open |
| `wordparts` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d71b0 | — | Dispatched | `parts` is stored per container; the text-layer consumer stays Open |
| `ruby` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d71bc; handler 0x1618d0 | adapter VM state: opens the global ruby block (`[engine+0x3574]`/`[engine+0x358c]`); a nested `ruby` is the logged no-op at 0x7de7d4 | Dispatched | the ruby layout/draw path (vtable `+0xd0` fitting) stays Open |
| `/ruby` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d71c4; handler 0x161a60 | adapter VM state: pairs base+ruby text into the container's `MessageText` and republishes the `TextRun`; an unmatched `/ruby` is the logged no-op at 0x7de7fc | Dispatched | the ruby layout/draw path stays Open |
| `link` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d71cc | adapter VM state: the open span (`Machine::open_link`) over the container text | Dispatched | `label` is the jump target and `file` an optional script; the span closes at the container text end. Pixel hit-testing needs the shared text layout, so the span model is VM state |
| `/link` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d71d4 | adapter VM state: closes the span into `Machine::links` | Dispatched | an unmatched `/link` logs and records nothing (the `ruby` pair's shape). The handler body is not isolated |
| `linkreset` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d71dc | adapter VM state: clears `Machine::links` and the open span | Dispatched | reads no attribute |
| `linkenable` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d71e8 | adapter VM state: the span switch (`Machine::links_enabled`, per-span `enabled`) | Dispatched | toggles one span by `id`=label, or every span when `id` is absent |
| `linkdisable` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d71f4 | adapter VM state: the span switch (`Machine::links_enabled`, per-span `enabled`) | Dispatched | toggles one span by `id`=label, or every span when `id` is absent |
| `chgmsg` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7200; handler RVA 0x162590; reads `stack`/`id`/`layered` only | adapter VM state: current message-container id, stack and per-container draw mode (`layered`, 0x5dca30), published as `s.current_message_layer` | Dispatched | container record and layout (position, size, style, text area; default copied from `[this+0x347c]`) stay Open with the text tags; the draw path consuming `layered` and `id`-less minting (0x57ed00) stay Open |
| `/chgmsg` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7208; handler RVA 0x162ba0 | adapter VM state: container stack pop and id republish | Dispatched | an empty stack is the native logged error (file 0x3de870), not a failure |
| `backloglayer` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7210 | adapter VM state: the backlog draw layer (`Machine::backlog_layer`) | Dispatched | `id` names the layer node the backlog surface draws into; the shared scene has no backlog surface, so the binding is VM state |
| `writebacklog` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7220 | — | Dispatched | the `mode` cell `[engine+0x35c8]` is stored; the backlog writer consumer is Open |
| `glyph` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7230; handler RVA 0x164000; reads `layer`/`left`/`top`/`rplayer`/`rpleft`/`rptop`/`homing` only | adapter VM state (`Machine::glyphs`, `GlyphRecord`) | Dispatched | one record per message-container id: the map at `[engine+0x35dc]` is keyed by the selection `[engine+0x3450]` (`chgmsg`'s string), `layer` copies the name into the record and sets its enabled byte, `left`/`top`/`rpleft`/`rptop` are `atoi` (0x6cbcef), `rplayer` is a layer name, and `homing` is the string compared against `"0"` (0x164952, `[record+4]`); a call without `layer` is the framework's `glyph_del` and only clears the enabled byte (`system/extend/adv_mw.lua:187-201`). The handler draws nothing; the per-frame pointer placement that reads the record stays Open |
| `ime` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7238 | — | Fails visibly (Open) | IME session binding not established; the corpus census calls it 0 times, and `input` is a `wait`/`trans` attribute (0x7de428/0x173124), not a tag row — the retail `click2` stop is `@`'s pointer click wait, not a text box |
| `automode` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d723c | — | Dispatched | `allow`/`layer`/`stopbyclick`/`stopbystop`/`syncse` are stored and `exec mode=` toggles the switch; the auto-mode pump is not modelled |
| `alreadyread` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7248 | — | Dispatched | the `mode != "0"` cell `[engine+0xaa8]` is stored; the read-mark consumer is not modelled |
| `hide` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7254 | — | Dispatched | `allow` `[engine+0x35a4]` and the `window` list `+0x35a8` are stored; the window-button consumer is not modelled |
| `exec` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d725c | — | Dispatched | `automode`/`skip` toggle the runtime switch; `rclick`/`hide`/`backlog`/`fullscreen`/`minimize` fail by name (no window request surface); no process starts |
| `lyc` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7264; handler 0x166f90; reads `file`/`width`/`height`/`color`/`mask`/`id` only | `mount_asset_provider` (pack entries) + `HostServices::submit` | Dispatched | `id` is the native 32-bit signed int (`atoi`), mapped bit-for-bit onto the shared `u32` handle (the corpus passes `-273`); a script path without extension gets the platform `.png` (`rule_ext`, `system/csv_windows.tbl`) appended; a name the pack does not hold keeps the native empty node (the handler inserts the tree node without testing the entry and its only "file not found" report at 0x16759f is the no-`file` arm) — the retail `game_start` queues `file=":bg/white"` (`system/ui.asb:357`) and no volume carries it, while the framework's own white sheet is `system/csv_windows.tbl` `["white"] = ":bg/bg99b"` (`image/bg/bg99b.png`); the miss is named in `Machine::image_misses` and the engine log, nothing is drawn; `width`/`height`/`color`/`mask` fail by name until a shared solid-colour or masked layer exists; `path` composes in Lua (`system/adv/image.lua:29,41`) and is not a native `lyc` field |
| `lydel` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7268; handler 0x167e80 hands `id` to the layer-tree walker 0x1dc890 (no `atoi`) | `HostServices::submit` (`RemoveVisual`) | Dispatched | an integer id removes the matching scene layer; a dotted path (`{"lydel", id="500.100"}`, `system/ui/backlog.lua:256`) names a tree node the flat handle cannot address and removes no shared visual; an unresolved node erases nothing natively either |
| `lyrename` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7270; handler RVA 0x168000; reads `id` (0x7de38c) and `to` (0x7dea64) | adapter VM state: one node, two tree keys (`Machine::layer_aliases`, resolved by `node_key`) | Dispatched | the body resolves `id` through the layer-tree walk (vtable +0xa0), logs a miss with `「指定されたレイヤーが見つかりません。」` (0x3dea68) and returns without inserting, then inserts the **same** node under `to` through vtable +0xb4 (0x1681fc) — the insert `lyc` uses — so the tree holds one node under two keys; the node's own id is not rewritten. The adapter records the second key as an alias on the one node, so a sheet written through either name lands on the same layer and the original `id` keeps resolving; a by-value copy would have diverged on the first `lyprop`. How the native erase treats an aliased entry when `lydel` fires is unestablished, so the adapter removes the node and every alias naming it. The only corpus site is commented out (`system/extend/image_sys.lua:63`) |
| `lyprop` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d727c; handler 0x168e50 | adapter VM state (`Layer::properties`, `LYPROP_ATTRIBUTES`) + `HostServices::submit` | Dispatched | the sheet is stored per layer and `alpha` (0–255) reaches the retained `Sprite` tint; geometry/text properties stay verbatim until a shared transform/text surface exists |
| `lyshader` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7284 | — | Refused visibly | D3DX9 custom shader profile has no shared shader path |
| `lyevent` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7290; handler 0x16a460; reads `id`/`type`/`mode`/`penetration` | adapter VM state (`Machine::layer_events`, `LayerEvent`) | Dispatched | one record per tag keyed by the event `type` and the layer id; the six `type` names sit at 0x3deb54..0x3deb80 and are the only accepted values; the wrapper's sibling `click`/`over`/`out`/`dragin`/`drag`/`dragout` keys ride along (`tcopy`, `system/adv/keyconfig.lua:442-498`) and are accepted as transport; `mode` is `init`/`reset`/`enable`/`disable` (0x3de518/0x3d8538/0x3deb94/0x3deb9c) and only `init` is modelled — the other three fail by name; the hit pump is modelled in `Machine::pump_input` (pointer move sends `rollout`/`rollover`, a press sends `click` before the same step's key push) and reads the hit area from the sheet: the layer's `clip` extent at its nearest ancestor's `left`/`top`, because `csvbtn3` places the button on the parent (`system/ui/button.lua:63`) — the native walk itself is not located |
| `lydrag` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7298; handler RVA 0x16b940 (0x150 bytes); reads `id` only | — | Fails visibly (Unsupported) | the body resolves the node and calls the node method at vtable +0x88 (the native editor's drag handle); the adapter has no pointer-drag editor surface. Both corpus sites are commented out (`system/adv/button.lua:496,590`) |
| `lyedit` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d72a0; handler RVA 0x16ba90 (0x310 bytes); reads `id` only, then hands the tag map to the node method at vtable +0x110 | — | Fails visibly (Unsupported) | the node method consumes `mode` (`add`/`multiply`/`negative`) and `color` (`system/adv/image.lua:284-286`); the shared sprite carries one multiply tint, so no blend-mode or layer-colour destination exists |
| `lysave` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d72a8 | `begin_canvas_image` / `begin_layer_prefix_image` family | Dispatched | — |
| `lytween` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d72b0; handler RVA 0x16c600; reads `id`/`param`/`from`/`to`/`time`/`msec`/`delay`/`ease` | adapter VM state (`Machine::tweens`) + `lyprop`'s sheet and sprite-tint path | Dispatched | `param` is one of `alpha`/`left`/`top`/`xscale`/`yscale`/`rotate` (0x7d8060/0x7d8008/0x7d8010/0x7d8110/0x7d8118/0x7d8068); `from`/`to` parse with `atof` (0x6c879f), `time`/`msec` and `delay` with `atoi` (0x6cbcef); the animation samples with the frame list at 0x14f644 and publishes each value as the `lyprop` its own completion synthesises (literal at 0x16e969); only the unshaped curve and `easeout_quad` are modelled against the thirty names at 0x3de59c..0x3de76c; the record also carries the caller's own property key — `tween_loop` (`system/adv/image.lua:494-513`) folds `param`/`from`/`to` into a copy and leaves `alpha="0,255"` in place, so the retail `systween alpha="0,255"` (`ui.asb` item 267) arrives with both — which `TWEEN_ATTRIBUTES` accepts as transport, `zoom` becoming two tags (`xscale`, `yscale`); the completion callback (`handler`/`file`/`label`/`function`) is captured and dispatched with its caller keys including `no` (`sback_delay`, `system/ui/sceneback.lua:162,169-176`), while the loop family (`loop`/`repeat`/`yoyo`/`loopdelay`/`sync`/`delete`) fails by name |
| `lytweendel` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d72b8; handler RVA 0x16eb50 | adapter VM state (`Machine::tweens`) | Dispatched | removes every `lytween` record of the named layer id; the layer property keeps the last sampled value |
| `tweenset` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d72c4; handler RVA 0x16f140 (0xc0 bytes), reads no attribute | `crysirror-artemis` `Machine::open_tween_set` | Dispatched | when `[engine+0x3608]` is null the body allocates a 0x18-byte record (vtable 0x7d734c, self-linked list sentinel at `+4`, 0x16f1de/0x16f1e0) and stores it; the call is idempotent. `lytween` branches on the cell twice (0x16de96, 0x16e629: it skips the node's own start at vtable `+0x50` and joins the set, recording the id in `[engine+0x360c]` at 0x16e6e5), and `/tweenset` (0x16f200) destroys the record (`0x1356c0`), clears the cell (0x16f243) and walks the id list. The pair batches several tweens onto one property (`system/extend/image_fg.lua:296-300`, `system/adv/image.lua:522-545`) |
| `/tweenset` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d72d0; handler RVA 0x16f200 | `crysirror-artemis` `Machine::close_tween_set` | Dispatched | destroys the `[engine+0x3608]` record and starts the joined `lytween` records (tests `artemis_tweenset_defers_the_batch_until_it_closes`, `artemis_tweenset_without_an_open_set_is_a_no_op`) |
| `anime` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d72dc; handler RVA 0x16f560 (registered by `push 0x7d86dc` at 0x14b050, `mov edx, 0x56f560` at 0x14b071); reads `mode` (file 0x3dceb0, against `init`/`add`/`end`) and, per mode, `file` (0x3d7668), `mask` (0x3dd65c), `loop` (0x3d7660), `id` (0x3dcf8c), `time` (0x3dd034) | adapter VM state (`Machine::animations`, `Animation`) | Dispatched | one frame timeline per `id`: `init` opens `file`, counts `loop` and contributes the frame at 0 ms, `add` appends its own `file` at `time`, `end` stores the length; the three misses are native no-ops (no `file` → file 0x3dd624; unknown `id` → 0x3dd808; unknown `mode` → 0x3dd834). `clip` is the wrapper's rect (`system/extend/adv_mw.lua:188-190`) with no literal in the body. The handler builds a texture and draws nothing; the per-frame sampler is not located |
| `animedel` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d72e4; registered on `0x567e80` (`mov edx, 0x567e80` at 0x14b0d7), the body `lydel` uses | adapter VM state + `HostServices::submit` (`RemoveVisual`) | Dispatched | the shared layer-tree deleter erases the named node; the timeline under the same id is dropped with it |
| `setonclick` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d72f0 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `delonclick` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d72fc | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `setonrollover` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7308 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `delonrollover` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7318 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `setonrollout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7328 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `delonrollout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7338 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `setondragin` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7348 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `delondragin` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7354 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `setondrag` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7360 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `delondrag` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d736c | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `setondragout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7378 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `delondragout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7388 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `setonpush` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7398 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `delonpush` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d73a4 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `setonautomodein` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d73b0 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `delonautomodein` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d73c0 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `setonautomodeout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d73d0 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `delonautomodeout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d73e4 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `setoncommandskipin` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d73f8 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `deloncommandskipin` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d740c | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `setoncommandskipout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7420 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `deloncommandskipout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7434 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `setoncontrolskipin` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7448 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `deloncontrolskipin` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d745c | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `setoncontrolskipout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7470 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `deloncontrolskipout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7484 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `setonhidein` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7498 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `delonhidein` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d74a4 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `setonhideout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d74b0 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `delonhideout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d74c0 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `setonbacklogin` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d74d0 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `delonbacklogin` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d74e0 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `setonbacklogout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d74f0 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `delonbacklogout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7500 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `setonwindowbutton` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7510 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `delonwindowbutton` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7524 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `setondirchg` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7538 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `delondirchg` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7544 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `setonvideofinish` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7550 | adapter VM state + shared media completion (`src/vm.rs` `fire_video_finish`) | Dispatched | one callback record per event; `onVideoFinish` runs once when `video` reaches `MediaPhase::Ended` (`video`, resolved 2026-12-12) |
| `delonvideofinish` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7564 | adapter VM state | Dispatched | removes the video-finish callback record; a later `video` completion fires nothing |
| `setonsoundfinish` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7578 | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `delonsoundfinish` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d758c | — | Dispatched | the record is stored and `delon*` removes it; one handler serves the whole family (set 0x1708b0 / del 0x171b00); the `push` key record and the six `lyevent` layer events are pumped (`Machine::pump_input`), the other event seams are not |
| `flip` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75a0; handler 0x172810 | host presents one frame at the `VmAdapter::step` boundary | Dispatched | — |
| `trans` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75a8; handler RVA 0x172830; reads `type`/`time`/`rule`/`vague`/`input` only | adapter VM state: the request record (`Transition`, `[engine+0x3604]`); only the instant form arms `[engine+0xacc]` (0x17295c) and yields, the timed forms return to the stream | Dispatched | the pixel transition has no shared surface; the `input="2"` engine-byte gate is refused by name |
| `takess` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75b0 | `begin_canvas_image` / `begin_layer_prefix_image` family | Dispatched | — |
| `savess` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75b8 | `begin_canvas_image` / `begin_layer_prefix_image` family | Dispatched | — |
| `splay` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75c0; handler RVA 0x173bd0; reads `file`/`loop`/`gain`/`pan`/`buffer`/`time` only | `begin_audio_resource` / `begin_encoded_audio_resource` + `audio_playing` / `audio_info` | Dispatched | `buffer` has no shared decoder counterpart; the loader's use of it is not isolated |
| `sfadein` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75c8; handler RVA 0x174490; reads the `splay` record (`file`/`loop`/`buffer`/`time`/`gain`/`pan`); without `file` the live pair `time`/`gain` | `begin_encoded_audio_resource` + `AudioParameters::fade_ms`; `AudioRequest::FadeGain` on the live channel | Dispatched | with `file` the tag is `splay` and `time` is the play fade; without `file` it ramps the live voice to `gain` (absent = unity) |
| `sfadeout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75d0; body not isolated; reads `time` | `AudioRequest::Stop` with `time` as `fade_ms` | Dispatched | the record is the stop record's (`sstop`): ramp to silence over `time`, then retire the voice; the unread curve stays `audio record` |
| `sstop` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75dc; handler RVA 0x174320; reads `time` only | `begin_audio_resource` / `begin_encoded_audio_resource` + `audio_playing` / `audio_info` | Dispatched | `time` is the millisecond fade handed to the stop call 0x53cbb0 (`system/media/bgm.lua:55-67` writes it) |
| `sxfade` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75e4; handler RVA 0x174490; reads `file`/`loop`/`buffer`/`time`/`gain`/`pan` | `begin_encoded_audio_resource` + `AudioParameters::fade_ms` | Dispatched | the cross-fade is the `time` fade-in of the play it starts on the BGM channel |
| `sfade` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75ec; handler RVA 0x174be0; reads `time`/`gain` only | `AudioRequest::FadeGain` on the BGM channel | Dispatched | the ramp waits on a play still preparing, so it targets the voice that play publishes |
| `span` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75f4; handler RVA 0x174f30; reads `pan`/`time` only | `AudioRequest::SetPan` on the BGM channel, submitted after the `splay` publication | Dispatched | — |
| `seplay` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d75fc; handler RVA 0x175280; reads `file`/`loop`/`gain`/`buffer`/`id`/`skippable` | `begin_audio_resource` / `begin_encoded_audio_resource` + `audio_playing` / `audio_info` | Dispatched | `id`/`skippable` have no shared counterpart: accepted and recorded, not refused, because every framework SE writes them (`system/media/sound.lua:91`; the `btn_over` → `se_active()` path sends `id="901"`) — mapping them stays `audio record` |
| `sefadein` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7604; body not isolated; reads the `seplay` record; without `file` the live pair `id`/`time`/`gain` | `begin_encoded_audio_resource` + `AudioParameters::fade_ms`; `AudioRequest::FadeGain` on the SFX channel | Dispatched | `id` is recorded (no shared SE registry); the rest is the `seplay`/`sefade` record |
| `sefadeout` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7610; body not isolated; reads `id`/`time` | `AudioRequest::Stop` on the SFX channel with `time` as `fade_ms` | Dispatched | `id` is recorded (no shared SE registry); the stop targets the one SFX channel |
| `sestop` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d761c; handler RVA 0x175fb0; reads `id`/`time` only | `begin_audio_resource` / `begin_encoded_audio_resource` + `audio_playing` / `audio_info` | Dispatched | `id` resolves in two SE registries natively (`[engine+0x3968]`, `[[engine+0x74]+0x3c]`); the shared mixer has one SFX channel, so it is recorded, not mapped; `time` is the fade |
| `sefade` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7624; handler RVA 0x176360; reads `id`/`time`/`gain` | `AudioRequest::FadeGain` on the SFX channel | Dispatched | `id` is recorded (no shared SE registry); the ramp waits on a play still preparing |
| `sepan` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d762c; handler RVA 0x1768a0; reads `id`/`time`/`pan` | `AudioRequest::SetPan` | Handled | the pan targets the live channel and shares `SetPan` with `span`; the SE record stays id-keyed on the adapter side, and the shared mixer has no SE registry |
| `voice` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7634; handler RVA 0x176de0, which delegates to `seplay` (0x576e17) with the same map | `begin_audio_resource` / `begin_encoded_audio_resource` + `audio_playing` / `audio_info` | Dispatched | shares `seplay`'s `id`/`skippable` gap |
| `/voice` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d763c; handler RVA 0x176ec0; reads no attribute | `begin_audio_resource` / `begin_encoded_audio_resource` + `audio_playing` / `audio_info` | Dispatched | the body copies the tag into the voice queue (0x176efd) and returns; a name outside its (empty) vocabulary fails by name |
| `video` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7644 | `HostServices::media_reader` / `media_request` / `media_frame` / `media_image` / `media_info` / `media_audio_clock` (`src/video.rs` `VideoTask`) | Dispatched | parses `file`/`skip`/`input`/`loop`/`gain`/`audio`, opens a random-access stream from the mounted pack or client storage, publishes a fullscreen sprite and polls the shared media clock to `MediaPhase::Ended`/`Stopped`; `setonvideofinish` fires on completion (`video`, resolved 2026-12-12) |
| `vibrate` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d764c | — | Refused visibly | device vibration outside the host contract |
| `if` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7654; handler 0x17d3f0; appender 0x1ac260 | adapter control flow: the dispatcher `$` substitution (0x155520..0x1555ed) and the branch indices the appender writes | Dispatched | operators other than `!=` stay Open |
| `elseif` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7658; handler 0x17d3f0 | as `if`; the appender rewrites the open condition `index` (0x1ac557) | Dispatched | as `if` |
| `loop` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7660 | adapter VM state: the per-frame+label pass counter (`Machine::loop_counts`) | Dispatched | `label` + `count`; the body runs exactly `count` times, then the counter clears. The native grammar is not isolated |
| `file` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7668; handler RVA 0x17d550 (0x690 bytes) | — | Fails visibly (Unsupported) | the body dispatches on `command`: `copy` reads `src`/`dst`, `delete` reads `target`, and a third arm clears a cache. The corpus uses `delete` only (`system/adv/fileio.lua:91,276`); deleting under the game install is outside the service contract, and `ClientStorage` is the only write authority. The `file` *method* (`e:file`) is a different surface and stays Handled |
| `httpget` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7670 | — | Refused visibly | network request |
| `httppost` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7678 | — | Refused visibly | network request |
| `purchase` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7684 | — | Refused visibly | storefront platform service |
| `trophy` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7690 | — | Refused visibly | trophy platform service |
| `macroadd` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d7698 | adapter VM state: the dynamic tag table (`Machine::macros`) | Dispatched | `name` + `label` (and optional `file`); the name expands to the jump target in the dispatcher. The native registration form is not isolated |
| `macrodel` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d76a4 | adapter VM state: removes one registration | Dispatched | `name`; an unknown name fails by name |
| `EXIT` | native tag | `artemis-iet-v1`, `artemis-asb-v1` | `exe` 0x3d76b0 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
counts over 277 scripts) is Lua-side, not native, and is listed here to size the
porting work. Each one is a `tags.<name>` handler the adapter dispatches to the game's own
Lua, so its `Connected behaviour` is that dispatch, not a native route:

| Native API id | Purpose | Profile | Evidence | CrySirror API | Connected behaviour | Remaining gap |
| --- | --- | --- | --- | --- | --- | --- |
| `text` | `.ast` command | `artemis-ast-lua51` | 28,240 uses; `tags.text` in `system/extend/script.lua` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `name` | `.ast` command | `artemis-ast-lua51` | 15,518 uses; `tags.name` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `vo` | `.ast` command | `artemis-ast-lua51` | 9,997 uses; `tags.vo` (`voice`/`/voice` native tags) | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `fg` | `.ast` command | `artemis-ast-lua51` | 4,443 uses; `tags.fg` (`extend/image_fg.lua`) | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `rt2` | `.ast` command | `artemis-ast-lua51` | 4,408 uses; `tags.rt2` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `msgoff` | `.ast` command | `artemis-ast-lua51` | 3,311 uses; `tags.msgoff` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `bg` | `.ast` command | `artemis-ast-lua51` | 3,193 uses; `tags.bg` (`extend/image_bg.lua`) | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `se` | `.ast` command | `artemis-ast-lua51` | 1,272 uses; `tags.se` (`media/se.lua`) | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `ex` | `.ast` command | `artemis-ast-lua51` | 1,222 uses; `tags.ex` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `lvo` | `.ast` command | `artemis-ast-lua51` | 820 uses; `tags.lvo` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `bgm` | `.ast` command | `artemis-ast-lua51` | 799 uses; `tags.bgm` (`media/bgm.lua`) | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `cgdel` | `.ast` command | `artemis-ast-lua51` | 758 uses; `tags.cgdel` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `extrans` | `.ast` command | `artemis-ast-lua51` | 679 uses; `tags.extrans` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `excall` | `.ast` command | `artemis-ast-lua51` | 405 uses; `tags.excall` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `layer_reset` | `.ast` command | `artemis-ast-lua51` | 270 uses; `tags.layer_reset` (native `lydel`) | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `sceneend` | `.ast` command | `artemis-ast-lua51` | 197 uses; `tags.sceneend` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `scenestart` | `.ast` command | `artemis-ast-lua51` | 191 uses; `tags.scenestart` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `eval` | `.ast` command | `artemis-ast-lua51` | 35 uses; `tags.eval` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `gotitle` | `.ast` command | `artemis-ast-lua51` | 19 uses; `tags.gotitle` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `select` | `.ast` command | `artemis-ast-lua51` | 17 uses; `tags.select` (`adv/select.lua`) | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `movie` | `.ast` command | `artemis-ast-lua51` | 11 uses; `tags.movie` (`media/movie.lua`) | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `quake2` | `.ast` command | `artemis-ast-lua51` | 5 uses; `tags.quake2` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |
| `msgon` | `.ast` command | `artemis-ast-lua51` | 1 uses; `tags.msgon` | game framework `tags.<name>` on shared `crysirror-lua` | Dispatched to the game Lua | — |

`CLua` bound methods: the executable's contiguous name table (44) plus the five
names the scripts call that the table omits (`var`, `tag`, `file`, `random`,
`debug`). The Lua framework calls 28 of the static names on the `e` object; the
rest exist only in the table. `Connected behaviour` and `Remaining gap` are the
enforced route in `crates/crysirror-artemis/src/host_map.rs`.

| Native API id | Purpose | Profile | Evidence | CrySirror API | Connected behaviour | Remaining gap |
| --- | --- | --- | --- | --- | --- | --- |
| `e:include` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0308 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `e:setHttpResponse` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0318 | — | Refused visibly | network response injection |
| `e:debugSkip` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0328; def 0x1bc13d, body 0x1bea40 | adapter VM state: `index`/`label` target, fast-forward and one-shot `onDebugSkipOut` | Dispatched | a target past the frame end lands on the frame end; the native skip executes commands in skip mode, this adapter fast-forwards without dispatching |
| `e:now` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0334 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `e:getFrameNumber` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0338 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `e:isFileExists` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0348 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `e:convertEncoding` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0358 | adapter control flow: `src/bindings.rs` `Host::call` converts `{from, to, source}` through `encoding_rs` (SHIFT_JIS/GBK/UTF-16LE/UTF-16BE/UTF-8; other labels default to UTF-8) | Dispatched | — |
| `e:enqueueTag` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0368 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `e:setMagicPath` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0374; def 0x1bc0ed, body 0x1bfef0 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `e:setEventFilter` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0384; def 0x1bc0bb, body 0x1c1680 | adapter control flow over shared `crysirror-lua`: stores the function at `CLua+0x2c` | Dispatched | the native event dispatcher that consumes the slot is not modelled |
| `e:setTagFilter` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0394; def 0x1bc0c5, body 0x1c1640 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `e:getScriptStatus` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e03a4; def 0x1bc0a7, body 0x1c1700 | adapter VM state: the status cell `[engine+0xb60]` | Dispatched | — |
| `e:setLogFilter` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e03b4; def 0x1bc0b1, body 0x1c16c0 | adapter control flow over shared `crysirror-lua`: stores the function at `CLua+0x34` | Dispatched | the native log dispatcher that consumes the slot is not modelled |
| `e:getScriptWaitReason` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e03c4; def 0x1bc093, body 0x1c1830 | adapter VM state: table of the five native reason fields (`time`/`textTween`/`textClearTween`/`sound`/`video`); none is driven by the adapter waits, so the table is empty | Dispatched | native tween/sound/video reason sources |
| `e:setScriptStatus` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e03d8; def 0x1bc09d, body 0x1c17e0 | adapter VM state: writes `[engine+0xb64]`/`[engine+0xb60]` | Dispatched | — |
| `e:setScriptStack` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e03e8; def 0x1bc07f, body 0x5c23d0 | adapter VM state: applies the last entry's `index` to the running frame when its `file` matches | Dispatched | the body only writes the `+0xab0`/`+0xac8` cells; a different file is refused instead of recorded |
| `e:getScriptStack` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e03f8; def 0x1bc089, body 0x1c1b20 | adapter VM state: one `{index, file, reservedCommands}` table per frame, bottom-up | Dispatched | `reservedCommands` is empty: the adapter keeps no per-frame reserved-command queue |
| `e:restoreFontCache` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0408 | — | Fails visibly (Open) | body 0x1c2d70 hands one path to the native font-cache loader; the cache container layout is native |
| `e:getScriptBlock` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e041c; def 0x1bc075, body 0x5c2830 | — | Fails visibly (Open) | the body returns `{command, line, parameter}` for a `file`+`index` looked up in the engine block map at `+0xa74`; the adapter item stream keeps no native command ordinal map |
| `e:bindSurface` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e042c | adapter VM state: the resolved pack entry | Dispatched | the binding resolves at bind time and the decode is deferred to the first `lyc` |
| `e:setEventHandler` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0438; def 0x1bc061, body 0x1c2f20 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `e:unbindSurface` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0448 | adapter VM state: the resolved pack entry | Dispatched | erases one binding; an unknown path is the native map erase of nothing |
| `e:bindSurfaceAsync` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0458 | adapter VM state: the resolved pack entry | Dispatched | binds synchronously here; the async completion is the deferred decode boundary |
| `e:isLoadingSurface` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e046c | — | Dispatched | answers false: every binding completes at bind time, so nothing is ever loading |
| `e:clearSurfaceLoadQueue` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0480 | — | Dispatched | a no-op: no surface load queue exists here |
| `e:isPush` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0498 | `InputFrame` | Dispatched | — |
| `e:loadPngComments` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e04a0 | — | Fails visibly (Open) | native PNG comment container not established |
| `e:isDownEdge` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e04b0; def 0x1bc308, body 0x1c4190 | `InputFrame` (`buttons_pressed`) | Dispatched | engine-synthesised codes without a shared bit answer false |
| `e:isDown` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e04bc; def 0x1bc312, body 0x1c4110 | `InputFrame` (`buttons_down`) plus the `overrideKey` state words | Dispatched | engine-synthesised codes without a shared bit answer false |
| `e:isDecide` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e04c4 | `InputFrame` | Dispatched | — |
| `e:isUpEdge` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e04d0; def 0x1bc2fe, body 0x1c4210 | `InputFrame` release edge (previous down minus current down) | Dispatched | engine-synthesised codes without a shared bit answer false |
| `e:getTouchCount` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e04dc | `InputFrame` | Dispatched | — |
| `e:getMousePoint` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e04ec | `InputFrame` | Dispatched | — |
| `e:setUseMultiTouch` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e04fc | `InputFrame` | Dispatched | — |
| `e:getTouchPoint` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0510 | `InputFrame` | Dispatched | — |
| `e:setFlickSensitivity` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0520 | `InputFrame` | Dispatched | — |
| `e:setUseTouchHold` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0534 | `InputFrame` | Dispatched | — |
| `e:setUseGlobalCapture` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0544 | `InputFrame` | Dispatched | — |
| `e:overrideKey` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0558; def 0x1bc2ae, body 0x1c4860 | `InputFrame` gating: `(status & 0x3e) | 1` state words, all keys or one key | Dispatched | words last for the step that wrote them; the input-poll rewrite of `[engine+0x1f58]` is not isolated |
| `e:callShellExecute` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0564 | — | Refused visibly | external process |
| `e:initNis` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0578 | — | Refused visibly | NIS middleware |
| `e:dumpMemoryStatus` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0580 | — | Fails visibly (Open) | native memory report not established |
| `e:writeClipboard` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e0594 | — | Refused visibly | host clipboard write outside the service contract |
| `e:callOeAPI` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3e05c8 | — | Refused visibly | platform API |
| `e:var` | CLua bound method | `artemis-lua51-luabind` | script usage only; the static table omits it | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `e:tag` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3d7068 | adapter control flow over shared `crysirror-lua` | Dispatched | — |
| `e:file` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3d7668; def 0x1bc0fc, body 0x1bfc40 | pack entry bytes after `e:setMagicPath` resolution | Dispatched | a miss answers nil (the native body logs and answers nil); save-directory reads need a host filesystem surface |
| `e:random` | CLua bound method | `artemis-lua51-luabind` | script usage only; the static table omits it | adapter VM state: `src/bindings.rs` `Mt19937` (`[engine+0xa64]`, body 0x17ed00) | Dispatched | one draw per call, no argument; the seed source and range cells are not isolated, so the stream starts from MT19937's default seed and a replay is deterministic (`native denominator`; test `artemis_random_draws_from_the_engine_generator`) |
| `e:debug` | CLua bound method | `artemis-lua51-luabind` | `exe` 0x3d70a8 | — | Fails visibly (Open) | debug channel semantics not established |

### Names registered beside the 146-name table

The constructor registers these names individually, so they are native tags even
though the contiguous table does not hold them.

| Native API id | Purpose | Evidence | CrySirror API | Connected behaviour | Remaining gap |
| --- | --- | --- | --- | --- | --- |
| `var` | native tag | constructor `push` at 0x14ca36; handler RVA 0x178380; reads `name`/`data`/`system` | adapter VM state: the engine's own variable table, read back by `e:var` | Dispatched | `system=` queries other than `os`, `screen_width`, `screen_height`, `fullscreen`; `writelocal` and `var_exist` branches unread |
| `skip` | native tag | constructor 0x14c9xx family; handler RVA 0x165a20; reads `allow`/`unread` | adapter VM state: `TagFlags::skip` | Dispatched | the skip pump that consumes `allow`/`unread` is not modelled |
| `lua` | native tag | handler RVA 0xb7ee0 (the shared platform stub also used by `vibrate`/`purchase`/`trophy`) | — | Not registered | no script issues it as a tag; the `.iet` `[lua]` block is parser-level |
| `print` | native tag | handler RVA 0x15ccb0; reads only `data` (file 0x3d7d6c); issued by `tag{"print"…}` in `system/adv`/`system/init.lua` | shared `TextRun` through `HostServices::submit`: the container's `font`/`lyprop` record supplies face/size/area/colour, `simple-horizontal-v1` is the layout profile | Dispatched | the native fitting call (window vtable `+0xc8`/`+0xd0`) and its overflow branches (`0x7de448`, `0x7de48c`) are not modelled; ruby layout stays Open |
| `rp` | native tag | handler RVA 0x15d5a0; issued by `tag{"rp"…}` in `system/adv`/`system/extra` | adapter VM state: follows the `writebacklog` cell `[engine+0x35c8]` | Dispatched | the active backlog-annotation path renders `s.backlog.annotation` through 0x1b1e40, which is not modelled |
| `font` | native tag | handler RVA 0x15dca0; issued by `tag{"font"…}` in `system/adv/message.lua`, `system/ui` and by `set_textfont` with the whole `csv.font` record (`system/init.lua:429-465`) | adapter VM state (the container node's property sheet, `FONT_ATTRIBUTES`) plus the shared `font_library` when the face is a pack path | Dispatched | the parsed property sheet is stored on the container node's layer record; the vocabulary is the layer/text name table at `exe` file 0x3d6c08-0x3d6df2 plus the record keys the framework passes through (`show`/`stack`/`ruby`/`prohibit`/`indent`, evidenced by `system/csv_windows.tbl`); a face that is a pack path is opened through `font_library` and published under the canonical alias (see "Text faces" below); the face stack, glyph style, the native font-cache container and the draw path stay Open |

Text faces arrive as **pack paths**, not `fontinit` bindings:
`set_textfont` resolves the record's symbolic face through the `init` table
(`system/init.lua:443`, `font.face = font.face and init[font.face] or
'ＭＳ ゴシック'`; `system/csv_windows.tbl:29` is
`["font01"] = "font/VL-Gothic-Regular.ttf"`) and the boot's first text is
`base_fontcache` (`system/adv/cache.lua:290-304`), reached from
`system/first.iet:32-35` (`[calllua function="font_cache"]`), which queues
`chgmsg id="basefont.font01"`, `font face=init["font01"]`, `print`, `/chgmsg`.
The native `font` handler therefore opens the path through its font cache. The
`font` handler body is not disassembled here: the evidence is the script flow
above (a path face printed with no `fontinit` in the corpus) plus the engine's
cache vocabulary: `font_cache`, `loadFontCache`, `restoreFontCache`,
`_font_cache/`, `index.dat`, `ini.FontCacheSize` and `FONT_CACHE_SIZE`, with
the RTTI classes `CFont`, `CFontProperty`, `CRenderedFontFile` and
`CSystemFont` (`restoreFontCache` remains the Open cache row; `fontdefault`
and `/font` now keep the adapter's default sheet and face stack).
The adapter opens the same pack entry through the shared `font_library`, binds
the path to the canonical alias and defers the publication to the frame whose
`poll_fonts` reads the receipt; a face the pack cannot open fails by name.

`var` is the framework's variable channel: `e:tag{"var", name="game.os",
system="os"}` stores a system answer, `e:tag{"var", name="t.exit", data=(file)}`
stores a value, and `e:var(name)` reads it back (`system/init.lua:79-85`,
`system/adv/fileio.lua:262-271`). An unset name answers the string `"0"`; that
default is read from the framework's own guards rather than observed
(`fload_pluto` loads only when `p ~= "0"`, `image_sys.lua:31` seeds
`s.clickskip = "0"`), and is recorded as a open question.

The `system` subquery is a comparison chain inside the handler. Four entries
have their comparison and value read from the executable
(`crates/crysirror-artemis/src/host_map.rs` `SYSTEM_QUERIES`): `os` (compare
0x17a8d6) stores the literal `windows` (file 0x3df088); `screen_width`
(0x17a94b) and `screen_height` (0x17a9be) call 0x1434d0/0x1434e0, which return
the stage extent fields `[ecx+0x90]`/`[ecx+0x94]`; `fullscreen` (0x17aa31)
calls virtual slot +0x54 of the window object (`[this+0x10]+0x80`, vtable
0x3d6668, RTTI COL 0x863e88 → `CMainWindow@artemis`), which resolves to
0x126b90 (`mov al, [ecx+0x5c]; ret`); the same vtable's +0x50 (0x1f32f0)
toggles that flag with `WS_POPUP`/`SetWindowPos` for
`exec command="fullscreen"`. The value is the host's actual window state
(`HostServices::window_fullscreen`), not a constant; a host that publishes no
observation fails the query by name instead of assuming windowed mode. The
handler's remaining comparisons (`var_exist`, `delete`, `array`, `random`, the
string transforms, `unixtime`, `minimize`, message/backlog/layer/sound
queries, file queries, `get_exe_parameter`, `get_font`, …) stay Open.

### The used surface

The 2026-12-05 census of the installed title recorded 20 native tags and 28
`e:` methods (`native_tags_used=20`, `clua_used=28`). Every one has a decided
row; `crates/crysirror-artemis/src/host_map.rs` `USED_SURFACE` carries the
engine entry and `tests/vm.rs` freezes the state per name.

| Used native tag | Evidence (handler RVA) | State |
| --- | --- | --- |
| `@` | 0x15c320 | Handled: click wait through script status 1 and the click-wait events |
| `call` | 0x157ad0 | Handled |
| `calllua` | 0x158080 | Handled |
| `dialog` | 0x1590d0 | Unsupported: the handler builds a modal text-field dialog (`varname`/`textfield`/`textfieldsize`/`message`/`title`) through the window object; `HostServices` publishes no modal dialog surface |
| `exit` | 0x157f40 | Handled |
| `flip` | 0x172810 | Handled (host frame boundary) |
| `if` | 0x17d3f0 | Handled: `estimate` is substituted through the dispatcher `$` language (leading `$` runs the variable manager expression reader 0x1e47e0; `estimate="$t.load != 0"` becomes `1`/`0`) and read with C `atoi`; zero seeks the appender-written `index`. `elseif` shares the handler; `[else]`/`[/if]` are linked at load and not dispatched |
| `jump` | 0x1577a0 | Handled: resolves the container and the label into the running frame (0x144a30) and pushes nothing; a queue-dispatched jump to another container runs in a reserved frame over the issuing stream (`0x1cf561`) so its `[return]` lands back there |
| `load` | 0x15aa80 | Handled: `ClientStorage` `Mount::Save` read of the named `BOWS` slot plus `saveg.dat`/`system.dat`; validates every container before installing any record and fires `onLoad` |
| `lyc` | 0x166f90 | Handled: six native literals; a pack miss keeps the native empty node and is named in `image_misses`; `width`/`height`/`color`/`mask` refused by name |
| `lydel` | 0x167e80 | Handled: integer ids remove the scene layer; dotted tree paths (`500.100`) and absent nodes remove nothing |
| `lyprop` | 0x168e50 | Handled: property sheet stored, `alpha` reaches the sprite tint |
| `lytweendel` | 0x16eb50 | Handled: removes the `lytween` records of one layer id; the property keeps its last sampled value |
| `reset` | 0x15afe0 | Handled: no attribute; the third call clears the temporary variable class (`Bindings::clear_transient_variables`), the save discard and `ini.Boot` reload are named in the handler arm |
| `return` | 0x157df0 | Handled: pops one frame; a pop off an empty stack (`0x155c40`, `[engine+0xb78] == 0`) takes the handler's status-14 exit arm. `jump` (`0x144a30`) pushes nothing, so the frame a widget's `fn.push` jump leaves under its `[return]` is the dispatcher's reserved frame (`0x1cf561`, the second of the two `0x17eb20` call sites), not the jump's; `eq` is accepted and not interpreted |
| `seplay` | 0x175280 | Handled: `id`/`skippable` recorded (no shared SE registry); `file`/`loop`/`gain` reach the shared mixer |
| `sestop` | 0x175fb0 | Handled: `id` recorded, `time` becomes the stop fade |
| `sstop` | 0x174320 | Handled: `time` becomes the stop fade |
| `stop` | 0x157690 | Handled |
| `tag` | 0x157300 | Handled: splits the command text (`data`/`0`) on `\` (0x3d5ff8) and `,` (0x3d7d60), resolves the first field in the registry (`+0xa70`) and queues each command through the `e:tag` seam |
| `wait` | 0x15c480 | Handled: the five literals `input`/`se`/`time`/`video`/`scenario`; `time` engages the deadline cell and the status (1 for `input=1`, else 4); `se` holds while the id the channel carries is preparing or playing; `video`/`scenario=1/2` complete at the first tick (the `video` tag itself is `Route::Media` resolved 2026-12-12) |

| Used `e:` method | Evidence (name-table offset) | State |
| --- | --- | --- |
| `include` | 0x3e0308 | Handled: the name resolves through the `e:setMagicPath` table first (resolver 0x1aac10, the same one `isFileExists` uses) and then through the pack; an unbound `:name` is the resolver failure |
| `now` | 0x3e0334 | Handled |
| `isFileExists` | 0x3e0348 | Handled |
| `enqueueTag` | 0x3e0368 | Handled |
| `setTagFilter` | 0x3e0394 | Handled |
| `getMousePoint` | 0x3e04ec | Handled |
| `getTouchCount` | 0x3e04dc | Handled |
| `setFlickSensitivity` | 0x3e0520 | Handled |
| `setUseMultiTouch` | 0x3e04fc | Handled |
| `var` | script usage only; the table omits it | Handled |
| `tag` | `exe` 0x3d7068 + script usage | Handled |
| `debugSkip` | 0x3e0328 | Handled: `index`/`label` target, fast-forward and one-shot `onDebugSkipOut`; a target past the frame end lands on the frame end |
| `convertEncoding` | 0x3e0358 | Handled: `{from, to, source}` converted through `encoding_rs` (SHIFT_JIS/GBK/UTF-16LE/UTF-16BE/UTF-8) |
| `setMagicPath` | 0x3e0374; def 0x1bc0ed, body 0x1bfef0 | Dispatched: `":name/rest"` resolves through the name→prefix table |
| `getScriptStatus` | 0x3e03a4 | Handled: the `[engine+0xb60]` cell |
| `getScriptWaitReason` | 0x3e03c4 | Handled: the five-field reason table; the adapter's wait state is not surfaced in it yet, so it answers an empty table |
| `setScriptStatus` | 0x3e03d8 | Handled: writes `[engine+0xb64]`/`[engine+0xb60]`; the status transitions fire the click-wait events |
| `getScriptStack` | 0x3e03f8 | Handled: one `{index, file, reservedCommands}` table per frame, bottom-up; `reservedCommands` is empty |
| `restoreFontCache` | 0x3e0408 | Open: native font-cache container |
| `bindSurface` | 0x3e042c | Handled: the binding resolves at bind time; the decode is deferred to the first `lyc` |
| `setEventHandler` | 0x3e0438; def 0x1bc061, body 0x1c2f20 | Dispatched: 8 key literals write 7 engine slots; `onEnterFrame` fires at the step seam, `onClickWaitIn`/`onClickWaitOut` on the click-wait status transitions, `onSave` (`{file=…}`) before the save write, `onLoad` (`{file=…}`) after the `load` containers are read, `onDebugSkipOut` after a skip; `onInputEvent` has no trigger site in `.text` ❓ |
| `isDown` | 0x3e04bc | Handled: `InputFrame` down plus the `overrideKey` words; a code without a shared bit answers false |
| `isDownEdge` | 0x3e04b0 | Handled: `InputFrame` pressed mask and the `overrideKey` words |
| `isUpEdge` | 0x3e04d0 | Handled: previous down minus current down and the `overrideKey` words |
| `overrideKey` | 0x3e0558 | Handled: `(status & 0x3e) | 1` words for one key or the whole `0..=0x13f` range; the words last for the step that wrote them |
| `file` | `exe` 0x3d7668 + script usage | Handled: pack entry bytes after `e:setMagicPath` resolution; a miss answers nil |
| `random` | script usage only; the table omits it | Handled: one draw from the adapter's MT19937 (`[engine+0xa64]`, body 0x17ed00); the seed source and the engine's range cells are not isolated, so the stream starts from MT19937's default seed and a replay is deterministic |
| `debug` | `exe` 0x3d70a8 + script usage | Open: debug channel |

### Framework helpers the usage census reads as tags

The usage census lexes `name {` as a command head, so a framework function called
with table-call sugar (`eqtag{…}`, `bgm_play{…}`) lands in the "used but absent
from the table" bucket. Thirteen names were reported that way. None of them is a
native tag: a byte search of `launcher.exe` finds no occurrence of any name, while
the same search resolves the constructor's own literals exactly at the offsets
the inventory quotes (`splay` 0x3d75c0, `sstop` 0x3d75dc, `lyrename` 0x3d7270).
A name in no engine byte cannot be pushed at 0x148a70, so the adapter owes these
no native body — the closure column is the body's own native dependency, and
every name in it is a `Handled` row.

| name | definition | native closure | liveness | what the body does |
| --- | --- | --- | --- | --- |
| `eqtag` | `system/adv/func.lua:9` | — | live (41) | `e:enqueueTag(p)`; the queued name is the caller's own table `[1]` |
| `eqwait` | `system/adv/func.lua:465` | `wait` | live (6) | `wait(p, true)`; a bare number becomes `{time=…}`, `se` passes through |
| `pushTag` | `system/adv/system.lua:412` | `jump` | live (16) | appends to `scr.tagstack`; `popTag` (system.lua:420) jumps to `system/script.asb` `poptagNN` |
| `bgm_stop` | `system/media/bgm.lua:55` | `sstop` | live (7) | `sstop{time=…}` plus a deferred `sstop{time="0"}` when its wait is positive |
| `bgm_play` | `system/media/bgm.lua:10` | `splay`, `sxfade`, `span` | live (5) | `sxfade` while another BGM is live, `splay` otherwise, then `span` |
| `allsound_stop` | `system/media/sound.lua:36` | `sstop`, `sestop` | live (4) | `systemsound("stop")` fans out to BGM, one `sestop` per SE slot and per voice id |
| `gotoScript` | `system/adv/mainloop.lua:63` | `jump`, `var`, `call` | live (4) | `readScript` then `jump` to `system/script.asb` `main`; the error arm writes `var` and `call`s `error` |
| `se_play` | `system/media/se.lua:9` | `seplay` | live (1) | `csv.se` lookup, `:se/<file><soundext>`, `seplay(id, path, p)` |
| `system_se_play` | `system/media/sysse.lua:5` | `seplay` | live (1) | `:sysse/<file><soundext>`, `seplay(900+no, path, p)`, rotating below `init.sysse_limit` |
| `voice_play` | `system/media/voice.lua:34` | `seplay`, `setonsoundfinish`, `sefade` | live (1) | `seplay` then `eqtag{"setonsoundfinish", handler="calllua", function="voice_end"}`; a loop voice is faded with `sefade` |
| `del_cache` | (none) | — | undefined (1) | `clear_memory` (cache.lua:254) calls `tags.del_cache(e, param)` with the handler's own `e`/`param`, which are not in that scope; no `function tags.del_cache` exists in the pack — a shipped defect, not a tag |
| `menu_on` | (none) | — | commented (1) | the only occurrence is `--\t\ttags.menu_on(e)` (system.lua:242); the live siblings are `tags.menuon` (system.lua:180) and `menuoff` (system.lua:179) |
| `mw_faceimage` | `system/extend/image_fg.lua:575` | — | commented (1) | its definition and its only call sit inside the `--[[ ]]` block at image_fg.lua:549-606 (`face_view`, `mw_face`, `mw_faceimage`, `mw_facedel`) |

`host_map::FRAMEWORK_HELPERS` carries the same rows, and
`artemis_framework_helpers_are_lua_side` pins them: no name may enter the native
constructor table, every closure name must stay `Handled`, and the ten/two/one
liveness split is frozen. The liveness column is a statement about the `.lua`
source the census decodes; a `.asb` record is not decoded to source here, so a
stream-side call is outside what this table claims.

### The Ω batch's Open rows

The Ω census listed ten rows that were both `Open` and called by the shipped
corpus. One of them (`sepan`) was already Handled by the audio-fade batch. The
batch read each remaining handler's own bytes before deciding anything, because
the handler is the only source for the attribute vocabulary and for what the
body actually touches:

| tag | handler | established | decided |
| --- | --- | --- | --- |
| `goto` | 0x157230 | `tags.goto` (`system/extend/script.lua:109`) returns `1` unconditionally after `gotoScript`, and all four corpus sites are stream commands | Unsupported (shadowed); no corpus site queues `goto` |
| `dialog` | 0x1590d0, 0x630 bytes | five literals only (`varname`, `textfield`, `textfieldsize`, `message`, `title`); the two corpus sites pass `title`/`message` | Unsupported (modal dialog; no host surface) |
| `lydrag` | 0x16b940, 0x150 bytes | `id` only, then the node method at vtable +0x88; both corpus sites are commented out (`system/adv/button.lua:496,590`) | Unsupported (no pointer-drag editor) |
| `lyedit` | 0x16ba90, 0x310 bytes | `id` only; the node method at vtable +0x110 consumes `mode`/`color` | Unsupported (no blend-mode destination; the sprite carries one multiply tint) |
| `file` | 0x17d550, 0x690 bytes | `command` = `copy` (`src`, `dst`) / `delete` (`target`) / cache clear; the corpus uses `delete` only | Unsupported (no install writes; `ClientStorage` is the only authority) |
| `reset` | 0x15afe0, 0x50 bytes | no attribute; three engine resets | Dispatched: save discard + `ini.Boot` reload + the variable store's temporary-class clear (`[engine+0x64]` = the store the `var` handler reads, slot 0x13f880) |
| `rt` | 0x15d3a0, 0x200 bytes | `omitblankline` only, compared with `"0"`; one boolean into `[engine+0x10]+0x5c` vtable +0xd4 | Open: that method's effect is not isolated |
| `tweenset` | 0x16f140, 0xc0 bytes | no attribute; lazily builds the tween-set record at `[engine+0x3608]` | Open: which tags join the set, and when it applies, is not isolated |
| `lyrename` | 0x168000 | `id` and `to`; tree walk vtable +0xa0, miss reported through 0x3dea68, same node inserted under `to` through vtable +0xb4 | Dispatched as one node under two keys; the only site is commented out |

The five refusals are pinned by `artemis_decided_refusals_name_their_handler`,
which drives each tag and requires the answer to name the handler RVA. The four
rows that stay Open keep a reason that names what is missing and the offsets it
was read at, so the next batch starts from the body instead of from the table.

**Erratum 2026-12-10 (game batch).** Two of the four opened rows are now
dispatched, and the other two are narrowed. `tweenset` is the head of a batch
whose closer `/tweenset` (0x16f200) destroys the `[engine+0x3608]` record and
whose members are the `lytween` calls that branch on the same cell
(0x16de96/0x16e629) — the table's "which tags join the set" is answered by
those two branches, not by a tag list. `rt` is the message-text line break
(`改行`) with the two corpus sites named in the row above. `reset`'s first two
calls are identified (save-manager discard + `ini.Boot` reload) and only
`[engine+0x64]` vtable `+0x1c` is still unknown; `lyrename`'s tree half is
settled (one node under two keys, inserted through vtable `+0xb4`), and what
blocked it was the adapter's by-value node storage, not the native contract
(superseded by the erratum below). See the row table above and `layer path`.

**Erratum 2026-12-10 (tail batch).** Both remaining rows are dispatched.
`[engine+0x64]` is the variable store: its constructor 0x13eca0 installs
vtable 0x7d6b74, the `var` handler reads the same cell (0x17845e/0x17846a),
and slot 0x13f880 erases every name not prefixed `g.` (0x7d8304) or `s.`
(0x7d8308), so the third call is the temporary-variable clear — the same three
prefixes the save writer splits on. `lyrename`
lands as an alias on one node rather than a shared-ownership rewrite of the
layer map; how the native erase treats an aliased key is the one boundary the
alias leaves. `e:include` also resolves the magic
table before the pack lookup, which is what the retail chain needs: the ADV
stop at `main:205` is gone and the content chain draws its background and
foreground parts. The
`click2` stop that remains is not an input box either: `input` is a `wait`/
`trans` attribute (0x7de428/0x173124), never a tag row, and the corpus never
calls `ime`, so no retail text entry exists to route into a `TextRun` (§17.1).

### `if` / `elseif` and the `estimate` language

`[if estimate="$t.load != 0"][load file="$t.load"][/if]`
(`system/first.iet:40`) is the whole retail surface of the conditional tags.

* **Binding.** A substituted attribute value is evaluated before the handler:
  the dispatcher counts the leading `$` bytes of every value, strips them and
  hands the remainder to the variable manager's expression reader (accessor
  0x13eaa0, reader 0x1e47e0); the answer replaces the value, once per leading
  `$` (`$$name` re-evaluates the first answer). Values without a leading `$` are
  not touched. The pass covers every attribute of every tag, not only
  `estimate` — see `### $ substitution at dispatch (batch 10)`.
* **Handler.** `if` and `elseif` share handler 0x17d3f0. It reads `estimate`,
  reads its leading integer with C `atoi` (0x2cbcef), and when that integer is
  zero writes the `index` attribute's integer into the script cursor
  `[engine+0xac8]` (0x17d4f1); the interpreter loop reads that cell as the next
  item (0x14f845). Non-zero leaves the cursor advancing normally. The `!= 0`
  suffix of the retail line is therefore inert under `atoi`: the substituted
  leading integer is the branch predicate.
* **Branch linking.** The per-command appender (RVA 0x1ac260) resolves the
  structure while loading: `[if]` pushes the item's future index; `[elseif]`
  and `[else]` append a synthetic five-byte command `\x0bgoto` (name bytes at
  file 0x3d7060) at the end of the previous branch and rewrite the open
  condition's `index` to the next condition item; `[/if]` writes the open
  condition's `index` (unless an `else` intervened, 0x1ac8b4) and every pending
  synthetic jump to the item after itself. The synthetic jump runs the `goto`
  handler (0x157230), which also stores `index` into the cursor. Mismatched
  structure is a load error (messages at 0x7df7d8..0x7df8b0).
* **Expression surface.** Only `operand != operand` is established, with
  operands being dotted variable names, numbers and quoted strings; numeric
  comparison when both sides are numbers, textual otherwise. Any other
  operator fails by token.
* **Behaviour evidence (2026-12-12, gated real boot).** With the gate wired the
  boot leaves `first.iet:40` (label `game_start`, item 26 total) and the next
  stop is the framework itself: `system/first.iet:43`, `[calllua
  function="brand_logo"]`, failing at `system/extend/image_bg.lua:57`
  (`checkDashTime`: `r > 0` with `r` nil). The argument gap is *not* on the
  host surface: the failing call is `trans{ fade=1000, sys=true }`
  (`system/init.lua:349`) → `system/extend/image_sys.lua:41`, and a live
  probe shows `p.fade="1000"`, `init["bg_fade"]=1000`, `init["1000"]` nil, so
  stock Lua 5.1 answers `"1000"` from `time = init[time] or time` (line 38).
  The shared VM instead answers nil: its single-local-target assignment
  compiles the `or` into the destination register, the `GETTABLE` writes nil
  over `time`, and the fallback operand then reads the clobbered register.
  Isolated chunks through the same VM score `1000,2,nil,1000,nil` for
  `init[q] or q`, `local z = 1 z = 2`, the else-branch shape, the bare
  `or` chain and `t = init[t] or t` respectively — only the destination-alias
  assignment breaks. The idiom pervades the framework (`t = <lookup> or t`),
  so `brand_logo` and every later `trans` stop on it; recorded as
  `Lua or assignment` (fixed in the shared compiler,
  `crysirror-lua` `assign`, commit `dbe87a37`, outside this adapter's surface).

### `$` substitution at dispatch

The substitution is the dispatcher's, not the `if` handler's: it runs once per
dispatch over the tag's whole attribute map, before any handler is resolved
(framework `tags.<name>` filter or native body). 0x15550e takes the map at
`[tag+0x28]`, 0x155520 begins per-entry work, 0x155531 counts the leading `$`,
0x15558c copies the remainder into a temporary (0x4a7f70), 0x155618 calls the
variable manager accessor (0x13eaa0) once per `$`, and 0x155634 writes the
answer back over the value; 0x1556dc loops to 0x155520 while entries remain,
and only then does 0x1556eb resolve the handler (0x5bd2f0). Because `e:tag`
(0x1c0691) and the queued-tag path (0x14fbd7) both enter 0x154e70, the same
pass covers a stream tag and a queued one.

The retail sites outside `if` are
`system/ui.asb:333` `uitrans 0="$t.time"`, `system/ui.asb:264,329`
`bgm file="$t.bgm"`, `system/ui.asb:107,125` `calllua function="$t.lua"`
and `system/first.iet:40` `load file="$t.load"`. A bare word of an `.iet` item
(`[loading off logo]`) is the positional argument at that slot, i.e. an
attribute *value* in the native map, so it takes the same pass.

**Behaviour evidence (2026-12-08, gated real boot).** Before the pass the
`tags.uitrans` handler received `p["0"]="$t.time"` unreplaced; `uitrans(p)`
(`system/extend/image_sys.lua:125-130`) folded that text into `p.fade` and
`trans(p)` handed it to `checkDashTime` (`...:36-41`), whose `tn(time)` answered
nil, so `system/extend/image_bg.lua:57` compared a number with nil. With the
pass wired `title_windows`'s own `bgm` (`system/ui.asb:264`) becomes live as
well — `t.bgm` is `init.title_bgm` (`system/ui/title.lua:53`) — and the retail
`bgm_play` (`system/media/bgm.lua:21-39`) reaches `e:tag{"splay", …,
gain=(gain)}`, which the adapter's narrower `splay` vocabulary refuses.

### Screen transitions (`trans`, batch 6)

`trans{ fade=1000, sys=true }` (`system/init.lua:349`) is the first transition
the boot reaches: `trans()` (`system/extend/image_sys.lua:16`) queues
`{"trans", eq=1, type="1", input=1, time=1000}` through `tag()`
(`system/adv/func.lua:4-9`, `eq` selects `e:enqueueTag`), and `tags.trans`
(`system/adv/system.lua:248`) returns `0` for a transition it does not consume,
so the queued request is the native handler's. The framework's own wait for the
visible duration is a second queued tag — `eqwait{ time=(p.wait or 1),
input="0" }` (`system/extend/image_sys.lua:90`) — not part of `trans`.

The native handler (RVA 0x172830) opens with the debug-skip cell
`[engine+0x33d0]` (0x172867): a set cell returns without a transition. It reads
exactly five attribute literals — `type` (0x7de37c), `time` (0x7de434), `rule`
(0x7dec68), `vague` (0x7ded0c) and `input` (0x7de428) — and dispatches on
`type`:

* `"0"` (0x7d7f1c) is the instant switch: it writes status 4 unless the status
  cell already holds 13 (0x172915), stores the dispatch clock in the deadline
  cell `[engine+0xacc]` (0x17295c) and jumps to the shared tail (0x172962),
  whose timed-form byte is still 0, so `input` is never read on this form.
* `"1"` (0x7d7f18) is the alpha fade: `time` is read with C `atoi` (0x172a5e),
  a 0x90-byte fade object is allocated (0x1729fe) and its id stored at
  `[engine+0x3604]` (0x172ad0).
* `"2"` (0x7de378) is the rule transition: `rule` (0x172c49) and `vague`
  (0x172e05) are read, the rule sheet is opened through the 0x173380 region
  (the `.png` extension is appended when the name carries none, 0x1737c9, and
  the `GameDataPath` name literal at 0x17380c takes part in the resolution —
  the exact order is not isolated), and `time` (0x172eab) is the duration.

Any other `type` matches none of the three literals and leaves through the
shared tail at 0x17311a with neither a status nor a wait; the adapter refuses
that value by name rather than dropping the request silently.

Both timed forms reach the tail with the timed-form byte set and read `input`
last (0x173124). That step is a presence find (0x12bd10, no `atoi` inside)
followed by text compares, not an integer read: an absent key takes 0x173287
and writes status 2 (0x173296); the text `"0"` (0x7d7f1c) writes 4
(0x1731f2..0x173205); the text `"2"` (0x7de378) takes the same engine-byte gate
as the `wait` tag (0x1434f0 reads `[engine+0x24]..[engine+0x26]` and the
debug-skip cell) and writes 4 when the gate is clear or 2 when it holds; every
other text — `"1"` and `"3"` included — writes 2. Both status writes store the
previous value at `[engine+0xb64]` (0x1732a0, 0x172924) and skip a cell already
holding 13 (0x173287, 0x1731f2).

Only the instant form writes the clock cell `[engine+0xacc]` (0x17295c); the
timed forms arm no deadline of their own. The per-frame tick clears the status
once the host clock has passed a stored `[engine+0xacc]` deadline (0x1507d7 →
the writer 0x1558a0 with 0 at 0x15085e); a following `[stop]` (0x157690)
stores that cleared value at `+0xb64` (0x157720) before writing 3 (0x157726).

The adapter records the request (`Transition`: kind, `time`, `input`), writes
the same status and follows the cell: the instant form (`type="0"`) clears any
running transition overlay, arms the zero-length window (deadline = the dispatch
clock) and yields, while both timed forms (`type="1"` fade and `type="2"` rule)
return to the stream with no VM wait, exactly as the handler does, and start an
`ActiveTransition` driven across frames in `Machine::step`. Timed transitions
freeze the outgoing frame via `HostServices::begin_frame_capture`, present the
fade (`Sprite::tint` alpha along `1 - elapsed / duration`) or `rule`+`vague`
feather mask composite (`ImageMetadata::begin_encoded` + `publish_image_resource`)
at `z = i32::MAX - 1`, honour skip input (`input != "0"`), and release the
overlay on completion. The `input="2"` gate fails by name, and the status-13 skip is unreachable here
because the adapter never writes 13.

### Animation timelines (`anime`, `animedel`) and `video` playback

* **`anime` / `animedel`**: `Machine::advance_animations` samples each registered
  timeline at `now - start_ms` (respecting `init`, `add` timestamps, `end` duration,
  and `loop` repetition counts: `-1` looping, `0` once, `N > 0` `N + 1` passes).
  Frames without `clip` or `mask` publish pack sprites directly; frames carrying
  `clip="x,y,w,h"` or `mask` decode via `ImageMetadata::begin_encoded`, crop/modulate
  RGBA pixels, publish via `publish_image_resource` / `upload_rgba` (cached per
  `(file, clip, mask)`), and submit `Command::PutVisual` on the shared or dedicated
  layer handle.
* **`video` / `setonvideofinish` / `delonvideofinish`**: `VideoTask` resolves the
  clip (`.ogv` companion ahead of legacy containers from `pf8` via
  `Pack::open_reader` or client `Asset` storage), binds it to `HostServices::media_reader`
  with `loop`, `audio`, and `gain` (`0..=1000` per-mille), publishes a fullscreen
  sprite at `z = i32::MAX`, polls `media_info`/`media_frame`/`media_image`/
  `media_audio_clock` while yielding `WaitUntil`, honours `skip`/`input` (`"0"`
  disables skip, `"2"` rejected), releases the visual and media slot on end/skip,
  and fires any registered `setonvideofinish` callback before resuming the stream.

### Sound records (`splay`, `span`, batch 8)

`splay` (RVA 0x173bd0; `push 0x7d89c0` at 0x14c370 and `mov edx, 0x573bd0` at
0x14c39a) builds six literals and reads them through the tag map at
`[tag+0x1c]` (0x52bd10 presence find, 0x582730 value fetch): `loop`
(0x7d8a60), `buffer` (0x7d5470), `file` (0x7d8a68), `gain` (0x7ded60), `pan`
(0x7ded68) and `time` (0x7de434). It reads no `vol`.

| field | native read | unit and default |
| --- | --- | --- |
| `file` | 0x582730, then the loader 0x614230 | pack name; a miss takes the Shift-JIS "file not found or unsupported" literal (0x7dea24, 0x556a10) |
| `loop` | presence find, then a text compare with `"0"` (0x4aa770 against 0x7d7f1c) | absent loops; only the exact text `"0"` clears it, every other text keeps looping |
| `gain` | `atoi` 0x6cbcef → 0x53d080 | 0..1000 per-mille, 1000 = unity, which is the range `sound_gain` answers (`system/media/sound.lua:125-133`); absent keeps the loader default |
| `pan` | `atoi` → 0x53d210 | -1000..1000 with 0 centred, the range `sound_pan` answers (`...:99-122`); absent keeps the centre |
| `buffer` | `atoi` → third argument of the loader 0x614230 | integer, default 0; the loader's use of it is not isolated |
| `time` | `atoi` → third argument of the play call 0x6146c0 | milliseconds, default 0; the fade the playback starts with |

`gain` and `pan` are installed only when the key is present, so an absent key
keeps the loader default instead of an adapter-invented zero. The fourth
argument of 0x6146c0 is the loop byte; the 0x174291 tail stores it on the
window object (`[engine+0x74]+0x44`) only when the handler's third parameter
byte is 0. The debug-skip cell `[engine+0x33d0]` is tested first (0x173d47) and
returns before any sound load.

`span` (RVA 0x174f30; `push 0x7d89f4` at 0x14c5d4 and `mov edx, 0x574f30` at
0x14c5f5) reads `time` (0x7de434) and `pan` (0x7ded68) and calls the same
0x53d210 setter on the handle the last `splay` stored at `[engine+0x3958]`,
with `time` as the fade. Its `pan` fetch has no presence test, so an absent key
would be `atoi("") = 0`, i.e. hard left; the adapter requires the key instead
of reproducing that default.

`seplay` (RVA 0x175280) reads the same `loop`/`buffer`/`file`/`gain` and adds
`id` (0x7de38c) and `skippable` (0x7ded6c). It has no `pan` and no `time`
literal, so the `time` the wrapper passes (`system/media/sound.lua:91`) is
transport. `voice` (RVA 0x176de0) delegates to it (0x576e17) with the same map.
`sfadein` (RVA 0x174490) carries the full `splay` record. The adapter reads the
two forms the name admits: a tag with `file` is that play, with `time` as the
fade the playback starts with (`AudioParameters::fade_ms`); a tag without
`file` names the live handle, and its record narrows to `sfade`'s pair
(`time`/`gain`, unity when `gain` is absent) submitted as
`AudioRequest::FadeGain`. `sefadein` follows the same two forms on
`seplay`'s record and the SFX channel. `sfadeout`/`sefadeout` have no isolated
body, so their record is the stop family's (`time` as the ramp,
`id` recorded for the SE form): the shared `AudioRequest::Stop { fade_ms }`
already means "ramp down over `fade_ms`, then retire the voice". What stays
open is the curve itself, not the record.

**Mapping.** The adapter feeds `gain/1000` into `AudioParameters.gain` and
`(pan+1000)/2000` into `AudioParameters.pan` (0.5 centred), `loop` into
`looping`, `time` into `fade_ms`. `span` becomes `AudioRequest::SetPan` with
`time` as `fade_ms`; because the shared setter is a no-op on a channel with no
playing voice, a pan that arrives while the `splay` is still preparing is
submitted once the publication is ready, which keeps the native play-then-pan
order.

**Behaviour evidence (2026-12-08, gated real boot).** With the native record
accepted, the stop at `title_windows:36` (item 747, `splay gain="1000"` outside
`["file", "loop", "vol"]`) is gone and the title stream runs out:
`boot_passed_if=title1_next2:90:halted`, `141 passed; 0 failed` including the 14
gated probes.

### Queued commands and the `calllua` vocabulary

The framework's `tag()` helper consumes `eq` as the enqueue switch
(`system/adv/func.lua:4-6`: `if p.eq then e:enqueueTag(p) else e:tag(p) end`)
and the retail wrappers forward it into the tables they build
(`lyc2` at `system/adv/image.lua:430-434`, `trans`/`trans_clear` at
`system/extend/image_sys.lua:85,91`). It is therefore transport into the queue,
not a field of any native handler, and the adapter exempts it by name at the
vocabulary seam for every tag (`Tag::only`) instead of enumerating it per tag.
Every other unlisted attribute still fails by name.

`calllua`'s handler (RVA 0x158080; registered by `push 0x7d8494` at RVA
0x1495f8 and `mov edx, 0x558080` at 0x149616, between `lua` and `callnative`)
builds exactly one literal, `function` (0x7de284, `push 8` at 0x5580b5), and
looks it up in the tag's map at `[tag+0x1c]` (0x5580e3). The map itself is what
the Lua call receives: the call helper (0x5bc7a0) converts `[engine+0x7c]+0x1c`
into the argument table (0x5bcfb1 reads the map, 0x5bba50 walks it, 0x638230
pushes each key and 0x5c5e20 sets the field at 0x5bd050), which is the same
`(engine, p)` shape the framework's own `tags.<name>` handlers take. A failed
lookup reports `%s` with the command's name (0x7d5d5c, 0x556a10). The retail
`trans_clear` enqueue passes `wait`/`skip`/`sys` beside `eq`
(`system/extend/image_sys.lua:91`) because its body reads exactly those fields
(`...:97-102`), so the adapter's `calllua` vocabulary is `function` plus those
three, and the tag's table is passed to the function as `p`.

**Behaviour evidence (2026-12-08, gated real boot).** With `eq` exempt and the
queue table handed over, the boot passes the batch-6 stop
(`game_start:27`, item 511, the `calllua` `eq` refusal) and the next one
(`game_start:29`, item 540, the same refusal on a queued `lyc`), then runs the
whole `system/first.iet` stream out: `title:34:halted`, after `[loading off
logo]`, `[lydel id="2"]`, `[calllua title_init]` and the `*title` block's own
`[stop]` (`system/first.iet:51-57`).

**Update 2026-12-08 (batch 13): the dotted name is a table path.** The
`function` value the executor writes is `"tags."..p[1]`
(`system/adv/mainloop.lua:186-190`), and `tags` is a plain Lua table
(`system/extend/script.lua:80` `function tags.ex`), so the name can only
resolve by walking the table. The engine's call helper does exactly that: it
builds the one-character string `.` (literal file 0x3d1f90, `push 1` /
`push 0x7d1f90` at 0x1bc80e/0x1bc810) and hands the name to the split at
0x1bc84d. Both name consumers use that helper — `calllua` at 0x1580f1 and the
event trigger at 0x14698f — so a dotted registration in
`e:setEventHandler{…}` is a table path too. `Machine::lua_function` walks the
same path and answers `Nil` for an unresolvable one; the caller reports it by
name. The command's own keys (`func` in `script/dayjump.ast:4`, four of them
in `script/mapmove.ast:17`) ride along in the argument table, which is why the
closed vocabulary applies to the framework's dispatch names only.

### Duplicate names

Six names own both a native handler and a `tags.<name>` function. The order is
not an interim choice any more; the framework states it:

1. `scriptMainloop` rewrites a script command whose name has a handler into
   `calllua tags.<name>` (`system/adv/mainloop.lua:186-191`), so the Lua
   handler runs first for a script-stream command.
2. The handlers return `1` to consume the command and `0` to let the native
   handler continue: `tags.jump` and `tags.call` return `0` unless `cond`
   suppresses them (`system/adv/system.lua:287-311`), `tags.stop` returns `0`
   unless `exskip` cancels a skip (`system/adv/system.lua:268-284`), and
   `tags.trans` returns `0` only when its parameters name no transition
   (`system/adv/system.lua:248-264`).
3. A queued tag (`e:tag`/`e:enqueueTag`) is a native request: `syswait` queues
   `{"wait"}` from inside `tags.wait` (`system/adv/func.lua:458-466`), so the
   queue cannot pass through the same filter without re-entering it.

| Name | Native handler | Framework handler | Decision |
| --- | --- | --- | --- |
| `call` | 0x157ad0 | `system/adv/system.lua:298` | filter first; `0` lets the native label call run |
| `goto` | 0x157230 | `system/extend/script.lua:109` | returns `1` after `gotoScript`; the native entry is unreachable from the framework path |
| `jump` | 0x1577a0 | `system/adv/system.lua:287` | filter first; `0` lets the native label jump run |
| `stop` | 0x157690 | `system/adv/system.lua:268` | filter first; `0` lets the native stop run |
| `trans` | 0x172830 | `system/adv/system.lua:248` | filter first; `0` lets the native transition run |
| `wait` | 0x15c480 | `system/adv/func.lua:466` | returns `1` after queueing `wait{time=…}`; the native wait is reached through the queue |

### Recovered `CLua` method semantics

The boot chain `system/first.iet` → `system/init.lua` → `system/adv/var.lua`
reaches the first `[wt]` with the methods below. Each row names the entry in the
luabind registration chain and the body, and separates what the code establishes
from what stays open.

| Method | Registration entry | Body | Established |
| --- | --- | --- | --- |
| `e:setTagFilter` | name at `exe` 0x3e0394, pushed for `def` at RVA 0x1bc0c5 together with body 0x5c1640 at RVA 0x1bc0c0 | RVA 0x1c1640 | One argument. Its Lua type must be `LUA_TTABLE` (`cmp eax, 5`; otherwise the native message at 0x3e07ac fires). The table is kept on the `CLua` object at member `+0x24` by the luabind object assignment at RVA 0x1bb8e0. `system/adv/var.lua:31-32` installs the empty table `tags` before any handler exists and the framework fills that same table afterwards, so the object keeps a reference, not a snapshot; `tags` is assigned once in the whole script corpus and never rebound. |
| `e:include` | name at `exe` 0x3e0308, pushed for `def` at RVA 0x1bc151 | RVA 0x1be150 | One string argument (`cmp eax, 4`). The entry is read from the pack and handed to the Lua loader; the body has no extension test, so `system/init.lua` can include `system/csv_windows.tbl` as Lua source. |
| `e:setEventHandler` | name at `exe` 0x3e0438 (file offset; RVA 0x3e1838), pushed for `def` at RVA 0x1bc061 together with body 0x5c2f20 at RVA 0x1bc05c | RVA 0x1c2f20 | One argument, `LUA_TTABLE` required (`call 0x1c5db0`, `cmp eax, 5` at 0x1c2f64; otherwise the native message「setEventHandlerの引数が不正です」). The body walks the table and compares each string key against eight literals — `onEnterFrame` 0x1c3177, `onClickWait` 0x1c3259, `onClickWaitIn` 0x1c3339, `onClickWaitOut` 0x1c3419, `onSave` 0x1c34d1, `onLoad` 0x1c3589, `onInputEvent` 0x1c3641, `onDebugSkipOut` 0x1c36f9 — and stores each string value in one of seven `std::string` members of the script-engine object (`[CLua+0x20]`): `+0x3970`, `+0x3988`, `+0x39a0`, `+0x39b8`, `+0x39d0`, `+0x39e8`, `+0x3a00`; `onClickWait` and `onClickWaitIn` write the same slot (`+0x3988`). Unknown and non-string keys are skipped silently; a non-string value is the luabind conversion failure (0x1c6660 → 0x1c6738). No I/O, no function check, no callback at registration. The triggers look the name up as a Lua global and call it with `(e, argument table)`, clearing the slot only after success (one-shot): frame tick 0x14f68c (`onEnterFrame`), 0x15c3eb/0x1559b9 (`onClickWaitIn`), 0x155927 (`onClickWaitOut`), 0x1cd42a (`onSave`, `{file=…}`), 0x1ce3d9 (`onLoad`, `{file=…}`), 0x150f96 (`onDebugSkipOut`); `onInputEvent` has no trigger site in `.text` ❓. A missing function logs「指定されたfunctionが見つかりません」(0x1bc9a6) and keeps the slot. The shipped registration is `system/init.lua:219` (one 6-key table, called once). |

**Not established.** The read site of `CLua` member `+0x24` inside the tag
dispatcher was not isolated: the dispatcher keys its 146 names through a table
built in the engine constructor (RVA 0x148fba onwards) and no access to `+0x24`
appears in that region. The adapter therefore dispatches `tags.<name>` from the
installed table — the game installs and mutates one table, so this is the same
object the global `tags` names — and records the residual question here rather
than in a comment that would read as proof.

### Opcode catalogue ownership

- **Lua 5.1 bytecode opcodes** belong to the shared `crysirror-lua` profile
  documentation, not to this reference. The sample contains no compiled chunk,
  so no local opcode table is kept; if a later title ships chunks, the shared
  Lua 5.1 loader/chunk module owns the decoding and this adapter only selects
  `Dialect::Lua51`.
- **Native Artemis Script tags** (`[tag …]` in `.iet`, tag records in `.asb`,
  the 146-name catalogue) and the **luabind `CLua` methods** belong to this
  crate. The tables above are the directory of that ownership.

### Lua dialect

`Lua 5.1` plus luabind and LuaSocket 2.0.2 strings appear in the image, and the
framework sources use 5.1 forms only (`#t`, `..`, `ipairs`, `string.sub`,
`table.insert`, `--` comments, no `goto`, no `//`, no bitwise operators). The
shared `crysirror-lua` `compile` front end accepts this text and
`Dialect::Lua51` supplies the 5.1 number/`arg`/`__len` rules. `.ast` files are
plain Lua source executed to build a table; they are not a separate script
format and must not get a private interpreter.

### Pluto value serialization

`pluto` is a static C module of the executable, not a pack member: the module
table at VA `0x89411c` registers `persist` (name VA `0x802060`, entry VA
`0x641110`) and `unpersist` (name VA `0x802054`, entry VA `0x642ac0`) under the
string `"pluto"` (VA `0x802094`), and `system/adv/fileio.lua:250-272` calls
them as a value serializer (`pluto.persist({}, tbl)` → the bytes of a string
variable). The shared VM is pure Rust, so the adapter reimplements the wire
format (`crates/crysirror-artemis/src/pluto.rs`) and installs the two globals;
no C module and no vendored source is involved.

Recovered grammar (little endian, byte packed; rules and their addresses are
in `src/pluto.rs`):

```
value  := u32 0, u32 n                     -- n = 0: nil, else a 32-bit integer
        | u32 1, u32 index, u32 kind, kind body
kind 1 := u32 0 | 1                        -- boolean
kind 2 := u32                              -- integer carried as an object
kind 3 := f64                             -- number
kind 4 := u32 len, len bytes              -- string
kind 5 := u32 0, meta:value, (key:value, value:value)*, nil
```

`index` is a per-stream counter in serialization order starting at 1; every
object (boolean, number, string, table) takes the next number when it is first
written. A table's metatable is a value before its pairs (`0x63ffad` writes,
`0x64145b` installs it); the pair list ends with a nil value. `kind` values are
the reader's dispatch table (`0x642a28`/`0x642a58`).

Not recovered, and therefore a named failure instead of a guessed encoding:
the duplicate/reference form (a non-zero table marker, a repeated or
out-of-order object index), functions (`__persist` and
`Attempt to persist a C function`), userdata (`Type not literally persistable
by default`) and threads (`Can't persist currently running thread`). Integer
zero is written as the native writer writes it (`0, 0`) and reads back as nil:
the format cannot carry integer zero.

Oracle: the shipped `savedata/saveg.dat` carries three Pluto values
(`g.config` 2,266 B, `g.system` 2,113 B, `g.script` 60,365 B — 64,744 B) and
each unpersists and re-persists byte for byte; `savedata/system.dat` holds only
the `s.*` string variables, so it carries no Pluto value. The containing
`BOWG`/`BOWX` record stream beyond the `[name][length][value]` record is still
open (stream header and footer), which is why native save/load as a whole
stays a visible refusal.

## Dynamic dispatch

Four name spaces exist and are not merged:

| Namespace | Shape | Sample | Count |
| --- | --- | --- | ---: |
| Native script tags | bare names in the parser catalogue plus the literals the constructor registers beside it | `lyprop`, `lyc`, `wait`, `voice`, `video`, `takess`, `var` | 146 + 6 |
| Lua script tags | `tags.<name>` functions loaded from `system/extend` | `bg`, `fg`, `text`, `msgoff`, `excall`, `sceneend` | 112 |
| Dynamic tags | `macroadd`/`macrodel` and `system/extend/macro.lua` maps | `map → init_map`, `load → map_start` | open-ended |
| luabind methods | `e:<method>(…)` on `CLua` | `e:tag`, `e:include`, `e:var`, `e:enqueueTag` | 44 static |

Rules that follow from the evidence:

- 6 names exist in both the native catalogue and the Lua `tags.*` set (`goto`,
  `stop`, `jump`, `call`, `wait`, `trans`). A script-stream command runs the
  Lua handler first and the native handler only on a `0` return; a queued tag
  dispatches natively. See **Duplicate names** above for the per-name
  evidence.
- Native tags take positional sub-tags as tables (`{"bg", file=…, id=…}`); the
  Lua layer receives the same table as `p`, and `e:tag{…}` queues a tag instead
  of executing it. Queue order versus immediate execution is open.
- `.asb` is label-addressed (`jump`/`call` with `label`) and carries
  `calllua`/`callnative`, so the native script can re-enter Lua; the two VMs
  share one event object `e`, and neither may own a private event loop.
- Resource lookup is case-preserving and backslash-separated in the pack; the
  Lua layer rewrites paths (`":bg/"`, `"system/"`) and chooses the `os_path`
  prefix (`pa/`, `pa/`, `psv/`, `ps4/`) per platform.

## Corrections

- **Pad derivation**: for every `pf8` volume the 20-byte XOR pad equals `SHA-1(index[7 : 7 + index_size])`, where `index_size` is the `u32` at offset 3 (the same rule as GARbro `ArcPFS.cs`). All four volumes match; the `.002` value equals the pad previously confirmed by decrypting a TTF to `OTTO` and a PNG to `\x89PNG`. The pad is therefore derived at run time; nothing is hard-coded.
- **Entry-name separator errata**: an earlier probe summary in this file said entry names use `/`; the byte evidence says the opposite. Entry names use `\` (backslash): 13,002 of 13,003 unique names carry it and none carries `/`; only `system.ini` has no directory (Ω 2026-12-05 byte-level recount of all four volumes). The archive reader normalizes `\` to `/` when it publishes entry ids, so scripts address `system/first.iet` while the pack stores `system\first.iet`.
- **`.ipt` is Lua 5.1 source** (424/424 parse), not a separate "Artemis script text" format.
- **`.asb`** has a published grammar (VNTranslationTools `Scripts/Artemis`, MIT); all three samples parse to their last byte with it.

<!-- BEGIN GENERATED DISPATCH TABLES -->

## Opcode and API implementation tables

`Handled` means an executable source branch exists. It is not a claim that every argument/subselector or a complete game has been audited. Explicit gaps are shown per row.

| Status | Entries |
| --- | ---: |
| Handled | 194 |
| Open | 10 |
| Unsupported | 19 |

These tables cover the checked-in catalogues and explicit dispatch branches. An engine-wide upstream denominator is not inferred from these rows.

## AST Lua-side commands

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `bg` | Route::LuaSide | Handled | — | [host_map.rs:1602](../../crates/crysirror-artemis/src/host_map.rs#L1602) |
| `bgm` | Route::LuaSide | Handled | — | [host_map.rs:1606](../../crates/crysirror-artemis/src/host_map.rs#L1606) |
| `cgdel` | Route::LuaSide | Handled | — | [host_map.rs:1607](../../crates/crysirror-artemis/src/host_map.rs#L1607) |
| `eval` | Route::LuaSide | Handled | — | [host_map.rs:1613](../../crates/crysirror-artemis/src/host_map.rs#L1613) |
| `ex` | Route::LuaSide | Handled | — | [host_map.rs:1604](../../crates/crysirror-artemis/src/host_map.rs#L1604) |
| `excall` | Route::LuaSide | Handled | — | [host_map.rs:1609](../../crates/crysirror-artemis/src/host_map.rs#L1609) |
| `extrans` | Route::LuaSide | Handled | — | [host_map.rs:1608](../../crates/crysirror-artemis/src/host_map.rs#L1608) |
| `fg` | Route::LuaSide | Handled | — | [host_map.rs:1599](../../crates/crysirror-artemis/src/host_map.rs#L1599) |
| `gotitle` | Route::LuaSide | Handled | — | [host_map.rs:1614](../../crates/crysirror-artemis/src/host_map.rs#L1614) |
| `layer_reset` | Route::LuaSide | Handled | — | [host_map.rs:1610](../../crates/crysirror-artemis/src/host_map.rs#L1610) |
| `lvo` | Route::LuaSide | Handled | — | [host_map.rs:1605](../../crates/crysirror-artemis/src/host_map.rs#L1605) |
| `movie` | Route::LuaSide | Handled | — | [host_map.rs:1616](../../crates/crysirror-artemis/src/host_map.rs#L1616) |
| `msgoff` | Route::LuaSide | Handled | — | [host_map.rs:1601](../../crates/crysirror-artemis/src/host_map.rs#L1601) |
| `msgon` | Route::LuaSide | Handled | — | [host_map.rs:1618](../../crates/crysirror-artemis/src/host_map.rs#L1618) |
| `name` | Route::LuaSide | Handled | — | [host_map.rs:1597](../../crates/crysirror-artemis/src/host_map.rs#L1597) |
| `quake2` | Route::LuaSide | Handled | — | [host_map.rs:1617](../../crates/crysirror-artemis/src/host_map.rs#L1617) |
| `rt2` | Route::LuaSide | Handled | — | [host_map.rs:1600](../../crates/crysirror-artemis/src/host_map.rs#L1600) |
| `sceneend` | Route::LuaSide | Handled | — | [host_map.rs:1611](../../crates/crysirror-artemis/src/host_map.rs#L1611) |
| `scenestart` | Route::LuaSide | Handled | — | [host_map.rs:1612](../../crates/crysirror-artemis/src/host_map.rs#L1612) |
| `se` | Route::LuaSide | Handled | — | [host_map.rs:1603](../../crates/crysirror-artemis/src/host_map.rs#L1603) |
| `select` | Route::LuaSide | Handled | — | [host_map.rs:1615](../../crates/crysirror-artemis/src/host_map.rs#L1615) |
| `text` | Route::LuaSide | Handled | — | [host_map.rs:1596](../../crates/crysirror-artemis/src/host_map.rs#L1596) |
| `vo` | Route::LuaSide | Handled | — | [host_map.rs:1598](../../crates/crysirror-artemis/src/host_map.rs#L1598) |

## CLua bound methods

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `bindSurface` | Route::Control | Handled | — | [host_map.rs:1556](../../crates/crysirror-artemis/src/host_map.rs#L1556) |
| `bindSurfaceAsync` | Route::Control | Handled | — | [host_map.rs:1559](../../crates/crysirror-artemis/src/host_map.rs#L1559) |
| `callOeAPI` | Policy/platform refusal | Unsupported | platform API | [host_map.rs:1580](../../crates/crysirror-artemis/src/host_map.rs#L1580) |
| `callShellExecute` | Policy/platform refusal | Unsupported | external process | [host_map.rs:1576](../../crates/crysirror-artemis/src/host_map.rs#L1576) |
| `clearSurfaceLoadQueue` | Route::Control | Handled | — | [host_map.rs:1561](../../crates/crysirror-artemis/src/host_map.rs#L1561) |
| `convertEncoding` | Route::Control | Handled | — | [host_map.rs:1543](../../crates/crysirror-artemis/src/host_map.rs#L1543) |
| `debug` | Unestablished contract | Open | the debug channel sink is not established: tag handler 0x158430 and the `e:debug` body 0x1be3d0 write to the native debug console | [host_map.rs:1589](../../crates/crysirror-artemis/src/host_map.rs#L1589) |
| `debugSkip` | Route::Control | Handled | — | [host_map.rs:1539](../../crates/crysirror-artemis/src/host_map.rs#L1539) |
| `dumpMemoryStatus` | Unestablished contract | Open | native memory report not established | [host_map.rs:1578](../../crates/crysirror-artemis/src/host_map.rs#L1578) |
| `enqueueTag` | Route::Control | Handled | — | [host_map.rs:1544](../../crates/crysirror-artemis/src/host_map.rs#L1544) |
| `file` | Route::Control | Handled | — | [host_map.rs:1587](../../crates/crysirror-artemis/src/host_map.rs#L1587) |
| `getFrameNumber` | Route::Control | Handled | — | [host_map.rs:1541](../../crates/crysirror-artemis/src/host_map.rs#L1541) |
| `getMousePoint` | Route::Input | Handled | — | [host_map.rs:1569](../../crates/crysirror-artemis/src/host_map.rs#L1569) |
| `getScriptBlock` | Unestablished contract | Open | body 0x5c2830 returns the block command table (command/line/parameter) for file+index from the engine block map at +0xa74; the adapter's item stream keeps no native command ordinal map | [host_map.rs:1555](../../crates/crysirror-artemis/src/host_map.rs#L1555) |
| `getScriptStack` | Route::Control | Handled | — | [host_map.rs:1553](../../crates/crysirror-artemis/src/host_map.rs#L1553) |
| `getScriptStatus` | Route::Control | Handled | — | [host_map.rs:1548](../../crates/crysirror-artemis/src/host_map.rs#L1548) |
| `getScriptWaitReason` | Route::Control | Handled | — | [host_map.rs:1550](../../crates/crysirror-artemis/src/host_map.rs#L1550) |
| `getTouchCount` | Route::Input | Handled | — | [host_map.rs:1568](../../crates/crysirror-artemis/src/host_map.rs#L1568) |
| `getTouchPoint` | Route::Input | Handled | — | [host_map.rs:1571](../../crates/crysirror-artemis/src/host_map.rs#L1571) |
| `include` | Route::Control | Handled | — | [host_map.rs:1537](../../crates/crysirror-artemis/src/host_map.rs#L1537) |
| `initNis` | Policy/platform refusal | Unsupported | NIS middleware | [host_map.rs:1577](../../crates/crysirror-artemis/src/host_map.rs#L1577) |
| `isDecide` | Route::Input | Handled | — | [host_map.rs:1566](../../crates/crysirror-artemis/src/host_map.rs#L1566) |
| `isDown` | Route::Input | Handled | — | [host_map.rs:1565](../../crates/crysirror-artemis/src/host_map.rs#L1565) |
| `isDownEdge` | Route::Input | Handled | — | [host_map.rs:1564](../../crates/crysirror-artemis/src/host_map.rs#L1564) |
| `isFileExists` | Route::Control | Handled | — | [host_map.rs:1542](../../crates/crysirror-artemis/src/host_map.rs#L1542) |
| `isLoadingSurface` | Route::Control | Handled | — | [host_map.rs:1560](../../crates/crysirror-artemis/src/host_map.rs#L1560) |
| `isPush` | Route::Input | Handled | — | [host_map.rs:1562](../../crates/crysirror-artemis/src/host_map.rs#L1562) |
| `isUpEdge` | Route::Input | Handled | — | [host_map.rs:1567](../../crates/crysirror-artemis/src/host_map.rs#L1567) |
| `loadPngComments` | Unestablished contract | Open | native PNG comment container not established | [host_map.rs:1563](../../crates/crysirror-artemis/src/host_map.rs#L1563) |
| `now` | Route::Control | Handled | — | [host_map.rs:1540](../../crates/crysirror-artemis/src/host_map.rs#L1540) |
| `overrideKey` | Route::Input | Handled | — | [host_map.rs:1575](../../crates/crysirror-artemis/src/host_map.rs#L1575) |
| `random` | Route::Control | Handled | — | [host_map.rs:1588](../../crates/crysirror-artemis/src/host_map.rs#L1588) |
| `restoreFontCache` | Unestablished contract | Open | body 0x1c2d70 takes one path string and hands it to the native font-cache loader; the cache container layout is native | [host_map.rs:1554](../../crates/crysirror-artemis/src/host_map.rs#L1554) |
| `setEventFilter` | Route::Control | Handled | — | [host_map.rs:1546](../../crates/crysirror-artemis/src/host_map.rs#L1546) |
| `setEventHandler` | Route::Control | Handled | — | [host_map.rs:1557](../../crates/crysirror-artemis/src/host_map.rs#L1557) |
| `setFlickSensitivity` | Route::Input | Handled | — | [host_map.rs:1572](../../crates/crysirror-artemis/src/host_map.rs#L1572) |
| `setHttpResponse` | Policy/platform refusal | Unsupported | network response injection | [host_map.rs:1538](../../crates/crysirror-artemis/src/host_map.rs#L1538) |
| `setLogFilter` | Route::Control | Handled | — | [host_map.rs:1549](../../crates/crysirror-artemis/src/host_map.rs#L1549) |
| `setMagicPath` | Route::Control | Handled | — | [host_map.rs:1545](../../crates/crysirror-artemis/src/host_map.rs#L1545) |
| `setScriptStack` | Route::Control | Handled | — | [host_map.rs:1552](../../crates/crysirror-artemis/src/host_map.rs#L1552) |
| `setScriptStatus` | Route::Control | Handled | — | [host_map.rs:1551](../../crates/crysirror-artemis/src/host_map.rs#L1551) |
| `setTagFilter` | Route::Control | Handled | — | [host_map.rs:1547](../../crates/crysirror-artemis/src/host_map.rs#L1547) |
| `setUseGlobalCapture` | Route::Input | Handled | — | [host_map.rs:1574](../../crates/crysirror-artemis/src/host_map.rs#L1574) |
| `setUseMultiTouch` | Route::Input | Handled | — | [host_map.rs:1570](../../crates/crysirror-artemis/src/host_map.rs#L1570) |
| `setUseTouchHold` | Route::Input | Handled | — | [host_map.rs:1573](../../crates/crysirror-artemis/src/host_map.rs#L1573) |
| `tag` | Route::Control | Handled | — | [host_map.rs:1586](../../crates/crysirror-artemis/src/host_map.rs#L1586) |
| `unbindSurface` | Route::Control | Handled | — | [host_map.rs:1558](../../crates/crysirror-artemis/src/host_map.rs#L1558) |
| `var` | Route::Control | Handled | — | [host_map.rs:1585](../../crates/crysirror-artemis/src/host_map.rs#L1585) |
| `writeClipboard` | Policy/platform refusal | Unsupported | host clipboard write outside the service contract | [host_map.rs:1579](../../crates/crysirror-artemis/src/host_map.rs#L1579) |

## Native script tags

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `/chgmsg` | Route::Control | Handled | — | [host_map.rs:329](../../crates/crysirror-artemis/src/host_map.rs#L329) |
| `/font` | Route::Control | Handled | — | [host_map.rs:313](../../crates/crysirror-artemis/src/host_map.rs#L313) |
| `/link` | Route::Control | Handled | — | [host_map.rs:324](../../crates/crysirror-artemis/src/host_map.rs#L324) |
| `/ruby` | Route::MessageText | Handled | — | [host_map.rs:319](../../crates/crysirror-artemis/src/host_map.rs#L319) |
| `/tweenset` | Route::Control | Handled | — | [host_map.rs:395](../../crates/crysirror-artemis/src/host_map.rs#L395) |
| `/voice` | Route::Audio | Handled | — | [host_map.rs:463](../../crates/crysirror-artemis/src/host_map.rs#L463) |
| `@` | Route::Input | Handled | — | [host_map.rs:293](../../crates/crysirror-artemis/src/host_map.rs#L293) |
| `EXIT` | Route::Control | Handled | — | [host_map.rs:485](../../crates/crysirror-artemis/src/host_map.rs#L485) |
| `alreadyread` | Route::Control | Handled | — | [host_map.rs:341](../../crates/crysirror-artemis/src/host_map.rs#L341) |
| `anime` | Route::Control | Handled | — | [host_map.rs:401](../../crates/crysirror-artemis/src/host_map.rs#L401) |
| `animedel` | Route::Layer | Handled | — | [host_map.rs:402](../../crates/crysirror-artemis/src/host_map.rs#L402) |
| `automode` | Route::Control | Handled | — | [host_map.rs:340](../../crates/crysirror-artemis/src/host_map.rs#L340) |
| `autosave` | Route::Control | Handled | — | [host_map.rs:259](../../crates/crysirror-artemis/src/host_map.rs#L259) |
| `avoid` | Route::Input | Handled | — | [host_map.rs:258](../../crates/crysirror-artemis/src/host_map.rs#L258) |
| `backlog` | Route::Control | Handled | — | [host_map.rs:217](../../crates/crysirror-artemis/src/host_map.rs#L217) |
| `backloglayer` | Route::Control | Handled | — | [host_map.rs:332](../../crates/crysirror-artemis/src/host_map.rs#L332) |
| `call` | Route::Control | Handled | — | [host_map.rs:233](../../crates/crysirror-artemis/src/host_map.rs#L233) |
| `calllua` | Route::Control | Handled | — | [host_map.rs:236](../../crates/crysirror-artemis/src/host_map.rs#L236) |
| `callnative` | Unestablished contract | Open | native function registry lives in .data and cannot be separated statically | [host_map.rs:237](../../crates/crysirror-artemis/src/host_map.rs#L237) |
| `caption` | Route::Control | Handled | — | [host_map.rs:248](../../crates/crysirror-artemis/src/host_map.rs#L248) |
| `chgmsg` | Route::Control | Handled | — | [host_map.rs:328](../../crates/crysirror-artemis/src/host_map.rs#L328) |
| `debug` | Unestablished contract | Open | the debug channel sink is not established: handler 0x158430 writes to the native debug console | [host_map.rs:238](../../crates/crysirror-artemis/src/host_map.rs#L238) |
| `debugprint` | Unestablished contract | Open | debug channel semantics not established | [host_map.rs:239](../../crates/crysirror-artemis/src/host_map.rs#L239) |
| `debugreload` | Unestablished contract | Open | debug channel semantics not established | [host_map.rs:240](../../crates/crysirror-artemis/src/host_map.rs#L240) |
| `delonautomodein` | Route::Control | Handled | — | [host_map.rs:418](../../crates/crysirror-artemis/src/host_map.rs#L418) |
| `delonautomodeout` | Route::Control | Handled | — | [host_map.rs:420](../../crates/crysirror-artemis/src/host_map.rs#L420) |
| `delonbacklogin` | Route::Control | Handled | — | [host_map.rs:434](../../crates/crysirror-artemis/src/host_map.rs#L434) |
| `delonbacklogout` | Route::Control | Handled | — | [host_map.rs:436](../../crates/crysirror-artemis/src/host_map.rs#L436) |
| `delonclick` | Route::Control | Handled | — | [host_map.rs:404](../../crates/crysirror-artemis/src/host_map.rs#L404) |
| `deloncommandskipin` | Route::Control | Handled | — | [host_map.rs:422](../../crates/crysirror-artemis/src/host_map.rs#L422) |
| `deloncommandskipout` | Route::Control | Handled | — | [host_map.rs:424](../../crates/crysirror-artemis/src/host_map.rs#L424) |
| `deloncontrolskipin` | Route::Control | Handled | — | [host_map.rs:426](../../crates/crysirror-artemis/src/host_map.rs#L426) |
| `deloncontrolskipout` | Route::Control | Handled | — | [host_map.rs:428](../../crates/crysirror-artemis/src/host_map.rs#L428) |
| `delondirchg` | Route::Control | Handled | — | [host_map.rs:440](../../crates/crysirror-artemis/src/host_map.rs#L440) |
| `delondrag` | Route::Control | Handled | — | [host_map.rs:412](../../crates/crysirror-artemis/src/host_map.rs#L412) |
| `delondragin` | Route::Control | Handled | — | [host_map.rs:410](../../crates/crysirror-artemis/src/host_map.rs#L410) |
| `delondragout` | Route::Control | Handled | — | [host_map.rs:414](../../crates/crysirror-artemis/src/host_map.rs#L414) |
| `delonhidein` | Route::Control | Handled | — | [host_map.rs:430](../../crates/crysirror-artemis/src/host_map.rs#L430) |
| `delonhideout` | Route::Control | Handled | — | [host_map.rs:432](../../crates/crysirror-artemis/src/host_map.rs#L432) |
| `delonpush` | Route::Control | Handled | — | [host_map.rs:416](../../crates/crysirror-artemis/src/host_map.rs#L416) |
| `delonrollout` | Route::Control | Handled | — | [host_map.rs:408](../../crates/crysirror-artemis/src/host_map.rs#L408) |
| `delonrollover` | Route::Control | Handled | — | [host_map.rs:406](../../crates/crysirror-artemis/src/host_map.rs#L406) |
| `delonsoundfinish` | Route::Control | Handled | — | [host_map.rs:444](../../crates/crysirror-artemis/src/host_map.rs#L444) |
| `delonvideofinish` | Route::Control | Handled | — | [host_map.rs:442](../../crates/crysirror-artemis/src/host_map.rs#L442) |
| `delonwindowbutton` | Route::Control | Handled | — | [host_map.rs:438](../../crates/crysirror-artemis/src/host_map.rs#L438) |
| `dialog` | Policy/platform refusal | Unsupported | handler 0x1590d0 builds a modal text-field dialog (attributes `varname`, `textfield`, `textfieldsize`, `message`, `title`); HostServices publishes no modal dialog surface | [host_map.rs:247](../../crates/crysirror-artemis/src/host_map.rs#L247) |
| `elseif` | Route::Control | Handled | — | [host_map.rs:467](../../crates/crysirror-artemis/src/host_map.rs#L467) |
| `exec` | Route::Control | Handled | — | [host_map.rs:343](../../crates/crysirror-artemis/src/host_map.rs#L343) |
| `exit` | Route::Control | Handled | — | [host_map.rs:235](../../crates/crysirror-artemis/src/host_map.rs#L235) |
| `file` | Policy/platform refusal | Unsupported | handler 0x17d550 dispatches on `command`: `copy` (`src`, `dst`), `delete` (`target`), cache clear; the corpus uses `delete` only (system/adv/fileio.lua:91,276), and deleting under the game install is outside the service contract -- ClientStorage is the only write authority | [host_map.rs:476](../../crates/crysirror-artemis/src/host_map.rs#L476) |
| `flip` | Route::Present | Handled | — | [host_map.rs:445](../../crates/crysirror-artemis/src/host_map.rs#L445) |
| `font` | Route::Control | Handled | — | [host_map.rs:504](../../crates/crysirror-artemis/src/host_map.rs#L504) |
| `fontdefault` | Route::Control | Handled | — | [host_map.rs:311](../../crates/crysirror-artemis/src/host_map.rs#L311) |
| `fontinit` | Route::Text | Handled | — | [host_map.rs:312](../../crates/crysirror-artemis/src/host_map.rs#L312) |
| `glyph` | Route::Control | Handled | — | [host_map.rs:338](../../crates/crysirror-artemis/src/host_map.rs#L338) |
| `goto` | Policy/platform refusal | Unsupported | shadowed by the framework's own `tags.goto` (system/extend/script.lua:109 returns 1 unconditionally); the native body 0x157230 is unreachable from the framework path and no corpus site queues `goto` | [host_map.rs:224](../../crates/crysirror-artemis/src/host_map.rs#L224) |
| `hide` | Route::Control | Handled | — | [host_map.rs:342](../../crates/crysirror-artemis/src/host_map.rs#L342) |
| `httpget` | Policy/platform refusal | Unsupported | network request | [host_map.rs:477](../../crates/crysirror-artemis/src/host_map.rs#L477) |
| `httppost` | Policy/platform refusal | Unsupported | network request | [host_map.rs:478](../../crates/crysirror-artemis/src/host_map.rs#L478) |
| `if` | Route::Control | Handled | — | [host_map.rs:466](../../crates/crysirror-artemis/src/host_map.rs#L466) |
| `ime` | Unestablished contract | Open | IME session binding not established | [host_map.rs:339](../../crates/crysirror-artemis/src/host_map.rs#L339) |
| `indent` | Route::Control | Handled | — | [host_map.rs:316](../../crates/crysirror-artemis/src/host_map.rs#L316) |
| `jump` | Route::Control | Handled | — | [host_map.rs:232](../../crates/crysirror-artemis/src/host_map.rs#L232) |
| `keyconfig` | Route::Control | Handled | — | [host_map.rs:251](../../crates/crysirror-artemis/src/host_map.rs#L251) |
| `link` | Route::Control | Handled | — | [host_map.rs:323](../../crates/crysirror-artemis/src/host_map.rs#L323) |
| `linkdisable` | Route::Control | Handled | — | [host_map.rs:327](../../crates/crysirror-artemis/src/host_map.rs#L327) |
| `linkenable` | Route::Control | Handled | — | [host_map.rs:326](../../crates/crysirror-artemis/src/host_map.rs#L326) |
| `linkreset` | Route::Control | Handled | — | [host_map.rs:325](../../crates/crysirror-artemis/src/host_map.rs#L325) |
| `load` | Route::ClientSave | Handled | — | [host_map.rs:266](../../crates/crysirror-artemis/src/host_map.rs#L266) |
| `loop` | Route::Control | Handled | — | [host_map.rs:470](../../crates/crysirror-artemis/src/host_map.rs#L470) |
| `lyc` | Route::Layer | Handled | — | [host_map.rs:344](../../crates/crysirror-artemis/src/host_map.rs#L344) |
| `lydel` | Route::Layer | Handled | — | [host_map.rs:345](../../crates/crysirror-artemis/src/host_map.rs#L345) |
| `lydrag` | Policy/platform refusal | Unsupported | handler 0x16b940 resolves `id` and calls the node method at vtable +0x88 (the native editor's drag handle); the adapter has no pointer-drag editor surface, and both corpus sites are commented out | [host_map.rs:367](../../crates/crysirror-artemis/src/host_map.rs#L367) |
| `lyedit` | Policy/platform refusal | Unsupported | handler 0x16ba90 reads `id` and hands the tag map to the node method at vtable +0x110, which consumes `mode` (add/multiply/negative) and `color`; the shared sprite carries one multiply tint, so no blend-mode or layer-colour destination exists | [host_map.rs:373](../../crates/crysirror-artemis/src/host_map.rs#L373) |
| `lyevent` | Route::Control | Handled | — | [host_map.rs:363](../../crates/crysirror-artemis/src/host_map.rs#L363) |
| `lyprop` | Route::Layer | Handled | — | [host_map.rs:357](../../crates/crysirror-artemis/src/host_map.rs#L357) |
| `lyrename` | Route::Layer | Handled | — | [host_map.rs:356](../../crates/crysirror-artemis/src/host_map.rs#L356) |
| `lysave` | Route::Capture | Handled | — | [host_map.rs:374](../../crates/crysirror-artemis/src/host_map.rs#L374) |
| `lyshader` | Policy/platform refusal | Unsupported | D3DX9 custom shader profile has no shared shader path | [host_map.rs:358](../../crates/crysirror-artemis/src/host_map.rs#L358) |
| `lytween` | Route::Layer | Handled | — | [host_map.rs:381](../../crates/crysirror-artemis/src/host_map.rs#L381) |
| `lytweendel` | Route::Layer | Handled | — | [host_map.rs:382](../../crates/crysirror-artemis/src/host_map.rs#L382) |
| `macroadd` | Route::Control | Handled | — | [host_map.rs:483](../../crates/crysirror-artemis/src/host_map.rs#L483) |
| `macrodel` | Route::Control | Handled | — | [host_map.rs:484](../../crates/crysirror-artemis/src/host_map.rs#L484) |
| `mouse` | Route::Control | Handled | — | [host_map.rs:252](../../crates/crysirror-artemis/src/host_map.rs#L252) |
| `openbrowser` | Policy/platform refusal | Unsupported | external browser process | [host_map.rs:250](../../crates/crysirror-artemis/src/host_map.rs#L250) |
| `print` | Route::MessageText | Handled | — | [host_map.rs:503](../../crates/crysirror-artemis/src/host_map.rs#L503) |
| `prohibit` | Route::Control | Handled | — | [host_map.rs:315](../../crates/crysirror-artemis/src/host_map.rs#L315) |
| `purchase` | Policy/platform refusal | Unsupported | storefront platform service | [host_map.rs:479](../../crates/crysirror-artemis/src/host_map.rs#L479) |
| `rclick` | Route::Control | Handled | — | [host_map.rs:253](../../crates/crysirror-artemis/src/host_map.rs#L253) |
| `reset` | Route::Control | Handled | — | [host_map.rs:287](../../crates/crysirror-artemis/src/host_map.rs#L287) |
| `return` | Route::Control | Handled | — | [host_map.rs:234](../../crates/crysirror-artemis/src/host_map.rs#L234) |
| `rp` | Route::Control | Handled | — | [host_map.rs:502](../../crates/crysirror-artemis/src/host_map.rs#L502) |
| `rt` | Route::MessageText | Handled | — | [host_map.rs:305](../../crates/crysirror-artemis/src/host_map.rs#L305) |
| `ruby` | Route::MessageText | Handled | — | [host_map.rs:318](../../crates/crysirror-artemis/src/host_map.rs#L318) |
| `save` | Route::ClientSave | Handled | — | [host_map.rs:260](../../crates/crysirror-artemis/src/host_map.rs#L260) |
| `savess` | Route::Capture | Handled | — | [host_map.rs:448](../../crates/crysirror-artemis/src/host_map.rs#L448) |
| `scein` | Policy/platform refusal | Unsupported | PS Vita SCE platform API | [host_map.rs:306](../../crates/crysirror-artemis/src/host_map.rs#L306) |
| `sceout` | Policy/platform refusal | Unsupported | PS Vita SCE platform API | [host_map.rs:307](../../crates/crysirror-artemis/src/host_map.rs#L307) |
| `scetween` | Route::Control | Handled | — | [host_map.rs:314](../../crates/crysirror-artemis/src/host_map.rs#L314) |
| `sefade` | Route::Audio | Handled | — | [host_map.rs:460](../../crates/crysirror-artemis/src/host_map.rs#L460) |
| `sefadein` | Route::Audio | Handled | — | [host_map.rs:457](../../crates/crysirror-artemis/src/host_map.rs#L457) |
| `sefadeout` | Route::Audio | Handled | — | [host_map.rs:458](../../crates/crysirror-artemis/src/host_map.rs#L458) |
| `sepan` | Route::Audio | Handled | — | [host_map.rs:461](../../crates/crysirror-artemis/src/host_map.rs#L461) |
| `seplay` | Route::Audio | Handled | — | [host_map.rs:456](../../crates/crysirror-artemis/src/host_map.rs#L456) |
| `sestop` | Route::Audio | Handled | — | [host_map.rs:459](../../crates/crysirror-artemis/src/host_map.rs#L459) |
| `setonautomodein` | Route::Control | Handled | — | [host_map.rs:417](../../crates/crysirror-artemis/src/host_map.rs#L417) |
| `setonautomodeout` | Route::Control | Handled | — | [host_map.rs:419](../../crates/crysirror-artemis/src/host_map.rs#L419) |
| `setonbacklogin` | Route::Control | Handled | — | [host_map.rs:433](../../crates/crysirror-artemis/src/host_map.rs#L433) |
| `setonbacklogout` | Route::Control | Handled | — | [host_map.rs:435](../../crates/crysirror-artemis/src/host_map.rs#L435) |
| `setonclick` | Route::Control | Handled | — | [host_map.rs:403](../../crates/crysirror-artemis/src/host_map.rs#L403) |
| `setoncommandskipin` | Route::Control | Handled | — | [host_map.rs:421](../../crates/crysirror-artemis/src/host_map.rs#L421) |
| `setoncommandskipout` | Route::Control | Handled | — | [host_map.rs:423](../../crates/crysirror-artemis/src/host_map.rs#L423) |
| `setoncontrolskipin` | Route::Control | Handled | — | [host_map.rs:425](../../crates/crysirror-artemis/src/host_map.rs#L425) |
| `setoncontrolskipout` | Route::Control | Handled | — | [host_map.rs:427](../../crates/crysirror-artemis/src/host_map.rs#L427) |
| `setondirchg` | Route::Control | Handled | — | [host_map.rs:439](../../crates/crysirror-artemis/src/host_map.rs#L439) |
| `setondrag` | Route::Control | Handled | — | [host_map.rs:411](../../crates/crysirror-artemis/src/host_map.rs#L411) |
| `setondragin` | Route::Control | Handled | — | [host_map.rs:409](../../crates/crysirror-artemis/src/host_map.rs#L409) |
| `setondragout` | Route::Control | Handled | — | [host_map.rs:413](../../crates/crysirror-artemis/src/host_map.rs#L413) |
| `setonhidein` | Route::Control | Handled | — | [host_map.rs:429](../../crates/crysirror-artemis/src/host_map.rs#L429) |
| `setonhideout` | Route::Control | Handled | — | [host_map.rs:431](../../crates/crysirror-artemis/src/host_map.rs#L431) |
| `setonpush` | Route::Control | Handled | — | [host_map.rs:415](../../crates/crysirror-artemis/src/host_map.rs#L415) |
| `setonrollout` | Route::Control | Handled | — | [host_map.rs:407](../../crates/crysirror-artemis/src/host_map.rs#L407) |
| `setonrollover` | Route::Control | Handled | — | [host_map.rs:405](../../crates/crysirror-artemis/src/host_map.rs#L405) |
| `setonsoundfinish` | Route::Control | Handled | — | [host_map.rs:443](../../crates/crysirror-artemis/src/host_map.rs#L443) |
| `setonvideofinish` | Route::Control | Handled | — | [host_map.rs:441](../../crates/crysirror-artemis/src/host_map.rs#L441) |
| `setonwindowbutton` | Route::Control | Handled | — | [host_map.rs:437](../../crates/crysirror-artemis/src/host_map.rs#L437) |
| `sfade` | Route::Audio | Handled | — | [host_map.rs:454](../../crates/crysirror-artemis/src/host_map.rs#L454) |
| `sfadein` | Route::Audio | Handled | — | [host_map.rs:450](../../crates/crysirror-artemis/src/host_map.rs#L450) |
| `sfadeout` | Route::Audio | Handled | — | [host_map.rs:451](../../crates/crysirror-artemis/src/host_map.rs#L451) |
| `skip` | Route::Control | Handled | — | [host_map.rs:501](../../crates/crysirror-artemis/src/host_map.rs#L501) |
| `slider` | Route::Control | Handled | — | [host_map.rs:291](../../crates/crysirror-artemis/src/host_map.rs#L291) |
| `span` | Route::Audio | Handled | — | [host_map.rs:455](../../crates/crysirror-artemis/src/host_map.rs#L455) |
| `splay` | Route::Audio | Handled | — | [host_map.rs:449](../../crates/crysirror-artemis/src/host_map.rs#L449) |
| `sstop` | Route::Audio | Handled | — | [host_map.rs:452](../../crates/crysirror-artemis/src/host_map.rs#L452) |
| `statusbar` | Route::Control | Handled | — | [host_map.rs:249](../../crates/crysirror-artemis/src/host_map.rs#L249) |
| `stop` | Route::Control | Handled | — | [host_map.rs:231](../../crates/crysirror-artemis/src/host_map.rs#L231) |
| `sxfade` | Route::Audio | Handled | — | [host_map.rs:453](../../crates/crysirror-artemis/src/host_map.rs#L453) |
| `tag` | Route::Control | Handled | — | [host_map.rs:230](../../crates/crysirror-artemis/src/host_map.rs#L230) |
| `takess` | Route::Capture | Handled | — | [host_map.rs:447](../../crates/crysirror-artemis/src/host_map.rs#L447) |
| `trans` | Route::Control | Handled | — | [host_map.rs:446](../../crates/crysirror-artemis/src/host_map.rs#L446) |
| `trophy` | Policy/platform refusal | Unsupported | trophy platform service | [host_map.rs:480](../../crates/crysirror-artemis/src/host_map.rs#L480) |
| `tweenset` | Route::Control | Handled | — | [host_map.rs:391](../../crates/crysirror-artemis/src/host_map.rs#L391) |
| `uidel` | Route::Layer | Handled | — | [host_map.rs:292](../../crates/crysirror-artemis/src/host_map.rs#L292) |
| `unison` | Route::Input | Handled | — | [host_map.rs:267](../../crates/crysirror-artemis/src/host_map.rs#L267) |
| `var` | Route::Control | Handled | — | [host_map.rs:500](../../crates/crysirror-artemis/src/host_map.rs#L500) |
| `vibrate` | Policy/platform refusal | Unsupported | device vibration outside the host contract | [host_map.rs:465](../../crates/crysirror-artemis/src/host_map.rs#L465) |
| `video` | Route::Media | Handled | — | [host_map.rs:464](../../crates/crysirror-artemis/src/host_map.rs#L464) |
| `voice` | Route::Audio | Handled | — | [host_map.rs:462](../../crates/crysirror-artemis/src/host_map.rs#L462) |
| `wait` | Route::Input | Handled | — | [host_map.rs:294](../../crates/crysirror-artemis/src/host_map.rs#L294) |
| `wordparts` | Route::Control | Handled | — | [host_map.rs:317](../../crates/crysirror-artemis/src/host_map.rs#L317) |
| `writebacklog` | Route::Control | Handled | — | [host_map.rs:333](../../crates/crysirror-artemis/src/host_map.rs#L333) |

## Subselectors and conditional dispatch

Patterns retain their source namespace and guards. `_` is the fallback of that table. Boolean/optional results follow the function's return contract. Call-site names identify the implementation to inspect, including indirect service calls.

### Bindings.rs / Bindings::call

```rust
fn call(&mut self, lua: &mut Lua, id: u32, args: Vec<Value>) -> Result<Vec<Value>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name; under name.as_str()="var"` | `_ if self.variables.contains_key(name)` | self.variables.get | Handled | [1328](../../crates/crysirror-artemis/src/bindings.rs#L1328) |
| `name; under name.as_str()="var"` | `"game.os"` | Local state/value operations | Handled | [1331](../../crates/crysirror-artemis/src/bindings.rs#L1331) |
| `name; under name.as_str()="var"` | `"game.width"` | Local state/value operations | Handled | [1332](../../crates/crysirror-artemis/src/bindings.rs#L1332) |
| `name; under name.as_str()="var"` | `"game.height"` | Local state/value operations | Handled | [1333](../../crates/crysirror-artemis/src/bindings.rs#L1333) |
| `name; under name.as_str()="var"` | `_` | Local state/value operations | Handled | [1334](../../crates/crysirror-artemis/src/bindings.rs#L1334) |
| `name.as_str(); under name.as_str()="isDown" \| "isDownEdge" \| "isUpEdge"` | `"isDown"` | Local state/value operations | Handled | [1376](../../crates/crysirror-artemis/src/bindings.rs#L1376) |
| `name.as_str(); under name.as_str()="isDown" \| "isDownEdge" \| "isUpEdge"` | `"isDownEdge"` | Local state/value operations | Handled | [1380](../../crates/crysirror-artemis/src/bindings.rs#L1380) |
| `name.as_str(); under name.as_str()="isDown" \| "isDownEdge" \| "isUpEdge"` | `_` | Local state/value operations | Handled | [1384](../../crates/crysirror-artemis/src/bindings.rs#L1384) |
| `name; under name.as_str()="overrideKey"` | `b"key"` | Local state/value operations | Handled | [1426](../../crates/crysirror-artemis/src/bindings.rs#L1426) |
| `name; under name.as_str()="overrideKey"` | `b"status"` | Local state/value operations | Handled | [1431](../../crates/crysirror-artemis/src/bindings.rs#L1431) |
| `name; under name.as_str()="overrideKey"` | `_` | Local state/value operations | Empty handler: Original no-op status not established | [1436](../../crates/crysirror-artemis/src/bindings.rs#L1436) |
| `key; under name.as_str()="overrideKey" / status=Some(status)` | `Some(key) if (0..=0x13f).contains(&key)` | self.key_overrides.insert | Handled | [1443](../../crates/crysirror-artemis/src/bindings.rs#L1443) |
| `key; under name.as_str()="overrideKey" / status=Some(status)` | `Some(_)` | Local state/value operations | Empty handler: Original no-op status not established | [1446](../../crates/crysirror-artemis/src/bindings.rs#L1446) |
| `key; under name.as_str()="overrideKey" / status=Some(status)` | `None` | self.key_overrides.insert | Handled | [1447](../../crates/crysirror-artemis/src/bindings.rs#L1447) |
| `key; under name.as_str()="overrideKey" / status=None` | `Some(key) if (0..=0x13f).contains(&key)` | self.key_overrides.remove | Handled | [1455](../../crates/crysirror-artemis/src/bindings.rs#L1455) |
| `key; under name.as_str()="overrideKey" / status=None` | `Some(_)` | Local state/value operations | Empty handler: Original no-op status not established | [1458](../../crates/crysirror-artemis/src/bindings.rs#L1458) |
| `key; under name.as_str()="overrideKey" / status=None` | `None` | self.key_overrides.clear | Handled | [1459](../../crates/crysirror-artemis/src/bindings.rs#L1459) |
| `name; under name.as_str()="debugSkip"` | `b"index"` | Local state/value operations | Handled | [1576](../../crates/crysirror-artemis/src/bindings.rs#L1576) |
| `name; under name.as_str()="debugSkip"` | `b"label"` | String::from_utf8 | Handled | [1581](../../crates/crysirror-artemis/src/bindings.rs#L1581) |
| `name; under name.as_str()="debugSkip"` | `_` | Local state/value operations | Empty handler: Original no-op status not established | [1589](../../crates/crysirror-artemis/src/bindings.rs#L1589) |
| `condition; under name.as_str()="setEventFilter" \| "setLogFilter"` | `name == "setEventFilter"` | Local state/value operations | Handled | [1606](../../crates/crysirror-artemis/src/bindings.rs#L1606) |
| `condition; under name.as_str()="setEventFilter" \| "setLogFilter"` | `name == "setEventFilter"` | Local state/value operations | Handled | [1616](../../crates/crysirror-artemis/src/bindings.rs#L1616) |
| `name.as_str()` | `"include"` | self.include, Vec::new | Handled | [1158](../../crates/crysirror-artemis/src/bindings.rs#L1158) |
| `name.as_str()` | `"now"` | Local state/value operations | Handled | [1162](../../crates/crysirror-artemis/src/bindings.rs#L1162) |
| `name.as_str()` | `"getFrameNumber"` | Local state/value operations | Handled | [1163](../../crates/crysirror-artemis/src/bindings.rs#L1163) |
| `name.as_str()` | `"isFileExists"` | self.resolve_magic_path, self.resolve, self.save_file_exists, self.source.has_script | Handled | [1166](../../crates/crysirror-artemis/src/bindings.rs#L1166) |
| `name.as_str()` | `"convertEncoding"` | Vec::new, String::from_utf8_lossy | Handled | [1183](../../crates/crysirror-artemis/src/bindings.rs#L1183) |
| `name.as_str()` | `"setMagicPath"` | Value::Int, String::from_utf8, self.set_magic_path, Vec::new | Handled | [1227](../../crates/crysirror-artemis/src/bindings.rs#L1227) |
| `name.as_str()` | `"setEventHandler"` | Vec::new, String::from_utf8, self.set_event_handler | Handled | [1268](../../crates/crysirror-artemis/src/bindings.rs#L1268) |
| `name.as_str()` | `"var"` | std::str::from_utf8, self.variables.contains_key, self.variables.get | Handled | [1315](../../crates/crysirror-artemis/src/bindings.rs#L1315) |
| `name.as_str()` | `"tag" \| "enqueueTag"` | self.enqueue, Vec::new | Handled | [1338](../../crates/crysirror-artemis/src/bindings.rs#L1338) |
| `name.as_str()` | `"setTagFilter"` | self.install_tag_filter, Vec::new | Handled | [1342](../../crates/crysirror-artemis/src/bindings.rs#L1342) |
| `name.as_str()` | `"isDown" \| "isDownEdge" \| "isUpEdge"` | Self::number_arg, host_map::key_press_mask | Handled | [1357](../../crates/crysirror-artemis/src/bindings.rs#L1357) |
| `name.as_str()` | `"overrideKey"` | self.key_overrides.insert, self.key_overrides.remove, self.key_overrides.clear, Vec::new | Handled | [1400](../../crates/crysirror-artemis/src/bindings.rs#L1400) |
| `name.as_str()` | `"getScriptStatus"` | Local state/value operations | Handled | [1464](../../crates/crysirror-artemis/src/bindings.rs#L1464) |
| `name.as_str()` | `"setScriptStatus"` | Self::number_arg, self.set_script_status, Vec::new | Handled | [1465](../../crates/crysirror-artemis/src/bindings.rs#L1465) |
| `name.as_str()` | `"getScriptWaitReason"` | Local state/value operations | Handled | [1472](../../crates/crysirror-artemis/src/bindings.rs#L1472) |
| `name.as_str()` | `"getScriptStack"` | self.script_stack.iter, Value::Int, Value::bytes, Value::Table | Handled | [1482](../../crates/crysirror-artemis/src/bindings.rs#L1482) |
| `name.as_str()` | `"setScriptStack"` | String::from_utf8, Vec::new | Handled | [1500](../../crates/crysirror-artemis/src/bindings.rs#L1500) |
| `name.as_str()` | `"random"` | Local state/value operations | Handled | [1539](../../crates/crysirror-artemis/src/bindings.rs#L1539) |
| `name.as_str()` | `"debugSkip"` | String::from_utf8, Vec::new | Handled | [1551](../../crates/crysirror-artemis/src/bindings.rs#L1551) |
| `name.as_str()` | `"setEventFilter" \| "setLogFilter"` | Vec::new | Handled | [1600](../../crates/crysirror-artemis/src/bindings.rs#L1600) |
| `name.as_str()` | `"file"` | self.resolve_magic_path, self.source.read_script | Handled | [1623](../../crates/crysirror-artemis/src/bindings.rs#L1623) |
| `name.as_str()` | `"bindSurface" \| "bindSurfaceAsync"` | self.bind_surface, Vec::new | Handled | [1655](../../crates/crysirror-artemis/src/bindings.rs#L1655) |
| `name.as_str()` | `"unbindSurface"` | self.unbind_surface, Vec::new | Handled | [1663](../../crates/crysirror-artemis/src/bindings.rs#L1663) |
| `name.as_str()` | `"isLoadingSurface"` | Local state/value operations | Handled | [1667](../../crates/crysirror-artemis/src/bindings.rs#L1667) |
| `name.as_str()` | `"clearSurfaceLoadQueue"` | Vec::new | Handled | [1674](../../crates/crysirror-artemis/src/bindings.rs#L1674) |
| `name.as_str()` | `"isPush"` | Local state/value operations | Handled | [1680](../../crates/crysirror-artemis/src/bindings.rs#L1680) |
| `name.as_str()` | `"isDecide"` | Local state/value operations | Handled | [1681](../../crates/crysirror-artemis/src/bindings.rs#L1681) |
| `name.as_str()` | `"getMousePoint"` | Local state/value operations | Handled | [1685](../../crates/crysirror-artemis/src/bindings.rs#L1685) |
| `name.as_str()` | `"getTouchPoint"` | Local state/value operations | Handled | [1689](../../crates/crysirror-artemis/src/bindings.rs#L1689) |
| `name.as_str()` | `"getTouchCount"` | Local state/value operations | Handled | [1693](../../crates/crysirror-artemis/src/bindings.rs#L1693) |
| `name.as_str()` | `"setUseMultiTouch"` | Self::flag, Vec::new | Handled | [1697](../../crates/crysirror-artemis/src/bindings.rs#L1697) |
| `name.as_str()` | `"setUseTouchHold"` | Self::flag, Vec::new | Handled | [1701](../../crates/crysirror-artemis/src/bindings.rs#L1701) |
| `name.as_str()` | `"setUseGlobalCapture"` | Self::flag, Vec::new | Handled | [1705](../../crates/crysirror-artemis/src/bindings.rs#L1705) |
| `name.as_str()` | `"setFlickSensitivity"` | Self::number_arg, Vec::new | Handled | [1709](../../crates/crysirror-artemis/src/bindings.rs#L1709) |
| `name.as_str()` | `other` | Local state/value operations | Handled | [1718](../../crates/crysirror-artemis/src/bindings.rs#L1718) |

### Bindings.rs / Bindings::enqueue

```rust
fn enqueue(&mut self, lua: &Lua, method: &str, args: &[Value]) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `&key` | `Value::Int(1)` | Local state/value operations | Handled | [961](../../crates/crysirror-artemis/src/bindings.rs#L961) |
| `&key` | `Value::Int(index) if *index >= 2` | Local state/value operations | Handled | [962](../../crates/crysirror-artemis/src/bindings.rs#L962) |
| `&key` | `other` | String::from_utf8_lossy | Handled | [963](../../crates/crysirror-artemis/src/bindings.rs#L963) |

### Bindings.rs / Bindings::resolve

```rust
fn resolve(&self, name: &str) -> Option<(String, Vec<u8>)>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!name.contains('/') && !name.ends_with(".lua")` | Local state/value operations | Handled | [822](../../crates/crysirror-artemis/src/bindings.rs#L822) |
| `condition` | `!name.starts_with("system/")` | Local state/value operations | Handled | [825](../../crates/crysirror-artemis/src/bindings.rs#L825) |

### Expr.rs / compare

```rust
fn compare(operator: &str, left: &str, right: &str) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `operator` | `"=="` | Local state/value operations | Handled | [160](../../crates/crysirror-artemis/src/expr.rs#L160) |
| `operator` | `"!="` | Local state/value operations | Handled | [164](../../crates/crysirror-artemis/src/expr.rs#L164) |
| `operator` | `">="` | Local state/value operations | Handled | [168](../../crates/crysirror-artemis/src/expr.rs#L168) |
| `operator` | `_` | Local state/value operations | Handled | [172](../../crates/crysirror-artemis/src/expr.rs#L172) |

### Expr.rs / eval

```rust
fn eval(text: &str, variables: &BTreeMap<String, Vec<u8>>) -> Result<String>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!matches!(operator.as_str(), "!=" \| "==" \| ">=")` | Local state/value operations | Unsupported: Unconditional rejection | [73](../../crates/crysirror-artemis/src/expr.rs#L73) |

### Host_map.rs / callback_tag

```rust
fn callback_tag(name: &str) -> Option<(NativeEvent, CallbackSide)>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(rest) = name.strip_prefix("seton")` | Local state/value operations | Handled | [1318](../../crates/crysirror-artemis/src/host_map.rs#L1318) |
| `condition` | `let Some(rest) = name.strip_prefix("delon")` | Local state/value operations | Handled | [1320](../../crates/crysirror-artemis/src/host_map.rs#L1320) |

### Save.rs / classify

```rust
fn classify(name: &str) -> Store
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name.starts_with("g.")` | Local state/value operations | Handled | [105](../../crates/crysirror-artemis/src/save.rs#L105) |
| `condition` | `name.starts_with("s.")` | Local state/value operations | Handled | [107](../../crates/crysirror-artemis/src/save.rs#L107) |
| `condition` | `name.starts_with("t.")` | Local state/value operations | Handled | [109](../../crates/crysirror-artemis/src/save.rs#L109) |

### Script.rs / parse_asb

```rust
fn parse_asb(name: &str, bytes: &[u8]) -> Result<Vec<Item>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `kind` | `0` | Vec::new | Handled | [324](../../crates/crysirror-artemis/src/script.rs#L324) |
| `kind` | `1` | ItemKind::Label | Handled | [346](../../crates/crysirror-artemis/src/script.rs#L346) |
| `kind` | `other` | Local state/value operations | Unsupported: {name}: item {index}: unknown ASB item type {other} (want 0 command or 1 label) | [354](../../crates/crysirror-artemis/src/script.rs#L354) |

### Video.rs / VideoTask::tick

```rust
fn tick(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        skip_pressed: bool,
    ) -> Result<VideoTick>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(frame) = host .media_frame(client, self.media) .with_context(\|\| format!("video `{}` (`{}`)", self.name, self.entry))?` | self.frames.saturating_add, host.media_image, anyhow::Error::from | Handled | [170](../../crates/crysirror-artemis/src/video.rs#L170) |

### Vm.rs / mount_from_code

```rust
fn mount_from_code(code: u8) -> Result<Mount>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `code` | `0` | Local state/value operations | Handled | [9419](../../crates/crysirror-artemis/src/vm.rs#L9419) |
| `code` | `1` | Local state/value operations | Handled | [9420](../../crates/crysirror-artemis/src/vm.rs#L9420) |
| `code` | `2` | Local state/value operations | Handled | [9421](../../crates/crysirror-artemis/src/vm.rs#L9421) |
| `code` | `other` | Local state/value operations | Unsupported: artemis snapshot carries mount code {other}, not 0..=2 | [9422](../../crates/crysirror-artemis/src/vm.rs#L9422) |

### Vm.rs / scene_tween_param

```rust
fn scene_tween_param(raw: &str) -> (SceneTweenParam, bool)
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"left"` | Local state/value operations | Handled | [1224](../../crates/crysirror-artemis/src/vm.rs#L1224) |
| `name` | `"top"` | Local state/value operations | Handled | [1225](../../crates/crysirror-artemis/src/vm.rs#L1225) |
| `name` | `"alpha"` | Local state/value operations | Handled | [1226](../../crates/crysirror-artemis/src/vm.rs#L1226) |
| `name` | `"xscale"` | Local state/value operations | Handled | [1227](../../crates/crysirror-artemis/src/vm.rs#L1227) |
| `name` | `"yscale"` | Local state/value operations | Handled | [1228](../../crates/crysirror-artemis/src/vm.rs#L1228) |
| `name` | `"rotate"` | Local state/value operations | Handled | [1229](../../crates/crysirror-artemis/src/vm.rs#L1229) |
| `name` | `_` | Local state/value operations | Handled | [1230](../../crates/crysirror-artemis/src/vm.rs#L1230) |

### Vm.rs / Boot::read

```rust
fn read(pack: &Pack) -> Result<Self>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `key.trim().to_ascii_uppercase().as_str()` | `"WIDTH"` | Local state/value operations | Handled | [149](../../crates/crysirror-artemis/src/vm.rs#L149) |
| `key.trim().to_ascii_uppercase().as_str()` | `"HEIGHT"` | Local state/value operations | Handled | [150](../../crates/crysirror-artemis/src/vm.rs#L150) |
| `key.trim().to_ascii_uppercase().as_str()` | `"FPS"` | Local state/value operations | Handled | [151](../../crates/crysirror-artemis/src/vm.rs#L151) |
| `key.trim().to_ascii_uppercase().as_str()` | `"BOOT"` | Local state/value operations | Handled | [152](../../crates/crysirror-artemis/src/vm.rs#L152) |
| `key.trim().to_ascii_uppercase().as_str()` | `"SAVEPATH"` | Local state/value operations | Handled | [153](../../crates/crysirror-artemis/src/vm.rs#L153) |
| `key.trim().to_ascii_uppercase().as_str()` | `_` | Local state/value operations | Empty handler: Original no-op status not established | [154](../../crates/crysirror-artemis/src/vm.rs#L154) |

### Vm.rs / Machine::apply_flag_tag

```rust
fn apply_flag_tag(&mut self, tag: &Tag) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under tag.name.as_str()="writebacklog"` | `let Some(mode) = tag.attr("mode")` | Local state/value operations | Handled | [7330](../../crates/crysirror-artemis/src/vm.rs#L7330) |
| `tag.name.as_str()` | `"alreadyread"` | Local state/value operations | Handled | [7328](../../crates/crysirror-artemis/src/vm.rs#L7328) |
| `tag.name.as_str()` | `"writebacklog"` | Local state/value operations | Handled | [7329](../../crates/crysirror-artemis/src/vm.rs#L7329) |
| `tag.name.as_str()` | `"backlog"` | Local state/value operations | Handled | [7334](../../crates/crysirror-artemis/src/vm.rs#L7334) |
| `tag.name.as_str()` | `"hide"` | Local state/value operations | Handled | [7353](../../crates/crysirror-artemis/src/vm.rs#L7353) |
| `tag.name.as_str()` | `"skip"` | Local state/value operations | Handled | [7359](../../crates/crysirror-artemis/src/vm.rs#L7359) |
| `tag.name.as_str()` | `"automode"` | Local state/value operations | Handled | [7365](../../crates/crysirror-artemis/src/vm.rs#L7365) |
| `tag.name.as_str()` | `"rclick"` | Local state/value operations | Handled | [7380](../../crates/crysirror-artemis/src/vm.rs#L7380) |
| `tag.name.as_str()` | `other` | Local state/value operations | Unsupported: {}: tag `{other}` has a flag contract but no field mapping | [7386](../../crates/crysirror-artemis/src/vm.rs#L7386) |

### Vm.rs / Machine::begin_transition

```rust
fn begin_transition(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<Option<VmYield>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(kind, TransitionKind::Instant)` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [8058](../../crates/crysirror-artemis/src/vm.rs#L8058) |

### Vm.rs / Machine::delete_animation

```rust
fn delete_animation(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(id) = tag.attr("id").map(\|id\| id.into_owned()) && let Some(removed) = self.animations.remove(&id)` | self.node_key, self.layers.contains_key, host.submit | Handled | [7140](../../crates/crysirror-artemis/src/vm.rs#L7140) |

### Vm.rs / Machine::fade_audio

```rust
fn fade_audio(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `tag.name.as_str()` | `"sfade"` | Local state/value operations | Handled | [6290](../../crates/crysirror-artemis/src/vm.rs#L6290) |
| `tag.name.as_str()` | `_` | Local state/value operations | Handled | [6291](../../crates/crysirror-artemis/src/vm.rs#L6291) |
| `condition` | `channel == SFX_CHANNEL && let Some(id) = tag.attr("id")` | Local state/value operations | Handled | [6317](../../crates/crysirror-artemis/src/vm.rs#L6317) |

### Vm.rs / Machine::fade_in_audio

```rust
fn fade_in_audio(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!bgm && let Some(id) = tag.attr("id")` | Local state/value operations | Handled | [6420](../../crates/crysirror-artemis/src/vm.rs#L6420) |

### Vm.rs / Machine::fade_out_audio

```rust
fn fade_out_audio(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `tag.name.as_str()` | `"sfadeout"` | Local state/value operations | Handled | [6445](../../crates/crysirror-artemis/src/vm.rs#L6445) |
| `tag.name.as_str()` | `_` | Local state/value operations | Handled | [6446](../../crates/crysirror-artemis/src/vm.rs#L6446) |

### Vm.rs / Machine::fire_video_finish

```rust
fn fire_video_finish(&mut self, host: &mut dyn HostServices) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(function) = record .attrs .iter() .find(\|(name, _)\| name.as_str() == "function") .and_then(\|(_, value)\| value.as_deref()) .map(\|value\| String::from_utf8_lossy(value).into_owned())` | self.label.clone, self.invoke_lua_handler | Handled | [8489](../../crates/crysirror-artemis/src/vm.rs#L8489) |

### Vm.rs / Machine::layer_z

```rust
fn layer_z(&mut self, id: &str) -> i32
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `id.contains(".btn.")` | Local state/value operations | Handled | [4776](../../crates/crysirror-artemis/src/vm.rs#L4776) |
| `condition` | `id.ends_with(".adv") \|\| id.ends_with(".name") \|\| id.contains(".adv.")` | Local state/value operations | Handled | [4779](../../crates/crysirror-artemis/src/vm.rs#L4779) |

### Vm.rs / Machine::pan_audio

```rust
fn pan_audio(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `tag.name.as_str()` | `"span"` | Local state/value operations | Handled | [6199](../../crates/crysirror-artemis/src/vm.rs#L6199) |
| `tag.name.as_str()` | `_` | Local state/value operations | Handled | [6200](../../crates/crysirror-artemis/src/vm.rs#L6200) |
| `condition` | `channel == SFX_CHANNEL && let Some(id) = tag.attr("id")` | Local state/value operations | Handled | [6226](../../crates/crysirror-artemis/src/vm.rs#L6226) |

### Vm.rs / Machine::play_audio

```rust
fn play_audio(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `tag.name.as_str()` | `"splay"` | Local state/value operations | Handled | [6062](../../crates/crysirror-artemis/src/vm.rs#L6062) |
| `tag.name.as_str()` | `"sfadein"` | Local state/value operations | Handled | [6063](../../crates/crysirror-artemis/src/vm.rs#L6063) |
| `tag.name.as_str()` | `"sxfade"` | Local state/value operations | Handled | [6064](../../crates/crysirror-artemis/src/vm.rs#L6064) |
| `tag.name.as_str()` | `"seplay"` | Local state/value operations | Handled | [6065](../../crates/crysirror-artemis/src/vm.rs#L6065) |
| `tag.name.as_str()` | `"sefadein"` | Local state/value operations | Handled | [6066](../../crates/crysirror-artemis/src/vm.rs#L6066) |
| `tag.name.as_str()` | `_` | Local state/value operations | Handled | [6067](../../crates/crysirror-artemis/src/vm.rs#L6067) |

### Vm.rs / Machine::pump_input

```rust
fn pump_input(&mut self) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `host_map::key_press_mask(code).is_some_and(\|bit\| pressed & bit != 0) && self.fire_key_push(code)? && !self.click_wait` | Local state/value operations | Handled | [5594](../../crates/crysirror-artemis/src/vm.rs#L5594) |

### Vm.rs / Machine::record_animation

```rust
fn record_animation(&mut self, tag: &Tag) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under mode.as_str()="init" \| "add"` | `mode == "init"` | self.layer_z, self.animations.insert | Handled | [6763](../../crates/crysirror-artemis/src/vm.rs#L6763) |
| `mode.as_str()` | `"init" \| "add"` | self.resolve_pack_path, Self::parse_animation_clip, self.layer_z, self.animations.insert, self.animation_time | Handled | [6745](../../crates/crysirror-artemis/src/vm.rs#L6745) |
| `mode.as_str()` | `"end"` | self.animation_time, self.animations.get_mut | Handled | [6812](../../crates/crysirror-artemis/src/vm.rs#L6812) |
| `mode.as_str()` | `_` | Local state/value operations | Handled | [6823](../../crates/crysirror-artemis/src/vm.rs#L6823) |

### Vm.rs / Machine::resume_click_wait

```rust
fn resume_click_wait(&mut self) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!( top.items.get(top.at), Some(Item { kind: ItemKind::Tag { name, .. }, .. }) if name == "@" )` | Local state/value operations | Handled | [2710](../../crates/crysirror-artemis/src/vm.rs#L2710) |

### Vm.rs / Machine::run_command

```rust
fn run_command(&mut self, tag: &Tag) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `command.as_str()` | `"automode"` | Local state/value operations | Handled | [7486](../../crates/crysirror-artemis/src/vm.rs#L7486) |
| `command.as_str()` | `"skip"` | Local state/value operations | Handled | [7487](../../crates/crysirror-artemis/src/vm.rs#L7487) |
| `command.as_str()` | `other` | Local state/value operations | Unsupported: Unconditional rejection | [7488](../../crates/crysirror-artemis/src/vm.rs#L7488) |

### Vm.rs / Machine::run_native

```rust
fn run_native(
        &mut self,
        host: &mut dyn HostServices,
        tag: Tag,
        route: Route,
        origin: Origin,
    ) -> Result<Option<VmYield>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under tag.name.as_str()="scetween"` | `let Some(kind) = tag.attr("type")` | Local state/value operations | Handled | [3972](../../crates/crysirror-artemis/src/vm.rs#L3972) |
| `condition; under tag.name.as_str()="scetween"` | `matches!(kind.as_ref(), "hide" \| "show")` | Local state/value operations | Handled | [3973](../../crates/crysirror-artemis/src/vm.rs#L3973) |
| `tag.name.as_str()` | `"video"` | self.begin_video | Handled | [3318](../../crates/crysirror-artemis/src/vm.rs#L3318) |
| `tag.name.as_str()` | `"jump"` | self.pack.open, Self::frame, self.frames.push, self.frames.last_mut, self.seek | Handled | [3319](../../crates/crysirror-artemis/src/vm.rs#L3319) |
| `tag.name.as_str()` | `"call"` | self.resolve_pack_path, self.pack.open, Machine::frame, self.frames.last, Arc::clone | Handled | [3398](../../crates/crysirror-artemis/src/vm.rs#L3398) |
| `tag.name.as_str()` | `"return"` | self.frames.pop, self.frames.last, self.frames.is_empty | Handled | [3446](../../crates/crysirror-artemis/src/vm.rs#L3446) |
| `tag.name.as_str()` | `"if" \| "elseif"` | crate::expr::atoi, self.seek_item | Handled | [3471](../../crates/crysirror-artemis/src/vm.rs#L3471) |
| `tag.name.as_str()` | `"stop" \| "exit" \| "EXIT"` | self.frames.last_mut, self.set_script_status, self.park_yield | Handled | [3495](../../crates/crysirror-artemis/src/vm.rs#L3495) |
| `tag.name.as_str()` | `"calllua"` | self.lua_function, self.command_table, self.sync_host_state, self.drain_host_requests | Handled | [3515](../../crates/crysirror-artemis/src/vm.rs#L3515) |
| `tag.name.as_str()` | `"@"` | self.set_script_status, self.consume_click_push, self.frames.last_mut | Handled | [3568](../../crates/crysirror-artemis/src/vm.rs#L3568) |
| `tag.name.as_str()` | `"wait"` | self.begin_wait | Handled | [3588](../../crates/crysirror-artemis/src/vm.rs#L3588) |
| `tag.name.as_str()` | `"trans"` | self.begin_transition | Handled | [3589](../../crates/crysirror-artemis/src/vm.rs#L3589) |
| `tag.name.as_str()` | `"lyc"` | self.create_layer | Handled | [3590](../../crates/crysirror-artemis/src/vm.rs#L3590) |
| `tag.name.as_str()` | `"lydel"` | self.remove_layer | Handled | [3594](../../crates/crysirror-artemis/src/vm.rs#L3594) |
| `tag.name.as_str()` | `"lyprop"` | VmYield::WaitUntil | Handled | [3598](../../crates/crysirror-artemis/src/vm.rs#L3598) |
| `tag.name.as_str()` | `"lyrename"` | self.rename_layer | Handled | [3602](../../crates/crysirror-artemis/src/vm.rs#L3602) |
| `tag.name.as_str()` | `"reset"` | self.pack.open, Self::frame, self.label.clear, self.set_script_status, self.bindings.clear_queue | Handled | [3621](../../crates/crysirror-artemis/src/vm.rs#L3621) |
| `tag.name.as_str()` | `"lytween"` | self.begin_tween | Handled | [3719](../../crates/crysirror-artemis/src/vm.rs#L3719) |
| `tag.name.as_str()` | `"lytweendel"` | self.end_tweens | Handled | [3723](../../crates/crysirror-artemis/src/vm.rs#L3723) |
| `tag.name.as_str()` | `"tweenset"` | self.open_tween_set | Handled | [3730](../../crates/crysirror-artemis/src/vm.rs#L3730) |
| `tag.name.as_str()` | `"/tweenset"` | self.close_tween_set | Handled | [3734](../../crates/crysirror-artemis/src/vm.rs#L3734) |
| `tag.name.as_str()` | `"rt"` | VmYield::WaitUntil | Handled | [3738](../../crates/crysirror-artemis/src/vm.rs#L3738) |
| `tag.name.as_str()` | `"lyevent"` | self.register_layer_event | Handled | [3741](../../crates/crysirror-artemis/src/vm.rs#L3741) |
| `tag.name.as_str()` | `"lysave"` | self.layers.get, self.node_key, self.pending_captures.push, VmYield::WaitUntil | Handled | [3745](../../crates/crysirror-artemis/src/vm.rs#L3745) |
| `tag.name.as_str()` | `"takess"` | self.pending_captures.push, VmYield::WaitUntil | Handled | [3763](../../crates/crysirror-artemis/src/vm.rs#L3763) |
| `tag.name.as_str()` | `"savess"` | host.begin_frame_capture | Handled | [3779](../../crates/crysirror-artemis/src/vm.rs#L3779) |
| `tag.name.as_str()` | `"splay" \| "seplay" \| "voice" \| "sxfade"` | self.play_audio | Handled | [3785](../../crates/crysirror-artemis/src/vm.rs#L3785) |
| `tag.name.as_str()` | `"sfadein" \| "sefadein"` | self.fade_in_audio | Handled | [3789](../../crates/crysirror-artemis/src/vm.rs#L3789) |
| `tag.name.as_str()` | `"sfadeout" \| "sefadeout"` | self.fade_out_audio | Handled | [3793](../../crates/crysirror-artemis/src/vm.rs#L3793) |
| `tag.name.as_str()` | `"sfade" \| "sefade"` | self.fade_audio | Handled | [3797](../../crates/crysirror-artemis/src/vm.rs#L3797) |
| `tag.name.as_str()` | `"span" \| "sepan"` | self.pan_audio | Handled | [3801](../../crates/crysirror-artemis/src/vm.rs#L3801) |
| `tag.name.as_str()` | `"sstop"` | self.stop_audio | Handled | [3805](../../crates/crysirror-artemis/src/vm.rs#L3805) |
| `tag.name.as_str()` | `"sestop"` | self.stop_audio | Handled | [3810](../../crates/crysirror-artemis/src/vm.rs#L3810) |
| `tag.name.as_str()` | `"/voice"` | self.stop_audio | Handled | [3815](../../crates/crysirror-artemis/src/vm.rs#L3815) |
| `tag.name.as_str()` | `"fontinit"` | self.load_font | Handled | [3820](../../crates/crysirror-artemis/src/vm.rs#L3820) |
| `tag.name.as_str()` | `"var"` | self.set_variable, VmYield::WaitUntil | Handled | [3824](../../crates/crysirror-artemis/src/vm.rs#L3824) |
| `tag.name.as_str()` | `"chgmsg" \| "/chgmsg"` | self.select_message_layer | Handled | [3835](../../crates/crysirror-artemis/src/vm.rs#L3835) |
| `tag.name.as_str()` | `"glyph"` | self.record_glyph | Handled | [3841](../../crates/crysirror-artemis/src/vm.rs#L3841) |
| `tag.name.as_str()` | `"anime"` | self.record_animation, self.advance_animations | Handled | [3846](../../crates/crysirror-artemis/src/vm.rs#L3846) |
| `tag.name.as_str()` | `"animedel"` | self.delete_animation | Handled | [3851](../../crates/crysirror-artemis/src/vm.rs#L3851) |
| `tag.name.as_str()` | `"caption"` | self.set_caption | Handled | [3855](../../crates/crysirror-artemis/src/vm.rs#L3855) |
| `tag.name.as_str()` | `"statusbar"` | Local state/value operations | Handled | [3862](../../crates/crysirror-artemis/src/vm.rs#L3862) |
| `tag.name.as_str()` | `"alreadyread" \| "writebacklog" \| "backlog" \| "hide" \| "skip" \| "automode" \| "rclick"` | self.apply_flag_tag | Handled | [3866](../../crates/crysirror-artemis/src/vm.rs#L3866) |
| `tag.name.as_str()` | `"keyconfig"` | self.set_key_config | Handled | [3871](../../crates/crysirror-artemis/src/vm.rs#L3871) |
| `tag.name.as_str()` | `"mouse"` | self.move_mouse | Handled | [3875](../../crates/crysirror-artemis/src/vm.rs#L3875) |
| `tag.name.as_str()` | `"autosave"` | self.set_autosave | Handled | [3879](../../crates/crysirror-artemis/src/vm.rs#L3879) |
| `tag.name.as_str()` | `"exec"` | self.run_command | Handled | [3883](../../crates/crysirror-artemis/src/vm.rs#L3883) |
| `tag.name.as_str()` | `"prohibit" \| "indent" \| "wordparts"` | self.set_message_layout | Handled | [3887](../../crates/crysirror-artemis/src/vm.rs#L3887) |
| `tag.name.as_str()` | `"font"` | self.set_message_font | Handled | [3891](../../crates/crysirror-artemis/src/vm.rs#L3891) |
| `tag.name.as_str()` | `"print"` | VmYield::WaitUntil | Handled | [3898](../../crates/crysirror-artemis/src/vm.rs#L3898) |
| `tag.name.as_str()` | `"ruby"` | self.open_ruby | Handled | [3901](../../crates/crysirror-artemis/src/vm.rs#L3901) |
| `tag.name.as_str()` | `"/ruby"` | VmYield::WaitUntil | Handled | [3905](../../crates/crysirror-artemis/src/vm.rs#L3905) |
| `tag.name.as_str()` | `"rp"` | self.run_backlog_annotation | Handled | [3908](../../crates/crysirror-artemis/src/vm.rs#L3908) |
| `tag.name.as_str()` | `"tag"` | self.enqueue_native_tag | Handled | [3914](../../crates/crysirror-artemis/src/vm.rs#L3914) |
| `tag.name.as_str()` | `"loop"` | self.run_loop | Handled | [3918](../../crates/crysirror-artemis/src/vm.rs#L3918) |
| `tag.name.as_str()` | `"macroadd"` | self.add_macro | Handled | [3919](../../crates/crysirror-artemis/src/vm.rs#L3919) |
| `tag.name.as_str()` | `"macrodel"` | self.delete_macro | Handled | [3923](../../crates/crysirror-artemis/src/vm.rs#L3923) |
| `tag.name.as_str()` | `"avoid"` | self.begin_avoid | Handled | [3927](../../crates/crysirror-artemis/src/vm.rs#L3927) |
| `tag.name.as_str()` | `"unison"` | self.begin_unison | Handled | [3928](../../crates/crysirror-artemis/src/vm.rs#L3928) |
| `tag.name.as_str()` | `"slider"` | self.record_slider | Handled | [3929](../../crates/crysirror-artemis/src/vm.rs#L3929) |
| `tag.name.as_str()` | `"uidel"` | self.delete_ui | Handled | [3933](../../crates/crysirror-artemis/src/vm.rs#L3933) |
| `tag.name.as_str()` | `"backloglayer"` | self.bind_backlog_layer | Handled | [3937](../../crates/crysirror-artemis/src/vm.rs#L3937) |
| `tag.name.as_str()` | `"fontdefault"` | self.set_default_font | Handled | [3941](../../crates/crysirror-artemis/src/vm.rs#L3941) |
| `tag.name.as_str()` | `"/font"` | self.pop_font | Handled | [3945](../../crates/crysirror-artemis/src/vm.rs#L3945) |
| `tag.name.as_str()` | `"link"` | self.open_link | Handled | [3949](../../crates/crysirror-artemis/src/vm.rs#L3949) |
| `tag.name.as_str()` | `"/link"` | self.close_link | Handled | [3953](../../crates/crysirror-artemis/src/vm.rs#L3953) |
| `tag.name.as_str()` | `"linkreset"` | self.links.clear | Handled | [3957](../../crates/crysirror-artemis/src/vm.rs#L3957) |
| `tag.name.as_str()` | `"linkenable" \| "linkdisable"` | self.toggle_links | Handled | [3963](../../crates/crysirror-artemis/src/vm.rs#L3963) |
| `tag.name.as_str()` | `other if host_map::callback_tag(other).is_some()` | self.update_callback | Handled | [3967](../../crates/crysirror-artemis/src/vm.rs#L3967) |
| `tag.name.as_str()` | `"scetween"` | self.update_scene_tween | Handled | [3971](../../crates/crysirror-artemis/src/vm.rs#L3971) |
| `tag.name.as_str()` | `"save"` | self.write_save | Handled | [3987](../../crates/crysirror-artemis/src/vm.rs#L3987) |
| `tag.name.as_str()` | `"load"` | self.load_save | Handled | [3994](../../crates/crysirror-artemis/src/vm.rs#L3994) |
| `tag.name.as_str()` | `"flip"` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [4003](../../crates/crysirror-artemis/src/vm.rs#L4003) |
| `tag.name.as_str()` | `other` | Local state/value operations | Unsupported: Unconditional rejection | [4004](../../crates/crysirror-artemis/src/vm.rs#L4004) |

### Vm.rs / Machine::select_message_layer

```rust
fn select_message_layer(&mut self, tag: &Tag) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `tag.name == "/chgmsg"` | self.message_layers.pop | Handled | [6631](../../crates/crysirror-artemis/src/vm.rs#L6631) |

### Vm.rs / Machine::set_message_layout

```rust
fn set_message_layout(&mut self, tag: &Tag) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `tag.name.as_str()` | `"prohibit"` | Local state/value operations | Handled | [7522](../../crates/crysirror-artemis/src/vm.rs#L7522) |
| `tag.name.as_str()` | `"indent"` | Local state/value operations | Handled | [7530](../../crates/crysirror-artemis/src/vm.rs#L7530) |
| `tag.name.as_str()` | `"wordparts"` | Local state/value operations | Handled | [7544](../../crates/crysirror-artemis/src/vm.rs#L7544) |
| `tag.name.as_str()` | `other` | Local state/value operations | Unsupported: {}: tag `{other}` has a layout contract but no field mapping | [7549](../../crates/crysirror-artemis/src/vm.rs#L7549) |

### Vm.rs / Machine::step

```rust
fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> Result<VmYield>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under item.kind=ItemKind::Tag { name, attrs }` | `tag.name == "wt"` | self.bindings.queue_empty, VmYield::WaitUntil | Handled | [2978](../../crates/crysirror-artemis/src/vm.rs#L2978) |

### Vm.rs / Machine::stop_audio

```rust
fn stop_audio(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `tag.name.as_str()` | `"sstop" \| "sfadeout"` | Local state/value operations | Handled | [6473](../../crates/crysirror-artemis/src/vm.rs#L6473) |
| `tag.name.as_str()` | `"sestop" \| "sefadeout"` | Local state/value operations | Handled | [6474](../../crates/crysirror-artemis/src/vm.rs#L6474) |
| `tag.name.as_str()` | `_` | Local state/value operations | Handled | [6475](../../crates/crysirror-artemis/src/vm.rs#L6475) |
| `condition` | `let Some(id) = tag.attr("id")` | Local state/value operations | Handled | [6487](../../crates/crysirror-artemis/src/vm.rs#L6487) |

### Vm.rs / Machine::update_scene_tween

```rust
fn update_scene_tween(&mut self, tag: &Tag) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `tag.attr("mode").as_deref().unwrap_or_default()` | `"init"` | self.init_scene_tween | Handled | [7166](../../crates/crysirror-artemis/src/vm.rs#L7166) |
| `tag.attr("mode").as_deref().unwrap_or_default()` | `"add"` | self.add_scene_tween | Handled | [7167](../../crates/crysirror-artemis/src/vm.rs#L7167) |
| `tag.attr("mode").as_deref().unwrap_or_default()` | `_` | Local state/value operations | Handled | [7168](../../crates/crysirror-artemis/src/vm.rs#L7168) |

### Vm.rs / Tag::only

```rust
fn only(&self, allowed: &[&str]) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `allowed.contains(&name.as_str()) \|\| name == "eq" \|\| positional` | Local state/value operations | Handled | [432](../../crates/crysirror-artemis/src/vm.rs#L432) |

### Vm.rs / TransitionList::from_type

```rust
fn from_type(name: &str) -> Option<Self>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"in"` | Local state/value operations | Handled | [1201](../../crates/crysirror-artemis/src/vm.rs#L1201) |
| `name` | `"out"` | Local state/value operations | Handled | [1202](../../crates/crysirror-artemis/src/vm.rs#L1202) |
| `name` | `"show"` | Local state/value operations | Handled | [1203](../../crates/crysirror-artemis/src/vm.rs#L1203) |
| `name` | `"hide"` | Local state/value operations | Handled | [1204](../../crates/crysirror-artemis/src/vm.rs#L1204) |
| `name` | `"backlog_down_in"` | Local state/value operations | Handled | [1205](../../crates/crysirror-artemis/src/vm.rs#L1205) |
| `name` | `"backlog_down_out"` | Local state/value operations | Handled | [1206](../../crates/crysirror-artemis/src/vm.rs#L1206) |
| `name` | `"backlog_up_in"` | Local state/value operations | Handled | [1207](../../crates/crysirror-artemis/src/vm.rs#L1207) |
| `name` | `"backlog_up_out"` | Local state/value operations | Handled | [1208](../../crates/crysirror-artemis/src/vm.rs#L1208) |
| `name` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [1209](../../crates/crysirror-artemis/src/vm.rs#L1209) |
