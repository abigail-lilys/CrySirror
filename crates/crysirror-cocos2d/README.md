# crysirror-cocos2d

Mode: `adopt`. cocos2d is implemented in Rust over CrySirror services: no
cocos2d-x library, no upstream renderer and no external script engine run.
There is no existing Rust implementation to reuse (the only crate,
`rcocos2d-sys`, binds a modified 2.3.3 library). Upstream sources used for
semantics are listed in [SOURCE.md](SOURCE.md).

## Versions are API profiles

A cocos2d version is the API its scripts can call. Every final upstream
release of each binding is one profile, generated from that tag's own
binding definitions by [`tools/cocos2d_profiles.py`](../../tools/cocos2d_profiles.py)
(extractor: [`tools/cocos2d_api.py`](../../tools/cocos2d_api.py)):

| Binding | Releases | Definition read |
| --- | --- | --- |
| `lua` | cocos2d-x 0.8.5 – 2.2.6 | tolua++ `.pkg` declarations (`tools/tolua++`) and the manual registrations (`lua_cocos2dx_manual.cpp`) |
| `lua` | cocos2d-x 3.0 – 3.6 | generated LDoc API files (`lua-bindings/auto/api`) and the manual class extensions (`extendNode`, …) |
| `lua` | cocos2d-x 3.7 – 4.0 | `tolua_cclass`/`tolua_function` registrations and manual class extensions, and `*Constants.lua` |
| `jsb` | cocos2d-js 3.0 – 3.6.1, cocos2d-x 3.7 – 3.17.2 | `JS_FN` registrations and `JS_InitClass` parent prototypes (`frameworks/js-bindings/bindings/auto` before the merge), the manual `JS_DefineFunction` registrations in source order (prototype, constructor or namespace targets), the chipmunk binding (`cp.*`), and the 3.8+ `X.extend = cc.Class.extend` marks (an `extend` static) |
| `html5` | cocos2d-html5 2.0 – 3.12 | `cc.X = cc.Y.extend({...})` class bodies and `cc.*` constants |
| `quick` | quick-cocos2d-x 2.1.4 – 2.2.6 (dualface/quick-cocos2d-x; 2.2.1 and 2.2.3 shipped only as `-rc`, 2.2.5-plus orders after 2.2.5) | the fork's generated tolua++ registrations (`LuaCocos2d.cpp`, `*_luabinding.cpp`), manual registrations and `.tolua` constants |

`api/profiles.tsv` lists the profiles; `api/<binding>.tsv` lists each class,
parent, method, static and constant once with the profile ranges defining
it (a constant keeps its newest value; `cc.Handler` numbers are read from
the game's own constants table). [`profile.rs`](src/profile.rs) selects the newest profile not newer than a
game's engine version and resolves members through inheritance. A call the
selected profile does not define fails visibly. cocos2d-x 0.7.x has no
retained binding definition and has no profile.

tolua++ binds every object-like `#define` of a package; constant
expressions are evaluated and aliases (`ENTER_SCENE_EVENT kCCNodeOnEnter`)
resolve when constants are installed.

There are 105 profiles (47 Lua, 26 JSB, 24 html5, 8 quick). Per-release API sizes
(classes / methods): 2.2.6 Lua 301 / 2,337; 3.0 Lua 341 / 3,111; 3.17.2
Lua 465 / 4,774; 4.0 Lua 464 / 4,552; cocos2d-js 3.0 JSB 317 / 2,487;
3.17.2 JSB 409 / 4,086; html5 3.12 403 / 4,682.

## Engine core (implemented)

| Module | Upstream semantics |
| --- | --- |
| [`math.rs`](src/math.rs) | `Vec2`, `Size`, `Rect` (`RectApplyTransform`), column-major `Mat4`, quaternion rotation, inverse |
| [`node.rs`](src/node.rs) | `Node`: arena scene graph, add/remove/reorder with global order of arrival, `sortNodes`, `getNodeToParentTransform` (rotation quaternion, rotation skew, scale, skew, anchor, ignore-anchor), space conversion, bounding box, opacity/colour cascades, visit order |
| [`scheduler.rs`](src/scheduler.rs) | `Scheduler`: priority update lists, keyed timers (interval, repeat, delay, catch-up), script entries newest first, time scale, pause, in-frame unschedule semantics through a stepped frame |
| [`action.rs`](src/action.rs) | `ActionInterval` timing, `Sequence`, `Spawn`, `Repeat`, `RepeatForever`, `Speed`, `ReverseTime`, `Ease*`, Move/Jump/Bezier (stackable), Scale, Rotate (2D/3D), Skew, Fade, Tint, Blink, `Animate`, `TargetedAction`, instant Show/Hide/Toggle/Place/RemoveSelf/Flip/CallFunc, `reverse()`, `ActionManager` (by tag and by action object) |
| [`tween.rs`](src/tween.rs) | every `tweenfunc` curve and the `Ease*::reverse` pairs |
| [`files.rs`](src/files.rs) | `FileUtils`: indexed game tree, search paths × resolution order, `setSearchPaths` keeping the resource root, engine-file overlay |
| [`plist.rs`](src/plist.rs), [`xml.rs`](src/xml.rs) | XML property lists, `PointFromString`/`RectFromString`, element trees for TMX and `UserDefault.xml` |
| [`rt/`](src/rt/mod.rs) | Runtime objects with never-reused ids and autorelease-pool lifetime; node lifecycle (`onEnter`/`onExit`/transition events/`cleanup`) with script events in upstream order; `Director` scene stack and `setNextScene`; design resolution policies |
| [`rt/sprite.rs`](src/rt/sprite.rs) | `TextureCache`, `SpriteFrame` (pixels ↔ points), `SpriteFrameCache` plist formats 0–3 with aliases, `Sprite` quad and texture coordinates (rotated frames, flips, trimmed offsets), `Animation`, `ProgressTimer` data |
| [`rt/label.rs`](src/rt/label.rs) | `Label`/`LabelTTF` over the font service (face metrics, kerning, wrapping, alignment, dimensions, shadow, outline), `LabelBMFont`/`createWithBMFont` (text `.fnt`), `LabelAtlas`/char map |
| [`rt/events.rs`](src/rt/events.rs) | `EventDispatcher` ordering (fixed < 0, scene graph topmost first, fixed > 0), one-by-one claim/swallow, all-at-once, keyboard, custom events; `Menu`/`MenuItemSprite`/`Image`/`Label`/`Font`/`Toggle` tracking and activation; 2.x `registerScriptTouchHandler` delegates |
| [`rt/tmx.rs`](src/rt/tmx.rs) | `TMXTiledMap`: tilesets (external too), layers (XML, CSV, base64 + zlib/gzip), flips, object groups, properties, orthogonal/isometric/staggered/hex positions |
| [`rt/particle.rs`](src/rt/particle.rs) | `ParticleSystemQuad`: plist settings, gravity and radius modes, free/relative/grouped positions, auto-remove; `textureImageData` decoded by the image service and published by the host |
| [`rt/transition.rs`](src/rt/transition.rs) | `TransitionScene` lifecycle; Fade, CrossFade, MoveIn*, SlideIn*, ShrinkGrow, RotoZoom, JumpZoom; other transitions drawn as a cross-fade (reported) |
| [`rt/physics.rs`](src/rt/physics.rs) | 3.x `PhysicsWorld`/`PhysicsBody`/`PhysicsShape` in 2D: bodies following nodes, circles/boxes/polygons/edges, separating-axis overlap, category/contact-test rules of `collisionBeginCallback`, contact begin/separate events, gravity and velocity integration |
| [`rt/audio.rs`](src/rt/audio.rs), [`rt/user_default.rs`](src/rt/user_default.rs) | `SimpleAudioEngine` channels; `UserDefault.xml` and the writable path (files, `lfs.mkdir` directories, `writable.index`) on the save mount, restored at start |
| [`rt/quick2.rs`](src/rt/quick2.rs) | quick-cocos2d-x 2.x node touch: `addTouchEventListener`/`setTouchEnabled` on any non-layer node, the scene's touchable list sorted by draw order, its cascade bounding box (`setCascadeBoundingBox`, texture size), one targeted swallowing scene delegate; `CCEventDispatcher` script event listeners (enter/exit/transition/cleanup after the node handler, enter-frame) |
| `Scale9Sprite` ([`rt/sprite.rs`](src/rt/sprite.rs)) | 2.x extension and 3.x `cc.`/`ccui.` nine-slice sprites over the shared `crysirror_image::nine_slice` partition: cap insets (zero → centred third), preferred size, frames, `setScale9Enabled` |
| [`rt/render.rs`](src/rt/render.rs) | The visit as CrySirror retained layers: root GL→canvas flip, one group per node (`getNodeToParentTransform`), image quads, solid fills, glyph runs, tiles, particles, transition opacity/overlay |
| [`lua/`](src/lua/mod.rs) | tolua/tolua++ binding over `crysirror-lua`: class tables from the selected profile, userdata identity and peers, `tolua.*`, static/method dispatch, 2.x value structs, `cc.Handler` numbering by the game's own table, scoped `io`, `require` like `cocos2dx_lua_loader`, XXTEA (`setXXTEAKeyAndSign`, template default `2dxLua`/`XXTEA`), 3.0–3.2 `LuaEngine::init` scripts, callback errors reported through `__G__TRACKBACK__`; tolua++ `__call` constructors (`CCPoint(x, y)`), peer lookups through the peer's metatable (`class_index_event`), `LuaStack::addSearchPath`, `LuaLoadChunksFromZIP` (shared `crysirror_resource::zip`, XXTEA-signed archives), `io.output`/`write`/`lines`, `os.remove`/`rename` on the writable path; quick's extensions `cjson` (safe) and `lfs` |
| [`scripts.rs`](src/scripts.rs) | The framework scripts each release ships in its runtime (`scripts/lua.pack`, MIT), behind the game's own files |
| [`js/`](src/js/mod.rs) | JSB on Boa (`annex-b`): one constructor per profile class, natives over the same method layer as Lua (its Lua state is the value arena), the release's own `script/` framework (`jsb_prepare.js` 3.8+, `jsb_boot.js`, `jsb.js`, …) then `main.js`; native `ctor` + `_ctor`, `init*` as `create*` rebinding, lifecycle overrides with `_super` (`handleNodeEvent`), listener callback properties, `schedule`/`scheduleUpdate` with script `this`, `easing`/`repeat`/`speed` rebinding, `cc.p*`/`cp.v*` math, `sys.localStorage`, `require` with per-file error reports |
| [`adapter.rs`](src/adapter.rs) | `cocos2d` VM adapter: worker-indexed files, script thread, one tick per host frame (pointer as touch 0, keys as `EventKeyboard::KeyCode`), layer submission, audio, saves, image publication |

Launch detection (`crysirror-launch` `detect/cocos2d.rs`): simulator
projects (`config.json` `init_cfg`), 3.x `src/main.lua` and 2.x
`Resources/main.lua` trees using the cocos2d API, and quick-cocos2d-x 2.x
`scripts/main.lua` + `res/` projects (binding `quick`; release from the
framework's `cc.VERSION`, source or in `res/framework_precompiled.zip`;
frame from `config.lua` when it declares `CONFIG_SCREEN_ORIENTATION`), and
cocos2d-js / cocos2d-html5 projects (`project.json` + `main.js`; JSB with a
native runtime, `html5` with only a page, both on the JSB natives; frame
from the page's `<canvas>`; release from the engine's or the packaged
scripts' `cc.ENGINE_VERSION`, else the runtime binary, else 3.6.1). The release comes from
the `cocos2d-x X.Y` string in shipped runtime binaries, else the layout
(2.x tree → 2.2.6; `src/cocos` → 3.17.2; otherwise 3.2).

## Validation (2026-12-01)

Unit tests: `cargo test --release -p crysirror-cocos2d` (17). Behaviour on
open-source games, headless with the real player
:
a 3.2 shooter (loading, home menu, settings, play with physics contacts,
particles, score), a 3.x Flappy-style game running on the packed engine
scripts (ready, play, game over) and a 2.2.x card game (deal, touch
selection, play rounds), a quick-cocos2d-x 3.5 snake game, and a
quick-cocos2d-x 2.2.1 2048 game (framework from LuaJIT 2.0 chunks in a zip;
swipes merge tiles and score, the nine-sliced "New Game" button resets,
the saved board and best score come back on relaunch). Two local test
scenes cover DrawNode/ClippingNode/gradient/radial progress and physics
collision response with contact events. Audio was disabled in those runs;
GPU output was checked from captured frames. On the JS runtime the
cocos2d-js sample Moon Warriors plays (menu, flare transition, ship
following drags, enemies, bullets, explosions, score) with the 3.0, 3.6.1
and 3.17 JSB framework scripts and profiles.

## Remaining work list

1. Rendering: `RenderTexture`, `MotionStreak`, non-rectangular clipping
   stencils (clipped by bounds), tile/page-turn/3D transitions (drawn as
   cross-fades now), global Z order as a draw order.
2. Physics: friction, rotation response, joints, queries and ray casts;
   candidate for the shared `crysirror-physics` capability.
3. Formats: PVR/PVR.CCZ/ETC/KTX textures, binary BMFont, `SpriteBatchNode`
   texture checks, TMX `getTileAt` sprites.
4. Input: mouse and accelerometer listeners, multi-touch, 2.x keypad and
   accelerometer delegates, text input (`EditBox`).
5. Audio: 3.x `experimental::AudioEngine` (`ccexp.AudioEngine`) ids and
   finish callbacks; music state from host playback.
6. Extensions: `ccui` widgets/layouts, cocostudio readers/armature,
   spine, DragonBones, `ScrollView`/`TableView`, CCB, network as host policy.
7. Forks: quick-cocos2d-x 2.x natives beyond those the 2048 game reaches
   (`CCNative`, `CCCrypto`, `CCNetwork`/`CCHTTPRequest`, `CCPhysicsWorld`,
   keypad/accelerometer listeners; Lua `zlib`, `pack`, `socket`,
   `lsqlite3`), Cocos2d-Lua-Community.
8. JS: cocos2d-x 2.x JSB (its generated bindings are the separate
   `cocos2dx-autogen-bindings` submodule) and cocos2d-html5 2.x games;
   chipmunk physics behind `cp.*` (classes are registered, calls fail
   visibly); `cc.GLNode` drawing with `gl.*`; `jsb.reflection`.
9. Native snapshots are not offered (games keep their own saves, which
   persist).
