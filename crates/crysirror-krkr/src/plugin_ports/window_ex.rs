// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
// Behaviour notes: the plugin trait/catalog wrapper is replaced by `install`;
// host logging goes to the adapter log; getCursorPos reads CrySirror's logical
// input snapshot.
//! windowEx.dll — wtnbgo's Win32 window extension for the engine's shell
//! objects, ported member by member.
//!
//! CrySirror profile: `System.getCursorPos` reads the current client-owned
//! engine InputFrame and maps it into the virtual window used by getClientRect.
//! It does not query the OS desktop. The upstream notes below describing that
//! getter as unavailable are superseded for this virtual-window profile;
//! setCursorPos still reports failure because no cursor-warp service is mapped.
//!
//! # Reference
//!
//! Two copies of the plugin exist in the reference trees:
//!
//! * `krkrz/src/plugins/win32/windowEx/main.cpp` (2 094 lines) is a frozen
//!   2013 import (`f74bf363`, "吉里吉里2プラグインをそのまま追加").
//! * `krkr2/.../win32/windowEx/main.cpp` (2 164 lines) kept being revised;
//!   its last change is 2016-04-03 and it is the **superset**: it adds
//!   `maximizeBox`, `minimizeBox`, `disableMove`, `resetExSystemMenu`, the
//!   `WM_QUERYOPEN` event and switches `_loadExternalIcon` to
//!   `TVPGetLocallyAccessibleName` (`main.cpp:100-111`).
//!
//! This port follows the krkr2 copy; a citation without a tree prefix is a
//! line of that `main.cpp`, while engine-internal files are cited from the
//! krkrz tree (`krkrz/src/core/…`) that this engine's own comments use. All
//! sources are Shift-JIS.
//!
//! # What the reference is
//!
//! NCB (`ncbind.hpp`) binds six surfaces onto objects that already exist:
//! `Window` and `MenuItem` (attach-class), `Pad` (attach-class),
//! `Debug.console` (attach-function), `System` and `Scripts`
//! (attach-function). `WindowEx` also installs a native message receiver
//! (`main.cpp:617-630`) so that the Win32 message procedure's non-client
//! events reach TJS as `onMinimize`…`onWindowsMessageHook`
//! (`main.cpp:8-32`).
//!
//! # What this port covers
//!
//! Working, with the reference's names, argument contracts and error
//! behaviour:
//!
//! * the 24 `Window.ncht*` and 10 `MenuItem.bi*` constants;
//! * `Window._Notifications` — the lazily built `WM_*` name/number table
//!   (`main.cpp:726-805`) and the two lookups `getNotificationNum` /
//!   `getNotificationName` (`main.cpp:695-708`);
//! * `Window.registerExEvent()`'s one deferred member check per event
//!   (`main.cpp:662-667`);
//! * the per-instance state `disableResize`, `disableMove`,
//!   `enableNCMouseEvent` and `exSystemMenu` (`main.cpp:255-330`);
//! * `Window.setMessageHook`'s name/number resolution and its
//!   `0..0x3FF` rejection, including the returned "hook enabled" flag
//!   (`main.cpp:341-362`, `:675-693`);
//! * `System.readEnvValue` / `System.expandEnvString` (`main.cpp:1977-2015`);
//! * `Scripts.setEvalErrorLog`'s "return the previous value" contract
//!   (`main.cpp:2111-2115`);
//! * `System.getSystemMetrics`' validation and its `System.metrics` table;
//!   the six values the engine publishes (`CXSCREEN`, `CYSCREEN`,
//!   `X/YVIRTUALSCREEN`, `CX/CYVIRTUALSCREEN`) come from the engine, the rest
//!   answer 0 while the host has no metrics source (`main.cpp:1919-1974`);
//! * `Window.getWindowRect` / `getClientRect` / `getNormalRect` from the
//!   engine's window model, which stores the same quantities (krkrz
//!   `src/core/visual/WindowIntf.cpp` `:1317` width, `:1437` left, `:1457`
//!   top, `:1559` innerWidth; the values come from
//!   `src/core/environ/win32/TVPWindow.cpp:636-761`. krkr2 trunk keeps this
//!   geometry in `Win32/WindowImpl.cpp` instead, which is why the two trees'
//!   line numbers differ);
//! * Window.ncHitTest and modeless movement use logical client rectangles.
//!   System commands drive the canvas window stack, with a restore rectangle,
//!   caption menu, icon and frozen RGB overlay scoped to the client.
//!   Mouse callbacks match wtnbgo/windowEx 518a5897 main.cpp:759-842.
//! * `MenuItem.rightJustify` / `bmpItem` / `bmpChecked` / `bmpUnchecked`
//!   including the `no layer object.` error for a non-`Layer` value
//!   (`main.cpp:1116-1170`).
//!
//! # Engine capabilities the rest needs
//!
//! These members exist and validate their arguments the way the reference
//! does, then take the reference's own "no window handle" path and report the
//! gap once through the host log:
//!
//! * **monitors and cursor** — `System.getDisplayMonitors` /
//!   `getMonitorInfo` / `getCursorPos` / `setCursorPos` (`main.cpp:1826-1918`);
//! * **host metrics** — `System.getSystemMetrics` for every metric the engine
//!   does not publish, and `System.getDoubleClickTime`;
//! * **a `Pad` class** (krkr2 `src/core/utils/PadIntf.cpp`) and a
//!   `Debug.console` object (console.dll): `NCB_ATTACH_CLASS_WITH_HOOK`
//!   attaches to the existing class only, which is what
//!   `NCB_ATTACH_FUNCTION` already does for a missing `Debug.console`
//!   (`ncbind.hpp:2324-2345` returns without registering);
//! * **an engine expression evaluator** — the reference replaces
//!   `Scripts.eval` and routes it through `TVPExecuteExpression` when
//!   `setEvalErrorLog(false)` is in effect (`main.cpp:2118-2129`).
//!
//! None of them can be backed from this module alone: every one needs
//! `crates/krkr-engine` to grow a host-facing piece, and the shapes below are
//! the smallest ones that make the member real. They are not a theoretical
//! surface either — PARQUET's own `system/MainWindow.tjs` calls
//! `System.getCursorPos`, `getDisplayMonitors` and `getMonitorInfo` (and its
//! `system/Menus.tjs` / `main.xp3:uisystem.tjs` call `maximize`, `minimize`
//! and `showRestore`), so the gaps are live for shipped content:
//!
//! * **cursor** — widen `KrkrHost::cursor_position` / `set_cursor_position`
//!   (`host.rs:1416-1422`, `pub(crate)` today) to `pub`. The point the engine
//!   stores is the frame's client-space `CursorMoved` position
//!   (`engine.rs:1978`, `:2122`), so the exposed view has to be in desktop
//!   coordinates like the reference's `GetCursorPos` — the shell can add the
//!   main window's `left`/`top` (`host.rs:1976`), which it already keeps in
//!   desktop coordinates. `System.getCursorPos` then answers the `%[x, y]`
//!   dictionary (`main.cpp:1896-1908`) and `setCursorPos` its boolean, with
//!   `false` — the reference's failed `SetCursorPos` — wherever the host
//!   cannot move the OS cursor.
//! * **monitors** — a `pub fn monitors(&self) -> Vec<MonitorSnapshot>`
//!   (`name`, `primary`, monitor rect, work rect) fed from the shell's
//!   `winit::monitor` list; `System.getDisplayMonitors` / `getMonitorInfo`
//!   map onto it (`main.cpp:1782-1893`).
//! * **message channel** — a `pub fn push_window_event(&mut self,
//!   WindowEvent) -> Result<()>` the shell calls from its window-event loop,
//!   dispatching the names tabulated in [`WINDOW_EX_EVENTS`] and reaching
//!   `setMessageHook` for messages beyond input, activation and close.
//! * **`Pad` class** — a `Pad` native class in `native/classes.rs` (krkr2
//!   `src/core/utils/PadIntf.cpp`), installed through `install_native_class`
//!   (`classes.rs:43`); `install_pad_ex` above attaches `registerExEvent` as
//!   soon as the global exists.
//! * **`Debug.console`** — the object belongs to console.dll, not to windowEx:
//!   the plugin sets the earlier missions copied out of the games contain no
//!   console.dll, and PARQUET's own `system/MainWindow.tjs` compares
//!   `Debug.console` against `undefined` before it uses it (its string pool
//!   carries `Debug`/`console` next to `undefined`), so the reference takes the
//!   same absence path this engine takes. Backing the seven functions is a
//!   console-window emulation rather than a windowEx change.
//!
//! Nothing here is invented: a member the engine cannot back either keeps the
//! reference's value for a window-less object or is absent with the
//! capability named in [`META`]. The few places where this port answers a
//! *value* the reference would not produce for such an object — the rect
//! getters, the engine's published screen metrics, `getAboutString` and
//! `getDoubleClickTime` — are listed under "Deliberate deviations" below.
//!
//! # Deliberate deviations
//!
//! Where the reference's behaviour depends on a facility this engine does not
//! have, the port keeps the reference's *shape* and says what it skipped
//! rather than inventing an effect:
//!
//! * `MenuItem`'s icon properties store their value and report the missing
//!   menu-bar update; the reference throws `Cannot get parent menu.` from
//!   `updateMenuItemInfo` (`main.cpp:1188-1197`), which every item would hit
//!   here because no engine-side object has a parent `HMENU`.
//! * `getWindowRect` / `getClientRect` / `getNormalRect` read the engine's
//!   window model (`Window.left/top/width/height`, `innerWidth`/`innerHeight`)
//!   — the same quantities the official getters read (krkrz
//!   `src/core/environ/win32/TVPWindow.cpp:636-761`) — instead of calling
//!   `GetWindowRect` on a handle.
//! * `getSystemMetrics` answers the geometry the engine publishes on `System`
//!   (`screenWidth`, `screenHeight`, `desktopLeft/Top/Width/Height`) for the
//!   six metrics that name it, and 0 for the rest.
//! * `getDoubleClickTime` answers the documented default of 500 ms
//!   (`manual.tjs:519-525`) because there is no host setting to read.
//! * `getAboutString` answers this engine's own identity: the reference renders
//!   a version resource plus the important log (`MsgIntf.cpp:163-177`).
//! * Per-object state — the three `disable*` flags, `exSystemMenu`, the
//!   message-hook bits and the `registerExEvent` caches — lives in one hidden
//!   member of the object, because a TJS object here has no native instance to
//!   carry it the way `WindowEx` does (`main.cpp:807-818`).
//! * `Scripts.setEvalErrorLog`'s flag is stored per `Scripts` object instead of
//!   in the process-wide static (`main.cpp:2143`). It is only observable
//!   through the setter's return value, and a per-runtime home keeps two
//!   engines inside one process independent.

use std::{
    collections::BTreeSet,
    sync::Mutex,
};

use crate::host::KrkrHost;
use crysirror_tjs2::runtime::TjsHost;
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{NativeArgCount, ObjectHandle, Runtime, Variant},
};

/// The plugin registration (was `WindowExPlugin::register`).
pub fn install(runtime: &mut Runtime<KrkrHost>) {
    install_window_ex(runtime);
    install_menu_item_ex(runtime);
    install_pad_ex(runtime);
    install_console_ex(runtime);
    install_system_ex(runtime);
    install_scripts_ex(runtime);
}

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// `Window`'s non-client hit-test constants, `main.cpp:986-1009`. Each is the
/// Win32 `HT*` value masked to 16 bits (`HTERROR` and `HTTRANSPARENT` are
/// negative), which is why `nchtError`/`nchtTransparent` are 65534/65535.
const WINDOW_HIT_TEST_CONSTANTS: &[(&str, i64)] = &[
    ("nchtError", 0xFFFE),
    ("nchtTransparent", 0xFFFF),
    ("nchtNoWhere", 0),
    ("nchtClient", 1),
    ("nchtCaption", 2),
    ("nchtSysMenu", 3),
    ("nchtSize", 4),
    ("nchtGrowBox", 4),
    ("nchtMenu", 5),
    ("nchtHScroll", 6),
    ("nchtVScroll", 7),
    ("nchtMinButton", 8),
    ("nchtReduce", 8),
    ("nchtMaxButton", 9),
    ("nchtZoom", 9),
    ("nchtLeft", 10),
    ("nchtRight", 11),
    ("nchtTop", 12),
    ("nchtTopLeft", 13),
    ("nchtTopRight", 14),
    ("nchtBottom", 15),
    ("nchtBottomLeft", 16),
    ("nchtBottomRight", 17),
    ("nchtBorder", 18),
];

/// `MenuItem`'s bitmap constants, `main.cpp:1422-1431`: the Win32 `HBMMENU_*`
/// handle values.
const MENU_ITEM_BITMAP_CONSTANTS: &[(&str, i64)] = &[
    ("biSystem", 1),
    ("biRestore", 2),
    ("biMinimize", 3),
    ("biClose", 5),
    ("biCloseDisabled", 6),
    ("biMinimizeDisabled", 7),
    ("biPopupClose", 8),
    ("biPopupRestore", 9),
    ("biPopupMaximize", 10),
    ("biPopupMinimize", 11),
];

/// `Window._Notifications`, built on first use by `main.cpp:726-805`: every
/// `WM_*` message name the reference exposes *without* the `WM_` prefix (the
/// `WM(key)` macro stringifies its argument), mapped to its numeric value,
/// plus the reverse mapping used by `getNotificationName`.
///
/// The order is the reference's macro order because the table is inserted
/// twice per entry and later duplicates win the reverse mapping: `WININICHANGE`
/// and `SETTINGCHANGE` are both `0x001A`, so `getNotificationName(0x001A)`
/// answers `"SETTINGCHANGE"` exactly like the reference dictionary does.
const WINDOW_NOTIFICATIONS: &[(&str, i64)] = &[
    ("NULL", 0x0000), ("CREATE", 0x0001), ("DESTROY", 0x0002), ("MOVE", 0x0003),
    ("SIZE", 0x0005), ("ACTIVATE", 0x0006), ("SETFOCUS", 0x0007), ("KILLFOCUS", 0x0008),
    ("ENABLE", 0x000A), ("SETREDRAW", 0x000B), ("SETTEXT", 0x000C), ("GETTEXT", 0x000D),
    ("GETTEXTLENGTH", 0x000E), ("PAINT", 0x000F), ("CLOSE", 0x0010), ("QUERYENDSESSION", 0x0011),
    ("QUERYOPEN", 0x0013), ("ENDSESSION", 0x0016), ("QUIT", 0x0012), ("ERASEBKGND", 0x0014),
    ("SYSCOLORCHANGE", 0x0015), ("SHOWWINDOW", 0x0018), ("CTLCOLOR", 0x0019), ("WININICHANGE", 0x001A),
    ("SETTINGCHANGE", 0x001A), ("DEVMODECHANGE", 0x001B), ("ACTIVATEAPP", 0x001C), ("FONTCHANGE", 0x001D),
    ("TIMECHANGE", 0x001E), ("CANCELMODE", 0x001F), ("SETCURSOR", 0x0020), ("MOUSEACTIVATE", 0x0021),
    ("CHILDACTIVATE", 0x0022), ("QUEUESYNC", 0x0023), ("GETMINMAXINFO", 0x0024), ("PAINTICON", 0x0026),
    ("ICONERASEBKGND", 0x0027), ("NEXTDLGCTL", 0x0028), ("SPOOLERSTATUS", 0x002A), ("DRAWITEM", 0x002B),
    ("MEASUREITEM", 0x002C), ("DELETEITEM", 0x002D), ("VKEYTOITEM", 0x002E), ("CHARTOITEM", 0x002F),
    ("SETFONT", 0x0030), ("GETFONT", 0x0031), ("SETHOTKEY", 0x0032), ("GETHOTKEY", 0x0033),
    ("QUERYDRAGICON", 0x0037), ("COMPAREITEM", 0x0039), ("GETOBJECT", 0x003D), ("COMPACTING", 0x0041),
    ("COMMNOTIFY", 0x0044), ("WINDOWPOSCHANGING", 0x0046), ("WINDOWPOSCHANGED", 0x0047), ("POWER", 0x0048),
    ("COPYDATA", 0x004A), ("CANCELJOURNAL", 0x004B), ("NOTIFY", 0x004E), ("INPUTLANGCHANGEREQUEST", 0x0050),
    ("INPUTLANGCHANGE", 0x0051), ("TCARD", 0x0052), ("HELP", 0x0053), ("USERCHANGED", 0x0054),
    ("NOTIFYFORMAT", 0x0055), ("CONTEXTMENU", 0x007B), ("STYLECHANGING", 0x007C), ("STYLECHANGED", 0x007D),
    ("DISPLAYCHANGE", 0x007E), ("GETICON", 0x007F), ("SETICON", 0x0080), ("NCCREATE", 0x0081),
    ("NCDESTROY", 0x0082), ("NCCALCSIZE", 0x0083), ("NCHITTEST", 0x0084), ("NCPAINT", 0x0085),
    ("NCACTIVATE", 0x0086), ("GETDLGCODE", 0x0087), ("SYNCPAINT", 0x0088), ("NCMOUSEMOVE", 0x00A0),
    ("NCLBUTTONDOWN", 0x00A1), ("NCLBUTTONUP", 0x00A2), ("NCLBUTTONDBLCLK", 0x00A3), ("NCRBUTTONDOWN", 0x00A4),
    ("NCRBUTTONUP", 0x00A5), ("NCRBUTTONDBLCLK", 0x00A6), ("NCMBUTTONDOWN", 0x00A7), ("NCMBUTTONUP", 0x00A8),
    ("NCMBUTTONDBLCLK", 0x00A9), ("NCXBUTTONDOWN", 0x00AB), ("NCXBUTTONUP", 0x00AC), ("NCXBUTTONDBLCLK", 0x00AD),
    ("INPUT_DEVICE_CHANGE", 0x00FE), ("INPUT", 0x00FF), ("KEYFIRST", 0x0100), ("KEYDOWN", 0x0100),
    ("KEYUP", 0x0101), ("CHAR", 0x0102), ("DEADCHAR", 0x0103), ("SYSKEYDOWN", 0x0104),
    ("SYSKEYUP", 0x0105), ("SYSCHAR", 0x0106), ("SYSDEADCHAR", 0x0107), ("UNICHAR", 0x0109),
    ("KEYLAST", 0x0109), ("IME_STARTCOMPOSITION", 0x010D), ("IME_ENDCOMPOSITION", 0x010E), ("IME_COMPOSITION", 0x010F),
    ("IME_KEYLAST", 0x010F), ("INITDIALOG", 0x0110), ("COMMAND", 0x0111), ("SYSCOMMAND", 0x0112),
    ("TIMER", 0x0113), ("HSCROLL", 0x0114), ("VSCROLL", 0x0115), ("INITMENU", 0x0116),
    ("INITMENUPOPUP", 0x0117), ("MENUSELECT", 0x011F), ("MENUCHAR", 0x0120), ("ENTERIDLE", 0x0121),
    ("MENURBUTTONUP", 0x0122), ("MENUDRAG", 0x0123), ("MENUGETOBJECT", 0x0124), ("UNINITMENUPOPUP", 0x0125),
    ("MENUCOMMAND", 0x0126), ("CHANGEUISTATE", 0x0127), ("UPDATEUISTATE", 0x0128), ("QUERYUISTATE", 0x0129),
    ("CTLCOLORMSGBOX", 0x0132), ("CTLCOLOREDIT", 0x0133), ("CTLCOLORLISTBOX", 0x0134), ("CTLCOLORBTN", 0x0135),
    ("CTLCOLORDLG", 0x0136), ("CTLCOLORSCROLLBAR", 0x0137), ("CTLCOLORSTATIC", 0x0138), ("MOUSEFIRST", 0x0200),
    ("MOUSEMOVE", 0x0200), ("LBUTTONDOWN", 0x0201), ("LBUTTONUP", 0x0202), ("LBUTTONDBLCLK", 0x0203),
    ("RBUTTONDOWN", 0x0204), ("RBUTTONUP", 0x0205), ("RBUTTONDBLCLK", 0x0206), ("MBUTTONDOWN", 0x0207),
    ("MBUTTONUP", 0x0208), ("MBUTTONDBLCLK", 0x0209), ("MOUSEWHEEL", 0x020A), ("XBUTTONDOWN", 0x020B),
    ("XBUTTONUP", 0x020C), ("XBUTTONDBLCLK", 0x020D), ("MOUSEHWHEEL", 0x020E), ("MOUSELAST", 0x020E),
    ("PARENTNOTIFY", 0x0210), ("ENTERMENULOOP", 0x0211), ("EXITMENULOOP", 0x0212), ("NEXTMENU", 0x0213),
    ("SIZING", 0x0214), ("CAPTURECHANGED", 0x0215), ("MOVING", 0x0216), ("POWERBROADCAST", 0x0218),
    ("DEVICECHANGE", 0x0219), ("MDICREATE", 0x0220), ("MDIDESTROY", 0x0221), ("MDIACTIVATE", 0x0222),
    ("MDIRESTORE", 0x0223), ("MDINEXT", 0x0224), ("MDIMAXIMIZE", 0x0225), ("MDITILE", 0x0226),
    ("MDICASCADE", 0x0227), ("MDIICONARRANGE", 0x0228), ("MDIGETACTIVE", 0x0229), ("MDISETMENU", 0x0230),
    ("ENTERSIZEMOVE", 0x0231), ("EXITSIZEMOVE", 0x0232), ("DROPFILES", 0x0233), ("MDIREFRESHMENU", 0x0234),
    ("IME_SETCONTEXT", 0x0281), ("IME_NOTIFY", 0x0282), ("IME_CONTROL", 0x0283), ("IME_COMPOSITIONFULL", 0x0284),
    ("IME_SELECT", 0x0285), ("IME_CHAR", 0x0286), ("IME_REQUEST", 0x0288), ("IME_KEYDOWN", 0x0290),
    ("IME_KEYUP", 0x0291), ("MOUSEHOVER", 0x02A1), ("MOUSELEAVE", 0x02A3), ("NCMOUSEHOVER", 0x02A0),
    ("NCMOUSELEAVE", 0x02A2), ("WTSSESSION_CHANGE", 0x02B1), ("TABLET_FIRST", 0x02C0), ("TABLET_LAST", 0x02DF),
    ("CUT", 0x0300), ("COPY", 0x0301), ("PASTE", 0x0302), ("CLEAR", 0x0303),
    ("UNDO", 0x0304), ("RENDERFORMAT", 0x0305), ("RENDERALLFORMATS", 0x0306), ("DESTROYCLIPBOARD", 0x0307),
    ("DRAWCLIPBOARD", 0x0308), ("PAINTCLIPBOARD", 0x0309), ("VSCROLLCLIPBOARD", 0x030A), ("SIZECLIPBOARD", 0x030B),
    ("ASKCBFORMATNAME", 0x030C), ("CHANGECBCHAIN", 0x030D), ("HSCROLLCLIPBOARD", 0x030E), ("QUERYNEWPALETTE", 0x030F),
    ("PALETTEISCHANGING", 0x0310), ("PALETTECHANGED", 0x0311), ("HOTKEY", 0x0312), ("PRINT", 0x0317),
    ("PRINTCLIENT", 0x0318), ("APPCOMMAND", 0x0319), ("THEMECHANGED", 0x031A), ("CLIPBOARDUPDATE", 0x031D),
    ("DWMCOMPOSITIONCHANGED", 0x031E), ("DWMNCRENDERINGCHANGED", 0x031F), ("DWMCOLORIZATIONCOLORCHANGED", 0x0320), ("DWMWINDOWMAXIMIZEDCHANGE", 0x0321),
    ("GETTITLEBARINFOEX", 0x033F), ("HANDHELDFIRST", 0x0358), ("HANDHELDLAST", 0x035F), ("AFXFIRST", 0x0360),
    ("AFXLAST", 0x037F), ("PENWINFIRST", 0x0380), ("PENWINLAST", 0x038F),
];

/// `System.metrics`, built on first use by `main.cpp:1936-1968`: the `SM_*`
/// names without their prefix, upper-case, mapped to the Win32 index
/// `GetSystemMetrics` takes. `getSystemMetrics` upper-cases the name it is
/// given and looks it up here.
const SYSTEM_METRICS: &[(&str, i64)] = &[
    ("ARRANGE", 56), ("CLEANBOOT", 67), ("CMONITORS", 80), ("CMOUSEBUTTONS", 43),
    ("CXBORDER", 5), ("CXCURSOR", 13), ("CXDLGFRAME", 7), ("CXDOUBLECLK", 36),
    ("CXDRAG", 68), ("CXEDGE", 45), ("CXFIXEDFRAME", 7), ("CXFOCUSBORDER", 83),
    ("CXFRAME", 32), ("CXFULLSCREEN", 16), ("CXHSCROLL", 21), ("CXHTHUMB", 10),
    ("CXICON", 11), ("CXICONSPACING", 38), ("CXMAXIMIZED", 61), ("CXMAXTRACK", 59),
    ("CXMENUCHECK", 71), ("CXMENUSIZE", 54), ("CXMIN", 28), ("CXMINIMIZED", 57),
    ("CXMINSPACING", 47), ("CXMINTRACK", 34), ("CXPADDEDBORDER", 92), ("CXSCREEN", 0),
    ("CXSIZE", 30), ("CXSIZEFRAME", 32), ("CXSMICON", 49), ("CXSMSIZE", 52),
    ("CXVIRTUALSCREEN", 78), ("CXVSCROLL", 2), ("CYBORDER", 6), ("CYCAPTION", 4),
    ("CYCURSOR", 14), ("CYDLGFRAME", 8), ("CYDOUBLECLK", 37), ("CYDRAG", 69),
    ("CYEDGE", 46), ("CYFIXEDFRAME", 8), ("CYFOCUSBORDER", 84), ("CYFRAME", 33),
    ("CYFULLSCREEN", 17), ("CYHSCROLL", 3), ("CYICON", 12), ("CYICONSPACING", 39),
    ("CYKANJIWINDOW", 18), ("CYMAXIMIZED", 62), ("CYMAXTRACK", 60), ("CYMENU", 15),
    ("CYMENUCHECK", 72), ("CYMENUSIZE", 55), ("CYMIN", 29), ("CYMINIMIZED", 58),
    ("CYMINSPACING", 48), ("CYMINTRACK", 35), ("CYSCREEN", 1), ("CYSIZE", 31),
    ("CYSIZEFRAME", 33), ("CYSMCAPTION", 51), ("CYSMICON", 50), ("CYSMSIZE", 53),
    ("CYVIRTUALSCREEN", 79), ("CYVSCROLL", 20), ("CYVTHUMB", 9), ("DBCSENABLED", 42),
    ("DEBUG", 22), ("IMMENABLED", 82), ("MEDIACENTER", 87), ("MENUDROPALIGNMENT", 40),
    ("MIDEASTENABLED", 74), ("MOUSEPRESENT", 19), ("MOUSEHORIZONTALWHEELPRESENT", 91), ("MOUSEWHEELPRESENT", 75),
    ("NETWORK", 63), ("PENWINDOWS", 41), ("REMOTECONTROL", 0x2001), ("REMOTESESSION", 0x1000),
    ("SAMEDISPLAYFORMAT", 81), ("SECURE", 44), ("SERVERR2", 89), ("SHOWSOUNDS", 70),
    ("SHUTTINGDOWN", 0x2000), ("SLOWMACHINE", 73), ("STARTER", 88), ("SWAPBUTTON", 23),
    ("TABLETPC", 86), ("XVIRTUALSCREEN", 76), ("YVIRTUALSCREEN", 77),
];

/// One extended event of `main.cpp:8-32`, with the number of arguments the
/// reference's message receiver passes when it calls the script member.
///
/// `deferred` marks the four names `checkExEvents` (`main.cpp:662-667`) caches
/// when `registerExEvent()` runs: the reference looks them up once, so adding
/// the method afterwards has no effect (`manual.tjs:153,160,176,271`).
struct WindowExEvent {
    name: &'static str,
    params: u8,
    deferred: bool,
}

const WINDOW_EX_EVENTS: &[WindowExEvent] = &[
    WindowExEvent { name: "onMinimize", params: 0, deferred: false },
    WindowExEvent { name: "onMaximize", params: 0, deferred: false },
    // `onMaximizeQuery` returns true to *refuse* the maximize (`main.cpp:513`).
    WindowExEvent { name: "onMaximizeQuery", params: 0, deferred: false },
    WindowExEvent { name: "onShow", params: 0, deferred: false },
    WindowExEvent { name: "onHide", params: 0, deferred: false },
    // The rect dictionary carries `type` for `onResizing`; a true return
    // writes the rectangle back (`main.cpp:537-538`, `:455-468`).
    WindowExEvent { name: "onResizing", params: 1, deferred: true },
    WindowExEvent { name: "onMoving", params: 1, deferred: true },
    WindowExEvent { name: "onMove", params: 2, deferred: true },
    WindowExEvent { name: "onMoveSizeBegin", params: 0, deferred: false },
    WindowExEvent { name: "onMoveSizeEnd", params: 0, deferred: false },
    WindowExEvent { name: "onDisplayChanged", params: 0, deferred: false },
    WindowExEvent { name: "onEnterMenuLoop", params: 0, deferred: false },
    WindowExEvent { name: "onExitMenuLoop", params: 0, deferred: false },
    WindowExEvent { name: "onActivateChanged", params: 2, deferred: false },
    WindowExEvent { name: "onScreenSave", params: 0, deferred: false },
    WindowExEvent { name: "onMonitorPower", params: 2, deferred: false },
    WindowExEvent { name: "onNcMouseMove", params: 4, deferred: true },
    WindowExEvent { name: "onNcMouseLeave", params: 0, deferred: false },
    WindowExEvent { name: "onNcMouseDown", params: 4, deferred: false },
    WindowExEvent { name: "onNcMouseUp", params: 4, deferred: false },
    WindowExEvent { name: "onExSystemMenuSelected", params: 1, deferred: false },
    WindowExEvent { name: "onStartKeyMenu", params: 2, deferred: false },
    WindowExEvent { name: "onAccelKeyMenu", params: 2, deferred: false },
    WindowExEvent { name: "onNonCapMouseEvent", params: 2, deferred: false },
    WindowExEvent { name: "onWindowsMessageHook", params: 4, deferred: false },
];

// ---------------------------------------------------------------------------
// Reference error texts (`main.cpp`, `TVPThrowExceptionMessage` call sites)
// ---------------------------------------------------------------------------

/// `main.cpp:698`, `:705`.
const CACHE_SETUP_FAILED: &str = "cache setup failed.";
/// WindowEx::loadExternalIcon (main.cpp:104-108).
const FILE_NOT_FOUND: &str = "file not found.";
/// `main.cpp:1155`.
const NO_LAYER_OBJECT: &str = "no layer object.";

/// `TJS_E_FAIL` (`tjsErrorDefs.h:39`, `-1`), which `TJSThrowFrom_tjs_error`
/// (`tjsError.cpp:265-271`) has no named case for: a script sees
/// `Unknown failure : FFFFFFFF` (`vc2012/string_table_en.rc:68`).
fn tjs_fail() -> TjsError {
    TjsError::runtime("Unknown failure : FFFFFFFF")
}

/// `!!value.AsInteger()` — the coercion the reference uses for its boolean
/// arguments (`main.cpp:200`, `:216`, `:235`, `:264`, `:328`, `:345`). It is
/// not TJS truthiness: a real `0.5` reads as false because `AsInteger`
/// truncates it, and an object raises the conversion error.
fn as_integer_flag(value: &Variant) -> Result<bool> {
    Ok(value.to_integer()? != 0)
}

/// `(tjs_int)value.AsInteger()` — TJS's value→number conversion, which for
/// strings is hex- and prefix-aware (`"0x10"` is 16, `"5abc"` is 5;
/// `runtime/value.rs` `string_to_integer`). Rust's `str::parse` is a different
/// conversion and must not stand in for it. A value that cannot convert at all
/// reads as 0.
fn as_integer_value(value: &Variant) -> i64 {
    value.to_integer().unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Installation
// ---------------------------------------------------------------------------

/// Native method signature the plugin's handlers share.
type Native = fn(&mut Runtime<KrkrHost>, Option<ObjectHandle>, Vec<Variant>) -> Result<Variant>;

/// `Window` members the reference registers with `RawCallback`
/// (`main.cpp:1011-1033`) and `Method` (`:1035-1037`).
///
/// A `RawCallback` performs no argument-count check of its own (the handler
/// validates what it needs), which is why every entry but the two
/// notification lookups takes [`NativeArgCount::Any`]; `Method` rejects a call
/// with fewer arguments than the C++ signature declares
/// (`ncbind.hpp:1185`), so `getNotificationNum`/`getNotificationName` need one.
const WINDOW_METHODS: &[(&str, Native, NativeArgCount)] = &[
    ("minimize", window_minimize, NativeArgCount::Any),
    ("maximize", window_maximize, NativeArgCount::Any),
    ("showRestore", window_show_restore, NativeArgCount::Any),
    ("focusMenuByKey", window_focus_menu_by_key, NativeArgCount::Any),
    ("resetWindowIcon", window_reset_window_icon, NativeArgCount::Any),
    ("setWindowIcon", window_set_window_icon, NativeArgCount::Any),
    ("getWindowRect", window_get_window_rect, NativeArgCount::Any),
    ("getClientRect", window_get_client_rect, NativeArgCount::Any),
    ("getNormalRect", window_get_normal_rect, NativeArgCount::Any),
    ("setOverlayBitmap", window_set_overlay_bitmap, NativeArgCount::Any),
    ("ncHitTest", window_nc_hit_test, NativeArgCount::Any),
    ("setMessageHook", window_set_message_hook, NativeArgCount::Any),
    ("bringTo", window_bring_to, NativeArgCount::Any),
    ("sendToBack", window_send_to_back, NativeArgCount::Any),
    ("resetExSystemMenu", window_reset_ex_system_menu, NativeArgCount::Any),
    ("registerExEvent", window_register_ex_event, NativeArgCount::Any),
    ("getNotificationNum", window_get_notification_num, NativeArgCount::AtLeast(1)),
    ("getNotificationName", window_get_notification_name, NativeArgCount::AtLeast(1)),
];

/// `Window`'s read/write properties (`main.cpp:1013-1028`). The reference
/// backs them with the live Win32 window state; this port keeps the ones that
/// are plugin state and reports the ones that need a real window.
const WINDOW_PROPERTIES: &[&str] = &[
    "maximizeBox",
    "minimizeBox",
    "maximized",
    "minimized",
    "disableResize",
    "disableMove",
    "enableNCMouseEvent",
    "exSystemMenu",
];

/// `MenuItem`'s read/write properties (`main.cpp:1433-1436`).
const MENU_ITEM_PROPERTIES: &[&str] = &["rightJustify", "bmpItem", "bmpChecked", "bmpUnchecked"];

/// `System` members the reference attaches (`main.cpp:2088-2102`).
///
/// `clearGraphicCache` is the engine's own native method here
/// (`native/system.rs`), so the slot is normally taken and this entry only
/// covers a build without it. `setIconicPreview` is the one typed declaration
/// in the list (`static bool setIconicPreview(bool)`, `:2046`), so it rejects
/// a call without its flag.
const SYSTEM_METHODS: &[(&str, Native, NativeArgCount)] = &[
    ("getDisplayMonitors", system_get_display_monitors, NativeArgCount::Any),
    ("getMonitorInfo", system_get_monitor_info, NativeArgCount::Any),
    ("getCursorPos", system_get_cursor_pos, NativeArgCount::Any),
    ("setCursorPos", system_set_cursor_pos, NativeArgCount::Any),
    ("getSystemMetrics", system_get_system_metrics, NativeArgCount::Any),
    ("readEnvValue", system_read_env_value, NativeArgCount::Any),
    ("expandEnvString", system_expand_env_string, NativeArgCount::Any),
    ("setApplicationIcon", system_set_application_icon, NativeArgCount::Any),
    ("setIconicPreview", system_set_iconic_preview, NativeArgCount::AtLeast(1)),
    ("getDoubleClickTime", system_get_double_click_time, NativeArgCount::Any),
    ("breathe", system_breathe, NativeArgCount::Any),
    ("isBreathing", system_is_breathing, NativeArgCount::Any),
    ("clearGraphicCache", system_clear_graphic_cache, NativeArgCount::Any),
    ("getAboutString", system_get_about_string, NativeArgCount::Any),
    ("getCPUType", system_get_cpu_type, NativeArgCount::Any),
];

/// `Debug.console` members (`main.cpp:1620-1626`).
const CONSOLE_METHODS: &[(&str, Native, NativeArgCount)] = &[
    ("restoreMaximize", console_restore_maximize, NativeArgCount::Any),
    ("maximize", console_maximize, NativeArgCount::Any),
    ("getRect", console_get_rect, NativeArgCount::Any),
    ("setPos", console_set_pos, NativeArgCount::Any),
    ("getPlacement", console_get_placement, NativeArgCount::Any),
    ("setPlacement", console_set_placement, NativeArgCount::Any),
    ("bringAfter", console_bring_after, NativeArgCount::Any),
];

fn install_window_ex(runtime: &mut Runtime<KrkrHost>) {
    let Some(window) = global_object(runtime, "Window") else {
        runtime
            .host_mut()
            .log("windowEx.dll: this engine has no Window class; Window extensions not attached");
        return;
    };

    for (name, value) in WINDOW_HIT_TEST_CONSTANTS {
        set_constant_unless_present(runtime, window, name, Variant::Integer(*value));
    }
    for (name, function, arg_count) in WINDOW_METHODS {
        install_native_unless_present(runtime, window, name, *arg_count, *function);
    }
    for name in WINDOW_PROPERTIES {
        install_property_unless_present(
            runtime,
            window,
            name,
            window_property_get,
            window_property_set,
        );
    }
}

fn install_menu_item_ex(runtime: &mut Runtime<KrkrHost>) {
    let Some(menu_item) = global_object(runtime, "MenuItem") else {
        // `NCB_ATTACH_CLASS_WITH_HOOK` binds to the class that is already
        // registered (`ncbind.hpp:2097-2105` resolves it, and the reference has
        // no fallback for a missing one), so there is nothing to attach to.
        runtime.host_mut().log(
            "windowEx.dll: this engine has no MenuItem class; MenuItem extensions not attached",
        );
        return;
    };

    for (name, value) in MENU_ITEM_BITMAP_CONSTANTS {
        set_constant_unless_present(runtime, menu_item, name, Variant::Integer(*value));
    }
    install_native_unless_present(
        runtime,
        menu_item,
        "popupEx",
        NativeArgCount::Any,
        menu_item_popup_ex,
    );
    for name in MENU_ITEM_PROPERTIES {
        install_property_unless_present(
            runtime,
            menu_item,
            name,
            menu_item_property_get,
            menu_item_property_set,
        );
    }
}

fn install_pad_ex(runtime: &mut Runtime<KrkrHost>) {
    // `NCB_ATTACH_CLASS_WITH_HOOK(PadEx, Pad)` (`main.cpp:1749-1752`). The
    // Pad comes from the shared editor viewport in native_pad.rs. A game may
    // replace/delete that global binding before linking this extension.
    match global_object(runtime, "Pad") {
        Some(pad) => {
            install_native_unless_present(
                runtime,
                pad,
                "registerExEvent",
                NativeArgCount::Any,
                pad_register_ex_event,
            );
        }
        None => runtime.host_mut().log(
            "windowEx.dll: this engine has no Pad class; Pad.registerExEvent() not attached \
             (needs an engine-side Pad, krkr2 src/core/utils/PadIntf.cpp)",
        ),
    }
}

fn install_console_ex(runtime: &mut Runtime<KrkrHost>) {
    // `NCB_ATTACH_FUNCTION_WITHTAG(..., Debug.console, ...)`: the ncbind helper
    // resolves the target through `TVPExecuteExpression` and returns without
    // registering anything when it is not an object (`ncbind.hpp:2324-2345`),
    // which is what a build without console.dll does. This engine has no
    // `Debug.console` object, so the seven functions are not attached — the
    // reference is silent here, this port logs the reason once.
    let Some(debug) = global_object(runtime, "Debug") else {
        return;
    };
    let Some(console) = member_object(runtime, debug, "console") else {
        runtime.host_mut().log(
            "windowEx.dll: this engine has no Debug.console object; console extensions not \
             attached (needs a console window like console.dll)",
        );
        return;
    };
    for (name, function, arg_count) in CONSOLE_METHODS {
        install_native_unless_present(runtime, console, name, *arg_count, *function);
    }
}

fn install_system_ex(runtime: &mut Runtime<KrkrHost>) {
    let Some(system) = global_object(runtime, "System") else {
        runtime
            .host_mut()
            .log("windowEx.dll: this engine has no System object; System extensions not attached");
        return;
    };
    for (name, function, arg_count) in SYSTEM_METHODS {
        install_native_unless_present(runtime, system, name, *arg_count, *function);
    }
}

fn install_scripts_ex(runtime: &mut Runtime<KrkrHost>) {
    let Some(scripts) = global_object(runtime, "Scripts") else {
        runtime
            .host_mut()
            .log("windowEx.dll: this engine has no Scripts object; Scripts extensions not attached");
        return;
    };
    // The reference also replaces `Scripts.eval` with a wrapper that routes
    // through `TVPExecuteExpression` when `outputErrorLogOnEval` is false
    // (`main.cpp:2118-2129`). That override needs an engine-side expression
    // evaluator, so the engine's own `Scripts.eval` stays in place; the flag
    // this module keeps is therefore only observable through the setter's
    // return value, exactly like the reference's process-wide static before
    // any `Scripts.eval` call.
    runtime.host_mut().log(
        "windowEx.dll: Scripts.eval is not overridden (needs an engine expression evaluator); \
         Scripts.setEvalErrorLog only reports the previous flag value",
    );
    install_native_unless_present(
        runtime,
        scripts,
        "setEvalErrorLog",
        NativeArgCount::AtLeast(1),
        scripts_set_eval_error_log,
    );
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// Capability names for the once-per-member gap log.
const CAP_WINDOW_OPS: &str = "desktop window operations (maximize/minimize/restore, z-order, icons)";
const CAP_MONITORS: &str = "monitor enumeration";
const CAP_CURSOR: &str = "a host cursor position";
const CAP_METRICS: &str = "a host system-metrics source";
const CAP_MESSAGE_CHANNEL: &str = "a window message channel into TJS";
const CAP_CONSOLE: &str = "a console window (console.dll's Debug.console)";

/// Members whose effect stops where engine support stops. The reference is
/// silent in the same situations (a call on an object without a window handle
/// is usually a no-op), so these logs are the only place the gap is visible;
/// each key fires once because a game can call these in a loop.
static GAP_LOG: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());

fn log_once(runtime: &mut Runtime<KrkrHost>, key: &'static str, message: impl FnOnce() -> String) {
    let first = match GAP_LOG.lock() {
        Ok(mut logged) => logged.insert(key),
        // A poisoned lock only costs the de-duplication.
        Err(_) => true,
    };
    if first {
        let message = message();
        runtime.host_mut().log(&message);
    }
}

fn log_gap_once(runtime: &mut Runtime<KrkrHost>, member: &'static str, capability: &str) {
    log_once(runtime, member, || {
        format!("windowEx.dll: {member} needs {capability}; validated and ignored")
    });
}

/// Resolves a global the way the reference's `GetGlobalObject` does
/// (`ncbind.hpp:2097-2105`), through the normal dispatch path so a lazily
/// published class resolves to its object on first touch.
fn global_object(runtime: &mut Runtime<KrkrHost>, name: &str) -> Option<ObjectHandle> {
    let global = runtime.global_handle();
    member_object(runtime, global, name)
}

fn member_object(
    runtime: &mut Runtime<KrkrHost>,
    object: ObjectHandle,
    name: &str,
) -> Option<ObjectHandle> {
    match runtime.resolve_object_member(object, name) {
        Ok(Variant::Object(handle)) => Some(handle),
        _ => None,
    }
}

/// Whether a member may still be registered: the reference writes its members
/// with `TJS_MEMBERENSURE`, i.e. it overwrites, but it loads before any script.
/// A module registered later in this engine can meet members the engine or a
/// script already published (`System.clearGraphicCache` is the engine's own),
/// so an occupied slot is left alone.
fn take_slot(runtime: &Runtime<KrkrHost>, object: ObjectHandle, name: &str) -> bool {
    matches!(runtime.object_member(object, name), Variant::Void)
}

fn set_constant_unless_present(
    runtime: &mut Runtime<KrkrHost>,
    object: ObjectHandle,
    name: &str,
    value: Variant,
) {
    if take_slot(runtime, object, name) {
        runtime.set_object_member(object, name, value);
    }
}

fn install_native_unless_present(
    runtime: &mut Runtime<KrkrHost>,
    object: ObjectHandle,
    name: &str,
    arg_count: NativeArgCount,
    function: Native,
) {
    if !take_slot(runtime, object, name) {
        return;
    }
    runtime.register_object_native_with_arg_count(object, name, arg_count, function);
}

fn install_property_unless_present(
    runtime: &mut Runtime<KrkrHost>,
    object: ObjectHandle,
    name: &'static str,
    get: fn(&mut Runtime<KrkrHost>, Option<ObjectHandle>, &'static str) -> Result<Variant>,
    set: fn(&mut Runtime<KrkrHost>, Option<ObjectHandle>, &'static str, Variant) -> Result<()>,
) {
    if !take_slot(runtime, object, name) {
        return;
    }
    runtime.register_object_native_property(
        object,
        name,
        move |runtime: &mut Runtime<KrkrHost>, this_obj: Option<ObjectHandle>| {
            get(runtime, this_obj, name)
        },
        move |runtime: &mut Runtime<KrkrHost>,
              this_obj: Option<ObjectHandle>,
              value: Variant| { set(runtime, this_obj, name, value) },
    );
}

/// The object a member call was made on. A self-bound closure carries its
/// receiver in the closure, which is what the engine's own property
/// accessors unwrap.
fn this_object(runtime: &Runtime<KrkrHost>, this_obj: Option<ObjectHandle>) -> Option<ObjectHandle> {
    this_obj.map(|handle| runtime.bound_this(handle).unwrap_or(handle))
}

/// `hasMember` (`main.cpp:411-414`): property lookup, class chain included.
pub(crate) fn member_in_class_chain(runtime: &Runtime<KrkrHost>, object: ObjectHandle, name: &str) -> bool {
    let mut current = Some(object);
    while let Some(handle) = current {
        if !matches!(runtime.object_member(handle, name), Variant::Void) {
            return true;
        }
        current = runtime.object_super_class(handle);
    }
    false
}

/// `IsInstanceOf(0, 0, 0, TJS_W(name), obj)` (`main.cpp:387`, `:908`): the
/// class name is looked up on the object and every class above it.
fn object_is_instance_of(
    runtime: &Runtime<KrkrHost>,
    object: ObjectHandle,
    class_name: &str,
) -> bool {
    let mut current = Some(object);
    while let Some(handle) = current {
        if runtime
            .object_class_infos(handle)
            .iter()
            .any(|info| info == class_name)
        {
            return true;
        }
        current = runtime.object_super_class(handle);
    }
    false
}

/// The receiver of a `Window` member, or `None` when there is no window to
/// work with — the class object itself and every non-`Window` receiver stand
/// in for the reference's "`GetHWND` found no handle" case
/// (`main.cpp:44-49`: the handle comes from the object's `HWND` property).
fn window_instance(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
) -> Option<ObjectHandle> {
    let this = this_object(runtime, this_obj)?;
    if !object_is_instance_of(runtime, this, "Window") {
        return None;
    }
    if Some(this) == global_object(runtime, "Window") {
        return None;
    }
    Some(this)
}

/// `{x, y, w, h}` as `SetRect` builds it (`main.cpp:52-63`).
fn rect_object(runtime: &mut Runtime<KrkrHost>, x: i64, y: i64, w: i64, h: i64) -> ObjectHandle {
    let dict = runtime.alloc_dictionary_object();
    runtime.set_object_member(dict, "x", Variant::Integer(x));
    runtime.set_object_member(dict, "y", Variant::Integer(y));
    runtime.set_object_member(dict, "w", Variant::Integer(w));
    runtime.set_object_member(dict, "h", Variant::Integer(h));
    dict
}

/// Reads one of `Window`'s own numeric members (`left`, `top`, `width`,
/// `innerWidth`, …) through the dispatch path, so the engine's native
/// properties answer like they do for script.
pub(crate) fn window_number(runtime: &mut Runtime<KrkrHost>, window: ObjectHandle, name: &str) -> i64 {
    runtime
        .resolve_object_member(window, name)
        .ok()
        .and_then(|value| value.to_integer().ok())
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Per-object state
// ---------------------------------------------------------------------------

/// The reference keeps its per-window state in the native `WindowEx` instance
/// (`main.cpp:807-818`) and its per-menu-item state in `MenuItemEx`
/// (`main.cpp:1230-1235`). A TJS object here has no native instance to hang
/// them on, so the state lives in one hidden member of the object it belongs
/// to; nothing else reads it, and a script that never touches these members
/// never creates it.
const WINDOW_EX_STATE: &str = "__windowExState";

fn state_object(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
) -> Option<ObjectHandle> {
    let this = this_object(runtime, this_obj)?;
    if let Variant::Object(state) = runtime.object_member(this, WINDOW_EX_STATE) {
        return Some(state);
    }
    let state = runtime.alloc_ordinary_object();
    runtime.set_object_member(this, WINDOW_EX_STATE, Variant::Object(state));
    Some(state)
}

fn state_value(
    runtime: &Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    name: &str,
) -> Variant {
    let Some(this) = this_object(runtime, this_obj) else {
        return Variant::Void;
    };
    let Variant::Object(state) = runtime.object_member(this, WINDOW_EX_STATE) else {
        return Variant::Void;
    };
    runtime.object_member(state, name)
}

fn set_state_value(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    name: &str,
    value: Variant,
) {
    if let Some(state) = state_object(runtime, this_obj) {
        runtime.set_object_member(state, name, value);
    }
}

pub(crate) fn state_flag(runtime: &Runtime<KrkrHost>, this_obj: Option<ObjectHandle>, name: &str) -> bool {
    state_value(runtime, this_obj, name).is_truthy()
}

/// `DWORD bitHooks[0x0400 / 32]` (`main.cpp:818`): one bit per message number,
/// stored as a 32-element integer array.
const MESSAGE_HOOK_WORDS: usize = 0x0400 / 32;

/// WindowEx::WindowProc, main.cpp:490. Native callback arguments are signed
/// 32-bit values and the result must be known before the normal event runs.
pub(crate) fn dispatch_message(
    rt: &mut Runtime<KrkrHost>,
    window: ObjectHandle,
    message: i64,
    wparam: i64,
    lparam: i64,
) -> anyhow::Result<bool> {
    crate::classic_plugins::trace(rt, window, message, wparam, lparam);
    if message_result(rt, window, message, wparam, lparam)? != 0 || !rt.object_valid(window) {
        return Ok(true);
    }
    if !rt.host().loaded_plugins.contains("windowex.dll") {
        return Ok(false);
    }
    let (x, y) = (lparam & 65535, (lparam >> 16) & 65535);
    let (name, values) = match message {
        0x20 if state_flag(rt, Some(window), "enableNCMouseEvent") => {
            ("onNonCapMouseEvent", vec![x, y])
        }
        0x112 if wparam & 0xfff0 == 0xf030 => ("onMaximizeQuery", vec![]),
        0x112 if wparam & 0xfff0 == 0xf100 => ("onStartKeyMenu", vec![lparam, 0]),
        0x120 => (
            "onAccelKeyMenu",
            vec![wparam & 65535, (wparam >> 16) & 65535],
        ),
        5 if wparam == 1 => ("onMinimize", vec![]),
        5 if wparam == 2 => ("onMaximize", vec![]),
        0x13 => ("onShow", vec![]),
        6 => (
            "onActivateChanged",
            vec![wparam & 65535, (wparam >> 16) & 65535],
        ),
        0x211 => ("onEnterMenuLoop", vec![]),
        0x212 => ("onExitMenuLoop", vec![]),
        0xa0 => ("onNcMouseMove", vec![x, y, wparam, 0]),
        0xa1 | 0xa4 | 0xa7 => ("onNcMouseDown", vec![x, y, (message - 0xa1) / 3, wparam]),
        0xa2 | 0xa5 | 0xa8 => ("onNcMouseUp", vec![x, y, (message - 0xa2) / 3, wparam]),
        0x2a2 => ("onNcMouseLeave", vec![]),
        0x231 => ("onMoveSizeBegin", vec![]),
        0x232 => ("onMoveSizeEnd", vec![]),
        3 => ("onMove", vec![x, y]),
        _ => return Ok(false),
    };
    let Some(event) = WINDOW_EX_EVENTS.iter().find(|e| e.name == name) else {
        return Ok(false);
    };
    if event.deferred && !state_flag(rt, Some(window), name)
        || !member_in_class_chain(rt, window, name)
    {
        return Ok(false);
    }
    debug_assert_eq!(event.params as usize, values.len());
    let old = std::mem::replace(&mut rt.host_mut().can_suspend, false);
    let answer = rt.call_object_method_during_suspend(
        window,
        name,
        values.into_iter().map(Variant::Integer).collect(),
    );
    rt.host_mut().can_suspend = old;
    let answer = answer?;
    Ok(!rt.object_valid(window) || matches!(message, 0x20 | 0x112 | 0x120) && answer.is_truthy())
}

pub(crate) fn hit_code(rt: &Runtime<KrkrHost>, h: ObjectHandle, x: i64, y: i64) -> i64 {
    let hit = rt.host().windows.get(&h.0).map_or(0, |w| w.hit_code(x, y));
    if matches!(hit, 10..=17) && state_flag(rt, Some(h), "disableResize") {
        18
    } else {
        hit
    }
}

pub(crate) fn adjust_rect(
    rt: &mut Runtime<KrkrHost>,
    h: ObjectHandle,
    hit: i64,
) -> anyhow::Result<()> {
    let name = if hit == 2 { "onMoving" } else { "onResizing" };
    if !rt.object_valid(h) || !state_flag(rt, Some(h), name) || !member_in_class_chain(rt, h, name)
    {
        return Ok(());
    }
    let Some(w) = rt.host().windows.get(&h.0) else {
        return Ok(());
    };
    let ([x, y], [w, hgt]) = (w.origin, w.inner);
    let rect = rect_object(rt, x, y, w, hgt);
    if hit != 2 {
        let edge = match hit {
            10 => 1,
            11 => 2,
            12 => 3,
            13 => 4,
            14 => 5,
            15 => 6,
            16 => 7,
            17 => 8,
            _ => 0,
        };
        rt.set_object_member(rect, "type", Variant::Integer(edge));
    }
    let old = std::mem::replace(&mut rt.host_mut().can_suspend, false);
    let answer = rt.call_object_method_during_suspend(h, name, vec![Variant::Object(rect)]);
    rt.host_mut().can_suspend = old;
    if answer?.is_truthy() && rt.object_valid(rect) {
        let number = |key: &str| rt.object_member(rect, key).to_integer();
        let pos = [number("x")?, number("y")?];
        let size = [number("w")?.clamp(1, 16384), number("h")?.clamp(1, 16384)];
        rt.host_mut().place(h.0, pos, size);
    }
    Ok(())
}
pub(crate) fn message_result(
    rt: &mut Runtime<KrkrHost>,
    window: ObjectHandle,
    message: i64,
    wparam: i64,
    lparam: i64,
) -> anyhow::Result<i64> {
    if !rt.object_valid(window) {
        return Ok(0);
    }
    let Some(h) = state_value(rt, Some(window), "messageHooks").object_handle() else {
        return Ok(0);
    };
    let word = rt
        .array_elements(h)
        .and_then(|words| words.get((message >> 5) as usize))
        .and_then(|v| v.to_integer().ok())
        .unwrap_or(0);
    const CALLBACK: &str = "onWindowsMessageHook";
    if word & (1 << (message & 31)) == 0 || !member_in_class_chain(rt, window, CALLBACK) {
        return Ok(0);
    }
    let args = [message, wparam, lparam, 0].map(|n| Variant::Integer(n as i32 as i64));
    let old = rt.host().can_suspend;
    rt.host_mut().can_suspend = false;
    let answer = rt.call_object_method_during_suspend(window, CALLBACK, args.to_vec());
    rt.host_mut().can_suspend = old;
    answer
        .and_then(|v| v.to_integer())
        .map_err(|e| anyhow::anyhow!("{CALLBACK}: {e}"))
}

fn message_hook_words(
    runtime: &Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
) -> Vec<i64> {
    let mut words = match state_value(runtime, this_obj, "messageHooks") {
        Variant::Object(handle) => runtime
            .array_elements(handle)
            .map(|elements| {
                elements
                    .iter()
                    .map(|value| value.to_integer().unwrap_or(0))
                    .collect()
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    words.resize(MESSAGE_HOOK_WORDS, 0);
    words
}

fn store_message_hook_words(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    words: Vec<i64>,
) -> bool {
    let enabled = words.iter().any(|word| *word != 0);
    let array = runtime.alloc_array_object(
        words
            .into_iter()
            .map(Variant::Integer)
            .collect::<Vec<_>>(),
    );
    set_state_value(runtime, this_obj, "messageHooks", Variant::Object(array));
    enabled
}

/// `WindowEx::setMessageHookOnel` (`main.cpp:675-688`).
fn set_message_hook_one(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    on: bool,
    number: i64,
) -> bool {
    let index = (number / 32) as usize;
    let bit = 1i64 << (number % 32);
    let mut words = message_hook_words(runtime, this_obj);
    words[index] = if on {
        words[index] | bit
    } else {
        words[index] & !bit
    };
    store_message_hook_words(runtime, this_obj, words)
}

/// `WindowEx::setMessageHookAll` (`main.cpp:689-693`): every bit on or off,
/// and the returned flag is the requested state.
fn set_message_hook_all(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    on: bool,
) -> bool {
    let word = if on { -1 } else { 0 };
    store_message_hook_words(
        runtime,
        this_obj,
        vec![word; MESSAGE_HOOK_WORDS],
    );
    on
}

// ---------------------------------------------------------------------------
// Window._Notifications and the two notification lookups
// ---------------------------------------------------------------------------

const NOTIFICATIONS_MEMBER: &str = "_Notifications";

/// `WindowEx::_getNotificationVariant` (`main.cpp:726-805`): the table lives on
/// the global `Window` and is built once; a script that replaced
/// `Window._Notifications` owns the lookup from then on. A table that cannot be
/// produced raises the reference's `cache setup failed.` (`:698`, `:705`).
fn notification_table(runtime: &mut Runtime<KrkrHost>) -> Result<Variant> {
    let Some(window) = global_object(runtime, "Window") else {
        return Err(TjsError::runtime(CACHE_SETUP_FAILED));
    };
    if runtime.has_object_member(window, NOTIFICATIONS_MEMBER) {
        return Ok(runtime.object_member(window, NOTIFICATIONS_MEMBER));
    }
    let dict = runtime.alloc_dictionary_object();
    for (name, value) in WINDOW_NOTIFICATIONS {
        runtime.set_object_member(dict, *name, Variant::Integer(*value));
        runtime.set_object_member(
            dict,
            value.to_string(),
            Variant::String((*name).to_string()),
        );
    }
    runtime.set_object_member(window, NOTIFICATIONS_MEMBER, Variant::Object(dict));
    Ok(Variant::Object(dict))
}

/// `ncbPropAccessor::getIntValue(key, -1)` (`main.cpp:695-701`).
fn notification_number(runtime: &mut Runtime<KrkrHost>, name: &str) -> Result<i64> {
    let table = notification_table(runtime)?;
    let Some(table) = table.object_handle() else {
        return Ok(-1);
    };
    match runtime.resolve_object_member(table, name) {
        Ok(Variant::Void) | Err(_) => Ok(-1),
        Ok(Variant::Integer(value)) => Ok(value),
        // `ncbPropAccessor::getIntValue` converts through `(tjs_int)`, i.e.
        // TJS's own string→number conversion — `"0x10"` is 16 and `"5abc"` is 5
        // (`runtime/value.rs` `string_to_integer`), never Rust's `str::parse`.
        Ok(value) => Ok(as_integer_value(&value)),
    }
}

/// `ncbPropAccessor::getStrValue(number)`. The reverse entries are stored under
/// the decimal member name, which is also how this engine's VM resolves a
/// numeric index (`vm/dispatch.rs:278`), so `Window._Notifications[5]` and
/// `getNotificationName(5)` see the same member.
fn notification_name(runtime: &mut Runtime<KrkrHost>, number: i64) -> Result<String> {
    let table = notification_table(runtime)?;
    let Some(table) = table.object_handle() else {
        return Ok(String::new());
    };
    match runtime.resolve_object_member(table, &number.to_string()) {
        Ok(Variant::Void) | Err(_) => Ok(String::new()),
        Ok(Variant::String(value)) => Ok(value),
        Ok(value) => Ok(value.to_tjs_string().unwrap_or_default()),
    }
}

fn window_get_notification_num(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    let key = args
        .first()
        .map(Variant::to_tjs_string)
        .transpose()?
        .unwrap_or_default();
    Ok(Variant::Integer(notification_number(runtime, &key)?))
}

fn window_get_notification_name(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    let number = args
        .first()
        .map(Variant::to_integer)
        .transpose()?
        .unwrap_or(0);
    Ok(Variant::String(notification_name(runtime, number)?))
}

/// `WindowEx::checkExEvents` (`main.cpp:662-667`): the four deferred event
/// names are looked up once, when the script asks for the extended events.
/// The window stack checks the recorded flags when dispatching input.
fn window_register_ex_event(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    _args: Vec<Variant>,
) -> Result<Variant> {
    if let Some(this) = this_object(runtime, this_obj) {
        for event in WINDOW_EX_EVENTS.iter().filter(|event| event.deferred) {
            let present = member_in_class_chain(runtime, this, event.name);
            set_state_flag(runtime, Some(this), event.name, present);
        }
    }
    Ok(Variant::Void)
}

fn set_state_flag(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    name: &str,
    value: bool,
) {
    set_state_value(runtime, this_obj, name, Variant::Integer(i64::from(value)));
}

// ---------------------------------------------------------------------------
// Window members
// ---------------------------------------------------------------------------

// main.cpp:76-88 posts SC_* to a window. The shared host processes
// the logical placement and callbacks in the current input turn.
fn window_command(
    rt: &mut Runtime<KrkrHost>,
    this: Option<ObjectHandle>,
    command: i64,
    key: i64,
) -> Result<Variant> {
    if let Some(h) = window_instance(rt, this) {
        crate::window_stack::system_command(rt, h, command, key)
            .map_err(|e| TjsError::runtime(e.to_string()))?;
    }
    Ok(Variant::Void)
}
fn window_minimize(
    rt: &mut Runtime<KrkrHost>,
    this: Option<ObjectHandle>,
    _: Vec<Variant>,
) -> Result<Variant> {
    window_command(rt, this, 0xf020, 0)
}
fn window_maximize(
    rt: &mut Runtime<KrkrHost>,
    this: Option<ObjectHandle>,
    _: Vec<Variant>,
) -> Result<Variant> {
    window_command(rt, this, 0xf030, 0)
}
fn window_show_restore(
    rt: &mut Runtime<KrkrHost>,
    this: Option<ObjectHandle>,
    _: Vec<Variant>,
) -> Result<Variant> {
    window_command(rt, this, 0xf120, 0)
}
fn window_focus_menu_by_key(
    rt: &mut Runtime<KrkrHost>,
    this: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    window_command(
        rt,
        this,
        0xf100,
        args.first()
            .map(Variant::to_integer)
            .transpose()?
            .unwrap_or(0),
    )
}
// WM_SETICON applies the external icon again. Only setWindowIcon with
// an empty argument clears it. The retained title uses the client asset.
fn window_reset_window_icon(
    rt: &mut Runtime<KrkrHost>,
    this: Option<ObjectHandle>,
    _: Vec<Variant>,
) -> Result<Variant> {
    if let Some(window) = window_instance(rt, this) {
        dispatch_message(rt, window, 0x80, 0, 0).map_err(|e| TjsError::runtime(e.to_string()))?;
    }
    Ok(Variant::Void)
}
fn window_set_window_icon(
    rt: &mut Runtime<KrkrHost>,
    this: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    let path = icon_asset(rt, args.first())?;
    if let Some(w) = this.and_then(|h| rt.host_mut().windows.get_mut(&h.0)) {
        w.placement.icon = path.clone()
    }
    if args.get(1).is_some_and(Variant::is_truthy) {
        rt.host_mut().stack.application_icon = path
    }
    window_reset_window_icon(rt, this, vec![])
}
fn icon_asset(rt: &Runtime<KrkrHost>, arg: Option<&Variant>) -> Result<Option<String>> {
    let Some(Variant::String(file)) =
        arg.filter(|v| !matches!(v,Variant::String(s) if s.is_empty()))
    else {
        return Ok(None);
    };
    let storage = rt.host().storage()?;
    let path = storage
        .resolve(file)
        .ok_or_else(|| TjsError::runtime(FILE_NOT_FOUND))?;
    // The shared image provider decodes these formats on presentation.
    // Executable resource icons require a separate PE resource lookup.
    let bytes = storage
        .read_prefix(&path, 8)
        .map_err(|e| TjsError::runtime(e.to_string()))?;
    let valid = match path
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "ico" => bytes.starts_with(&[0, 0, 1, 0]),
        "png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "bmp" => bytes.starts_with(b"BM"),
        _ => false,
    };
    if !valid {
        return Err(TjsError::runtime("icon not found."));
    }
    Ok(Some(path))
}

fn window_get_window_rect(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    _args: Vec<Variant>,
) -> Result<Variant> {
    let Some(this) = window_instance(runtime, this_obj) else {
        return Ok(Variant::Void);
    };
    // `GetWindowRect` (`main.cpp:138-147`). `Window.left/top/width/height` are
    // the same outer rectangle: the official getters read `GetWindowRect`
    // (krkrz `src/core/environ/win32/TVPWindow.cpp:636-725`), and this engine's
    // window model stores them.
    let x = window_number(runtime, this, "left");
    let y = window_number(runtime, this, "top");
    let w = window_number(runtime, this, "width");
    let h = window_number(runtime, this, "height");
    Ok(Variant::Object(rect_object(runtime, x, y, w, h)))
}

fn window_get_client_rect(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    _args: Vec<Variant>,
) -> Result<Variant> {
    let Some(this) = window_instance(runtime, this_obj) else {
        return Ok(Variant::Void);
    };
    // `GetClientRect` + `ClientToScreen` (`main.cpp:150-163`).
    // `Window.innerWidth/innerHeight` is the client size in the official
    // interface (krkrz `src/core/visual/WindowIntf.cpp:1559` reads
    // `GetInnerWidth`, which is `GetClientRect().width`); the engine's window
    // has no non-client border, so the client origin is the window origin.
    let x = window_number(runtime, this, "left");
    let y = window_number(runtime, this, "top");
    let w = window_number(runtime, this, "innerWidth");
    let h = window_number(runtime, this, "innerHeight");
    Ok(Variant::Object(rect_object(runtime, x, y, w, h)))
}

fn window_get_normal_rect(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    let Some(this) = window_instance(runtime, this_obj) else {
        return Ok(Variant::Void);
    };
    // The canvas work area has no monitor offset.
    let _nofix = args.first().map(as_integer_flag).transpose()?.unwrap_or(false);
    if let Some(([x,y],[w,h]))=runtime.host().windows.get(&this.0).and_then(|w|w.placement.normal){
        return Ok(Variant::Object(rect_object(runtime,x,y,w,h)))
    }
    let x = window_number(runtime, this, "left");
    let y = window_number(runtime, this, "top");
    let w = window_number(runtime, this, "width");
    let h = window_number(runtime, this, "height");
    Ok(Variant::Object(rect_object(runtime, x, y, w, h)))
}

fn window_nc_hit_test(
    _runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    // `nonClientHitTest` (`main.cpp:332-339`): fewer than two parameters is a
    // count error, and both are converted before the message is sent.
    if args.len() < 2 {
        return Err(TjsError::bad_param_count());
    }
    let x=args[0].to_integer()?;
    let y=args[1].to_integer()?;
    let Some(h)=window_instance(_runtime,_this_obj) else {return Ok(Variant::Integer(0));};
    let code=message_result(_runtime,h,0x84,0,(x&65535)|((y&65535)<<16))
        .map_err(|e|TjsError::runtime(e.to_string()))?;
    Ok(Variant::Integer(if code!=0 {code} else {
        hit_code(_runtime,h,x,y)
    }))
}

fn window_set_message_hook(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    // `setMessageHook(on, ev)` (`main.cpp:341-362`). The flag is
    // `!!p[0]->AsInteger()`; `ev` is a notification *name* (without the `WM_`
    // prefix, e.g. `"SIZE"`) or a message number, and anything outside
    // `0..0x3FF` is `TJS_E_FAIL` (`:355`).
    let on = args.first().map(as_integer_flag).transpose()?.unwrap_or(false);
    let enabled = match args.get(1) {
        None => set_message_hook_all(runtime, this_obj, on),
        Some(event) => {
            let number = match event {
                Variant::String(name) => notification_number(runtime, name)?,
                other => other.to_integer()?,
            };
            if !(0..0x400).contains(&number) {
                return Err(tjs_fail());
            }
            set_message_hook_one(runtime, this_obj, on, number)
        }
    };
    Ok(Variant::Integer(i64::from(enabled)))
}

fn window_bring_to(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    _args: Vec<Variant>,
) -> Result<Variant> {
    if let Some(h)=window_instance(runtime,_this_obj) {runtime.host_mut().arrange(h.0,true);}
    Ok(Variant::Void)
}

fn window_send_to_back(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    _args: Vec<Variant>,
) -> Result<Variant> {
    if let Some(h)=window_instance(runtime,_this_obj) {runtime.host_mut().arrange(h.0,false);}
    Ok(Variant::Void)
}

fn window_reset_ex_system_menu(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    _args: Vec<Variant>,
) -> Result<Variant> {
    if let Some(h) = window_instance(runtime, _this_obj) {
        crate::menus::reset_system_menu(runtime, h)
    }
    Ok(Variant::Void)
}

pub(crate) fn caption_menu(
    rt: &mut Runtime<KrkrHost>,
    window: ObjectHandle,
    x: i64,
    y: i64,
) -> anyhow::Result<()> {
    if rt.host().loaded_plugins.contains("windowex.dll") {
        let list = state_value(rt, Some(window), "exSystemMenu").object_handle();
        crate::menus::system_menu(rt, window, list, [x, y])?;
    }
    Ok(())
}

// krkr2 dec49af9 windowEx/main.cpp:711-724, 860-936. CopyLayerToBitmap
// uses a 24-bit DIB at the source's left/top. Freeze only the image plane.
fn window_set_overlay_bitmap(
    runtime: &mut Runtime<KrkrHost>,
    this: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    let window = window_instance(runtime, this).ok_or_else(tjs_fail)?;
    let previous = runtime
        .host()
        .windows
        .get(&window.0)
        .ok_or_else(tjs_fail)?
        .overlay;
    if let Some(h) = previous {
        let old=runtime.host_mut().layer_mut(h)?;
        old.visible=false;
        old.dirty=true;
    }
    let Some(source) = args.first().and_then(Variant::object_handle) else {
        if let Some(h) = previous {
            runtime.host_mut().invalidate_layer(h.0);
        }
        return Ok(Variant::Void);
    };
    if !object_is_instance_of(runtime, source, "Layer") {
        return Err(tjs_fail());
    }
    let l = runtime.host().layer(source)?;
    if !l.has_image {
        return Err(tjs_fail());
    }
    let (id, width, height, x, y) = (l.slot, l.image_width, l.image_height, l.left, l.top);
    let overlay = if let Some(h) = previous {
        h
    } else {
        let h = runtime.alloc_ordinary_object();
        runtime.host_mut().reserve_layer(h, window.0)?;
        runtime
            .host_mut()
            .windows
            .get_mut(&window.0)
            .unwrap()
            .overlay = Some(h);
        h
    };
    let host = runtime.host_mut();
    host.reset_surface(overlay, width, height, [0, 0, 0, 255])?;
    let l = host.layer_mut(overlay)?;
    l.constructed = true;
    l.visible = true;
    l.left = x;
    l.top = y;
    l.width = width;
    l.height = height;
    let dest = l.slot;
    host.canvas_op(
        serde_json::json!({"op":"copy","source":id,"destination":dest,
        "rect":[0,0,width,height],"position":[0,0],"opacity":255,"atop":"copy"}),
    );
    Ok(Variant::Void)
}

/// `Window`'s property getters (`main.cpp:193-330`).
fn window_property_get(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    name: &'static str,
) -> Result<Variant> {
    match name {
        "maximizeBox"|"minimizeBox"|"maximized"|"minimized"=>{
            let value=this_obj.and_then(|h|runtime.host().windows.get(&h.0)).is_some_and(|w|match name{
                "maximizeBox"=>w.placement.maximize_box,
                "minimizeBox"=>w.placement.minimize_box,
                "maximized"=>w.placement.mode==2,
                _=>w.placement.mode==1,
            });
            Ok(Variant::Integer(value.into()))
        }
        // The three flags the reference stores in its native instance
        // (`main.cpp:258`, `:271`, `:322`, `:1243-1245`); they start false.
        "disableResize" | "disableMove" | "enableNCMouseEvent" => {
            Ok(Variant::Integer(i64::from(state_flag(runtime, this_obj, name))))
        }
        // `getExSystemMenu` hands back the stored object; a write of a
        // non-object leaves the reference's member NULL, which reads as void
        // (`main.cpp:289-293`, `:301`).
        "exSystemMenu" => Ok(match state_value(runtime, this_obj, name) {
            value @ (Variant::Object(_) | Variant::Closure(_)) => value,
            _ => Variant::Void,
        }),
        _ => Ok(Variant::Void),
    }
}

/// `Window`'s property setters (`main.cpp:193-330`).
fn window_property_set(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    name: &'static str,
    value: Variant,
) -> Result<()> {
    match name {
        // `setDisableResize`/`setDisableMove`/`setEnNCMEvent` store
        // `!!p[0]->AsInteger()` (`main.cpp:261-266`, `:274-280`, `:325-330`);
        // the value only influences message handling.
        "disableResize" | "disableMove" | "enableNCMouseEvent" => {
            set_state_flag(runtime, this_obj, name, as_integer_flag(&value)?);
        }
        "maximizeBox"|"minimizeBox"|"maximized"|"minimized"=>{
            let enabled=as_integer_flag(&value)?;
            if let Some(w)=this_obj.and_then(|h|runtime.host_mut().windows.get_mut(&h.0)){
                match name{
                    "maximizeBox"=>w.placement.maximize_box=enabled,
                    "minimizeBox"=>w.placement.minimize_box=enabled,
                    _=>{
                        let max=name=="maximized";
                        if enabled!=(w.placement.mode==if max {2}else{1}){
                            window_command(runtime,this_obj,if !enabled{0xf120}else if max{0xf030}else{0xf020},0)?;
                        }
                    }
                }
            }
        }
        // `setExSystemMenu` (`main.cpp:294-304`) keeps the script object and
        // rebuilds the menu from it on the next caption request.
        "exSystemMenu" => {
            let stored = match value {
                value @ (Variant::Object(_) | Variant::Closure(_)) => value,
                _ => Variant::Void,
            };
            set_state_value(runtime, this_obj, "exSystemMenu", stored);
            if let Some(h)=this_obj{crate::menus::reset_system_menu(runtime,h)}
        }
        _ => {}
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// MenuItem members
// ---------------------------------------------------------------------------

/// `MenuItem`'s property getters (`main.cpp:1116-1142`).
fn menu_item_property_get(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    name: &'static str,
) -> Result<Variant> {
    match name {
        // `getRightJustify` answers `rj > 0`, and the reference's instance
        // initializes `rj` to -1, so an untouched item reads false
        // (`main.cpp:1117`, `:1222`).
        "rightJustify" => Ok(Variant::Integer(i64::from(state_flag(runtime, this_obj, name)))),
        // `getBmpSelect` (`main.cpp:1136-1142`): an empty slot is 0, a Win32
        // handle value reads back as itself, and a Layer-derived bitmap reads
        // -1.
        _ => Ok(Variant::Integer(menu_item_bitmap_value(&state_value(
            runtime, this_obj, name,
        )))),
    }
}

fn menu_item_bitmap_value(state: &Variant) -> i64 {
    match state {
        Variant::Integer(value) => *value,
        Variant::Object(_) | Variant::Closure(_) => -1,
        _ => 0,
    }
}

/// `MenuItem`'s property setters (`main.cpp:1118-1165`).
fn menu_item_property_set(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    name: &'static str,
    value: Variant,
) -> Result<()> {
    match name {
        "rightJustify" => {
            // `setRightJustify` (`main.cpp:1118-1122`) coerces with
            // `AsInteger`, stores the flag and then updates the Win32 menu
            // item and the menu bar — `updateMenuItemInfo` throws
            // `Cannot get parent menu.` when the item has no parent `HMENU`
            // (`:1188-1197`), which no engine object has, so the flag is kept
            // and the update is reported as a gap.
            set_state_flag(runtime, this_obj, name, as_integer_flag(&value)?);
        }
        _ => {
            let stored = match &value {
                // `setBmpSelect` (`main.cpp:1143-1165`) stores
                // `(HBITMAP)v.AsInteger()` for void, integer and string
                // arguments — TJS's conversion, so the string `"0x10"` stores
                // 16…
                Variant::Void => Variant::Integer(0),
                Variant::Integer(number) => Variant::Integer(*number),
                Variant::String(_) => Variant::Integer(as_integer_value(&value)),
                Variant::Object(_) | Variant::Closure(_) => {
                    let Some(layer) = value.object_handle() else {
                        return Ok(());
                    };
                    // …throws for an object that is not a `Layer`…
                    if !object_is_instance_of(runtime, layer, "Layer") {
                        return Err(TjsError::runtime(NO_LAYER_OBJECT));
                    }
                    // …and converts a `Layer` to a bitmap handle, whose slot
                    // reads back as -1 (`main.cpp:1139`, `:1152-1161`).
                    Variant::Object(layer)
                }
                // A real (or any other type) matches no case, so the slot ends
                // up empty and reads 0.
                _ => Variant::Void,
            };
            if let Some(h)=this_object(runtime,this_obj) {crate::menus::set_bitmap(runtime,h,name,&stored)?;}
            set_state_value(runtime, this_obj, name, stored);
        }
    }
    Ok(())
}

fn menu_item_popup_ex(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    crate::menus::popup(runtime, this_obj, args, true)
}

// ---------------------------------------------------------------------------
// Pad / Console
// ---------------------------------------------------------------------------

fn pad_register_ex_event(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    _args: Vec<Variant>,
) -> Result<Variant> {
    // The original hook forwards SC_CLOSE before the default close and ignores
    // the callback's return value. The shared editor viewport owns that event;
    // no HWND scan, userdata pointer or native window-procedure replacement.
    crate::native_pad::register_ex(runtime,this_obj)
}

fn console_restore_maximize(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    _args: Vec<Variant>,
) -> Result<Variant> {
    // `ConsoleEx::restoreMaximize` (`main.cpp:1511-1517`) reports whether a
    // console window exists; without one it answers false.
    log_gap_once(runtime, "Debug.console.restoreMaximize", CAP_CONSOLE);
    Ok(Variant::Integer(0))
}

fn console_maximize(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    _args: Vec<Variant>,
) -> Result<Variant> {
    // `ConsoleEx::maximize` (`main.cpp:1518-1524`).
    log_gap_once(runtime, "Debug.console.maximize", CAP_CONSOLE);
    Ok(Variant::Integer(0))
}

fn console_get_rect(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    _args: Vec<Variant>,
) -> Result<Variant> {
    // `ConsoleEx::getRect` (`main.cpp:1574-1583`): a failed `GetWindowRect`
    // leaves the result cleared.
    log_gap_once(runtime, "Debug.console.getRect", CAP_CONSOLE);
    Ok(Variant::Void)
}

fn console_set_pos(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    // `ConsoleEx::setPos` (`main.cpp:1585-1604`).
    if args.len() < 2 {
        return Err(TjsError::bad_param_count());
    }
    let _x = args[0].to_integer()?;
    let _y = args[1].to_integer()?;
    log_gap_once(runtime, "Debug.console.setPos", CAP_CONSOLE);
    Ok(Variant::Void)
}

fn console_get_placement(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    _args: Vec<Variant>,
) -> Result<Variant> {
    // `ConsoleEx::getPlacement` (`main.cpp:1526-1547`).
    log_gap_once(runtime, "Debug.console.getPlacement", CAP_CONSOLE);
    Ok(Variant::Void)
}

fn console_set_placement(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    // `ConsoleEx::setPlacement` (`main.cpp:1549-1572`): the count and the
    // dictionary type are checked before the window is touched.
    let Some(dict) = args.first() else {
        return Err(TjsError::bad_param_count());
    };
    if dict.object_handle().is_none() {
        return Err(TjsError::invalid_param());
    }
    log_gap_once(runtime, "Debug.console.setPlacement", CAP_CONSOLE);
    Ok(Variant::Integer(0))
}

fn console_bring_after(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    _args: Vec<Variant>,
) -> Result<Variant> {
    // `ConsoleEx::bringAfter` (`main.cpp:1605-1618`).
    log_gap_once(runtime, "Debug.console.bringAfter", CAP_CONSOLE);
    Ok(Variant::Void)
}

// ---------------------------------------------------------------------------
// System members
// ---------------------------------------------------------------------------

fn system_get_display_monitors(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    // `getDisplayMonitors(x, y, w, h)` (`main.cpp:1826-1849`): zero or four
    // parameters, anything else is a count error, and the four are converted
    // before the enumeration.
    if !matches!(args.len(), 0 | 4) {
        return Err(TjsError::bad_param_count());
    }
    for value in &args {
        let _ = value.to_integer()?;
    }
    // The presenting host's display is the one monitor (canvas when the host
    // has no display model).
    let info = monitor_info(runtime);
    Ok(Variant::Object(runtime.alloc_array_object(vec![info])))
}

/// windowEx `MONITORINFOEX` dictionary: `monitor` and `work` rectangles as
/// `%[x, y, w, h]`, `primary`, `name`.
fn monitor_info(runtime: &mut Runtime<KrkrHost>) -> Variant {
    let ([sw, sh], work) = runtime.host().display_rects();
    let rect = |runtime: &mut Runtime<KrkrHost>, r: [i64; 4]| {
        let d = runtime.alloc_dictionary_object();
        for (k, v) in ["x", "y", "w", "h"].into_iter().zip(r) {
            runtime.set_object_member(d, k, Variant::Integer(v));
        }
        Variant::Object(d)
    };
    let monitor = rect(runtime, [0, 0, sw, sh]);
    let work = rect(runtime, work);
    let d = runtime.alloc_dictionary_object();
    runtime.set_object_member(d, "monitor", monitor);
    runtime.set_object_member(d, "work", work);
    runtime.set_object_member(d, "primary", Variant::Integer(1));
    runtime.set_object_member(d, "name", Variant::String("CrySirror".into()));
    Variant::Object(d)
}

fn system_get_monitor_info(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    // `getMonitorInfo(near, …)` (`main.cpp:1852-1893`). `near` is read before
    // the parameter count is checked. Preserve the original IsInstanceOf
    // truthiness bug below: TJS_S_FALSE is 2, not zero.
    let near = if args.is_empty() {
        false
    } else {
        args[0].to_integer()? != 0
    };
    match args.len() {
        0 => {}
        2 => {
            let object=args[1].object_handle().ok_or_else(TjsError::invalid_param)?;
            if !object_is_instance_of(runtime,object,"Window") {
                // main.cpp:1867 tests IsInstanceOf's HRESULT as a boolean:
                // S_FALSE == 2 still passes. GetHWND ignores a missing member
                // and converts its initially-void value to zero (main.cpp:47).
                // A NULL handle with DEFAULTTONEAREST selects the primary
                // display; DEFAULTTONULL returns no monitor. This uses only
                // the client-owned display model, never an OS HWND lookup.
                let handle=runtime.resolve_object_member(object,"HWND")?.to_integer()?;
                if handle!=0 {return Err(crate::natives::unsupported("System.getMonitorInfo","foreign native window handles"));}
                if !near {return Ok(Variant::Void);}
            }
        }
        3 => {
            let _x = args[1].to_integer()?;
            let _y = args[2].to_integer()?;
        }
        5 => {
            for value in &args[1..5] {
                let _ = value.to_integer()?;
            }
        }
        _ => return Err(TjsError::bad_param_count()),
    }
    // Every point maps to the host's single display.
    Ok(monitor_info(runtime))
}

fn system_get_cursor_pos(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    _args: Vec<Variant>,
) -> Result<Variant> {
    // The adapter's desktop is the client-scoped virtual window, as used by
    // getClientRect/Window.left/top. InputFrame is in logical canvas pixels;
    // convert to that window's client size. This does not query an OS-global
    // cursor or expose another client's input.
    let Some((&id, window)) = runtime.host().windows.iter().find(|(_, w)| w.visible) else {
        return Ok(Variant::Void);
    };
    let inner = window.inner;
    let input = runtime.host().input;
    let canvas = runtime.host().canvas;
    let window = ObjectHandle(id);
    let x = window_number(runtime, window, "left")
        + i64::from(input.pointer_x) * inner[0] / i64::from(canvas[0]);
    let y = window_number(runtime, window, "top")
        + i64::from(input.pointer_y) * inner[1] / i64::from(canvas[1]);
    let point = runtime.alloc_dictionary_object();
    runtime.set_object_member(point, "x", Variant::Integer(x));
    runtime.set_object_member(point, "y", Variant::Integer(y));
    Ok(Variant::Object(point))
}

fn system_set_cursor_pos(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    // `setCursorPos(x, y)` (`main.cpp:1909-1918`): two parameters required, and
    // the answer is whether the platform call succeeded.
    if args.len() < 2 {
        return Err(TjsError::bad_param_count());
    }
    let _x = args[0].to_integer()?;
    let _y = args[1].to_integer()?;
    log_gap_once(runtime, "System.setCursorPos", CAP_CURSOR);
    Ok(Variant::Integer(0))
}

fn system_get_system_metrics(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    // `getSystemMetrics(index)` (`main.cpp:1919-1974`): the index is the `SM_*`
    // name without its prefix, case-insensitive; anything unknown, empty or
    // non-string is `TJS_E_INVALIDPARAM`, and the table is built on first use
    // as `System.metrics`.
    let Some(key) = args.first() else {
        return Err(TjsError::bad_param_count());
    };
    let Variant::String(key) = key else {
        return Err(TjsError::invalid_param());
    };
    if key.is_empty() {
        return Err(TjsError::invalid_param());
    }
    let key = key.to_ascii_uppercase();
    let metrics = system_metrics_table(runtime)?;
    // `ncbPropAccessor::getIntValue(key, -1)` (`main.cpp:1970`): a name that is
    // not in the table reads back as -1 (this engine's Dictionary miss reads as
    // void) and is rejected right after.
    let index = match runtime.resolve_object_member(metrics, &key) {
        Ok(Variant::Integer(value)) => value,
        Ok(Variant::Void) | Err(_) => -1,
        Ok(value) => value.to_integer().unwrap_or(0),
    };
    if index < 0 {
        return Err(TjsError::invalid_param());
    }
    match host_metric_value(runtime, this_obj, index) {
        Some(value) => Ok(Variant::Integer(value)),
        None => {
            log_gap_once(runtime, "System.getSystemMetrics", CAP_METRICS);
            Ok(Variant::Integer(0))
        }
    }
}

/// `System.metrics` (`main.cpp:1936-1968`), cached on the `System` object the
/// way the reference caches it.
fn system_metrics_table(runtime: &mut Runtime<KrkrHost>) -> Result<ObjectHandle> {
    let Some(system) = global_object(runtime, "System") else {
        return Err(tjs_fail());
    };
    if runtime.has_object_member(system, "metrics") {
        return runtime
            .object_member(system, "metrics")
            .object_handle()
            .ok_or_else(TjsError::invalid_param);
    }
    let dict = runtime.alloc_dictionary_object();
    for (name, value) in SYSTEM_METRICS {
        runtime.set_object_member(dict, *name, Variant::Integer(*value));
    }
    runtime.set_object_member(system, "metrics", Variant::Object(dict));
    Ok(dict)
}

/// The metrics this engine can answer. It publishes the screen and
/// virtual-desktop geometry on `System` (`engine.rs:4395-4413`), which are
/// exactly `SM_CXSCREEN`/`SM_CYSCREEN` and the four virtual-screen metrics;
/// every other index has no host source yet.
fn host_metric_value(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    index: i64,
) -> Option<i64> {
    let member = match index {
        0 => "screenWidth",
        1 => "screenHeight",
        76 => "desktopLeft",
        77 => "desktopTop",
        78 => "desktopWidth",
        79 => "desktopHeight",
        _ => return None,
    };
    let system = this_object(runtime, this_obj).or_else(|| global_object(runtime, "System"))?;
    runtime
        .object_member(system, member)
        .to_integer()
        .ok()
}

pub(crate) fn system_read_env_value(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    // `readEnvValue(name)` (`main.cpp:1977-1996`): a missing, non-string or
    // empty name is rejected, an unset variable reads as void.
    let Some(name) = args.first() else {
        return Err(TjsError::bad_param_count());
    };
    let Variant::String(name) = name else {
        return Err(TjsError::invalid_param());
    };
    if name.is_empty() {
        return Err(TjsError::invalid_param());
    }
    Ok(match crate::system_ex::env_value(runtime.host(), name) {
        Some(value) => Variant::String(value),
        None => Variant::Void,
    })
}

pub(crate) fn system_expand_env_string(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    // `expandEnvString(text)` (`main.cpp:1998-2015`) runs
    // `ExpandEnvironmentStrings`: `%name%` is replaced when the variable
    // exists and left as written when it does not.
    let Some(text) = args.first() else {
        return Err(TjsError::bad_param_count());
    };
    let text = match text {
        Variant::String(value) => value.clone(),
        value => value.to_tjs_string().unwrap_or_default(),
    };
    let host = runtime.host();
    Ok(Variant::String(expand_environment_variables(&text, |name| {
        crate::system_ex::env_value(host, name)
    })))
}

pub(crate) fn expand_environment_variables(
    text: &str,
    lookup: impl Fn(&str) -> Option<String>,
) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        result.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            // A variable name: `%name%`.
            Some(end) if end > 0 => {
                let name = &after[..end];
                match lookup(name) {
                    Some(value) => result.push_str(&value),
                    // An undefined name keeps its `%…%` spelling.
                    None => result.push_str(&rest[start..start + end + 2]),
                }
                rest = &after[end + 1..];
            }
            // A lone `%` (or `%%`) is not a variable reference.
            _ => {
                result.push('%');
                rest = after;
            }
        }
    }
    result.push_str(rest);
    result
}

fn system_set_application_icon(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    runtime.host_mut().stack.application_icon=icon_asset(runtime,args.first())?;
    Ok(Variant::Void)
}

fn system_set_iconic_preview(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    // `setIconicPreview(iconic)` (`main.cpp:2046-2073`) answers whether
    // `DwmSetWindowAttribute` succeeded; without the DWM API that is false,
    // which is also what it returns on Windows XP.
    let _iconic = args[0].is_truthy();
    log_gap_once(runtime, "System.setIconicPreview", CAP_WINDOW_OPS);
    Ok(Variant::Integer(0))
}

fn system_get_double_click_time(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    _args: Vec<Variant>,
) -> Result<Variant> {
    // `GetDoubleClickTime()` (`main.cpp:2076`). The engine has no host setting
    // for it, so the documented default answers (`manual.tjs:519-525`).
    log_gap_once(runtime, "System.getDoubleClickTime", CAP_METRICS);
    Ok(Variant::Integer(500))
}

fn system_breathe(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    _args: Vec<Variant>,
) -> Result<Variant> {
    // `TVPBreathe()` pumps the platform message queue with events disabled
    // (`EventImpl.cpp:76-94`); the host owns message pumping here.
    log_gap_once(runtime, "System.breathe", CAP_MESSAGE_CHANNEL);
    Ok(Variant::Void)
}

fn system_is_breathing(
    _runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    _args: Vec<Variant>,
) -> Result<Variant> {
    // `TVPGetBreathing()` is only true while a `breathe()` call is on the
    // stack, which a script calling it directly can never observe.
    Ok(Variant::Integer(0))
}

fn system_clear_graphic_cache(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    _args: Vec<Variant>,
) -> Result<Variant> {
    // The engine registers its own `System.clearGraphicCache`
    // (`native/system.rs`), so this handler is only reached if that ever goes
    // away.
    log_gap_once(runtime, "System.clearGraphicCache", CAP_WINDOW_OPS);
    Ok(Variant::Void)
}

pub(crate) fn system_get_about_string(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    _args: Vec<Variant>,
) -> Result<Variant> {
    // `TVPGetAboutString()` (`MsgIntf.cpp:163-177`) renders the engine's own
    // version resource plus the important log; this engine has no such
    // resource, so it answers its own identity.
    log_gap_once(runtime, "System.getAboutString", CAP_METRICS);
    Ok(Variant::String(
        "CrySirror".to_string(),
    ))
}

fn system_get_cpu_type(
    runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    _args: Vec<Variant>,
) -> Result<Variant> {
    // `TVPGetCPUType()` returns the `TVP_CPU_HAS_*` feature bits of the host
    // CPU (`DetectCPU.cpp:372-376`); no such detection exists engine-side yet.
    log_gap_once(runtime, "System.getCPUType", CAP_METRICS);
    Ok(Variant::Integer(0))
}

// ---------------------------------------------------------------------------
// Scripts members
// ---------------------------------------------------------------------------

/// `Scripts.outputErrorLogOnEval` (`main.cpp:2108-2115`): the reference keeps a
/// process-wide static, initialized to true, and `setEvalErrorLog` answers the
/// value it replaced. The flag is stored on the `Scripts` object here, which is
/// the per-runtime equivalent of that static.
const EVAL_ERROR_LOG_STATE: &str = "evalErrorLog";

fn scripts_set_eval_error_log(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    let previous = match state_value(runtime, this_obj, EVAL_ERROR_LOG_STATE) {
        Variant::Void => Variant::Integer(1),
        value => value,
    };
    let enabled = args[0].is_truthy();
    set_state_value(
        runtime,
        this_obj,
        EVAL_ERROR_LOG_STATE,
        Variant::Integer(i64::from(enabled)),
    );
    Ok(previous)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

