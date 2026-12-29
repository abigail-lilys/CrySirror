# 0032: Runtime action rebinding and desktop gamepads

Status: accepted.

## Scope and ownership

The engine owns checked physical-input events, logical action bindings and
prompt descriptors. The optional native backend in `crysirror-gamepad` owns the GilRs context
on a worker thread. The desktop consumes completed input batches. Native instruction/save policy remains in the
adapter; the core InputFrame contract remains separate from action bindings.

`crysirror-engine/src/input_api.rs` exposes actions and rebinding;
`crysirror-desktop/src/gamepad.rs` connects device events to the engine frame
lifecycle through the desktop event loop.

## Engine contract

`ActionMap` is per selected engine client/session. Bindings have at most 256
named actions and 16 bindings per action. Unknown enum variants/fields, physical
keys, non-finite values, invalid thresholds/dead zones and oversized definitions
fail before mutation. Complete profile imports validate before replacing live
bindings. Native gamepads must connect before sending state; at most 16 devices
are held. The most recently active device supplies gameplay values. Switching
active pads clears the other pad's pending button presses, and disconnects remove
its held state.

Bindings are checked data:

```json
{
  "bindings": [
    {"kind": "key", "key": "space"},
    {"kind": "button", "button": "south"}
  ],
  "threshold": 0.5
}
```

Axis bindings use `{kind:"axis", axis:"left_x", scale:1, dead_zone:0.15}`.
The engine applies an axial dead zone, rescales the remainder to full range,
sums bindings and clamps the result to -1..1. Axis signs follow GilRs (+Y up);
negative scale reverses an axis. `isDown` tests absolute magnitude against the
action threshold. `value` exposes signed analog values; `axis(negative,positive)`
returns the difference of the two action magnitudes. Stick movement therefore
need not become digital buttons.

`begin_frame` exposes keyboard/button press pulses plus analog threshold
crossings; `end_frame` records held values and pointer position. `pressed` and
`released` are frame queries intended for lifecycle callbacks. Direct rebinds
and capture suppress action edges until the end of that frame, preventing the
binding-confirmation key from also activating gameplay.

The `Input` class retains `bind`, `isDown`, `pressed`, `axis`, `pointer`,
`pointerDelta` and `keys`, and adds:

- `rebind(action, spec)`, `bindings(action)`, `value(action)`, `released(action)`.
- `startRebind(action)`, `cancelRebind()`, `pendingRebind`, `takeRebind()`.
  Capture accepts the next pressed key/button or a fresh axis threshold crossing
  at magnitude 0.65. It stores a physical binding rather than a device handle.
- `exportBindings()` / `importBindings(profile)`: schema-1 logical profiles.
  Applications can persist them through the existing client-scoped Fs save API.
  Raw held buttons, hardware IDs, device pointers and the capture session are
  not serialized. Runtime world/VM snapshots are not changed.
- `prompt(action)`, `lastDevice`, `setPromptFamily(family|null)`.

A prompt is `{device,family,control,label,icon}`. `icon` is a stable semantic
asset token such as `input/playstation/south`; `label` is `Cross` for that case,
`A` for Xbox south, `B` for Nintendo south. Keyboard/mouse prompts return names
and tokens such as `input/keyboard/space`. The engine does not ship controller
artwork, embed a proprietary font, or claim that the renderer draws an icon
without an application-supplied asset. Meaningful device activity selects the
preferred binding; applications can override label family independently.

The legacy `bindings` keyboard-mask field remains for the unregistered old
Input class implementation's source compatibility. The registered class uses
validated action definitions. Keyboard names remain the existing 19 shared
core names; arbitrary scan-code binding is outside this slice.

## Desktop backend

The desktop `gamepad` feature enables `crysirror-gamepad/native`. The crate
also exposes the event, axis, button and family types independently of OS
libraries. Existing Rust callers can continue to import these from the engine's
`input_api`. Bindings, prompt overrides and saved profile representations keep
their existing semantics.

The worker owns discovery, OS polling and teardown. The window thread can start
while discovery is pending and only marks the backend available after receiving
its first batch. One request at a time drains up to 4,096 OS events. Polling a
pending request returns immediately. Device errors retire the backend and
release its active controls. Analog button values come from the native pressure event. Digital edges also
arrive with a value event, so each press or release is delivered once.
A focus change preserves hotplug notifications and
rejects stale button and axis events. Up to 16 devices are published at once.

GilRs 0.11.2 supplies its bundled SDL mappings. The pinned database contains
717 distinct Linux GUIDs, 315 macOS GUIDs and 859 Windows GUIDs. These are
per-platform mapping counts. Xbox, PlayStation, Nintendo Switch Pro, 8BitDo,
Logitech and Steam virtual controllers have entries. The OS must expose the
device in a mode supported by the backend. A GUID without a matching entry
uses GilRs' default mapping. Users can supply SDL mapping lines in
`SDL_GAMECONTROLLERCONFIG`.

Physical positions remain independent of printed button labels. Sony,
Nintendo and Microsoft vendor IDs help select prompts when the OS supplies
a generic device name. Other devices use the mapped name, then the OS name,
then generic prompts. A controller presenting different USB/Bluetooth or
emulation identities may use different mappings.

`Backend::poll` returns plain `GamepadEvent`s for engine injection. Separately,
`navigation_frame` merges south→Enter and D-pad→arrow button bits into the
legacy core frame for retained UI and native VM navigation. Held and pressed
bits stay distinct; a press/release within one poll still produces one press
pulse. D-pad axes also navigate. Gameplay rebinding does not silently rewrite
original VM key semantics. Other native buttons use the advanced action path.

## Native settings frontends

The host now layers `crysirror-input-settings` over these existing maps and the
worker. AppKit, Win32 and GTK widgets share profiles/device logic, with separate
keyboard and per-controller slots, capture isolation, explicit conflict swaps
and atomic persistence. The current contract and identity limitations are in
[INPUT_SETTINGS](../INPUT_SETTINGS.md); desktop and mobile validation is recorded
separately. This does not add
multiplayer player assignment or mobile controller rebinding.
