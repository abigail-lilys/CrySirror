# 0053: KiriKiri (TJS2) adapter over engine Layer/Canvas services

Status: accepted.

## Context

The KiriKiri (KRKR2/KRKRZ) integration consists of the `crysirror-tjs2` VM,
`crysirror-kag` scenario parser and `crysirror-krkr` semantic adapter.
CrySirror's shared puppet capability (ADR 0029) supplies E-mote presentation.

AGENTS.md and NATIVE_ADAPTERS.md require a thin semantic/syscall adapter:
original VM semantics, engine-owned resources, no second renderer.

## Decision

1. **Maintain the VM/parser as first-class crates.** `crysirror-tjs2` owns TJS2
   parsing, lowering, bytecode verification and execution. `crysirror-kag` owns
   KAG scenario parsing. `crysirror-krkr` maps native objects and operations onto
   shared engine services.
2. **Link the native integration in the desktop host.** TJS2, KAG and the native
   adapter are workspace dependencies; no per-engine feature flag is required.
3. **Native classes translate to engine services** (`crysirror-krkr`):
   - `Layer` → one engine Layer node (position, size, clip to bounds,
     visibility, opacity) plus one engine Canvas surface for its image,
     presented beneath the node. Painter order is a depth-first walk of the
     KiriKiri tree, sorted by `absolute`, written as engine layer order.
   - `loadImages` → a Canvas `set` of an image paint decoded by the shared
     decoder registry (TLG through `arc-formats`); `fillRect`, `colorRect`,
     `copyRect`, `operateRect`, `assignImages`, `drawText` → Canvas
     `clear`/`draw`/`copy` where the engine operation is the same operation.
   - `Timer` → engine clock, KiriKiri defaults (interval 1000, capacity 6,
     overridable `onTimer`, action owner/name); `System` continuous handlers.
   - `Window` → the project canvas; mouse/key input → `onMouseDown/Up/Move`,
     `onClick`, `onKeyDown` on the window and the front-most hit layer.
   - `Storages` → KiriKiri auto-path, case-insensitive naming over the
     client's capability storage; `Scripts` → the TJS2 compiler/VM.
4. **Two engine capabilities were added first**, usable without KiriKiri:
   - `CanvasCommand::Present { parent, position }`: a canvas presentation
     can live inside a layer tree and inherit its transform, visibility,
     opacity and clip. The per-client surface budget is 1024.
   - `HostServices::image_metadata`: a thread-safe image metadata handle,
     because KiriKiri scripts read `imageWidth` synchronously after
     `loadImages`.
5. **Unsupported means visible failure.** Unknown native profiles must report
   their missing capability. The initial slice's unsupported font, canvas-copy,
   draw-face, audio, archive and plugin families were extended by later work;
   use current adapter tests/docs for their exact supported profiles.

## Rejected alternatives

- **Separate native renderer/mixer.** Layer composition, video and audio belong
  to shared CrySirror services, so native scripts operate on engine-owned state.
- **Unsafe borrowed host pointer inside TJS natives.** Replaced by the
  long-lived `image_metadata` handle, the same pattern as `storage()`.
