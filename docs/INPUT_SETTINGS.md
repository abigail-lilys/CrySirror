# Native host input settings and game libraries

## Desktop entry points

- macOS winit player: **CrySirror → Settings…**, **Cmd+,**, including when
  `CRYSIRROR_ENGINE_MENU=1` retains guest menus in the game canvas.
- macOS SwiftUI application: the same application Settings command is present
  in the startup library and while playing. The AppKit window and device owner
  live on the application main thread; the embedded session receives logical
  mapped samples through its bounded mailbox.
- Windows: a persistent **CrySirror → Settings…** window-menu entry and
  **Ctrl+,** coexist with the guest's menu roots.
- Linux: a GTK 3 **CrySirror Host** window provides **Settings…**, independently
  of the guest's existing menu presentation and the winit render surface.
- `crysirror settings` opens settings without loading a game on all three.

Linux compilation requires GTK 3 development files (`libgtk-3-dev` on Debian/
Ubuntu) and `pkg-config`; installed players require the corresponding GTK 3
runtime. Windows uses system controls; macOS uses AppKit. The window is native
and separate from the game, never a WebView or an in-game overlay.

## Device and mapping ownership

The winit player forwards motor levels to the gilrs worker for connected devices
with force feedback. Clients submit strong and weak levels per admitted controller
ID. The highest request for each motor wins for the current frame. Synthetic input
tracks never drive hardware. Lost focus, device removal and the settings UI clear
output. A finite half-second effect expires if the player stops sending frames.
Unsupported controllers and hosts silently ignore these requests.

The existing `crysirror-gamepad` worker remains the only desktop device driver.
Its additions expose a completed snapshot of display names and model GUIDs.
`GamepadEvent` remains unchanged. Each connected controller has its own
`ActionMap`, raw live state and selected persistent profile slot. Every
controller is evaluated independently before existing guest/legacy routing.
The live panel displays button pressure, signed stick positions, triggers and
D-pad axes. Selection never collapses the other connected devices.

The GUID is a controller **model** identity, not a hardware serial. Slots 1–16
hold independent profiles for identical models. On connection the first free
slot is selected; users can explicitly select another unused slot. Identical
physical units can enumerate in a different order after reconnection or restart:
the UI explains this and exposes slot selection instead of claiming automatic
physical-unit identity. Slots currently in use cannot be assigned to another
connected controller. Keyboard is a distinct device and profile. Only the
logical keyboard keys already supported by ActionMap are offered; arbitrary
scan codes/chords are not added by this frontend.

Profiles map physical controls to canonical controller buttons/axes and logical
keyboard keys. Existing gameplay ActionMaps and guest semantics still consume
those canonical inputs. Default profiles are identity mappings; south/Enter and
D-pad legacy navigation remain available. Pointer buttons and wheel events
retain their existing path. This is **not multiplayer player assignment**:
independent device profiles do not change the guest's last-active-controller or
player-selection policy.

Capture uses an isolated ActionMap seeded with held controls. It accepts only
the selected device, requires a new edge, validates the output-control kind,
and detects physical-control conflicts regardless of axis tuning. A conflict
can be swapped or cancelled. Disconnect, Escape, cancel and closing the window
cancel capture. Restore defaults affects only the selected profile. The host
suppresses guest keyboard, pointer and controller input while settings is open;
closing clears retained input so capture does not replay into the game.

## Persistence and failure

The schema-1 settings envelope contains schema-1 BindingProfiles. Locations:

- macOS: `~/Library/Application Support/CrySirror/input-profiles.json`
- Windows: `%APPDATA%/CrySirror/input-profiles.json`
- Linux: `$XDG_CONFIG_HOME/CrySirror/input-profiles.json`, otherwise
  `~/.config/CrySirror/input-profiles.json`

`CRYSIRROR_INPUT_CONFIG` overrides the exact file for isolated tests. The model
limits files to 1 MiB, validates all profiles before replacing state, and writes
through a unique staging file, flush and atomic replacement. A failed save
leaves the active mapping unchanged and reports the error in the window.
Invalid configuration fails visibly rather than silently overwriting it.
Concurrent settings editors in separate processes are not a coordinated
transaction; use one editor for a configuration file.

## Native mobile library designs

Android opens directly into a full-screen Cover Flow library. Swipe, tap a side
cover or press left/right to select. Tap the center cover or Play to launch.
Returning from a game restores the selection. The plus button opens the folder
picker. The sliders open controller settings, per-game text encoding when
available, reduced motion and an optional accessible list. Touch exploration
also disables the perspective and scaling. Missing covers get illustrated title
cards. An empty library opens with an invitation to choose a folder.

The Apple frontend uses SwiftUI covers and native sheets/forms. Previous/Next
buttons supplement swiping on Apple. Both hosts respect reduced motion.

Apple library entries persist security-scoped bookmarks and revalidate access
when opened; failed access asks the user to choose the folder again. Android
retains its existing installed-folder/import and save identity policies. A stale
asynchronous probe cannot start a subsequently selected game.

Artwork is optional `cover.jpg`, `cover.png` or `folder.jpg` in the selected game
folder. Encoded files are limited to 16 MiB and source images to 8192 per side
and 16,777,216 pixels. Native thumbnail decoders produce at most 640 per side.
Android binds at most five thumbnails (center and two on either side), about
7.81 MiB for five 640-square RGBA images. Apple retains the selected cover and
neighbors plus one detail thumbnail, about 6.25 MiB. Both hosts decode serially
off the UI thread and discard stale completions. Estimates exclude in-flight
images, decoder scratch, reflections and display copies.

## Native mobile controller Settings

Android's library Settings opens **Controllers and keyboard**; the player has an
**Input Settings** button. iOS exposes the same native SwiftUI Settings form in
the library and player. These use Android dialogs/views and SwiftUI Form/Picker
controls respectively, sharing only the Rust settings model. Library presentation,
folder access, touch pointer, text/IME and Menu paths remain in their existing hosts.

Both show connected controllers, a separate keyboard profile, live pressure
buttons and named signed axes, output-to-control mappings, 16 model profile slots,
capture/cancel, conflict swapping and selected-profile defaults. Apple devices
without an extended profile appear with an explicit unavailable-controls label.
A model ID is not a physical serial; reconnecting identical pads may require
selecting the previous slot. Native keyboard input is mapped for the engine's
existing logical key set; native text editors retain text entry.

Android enumerates InputDevice devices on resume and listens for add/remove/change.
It consumes gamepad KeyEvents and joystick MotionEvents, including historical
samples, both sticks, D-pad hats and trigger axes. MotionRange bounds and flat
regions normalize values; Android Y axes are inverted to positive-up. LTRIGGER/
RTRIGGER take precedence over BRAKE/GAS, and analog triggers take precedence over
duplicate L2/R2 keys. Digital-only triggers supply pressure and trigger axes.
Apple enumerates GCController.controllers(), handles connection notifications,
and samples GCExtendedGamepad value changes on the main queue, including optional
menu/options/home/stick buttons. GCKeyboard supplies hardware key changes.
These follow the official [Android controller event guidance](https://developer.android.com/games/sdk/game-controller/controller-input)
and [Apple GameController contract](https://developer.apple.com/documentation/gamecontroller/gccontroller).

Each device feeds the shared ActionMap/profile model independently; normalized
samples and ordered mapped events enter the embedded session's bounded host
mailbox. Scripted engines receive the existing gamepad ActionMap events; all
embedded cores receive InputSourcesFrame plus legacy Enter/D-pad navigation.
This does not introduce multiplayer assignment or expand an individual VM's
supported controls. OS-reserved controls can remain unavailable to applications.

Settings suppresses guest keyboard, pointer, text and controller presses while
open. Opening, closing and suspension clear queued guest edges. Capture is seeded
with held controls, and closing/reset requires held controls to return to neutral
before generating another press. Trigger-axis capture considers the axis before
its companion pressure button. Disconnect cancels selected-device capture.
Pause unregisters Android device notifications; resume reconciles connected IDs.
Apple callbacks stay main-queue owned and ignore controls while inactive.

Profiles use the existing validated schema and atomic-write behavior:

- Android: the application's private files directory, `input-profiles.json`.
- iOS: Application Support/CrySirror/input-profiles.json in the app container.

A malformed file or failed write is reported; it is not silently replaced.
No external storage or controller serial is required. Native settings operations
and persistence currently execute synchronously on the application main thread,
as does the existing shared settings model; controller events reach the engine
worker via its mailbox. Background settings I/O is not claimed.

### Game controls and mouse

Tap the circular ellipsis to open the controls during play. Drag it to place
it anywhere along the closest safe edge. The host stores the edge and relative
position locally so it can restore them after rotation or relaunch. A cancelled
drag returns to the last saved position. Android reserves the handle's hit area
for dragging and keeps the mandatory gesture areas clear. On iPadOS 26+ the
**Player** menu also offers these controls and can hide the onscreen button.

On iOS, **Game Menu** opens the registered engine menus when available. iPad
also exposes them under **Game**, separate from **Player**. A choice goes
back to its owning menu tree, including nested items, checks and radio groups.
If there are no registered commands, the button sends a right click. Context
popups and game-drawn buttons remain in the game surface.

**Touch** sends direct taps by default. **Trackpad** (**Mouse** on Android) turns the game area into a
relative trackpad. Neither touch host draws a cursor over the game. The game
may still supply its own cursor or highlights. Slide to hover, tap to click
at the current position, or hold still
for 350 ms and drag. Tap with two fingers to right-click or move them vertically
to scroll. Each game remembers its pointer mode. The virtual pad and mouse can
be active together.

### Touch gamepad

Open the game controls and enable **Virtual Gamepad**.
The pad starts hidden and each app remembers the setting. It appears as
**Touch controls** alongside physical controllers. It provides four directions,
A/B/X/Y, L1/R1, L2/R2, Select and Start. Triggers are digital and there are
no virtual sticks. The game determines which actions these controls perform.

Contacts starting on a button can slide to another button or off the pad.
Two fingers can hold the same button until both leave it. A contact starting
outside the buttons stays with the game, even while another finger holds a key.
Opening input settings, hiding the pad or leaving the foreground releases held
touch buttons. The settings sheet covers the pad, so it cannot capture a new
touch binding while open.

### Mobile host command contract

The existing C/JNI `command` gains additive `op: "mobile_input"`; session 0 is
valid only for this protocol and denotes the startup library. All such calls use
the application main thread. The first call requires an app-private `path`;
subsequent calls retain that model for the process. This is a trusted host API,
not a VM filesystem capability. The ordinary session `input` command is unchanged.

`kind` is `poll`, `show`, `close`, `reset`, `select` (device `index`), `slot`
(zero-based `index`), `capture` (`action`), `cancel`, `swap`, `defaults`, `connect`
(`id`, `name`, `model`), `disconnect` (`id`), `sample` (`id`, `values`), `keys`
(unsigned `down` mask, also accepted as a decimal string for Java), or `pointer`
(`x`, `y`, `down`). Device IDs are bounded u32 values; connect precedes samples;
at most 16 devices are admitted. Samples validate all 25 finite numbers before
mutation: 17 buttons in `crysirror_input_settings::BUTTONS` order, then eight axes
in `AXES` order. Buttons and triggers clamp to 0–1; other axes clamp to −1–1.
Connection does not imply a specific controller family; mobile uses Generic.

For `trackpad`, send `phase` as `sync`, `sample`, `hold`, `cancel` or `disable`.
Except for `disable`, include logical `width` and `height` and physical
`pixelWidth` and `pixelHeight`. Samples include contact `count`, the logical
centroid `x` and `y`, and monotonic `ms`. Exclude contacts owned by buttons.
The compact result carries pixel `x` and `y`, `pressed`, `dragging` and the
timer delay `holdMs`. Disabling returns an empty object.

The stateless `touch_layout` request accepts game-view `width` and `height`
in logical points or dp without a settings path. It returns `keys` with centers
(`x`, `y`), `radius`, `label` and a one-hot `bit`. Call `touch_connect` before
publishing `touch_buttons` with the combined unsigned `mask` and send
`touch_disconnect` when hiding the overlay. The virtual device reserves
`u32::MAX` and counts toward the 16-device limit.

Responses contain device labels, selected index, profile slot, action/binding
rows, live buttons, axes, capture/conflict flags, visibility and status, or the
existing `error` object. Strings retain the existing C owned-string/free and JNI
String conventions. No new exported C/JNI symbol or reflective engine signature
is required. The embedded Rust `clear_host_input()` addition discards pending
edges at modal/lifecycle boundaries without pausing simulation.

Verification and limits: mobile input validation.

## API compatibility

Existing engine reflective action methods, schema-1 BindingProfile and normalized
GamepadEvent variants are preserved. DeviceInfo and `Backend::devices()` are
additive Rust host APIs. The new macOS-only C entry point is
`crysirror_desktop_settings(session, op, x, y, down)`; `op` is show/poll/input/reset,
all calls are on the application main thread, session 0 is the startup library,
and its returned JSON uses the existing owned-string/free convention. Native
controller samples never grant OS handle or pointer access to a VM.
