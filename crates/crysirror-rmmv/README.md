# RPG Maker MV and MZ

Onboarding mode is **adopt**. The project's own JavaScript (core scripts and
plugins) runs on Boa in a worker thread of the shared web host
[`crysirror-webhost`](../crysirror-webhost/README.md). The browser, NW.js and PIXI APIs it
calls are provided by CrySirror: `src/shim/*.js` over the native operations
in [`host.rs`](src/host.rs). Drawing goes through shared capabilities: the
Canvas 2D raster [`crysirror-image::canvas2d`](../crysirror-image/src/canvas2d.rs),
retained layers through the [layer presenter](../crysirror-runtime/src/layer_presenter.rs),
and the [layer fragment programs](../crysirror-shaders/src/glsl_filter.rs) of
the shared renderer, and MZ effect animations through the shared Effekseer
player [`crysirror-effekseer`](../crysirror-effekseer). No PIXI, Effekseer,
WebGL implementation or browser engine is hosted. CrySirror owns the window, clock, input, image decoding, glyph
rasterization, PCM mixer and per-installation save storage.

```sh
cargo build --locked --release -p crysirror-desktop --bin crysirror
./target/release/crysirror play "/path/to/game"   # folder with index.html, or www/index.html
```

| Edition | Detection | Libraries replaced by CrySirror |
| --- | --- | --- |
| MV | `js/rpg_core.js` beside `index.html` (game folder or `www/`) | pixi.js 4, pixi-tilemap, pixi-picture, fpsmeter, iphone-inline-video |
| MZ | `js/rmmz_core.js` | pixi.js 5, effekseer.min.js / effekseer.wasm, vorbisdecoder.js |

Other libraries the project ships (lz-string, pako, localforage, plugin
libraries) run as scripts. The canvas size comes from `System.json`
(`advanced.screenWidth`/`screenHeight` in MZ, 816×624 otherwise).

## Script environment

| Area | Implementation |
| --- | --- |
| Page | `index.html` scripts in order; scripts added through `document.createElement('script')` run when appended, with `document.currentScript`, `load`/`error` events, then `DOMContentLoaded`, and `load` after the work queued by the page. Timers, `requestAnimationFrame` and promises run on the host frame clock (60 Hz). |
| DOM | Element tree, events, `getElementById`, styles as plain objects; `window.moveTo/moveBy/resizeTo/resizeBy` update the reported window geometry only. |
| Canvas 2D | `CanvasRenderingContext2D` keeps its readable attributes in script and sends the drawing state to the shared raster before each operation: paths (arcs, ellipses, Béziers, `roundRect`, `Path2D`), fill rules, strokes with caps, joins and dashes, clipping, linear/radial gradients, patterns, all 26 composite operations (unbounded ones over the whole canvas), shadows, transforms, `drawImage` with or without smoothing, image data, `toDataURL`/`toBlob` (PNG). Text is laid out from host glyphs (`measureText`, `fillText`, `strokeText` as a dilated outline, `maxWidth`). |
| NW.js | `require('fs' | 'path' | 'os' | 'nw.gui' | 'util' | 'events' | 'buffer')`, CommonJS modules inside the game folder, `process`, `nw.App`, `nw.Window`, `Buffer`. The game folder is `/game`; `process.mainModule.filename` is its `index.html`. |
| Files | [`fs.rs`](src/fs.rs): reads see the client save root over the read-only game folder; writes go to the save root at the same relative path; removing a file that exists only in the game folder records a tombstone (`.crysirror/removed.json`). Original saves beside the game (`save/file1.rpgsave`, `save/file1.rmmzsave`) load unchanged and are never modified. |
| Requests | `XMLHttpRequest` and `fetch` read game files (text, JSON, array buffer, blob); `Blob`, object URLs and `data:` URLs feed images and audio, so the core scripts' decryption of `.rpgmvp`/`.rpgmvo`/`.rpgmvm` (MV) and `.png_`/`.ogg_` (MZ) works as shipped. |
| Storage | `localStorage` persists per key in the save root (`.crysirror/localStorage/`). IndexedDB opening fails asynchronously, so storage libraries fall back to `localStorage`; desktop games save through `fs`. |
| Audio | Web Audio graph (buffer sources, gain, panner, stereo panner); decoded buffers play on host channels with loop points, rate, gain, pan and fades. `HTMLAudioElement` exists for capability checks. |
| Input | Keyboard events with key codes and key names from the host button set, mouse events from the pointer. |
| WebGL | `getContext('webgl')` (and `renderer.gl`) returns a context object with the WebGL constants for capability checks and code holding a reference. `viewport` is recorded and read back by `getParameter(VIEWPORT)`; other calls are not executed (reported once). |

## PIXI

[`shim/pixi.js`](src/shim/pixi.js) implements the pixi.js 4 display tree
(MV) and [`shim/pixi5.js`](src/shim/pixi5.js) the pixi.js 5 names and the
`render`/`_render` dispatch, `Ticker` and `Application` (MZ). The renderer
walks the tree and submits ordered records; [`lib.rs`](src/lib.rs) turns
them into presenter layers with stable ids per display object and role.

- Sprites, tiling sprites, text, rectangle masks and blend modes (normal,
  add, multiply, screen, subtract) become layers with transforms, tint,
  alpha and clips.
- `PIXI.Graphics` fills of plain rectangles are solid layers; other shapes
  (circles, ellipses, rounded rectangles, polygons, stars, paths with
  curves and arcs, line styles) are rasterized by the shared Canvas 2D into
  an image when they change.
- **Filters.** A container with active filters renders into a render target
  covering its filter area (`filterArea`, or its bounds plus padding). Each
  filter pass then presents the previous target through a layer program into
  the next target, the last into the container's destination. Programs are
  the filters' GLSL ES fragment shaders, translated by
  `crysirror_shaders::glsl_filter`; their uniforms are packed in std140 with
  the filter-system values (`inputSize`, `inputClamp`, `outputFrame`,
  `filterArea`, …) for a target the size of the area. Built in:
  `ColorMatrixFilter` (MV `ToneFilter`, all pixi colour matrix methods),
  `AlphaFilter`, `VoidFilter`, `BlurFilter`/`BlurXFilter`/`BlurYFilter`
  (pixi kernels, fragment-only passes), `NoiseFilter`, and any `PIXI.Filter`
  with a fragment shader (MZ `ColorFilter`, plugin filters).
- **Window layers** (MV `WindowLayer.renderWebGL`, MZ `WindowLayer.render`)
  draw their windows bottom-up into one target, each first erasing its
  opened rectangle (`destination_out`), then present the target: the MV
  scissor-clear and the MZ stencil give the same picture.
- **Tilemaps.** MV's `ShaderTilemap` layers (pixi-tilemap) and MZ's
  `Tilemap.Layer` (own buffers, shader and renderer plugin, replaced after
  `rmmz_core.js` runs) compose their tile rectangles into a canvas per layer,
  recomposed when tiles, images or the animation frame change; shadow
  rectangles are black at half alpha.
- `renderer.render(stage, renderTexture)` (snapshots, `Bitmap.snap`) composes
  detached through the presenter.

## Effekseer (MZ)

`effekseer.min.js` is replaced by the 1.52n `effekseer` object in
[`shim/mz.js`](src/shim/mz.js) (`initRuntime`, `createContext`, contexts and
handles with the original's method sets and quirks, such as the value
`setDynamicInput` drops and the ArrayBuffer path of `loadEffect`) over native
`efk` calls ([`effects.rs`](src/effects.rs)) into the shared
[`crysirror-effekseer`](../crysirror-effekseer) player, which runs the 1.52
core semantics (`Runtime::V152`) with musl `rand()` play seeds shared across
contexts, as effekseer.wasm does.

- **Loading.** `loadEffect` reads `.efkefc`/`.efk` and every resource it
  lists (paths relative to the effect); a missing one ends in
  `onerror('not found', path)`. The newest body the wasm reads is version
  1600; a first body of 1700 or later traps as in the original.
- **Playback.** `update` follows `EffekseerUpdate` (fractional frames carried,
  renderer time in seconds), `beginUpdate`/`updateHandle`/`endUpdate` the
  per-handle path; the handle setters, `setMatrix`, `getDynamicInput`, the
  projection/camera helpers and `getRestInstancesCount` match the 1.52n API.
- **Drawing.** `draw`/`drawHandle` project each handle with the context
  matrices into the WebGL viewport the caller set (MZ's `Sprite_Animation`
  sets a 4096 px viewport around the target) as projected-mesh layers in the
  current render target, in PIXI order. Each batch draws with the 1.52 GL
  fragment stage as a mesh program: unlit colour × texture, the `Lighting`
  material's normal-mapped Lambert term with the renderer's default light,
  or a material file's generated stage with its textures, uniforms, custom
  data and renderer time; material code offsetting positions runs on the
  CPU over the effect's decoded textures. Texture wrap and filter follow the
  node; texels with zero alpha are discarded. The node's depth test and
  write apply where MZ has a depth buffer: animations drawn straight to the
  screen share one per frame (PIXI clears it with the colour); MZ's scenes
  draw inside a filter render texture, which has none, so animations there
  are not depth-tested, as in MZ. Blend modes map to layer blends (Add, Sub,
  Mul, Blend, and Opacity as `Blend::Opaque`: colour replaced, alpha max). GL
  clip depth (-w..w) is remapped to 0..w and rows run top-down, as in MZ.
  Distortion batches draw nothing, as in MZ, whose context never sets a
  background. Undecodable textures draw the original's proxy texture; a
  material program that does not translate draws unlit and untextured as
  the original's null material; both are reported once.
- **Sound.** EffekseerSoundAL: PCM WAV only, 16 voices per context reused or
  stolen in its order, pitch as playback rate, 2D pan or 3D distance
  attenuation, stopped with their effect; an effect stays alive while its
  sound plays.

## Platforms

| Platform | State |
| --- | --- |
| Desktop (wgpu) | Implemented and run headless. |
| iOS, Android, browser | Same Rust and script code; not run. |
| PS Vita (GXM), Switch (deko3d) | The console player does not include this adapter. Both backends map WGSL to precompiled programs. Layer programs and Effekseer material programs are generated at run time and are not available there. The Switch build cooks Effekseer's fixed unlit/lit mesh programs (`--effekseer-programs` capture). Vita programs need the platform's own compiler, which is not available here. Not run. |

## Not covered

- Effekseer: inputs of later cores (alpha/blend/UV-distortion textures,
  flipbook interpolation, alpha cutoff, falloff, soft particles) are unused,
  as by MZ's 1.52 shaders.
- Filters needing a second texture input (`DisplacementFilter`,
  `SpriteMaskFilter`), `FXAAFilter`, custom filter vertex shaders, sprite and
  graphics shape masks (rectangles are clipped), and filters inside render
  textures (drawn unfiltered, reported once).
- `PIXI.Graphics` holes and texture fills (drawn as plain fills);
  `PIXI.Mesh` with a custom shader (not drawn, reported).
- Movies (`Graphics.playVideo`, MZ `Video`): the shared `<video>` element
  plays through the host media service (VP8 WebM with Vorbis/Opus sound,
  H.264/H.265/AV1 MP4 with AAC); the visible body video is letterboxed in
  its box over the canvas, which `hideScreen` hides meanwhile. Checked with
  the Play Movie command in the synthetic MV and MZ projects (`replay.py`);
  no original game movie was run (the corpus has none). Gamepads, touch, IME text input, the
  clipboard and `nw.Window` resizing of the host window.
- Bold/italic faces are requested as `<family> Bold`/`Italic` aliases; no
  synthetic emboldening. `strokeText` fills the dilated glyph coverage.
- Original MV/MZ games have not been run on this machine (none are present).

Tests: `cargo test --release -p crysirror-rmmv`; authored projects and
player replays: `python3 -I tests/fixtures/replay.py <crysirror> <mv corescript> <mz corescript> <out>`
with the MIT MV corescript (rpgtkoolmv/corescript) and an MZ corescript
checkout supplied locally.
