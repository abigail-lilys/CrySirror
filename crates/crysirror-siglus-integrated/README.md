# Siglus

Mode: `integrated`. CrySirror registers `siglus` and uses `siglus_scene_vm`
with `embedded` on Windows, Linux and macOS.
The desktop uses the upstream host for the standard Scene.pck and Gameexe.dat pair. Explicit localized pairs, nonstandard bootstrap paths and console sessions retain the workspace port.

The embedded worker uses the supplied resource capability, font, local save directory, host texture and PCM sink. Page Up, Page Down, Insert, plus and minus use the upstream generic key representation. Its raw virtual-key table lacks these five entries.

See the [desktop update procedure](../../docs/INTEGRATED_ENGINES.md) and
[retained source provenance](UPSTREAM.md).

## Host boundary

`adapter.rs` creates and drives the complete runtime on one session worker.
Only one native frame is outstanding. Input is queued while a frame is pending;
the host receives complete immutable frames and stereo 48 kHz float PCM.
The native Kira mixer has a session-owned pull backend and opens no audio device.
Static sound completion and lip sync follow the mixer's playback state and
sample position. Each session admits one voice decode at a time. Replacing
a request cancels its result and retains only the newest pending voice. The
decoder receives the game read root and joins on teardown. Decoded voices
are cached by number and playback rate up to 24 entries and 16 MiB.

TIMEWAIT and TIMEWAIT_KEY advance once per host tick, before the script
resumes. Repeated polls consume no time. A wait started by the resumed
script begins with its full duration. The timeout result for TIMEWAIT_KEY
is zero. Decide and cancel return one and minus one respectively.
MWND fades, message reveal and automatic page turns use elapsed host time.
History, menus, modal prompts and load wipes pause this clock. Each window
keeps its sprites and animation across changes of focus. Skipping a wait
finishes the target window or stage. END_CLOSE completes a pending close.
The script's animation flags override user preferences. If the script
sets both flags, CrySirror gives OFF priority.

Auto mode waits for reveal to finish, then adds the minimum delay to
the character count times the per-character delay. Scripts can set the
count for graphical messages. Instant display still requires a decision
unless auto mode or skip is active. Temporary SCRIPT settings stay out of
`config.sav`. SYSCOM exposes a window/fullscreen flag and one scale value.
Unrelated configuration edits preserve the native screen mode and separate
horizontal and vertical scales.

The worker queues input changes while rendering. A desktop host with a
controller backend supplies physical keyboard and pointer input separately
from the gamepads. Siglus combines simultaneous gamepad holds in one
`JOYPAD` array and pairs releases with the bindings active on press.
Hosts without device samples use the logical button frame. Script cursor
moves update VM input and use the client's pointer service where available.
The physical key code remains available to `KEY[vk]` even when
`SCRIPT.SET_KEY_DISABLE` masks a shortcut. The masked press cannot trigger
a system action if the script enables the key before release. The input
manual's typing example uses this to poll O (79). X and Z map to decide
and cancel outside the editor. The editor retains its text shortcuts.
On a P press the worker supplies the dialogue or the highlighted history
row to the owner's desktop clipboard provider. Speaker and message occupy
separate lines. Writes run in order with at most one newer copy queued.
Headless sessions have no system clipboard access.

Counter waits resolve the current counter on each tick. Game time advances
at 32× during skip, while audio keeps its playback rate. The owner can be
the main script, EXCALL, a frame action or an object channel. Removing the
owner releases its wait. Saving the main script writes its own counters
and channels. An untouched channel list takes its size from Gameexe.
An explicit resize to zero survives a save and reload.

The world array uses its absolute end offset and count to identify the
record width. Short records use 48 bytes. Early and indexed records use
428 bytes. The 424-byte layout omits the XZ orbit event, while the
444-byte layout stores it. A nonuniform array or an incompatible width
stops loading before the reader advances to the next section.

MWND selections use message glyphs for display and the inverse window
transform for pointer hits. The Siglus manual sections 選択肢 and 選択肢の制御コード
define a zero-based script index and -1 for cancellation. State 0 collapses
the row, state 1 enables it, state 2 displays it without input and state 3
reserves a blank row. The original indices survive all four layouts.
SEL uses the configured selection window. SELMSG uses the current window.
Wrapped choices keep all their lines in one input wait. In vertical mode
the hit box starts at the leftmost column and the first glyph stays at
the right. Dialogue still pauses at the configured page boundary.

For SELBTN, READY prepares item-local glyphs using the full-width cell
count, spacing and anchor in the button template (ボタン選択肢).
START reveals the prepared items. Native slots carry the current button
parameters, per-item filenames and glyph positions. Reloading a prepared
choice preserves its animation timings and layout even if Gameexe changes.
On START, wholly hidden labels from older CrySirror READY saves become
visible. Partly revealed labels retain their individual visibility flags.

As described in セーブポイント and 選択肢ポイント, the automatic selection
save precedes CD_COMMAND consuming its arguments. On a decision the script
pump delivers the result and publishes that checkpoint as the selection
point before the next instruction. RETURN_TO_SEL runs the saved command
again so the player can choose another branch. Explicit SELPOINT uses
the current savepoint. STACK_SELPOINT holds a candidate across intervening
savepoints until DROP_SELPOINT promotes it. Normal, quick and end slots
store selection streams as flat child envelopes matched by native time ID.
The current stream names the active decisions. Earlier decisions remain
in the same table so a second return during a reopened choice can reach
the preceding choice. Matching consumes equal time IDs in table order.
A new selection keeps the most recent entries that fit the local save
limits and logs a warning if it has to shorten the history.

The script's CHECK commands, object buttons and fallback system menu
share the same availability checks. Saving needs a savepoint, returning
needs a resolved decision, and message history needs a visible entry.
Script restrictions apply to history and read skip. GET commands for
enable flags still report the configured flags.

For numbered saves, the システムコマンド manual defines 0 for a skipped
save and 1 for a completed save. An overwrite prompt holds the script's
integer result until the player declines or the matching slot is written.
Normal commands accept absolute slot numbers. Quick commands use relative
indices. END_SAVE and END_LOAD take the warning flag as their first argument.

The host processes confirmed slot requests before resuming the old script.
After a successful file load, the optional Gameexe `LOAD_AFTER_CALL` scene
runs as a system call over the restored caller. Its RETURN resumes the
saved expression. Inner loads, message history and selection jumps keep
their own control flow. A missing configured callback reports its name.

The Gameexe システム音の設定 table reserves sounds 4 through 7 for save,
load, title and return to selection. A requested save sound follows the
write. A requested load sound follows restoration of the saved audio state.
A declined confirmation triggers neither sound nor transition. For loads
with fade enabled, the host uses `LOAD.WIPE` for both halves. It advances
the wipe on host time while script execution and frame actions are paused.
The outgoing stage fades to black before the restore. The restored stage
fades in before the next instruction. Returning to the title and exiting
use only the outgoing half. `NO_WIPE_ANIME` suppresses these transitions.

Internal save slots hold length-prefixed local streams. Clearing a slot keeps
the numbers of later slots stable. The host applies the same 65,536-entry
allocation limit to internal and selection tables. Inner streams and their
length words share the 128 MiB unpacked save budget. Invalid script indices
return zero without changing another slot. A copy shares the selection
table and pending STACK_SELPOINT candidate captured at its savepoint.
Within a session, SAVEPOINT freezes each inner slot's bindings with the
stream. Copying or clearing a live slot leaves that snapshot intact. Inner
loads, message history jumps and RETURN_TO_SEL restore the captured slot
bindings after validating the continuation. Nested slots keep their own
choice tables even when two decisions have identical time IDs. Loading
an inner slot restores its pending candidate for a later DROP_SELPOINT.

Inner and history budgets include the reachable slot tables, pending
candidates and their dependencies. Each admission counts shared records
once. Budget checks and cleanup walk nested bindings iteratively. These
bindings add no records to the original format. On disk, inner streams
refer to the outer file's flat table by time ID. File loads bind that
table to occupied slots without activating decisions absent from the
current stream.

Native stage, child and message-window objects carry 19 bytes of GAN
playback state immediately after the animation name. Stage tables count
disabled slots but omit their records according to Gameexe USE and SAVE
settings. The reader accepts a table only at its declared end. For current
streams it can retry the compact layout written by earlier CrySirror builds,
which included every slot and omitted GAN playback state. Restoring a
FARCALL requires both the active scene and its caller. A FARCALL to a
different label in the same scene keeps its own scene cursor. At the end
of that scene, execution resumes at the saved caller. GOSUB and GOSUBSTR
use the current cursor and keep their return positions in the call list.

The VM resolves `call[0]` to the active call and `call[1]` to its caller.
The selected frame owns its L and K variables and declared properties.
Inline callbacks restore the caller's scene, line, position and return
form together. Object and frame-action parameters keep the same element
path for plain reads, member dispatch and native save serialization.

MSGBK.HISTORY_CNT bounds the message ring from the first insertion.
Loading keeps the most recent entries in order, their seven-word save IDs
and the open message that can still receive additional voice numbers.
MESSAGE_BACK_SAVE.CNT and INTERVAL enable a separate session history of
message snapshots. Each auto save records the interval counter after
consuming the current message, including messages between jump points.
Rewinding resumes that counter even after the ring has wrapped.
The script worker retains up to the configured count
within the ring and a stream budget of 128 MiB on desktop, 64 MiB on
Switch and 16 MiB on Vita. Shared selection streams count toward each
snapshot for admission, including a pending STACK_SELPOINT candidate.
A history jump restores that candidate and discards later points only after
the target loads. The oldest points expire first. A normal load,
restart, append change or CLEAR_MSGBK discards the live points. Only the
original message records go to disk. The load icon and MSG_CLICK_ACTION=2
require a matching live point. LOAD_CALL can use MSG_BACK_LOAD to confirm
the selected jump. Cancelling returns to the history window.

The close, scroll, slider, voice and load controls use the ACTION
and SE fields of their MSGBK_ITEM entries to select BUTTON templates.
The unshifted first image defines the hit area. The pressed control owns the click until release, including
the history row for voice and load. Dragging off cancels a click. The
slider keeps tracking until release. The history opens at the bottom
even when the slider is absent or fills the track. Wheel navigation
counts whole notches in chronological order across the ring boundary.
Only consecutive text rows get an automatic gap or separator image.
INSERT_MSGBK_IMG uses the picture's own height and has no voice button.
History retains a mouse press through release even if another input has
closed it. A right click that dismisses history leaves the choice underneath
waiting. Edit fields keep their contents and ignore IME input while covered.

History measures and paints text using the same cell positions. At odd
font sizes the half cell rounds down. The name separator resets quotation
indentation. A line may hang punctuation by one cell beyond MOJI_CNT.
DISP_MARGIN clips the resulting ink. Moving a row repositions its sprite.
Changes to the text, style, font or layout invalidate its rendered glyphs.

OVK voice decoding removes trailing Vorbis padding before rate conversion when
the pack's nonzero frame count agrees with the last Ogg granule. The decoder
keeps the original sample data when these lengths disagree.
OMV timing uses the native packet index. Empty Theora packets hold the
previous picture for one tick. The worker shares that frame across the queue
and rebuilds it from the indexed key frame after seeking.

GLOBAL.MOV owns the fullscreen player and its input wait. OBJECT movies
resolve only OMV files. Each layer and sprite pair owns an independent
playback cursor even if several objects use the same file. A paused
object keeps its displayed texture and releases the decoder. SEEK_MOVIE
requests the exact indexed picture even during a pause. RESUME_MOVIE
reopens the stream at that position. A natural end frees the object or
leaves the final picture according to AUTO_FREE. Save records carry
the native playback flags. A reconstructed object starts at time zero
until the script seeks it. Movie workers receive only the game read
root. The session disconnects stream queues before joining workers.

The original renderer runs offscreen; ordinary composition and wipe/effect paths
retain their native shaders. CPU readback transfers the opaque native backbuffer
to CrySirror's presenter without sharing device pointers between wgpu versions.

CrySirror owns the window/event loop, presentation resizing, input coordinates,
audio output and modal message boxes. The native canvas retains Gameexe dimensions.
Deactivation cancels presses captured by the script, history, choice and
confirmation controls. The worker receives cancellation before the next
sample, even when the window has already regained focus. The desktop
presenter owns one client-scoped text session while a native editbox has
focus. Caret geometry is in canvas coordinates. Commits and UTF-8 preedit
ranges travel to the worker without transferring the session handle.
Losing focus drops the unfinished composition and preserves committed text.

Native state/device objects are created and destroyed on the worker; shutdown
joins it after admitted work completes. Framework snapshots are rejected;
native game saves use the host-selected per-client writable directory. The
desktop worker publishes slots, header edits, thumbnails, configuration,
read flags, script captures and global progress through the client's
atomic save writer. The session reads headers through a bounded client stream.
For SET_SAVE_COMMENT and SET_SAVE_VALUE, including quick saves, the
worker reads the current file and edits only the first comment field or
the specified prefix of the flag table. The other fixed-width fields,
unused bytes, packed lengths and compressed streams remain byte-identical
in the 3116, 3120 and 4652 byte layouts. The next query reloads the header
even if publication failed. The VM keeps the original void return type.

Copy, exchange, delete and thumbnail-enabled saves stage the affected files
before writing. The budget for previous bytes, including header edits, is the smaller of
128 MiB and the platform large-asset limit. A reported write failure rolls
back earlier changes in reverse order. A failed rollback raises an error.
Each file has its own commit, so process termination can still interrupt a
multi-file update.

Normal commands address the whole numbered range. Quick commands accept
only indices inside QUICK_SAVE.CNT. A new thumbnail object reads the current
slot bytes even if an older object retains a preview from the same path.
The configured format takes priority over an alternate PNG or BMP.
Script captures and their optional `.siglus_flags` files use logical paths beneath
`captures/` in the save mount. A missing image prevents its flags from
being applied. The session checks capture dimensions before allocation
and limits resizes to 16,777,216 pixels, matching the importer's thumbnail
budget.

The desktop
[save importer](../../docs/wiki/engines/siglus.md#importing-desktop-saves)
uses the runtime's format readers on detached data before publishing a new
directory. The matching VM resolves the local stream when loading a slot.

The integrated player uses a modal widget tree for native message boxes.
Button activation returns the selected native value to the waiting worker
by request ID. Escape and right click select the last button. The key that
answers the question stays with the dialog until released, so it cannot
also advance the next script wait. Internal fallback menus likewise own
mouse clicks and wheel input while open.

The VM worker stages the local fields and call stack in the selected
append. It checks the saved lexer offset, named caller offsets and, for a
file load, the configured post-load entry before replacing live state.
Image binding, button setup and audio replacement follow that decision.
A rejected read or invalid continuation after a confirmation opens an
error dialog. Acknowledging it resumes the prior script without a load
result on the operand stack. An unprompted load propagates the error to
the caller. Backend errors after the switch cannot resume the old scene.

The active scene pack looks up read flags by scene name and exact flag
count. The VM keeps unmatched rows out of its skip decisions. When such
rows exist, it leaves read.sav untouched until the player reads new text,
then writes both the current table and those unmatched rows. This preserves
progress across partial packs and script revisions. The backlog stores the
next voice index for each message so repeated clicks continue the sequence
after loading.

`SCRIPT.SET_MSG_BACK_DISABLE` blocks entry into history.
`SCRIPT.SET_MSG_BACK_OFF` pauses automatic recording of text, speaker,
voice and line breaks. It preserves the current history entry and its
jump position. Explicit MSGBK commands can still add entries. Page saves
continue to capture the dialogue summary during the pause.

`resource_root`, `user_root` and optional `font_file`/`font_face_index` are injected
by the host. Standard Gameexe/Scene resources retain upstream decoding.
The localized ZH and EN pairs use the same language throughout the session.
Protected localized pairs require authorized material in `key.toml`.
No game data or font is included. The launcher chooses system fonts.

### Project fonts

The session worker searches `font`, `fonts` and `dat` for TTF, OTF and TTC
files. `IS_FONT_EXIST` and dialogue rendering recognize the filename with
or without its extension, OpenType family, full name and PostScript aliases.
A leading `@` is optional. Exact matches take precedence over partial names.
Only drawing uses partial matches and fallback for missing faces or glyphs.
The fallback menu lists project families first. Font, bold and decoration
changes update both the live settings and the native configuration.

Each file lookup checks the client's read permission, including cache hits.
The worker indexes names per session and retains selected files through
`crysirror_text::dynamic::OutlineSource`. Collection faces share immutable
storage until the last reader releases it. Reopen the project to replace
fonts. The input limit is 32 MiB per file, or 64 MiB for TTC on 64-bit
desktop. The index accepts up to 256 faces and keeps up to 128 aliases
from the first 1,024 name records of each face.

## Platforms and remaining host work

| Target | Boundary |
| --- | --- |
| Desktop | Registered integrated factory, offscreen native renderer, native PCM and host input/message-box bridge; validation is recorded separately. |
| iOS / Android | Reuse the player registration and retained host sessions; target compilation, lifecycle and device behavior require separate validation. |
| Browser | No connected integrated Siglus host; no fallback to the old extracted VM. |
| Vita | Original GXM renderer retained, with all 15 native Cg/GXP programs and three includes restored; CrySirror console device/output integration remains incomplete. |
| Switch | Original platform source is retained; CrySirror console device/output integration remains incomplete. |

The [Vita shader set](src/native_vm/render/vita/shaders/README.md) reuses the
original compiled programs. Its optional rebuild tool is
[`platform/psv/siglus-shaderc`](../../platform/psv/siglus-shaderc/README.md).
Importing those programs does not establish a complete CrySirror Vita build.

The initial host profile requires a local or OS-mounted game directory. Remote
storage providers, native desktop configuration/tool windows, full raw gamepad/
IME forwarding and optimized GPU interop need their own host work and evidence.
The retained legacy platform-shell modules are not the CrySirror app entry point.
Compilation/launch is not a claim of exhaustive game or hardware compatibility.
See the dated validation for observed
release/offscreen results.

The previous `crysirror-siglus-vm` extraction implementation remains available
only through an explicit reference registry, not the default player factory.

## Optional network resources

`nfs` and `smb` are off by default. The desktop forwards its matching features.
The session worker receives the existing client-scoped storage capability and
performs resource reads there; the host event loop never reconnects or reads
native resources during a VM tick. Native file cursors share bounded block
caches without staging game data. Save data remains in the local user root.
Network gameplay and latency were not exercised against a real server in this
change.
