# Pasture developer reference

[All engines](README.md)

Mode: **logic port** (see the [crate README](../../crates/crysirror-pasture/README.md)).
The sample build contains no script or bytecode carrier; the complete
game behaviour is native i386 code plus literals inside `game.exe`. Supporting
the game therefore means reimplementing the original program's logic against
CrySirror shared services, not hosting a VM. Nothing here is an `adopt`
operation catalogue: there are no opcodes, no syscall IDs and no dispatch
table to enumerate.

## Engine and title archive

| Layer | Identifier | Scope |
| --- | --- | --- |
| Engine | `pasture` (crate `crysirror-pasture`, ABI profile `pasture-i386-2026-06`) | The private framework: PE32 i386 layout, `.tad` picture containers, exe-embedded UTF-16LE text pool, the 261-word `system.dat`, the HLSL shader pair |
| Title archive | `pasture-title-2026-06` (the sample build) | The measured RVA/size tables, the day/economy/trust/outbreak rules, the save slot and `save.dat` record layout, the HUD line and the audio trigger schedule |

The title's own name is not repeated in this reference; the PDB path records it
as the title project. The owner ruled the crate an engine-level one on
2026-12-06 and named the engine
`pasture`; the binary itself carries no engine name (no engine string, no
version resource). The binary is **not** a NekoPack title; see
[Identity](#1-abi-and-identity).

Multi-title evidence, second-hand only (⚠️ forum posts and file listings, not
re-measured here): other titles of the same circle ship a `system.dat` or
`.tad` containers, and the catalogue is about 41 titles. That supports a
shared format layer. It does **not** establish shared rules, RVAs or save
layouts: only the sample archive is analysed and implemented, and the launch
gate refuses any other executable digest by name (see
[Title archive selection](#13-title-archive-selection)).

## Profiles

| Profile | Binary identity | Architecture | Execution boundary |
| --- | --- | --- | --- |
| `pasture-i386-2026-06` (engine ABI) / archive `pasture-title-2026-06` | `game.exe` 926,720 B, SHA-256 `9c5f86d6448d4767ce56bd10c10f85fc30f4ca23be909268f28445fb4bd5da67`, PDB `<project>\Release\<project>.pdb` (GUID `b4e8672d…cbe1b8`, age 721) | PE32 GUI i386, image base `0x400000`, entry RVA `0x4a59f`, 6 sections | Native game logic reimplemented in Rust; window, devices and output owned by the CrySirror host |

One archive exists. A second release of the same title, or another Pasture
title, is a new archive: the measured RVA/size table below is bound to this
digest and must not be reused for another build without re-deriving it.

Native behaviour denominator: **unknown** (分母未知). The 907 entry points below
are *heuristic* function starts (call targets plus `55 8B EC` / `8B FF 55`
prologues); the compiler inlined accessors into call sites, so no static
census of native behaviours exists. The byte and RVA figures are measured; the
behaviour counts are not.

## 1. ABI and identity

### 1.1 PE facts (measured, this digest)

| Section | RVA | Virtual size | Raw size | Content |
| --- | ---: | ---: | ---: | --- |
| `.text` | `0x001000` | 303,763 | 304,128 | Native i386 code |
| `.rdata` | `0x04c000` | 184,934 | 185,344 | IAT, UTF-16LE string pool, `.tad` path table, format strings |
| `.data` | `0x07a000` | 201,676,312 | 268,800 | Initialised pointers plus a ~192 MB BSS tail for all game state |
| `.rsrc` | `0x0c0d0000` | 104,456 | 104,960 | ICON, GROUP_ICON, MANIFEST only |
| `.reloc` | `0x0c0ea000` | 51,472 | 51,712 | 25,206 `HIGHLOW` entries |
| `.trstr` | `0x0c0f7000` | 3,504 | 3,584 | Patch-added translation strings (not a linker section) |

Data directories: `import`, `resource`, `security` (7,152 B Authenticode blob),
`basereloc`, `debug`, `loadcfg`, `iat` (`0x4c000`, 476 B). **No `export`
directory and no `exception` directory** (x86 build, no `.pdata`). No
`VS_VERSIONINFO` resource: no CompanyName, ProductName or FileDescription can
be read from the binary. The application manifest is a bare `asInvoker`
assembly with no DPI-awareness entry.

Imports (14 modules, 105 named imports): `d3d11.dll` `D3D11CreateDeviceAndSwapChain`;
`d3dcompiler_47.dll` `D3DCompileFromFile`; `d2d1.dll` ordinal 1
(`D2D1CreateFactory`); `dwrite.dll` `DWriteCreateFactory`; `KERNEL32` 26
(`CreateFileW`, `ReadFile`, `SetFilePointer`, `QueryPerformanceCounter`,
`LoadLibraryExW`, `GetProcAddress`, …); `USER32` 28 (`RegisterClassExW`,
`CreateWindowExW`, `PeekMessageW`, `DispatchMessageW`, `DefWindowProcW`,
`GetAsyncKeyState`, `SetTimer`, `wsprintfW`, …); `VCRUNTIME140` 9;
`api-ms-win-crt-{heap,locale,math,runtime,stdio,utility}` 35 total (includes
`fopen_s`/`fread`/`fwrite`/`fclose` and `rand`/`srand`); `ole32` 3
(`CoInitializeEx`, `CoCreateInstance`, `PropVariantClear`).

`XAudio2Create` and `XAudio2CreateWithVersionInfo` are **absent from the import
table**; they are resolved at run time by `LoadLibraryExW("xaudio2_9.dll")` +
`GetProcAddress` in `0x6db0`. A static import-only inventory misses the entire
audio subsystem.

### 1.2 Identity conclusion

**This is not a NekoPack title.** GARbro's NekoPack openers
(`ArcFormats/Nekopack/ArcNEKO{,_2,_3}.cs`) handle the `NEKO` (`0x4F4B454E`)
archive signature with `script/*.nut` Squirrel scripts and an `image/`
directory. Measured against this binary and its installation:

| Discriminator | GARbro NekoPack | This sample |
| --- | --- | --- |
| Archive signature `NEKO` | required | absent; no archive container at all, 895 loose files |
| Script carrier | `script/*.nut` (Squirrel) | none: no `.nut`/`.lua`/`.ks`; three plain `.txt` in the package |
| `NEKO`/`squirrel`/`neko` strings | present | absent |
| Image root | `image/{actor,back,…}` | `pic/{bg,hframe,icon,menu,unit}` |
| Text location | script files | UTF-16LE literals inside `game.exe` |

The name "NekoPack" came from the `.tad` + `Shaders/*.hlsl` layout, which is not
NekoPack evidence. The program's own identity is its title name (PDB path and
a UTF-16 literal; the fan patch appends a credit line to a string segment);
the title's name is not repeated here. The engine name is
not carried in the binary; `pasture` is the owner's engine-level identifier for
the framework, established from the shared-file evidence above (⚠️). Toolchain:
MSVC x86 `/O2`-style output (inlined IAT loaders into `call reg`), Direct3D 11
device, Direct2D/DirectWrite text, XAudio2.

### 1.3 Title archive selection

Launch detection reads the folder, not the binary, for the engine:

| Structural fact | Why it is the engine's |
| --- | --- |
| `system/system.dat` present | the 261-word blob the analysed title reads; second-hand reports place it in other titles too (⚠️) |
| `pic/**/*.tad` present | the `.tad` picture container tree of the analysed title; reported elsewhere too (⚠️) |
| `Shaders/*.hlsl` present | the vertex/pixel shader pair the port replaces with shared rendering |
| `game.exe` present, no archive container | loose-file layout; an `xp3`/`arc`/`pck`/`pak`/`int` file means this is not that layout |

The executable's SHA-256 is then a **title selector**: `text::title_archive`
looks it up in `text::TITLE_ARCHIVES`, whose only entry is
`pasture-title-2026-06`. An unknown digest fails by name at both the launch plan
and the session boot, listing every implemented archive with its digest; no
RVA table, rule or save layout is applied to it. The digest is therefore not a
detection condition: a structurally matching folder is Pasture even when its
title is unimplemented, and the refusal says so.

### 1.4 Module table (measured bytes, heuristic entries)

`bytes` sums attributed function bodies. `span` is the min/max RVA of the
attributed entries, not a contiguous region: the linker interleaved modules.
A body can carry anchors of more than one row (window and input overlap, as do
CRT and file IO), so the column is not a partition of `.text`.

| Module | Functions | Bytes | Span | Evidence |
| --- | ---: | ---: | --- | --- |
| CRT startup / termination | 81 | 26,456 | `0x001240`–`0x04b150` | `_initterm`, `_initterm_e`, `_c_exit`, `exit`, `__CxxFrameHandler3`, `_except_handler4_common` |
| Window, message pump, WinMain | 11 | 3,087 | `0x0448a0`–`0x045160` | `RegisterClassExW` `0x44df4`, `CreateWindowExW` `0x44e61`, `PeekMessageW` `0x44fd0`, `SendMessageW(WM_TIMER)` `0x4508b`; WndProc `0x448a0` |
| D3D11 device, swap chain, COM | 5 | 1,364 | `0x0058c0`–`0x005b40` | `D3D11CreateDeviceAndSwapChain` `0x58c0`; `CoInitializeEx`/`CoCreateInstance` in the same body |
| HLSL compile and pipeline state | 3 | 718 | `0x005b40`–`0x005e00` | `D3DCompileFromFile` `0x5b40`; literals `vs_5_0`, `ps_5_0`, `Shaders\VertexShader.hlsl`, `Shaders\PixelShader.hlsl` in `0x5bf0` |
| Direct2D / DirectWrite text | 4 | 2,345 | `0x0045f4`–`0x045097` | `D2D1CreateFactory` `0x44e89`, `DWriteCreateFactory` `0x44e9b`; `SimHei` font creation `0x45f4`, `0x1ed90`, `0x3d1a0`; `Regular` weight literal |
| `.tad` container + texture upload | 8 | 1,025 | `0x006240`–`0x0064c0` | `[LoadTex2S]`/`[SetTex2S]` debug strings `0x50410`–`0x506d4`; 209 `pic\*.tad` path literals `0x5096c`–`0x0523f0`, `0x076348`–`0x0766c0` |
| Audio (XAudio2 + RIFF WAV) | 3 | 564 | `0x006db0`–`0x006f10` | `xaudio2_9.dll` loader `0x6db0`; RIFF/`WAVE` parse `0x6e60` (`0x46464952`/`0x45564157`); `SetFilePointer` `0x6f10` |
| File IO, `system.dat`, `save.dat` | 20 | 14,299 | `0x0064c0`–`0x045450` | `fopen_s`/`fwrite`/`fread` sites; `system\system.dat` `0x50954`, `system\save.dat` `0x50944` |
| Input (keyboard/mouse) | 4 | 2,082 | `0x025b20`–`0x0448a0` | `GetAsyncKeyState` `0x448a0`, `0x25b20`; `GetCursorPos`/`ScreenToClient`/`PtInRect` |
| **Game logic** (scene, rules, UI) | 876 | 294,086 | `0x001240`–`0x04b293` | Everything else; text-heavy and `rand`-bearing bodies listed in section 4 |

Total `.text` coverage: 303,763 bytes, 907 entries. Platform/engine closure
reaches 31 functions / 9,101 bytes (3.0%); the remaining 876 functions /
294,086 bytes (96.8%) are game behaviour. That ratio is the support decision:
there is no small engine core to extract, the volume is the game.

## 2. Execution

### 2.1 Process start and frame loop

`0x4a59f` (`_WinMainCRTStartup` shape) initialises the CRT and calls the user
entry `0x44d50`. That function is the whole host setup in one 839-byte body
(`/O2` inlined everything):

1. `QueryPerformanceFrequency` into `[esp+0x94]`, `QueryPerformanceCounter`
   into `[esp+0x88]`.
2. `WNDCLASSEXW` on the stack: `cbSize = 0x30`, `style = 3` (`CS_HREDRAW|CS_VREDRAW`),
   `lpfnWndProc = 0x448a0`, `lpszClassName = 0x476328`, `hIcon = LoadIconW`,
   `hCursor = LoadCursorW(0, 0x7F00)` (`IDC_ARROW`), `cbWndExtra = 0x12`;
   `RegisterClassExW` at `0x44df4`.
3. `AdjustWindowRect(client 0xCB0000)`, `CreateWindowExW` with
   `style = 0x00CB0000` (`WS_OVERLAPPEDWINDOW|WS_VISIBLE`), `0x80000000`
   position sentinels (`CW_USEDEFAULT`), title from `0xc4f7d78`.
4. `0x58c0` (D3D11 device + swap chain + COM), `D2D1CreateFactory`,
   `DWriteCreateFactory`, then `call [device+0x24]` (a vtable slot) and
   `0x6db0` (XAudio2 load).
5. `ShowWindow`, `ShowCursor(0)`, `UpdateWindow`.
6. Frame loop: `PeekMessageW` → `TranslateMessage` / `DispatchMessageW`;
   otherwise `QueryPerformanceCounter`, `0x44a610` (delta conversion, called
   twice), then `SendMessageW(hwnd, 0x113 /* WM_TIMER */, 1, 0)`.

Consequence for a port: **the game tick is a self-posted `WM_TIMER` message,
not a callback in the pump.** All simulation and drawing happen inside the
window procedure `0x448a0` and its callees, and `0x44a610` is the only pacing
arithmetic (QPC delta to seconds). A port that keeps a 60 Hz tick but drives
update and present from the host loop preserves the same ordering; the sample
uses no `Sleep`, no `WaitMessage` and no blocking present wait.

The tick body `0x25b20` dispatches by the screen-mode word `0xc4bc2ec`: mode 0
runs the boot body `0x40ed0` (`0x25df2`), mode 1 the title frame `0x44290`
(`0x25e85`) and mode 2 the game frame `0x42db80` (`0x25e91`). The title body is
**time-invariant**: it uploads/draws the `pic\title.tad` segments and the five
menu bars from the pointer-driven selection only, and reads no clock, timer,
tick counter or random source. Its menu draw order is measured: the selected
item pushes segment 2 — the 290x26 highlight ribbon (`push 2` at `0x4458a`,
quad `0x76830`/`0x76a14` = client `882..1172`, `y = 254 + 85i +- 13` from
`0x476d68`/`0x476b18`) — and then falls through into the label arm
(`push edi` at `0x44623`, segment `i + 3`, quad `0x3ed1999a`/`0x3f4ccccd` =
client `902..1152`, `y = 238 + 85i +- 30` from `0x476d48`/`0x476b54`); the
ribbon is queued first, is 20 px wider than the label on each side, and both
are drawn 1:1 (290x26 and 250x60) as straight-alpha sprites: the label segments
carry their own alpha holes (`pic/title.tad` segment 3 is 250x60 with 11
transparent columns per side, rows 0..4 and 54..59 empty and interior holes in
every covered row), so the ribbon stays visible through the label's band - 3,498
of its 3,914 alpha pixels for item 0, against 0 if the label were a filled quad -
and only a port that flattened that channel could make the selection band read
as two flanks. The only time-driven frame in the boot
chain is
the logo fade of states 1/2 (alpha `0xc4bec8c` stepped +-3/+-5 at `0x410d7`
and `0x4129c`), which ends at the terminal store `0x41341` before mode 1 is
entered. A full-frame change on an idle title screen therefore has no native
source; a frame pair that differs there comes from outside the title body
(e.g. a host/app switch), not from a scrolling background.

### 2.2 State machine

There is no scene enum, no scene-name table and no opcode dispatch to recover.
State is (a) two BSS blobs loaded at start, (b) a set of ~160-byte records, and
(c) a handful of scalar globals. Observed state containers:

| Container | Evidence |
| --- | --- |
| `system.dat` blob, base VA `0xc4ceaa0`, 1,044 B = 261 × `u32` | `fread(&blob, 1, 0x414, fp)` at `0x40f1b`; `fwrite(&blob, 1, 0x414, fp)` at 25 sites (`0x27d3f`, `0x28a22`, `0x2ed7c`, `0x2f531`, `0x30b21`, `0x3fb17`, `0x44170`, `0x45433`, …) |
| `save.dat` blob, base VA `0xc4beca8`, 65,016 B = 21 × `0xC18` records | `fread(&blob, 1, 0xFDF8, fp)` at `0x40f56` (`fopen_s("system\\save.dat","rb")` path push `0x40f31`, call `0x40f3b`); `fwrite` at `0x30ae6`, `0x310b1`; the save path copies the live block at `0xc4bc318` into record `n` (`imul ...,0xC18` `0x30ab0`, `rep movsd` `0x30ac9`), a load copies a record back (`0x85bc`–`0x85d7`) |
| Day counter and autosave deadline | `DAY   %d` literal in `0x24e33`; `cmp dword ptr [0xc4bc320], 0x3C` in `0x27cfb` (60-day autosave cap: `0x3C` is the day limit and the same word drives the weekly marks and the day-36 gate; no seconds timer exists — Ω 2026-12-05 byte-level review) |
| Character/patient records, 160-byte stride | loop `add esi, 0xA0; cmp esi, 0xC4BCE7C` in `0x27ce8`; per-record cooldown at `[esi-0x2C]` |
| Percentage/threshold gates | `cmp [eax+0xc4bc684], 0x64` (100) in `0x28984`; `lea eax,[eax+eax*4]` index scaling (`×5` dwords = 20-byte sub-records) |

The 261 `u32` blob is addressed both as a flat field array (18 slots are
statically referenced as `[0xc4ceaa0 + 4k]`) and as a struct view from offset
`0xB0` with a 20-slot stride (`0x3fac0` touches slots 44/64/84/104/124/144).
Neither view is a name table; field semantics come from the accessing bodies.
`save.dat` at 65,016 B is a wholesale dump of the in-memory structures with no
header, no version field and no per-record tag: **the save format carries no
schema of its own**. Its 21 records of `0xC18` bytes hold wholesale copies of
the live block at `0xc4bc318`, so a record's layout is that block's layout. The
implemented archive fixes only the day word at `+8` (`0xc4bc320`, `0x27b1b`), the 13
patient records at `+0x2f4` (`0xc4bc60c`..`0xc4bce2c`, stride `0xA0`), and
inside a record the onset word at `+0` (`0x47a8e`/`0x47ade`), the cooldown at
`+0x24` (`[esi-0x2C]` with `esi` at record `+0x50`, `0x27cdd`) and the trust
word at `+0x78` (`0xc4bc684`, `0x28984`). Every other span is unnamed; the
port carries it verbatim (`save::OriginalSaveDat`, 04.4, 2026-12-12).

### 2.3 Frame ordering (message routing measured; step order inferred)

1. `WM_TIMER` (`0x113`) arrives from the pump.
2. Keyboard state is polled with `GetAsyncKeyState` (16 register-indirect call
   sites) rather than read from `WM_KEYDOWN`; the message handler is used for
   activation, size and quit paths.
3. Then, by reading the tick handler's callees (not by observation): the day
   counters and record cooldowns advance, scenes draw through D2D/DWrite text
   and D3D11 sprites, and on the 60-second deadline the `system.dat` blob is
   written. The exact interleaving of update and present inside that handler is
   not separated here.

There is no `dxgi.dll` import: present goes through the `IDXGISwapChain` vtable
obtained from `D3D11CreateDeviceAndSwapChain`, so swap-chain present parameters
cannot be read from the import table and are not claimed.

## 3. Shared services

Native operation families and the CrySirror capability each maps to. A port
must route these through the shared crates rather than re-implement them
locally (ADR 0102).

| Native operation family | Native evidence | CrySirror service | Completion boundary |
| --- | --- | --- | --- |
| `.tad` container decode (`<Num> q<size> q…` + PNG streams) | `[LoadTex2S] Header parse failed (expect ' q' after Num).`, `[SetTex2S] PNG sig mismatch.`, `[SetTex2S] idx OOR` | `crysirror-image` PNG decode + `ImageSurface` | Whole container validated before any segment is published; a bad token/segment fails the load |
| Sprite/background composition, `matFinal` pass-through vertex shader | `D3DCompileFromFile` + `vs_5_0`/`ps_5_0`, `Texture.Sample` pixel shader | `crysirror-wgpu` sprite/layer composition, `crysirror-scene` layer list | Frame committed at present; no native canvas upload |
| Text layout and glyphs (`SimHei`, `Regular`, `wsprintfW` formats) | `DWriteCreateFactory`, 151 `wsprintfW` sites | `crysirror-text` shaping/layout + `crysirror-scene` text items | Text metrics come from the shared shaper; native font handle identity is not preserved |
| WAV playback (674 files, `sound\{bgm,se,voice}\%d.wav`) | RIFF/`WAVE` parse `0x6e60`, `XAudio2Create` `0x6db0` | `crysirror-audio` decode + mixing/voice management | Submit-then-acknowledge; per-voice ids and channel groups stay port-side |
| File IO and save blobs | `CreateFileW`/`ReadFile`/`fopen_s` sites; `system\{system.dat,save.dat}` | `crysirror-io` scoped readers + `HostServices::storage(ClientId)` with `write_atomic` (`crysirror-core::service`) for the writable namespace | Writes are atomic per blob; a partial read leaves the previous state live |
| Window, input, devices | `RegisterClassExW`, `PeekMessageW`, `GetAsyncKeyState` | `crysirror-host` window/event loop | Host owns the loop; the port receives press/release and focus events |
| Timing | `QueryPerformanceCounter`/`Frequency`, `0x44a610` | host frame clock | One admitted tick advances the simulation once |

Not shared, and staying in the crate: the 261-slot blob layout, the 160-byte
record layout, day/threshold constants, scene routing, and the exact save blob
serialisation.

## 4. Implementation tables

The tables below are the porting inventory. Every row is a native behaviour
group with its RVA anchor and an implementation size estimate (S ≤ 1 day of
logic work, M = a few days, L = weeks). Rows are behaviours, not functions:
thousands of inlined call sites collapse into one row.

### 4.1 Host and platform (replaceable by CrySirror services)

| Behaviour | Anchor | CrySirror target | Size |
| --- | --- | --- | --- |
| Window class, `WS_OVERLAPPEDWINDOW` at client `0xCB0000`, `ShowCursor(0)` | `0x44d50` | host window | S |
| Self-posted `WM_TIMER` tick, QPC delta clamp | `0x44d50`→`0x44a610` | host frame clock | S |
| Keyboard polling `GetAsyncKeyState` (16 sites) | `0x448a0`, `0x25b20` | host input | S |
| D3D11 device/swap chain/COM init | `0x58c0` | `crysirror-wgpu` | S |
| HLSL compile of the two shipped shaders | `0x5b40`, `0x5bf0` | `crysirror-shaders` WGSL equivalents | S |
| D2D1/DWrite factory and `SimHei` font creation | `0x44e89`, `0x44e9b`, `0x45f4` | `crysirror-text` | S |

The port's own key sources sit beside that inventory rather than in it: the
delivery frame's D-pad and ESC (`input::DELIVERY_KEYS`, bits the measured 15-row
poll never reads) move the title menu's selection word `0xc4cf5a0` and feed the
screens' right-press cancel path, and a press the frame carries without its held
bit is held for that one frame so the next frame's falling edge is the key-up the
confirm mask `0x438f47`–`0x438f69` reads (`input::InputMap::sample`).

### 4.2 Asset and audio

| Behaviour | Anchor | Size |
| --- | --- | --- |
| `.tad` header tokeniser (`<Num> q<size>…`), bounds and OOR checks, PNG signature validation per segment | `0x6240`, `0x62d2`, `0x6370`, `0x64c0`; strings `0x50410`–`0x506d4` | S |
| `.tad` texture segment selection by index and upload (`[SetTex2S] idx OOR` past the header count) | `0x6240`–`0x64c0` | S |
| 209 hard-coded `pic\*.tad` load sites (per-screen loaders, no resource table) | literals `0x5096c`–`0x0523f0`, `0x076348`–`0x0766c0` | M (mechanical) |
| RIFF WAV load and `XAudio2` source-voice playback | `0x6e60`, `0x6db0`, `0x6fd0` | S |
| 186 inlined SE/BGM/voice audio trigger sites calling the WAV loader directly (`sound\se`, `sound\bgm`, `sound\voice`); all 186 registered per call RVA with a `Resolution` (176 static, 10 computed, section 10) | `0x1240`, `0x1d9e`, `0x26f17`, `0x28259`… `call` RVAs `0x1731`–`0x39e0d` | M (mechanical, done) |

### 4.3 Text and narrative

| Behaviour | Anchor | Size |
| --- | --- | --- |
| UTF-16 string pool addressing: 3,642 NUL-terminated segments, 3,422 reached through pointer slots in `.data`/`.rdata` | `pasture_strings` census; pointer tables | S |
| Text draw with `wsprintfW` formatting (151 sites): `DAY   %d`, `Pt  x%d    ->   %d`, ` %d%%`, `%d/3`, `%d.%dK`, `DATA  %d  -AUTOSAVE-` | `0x24e33`, `0x1f910`, `0x1dfc5`, `0x24270` | S |
| Fixed-width wrapping (no `\n` or control code anywhere in the pool) and window layout | implied by the zero control-code census | M |
| Choice/option menus (`选项`, `确定`, `取消`) | `0x387de`, `0x2b990`, `0x2f7a0`, `0x17780` | M |
| Dialogue display and per-scene text sequencing | page scheduler `0x315a0`, boundary `0x38f6f`; text-heavy bodies e.g. `0x42c9f` (8 refs), `0x10000a` (4), `0x1baa0` (4), `0xf1bd` (3), `0x421d5` (3) | L |

### 4.4 Game rules

| Behaviour | Anchor | Size |
| --- | --- | --- |
| Day/act progression, 60 s autosave, `DAY   %d` HUD | `0x24e33`, `0x27cfb`, `0x27cdd` | M |
| 160-byte patient/character records: stats, cooldowns at `-0x2C`, relation fields | `0x27ce8`, `0x2894b` | L |
| Trust/relationship screen (`信赖度`, `关系`, `普通`) | `0x42c9f`, `0x23000` | M |
| Examination flow: `检查项目`, `身份确认`, `检查部位`, `无异常`, `阴性`/`阳性`, `检查结束` | `0xed70`, `0x10000a`, `0xf1bd`, `0x10f10`, `0x11430`, `0x11c93` | L |
| Shop/economy (`网购`, `单价`, `购买数量`, `持有数量`, `费用`, `研究经费`, `%d.%dK`) | `0x19520`, `0x1baa0`, `0x1a720`, `0x1dfc5` | M |
| Dark-web/contraband and research items (`禁制品交易`, `伪造数据`, `病毒研究`) | pool segments around `.rdata 0x4ccc8`–`0x4cdc4` | M |
| Incubation/outbreak counters (`发病天数`, `外出中……`) | `0x47b82`, `0x144a0` (`莉莉　 27岁`) | M |
| Probability and outcome rolls (`rand` at 92 call sites in 46 bodies, `srand` seeded from `GetTickCount` at `0x41017`) | `0x1240`, `0x32a5`, `0x7b88`, `0x8100`, `0x9daa`, `0x378c3`, `0x39130` | M |
| Action selection (`行动`) and map/room navigation | `0x43575`, `0x19520` | M |
| Gallery/CG unlock view (`gal`) | literals `0x76504` (`pic\menu\gal.tad`), `0x766c0` (`pic\icon\gal.tad`) | S |
| Save/load slots: `DATA  %d`, `-AUTOSAVE-`, the 1,044 B and 65,016 B blobs (25 + 2 write sites) | `0x24270`, `0x30b60`, `0x40ed0` | M (21 × `0xC18` records; the record copy is `0x85bc`–`0x85d7`) |

Aggregate: 6 S-sized host behaviours, 8 S-sized asset/text behaviours,
roughly 20 M behaviours and 3 L behaviours. **Overall: L** — 876 functions,
294 KB of native logic, with no script layer to shrink the surface.

### 4.5 Feasibility

Feasible as a logic port, with one reservation.

- Static recovery is sufficient for behaviour parity: all numeric gates,
  thresholds, dispatch and per-screen flows are ordinary `cmp`/`call` code, and
  the asset, audio and text contracts are already confirmed (`.tad` q-container,
  RIFF PCM, UTF-16 pool).
- The reservation is **save compatibility**, not gameplay: `save.dat` is a
  header-less 65,016-byte struct dump (21 × `0xC18`) and `system.dat` a
  261-slot blob of which only 18 slots are statically addressed as named
  fields. The port imports the `save.dat` image byte-for-byte (08.12) and
  `save::OriginalSaveDat` maps each slot to and from `GameState` losslessly
  (04.4, 2026-12-12), carrying the unnamed spans verbatim.
- Falsification condition for the whole domain (unchanged from the plan): if a
  gameplay rule or the persistent layout cannot be recovered to a reproducible
  level, the domain is falsified. On this digest the rules are recoverable and
  the persistent layout is only partly named, so the domain is **not falsified**;
  the imported `save.dat` mapping is resolved by `save::OriginalSaveDat`
  (04.4, 2026-12-12).

## 5. Dynamic dispatch

The program is C++ with virtual interfaces; there is no window-message
registration table beyond the one class and no command-name namespace.

| Route | Mechanism | Evidence |
| --- | --- | --- |
| Window procedure | `WNDCLASSEXW.lpfnWndProc = 0x448a0` | `mov dword ptr [esp+0x68], 0x4448a0` at `0x44dc8` |
| Default handling | `DefWindowProcW` tail | `0x44d1e` (50 B) |
| Tick injection | `SendMessageW(hwnd, 0x113, 1, 0)` after a `PeekMessageW` miss | `0x4508b` |
| Timers | `SetTimer`/`KillTimer` | `0x44b7e` |
| Interface calls | `call dword ptr [ecx + N]` with `ecx` = object loaded from a global; offsets observed: `0x20`, `0x24`, `0x28`, `0x2C`, `0x3C` | `0x44eb5`, `0x44f2f`, `0x44f58`, `0x44f7b`, `0x2ec68`, `0x2ed49` |
| Indirect calls overall | 310 `call reg` + 295 `call [mem]` in 208 of 907 entries; 2,996 static call sites total | whole-`.text` sweep |
| Function-pointer tables | only 62 relocated function pointers in the image, in two runs (`0x49d54` ×8, `0x4c1e4` ×7) — no scene/handler table exists | `.reloc` `HIGHLOW` values into `.text` |

Because the dispatch is interface-virtual and polled, a port must reconstruct
scene routing from the object graphs and the `WM_TIMER` handler, not from a
table. That is the main reason the estimate stays L rather than M.

## 6. Evidence

Source identity (binary, this digest):

- `game.exe` 926,720 B, SHA-256 `9c5f86d6448d4767ce56bd10c10f85fc30f4ca23be909268f28445fb4bd5da67`.
- PDB `<project>\Release\<project>.pdb`, GUID `b4e8672ddcbf5340881446a32ecbe1b8`, age 721, debug timestamp `1779179854`.
- Installation: loose files, no archive container. Re-counted here: 210 `.tad`,
  674 `.wav`, plus 4 `.ini`, 3 `.txt`, 2 `.hlsl`, 1 `.exe`, 1 `.dat` (895 files,
  1.9 GB recorded in the planning probe).
- This is a Chinese fan-translation build: a non-linker `.trstr` section holds
  97 translated segments (1,396 chars), the pool itself was rewritten in place,
  and one segment carries the translator credit line. Retail
  layout may differ and has not been inspected.

Compilation identity: none. There is no `VS_VERSIONINFO`, no source archive and
no published symbol file; the release configuration is inferred from the PDB
path (`\Release\`) and the import/CRT set only.

Exercised behaviour: **none**. Every figure above is static: PE parsing, an
`iced`/`capstone` linear sweep of `.text`, `.reloc` iteration, string-pool
census and literal cross-checks against the installed files. `game.exe` was not
executed, no debugger or emulator was attached, and no screen or audio output
was observed. Compilation of a port and behaviour validation are separate steps
and are not claimed here.

Measured censuses used by the tables:

- `.text`: 67,033 decoded instructions, 907 entry points, 2,996 call sites,
  605 indirect calls.
- Text pool (`.rdata` + `.trstr`): 3,642 NUL-terminated UTF-16LE segments,
  51,997 characters, 3,422 referenced through pointer slots; kana-bearing
  226 segments / 1,621 characters (130 referenced); zero control characters and
  zero embedded newlines; `%s` 21 segments, `%d` 11, `「` 82, `○` 6, `×` 1.
- Literals: 432 ASCII/UTF-16-ASCII strings, 256 of them UTF-16-ASCII; 221 of
  those are `.tad` paths or `LoadTex2S`/`SetTex2S` diagnostics.
- Resource cross-check: 209 of the 210 installed `.tad` files have a literal
  path; the only file without one is `pic\hframe\34.tad`. All three `.wav`
  patterns are `printf` forms (`sound\bgm\%d.wav`, `sound\se\%d.wav`,
  `sound\voice\%d.wav`), so no per-file `.wav` literal exists.
- `system/system.dat`: 1,044 B, 261 little-endian `u32`, values only `{0,1}`,
  slots 0–4 zero and slots 5–260 one.
- `ffmpezg.ini` and `Gam.e.ini` are replaced advertisement text in this package
  (the game's own configuration is not in the sample); `Shaders/VertexShader.hlsl`
  is a pass-through 2D vertex shader with an unused `matFinal` and
  `RedLevel`/`BlueLevel` heat tint whose results are immediately overwritten by
  `output.color = input.color`; `Shaders/PixelShader.hlsl` is
  `color * Texture.Sample(...)`.

## 7. `.tad` container decode

Static re-measurement of the installed containers and the port's decode
contract. No game file is stored in the repository, and nothing here is
behaviour observed from running the original program.

- Header grammar, re-measured: a decimal segment count, then one decimal byte
  size per segment, each decimal terminated by the two-byte marker ` q`, then
  that many PNG streams back to back. A one-segment example, `pic/bg/1.tad`
  (1,037,747 B), is `1 q1037735 q` followed by its PNG at offset 12; the
  shortest header is 10 B (`1 q70161 q`, `pic/hframe/187.tad`) and the longest
  1,532 B (`pic/icon/gal.tad`, 233 segments, which is also the largest segment
  count).
- Denominator over the 210 installed `.tad` files: 210/210 satisfy
  `header_len + Σsize == file_len`; header length 10–1532 B; 7,727 segments in
  total; every one of those 7,727 segments begins with the 8-byte PNG
  signature; no declared size is zero; smallest size 99 B, largest 2,734,798 B.
- Port contract: `image::decode_tad(bytes) -> Result<TadAtlas>` plus
  `TadAtlas::segment(idx)`. A header token failure carries the native
  `[LoadTex2S] Header parse failed (expect ' q' after Num).` text with the
  failing token index and offset; a segment without the PNG signature fails
  with `[SetTex2S] PNG sig mismatch.` and its index; a segment request past the
  header count fails with `[SetTex2S] idx OOR`. Header-plus-payload length
  mismatch is a port diagnostic: the native bounds check at `0x6370` has no
  documented literal to quote. The whole-container validation order stated in
  §3 is what keeps a rejected container from yielding a sound-looking prefix.
- Pixels decode per segment through `crysirror_image::decode_standard`; this
  crate carries no PNG or inflate code and depends on none.
## 8. Text table (runtime rebuild)

The pool is not distributed with the port and no extracted copy exists in the
repository. `text::title_archive` compares `game.exe` against the implemented archive's
digest above (re-measured with `shasum -a 256`; a mismatch fails by name with
the measured digest and the implemented archives), then `text::scan_pool` rebuilds a `TextTable` whose ids
are segment RVAs. A different build is a new title archive: the census below must be
re-derived, never reused.

Measured census (this digest), reproduced by `scan_pool`:

- 3,642 segments / 51,997 characters: `.rdata` 3,545 / 50,601 and `.trstr`
  97 / 1,396 (the fan patch).
- 226 kana-bearing segments / 1,621 characters; zero control characters and
  zero embedded newlines.
- `%s` in 21 segments, `%d` in 11.
- 3,422 segments are reachable through relocation-backed pointer slots.
- `.data` is excluded from the scan: the same walk over its pointer and
  constant tables yields 839 pseudo-segments (1,809 characters).

Segment definition (the census contract):

1. Only `.rdata` and `.trstr` raw data, walked as little-endian UTF-16 units.
2. A candidate opens on a unit preceded by two zero bytes (or at the section
   start) that is kana (`U+3041`–`U+30FF`) or an ideograph (`U+4E00`–`U+9FFF`,
   `U+3400`–`U+4DBF`, `U+3005`–`U+3007`).
3. It continues while units are kana, ideographs, CJK punctuation
   (`U+3000`–`U+303F`, `U+FF01`–`U+FF60`, `U+2015`, `U+2018`, `U+2019`,
   `U+201C`, `U+201D`, `U+2026`, `U+25CB`, `U+25CF`, `U+00D7`, `U+2500`,
   `U+2501`) or ASCII `U+0020`–`U+007E`; any other unit rejects the candidate.
4. It must terminate on a NUL inside the section and hold at least two
   characters.
5. Pointer slots come from `IMAGE_REL_BASED_HIGHLOW` entries of `.reloc` whose
   32-bit target, minus the image base, equals a segment RVA.
6. The id is the segment RVA (section virtual address plus byte offset), so ids
   are unique and stable across rescans of the same binary.

`examples/pasture_extract.rs` prints a `key=value` summary (`exe_sha256`,
`segments`, `kana_segments`, `format_s`, `format_d`, `pool_segments`,
`pool_chars`, `tad_files`, `tad_segments`, `system_slots`) from the directory
named by `PASTURE_TITLE_DIR`; an unset variable fails by name and no segment
content is printed. The picture keys come from decoding every `.tad` under
`pic` (§7) and the save key from parsing `system\system.dat` (§9), so one run
re-checks the three measured censuses against the user's own installation. The
tool only reads.
## 9. Port save notes

- Installed `system/system.dat`: 1,044 B, every word in `{0,1}`, slots 0–4
  zero and slots 5–260 one — the §6 census re-confirmed on this digest.
- Slot naming: §2.2 records 18 statically addressed slots but no name table,
  so the port addresses slots by `u32` index and introduces no slot names.
- The port writes its own versioned snapshot (`SaveBlob`, schema 1) into the
  client's Save namespace, one file per numbered slot plus the autosave slot;
  it never writes the install directory. The original `system.dat` blob
  (`fread(..., 0x414, ...)` @ `0x40f1b`) is admitted through the bytes-only
  entry.
- Original `save.dat` import (08.12): `save::import_original` validates the
  only structural fact the file carries (65,016 B = 21 × `0xC18`, no in-file
  version) and commits the image as one `write_atomic` blob in the client Save
  namespace. The spans the archive fixes are named in
  `save::SLOT_SPANS`/`save::RECORD_SPANS`; every other span is byte-preserved.
  `save::OriginalSaveDat::{decode_slot, encode_slot, restore_game_state,
  load_into_game_state, export_game_state}` maps the image into `GameState`
  losslessly (04.4, 2026-12-12 resolved).
- Behaviour evidence: `tests/save.rs::test_system_table_real_file_parses_261_slots`
  over `PASTURE_TITLE_DIR` (2026-12-05), plus the synthetic round trips and the
  import round trip in the same file (2026-12-06).

## 10. Audio trigger inventory

One row per direct `call` into the WAV loader `0x6e60`: **186 calls**, the
count §4.2 carries, each registered in `crates/crysirror-pasture/src/audio_sites.rs`
(`TRIGGERS`) and dispatched by `audio::trigger`. The program is never executed;
every figure is a read of `game.exe` (`9c5f86d6…4bd5da67`) and of the installed
`sound\` tree.

Method, reproducible on the implemented archive's build:

1. Decode `.text` (RVA `0x1000`, 303,763 B) as 32-bit x86 and keep every direct
   `call` to `0x6e60`.
2. A linear sweep finds 186; a recursive descent from the entry point, every
   direct-call target and every `push ebp; mov ebp, esp` prologue reaches the
   same 186 addresses, so the count is not a sweep artefact.
3. Each site pushes its own path: `push <id>`, `push <form>`, `push <buffer>`,
   `call <sprintf>`, then `push <out>`, `push <buffer>`, `call 0x6e60`, then the
   player `0x6fd0`. The three UTF-16LE forms decide the group, at `0x50754`
   `sound\bgm\%d.wav`, `0x50778` `sound\se\%d.wav` and `0x50798`
   `sound\voice\%d.wav`.
4. The instruction that pushes the `%d` decides the argument class.
5. Every derived file number exists in the installation, which is the
   cross-check that the immediates are ids rather than another argument.

| Group | Sites | File number from the site's bytes | Not an immediate |
| --- | ---: | ---: | ---: |
| `bgm` | 20 | 20 | 0 |
| `se` | 158 | 152 | 6 |
| `voice` | 8 | 4 | 4 |
| **total** | **186** | **176** | **10** |

Argument classes: 172 `push imm32`, 4 `push reg` pinned by a dominating
`cmp reg, imm` plus a guard jump past the call, 9 `push reg` whose value the
site computes, 1 call fed by two paths that push different arguments.

The ten non-immediate sites carry a decoded `Resolution` (2026-12-12): eight
read a run-time word and are dispatched by `audio::trigger_with` with the
`TriggerContext` their block reads; two are pinned to one file by a dominating
guard.

| RVA | Group | Recovered shape | Block |
| --- | --- | --- | --- |
| `0x1731` | se | `rand() % 5 + 0x14` (`0x16fd`–`0x1717`) | `0x1240` |
| `0x1ac1` | voice | per-page voice bank over `[0xc4ceef4]`; a page outside the bank plays nothing | `0x1240` |
| `0x34b1` | se | page `0xde` plays the roll, else se `0x13` (`0x3475`–`0x3493`) | `0x1240` |
| `0x1563e` | se | press path `push ecx` with `ecx == 1` (`cmp ecx,1; jne` @ `0x15601`) | `0x15280` |
| `0x156d0` | se | the same `%d` on the transition-3 path (`0x156c1`–`0x156d0`) | `0x15280` |
| `0x1ec81` | voice | record `+0xc` when `> 0`; `-100` maps `[0xc4bcfec]` through `{2:0xcf, 3:0x194, 4:0x25b, 6:0x3ee}` | `0x1eb40` |
| `0x38eca` | voice | record `+0xc` when `> 0`; `-101` maps `[0xc4bc580 + 0xa0 * speaker]` through `{2:0x15e, 3:0x226, 4:0x2ee, 6:0x40e}` | `0x36bd0` |
| `0x39600` | se | `rand() % 5 + 0x14` (`0x395d9`–`0x395e6`) | `0x39130` |
| `0x399f3` | voice | the same bank over the story object's case word `[esi+0xa8]` | `0x39130` |
| `0x39e0d` | se | pages `0x6d`/`0xde` play the roll, else se `0x13` (`0x39dcd`–`0x39def`) | `0x39a20` |

Sites collapse into **42 callers**. A caller is the greatest start at or below
the call, where the start set is the entry point, every direct-call target and
every `push ebp; mov ebp, esp` prologue (246 starts). A body reached only
through `call reg`/`call [mem]` (§5) has no call target, so one caller can hold
more than one logical function; the `call` RVA is the precise datum and the
caller only groups sites.

The four RVAs §4.2 quotes as anchors (`0x1240`, `0x1d9e`, `0x26f17`, `0x28259`)
are code addresses the planning probe named, not `call` instructions: three of
them sit inside a caller rather than at its start. They stay accepted by
`audio::play` as bookkeeping keys; a scene dispatches through the `call` RVA.

Port behaviour: `audio::trigger(site, looping, gain)` resolves a static row,
decodes the named file through the shared decoder and submits one
`Command::PlayAudio` on the group's channel; `audio::trigger_with` takes the
`TriggerContext` a computed row reads, and `audio::play_cue` is the screen
entry that resolves either kind with the group's loop policy (BGM loops, SE and
Voice one-shot). An RVA the archive does not have fails with the RVA instead of
playing nothing; a computed site fired without its context fails with the
resolution it would have to guess.

Port decision: the `rand()` draw a roll site reads is taken from the port's
tick ordinal (`TriggerContext::roll`). The native stream is seeded by the C
runtime and is not reproducible from static bytes, so no draw is claimed to be
the original's; the site's modulus and base are exact.

## 11. Scene command stream

The dialogue scenes are a static array of 24-byte records inside `game.exe`
`.data`. A page is read on its own 24-byte grid from the page base; it runs to
its `0x16` boundary, and the record behind the boundary is only the next
page-base candidate. The program is never executed; every figure is a byte read
of `game.exe` (`9c5f86d6…4bd5da67`).

| Offset | Field | Meaning |
| --- | --- | --- |
| `+0x00` | kind | 0 text line, 1 speaker, 2/`0x0c`/`0x0d` command, 6–9 choice (2–5 options), `0x16` page boundary |
| `+0x04` | arg | command word for kinds 2/`0x0c`/`0x0d`; meanings unrecovered (measured `1/5/6/7/0xb/-1/-11`) |
| `+0x0c` | voice | `<= 0` silent, −101 sentinel; positive → `sound\voice\%d.wav` |
| `+0x10` | name | speaker pointer for kind 1; `0` is a measured null pointer (record `0x088c88`) |
| `+0x14` | text/label | kind 0 text pointer; kind 6–9 option label pointer (one per consecutive record) |

Evidence:

- The line index is scaled by `3*8` at RVA `0x38d9c`/`0x38da2`; the boundary
  test is `cmp [page + index*0x18 + 0x18], 0x16` at RVA `0x38f6f`, then
  `call 0x315a0` with the script object only. The page scheduler keys on the
  current page base (`[obj+0x0c]`), not on the record behind the boundary.
- Kind 1 stores `+0x10` into `obj+0x10` (RVA `0x1e953`–`0x1e95b`). Names are
  `.rdata` UTF-16 runs, e.g. `0x452424`, `0x44d7ac`, `0x44d888`; the one-unit
  runs fall below the pool's two-unit admission (§8) and are read in place.
- Kind 2 stores `+0x04` into `obj+0x30` (RVA `0x1eb4b`–`0x1eb5c`); kind `0x0c`
  sets side state and leaves the word unread (RVA `0x1e961`–`0x1e96f`); kind
  `0x0d` stores `+0x04` into `obj+0xa8` with a call (RVA `0x3761b`–`0x37686`).
- A choice of kind `k` is `k-4` consecutive records of the same kind, each
  carrying its label at its own `+0x14`: the kind-7 handler at RVA `0x387de`
  reads `[page + index*0x18 + 0x14]`, `+0x2c` and `+0x44` (a loop bound `2` at
  RVA `0x387b6`), and the measured run `0x0881d8`–`0x088208` is three kind-7
  records with one label each.
- First-scene chain (all records on the `0x088a78` grid): page `0x088a78`
  [speaker `0x452424`; lines `0x456e48`/`0x456e80`; boundary `0x088ac0`] →
  candidate `0x088ad8` [speaker; line `0x45874c`; boundary `0x088b08`] → …
  → candidate `0x088ec8` [speaker; four lines `0x458784`/`0x4587c4`/
  `0x458800`/`0x458834`; boundary `0x088f40`] → candidate `0x088f58`, a
  kind-2 record with argument 6 (a boundary is not followed by a kind-1
  record). `0x088e38` is a kind-0 page base whose first text pointer
  `0xc4f7150` is a BSS runtime buffer, not stored text; numerically the word
  also aliases into `.trstr`'s high RVA range, and the unit-repertoire check
  rejects the bytes found there, so the record fails by name either way.
- Port contract (`story::ScriptPage::rebuild`): 24-byte stepping from any base,
  the boundary is required within 64 records, kinds outside the table fail by
  name with the record RVA, and text/name/label pointers must address a
  NUL-terminated UTF-16 run inside `.rdata`/`.trstr` whose units pass the pool
  repertoire predicate. The rebuilt step keeps kind, voice, argument, speaker
  pointer and text id only — no text enters the repository.
- Page scheduler (`story::PageScheduler`, 08.18b; census 08.22 §13): the
  dispatch key is the current page base (`[obj+0x0c]`), never the record
  behind the boundary. `story::PageScheduler::dispatch` reads the decoded
  table `schedule::ROWS` (263 keys: 196 presentation + 67 tail): a linear
  row applies its measured ops in order — the intro `0x488a78` plays se 7
  through the registered site `0x315e9`, stores transition 1 after the
  effect-object clear and anchors the overlay at 440.0/510.0 with scale 1.0;
  `0x488ad8` loads `0x488ec8` through `0x431120` and stores screen state 0 at
  `0xc4bdf5c` and hover 0 at `0xc4bdf88`; `0x488ec8` stores transition
  `0x10` with the 1207.0/299.0 anchor and loads nothing. A load reopens the
  page from the same `game.exe` bytes and presents its first line; a
  loadless row records its effect and closes the presented page (the native
  script object stays at its boundary record; `0x3b14b` dispatches the
  dialogue body only while `0xC4BDF58` ∈ {0,1} — recorded difference). Every
  row is decoded in `schedule::ROWS` with `open: None` and evaluated against
  live state (04.3, 2026-12-12); a base in neither spine is a named miss
  carrying the page base VA and the boundary record.
- The line loop (`0x38d40`–`0x38ff7`, 08.22 §13): the reveal counter grows
  one UTF-16 unit per tick (`0x38f07`), the Ctrl key-up fills it to the
  stored length without advancing (`0x38f21`–`0x38f3f`), and the `0x38f47`
  confirmation mask (left press `0x4a3ff1` or Ctrl key-up `0x4a3d8a/8b`) is
  only read once the reveal is complete. The port presents whole lines
  through the shared text service (the per-unit typewriter draw is the
  recorded difference) and draws the native pair through the dialogue draw
  body `0x1ed90` (line boxes 122/544 and 120/542; name boxes 230/670 and
  232/672); a name or line outside the pool is read in place with the same
  predicate. The command bar draws under the native gate `0xc4bdf78 == 1 ∧
  0xc4bdf58 == 0` (`0x42e230`/`0x42e23d`/`0x42e244`), with the 08.16
  delivery bridge kept while the two gate words are not live state (README).
- Still open ❓: the argument meanings of kinds 2/`0x0c`/`0x0d`; the meanings
  of the effect-object words `0xc4bdffc`, `0xc4be048` and `0xc4be050` beyond
  their recording; the intro-to-prologue handoff is the prologue body's
  transition-`0x0f` gate at `0x1b909`/`0x1ba3f` (now located, not part of a
  scheduler row). **Erratum 2026-12-12 (04.3):** `schedule::ROWS` carries all
  263 keys with `open: None` (no guarded/computed residual); the story body's
  command state machine (`0x36bd0`) executes kinds 2/3/4/`0x0a`/`0x0b`/`0x0c`/
  `0x0d`/`0x11`/`0x14`, and the five scene bodies
  `0x42c9f`/`0x10000a`/`0x1baa0`/`0xf1bd`/`0x421d5` route through
  `resolve_scene`/`open_scene` (`dialogue residual` resolved);
  record kinds outside the admitted set (such as `0x0e`/`0x0f`) still fail by
  name with their arm RVA.

## 12. Delivery item matrix

The nine remaining delivery items, each decided once against the installed
binary (read-only bytes + `objdump -d`, LLVM, PE32 i386, 926,720 B; the program
is never executed). Items 1–3 are absences with their evidence and a rerun
command, items 4–9 are present and carry the state of their recovery. `quicksave`/
`quickload` are one row because they share one finding. Code addresses below are
the objdump addresses (VA = RVA + 0x400000); the design section quotes the RVAs.

| # | Item | Verdict | Evidence |
| --- | --- | --- | --- |
| 1 | quicksave / quickload | **absent** | The window procedure (`0x4448a0`) handles only `WM_KEYDOWN`/`WM_KEYUP` for Shift/Ctrl/Alt (`VK 0x10`/`0x11`/`0x12`, physical `0xA0`–`0xA5`, `0x444a1a`–`0x444bb1`) and `WM_MOUSEWHEEL` (`0x20A`, `0x444c89`); the per-frame poll (`0x425b20`) reads only `VK_LBUTTON`/`VK_RBUTTON`/`VK_MBUTTON` (`0x425bc1`/`0x425bf9`/`0x425c2a`). No F5/F9/ESC branch or poll site exists (the 15-site inventory is `input::POLL_SITES`). The delivery steps map onto the DATA screen's save/load (item 4 of the bar). |
| 2 | backlog | **absent** | The story object `0xC4CF388` carries only the current pointers: name `+0x10`, line `+0x14` (store @ `0x43cb5f`), choice labels `+0x18`/`+0x1c`/`+0x20`/`+0x24`/`+0x28`. The line-pointer word `0xc4cf39c` has exactly 8 references (1 write, 7 reads: the two draw bodies and the story body), with no ring buffer or append. The story body (`0x436bd0`–`0x439130`) reads no wheel byte (`0x4a3ff7`/`0x4a3ff8`), no right press (`0x4a3ff2`) and no other key byte; the wheel readers are the boot/DATA/ward-screen/title bodies only. |
| 3 | auto | **absent** | The line advance is exclusively the confirm mask `0x438f47`–`0x438f69`: the Ctrl key-up bytes `0x4a3d8a`/`0x4a3d8b`, the left press byte `0x4a3ff1` and the key latch `0x4a3df5`. No mode flag, timer or per-tick counter advances the script, and the window procedure has no key or button to toggle one (rows 1/2). |
| 4 | skip | **present, implemented** | Ctrl key-up fills the revealed count to the line length (`0x438f0b`–`0x438f3f`) and the same bytes are a confirm (`0x438f47`). The port presents whole lines, so the Ctrl release is the confirm (`adapter::Stage::poll_input`, `buttons::CTRL`). |
| 5 | config | **present, implemented** | Settings body update `0x42ec50`, draw `0x42f7a0`. Entries: command-bar slot 5 (`0x42a340` tests hover word 6; `0x42a3aa` stores screen state `0x15`; erratum to 08.16's "no dispatch") and title item 3 (menu state 4 @ `0x444095`). Words: `system.dat` slot 1 two-state (`0xc4ceaa4`), slots 2–4 volume 0..=100 (`0xc4ceaa8`); reset 80; geometry and `se` feedback sites pinned in `crate::settings`. The volumes are the gain words: every source-voice creation (`0x406fd0`) reads object 0/2/4's word from `0xc4ceaa8`/`0xc4ceaac`/`0xc4ceab0` (`0x4070a0`–`0x4070e2`) and applies `word / 100` (`0x476c30` = 100.0); the boot pass `0x440ed0` applies the same words to the six object pairs (`0x440f98`–`0x440fed`), and the change path applies them to the pairs (0,1)/(2,3)/(4,5) (RVA `0x2efff`, `0x2f02e`, track `0x2f231`/`0x2f257`, reset 0.8 at `0x2f40a`/`0x2f425`), each guarded by the object pointer (`0x42f004`/`0x42f02a`). The settings entry applies no gain — it only clears the object (`0x42a3aa`–`0x42a3e8`). The installed blob carries 0 in slots 0–4 (and 1 from slot 5), so a fresh session's gains are 0 until the sliders move. Persistence difference: the native rewrites `system\system.dat` (1,044 B @ RVA `0x2ed6f`); the port keeps the words in the live `SystemTable` (snapshots carry it) and never writes the asset mount. |
| 6 | return_title | **present, implemented** | In-game settings: bottom-right button (arms @ `0x2f61c`, game mode only @ `0x2f2ee`) then the left button confirms (`0x2f4e1`–`0x2f4f9`: controller state 2, destination 0); the controller's post-fade switch stores screen mode 1 and clears the script state and title object (`0x40818f`–`0x408206`). A scripted end path exists too (game screen state `0x12`, fade `0x42b6dc`–`0x42b74c`), inside the unrecovered scene flow. The port runs the navigation through `Screens::enter_title`; the native fade is the deferred transition render. |
| 7 | choice | **present, implemented** | Kinds 6–9 decode as 2–5 label records (08.18a). The hit loop (`0x4387de` kind 7; `0x438c31` kind 9) tests `x in [287.5, 992.5]` (`0x76d94`/`0x477010`), rows `y = 160 + 90 i +/- 35` (`0x76c9c`/`0x76c14`/`0x76b64`), stores the 1-based hover at `obj+0x8c`, and dispatches each option through a hard-coded per-page action (`0x4897b0`, `0x48ade8`, `0x48b2b0`, `0x488100`, `0x48fe70`, `0x48ff90`, `0x492348`, `0x494bc8`, `0x493f50`, `0x496380`, `0x49d010`, `0x49f788` — loading another script page or a controller destination). The per-page action table is recovered as `story::CHOICE_PAGE_ARMS`/`CHOICE_OTHER_ARMS` and `Story::answer_choice` runs the measured arm; a page outside the recovered table fails by name with its page base and group record (record RVA carried). `choice-menus` is `Implemented`. |
| 8 | page | **present, implemented** | The boundary test `0x438f6f` (`cmp …,0x16`) calls the page scheduler `0x4315a0` with the current page base; a loaded page reopens from the same bytes (08.18b). No page-back input exists: the story body reads no wheel or right press (row 2). **Erratum 2026-12-10 (08.22):** the scheduler is decoded as `schedule::ROWS` (263 keys, §13). **Erratum 2026-12-12 (04.3):** all 263 rows carry `open: None` and evaluate against live state; a base in neither spine fails by name. |
| 9 | transition | **present, partially implemented** | Page rows write `0xC4BDF6C` (measured values 1…0x12; intro 1 and 0x10) plus the overlay quad `0xC4BE030/0x34/0x3C/0x48/0x50`; the ward screens gate input on transition 3 (`0x415284`) and 0x0f/0x10 (`0x419211`, `0x4168fd`), and the transition render body (`0x425e80` region) reads its state word `0xC4BC300`. The port records the scheduler's effect words (08.18b); the transition renderer and its fade families stay named deferred. Transitions have no trigger input — they gate or dismiss clicks. |

Rerun commands:

```
EXE="<game-root>/game.exe"
objdump -d --start-address=0x4448a0 --stop-address=0x444d40 "$EXE" | grep -oE 'pushl?\s+\$0x(1|2|4|a[0-5])' | sort | uniq -c   # the only polled keys
objdump -d --start-address=0x425b20 --stop-address=0x425c60 "$EXE" | grep -oE 'pushl?\s+\$0x(1|2|4)'                                # the three mouse buttons
objdump -d --start-address=0x436bd0 --stop-address=0x439130 "$EXE" | grep -cE '4a3ff[278]'   # 0: the story body reads no wheel/right byte
objdump -d --start-address=0x436bd0 --stop-address=0x439130 "$EXE" | grep -cE '4a3d8[ab]|4a3ff1|4a3df5'  # the confirm mask only
objdump -d --start-address=0x42a330 --stop-address=0x42a3d0 "$EXE"   # slot 5 -> state 0x15 @ 0x42a3aa
objdump -d --start-address=0x408180 --stop-address=0x408210 "$EXE"   # destination 0 -> mode 1 (title)
objdump -d --start-address=0x42ec50 --stop-address=0x42f7a0 "$EXE"   # settings body
objdump -d --start-address=0x406fd0 --stop-address=0x4070f8 "$EXE"   # voice creation reads slots 2-4
objdump -d --start-address=0x440ed0 --stop-address=0x441030 "$EXE"   # boot pass applies the words
objdump -d --start-address=0x4387b0 --stop-address=0x438f80 "$EXE"   # choice hit loop + per-page actions
python3 - "$EXE" <<'PY'
import struct, sys
b = open(sys.argv[1], 'rb').read()
e = struct.unpack_from('<I', b, 0x3c)[0]
n = struct.unpack_from('<H', b, e + 6)[0]
o = e + 24 + struct.unpack_from('<H', b, e + 20)[0]
lo, hi = 0x4c000, 0x4c000 + 0x2d266
for rva in (0x76d94, 0x76c9c, 0x76c14, 0x76b64, 0x76bc4, 0x76d7c, 0x76b30, 0x76e30, 0x76ff0):
    off = 0x4a800 + (rva - lo)
    print(hex(rva), struct.unpack_from('<f', b, off)[0])
PY
cargo test -p crysirror-pasture --release --test game 2>&1 | tee /tmp/pasture-test.log | tail -1; grep -q 'test result: ok' /tmp/pasture-test.log && grep -qE '^test pasture_settings_(volume_sliders_follow_native_geometry|confirm_returns_title|miss_changes_nothing|gain_reads_the_native_word|unknown_word_fails_by_name) \.\.\. ok' /tmp/pasture-test.log
```

The settings values (including the three gain words and their creation
conversion), the choice hit rectangles and the destination-0 switch are
established by these byte reads and by the synthetic fixtures of
`tests/game.rs`; no frame of the original program was observed.

Port correction (2026-12-08, round-4 device stop): the first in-game settings
open failed with `settings volume bgm gain: not found` — `Command::SetAudioGain`
rejects a channel with no live voice, and the port submitted all three words at
the entry, which the native does not do. The words are read at each voice
creation (`0x406fd0`) and at the boot pass (`0x440ed0`); the port now reads them
at each trigger play and applies a settings change to live channels only, under
the same non-null-object condition the native guards those calls with.

## 13. Game screen: the item box (state 5, 09.4)

Command-bar slot 1 stores game screen state 5 (`mov dword ptr [esi+4],5` @
`0x42a1d1`) and the game body dispatch routes that word to the body
`0x415280` (`pop esi; jmp 0x415280` @ `0x42b51b`), which holds the whole
screen: the hit tests, the close paths and the draws. The entry arm clears the
two words at `0xc4bd2ec` (16 zero bytes @ `0x42a1d8`) and, when the mode word
`[0xc4bdf6c] == 3`, re-initialises the label object `0xc4be030` to
(433.0, 230.0) with count 1, alpha 255 and scale 1.0.

Measured geometry (`.rdata` literals, re-read for this port):

| Part | Value | Evidence |
| --- | --- | --- |
| Cell grid | 12 cells, 6 per row | `cmp esi,0xc4bcef4` @ `0x15477`; `cmp ebx,6` @ `0x1546a` |
| First cell centre | (295, 230) | `0x476da8`, `0x476d34` |
| Cell pitch | (138, 117) | `0x476c7c`, `0x476c50` |
| Cell hit half extents | (58.5, 69.0) | `0x476bb4`, `0x476bd4` |
| Cell frame half extents | (61, 51) | `0x476bbc`, `0x476b9c` |
| Close box | x 1029..1067, y 102..140 | `0x477018`/`0x47704c`, `0x476c34`/`0x476c80` |
| Panel quad (NDC) | (-0.71, 0.75) .. (0.71, -0.73) | `0x477334`/`0x4769b4`, `0x476974`/`0x477350` |
| Title box | `float4(258, 102, 200, 40)`, 24 px | `0x477820`, `0x41c00000` @ `0x1591d` |
| Record name box | `float4(235, 415, 800, 40)`, 21 px | `0x477d20`, `0x41a80000` @ `0x15e75` |
| Description boxes | `float4(235, 447, 800, 40)`, `float4(235, 479, 800, 40)` | `0x477d30`, `0x477d40` |
| Count box | cell centre -60/+13, 40 x 40, 20 px, capped at 99 | `0x15cac`/`0x15cc9`, `0x42200000`, `0x41a00000`, `cmp eax,0x63` @ `0x15cd9` |

Records. The table base is `0x47bb58` (`dword ptr [esi*4 + 0x47bb58]` @
`0x15e7b`, `esi = record * 5`): stride 20 bytes, name `+0`, descriptions `+4`
and `+8`, id `+0xc`, price `+0x10`. Record 0 carries an empty name
(`0x44c920`) and record `n` carries id `n + 1`. The eleven named records are
`0x4cf94`, `0x4d014`, `0x4d088`, `0x4d0e0`, `0x4d144`, `0x4d1e0`, `0x4d25c`,
`0x4d2c0`, `0x4d328`, `0x4d378`, `0x4d3f4`; every id is a `#seg:` key of the
delivery pool, so the port reads the name at runtime and the source embeds no
game text. The screen title is label-table entry 1 (`0x4a348c` + 8 →
`0x475178`).

Art and text sites. The item object `0x4aa9a8` is loaded from
`pic\menu\item.tad` (`push 0x4763bc` @ `0x4519d`); the body draws its panel as
segment 0 (`push 0` @ `0x1582c`) and each cell as segment 1 or the hovered
segment 2 (`mov eax,1` @ `0x15a71`, `mov eax,2` @ `0x15a7e`, `push eax` @
`0x15a83`). The text draws are the title `0x15930`, the per-cell count
`0x15d35` (format `x%d`, pool id `0x50854`), the record name `0x15e82` and the
two descriptions `0x15ed6`, `0x15f2a`.

Close paths (`0x415485`–`0x415526`): a left press inside the close box leaves;
with no selection a right press leaves (`0x4154db`); either stores screen state
0 at `0xc4bdf5c` and hover 0 at `0xc4bdf88`. `crate::game::ItemScreen`
implements the grid, the close paths and the draws above.

Still open ❓: the writer of the twelve-cell array `0xc4bce60` (the screen
carries the cells and the caller seeds them, so a fresh box is empty), the two
action buttons (`0x415601` use / `0x415732` cancel at `0x476ce4`, `0x476fa8`),
the alternate layout the mode word `0xc4bdf6c != 3` selects
(`0x476e04`–`0x476d9c`), segment 8 (`push 8` @ `0x158c6`) drawn into the
`map.tad` quad buffer, and the global draw atlas `0x84bbdd0`, which the body
does not bind itself.

## 14. Game screen: the commission board (state 4, 09.4)

The command bar's six slots are the label-table entries at `0x4a348c`
(`0x475170`/`78`/`80`/`88`/`90`/`98`, drawn by the loop at
`0x42c0c0`–`0x42c441`). Slot 0 stores game screen state 4
(`movl $4,0x4(%esi)` @ `0x42a19f`) after clearing the row hover
`0xc4bde78`, the word `0xc4bde7c`, the close hover `0xc4bde80` and the slot's
alert badge `0xc4bc3a0 + 4 * slot` (`0x42a194`). The game body dispatches state
4 to the board update `0x41a370` (draw `0x41a720`).

| Slot | Label segment | State | Port status |
| --- | --- | --- | --- |
| 0 | `0x75170` | 4 | implemented (`crate::game::CommissionScreen`) |
| 1 | `0x75178` | 5 | implemented (item box, §13) |
| 2 | `0x75180` | 6 | implemented (network hub, §15; arm `0x42a227`, store `0x42a22c`) |
| 3 | `0x75188` | 7 | implemented (skills page, §15; arm `0x42a256`, store `0x42a266`) |
| 4 | `0x75190` | `0x14` | implemented (DATA screen) |
| 5 | `0x75198` | `0x15` | implemented (settings screen) |

Records. The board reads four 16-byte records at `0xc4bcef0`
(`movl $0xc4bcef0,%edi` @ `0x41a38d`), bound `0xc4bcf30`
(`cmpl $0xc4bcf30` @ `0x41a68d`; the draw loop bounds `0xc4bcf34` @ `0x41b02e`):
`+0` commission id 1..7, `+4` deadline day, `+8` a word the draw only tests,
`+0xc` row art segment. A record with `+0 <= 0` is skipped by both bodies
(`testl (%edi),%ecx; jle` @ `0x41a394`). The row writer is **not located**: only
deleters and readers were found, so the port keeps the record model and opens an
empty board instead of inventing rows.

Hit strip and close paths. Rows are hit at `x 962..1052`
(`0x477008`/`0x477038`) and `y = 193 + 81i +/- 21`
(`0x476cd8`, `0x476bf4`, `0x476b34`), bounds inclusive (`comiss`/`jb` @
`0x41a3a4`–`0x41a3f8`); a hit stores `i + 1` in `0xc4bde78` (`0x41a408`) with or
without a press. The close box is x `1029..1067`, y `102..140`
(`0x477018`/`0x47704c`, `0x476c34`/`0x476c80` @ `0x41a6a1`–`0x41a6e0`); a left
press inside sets the close hover `0xc4bde80` and leaves, and any right press
leaves (`0x41a6f5`–`0x41a70c`: state 0 at `0xc4bdf5c`, bar hover 0 at
`0xc4bdf88`).

Row clicks (`0x41a413`–`0x41a658`, by the record's commission id):

- 1..5: a 12-slot free-person scan (`0xc4bce2c` flag `== 1` and `0xc4bc60c`
  record word `== 0`, `0x41a41f`–`0x41a448`) decides. On success the body plays
  se 1, stores controller destination 3 at `0xc4bc2f0` (`0x41a4b6`) and target
  `id + 1` at `0xc4bc2f4` (`0x41a4c7`–`0x41a52d`); with no free slot it plays
  se 3 and loads the page `0x489990` (`0x41a44a`–`0x41a480`).
- 6: stores screen state 7 (`0x41a537`), the skills page.
- 7: with the item cell array empty (`cmpl $0,0xc4bce64` @ `0x41a563`) it loads
  the page `0x487c80` (`0x41a593`); otherwise the confirm `0x407690(1)`
  (`0x41a5a7`) leads to screen state `0xa` and a block re-initialisation
  (`0x41a5dd`–`0x41a658`).

The port carries these as `crate::game::CommissionAction` values and the
adapter executes them: ids 1..=5 open `crate::rooms::AssignRoom` over the live
`PersonPool` (a pool that lists nobody takes the native failure arm and stays on
the board), id 6 stores state 7 and opens the skills page, and id 7 opens
`crate::rooms::ExecutionRoom` (state `0xa`) over the first assigned record that
passes the `0x7690` readiness predicate. The board does not own the item cell
array, so the id-7 empty-array page load waits on the story delivery bridge
(04.3).

Day expiry. The per-frame pass at `0x426e19`–`0x426e75` walks the same four
records: a live record whose `+4` deadline is not after the day counter
`0xc4bc320` (`cmpl 0x4(%edi),%esi; jl keep` @ `0x426e2b`) is removed by
shifting the following records up one slot and zeroing the last
(`0x426e35`–`0x426e61`). The loop advances both the pointer and the index after
a shift, so the record moved into the vacated slot is not re-tested until the
next frame; `CommissionScreen::expire` keeps that order.

Draw (`0x41a720`–`0x41b189`). Two containers: the item object `0x4aa9a8`
(`pic\menu\item.tad`, `0x763bc`) carries the panel segment 0 (`push 0` @
`0x41a7bc`), each row's band segment 1 (`push 1` @ `0x41a9c9`), the hovered
row's band and chip segments 6/7 (`push 6` @ `0x41ae69`, `push 7` @ `0x41af70`)
and the close-button art 14/15 (`push 0xe` @ `0x41b0db`, `push 0xf` @
`0x41b165`); the map object `0x4aae40` (`pic\menu\map.tad`, `0x76398`) carries
the slot-0 icon segment 7 at the title emblem (`push 7` @ `0x41a856`), NDC
`(-0.6921875, 0.7305555)..(-0.6140625, 0.5916666)` = `(197, 97)..(247, 147)`.
The panel uses the same four NDC literals as the item box (§13).

| Part | Box | Evidence |
| --- | --- | --- |
| Title | `float4(258, 102, 200, 40)`, 24 px, label-table entry 0 (`0x4a348c` → `0x475170`) | `0x477820`, `0x41c00000` @ `0x41a872`–`0x41a8c0` |
| Empty marker | `float4(440, 305, 400, 40)`, 24 px, pointer `[0x4a31bc]` = `0x475224` (one unit, read in place) | `0x477a70` @ `0x41a8ce`–`0x41a91c` |
| Row band | x 207..1073, `y = 234 + 81i +/- 2.5` | `0x477304`/`0x476954`, `0x476d40`/`0x476ae4` |
| Row label | `(265, y, 800, 40)`, 21 px; pointer = table `0x47bcf0` first dword of row `id` | `0x43848000`/`0x44480000`/`0x42200000` @ `0x41ab3f`–`0x41ac38` |
| DAY line | `(265, y + 16, 800, 40)`, 21 px; template `[0x4a31c4]` = `0x475230`, `%d` = record `+4` | `0x41ac42`–`0x41acd8` |
| Fee label | `(150, y + 16 - 20, 800, 40)`, 21 px; text `[0x4a31cc]` = `0x475248` | `0x43160000`/`0x44480000` @ `0x41ad00`–`0x41ad5f` |
| Fee amount | `(260, same y, 400, 40)`, 21 px; `wsprintfW` of template `[0x450880]` = `%d P` with the **constant** `0xbb8` | `0x43820000`/`0x43c80000`, `push $0xbb8` @ `0x41ad69`–`0x41ad9e` |
| Execute | `(907, 192 + 81i - 20, 200, 40)`, 21 px; text `[0x4a31d4]` = `0x475250` | `0x4462c000`/`0x43480000`, `0x476cd4` @ `0x41af84`–`0x41afff` |

The label anchors: a record with a deadline or an art segment draws its label at
`y = 193 + 81i - 16 - 20` and then its DAY/fee/execute lines; a record with both
words zero draws the label only, at `y = 193 + 81i - 20` (`0x41ab23`–`0x41ab6a`
versus `0x41abb1`–`0x41abfb`, and the branch at `0x41aba7`). The table at
`0x47bcf0` is 5 dwords per row; row `id`'s first dword is the label pointer
(`0x44c990`, `0x44c9c0`, `0x44c9e4`, `0x44ca08`, `0x44ca30`, `0x44ca54`,
`0x44ca88` for ids 1..7), so the label is a pool run read at runtime and the
source embeds no game text. The fee amount is a constant in this build: `+8`
only enables the fee line (`cmpl $0,0x4(%esi)` @ `0x41ace2`).

Rerun commands:

```
EXE="<game-root>/game.exe"
objdump -d --start-address=0x42a18c --stop-address=0x42a1c9 "$EXE"   # slot 0 -> state 4 @ 0x42a19f
objdump -d --start-address=0x41a370 --stop-address=0x41a720 "$EXE"   # the four row arms + close paths
objdump -d --start-address=0x41a720 --stop-address=0x41b189 "$EXE"   # the draw body
objdump -d --start-address=0x426e19 --stop-address=0x426e80 "$EXE"   # the expiry shift
python3 - "$EXE" <<'PY'
import struct, sys
b = open(sys.argv[1], 'rb').read()
pe = struct.unpack_from('<I', b, 0x3c)[0]
n = struct.unpack_from('<H', b, pe + 6)[0]
o = pe + 24
base = struct.unpack_from('<I', b, o + 28)[0]
t = o + struct.unpack_from('<H', b, pe + 20)[0]
secs = []
for i in range(n):
    h = t + i * 40
    name = b[h:h + 8].split(b'\0')[0].decode()
    vsize, va, raw, ptr = struct.unpack_from('<IIII', b, h + 8)
    secs.append((name, va, vsize, ptr))
def off(va):
    rva = va - base
    for _, sva, vsz, ptr in secs:
        if sva <= rva < sva + vsz:
            return ptr + rva - sva
def u32(va):
    return struct.unpack_from('<I', b, off(va))[0]
def f32(va):
    return struct.unpack_from('<f', b, off(va))[0]
def text(va):                         # one NUL-terminated UTF-16LE run
    o = off(va)
    out = []
    while True:
        u = struct.unpack_from('<H', b, o)[0]
        if u == 0:
            return ''.join(out)
        out.append(chr(u))
        o += 2
for i in range(6):                    # the label table (pointer, id) pairs
    va = u32(0x4a348c + 8 * i)
    print('slot', i, hex(va), repr(text(va)))
for i in range(9):                    # the commission table, 5 dwords per row
    print('row', i, [hex(u32(0x47bcf0 + 20 * i + 4 * k)) for k in range(5)])
for va in (0x477008, 0x477038, 0x476cd8, 0x476bf4, 0x476b34, 0x477a70,
           0x476d40, 0x476ae4, 0x476b20, 0x476b30, 0x476cd4):
    print(hex(va), f32(va))
PY
cargo test -p crysirror-pasture --release --test game 2>&1 | tee /tmp/pasture-commission14.log | tail -1; grep -q 'test result: ok' /tmp/pasture-commission14.log && grep -qE '^test pasture_commission_(board_opens_and_closes|rows_draw_and_expire) \.\.\. ok' /tmp/pasture-commission14.log
```

The record array, the click table and the draw above are established by these
byte reads and by the synthetic fixtures of `tests/game.rs`; no frame of the
original program was observed.

Still open ❓: the writer of the commission records at `0xc4bcef0` (the port
opens an empty board), the meaning of the `0xc4bde7c` word the entry clears,
the alert-badge art (`0xc4bc3a0`), the row art segments the table's second
dword names (2..8), the free-person scan's two arrays, and the destination-3
person screen, skills page and state-`0xa` block behind the row clicks.

## 15. Game screen: the network hub (state 6) and the skills page (state 7, 09.5)

Both slots the command bar listed as `Open` are recovered. The state
dispatches map 6 to the network hub and 7 to the skills page:

| State | Update body | Draw body | Draw `ecx` object |
| --- | --- | --- | --- |
| 6 | `0x4191f0` (`0x42b531`) | `0x419520` (`0x42e914`) | `0xc4bde6c` |
| 7 | `0x41f5f0` (`0x42b547`) | `0x41f910` (`0x42e936`) | `0xc4bdf34` |

Entry arms: slot 2 (hover word 3) stores state 6 at `0x42a22c` and clears
`0xc4bde6c` (cell hover), `0xc4bde70` (sub-page) and `0xc4bde74` (close
hover, `0x42a233`–`0x42a247`); slot 3 (hover word 4) stores state 7 at
`0x42a266`, clears `0xc4bdf34`/`0xc4bdf38` and the slot-3 alert badge
(`0x42a25b`). Both close paths store game screen state 0 and clear the bar
hover (`0x419492`–`0x41949c`, `0x41f8ea`–`0x41f8f4`), i.e. the same
close-box (`x 1029..1067`, `y 102..140`) plus right-press convention as the
commission board, item box and DATA screen.

### Network hub (state 6)

The body has two input paths, selected by the in-game word `0xc4bc338`
(`cmpl $1` @ `0x4191fe`; the same word gates the map overlay draw at
`0x42e986`).

In-game (`0xc4bc338 == 1`) only two cells react, and each needs a page word:

| Cell | Page word `0xc4bdf6c` | Hit strip | Hover | Click |
| --- | --- | --- | --- | --- |
| 1 | `0xf` (`0x41921e`) | x `240..342`, y `187..307` (`0x476d4c`/`0x476de0`, `0x476ccc`/`0x476db8`) | 1 (`0x41927c`) | page 1 (`0x4192c4`) + `0x41b190(1)` |
| 2 | `0x10` (`0x4192d3`) | x `375..477`, y `187..307` (`0x476e10`/`0x476e78`) | 2 (`0x419331`) | page 2 (`0x419370`) |

The page word `0xc4bdf6c` is the script page id the scheduler `0x4315a0`
stores (`0x4315fa`), so the two services are only clickable while the story
sits on those pages. The port carries the word (`NetworkScreen::set_page_word`)
and does not model the pages themselves.

Out of game (`0xc4bc338 != 1`) the helper `0x418db0` walks the eight unlock
words `0xc4bc3cc`–`0xc4bc3ec` in five columns (`291 + 135 c`, `247 + 157 r`,
half extents `51`/`60` = `0x476b9c`/`0x476bb8`) and dispatches by index:
0 → `0x41b190(1)`, 1 → page 2 with the `0xc4bd310` reset, 2 → the SNS
branches on `0xc4bc3c0` (pages `0x484a10`, `0x484ae8`, `0x484b18`,
`0x484a88`, `0x484b48`, `0x484ab8`, or state `0xf`), 3 → `0x43fac0(5)`,
4 → page 5 (D-NET) after filling `0xc4bdec0` with `{7,8,9,0xa}` and
`0xb` when `0xc4bc374 == 1`. This helper is **not** ported: the hub is only
reachable from the in-game bar and the port has no out-of-game mode.

Data. Two parallel arrays in `.data`, zero in a fresh session: badge words
`0xc4bc3b8`–`0xc4bc3c8` (five) and unlock words `0xc4bc3cc`–`0xc4bc3e8`
(eight). Writers are the save reader (`0x428b57`, `0x435f54` set
`0xc4bc3d8`; `0x427fb6`–`0x4286bc` set the others) and the skills page
(`0xc4bc3dc`); the hub only reads them and the command-bar draw tests the
badge words (`0x42c2fd`–`0x42c318`).

Labels. The table at `0x4a2dc0` is nine (index, pointer) pairs; the first five
point at the service runs `0x475dac`, `0x475db4`, `0x475dc4`, `0x475dcc`,
`0x475dd8` (pool ids `0x75dac`–`0x75dd8`) and pairs 6..9 at the empty run
`0x44c920`. The draw caps at index 5 (`leal -0x1(%esi),%eax; cmpl $0x5` @
`0x419700`), so the five service labels are the only drawable cells even
though the click helper covers eight.

Draw (`0x419520`, page 0). `pic\menu\item.tad` panel segment `0xc`
(`push 0xc` @ `0x41959e`) at the shared panel NDC literals `0x477334`,
`0x4769b4`, `0x476974`, `0x477350`; `pic\menu\map.tad` segment 9 (the
slot-2 icon) at the emblem quad `(197,97)..(247,147)` (`0x47731c`,
`0x4769a0`, `0x4772a4`, `0x4768d0`, `push 9` @ `0x41964a`); the title
`[0x4a2dbc]` = `0x475180` (pool id `0x75180`) at `float4(258,102,200,40)`,
24 px (`0x4196b4`). Per unlocked cell the inner counter resets every four
draws (`cmpl $0x4,%edi` @ `0x419bef`), so the layout is four columns with
slot 5 alone on the second row:

| Part | Segment | Box |
| --- | --- | --- |
| Band | `0x10` (`0x4198e0`) | centre `(291 + 135c, 231 + 157r)` `+/-51` x `+/-41` (`0x476b9c`/`0x476b78`) |
| Hover band | `0x11` (`0x4197bb`) | the same centre `+/-56` x `+/-46` (`0x476ba8`/`0x476b8c`) |
| Label | pooled run | `(x - 100, y + 40, 200, 40)`, 20 px (`0x476c30`, `0x476da0`, `0x476b30`, `0x41a00000` @ `0x419a43`–`0x419a9d`; draw `0x419aac`) |
| Badge (word `> 0`) | `0x2b` from `map.tad` | 26 x 26 at `(x + 43, y - 33)` (`0x476b80`, `0x476ce4`, `0x476b18` @ `0x419ad4`–`0x419b32`) |
| Close | `0xe` hovered / `0xf` | `x 1029..1067`, `y 102..140` (`0x419ca6`/`0x420976` region) |

Close. The box sets `0xc4bde74` (`0x41944d`); a left press inside or any
right press (`0x4a3ff2` @ `0x419459`) stores state 0 and clears the bar hover
(`0x419492`), then — only when the page word is `0xf` or `0x10` — resets the
overlay object `0xc4be030` to `(1200, 300, 255, 1.0)` (`0x4194b0`–`0x4194e2`).
The port does not carry that object.

Port status: `crate::game::NetworkScreen` implements the entry/close arms, the
two in-game cells with the page word, the eight unlock words and five badge
words (write seam `unlock`), and the whole page-0 draw. A cell click stores the
sub-page word and opens the page's own screen: sub-page 1 is
`crate::rooms::ShopRoom` (`0x41b290` update, `0x41baa0` draw) and sub-page 2 is
`crate::rooms::LiveRoom` (`0x416380` update, `0x416a90` draw); each close path
clears the hub's word. A confirmed shop buy spends the live funds word and
reports its `(item, quantity)` rows; the item-box cells it feeds
(`0xc4bce58 + 12 item`) land with the item-box save model (04.4). The out-of-game
helper and the overlay reset stay named boundaries, and a live cell's page load
is a story-delivery item (04.3).

### Skills page (state 7)

Table `0x47bfa8`: nine rows of seven dwords — prerequisite id (1-based, 0 =
none), research-point cost, funds cost, name pool id, first description id,
second description id, and a tail id (`2..0xa`) no recovered body reads.
Icon table `0x47c14c`: nine (x, y, icon-index) triples.

| # | Prereq | Pts | Funds | Name id | Desc ids | Icon |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | 0 | 5 | 0 | `0x4caa4` | `0x4cab0`, `0x4c920` | `(252,213)` |
| 2 | 1 | 10 | 0 | `0x4cadc` | `0x4cab0`, `0x4c920` | `(392,213)` |
| 3 | 0 | 10 | 10000 | `0x4caec` | `0x4cb00`, `0x4c920` | `(497,213)` |
| 4 | 3 | 10 | 30000 | `0x4cb48` | `0x4cb00`, `0x4c920` | `(637,213)` |
| 5 | 0 | 0 | 0 | `0x4cb5c` | `0x4cb70`, `0x4c920` | `(990,213)` |
| 6 | 0 | 5 | 0 | `0x4cbd0` | `0x4cbe0`, `0x4cc3c` | `(252,352)` |
| 7 | 6 | 5 | 0 | `0x4cc4c` | `0x4cc5c`, `0x4cc88` | `(442,312)` |
| 8 | 6 | 5 | 0 | `0x4ccbc` | `0x4ccc8`, `0x4c920` | `(442,392)` |
| 9 | 8 | 5 | 0 | `0x4cd08` | `0x4cd18`, `0x4c920` | `(560,392)` |

Update (`0x41f5f0`). Each icon is hit at its centre `+/-33` (`0x476b5c`);
hover is stored 1-based in `0xc4bdf34` (`0x41f683`). A left press then:
a learned skill (`0xc4bc354 + 4 i`, `0x41f678`) leaves; otherwise the
prerequisite must be learned (`0xc4bc350 + 4 * prerequisite`, i.e. the same
array indexed 1-based, `0x41f6af`); research points `0xc4bc34c` must cover
`+4` and funds `0xc4bc318` must cover `+8` (`0x41f72f`, `0x41f741`);
failures play se 3 (`0x41f827`). Success plays se 9, spends both counters
through `0x407b50` on `0xc4bc2e0`, stores the learned word (`0x41f7a5`), and
then: skill 3 removes the commission record with id 6 from `0xc4bcef0`
(scan `0x41f7c0`, shift up, zero `0xc4bcf20`), and skill 6 sets
`0xc4bc3dc` (network slot 5). The row-5 branch is the point exchange: with
points `> 0` it converts at 500 funds per point (`imull $0x1f4` @ `0x41f6f6`).

Draw (`0x41f910`). `item.tad` panel segment `0x1d` (`0x41f9ac`) at the shared
panel literals; `map.tad` segment `0xa` (slot-3 icon) at the emblem quad;
title `[0x4a34a4]` = `0x475188` (pool id `0x75188`) at
`float4(258,102,200,40)`, 24 px (`0x41fab0`); the research line at
`float4(815,105,600,40)`, 20 px (`0x41fbae`), formatted from `0x75ec0`
(`研究Pt  x%d   ->   %d`) while an affordable unlearned skill is hovered, and
from `0x75f5c` (`研究Pt  x%d`) otherwise. Per icon:

| Part | Segment / container | Box |
| --- | --- | --- |
| Frame | `0x20` normal, `0x21` hovered, both `item.tad` | centre `+/-33` |
| Learned frame | `0x23`, `item.tad` | centre `+/-32` (`0x476b58`) |
| Icon | skill index `1..9`, `pic\icon\tech.tad` (literal `0x47664c` pushed at `0x4452ab`) | centre `+/-30` (`0x476b54`) |
| Availability badge | `0x24`, `item.tad` | 30 x 30 at `(x + 25, y - 22)` (`0x476b40`/`0x476b38`/`0x476b1c`), drawn when the prerequisite is met |

The hovered skill's name draws at `float4(215,473,850,40)`, 20 px
(`0x4205ad`); the two description runs (`+0x10`, `+0x14`) draw at
`(215, 518 + 35 i, 850, 40)` (`0x476eb8` = 538, `0x476b30` = 20, `0x476b64` =
35, `0x42064a`). The native also draws a state or cost line (acquired
`0x475f50`, `需要「%s」` `0x475f40`, `研究Pt不足` `0x475f70`, `费用…`
`0x475ee8`/`0x475f20`) through `0x420760`, `0x4207cb` and `0x420846`, and all
three reload the *same* box `0x477d50` the name uses. No frame of the original
was observed, so the port draws the name and the descriptions and leaves that
line deferred (❓ which block the original shows first). Close art `0xe`/`0xf`.

Port status: `crate::game::SkillsScreen` implements the entry/close arms, the
nine static rows, hover, the learned-array seam (`grant`), the two counters
(`set_resources`), the purchase path (`settle`: spend, learned store, exchange,
refusal) and the draws above except the deferred state/cost line. The adapter
plays the settlement's se through the registered site and applies the two side
effects: the commission-6 row removal (`CommissionScreen::remove_id`) and the
network slot-5 unlock (`NetworkScreen::unlock`). Those two arrays are live
screen state until the save reader owns them (04.4), so a side effect applies
when its screen is open.

Rerun commands:

```
EXE="<game-root>/game.exe"
objdump -d --start-address=0x42b520 --stop-address=0x42b550 "$EXE"   # states 6/7 update arms
objdump -d --start-address=0x42e90a --stop-address=0x42e940 "$EXE"   # states 6/7 draw arms
objdump -d --start-address=0x42a227 --stop-address=0x42a270 "$EXE"   # slot 2/3 entry arms
objdump -d --start-address=0x4191f0 --stop-address=0x419520 "$EXE"   # network update
objdump -d --start-address=0x418db0 --stop-address=0x4191f0 "$EXE"   # out-of-game helper
objdump -d --start-address=0x419520 --stop-address=0x419dc0 "$EXE"   # network draw
objdump -d --start-address=0x41f5f0 --stop-address=0x41f910 "$EXE"   # skills update
objdump -d --start-address=0x41f910 --stop-address=0x420e00 "$EXE"   # skills draw
python3 - "$EXE" <<'PY'
import struct, sys
b = open(sys.argv[1], 'rb').read()
pe = struct.unpack_from('<I', b, 0x3c)[0]
n = struct.unpack_from('<H', b, pe + 6)[0]
o = pe + 24
base = struct.unpack_from('<I', b, o + 28)[0]
t = o + struct.unpack_from('<H', b, pe + 20)[0]
secs = []
for i in range(n):
    h = t + i * 40
    name = b[h:h + 8].split(b'\0')[0].decode()
    vsize, va, raw, ptr = struct.unpack_from('<IIII', b, h + 8)
    secs.append((name, va, vsize, ptr))
def off(va):
    rva = va - base
    for _, sva, vsz, ptr in secs:
        if sva <= rva < sva + vsz:
            return ptr + rva - sva
def u32(va):
    return struct.unpack_from('<I', b, off(va))[0]
def f32(va):
    return struct.unpack_from('<f', b, off(va))[0]
def text(va):
    o = off(va)
    out = []
    while True:
        u = struct.unpack_from('<H', b, o)[0]
        if u == 0:
            return ''.join(out)
        out.append(chr(u))
        o += 2
for i in range(9):                                   # 0x4a2dc0 label pairs
    print('net', i, u32(0x4a2dc0 + 8 * i), hex(u32(0x4a2dc4 + 8 * i)),
          repr(text(u32(0x4a2dc4 + 8 * i))))
for i in range(9):                                   # 0x47bfa8 skill rows
    print('skill', i, [hex(u32(0x47bfa8 + 28 * i + 4 * k)) for k in range(7)])
for i in range(9):                                   # 0x47c14c icon centres
    print('icon', i, [f32(0x47c14c + 12 * i + 4 * k) for k in range(3)])
for va in (0x476da0, 0x476c74, 0x476d38, 0x476c94, 0x476b9c, 0x476b78,
           0x476ba8, 0x476b8c, 0x476b80, 0x476ce4, 0x476b18, 0x476b5c,
           0x476b54, 0x476b58, 0x476b40, 0x476b38, 0x476b1c, 0x476eb8,
           0x476b64, 0x476b30, 0x476d4c, 0x476de0, 0x476ccc, 0x476db8,
           0x476e10, 0x476e78, 0x476bb8):
    print(hex(va), f32(va))
PY
cargo test -p crysirror-pasture --release --test game 2>&1 \
  | tee /tmp/pasture-slot23-15.log | tail -1
grep -q 'test result: ok' /tmp/pasture-slot23-15.log && \
  grep -qE '^test pasture_(network_hub_opens_and_closes|skills_page_opens_and_closes) \.\.\. ok' /tmp/pasture-slot23-15.log
```

The two bodies, the table layouts and the draws above are established by these
byte reads and by the synthetic fixtures of `tests/game.rs`; no frame of the
original program was observed.

Still open ❓: what the hub's sub-pages show (`0x41b290` shop, `0x416380`
live, `0x414000`, `0x41baa0`), the SNS page branches on `0xc4bc3c0`, the
transport order `0x43fac0`, the meaning of the draw's four-column reset
against the click helper's five-column layout, the overlay reset
`0xc4be030`, which of the two `0x477d50` blocks the original shows, and the
writers of the skills page's two counters (`0xc4bc34c`, `0xc4bc318`).

### Title gallery (title sub-state 3)

Title item 2 stores controller destination 1 / target 2 (`0x44078`); the
controller's target-2 branch `0x82d6` initialises the gallery object at
`0xc4ceec8` and stores title sub-state 3 (`0xc4cf5a4`). The update is `0x1af0`
and the draw `0x3ca0`: a category strip (x `438..1198`, y `185..199`, 95 px
cells), nine portrait tabs per category, a 9 × 3 thumbnail grid of case ids
(`468 + 100 col`, `257 + 100 row`, half 41), two page arrows at x `413`/`1223`,
and a viewer whose state word is `[0xc4ceec8] = 1` with the case word
`[0xc4ceef4]`. The unlocked array `0xc4ceab4` gates each thumbnail, and the
eight 0x9c-byte category rows at `0x47a038` carry the portrait count, portrait
ids and 27 grid case ids.

Port status: `crate::gallery::GalleryScreen` implements both halves, the
per-category tables, the seam `unlock`, the close paths (viewer close returns to
the menu, menu close leaves for the title) and the container load
(`pic\menu\gal.tad`, `pic\icon\gal.tad`). The viewer's init cues are the two
computed audio sites its block reads: the per-case roll `0x1731` and the case
word voice bank `0x1ac1`, dispatched by the adapter with `TriggerContext
{ gallery_page: case, roll: tick }`. The native per-case quad table `0x47c27c`
is recorded but its float semantics are not fixed, so the viewer centres the
case's icon-atlas thumbnail instead of guessing the quad.

## 16. Story record census and the picture surface

The device acceptance of 2026-12-11 shows every in-game story frame as a black
background under the dialogue line, the command bar and the `DAY   %d` HUD. This
section answers what that frame asks: whether the copy's script records draw a
background or a sprite on those pages. They do not, and the statement is a byte
census rather than an inference from the port. Three reads establish it: the
record census over every page key of the scheduler, the story body's
per-record state machine, and the picture-load census of the draw bodies that
compose a story frame. The program is never executed; every figure is a read of
`game.exe` (`9c5f86d6…4bd5da67`). Code addresses are RVAs as in §11; an
address that names a mapped object or a stored literal keeps the absolute VA
the instruction encodes (`0xc4…` for the globals and the `.data` block,
`0x47c2…` for the effect table, `0x45…`/`0x47…` for `.rdata` literals).

### The record walk

The page keys are the 263 `page_rva`s of `schedule::ROWS` (§11). A page is the
24-byte record grid from its base to its `0x16` boundary (§11's table); a choice
group of kind 6–9 spans `kind - 4` records. Walking all 263 keys to their
boundaries yields **4,041 records**:

| kind | records | arm / reader | what it does |
| --- | --- | --- | --- |
| `0x00` | 2259 | line loop `0x38d40` | text line: `+0x14` a stored UTF-16 run, `+0x0c` the voice word |
| `0x01` | 973 | `0x36ce8` | speaker: `+0x10` a stored run, `0` the measured null |
| `0x02` | 293 | `0x36be2` | command: `+0x04`→`obj+0x30`, `+0x08`→`obj+0x34`, page-special `±0x64` rewrites through the patient table `0xc4bc580` |
| `0x03` | 5 | `0x36c9d` | command + script state 8 (resets the voice object `obj+0x1c8`) |
| `0x04` | 13 | `0x36ccc` | script state `0x0e`, `obj+0x1e8 = 0xff` |
| `0x05` | 87 | `0x38d1b` | calls the transition body `0x416210` (a `0x431120` page load and an se) |
| `0x0a` | 23 | `0x36d0d` | script state `0x0a`, clears `obj+0x94/0x30/0x34`, resets the voice object |
| `0x0b` | 1 | `0x36e7a` | script state `0x0b`, se from `+0x04` |
| `0x0c` | 35 | `0x36f99` | script state `0x0c`, clears `obj+0x94` |
| `0x0d` | 1 | `0x37620` | script state `0x0d`, `+0x04`→`obj+0xa8`, sound anchor (40, 180), se |
| `0x0e` | 9 | `0x390cd` | script state 2 |
| `0x0f` | 3 | `0x390db` | script state 4 |
| `0x11` | 22 | `0x36fae` | the effect arm: writes the effect object `0xc4bebac` (§16.4) |
| `0x12` | 3 | — | no arm inside `0x36bd0`–`0x39130` |
| `0x13` | 39 | — | no arm inside `0x36bd0`–`0x39130` |
| `0x14` | 12 | `0x36cfe` | script state 4 |
| `0x16` | 263 | `0x38f6f` | page boundary |

The arms are `story::KIND_ARMS`: one entry per kind the body dispatches, with
the branch-target RVA, so a record the page rebuild does not admit fails by
name with both the record and the arm (§16.6). The two kinds without an arm
(`0x12`/`0x13`) carry `0xd`/`0xe` in the `+0x0c` word every other arm reads as
the voice word and leave `+0x00`-relative `+0x04`/`+0x08`/`+0x10`/`+0x14` at
zero: they read as voice cues, and what consumes them is unrecovered. They are
outside the walked pages too.

### The pages the intro/prologue walk plays

The chain is the measured one (§11, `story::PageScheduler`): the new-game arm
loads `0x488a78`; its row plays se 7 and stores transition 1, and the closed
page queues the start controller's briefing page `0x488340`; that row stores
transition `0x0f`, the prologue gate (`0x1b909`/`0x1ba3f`) loads `0x488ad8`,
whose row loads `0x488ec8`; that row stores transition `0x10` and queues the
rest screen's first page `0x488100` (`0x41745c`), whose kind-7 group answers
into `0x489318`/`0x489420` and returns through its kind-`0x0c` record
(`0x43bfcd` → `0x43cb3e`).

| page | base VA | records | kinds in order | boundary |
| --- | --- | --- | --- | --- |
| intro | `0x488a78` | 4 | `0x01, 0x00, 0x00, 0x16` | `0x088ac0` |
| briefing | `0x488340` | 7 | `0x01, 0x00 ×5, 0x16` | `0x0883d0` |
| prologue | `0x488ad8` | 3 | `0x01, 0x00, 0x16` | `0x088b08` |
| prologue tail | `0x488ec8` | 6 | `0x01, 0x00 ×4, 0x16` | `0x088f40` |
| rest screen | `0x488100` | 15 | `0x01, 0x00, 0x01, 0x00 ×3, 0x01, 0x00 ×2, 0x07 ×3, 0x00 ×2, 0x16` | `0x088250` |
| info (pathogen) | `0x489318` | 11 | `0x00, 0x0a, 0x00 ×3, 0x10, 0x00 ×3, 0x0c, 0x16` | `0x089408` |
| info (infected) | `0x489420` | 9 | `0x0a, 0x00 ×6, 0x0c, 0x16` | `0x0894e0` |

The rest screen's `0x07 ×3` is one choice group of three records, so the page is
15 records and 13 steps.

So the intro/prologue pages carry **text, speaker and boundary records only**
(20 records), and the rest-screen pages add the marker kinds `0x0a`/`0x10` and
the command kind `0x0c`. No page of the walk carries kind `0x02`/`0x03`/`0x04`/
`0x05`/`0x0b`/`0x0d`/`0x11`/`0x14` — the command, state and effect families.

One word of the rest screen's page needs care, and it is still a text record.
The kind-0 record at `0x088118` carries `+0x14 = 0xc4f7140`, which at run time
lands inside `.data`'s BSS block (VA `0x47a000`–`0x100cf618`) — a buffer the
program fills before presenting. The port's text sections are the two
file-backed ones, so that value aliases the `.trstr` run at `+0x140` (a stored
run that passes the repertoire predicate) and the page rebuilds, presenting the
stored run instead of the runtime text. The record family is a text line either
way; the aliasing is a text-resolution finding outside this section's picture
question and is recorded here rather than fixed. The measured `0x088e38` word
`0xc4f7150` (§11) is the same shape and is *rejected* because the units found at
its alias fall outside the repertoire, which is why only this one page rebuilds.

### The picture-load census

§4.2's literal census found every `pic\*.tad` path literal of the build inside
two `.rdata` ranges (`0x45096c`–`0x4523f0` and `0x476348`–`0x4766c0`). A load or
select site names a container by pushing an immediate from those ranges, so
scanning `.text` for those immediates finds every such site: 221 pushes, all
inside three clusters, with none anywhere else in the code section:

| cluster | sites | what it is |
| --- | --- | --- |
| `0x416502`..`0x4167b3` | 9 | the ward/patient screen bodies (`0x416210` onward) |
| `0x43fa46`..`0x4410c8` | 169 | the index→path selectors: each maps an index word to a literal and calls the loader `0x4064c0` |
| `0x445161`..`0x4453d7` | 43 | the title/menu loaders |

None lies inside a story body. The bodies that compose a story frame, with
their complete call sets, are:

| body | role | calls |
| --- | --- | --- |
| `0x42d890` | HUD layer (`0xc4bdfb0`, `0xc4bdf5c`) | `0x406690` quads |
| `0x42db80` | the mode-2 game frame (`0x42db80`–`0x42ec46`): the 12-cell grid `0xc4bce2c`, the object list `0xc4be9b0`, the screen dispatch, then the story layer — the intro overlay quad `0xc4be030/34/3c` (gated on `0xc4bc338 == 1` and `0xc4be048 == 1` at `0x42e986`), the transition body `0x4180e0`, the effect object, and `0x43f710` while the script state > 0 | `0x42d890`, `0x406690`, `0x406a90`, `0x44c0dc`, `0x42c6b0`, `0x42cdc0`, the screen draws (`0x419520`, `0x41a720`, `0x41f910`, `0x424270`, `0x42f7a0`, …), `0x4180e0`, `0x42d2d0`, `0x43f710` |
| `0x42d2d0` | the effect object `0xc4bebac` (§16.4) | `0x406690` quads, `0x44c0dc` text, `0x406a90` |
| `0x43e510` | the script page draw (`0x43f710` state ≠ 2/3/5) | 15 × `0x406690`, `0x43d1a0`, `0x43de80` |
| `0x41ed90` | the dialogue line and name draw | 4 × `0x406690` (boxes), 4 × `0x406770` (text runs) |
| `0x41f210` | the choice draw | 2 × `0x406690`, `0x406770`, `0x44c0dc` |

No `pic\*.tad` literal site and no call into the `0x43fa46`–`0x4410c8` selector
cluster occurs in any of them: a story frame cannot bind a `.tad` picture. What
it draws is coloured quads (`0x406690`, the quad draw that binds the global
atlas `0x84bbdd0` and takes its colour from the vertex buffer) and text
(`0x406770`/`0x44c0dc`). The frame begins from the clear at `0x425dce`/
`0x425de3`, whose colour is the literal `0x477780` = `(0.0, 0.0, 0.0, 1.0)`.
**The black background is the native frame**, not a port omission.

### The effect object and the two tables

The one arm that writes an animation state is kind `0x11` (`0x36fae`). It
clears `obj+0x30/0x34`, resets the voice object `obj+0xb0`, sets
`obj+0xd0 = 0xff`, and then switches on the record's `+0x04` word (`-1` and `-5`
leave the object alone; `>0` is a separate branch). For `+0x04 == 0` it reads
`+0x08` into `obj+0xc8` and `+0x0c` into `obj+0xec`, then indexes two tables to
fill `obj+0x14c` and `obj+0xd4`:

* `obj+0x14c <- [0x47c290 + 36 * (obj+0xc8 + 4 * obj+0xa8)]`
  (`0x436e2a`, `0x43707f`);
* `obj+0xd4 <- [0x47c288 + 36 * (obj+0xc8 + 4 * obj+0xa8)]`
  (`0x4370a9`), and in the `0x489ca8` arm `obj+0xd4 <- [0x47c2f4 + 144 * obj+0xa8]`
  (`0x436de5`).

The shape is one 36-byte record table, read three ways: `0x47c288 + 36k`,
`0x47c290 + 36k` (`+8` from the first form) and `0x47c2f4 + 144k` (`0x47c290 +
0x64`, a stride of four rows). Its rows hold small counters (`0`, `1`, `2`, `3`,
`0x27`) and float pairs: `730.0`/`1022.0` at `0x47c308`/`0x47c30c` and
`1280.0`/`720.0` at `0x47c398`/`0x47c39c` — effect parameters and client-pixel
anchors (the client rectangle is the viewport literal `0x477e80` =
`(0.0, 0.0, 1280.0, 720.0)`). The table holds no pointer, no `.tad` id and no
segment index.

The object `0xc4bebac` (`+0x14` is its live word, `+0x38` its type) is drawn by
`0x42d2d0`: one quad at the object position, then a type dispatch whose arms
draw quads and text (types `8` and `0x12` print a text run out of
`0xc4beae0`/`0xc4beb14` or the item record table `0x47bb58`, the others draw
coloured quads or nothing). Its complete call set is `0x406690`, `0x406a90`
and the text dispatcher `0x44c0dc`: **the effect arm draws no picture either**.
The 19-dword clear `0x407190` that every command arm calls on its voice or quad
object is the same helper the scheduler rows carry as `Op::Reset` (§11).

### Verdict

The pages the acceptance walk plays carry no picture, background, sprite or
effect record, and no draw body of a story frame binds a `pic\*.tad` picture.
The native story screen is the black clear plus coloured quads and text, so the
port's black frame is the data and **no background draw is missing**. The port
must not draw a substitute background: doing so would add a picture the copy
does not carry. The picture-bearing surfaces of this title are the title/menu
loaders (`0x445161`–`0x4453d7`, ported as `title::Frame`), the ward/patient
screen bodies (`0x416502`–`0x4167b3`) and the index selectors
(`0x43fa46`–`0x4410c8`); the latter two belong to game screens outside the story
presentation and are not implemented here.

**Erratum 2026-12-12 (04.3):** the residual of §11 is closed. The story body's
command and effect arms execute the recovered record kinds (`story::KIND_ARMS`),
the five scene bodies `0x42c9f`/`0x10000a`/`0x1baa0`/`0xf1bd`/`0x421d5` route
through `resolve_scene`/`open_scene`, and record kinds outside the admitted set
still fail by name with their arm RVA (`dialogue residual`
resolved).

### Rerun

```
EXE="<game-root>/game.exe"
# the record census over every scheduler page key (reads schedule.rs' keys)
python3 - "$EXE" <<'PY'
import re, struct, sys, collections
src = open('crates/crysirror-pasture/src/schedule.rs').read()
keys = sorted({int(m, 16) for m in re.findall(r'page_rva: 0x([0-9a-f]+)', src)})
b = open(sys.argv[1], 'rb').read()
e = struct.unpack_from('<I', b, 0x3c)[0]
n = struct.unpack_from('<H', b, e + 6)[0]
o = e + 24
sz = struct.unpack_from('<H', b, e + 20)[0]
base = struct.unpack_from('<I', b, o + 28)[0]
secs = []
o += sz
for _ in range(n):
    name = b[o:o + 8].rstrip(b'\0').decode()
    vsz, va, rsz, raw = struct.unpack_from('<IIII', b, o + 8)
    secs.append((va, rsz, raw))
    o += 40
def u32(va):
    rva = va - base
    for sva, rsz, raw in secs:
        if sva <= rva < sva + rsz:
            return struct.unpack_from('<I', b, raw + rva - sva)[0]
tot = collections.Counter()
for k in keys:
    va, i = k, 0
    while i < 512:
        kind = u32(va)
        tot[kind] += 1
        if kind == 0x16:
            break
        step = (kind - 4) if 6 <= kind <= 9 else 1
        i += step
        va += 0x18 * step
print(len(keys), 'pages', sum(tot.values()), 'records', dict(sorted(tot.items())))
PY
# the picture-literal push census: three clusters, none inside a story body
objdump -d "$EXE" | grep -E 'push +\$0x4(509|523|52[0-3])|push +\$0x47(63|66)' | wc -l   # 221
# the clear colour (0,0,0,1) and its read
objdump -d --start-address=0x425dc0 --stop-address=0x425df0 "$EXE"
cargo test -p crysirror-pasture --release --test story 2>&1 | tee /tmp/pasture-story.log | tail -1
grep -q 'test result: ok' /tmp/pasture-story.log
```

The frames and the record streams above are established by these byte reads
and by the synthetic fixtures of `tests/story.rs`; no frame of the original
program was observed for this section (the black frame is the recorded device
acceptance of 2026-12-11 plus the clear colour above).

<!-- BEGIN GENERATED DISPATCH TABLES -->

## Opcode and API implementation tables

`Handled` means an executable source branch exists. It is not a claim that every argument/subselector or a complete game has been audited. Explicit gaps are shown per row.

| Status | Entries |
| --- | ---: |
| Handled | 14 |
| Open | 13 |

These tables cover the checked-in catalogues and explicit dispatch branches. An engine-wide upstream denominator is not inferred from these rows.

## Porting behaviours

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `action-selection-navigation` | Ported behaviour (size M) at 0x43575 | Handled | — | [rules.rs:178](../../crates/crysirror-pasture/src/rules.rs#L178) |
| `audio-trigger-sites` | Ported behaviour (size M) at 0x1240 | Handled | — | [rules.rs:157](../../crates/crysirror-pasture/src/rules.rs#L157) |
| `choice-menus` | Ported behaviour (size M) at 0x387de | Handled | — | [rules.rs:162](../../crates/crysirror-pasture/src/rules.rs#L162) |
| `d2d1-dwrite-factory` | Ported behaviour (size S) at 0x44e89 | Open | Native RVA 0x44e89 | [rules.rs:151](../../crates/crysirror-pasture/src/rules.rs#L151) |
| `d3d11-device-init` | Ported behaviour (size S) at 0x58c0 | Open | Native RVA 0x58c0 | [rules.rs:149](../../crates/crysirror-pasture/src/rules.rs#L149) |
| `dark-web-items` | Ported behaviour (size M) at 0x4ccc8 | Handled | — | [rules.rs:175](../../crates/crysirror-pasture/src/rules.rs#L175) |
| `day-progression-autosave-hud` | Ported behaviour (size M) at 0x24e33 | Handled | — | [rules.rs:165](../../crates/crysirror-pasture/src/rules.rs#L165) |
| `dialogue-sequencing` | Ported behaviour (size L) at 0x315a0 | Handled | — | [rules.rs:163](../../crates/crysirror-pasture/src/rules.rs#L163) |
| `examination-flow` | Ported behaviour (size L) at 0xed70 | Handled | — | [rules.rs:173](../../crates/crysirror-pasture/src/rules.rs#L173) |
| `fixed-width-wrapping` | Ported behaviour (size M) | Open | No code anchor; census row | [rules.rs:161](../../crates/crysirror-pasture/src/rules.rs#L161) |
| `gallery-unlock` | Ported behaviour (size S) at 0x76504 | Handled | — | [rules.rs:179](../../crates/crysirror-pasture/src/rules.rs#L179) |
| `hlsl-compile` | Ported behaviour (size S) at 0x5b40 | Open | Native RVA 0x5b40 | [rules.rs:150](../../crates/crysirror-pasture/src/rules.rs#L150) |
| `keyboard-polling` | Ported behaviour (size S) at 0x448a0 | Open | Native RVA 0x448a0 | [rules.rs:148](../../crates/crysirror-pasture/src/rules.rs#L148) |
| `outbreak-counters` | Ported behaviour (size M) at 0x47b82 | Handled | — | [rules.rs:176](../../crates/crysirror-pasture/src/rules.rs#L176) |
| `patient-records` | Ported behaviour (size L) at 0x27ce8 | Handled | — | [rules.rs:166](../../crates/crysirror-pasture/src/rules.rs#L166) |
| `probability-rolls` | Ported behaviour (size M) at 0x1240 | Handled | — | [rules.rs:177](../../crates/crysirror-pasture/src/rules.rs#L177) |
| `riff-wav-playback` | Ported behaviour (size S) at 0x6e60 | Open | Native RVA 0x6e60 | [rules.rs:156](../../crates/crysirror-pasture/src/rules.rs#L156) |
| `save-slot-blobs` | Ported behaviour (size M) at 0x24270 | Handled | — | [rules.rs:180](../../crates/crysirror-pasture/src/rules.rs#L180) |
| `shop-economy` | Ported behaviour (size M) at 0x19520 | Handled | — | [rules.rs:174](../../crates/crysirror-pasture/src/rules.rs#L174) |
| `tad-header-tokeniser` | Ported behaviour (size S) at 0x6240 | Open | Native RVA 0x6240 | [rules.rs:153](../../crates/crysirror-pasture/src/rules.rs#L153) |
| `tad-load-sites` | Ported behaviour (size M) at 0x5096c | Open | Native RVA 0x5096c | [rules.rs:155](../../crates/crysirror-pasture/src/rules.rs#L155) |
| `tad-segment-upload` | Ported behaviour (size S) at 0x64c0 | Open | Native RVA 0x64c0 | [rules.rs:154](../../crates/crysirror-pasture/src/rules.rs#L154) |
| `trust-screen` | Ported behaviour (size M) at 0x42c9f | Handled | — | [rules.rs:167](../../crates/crysirror-pasture/src/rules.rs#L167) |
| `utf16-string-pool` | Ported behaviour (size S) | Open | No code anchor; census row | [rules.rs:159](../../crates/crysirror-pasture/src/rules.rs#L159) |
| `window-class` | Ported behaviour (size S) at 0x44d50 | Open | Native RVA 0x44d50 | [rules.rs:146](../../crates/crysirror-pasture/src/rules.rs#L146) |
| `wm-timer-tick` | Ported behaviour (size S) at 0x44a610 | Open | Native RVA 0x44a610 | [rules.rs:147](../../crates/crysirror-pasture/src/rules.rs#L147) |
| `wsprintf-text-draw` | Ported behaviour (size S) at 0x24e33 | Open | Native RVA 0x24e33 | [rules.rs:160](../../crates/crysirror-pasture/src/rules.rs#L160) |

## Subselectors and conditional dispatch

Patterns retain their source namespace and guards. `_` is the fallback of that table. Boolean/optional results follow the function's return contract. Call-site names identify the implementation to inspect, including indirect service calls.

### Examination.rs / Step::from_code

```rust
fn from_code(code: u8) -> Result<Self>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `code` | `0` | Local state/value operations | Handled | [322](../../crates/crysirror-pasture/src/examination.rs#L322) |
| `code` | `1` | Local state/value operations | Handled | [323](../../crates/crysirror-pasture/src/examination.rs#L323) |
| `code` | `2..=4` | Step::Test, usize::from | Handled | [324](../../crates/crysirror-pasture/src/examination.rs#L324) |
| `code` | `other` | Local state/value operations | Unsupported: Unconditional rejection | [325](../../crates/crysirror-pasture/src/examination.rs#L325) |

### Game.rs / CommissionRow::action

```rust
fn action(self) -> CommissionAction
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `self.id` | `1..=5` | Local state/value operations | Handled | [1063](../../crates/crysirror-pasture/src/game.rs#L1063) |
| `self.id` | `6` | Local state/value operations | Handled | [1067](../../crates/crysirror-pasture/src/game.rs#L1067) |
| `self.id` | `_` | Local state/value operations | Handled | [1070](../../crates/crysirror-pasture/src/game.rs#L1070) |

### Game.rs / CommissionRow::new

```rust
fn new(id: u32, deadline: u32, fee: u32, segment: u32) -> Result<Self>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!(1..=7).contains(&id)` | Local state/value operations | Unsupported: Unconditional rejection | [1024](../../crates/crysirror-pasture/src/game.rs#L1024) |

### Rooms.rs / Assignments::clear

```rust
fn clear(&mut self, id: u32) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(at) = id.checked_sub(1).map(\|at\| at as usize) && let Some(entry) = self.by_commission.get_mut(at)` | Local state/value operations | Handled | [176](../../crates/crysirror-pasture/src/rooms.rs#L176) |

### Rooms.rs / LiveRoom::draw

```rust
fn draw(
        &self,
        scene: &mut Scene,
        host: &mut dyn HostServices,
        _table: &TextTable,
        _image: &[u8],
    ) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.cells[index].kind == 0` | Local state/value operations | Handled | [901](../../crates/crysirror-pasture/src/rooms.rs#L901) |

### Rooms.rs / LiveRoom::update

```rust
fn update(&mut self, pointer: &DataPointer) -> LiveUpdate
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `cell.kind == 0 \|\| !game::in_box(&Self::cell_box(index), pointer.x, pointer.y)` | Local state/value operations | Handled | [872](../../crates/crysirror-pasture/src/rooms.rs#L872) |

### Rules.rs / Stage::from_code

```rust
fn from_code(code: i32) -> Result<Self>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `code` | `0` | Local state/value operations | Handled | [2042](../../crates/crysirror-pasture/src/rules.rs#L2042) |
| `code` | `1` | Local state/value operations | Handled | [2043](../../crates/crysirror-pasture/src/rules.rs#L2043) |
| `code` | `2` | Local state/value operations | Handled | [2044](../../crates/crysirror-pasture/src/rules.rs#L2044) |
| `code` | `other` | Local state/value operations | Unsupported: Unconditional rejection | [2045](../../crates/crysirror-pasture/src/rules.rs#L2045) |

### Schedule.rs / SchedState::apply_stat

```rust
fn apply_stat(&mut self, kind: u32, slot: u32, delta: i32) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under kind=5 \| 6` | `kind == 5` | Local state/value operations | Handled | [930](../../crates/crysirror-pasture/src/schedule.rs#L930) |
| `condition; under kind=7 \| 8` | `kind == 7` | Local state/value operations | Handled | [950](../../crates/crysirror-pasture/src/schedule.rs#L950) |
| `kind` | `0` | self.funds.saturating_add | Handled | [917](../../crates/crysirror-pasture/src/schedule.rs#L917) |
| `kind` | `1` | self.week.saturating_add_signed | Handled | [918](../../crates/crysirror-pasture/src/schedule.rs#L918) |
| `kind` | `2` | self.research_points.saturating_add | Handled | [921](../../crates/crysirror-pasture/src/schedule.rs#L921) |
| `kind` | `3` | self.security.saturating_add | Handled | [927](../../crates/crysirror-pasture/src/schedule.rs#L927) |
| `kind` | `4` | self.outbreak.saturating_add | Handled | [928](../../crates/crysirror-pasture/src/schedule.rs#L928) |
| `kind` | `5 \| 6` | self.records.get_mut, self.rooms.get_mut | Handled | [929](../../crates/crysirror-pasture/src/schedule.rs#L929) |
| `kind` | `7 \| 8` | self.records.get_mut | Handled | [949](../../crates/crysirror-pasture/src/schedule.rs#L949) |
| `kind` | `9` | self.records.get_mut | Handled | [956](../../crates/crysirror-pasture/src/schedule.rs#L956) |
| `kind` | `_` | Local state/value operations | Empty handler: Original no-op status not established | [978](../../crates/crysirror-pasture/src/schedule.rs#L978) |

### Settings.rs / Settings::update

```rust
fn update(&mut self, input: &DataPointer, mode: SettingsMode) -> SettingsUpdate
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `button == 1 && mode != SettingsMode::Game` | Local state/value operations | Handled | [424](../../crates/crysirror-pasture/src/settings.rs#L424) |

### Story.rs / PageEffect::last_store

```rust
fn last_store(&self, addr: u32) -> Option<u32>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `*op` | `schedule::ResolvedOp::Store { addr: a, value, .. } if a == addr` | Local state/value operations | Handled | [1025](../../crates/crysirror-pasture/src/story.rs#L1025) |
| `*op` | `schedule::ResolvedOp::QuadStore { addr: base, words, .. } if addr >= base && addr < base + 16 && (addr - base) % 4 == 0` | Local state/value operations | Handled | [1026](../../crates/crysirror-pasture/src/story.rs#L1026) |
| `*op` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [1031](../../crates/crysirror-pasture/src/story.rs#L1031) |

### Story.rs / PageScheduler::execute_record_step

```rust
fn execute_record_step(
        &mut self,
        base_va: u32,
        image_base: u32,
        step_index: usize,
        kind: u32,
        args: [u32; 3],
        steps: &[PageStep],
        step_args: &[[u32; 3]],
    ) -> Result<StepControl>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `kind` | `2` | self.active_patient_tag_word, StepControl::Advance | Handled | [1932](../../crates/crysirror-pasture/src/story.rs#L1932) |
| `kind` | `3` | StepControl::Advance | Handled | [1954](../../crates/crysirror-pasture/src/story.rs#L1954) |
| `kind` | `4` | self.read_rdata_word, self.unlock_cg_if_valid, StepControl::Advance, self.sched.read_global | Handled | [1962](../../crates/crysirror-pasture/src/story.rs#L1962) |
| `kind` | `0x0a` | self.active_patient_tag_word, u32::try_from, self.read_rdata_word, self.sync_cg_lookup, self.unlock_cg_if_valid | Handled | [1999](../../crates/crysirror-pasture/src/story.rs#L1999) |
| `kind` | `0x0b` | self.unlock_cg_if_valid, StepControl::Advance | Handled | [2065](../../crates/crysirror-pasture/src/story.rs#L2065) |
| `kind` | `0x0c` | self.sched.write_global, self.sync_cg_lookup, self.unlock_cg_if_valid, self.active_patient_tag_word, self.read_rdata_word | Handled | [2098](../../crates/crysirror-pasture/src/story.rs#L2098) |
| `kind` | `0x0d` | self.unlock_cg_if_valid, self.sched.write_global, StepControl::Advance | Handled | [2463](../../crates/crysirror-pasture/src/story.rs#L2463) |
| `kind` | `0x10` | StepControl::Advance | Handled | [2484](../../crates/crysirror-pasture/src/story.rs#L2484) |
| `kind` | `KIND_EFFECT` | self.sync_cg_lookup, u32::try_from, self.read_rdata_word, self.script_obj.portrait_word.wrapping_add, self.unlock_cg_if_valid | Handled | [2495](../../crates/crysirror-pasture/src/story.rs#L2495) |
| `kind` | `0x14` | self.sched.write_global, self.unlock_cg_if_valid, StepControl::Advance | Handled | [2569](../../crates/crysirror-pasture/src/story.rs#L2569) |
| `kind` | `other` | Local state/value operations | Unsupported: Open: behaviour `{}` at RVA {:#x} has no handler for script record kind {other:#x} | [2663](../../crates/crysirror-pasture/src/story.rs#L2663) |

### Story.rs / ScriptPage::rebuild

```rust
fn rebuild(exe_bytes: &[u8], base_rva: u32) -> Result<Self>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under kind=KIND_SPEAKER` | `name != 0` | Local state/value operations | Handled | [716](../../crates/crysirror-pasture/src/story.rs#L716) |
