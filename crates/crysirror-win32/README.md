# CrySirror Win32

This Rust 2024 workspace crate supplies shared Win32 compatibility services in
**adopt** mode. RGSS is its first caller. Each script worker owns an Internet
object table and last-error slot. DLL lookup, HTTP handle lifetime, response
cursors and header queries are independent of the Ruby VM. The adapter owns
Ruby argument conversion and writable buffer checks. The player owns input,
windowing, storage and exact-origin HTTP grants.

## Source

- The built-in DLL and shim table in `src/dll.rs` adapts
  [retrowin32's DLL registry types](https://github.com/evmar/retrowin32/blob/7c9243072755da54054bcaa9e1351371af638ded/win32/system/src/dll.rs)
  and [WinINet export table](https://github.com/evmar/retrowin32/blob/7c9243072755da54054bcaa9e1351371af638ded/win32/dll/wininet/src/builtin.rs).
  Each entry describes a reviewed guest binding. RGSS looks up an export by
  ANSI name and checks its argument and return forms.
- The HTTP object kinds, parent validation and failure-to-last-error mechanism in
  `src/wininet.rs` adapt [MWEMU's Windows HTTP implementation](https://github.com/mwemuorg/mwemu/blob/4f711ac4bb8993fda8b8b3c644b6c4dcf3382604/crates/libmwemu/src/api/windows/libraries/http.rs).
  CrySirror supplies the transport, reads, queries, resource limits and cleanup.
  The [retrowin32 license](licenses/retrowin32-Apache-2.0.txt) and
  [MWEMU license](licenses/mwemu-Apache-2.0.txt) accompany these adaptations.

## Current surface

The registry has 1572 exports. Every one of retrowin32’s 663 non-test shims is classified: 584 are registered exports, 75 are COM interface methods (`com-method`: vtable slots that Windows does not export by name, see [com-vtables.tsv](com-vtables.tsv)) and 4 are retrowin32's own thread entry points (`upstream-internal`). The other registered exports are local: USER32 is registered in full (every export of the MinGW import library), plus the DirectSound, DirectDraw and DirectInput creation exports and companions such as ReleaseMutex. The [inventory](exports.tsv) records upstream wrapper names, raw PE symbols and ordinals, RVAs, x86 return stack cleanup, argument offsets and local binding signatures. Its registration column tracks names; behavior evidence is kept separately. Previously supported USER32 calls
continue to use RGSS's existing host services. Six synchronous ANSI WinINet
functions and `GetLastError` are available through the RGSS bridge.
`InternetOpenA` accepts direct and default access without explicit proxies.
`InternetConnectA` reserves an HTTP connection handle.
`InternetOpenUrlA` issues a GET on a session, using the player's existing
`play --allow-http-origin ORIGIN` transport capability. Without a matching
grant the call returns zero and sets error 5. Hosts with no HTTP service
return error 50. Session shutdown releases dependent handles.
`HttpQueryInfoA` supports content length, content type and status, including
buffer-size queries and numeric conversion. `InternetReadFile` copies binary
data into the caller's buffer and reports the byte count, including zero at EOF.

This profile covers script-level imports. PE loading, guest CPU execution,
WinHTTP, wide-character WinINet exports, proxy settings, asynchronous WinINet callbacks
and the HttpOpenRequest/HttpSendRequest family are outside its coverage.

The kernel and user libraries also expose signed RECT operations, UTC and local
FILETIME conversion, DOS timestamps, millisecond uptime, a 10 MHz performance
counter, thread-local storage, interlocked LONG increment/decrement, MulDiv,
ANSI and UTF-16 string lengths and SetLastError. Millisecond uptime starts
at guest worker creation. The counter and both tick APIs share that monotonic
clock. System and local time read the wall clock. The current RGSS execution
path owns one worker per VM. The worker performs each interlocked read/modify/write without yielding;
the operand can be a writable Ruby buffer or a guest address. Win32 TLS indices belong to a guest
process and values are keyed by guest thread.

RECT semantics adapt the pinned [retrowin32 USER32 rectangle module](https://github.com/evmar/retrowin32/blob/7c9243072755da54054bcaa9e1351371af638ded/win32/dll/user32/src/rect.rs).
The UTC epoch, exclusive rectangle edges, TLS last-error clearing and
current-bias local conversion follow Microsoft's
[FILETIME](https://learn.microsoft.com/en-us/windows/win32/api/timezoneapi/nf-timezoneapi-filetimetosystemtime),
[PtInRect](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-ptinrect),
[TlsGetValue](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-tlsgetvalue)
and [LocalFileTimeToFileTime](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-localfiletimetofiletime)
contracts.

## ADVAPI32 registry

The ten upstream registry imports share one guest registry. Keys and individual
values persist in the game's save capability. Volatile keys belong to the
worker session. The Japanese RGSS profile translates ANSI string values and
names using CP932 and accepts UTF-16LE for wide imports. Registry calls return
their own status. Persistent saves, value sizes, short buffers, merged class
keys, and access rights have two-process player fixtures.

The current profile has a single user and a single 32-bit registry view.
Performance providers, custom security descriptors, symbolic links, backup
privileges and inherited process handles remain unsupported. The key and value
lookup is case-insensitive. The guest maps its sole user to HKU\.Default.
Class lookup follows the documented [HKCR merge](https://learn.microsoft.com/en-us/windows/win32/sysinfo/merged-view-of-hkey-classes-root).

## KERNEL32 code-page metadata

The Japanese RGSS guest uses code page 932 for ANSI and OEM calls. The six
metadata and lead-byte functions use the same table. The legacy page metadata
was checked against the 68 binary headers in [Wine 10.0 NLS](https://github.com/wine-mirror/wine/tree/wine-10.0/nls).
UTF-7 and UTF-8 have separate metadata. Numeric validity refers to this
guest's installed tables. String conversion imports are tracked separately in
the inventory. The upstream wrapper for IsDBCSLeadByteEx reversed the parameters.
Guest scripts use Microsoft's [CodePage, TestChar ABI](https://learn.microsoft.com/en-us/windows/win32/api/winnls/nf-winnls-isdbcsleadbyteex).

The [behavior table](behavior.tsv) locates service methods, caller paths and
observable assertions for the registered exports. Earlier families have
dated fixture and original-game results.

## Private virtual memory and CRT pointers

Each RGSS worker owns an independent x86 private address space. The allocator
reserves at 64 KiB granularity and commits 4 KiB pages. Each virtual page costs
two bytes of protection metadata. Its data backing is allocated on first
nonzero write and released on decommit, region release or worker teardown.
The guest range fits below 2 GiB. A reservation does not allocate a native
mapping or an executable host address.

VirtualQuery exposes the x86 28-byte MEMORY_BASIC_INFORMATION layout.
VirtualProtect and both pointer probes use the same committed-page state.
Guard faults clear the guard on the first access. The byte-oriented UCRT and
VCRuntime exports use this same storage, including for unaligned transfers
across page boundaries. Ruby-owned buffers also work as sources or outputs.
Declare a discarded return for writes to a Ruby-owned destination. Integer
pointer returns identify guest addresses.

The current adapter reports CRT memory faults through the script error path.
The existing rectangle, time, counter, CPINFO, interlocked and string-length imports also accept guest addresses.
Guest CPU execution, guest SEH delivery, mapped sections, special reservation
flags and hardware cache policy are outside this private-page
profile. The [native x86 reference fixture](tests/reference/private_pages.c)
checks observable effects against a Windows installation with both CRT DLLs.

VirtualLock gives each pinned 4 KiB guest page its own non-executable host
mapping. Reads and writes use that mapping until unlock, decommit, release or
teardown. The desktop host wires it into physical RAM. The per-worker limit is
256 guest pages (1 MiB of guest data); larger host pages and host lock quotas
can reduce the available count. Repeated locks preserve one lock per page.
Hosts without anonymous page wiring return ERROR_NOT_SUPPORTED.

## Generic guest-call route

Exports added from 2026-12-07 are listed in `dll.rs`'s `EXTENDED` table and
reach RGSS through one `win32_call` bridge operation. Win32API only marshals
words, so every export (in both tables) accepts any spelling of the right
arity: `i`, `l`, `n` and `p` are interchangeable, because a pointer argument
may be a Ruby buffer or a guest address. Integer, void and pointer result
forms are accepted; a `p` result returns text only for exports that return a
string pointer (`GetCommandLineA/W`, `lstrcpy*`).

Visual C++ runtime names (`crtdll`, `msvcrt`, `msvcr70`..`msvcr120`, `vcruntime*`,
`ucrtbase`, `api-ms-win-crt-*`) bind to the one built-in CRT, and
`kernelbase`/`api-ms-win-core-*` to KERNEL32/NTDLL (`dll::import_targets`).
Decorated C++ operators and `__CxxFrameHandler3` map to their built-in
exports (`dll::canonical_export`).

## Code pages, locales and collation

`nls/codepages.bin` packs the 67 non-CP932 code pages of the guest into shared
256-entry UTF-16 pages (1.1 MB). `tools/codepage_tables.py` generates it from
Wine 10.0's `nls/c_*.nls` files, which Wine builds from the Unicode
Consortium's Microsoft vendor and WindowsBestFit mappings; `--check` verifies
the shipped file. CP932 keeps its own tables. UTF-7, UTF-8 and the symbol
page are algorithmic. Default-character, best-fit and invalid-character
decisions follow Wine 10.0 `kernelbase/locale.c`, read as a reference.

The installed locales are ja-JP (user, system, thread and UI default), en-US
and the invariant locale. `nls/collate.rs` implements a multi-level order
(primary, diacritic, lowercase-first case, kana type and width, then the
word-sort weights of hyphen and apostrophe) and sort keys whose byte order
matches it. It follows the documented flag contracts; it is not a copy of the
Windows sort tables, and exact orders between symbol classes can differ.
Character types derive from Unicode general categories and bidi classes.

## Process, modules, synchronization and messages

The guest process is `C:\Game.exe` at 0x400000, with stable process and
thread identifiers. Built-in DLLs have image handles and reference counts;
`GetProcAddress` returns a trap address in the module region (0x10000000,
1 MiB per DLL). The embedding runtime runs guest code on `crysirror-x86` and
dispatches a call to a trap address to the same implementation a Win32API
call reaches. Guest threads, callbacks, window procedures, SEH and C++
exception frames, and COM vtable methods run there (RGSS: see the RGSS
README). Host processes are not created. Unhandled guest exceptions and
`ExitProcess` end the script.

Critical sections, SRW locks, INIT_ONCE and SLIST headers are guest-memory
records with Vista+ field encodings. Mutexes and semaphores share the named
object namespace and wait table with events. Guest threads are scheduled
cooperatively; a main-thread wait that can never be satisfied ends the
script instead of hanging the worker.

## Game DLLs

`loader.rs` maps a PE32 i386 image as data: section layout, base relocations
(HIGHLOW, HIGH, LOW), import descriptors, exports with forwarders, and
implicit TLS (template, index slot, callbacks). It never executes anything.
`Process` records mapped game DLLs (`NativeModule`: guest path, refcount,
entry point, exports, TLS, dependencies, load order), so GetModuleHandle,
GetProcAddress (names, ordinals and forwarders), GetModuleFileName and
GetModuleHandleEx(FROM_ADDRESS) cover them.

Search order: built-in system DLLs (standing for System32 and KnownDLLs),
then the game folder. Imports of a system DLL bind per symbol to the
built-in implementations; a symbol none provides binds to a trap in the last
module slot (`unresolved_thunk`) that reads as zero data and fails visibly,
naming the DLL and symbol, when called. A missing game DLL or game DLL export
fails the load with 126/127 as on Windows. An image without
IMAGE_FILE_RELOCS_STRIPPED and without a relocation directory loads at any
base. `LoadLibraryEx` flags: DONT_RESOLVE_DLL_REFERENCES (0x1) maps the image
without imports, DllMain or TLS; LOAD_LIBRARY_AS_DATAFILE (0x2) and
AS_DATAFILE_EXCLUSIVE (0x40) map it as data and return the handle with bit 0
set; AS_IMAGE_RESOURCE (0x20) returns it with bit 1 set. Resource functions
accept these handles; GetProcAddress does not. FreeLibrary counts references,
runs DllMain(PROCESS_DETACH) and unmaps dependencies; ExitProcess detaches the
loaded DLLs in reverse order and TerminateProcess does not.
DisableThreadLibraryCalls stops THREAD_ATTACH/DETACH for a module. CRT and
API-set names bind to the built-in libraries (`dll::import_targets`): crtdll,
msvcrt, msvcr*, vcruntime* and ucrtbase/api-ms-win-crt-* to ucrtbase and
vcruntime140; kernelbase and api-ms-win-core-* to kernel32 and ntdll.

FormatMessage expands inserts, printf formats, escapes and width control. The
system message table holds US English text for the codes this crate reports;
the guest has no Japanese message resources. `pe.rs` reads resource
directories, message tables and VS_VERSIONINFO from Game.exe and guest files
as bounded data.

## Name-level file operations

Only private (saved) entries can be deleted or renamed; original game files
report access denied. Attribute and time overrides persist in the save
capability under `Win32Files-v1`, which is hidden from guest listings, as is
the registry's `Win32Registry-v1`. Byte-range locks are enforced against other
handles' transfers. Anonymous pipes work through ReadFile, WriteFile and
CloseHandle; file-mapping objects have no views in this profile.

## USER32 and GDI32

`user32.rs` keeps classes, windows, the thread message queue, timers, menus
and focus. HWND 1 is the RGSS Player window: its client size and origin follow
the host window, and title, size, position, visibility, minimize, decoration,
cursor and pointer changes are sent as shared UI commands. MessageBox uses the
shared modal dialog and blocks the game thread until a button is chosen.
Guest window, dialog, hook and timer procedures run on the guest CPU
(`crysirror-x86`). Windows keep a z-order: a new or activated window goes to
the top of its siblings, owned windows stay above their owner, WS_EX_TOPMOST
windows above the rest, and SetWindowPos places a window after
HWND_TOP/BOTTOM/TOPMOST/NOTOPMOST or a sibling. GetWindow, GetTopWindow,
EnumWindows, EnumChildWindows, EnumThreadWindows, WindowFromPoint,
ChildWindowFromPoint(Ex), IsChild and GetAncestor follow it, and moving a
window moves its children. Keyboard and mouse
messages are generated from frame-synchronized host input with KBDJPN scan
codes. System metrics and colors are Windows 10 defaults at 96 DPI.

Every USER32 export is bound. Beyond windows and messages (`user_ext.rs`,
`user_draw.rs`, `controls.rs`, `dde.rs` in the RGSS bridge, state in
`user32/extra.rs`):

- Window properties, words, regions (SetWindowRgn: hit testing and the
  presented shape follow the region) and layered windows (color key,
  constant alpha, UpdateLayeredWindow per-pixel alpha; a layered window shows
  nothing until one of them is set). Deferred positioning, cascade/tile,
  placement, flashing and display affinity are recorded and applied.
- The standard controls have their window procedures: Button (check states,
  BM_CLICK), Edit (selection, replace, undo, lines, limits, margins,
  cut/copy/paste through the clipboard; positions in UTF-16 units for Unicode
  windows and CP932 bytes for ANSI ones), Static images, ListBox (sorted,
  multiple selection, item data, LB_DIR), ComboBox (with the edit text),
  ScrollBar and MDIClient (WM_MDI* creation, activation, maximize, tiling;
  DefFrameProc/DefMDIChildProc).
- Dialogs: modeless CreateDialog[Indirect]Param shown through the shared UI,
  IsDialogMessage keyboard navigation, DefDlgProc, DWLP_DLGPROC, dialog
  units, tab and group order, DlgDirList over the save scope.
- Scroll bars (SCROLLINFO, visibility, arrows, SCROLLBARINFO), the caret,
  menus (MENUITEMINFO, insert/modify/remove, default and radio items, menu
  info and bar geometry; TrackPopupMenu as a shared chooser), accelerator
  tables, hot keys (WM_HOTKEY), WinEvent hooks, raw input (WM_INPUT with
  RAWKEYBOARD/RAWMOUSE), keyboard translation both ways (ToUnicode,
  VkKeyScan) and the mouse as pointer 1 (EnableMouseInPointer).
- The guest's own clipboard: formats, synthesized text conversions, delayed
  rendering, viewers and listeners. The host clipboard is not shared.
- Display: modes up to the host display at 8/16/32 bpp; ChangeDisplaySettings
  changes what the guest measures and posts WM_DISPLAYCHANGE without resizing
  the host window. One adapter, monitor and display path; one 96-DPI monitor
  for every DPI interface.
- WinSta0\Default is the interactive desktop; further desktops and window
  stations can be created and enumerated but not shown.
- DDEML runs between instances of the guest process (initiation filtering,
  CBF_ filters, request/poke/execute/advise transactions, data and string
  handles). There is no other DDE application.
- Drawing: classic 3-D edges, frame controls (glyphs as vector marks, since
  the system's glyph bitmaps are not shipped), captions, DrawState/GrayString,
  tabbed text, DrawTextEx, ScrollDC/ScrollWindowEx; icons and cursors as RGBA
  images from bitmaps, resources and files. System icons are not shipped and
  draw nothing.

Interfaces only the Windows session processes may call (CSRSS, winlogon, DWM,
the shell, RIM and magnification) fail with ERROR_ACCESS_DENIED; obsolete
Windows 3.1 IME calls and loader-internal entry points fail with
ERROR_CALL_NOT_IMPLEMENTED; touch hit-testing and touch/pen/HID injection fail
with ERROR_NOT_SUPPORTED. Shutdown and restart need a privilege the process
does not hold; logoff ends the game; LockWorkStation fails with
ERROR_NOT_SUPPORTED. Layered-window translucency is blended by the shared
renderer, which blends in linear light; Windows blends layered windows in
gamma space, so mid-alpha colors differ (for example 50% blue over
(10, 200, 30) gives (5, 146, 189) here and about (5, 100, 143) on Windows).

`gdi.rs` provides typed GDI handles, device contexts, palettes, pens, brushes,
fonts, bitmaps and regions. Regions (`gdi/region.rs`) are Y-X banded
rectangle lists as RGNDATA exposes them: rectangles, ellipses, round
rectangles and ALTERNATE/WINDING polygons, CombineRgn, offsets, hit tests and
RGNDATA round trips. A DC's clip region (SelectClipRgn, ExtSelectClipRgn,
IntersectClipRect, ExcludeClipRect, OffsetClipRgn) limits every drawing call
on it. DIB-section bits live in guest memory, so scripts can read
and write them directly. Raster operations evaluate the full ROP3/ROP2 tables
over 24-bit RGB, including monochrome conversions. Text resolves LOGFONT faces
through the host font library and composes anti-aliased coverage. Window and
screen DCs draw into per-window surfaces. In the RGSS adapter the pixels an
operation changes on a visible window or the screen are shown over the game
window until the next RGSS frame covers them, and after each RGSS frame the
main window's and the screen's surfaces hold that frame, so reading the
screen returns what is shown.

## WINMM, CRT, BASS and DirectX

`winmm.rs` implements the MCI command-string language and device table,
wave-out queues, multimedia timers, joystick records and one mixer. Playback
uses host audio channels: game files stream from the asset mount and files the
guest wrote are played from memory. Wave-out buffers play in order and become
WHDR_DONE with window, event, thread or CALLBACK_FUNCTION notifications.
MIDI output is one internal General MIDI synthesizer device
(`midiOutGetNumDevs` = 1, also MIDI_MAPPER) over the shared live-MIDI audio
channel: midiOutShortMsg, midiOutLongMsg (system exclusive), volume, reset
(all notes off and controllers reset per channel) and MOM_OPEN/DONE/CLOSE
notifications. midiStream devices schedule MIDIEVENT buffers in PPQN or SMPTE
time division with tempo events, MEVT_F_CALLBACK and position queries
(TIME_MS, TIME_TICKS, TIME_MIDI); WINMM advances them every frame and inside
Sleep and waits. There are no MIDI input devices (`midiInGetNumDevs` = 0).
Without a configured SoundFont the device opens, but its audio channel's
preparation fails visibly (the channel reports Failed) and nothing plays. Joysticks
read host controller samples.

The CRT exports provide argc/argv, the narrow environment, the x87 control
word, the MSVC `rand` generator, `time` and a CRT `sprintf` (a double takes two
argument slots). A GUI process has no stdout. Exit handlers and initializer
tables run as guest code. `_except_handler3`, `__CxxFrameHandler`,
`_CxxThrowException`, `RtlUnwind` and `_EH_prolog` are native handlers of
guest frames; called from a script they end it. Math functions return their
x87 result in ST0 to guest callers (a Win32API caller receives 0).
BASS reports initialization state and has no tracker-module decoder. The
DirectX creation exports build guest COM objects whose vtable methods trap
to host implementations (DirectDraw surfaces, DirectSound buffers,
DirectInput devices); unimplemented DirectDraw methods return DDERR_UNSUPPORTED.
DirectInput 3 to 8 (`dinput.rs`; DirectInputCreateA/W/Ex, DirectInput8Create,
the dinput8 class factory and CoCreateInstance of CLSID_DirectInput[8])
provides the system keyboard and mouse and the host controllers as devices
in ANSI and Unicode interfaces (IDirectInput/2/7/8, IDirectInputDevice/2/7/8;
vtables in `com-local.tsv`, checked against the MinGW headers). SetDataFormat
matches DIDATAFORMAT entries to device objects by GUID, type and instance
(unmatched optional entries read as zero, POVs as centered);
GetDeviceState, buffered GetDeviceData (DI_BUFFEROVERFLOW, DIGDD_PEEK, 20-byte
DirectInput 8 records with uAppData), Poll, event notification, axis ranges,
dead zones, saturation and axis mode, object and device enumeration, and
DirectInput 8 action maps (DIKEYBOARD_*, DIMOUSE_* and genre or "any" axes,
buttons and POVs mapped to controller objects; SetActionMap data formats;
EnumDevicesBySemantics). Version checks return DIERR_OLDDIRECTINPUTVERSION or
DIERR_BETADIRECTINPUTVERSION. State is sampled when the guest reads it, so
several changes between two reads are one buffered event. The host has no
force-feedback output or wheel delta: devices have no DIDC_FORCEFEEDBACK,
CreateEffect returns DIERR_UNSUPPORTED, the mouse Z axis stays 0, and the
control panel and ConfigureDevices are unavailable (DIERR_UNSUPPORTED).
DirectDraw primary surfaces are presented: in windowed mode the primary is the
desktop, holding the RGSS frame under the game window after each frame, and
the pixels Blt, BltFast, Lock/Unlock and GetDC/ReleaseDC change there are
shown over the game window (under other windows when its clipper is the game
window, above every window without a clipper); in exclusive full-screen mode
the whole primary is shown scaled to the window, and an 8-bit primary follows
its palette, so SetEntries animates it. Surfaces take the requested pixel
format: palette, RGB masks (555, 565, 24/32-bit) or the YUY2/UYVY FourCC
codes, which Blt converts to RGB (BT.601). Overlays (DDSCAPS_OVERLAY) are
shown with UpdateOverlay above the display, scaled to their destination
rectangle, with destination (DDCKEY_DESTOVERLAY) and source color keys,
SetOverlayPosition and overlay z-order, and stay up across RGSS frames.
DirectDrawEnumerate[Ex]A/W report the primary display driver. Flip and WaitForVerticalBlank present a frame,
as do Sleep and message waits with unshown changes, so a DLL running its own
loop is displayed without returning to the script. DirectSound (`dsound.rs`) provides IDirectSound/IDirectSound8,
IDirectSoundBuffer/8, IDirectSound3DBuffer, IDirectSound3DListener,
IDirectSoundNotify, IDirectSoundCapture, IDirectSoundCaptureBuffer/8 and
IDirectSoundFullDuplex; their vtables beyond the pinned upstream are in
`com-local.tsv`, checked against the MinGW headers. Secondary buffers play as
writable PCM rings: bytes written through Lock/Unlock while a buffer plays
reach its voice, Stop keeps the play cursor, SetCurrentPosition, frequency,
volume and pan apply to the playing voice, and the write cursor runs 441
frames ahead of the play cursor. Set* calls need the matching DSBCAPS_CTRL*
flag (DSERR_CONTROLUNAVAIL otherwise). 3D buffers render to stereo with the
listener's distance, rolloff, cone and Doppler laws (the
DS3DALG_NO_VIRTUALIZATION model) with immediate and deferred settings;
DirectSound 8 3D buffers must be mono and cannot pan. Notification events fire
as the play or capture cursor passes their offsets, and DSBPN_OFFSETSTOP on
stop. Effects (DSBCAPS_CTRLFX, capture FX) report DSERR_FXUNAVAILABLE.
Capture uses the audio input the host owner granted (desktop:
`--allow-audio-capture` for the default input device, `--audio-capture-file`
for a file); without a grant there is no capture device (DSERR_NODRIVER, no
enumerated capture drivers). GetDeviceID maps the DSDEVID_* defaults to the
single playback and capture devices.

Integer results are signed for every result form, as Ruby's Win32API returns
them (Ruby 1.8 converts the return register with `INT2NUM`; 1.9 maps `L`, `N`
and `I` to signed C types): INVALID_HANDLE_VALUE is -1. The RGSS `Win32API`
class applies this once for all families.

## Reproduce

```sh
cargo test --release --locked -p crysirror-win32
cargo build --release --locked -p crysirror-desktop --bin crysirror
python3 crates/crysirror-rgss/tests/fixtures/wininet_replay.py target/release/crysirror
python3 -B crates/crysirror-rgss/tests/fixtures/win32_system_replay.py target/release/crysirror
python3 -B crates/crysirror-rgss/tests/fixtures/win32_registry_replay.py target/release/crysirror
python3 -B crates/crysirror-rgss/tests/fixtures/win32_nls_replay.py target/release/crysirror
python3 -B crates/crysirror-rgss/tests/fixtures/win32_memory_replay.py target/release/crysirror
for p in locale kernel user winmm crt guest native; do python3 -B crates/crysirror-rgss/tests/fixtures/win32_memory_replay.py target/release/crysirror --probe $p; done
python3 -B crates/crysirror-rgss/tests/fixtures/win32_memory_replay.py target/release/crysirror --probe resource --game-exe /path/to/local/Game.exe
python3 -B crates/crysirror-rgss/tests/fixtures/dx_replay.py target/release/crysirror
python3 -B crates/crysirror-rgss/tests/fixtures/ui_replay.py target/release/crysirror
python3 -B crates/crysirror-win32/tools/codepage_tables.py --check /path/to/wine-10.0/nls
python3 crates/crysirror-win32/tools/inventory.py --check target/win32-validation/retrowin32-source.tar.gz
python3 crates/crysirror-win32/tools/inventory.py target/win32-validation/retrowin32-source.tar.gz --check --verify-i686-cc i686-w64-mingw32-gcc
```

The replay generates XP, VX and Ace projects, launches each with and without a
grant, checks guest buffers and error codes, and verifies which requests reached
a loopback server.

`CRYSIRROR_GUEST_TRACE=1` (with `RUST_LOG=crysirror_rgss::guest=info`) logs
each guest import call and guest fault with the CPU registers.
`crates/crysirror-rgss/tests/fixtures/native/build.sh` regenerates the
fixture DLLs used by `--probe native`, `tests/loader.rs`, `dx_replay.py` and
`ui_replay.py` (clang, lld-link and the LLVM tools; no SDK).

## Guest heaps and movable handles

Each guest VM owns a process heap and can create private heaps. Eight-byte
aligned allocations use the same virtual address space as the CRT byte
functions. Fixed-capacity heaps report exhaustion. Reallocation preserves the
old block on failure, including in-place-only requests. HeapWalk emits the
28-byte x86 entry. Compaction can return committed pages to a reservation.
The heap-generated out-of-memory exception surfaces at the RGSS bridge;
executing a native structured exception handler requires a guest CPU path.

Global and local objects share the process heap. A movable object's handle
survives growth, discard and reallocation. Locks, owner lookup and shared
handle information are visible to the caller. Handle metadata and page
ownership are scoped to one worker. Tests use the public script bridge and
inspect the bytes through the CRT and Win32 calls.

## Win32 string and shell path calls

The four copy/append imports accept both guest addresses and RGSS buffers.
ANSI operations preserve the byte representation. The W copy preserves native
UTF-16 code units. The signed lstrcpynA count follows Win32's effective 32-bit
unsigned count. A P return copies a NUL-terminated byte string into Ruby. An
L return uses the destination guest address; Ruby-managed buffers currently
support P and V returns. Exposing the long-lived address of a Ruby string
would require shared backing with its object lifetime.

PathRemoveFileSpecA mutates the original ANSI path. Its logic distinguishes
a CP932 trail byte from a backslash and handles drive, UNC and device prefix
rules. It performs no filesystem I/O. The validation fixture can compare the
ANSI path results with Wine 10's kernelbase path test table.

The [pinned COM vtables](com-vtables.tsv) record interface member slots,
forwarded targets and upstream trap entries. The generator resolves each
pointer from the actual PE vtable and checks it against the pinned source.
Its optional `--verify-i686-cc i686-w64-mingw32-gcc` check compares each slot
against independent DirectX C declarations. These tables document guest ABI;
COM execution and behavior require runtime verification.

## Process and CRT environments

A worker starts with a private LOCALAPPDATA location. RGSS ENV and the Win32
set/get calls share a case-insensitive UTF-16 store. Ruby assignments preserve
their original bytes for the Ruby caller. Win32 A calls and the narrow
environment block use the Japanese guest's Windows code page 932. W calls
preserve UTF-16 code units. Each returned Win32 block has an independent
lifetime in the guest process heap.

The first resolved UCRT import attaches the dynamic CRT and copies the current
environment. The guest can follow or change the actual 32-bit pointers from
`__p__environ`. Each narrow entry has its own guest allocation. Drive settings
are omitted. The initial array survives reassignment of the current pointer.
See the [UCRT initialization source](https://github.com/huangqinjin/ucrt/blob/master/internal/initialization.cpp)
and [environment construction](https://github.com/huangqinjin/ucrt/blob/master/env/environment_initialization.cpp).

The packed conversion pages derive from
[Microsoft's WindowsBestFit 932 data](https://www.unicode.org/Public/MAPPINGS/VENDORS/MICSFT/WindowsBestFit/bestfit932.txt)
under the [Unicode data license](licenses/Unicode-3.0.txt). To reproduce the
table check against an independent Wine 10.0 c_932.nls:

```sh
python3 -B crates/crysirror-win32/tools/cp932_tables.py   --check --reference-nls /path/to/c_932.nls /path/to/bestfit932.txt
python3 -B crates/crysirror-rgss/tests/fixtures/win32_memory_replay.py   target/release/crysirror --probe environment
```

## Ordinary disk file handles

The disk service resolves existing files inside the guest's save and asset
roots. The RGSS profile starts in the game root of drive C. Legacy ANSI opens
accept read, write and read/write access. Sharing is checked in both directions
against live opens. Reads use bounded positioned transfers and preserve each
handle's own cursor. Guest buffers can straddle virtual pages. SetFilePointer
and GetFileSize carry the high DWORD. SetEndOfFile publishes changed bytes to
private save storage atomically; open CrySirror handles see the updated file.
Private writes currently have the RGSS 32 MiB transaction limit. Synchronous
CreateFileA/W accept five creation dispositions, generic read/write, individual
data/append and basic attribute access, default security, and ordinary,
random- or sequential-access flags. Create-new is exclusive at the filesystem
provider. Missing directories fail. The private save root can mirror existing
asset directories. CloseHandle releases both disk and kernel event handles.

ReadFile/WriteFile support current and explicit 64-bit positions on these
synchronous handles. The x86 OVERLAPPED carries a completion status, byte
count and optional guest event. FlushFileBuffers synchronizes published save
files through scoped storage. NtReadFile shares the disk read path, returns
NTSTATUS and fills the x86 IO_STATUS_BLOCK without changing Win32 last error.
Asynchronous handles, guest APC delivery, non-default security, general device
and pipe I/O, and sharing enforcement across guest processes still need work.

The [Windows reference executable](tests/reference/files.c) exercises the same
file-handle sequence. The [player fixture](../crysirror-rgss/tests/fixtures/win32_files_probe.rb)
also checks the save overlay against Ruby File and the unmodified installation.

## Kernel events and waiting

Named opens share state while each handle owns a separate reference. Manual
reset releases all eligible waiters, auto reset consumes a signal for one,
and a pulse only releases eligible waits registered at that moment. Wait-any
selects the lowest ready index. Wait-all consumes no auto-reset signals
until its entire set is ready. The guest worker yields to the host scheduler
during timed and infinite waits. This path currently supports waits on event
objects. Thread, process, mutex and general file-object waits are outstanding.

See the [native event fixture](tests/reference/events.c) and the
[RGSS completion and wait probe](../crysirror-rgss/tests/fixtures/win32_events_probe.rb).


## Windows profiles

The eight pinned kernel32 profile entry points use the private file namespace
and the same application registry as RegSetValueEx. File-backed profiles
support CP932 and BOM-tagged UTF-16LE, UTF-16BE and UTF-8. Key/section lists,
integer conversion, caller-owned WCHAR buffers, updates and deletion all use
the same document. Writes replace the private file atomically. Open Win32 file
handles observe its new contents. Bare filenames resolve below the guest
Windows directory. RGSS retains its historical bare Game.ini game-root alias.

Named mappings support section values, per-key entries and defaults under the
guest HKLM IniFileMapping tree. USR and SYS address the guest registry. An @
prefix disables file fallback; ! writes through to the file and restores the
old registry value if the file update fails. Registry-backed enumeration,
deleting whole mapped sections, # logon initialization, and a prepopulated
Windows system hive remain outside this profile. Registered-name counts
include these explicitly scoped functions.

## DOS directories and path resolution

The guest starts at `C:\`. Each worker has its own current directory. Relative
Win32 opens, explicitly relative INI files and Ruby File operations share it.
A bare RGSS `Game.ini` addresses the game root. Other bare profile filenames
address the private Windows directory. Directory creation and removal write
only to the client's save storage. Original asset directories are protected.
The mounted profile has one fixed drive and virtual Windows and System32
directories. Full path expansion is lexical, including for unmounted DOS drives
and UNC names. ANSI uses CP932 and wide paths use UTF-16 code units. Requesting
a filename address requires guest-addressable output storage when a filename
exists. Non-null creation security descriptors do not have a host ACL mapping.
