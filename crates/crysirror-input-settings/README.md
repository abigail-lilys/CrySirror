# Native input settings

The desktop input-settings owner wraps the existing engine `ActionMap` and
schema-1 `BindingProfile`. It does not implement another action evaluator or
device driver. `crysirror-gamepad` continues to own asynchronous OS discovery
and polling. Native widgets are AppKit, Win32 controls and GTK 3, with a small
main-thread command/snapshot ABI. No WebView, game renderer or window handle
enters the model.

`crysirror settings` opens the same frontend without a game. The winit host
exposes Settings independently of guest menus. The SwiftUI macOS application
uses `crysirror_desktop_settings` on its main thread, including before a game
starts, and publishes checked mapped samples to the session worker.

See [the host contract](../../docs/INPUT_SETTINGS.md) and
validation.
