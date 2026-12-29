# KiriKiri / TJS2 / KAG developer reference

[All engines](README.md)

Mode: `adopt`.

## ABI and host contract

TJS2 bytecode, registered native APIs, KAG parser control tags and KAG/native
class methods have separate namespaces. TJS2 uses register operands and typed
values; property instruction families preserve direct/indexed/property forms.
Native API identity includes the registration receiver. Game-defined TJS
functions, KAG macros and computed property names are open namespaces rather
than a finite builtin syscall catalogue.

| Native area | CrySirror service / implementation | Return / completion |
| --- | --- | --- |
| TJS2 opcodes, values and property calls | `crysirror-tjs2` | Native registers, calls, exceptions and execution budgets. |
| KAG tags, macros, branches and extension loops | `crysirror-kag` / native KAG classes | Script continuation, parameters and current labels remain native. |
| Layers, images, transitions and draw plug-ins | Shared Image/Canvas/Layer/Vector services | Resource/capture completion before native acknowledgement. |
| Font, text, ruby and message UI | Shared Text and retained UI | KAG/native class layout policy stays separate from generic layout. |
| `System.confirm(message, caption?)` | Shared modal message dialog | Suspends the calling TJS frame. Yes returns `1`. No or Escape returns `0`. The initial focus is No. |
| `Rect()` / `Rect(existing)` / `Rect(left, top, right, bottom)` | TJS-owned signed edge value | `width` and `height` derive from edges. The right and bottom edges are exclusive for point tests. `clip` and `union` change the receiver only when the resulting area is positive. `nativeArray` requires native pointer interop. |
| `Layer.piledCopy` | Shared Canvas subtree capture | A composed copy runs pending paint callbacks in tree order and waits for their image jobs before freezing the scene. `ltPsScreen` uses the retained renderer's alpha-preserving screen blend. |
| `Layer.modulate(hue, saturation, luminance)` (`layerExImage.dll`) | Shared byte-domain HSL image effect | The effect updates RGB in the current drawing clip in main-image coordinates and preserves alpha. With a full drawing clip it affects the whole image. The TJS call resumes after the shared image result is available. |
| `Layer.clipAlphaRect` | Shared image processing / Canvas | The operation can suspend its paint callback. The presenter keeps the previous complete picture through the current paint pass, including later callbacks that prepare related layers. |
| `AlphaMovie.showNextImage` | Shared immutable media frame / Canvas | A layer or snapshot retains the selected picture after the movie advances or releases its decoder. |
| Sound buffers / movie layers | Shared Audio/Media | Native buffer/layer state, callbacks and waits. |
| XP3, plug-in facades and structured saves | Scoped resources, Storage and Documents | Declared native facades; original DLL code is not executed. |

The [storage plug-ins](../../crates/crysirror-krkr/src/storage_plugins.rs) use the
current client's mounts. The file information plug-in stores virtual times and
DOS flags in a separate cache, keyed by mount and path. It never changes ROM
contents or grants write permission. The folder picker suspends the caller
until confirmation or cancellation. A successful choice updates `params.name`.
Structured text files are encoded before the atomic write.

[Layer recording](../../crates/crysirror-krkr/src/draw_plugin/record.rs) keeps
the view separate from retained geometry. The [shared EMF+ codec](../../crates/crysirror-image/src/vector_record/emf/mod.rs)
embeds textures and preserves vector commands. The image worker replays a
loaded record before the layer replaces its previous recording.
The original DLL returns false even after a successful load. The static
`Motion.doAlphaMaskOperation` callback reproduces the parameter error in
[the k2 reconstruction](https://github.com/2468785842/krkr2/blob/7149e207a12209430f5d44ee7d2307f9e2fba6c7/cpp/plugins/motionplayer/PlayerLayerQuery.cpp#L716-L725).
`VertexBuffer.lock` returns a client-scoped mapping token. A native adapter
can borrow its bytes until unlock or invalidation.

The `layerExImage` clip contract follows [LayerExImage.cpp at 3aff625](https://github.com/wamsoft/layerExImage/blob/3aff625dba5c545ba722bb43b0a5ca1ad4f4336d/LayerExImage.cpp#L20-L28).

AJPM Mode A movie frames carry color and a separate compressed alpha plane.
The shared codec combines them before the retained Canvas receives the frame.

`{name}` in a registration is a parameterized name expression; its loop or
caller supplies the name. Selector rules show its routing body and guards.
The 128-entry TJS2 catalogue is a bytecode namespace, not a total for KAG tags or
native class APIs. Registered names do not imply every argument/plugin variant.
Unsupported plugin, protection and native ABI profiles remain explicit.

Source: [TJS2 VM](../../crates/crysirror-tjs2/src/vm/),
[KAG parser](../../crates/crysirror-kag/src/parser.rs),
[native adapter](../../crates/crysirror-krkr/src/).
Compatibility and supported plug-ins: [KiriKiri guide](../KIRIKIRI.md).
Behavior: bitmap batch validation.
Native rectangle reference: [KiriKiri Z RectItf.cpp](https://github.com/krkrz/krkrz/blob/fd5c4baa6a2ef5978db1bd043634351f48667daf/visual/RectItf.cpp) and [ComplexRect.cpp](https://github.com/krkrz/krkrz/blob/fd5c4baa6a2ef5978db1bd043634351f48667daf/visual/ComplexRect.cpp).

<!-- BEGIN GENERATED DISPATCH TABLES -->

## Opcode and API implementation tables

`Handled` means an executable source branch exists. It is not a claim that every argument/subselector or a complete game has been audited. Explicit gaps are shown per row.

| Status | Entries |
| --- | ---: |
| Empty handler | 4 |
| Handled | 2177 |
| Parameterized | 27 |
| Partial | 2 |
| Unsupported | 6 |

These tables cover the checked-in catalogues and explicit dispatch branches. An engine-wide upstream denominator is not inferred from these rows.

Native API names use the Rust registration receiver when the native class is selected dynamically. The section names identify the registration module and function.

## KAG parser control tags

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `call` | Call a function | Handled | — | [parser.rs:1978](../../crates/crysirror-kag/src/parser.rs#L1978) |
| `else` | else | Handled | — | [parser.rs:1925](../../crates/crysirror-kag/src/parser.rs#L1925) |
| `elsif` | elsif | Handled | — | [parser.rs:1906](../../crates/crysirror-kag/src/parser.rs#L1906) |
| `emb` | emb | Handled | — | [parser.rs:1963](../../crates/crysirror-kag/src/parser.rs#L1963) |
| `endif` | endif | Handled | — | [parser.rs:1932](../../crates/crysirror-kag/src/parser.rs#L1932) |
| `endignore` | endignore | Handled | — | [parser.rs:1936](../../crates/crysirror-kag/src/parser.rs#L1936) |
| `endmacro` | endmacro | Unsupported | endmacro tag without a matching macro tag | [parser.rs:1953](../../crates/crysirror-kag/src/parser.rs#L1953) |
| `erasemacro` | erasemacro | Handled | — | [parser.rs:1956](../../crates/crysirror-kag/src/parser.rs#L1956) |
| `if` | if | Handled | — | [parser.rs:1878](../../crates/crysirror-kag/src/parser.rs#L1878) |
| `ignore` | ignore | Handled | — | [parser.rs:1892](../../crates/crysirror-kag/src/parser.rs#L1892) |
| `jump` | Transfer to another scenario | Handled | — | [parser.rs:1974](../../crates/crysirror-kag/src/parser.rs#L1974) |
| `macro` | macro | Handled | — | [parser.rs:1949](../../crates/crysirror-kag/src/parser.rs#L1949) |
| `macropop` | macropop | Handled | — | [parser.rs:1986](../../crates/crysirror-kag/src/parser.rs#L1986) |
| `return` | return | Handled | — | [parser.rs:1982](../../crates/crysirror-kag/src/parser.rs#L1982) |

## Registered TJS native APIs / accessors / bind

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.area` | area | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.aspectRatio` | aspectRatio | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.automaticCulling` | automaticCulling | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.center` | center | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.debugDataVisible` | debugDataVisible | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.farValue` | farValue | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.fov` | fov | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.height` | height | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.id` | id | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.inputReceiverEnabled` | inputReceiverEnabled | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.left` | left | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.mesh` | mesh | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.name` | name | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.nearValue` | nearValue | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.orthogonal` | orthogonal | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.parent` | parent | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.position` | position | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.projectionMatrix` | projectionMatrix | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.readOnlymaterials` | readOnlymaterials | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.rotation` | rotation | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.scale` | scale | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.size` | size | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.target` | target | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.top` | top | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.triangleSelector` | triangleSelector | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.upVector` | upVector | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.visible` | visible | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |
| `h.width` | width | Handled | — | [accessors.rs:10](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L10) |

## Registered TJS native APIs / accessors / node_methods

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.clone` | clone | Handled | — | [accessors.rs:110](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L110) |
| `h.deserializeAttributes` | deserializeAttributes | Handled | — | [accessors.rs:117](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L117) |
| `h.serializeAttributes` | serializeAttributes | Handled | — | [accessors.rs:117](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L117) |

## Registered TJS native APIs / accessors / rect

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.area` | area | Handled | — | [accessors.rs:227](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L227) |
| `h.center` | center | Handled | — | [accessors.rs:227](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L227) |
| `h.clipAgainst` | clipAgainst | Handled | — | [accessors.rs:263](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L263) |
| `h.constrainTo` | constrainTo | Handled | — | [accessors.rs:263](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L263) |
| `h.height` | height | Handled | — | [accessors.rs:201](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L201) |
| `h.isPointInside` | isPointInside | Handled | — | [accessors.rs:263](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L263) |
| `h.isRectCollided` | isRectCollided | Handled | — | [accessors.rs:263](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L263) |
| `h.isValid` | isValid | Handled | — | [accessors.rs:263](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L263) |
| `h.left` | left | Handled | — | [accessors.rs:201](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L201) |
| `h.repair` | repair | Handled | — | [accessors.rs:263](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L263) |
| `h.size` | size | Handled | — | [accessors.rs:227](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L227) |
| `h.top` | top | Handled | — | [accessors.rs:201](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L201) |
| `h.width` | width | Handled | — | [accessors.rs:201](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L201) |

## Registered TJS native APIs / alpha_movie / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.FPSRate` | FPSRate | Handled | — | [alpha_movie.rs:242](../../crates/crysirror-krkr/src/alpha_movie.rs#L242) |
| `c.FPSScale` | FPSScale | Handled | — | [alpha_movie.rs:242](../../crates/crysirror-krkr/src/alpha_movie.rs#L242) |
| `c.frame` | frame | Handled | — | [alpha_movie.rs:214](../../crates/crysirror-krkr/src/alpha_movie.rs#L214) |
| `c.numOfFrame` | numOfFrame | Handled | — | [alpha_movie.rs:242](../../crates/crysirror-krkr/src/alpha_movie.rs#L242) |
| `c.screenHeight` | screenHeight | Handled | — | [alpha_movie.rs:242](../../crates/crysirror-krkr/src/alpha_movie.rs#L242) |
| `c.screenWidth` | screenWidth | Handled | — | [alpha_movie.rs:242](../../crates/crysirror-krkr/src/alpha_movie.rs#L242) |

## Registered TJS native APIs / animator / attach

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `node.addAnimator` | addAnimator | Handled | — | [animator.rs:56](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L56) |
| `node.removeAnimator` | removeAnimator | Handled | — | [animator.rs:56](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L56) |
| `node.removeAnimators` | removeAnimators | Handled | — | [animator.rs:56](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L56) |

## Registered TJS native APIs / animator / methods

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `id.animateNode` | animateNode | Handled | — | [animator.rs:114](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L114) |
| `id.createClone` | createClone | Handled | — | [animator.rs:122](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L122) |
| `id.getType` | getType | Handled | — | [animator.rs:100](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L100) |

## Registered TJS native APIs / animator / register

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `m.createDeleteAnimator` | createDeleteAnimator | Handled | — | [animator.rs:33](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L33) |
| `m.createFlyCircleAnimator` | createFlyCircleAnimator | Handled | — | [animator.rs:33](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L33) |
| `m.createFlyStraightAnimator` | createFlyStraightAnimator | Handled | — | [animator.rs:33](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L33) |
| `m.createRotationAnimator` | createRotationAnimator | Handled | — | [animator.rs:33](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L33) |

## Registered TJS native APIs / binary_stream / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.mode` | mode | Handled | — | [binary_stream.rs:415](../../crates/crysirror-krkr/src/binary_stream.rs#L415) |
| `c.storage` | storage | Handled | — | [binary_stream.rs:406](../../crates/crysirror-krkr/src/binary_stream.rs#L406) |

## Registered TJS native APIs / bindings / adaptor

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.assign` | assign | Handled | — | [bindings.rs:462](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L462) |
| `h.captureCanvas` | captureCanvas | Handled | — | [bindings.rs:452](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L452) |
| `h.clear` | clear | Handled | — | [bindings.rs:472](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L472) |
| `h.layerTreeOwnerInterface` | layerTreeOwnerInterface | Handled | — | [bindings.rs:442](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L442) |
| `h.setPos` | setPos | Handled | — | [bindings.rs:445](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L445) |
| `h.targetLayer` | targetLayer | Handled | — | [bindings.rs:423](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L423) |

## Registered TJS native APIs / bindings / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.setCoord` | setCoord | Handled | — | [bindings.rs:326](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L326) |
| `c.setFlip` | setFlip | Handled | — | [bindings.rs:318](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L318) |
| `c.setSlant` | setSlant | Handled | — | [bindings.rs:318](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L318) |
| `c.setZoom` | setZoom | Handled | — | [bindings.rs:318](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L318) |
| `h.call` | Call a function | Handled | — | [bindings.rs:204](../../crates/crysirror-krkr/src/script_plugins/bindings.rs#L204) |
| `h.start` | start | Handled | — | [bindings.rs:209](../../crates/crysirror-krkr/src/script_plugins/bindings.rs#L209) |
| `h.stop` | stop | Handled | — | [bindings.rs:209](../../crates/crysirror-krkr/src/script_plugins/bindings.rs#L209) |
| `module.setMaxTextureSize` | setMaxTextureSize | Handled | — | [bindings.rs:211](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L211) |
| `motion.getD3DAvailable` | getD3DAvailable | Handled | — | [bindings.rs:193](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L193) |
| `scripts.compileSQ` | compileSQ | Handled | — | [bindings.rs:165](../../crates/crysirror-krkr/src/script_plugins/bindings.rs#L165) |
| `scripts.compileStorageSQ` | compileStorageSQ | Handled | — | [bindings.rs:165](../../crates/crysirror-krkr/src/script_plugins/bindings.rs#L165) |
| `src.drawLayer` | drawLayer | Handled | — | [bindings.rs:239](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L239) |

## Registered TJS native APIs / bindings / manager

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.bufLayer` | bufLayer | Handled | — | [bindings.rs:50](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L50) |
| `c.findMotion` | findMotion | Handled | — | [bindings.rs:52](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L52) |
| `c.findSource` | findSource | Handled | — | [bindings.rs:52](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L52) |
| `c.isExistMotion` | isExistMotion | Handled | — | [bindings.rs:52](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L52) |
| `c.setEmotePSBDecryptFunc` | setEmotePSBDecryptFunc | Handled | — | [bindings.rs:31](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L31) |
| `c.setEmotePSBDecryptSeed` | setEmotePSBDecryptSeed | Handled | — | [bindings.rs:31](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L31) |

## Registered TJS native APIs / bindings / player_members

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.addPlayCallback` | addPlayCallback | Handled | — | [bindings.rs:702](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L702) |
| `c.adjustGamma` | adjustGamma | Handled | — | [bindings.rs:670](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L670) |
| `c.alphaOpAdd` | alphaOpAdd | Handled | — | [bindings.rs:702](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L702) |
| `c.assignState` | assignState | Handled | — | [bindings.rs:702](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L702) |
| `c.bounds` | bounds | Handled | — | [bindings.rs:562](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L562) |
| `c.busy` | busy | Handled | — | [bindings.rs:584](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L584) |
| `c.calcViewParam` | calcViewParam | Handled | — | [bindings.rs:702](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L702) |
| `c.cameraPosition` | cameraPosition | Handled | — | [bindings.rs:584](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L584) |
| `c.contains` | contains | Handled | — | [bindings.rs:570](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L570) |
| `c.convergeBustControl` | convergeBustControl | Handled | — | [bindings.rs:847](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L847) |
| `c.convergeClampControl` | convergeClampControl | Handled | — | [bindings.rs:847](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L847) |
| `c.convergeEyeControl` | convergeEyeControl | Handled | — | [bindings.rs:847](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L847) |
| `c.convergeHairControl` | convergeHairControl | Handled | — | [bindings.rs:847](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L847) |
| `c.convergeLoopControl` | convergeLoopControl | Handled | — | [bindings.rs:847](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L847) |
| `c.convergePartsControl` | convergePartsControl | Handled | — | [bindings.rs:847](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L847) |
| `c.convergePendControl` | convergePendControl | Handled | — | [bindings.rs:847](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L847) |
| `c.copyRect` | copyRect | Handled | — | [bindings.rs:670](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L670) |
| `c.create` | create | Handled | — | [bindings.rs:702](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L702) |
| `c.deactivateSelectorTarget` | deactivateSelectorTarget | Handled | — | [bindings.rs:702](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L702) |
| `c.drawNitro2D` | drawNitro2D | Handled | — | [bindings.rs:665](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L665) |
| `c.drawToIrrlicht` | drawToIrrlicht | Handled | — | [bindings.rs:665](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L665) |
| `c.emoteEdit` | emoteEdit | Handled | — | [bindings.rs:702](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L702) |
| `c.getColor` | getColor | Handled | — | [bindings.rs:702](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L702) |
| `c.getRot` | getRot | Handled | — | [bindings.rs:702](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L702) |
| `c.getScale` | getScale | Handled | — | [bindings.rs:702](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L702) |
| `c.hide` | hide | Handled | — | [bindings.rs:702](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L702) |
| `c.hitTest` | hitTest | Handled | — | [bindings.rs:570](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L570) |
| `c.isPlaying` | isPlaying | Handled | — | [bindings.rs:702](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L702) |
| `c.isSelectorTarget` | isSelectorTarget | Handled | — | [bindings.rs:702](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L702) |
| `c.left` | left | Handled | — | [bindings.rs:584](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L584) |
| `c.metadata` | metadata | Handled | — | [bindings.rs:584](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L584) |
| `c.module` | module | Handled | — | [bindings.rs:584](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L584) |
| `c.playCallback` | playCallback | Handled | — | [bindings.rs:584](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L584) |
| `c.processedMeshVerticesNum` | processedMeshVerticesNum | Handled | — | [bindings.rs:562](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L562) |
| `c.setMirror` | setMirror | Handled | — | [bindings.rs:665](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L665) |
| `c.setOpacity` | setOpacity | Handled | — | [bindings.rs:702](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L702) |
| `c.setRot` | setRot | Handled | — | [bindings.rs:665](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L665) |
| `c.setStereovisionCameraPosition` | setStereovisionCameraPosition | Handled | — | [bindings.rs:665](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L665) |
| `c.setVisible` | setVisible | Handled | — | [bindings.rs:702](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L702) |
| `c.show` | show | Handled | — | [bindings.rs:702](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L702) |
| `c.stealthChara` | stealthChara | Handled | — | [bindings.rs:584](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L584) |
| `c.top` | top | Handled | — | [bindings.rs:584](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L584) |

## Registered TJS native APIs / bindings / surface

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.registerBg` | registerBg | Handled | — | [bindings.rs:364](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L364) |
| `c.registerCaption` | registerCaption | Handled | — | [bindings.rs:364](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L364) |
| `c.removeAllBg` | removeAllBg | Handled | — | [bindings.rs:364](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L364) |
| `c.removeAllCaption` | removeAllCaption | Handled | — | [bindings.rs:364](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L364) |
| `c.removeAllTextures` | removeAllTextures | Handled | — | [bindings.rs:386](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L386) |
| `c.setClearColor` | setClearColor | Handled | — | [bindings.rs:364](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L364) |
| `c.setResizable` | setResizable | Handled | — | [bindings.rs:364](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L364) |
| `c.setSize` | setSize | Handled | — | [bindings.rs:403](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L403) |
| `c.unloadUnusedTextures` | unloadUnusedTextures | Handled | — | [bindings.rs:386](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L386) |

## Registered TJS native APIs / blob / layer_buffers

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `class.mainImageBuffer` | mainImageBuffer | Handled | — | [blob.rs:299](../../crates/crysirror-krkr/src/edit_dialog/blob.rs#L299) |
| `class.mainImageBufferForWrite` | mainImageBufferForWrite | Handled | — | [blob.rs:299](../../crates/crysirror-krkr/src/edit_dialog/blob.rs#L299) |
| `class.mainImageBufferPitch` | mainImageBufferPitch | Handled | — | [blob.rs:299](../../crates/crysirror-krkr/src/edit_dialog/blob.rs#L299) |
| `class.provinceImageBuffer` | provinceImageBuffer | Handled | — | [blob.rs:299](../../crates/crysirror-krkr/src/edit_dialog/blob.rs#L299) |
| `class.provinceImageBufferForWrite` | provinceImageBufferForWrite | Handled | — | [blob.rs:299](../../crates/crysirror-krkr/src/edit_dialog/blob.rs#L299) |
| `class.provinceImageBufferPitch` | provinceImageBufferPitch | Handled | — | [blob.rs:299](../../crates/crysirror-krkr/src/edit_dialog/blob.rs#L299) |

## Registered TJS native APIs / bridge / members

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `target.{name}` | {name} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [bridge.rs:28](../../crates/crysirror-krkr/src/irrlicht/bridge.rs#L28) |

## Registered TJS native APIs / buffer / bounds

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `owner.boundingBox` | boundingBox | Handled | — | [buffer.rs:37](../../crates/crysirror-krkr/src/irrlicht/mesh/buffer.rs#L37) |

## Registered TJS native APIs / buffer / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `buf.append` | append | Handled | — | [buffer.rs:113](../../crates/crysirror-krkr/src/irrlicht/mesh/buffer.rs#L113) |
| `buf.getIndexCount` | getIndexCount | Handled | — | [buffer.rs:113](../../crates/crysirror-krkr/src/irrlicht/mesh/buffer.rs#L113) |
| `buf.getMaterial` | getMaterial | Handled | — | [buffer.rs:113](../../crates/crysirror-krkr/src/irrlicht/mesh/buffer.rs#L113) |
| `buf.getVertexCount` | getVertexCount | Handled | — | [buffer.rs:113](../../crates/crysirror-krkr/src/irrlicht/mesh/buffer.rs#L113) |
| `buf.getVertexType` | getVertexType | Handled | — | [buffer.rs:113](../../crates/crysirror-krkr/src/irrlicht/mesh/buffer.rs#L113) |

## Registered TJS native APIs / builtins / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `global.Array` | Array | Handled | — | [builtins.rs:19](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L19) |
| `global.Date` | Date | Handled | — | [builtins.rs:27](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L27) |
| `global.Dictionary` | Dictionary | Handled | — | [builtins.rs:21](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L21) |
| `global.Exception` | Exception | Handled | — | [builtins.rs:30](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L30) |
| `global.RegExp` | RegExp | Handled | — | [builtins.rs:23](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L23) |
| `regexp.last` | last | Handled | Read-only | [builtins.rs:24](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L24) |

## Registered TJS native APIs / builtins / install_empty_finalize

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `handle.finalize` | finalize | Handled | — | [builtins.rs:62](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L62) |

## Registered TJS native APIs / builtins / install_math

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `math.RandomGenerator` | RandomGenerator | Handled | — | [builtins.rs:233](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L233) |
| `math.abs` | abs | Handled | — | [builtins.rs:202](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L202) |
| `math.acos` | acos | Handled | — | [builtins.rs:203](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L203) |
| `math.asin` | asin | Handled | — | [builtins.rs:204](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L204) |
| `math.atan` | atan | Handled | — | [builtins.rs:205](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L205) |
| `math.atan2` | atan2 | Handled | — | [builtins.rs:215](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L215) |
| `math.ceil` | ceil | Handled | — | [builtins.rs:206](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L206) |
| `math.cos` | cos | Handled | — | [builtins.rs:212](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L212) |
| `math.exp` | exp | Handled | — | [builtins.rs:207](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L207) |
| `math.floor` | floor | Handled | — | [builtins.rs:208](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L208) |
| `math.log` | log | Handled | — | [builtins.rs:209](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L209) |
| `math.max` | max | Handled | — | [builtins.rs:217](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L217) |
| `math.min` | min | Handled | — | [builtins.rs:218](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L218) |
| `math.pow` | pow | Handled | — | [builtins.rs:216](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L216) |
| `math.random` | random | Handled | — | [builtins.rs:221](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L221) |
| `math.round` | round | Handled | — | [builtins.rs:210](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L210) |
| `math.sin` | sin | Handled | — | [builtins.rs:211](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L211) |
| `math.sqrt` | sqrt | Handled | — | [builtins.rs:213](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L213) |
| `math.tan` | tan | Handled | — | [builtins.rs:214](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L214) |

## Registered TJS native APIs / builtins / native_regexp

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `handle._compile` | _compile | Handled | — | [builtins.rs:131](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L131) |
| `handle.compile` | compile | Handled | — | [builtins.rs:130](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L130) |
| `handle.exec` | exec | Handled | — | [builtins.rs:145](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L145) |
| `handle.match` | match | Handled | — | [builtins.rs:144](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L144) |
| `handle.matches` | matches | Handled | Read-only | [builtins.rs:132](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L132) |
| `handle.rightContext` | rightContext | Handled | Read-only | [builtins.rs:138](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L138) |
| `handle.test` | test | Handled | — | [builtins.rs:143](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L143) |

## Registered TJS native APIs / builtins / random_generator

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `handle.random` | random | Handled | — | [builtins.rs:357](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L357) |
| `handle.random32` | random32 | Handled | — | [builtins.rs:359](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L359) |
| `handle.random63` | random63 | Handled | — | [builtins.rs:360](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L360) |
| `handle.random64` | random64 | Handled | — | [builtins.rs:361](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L361) |
| `handle.randomize` | randomize | Handled | — | [builtins.rs:358](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L358) |
| `handle.serialize` | serialize | Handled | — | [builtins.rs:362](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L362) |

## Registered TJS native APIs / callbacks / invoke

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `o.getByte` | getByte | Handled | — | [callbacks.rs:52](../../crates/crysirror-krkr/src/edit_dialog/callbacks.rs#L52) |
| `o.getDWord` | getDWord | Handled | — | [callbacks.rs:52](../../crates/crysirror-krkr/src/edit_dialog/callbacks.rs#L52) |
| `o.getWord` | getWord | Handled | — | [callbacks.rs:52](../../crates/crysirror-krkr/src/edit_dialog/callbacks.rs#L52) |

## Registered TJS native APIs / callbacks / paint_inner

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `o.draw` | draw | Handled | — | [callbacks.rs:192](../../crates/crysirror-krkr/src/edit_dialog/callbacks.rs#L192) |

## Registered TJS native APIs / canvas / install_canvas

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.blendMode` | blendMode | Handled | — | [canvas.rs:983](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L983) |
| `c.clearColor` | clearColor | Handled | — | [canvas.rs:983](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L983) |
| `c.clipRect` | clipRect | Handled | — | [canvas.rs:949](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L949) |
| `c.defaultFillShader` | defaultFillShader | Handled | — | [canvas.rs:949](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L949) |
| `c.defaultShader` | defaultShader | Handled | — | [canvas.rs:949](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L949) |
| `c.enableClipRect` | enableClipRect | Handled | — | [canvas.rs:983](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L983) |
| `c.enableCulling` | enableCulling | Handled | — | [canvas.rs:983](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L983) |
| `c.matrix` | matrix | Handled | — | [canvas.rs:949](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L949) |
| `c.renderTarget` | renderTarget | Handled | — | [canvas.rs:949](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L949) |

## Registered TJS native APIs / canvas / install_compositor

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.GLGetProcAddress` | GLGetProcAddress | Handled | — | [canvas.rs:1208](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L1208) |
| `c.blendMode` | blendMode | Handled | — | [canvas.rs:1169](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L1169) |
| `c.screenHeight` | screenHeight | Handled | — | [canvas.rs:1195](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L1195) |
| `c.screenWidth` | screenWidth | Handled | — | [canvas.rs:1195](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L1195) |
| `c.unpremultiply` | unpremultiply | Handled | — | [canvas.rs:1183](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L1183) |

## Registered TJS native APIs / classes / install_appearance

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.addBrush` | addBrush | Handled | — | [classes.rs:485](../../crates/crysirror-krkr/src/draw_plugin/classes.rs#L485) |
| `h.addPen` | addPen | Handled | — | [classes.rs:492](../../crates/crysirror-krkr/src/draw_plugin/classes.rs#L492) |

## Registered TJS native APIs / classes / install_path

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.drawPath` | drawPath | Handled | — | [classes.rs:558](../../crates/crysirror-krkr/src/draw_plugin/classes.rs#L558) |
| `h.{name}` | {name} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [classes.rs:546](../../crates/crysirror-krkr/src/draw_plugin/classes.rs#L546) |

## Registered TJS native APIs / classic_device / d3d

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `d.getVisible` | getVisible | Handled | — | [classic_device.rs:166](../../crates/crysirror-krkr/src/classic_device.rs#L166) |
| `d.setSize` | setSize | Handled | — | [classic_device.rs:156](../../crates/crysirror-krkr/src/classic_device.rs#L156) |
| `d.setVisible` | setVisible | Handled | — | [classic_device.rs:166](../../crates/crysirror-krkr/src/classic_device.rs#L166) |
| `d.{dest}` | {dest} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [classic_device.rs:145](../../crates/crysirror-krkr/src/classic_device.rs#L145) |
| `d.{name}` | {name} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [classic_device.rs:132](../../crates/crysirror-krkr/src/classic_device.rs#L132) |

## Registered TJS native APIs / classic_plugins / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.decode` | decode | Handled | — | [classic_plugins.rs:44](../../crates/crysirror-krkr/src/classic_plugins.rs#L44) |
| `c.displayTopic` | displayTopic | Handled | — | [classic_plugins.rs:146](../../crates/crysirror-krkr/src/classic_plugins.rs#L146) |
| `c.encode` | encode | Handled | — | [classic_plugins.rs:39](../../crates/crysirror-krkr/src/classic_plugins.rs#L39) |
| `global(rt, "System")?.getAboutString` | getAboutString | Handled | — | [classic_plugins.rs:115](../../crates/crysirror-krkr/src/classic_plugins.rs#L115) |
| `global.AdjustMoni` | AdjustMoni | Handled | — | [classic_plugins.rs:122](../../crates/crysirror-krkr/src/classic_plugins.rs#L122) |
| `global.saveLayerImage` | saveLayerImage | Handled | — | [classic_plugins.rs:100](../../crates/crysirror-krkr/src/classic_plugins.rs#L100) |
| `global.wmrStartDump` | wmrStartDump | Handled | — | [classic_plugins.rs:126](../../crates/crysirror-krkr/src/classic_plugins.rs#L126) |
| `global.wmrStopDump` | wmrStopDump | Handled | — | [classic_plugins.rs:126](../../crates/crysirror-krkr/src/classic_plugins.rs#L126) |
| `layer.drawQRCode` | drawQRCode | Handled | — | [classic_plugins.rs:78](../../crates/crysirror-krkr/src/classic_plugins.rs#L78) |
| `scripts.addProgId` | addProgId | Handled | — | [classic_plugins.rs:152](../../crates/crysirror-krkr/src/classic_plugins.rs#L152) |
| `scripts.execStorageWSH` | execStorageWSH | Partial | unsupported WSH language {language} | [classic_plugins.rs:170](../../crates/crysirror-krkr/src/classic_plugins.rs#L170) |
| `scripts.execWSH` | execWSH | Partial | unsupported WSH language {language} | [classic_plugins.rs:170](../../crates/crysirror-krkr/src/classic_plugins.rs#L170) |

## Registered TJS native APIs / classic_plugins / tray

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `window.popupTasktrayInfo` | popupTasktrayInfo | Handled | — | [classic_plugins.rs:392](../../crates/crysirror-krkr/src/classic_plugins.rs#L392) |
| `window.tasktrayEnable` | tasktrayEnable | Handled | — | [classic_plugins.rs:361](../../crates/crysirror-krkr/src/classic_plugins.rs#L361) |
| `window.tasktrayHint` | tasktrayHint | Handled | — | [classic_plugins.rs:361](../../crates/crysirror-krkr/src/classic_plugins.rs#L361) |

## Registered TJS native APIs / clip / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `ctor.validate` | validate | Handled | — | [clip.rs:531](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L531) |
| `h.external_count` | external_count | Handled | Read-only | [clip.rs:458](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L458) |
| `h.height` | height | Handled | Read-only | [clip.rs:458](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L458) |
| `h.is_loaded` | is_loaded | Handled | Read-only | [clip.rs:458](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L458) |
| `h.layer_count` | layer_count | Handled | Read-only | [clip.rs:458](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L458) |
| `h.resolution` | resolution | Handled | Read-only | [clip.rs:458](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L458) |
| `h.root_layer` | root_layer | Handled | Read-only | [clip.rs:458](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L458) |
| `h.width` | width | Handled | Read-only | [clip.rs:458](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L458) |
| `h.{op}` | {op} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [clip.rs:444](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L444) |

## Registered TJS native APIs / clipboard / extend

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.asTJS` | asTJS | Handled | — | [clipboard.rs:170](../../crates/crysirror-krkr/src/clipboard.rs#L170) |
| `h.getAsBitmap` | getAsBitmap | Handled | — | [clipboard.rs:225](../../crates/crysirror-krkr/src/clipboard.rs#L225) |
| `h.setAsBitmap` | setAsBitmap | Handled | — | [clipboard.rs:214](../../crates/crysirror-krkr/src/clipboard.rs#L214) |
| `h.setMultipleData` | setMultipleData | Handled | — | [clipboard.rs:190](../../crates/crysirror-krkr/src/clipboard.rs#L190) |
| `w.clipboardWatchEnabled` | clipboardWatchEnabled | Handled | — | [clipboard.rs:244](../../crates/crysirror-krkr/src/clipboard.rs#L244) |

## Registered TJS native APIs / clipboard / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.asText` | asText | Handled | — | [clipboard.rs:135](../../crates/crysirror-krkr/src/clipboard.rs#L135) |
| `h.hasFormat` | hasFormat | Handled | — | [clipboard.rs:149](../../crates/crysirror-krkr/src/clipboard.rs#L149) |

## Registered TJS native APIs / collision / register

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `anim.isFalling` | isFalling | Handled | — | [collision.rs:74](../../crates/crysirror-krkr/src/irrlicht/collision.rs#L74) |
| `manager.createCollisionResponseAnimator` | createCollisionResponseAnimator | Handled | — | [collision.rs:39](../../crates/crysirror-krkr/src/irrlicht/collision.rs#L39) |
| `manager.createOctTreeTriangleSelector` | createOctTreeTriangleSelector | Handled | — | [collision.rs:18](../../crates/crysirror-krkr/src/irrlicht/collision.rs#L18) |
| `manager.createTerrainTriangleSelector` | createTerrainTriangleSelector | Handled | — | [collision.rs:18](../../crates/crysirror-krkr/src/irrlicht/collision.rs#L18) |
| `manager.createTriangleSelector` | createTriangleSelector | Handled | — | [collision.rs:18](../../crates/crysirror-krkr/src/irrlicht/collision.rs#L18) |
| `manager.createTriangleSelectorFromBoundingBox` | createTriangleSelectorFromBoundingBox | Handled | — | [collision.rs:18](../../crates/crysirror-krkr/src/irrlicht/collision.rs#L18) |

## Registered TJS native APIs / color / choose

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.onCommand` | onCommand | Handled | — | [color.rs:97](../../crates/crysirror-krkr/src/edit_dialog/color.rs#L97) |
| `h.onInit` | onInit | Handled | — | [color.rs:93](../../crates/crysirror-krkr/src/edit_dialog/color.rs#L93) |

## Registered TJS native APIs / colors / bind

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.{key}` | {key} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [colors.rs:51](../../crates/crysirror-krkr/src/magick/colors.rs#L51) |

## Registered TJS native APIs / colors / factories

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.HSL` | HSL | Handled | — | [colors.rs:7](../../crates/crysirror-krkr/src/magick/colors.rs#L7) |
| `c.YUV` | YUV | Handled | — | [colors.rs:7](../../crates/crysirror-krkr/src/magick/colors.rs#L7) |
| `c.scaleDoubleToQuantum` | scaleDoubleToQuantum | Handled | — | [colors.rs:22](../../crates/crysirror-krkr/src/magick/colors.rs#L22) |
| `c.scaleQuantumToDouble` | scaleQuantumToDouble | Handled | — | [colors.rs:22](../../crates/crysirror-krkr/src/magick/colors.rs#L22) |

## Registered TJS native APIs / controls / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.alighMode` | alighMode | Handled | — | [controls.rs:423](../../crates/crysirror-krkr/src/flash_player/controls.rs#L423) |
| `h.allowScriptAccess` | allowScriptAccess | Handled | — | [controls.rs:423](../../crates/crysirror-krkr/src/flash_player/controls.rs#L423) |
| `h.backgroundColor` | backgroundColor | Handled | — | [controls.rs:423](../../crates/crysirror-krkr/src/flash_player/controls.rs#L423) |
| `h.base` | base | Handled | — | [controls.rs:423](../../crates/crysirror-krkr/src/flash_player/controls.rs#L423) |
| `h.bgColor` | bgColor | Handled | — | [controls.rs:423](../../crates/crysirror-krkr/src/flash_player/controls.rs#L423) |
| `h.callFunction` | callFunction | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.deviceFont` | deviceFont | Handled | — | [controls.rs:423](../../crates/crysirror-krkr/src/flash_player/controls.rs#L423) |
| `h.disableLocalSecurity` | disableLocalSecurity | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.doMouseEnter` | doMouseEnter | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.doMouseLeave` | doMouseLeave | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.doMouseWheel` | doMouseWheel | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.embedMovie` | embedMovie | Handled | — | [controls.rs:423](../../crates/crysirror-krkr/src/flash_player/controls.rs#L423) |
| `h.enforceLocalSecurity` | enforceLocalSecurity | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.flashVars` | flashVars | Handled | — | [controls.rs:423](../../crates/crysirror-krkr/src/flash_player/controls.rs#L423) |
| `h.flashVersion` | flashVersion | Handled | — | [controls.rs:423](../../crates/crysirror-krkr/src/flash_player/controls.rs#L423) |
| `h.getLastTJSError` | getLastTJSError | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.getVariable` | getVariable | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.loadMovie` | loadMovie | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.menu` | menu | Handled | — | [controls.rs:423](../../crates/crysirror-krkr/src/flash_player/controls.rs#L423) |
| `h.movieData` | movieData | Handled | — | [controls.rs:423](../../crates/crysirror-krkr/src/flash_player/controls.rs#L423) |
| `h.pan` | pan | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.profile` | profile | Handled | — | [controls.rs:423](../../crates/crysirror-krkr/src/flash_player/controls.rs#L423) |
| `h.profileAddress` | profileAddress | Handled | — | [controls.rs:423](../../crates/crysirror-krkr/src/flash_player/controls.rs#L423) |
| `h.profilePort` | profilePort | Handled | — | [controls.rs:423](../../crates/crysirror-krkr/src/flash_player/controls.rs#L423) |
| `h.quality` | quality | Handled | — | [controls.rs:423](../../crates/crysirror-krkr/src/flash_player/controls.rs#L423) |
| `h.quality2` | quality2 | Handled | — | [controls.rs:423](../../crates/crysirror-krkr/src/flash_player/controls.rs#L423) |
| `h.sAlign` | sAlign | Handled | — | [controls.rs:423](../../crates/crysirror-krkr/src/flash_player/controls.rs#L423) |
| `h.scale` | scale | Handled | — | [controls.rs:423](../../crates/crysirror-krkr/src/flash_player/controls.rs#L423) |
| `h.scaleMode` | scaleMode | Handled | — | [controls.rs:423](../../crates/crysirror-krkr/src/flash_player/controls.rs#L423) |
| `h.seamlessTabbing` | seamlessTabbing | Handled | — | [controls.rs:423](../../crates/crysirror-krkr/src/flash_player/controls.rs#L423) |
| `h.setVariable` | setVariable | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.setZoomRect` | setZoomRect | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.swRemote` | swRemote | Handled | — | [controls.rs:423](../../crates/crysirror-krkr/src/flash_player/controls.rs#L423) |
| `h.tCallFrame` | tCallFrame | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.tCallLabel` | tCallLabel | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.tCurrentFrame` | tCurrentFrame | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.tCurrentLabel` | tCurrentLabel | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.tGetProperty` | tGetProperty | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.tGetPropertyNum` | tGetPropertyNum | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.tGotoFrame` | tGotoFrame | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.tGotoLabel` | tGotoLabel | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.tPlay` | tPlay | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.tSetProperty` | tSetProperty | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.tSetPropertyNum` | tSetPropertyNum | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.tStopPlay` | tStopPlay | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |
| `h.zoom` | zoom | Handled | — | [controls.rs:396](../../crates/crysirror-krkr/src/flash_player/controls.rs#L396) |

## Registered TJS native APIs / core_native / scripts

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.textEncoding` | textEncoding | Handled | — | [core_native.rs:30](../../crates/crysirror-krkr/src/core_native.rs#L30) |

## Registered TJS native APIs / csv_plugin / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.currentLineNumber` | currentLineNumber | Handled | — | [csv_plugin.rs:144](../../crates/crysirror-krkr/src/csv_plugin.rs#L144) |
| `c.parse` | parse | Handled | — | [csv_plugin.rs:140](../../crates/crysirror-krkr/src/csv_plugin.rs#L140) |
| `c.parseStorage` | parseStorage | Handled | — | [csv_plugin.rs:140](../../crates/crysirror-krkr/src/csv_plugin.rs#L140) |

## Registered TJS native APIs / d2d_view / attach

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `layer.viewState` | viewState | Handled | — | [d2d_view.rs:97](../../crates/crysirror-krkr/src/d2d_view.rs#L97) |
| `state.opacity` | opacity | Handled | — | [d2d_view.rs:104](../../crates/crysirror-krkr/src/d2d_view.rs#L104) |
| `state.order` | order | Handled | — | [d2d_view.rs:104](../../crates/crysirror-krkr/src/d2d_view.rs#L104) |
| `state.setRect` | setRect | Handled | — | [d2d_view.rs:134](../../crates/crysirror-krkr/src/d2d_view.rs#L134) |
| `state.visible` | visible | Handled | — | [d2d_view.rs:104](../../crates/crysirror-krkr/src/d2d_view.rs#L104) |
| `state.zinterp` | zinterp | Handled | — | [d2d_view.rs:104](../../crates/crysirror-krkr/src/d2d_view.rs#L104) |

## Registered TJS native APIs / date_api / construct

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.getDate` | getDate | Handled | — | [date_api.rs:146](../../crates/crysirror-tjs2/src/runtime/date_api.rs#L146) |
| `h.getDay` | getDay | Handled | — | [date_api.rs:146](../../crates/crysirror-tjs2/src/runtime/date_api.rs#L146) |
| `h.getHours` | getHours | Handled | — | [date_api.rs:146](../../crates/crysirror-tjs2/src/runtime/date_api.rs#L146) |
| `h.getMinutes` | getMinutes | Handled | — | [date_api.rs:146](../../crates/crysirror-tjs2/src/runtime/date_api.rs#L146) |
| `h.getMonth` | getMonth | Handled | — | [date_api.rs:146](../../crates/crysirror-tjs2/src/runtime/date_api.rs#L146) |
| `h.getSeconds` | getSeconds | Handled | — | [date_api.rs:146](../../crates/crysirror-tjs2/src/runtime/date_api.rs#L146) |
| `h.getTime` | getTime | Handled | — | [date_api.rs:146](../../crates/crysirror-tjs2/src/runtime/date_api.rs#L146) |
| `h.getTimezoneOffset` | getTimezoneOffset | Handled | — | [date_api.rs:146](../../crates/crysirror-tjs2/src/runtime/date_api.rs#L146) |
| `h.getYear` | getYear | Handled | — | [date_api.rs:146](../../crates/crysirror-tjs2/src/runtime/date_api.rs#L146) |
| `h.parse` | parse | Handled | — | [date_api.rs:176](../../crates/crysirror-tjs2/src/runtime/date_api.rs#L176) |
| `h.setDate` | setDate | Handled | — | [date_api.rs:176](../../crates/crysirror-tjs2/src/runtime/date_api.rs#L176) |
| `h.setHours` | setHours | Handled | — | [date_api.rs:176](../../crates/crysirror-tjs2/src/runtime/date_api.rs#L176) |
| `h.setMinutes` | setMinutes | Handled | — | [date_api.rs:176](../../crates/crysirror-tjs2/src/runtime/date_api.rs#L176) |
| `h.setMonth` | setMonth | Handled | — | [date_api.rs:176](../../crates/crysirror-tjs2/src/runtime/date_api.rs#L176) |
| `h.setSeconds` | setSeconds | Handled | — | [date_api.rs:176](../../crates/crysirror-tjs2/src/runtime/date_api.rs#L176) |
| `h.setTime` | setTime | Handled | — | [date_api.rs:176](../../crates/crysirror-tjs2/src/runtime/date_api.rs#L176) |
| `h.setYear` | setYear | Handled | — | [date_api.rs:176](../../crates/crysirror-tjs2/src/runtime/date_api.rs#L176) |

## Registered TJS native APIs / date_api / install_class

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `class.getTimezoneOffset` | getTimezoneOffset | Handled | — | [date_api.rs:106](../../crates/crysirror-tjs2/src/runtime/date_api.rs#L106) |

## Registered TJS native APIs / dom / list

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.getNamedItem` | getNamedItem | Handled | — | [dom.rs:371](../../crates/crysirror-krkr/src/ole/dom.rs#L371) |
| `h.item` | item | Handled | — | [dom.rs:371](../../crates/crysirror-krkr/src/ole/dom.rs#L371) |
| `h.nextNode` | nextNode | Handled | — | [dom.rs:371](../../crates/crysirror-krkr/src/ole/dom.rs#L371) |
| `h.reset` | reset | Handled | — | [dom.rs:371](../../crates/crysirror-krkr/src/ole/dom.rs#L371) |

## Registered TJS native APIs / dom / node

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.appendChild` | appendChild | Handled | — | [dom.rs:304](../../crates/crysirror-krkr/src/ole/dom.rs#L304) |
| `h.cloneNode` | cloneNode | Handled | — | [dom.rs:304](../../crates/crysirror-krkr/src/ole/dom.rs#L304) |
| `h.getAttribute` | getAttribute | Handled | — | [dom.rs:304](../../crates/crysirror-krkr/src/ole/dom.rs#L304) |
| `h.getElementsByTagName` | getElementsByTagName | Handled | — | [dom.rs:304](../../crates/crysirror-krkr/src/ole/dom.rs#L304) |
| `h.hasChildNodes` | hasChildNodes | Handled | — | [dom.rs:304](../../crates/crysirror-krkr/src/ole/dom.rs#L304) |
| `h.insertBefore` | insertBefore | Handled | — | [dom.rs:304](../../crates/crysirror-krkr/src/ole/dom.rs#L304) |
| `h.removeAttribute` | removeAttribute | Handled | — | [dom.rs:304](../../crates/crysirror-krkr/src/ole/dom.rs#L304) |
| `h.removeChild` | removeChild | Handled | — | [dom.rs:304](../../crates/crysirror-krkr/src/ole/dom.rs#L304) |
| `h.replaceChild` | replaceChild | Handled | — | [dom.rs:304](../../crates/crysirror-krkr/src/ole/dom.rs#L304) |
| `h.selectNodes` | selectNodes | Handled | — | [dom.rs:304](../../crates/crysirror-krkr/src/ole/dom.rs#L304) |
| `h.selectSingleNode` | selectSingleNode | Handled | — | [dom.rs:304](../../crates/crysirror-krkr/src/ole/dom.rs#L304) |
| `h.setAttribute` | setAttribute | Handled | — | [dom.rs:304](../../crates/crysirror-krkr/src/ole/dom.rs#L304) |

## Registered TJS native APIs / draw / attach

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.draw` | draw | Handled | — | [draw.rs:105](../../crates/crysirror-krkr/src/magick/draw.rs#L105) |

## Registered TJS native APIs / draw / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `class.Circle` | Circle | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.DashArray` | DashArray | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.DashOffset` | DashOffset | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.FillColor` | FillColor | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.FillPattern` | FillPattern | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.Line` | Line | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.MiterLimit` | MiterLimit | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.Point` | Point | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.PointSize` | PointSize | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.PopGraphicContext` | PopGraphicContext | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.PopPattern` | PopPattern | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.PushGraphicContext` | PushGraphicContext | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.PushPattern` | PushPattern | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.Rectangle` | Rectangle | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.Rotation` | Rotation | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.RoundRectangle` | RoundRectangle | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.Scaling` | Scaling | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.SkewX` | SkewX | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.SkewY` | SkewY | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.StrokeAntialias` | StrokeAntialias | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.StrokeColor` | StrokeColor | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.StrokeLineCap` | StrokeLineCap | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.StrokeLineJoin` | StrokeLineJoin | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.StrokeOpacity` | StrokeOpacity | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.StrokePattern` | StrokePattern | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.StrokeWidth` | StrokeWidth | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.Text` | Text | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.TextAntialias` | TextAntialias | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.TextDecoration` | TextDecoration | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.TextUnderColor` | TextUnderColor | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.Translation` | Translation | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |
| `class.Viewbox` | Viewbox | Handled | — | [draw.rs:48](../../crates/crysirror-krkr/src/magick/draw.rs#L48) |

## Registered TJS native APIs / draw_plugin / install_layer

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `layer.clear` | clear | Handled | — | [draw_plugin.rs:1028](../../crates/crysirror-krkr/src/draw_plugin.rs#L1028) |
| `layer.drawArc` | drawArc | Handled | — | [draw_plugin.rs:976](../../crates/crysirror-krkr/src/draw_plugin.rs#L976) |
| `layer.drawBezier` | drawBezier | Handled | — | [draw_plugin.rs:976](../../crates/crysirror-krkr/src/draw_plugin.rs#L976) |
| `layer.drawBeziers` | drawBeziers | Handled | — | [draw_plugin.rs:976](../../crates/crysirror-krkr/src/draw_plugin.rs#L976) |
| `layer.drawClosedCurve` | drawClosedCurve | Handled | — | [draw_plugin.rs:976](../../crates/crysirror-krkr/src/draw_plugin.rs#L976) |
| `layer.drawClosedCurve2` | drawClosedCurve2 | Handled | — | [draw_plugin.rs:976](../../crates/crysirror-krkr/src/draw_plugin.rs#L976) |
| `layer.drawCurve` | drawCurve | Handled | — | [draw_plugin.rs:976](../../crates/crysirror-krkr/src/draw_plugin.rs#L976) |
| `layer.drawCurve2` | drawCurve2 | Handled | — | [draw_plugin.rs:976](../../crates/crysirror-krkr/src/draw_plugin.rs#L976) |
| `layer.drawCurve3` | drawCurve3 | Handled | — | [draw_plugin.rs:976](../../crates/crysirror-krkr/src/draw_plugin.rs#L976) |
| `layer.drawEllipse` | drawEllipse | Handled | — | [draw_plugin.rs:976](../../crates/crysirror-krkr/src/draw_plugin.rs#L976) |
| `layer.drawImage` | drawImage | Handled | — | [draw_plugin.rs:984](../../crates/crysirror-krkr/src/draw_plugin.rs#L984) |
| `layer.drawImageAffine` | drawImageAffine | Handled | — | [draw_plugin.rs:984](../../crates/crysirror-krkr/src/draw_plugin.rs#L984) |
| `layer.drawImageRect` | drawImageRect | Handled | — | [draw_plugin.rs:984](../../crates/crysirror-krkr/src/draw_plugin.rs#L984) |
| `layer.drawImageStretch` | drawImageStretch | Handled | — | [draw_plugin.rs:984](../../crates/crysirror-krkr/src/draw_plugin.rs#L984) |
| `layer.drawLine` | drawLine | Handled | — | [draw_plugin.rs:976](../../crates/crysirror-krkr/src/draw_plugin.rs#L976) |
| `layer.drawLines` | drawLines | Handled | — | [draw_plugin.rs:976](../../crates/crysirror-krkr/src/draw_plugin.rs#L976) |
| `layer.drawPath` | drawPath | Handled | — | [draw_plugin.rs:976](../../crates/crysirror-krkr/src/draw_plugin.rs#L976) |
| `layer.drawPie` | drawPie | Handled | — | [draw_plugin.rs:976](../../crates/crysirror-krkr/src/draw_plugin.rs#L976) |
| `layer.drawPolygon` | drawPolygon | Handled | — | [draw_plugin.rs:976](../../crates/crysirror-krkr/src/draw_plugin.rs#L976) |
| `layer.drawRectangle` | drawRectangle | Handled | — | [draw_plugin.rs:976](../../crates/crysirror-krkr/src/draw_plugin.rs#L976) |
| `layer.drawRectangles` | drawRectangles | Handled | — | [draw_plugin.rs:976](../../crates/crysirror-krkr/src/draw_plugin.rs#L976) |
| `layer.drawStringArea` | drawStringArea | Handled | — | [draw_plugin.rs:1009](../../crates/crysirror-krkr/src/draw_plugin.rs#L1009) |
| `layer.getColorRegionRects` | getColorRegionRects | Handled | — | [draw_plugin.rs:1006](../../crates/crysirror-krkr/src/draw_plugin.rs#L1006) |
| `layer.measureString` | measureString | Handled | — | [draw_plugin.rs:988](../../crates/crysirror-krkr/src/draw_plugin.rs#L988) |
| `layer.measureStringInternal` | measureStringInternal | Handled | — | [draw_plugin.rs:988](../../crates/crysirror-krkr/src/draw_plugin.rs#L988) |
| `layer.resetTransform` | resetTransform | Handled | — | [draw_plugin.rs:1054](../../crates/crysirror-krkr/src/draw_plugin.rs#L1054) |
| `layer.resetViewTransform` | resetViewTransform | Handled | — | [draw_plugin.rs:1054](../../crates/crysirror-krkr/src/draw_plugin.rs#L1054) |
| `layer.rotateTransform` | rotateTransform | Handled | — | [draw_plugin.rs:1054](../../crates/crysirror-krkr/src/draw_plugin.rs#L1054) |
| `layer.rotateViewTransform` | rotateViewTransform | Handled | — | [draw_plugin.rs:1054](../../crates/crysirror-krkr/src/draw_plugin.rs#L1054) |
| `layer.saveImage` | saveImage | Handled | — | [draw_plugin.rs:1006](../../crates/crysirror-krkr/src/draw_plugin.rs#L1006) |
| `layer.scaleTransform` | scaleTransform | Handled | — | [draw_plugin.rs:1054](../../crates/crysirror-krkr/src/draw_plugin.rs#L1054) |
| `layer.scaleViewTransform` | scaleViewTransform | Handled | — | [draw_plugin.rs:1054](../../crates/crysirror-krkr/src/draw_plugin.rs#L1054) |
| `layer.setTransform` | setTransform | Handled | — | [draw_plugin.rs:1054](../../crates/crysirror-krkr/src/draw_plugin.rs#L1054) |
| `layer.setViewTransform` | setViewTransform | Handled | — | [draw_plugin.rs:1054](../../crates/crysirror-krkr/src/draw_plugin.rs#L1054) |
| `layer.translateTransform` | translateTransform | Handled | — | [draw_plugin.rs:1054](../../crates/crysirror-krkr/src/draw_plugin.rs#L1054) |
| `layer.translateViewTransform` | translateViewTransform | Handled | — | [draw_plugin.rs:1054](../../crates/crysirror-krkr/src/draw_plugin.rs#L1054) |
| `layer.{name}` | {name} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [draw_plugin.rs:981](../../crates/crysirror-krkr/src/draw_plugin.rs#L981) |

## Registered TJS native APIs / driver / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `d.draw2DImage` | draw2DImage | Handled | — | [driver.rs:183](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L183) |
| `d.draw2DImage2` | draw2DImage2 | Handled | — | [driver.rs:183](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L183) |
| `d.draw2DLine` | draw2DLine | Handled | — | [driver.rs:183](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L183) |
| `d.draw2DPolygon` | draw2DPolygon | Handled | — | [driver.rs:183](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L183) |
| `d.getDriverType` | getDriverType | Handled | — | [driver.rs:183](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L183) |
| `d.getMaximalPrimitiveCount` | getMaximalPrimitiveCount | Handled | — | [driver.rs:183](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L183) |
| `d.getName` | getName | Handled | — | [driver.rs:183](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L183) |
| `d.makeColorKeyTexture` | makeColorKeyTexture | Handled | — | [driver.rs:183](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L183) |
| `d.makeColorKeyTexture2` | makeColorKeyTexture2 | Handled | — | [driver.rs:183](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L183) |
| `d.makeNormalMapTexture` | makeNormalMapTexture | Handled | — | [driver.rs:183](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L183) |
| `d.queryFeature` | queryFeature | Handled | — | [driver.rs:183](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L183) |
| `d.renameTexture` | renameTexture | Handled | — | [driver.rs:183](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L183) |
| `d.setRenderTarget` | setRenderTarget | Handled | — | [driver.rs:183](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L183) |
| `d.writeImageToFile` | writeImageToFile | Handled | — | [driver.rs:183](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L183) |

## Registered TJS native APIs / effects / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.beginEffect` | beginEffect | Handled | — | [effects.rs:196](../../crates/crysirror-krkr/src/gles/effects.rs#L196) |
| `h.beginMaskClip` | beginMaskClip | Handled | — | [effects.rs:196](../../crates/crysirror-krkr/src/gles/effects.rs#L196) |
| `h.beginStencilClip` | beginStencilClip | Handled | — | [effects.rs:196](../../crates/crysirror-krkr/src/gles/effects.rs#L196) |
| `h.endEffect` | endEffect | Handled | — | [effects.rs:196](../../crates/crysirror-krkr/src/gles/effects.rs#L196) |
| `h.endMaskClip` | endMaskClip | Handled | — | [effects.rs:196](../../crates/crysirror-krkr/src/gles/effects.rs#L196) |
| `h.endStencilClip` | endStencilClip | Handled | — | [effects.rs:196](../../crates/crysirror-krkr/src/gles/effects.rs#L196) |

## Registered TJS native APIs / efk / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.angle` | angle | Handled | — | [efk.rs:618](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L618) |
| `h.color` | color | Handled | — | [efk.rs:618](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L618) |
| `h.left` | left | Handled | — | [efk.rs:618](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L618) |
| `h.paused` | paused | Handled | — | [efk.rs:618](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L618) |
| `h.renderScale` | renderScale | Handled | — | [efk.rs:618](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L618) |
| `h.shown` | shown | Handled | — | [efk.rs:618](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L618) |
| `h.spawnDisabled` | spawnDisabled | Handled | — | [efk.rs:618](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L618) |
| `h.speed` | speed | Handled | — | [efk.rs:618](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L618) |
| `h.top` | top | Handled | — | [efk.rs:618](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L618) |
| `h.z` | z | Handled | — | [efk.rs:618](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L618) |
| `h.zoomX` | zoomX | Handled | — | [efk.rs:618](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L618) |
| `h.zoomY` | zoomY | Handled | — | [efk.rs:618](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L618) |
| `h.{op}` | {op} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [efk.rs:553](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L553) |
| `h.{prop}` | {prop} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [efk.rs:566](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L566) |

## Registered TJS native APIs / efk / setup

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.beginUpdate` | beginUpdate | Handled | — | [efk.rs:444](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L444) |
| `h.drawCallCount` | drawCallCount | Handled | Read-only | [efk.rs:487](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L487) |
| `h.drawVertexCount` | drawVertexCount | Handled | Read-only | [efk.rs:487](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L487) |
| `h.endUpdate` | endUpdate | Handled | — | [efk.rs:444](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L444) |
| `h.instanceMax` | instanceMax | Handled | Read-only | [efk.rs:487](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L487) |
| `h.setCapacity` | setCapacity | Handled | — | [efk.rs:444](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L444) |
| `h.squareMaxCount` | squareMaxCount | Handled | Read-only | [efk.rs:487](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L487) |
| `h.stopAll` | stopAll | Handled | — | [efk.rs:444](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L444) |
| `h.totalInstanceCount` | totalInstanceCount | Handled | Read-only | [efk.rs:487](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L487) |
| `h.update` | update | Handled | — | [efk.rs:444](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L444) |

## Registered TJS native APIs / events / register

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.finalize` | finalize | Handled | — | [events.rs:85](../../crates/crysirror-krkr/src/irrlicht/events.rs#L85) |

## Registered TJS native APIs / expat_plugin / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `class.currentByteCount` | currentByteCount | Handled | Read-only | [expat_plugin.rs:151](../../crates/crysirror-krkr/src/expat_plugin.rs#L151) |
| `class.currentByteIndex` | currentByteIndex | Handled | Read-only | [expat_plugin.rs:151](../../crates/crysirror-krkr/src/expat_plugin.rs#L151) |
| `class.currentColumnNumber` | currentColumnNumber | Handled | Read-only | [expat_plugin.rs:151](../../crates/crysirror-krkr/src/expat_plugin.rs#L151) |
| `class.currentLineNumber` | currentLineNumber | Handled | Read-only | [expat_plugin.rs:151](../../crates/crysirror-krkr/src/expat_plugin.rs#L151) |
| `class.errorCode` | errorCode | Handled | Read-only | [expat_plugin.rs:151](../../crates/crysirror-krkr/src/expat_plugin.rs#L151) |
| `class.errorString` | errorString | Handled | Read-only | [expat_plugin.rs:151](../../crates/crysirror-krkr/src/expat_plugin.rs#L151) |

## Registered TJS native APIs / fftgraph / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `global.drawFFTGraph` | drawFFTGraph | Handled | — | [fftgraph.rs:41](../../crates/crysirror-krkr/src/fftgraph.rs#L41) |

## Registered TJS native APIs / files / entry

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.Copy` | Copy | Handled | — | [files.rs:138](../../crates/crysirror-krkr/src/ole/files.rs#L138) |
| `h.Delete` | Delete | Handled | — | [files.rs:138](../../crates/crysirror-krkr/src/ole/files.rs#L138) |
| `h.Move` | Move | Handled | — | [files.rs:138](../../crates/crysirror-krkr/src/ole/files.rs#L138) |
| `h.OpenAsTextStream` | OpenAsTextStream | Handled | — | [files.rs:138](../../crates/crysirror-krkr/src/ole/files.rs#L138) |

## Registered TJS native APIs / files / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `fs.addFolderFileArchive` | addFolderFileArchive | Handled | — | [files.rs:259](../../crates/crysirror-krkr/src/irrlicht/files.rs#L259) |
| `fs.addPakFileArchive` | addPakFileArchive | Handled | — | [files.rs:259](../../crates/crysirror-krkr/src/irrlicht/files.rs#L259) |
| `fs.addZipFileArchive` | addZipFileArchive | Handled | — | [files.rs:259](../../crates/crysirror-krkr/src/irrlicht/files.rs#L259) |
| `fs.changeWorkingDirectoryTo` | changeWorkingDirectoryTo | Handled | — | [files.rs:259](../../crates/crysirror-krkr/src/irrlicht/files.rs#L259) |
| `fs.createAndOpenFile` | createAndOpenFile | Handled | — | [files.rs:259](../../crates/crysirror-krkr/src/irrlicht/files.rs#L259) |
| `fs.createAndWriteFile` | createAndWriteFile | Handled | — | [files.rs:259](../../crates/crysirror-krkr/src/irrlicht/files.rs#L259) |
| `fs.createEmptyAttributes` | createEmptyAttributes | Handled | — | [files.rs:259](../../crates/crysirror-krkr/src/irrlicht/files.rs#L259) |
| `fs.createFileList` | createFileList | Handled | — | [files.rs:259](../../crates/crysirror-krkr/src/irrlicht/files.rs#L259) |
| `fs.existFile` | existFile | Handled | — | [files.rs:259](../../crates/crysirror-krkr/src/irrlicht/files.rs#L259) |
| `fs.getWorkingDirectory` | getWorkingDirectory | Handled | — | [files.rs:259](../../crates/crysirror-krkr/src/irrlicht/files.rs#L259) |
| `logger.log` | log | Handled | — | [files.rs:319](../../crates/crysirror-krkr/src/irrlicht/files.rs#L319) |
| `logger.logHint` | logHint | Handled | — | [files.rs:319](../../crates/crysirror-krkr/src/irrlicht/files.rs#L319) |

## Registered TJS native APIs / files / stream

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.getFileName` | getFileName | Handled | — | [files.rs:217](../../crates/crysirror-krkr/src/irrlicht/files.rs#L217) |
| `h.getPos` | getPos | Handled | — | [files.rs:220](../../crates/crysirror-krkr/src/irrlicht/files.rs#L220) |
| `h.getSize` | getSize | Handled | — | [files.rs:224](../../crates/crysirror-krkr/src/irrlicht/files.rs#L224) |
| `h.seek` | seek | Handled | — | [files.rs:226](../../crates/crysirror-krkr/src/irrlicht/files.rs#L226) |

## Registered TJS native APIs / flash_player / members

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.back` | back | Handled | — | [flash_player.rs:475](../../crates/crysirror-krkr/src/flash_player.rs#L475) |
| `h.clearMovie` | clearMovie | Handled | — | [flash_player.rs:475](../../crates/crysirror-krkr/src/flash_player.rs#L475) |
| `h.currentFrame` | currentFrame | Handled | — | [flash_player.rs:556](../../crates/crysirror-krkr/src/flash_player.rs#L556) |
| `h.doKeyDown` | doKeyDown | Handled | — | [flash_player.rs:475](../../crates/crysirror-krkr/src/flash_player.rs#L475) |
| `h.doKeyUp` | doKeyUp | Handled | — | [flash_player.rs:475](../../crates/crysirror-krkr/src/flash_player.rs#L475) |
| `h.doMouseDown` | doMouseDown | Handled | — | [flash_player.rs:475](../../crates/crysirror-krkr/src/flash_player.rs#L475) |
| `h.doMouseMove` | doMouseMove | Handled | — | [flash_player.rs:475](../../crates/crysirror-krkr/src/flash_player.rs#L475) |
| `h.doMouseUp` | doMouseUp | Handled | — | [flash_player.rs:475](../../crates/crysirror-krkr/src/flash_player.rs#L475) |
| `h.draw` | draw | Handled | — | [flash_player.rs:454](../../crates/crysirror-krkr/src/flash_player.rs#L454) |
| `h.forward` | forward | Handled | — | [flash_player.rs:475](../../crates/crysirror-krkr/src/flash_player.rs#L475) |
| `h.frameNum` | frameNum | Handled | — | [flash_player.rs:556](../../crates/crysirror-krkr/src/flash_player.rs#L556) |
| `h.getFrameLoaded` | getFrameLoaded | Handled | — | [flash_player.rs:475](../../crates/crysirror-krkr/src/flash_player.rs#L475) |
| `h.gotoFrame` | gotoFrame | Handled | — | [flash_player.rs:475](../../crates/crysirror-krkr/src/flash_player.rs#L475) |
| `h.hitTest` | hitTest | Handled | — | [flash_player.rs:475](../../crates/crysirror-krkr/src/flash_player.rs#L475) |
| `h.initMovie` | initMovie | Handled | — | [flash_player.rs:475](../../crates/crysirror-krkr/src/flash_player.rs#L475) |
| `h.isPlaying` | isPlaying | Handled | — | [flash_player.rs:475](../../crates/crysirror-krkr/src/flash_player.rs#L475) |
| `h.loop` | loop | Handled | — | [flash_player.rs:556](../../crates/crysirror-krkr/src/flash_player.rs#L556) |
| `h.movie` | movie | Handled | — | [flash_player.rs:556](../../crates/crysirror-krkr/src/flash_player.rs#L556) |
| `h.percentLoaded` | percentLoaded | Handled | — | [flash_player.rs:556](../../crates/crysirror-krkr/src/flash_player.rs#L556) |
| `h.play` | play | Handled | — | [flash_player.rs:475](../../crates/crysirror-krkr/src/flash_player.rs#L475) |
| `h.playing` | playing | Handled | — | [flash_player.rs:556](../../crates/crysirror-krkr/src/flash_player.rs#L556) |
| `h.readyState` | readyState | Handled | — | [flash_player.rs:556](../../crates/crysirror-krkr/src/flash_player.rs#L556) |
| `h.rewind` | rewind | Handled | — | [flash_player.rs:475](../../crates/crysirror-krkr/src/flash_player.rs#L475) |
| `h.setSize` | setSize | Handled | — | [flash_player.rs:475](../../crates/crysirror-krkr/src/flash_player.rs#L475) |
| `h.stop` | stop | Handled | — | [flash_player.rs:475](../../crates/crysirror-krkr/src/flash_player.rs#L475) |
| `h.stopPlay` | stopPlay | Handled | — | [flash_player.rs:475](../../crates/crysirror-krkr/src/flash_player.rs#L475) |
| `h.totalFrames` | totalFrames | Handled | — | [flash_player.rs:556](../../crates/crysirror-krkr/src/flash_player.rs#L556) |

## Registered TJS native APIs / font_class / initialize

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `font.finalize` | finalize | Handled | — | [font_class.rs:19](../../crates/crysirror-krkr/src/font_class.rs#L19) |
| `font.getEscHeightX` | getEscHeightX | Handled | — | [font_class.rs:152](../../crates/crysirror-krkr/src/font_class.rs#L152) |
| `font.getEscHeightY` | getEscHeightY | Handled | — | [font_class.rs:152](../../crates/crysirror-krkr/src/font_class.rs#L152) |
| `font.getEscWidthX` | getEscWidthX | Handled | — | [font_class.rs:152](../../crates/crysirror-krkr/src/font_class.rs#L152) |
| `font.getEscWidthY` | getEscWidthY | Handled | — | [font_class.rs:152](../../crates/crysirror-krkr/src/font_class.rs#L152) |
| `font.getGlyphDrawRect` | getGlyphDrawRect | Handled | — | [font_class.rs:20](../../crates/crysirror-krkr/src/font_class.rs#L20) |
| `font.getList` | getList | Handled | — | [font_class.rs:65](../../crates/crysirror-krkr/src/font_class.rs#L65) |
| `font.getTextHeight` | getTextHeight | Handled | — | [font_class.rs:137](../../crates/crysirror-krkr/src/font_class.rs#L137) |
| `font.getTextWidth` | getTextWidth | Handled | — | [font_class.rs:131](../../crates/crysirror-krkr/src/font_class.rs#L131) |
| `font.mapPrerenderedFont` | mapPrerenderedFont | Handled | — | [font_class.rs:112](../../crates/crysirror-krkr/src/font_class.rs#L112) |
| `font.rasterizer` | rasterizer | Handled | — | [font_class.rs:174](../../crates/crysirror-krkr/src/font_class.rs#L174) |
| `font.unmapPrerenderedFont` | unmapPrerenderedFont | Handled | — | [font_class.rs:122](../../crates/crysirror-krkr/src/font_class.rs#L122) |

## Registered TJS native APIs / fstat / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `storages.fstat` | fstat | Handled | — | [fstat.rs:117](../../crates/crysirror-krkr/src/storage_plugins/fstat.rs#L117) |
| `storages.getTime` | getTime | Handled | — | [fstat.rs:117](../../crates/crysirror-krkr/src/storage_plugins/fstat.rs#L117) |
| `storages.resetFileAttributes` | resetFileAttributes | Handled | — | [fstat.rs:122](../../crates/crysirror-krkr/src/storage_plugins/fstat.rs#L122) |
| `storages.setFileAttributes` | setFileAttributes | Handled | — | [fstat.rs:122](../../crates/crysirror-krkr/src/storage_plugins/fstat.rs#L122) |

## Registered TJS native APIs / gamepad / members

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.analogLeftDownCount` | analogLeftDownCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.analogLeftLeftCount` | analogLeftLeftCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.analogLeftRightCount` | analogLeftRightCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.analogLeftUpCount` | analogLeftUpCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.analogRightDownCount` | analogRightDownCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.analogRightLeftCount` | analogRightLeftCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.analogRightRightCount` | analogRightRightCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.analogRightUpCount` | analogRightUpCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.buttonACount` | buttonACount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.buttonBCount` | buttonBCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.buttonBackCount` | buttonBackCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.buttonLeftShoulderCount` | buttonLeftShoulderCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.buttonLeftThumbCount` | buttonLeftThumbCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.buttonLeftTriggerCount` | buttonLeftTriggerCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.buttonRightShoulderCount` | buttonRightShoulderCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.buttonRightThumbCount` | buttonRightThumbCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.buttonRightTriggerCount` | buttonRightTriggerCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.buttonStartCount` | buttonStartCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.buttonXCount` | buttonXCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.buttonYCount` | buttonYCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.degitalDownCount` | degitalDownCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.degitalLeftCount` | degitalLeftCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.degitalRightCount` | degitalRightCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.degitalUpCount` | degitalUpCount | Handled | — | [gamepad.rs:249](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L249) |
| `h.keyState` | keyState | Handled | — | [gamepad.rs:234](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L234) |
| `h.leftThumbStickX` | leftThumbStickX | Handled | — | [gamepad.rs:241](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L241) |
| `h.leftThumbStickY` | leftThumbStickY | Handled | — | [gamepad.rs:241](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L241) |
| `h.leftTrigger` | leftTrigger | Handled | — | [gamepad.rs:241](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L241) |
| `h.leftVibration` | leftVibration | Handled | — | [gamepad.rs:258](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L258) |
| `h.name` | name | Handled | — | [gamepad.rs:214](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L214) |
| `h.rightThumbStickX` | rightThumbStickX | Handled | — | [gamepad.rs:241](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L241) |
| `h.rightThumbStickY` | rightThumbStickY | Handled | — | [gamepad.rs:241](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L241) |
| `h.rightTrigger` | rightTrigger | Handled | — | [gamepad.rs:241](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L241) |
| `h.rightVibration` | rightVibration | Handled | — | [gamepad.rs:258](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L258) |
| `h.type` | type | Handled | — | [gamepad.rs:225](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L225) |
| `h.update` | update | Handled | — | [gamepad.rs:202](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L202) |

## Registered TJS native APIs / gamepad / port_members

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.count` | count | Handled | — | [gamepad.rs:353](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L353) |
| `h.finalize` | finalize | Handled | — | [gamepad.rs:314](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L314) |
| `h.getController` | getController | Handled | — | [gamepad.rs:335](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L335) |
| `h.initialize` | initialize | Handled | — | [gamepad.rs:314](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L314) |
| `h.update` | update | Handled | — | [gamepad.rs:314](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L314) |

## Registered TJS native APIs / gameswf / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.back` | back | Handled | — | [gameswf.rs:252](../../crates/crysirror-krkr/src/flash_player/gameswf.rs#L252) |
| `h.gotoFrame` | gotoFrame | Handled | — | [gameswf.rs:252](../../crates/crysirror-krkr/src/flash_player/gameswf.rs#L252) |
| `h.load` | load | Handled | — | [gameswf.rs:248](../../crates/crysirror-krkr/src/flash_player/gameswf.rs#L248) |
| `h.next` | next | Handled | — | [gameswf.rs:252](../../crates/crysirror-krkr/src/flash_player/gameswf.rs#L252) |
| `h.notifyMouse` | notifyMouse | Handled | — | [gameswf.rs:250](../../crates/crysirror-krkr/src/flash_player/gameswf.rs#L250) |
| `h.play` | play | Handled | — | [gameswf.rs:252](../../crates/crysirror-krkr/src/flash_player/gameswf.rs#L252) |
| `h.restart` | restart | Handled | — | [gameswf.rs:252](../../crates/crysirror-krkr/src/flash_player/gameswf.rs#L252) |
| `h.stop` | stop | Handled | — | [gameswf.rs:252](../../crates/crysirror-krkr/src/flash_player/gameswf.rs#L252) |
| `h.update` | update | Handled | — | [gameswf.rs:249](../../crates/crysirror-krkr/src/flash_player/gameswf.rs#L249) |

## Registered TJS native APIs / gdiplus / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `layer.drawBezier` | drawBezier | Handled | — | [gdiplus.rs:232](../../crates/crysirror-krkr/src/draw_plugin/gdiplus.rs#L232) |
| `layer.drawBeziers` | drawBeziers | Handled | — | [gdiplus.rs:232](../../crates/crysirror-krkr/src/draw_plugin/gdiplus.rs#L232) |
| `layer.drawEllipse` | drawEllipse | Handled | — | [gdiplus.rs:232](../../crates/crysirror-krkr/src/draw_plugin/gdiplus.rs#L232) |
| `layer.drawImage` | drawImage | Handled | — | [gdiplus.rs:235](../../crates/crysirror-krkr/src/draw_plugin/gdiplus.rs#L235) |
| `layer.drawLine` | drawLine | Handled | — | [gdiplus.rs:232](../../crates/crysirror-krkr/src/draw_plugin/gdiplus.rs#L232) |
| `layer.drawRectangle` | drawRectangle | Handled | — | [gdiplus.rs:232](../../crates/crysirror-krkr/src/draw_plugin/gdiplus.rs#L232) |
| `layer.drawString` | drawString | Handled | — | [gdiplus.rs:234](../../crates/crysirror-krkr/src/draw_plugin/gdiplus.rs#L234) |
| `layer.fillEllipse` | fillEllipse | Handled | — | [gdiplus.rs:232](../../crates/crysirror-krkr/src/draw_plugin/gdiplus.rs#L232) |
| `layer.fillRectangle` | fillRectangle | Handled | — | [gdiplus.rs:232](../../crates/crysirror-krkr/src/draw_plugin/gdiplus.rs#L232) |

## Registered TJS native APIs / geometry / init_shape

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.contains` | contains | Handled | — | [geometry.rs:134](../../crates/crysirror-krkr/src/motion_plugin/geometry.rs#L134) |

## Registered TJS native APIs / geometry / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.affinePatch` | affinePatch | Handled | — | [geometry.rs:176](../../crates/crysirror-krkr/src/motion_plugin/geometry.rs#L176) |
| `c.affineTranslatePatch` | affineTranslatePatch | Handled | — | [geometry.rs:176](../../crates/crysirror-krkr/src/motion_plugin/geometry.rs#L176) |
| `c.calcBezierPatch` | calcBezierPatch | Handled | — | [geometry.rs:176](../../crates/crysirror-krkr/src/motion_plugin/geometry.rs#L176) |
| `c.calcBezierPatchList` | calcBezierPatchList | Handled | — | [geometry.rs:176](../../crates/crysirror-krkr/src/motion_plugin/geometry.rs#L176) |
| `c.calcMeshBounds` | calcMeshBounds | Handled | — | [geometry.rs:176](../../crates/crysirror-krkr/src/motion_plugin/geometry.rs#L176) |
| `c.calcPatchBounds` | calcPatchBounds | Handled | — | [geometry.rs:176](../../crates/crysirror-krkr/src/motion_plugin/geometry.rs#L176) |
| `c.reverseCalcBezierPatch` | reverseCalcBezierPatch | Handled | — | [geometry.rs:176](../../crates/crysirror-krkr/src/motion_plugin/geometry.rs#L176) |
| `c.translatePatch` | translatePatch | Handled | — | [geometry.rs:176](../../crates/crysirror-krkr/src/motion_plugin/geometry.rs#L176) |

## Registered TJS native APIs / get_sample / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `class.getSample` | getSample | Handled | — | [get_sample.rs:96](../../crates/crysirror-krkr/src/get_sample.rs#L96) |
| `class.sampleAhead` | sampleAhead | Handled | — | [get_sample.rs:119](../../crates/crysirror-krkr/src/get_sample.rs#L119) |
| `class.sampleCount` | sampleCount | Handled | — | [get_sample.rs:119](../../crates/crysirror-krkr/src/get_sample.rs#L119) |
| `class.sampleValue` | sampleValue | Handled | Read-only | [get_sample.rs:106](../../crates/crysirror-krkr/src/get_sample.rs#L106) |
| `class.setDefaultAheads` | setDefaultAheads | Handled | — | [get_sample.rs:141](../../crates/crysirror-krkr/src/get_sample.rs#L141) |
| `class.setDefaultCounts` | setDefaultCounts | Handled | — | [get_sample.rs:141](../../crates/crysirror-krkr/src/get_sample.rs#L141) |

## Registered TJS native APIs / gles / adaptor

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.__blendMode` | __blendMode | Handled | — | [gles.rs:295](../../crates/crysirror-krkr/src/gles.rs#L295) |
| `h.__screenHeight` | __screenHeight | Handled | — | [gles.rs:295](../../crates/crysirror-krkr/src/gles.rs#L295) |
| `h.__screenWidth` | __screenWidth | Handled | — | [gles.rs:295](../../crates/crysirror-krkr/src/gles.rs#L295) |
| `h.__unpremultiply` | __unpremultiply | Handled | — | [gles.rs:295](../../crates/crysirror-krkr/src/gles.rs#L295) |
| `h.capture` | capture | Handled | — | [gles.rs:319](../../crates/crysirror-krkr/src/gles.rs#L319) |
| `h.clearClipRect` | clearClipRect | Handled | — | [gles.rs:329](../../crates/crysirror-krkr/src/gles.rs#L329) |
| `h.copyLayer` | copyLayer | Handled | — | [gles.rs:329](../../crates/crysirror-krkr/src/gles.rs#L329) |
| `h.drawLayer` | drawLayer | Handled | — | [gles.rs:329](../../crates/crysirror-krkr/src/gles.rs#L329) |
| `h.makeCurrent` | makeCurrent | Handled | — | [gles.rs:329](../../crates/crysirror-krkr/src/gles.rs#L329) |
| `h.setClipRect` | setClipRect | Handled | — | [gles.rs:329](../../crates/crysirror-krkr/src/gles.rs#L329) |
| `h.setScreenSize` | setScreenSize | Handled | — | [gles.rs:329](../../crates/crysirror-krkr/src/gles.rs#L329) |

## Registered TJS native APIs / gles / texture

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.load` | load | Handled | — | [gles.rs:358](../../crates/crysirror-krkr/src/gles.rs#L358) |
| `h.{name}` | {name} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [gles.rs:375](../../crates/crysirror-krkr/src/gles.rs#L375) |

## Registered TJS native APIs / gpu_canvas / constant

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `class.{name}` | {name} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [gpu_canvas.rs:162](../../crates/crysirror-krkr/src/gpu_canvas.rs#L162) |

## Registered TJS native APIs / gpu_canvas / method

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `class.{name}` | {name} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [gpu_canvas.rs:148](../../crates/crysirror-krkr/src/gpu_canvas.rs#L148) |

## Registered TJS native APIs / gpu_canvas / read_only

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `class.{name}` | {name} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [gpu_canvas.rs:151](../../crates/crysirror-krkr/src/gpu_canvas.rs#L151) |

## Registered TJS native APIs / graph / register

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `m.addSceneNode` | addSceneNode | Handled | — | [graph.rs:387](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L387) |
| `m.createNewSceneManager` | createNewSceneManager | Handled | — | [graph.rs:387](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L387) |
| `m.getMeshCache` | getMeshCache | Handled | — | [graph.rs:387](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L387) |
| `m.getSceneNodeFromId` | getSceneNodeFromId | Handled | — | [graph.rs:387](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L387) |
| `m.getSceneNodeFromName` | getSceneNodeFromName | Handled | — | [graph.rs:387](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L387) |
| `m.getSceneNodeFromType` | getSceneNodeFromType | Handled | — | [graph.rs:387](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L387) |
| `m.getSceneNodeTypeName` | getSceneNodeTypeName | Handled | — | [graph.rs:387](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L387) |

## Registered TJS native APIs / host_plugins / install_fps_limit

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `system.fpslimit` | fpslimit | Handled | — | [host_plugins.rs:63](../../crates/crysirror-krkr/src/host_plugins.rs#L63) |

## Registered TJS native APIs / host_plugins / install_process

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `class.status` | status | Handled | Read-only | [host_plugins.rs:175](../../crates/crysirror-krkr/src/host_plugins.rs#L175) |

## Registered TJS native APIs / host_plugins / install_stdio

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `system.stdioState` | stdioState | Handled | Read-only | [host_plugins.rs:82](../../crates/crysirror-krkr/src/host_plugins.rs#L82) |

## Registered TJS native APIs / http_plugin / members

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.abort` | abort | Handled | — | [http_plugin.rs:180](../../crates/crysirror-krkr/src/http_plugin.rs#L180) |
| `h.contentLength` | contentLength | Handled | Read-only | [http_plugin.rs:234](../../crates/crysirror-krkr/src/http_plugin.rs#L234) |
| `h.contentType` | contentType | Handled | Read-only | [http_plugin.rs:234](../../crates/crysirror-krkr/src/http_plugin.rs#L234) |
| `h.contentTypeEncoding` | contentTypeEncoding | Handled | Read-only | [http_plugin.rs:234](../../crates/crysirror-krkr/src/http_plugin.rs#L234) |
| `h.finalize` | finalize | Handled | — | [http_plugin.rs:213](../../crates/crysirror-krkr/src/http_plugin.rs#L213) |
| `h.getAllResponseHeaders` | getAllResponseHeaders | Handled | — | [http_plugin.rs:191](../../crates/crysirror-krkr/src/http_plugin.rs#L191) |
| `h.getResponseHeader` | getResponseHeader | Handled | — | [http_plugin.rs:200](../../crates/crysirror-krkr/src/http_plugin.rs#L200) |
| `h.getResponseText` | getResponseText | Handled | — | [http_plugin.rs:205](../../crates/crysirror-krkr/src/http_plugin.rs#L205) |
| `h.open` | open | Handled | — | [http_plugin.rs:141](../../crates/crysirror-krkr/src/http_plugin.rs#L141) |
| `h.readyState` | readyState | Handled | Read-only | [http_plugin.rs:234](../../crates/crysirror-krkr/src/http_plugin.rs#L234) |
| `h.response` | response | Handled | Read-only | [http_plugin.rs:234](../../crates/crysirror-krkr/src/http_plugin.rs#L234) |
| `h.responseData` | responseData | Handled | Read-only | [http_plugin.rs:234](../../crates/crysirror-krkr/src/http_plugin.rs#L234) |
| `h.send` | send | Handled | — | [http_plugin.rs:178](../../crates/crysirror-krkr/src/http_plugin.rs#L178) |
| `h.sendStorage` | sendStorage | Handled | — | [http_plugin.rs:178](../../crates/crysirror-krkr/src/http_plugin.rs#L178) |
| `h.sendStorageSync` | sendStorageSync | Handled | — | [http_plugin.rs:178](../../crates/crysirror-krkr/src/http_plugin.rs#L178) |
| `h.sendSync` | sendSync | Handled | — | [http_plugin.rs:178](../../crates/crysirror-krkr/src/http_plugin.rs#L178) |
| `h.setRequestHeader` | setRequestHeader | Handled | — | [http_plugin.rs:164](../../crates/crysirror-krkr/src/http_plugin.rs#L164) |
| `h.status` | status | Handled | Read-only | [http_plugin.rs:234](../../crates/crysirror-krkr/src/http_plugin.rs#L234) |
| `h.statusText` | statusText | Handled | Read-only | [http_plugin.rs:234](../../crates/crysirror-krkr/src/http_plugin.rs#L234) |

## Registered TJS native APIs / httpserv / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.codepage` | codepage | Handled | — | [httpserv.rs:83](../../crates/crysirror-krkr/src/httpserv.rs#L83) |
| `h.port` | port | Handled | — | [httpserv.rs:83](../../crates/crysirror-krkr/src/httpserv.rs#L83) |
| `h.start` | start | Handled | — | [httpserv.rs:105](../../crates/crysirror-krkr/src/httpserv.rs#L105) |
| `h.stop` | stop | Handled | — | [httpserv.rs:120](../../crates/crysirror-krkr/src/httpserv.rs#L120) |
| `h.timeout` | timeout | Handled | — | [httpserv.rs:83](../../crates/crysirror-krkr/src/httpserv.rs#L83) |

## Registered TJS native APIs / image_api / install_raster

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `class.copyRaster` | copyRaster | Handled | — | [image_api.rs:667](../../crates/crysirror-krkr/src/image_api.rs#L667) |

## Registered TJS native APIs / immediate / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `d.draw3DBox` | draw3DBox | Handled | — | [immediate.rs:243](../../crates/crysirror-krkr/src/irrlicht/immediate.rs#L243) |
| `d.draw3DLine` | draw3DLine | Handled | — | [immediate.rs:243](../../crates/crysirror-krkr/src/irrlicht/immediate.rs#L243) |
| `d.draw3DTriangle` | draw3DTriangle | Handled | — | [immediate.rs:243](../../crates/crysirror-krkr/src/irrlicht/immediate.rs#L243) |
| `d.drawMeshBuffer` | drawMeshBuffer | Handled | — | [immediate.rs:243](../../crates/crysirror-krkr/src/irrlicht/immediate.rs#L243) |
| `d.enableClipPlane` | enableClipPlane | Handled | — | [immediate.rs:243](../../crates/crysirror-krkr/src/irrlicht/immediate.rs#L243) |
| `d.getTransform` | getTransform | Handled | — | [immediate.rs:243](../../crates/crysirror-krkr/src/irrlicht/immediate.rs#L243) |
| `d.setClipPlane` | setClipPlane | Handled | — | [immediate.rs:243](../../crates/crysirror-krkr/src/irrlicht/immediate.rs#L243) |
| `d.setFog` | setFog | Handled | — | [immediate.rs:243](../../crates/crysirror-krkr/src/irrlicht/immediate.rs#L243) |
| `d.setMaterial` | setMaterial | Handled | — | [immediate.rs:243](../../crates/crysirror-krkr/src/irrlicht/immediate.rs#L243) |
| `d.setTransform` | setTransform | Handled | — | [immediate.rs:243](../../crates/crysirror-krkr/src/irrlicht/immediate.rs#L243) |

## Registered TJS native APIs / intrinsics / err_object

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.Clear` | Clear | Handled | — | [intrinsics.rs:16](../../crates/crysirror-krkr/src/script_plugins/vbs/intrinsics.rs#L16) |
| `h.Raise` | Raise | Unsupported | Unconditional rejection | [intrinsics.rs:21](../../crates/crysirror-krkr/src/script_plugins/vbs/intrinsics.rs#L21) |

## Registered TJS native APIs / irrlicht / device

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `driver.addTexture` | addTexture | Handled | — | [irrlicht.rs:1035](../../crates/crysirror-krkr/src/irrlicht.rs#L1035) |
| `driver.addTexture2` | addTexture2 | Handled | — | [irrlicht.rs:1035](../../crates/crysirror-krkr/src/irrlicht.rs#L1035) |
| `driver.createImage` | createImage | Handled | — | [irrlicht.rs:1035](../../crates/crysirror-krkr/src/irrlicht.rs#L1035) |
| `driver.createImage2` | createImage2 | Handled | — | [irrlicht.rs:1035](../../crates/crysirror-krkr/src/irrlicht.rs#L1035) |
| `driver.createImage3` | createImage3 | Handled | — | [irrlicht.rs:1035](../../crates/crysirror-krkr/src/irrlicht.rs#L1035) |
| `driver.createImageFromFile` | createImageFromFile | Handled | — | [irrlicht.rs:1035](../../crates/crysirror-krkr/src/irrlicht.rs#L1035) |
| `driver.createRenderTargetTexture` | createRenderTargetTexture | Handled | — | [irrlicht.rs:1035](../../crates/crysirror-krkr/src/irrlicht.rs#L1035) |
| `driver.createScreenShot` | createScreenShot | Handled | — | [irrlicht.rs:1035](../../crates/crysirror-krkr/src/irrlicht.rs#L1035) |
| `driver.findTexture` | findTexture | Handled | — | [irrlicht.rs:1035](../../crates/crysirror-krkr/src/irrlicht.rs#L1035) |
| `driver.getCurrentRenderTargetSize` | getCurrentRenderTargetSize | Handled | — | [irrlicht.rs:1035](../../crates/crysirror-krkr/src/irrlicht.rs#L1035) |
| `driver.getScreenSize` | getScreenSize | Handled | — | [irrlicht.rs:1035](../../crates/crysirror-krkr/src/irrlicht.rs#L1035) |
| `driver.getTexture` | getTexture | Handled | — | [irrlicht.rs:1035](../../crates/crysirror-krkr/src/irrlicht.rs#L1035) |
| `driver.getTextureByIndex` | getTextureByIndex | Handled | — | [irrlicht.rs:1035](../../crates/crysirror-krkr/src/irrlicht.rs#L1035) |
| `driver.getTextureCount` | getTextureCount | Handled | — | [irrlicht.rs:1035](../../crates/crysirror-krkr/src/irrlicht.rs#L1035) |
| `driver.removeAllTextures` | removeAllTextures | Handled | — | [irrlicht.rs:1035](../../crates/crysirror-krkr/src/irrlicht.rs#L1035) |
| `driver.removeTexture` | removeTexture | Handled | — | [irrlicht.rs:1035](../../crates/crysirror-krkr/src/irrlicht.rs#L1035) |
| `obj_h.height` | height | Handled | — | [irrlicht.rs:1051](../../crates/crysirror-krkr/src/irrlicht.rs#L1051) |
| `obj_h.interface` | interface | Handled | — | [irrlicht.rs:986](../../crates/crysirror-krkr/src/irrlicht.rs#L986) |
| `obj_h.left` | left | Handled | — | [irrlicht.rs:940](../../crates/crysirror-krkr/src/irrlicht.rs#L940) |
| `obj_h.setPos` | setPos | Handled | — | [irrlicht.rs:1081](../../crates/crysirror-krkr/src/irrlicht.rs#L1081) |
| `obj_h.setSize` | setSize | Handled | — | [irrlicht.rs:1065](../../crates/crysirror-krkr/src/irrlicht.rs#L1065) |
| `obj_h.top` | top | Handled | — | [irrlicht.rs:940](../../crates/crysirror-krkr/src/irrlicht.rs#L940) |
| `obj_h.updateToLayer` | updateToLayer | Handled | — | [irrlicht.rs:1091](../../crates/crysirror-krkr/src/irrlicht.rs#L1091) |
| `obj_h.visible` | visible | Handled | — | [irrlicht.rs:940](../../crates/crysirror-krkr/src/irrlicht.rs#L940) |
| `obj_h.width` | width | Handled | — | [irrlicht.rs:1051](../../crates/crysirror-krkr/src/irrlicht.rs#L1051) |

## Registered TJS native APIs / irrlicht / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `layer.copyIImage` | copyIImage | Handled | — | [irrlicht.rs:1198](../../crates/crysirror-krkr/src/irrlicht.rs#L1198) |
| `layer.copyITexture` | copyITexture | Handled | — | [irrlicht.rs:1198](../../crates/crysirror-krkr/src/irrlicht.rs#L1198) |

## Registered TJS native APIs / irrlicht / scene_manager

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `m.addAnimatedMeshSceneNode` | addAnimatedMeshSceneNode | Handled | — | [irrlicht.rs:654](../../crates/crysirror-krkr/src/irrlicht.rs#L654) |
| `m.addBillboardSceneNode` | addBillboardSceneNode | Handled | — | [irrlicht.rs:654](../../crates/crysirror-krkr/src/irrlicht.rs#L654) |
| `m.addCameraSceneNode` | addCameraSceneNode | Handled | — | [irrlicht.rs:654](../../crates/crysirror-krkr/src/irrlicht.rs#L654) |
| `m.addCameraSceneNodeMaya` | addCameraSceneNodeMaya | Handled | — | [irrlicht.rs:654](../../crates/crysirror-krkr/src/irrlicht.rs#L654) |
| `m.addCubeSceneNode` | addCubeSceneNode | Handled | — | [irrlicht.rs:654](../../crates/crysirror-krkr/src/irrlicht.rs#L654) |
| `m.addDummyTransformationSceneNode` | addDummyTransformationSceneNode | Handled | — | [irrlicht.rs:654](../../crates/crysirror-krkr/src/irrlicht.rs#L654) |
| `m.addEmptySceneNode` | addEmptySceneNode | Handled | — | [irrlicht.rs:654](../../crates/crysirror-krkr/src/irrlicht.rs#L654) |
| `m.addLightSceneNode` | addLightSceneNode | Handled | — | [irrlicht.rs:654](../../crates/crysirror-krkr/src/irrlicht.rs#L654) |
| `m.addMeshSceneNode` | addMeshSceneNode | Handled | — | [irrlicht.rs:654](../../crates/crysirror-krkr/src/irrlicht.rs#L654) |
| `m.addOctTreeSceneNode` | addOctTreeSceneNode | Handled | — | [irrlicht.rs:654](../../crates/crysirror-krkr/src/irrlicht.rs#L654) |
| `m.addOctTreeSceneNode2` | addOctTreeSceneNode2 | Handled | — | [irrlicht.rs:654](../../crates/crysirror-krkr/src/irrlicht.rs#L654) |
| `m.addSphereSceneNode` | addSphereSceneNode | Handled | — | [irrlicht.rs:654](../../crates/crysirror-krkr/src/irrlicht.rs#L654) |
| `m.addToDeletionQueue` | addToDeletionQueue | Handled | — | [irrlicht.rs:654](../../crates/crysirror-krkr/src/irrlicht.rs#L654) |
| `m.ambientLight` | ambientLight | Handled | — | [irrlicht.rs:568](../../crates/crysirror-krkr/src/irrlicht.rs#L568) |
| `m.clear` | clear | Handled | — | [irrlicht.rs:654](../../crates/crysirror-krkr/src/irrlicht.rs#L654) |
| `m.drawAll` | drawAll | Handled | — | [irrlicht.rs:654](../../crates/crysirror-krkr/src/irrlicht.rs#L654) |
| `m.getMesh` | getMesh | Handled | — | [irrlicht.rs:654](../../crates/crysirror-krkr/src/irrlicht.rs#L654) |
| `m.getRootSceneNode` | getRootSceneNode | Handled | — | [irrlicht.rs:654](../../crates/crysirror-krkr/src/irrlicht.rs#L654) |
| `m.getVideoDriver` | getVideoDriver | Handled | — | [irrlicht.rs:654](../../crates/crysirror-krkr/src/irrlicht.rs#L654) |
| `m.guiEnvironment` | guiEnvironment | Handled | — | [irrlicht.rs:619](../../crates/crysirror-krkr/src/irrlicht.rs#L619) |
| `m.sceneCollisionManager` | sceneCollisionManager | Handled | — | [irrlicht.rs:619](../../crates/crysirror-krkr/src/irrlicht.rs#L619) |
| `service.postEventFromUser` | postEventFromUser | Handled | — | [irrlicht.rs:605](../../crates/crysirror-krkr/src/irrlicht.rs#L605) |

## Registered TJS native APIs / irrlicht / value

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.alpha` | alpha | Handled | — | [irrlicht.rs:154](../../crates/crysirror-krkr/src/irrlicht.rs#L154) |
| `h.area` | area | Handled | — | [irrlicht.rs:123](../../crates/crysirror-krkr/src/irrlicht.rs#L123) |
| `h.average` | average | Handled | — | [irrlicht.rs:167](../../crates/crysirror-krkr/src/irrlicht.rs#L167) |
| `h.blue` | blue | Handled | — | [irrlicht.rs:154](../../crates/crysirror-krkr/src/irrlicht.rs#L154) |
| `h.green` | green | Handled | — | [irrlicht.rs:154](../../crates/crysirror-krkr/src/irrlicht.rs#L154) |
| `h.luminance` | luminance | Handled | — | [irrlicht.rs:167](../../crates/crysirror-krkr/src/irrlicht.rs#L167) |
| `h.red` | red | Handled | — | [irrlicht.rs:154](../../crates/crysirror-krkr/src/irrlicht.rs#L154) |

## Registered TJS native APIs / joints / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.animateJoints` | animateJoints | Handled | — | [joints.rs:199](../../crates/crysirror-krkr/src/irrlicht/mesh/joints.rs#L199) |
| `h.getJointNode` | getJointNode | Handled | — | [joints.rs:199](../../crates/crysirror-krkr/src/irrlicht/mesh/joints.rs#L199) |
| `h.getJointNode2` | getJointNode2 | Handled | — | [joints.rs:199](../../crates/crysirror-krkr/src/irrlicht/mesh/joints.rs#L199) |
| `h.getMS3DJointNode` | getMS3DJointNode | Handled | — | [joints.rs:199](../../crates/crysirror-krkr/src/irrlicht/mesh/joints.rs#L199) |
| `h.getXJointNode` | getXJointNode | Handled | — | [joints.rs:199](../../crates/crysirror-krkr/src/irrlicht/mesh/joints.rs#L199) |
| `h.setAnimationEndCallback` | setAnimationEndCallback | Handled | — | [joints.rs:199](../../crates/crysirror-krkr/src/irrlicht/mesh/joints.rs#L199) |
| `h.setJointMode` | setJointMode | Handled | — | [joints.rs:199](../../crates/crysirror-krkr/src/irrlicht/mesh/joints.rs#L199) |
| `h.setRenderFromIdentity` | setRenderFromIdentity | Handled | — | [joints.rs:199](../../crates/crysirror-krkr/src/irrlicht/mesh/joints.rs#L199) |
| `h.setTransitionTime` | setTransitionTime | Handled | — | [joints.rs:199](../../crates/crysirror-krkr/src/irrlicht/mesh/joints.rs#L199) |
| `o.getBoneIndex` | getBoneIndex | Handled | — | [joints.rs:158](../../crates/crysirror-krkr/src/irrlicht/mesh/joints.rs#L158) |
| `o.getBoneName` | getBoneName | Handled | — | [joints.rs:160](../../crates/crysirror-krkr/src/irrlicht/mesh/joints.rs#L160) |
| `o.updateAbsolutePositionOfAllChildren` | updateAbsolutePositionOfAllChildren | Handled | — | [joints.rs:164](../../crates/crysirror-krkr/src/irrlicht/mesh/joints.rs#L164) |

## Registered TJS native APIs / json_plugin / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `scripts.evalJSON` | evalJSON | Handled | — | [json_plugin.rs:110](../../crates/crysirror-krkr/src/json_plugin.rs#L110) |
| `scripts.evalJSONStorage` | evalJSONStorage | Handled | — | [json_plugin.rs:126](../../crates/crysirror-krkr/src/json_plugin.rs#L126) |
| `scripts.saveJSON` | saveJSON | Handled | — | [json_plugin.rs:157](../../crates/crysirror-krkr/src/json_plugin.rs#L157) |
| `scripts.toJSONString` | toJSONString | Handled | — | [json_plugin.rs:116](../../crates/crysirror-krkr/src/json_plugin.rs#L116) |

## Registered TJS native APIs / json_plugin / install_toml

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `scripts.tomlDecodeFromStorage` | tomlDecodeFromStorage | Handled | — | [json_plugin.rs:198](../../crates/crysirror-krkr/src/json_plugin.rs#L198) |

## Registered TJS native APIs / k2compat / install_touch_mouse_members

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `handle.enabled` | enabled | Handled | — | [k2compat.rs:59](../../crates/crysirror-krkr/src/plugin_ports/k2compat.rs#L59) |
| `handle.onTouchMouseClick` | onTouchMouseClick | Handled | — | [k2compat.rs:81](../../crates/crysirror-krkr/src/plugin_ports/k2compat.rs#L81) |
| `handle.onTouchMouseDblClick` | onTouchMouseDblClick | Handled | — | [k2compat.rs:81](../../crates/crysirror-krkr/src/plugin_ports/k2compat.rs#L81) |
| `handle.onTouchMouseDown` | onTouchMouseDown | Handled | — | [k2compat.rs:81](../../crates/crysirror-krkr/src/plugin_ports/k2compat.rs#L81) |
| `handle.onTouchMouseMove` | onTouchMouseMove | Handled | — | [k2compat.rs:81](../../crates/crysirror-krkr/src/plugin_ports/k2compat.rs#L81) |
| `handle.onTouchMouseUp` | onTouchMouseUp | Handled | — | [k2compat.rs:81](../../crates/crysirror-krkr/src/plugin_ports/k2compat.rs#L81) |

## Registered TJS native APIs / k2compat / owner_members

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `class.registerMessageReceiver` | registerMessageReceiver | Handled | — | [k2compat.rs:136](../../crates/crysirror-krkr/src/plugin_ports/k2compat.rs#L136) |
| `class.show` | show | Handled | — | [k2compat.rs:130](../../crates/crysirror-krkr/src/plugin_ports/k2compat.rs#L130) |
| `class.stayOnTop` | stayOnTop | Handled | — | [k2compat.rs:149](../../crates/crysirror-krkr/src/plugin_ports/k2compat.rs#L149) |

## Registered TJS native APIs / kag / install_profile

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.callStackDepth` | callStackDepth | Handled | — | [kag.rs:502](../../crates/crysirror-krkr/src/kag.rs#L502) |
| `c.curLabel` | curLabel | Handled | — | [kag.rs:502](../../crates/crysirror-krkr/src/kag.rs#L502) |
| `c.curLine` | curLine | Handled | — | [kag.rs:502](../../crates/crysirror-krkr/src/kag.rs#L502) |
| `c.curLineStr` | curLineStr | Handled | — | [kag.rs:502](../../crates/crysirror-krkr/src/kag.rs#L502) |
| `c.curPos` | curPos | Handled | — | [kag.rs:502](../../crates/crysirror-krkr/src/kag.rs#L502) |
| `c.curStorage` | curStorage | Handled | — | [kag.rs:502](../../crates/crysirror-krkr/src/kag.rs#L502) |
| `c.debugLevel` | debugLevel | Handled | — | [kag.rs:502](../../crates/crysirror-krkr/src/kag.rs#L502) |
| `c.ignoreCR` | ignoreCR | Handled | — | [kag.rs:502](../../crates/crysirror-krkr/src/kag.rs#L502) |
| `c.macroParams` | macroParams | Handled | — | [kag.rs:502](../../crates/crysirror-krkr/src/kag.rs#L502) |
| `c.macros` | macros | Handled | — | [kag.rs:502](../../crates/crysirror-krkr/src/kag.rs#L502) |
| `c.mp` | mp | Handled | — | [kag.rs:502](../../crates/crysirror-krkr/src/kag.rs#L502) |
| `c.processSpecialTags` | processSpecialTags | Handled | — | [kag.rs:502](../../crates/crysirror-krkr/src/kag.rs#L502) |

## Registered TJS native APIs / kag_ext / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.attribNameMacros` | attribNameMacros | Handled | — | [kag_ext.rs:453](../../crates/crysirror-krkr/src/kag_ext.rs#L453) |
| `c.currentLocalVariables` | currentLocalVariables | Handled | — | [kag_ext.rs:453](../../crates/crysirror-krkr/src/kag_ext.rs#L453) |
| `c.enableNP` | enableNP | Handled | — | [kag_ext.rs:453](../../crates/crysirror-krkr/src/kag_ext.rs#L453) |
| `c.fuzzyReturn` | fuzzyReturn | Handled | — | [kag_ext.rs:453](../../crates/crysirror-krkr/src/kag_ext.rs#L453) |
| `c.ifLevel` | ifLevel | Handled | — | [kag_ext.rs:453](../../crates/crysirror-krkr/src/kag_ext.rs#L453) |
| `c.lf` | lf | Handled | — | [kag_ext.rs:453](../../crates/crysirror-krkr/src/kag_ext.rs#L453) |
| `c.localVariables` | localVariables | Handled | — | [kag_ext.rs:453](../../crates/crysirror-krkr/src/kag_ext.rs#L453) |
| `c.localVariablesDepth` | localVariablesDepth | Handled | — | [kag_ext.rs:453](../../crates/crysirror-krkr/src/kag_ext.rs#L453) |
| `c.multiLineTagEnabled` | multiLineTagEnabled | Handled | — | [kag_ext.rs:453](../../crates/crysirror-krkr/src/kag_ext.rs#L453) |
| `c.numericMacroArgumentsEnabled` | numericMacroArgumentsEnabled | Handled | — | [kag_ext.rs:453](../../crates/crysirror-krkr/src/kag_ext.rs#L453) |
| `c.paramMacros` | paramMacros | Handled | — | [kag_ext.rs:453](../../crates/crysirror-krkr/src/kag_ext.rs#L453) |
| `c.pmacros` | pmacros | Handled | — | [kag_ext.rs:453](../../crates/crysirror-krkr/src/kag_ext.rs#L453) |
| `c.prelf` | prelf | Handled | — | [kag_ext.rs:453](../../crates/crysirror-krkr/src/kag_ext.rs#L453) |
| `c.returnErrorStorage` | returnErrorStorage | Handled | — | [kag_ext.rs:453](../../crates/crysirror-krkr/src/kag_ext.rs#L453) |
| `c.whileStackDepth` | whileStackDepth | Handled | — | [kag_ext.rs:453](../../crates/crysirror-krkr/src/kag_ext.rs#L453) |

## Registered TJS native APIs / landscape / register

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `m.addSkyDomeSceneNode` | addSkyDomeSceneNode | Handled | — | [landscape.rs:142](../../crates/crysirror-krkr/src/irrlicht/landscape.rs#L142) |
| `m.addTerrainSceneNode` | addTerrainSceneNode | Handled | — | [landscape.rs:137](../../crates/crysirror-krkr/src/irrlicht/landscape.rs#L137) |

## Registered TJS native APIs / lighting / colorf

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.setColorComponentValue` | setColorComponentValue | Handled | — | [lighting.rs:45](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L45) |
| `h.toSColor` | toSColor | Handled | — | [lighting.rs:59](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L59) |

## Registered TJS native APIs / lighting / driver

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `d.addDynamicLight` | addDynamicLight | Handled | — | [lighting.rs:216](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L216) |
| `d.deleteAllDynamicLights` | deleteAllDynamicLights | Handled | — | [lighting.rs:216](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L216) |
| `d.getDynamicLight` | getDynamicLight | Handled | — | [lighting.rs:216](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L216) |
| `d.getDynamicLightCount` | getDynamicLightCount | Handled | — | [lighting.rs:216](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L216) |
| `d.getMaximalDynamicLightAmount` | getMaximalDynamicLightAmount | Handled | — | [lighting.rs:216](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L216) |

## Registered TJS native APIs / lighting / interpolation

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.getInterpolated` | getInterpolated | Handled | — | [lighting.rs:68](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L68) |
| `h.getInterpolated_quadratic` | getInterpolated_quadratic | Handled | — | [lighting.rs:68](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L68) |
| `h.toA1R5G5B5` | toA1R5G5B5 | Handled | — | [lighting.rs:94](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L94) |

## Registered TJS native APIs / lighting / node

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.getColor` | getColor | Handled | — | [lighting.rs:177](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L177) |
| `h.getLightData` | getLightData | Handled | — | [lighting.rs:153](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L153) |
| `h.setColor` | setColor | Handled | — | [lighting.rs:177](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L177) |
| `h.setColor2` | setColor2 | Handled | — | [lighting.rs:177](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L177) |
| `h.setLightData` | setLightData | Handled | — | [lighting.rs:156](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L156) |

## Registered TJS native APIs / line_plugin / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.currentLineNumber` | currentLineNumber | Handled | — | [line_plugin.rs:126](../../crates/crysirror-krkr/src/line_plugin.rs#L126) |

## Registered TJS native APIs / live / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.{name}` | {name} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [live.rs:927](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L927) |

## Registered TJS native APIs / livliv / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.act` | act | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.acting` | acting | Handled | Read-only | [livliv.rs:700](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L700) |
| `h.actions` | actions | Handled | Read-only | [livliv.rs:700](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L700) |
| `h.attend` | attend | Handled | — | [livliv.rs:711](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L711) |
| `h.author` | author | Handled | Read-only | [livliv.rs:700](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L700) |
| `h.available` | available | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.away` | away | Handled | — | [livliv.rs:711](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L711) |
| `h.blink` | blink | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.bodyMotion` | bodyMotion | Handled | — | [livliv.rs:711](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L711) |
| `h.clear` | clear | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.clone` | clone | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.expression` | expression | Handled | Read-only | [livliv.rs:700](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L700) |
| `h.expressions` | expressions | Handled | Read-only | [livliv.rs:700](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L700) |
| `h.fit` | fit | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.fullBody` | fullBody | Handled | Read-only | [livliv.rs:700](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L700) |
| `h.getAnchor` | getAnchor | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.getFrame` | getFrame | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.getParameter` | getParameter | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.getShownParameter` | getShownParameter | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.getTuning` | getTuning | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.height` | height | Handled | Read-only | [livliv.rs:700](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L700) |
| `h.hitTest` | hitTest | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.idle` | idle | Handled | — | [livliv.rs:711](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L711) |
| `h.layers` | layers | Handled | Read-only | [livliv.rs:700](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L700) |
| `h.license` | license | Handled | Read-only | [livliv.rs:700](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L700) |
| `h.licenseText` | licenseText | Handled | Read-only | [livliv.rs:700](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L700) |
| `h.load` | load | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.loaded` | loaded | Handled | Read-only | [livliv.rs:700](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L700) |
| `h.lookAt` | lookAt | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.lookAway` | lookAway | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.name` | name | Handled | Read-only | [livliv.rs:700](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L700) |
| `h.parameters` | parameters | Handled | Read-only | [livliv.rs:700](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L700) |
| `h.physicsScale` | physicsScale | Handled | — | [livliv.rs:711](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L711) |
| `h.pointer` | pointer | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.poke` | poke | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.prepare` | prepare | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.progress` | progress | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.render` | render | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.resetPhysics` | resetPhysics | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.restoreTextures` | restoreTextures | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.setExpression` | setExpression | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.setLayerVisible` | setLayerVisible | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.setMatrix` | setMatrix | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.setMouth` | setMouth | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.setMove` | setMove | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.setParameter` | setParameter | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.setToggle` | setToggle | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.setTuning` | setTuning | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.storage` | storage | Handled | Read-only | [livliv.rs:700](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L700) |
| `h.talkBounce` | talkBounce | Handled | — | [livliv.rs:711](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L711) |
| `h.talkMotion` | talkMotion | Handled | — | [livliv.rs:711](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L711) |
| `h.toggles` | toggles | Handled | Read-only | [livliv.rs:700](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L700) |
| `h.touch` | touch | Handled | — | [livliv.rs:725](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L725) |
| `h.warnings` | warnings | Handled | Read-only | [livliv.rs:700](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L700) |
| `h.width` | width | Handled | Read-only | [livliv.rs:700](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L700) |

## Registered TJS native APIs / magick / color

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.{&format!("{key}Quantum")}` | {&format!("{key}Quantum")} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [magick.rs:95](../../crates/crysirror-krkr/src/magick.rs#L95) |

## Registered TJS native APIs / magick / geometry

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.string` | string | Handled | — | [magick.rs:55](../../crates/crysirror-krkr/src/magick.rs#L55) |

## Registered TJS native APIs / magick / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.GRAY` | GRAY | Handled | — | [magick.rs:325](../../crates/crysirror-krkr/src/magick.rs#L325) |
| `c.MONO` | MONO | Handled | — | [magick.rs:325](../../crates/crysirror-krkr/src/magick.rs#L325) |
| `c.QRGB` | QRGB | Handled | — | [magick.rs:325](../../crates/crysirror-krkr/src/magick.rs#L325) |
| `c.QRGBA` | QRGBA | Handled | — | [magick.rs:325](../../crates/crysirror-krkr/src/magick.rs#L325) |
| `c.RGB` | RGB | Handled | — | [magick.rs:325](../../crates/crysirror-krkr/src/magick.rs#L325) |
| `c.RGBA` | RGBA | Handled | — | [magick.rs:325](../../crates/crysirror-krkr/src/magick.rs#L325) |
| `im._copy` | _copy | Handled | — | [magick.rs:358](../../crates/crysirror-krkr/src/magick.rs#L358) |
| `im._ctor` | _ctor | Handled | — | [magick.rs:364](../../crates/crysirror-krkr/src/magick.rs#L364) |
| `im._layer` | _layer | Handled | — | [magick.rs:346](../../crates/crysirror-krkr/src/magick.rs#L346) |
| `module.readImages` | readImages | Handled | — | [magick.rs:323](../../crates/crysirror-krkr/src/magick.rs#L323) |

## Registered TJS native APIs / magick / new_image

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.blur` | blur | Handled | — | [magick.rs:169](../../crates/crysirror-krkr/src/magick.rs#L169) |
| `h.columns` | columns | Handled | — | [magick.rs:132](../../crates/crysirror-krkr/src/magick.rs#L132) |
| `h.contrast` | contrast | Handled | — | [magick.rs:169](../../crates/crysirror-krkr/src/magick.rs#L169) |
| `h.crop` | crop | Handled | — | [magick.rs:169](../../crates/crysirror-krkr/src/magick.rs#L169) |
| `h.display` | display | Handled | — | [magick.rs:169](../../crates/crysirror-krkr/src/magick.rs#L169) |
| `h.equalize` | equalize | Handled | — | [magick.rs:169](../../crates/crysirror-krkr/src/magick.rs#L169) |
| `h.flip` | flip | Handled | — | [magick.rs:169](../../crates/crysirror-krkr/src/magick.rs#L169) |
| `h.flop` | flop | Handled | — | [magick.rs:169](../../crates/crysirror-krkr/src/magick.rs#L169) |
| `h.isValid` | isValid | Handled | — | [magick.rs:132](../../crates/crysirror-krkr/src/magick.rs#L132) |
| `h.negate` | negate | Handled | — | [magick.rs:169](../../crates/crysirror-krkr/src/magick.rs#L169) |
| `h.normalize` | normalize | Handled | — | [magick.rs:169](../../crates/crysirror-krkr/src/magick.rs#L169) |
| `h.opacity` | opacity | Handled | — | [magick.rs:169](../../crates/crysirror-krkr/src/magick.rs#L169) |
| `h.read` | read | Handled | — | [magick.rs:169](../../crates/crysirror-krkr/src/magick.rs#L169) |
| `h.resize` | resize | Handled | — | [magick.rs:169](../../crates/crysirror-krkr/src/magick.rs#L169) |
| `h.roll` | roll | Handled | — | [magick.rs:169](../../crates/crysirror-krkr/src/magick.rs#L169) |
| `h.rotate` | rotate | Handled | — | [magick.rs:169](../../crates/crysirror-krkr/src/magick.rs#L169) |
| `h.rows` | rows | Handled | — | [magick.rs:132](../../crates/crysirror-krkr/src/magick.rs#L132) |
| `h.sample` | sample | Handled | — | [magick.rs:169](../../crates/crysirror-krkr/src/magick.rs#L169) |
| `h.scale` | scale | Handled | — | [magick.rs:169](../../crates/crysirror-krkr/src/magick.rs#L169) |
| `h.sharpen` | sharpen | Handled | — | [magick.rs:169](../../crates/crysirror-krkr/src/magick.rs#L169) |
| `h.solarize` | solarize | Handled | — | [magick.rs:169](../../crates/crysirror-krkr/src/magick.rs#L169) |
| `h.threshold` | threshold | Handled | — | [magick.rs:169](../../crates/crysirror-krkr/src/magick.rs#L169) |
| `h.trim` | trim | Handled | — | [magick.rs:169](../../crates/crysirror-krkr/src/magick.rs#L169) |
| `h.write` | write | Handled | — | [magick.rs:169](../../crates/crysirror-krkr/src/magick.rs#L169) |
| `h.zoom` | zoom | Handled | — | [magick.rs:169](../../crates/crysirror-krkr/src/magick.rs#L169) |

## Registered TJS native APIs / math / bounds

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.addInternalBox` | addInternalBox | Handled | — | [math.rs:174](../../crates/crysirror-krkr/src/irrlicht/math.rs#L174) |
| `h.getCenter` | getCenter | Handled | — | [math.rs:174](../../crates/crysirror-krkr/src/irrlicht/math.rs#L174) |
| `h.getExtent` | getExtent | Handled | — | [math.rs:174](../../crates/crysirror-krkr/src/irrlicht/math.rs#L174) |
| `h.getInterpolated` | getInterpolated | Handled | — | [math.rs:174](../../crates/crysirror-krkr/src/irrlicht/math.rs#L174) |
| `h.intersectsWithBox` | intersectsWithBox | Handled | — | [math.rs:174](../../crates/crysirror-krkr/src/irrlicht/math.rs#L174) |
| `h.isEmpty` | isEmpty | Handled | — | [math.rs:174](../../crates/crysirror-krkr/src/irrlicht/math.rs#L174) |
| `h.isFullInside` | isFullInside | Handled | — | [math.rs:174](../../crates/crysirror-krkr/src/irrlicht/math.rs#L174) |
| `h.isPointInside` | isPointInside | Handled | — | [math.rs:174](../../crates/crysirror-krkr/src/irrlicht/math.rs#L174) |
| `h.isPointTotalInside` | isPointTotalInside | Handled | — | [math.rs:174](../../crates/crysirror-krkr/src/irrlicht/math.rs#L174) |
| `h.repair` | repair | Handled | — | [math.rs:174](../../crates/crysirror-krkr/src/irrlicht/math.rs#L174) |

## Registered TJS native APIs / math / matrix

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.buildCameraLookAtMatrixLH` | buildCameraLookAtMatrixLH | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.buildCameraLookAtMatrixRH` | buildCameraLookAtMatrixRH | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.buildNDCToDCMatrix` | buildNDCToDCMatrix | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.buildProjectionMatrixOrthoLH` | buildProjectionMatrixOrthoLH | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.buildProjectionMatrixOrthoRH` | buildProjectionMatrixOrthoRH | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.buildProjectionMatrixPerspectiveFovLH` | buildProjectionMatrixPerspectiveFovLH | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.buildProjectionMatrixPerspectiveFovRH` | buildProjectionMatrixPerspectiveFovRH | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.buildProjectionMatrixPerspectiveLH` | buildProjectionMatrixPerspectiveLH | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.buildProjectionMatrixPerspectiveRH` | buildProjectionMatrixPerspectiveRH | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.buildShadowMatrix` | buildShadowMatrix | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.buildTextureTransform` | buildTextureTransform | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.getDefinitelyIdentityMatrix` | getDefinitelyIdentityMatrix | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.getInverse` | getInverse | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.getInversePrimitive` | getInversePrimitive | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.getRotationDegrees` | getRotationDegrees | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.getScale` | getScale | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.getTranslation` | getTranslation | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.interpolate` | interpolate | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.inverseRotateVect` | inverseRotateVect | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.inverseTranslateVect` | inverseTranslateVect | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.isIdentity` | isIdentity | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.isIdentity_integer_base` | isIdentity_integer_base | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.makeIdentity` | makeIdentity | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.makeInverse` | makeInverse | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.setDefinitelyIdentityMatrix` | setDefinitelyIdentityMatrix | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.setInverseRotationDegrees` | setInverseRotationDegrees | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.setInverseRotationRadians` | setInverseRotationRadians | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.setInverseTranslation` | setInverseTranslation | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.setRotationDegrees` | setRotationDegrees | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.setRotationRadians` | setRotationRadians | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.setTextureRotationCenter` | setTextureRotationCenter | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.setTextureScale` | setTextureScale | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.setTextureScaleCenter` | setTextureScaleCenter | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.setTextureTranslate` | setTextureTranslate | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.setTranslation` | setTranslation | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.setbyproduct` | setbyproduct | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.setbyproduct_nocheck` | setbyproduct_nocheck | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.transformBox` | transformBox | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.transformBoxEx` | transformBoxEx | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.transformPlane_new` | transformPlane_new | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |
| `h.translateVect` | translateVect | Handled | — | [math.rs:280](../../crates/crysirror-krkr/src/irrlicht/math.rs#L280) |

## Registered TJS native APIs / math / vector_members

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.angle` | angle | Handled | — | [math.rs:43](../../crates/crysirror-krkr/src/irrlicht/math.rs#L43) |
| `h.angleTrig` | angleTrig | Handled | — | [math.rs:43](../../crates/crysirror-krkr/src/irrlicht/math.rs#L43) |
| `h.crossProduct` | crossProduct | Handled | — | [math.rs:85](../../crates/crysirror-krkr/src/irrlicht/math.rs#L85) |
| `h.dotProduct` | dotProduct | Handled | — | [math.rs:85](../../crates/crysirror-krkr/src/irrlicht/math.rs#L85) |
| `h.equals` | equals | Handled | — | [math.rs:85](../../crates/crysirror-krkr/src/irrlicht/math.rs#L85) |
| `h.getAngleWith` | getAngleWith | Handled | — | [math.rs:85](../../crates/crysirror-krkr/src/irrlicht/math.rs#L85) |
| `h.getDistanceFrom` | getDistanceFrom | Handled | — | [math.rs:85](../../crates/crysirror-krkr/src/irrlicht/math.rs#L85) |
| `h.getDistanceFromSQ` | getDistanceFromSQ | Handled | — | [math.rs:85](../../crates/crysirror-krkr/src/irrlicht/math.rs#L85) |
| `h.getInterpolated` | getInterpolated | Handled | — | [math.rs:85](../../crates/crysirror-krkr/src/irrlicht/math.rs#L85) |
| `h.getInterpolated_quadratic` | getInterpolated_quadratic | Handled | — | [math.rs:85](../../crates/crysirror-krkr/src/irrlicht/math.rs#L85) |
| `h.horizontalAngle` | horizontalAngle | Handled | — | [math.rs:43](../../crates/crysirror-krkr/src/irrlicht/math.rs#L43) |
| `h.interpolate` | interpolate | Handled | — | [math.rs:85](../../crates/crysirror-krkr/src/irrlicht/math.rs#L85) |
| `h.invert` | invert | Handled | — | [math.rs:85](../../crates/crysirror-krkr/src/irrlicht/math.rs#L85) |
| `h.isBetweenPoints` | isBetweenPoints | Handled | — | [math.rs:85](../../crates/crysirror-krkr/src/irrlicht/math.rs#L85) |
| `h.length` | length | Handled | — | [math.rs:29](../../crates/crysirror-krkr/src/irrlicht/math.rs#L29) |
| `h.lengthSQ` | lengthSQ | Handled | — | [math.rs:43](../../crates/crysirror-krkr/src/irrlicht/math.rs#L43) |
| `h.normalize` | normalize | Handled | — | [math.rs:85](../../crates/crysirror-krkr/src/irrlicht/math.rs#L85) |
| `h.rotateXYBy` | rotateXYBy | Handled | — | [math.rs:85](../../crates/crysirror-krkr/src/irrlicht/math.rs#L85) |
| `h.rotateXZBy` | rotateXZBy | Handled | — | [math.rs:85](../../crates/crysirror-krkr/src/irrlicht/math.rs#L85) |
| `h.rotateYZBy` | rotateYZBy | Handled | — | [math.rs:85](../../crates/crysirror-krkr/src/irrlicht/math.rs#L85) |

## Registered TJS native APIs / matrix / install32

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.{name}` | {name} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [matrix.rs:180](../../crates/crysirror-krkr/src/gpu_canvas/matrix.rs#L180) |

## Registered TJS native APIs / matrix / install44

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.add` | add | Handled | — | [matrix.rs:331](../../crates/crysirror-krkr/src/gpu_canvas/matrix.rs#L331) |
| `c.div` | div | Handled | — | [matrix.rs:331](../../crates/crysirror-krkr/src/gpu_canvas/matrix.rs#L331) |
| `c.mul` | mul | Handled | — | [matrix.rs:331](../../crates/crysirror-krkr/src/gpu_canvas/matrix.rs#L331) |
| `c.sub` | sub | Handled | — | [matrix.rs:331](../../crates/crysirror-krkr/src/gpu_canvas/matrix.rs#L331) |
| `c.{name}` | {name} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [matrix.rs:479](../../crates/crysirror-krkr/src/gpu_canvas/matrix.rs#L479) |

## Registered TJS native APIs / mesh / alloc

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.getFrameCount` | getFrameCount | Handled | — | [mesh.rs:46](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L46) |
| `h.getMesh` | getMesh | Handled | — | [mesh.rs:58](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L58) |
| `h.getMeshBuffer` | getMeshBuffer | Handled | — | [mesh.rs:70](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L70) |
| `h.getMeshBuffer2` | getMeshBuffer2 | Handled | — | [mesh.rs:70](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L70) |
| `h.getMeshBufferCount` | getMeshBufferCount | Handled | — | [mesh.rs:101](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L101) |
| `h.getMeshType` | getMeshType | Handled | — | [mesh.rs:49](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L49) |
| `h.setMaterialFlag` | setMaterialFlag | Handled | — | [mesh.rs:104](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L104) |

## Registered TJS native APIs / mesh / attach

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.getEndFrame` | getEndFrame | Handled | — | [mesh.rs:404](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L404) |
| `h.getFrameNr` | getFrameNr | Handled | — | [mesh.rs:404](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L404) |
| `h.getStartFrame` | getStartFrame | Handled | — | [mesh.rs:404](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L404) |
| `h.mesh` | mesh | Handled | — | [mesh.rs:358](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L358) |
| `h.setAnimationSpeed` | setAnimationSpeed | Handled | — | [mesh.rs:404](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L404) |
| `h.setCurrentFrame` | setCurrentFrame | Handled | — | [mesh.rs:404](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L404) |
| `h.setFrameLoop` | setFrameLoop | Handled | — | [mesh.rs:404](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L404) |
| `h.setLoopMode` | setLoopMode | Handled | — | [mesh.rs:404](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L404) |
| `h.setMD2Animation` | setMD2Animation | Handled | — | [mesh.rs:404](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L404) |

## Registered TJS native APIs / mesh / node_methods

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.remove` | remove | Handled | — | [mesh.rs:491](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L491) |
| `h.setMaterialFlag` | setMaterialFlag | Handled | — | [mesh.rs:488](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L488) |
| `h.setMaterialTexture` | setMaterialTexture | Handled | — | [mesh.rs:473](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L473) |

## Registered TJS native APIs / mesh / register

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `m.addArrowMesh` | addArrowMesh | Handled | — | [mesh.rs:611](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L611) |
| `m.addHillPlaneMesh` | addHillPlaneMesh | Handled | — | [mesh.rs:611](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L611) |
| `m.addSphereMesh` | addSphereMesh | Handled | — | [mesh.rs:611](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L611) |
| `m.addTerrainMesh` | addTerrainMesh | Handled | — | [mesh.rs:611](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L611) |
| `m.addWaterSurfaceSceneNode` | addWaterSurfaceSceneNode | Handled | — | [mesh.rs:615](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L615) |

## Registered TJS native APIs / messenger / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `class.messageEnable` | messageEnable | Handled | — | [messenger.rs:170](../../crates/crysirror-krkr/src/messenger.rs#L170) |
| `class.postUserMessage` | postUserMessage | Handled | — | [messenger.rs:241](../../crates/crysirror-krkr/src/messenger.rs#L241) |
| `class.postUserMessageDirect` | postUserMessageDirect | Handled | — | [messenger.rs:241](../../crates/crysirror-krkr/src/messenger.rs#L241) |
| `class.registerUserMessageReceiver` | registerUserMessageReceiver | Handled | — | [messenger.rs:205](../../crates/crysirror-krkr/src/messenger.rs#L205) |
| `class.sendMessage` | sendMessage | Handled | — | [messenger.rs:241](../../crates/crysirror-krkr/src/messenger.rs#L241) |
| `class.sendMessageDirect` | sendMessageDirect | Handled | — | [messenger.rs:241](../../crates/crysirror-krkr/src/messenger.rs#L241) |
| `class.sendUserMessage` | sendUserMessage | Handled | — | [messenger.rs:241](../../crates/crysirror-krkr/src/messenger.rs#L241) |
| `class.sendUserMessageDirect` | sendUserMessageDirect | Handled | — | [messenger.rs:241](../../crates/crysirror-krkr/src/messenger.rs#L241) |
| `class.storeHWND` | storeHWND | Handled | — | [messenger.rs:186](../../crates/crysirror-krkr/src/messenger.rs#L186) |

## Registered TJS native APIs / messenger / install_receiver

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `global.wmrStart` | wmrStart | Handled | — | [messenger.rs:152](../../crates/crysirror-krkr/src/messenger.rs#L152) |
| `global.wmrStop` | wmrStop | Handled | — | [messenger.rs:152](../../crates/crysirror-krkr/src/messenger.rs#L152) |

## Registered TJS native APIs / metadata / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.count` | count | Handled | — | [metadata.rs:220](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L220) |
| `h.isCursor` | isCursor | Handled | — | [metadata.rs:220](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L220) |
| `h.{op}` | {op} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [metadata.rs:209](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L209) |

## Registered TJS native APIs / mod / device

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.onBeginScene` | onBeginScene | Handled | — | [mod.rs:110](../../crates/crysirror-krkr/src/visual_plugins/mod.rs#L110) |
| `h.onEndScene` | onEndScene | Handled | — | [mod.rs:125](../../crates/crysirror-krkr/src/visual_plugins/mod.rs#L125) |

## Registered TJS native APIs / motion_plugin / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.getSubImageLayers` | getSubImageLayers | Handled | — | [motion_plugin.rs:439](../../crates/crysirror-krkr/src/motion_plugin.rs#L439) |

## Registered TJS native APIs / motion_plugin / install_control

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.bustScale` | bustScale | Handled | — | [motion_plugin.rs:1684](../../crates/crysirror-krkr/src/motion_plugin.rs#L1684) |
| `c.hairScale` | hairScale | Handled | — | [motion_plugin.rs:1684](../../crates/crysirror-krkr/src/motion_plugin.rs#L1684) |
| `c.partsScale` | partsScale | Handled | — | [motion_plugin.rs:1684](../../crates/crysirror-krkr/src/motion_plugin.rs#L1684) |
| `c.stealthMotion` | stealthMotion | Handled | — | [motion_plugin.rs:1710](../../crates/crysirror-krkr/src/motion_plugin.rs#L1710) |

## Registered TJS native APIs / motion_plugin / install_player

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.allplaying` | allplaying | Handled | — | [motion_plugin.rs:808](../../crates/crysirror-krkr/src/motion_plugin.rs#L808) |
| `c.animating` | animating | Handled | — | [motion_plugin.rs:808](../../crates/crysirror-krkr/src/motion_plugin.rs#L808) |
| `c.chara` | chara | Handled | — | [motion_plugin.rs:778](../../crates/crysirror-krkr/src/motion_plugin.rs#L778) |
| `c.colorWeight` | colorWeight | Handled | — | [motion_plugin.rs:842](../../crates/crysirror-krkr/src/motion_plugin.rs#L842) |
| `c.completionType` | completionType | Handled | — | [motion_plugin.rs:842](../../crates/crysirror-krkr/src/motion_plugin.rs#L842) |
| `c.frameLastTime` | frameLastTime | Handled | — | [motion_plugin.rs:842](../../crates/crysirror-krkr/src/motion_plugin.rs#L842) |
| `c.frameLoopTime` | frameLoopTime | Handled | — | [motion_plugin.rs:842](../../crates/crysirror-krkr/src/motion_plugin.rs#L842) |
| `c.frameTickCount` | frameTickCount | Handled | — | [motion_plugin.rs:842](../../crates/crysirror-krkr/src/motion_plugin.rs#L842) |
| `c.getSubImageLayers` | getSubImageLayers | Handled | — | [motion_plugin.rs:1050](../../crates/crysirror-krkr/src/motion_plugin.rs#L1050) |
| `c.lastTime` | lastTime | Handled | — | [motion_plugin.rs:842](../../crates/crysirror-krkr/src/motion_plugin.rs#L842) |
| `c.loopTime` | loopTime | Handled | — | [motion_plugin.rs:842](../../crates/crysirror-krkr/src/motion_plugin.rs#L842) |
| `c.maskMode` | maskMode | Handled | — | [motion_plugin.rs:842](../../crates/crysirror-krkr/src/motion_plugin.rs#L842) |
| `c.motion` | motion | Handled | — | [motion_plugin.rs:778](../../crates/crysirror-krkr/src/motion_plugin.rs#L778) |
| `c.motionKey` | motionKey | Handled | — | [motion_plugin.rs:778](../../crates/crysirror-krkr/src/motion_plugin.rs#L778) |
| `c.onAction` | onAction | Handled | — | [motion_plugin.rs:1038](../../crates/crysirror-krkr/src/motion_plugin.rs#L1038) |
| `c.onGroundCorrection` | onGroundCorrection | Handled | — | [motion_plugin.rs:1038](../../crates/crysirror-krkr/src/motion_plugin.rs#L1038) |
| `c.onSync` | onSync | Handled | — | [motion_plugin.rs:1038](../../crates/crysirror-krkr/src/motion_plugin.rs#L1038) |
| `c.opacity` | opacity | Handled | — | [motion_plugin.rs:842](../../crates/crysirror-krkr/src/motion_plugin.rs#L842) |
| `c.outline` | outline | Handled | — | [motion_plugin.rs:936](../../crates/crysirror-krkr/src/motion_plugin.rs#L936) |
| `c.playing` | playing | Handled | — | [motion_plugin.rs:808](../../crates/crysirror-krkr/src/motion_plugin.rs#L808) |
| `c.queing` | queing | Handled | — | [motion_plugin.rs:928](../../crates/crysirror-krkr/src/motion_plugin.rs#L928) |
| `c.queuing` | queuing | Handled | — | [motion_plugin.rs:928](../../crates/crysirror-krkr/src/motion_plugin.rs#L928) |
| `c.resourceManager` | resourceManager | Handled | — | [motion_plugin.rs:898](../../crates/crysirror-krkr/src/motion_plugin.rs#L898) |
| `c.speed` | speed | Handled | — | [motion_plugin.rs:842](../../crates/crysirror-krkr/src/motion_plugin.rs#L842) |
| `c.tickCount` | tickCount | Handled | — | [motion_plugin.rs:842](../../crates/crysirror-krkr/src/motion_plugin.rs#L842) |
| `c.variableKeys` | variableKeys | Handled | — | [motion_plugin.rs:919](../../crates/crysirror-krkr/src/motion_plugin.rs#L919) |
| `c.varibleKeys` | varibleKeys | Handled | — | [motion_plugin.rs:919](../../crates/crysirror-krkr/src/motion_plugin.rs#L919) |
| `c.visible` | visible | Handled | — | [motion_plugin.rs:842](../../crates/crysirror-krkr/src/motion_plugin.rs#L842) |

## Registered TJS native APIs / msdf_plugin / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `scripts.makeColorTable` | makeColorTable | Handled | — | [msdf_plugin.rs:166](../../crates/crysirror-krkr/src/msdf_plugin.rs#L166) |

## Registered TJS native APIs / multitrack / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `wave.rebindMultiTrackID` | rebindMultiTrackID | Handled | — | [multitrack.rs:453](../../crates/crysirror-krkr/src/multitrack.rs#L453) |
| `wave.setDelayMultiTrackMask` | setDelayMultiTrackMask | Handled | — | [multitrack.rs:415](../../crates/crysirror-krkr/src/multitrack.rs#L415) |
| `wave.setGainQueryCallback_mtbiOPUS` | setGainQueryCallback_mtbiOPUS | Handled | — | [multitrack.rs:474](../../crates/crysirror-krkr/src/multitrack.rs#L474) |
| `wave.setGainQueryCallback_mtbiVORBIS` | setGainQueryCallback_mtbiVORBIS | Handled | — | [multitrack.rs:474](../../crates/crysirror-krkr/src/multitrack.rs#L474) |
| `wave.setMultiTrackMask` | setMultiTrackMask | Handled | — | [multitrack.rs:403](../../crates/crysirror-krkr/src/multitrack.rs#L403) |

## Registered TJS native APIs / native_bitmap / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.height` | height | Handled | — | [native_bitmap.rs:149](../../crates/crysirror-krkr/src/native_bitmap.rs#L149) |
| `c.width` | width | Handled | — | [native_bitmap.rs:149](../../crates/crysirror-krkr/src/native_bitmap.rs#L149) |

## Registered TJS native APIs / native_pad / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.borderStyle` | borderStyle | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.color` | color | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.fileName` | fileName | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.fontBold` | fontBold | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.fontColor` | fontColor | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.fontFace` | fontFace | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.fontHeight` | fontHeight | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.fontItalic` | fontItalic | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.fontSize` | fontSize | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.fontStrikeOut` | fontStrikeOut | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.fontUnderline` | fontUnderline | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.height` | height | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.left` | left | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.opacity` | opacity | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.readOnly` | readOnly | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.showScrollBars` | showScrollBars | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.showStatusBar` | showStatusBar | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.statusText` | statusText | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.text` | text | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.title` | title | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.top` | top | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.visible` | visible | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.width` | width | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |
| `c.wordWrap` | wordWrap | Handled | — | [native_pad.rs:176](../../crates/crysirror-krkr/src/native_pad.rs#L176) |

## Registered TJS native APIs / native_rect / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `class.addOffset` | addOffset | Handled | — | [native_rect.rs:178](../../crates/crysirror-krkr/src/native_rect.rs#L178) |
| `class.clear` | clear | Handled | — | [native_rect.rs:178](../../crates/crysirror-krkr/src/native_rect.rs#L178) |
| `class.clip` | clip | Handled | — | [native_rect.rs:210](../../crates/crysirror-krkr/src/native_rect.rs#L210) |
| `class.equal` | equal | Handled | — | [native_rect.rs:210](../../crates/crysirror-krkr/src/native_rect.rs#L210) |
| `class.included` | included | Handled | — | [native_rect.rs:210](../../crates/crysirror-krkr/src/native_rect.rs#L210) |
| `class.includedPos` | includedPos | Handled | — | [native_rect.rs:159](../../crates/crysirror-krkr/src/native_rect.rs#L159) |
| `class.intersects` | intersects | Handled | — | [native_rect.rs:210](../../crates/crysirror-krkr/src/native_rect.rs#L210) |
| `class.isEmpty` | isEmpty | Handled | — | [native_rect.rs:148](../../crates/crysirror-krkr/src/native_rect.rs#L148) |
| `class.nativeArray` | nativeArray | Handled | — | [native_rect.rs:142](../../crates/crysirror-krkr/src/native_rect.rs#L142) |
| `class.set` | set | Handled | — | [native_rect.rs:178](../../crates/crysirror-krkr/src/native_rect.rs#L178) |
| `class.setOffset` | setOffset | Handled | — | [native_rect.rs:178](../../crates/crysirror-krkr/src/native_rect.rs#L178) |
| `class.setSize` | setSize | Handled | — | [native_rect.rs:178](../../crates/crysirror-krkr/src/native_rect.rs#L178) |
| `class.union` | union | Handled | — | [native_rect.rs:210](../../crates/crysirror-krkr/src/native_rect.rs#L210) |
| `class.{name}` | {name} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [native_rect.rs:112](../../crates/crysirror-krkr/src/native_rect.rs#L112) |

## Registered TJS native APIs / natives / draw_device_members

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.interface` | interface | Handled | Read-only | [natives.rs:1130](../../crates/crysirror-krkr/src/natives.rs#L1130) |

## Registered TJS native APIs / natives / font_properties

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `font.angle` | angle | Handled | — | [natives.rs:1794](../../crates/crysirror-krkr/src/natives.rs#L1794) |
| `font.bold` | bold | Handled | — | [natives.rs:1794](../../crates/crysirror-krkr/src/natives.rs#L1794) |
| `font.face` | face | Handled | — | [natives.rs:1794](../../crates/crysirror-krkr/src/natives.rs#L1794) |
| `font.faceIsFileName` | faceIsFileName | Handled | — | [natives.rs:1794](../../crates/crysirror-krkr/src/natives.rs#L1794) |
| `font.height` | height | Handled | — | [natives.rs:1794](../../crates/crysirror-krkr/src/natives.rs#L1794) |
| `font.italic` | italic | Handled | — | [natives.rs:1794](../../crates/crysirror-krkr/src/natives.rs#L1794) |
| `font.strikeout` | strikeout | Handled | — | [natives.rs:1794](../../crates/crysirror-krkr/src/natives.rs#L1794) |
| `font.underline` | underline | Handled | — | [natives.rs:1794](../../crates/crysirror-krkr/src/natives.rs#L1794) |

## Registered TJS native APIs / natives / install_layer

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `class.attentionLeft` | attentionLeft | Handled | — | [natives.rs:2020](../../crates/crysirror-krkr/src/natives.rs#L2020) |
| `class.attentionTop` | attentionTop | Handled | — | [natives.rs:2020](../../crates/crysirror-krkr/src/natives.rs#L2020) |
| `class.callOnPaint` | callOnPaint | Handled | — | [natives.rs:2020](../../crates/crysirror-krkr/src/natives.rs#L2020) |
| `class.enabled` | enabled | Handled | — | [natives.rs:2020](../../crates/crysirror-krkr/src/natives.rs#L2020) |
| `class.face` | face | Handled | — | [natives.rs:2020](../../crates/crysirror-krkr/src/natives.rs#L2020) |
| `class.focusable` | focusable | Handled | — | [natives.rs:2020](../../crates/crysirror-krkr/src/natives.rs#L2020) |
| `class.font` | font | Handled | Read-only | [natives.rs:1986](../../crates/crysirror-krkr/src/natives.rs#L1986) |
| `class.hitThreshold` | hitThreshold | Handled | — | [natives.rs:2020](../../crates/crysirror-krkr/src/natives.rs#L2020) |
| `class.hitType` | hitType | Handled | — | [natives.rs:2020](../../crates/crysirror-krkr/src/natives.rs#L2020) |
| `class.holdAlpha` | holdAlpha | Handled | — | [natives.rs:2020](../../crates/crysirror-krkr/src/natives.rs#L2020) |
| `class.ignoreHintSensing` | ignoreHintSensing | Handled | — | [natives.rs:2020](../../crates/crysirror-krkr/src/natives.rs#L2020) |
| `class.imeMode` | imeMode | Handled | — | [natives.rs:2020](../../crates/crysirror-krkr/src/natives.rs#L2020) |
| `class.joinFocusChain` | joinFocusChain | Handled | — | [natives.rs:2020](../../crates/crysirror-krkr/src/natives.rs#L2020) |
| `class.neutralColor` | neutralColor | Handled | — | [natives.rs:2020](../../crates/crysirror-krkr/src/natives.rs#L2020) |
| `class.showParentHint` | showParentHint | Handled | — | [natives.rs:2020](../../crates/crysirror-krkr/src/natives.rs#L2020) |
| `class.type` | type | Handled | — | [natives.rs:1989](../../crates/crysirror-krkr/src/natives.rs#L1989) |
| `class.useAttention` | useAttention | Handled | — | [natives.rs:2020](../../crates/crysirror-krkr/src/natives.rs#L2020) |

## Registered TJS native APIs / natives / install_system

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.drawThreadNum` | drawThreadNum | Handled | — | [natives.rs:629](../../crates/crysirror-krkr/src/natives.rs#L629) |
| `h.title` | title | Handled | — | [natives.rs:647](../../crates/crysirror-krkr/src/natives.rs#L647) |

## Registered TJS native APIs / natives / install_window

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `class.HWND` | HWND | Handled | Read-only | [natives.rs:1209](../../crates/crysirror-krkr/src/natives.rs#L1209) |
| `class.borderStyle` | borderStyle | Handled | — | [natives.rs:1444](../../crates/crysirror-krkr/src/natives.rs#L1444) |
| `class.caption` | caption | Handled | — | [natives.rs:1402](../../crates/crysirror-krkr/src/natives.rs#L1402) |
| `class.drawDevice` | drawDevice | Handled | — | [natives.rs:1221](../../crates/crysirror-krkr/src/natives.rs#L1221) |
| `class.focusedLayer` | focusedLayer | Handled | — | [natives.rs:1315](../../crates/crysirror-krkr/src/natives.rs#L1315) |
| `class.fullScreen` | fullScreen | Handled | — | [natives.rs:1418](../../crates/crysirror-krkr/src/natives.rs#L1418) |
| `class.innerSunken` | innerSunken | Handled | — | [natives.rs:1265](../../crates/crysirror-krkr/src/natives.rs#L1265) |
| `class.layerLeft` | layerLeft | Handled | — | [natives.rs:1339](../../crates/crysirror-krkr/src/natives.rs#L1339) |
| `class.layerTop` | layerTop | Handled | — | [natives.rs:1339](../../crates/crysirror-krkr/src/natives.rs#L1339) |
| `class.left` | left | Handled | — | [natives.rs:1388](../../crates/crysirror-krkr/src/natives.rs#L1388) |
| `class.maxHeight` | maxHeight | Handled | — | [natives.rs:1292](../../crates/crysirror-krkr/src/natives.rs#L1292) |
| `class.maxWidth` | maxWidth | Handled | — | [natives.rs:1292](../../crates/crysirror-krkr/src/natives.rs#L1292) |
| `class.minHeight` | minHeight | Handled | — | [natives.rs:1292](../../crates/crysirror-krkr/src/natives.rs#L1292) |
| `class.minWidth` | minWidth | Handled | — | [natives.rs:1292](../../crates/crysirror-krkr/src/natives.rs#L1292) |
| `class.setMaxSize` | setMaxSize | Handled | — | [natives.rs:1307](../../crates/crysirror-krkr/src/natives.rs#L1307) |
| `class.setMinSize` | setMinSize | Handled | — | [natives.rs:1307](../../crates/crysirror-krkr/src/natives.rs#L1307) |
| `class.showScrollBars` | showScrollBars | Handled | — | [natives.rs:1265](../../crates/crysirror-krkr/src/natives.rs#L1265) |
| `class.top` | top | Handled | — | [natives.rs:1388](../../crates/crysirror-krkr/src/natives.rs#L1388) |
| `class.zoomDenom` | zoomDenom | Handled | — | [natives.rs:1364](../../crates/crysirror-krkr/src/natives.rs#L1364) |
| `class.zoomNumer` | zoomNumer | Handled | — | [natives.rs:1364](../../crates/crysirror-krkr/src/natives.rs#L1364) |

## Registered TJS native APIs / natives / methods

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.add` | add | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.addAutoPath` | addAutoPath | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.addContinuousHandler` | addContinuousHandler | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.addFont` | addFont | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.adjustGamma` | adjustGamma | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.affineCopy` | affineCopy | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.assignImages` | assignImages | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.bringToFront` | bringToFront | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.chopStorageExt` | chopStorageExt | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.clipAlphaRect` | clipAlphaRect | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.close` | close | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.colorRect` | colorRect | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.confirm` | confirm | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.convertType` | convertType | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.copyAlphaToProvince` | copyAlphaToProvince | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.copyBottomBlueToTopAlpha` | copyBottomBlueToTopAlpha | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.copyRect` | copyRect | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.copyRightBlueToLeftAlpha` | copyRightBlueToLeftAlpha | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.createAppLock` | createAppLock | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.createUUID` | createUUID | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.doBoxBlur` | doBoxBlur | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.doCompact` | doCompact | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.doGrayScale` | doGrayScale | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.drawText` | drawText | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.eval` | eval | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.evalStorage` | evalStorage | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.exec` | exec | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.execStorage` | execStorage | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.exit` | exit | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.extractStorageExt` | extractStorageExt | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.extractStorageName` | extractStorageName | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.extractStoragePath` | extractStoragePath | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.fillAlpha` | fillAlpha | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.fillByProvince` | fillByProvince | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.fillRect` | fillRect | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.fillToProvince` | fillToProvince | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.finalize` | finalize | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.flipLR` | flipLR | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.flipUD` | flipUD | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.focus` | focus | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.freeImage` | freeImage | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.getArgument` | getArgument | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.getClassNames` | getClassNames | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.getFullPath` | getFullPath | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.getLayerAt` | getLayerAt | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.getLocalName` | getLocalName | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.getMainPixel` | getMainPixel | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.getPlacedPath` | getPlacedPath | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.getProvincePixel` | getProvincePixel | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.getTickCount` | getTickCount | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.getTraceString` | getTraceString | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.hideMouseCursor` | hideMouseCursor | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.inform` | inform | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.isExistentStorage` | isExistentStorage | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.loadDataPack` | loadDataPack | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.loadImages` | loadImages | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.loadProvinceImage` | loadProvinceImage | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onActivate` | onActivate | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onBlur` | onBlur | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onClick` | onClick | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onCloseQuery` | onCloseQuery | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onDeactivate` | onDeactivate | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onDisplayRotate` | onDisplayRotate | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onDoubleClick` | onDoubleClick | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onFileDrop` | onFileDrop | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onFocus` | onFocus | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onHintChanged` | onHintChanged | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onHitTest` | onHitTest | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onKeyDown` | onKeyDown | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onKeyPress` | onKeyPress | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onKeyUp` | onKeyUp | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onMouseDown` | onMouseDown | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onMouseEnter` | onMouseEnter | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onMouseLeave` | onMouseLeave | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onMouseMove` | onMouseMove | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onMouseUp` | onMouseUp | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onMouseWheel` | onMouseWheel | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onMultiTouch` | onMultiTouch | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onNodeDisabled` | onNodeDisabled | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onNodeEnabled` | onNodeEnabled | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onPaint` | onPaint | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onPopupHide` | onPopupHide | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onResize` | onResize | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onTimer` | onTimer | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onTouchDown` | onTouchDown | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onTouchMove` | onTouchMove | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onTouchRotate` | onTouchRotate | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onTouchScaling` | onTouchScaling | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.onTouchUp` | onTouchUp | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.operateAffine` | operateAffine | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.operateRect` | operateRect | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.operateStretch` | operateStretch | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.overwrapRect` | overwrapRect | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.piledCopy` | piledCopy | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.readRegValue` | readRegValue | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.recreate` | recreate | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.registerHotKey` | registerHotKey | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.releaseCapture` | releaseCapture | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.remove` | remove | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.removeAutoPath` | removeAutoPath | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.removeContinuousHandler` | removeContinuousHandler | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.removeMode` | removeMode | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.saveLayerImage` | saveLayerImage | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.searchCD` | searchCD | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.sendToBack` | sendToBack | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.setArgument` | setArgument | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.setCallMissing` | setCallMissing | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.setClip` | setClip | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.setDefaultPath` | setDefaultPath | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.setImagePos` | setImagePos | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.setImageSize` | setImageSize | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.setInnerSize` | setInnerSize | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.setLayerPos` | setLayerPos | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.setMainPixel` | setMainPixel | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.setMaskRegion` | setMaskRegion | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.setMode` | setMode | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.setPos` | setPos | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.setSize` | setSize | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.setSizeToImageSize` | setSizeToImageSize | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.setZoom` | setZoom | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.shellExecute` | shellExecute | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.showModal` | showModal | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.shrinkCopy` | shrinkCopy | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.shrinkCopyFast` | shrinkCopyFast | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.stretchCopy` | stretchCopy | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.terminate` | terminate | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.toActualColor` | toActualColor | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.unregisterHotKey` | unregisterHotKey | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |
| `h.update` | update | Handled | — | [natives.rs:140](../../crates/crysirror-krkr/src/natives.rs#L140) |

## Registered TJS native APIs / natives / properties

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.absolute` | absolute | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.absoluteOrderMode` | absoluteOrderMode | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.appDataPath` | appDataPath | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.capacity` | capacity | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.children` | children | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.clipHeight` | clipHeight | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.clipLeft` | clipLeft | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.clipTop` | clipTop | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.clipWidth` | clipWidth | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.dataPath` | dataPath | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.desktopHeight` | desktopHeight | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.desktopLeft` | desktopLeft | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.desktopTop` | desktopTop | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.desktopWidth` | desktopWidth | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.enabled` | enabled | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.exeName` | exeName | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.exePath` | exePath | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.focused` | focused | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.hasImage` | hasImage | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.height` | height | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.hint` | hint | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.ignoreHintSensing` | ignoreHintSensing | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.imageHeight` | imageHeight | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.imageLeft` | imageLeft | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.imageModified` | imageModified | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.imageTop` | imageTop | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.imageWidth` | imageWidth | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.innerHeight` | innerHeight | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.innerWidth` | innerWidth | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.interval` | interval | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.isPrimary` | isPrimary | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.layerTreeOwnerInterface` | layerTreeOwnerInterface | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.left` | left | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.menu` | menu | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.mode` | mode | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.nodeEnabled` | nodeEnabled | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.nodeVisible` | nodeVisible | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.numChildren` | numChildren | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.opacity` | opacity | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.order` | order | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.osName` | osName | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.parent` | parent | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.personalPath` | personalPath | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.platformName` | platformName | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.primaryLayer` | primaryLayer | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.screenHeight` | screenHeight | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.screenWidth` | screenWidth | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.showParentHint` | showParentHint | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.top` | top | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.versionInformation` | versionInformation | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.versionString` | versionString | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.visible` | visible | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.width` | width | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |
| `h.window` | window | Handled | — | [natives.rs:151](../../crates/crysirror-krkr/src/natives.rs#L151) |

## Registered TJS native APIs / node / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.addChild` | addChild | Handled | — | [node.rs:156](../../crates/crysirror-krkr/src/irrlicht/node.rs#L156) |
| `h.getAbsolutePosition` | getAbsolutePosition | Handled | — | [node.rs:156](../../crates/crysirror-krkr/src/irrlicht/node.rs#L156) |
| `h.getAbsoluteTransformation` | getAbsoluteTransformation | Handled | — | [node.rs:156](../../crates/crysirror-krkr/src/irrlicht/node.rs#L156) |
| `h.getBoundingBox` | getBoundingBox | Handled | — | [node.rs:156](../../crates/crysirror-krkr/src/irrlicht/node.rs#L156) |
| `h.getMaterial` | getMaterial | Handled | — | [node.rs:156](../../crates/crysirror-krkr/src/irrlicht/node.rs#L156) |
| `h.getMaterialCount` | getMaterialCount | Handled | — | [node.rs:156](../../crates/crysirror-krkr/src/irrlicht/node.rs#L156) |
| `h.getRelativeTransformation` | getRelativeTransformation | Handled | — | [node.rs:156](../../crates/crysirror-krkr/src/irrlicht/node.rs#L156) |
| `h.getTransformedBoundingBox` | getTransformedBoundingBox | Handled | — | [node.rs:156](../../crates/crysirror-krkr/src/irrlicht/node.rs#L156) |
| `h.getType` | getType | Handled | — | [node.rs:156](../../crates/crysirror-krkr/src/irrlicht/node.rs#L156) |
| `h.getViewFrustum` | getViewFrustum | Handled | — | [node.rs:109](../../crates/crysirror-krkr/src/irrlicht/node.rs#L109) |
| `h.getViewMatrix` | getViewMatrix | Handled | — | [node.rs:127](../../crates/crysirror-krkr/src/irrlicht/node.rs#L127) |
| `h.isDebugObject` | isDebugObject | Handled | — | [node.rs:156](../../crates/crysirror-krkr/src/irrlicht/node.rs#L156) |
| `h.removeAll` | removeAll | Handled | — | [node.rs:156](../../crates/crysirror-krkr/src/irrlicht/node.rs#L156) |
| `h.removeChild` | removeChild | Handled | — | [node.rs:156](../../crates/crysirror-krkr/src/irrlicht/node.rs#L156) |
| `h.render` | render | Handled | — | [node.rs:156](../../crates/crysirror-krkr/src/irrlicht/node.rs#L156) |
| `h.setMaterialType` | setMaterialType | Handled | — | [node.rs:156](../../crates/crysirror-krkr/src/irrlicht/node.rs#L156) |
| `h.updateAbsolutePosition` | updateAbsolutePosition | Handled | — | [node.rs:156](../../crates/crysirror-krkr/src/irrlicht/node.rs#L156) |

## Registered TJS native APIs / node / material

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `material.fogEnable` | fogEnable | Handled | — | [node.rs:278](../../crates/crysirror-krkr/src/irrlicht/node.rs#L278) |
| `material.gouraudShading` | gouraudShading | Handled | — | [node.rs:278](../../crates/crysirror-krkr/src/irrlicht/node.rs#L278) |
| `material.lighting` | lighting | Handled | — | [node.rs:278](../../crates/crysirror-krkr/src/irrlicht/node.rs#L278) |
| `material.materialType` | materialType | Handled | — | [node.rs:278](../../crates/crysirror-krkr/src/irrlicht/node.rs#L278) |
| `material.wireframe` | wireframe | Handled | — | [node.rs:278](../../crates/crysirror-krkr/src/irrlicht/node.rs#L278) |

## Registered TJS native APIs / offline_plugins / install_draw_device

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `class.finalize` | finalize | Handled | — | [offline_plugins.rs:186](../../crates/crysirror-krkr/src/offline_plugins.rs#L186) |

## Registered TJS native APIs / offline_plugins / install_steam

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `class.achievementsCount` | achievementsCount | Handled | Read-only | [offline_plugins.rs:124](../../crates/crysirror-krkr/src/offline_plugins.rs#L124) |
| `class.clearAchievement` | clearAchievement | Handled | — | [offline_plugins.rs:96](../../crates/crysirror-krkr/src/offline_plugins.rs#L96) |
| `class.cloudEnabled` | cloudEnabled | Handled | — | [offline_plugins.rs:129](../../crates/crysirror-krkr/src/offline_plugins.rs#L129) |
| `class.cloudFileCount` | cloudFileCount | Handled | Read-only | [offline_plugins.rs:124](../../crates/crysirror-krkr/src/offline_plugins.rs#L124) |
| `class.copyCloudFile` | copyCloudFile | Handled | — | [offline_plugins.rs:96](../../crates/crysirror-krkr/src/offline_plugins.rs#L96) |
| `class.deleteCloudFile` | deleteCloudFile | Handled | — | [offline_plugins.rs:96](../../crates/crysirror-krkr/src/offline_plugins.rs#L96) |
| `class.getAchievement` | getAchievement | Handled | — | [offline_plugins.rs:111](../../crates/crysirror-krkr/src/offline_plugins.rs#L111) |
| `class.getCloudFileInfo` | getCloudFileInfo | Handled | — | [offline_plugins.rs:115](../../crates/crysirror-krkr/src/offline_plugins.rs#L115) |
| `class.getCloudQuota` | getCloudQuota | Handled | — | [offline_plugins.rs:113](../../crates/crysirror-krkr/src/offline_plugins.rs#L113) |
| `class.getLanguage` | getLanguage | Handled | — | [offline_plugins.rs:117](../../crates/crysirror-krkr/src/offline_plugins.rs#L117) |
| `class.hookBroadcasting` | hookBroadcasting | Handled | — | [offline_plugins.rs:96](../../crates/crysirror-krkr/src/offline_plugins.rs#L96) |
| `class.hookScreenshots` | hookScreenshots | Handled | — | [offline_plugins.rs:96](../../crates/crysirror-krkr/src/offline_plugins.rs#L96) |
| `class.initializeSteamAPI` | initializeSteamAPI | Handled | — | [offline_plugins.rs:106](../../crates/crysirror-krkr/src/offline_plugins.rs#L106) |
| `class.initialized` | initialized | Handled | Read-only | [offline_plugins.rs:120](../../crates/crysirror-krkr/src/offline_plugins.rs#L120) |
| `class.isBroadcasting` | isBroadcasting | Handled | — | [offline_plugins.rs:96](../../crates/crysirror-krkr/src/offline_plugins.rs#L96) |
| `class.requestInitialize` | requestInitialize | Handled | — | [offline_plugins.rs:96](../../crates/crysirror-krkr/src/offline_plugins.rs#L96) |
| `class.restartAppIfNecessary` | restartAppIfNecessary | Handled | — | [offline_plugins.rs:98](../../crates/crysirror-krkr/src/offline_plugins.rs#L98) |
| `class.setAchievement` | setAchievement | Handled | — | [offline_plugins.rs:96](../../crates/crysirror-krkr/src/offline_plugins.rs#L96) |
| `class.triggerScreenshot` | triggerScreenshot | Handled | — | [offline_plugins.rs:96](../../crates/crysirror-krkr/src/offline_plugins.rs#L96) |
| `class.writeScreenshot` | writeScreenshot | Handled | — | [offline_plugins.rs:96](../../crates/crysirror-krkr/src/offline_plugins.rs#L96) |

## Registered TJS native APIs / offline_plugins / members

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.close_ime` | close_ime | Handled | — | [offline_plugins.rs:43](../../crates/crysirror-krkr/src/offline_plugins.rs#L43) |
| `h.finalize` | finalize | Handled | — | [offline_plugins.rs:45](../../crates/crysirror-krkr/src/offline_plugins.rs#L45) |
| `h.launch_ime` | launch_ime | Handled | — | [offline_plugins.rs:43](../../crates/crysirror-krkr/src/offline_plugins.rs#L43) |
| `h.new_tab` | new_tab | Handled | — | [offline_plugins.rs:43](../../crates/crysirror-krkr/src/offline_plugins.rs#L43) |
| `h.new_window` | new_window | Handled | — | [offline_plugins.rs:43](../../crates/crysirror-krkr/src/offline_plugins.rs#L43) |
| `h.open_store` | open_store | Handled | — | [offline_plugins.rs:43](../../crates/crysirror-krkr/src/offline_plugins.rs#L43) |

## Registered TJS native APIs / offline_plugins / ole_members

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.addEvent` | addEvent | Handled | — | [offline_plugins.rs:266](../../crates/crysirror-krkr/src/offline_plugins.rs#L266) |
| `h.finalize` | finalize | Handled | — | [offline_plugins.rs:288](../../crates/crysirror-krkr/src/offline_plugins.rs#L288) |
| `h.get` | get | Unsupported | Unknown failure : FFFFFFFF | [offline_plugins.rs:257](../../crates/crysirror-krkr/src/offline_plugins.rs#L257) |
| `h.getConstant` | getConstant | Handled | — | [offline_plugins.rs:278](../../crates/crysirror-krkr/src/offline_plugins.rs#L278) |
| `h.height` | height | Handled | — | [offline_plugins.rs:307](../../crates/crysirror-krkr/src/offline_plugins.rs#L307) |
| `h.invoke` | invoke | Unsupported | Unknown failure : FFFFFFFF | [offline_plugins.rs:257](../../crates/crysirror-krkr/src/offline_plugins.rs#L257) |
| `h.isValidWindow` | isValidWindow | Handled | Read-only | [offline_plugins.rs:323](../../crates/crysirror-krkr/src/offline_plugins.rs#L323) |
| `h.left` | left | Handled | — | [offline_plugins.rs:307](../../crates/crysirror-krkr/src/offline_plugins.rs#L307) |
| `h.missing` | missing | Handled | — | [offline_plugins.rs:262](../../crates/crysirror-krkr/src/offline_plugins.rs#L262) |
| `h.set` | set | Unsupported | Unknown failure : FFFFFFFF | [offline_plugins.rs:257](../../crates/crysirror-krkr/src/offline_plugins.rs#L257) |
| `h.setExternalUI` | setExternalUI | Handled | — | [offline_plugins.rs:292](../../crates/crysirror-krkr/src/offline_plugins.rs#L292) |
| `h.setPos` | setPos | Handled | — | [offline_plugins.rs:297](../../crates/crysirror-krkr/src/offline_plugins.rs#L297) |
| `h.setSize` | setSize | Handled | — | [offline_plugins.rs:297](../../crates/crysirror-krkr/src/offline_plugins.rs#L297) |
| `h.top` | top | Handled | — | [offline_plugins.rs:307](../../crates/crysirror-krkr/src/offline_plugins.rs#L307) |
| `h.visible` | visible | Handled | — | [offline_plugins.rs:322](../../crates/crysirror-krkr/src/offline_plugins.rs#L322) |
| `h.width` | width | Handled | — | [offline_plugins.rs:307](../../crates/crysirror-krkr/src/offline_plugins.rs#L307) |

## Registered TJS native APIs / ole / bind

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.get` | get | Handled | — | [ole.rs:243](../../crates/crysirror-krkr/src/ole.rs#L243) |
| `h.getConstant` | getConstant | Handled | — | [ole.rs:226](../../crates/crysirror-krkr/src/ole.rs#L226) |
| `h.invoke` | invoke | Handled | — | [ole.rs:243](../../crates/crysirror-krkr/src/ole.rs#L243) |
| `h.set` | set | Handled | — | [ole.rs:243](../../crates/crysirror-krkr/src/ole.rs#L243) |
| `h.{name}` | {name} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [ole.rs:204](../../crates/crysirror-krkr/src/ole.rs#L204) |

## Registered TJS native APIs / ole / collection

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.Item` | Item | Handled | — | [ole.rs:597](../../crates/crysirror-krkr/src/ole.rs#L597) |

## Registered TJS native APIs / ole / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `scripts.createActiveXClass` | createActiveXClass | Handled | — | [ole.rs:76](../../crates/crysirror-krkr/src/ole.rs#L76) |
| `scripts.createOleClass` | createOleClass | Handled | — | [ole.rs:76](../../crates/crysirror-krkr/src/ole.rs#L76) |

## Registered TJS native APIs / ole / instance_property

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.{name}` | {name} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [ole.rs:27](../../crates/crysirror-krkr/src/ole.rs#L27) |

## Registered TJS native APIs / operations / attach

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.adaptiveThreshold` | adaptiveThreshold | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.addNoise` | addNoise | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.border` | border | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.channel` | channel | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.charcoal` | charcoal | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.chop` | chop | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.compare` | compare | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.cycleColormap` | cycleColormap | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.despeckle` | despeckle | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.edge` | edge | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.emboss` | emboss | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.enhance` | enhance | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.erase` | erase | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.extent` | extent | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.floodFillOpacity` | floodFillOpacity | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.fontTypeMetrics` | fontTypeMetrics | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.gaussianBlur` | gaussianBlur | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.getAttribute` | getAttribute | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.getChromaBluePrimary` | getChromaBluePrimary | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.getChromaGreenPrimary` | getChromaGreenPrimary | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.getChromaRedPrimary` | getChromaRedPrimary | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.getChromaWhitePoint` | getChromaWhitePoint | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.getColorMap` | getColorMap | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.getDefineSet` | getDefineSet | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.getDefineValue` | getDefineValue | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.getGamma` | getGamma | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.getPixelColor` | getPixelColor | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.implode` | implode | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.level` | level | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.levelChannel` | levelChannel | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.magnify` | magnify | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.map` | map | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.matteFloodfill` | matteFloodfill | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.medianFilter` | medianFilter | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.minify` | minify | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.modulate` | modulate | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.oilPaint` | oilPaint | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.opaque` | opaque | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.quantize` | quantize | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.raise` | raise | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.segment` | segment | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.setAttribute` | setAttribute | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.setChromaBluePrimary` | setChromaBluePrimary | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.setChromaGreenPrimary` | setChromaGreenPrimary | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.setChromaRedPrimary` | setChromaRedPrimary | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.setChromaWhitePoint` | setChromaWhitePoint | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.setColorMap` | setColorMap | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.setDefineSet` | setDefineSet | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.setDefineValue` | setDefineValue | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.setGamma1` | setGamma1 | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.setGamma3` | setGamma3 | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.setPixelColor` | setPixelColor | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.shade` | shade | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.shave` | shave | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.shear` | shear | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.sigmoidalContrast` | sigmoidalContrast | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.signature` | signature | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.spread` | spread | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.stegano` | stegano | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.stereo` | stereo | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.swirl` | swirl | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.texture` | texture | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.transformOrigin` | transformOrigin | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.transformReset` | transformReset | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.transformRotation` | transformRotation | Handled | — | [operations.rs:115](../../crates/crysirror-krkr/src/magick/operations.rs#L115) |
| `h.transformScale` | transformScale | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.transformSkewX` | transformSkewX | Handled | — | [operations.rs:115](../../crates/crysirror-krkr/src/magick/operations.rs#L115) |
| `h.transformSkewY` | transformSkewY | Handled | — | [operations.rs:115](../../crates/crysirror-krkr/src/magick/operations.rs#L115) |
| `h.transparent` | transparent | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.unsharpmask` | unsharpmask | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |
| `h.wave` | wave | Handled | — | [operations.rs:205](../../crates/crysirror-krkr/src/magick/operations.rs#L205) |

## Registered TJS native APIs / packinone / install_data_pack

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `target.loadDataPack` | loadDataPack | Handled | — | [packinone.rs:126](../../crates/crysirror-krkr/src/plugin_ports/packinone.rs#L126) |
| `target.makeDataPackDigest` | makeDataPackDigest | Handled | — | [packinone.rs:124](../../crates/crysirror-krkr/src/plugin_ports/packinone.rs#L124) |
| `target.makeDataPackThumb` | makeDataPackThumb | Handled | — | [packinone.rs:123](../../crates/crysirror-krkr/src/plugin_ports/packinone.rs#L123) |
| `target.saveDataPack` | saveDataPack | Handled | — | [packinone.rs:122](../../crates/crysirror-krkr/src/plugin_ports/packinone.rs#L122) |

## Registered TJS native APIs / packinone / install_storages_octet

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `storages.loadOctet` | loadOctet | Handled | — | [packinone.rs:56](../../crates/crysirror-krkr/src/plugin_ports/packinone.rs#L56) |
| `storages.saveOctet` | saveOctet | Handled | — | [packinone.rs:55](../../crates/crysirror-krkr/src/plugin_ports/packinone.rs#L55) |

## Registered TJS native APIs / particles / register

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `m.addParticleSystemSceneNode` | addParticleSystemSceneNode | Handled | — | [particles.rs:75](../../crates/crysirror-krkr/src/irrlicht/particles.rs#L75) |

## Registered TJS native APIs / passes / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `d.clearZBuffer` | clearZBuffer | Handled | — | [passes.rs:162](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L162) |
| `d.createAttributesFromMaterial` | createAttributesFromMaterial | Handled | — | [passes.rs:162](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L162) |
| `d.drawStencilShadow` | drawStencilShadow | Handled | — | [passes.rs:162](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L162) |
| `d.drawStencilShadowVolume` | drawStencilShadowVolume | Handled | — | [passes.rs:162](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L162) |
| `d.fillMaterialStructureFromAttributes` | fillMaterialStructureFromAttributes | Handled | — | [passes.rs:162](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L162) |
| `d.getFPS` | getFPS | Handled | — | [passes.rs:162](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L162) |
| `d.getMeshManipulator` | getMeshManipulator | Handled | — | [passes.rs:162](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L162) |
| `d.getPrimitiveCountDrawn` | getPrimitiveCountDrawn | Handled | — | [passes.rs:162](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L162) |
| `d.getTextureCreationFlag` | getTextureCreationFlag | Handled | — | [passes.rs:162](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L162) |
| `d.setMaterialRendererName` | setMaterialRendererName | Handled | — | [passes.rs:162](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L162) |
| `d.setTextureCreationFlag` | setTextureCreationFlag | Handled | — | [passes.rs:162](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L162) |

## Registered TJS native APIs / passes / shadow

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `b.setMeshToRenderFrom` | setMeshToRenderFrom | Handled | — | [passes.rs:74](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L74) |
| `h.addShadowVolumeSceneNode` | addShadowVolumeSceneNode | Handled | — | [passes.rs:52](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L52) |

## Registered TJS native APIs / plugins / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `global.CanLoadPlugin` | CanLoadPlugin | Handled | — | [plugins.rs:308](../../crates/crysirror-krkr/src/plugins.rs#L308) |

## Registered TJS native APIs / pocket / construct

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.drawGPU` | drawGPU | Handled | — | [pocket.rs:237](../../crates/crysirror-krkr/src/pocket.rs#L237) |
| `h.gpuItems` | gpuItems | Handled | — | [pocket.rs:181](../../crates/crysirror-krkr/src/pocket.rs#L181) |
| `h.gpuRecord` | gpuRecord | Handled | — | [pocket.rs:215](../../crates/crysirror-krkr/src/pocket.rs#L215) |
| `h.gpuSkipped` | gpuSkipped | Handled | — | [pocket.rs:181](../../crates/crysirror-krkr/src/pocket.rs#L181) |
| `h.gpuVertices` | gpuVertices | Handled | — | [pocket.rs:181](../../crates/crysirror-krkr/src/pocket.rs#L181) |
| `h.height` | height | Handled | — | [pocket.rs:181](../../crates/crysirror-krkr/src/pocket.rs#L181) |
| `h.isGpuAvailable` | isGpuAvailable | Handled | — | [pocket.rs:237](../../crates/crysirror-krkr/src/pocket.rs#L237) |
| `h.post` | post | Handled | — | [pocket.rs:237](../../crates/crysirror-krkr/src/pocket.rs#L237) |
| `h.receive` | receive | Handled | — | [pocket.rs:237](../../crates/crysirror-krkr/src/pocket.rs#L237) |
| `h.setPointer` | setPointer | Handled | — | [pocket.rs:237](../../crates/crysirror-krkr/src/pocket.rs#L237) |
| `h.tick` | tick | Handled | — | [pocket.rs:237](../../crates/crysirror-krkr/src/pocket.rs#L237) |
| `h.transparent` | transparent | Handled | — | [pocket.rs:197](../../crates/crysirror-krkr/src/pocket.rs#L197) |
| `h.width` | width | Handled | — | [pocket.rs:181](../../crates/crysirror-krkr/src/pocket.rs#L181) |

## Registered TJS native APIs / pocket / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.isGpuAvailable` | isGpuAvailable | Handled | — | [pocket.rs:278](../../crates/crysirror-krkr/src/pocket.rs#L278) |

## Registered TJS native APIs / pointer / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.cursor` | cursor | Handled | — | [pointer.rs:66](../../crates/crysirror-krkr/src/pointer.rs#L66) |
| `c.cursorX` | cursorX | Handled | — | [pointer.rs:116](../../crates/crysirror-krkr/src/pointer.rs#L116) |
| `c.cursorY` | cursorY | Handled | — | [pointer.rs:116](../../crates/crysirror-krkr/src/pointer.rs#L116) |

## Registered TJS native APIs / profiles / attach

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.exifProfile` | exifProfile | Handled | — | [profiles.rs:105](../../crates/crysirror-krkr/src/magick/profiles.rs#L105) |
| `h.getProfile` | getProfile | Handled | — | [profiles.rs:112](../../crates/crysirror-krkr/src/magick/profiles.rs#L112) |
| `h.iccColorProfile` | iccColorProfile | Handled | — | [profiles.rs:105](../../crates/crysirror-krkr/src/magick/profiles.rs#L105) |
| `h.iptcProfile` | iptcProfile | Handled | — | [profiles.rs:105](../../crates/crysirror-krkr/src/magick/profiles.rs#L105) |
| `h.setProfile` | setProfile | Handled | — | [profiles.rs:116](../../crates/crysirror-krkr/src/magick/profiles.rs#L116) |

## Registered TJS native APIs / profiles / blob

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.length` | length | Handled | — | [profiles.rs:10](../../crates/crysirror-krkr/src/magick/profiles.rs#L10) |

## Registered TJS native APIs / progress / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `class.doProgress` | doProgress | Handled | — | [progress.rs:192](../../crates/crysirror-krkr/src/progress.rs#L192) |
| `class.endProgress` | endProgress | Handled | — | [progress.rs:193](../../crates/crysirror-krkr/src/progress.rs#L193) |
| `class.startProgress` | startProgress | Handled | — | [progress.rs:191](../../crates/crysirror-krkr/src/progress.rs#L191) |

## Registered TJS native APIs / progress / install_dialog

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `handle.closeProgress` | closeProgress | Handled | — | [progress.rs:238](../../crates/crysirror-krkr/src/progress.rs#L238) |
| `handle.openProgress` | openProgress | Handled | — | [progress.rs:206](../../crates/crysirror-krkr/src/progress.rs#L206) |
| `handle.progress` | progress | Handled | — | [progress.rs:244](../../crates/crysirror-krkr/src/progress.rs#L244) |
| `handle.progressCanceled` | progressCanceled | Handled | — | [progress.rs:244](../../crates/crysirror-krkr/src/progress.rs#L244) |
| `handle.progressValue` | progressValue | Handled | — | [progress.rs:244](../../crates/crysirror-krkr/src/progress.rs#L244) |

## Registered TJS native APIs / protect_plugin / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `storages.archiveUniqueKey` | archiveUniqueKey | Handled | — | [protect_plugin.rs:196](../../crates/crysirror-krkr/src/protect_plugin.rs#L196) |

## Registered TJS native APIs / psbfile_plugin / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.root` | root | Handled | — | [psbfile_plugin.rs:133](../../crates/crysirror-krkr/src/psbfile_plugin.rs#L133) |

## Registered TJS native APIs / psd_plugin / members

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.channels` | channels | Handled | Read-only | [psd_plugin.rs:488](../../crates/crysirror-krkr/src/psd_plugin.rs#L488) |
| `h.clearStorageCache` | clearStorageCache | Handled | — | [psd_plugin.rs:472](../../crates/crysirror-krkr/src/psd_plugin.rs#L472) |
| `h.color_mode` | color_mode | Handled | Read-only | [psd_plugin.rs:488](../../crates/crysirror-krkr/src/psd_plugin.rs#L488) |
| `h.depth` | depth | Handled | Read-only | [psd_plugin.rs:488](../../crates/crysirror-krkr/src/psd_plugin.rs#L488) |
| `h.getBlend` | getBlend | Handled | — | [psd_plugin.rs:522](../../crates/crysirror-krkr/src/psd_plugin.rs#L522) |
| `h.getGuides` | getGuides | Handled | — | [psd_plugin.rs:547](../../crates/crysirror-krkr/src/psd_plugin.rs#L547) |
| `h.getLayerComp` | getLayerComp | Handled | — | [psd_plugin.rs:597](../../crates/crysirror-krkr/src/psd_plugin.rs#L597) |
| `h.getLayerData` | getLayerData | Handled | — | [psd_plugin.rs:513](../../crates/crysirror-krkr/src/psd_plugin.rs#L513) |
| `h.getLayerDataMask` | getLayerDataMask | Handled | — | [psd_plugin.rs:519](../../crates/crysirror-krkr/src/psd_plugin.rs#L519) |
| `h.getLayerDataRaw` | getLayerDataRaw | Handled | — | [psd_plugin.rs:516](../../crates/crysirror-krkr/src/psd_plugin.rs#L516) |
| `h.getLayerInfo` | getLayerInfo | Handled | — | [psd_plugin.rs:508](../../crates/crysirror-krkr/src/psd_plugin.rs#L508) |
| `h.getLayerName` | getLayerName | Handled | — | [psd_plugin.rs:503](../../crates/crysirror-krkr/src/psd_plugin.rs#L503) |
| `h.getLayerType` | getLayerType | Handled | — | [psd_plugin.rs:498](../../crates/crysirror-krkr/src/psd_plugin.rs#L498) |
| `h.getSlices` | getSlices | Handled | — | [psd_plugin.rs:560](../../crates/crysirror-krkr/src/psd_plugin.rs#L560) |
| `h.height` | height | Handled | Read-only | [psd_plugin.rs:488](../../crates/crysirror-krkr/src/psd_plugin.rs#L488) |
| `h.layer_count` | layer_count | Handled | Read-only | [psd_plugin.rs:488](../../crates/crysirror-krkr/src/psd_plugin.rs#L488) |
| `h.load` | load | Handled | — | [psd_plugin.rs:453](../../crates/crysirror-krkr/src/psd_plugin.rs#L453) |
| `h.width` | width | Handled | Read-only | [psd_plugin.rs:488](../../crates/crysirror-krkr/src/psd_plugin.rs#L488) |

## Registered TJS native APIs / query / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.findMotion` | findMotion | Handled | — | [query.rs:448](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L448) |
| `c.findSource` | findSource | Handled | — | [query.rs:476](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L476) |
| `c.getCommandList` | getCommandList | Handled | — | [query.rs:476](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L476) |
| `c.getLayerGetter` | getLayerGetter | Handled | — | [query.rs:476](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L476) |
| `c.getLayerGetterList` | getLayerGetterList | Handled | — | [query.rs:476](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L476) |
| `c.getLayerMotion` | getLayerMotion | Handled | — | [query.rs:476](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L476) |
| `c.getLayerNames` | getLayerNames | Handled | — | [query.rs:476](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L476) |
| `c.getLayerSetter` | getLayerSetter | Handled | — | [query.rs:476](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L476) |
| `c.isExistMotion` | isExistMotion | Handled | — | [query.rs:448](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L448) |
| `c.modifyRoot` | modifyRoot | Handled | — | [query.rs:425](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L425) |
| `c.project` | project | Handled | — | [query.rs:412](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L412) |
| `c.releaseSyncWait` | releaseSyncWait | Handled | — | [query.rs:434](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L434) |
| `c.syncActive` | syncActive | Handled | — | [query.rs:388](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L388) |
| `c.syncWaiting` | syncWaiting | Handled | — | [query.rs:388](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L388) |
| `c.unloadUnusedTextures` | unloadUnusedTextures | Handled | — | [query.rs:443](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L443) |

## Registered TJS native APIs / query / setter

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.angleDeg` | angleDeg | Handled | — | [query.rs:331](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L331) |
| `h.angleRad` | angleRad | Handled | — | [query.rs:331](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L331) |
| `h.branchVisible` | branchVisible | Handled | — | [query.rs:331](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L331) |
| `h.flipX` | flipX | Handled | — | [query.rs:331](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L331) |
| `h.flipY` | flipY | Handled | — | [query.rs:331](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L331) |
| `h.left` | left | Handled | — | [query.rs:331](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L331) |
| `h.opacity` | opacity | Handled | — | [query.rs:331](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L331) |
| `h.setCoord` | setCoord | Handled | — | [query.rs:369](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L369) |
| `h.setFlip` | setFlip | Handled | — | [query.rs:369](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L369) |
| `h.setSlant` | setSlant | Handled | — | [query.rs:369](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L369) |
| `h.setZoom` | setZoom | Handled | — | [query.rs:369](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L369) |
| `h.slantX` | slantX | Handled | — | [query.rs:331](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L331) |
| `h.slantY` | slantY | Handled | — | [query.rs:331](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L331) |
| `h.top` | top | Handled | — | [query.rs:331](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L331) |
| `h.visible` | visible | Handled | — | [query.rs:331](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L331) |
| `h.x` | x | Handled | — | [query.rs:331](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L331) |
| `h.y` | y | Handled | — | [query.rs:331](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L331) |
| `h.zoomX` | zoomX | Handled | — | [query.rs:331](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L331) |
| `h.zoomY` | zoomY | Handled | — | [query.rs:331](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L331) |

## Registered TJS native APIs / record / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `layer.getRecordImage` | getRecordImage | Handled | — | [record.rs:65](../../crates/crysirror-krkr/src/draw_plugin/record.rs#L65) |

## Registered TJS native APIs / record_plugins / members

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.secondPerKey` | secondPerKey | Handled | — | [record_plugins.rs:409](../../crates/crysirror-krkr/src/record_plugins.rs#L409) |
| `h.videoHeight` | videoHeight | Handled | — | [record_plugins.rs:409](../../crates/crysirror-krkr/src/record_plugins.rs#L409) |
| `h.videoQuality` | videoQuality | Handled | — | [record_plugins.rs:409](../../crates/crysirror-krkr/src/record_plugins.rs#L409) |
| `h.videoTimeRate` | videoTimeRate | Handled | — | [record_plugins.rs:409](../../crates/crysirror-krkr/src/record_plugins.rs#L409) |
| `h.videoTimeScale` | videoTimeScale | Handled | — | [record_plugins.rs:409](../../crates/crysirror-krkr/src/record_plugins.rs#L409) |
| `h.videoWidth` | videoWidth | Handled | — | [record_plugins.rs:409](../../crates/crysirror-krkr/src/record_plugins.rs#L409) |

## Registered TJS native APIs / regex_plugin / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `global.RegExp` | RegExp | Handled | — | [regex_plugin.rs:181](../../crates/crysirror-krkr/src/regex_plugin.rs#L181) |
| `h._compile` | _compile | Handled | — | [regex_plugin.rs:207](../../crates/crysirror-krkr/src/regex_plugin.rs#L207) |
| `h.compile` | compile | Handled | — | [regex_plugin.rs:207](../../crates/crysirror-krkr/src/regex_plugin.rs#L207) |
| `h.exec` | exec | Handled | — | [regex_plugin.rs:230](../../crates/crysirror-krkr/src/regex_plugin.rs#L230) |
| `h.index` | index | Handled | — | [regex_plugin.rs:199](../../crates/crysirror-krkr/src/regex_plugin.rs#L199) |
| `h.input` | input | Handled | — | [regex_plugin.rs:199](../../crates/crysirror-krkr/src/regex_plugin.rs#L199) |
| `h.lastIndex` | lastIndex | Handled | — | [regex_plugin.rs:199](../../crates/crysirror-krkr/src/regex_plugin.rs#L199) |
| `h.lastMatch` | lastMatch | Handled | — | [regex_plugin.rs:199](../../crates/crysirror-krkr/src/regex_plugin.rs#L199) |
| `h.lastParen` | lastParen | Handled | — | [regex_plugin.rs:199](../../crates/crysirror-krkr/src/regex_plugin.rs#L199) |
| `h.leftContext` | leftContext | Handled | — | [regex_plugin.rs:199](../../crates/crysirror-krkr/src/regex_plugin.rs#L199) |
| `h.match` | match | Handled | — | [regex_plugin.rs:230](../../crates/crysirror-krkr/src/regex_plugin.rs#L230) |
| `h.matches` | matches | Handled | — | [regex_plugin.rs:199](../../crates/crysirror-krkr/src/regex_plugin.rs#L199) |
| `h.replace` | replace | Handled | — | [regex_plugin.rs:230](../../crates/crysirror-krkr/src/regex_plugin.rs#L230) |
| `h.rightContext` | rightContext | Handled | — | [regex_plugin.rs:199](../../crates/crysirror-krkr/src/regex_plugin.rs#L199) |
| `h.split` | split | Handled | — | [regex_plugin.rs:230](../../crates/crysirror-krkr/src/regex_plugin.rs#L230) |
| `h.test` | test | Handled | — | [regex_plugin.rs:230](../../crates/crysirror-krkr/src/regex_plugin.rs#L230) |

## Registered TJS native APIs / regexp / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.index` | index | Handled | Read-only | [regexp.rs:26](../../crates/crysirror-tjs2/src/runtime/builtins/regexp.rs#L26) |
| `h.input` | input | Handled | Read-only | [regexp.rs:26](../../crates/crysirror-tjs2/src/runtime/builtins/regexp.rs#L26) |
| `h.lastIndex` | lastIndex | Handled | Read-only | [regexp.rs:26](../../crates/crysirror-tjs2/src/runtime/builtins/regexp.rs#L26) |
| `h.lastMatch` | lastMatch | Handled | Read-only | [regexp.rs:26](../../crates/crysirror-tjs2/src/runtime/builtins/regexp.rs#L26) |
| `h.lastParen` | lastParen | Handled | Read-only | [regexp.rs:26](../../crates/crysirror-tjs2/src/runtime/builtins/regexp.rs#L26) |
| `h.leftContext` | leftContext | Handled | Read-only | [regexp.rs:26](../../crates/crysirror-tjs2/src/runtime/builtins/regexp.rs#L26) |
| `h.replace` | replace | Handled | — | [regexp.rs:45](../../crates/crysirror-tjs2/src/runtime/builtins/regexp.rs#L45) |
| `h.split` | split | Handled | — | [regexp.rs:34](../../crates/crysirror-tjs2/src/runtime/builtins/regexp.rs#L34) |
| `h.start` | start | Handled | — | [regexp.rs:8](../../crates/crysirror-tjs2/src/runtime/builtins/regexp.rs#L8) |

## Registered TJS native APIs / resource_rw / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.{op}` | {op} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [resource_rw.rs:393](../../crates/crysirror-krkr/src/resource_rw.rs#L393) |

## Registered TJS native APIs / resources / install_texture

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.stretchType` | stretchType | Handled | — | [resources.rs:441](../../crates/crysirror-krkr/src/gpu_canvas/resources.rs#L441) |
| `c.wrapModeHorizontal` | wrapModeHorizontal | Handled | — | [resources.rs:441](../../crates/crysirror-krkr/src/gpu_canvas/resources.rs#L441) |
| `c.wrapModeVertical` | wrapModeVertical | Handled | — | [resources.rs:441](../../crates/crysirror-krkr/src/gpu_canvas/resources.rs#L441) |

## Registered TJS native APIs / resources / install_vertex_binder

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.componentCount` | componentCount | Handled | — | [resources.rs:954](../../crates/crysirror-krkr/src/gpu_canvas/resources.rs#L954) |
| `c.normalize` | normalize | Handled | — | [resources.rs:954](../../crates/crysirror-krkr/src/gpu_canvas/resources.rs#L954) |
| `c.offset` | offset | Handled | — | [resources.rs:954](../../crates/crysirror-krkr/src/gpu_canvas/resources.rs#L954) |
| `c.stride` | stride | Handled | — | [resources.rs:954](../../crates/crysirror-krkr/src/gpu_canvas/resources.rs#L954) |

## Registered TJS native APIs / resources / shader_ctor

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.{&name}` | {&name} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [resources.rs:648](../../crates/crysirror-krkr/src/gpu_canvas/resources.rs#L648) |

## Registered TJS native APIs / richtext_plugin / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `rich.registerCollection` | registerCollection | Handled | — | [richtext_plugin.rs:1319](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1319) |
| `rich.registerFont` | registerFont | Handled | — | [richtext_plugin.rs:1313](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1313) |
| `rich.registerLocale` | registerLocale | Handled | — | [richtext_plugin.rs:1328](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1328) |
| `rich.registerVariableFont` | registerVariableFont | Handled | — | [richtext_plugin.rs:1314](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1314) |
| `rich.unregisterCollection` | unregisterCollection | Handled | — | [richtext_plugin.rs:1324](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1324) |
| `rich.unregisterFont` | unregisterFont | Handled | — | [richtext_plugin.rs:1315](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1315) |

## Registered TJS native APIs / richtext_plugin / setup

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.{k}` | {k} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [richtext_plugin.rs:266](../../crates/crysirror-krkr/src/richtext_plugin.rs#L266) |
| `h.{op}` | {op} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [richtext_plugin.rs:260](../../crates/crysirror-krkr/src/richtext_plugin.rs#L260) |

## Registered TJS native APIs / save_struct / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `class.saveStruct` | saveStruct | Handled | — | [save_struct.rs:18](../../crates/crysirror-krkr/src/save_struct.rs#L18) |

## Registered TJS native APIs / scene_io / register

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `m.createMeshWriter` | createMeshWriter | Handled | — | [scene_io.rs:277](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L277) |
| `m.loadScene` | loadScene | Handled | — | [scene_io.rs:238](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L238) |
| `m.loadSceneFile` | loadSceneFile | Handled | — | [scene_io.rs:238](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L238) |
| `m.saveScene` | saveScene | Handled | — | [scene_io.rs:238](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L238) |
| `m.saveSceneFile` | saveSceneFile | Handled | — | [scene_io.rs:238](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L238) |
| `w.getType` | getType | Handled | — | [scene_io.rs:284](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L284) |
| `w.writeMesh` | writeMesh | Handled | — | [scene_io.rs:285](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L285) |

## Registered TJS native APIs / script_plugins / install_missing

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.__js_missing` | __js_missing | Handled | — | [script_plugins.rs:282](../../crates/crysirror-krkr/src/script_plugins.rs#L282) |

## Registered TJS native APIs / script_plugins / javascript

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `scripts.enableDebugJS` | enableDebugJS | Empty handler | Compatibility call returns void. Boa has no V8 debug agent. | [script_plugins.rs:439](../../crates/crysirror-krkr/src/script_plugins.rs#L439) |
| `scripts.execJS` | execJS | Handled | — | [script_plugins.rs:442](../../crates/crysirror-krkr/src/script_plugins.rs#L442) |
| `scripts.execStorageJS` | execStorageJS | Handled | — | [script_plugins.rs:442](../../crates/crysirror-krkr/src/script_plugins.rs#L442) |
| `scripts.processDebugJS` | processDebugJS | Empty handler | Compatibility call returns void. Boa has no V8 debug agent. | [script_plugins.rs:439](../../crates/crysirror-krkr/src/script_plugins.rs#L439) |

## Registered TJS native APIs / script_plugins / squirrel

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `scripts.callSQ` | callSQ | Handled | — | [script_plugins.rs:243](../../crates/crysirror-krkr/src/script_plugins.rs#L243) |
| `scripts.execSQ` | execSQ | Handled | — | [script_plugins.rs:243](../../crates/crysirror-krkr/src/script_plugins.rs#L243) |
| `scripts.execStorageSQ` | execStorageSQ | Handled | — | [script_plugins.rs:243](../../crates/crysirror-krkr/src/script_plugins.rs#L243) |
| `scripts.loadSQ` | loadSQ | Handled | — | [script_plugins.rs:243](../../crates/crysirror-krkr/src/script_plugins.rs#L243) |
| `scripts.loadStorageSQ` | loadStorageSQ | Handled | — | [script_plugins.rs:243](../../crates/crysirror-krkr/src/script_plugins.rs#L243) |

## Registered TJS native APIs / scripts_ex / install_scripts_ex

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `scripts.clone` | clone | Handled | — | [scripts_ex.rs:171](../../crates/crysirror-krkr/src/plugin_ports/scripts_ex.rs#L171) |
| `scripts.equalStruct` | equalStruct | Handled | — | [scripts_ex.rs:171](../../crates/crysirror-krkr/src/plugin_ports/scripts_ex.rs#L171) |
| `scripts.equalStructNumericLoose` | equalStructNumericLoose | Handled | — | [scripts_ex.rs:171](../../crates/crysirror-krkr/src/plugin_ports/scripts_ex.rs#L171) |
| `scripts.foreach` | foreach | Handled | — | [scripts_ex.rs:197](../../crates/crysirror-krkr/src/plugin_ports/scripts_ex.rs#L197) |
| `scripts.getMD5HashString` | getMD5HashString | Handled | — | [scripts_ex.rs:171](../../crates/crysirror-krkr/src/plugin_ports/scripts_ex.rs#L171) |
| `scripts.getObjectContext` | getObjectContext | Handled | — | [scripts_ex.rs:171](../../crates/crysirror-krkr/src/plugin_ports/scripts_ex.rs#L171) |
| `scripts.getObjectCount` | getObjectCount | Handled | — | [scripts_ex.rs:171](../../crates/crysirror-krkr/src/plugin_ports/scripts_ex.rs#L171) |
| `scripts.getObjectKeys` | getObjectKeys | Handled | — | [scripts_ex.rs:171](../../crates/crysirror-krkr/src/plugin_ports/scripts_ex.rs#L171) |
| `scripts.isNullContext` | isNullContext | Handled | — | [scripts_ex.rs:171](../../crates/crysirror-krkr/src/plugin_ports/scripts_ex.rs#L171) |
| `scripts.propGet` | propGet | Handled | — | [scripts_ex.rs:171](../../crates/crysirror-krkr/src/plugin_ports/scripts_ex.rs#L171) |
| `scripts.propSet` | propSet | Handled | — | [scripts_ex.rs:171](../../crates/crysirror-krkr/src/plugin_ports/scripts_ex.rs#L171) |
| `scripts.rehash` | rehash | Handled | — | [scripts_ex.rs:171](../../crates/crysirror-krkr/src/plugin_ports/scripts_ex.rs#L171) |
| `scripts.safeEvalStorage` | safeEvalStorage | Handled | — | [scripts_ex.rs:171](../../crates/crysirror-krkr/src/plugin_ports/scripts_ex.rs#L171) |

## Registered TJS native APIs / services / dummy

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `n.getRelativeTransformationMatrix` | getRelativeTransformationMatrix | Handled | — | [services.rs:51](../../crates/crysirror-krkr/src/irrlicht/services.rs#L51) |

## Registered TJS native APIs / services / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `m.addBillboardTextSceneNode` | addBillboardTextSceneNode | Handled | — | [services.rs:179](../../crates/crysirror-krkr/src/irrlicht/services.rs#L179) |
| `m.addQuake3SceneNode` | addQuake3SceneNode | Handled | — | [services.rs:179](../../crates/crysirror-krkr/src/irrlicht/services.rs#L179) |
| `m.addTextSceneNode` | addTextSceneNode | Handled | — | [services.rs:179](../../crates/crysirror-krkr/src/irrlicht/services.rs#L179) |
| `m.getDefaultSceneNodeFactory` | getDefaultSceneNodeFactory | Handled | — | [services.rs:160](../../crates/crysirror-krkr/src/irrlicht/services.rs#L160) |
| `m.getMeshManipulator` | getMeshManipulator | Handled | — | [services.rs:169](../../crates/crysirror-krkr/src/irrlicht/services.rs#L169) |
| `m.getParameters` | getParameters | Handled | — | [services.rs:160](../../crates/crysirror-krkr/src/irrlicht/services.rs#L160) |
| `m.getSceneNodeAnimatorFactory` | getSceneNodeAnimatorFactory | Handled | — | [services.rs:160](../../crates/crysirror-krkr/src/irrlicht/services.rs#L160) |
| `m.getSceneNodeFactory` | getSceneNodeFactory | Handled | — | [services.rs:160](../../crates/crysirror-krkr/src/irrlicht/services.rs#L160) |
| `m.postEventFromUser` | postEventFromUser | Handled | — | [services.rs:179](../../crates/crysirror-krkr/src/irrlicht/services.rs#L179) |
| `m.registerNodeForRendering` | registerNodeForRendering | Handled | — | [services.rs:179](../../crates/crysirror-krkr/src/irrlicht/services.rs#L179) |
| `s.addSceneNode` | addSceneNode | Handled | — | [services.rs:155](../../crates/crysirror-krkr/src/irrlicht/services.rs#L155) |

## Registered TJS native APIs / services / text_node

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `n.setText` | setText | Handled | — | [services.rs:85](../../crates/crysirror-krkr/src/irrlicht/services.rs#L85) |
| `n.setTextColor` | setTextColor | Handled | — | [services.rs:89](../../crates/crysirror-krkr/src/irrlicht/services.rs#L89) |

## Registered TJS native APIs / sound / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.frequency` | frequency | Handled | — | [sound.rs:463](../../crates/crysirror-krkr/src/sound.rs#L463) |
| `c.globalVolume` | globalVolume | Handled | — | [sound.rs:603](../../crates/crysirror-krkr/src/sound.rs#L603) |
| `c.labels` | labels | Handled | — | [sound.rs:463](../../crates/crysirror-krkr/src/sound.rs#L463) |
| `c.looping` | looping | Handled | — | [sound.rs:463](../../crates/crysirror-krkr/src/sound.rs#L463) |
| `c.pan` | pan | Handled | — | [sound.rs:463](../../crates/crysirror-krkr/src/sound.rs#L463) |
| `c.paused` | paused | Handled | — | [sound.rs:463](../../crates/crysirror-krkr/src/sound.rs#L463) |
| `c.position` | position | Handled | — | [sound.rs:463](../../crates/crysirror-krkr/src/sound.rs#L463) |
| `c.samplePosition` | samplePosition | Handled | — | [sound.rs:463](../../crates/crysirror-krkr/src/sound.rs#L463) |
| `c.status` | status | Handled | — | [sound.rs:463](../../crates/crysirror-krkr/src/sound.rs#L463) |
| `c.totalSamples` | totalSamples | Handled | — | [sound.rs:463](../../crates/crysirror-krkr/src/sound.rs#L463) |
| `c.totalTime` | totalTime | Handled | — | [sound.rs:463](../../crates/crysirror-krkr/src/sound.rs#L463) |
| `c.useVisBuffer` | useVisBuffer | Handled | — | [sound.rs:314](../../crates/crysirror-krkr/src/sound.rs#L314) |
| `c.volume` | volume | Handled | — | [sound.rs:463](../../crates/crysirror-krkr/src/sound.rs#L463) |
| `c.volume2` | volume2 | Handled | — | [sound.rs:463](../../crates/crysirror-krkr/src/sound.rs#L463) |

## Registered TJS native APIs / sound / install_phase_vocoder

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.finalize` | finalize | Handled | — | [sound.rs:247](../../crates/crysirror-krkr/src/sound.rs#L247) |
| `c.overlap` | overlap | Handled | — | [sound.rs:233](../../crates/crysirror-krkr/src/sound.rs#L233) |
| `c.window` | window | Handled | — | [sound.rs:219](../../crates/crysirror-krkr/src/sound.rs#L219) |

## Registered TJS native APIs / sq_classes / bind_guest

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.callSQ` | callSQ | Handled | — | [sq_classes.rs:140](../../crates/crysirror-krkr/src/script_plugins/sq_classes.rs#L140) |
| `h.missing` | missing | Handled | — | [sq_classes.rs:150](../../crates/crysirror-krkr/src/script_plugins/sq_classes.rs#L150) |

## Registered TJS native APIs / sq_data / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.compareSQ` | compareSQ | Handled | — | [sq_data.rs:102](../../crates/crysirror-krkr/src/script_plugins/sq_data.rs#L102) |
| `h.registerSQ` | registerSQ | Handled | — | [sq_data.rs:73](../../crates/crysirror-krkr/src/script_plugins/sq_data.rs#L73) |
| `h.saveSQ` | saveSQ | Handled | — | [sq_data.rs:39](../../crates/crysirror-krkr/src/script_plugins/sq_data.rs#L39) |
| `h.toSQString` | toSQString | Handled | — | [sq_data.rs:39](../../crates/crysirror-krkr/src/script_plugins/sq_data.rs#L39) |
| `h.unregisterSQ` | unregisterSQ | Handled | — | [sq_data.rs:73](../../crates/crysirror-krkr/src/script_plugins/sq_data.rs#L73) |

## Registered TJS native APIs / sqlite_plugin / construct

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.begin` | begin | Handled | — | [sqlite_plugin.rs:389](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L389) |
| `h.commit` | commit | Handled | — | [sqlite_plugin.rs:389](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L389) |
| `h.errorCode` | errorCode | Handled | Read-only | [sqlite_plugin.rs:373](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L373) |
| `h.errorMessage` | errorMessage | Handled | Read-only | [sqlite_plugin.rs:373](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L373) |
| `h.exec` | exec | Handled | — | [sqlite_plugin.rs:389](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L389) |
| `h.execValue` | execValue | Handled | — | [sqlite_plugin.rs:389](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L389) |
| `h.lastInsertRowId` | lastInsertRowId | Handled | Read-only | [sqlite_plugin.rs:373](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L373) |
| `h.rollback` | rollback | Handled | — | [sqlite_plugin.rs:389](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L389) |

## Registered TJS native APIs / sqlite_plugin / construct_statement

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.bind` | bind | Handled | — | [sqlite_plugin.rs:504](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L504) |
| `h.bindAt` | bindAt | Handled | — | [sqlite_plugin.rs:504](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L504) |
| `h.close` | close | Handled | — | [sqlite_plugin.rs:504](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L504) |
| `h.columnCount` | columnCount | Handled | Read-only | [sqlite_plugin.rs:485](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L485) |
| `h.count` | count | Handled | Read-only | [sqlite_plugin.rs:485](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L485) |
| `h.exec` | exec | Handled | — | [sqlite_plugin.rs:504](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L504) |
| `h.get` | get | Handled | — | [sqlite_plugin.rs:504](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L504) |
| `h.getName` | getName | Handled | — | [sqlite_plugin.rs:504](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L504) |
| `h.getType` | getType | Handled | — | [sqlite_plugin.rs:504](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L504) |
| `h.isNull` | isNull | Handled | — | [sqlite_plugin.rs:504](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L504) |
| `h.missing` | missing | Handled | — | [sqlite_plugin.rs:462](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L462) |
| `h.open` | open | Handled | — | [sqlite_plugin.rs:504](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L504) |
| `h.reset` | reset | Handled | — | [sqlite_plugin.rs:504](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L504) |
| `h.sql` | sql | Handled | Read-only | [sqlite_plugin.rs:485](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L485) |
| `h.step` | step | Handled | — | [sqlite_plugin.rs:504](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L504) |

## Registered TJS native APIs / storage_plugins / install_dirlist

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `global.getDirList` | getDirList | Handled | — | [storage_plugins.rs:176](../../crates/crysirror-krkr/src/storage_plugins.rs#L176) |

## Registered TJS native APIs / storage_plugins / install_fstat

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `storages.clearStorageCaches` | clearStorageCaches | Handled | — | [storage_plugins.rs:163](../../crates/crysirror-krkr/src/storage_plugins.rs#L163) |
| `storages.dirlist` | dirlist | Handled | — | [storage_plugins.rs:103](../../crates/crysirror-krkr/src/storage_plugins.rs#L103) |
| `storages.isExistentDirectory` | isExistentDirectory | Handled | — | [storage_plugins.rs:120](../../crates/crysirror-krkr/src/storage_plugins.rs#L120) |
| `storages.isExistentStorageNoSearchNoNormalize` | isExistentStorageNoSearchNoNormalize | Handled | — | [storage_plugins.rs:93](../../crates/crysirror-krkr/src/storage_plugins.rs#L93) |

## Registered TJS native APIs / storage_plugins / install_save_struct

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `array.save2` | save2 | Handled | — | [storage_plugins.rs:21](../../crates/crysirror-krkr/src/storage_plugins.rs#L21) |
| `class.saveStruct2` | saveStruct2 | Handled | — | [storage_plugins.rs:79](../../crates/crysirror-krkr/src/storage_plugins.rs#L79) |
| `class.toStructString` | toStructString | Handled | — | [storage_plugins.rs:79](../../crates/crysirror-krkr/src/storage_plugins.rs#L79) |

## Registered TJS native APIs / storage_plugins / install_temporaries

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.entry` | entry | Handled | — | [storage_plugins.rs:253](../../crates/crysirror-krkr/src/storage_plugins.rs#L253) |
| `h.entryFolder` | entryFolder | Handled | — | [storage_plugins.rs:253](../../crates/crysirror-krkr/src/storage_plugins.rs#L253) |
| `storages.createDirectory` | createDirectory | Handled | — | [storage_plugins.rs:285](../../crates/crysirror-krkr/src/storage_plugins.rs#L285) |
| `storages.createDirectoryNoNormalize` | createDirectoryNoNormalize | Handled | — | [storage_plugins.rs:285](../../crates/crysirror-krkr/src/storage_plugins.rs#L285) |
| `storages.exportFile` | exportFile | Handled | — | [storage_plugins.rs:298](../../crates/crysirror-krkr/src/storage_plugins.rs#L298) |
| `storages.getTemporaryName` | getTemporaryName | Unsupported | temporary name budget | [storage_plugins.rs:223](../../crates/crysirror-krkr/src/storage_plugins.rs#L223) |
| `storages.removeDirectory` | removeDirectory | Handled | — | [storage_plugins.rs:285](../../crates/crysirror-krkr/src/storage_plugins.rs#L285) |
| `storages.truncateFile` | truncateFile | Handled | — | [storage_plugins.rs:311](../../crates/crysirror-krkr/src/storage_plugins.rs#L311) |

## Registered TJS native APIs / surfaces / define_class

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.finalize` | finalize | Handled | — | [surfaces.rs:59](../../crates/crysirror-krkr/src/surfaces.rs#L59) |

## Registered TJS native APIs / system_ex / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `layer.fetchImageSize` | fetchImageSize | Handled | — | [system_ex.rs:49](../../crates/crysirror-krkr/src/system_ex.rs#L49) |
| `system.commandExecute` | commandExecute | Handled | — | [system_ex.rs:36](../../crates/crysirror-krkr/src/system_ex.rs#L36) |
| `system.setDpiAwareness` | setDpiAwareness | Handled | — | [system_ex.rs:26](../../crates/crysirror-krkr/src/system_ex.rs#L26) |
| `system.waitForAppLock` | waitForAppLock | Handled | — | [system_ex.rs:23](../../crates/crysirror-krkr/src/system_ex.rs#L23) |

## Registered TJS native APIs / system_ex / install_plugin

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `system.addDllDirectory` | addDllDirectory | Handled | — | [system_ex.rs:335](../../crates/crysirror-krkr/src/system_ex.rs#L335) |
| `system.expandEnvString` | expandEnvString | Handled | — | [system_ex.rs:249](../../crates/crysirror-krkr/src/system_ex.rs#L249) |
| `system.getAboutString` | getAboutString | Handled | — | [system_ex.rs:252](../../crates/crysirror-krkr/src/system_ex.rs#L252) |
| `system.getKnownFolderPath` | getKnownFolderPath | Handled | — | [system_ex.rs:308](../../crates/crysirror-krkr/src/system_ex.rs#L308) |
| `system.getOSVersion` | getOSVersion | Handled | — | [system_ex.rs:307](../../crates/crysirror-krkr/src/system_ex.rs#L307) |
| `system.handleApplicationMessage` | handleApplicationMessage | Handled | — | [system_ex.rs:330](../../crates/crysirror-krkr/src/system_ex.rs#L330) |
| `system.processApplicationMessages` | processApplicationMessages | Handled | — | [system_ex.rs:330](../../crates/crysirror-krkr/src/system_ex.rs#L330) |
| `system.readEnvValue` | readEnvValue | Handled | — | [system_ex.rs:246](../../crates/crysirror-krkr/src/system_ex.rs#L246) |
| `system.removeDllDirectory` | removeDllDirectory | Handled | — | [system_ex.rs:336](../../crates/crysirror-krkr/src/system_ex.rs#L336) |
| `system.setDefaultDllDirectories` | setDefaultDllDirectories | Handled | — | [system_ex.rs:334](../../crates/crysirror-krkr/src/system_ex.rs#L334) |
| `system.urldecode` | urldecode | Handled | — | [system_ex.rs:285](../../crates/crysirror-krkr/src/system_ex.rs#L285) |
| `system.urlencode` | urlencode | Handled | — | [system_ex.rs:272](../../crates/crysirror-krkr/src/system_ex.rs#L272) |
| `system.writeEnvValue` | writeEnvValue | Handled | — | [system_ex.rs:257](../../crates/crysirror-krkr/src/system_ex.rs#L257) |

## Registered TJS native APIs / system_ex / install_reg_write

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `system.writeRegValue` | writeRegValue | Handled | — | [system_ex.rs:345](../../crates/crysirror-krkr/src/system_ex.rs#L345) |

## Registered TJS native APIs / system_ex / install_registry

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `system.deleteRegKey` | deleteRegKey | Handled | — | [system_ex.rs:369](../../crates/crysirror-krkr/src/system_ex.rs#L369) |
| `system.deleteRegValue` | deleteRegValue | Handled | — | [system_ex.rs:364](../../crates/crysirror-krkr/src/system_ex.rs#L364) |

## Registered TJS native APIs / system_plugins / install_lang_name

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `system.getCurrentLocaleName` | getCurrentLocaleName | Handled | — | [system_plugins.rs:25](../../crates/crysirror-krkr/src/system_plugins.rs#L25) |
| `system.getCurrentUILangName` | getCurrentUILangName | Handled | — | [system_plugins.rs:25](../../crates/crysirror-krkr/src/system_plugins.rs#L25) |

## Registered TJS native APIs / text / open

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.Close` | Close | Handled | — | [text.rs:219](../../crates/crysirror-krkr/src/ole/text.rs#L219) |
| `h.Read` | Read | Handled | — | [text.rs:219](../../crates/crysirror-krkr/src/ole/text.rs#L219) |
| `h.ReadAll` | ReadAll | Handled | — | [text.rs:219](../../crates/crysirror-krkr/src/ole/text.rs#L219) |
| `h.ReadLine` | ReadLine | Handled | — | [text.rs:219](../../crates/crysirror-krkr/src/ole/text.rs#L219) |
| `h.Skip` | Skip | Handled | — | [text.rs:219](../../crates/crysirror-krkr/src/ole/text.rs#L219) |
| `h.SkipLine` | SkipLine | Handled | — | [text.rs:219](../../crates/crysirror-krkr/src/ole/text.rs#L219) |
| `h.Write` | Write | Handled | — | [text.rs:219](../../crates/crysirror-krkr/src/ole/text.rs#L219) |
| `h.WriteBlankLines` | WriteBlankLines | Handled | — | [text.rs:219](../../crates/crysirror-krkr/src/ole/text.rs#L219) |
| `h.WriteLine` | WriteLine | Handled | — | [text.rs:219](../../crates/crysirror-krkr/src/ole/text.rs#L219) |
| `h.finalize` | finalize | Handled | — | [text.rs:219](../../crates/crysirror-krkr/src/ole/text.rs#L219) |

## Registered TJS native APIs / text_render_plugin / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.fontScale` | fontScale | Handled | — | [text_render_plugin.rs:353](../../crates/crysirror-krkr/src/text_render_plugin.rs#L353) |
| `c.maxScrollLine` | maxScrollLine | Handled | — | [text_render_plugin.rs:379](../../crates/crysirror-krkr/src/text_render_plugin.rs#L379) |
| `c.maxScrollOffset` | maxScrollOffset | Handled | — | [text_render_plugin.rs:379](../../crates/crysirror-krkr/src/text_render_plugin.rs#L379) |
| `c.renderBottom` | renderBottom | Handled | — | [text_render_plugin.rs:379](../../crates/crysirror-krkr/src/text_render_plugin.rs#L379) |
| `c.renderCount` | renderCount | Handled | — | [text_render_plugin.rs:379](../../crates/crysirror-krkr/src/text_render_plugin.rs#L379) |
| `c.renderDelay` | renderDelay | Handled | — | [text_render_plugin.rs:379](../../crates/crysirror-krkr/src/text_render_plugin.rs#L379) |
| `c.renderLeft` | renderLeft | Handled | — | [text_render_plugin.rs:379](../../crates/crysirror-krkr/src/text_render_plugin.rs#L379) |
| `c.renderLines` | renderLines | Handled | — | [text_render_plugin.rs:379](../../crates/crysirror-krkr/src/text_render_plugin.rs#L379) |
| `c.renderOver` | renderOver | Handled | — | [text_render_plugin.rs:379](../../crates/crysirror-krkr/src/text_render_plugin.rs#L379) |
| `c.renderRight` | renderRight | Handled | — | [text_render_plugin.rs:379](../../crates/crysirror-krkr/src/text_render_plugin.rs#L379) |
| `c.renderText` | renderText | Handled | — | [text_render_plugin.rs:379](../../crates/crysirror-krkr/src/text_render_plugin.rs#L379) |
| `c.renderTop` | renderTop | Handled | — | [text_render_plugin.rs:379](../../crates/crysirror-krkr/src/text_render_plugin.rs#L379) |
| `c.timeScale` | timeScale | Handled | — | [text_render_plugin.rs:353](../../crates/crysirror-krkr/src/text_render_plugin.rs#L353) |
| `c.vertical` | vertical | Handled | — | [text_render_plugin.rs:353](../../crates/crysirror-krkr/src/text_render_plugin.rs#L353) |

## Registered TJS native APIs / tft_save / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `layer.glyphCharset` | glyphCharset | Handled | — | [tft_save.rs:235](../../crates/crysirror-krkr/src/tft_save.rs#L235) |
| `layer.renderGlyph` | renderGlyph | Handled | — | [tft_save.rs:233](../../crates/crysirror-krkr/src/tft_save.rs#L233) |
| `layer.setGlyphInfo` | setGlyphInfo | Handled | — | [tft_save.rs:233](../../crates/crysirror-krkr/src/tft_save.rs#L233) |
| `sys.loadPreRenderedFont` | loadPreRenderedFont | Handled | — | [tft_save.rs:226](../../crates/crysirror-krkr/src/tft_save.rs#L226) |
| `sys.modifyPreRenderedFont` | modifyPreRenderedFont | Handled | — | [tft_save.rs:229](../../crates/crysirror-krkr/src/tft_save.rs#L229) |
| `sys.savePreRenderedFont` | savePreRenderedFont | Handled | — | [tft_save.rs:225](../../crates/crysirror-krkr/src/tft_save.rs#L225) |

## Registered TJS native APIs / threads / fork

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.cancelWait` | cancelWait | Handled | — | [threads.rs:202](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L202) |
| `h.exit` | exit | Handled | — | [threads.rs:202](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L202) |
| `h.getCurrentTick` | getCurrentTick | Handled | — | [threads.rs:202](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L202) |
| `h.getExitCode` | getExitCode | Handled | — | [threads.rs:202](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L202) |
| `h.getStatus` | getStatus | Handled | — | [threads.rs:202](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L202) |
| `h.run` | run | Handled | — | [threads.rs:202](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L202) |
| `h.stop` | stop | Handled | — | [threads.rs:202](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L202) |
| `h.wait` | wait | Handled | — | [threads.rs:202](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L202) |

## Registered TJS native APIs / threads / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `scripts.driveSQ` | driveSQ | Handled | — | [threads.rs:376](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L376) |
| `scripts.forkSQ` | forkSQ | Handled | — | [threads.rs:362](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L362) |
| `scripts.forkStorageSQ` | forkStorageSQ | Handled | — | [threads.rs:362](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L362) |
| `scripts.getThreadCountSQ` | getThreadCountSQ | Handled | — | [threads.rs:367](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L367) |
| `scripts.threadCountSQ` | threadCountSQ | Handled | — | [threads.rs:370](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L370) |
| `scripts.triggerSQ` | triggerSQ | Handled | — | [threads.rs:394](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L394) |

## Registered TJS native APIs / three / create

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.render` | render | Handled | — | [three.rs:496](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L496) |
| `h.setClearColor` | setClearColor | Handled | — | [three.rs:490](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L490) |
| `h.setMap` | setMap | Handled | — | [three.rs:479](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L479) |
| `h.{op}` | {op} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [three.rs:455](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L455) |

## Registered TJS native APIs / three / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `global.textureFromLayer` | textureFromLayer | Handled | — | [three.rs:532](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L532) |

## Registered TJS native APIs / three / new_vec

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.add` | add | Handled | — | [three.rs:58](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L58) |
| `h.copy` | copy | Handled | — | [three.rs:58](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L58) |
| `h.cross` | cross | Handled | — | [three.rs:58](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L58) |
| `h.divideScalar` | divideScalar | Handled | — | [three.rs:58](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L58) |
| `h.dot` | dot | Handled | — | [three.rs:58](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L58) |
| `h.equals` | equals | Handled | — | [three.rs:58](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L58) |
| `h.length` | length | Handled | — | [three.rs:58](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L58) |
| `h.lengthSq` | lengthSq | Handled | — | [three.rs:58](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L58) |
| `h.lerp` | lerp | Handled | — | [three.rs:58](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L58) |
| `h.multiplyScalar` | multiplyScalar | Handled | — | [three.rs:58](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L58) |
| `h.negate` | negate | Handled | — | [three.rs:58](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L58) |
| `h.normalize` | normalize | Handled | — | [three.rs:58](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L58) |
| `h.set` | set | Handled | — | [three.rs:58](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L58) |
| `h.setScalar` | setScalar | Handled | — | [three.rs:58](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L58) |
| `h.sub` | sub | Handled | — | [three.rs:58](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L58) |

## Registered TJS native APIs / three / node

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.add` | add | Handled | — | [three.rs:156](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L156) |
| `h.clear` | clear | Handled | — | [three.rs:156](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L156) |
| `h.lookAt` | lookAt | Handled | — | [three.rs:156](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L156) |
| `h.remove` | remove | Handled | — | [three.rs:156](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L156) |
| `h.removeFromParent` | removeFromParent | Handled | — | [three.rs:156](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L156) |
| `h.rotateX` | rotateX | Handled | — | [three.rs:156](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L156) |
| `h.rotateY` | rotateY | Handled | — | [three.rs:156](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L156) |
| `h.rotateZ` | rotateZ | Handled | — | [three.rs:156](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L156) |
| `h.setPosition` | setPosition | Handled | — | [three.rs:156](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L156) |
| `h.setRotation` | setRotation | Handled | — | [three.rs:156](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L156) |
| `h.setScale` | setScale | Handled | — | [three.rs:156](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L156) |
| `h.translateX` | translateX | Handled | — | [three.rs:156](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L156) |
| `h.translateY` | translateY | Handled | — | [three.rs:156](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L156) |
| `h.translateZ` | translateZ | Handled | — | [three.rs:156](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L156) |

## Registered TJS native APIs / transitions / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.inTransition` | inTransition | Handled | — | [transitions.rs:51](../../crates/crysirror-krkr/src/transitions.rs#L51) |

## Registered TJS native APIs / video / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.enabledAudioStream` | enabledAudioStream | Handled | — | [video.rs:494](../../crates/crysirror-krkr/src/video.rs#L494) |
| `c.frame` | frame | Handled | — | [video.rs:508](../../crates/crysirror-krkr/src/video.rs#L508) |
| `c.numberOfAudioStream` | numberOfAudioStream | Handled | — | [video.rs:487](../../crates/crysirror-krkr/src/video.rs#L487) |
| `c.status` | status | Handled | — | [video.rs:520](../../crates/crysirror-krkr/src/video.rs#L520) |

## Registered TJS native APIs / view / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.angleDeg` | angleDeg | Handled | — | [view.rs:107](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L107) |
| `c.angleRad` | angleRad | Handled | — | [view.rs:107](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L107) |
| `c.captureCanvas` | captureCanvas | Handled | — | [view.rs:164](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L164) |
| `c.drawAffine` | drawAffine | Handled | — | [view.rs:176](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L176) |
| `c.flipX` | flipX | Handled | — | [view.rs:107](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L107) |
| `c.flipY` | flipY | Handled | — | [view.rs:107](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L107) |
| `c.setCameraOffset` | setCameraOffset | Handled | — | [view.rs:134](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L134) |
| `c.setCoord` | setCoord | Handled | — | [view.rs:134](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L134) |
| `c.setFlip` | setFlip | Handled | — | [view.rs:134](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L134) |
| `c.setRotate` | setRotate | Handled | — | [view.rs:134](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L134) |
| `c.setScale` | setScale | Handled | — | [view.rs:134](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L134) |
| `c.setSlant` | setSlant | Handled | — | [view.rs:134](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L134) |
| `c.setZoom` | setZoom | Handled | — | [view.rs:134](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L134) |
| `c.slantX` | slantX | Handled | — | [view.rs:107](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L107) |
| `c.slantY` | slantY | Handled | — | [view.rs:107](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L107) |
| `c.x` | x | Handled | — | [view.rs:107](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L107) |
| `c.y` | y | Handled | — | [view.rs:107](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L107) |
| `c.zoomX` | zoomX | Handled | — | [view.rs:107](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L107) |
| `c.zoomY` | zoomY | Handled | — | [view.rs:107](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L107) |

## Registered TJS native APIs / wf_plugins / class

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.finalize` | finalize | Handled | — | [wf_plugins.rs:143](../../crates/crysirror-krkr/src/wf_plugins.rs#L143) |
| `c.interface` | interface | Handled | — | [wf_plugins.rs:137](../../crates/crysirror-krkr/src/wf_plugins.rs#L137) |

## Registered TJS native APIs / wf_plugins / osc_class

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.oscillator` | oscillator | Handled | — | [wf_plugins.rs:268](../../crates/crysirror-krkr/src/wf_plugins.rs#L268) |

## Registered TJS native APIs / wf_plugins / real_property

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.bands` | bands | Handled | — | [wf_plugins.rs:149](../../crates/crysirror-krkr/src/wf_plugins.rs#L149) |
| `c.damping` | damping | Handled | — | [wf_plugins.rs:149](../../crates/crysirror-krkr/src/wf_plugins.rs#L149) |
| `c.effectMix` | effectMix | Handled | — | [wf_plugins.rs:149](../../crates/crysirror-krkr/src/wf_plugins.rs#L149) |
| `c.extend` | extend | Handled | — | [wf_plugins.rs:149](../../crates/crysirror-krkr/src/wf_plugins.rs#L149) |
| `c.filtersPerBand` | filtersPerBand | Handled | — | [wf_plugins.rs:149](../../crates/crysirror-krkr/src/wf_plugins.rs#L149) |
| `c.formantShift` | formantShift | Handled | — | [wf_plugins.rs:149](../../crates/crysirror-krkr/src/wf_plugins.rs#L149) |
| `c.mode` | mode | Handled | — | [wf_plugins.rs:149](../../crates/crysirror-krkr/src/wf_plugins.rs#L149) |
| `c.reactionTime` | reactionTime | Handled | — | [wf_plugins.rs:149](../../crates/crysirror-krkr/src/wf_plugins.rs#L149) |
| `c.roomSize` | roomSize | Handled | — | [wf_plugins.rs:149](../../crates/crysirror-krkr/src/wf_plugins.rs#L149) |
| `c.width` | width | Handled | — | [wf_plugins.rs:149](../../crates/crysirror-krkr/src/wf_plugins.rs#L149) |

## Registered TJS native APIs / win32_dialog / blob_constructor

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `handle.ReferPointer` | ReferPointer | Handled | — | [win32_dialog.rs:550](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L550) |

## Registered TJS native APIs / win32_dialog / install_blob_members

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `handle.getByte` | getByte | Handled | — | [win32_dialog.rs:574](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L574) |
| `handle.getDWord` | getDWord | Handled | — | [win32_dialog.rs:574](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L574) |
| `handle.getDWordLong` | getDWordLong | Handled | — | [win32_dialog.rs:574](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L574) |
| `handle.getText` | getText | Handled | — | [win32_dialog.rs:574](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L574) |
| `handle.getWord` | getWord | Handled | — | [win32_dialog.rs:574](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L574) |
| `handle.pointer` | pointer | Handled | Read-only | [win32_dialog.rs:571](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L571) |
| `handle.setByte` | setByte | Handled | — | [win32_dialog.rs:574](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L574) |
| `handle.setDWord` | setDWord | Handled | — | [win32_dialog.rs:574](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L574) |
| `handle.setDWordLong` | setDWordLong | Handled | — | [win32_dialog.rs:574](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L574) |
| `handle.setText` | setText | Handled | — | [win32_dialog.rs:574](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L574) |
| `handle.setWord` | setWord | Handled | — | [win32_dialog.rs:574](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L574) |

## Registered TJS native APIs / win32_dialog / install_dialog_members

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `handle.bringToFront` | bringToFront | Handled | — | [win32_dialog.rs:228](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L228) |
| `handle.close` | close | Handled | — | [win32_dialog.rs:175](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L175) |
| `handle.deleteAllTab` | deleteAllTab | Handled | — | [win32_dialog.rs:120](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L120) |
| `handle.deleteTab` | deleteTab | Handled | — | [win32_dialog.rs:120](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L120) |
| `handle.finalize` | finalize | Handled | — | [win32_dialog.rs:105](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L105) |
| `handle.getBaseUnits` | getBaseUnits | Handled | — | [win32_dialog.rs:224](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L224) |
| `handle.getClientRect` | getClientRect | Handled | — | [win32_dialog.rs:228](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L228) |
| `handle.getCurSel` | getCurSel | Handled | — | [win32_dialog.rs:120](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L120) |
| `handle.getItem` | getItem | Handled | — | [win32_dialog.rs:162](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L162) |
| `handle.getItemClassName` | getItemClassName | Handled | — | [win32_dialog.rs:178](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L178) |
| `handle.getItemEnabled` | getItemEnabled | Handled | — | [win32_dialog.rs:162](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L162) |
| `handle.getItemHeight` | getItemHeight | Handled | — | [win32_dialog.rs:162](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L162) |
| `handle.getItemID` | getItemID | Handled | — | [win32_dialog.rs:162](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L162) |
| `handle.getItemInt` | getItemInt | Handled | — | [win32_dialog.rs:162](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L162) |
| `handle.getItemLeft` | getItemLeft | Handled | — | [win32_dialog.rs:162](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L162) |
| `handle.getItemLong` | getItemLong | Handled | — | [win32_dialog.rs:120](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L120) |
| `handle.getItemText` | getItemText | Handled | — | [win32_dialog.rs:179](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L179) |
| `handle.getItemTop` | getItemTop | Handled | — | [win32_dialog.rs:162](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L162) |
| `handle.getItemWidth` | getItemWidth | Handled | — | [win32_dialog.rs:162](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L162) |
| `handle.getPlacement` | getPlacement | Handled | — | [win32_dialog.rs:228](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L228) |
| `handle.getScrollInfo` | getScrollInfo | Handled | — | [win32_dialog.rs:120](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L120) |
| `handle.getWindowRect` | getWindowRect | Handled | — | [win32_dialog.rs:228](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L228) |
| `handle.insertTab` | insertTab | Handled | — | [win32_dialog.rs:120](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L120) |
| `handle.invalidateAll` | invalidateAll | Handled | — | [win32_dialog.rs:172](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L172) |
| `handle.invalidateRect` | invalidateRect | Handled | — | [win32_dialog.rs:172](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L172) |
| `handle.isExistentItem` | isExistentItem | Handled | — | [win32_dialog.rs:162](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L162) |
| `handle.loadResource` | loadResource | Handled | — | [win32_dialog.rs:113](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L113) |
| `handle.lockItemUpdate` | lockItemUpdate | Handled | — | [win32_dialog.rs:172](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L172) |
| `handle.makeTemplate` | makeTemplate | Handled | — | [win32_dialog.rs:114](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L114) |
| `handle.mapRect` | mapRect | Handled | — | [win32_dialog.rs:228](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L228) |
| `handle.maximize` | maximize | Handled | — | [win32_dialog.rs:228](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L228) |
| `handle.onCommand` | onCommand | Handled | — | [win32_dialog.rs:210](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L210) |
| `handle.onHScroll` | onHScroll | Handled | — | [win32_dialog.rs:210](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L210) |
| `handle.onInit` | onInit | Handled | — | [win32_dialog.rs:210](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L210) |
| `handle.onNotify` | onNotify | Handled | — | [win32_dialog.rs:188](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L188) |
| `handle.onSize` | onSize | Handled | — | [win32_dialog.rs:210](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L210) |
| `handle.onVScroll` | onVScroll | Handled | — | [win32_dialog.rs:210](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L210) |
| `handle.open` | open | Handled | — | [win32_dialog.rs:127](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L127) |
| `handle.propSheetMessage` | propSheetMessage | Handled | — | [win32_dialog.rs:217](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L217) |
| `handle.restoreMaximize` | restoreMaximize | Handled | — | [win32_dialog.rs:228](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L228) |
| `handle.selectTab` | selectTab | Handled | — | [win32_dialog.rs:196](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L196) |
| `handle.sendItemMessage` | sendItemMessage | Handled | — | [win32_dialog.rs:123](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L123) |
| `handle.setActive` | setActive | Handled | — | [win32_dialog.rs:228](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L228) |
| `handle.setCurSel` | setCurSel | Handled | — | [win32_dialog.rs:120](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L120) |
| `handle.setItemBitmap` | setItemBitmap | Handled | — | [win32_dialog.rs:120](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L120) |
| `handle.setItemEnabled` | setItemEnabled | Handled | — | [win32_dialog.rs:162](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L162) |
| `handle.setItemFocus` | setItemFocus | Handled | — | [win32_dialog.rs:162](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L162) |
| `handle.setItemInt` | setItemInt | Handled | — | [win32_dialog.rs:162](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L162) |
| `handle.setItemLong` | setItemLong | Handled | — | [win32_dialog.rs:120](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L120) |
| `handle.setItemPos` | setItemPos | Handled | — | [win32_dialog.rs:162](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L162) |
| `handle.setItemSize` | setItemSize | Handled | — | [win32_dialog.rs:162](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L162) |
| `handle.setItemText` | setItemText | Handled | — | [win32_dialog.rs:195](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L195) |
| `handle.setMessageResult` | setMessageResult | Handled | — | [win32_dialog.rs:172](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L172) |
| `handle.setPlacement` | setPlacement | Handled | — | [win32_dialog.rs:228](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L228) |
| `handle.setPos` | setPos | Handled | — | [win32_dialog.rs:228](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L228) |
| `handle.setScrollInfo` | setScrollInfo | Handled | — | [win32_dialog.rs:120](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L120) |
| `handle.setSize` | setSize | Handled | — | [win32_dialog.rs:228](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L228) |
| `handle.show` | show | Handled | — | [win32_dialog.rs:228](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L228) |
| `handle.unlockItemUpdate` | unlockItemUpdate | Handled | — | [win32_dialog.rs:172](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L172) |

## Registered TJS native APIs / win32_dialog / install_dialog_statics

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `class.chooseColor` | chooseColor | Handled | — | [win32_dialog.rs:335](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L335) |
| `class.getOctetAddress` | getOctetAddress | Handled | — | [win32_dialog.rs:315](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L315) |
| `class.getStringAddress` | getStringAddress | Handled | — | [win32_dialog.rs:315](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L315) |
| `class.initCommonControls` | initCommonControls | Handled | — | [win32_dialog.rs:334](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L334) |
| `class.initCommonControlsEx` | initCommonControlsEx | Handled | — | [win32_dialog.rs:308](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L308) |
| `class.messageBox` | messageBox | Handled | — | [win32_dialog.rs:295](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L295) |
| `class.openPropertySheet` | openPropertySheet | Handled | — | [win32_dialog.rs:336](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L336) |

## Registered TJS native APIs / win32_dialog / install_draw_item_members

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `handle.ctrlID` | ctrlID | Handled | Read-only | [win32_dialog.rs:516](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L516) |
| `handle.ctrlType` | ctrlType | Handled | Read-only | [win32_dialog.rs:516](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L516) |
| `handle.draw` | draw | Handled | — | [win32_dialog.rs:501](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L501) |
| `handle.hwndItem` | hwndItem | Handled | Read-only | [win32_dialog.rs:516](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L516) |
| `handle.itemAction` | itemAction | Handled | Read-only | [win32_dialog.rs:516](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L516) |
| `handle.itemData` | itemData | Handled | Read-only | [win32_dialog.rs:516](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L516) |
| `handle.itemID` | itemID | Handled | Read-only | [win32_dialog.rs:516](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L516) |
| `handle.itemRect` | itemRect | Handled | Read-only | [win32_dialog.rs:518](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L518) |
| `handle.itemState` | itemState | Handled | Read-only | [win32_dialog.rs:516](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L516) |

## Registered TJS native APIs / win32_dialog / install_header_members

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `handle.store` | store | Handled | — | [win32_dialog.rs:447](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L447) |

## Registered TJS native APIs / win32_dialog / install_items_members

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `handle.store` | store | Handled | — | [win32_dialog.rs:458](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L458) |

## Registered TJS native APIs / win32_dialog / install_notify_members

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `handle.code` | code | Handled | Read-only | [win32_dialog.rs:523](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L523) |
| `handle.getByte` | getByte | Handled | — | [win32_dialog.rs:528](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L528) |
| `handle.getDWord` | getDWord | Handled | — | [win32_dialog.rs:528](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L528) |
| `handle.getWord` | getWord | Handled | — | [win32_dialog.rs:528](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L528) |
| `handle.hwndFrom` | hwndFrom | Handled | Read-only | [win32_dialog.rs:523](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L523) |
| `handle.idFrom` | idFrom | Handled | Read-only | [win32_dialog.rs:523](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L523) |

## Registered TJS native APIs / win32_dialog / subclass_constructor

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `handle.finalize` | finalize | Handled | — | [win32_dialog.rs:441](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L441) |
| `instance.finalize` | finalize | Handled | — | [win32_dialog.rs:435](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L435) |

## Registered TJS native APIs / window / members

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `d.canvas` | canvas | Handled | — | [window.rs:50](../../crates/crysirror-krkr/src/gpu_canvas/window.rs#L50) |
| `d.dialogRendererHost` | dialogRendererHost | Handled | — | [window.rs:77](../../crates/crysirror-krkr/src/gpu_canvas/window.rs#L77) |
| `d.sdlVideoPresenterHost` | sdlVideoPresenterHost | Handled | — | [window.rs:77](../../crates/crysirror-krkr/src/gpu_canvas/window.rs#L77) |
| `d.texture` | texture | Handled | — | [window.rs:50](../../crates/crysirror-krkr/src/gpu_canvas/window.rs#L50) |
| `d.viewportBackgroundHost` | viewportBackgroundHost | Handled | — | [window.rs:77](../../crates/crysirror-krkr/src/gpu_canvas/window.rs#L77) |
| `d.window` | window | Handled | — | [window.rs:50](../../crates/crysirror-krkr/src/gpu_canvas/window.rs#L50) |

## Registered TJS native APIs / window_ex / install_native_unless_present

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `object.breathe` | breathe | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.bringAfter` | bringAfter | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.bringTo` | bringTo | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.clearGraphicCache` | clearGraphicCache | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.expandEnvString` | expandEnvString | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.focusMenuByKey` | focusMenuByKey | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.getAboutString` | getAboutString | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.getCPUType` | getCPUType | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.getClientRect` | getClientRect | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.getCursorPos` | getCursorPos | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.getDisplayMonitors` | getDisplayMonitors | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.getDoubleClickTime` | getDoubleClickTime | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.getMonitorInfo` | getMonitorInfo | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.getNormalRect` | getNormalRect | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.getNotificationName` | getNotificationName | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.getNotificationNum` | getNotificationNum | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.getPlacement` | getPlacement | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.getRect` | getRect | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.getSystemMetrics` | getSystemMetrics | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.getWindowRect` | getWindowRect | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.isBreathing` | isBreathing | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.maximize` | maximize | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.minimize` | minimize | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.ncHitTest` | ncHitTest | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.popupEx` | popupEx | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.readEnvValue` | readEnvValue | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.registerExEvent` | registerExEvent | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.resetExSystemMenu` | resetExSystemMenu | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.resetWindowIcon` | resetWindowIcon | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.restoreMaximize` | restoreMaximize | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.sendToBack` | sendToBack | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.setApplicationIcon` | setApplicationIcon | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.setCursorPos` | setCursorPos | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.setEvalErrorLog` | setEvalErrorLog | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.setIconicPreview` | setIconicPreview | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.setMessageHook` | setMessageHook | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.setOverlayBitmap` | setOverlayBitmap | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.setPlacement` | setPlacement | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.setPos` | setPos | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.setWindowIcon` | setWindowIcon | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |
| `object.showRestore` | showRestore | Handled | — | [window_ex.rs:737](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L737) |

## Registered TJS native APIs / window_ex / install_property_unless_present

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `object.bmpChecked` | bmpChecked | Handled | — | [window_ex.rs:750](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L750) |
| `object.bmpItem` | bmpItem | Handled | — | [window_ex.rs:750](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L750) |
| `object.bmpUnchecked` | bmpUnchecked | Handled | — | [window_ex.rs:750](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L750) |
| `object.disableMove` | disableMove | Handled | — | [window_ex.rs:750](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L750) |
| `object.disableResize` | disableResize | Handled | — | [window_ex.rs:750](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L750) |
| `object.enableNCMouseEvent` | enableNCMouseEvent | Handled | — | [window_ex.rs:750](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L750) |
| `object.exSystemMenu` | exSystemMenu | Handled | — | [window_ex.rs:750](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L750) |
| `object.maximizeBox` | maximizeBox | Handled | — | [window_ex.rs:750](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L750) |
| `object.maximized` | maximized | Handled | — | [window_ex.rs:750](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L750) |
| `object.minimizeBox` | minimizeBox | Handled | — | [window_ex.rs:750](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L750) |
| `object.minimized` | minimized | Handled | — | [window_ex.rs:750](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L750) |
| `object.rightJustify` | rightJustify | Handled | — | [window_ex.rs:750](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L750) |

## Registered TJS native APIs / worker / install

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.abort` | abort | Handled | — | [worker.rs:243](../../crates/crysirror-krkr/src/sqlite_plugin/worker.rs#L243) |
| `h.errorCode` | errorCode | Handled | — | [worker.rs:235](../../crates/crysirror-krkr/src/sqlite_plugin/worker.rs#L235) |
| `h.select` | Present a choice | Handled | — | [worker.rs:243](../../crates/crysirror-krkr/src/sqlite_plugin/worker.rs#L243) |
| `h.selectResult` | selectResult | Handled | — | [worker.rs:235](../../crates/crysirror-krkr/src/sqlite_plugin/worker.rs#L235) |
| `h.state` | state | Handled | — | [worker.rs:235](../../crates/crysirror-krkr/src/sqlite_plugin/worker.rs#L235) |
| `h.update` | update | Handled | — | [worker.rs:243](../../crates/crysirror-krkr/src/sqlite_plugin/worker.rs#L243) |

## Registered TJS native APIs / wv_decoder / class

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `c.channels` | channels | Handled | — | [wv_decoder.rs:377](../../crates/crysirror-krkr/src/wv_decoder.rs#L377) |
| `c.close` | close | Handled | — | [wv_decoder.rs:209](../../crates/crysirror-krkr/src/wv_decoder.rs#L209) |
| `c.finalize` | finalize | Handled | — | [wv_decoder.rs:209](../../crates/crysirror-krkr/src/wv_decoder.rs#L209) |
| `c.foreach` | foreach | Handled | — | [wv_decoder.rs:238](../../crates/crysirror-krkr/src/wv_decoder.rs#L238) |
| `c.format` | format | Handled | — | [wv_decoder.rs:377](../../crates/crysirror-krkr/src/wv_decoder.rs#L377) |
| `c.frequency` | frequency | Handled | — | [wv_decoder.rs:377](../../crates/crysirror-krkr/src/wv_decoder.rs#L377) |
| `c.getLipSync` | getLipSync | Handled | — | [wv_decoder.rs:262](../../crates/crysirror-krkr/src/wv_decoder.rs#L262) |
| `c.getSample` | getSample | Handled | — | [wv_decoder.rs:215](../../crates/crysirror-krkr/src/wv_decoder.rs#L215) |
| `c.makeThumbnail` | makeThumbnail | Handled | — | [wv_decoder.rs:282](../../crates/crysirror-krkr/src/wv_decoder.rs#L282) |
| `c.open` | open | Handled | — | [wv_decoder.rs:202](../../crates/crysirror-krkr/src/wv_decoder.rs#L202) |
| `c.rawdata` | rawdata | Handled | — | [wv_decoder.rs:389](../../crates/crysirror-krkr/src/wv_decoder.rs#L389) |
| `c.samples` | samples | Handled | — | [wv_decoder.rs:377](../../crates/crysirror-krkr/src/wv_decoder.rs#L377) |
| `c.save` | save | Handled | — | [wv_decoder.rs:329](../../crates/crysirror-krkr/src/wv_decoder.rs#L329) |
| `c.setSample` | setSample | Handled | — | [wv_decoder.rs:222](../../crates/crysirror-krkr/src/wv_decoder.rs#L222) |
| `c.totalTime` | totalTime | Handled | — | [wv_decoder.rs:377](../../crates/crysirror-krkr/src/wv_decoder.rs#L377) |

## Registered TJS native APIs / xhr / members

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `h.abort` | abort | Handled | — | [xhr.rs:130](../../crates/crysirror-krkr/src/http_plugin/xhr.rs#L130) |
| `h.executeCallback` | executeCallback | Handled | — | [xhr.rs:138](../../crates/crysirror-krkr/src/http_plugin/xhr.rs#L138) |
| `h.getResponseHeader` | getResponseHeader | Handled | — | [xhr.rs:149](../../crates/crysirror-krkr/src/http_plugin/xhr.rs#L149) |
| `h.open` | open | Handled | — | [xhr.rs:44](../../crates/crysirror-krkr/src/http_plugin/xhr.rs#L44) |
| `h.printRequestHeaders` | printRequestHeaders | Handled | — | [xhr.rs:166](../../crates/crysirror-krkr/src/http_plugin/xhr.rs#L166) |
| `h.send` | send | Handled | — | [xhr.rs:113](../../crates/crysirror-krkr/src/http_plugin/xhr.rs#L113) |
| `h.setRequestHeader` | setRequestHeader | Handled | — | [xhr.rs:86](../../crates/crysirror-krkr/src/http_plugin/xhr.rs#L86) |
| `h.{name}` | {name} | Parameterized | Registration name supplied by the caller; inspect the linked registration function | [xhr.rs:183](../../crates/crysirror-krkr/src/http_plugin/xhr.rs#L183) |

## TJS2 VM opcodes

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x00 nop` | No-operation instruction | Empty handler | Original no-op status not established | [mod.rs:844](../../crates/crysirror-tjs2/src/vm/mod.rs#L844) |
| `0x01 const` | Load a constant | Handled | — | [mod.rs:845](../../crates/crysirror-tjs2/src/vm/mod.rs#L845) |
| `0x02 cp` | Copy a value | Handled | — | [mod.rs:869](../../crates/crysirror-tjs2/src/vm/mod.rs#L869) |
| `0x03 cl` | cl | Handled | — | [mod.rs:873](../../crates/crysirror-tjs2/src/vm/mod.rs#L873) |
| `0x04 ccl` | ccl | Handled | — | [mod.rs:874](../../crates/crysirror-tjs2/src/vm/mod.rs#L874) |
| `0x05 tt` | tt | Handled | — | [mod.rs:879](../../crates/crysirror-tjs2/src/vm/mod.rs#L879) |
| `0x06 tf` | tf | Handled | — | [mod.rs:880](../../crates/crysirror-tjs2/src/vm/mod.rs#L880) |
| `0x07 ceq` | ceq | Handled | — | [mod.rs:881](../../crates/crysirror-tjs2/src/vm/mod.rs#L881) |
| `0x08 cdeq` | cdeq | Handled | — | [mod.rs:886](../../crates/crysirror-tjs2/src/vm/mod.rs#L886) |
| `0x09 clt` | clt | Handled | — | [mod.rs:891](../../crates/crysirror-tjs2/src/vm/mod.rs#L891) |
| `0x0A cgt` | cgt | Handled | — | [mod.rs:896](../../crates/crysirror-tjs2/src/vm/mod.rs#L896) |
| `0x0B setf` | setf | Handled | — | [mod.rs:901](../../crates/crysirror-tjs2/src/vm/mod.rs#L901) |
| `0x0C setnf` | setnf | Handled | — | [mod.rs:902](../../crates/crysirror-tjs2/src/vm/mod.rs#L902) |
| `0x0D lnot` | lnot | Handled | — | [mod.rs:903](../../crates/crysirror-tjs2/src/vm/mod.rs#L903) |
| `0x0E nf` | nf | Handled | — | [mod.rs:907](../../crates/crysirror-tjs2/src/vm/mod.rs#L907) |
| `0x0F jf` | jf | Handled | — | [mod.rs:908](../../crates/crysirror-tjs2/src/vm/mod.rs#L908) |
| `0x10 jnf` | jnf | Handled | — | [mod.rs:913](../../crates/crysirror-tjs2/src/vm/mod.rs#L913) |
| `0x11 jmp` | jmp | Handled | — | [mod.rs:918](../../crates/crysirror-tjs2/src/vm/mod.rs#L918) |
| `0x12 inc` | inc | Handled | — | [mod.rs:919](../../crates/crysirror-tjs2/src/vm/mod.rs#L919) |
| `0x13 incpd` | incpd | Handled | — | [mod.rs:927](../../crates/crysirror-tjs2/src/vm/mod.rs#L927) |
| `0x14 incpi` | incpi | Handled | — | [mod.rs:927](../../crates/crysirror-tjs2/src/vm/mod.rs#L927) |
| `0x15 incp` | incp | Handled | — | [mod.rs:927](../../crates/crysirror-tjs2/src/vm/mod.rs#L927) |
| `0x16 dec` | dec | Handled | — | [mod.rs:919](../../crates/crysirror-tjs2/src/vm/mod.rs#L919) |
| `0x17 decpd` | decpd | Handled | — | [mod.rs:927](../../crates/crysirror-tjs2/src/vm/mod.rs#L927) |
| `0x18 decpi` | decpi | Handled | — | [mod.rs:927](../../crates/crysirror-tjs2/src/vm/mod.rs#L927) |
| `0x19 decp` | decp | Handled | — | [mod.rs:927](../../crates/crysirror-tjs2/src/vm/mod.rs#L927) |
| `0x1A lor` | lor | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x1B lorpd` | lorpd | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x1C lorpi` | lorpi | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x1D lorp` | lorp | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x1E land` | land | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x1F landpd` | landpd | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x20 landpi` | landpi | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x21 landp` | landp | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x22 bor` | bor | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x23 borpd` | borpd | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x24 borpi` | borpi | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x25 borp` | borp | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x26 bxor` | bxor | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x27 bxorpd` | bxorpd | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x28 bxorpi` | bxorpi | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x29 bxorp` | bxorp | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x2A band` | band | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x2B bandpd` | bandpd | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x2C bandpi` | bandpi | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x2D bandp` | bandp | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x2E sar` | sar | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x2F sarpd` | sarpd | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x30 sarpi` | sarpi | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x31 sarp` | sarp | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x32 sal` | sal | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x33 salpd` | salpd | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x34 salpi` | salpi | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x35 salp` | salp | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x36 sr` | sr | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x37 srpd` | srpd | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x38 srpi` | srpi | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x39 srp` | srp | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x3A add` | add | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x3B addpd` | addpd | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x3C addpi` | addpi | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x3D addp` | addp | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x3E sub` | sub | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x3F subpd` | subpd | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x40 subpi` | subpi | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x41 subp` | subp | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x42 mod` | mod | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x43 modpd` | modpd | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x44 modpi` | modpi | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x45 modp` | modp | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x46 div` | div | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x47 divpd` | divpd | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x48 divpi` | divpi | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x49 divp` | divp | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x4A idiv` | idiv | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x4B idivpd` | idivpd | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x4C idivpi` | idivpi | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x4D idivp` | idivp | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x4E mul` | mul | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x4F mulpd` | mulpd | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x50 mulpi` | mulpi | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x51 mulp` | mulp | Handled | — | [mod.rs:928](../../crates/crysirror-tjs2/src/vm/mod.rs#L928) |
| `0x52 bnot` | bnot | Handled | — | [mod.rs:929](../../crates/crysirror-tjs2/src/vm/mod.rs#L929) |
| `0x53 typeof` | typeof | Handled | — | [mod.rs:933](../../crates/crysirror-tjs2/src/vm/mod.rs#L933) |
| `0x54 typeofd` | typeofd | Handled | — | [mod.rs:937](../../crates/crysirror-tjs2/src/vm/mod.rs#L937) |
| `0x55 typeofi` | typeofi | Handled | — | [mod.rs:941](../../crates/crysirror-tjs2/src/vm/mod.rs#L941) |
| `0x56 eval` | eval | Handled | — | [mod.rs:945](../../crates/crysirror-tjs2/src/vm/mod.rs#L945) |
| `0x57 eexp` | eexp | Handled | — | [mod.rs:945](../../crates/crysirror-tjs2/src/vm/mod.rs#L945) |
| `0x58 chkins` | chkins | Handled | — | [mod.rs:946](../../crates/crysirror-tjs2/src/vm/mod.rs#L946) |
| `0x59 asc` | asc | Handled | — | [mod.rs:951](../../crates/crysirror-tjs2/src/vm/mod.rs#L951) |
| `0x5A chr` | chr | Handled | — | [mod.rs:955](../../crates/crysirror-tjs2/src/vm/mod.rs#L955) |
| `0x5B num` | num | Handled | — | [mod.rs:959](../../crates/crysirror-tjs2/src/vm/mod.rs#L959) |
| `0x5C chs` | chs | Handled | — | [mod.rs:963](../../crates/crysirror-tjs2/src/vm/mod.rs#L963) |
| `0x5D inv` | inv | Handled | — | [mod.rs:967](../../crates/crysirror-tjs2/src/vm/mod.rs#L967) |
| `0x5E chkinv` | chkinv | Handled | — | [mod.rs:970](../../crates/crysirror-tjs2/src/vm/mod.rs#L970) |
| `0x5F int` | int | Handled | — | [mod.rs:977](../../crates/crysirror-tjs2/src/vm/mod.rs#L977) |
| `0x60 real` | real | Handled | — | [mod.rs:981](../../crates/crysirror-tjs2/src/vm/mod.rs#L981) |
| `0x61 str` | str | Handled | — | [mod.rs:985](../../crates/crysirror-tjs2/src/vm/mod.rs#L985) |
| `0x62 octet` | octet | Handled | — | [mod.rs:989](../../crates/crysirror-tjs2/src/vm/mod.rs#L989) |
| `0x63 call` | Call a function | Handled | — | [mod.rs:993](../../crates/crysirror-tjs2/src/vm/mod.rs#L993) |
| `0x64 calld` | Call a named property | Handled | — | [mod.rs:1030](../../crates/crysirror-tjs2/src/vm/mod.rs#L1030) |
| `0x65 calli` | Call an indexed property | Handled | — | [mod.rs:1068](../../crates/crysirror-tjs2/src/vm/mod.rs#L1068) |
| `0x66 new` | Construct an object | Handled | — | [mod.rs:993](../../crates/crysirror-tjs2/src/vm/mod.rs#L993) |
| `0x67 gpd` | gpd | Handled | — | [mod.rs:1106](../../crates/crysirror-tjs2/src/vm/mod.rs#L1106) |
| `0x68 spd` | spd | Handled | — | [mod.rs:1117](../../crates/crysirror-tjs2/src/vm/mod.rs#L1117) |
| `0x69 spde` | spde | Handled | — | [mod.rs:1117](../../crates/crysirror-tjs2/src/vm/mod.rs#L1117) |
| `0x6A spdeh` | spdeh | Handled | — | [mod.rs:1117](../../crates/crysirror-tjs2/src/vm/mod.rs#L1117) |
| `0x6B gpi` | gpi | Handled | — | [mod.rs:1129](../../crates/crysirror-tjs2/src/vm/mod.rs#L1129) |
| `0x6C spi` | spi | Handled | — | [mod.rs:1140](../../crates/crysirror-tjs2/src/vm/mod.rs#L1140) |
| `0x6D spie` | spie | Handled | — | [mod.rs:1140](../../crates/crysirror-tjs2/src/vm/mod.rs#L1140) |
| `0x6E gpds` | gpds | Handled | — | [mod.rs:1106](../../crates/crysirror-tjs2/src/vm/mod.rs#L1106) |
| `0x6F spds` | spds | Handled | — | [mod.rs:1117](../../crates/crysirror-tjs2/src/vm/mod.rs#L1117) |
| `0x70 gpis` | gpis | Handled | — | [mod.rs:1129](../../crates/crysirror-tjs2/src/vm/mod.rs#L1129) |
| `0x71 spis` | spis | Handled | — | [mod.rs:1140](../../crates/crysirror-tjs2/src/vm/mod.rs#L1140) |
| `0x72 setp` | setp | Handled | — | [mod.rs:1151](../../crates/crysirror-tjs2/src/vm/mod.rs#L1151) |
| `0x73 getp` | getp | Handled | — | [mod.rs:1156](../../crates/crysirror-tjs2/src/vm/mod.rs#L1156) |
| `0x74 deld` | deld | Handled | — | [mod.rs:1161](../../crates/crysirror-tjs2/src/vm/mod.rs#L1161) |
| `0x75 deli` | deli | Handled | — | [mod.rs:1169](../../crates/crysirror-tjs2/src/vm/mod.rs#L1169) |
| `0x76 srv` | srv | Handled | — | [mod.rs:1177](../../crates/crysirror-tjs2/src/vm/mod.rs#L1177) |
| `0x77 ret` | Return from a call | Handled | — | [mod.rs:1178](../../crates/crysirror-tjs2/src/vm/mod.rs#L1178) |
| `0x78 entry` | entry | Handled | — | [mod.rs:1179](../../crates/crysirror-tjs2/src/vm/mod.rs#L1179) |
| `0x79 extry` | extry | Handled | — | [mod.rs:1186](../../crates/crysirror-tjs2/src/vm/mod.rs#L1186) |
| `0x7A throw` | Throw an exception | Handled | — | [mod.rs:1189](../../crates/crysirror-tjs2/src/vm/mod.rs#L1189) |
| `0x7B chgthis` | chgthis | Handled | — | [mod.rs:1197](../../crates/crysirror-tjs2/src/vm/mod.rs#L1197) |
| `0x7C global` | global | Handled | — | [mod.rs:1203](../../crates/crysirror-tjs2/src/vm/mod.rs#L1203) |
| `0x7D addci` | addci | Handled | — | [mod.rs:1204](../../crates/crysirror-tjs2/src/vm/mod.rs#L1204) |
| `0x7E regmember` | regmember | Handled | — | [mod.rs:1251](../../crates/crysirror-tjs2/src/vm/mod.rs#L1251) |
| `0x7F debugger` | Debugger instruction | Empty handler | Original no-op status not established | [mod.rs:844](../../crates/crysirror-tjs2/src/vm/mod.rs#L844) |

## TJS2 VM opcodes / inst.opcode=104..=106 \| 111

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x69` | Execute execute instruction branch | Handled | — | [mod.rs:1119](../../crates/crysirror-tjs2/src/vm/mod.rs#L1119) |
| `0x6A` | Execute execute instruction branch | Handled | — | [mod.rs:1120](../../crates/crysirror-tjs2/src/vm/mod.rs#L1120) |
| `0x6F` | Execute execute instruction branch | Handled | — | [mod.rs:1121](../../crates/crysirror-tjs2/src/vm/mod.rs#L1121) |

## TJS2 VM opcodes / inst.opcode=108 \| 109 \| 113

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `0x6D` | Execute execute instruction branch | Handled | — | [mod.rs:1142](../../crates/crysirror-tjs2/src/vm/mod.rs#L1142) |
| `0x71` | Execute execute instruction branch | Handled | — | [mod.rs:1143](../../crates/crysirror-tjs2/src/vm/mod.rs#L1143) |

## TextRenderBase default properties

| ID / API | Purpose | Status | Gap / condition | Source |
| --- | --- | --- | --- | --- |
| `TextRenderBase.defaultAlign` | Default Align markup property | Handled | Field types/defaults are defined in crysirror_text::markup::FIELDS | [text_render_plugin.rs:334](../../crates/crysirror-krkr/src/text_render_plugin.rs#L334) |
| `TextRenderBase.defaultBigFontSize` | Default BigFontSize markup property | Handled | Field types/defaults are defined in crysirror_text::markup::FIELDS | [text_render_plugin.rs:334](../../crates/crysirror-krkr/src/text_render_plugin.rs#L334) |
| `TextRenderBase.defaultBold` | Default Bold markup property | Handled | Field types/defaults are defined in crysirror_text::markup::FIELDS | [text_render_plugin.rs:334](../../crates/crysirror-krkr/src/text_render_plugin.rs#L334) |
| `TextRenderBase.defaultChColor` | Default ChColor markup property | Handled | Field types/defaults are defined in crysirror_text::markup::FIELDS | [text_render_plugin.rs:334](../../crates/crysirror-krkr/src/text_render_plugin.rs#L334) |
| `TextRenderBase.defaultEdge` | Default Edge markup property | Handled | Field types/defaults are defined in crysirror_text::markup::FIELDS | [text_render_plugin.rs:334](../../crates/crysirror-krkr/src/text_render_plugin.rs#L334) |
| `TextRenderBase.defaultEdgeColor` | Default EdgeColor markup property | Handled | Field types/defaults are defined in crysirror_text::markup::FIELDS | [text_render_plugin.rs:334](../../crates/crysirror-krkr/src/text_render_plugin.rs#L334) |
| `TextRenderBase.defaultFace` | Default Face markup property | Handled | Field types/defaults are defined in crysirror_text::markup::FIELDS | [text_render_plugin.rs:334](../../crates/crysirror-krkr/src/text_render_plugin.rs#L334) |
| `TextRenderBase.defaultFontSize` | Default FontSize markup property | Handled | Field types/defaults are defined in crysirror_text::markup::FIELDS | [text_render_plugin.rs:334](../../crates/crysirror-krkr/src/text_render_plugin.rs#L334) |
| `TextRenderBase.defaultItalic` | Default Italic markup property | Handled | Field types/defaults are defined in crysirror_text::markup::FIELDS | [text_render_plugin.rs:334](../../crates/crysirror-krkr/src/text_render_plugin.rs#L334) |
| `TextRenderBase.defaultLineSize` | Default LineSize markup property | Handled | Field types/defaults are defined in crysirror_text::markup::FIELDS | [text_render_plugin.rs:334](../../crates/crysirror-krkr/src/text_render_plugin.rs#L334) |
| `TextRenderBase.defaultLineSpacing` | Default LineSpacing markup property | Handled | Field types/defaults are defined in crysirror_text::markup::FIELDS | [text_render_plugin.rs:334](../../crates/crysirror-krkr/src/text_render_plugin.rs#L334) |
| `TextRenderBase.defaultPitch` | Default Pitch markup property | Handled | Field types/defaults are defined in crysirror_text::markup::FIELDS | [text_render_plugin.rs:334](../../crates/crysirror-krkr/src/text_render_plugin.rs#L334) |
| `TextRenderBase.defaultRubyOffset` | Default RubyOffset markup property | Handled | Field types/defaults are defined in crysirror_text::markup::FIELDS | [text_render_plugin.rs:334](../../crates/crysirror-krkr/src/text_render_plugin.rs#L334) |
| `TextRenderBase.defaultRubySize` | Default RubySize markup property | Handled | Field types/defaults are defined in crysirror_text::markup::FIELDS | [text_render_plugin.rs:334](../../crates/crysirror-krkr/src/text_render_plugin.rs#L334) |
| `TextRenderBase.defaultShadow` | Default Shadow markup property | Handled | Field types/defaults are defined in crysirror_text::markup::FIELDS | [text_render_plugin.rs:334](../../crates/crysirror-krkr/src/text_render_plugin.rs#L334) |
| `TextRenderBase.defaultShadowColor` | Default ShadowColor markup property | Handled | Field types/defaults are defined in crysirror_text::markup::FIELDS | [text_render_plugin.rs:334](../../crates/crysirror-krkr/src/text_render_plugin.rs#L334) |
| `TextRenderBase.defaultShadowDiff` | Default ShadowDiff markup property | Handled | Field types/defaults are defined in crysirror_text::markup::FIELDS | [text_render_plugin.rs:334](../../crates/crysirror-krkr/src/text_render_plugin.rs#L334) |
| `TextRenderBase.defaultSmallFontSize` | Default SmallFontSize markup property | Handled | Field types/defaults are defined in crysirror_text::markup::FIELDS | [text_render_plugin.rs:334](../../crates/crysirror-krkr/src/text_render_plugin.rs#L334) |
| `TextRenderBase.defaultValign` | Default Valign markup property | Handled | Field types/defaults are defined in crysirror_text::markup::FIELDS | [text_render_plugin.rs:334](../../crates/crysirror-krkr/src/text_render_plugin.rs#L334) |

## Subselectors and conditional dispatch

Patterns retain their source namespace and guards. `_` is the fallback of that table. Boolean/optional results follow the function's return contract. Call-site names identify the implementation to inspect, including indirect service calls.

### parser.rs / KagParser::capture_macro_body

```rust
fn capture_macro_body(&mut self, opening_tag: &Tag) -> Result<String>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `tag.tagname.as_str()` | `"endmacro"` | Local state/value operations | Handled | [2054](../../crates/crysirror-kag/src/parser.rs#L2054) |
| `tag.tagname.as_str()` | `_` | self.recorded_macro_fragment | Handled | [2058](../../crates/crysirror-kag/src/parser.rs#L2058) |

### parser.rs / KagParser::define_macro

```rust
fn define_macro(&mut self, tag: Tag) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name == "name" \|\| name == "tagname"` | Local state/value operations | Handled | [2013](../../crates/crysirror-kag/src/parser.rs#L2013) |

### parser.rs / KagParser::handle_condition_tag

```rust
fn handle_condition_tag(&mut self, tag: &Tag, host: &mut H) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `tag.tagname.as_str()` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [1940](../../crates/crysirror-kag/src/parser.rs#L1940) |

### parser.rs / KagParser::handle_special_tag

```rust
fn handle_special_tag(&mut self, tag: Tag, host: &mut H) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `tag.tagname.as_str()` | `_` | self.macros.contains_key, self.expand_macro | Handled | [1990](../../crates/crysirror-kag/src/parser.rs#L1990) |

### parser/ext.rs / KagParser::handle_ext_loop

```rust
fn handle_ext_loop(&mut self, tag: &Tag, host: &mut H) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under tag.tagname.as_str()="endwhile" \| "continue" \| "break"` | `tag.tagname != "endwhile" && !self.is_executing()` | Local state/value operations | Handled | [449](../../crates/crysirror-kag/src/parser/ext.rs#L449) |
| `condition; under tag.tagname.as_str()="endwhile" \| "continue" \| "break"` | `tag.tagname != "endwhile"` | self.expand_parameter_macros, self.apply_macro_arguments, self.resolve_local_arguments, self.process_cond_attr | Handled | [470](../../crates/crysirror-kag/src/parser/ext.rs#L470) |
| `condition; under tag.tagname.as_str()="endwhile" \| "continue" \| "break"` | `active && tag.tagname != "break"` | host.eval_void, host.eval_bool | Handled | [481](../../crates/crysirror-kag/src/parser/ext.rs#L481) |
| `condition; under tag.tagname.as_str()="endwhile" \| "continue" \| "break"` | `tag.tagname == "endwhile" && !cond` | self.ext.as_mut | Handled | [489](../../crates/crysirror-kag/src/parser/ext.rs#L489) |
| `tag.tagname.as_str()` | `"while"` | self.ext.as_ref, KagError::host, self.is_executing, self.validate_ext_macro_arguments, self.expand_parameter_macros | Handled | [402](../../crates/crysirror-kag/src/parser/ext.rs#L402) |
| `tag.tagname.as_str()` | `"endwhile" \| "continue" \| "break"` | self.is_executing, self.parse_error, self.condition_stack.len, self.expand_parameter_macros, self.apply_macro_arguments | Handled | [448](../../crates/crysirror-kag/src/parser/ext.rs#L448) |
| `tag.tagname.as_str()` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [508](../../crates/crysirror-kag/src/parser/ext.rs#L508) |

### parser/ext.rs / KagParser::handle_ext_tag

```rust
fn handle_ext_tag(&mut self, tag: &Tag, host: &mut H) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under tag.tagname.as_str()="pmacro"` | `ext.parameter_macros.len() >= 4096 && !ext.parameter_macros.contains_key(name)` | KagError::host | Unsupported: ExtKAGParser parameter macro limit | [562](../../crates/crysirror-kag/src/parser/ext.rs#L562) |
| `condition; under tag.tagname.as_str()="amacro" if self.is_exb()` | `aliases.len() >= 4096 && !aliases.contains_key(&name)` | KagError::host | Unsupported: KAGParserExb attribute alias limit | [579](../../crates/crysirror-kag/src/parser/ext.rs#L579) |
| `tag.tagname.as_str()` | `"localvar" \| "pushlocalvar" \| "poplocalvar" if self.uses_parameter_pairs()` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [516](../../crates/crysirror-kag/src/parser/ext.rs#L516) |
| `tag.tagname.as_str()` | `"localvar"` | host.sync_parser_state, host.local_variables | Handled | [517](../../crates/crysirror-kag/src/parser/ext.rs#L517) |
| `tag.tagname.as_str()` | `"pushlocalvar"` | self.push_ext_locals, self.ext.as_mut | Handled | [522](../../crates/crysirror-kag/src/parser/ext.rs#L522) |
| `tag.tagname.as_str()` | `"poplocalvar"` | self.local_variables_depth, self.local_scope_base, self.parse_error, self.ext.as_mut, host.sync_parser_state | Handled | [527](../../crates/crysirror-kag/src/parser/ext.rs#L527) |
| `tag.tagname.as_str()` | `"pmacro"` | self.is_ex, AttributeValue::Expression, AttributeValue::MacroArgument, self.ext.as_mut, KagError::host | Handled | [537](../../crates/crysirror-kag/src/parser/ext.rs#L537) |
| `tag.tagname.as_str()` | `"erasepmacro" if self.uses_parameter_pairs()` | self.required_attr_string, self.ext.as_mut, self.parse_error | Handled | [568](../../crates/crysirror-kag/src/parser/ext.rs#L568) |
| `tag.tagname.as_str()` | `"amacro" if self.is_exb()` | self.required_attr_string, self.ext.as_mut, KagError::host | Handled | [575](../../crates/crysirror-kag/src/parser/ext.rs#L575) |
| `tag.tagname.as_str()` | `"eraseamacro" if self.is_exb()` | self.required_attr_string, self.ext.as_mut, self.parse_error | Handled | [585](../../crates/crysirror-kag/src/parser/ext.rs#L585) |
| `tag.tagname.as_str()` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [592](../../crates/crysirror-kag/src/parser/ext.rs#L592) |

### parser/ext.rs / KagParser::validate_ext_condition

```rust
fn validate_ext_condition(&self, tag: &Tag) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!self.uses_parameter_pairs() && self.ext.is_some() && matches!( tag.tagname.as_str(), "elsif" \| "else" \| "endif" \| "endignore" )` | self.condition_stack.len, self.parse_error | Handled | [380](../../crates/crysirror-kag/src/parser/ext.rs#L380) |

### tyrano.rs / legacy_tag

```rust
fn legacy_tag(s: &str, generation: Generation) -> (String, Vec<Attribute>)
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `a[k] == "="` | Local state/value operations | Handled | [460](../../crates/crysirror-kag/src/tyrano.rs#L460) |
| `condition` | `k >= 1 && !a[k - 1].is_empty() && k + 1 < a.len() && !a[k + 1].is_empty()` | Local state/value operations | Handled | [461](../../crates/crysirror-kag/src/tyrano.rs#L461) |
| `condition` | `k >= 1 && !a[k - 1].is_empty()` | Local state/value operations | Handled | [467](../../crates/crysirror-kag/src/tyrano.rs#L467) |
| `condition` | `a[k].ends_with('=') && k + 1 < a.len() && !a[k + 1].is_empty()` | Local state/value operations | Handled | [471](../../crates/crysirror-kag/src/tyrano.rs#L471) |
| `condition` | `key == "*"` | String::new | Handled | [486](../../crates/crysirror-kag/src/tyrano.rs#L486) |

### tyrano.rs / set

```rust
fn set(attrs: &mut Vec<Attribute>, name: &str, value: String) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name == "*"` | Local state/value operations | Handled | [79](../../crates/crysirror-kag/src/tyrano.rs#L79) |

### tyrano.rs / Parser::make_tag

```rust
fn make_tag(&mut self, s: &str, line: usize, origin: TagOrigin) -> Tag
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name == "iscript"` | Local state/value operations | Handled | [290](../../crates/crysirror-kag/src/tyrano.rs#L290) |
| `condition` | `name == "endscript"` | Local state/value operations | Handled | [293](../../crates/crysirror-kag/src/tyrano.rs#L293) |
| `name.as_str()` | `"if"` | Local state/value operations | Handled | [298](../../crates/crysirror-kag/src/tyrano.rs#L298) |
| `name.as_str()` | `"elsif" \| "else"` | Local state/value operations | Handled | [302](../../crates/crysirror-kag/src/tyrano.rs#L302) |
| `name.as_str()` | `"endif"` | Local state/value operations | Handled | [303](../../crates/crysirror-kag/src/tyrano.rs#L303) |
| `name.as_str()` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [308](../../crates/crysirror-kag/src/tyrano.rs#L308) |

### adapter.rs / KrkrVm::enqueue_timers

```rust
fn enqueue_timers(&mut self, now: u64) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `mode` | `1` | Local state/value operations | Handled | [689](../../crates/crysirror-krkr/src/adapter.rs#L689) |
| `mode` | `2` | Local state/value operations | Handled | [690](../../crates/crysirror-krkr/src/adapter.rs#L690) |
| `mode` | `_` | Local state/value operations | Handled | [691](../../crates/crysirror-krkr/src/adapter.rs#L691) |

### adapter.rs / KrkrVm::execute

```rust
fn execute(&mut self, h: &mut dyn HostServices, input: InputFrame) -> Result<VmYield>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `kind == 1 && !self .rt .as_ref() .unwrap() .host() .timers .get(&id) .is_some_and(\|t\| t.enabled && t.interval != 0)` | Local state/value operations | Handled | [960](../../crates/crysirror-krkr/src/adapter.rs#L960) |
| `condition` | `kind==3` | crate::layer_movie::take_event, self.rt.as_mut, self.events.entry | Handled | [972](../../crates/crysirror-krkr/src/adapter.rs#L972) |
| `kind` | `0` | Local state/value operations | Handled | [980](../../crates/crysirror-krkr/src/adapter.rs#L980) |
| `kind` | `1` | Local state/value operations | Handled | [981](../../crates/crysirror-krkr/src/adapter.rs#L981) |
| `kind` | `2` | Local state/value operations | Handled | [982](../../crates/crysirror-krkr/src/adapter.rs#L982) |
| `kind` | `_` | Local state/value operations | Handled | [983](../../crates/crysirror-krkr/src/adapter.rs#L983) |
| `condition` | `has_member(rt, ObjectHandle(id), "onPaint")` | self.call | Handled | [1059](../../crates/crysirror-krkr/src/adapter.rs#L1059) |

### adapter.rs / KrkrVm::hit_candidate

```rust
fn hit_candidate(&mut self, id: usize, lx: i64, ly: i64) -> Result<Option<bool>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!rt.object_member(ObjectHandle(id), "__lp_enabled").is_truthy()` | Local state/value operations | Handled | [550](../../crates/crysirror-krkr/src/adapter.rs#L550) |
| `condition` | `kind == 1` | Local state/value operations | Handled | [567](../../crates/crysirror-krkr/src/adapter.rs#L567) |
| `condition; under receiver=else: kind == 1` | `kind == 0` | i64::from | Handled | [572](../../crates/crysirror-krkr/src/adapter.rs#L572) |
| `condition; under receiver=else: kind == 1 / receiver=kind == 0` | `layer.kind == 1` | Local state/value operations | Handled | [583](../../crates/crysirror-krkr/src/adapter.rs#L583) |

### alpha_movie.rs / drive

```rust
fn drive(rt: &mut Rt, host: &mut dyn HostServices, client: ClientId) -> anyhow::Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `host.media_request(client, MediaRequest::Stop { id: media }); under request=Request::Stop(id)` | `Ok(_) \| Err(crysirror_core::Error::NotFound)` | Local state/value operations | Empty handler: Original no-op status not established | [280](../../crates/crysirror-krkr/src/alpha_movie.rs#L280) |
| `host.media_request(client, MediaRequest::Stop { id: media }); under request=Request::Stop(id)` | `Err(e) if e.to_string().contains("media handle not found")` | Local state/value operations | Empty handler: Original no-op status not established | [281](../../crates/crysirror-krkr/src/alpha_movie.rs#L281) |
| `host.media_request(client, MediaRequest::Stop { id: media }); under request=Request::Stop(id)` | `Err(e)` | Local state/value operations | Unsupported: Unconditional rejection | [282](../../crates/crysirror-krkr/src/alpha_movie.rs#L282) |

### async_trigger.rs / install

```rust
fn install(rt: &mut Rt) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `rt.object_member(h, "mode").to_integer()?` | `0` | Local state/value operations | Handled | [36](../../crates/crysirror-krkr/src/async_trigger.rs#L36) |
| `rt.object_member(h, "mode").to_integer()?` | `1` | Local state/value operations | Handled | [37](../../crates/crysirror-krkr/src/async_trigger.rs#L37) |
| `rt.object_member(h, "mode").to_integer()?` | `2` | Local state/value operations | Handled | [38](../../crates/crysirror-krkr/src/async_trigger.rs#L38) |
| `rt.object_member(h, "mode").to_integer()?` | `_` | TjsError::runtime | Unsupported: invalid AsyncTrigger.mode | [39](../../crates/crysirror-krkr/src/async_trigger.rs#L39) |

### audio_plugin.rs / link

```rust
fn link(rt: &mut Rt, name: &str) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"kropus.dll" \| "wuopus.dll"` | Local state/value operations | Handled | [9](../../crates/crysirror-krkr/src/audio_plugin.rs#L9) |
| `name` | `"wuvorbis.dll"` | Local state/value operations | Handled | [10](../../crates/crysirror-krkr/src/audio_plugin.rs#L10) |
| `name` | `"wumsadp.dll"` | Local state/value operations | Handled | [11](../../crates/crysirror-krkr/src/audio_plugin.rs#L11) |
| `name` | `"wutcwf.dll"` | Local state/value operations | Handled | [12](../../crates/crysirror-krkr/src/audio_plugin.rs#L12) |
| `name` | `_` | TjsError::runtime | Unsupported: unknown native audio codec module | [13](../../crates/crysirror-krkr/src/audio_plugin.rs#L13) |

### classic_device.rs / validate

```rust
fn validate(rt: &Rt, window: H, d: H) -> Result<Option<[i64; 2]>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `rt .object_class_infos(d) .iter() .any(\|name\| name == "DrawDeviceD3D" \|\| name == "Irrlicht.DrawDevice")` | TjsError::runtime | Handled | [37](../../crates/crysirror-krkr/src/classic_device.rs#L37) |
| `condition` | `owner(rt, d).is_some_and(\|id\| id != window.0)` | TjsError::runtime | Unsupported: DrawDeviceD3D already attached | [42](../../crates/crysirror-krkr/src/classic_device.rs#L42) |

### classic_plugins.rs / install

```rust
fn install(rt: &mut Rt, name: &str) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"base64.dll"` | V::String, TjsError::runtime, crate::binary_stream::commit, crate::plugin_ports::scripts_ex::md5_hex | Handled | [37](../../crates/crysirror-krkr/src/classic_plugins.rs#L37) |
| `name` | `"encode.dll"` | TjsError::invalid_param, TjsError::runtime, V::Octet, V::String | Handled | [54](../../crates/crysirror-krkr/src/classic_plugins.rs#L54) |
| `name` | `"qrcode.dll"` | encoding_rs::SHIFT_JIS.encode, crysirror_image::qrcode::qr_shift_jis, crate::psbfile_plugin::defer_rgba, V::String | Handled | [76](../../crates/crysirror-krkr/src/classic_plugins.rs#L76) |
| `name` | `"imgsav.dll" \| "imagesaver.dll"` | TjsError::runtime, crate::image_api::save_layer_image | Handled | [99](../../crates/crysirror-krkr/src/classic_plugins.rs#L99) |
| `name` | `"registory.dll" \| "registry.dll"` | crate::system_ex::install_registry | Handled | [111](../../crates/crysirror-krkr/src/classic_plugins.rs#L111) |
| `name` | `"getabout.dll"` | Local state/value operations | Handled | [114](../../crates/crysirror-krkr/src/classic_plugins.rs#L114) |
| `name` | `"adjustmoni.dll"` | Local state/value operations | Handled | [121](../../crates/crysirror-krkr/src/classic_plugins.rs#L121) |
| `name` | `"wmrdump.dll"` | TjsError::invalid_param, V::Integer, crate::messenger::id | Handled | [124](../../crates/crysirror-krkr/src/classic_plugins.rs#L124) |
| `name` | `"tasktray.dll"` | Local state/value operations | Handled | [143](../../crates/crysirror-krkr/src/classic_plugins.rs#L143) |
| `name` | `"htmlhelp.dll"` | Local state/value operations | Handled | [144](../../crates/crysirror-krkr/src/classic_plugins.rs#L144) |
| `name` | `"wsh.dll"` | TjsError::invalid_param, TjsError::runtime, crate::script_plugins::wsh_js | Partial: unsupported WSH language {language} | [148](../../crates/crysirror-krkr/src/classic_plugins.rs#L148) |
| `name` | `_` | TjsError::invalid_param | Unsupported: Unconditional rejection | [202](../../crates/crysirror-krkr/src/classic_plugins.rs#L202) |

### d2d_view.rs / attach

```rust
fn attach(rt: &mut Rt, window: ObjectHandle, layer: ObjectHandle) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `key` | `"visible"` | i64::from | Handled | [115](../../crates/crysirror-krkr/src/d2d_view.rs#L115) |
| `key` | `"opacity"` | Local state/value operations | Handled | [116](../../crates/crysirror-krkr/src/d2d_view.rs#L116) |
| `key` | `"order"` | Local state/value operations | Handled | [117](../../crates/crysirror-krkr/src/d2d_view.rs#L117) |
| `key` | `_` | Local state/value operations | Handled | [118](../../crates/crysirror-krkr/src/d2d_view.rs#L118) |
| `key` | `"visible"` | Local state/value operations | Handled | [125](../../crates/crysirror-krkr/src/d2d_view.rs#L125) |
| `key` | `"opacity"` | Local state/value operations | Handled | [126](../../crates/crysirror-krkr/src/d2d_view.rs#L126) |
| `key` | `"order"` | Local state/value operations | Handled | [127](../../crates/crysirror-krkr/src/d2d_view.rs#L127) |
| `key` | `_` | Local state/value operations | Handled | [128](../../crates/crysirror-krkr/src/d2d_view.rs#L128) |

### d2d_view.rs / sync_window_zoom

```rust
fn sync_window_zoom(rt: &mut Rt, window: ObjectHandle) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `rt.object_member(window, key)` | `Variant::Integer(n) if n > 0` | Local state/value operations | Handled | [52](../../crates/crysirror-krkr/src/d2d_view.rs#L52) |
| `rt.object_member(window, key)` | `_` | Local state/value operations | Handled | [53](../../crates/crysirror-krkr/src/d2d_view.rs#L53) |

### draw_plugin.rs / draw_figure

```rust
fn draw_figure(rt: &mut Rt, t: Option<ObjectHandle>, name: &str, a: Vec<Variant>) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name == "drawPath"` | Local state/value operations | Handled | [563](../../crates/crysirror-krkr/src/draw_plugin.rs#L563) |

### draw_plugin.rs / draw_text

```rust
fn draw_text(rt: &mut Rt, t: Option<ObjectHandle>, name: &str, a: Vec<Variant>) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name == "drawPathString"` | Vec::new, Paint::Pen | Handled | [675](../../crates/crysirror-krkr/src/draw_plugin.rs#L675) |

### draw_plugin.rs / figure

```rust
fn figure(rt: &Rt, name: &str, a: &[Variant]) -> Result<Vec<Vec<C>>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under name="drawArc" \| "drawPie"` | `name == "drawArc"` | vector::gdi_arc | Handled | [338](../../crates/crysirror-krkr/src/draw_plugin.rs#L338) |
| `condition; under name="drawClosedCurve" \| "drawClosedCurve2"` | `name == "drawClosedCurve"` | Local state/value operations | Handled | [350](../../crates/crysirror-krkr/src/draw_plugin.rs#L350) |
| `condition; under name="drawClosedCurve" \| "drawClosedCurve2"` | `name == "drawClosedCurve"` | Local state/value operations | Handled | [351](../../crates/crysirror-krkr/src/draw_plugin.rs#L351) |
| `condition; under name="drawCurve" \| "drawCurve2"` | `name == "drawCurve"` | Local state/value operations | Handled | [355](../../crates/crysirror-krkr/src/draw_plugin.rs#L355) |
| `condition; under name="drawCurve" \| "drawCurve2"` | `name == "drawCurve"` | Local state/value operations | Handled | [356](../../crates/crysirror-krkr/src/draw_plugin.rs#L356) |
| `name` | `"drawArc" \| "drawPie"` | vector::gdi_arc, vector::gdi_pie | Handled | [334](../../crates/crysirror-krkr/src/draw_plugin.rs#L334) |
| `name` | `"drawBezier"` | vector::gdi_beziers | Handled | [340](../../crates/crysirror-krkr/src/draw_plugin.rs#L340) |
| `name` | `"drawBeziers"` | vector::gdi_beziers | Handled | [345](../../crates/crysirror-krkr/src/draw_plugin.rs#L345) |
| `name` | `"drawClosedCurve" \| "drawClosedCurve2"` | vector::gdi_closed_curve | Handled | [349](../../crates/crysirror-krkr/src/draw_plugin.rs#L349) |
| `name` | `"drawCurve" \| "drawCurve2"` | vector::gdi_curve | Handled | [354](../../crates/crysirror-krkr/src/draw_plugin.rs#L354) |
| `name` | `"drawCurve3"` | vector::gdi_curve | Handled | [359](../../crates/crysirror-krkr/src/draw_plugin.rs#L359) |
| `name` | `"drawEllipse"` | vector::gdi_ellipse | Handled | [367](../../crates/crysirror-krkr/src/draw_plugin.rs#L367) |
| `name` | `"drawLine"` | vector::gdi_lines | Handled | [371](../../crates/crysirror-krkr/src/draw_plugin.rs#L371) |
| `name` | `"drawLines"` | vector::gdi_lines | Handled | [375](../../crates/crysirror-krkr/src/draw_plugin.rs#L375) |
| `name` | `"drawPolygon"` | vector::gdi_polygon | Handled | [379](../../crates/crysirror-krkr/src/draw_plugin.rs#L379) |
| `name` | `"drawRectangle"` | vector::gdi_rectangle | Handled | [383](../../crates/crysirror-krkr/src/draw_plugin.rs#L383) |
| `name` | `"drawRectangles"` | Local state/value operations | Handled | [387](../../crates/crysirror-krkr/src/draw_plugin.rs#L387) |
| `name` | `_` | Local state/value operations | Unsupported: GDI+ figure profile | [391](../../crates/crysirror-krkr/src/draw_plugin.rs#L391) |

### draw_plugin.rs / finish_draw

```rust
fn finish_draw(rt: &mut Rt, id: usize) -> anyhow::Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `h.0 != id` | Local state/value operations | Handled | [436](../../crates/crysirror-krkr/src/draw_plugin.rs#L436) |

### draw_plugin.rs / image_member

```rust
fn image_member(rt: &mut Rt, t: Option<ObjectHandle>, name: &str, a: Vec<Variant>) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under name=_` | `a[5].is_truthy()` | Local state/value operations | Handled | [854](../../crates/crysirror-krkr/src/draw_plugin.rs#L854) |
| `name` | `"drawImage"` | Local state/value operations | Handled | [825](../../crates/crysirror-krkr/src/draw_plugin.rs#L825) |
| `name` | `"drawImageRect"` | Local state/value operations | Handled | [836](../../crates/crysirror-krkr/src/draw_plugin.rs#L836) |
| `name` | `"drawImageStretch"` | Local state/value operations | Handled | [842](../../crates/crysirror-krkr/src/draw_plugin.rs#L842) |
| `name` | `_` | Local state/value operations | Handled | [849](../../crates/crysirror-krkr/src/draw_plugin.rs#L849) |

### draw_plugin.rs / install_layer

```rust
fn install_layer(rt: &mut Rt, layer: ObjectHandle, flavor: Flavor) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name == "measureStringInternal" && !text.is_empty()` | Local state/value operations | Handled | [994](../../crates/crysirror-krkr/src/draw_plugin.rs#L994) |
| `a[8].to_integer()?` | `0` | Local state/value operations | Handled | [1018](../../crates/crysirror-krkr/src/draw_plugin.rs#L1018) |
| `a[8].to_integer()?` | `1` | Local state/value operations | Handled | [1018](../../crates/crysirror-krkr/src/draw_plugin.rs#L1018) |
| `a[8].to_integer()?` | `2` | Local state/value operations | Handled | [1018](../../crates/crysirror-krkr/src/draw_plugin.rs#L1018) |
| `a[8].to_integer()?` | `3` | Local state/value operations | Handled | [1019](../../crates/crysirror-krkr/src/draw_plugin.rs#L1019) |
| `a[8].to_integer()?` | `4` | Local state/value operations | Handled | [1019](../../crates/crysirror-krkr/src/draw_plugin.rs#L1019) |
| `a[8].to_integer()?` | `_` | Local state/value operations | Unsupported: invalid layerExVector text wrap mode | [1020](../../crates/crysirror-krkr/src/draw_plugin.rs#L1020) |
| `condition` | `name.starts_with("reset")` | Local state/value operations | Handled | [1056](../../crates/crysirror-krkr/src/draw_plugin.rs#L1056) |
| `condition` | `name.starts_with("set")` | Local state/value operations | Handled | [1058](../../crates/crysirror-krkr/src/draw_plugin.rs#L1058) |
| `condition` | `!matches!(object_arg(&a[0]), Some(_))` | Local state/value operations | Handled | [1060](../../crates/crysirror-krkr/src/draw_plugin.rs#L1060) |
| `condition` | `name.starts_with("translate")` | vector::translation | Handled | [1065](../../crates/crysirror-krkr/src/draw_plugin.rs#L1065) |
| `condition` | `name.starts_with("scale")` | vector::scaling | Handled | [1068](../../crates/crysirror-krkr/src/draw_plugin.rs#L1068) |
| `condition` | `name.contains("View")` | Local state/value operations | Handled | [1076](../../crates/crysirror-krkr/src/draw_plugin.rs#L1076) |
| `condition` | `name.starts_with("set") \|\| name.starts_with("reset")` | Local state/value operations | Handled | [1079](../../crates/crysirror-krkr/src/draw_plugin.rs#L1079) |
| `condition` | `name.contains("View") && let Err(error) = record::redraw(rt, h)` | Local state/value operations | Unsupported: Unconditional rejection | [1080](../../crates/crysirror-krkr/src/draw_plugin.rs#L1080) |
| `condition` | `!(0..=4).contains(&mode)` | Local state/value operations | Unsupported: GDI+ smoothing mode outside Default..AntiAlias / shared vector antialias policy | [1111](../../crates/crysirror-krkr/src/draw_plugin.rs#L1111) |

### draw_plugin.rs / load_image

```rust
fn load_image(rt: &mut Rt, name: &str) -> Result<Img>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name.rsplit_once('.').is_some_and(\|(_, ext)\| ext.eq_ignore_ascii_case("emf")) \|\| rt.host().storage()?.save_exists(name)` | record::metafile | Handled | [274](../../crates/crysirror-krkr/src/draw_plugin.rs#L274) |
| `condition` | `rt.host().can_suspend && !images.prepare_metadata(&path).map_err(\|e\| TjsError::runtime(format!("cannot open:{name}: {e}")))?` | TjsError::resource_pending | Unsupported: waiting for decoded image metadata | [291](../../crates/crysirror-krkr/src/draw_plugin.rs#L291) |

### draw_plugin.rs / State::invalidate

```rust
fn invalidate(&mut self, id: usize) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.after_draw.is_some_and(\|(h, _)\| h.0 == id)` | Local state/value operations | Handled | [114](../../crates/crysirror-krkr/src/draw_plugin.rs#L114) |

### draw_plugin/agg.rs / install

```rust
fn install(rt: &mut Rt) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `kind != "SVG"` | TjsError::runtime | Unsupported: failed to create {kind} | [107](../../crates/crysirror-krkr/src/draw_plugin/agg.rs#L107) |

### draw_plugin/classes.rs / install_image

```rust
fn install_image(rt: &mut Rt, h: ObjectHandle, flavor: Flavor) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `code & 1 != 0` | Local state/value operations | Handled | [344](../../crates/crysirror-krkr/src/draw_plugin/classes.rs#L344) |

### draw_plugin/classes.rs / install_path

```rust
fn install_path(rt: &mut Rt, h: ObjectHandle, flavor: Flavor) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `p.commands.len() >= 8192` | Local state/value operations | Unsupported: Path command budget | [532](../../crates/crysirror-krkr/src/draw_plugin/classes.rs#L532) |
| `condition` | `name == "drawPath"` | Local state/value operations | Handled | [543](../../crates/crysirror-krkr/src/draw_plugin/classes.rs#L543) |

### draw_plugin/classes.rs / rect_object

```rust
fn rect_object(rt: &mut Rt, r: [f32; 4]) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(c) = object_arg(&a[0])` | Local state/value operations | Handled | [115](../../crates/crysirror-krkr/src/draw_plugin/classes.rs#L115) |

### draw_plugin/gdiplus.rs / draw

```rust
fn draw(rt: &mut Rt, t: Option<ObjectHandle>, name: &str, a: Vec<Variant>) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name.ends_with("Bezier")` | Local state/value operations | Handled | [72](../../crates/crysirror-krkr/src/draw_plugin/gdiplus.rs#L72) |
| `condition` | `name == "drawBeziers"` | Local state/value operations | Handled | [72](../../crates/crysirror-krkr/src/draw_plugin/gdiplus.rs#L72) |
| `condition` | `name.starts_with("fill")` | Paint::Fill | Handled | [78](../../crates/crysirror-krkr/src/draw_plugin/gdiplus.rs#L78) |
| `name` | `"drawEllipse" \| "fillEllipse"` | vector::gdi_ellipse | Handled | [85](../../crates/crysirror-krkr/src/draw_plugin/gdiplus.rs#L85) |
| `name` | `"drawRectangle" \| "fillRectangle"` | vector::gdi_rectangle | Handled | [86](../../crates/crysirror-krkr/src/draw_plugin/gdiplus.rs#L86) |
| `name` | `"drawLine"` | vector::gdi_lines | Handled | [87](../../crates/crysirror-krkr/src/draw_plugin/gdiplus.rs#L87) |
| `name` | `"drawBezier"` | vector::gdi_beziers | Handled | [88](../../crates/crysirror-krkr/src/draw_plugin/gdiplus.rs#L88) |
| `name` | `_` | super::list, super::member, vector::gdi_beziers | Handled | [92](../../crates/crysirror-krkr/src/draw_plugin/gdiplus.rs#L92) |

### draw_plugin/paint.rs / spread

```rust
fn spread(mode: i64) -> VectorSpread
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `mode` | `1..=3` | Local state/value operations | Handled | [124](../../crates/crysirror-krkr/src/draw_plugin/paint.rs#L124) |
| `mode` | `_` | Local state/value operations | Handled | [125](../../crates/crysirror-krkr/src/draw_plugin/paint.rs#L125) |

### draw_plugin/paint.rs / wrap

```rust
fn wrap(mode: i64) -> Result<VectorWrap>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `mode` | `0` | Local state/value operations | Handled | [50](../../crates/crysirror-krkr/src/draw_plugin/paint.rs#L50) |
| `mode` | `1` | Local state/value operations | Handled | [51](../../crates/crysirror-krkr/src/draw_plugin/paint.rs#L51) |
| `mode` | `2` | Local state/value operations | Handled | [52](../../crates/crysirror-krkr/src/draw_plugin/paint.rs#L52) |
| `mode` | `3` | Local state/value operations | Handled | [53](../../crates/crysirror-krkr/src/draw_plugin/paint.rs#L53) |
| `mode` | `4` | Local state/value operations | Handled | [54](../../crates/crysirror-krkr/src/draw_plugin/paint.rs#L54) |
| `mode` | `_` | Local state/value operations | Unsupported: invalid WrapMode | [55](../../crates/crysirror-krkr/src/draw_plugin/paint.rs#L55) |

### edit_dialog.rs / build_template

```rust
fn build_template(rt:&mut Rt,owner:ObjectHandle,modeless:bool) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `button && matches!(id, 1 \| 2)` | Local state/value operations | Handled | [458](../../crates/crysirror-krkr/src/edit_dialog.rs#L458) |
| `condition` | `id == 1` | Local state/value operations | Handled | [459](../../crates/crysirror-krkr/src/edit_dialog.rs#L459) |
| `condition` | `parts.len() <= 5 && kind == "text_field" && row <= 1 && !controls.iter().any(\|c: &Control\| c.field)` | Local state/value operations | Handled | [461](../../crates/crysirror-krkr/src/edit_dialog.rs#L461) |
| `condition` | `enabled && !readonly && kind != "label" && (focus.is_none() \|\| field && !controls .iter() .any(\|c: &Control\| c.field && c.enabled && !c.readonly))` | Local state/value operations | Handled | [483](../../crates/crysirror-krkr/src/edit_dialog.rs#L483) |
| `kind` | `"text_field"` | Local state/value operations | Handled | [497](../../crates/crysirror-krkr/src/edit_dialog.rs#L497) |
| `kind` | `"label"` | Local state/value operations | Handled | [498](../../crates/crysirror-krkr/src/edit_dialog.rs#L498) |
| `kind` | `_` | Local state/value operations | Handled | [499](../../crates/crysirror-krkr/src/edit_dialog.rs#L499) |

### edit_dialog.rs / item

```rust
fn item(
    rt: &mut Rt,
    this: Option<ObjectHandle>,
    args: Vec<Variant>,
    name: &str,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name == "getItemID"` | Variant::Integer, modeless::find, i64::from | Handled | [170](../../crates/crysirror-krkr/src/edit_dialog.rs#L170) |
| `condition` | `name == "setItemInt"` | Local state/value operations | Handled | [177](../../crates/crysirror-krkr/src/edit_dialog.rs#L177) |
| `condition` | `name == "getItemInt"` | Variant::Integer | Handled | [180](../../crates/crysirror-krkr/src/edit_dialog.rs#L180) |
| `condition; under name="setItemPos" \| "setItemSize"` | `name == "setItemPos"` | Local state/value operations | Handled | [203](../../crates/crysirror-krkr/src/edit_dialog.rs#L203) |
| `condition; under name=_` | `let Some(i) = ["getItemLeft", "getItemTop", "getItemWidth", "getItemHeight"] .iter() .position(\|&key\| key == name)` | Variant::Integer | Handled | [213](../../crates/crysirror-krkr/src/edit_dialog.rs#L213) |
| `name` | `"isExistentItem"` | Variant::Integer | Handled | [190](../../crates/crysirror-krkr/src/edit_dialog.rs#L190) |
| `name` | `"getItem"` | Variant::Integer, i64::from | Handled | [191](../../crates/crysirror-krkr/src/edit_dialog.rs#L191) |
| `name` | `"getItemEnabled"` | Variant::Integer, i64::from | Handled | [192](../../crates/crysirror-krkr/src/edit_dialog.rs#L192) |
| `name` | `"setItemFocus" if c.enabled && !c.readonly && c.interactive` | Local state/value operations | Handled | [193](../../crates/crysirror-krkr/src/edit_dialog.rs#L193) |
| `name` | `"setItemEnabled"` | Local state/value operations | Handled | [196](../../crates/crysirror-krkr/src/edit_dialog.rs#L196) |
| `name` | `"setItemPos" \| "setItemSize"` | Local state/value operations | Handled | [201](../../crates/crysirror-krkr/src/edit_dialog.rs#L201) |
| `name` | `_` | Variant::Integer | Handled | [212](../../crates/crysirror-krkr/src/edit_dialog.rs#L212) |

### edit_dialog.rs / poll

```rust
fn poll(
    rt: &mut Rt,
    host: &mut dyn HostServices,
    client: ClientId,
) -> anyhow::Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `std::mem::take(&mut rt.host_mut().user_close_pending) \|\| events.iter().any(\|e\| e.kind == "cancel")` | Local state/value operations | Handled | [589](../../crates/crysirror-krkr/src/edit_dialog.rs#L589) |
| `condition` | `sheet && let Some(event)=events.iter().find(\|e\|e.kind=="activate"&&(root+300..root+305).contains(&e.widget.id))` | sheet::command | Handled | [597](../../crates/crysirror-krkr/src/edit_dialog.rs#L597) |

### edit_dialog.rs / read_command

```rust
fn read_command(rt:&mut Rt,host:&mut dyn HostServices,client:ClientId,owner:ObjectHandle,default:i64,events:&[UiEvent],mut button:Option<i64>) -> anyhow::Result<Option<i64>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `button.is_none() && c.interactive && !c.field && let Some(e) = events.iter().find(\|e\| { e.widget.id == c.widget && matches!(e.kind.as_str(), "activate" \| "change") })` | i64::from | Handled | [677](../../crates/crysirror-krkr/src/edit_dialog.rs#L677) |
| `condition` | `e.kind == "change"` | i64::from | Handled | [685](../../crates/crysirror-krkr/src/edit_dialog.rs#L685) |

### edit_dialog.rs / send_item_message

```rust
fn send_item_message(
    rt: &mut Rt,
    this: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!matches!(msg,0xc..=0xe\|0xf0\|0xf1) && control(rt,owner,id).is_some_and(\|c\|c.custom.is_some())` | custom::message | Handled | [239](../../crates/crysirror-krkr/src/edit_dialog.rs#L239) |
| `condition` | `msg>=0x400 && control(rt,owner,id).is_some_and(\|c\|c.panel.is_some())` | panels::message | Handled | [242](../../crates/crysirror-krkr/src/edit_dialog.rs#L242) |
| `condition` | `msg>=0x400 && control(rt,owner,id).is_some_and(\|c\|c.strip.is_some())` | strip::message | Handled | [245](../../crates/crysirror-krkr/src/edit_dialog.rs#L245) |
| `condition` | `msg>=0x400 && control(rt,owner,id).is_some_and(\|c\|!matches!(c.common,common::Common::None))` | common::message | Handled | [249](../../crates/crysirror-krkr/src/edit_dialog.rs#L249) |
| `condition` | `control(rt,owner,id).is_some_and(\|c\|c.tab) && matches!(msg,0x1300..=0x13ff\|0x2005\|0x2006)` | lists::tabs::message | Handled | [252](../../crates/crysirror-krkr/src/edit_dialog.rs#L252) |

### edit_dialog/blob.rs / access

```rust
fn access(
    rt: &mut Rt,
    this: Option<ObjectHandle>,
    args: Vec<Variant>,
    name: &str,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `kind` | `"Byte"` | Local state/value operations | Handled | [110](../../crates/crysirror-krkr/src/edit_dialog/blob.rs#L110) |
| `kind` | `"Word"` | Local state/value operations | Handled | [111](../../crates/crysirror-krkr/src/edit_dialog/blob.rs#L111) |
| `kind` | `"DWordLong"` | Local state/value operations | Handled | [112](../../crates/crysirror-krkr/src/edit_dialog/blob.rs#L112) |
| `kind` | `_` | Local state/value operations | Handled | [113](../../crates/crysirror-krkr/src/edit_dialog/blob.rs#L113) |
| `condition` | `kind == "Text"` | Local state/value operations | Unsupported: Unconditional rejection | [116](../../crates/crysirror-krkr/src/edit_dialog/blob.rs#L116) |
| `condition` | `name.starts_with("get")` | Local state/value operations | Handled | [123](../../crates/crysirror-krkr/src/edit_dialog/blob.rs#L123) |
| `condition` | `name.starts_with("get")` | Variant::String, Variant::Integer, i64::from_le_bytes | Handled | [136](../../crates/crysirror-krkr/src/edit_dialog/blob.rs#L136) |
| `condition` | `kind == "Text"` | Variant::String | Handled | [137](../../crates/crysirror-krkr/src/edit_dialog/blob.rs#L137) |
| `condition` | `kind == "Text"` | Variant::String | Handled | [144](../../crates/crysirror-krkr/src/edit_dialog/blob.rs#L144) |

### edit_dialog/callbacks.rs / invoke

```rust
fn invoke(rt: &mut Rt, h: ObjectHandle, name: &str, msg: i64, word: i64) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name == "onCommand" && !rt.object_member(h, "__picker").is_truthy() && let Some(c) = control(rt, h, word & 65535)` | i64::from, Variant::Octet, NativeArgCount::AtLeast, blob::access | Handled | [9](../../crates/crysirror-krkr/src/edit_dialog/callbacks.rs#L9) |

### edit_dialog/color.rs / choose

```rust
fn choose(rt: &mut Rt, _: Option<ObjectHandle>, args: Vec<Variant>) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under id=1 \| 2` | `id == 1 && custom && let Some(p) = palette && rt.array_elements(p).is_some()` | Variant::Integer | Handled | [102](../../crates/crysirror-krkr/src/edit_dialog/color.rs#L102) |
| `id` | `1 \| 2` | Variant::Integer | Handled | [100](../../crates/crysirror-krkr/src/edit_dialog/color.rs#L100) |
| `id` | `10..=12` | Local state/value operations | Handled | [119](../../crates/crysirror-krkr/src/edit_dialog/color.rs#L119) |
| `id` | `100..=115` | Local state/value operations | Handled | [126](../../crates/crysirror-krkr/src/edit_dialog/color.rs#L126) |
| `id` | `_` | Local state/value operations | Handled | [127](../../crates/crysirror-krkr/src/edit_dialog/color.rs#L127) |

### edit_dialog/common.rs / Common::commit_text

```rust
fn commit_text(&mut self, value: &str) -> Option<String>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `code == 0` | Local state/value operations | Handled | [121](../../crates/crysirror-krkr/src/edit_dialog/common.rs#L121) |

### edit_dialog/common.rs / Common::new

```rust
fn new(name: &str, text: &mut String) -> Self
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"sysipaddress32"` | Self::Ip | Handled | [50](../../crates/crysirror-krkr/src/edit_dialog/common.rs#L50) |
| `name` | `"msctls_hotkey32"` | Local state/value operations | Handled | [51](../../crates/crysirror-krkr/src/edit_dialog/common.rs#L51) |
| `name` | `"msctls_updown32"` | Local state/value operations | Handled | [56](../../crates/crysirror-krkr/src/edit_dialog/common.rs#L56) |
| `name` | `"msctls_statusbar32"` | Local state/value operations | Handled | [61](../../crates/crysirror-krkr/src/edit_dialog/common.rs#L61) |
| `name` | `"comboboxex32"` | Self::Combo | Handled | [66](../../crates/crysirror-krkr/src/edit_dialog/common.rs#L66) |
| `name` | `"sysmonthcal32" \| "sysdatetimepick32"` | Local::now, String::new, Self::Date | Handled | [67](../../crates/crysirror-krkr/src/edit_dialog/common.rs#L67) |
| `name` | `_` | Local state/value operations | Handled | [87](../../crates/crysirror-krkr/src/edit_dialog/common.rs#L87) |

### edit_dialog/controls.rs / call

```rust
fn call(
    rt: &mut Rt,
    this: Option<ObjectHandle>,
    args: Vec<Variant>,
    name: &str,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name == "setItemBitmap"` | Variant::Integer, crate::menus::control_bitmap | Handled | [42](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L42) |
| `name` | `"getScrollInfo"` | Scroll::default | Handled | [65](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L65) |
| `name` | `"setScrollInfo"` | Local state/value operations | Handled | [66](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L66) |
| `name` | `_` | Variant::Integer | Handled | [67](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L67) |
| `condition; under name="getItemLong" \| "setItemLong"` | `name == "setItemLong"` | TjsError::runtime | Handled | [99](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L99) |
| `name` | `"getScrollInfo"` | Local state/value operations | Handled | [78](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L78) |
| `name` | `"setScrollInfo"` | Local state/value operations | Handled | [82](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L82) |
| `name` | `"getItemLong" \| "setItemLong"` | TjsError::runtime, Variant::Integer | Handled | [96](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L96) |
| `name` | `"getCurSel"` | Variant::Integer | Handled | [123](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L123) |
| `name` | `_` | Local state/value operations | Handled | [124](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L124) |
| `condition; under name="insertTab" \| "insertMessage"` | `name == "insertMessage"` | Local state/value operations | Handled | [144](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L144) |
| `name` | `"insertTab" \| "insertMessage"` | TjsError::runtime, Default::default | Handled | [132](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L132) |
| `name` | `"deleteTab"` | Local state/value operations | Handled | [148](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L148) |
| `name` | `"deleteAllTab"` | Local state/value operations | Handled | [157](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L157) |
| `name` | `"setCurSel"` | Variant::Integer | Handled | [162](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L162) |
| `name` | `_` | TjsError::invalid_param | Unsupported: Unconditional rejection | [169](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L169) |

### edit_dialog/controls.rs / publish

```rust
fn publish(rt: &mut Rt, h: ObjectHandle, op: serde_json::Value) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(p) = modeless::find_mut(rt, h) && let Some(locked) = p.updates.locked && op["id"].as_u64() == Some(locked as u64) && op["op"] != "focus"` | Local state/value operations | Handled | [190](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L190) |

### edit_dialog/controls.rs / refresh

```rust
fn refresh(
    rt: &mut Rt,
    t: Option<ObjectHandle>,
    a: Vec<Variant>,
    name: &str,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name == "setMessageResult"` | modeless::find_mut | Handled | [208](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L208) |
| `condition` | `name == "invalidateRect" && a[0].object_handle().is_none()` | Variant::Integer | Handled | [215](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L215) |
| `name` | `"lockItemUpdate"` | Variant::Integer | Handled | [222](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L222) |
| `name` | `"unlockItemUpdate"` | Variant::Integer, std::mem::take | Handled | [230](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L230) |
| `name` | `"invalidateAll" \| "invalidateRect"` | Local state/value operations | Handled | [238](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L238) |
| `name` | `_` | TjsError::invalid_param | Unsupported: Unconditional rejection | [252](../../crates/crysirror-krkr/src/edit_dialog/controls.rs#L252) |

### edit_dialog/lists.rs / input

```rust
fn input(c: &mut Control, events: &[UiEvent]) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `slot == 127 && e.kind == "change"` | Local state/value operations | Handled | [419](../../crates/crysirror-krkr/src/edit_dialog/lists.rs#L419) |
| `condition; under receiver=else: slot == 127 && e.kind == "change"` | `e.kind == "activate" && (slot as usize) < c.list.rows` | tree::click | Handled | [422](../../crates/crysirror-krkr/src/edit_dialog/lists.rs#L422) |

### edit_dialog/lists.rs / toggle

```rust
fn toggle(c: &mut Control, events: &[UiEvent]) -> Option<i64>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `events .iter() .any(\|e\| e.kind == "activate" && e.widget.id == id)` | Local state/value operations | Handled | [403](../../crates/crysirror-krkr/src/edit_dialog/lists.rs#L403) |

### edit_dialog/lists/tabs.rs / message

```rust
fn message(
    rt: &mut Rt,
    h: ObjectHandle,
    id: i64,
    msg: i64,
    w: i64,
    l: i64,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!get && a[0] & 1 != 0` | blob::string_field | Handled | [66](../../crates/crysirror-krkr/src/edit_dialog/lists/tabs.rs#L66) |
| `condition; under msg=_ if item` | `a[0] & 16 != 0` | Local state/value operations | Handled | [203](../../crates/crysirror-krkr/src/edit_dialog/lists/tabs.rs#L203) |
| `condition; under msg=_ if item` | `a[0] & 2 != 0` | Local state/value operations | Handled | [206](../../crates/crysirror-krkr/src/edit_dialog/lists/tabs.rs#L206) |
| `condition; under msg=_ if item` | `a[0] & 8 != 0` | Local state/value operations | Handled | [209](../../crates/crysirror-krkr/src/edit_dialog/lists/tabs.rs#L209) |
| `condition; under msg=_ if item` | `a[0] & 1 != 0` | blob::put_field | Handled | [214](../../crates/crysirror-krkr/src/edit_dialog/lists/tabs.rs#L214) |
| `condition; under msg=_ if item` | `a[0] & 16 != 0` | Local state/value operations | Handled | [219](../../crates/crysirror-krkr/src/edit_dialog/lists/tabs.rs#L219) |
| `condition; under msg=_ if item` | `a[0] & 2 != 0` | Local state/value operations | Handled | [222](../../crates/crysirror-krkr/src/edit_dialog/lists/tabs.rs#L222) |
| `condition; under msg=_ if item` | `a[0] & 8 != 0` | Local state/value operations | Handled | [225](../../crates/crysirror-krkr/src/edit_dialog/lists/tabs.rs#L225) |

### edit_dialog/lists/tree.rs / message

```rust
fn message(
    rt: &mut Rt,
    h: ObjectHandle,
    id: i64,
    msg: i64,
    w: i64,
    l: i64,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under msg=0x1100 \| 0x1132 \| 0x110c \| 0x110d \| 0x113e \| 0x113f` | `a[3] & 2 != 0` | Local state/value operations | Handled | [290](../../crates/crysirror-krkr/src/edit_dialog/lists/tree.rs#L290) |
| `condition; under msg=0x1101` | `key == 0 \|\| key == ROOT` | Local state/value operations | Handled | [300](../../crates/crysirror-krkr/src/edit_dialog/lists/tree.rs#L300) |

### edit_dialog/lists/tree.rs / Tree::select

```rust
fn select(&mut self, key: u32) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `key != 0` | self.nodes.get_mut | Handled | [37](../../crates/crysirror-krkr/src/edit_dialog/lists/tree.rs#L37) |

### edit_dialog/lists/view.rs / message

```rust
fn message(
    rt: &mut Rt,
    h: ObjectHandle,
    id: i64,
    msg: i64,
    w: i64,
    l: i64,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under msg=0x1005..=0x1007 \| 0x104b..=0x104d \| 0x102b \| 0x102d \| 0x102e \| 0x1073 \| 0x1074` | `sub >= 64` | Local state/value operations | Handled | [586](../../crates/crysirror-krkr/src/edit_dialog/lists/view.rs#L586) |
| `condition; under msg=0x1005..=0x1007 \| 0x104b..=0x104d \| 0x102b \| 0x102d \| 0x102e \| 0x1073 \| 0x1074` | `n >= 4096 \|\| sub != 0 \|\| view.bytes + text.len() > 8 * 1024 * 1024` | Local state/value operations | Handled | [590](../../crates/crysirror-krkr/src/edit_dialog/lists/view.rs#L590) |

### edit_dialog/panels.rs / message

```rust
fn message(
    rt: &mut Rt,
    h: ObjectHandle,
    id: i64,
    msg: i64,
    w: i64,
    param: &Variant,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under kind=Panel::Tips(tips)` | `name.len() > 4096` | Local state/value operations | Handled | [565](../../crates/crysirror-krkr/src/edit_dialog/panels.rs#L565) |

### edit_dialog/placement.rs / call

```rust
fn call(
    rt: &mut Rt,
    this: Option<ObjectHandle>,
    args: Vec<Variant>,
    name: &str,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name == "mapRect"` | Local state/value operations | Handled | [45](../../crates/crysirror-krkr/src/edit_dialog/placement.rs#L45) |
| `condition` | `name == "setPlacement"` | Local state/value operations | Handled | [48](../../crates/crysirror-krkr/src/edit_dialog/placement.rs#L48) |
| `name` | `"getWindowRect" \| "getClientRect"` | Local state/value operations | Handled | [55](../../crates/crysirror-krkr/src/edit_dialog/placement.rs#L55) |
| `name` | `"maximize" \| "restoreMaximize"` | Variant::Integer | Handled | [56](../../crates/crysirror-krkr/src/edit_dialog/placement.rs#L56) |
| `name` | `_` | Local state/value operations | Handled | [57](../../crates/crysirror-krkr/src/edit_dialog/placement.rs#L57) |
| `condition; under name="setPos" \| "setSize"` | `name == "setSize"` | Local state/value operations | Handled | [74](../../crates/crysirror-krkr/src/edit_dialog/placement.rs#L74) |
| `name` | `"getClientRect"` | Local state/value operations | Handled | [65](../../crates/crysirror-krkr/src/edit_dialog/placement.rs#L65) |
| `name` | `"getPlacement" \| "getWindowRect"` | Local state/value operations | Handled | [66](../../crates/crysirror-krkr/src/edit_dialog/placement.rs#L66) |
| `name` | `"setPlacement"` | Local state/value operations | Handled | [69](../../crates/crysirror-krkr/src/edit_dialog/placement.rs#L69) |
| `name` | `"setPos" \| "setSize"` | Local state/value operations | Handled | [73](../../crates/crysirror-krkr/src/edit_dialog/placement.rs#L73) |
| `name` | `"maximize"` | Variant::Integer | Handled | [78](../../crates/crysirror-krkr/src/edit_dialog/placement.rs#L78) |
| `name` | `"restoreMaximize"` | Variant::Integer | Handled | [83](../../crates/crysirror-krkr/src/edit_dialog/placement.rs#L83) |
| `name` | `"show"` | Local state/value operations | Handled | [87](../../crates/crysirror-krkr/src/edit_dialog/placement.rs#L87) |
| `name` | `"setActive" \| "bringToFront"` | Local state/value operations | Handled | [93](../../crates/crysirror-krkr/src/edit_dialog/placement.rs#L93) |
| `name` | `_` | TjsError::invalid_param | Unsupported: Unconditional rejection | [104](../../crates/crysirror-krkr/src/edit_dialog/placement.rs#L104) |

### edit_dialog/resource.rs / class_name

```rust
fn class_name(
    rt: &mut Rt,
    this: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `rt.object_member(item, "id").to_integer()? != id` | Local state/value operations | Handled | [94](../../crates/crysirror-krkr/src/edit_dialog/resource.rs#L94) |

### edit_dialog/sheet.rs / command

```rust
fn command(rt: &mut Rt, op: i64) -> anyhow::Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under op=3 \| 4` | `op == 3` | Local state/value operations | Handled | [146](../../crates/crysirror-krkr/src/edit_dialog/sheet.rs#L146) |
| `op` | `0` | Local state/value operations | Handled | [143](../../crates/crysirror-krkr/src/edit_dialog/sheet.rs#L143) |
| `op` | `2` | Local state/value operations | Handled | [144](../../crates/crysirror-krkr/src/edit_dialog/sheet.rs#L144) |
| `op` | `3 \| 4` | Local state/value operations | Handled | [145](../../crates/crysirror-krkr/src/edit_dialog/sheet.rs#L145) |
| `op` | `_` | Local state/value operations | Handled | [150](../../crates/crysirror-krkr/src/edit_dialog/sheet.rs#L150) |

### edit_dialog/strip.rs / message

```rust
fn message(
    rt: &mut Rt,
    h: ObjectHandle,
    id: i64,
    msg: i64,
    w: i64,
    l: i64,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `kind == Kind::Link && msg == 1794 && fields.len() >= 4` | blob::bytes, u16::from_le_bytes, String::from_utf16_lossy | Handled | [251](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L251) |
| `condition` | `kind == Kind::Header && matches!(msg, 4609 \| 4611 \| 4612 \| 4618..=4620)` | blob::string_field, Default::default | Handled | [269](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L269) |
| `condition` | `kind == Kind::Toolbar && matches!(msg, 1044 \| 1045 \| 1091 \| 1092)` | blob::bytes, u32::from_le_bytes, blob::string_field, String::new, Default::default | Handled | [284](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L284) |
| `(kind, msg)` | `(Kind::Link, 1793)` | Local state/value operations | Handled | [335](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L335) |
| `(kind, msg)` | `(Kind::Link, 1794 \| 1795) if fields.len() >= 4` | blob::write | Handled | [342](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L342) |
| `(kind, msg)` | `(Kind::Header, 4608) \| (Kind::Toolbar, 1048)` | Local state/value operations | Handled | [368](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L368) |
| `(kind, msg)` | `(Kind::Header, 4610) \| (Kind::Toolbar, 1046)` | Local state/value operations | Handled | [369](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L369) |
| `(kind, msg)` | `(Kind::Header, 4615) \| (Kind::Toolbar, 1053)` | Local state/value operations | Handled | [375](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L375) |
| `(kind, msg)` | `(Kind::Header, 4614) if fields.len() >= 4` | Local state/value operations | Handled | [382](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L382) |
| `(kind, msg)` | `(Kind::Header, 4609 \| 4611 \| 4612 \| 4618..=4620)` | Default::default, blob::put_field | Handled | [393](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L393) |
| `(kind, msg)` | `(Kind::Toolbar, 1054)` | Local state/value operations | Handled | [446](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L446) |
| `(kind, msg)` | `(Kind::Toolbar, 1055)` | Local state/value operations | Handled | [447](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L447) |
| `(kind, msg)` | `(Kind::Toolbar, 1082)` | i64::from | Handled | [450](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L450) |
| `(kind, msg)` | `(Kind::Toolbar, 1052 \| 1101) if w == 0 && s.strings.len() < 4096` | Local state/value operations | Handled | [451](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L451) |
| `(kind, msg)` | `(Kind::Toolbar, 1044 \| 1045 \| 1091 \| 1092)` | Local state/value operations | Handled | [455](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L455) |
| `(kind, msg)` | `(Kind::Toolbar, 1047) if i < n` | Local state/value operations | Handled | [471](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L471) |
| `(kind, msg)` | `(Kind::Toolbar, 1066) if i < n` | Local state/value operations | Handled | [482](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L482) |
| `(kind, msg)` | `(Kind::Toolbar, 1106) if i < n && (l as usize) < n` | Local state/value operations | Handled | [483](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L483) |
| `(kind, msg)` | `(Kind::Toolbar, 1107)` | Local state/value operations | Handled | [487](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L487) |
| `(kind, msg)` | `(Kind::Toolbar, 1025..=1029 \| 1033..=1037 \| 1041 \| 1042 \| 1049 \| 1069 \| 1075 \| 1099)` | blob::put_field | Handled | [492](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L492) |
| `(kind, msg)` | `_` | Local state/value operations | Handled | [535](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L535) |

### edit_dialog/strip.rs / Strip::reset

```rust
fn reset(&mut self, text: &str) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `node.tag_name().name().eq_ignore_ascii_case("a")` | Local state/value operations | Handled | [77](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L77) |
| `condition` | `attr.name().eq_ignore_ascii_case("id")` | Local state/value operations | Handled | [81](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L81) |
| `condition` | `attr.name().eq_ignore_ascii_case("href")` | Local state/value operations | Handled | [84](../../crates/crysirror-krkr/src/edit_dialog/strip.rs#L84) |

### exe_options.rs / parse

```rust
fn parse(exe: &[u8]) -> Result<Vec<(String, String)>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(options) = PeData::parse(exe).ok() .and_then(\|pe\| pe.raw_resources(&PeResourceName::Name("TEXT".into()), &\|\| Ok(())).ok()) .and_then(\|resources\| resources.into_iter().find(\|r\| r.name == PeResourceName::Id(139)))` | Local state/value operations | Handled | [24](../../crates/crysirror-krkr/src/exe_options.rs#L24) |

### expat_plugin.rs / run

```rust
fn run(rt: &mut Rt, this: ObjectHandle, input: &[u8], explicit: Option<&Variant>) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(method, Variant::Void)` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [78](../../crates/crysirror-krkr/src/expat_plugin.rs#L78) |

### flash_player.rs / members

```rust
fn members(rt: &mut Rt, h: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name == "initMovie"` | Local state/value operations | Handled | [477](../../crates/crysirror-krkr/src/flash_player.rs#L477) |
| `condition` | `name == "clearMovie"` | String::new | Handled | [486](../../crates/crysirror-krkr/src/flash_player.rs#L486) |
| `condition; under name=_` | `name == "doMouseMove"` | Local state/value operations | Handled | [522](../../crates/crysirror-krkr/src/flash_player.rs#L522) |
| `condition; under name=_` | `name.ends_with("Down")` | Local state/value operations | Handled | [532](../../crates/crysirror-krkr/src/flash_player.rs#L532) |
| `name` | `"setSize"` | Local state/value operations | Handled | [491](../../crates/crysirror-krkr/src/flash_player.rs#L491) |
| `name` | `"isPlaying"` | V::Integer | Handled | [495](../../crates/crysirror-krkr/src/flash_player.rs#L495) |
| `name` | `"play" \| "stop" \| "stopPlay"` | Local state/value operations | Handled | [496](../../crates/crysirror-krkr/src/flash_player.rs#L496) |
| `name` | `"rewind"` | Local state/value operations | Handled | [497](../../crates/crysirror-krkr/src/flash_player.rs#L497) |
| `name` | `"gotoFrame"` | Local state/value operations | Handled | [498](../../crates/crysirror-krkr/src/flash_player.rs#L498) |
| `name` | `"back"` | Local state/value operations | Handled | [499](../../crates/crysirror-krkr/src/flash_player.rs#L499) |
| `name` | `"forward"` | Local state/value operations | Handled | [500](../../crates/crysirror-krkr/src/flash_player.rs#L500) |
| `name` | `"getFrameLoaded"` | V::Integer | Handled | [501](../../crates/crysirror-krkr/src/flash_player.rs#L501) |
| `name` | `"hitTest"` | i64::from, V::Integer | Handled | [502](../../crates/crysirror-krkr/src/flash_player.rs#L502) |
| `name` | `"doKeyDown" \| "doKeyUp"` | V::Integer | Handled | [512](../../crates/crysirror-krkr/src/flash_player.rs#L512) |
| `name` | `_` | Local state/value operations | Handled | [519](../../crates/crysirror-krkr/src/flash_player.rs#L519) |
| `name` | `"movie"` | V::String | Handled | [562](../../crates/crysirror-krkr/src/flash_player.rs#L562) |
| `name` | `"playing"` | V::Integer | Handled | [563](../../crates/crysirror-krkr/src/flash_player.rs#L563) |
| `name` | `"loop"` | V::Integer | Handled | [564](../../crates/crysirror-krkr/src/flash_player.rs#L564) |
| `name` | `"totalFrames"` | V::Integer | Handled | [565](../../crates/crysirror-krkr/src/flash_player.rs#L565) |
| `name` | `"frameNum" \| "currentFrame"` | V::Integer | Handled | [566](../../crates/crysirror-krkr/src/flash_player.rs#L566) |
| `name` | `"percentLoaded"` | V::Integer | Handled | [567](../../crates/crysirror-krkr/src/flash_player.rs#L567) |
| `name` | `_` | V::Integer | Handled | [568](../../crates/crysirror-krkr/src/flash_player.rs#L568) |
| `name` | `"movie"` | Local state/value operations | Handled | [579](../../crates/crysirror-krkr/src/flash_player.rs#L579) |
| `name` | `"playing"` | Local state/value operations | Handled | [582](../../crates/crysirror-krkr/src/flash_player.rs#L582) |
| `name` | `"loop"` | Local state/value operations | Handled | [583](../../crates/crysirror-krkr/src/flash_player.rs#L583) |
| `name` | `"frameNum"` | Local state/value operations | Handled | [584](../../crates/crysirror-krkr/src/flash_player.rs#L584) |
| `name` | `_` | Local state/value operations | Handled: FlashPlayer.{name} read-only | [585](../../crates/crysirror-krkr/src/flash_player.rs#L585) |

### flash_player.rs / open

```rust
fn open(rt: &mut Rt, t: Option<H>, source: String) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!name.to_ascii_lowercase().ends_with(".swf")` | V::Integer | Handled | [242](../../crates/crysirror-krkr/src/flash_player.rs#L242) |

### flash_player.rs / State::invalidate

```rust
fn invalidate(&mut self, h: H, retired: &mut Vec<String>) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some((name, _)) = self.players.remove(&h.0).and_then(\|p\| p.frame)` | Local state/value operations | Handled | [186](../../crates/crysirror-krkr/src/flash_player.rs#L186) |

### flash_player/controls.rs / dispatch

```rust
fn dispatch(rt: &mut Rt, t: Option<H>, name: &str, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name; under name="tGetProperty" \| "tGetPropertyNum" \| "tSetProperty" \| "tSetPropertyNum"` | `"tSetProperty"` | M::String | Handled | [213](../../crates/crysirror-krkr/src/flash_player/controls.rs#L213) |
| `name; under name="tGetProperty" \| "tGetPropertyNum" \| "tSetProperty" \| "tSetPropertyNum"` | `"tSetPropertyNum"` | M::Number | Handled | [214](../../crates/crysirror-krkr/src/flash_player/controls.rs#L214) |
| `name; under name="tGetProperty" \| "tGetPropertyNum" \| "tSetProperty" \| "tSetPropertyNum"` | `"tGetPropertyNum"` | Local state/value operations | Handled | [215](../../crates/crysirror-krkr/src/flash_player/controls.rs#L215) |
| `name; under name="tGetProperty" \| "tGetPropertyNum" \| "tSetProperty" \| "tSetPropertyNum"` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [219](../../crates/crysirror-krkr/src/flash_player/controls.rs#L219) |
| `name` | `"loadMovie"` | i32::try_from, TjsError::invalid_param, VfsPath::new, Return::Level | Handled | [160](../../crates/crysirror-krkr/src/flash_player/controls.rs#L160) |
| `name` | `"getLastTJSError"` | Local state/value operations | Handled | [183](../../crates/crysirror-krkr/src/flash_player/controls.rs#L183) |
| `name` | `"callFunction"` | C::Call | Handled | [184](../../crates/crysirror-krkr/src/flash_player/controls.rs#L184) |
| `name` | `"doMouseWheel"` | Local state/value operations | Handled | [195](../../crates/crysirror-krkr/src/flash_player/controls.rs#L195) |
| `name` | `"doMouseLeave" \| "doMouseEnter"` | C::MouseInside | Handled | [204](../../crates/crysirror-krkr/src/flash_player/controls.rs#L204) |
| `name` | `"zoom" \| "setZoomRect" \| "pan"` | Local state/value operations | Handled | [205](../../crates/crysirror-krkr/src/flash_player/controls.rs#L205) |
| `name` | `"getVariable"` | C::GetVariable | Handled | [209](../../crates/crysirror-krkr/src/flash_player/controls.rs#L209) |
| `name` | `"setVariable"` | C::SetVariable | Handled | [210](../../crates/crysirror-krkr/src/flash_player/controls.rs#L210) |
| `name` | `"tGetProperty" \| "tGetPropertyNum" \| "tSetProperty" \| "tSetPropertyNum"` | M::String, M::Number, u8::try_from | Handled | [211](../../crates/crysirror-krkr/src/flash_player/controls.rs#L211) |
| `name` | `"tCurrentLabel"` | C::TargetLabel | Handled | [227](../../crates/crysirror-krkr/src/flash_player/controls.rs#L227) |
| `name` | `"tCurrentFrame"` | Local state/value operations | Handled | [231](../../crates/crysirror-krkr/src/flash_player/controls.rs#L231) |
| `name` | `"tGotoLabel" \| "tCallLabel"` | Local state/value operations | Handled | [243](../../crates/crysirror-krkr/src/flash_player/controls.rs#L243) |
| `name` | `"tGotoFrame" \| "tCallFrame"` | u16::try_from | Handled | [248](../../crates/crysirror-krkr/src/flash_player/controls.rs#L248) |
| `name` | `"tPlay" \| "tStopPlay"` | Local state/value operations | Handled | [253](../../crates/crysirror-krkr/src/flash_player/controls.rs#L253) |
| `name` | `"enforceLocalSecurity"` | Local state/value operations | Handled | [257](../../crates/crysirror-krkr/src/flash_player/controls.rs#L257) |
| `name` | `"disableLocalSecurity"` | Local state/value operations | Unsupported: the client storage boundary cannot be disabled | [261](../../crates/crysirror-krkr/src/flash_player/controls.rs#L261) |
| `name` | `_` | TjsError::not_implemented | Unsupported: Unconditional rejection | [264](../../crates/crysirror-krkr/src/flash_player/controls.rs#L264) |

### flash_player/controls.rs / update_view

```rust
fn update_view(p: &mut Player, op: &str, a: &[V]) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `"setZoomRect"` | Local state/value operations | Handled | [114](../../crates/crysirror-krkr/src/flash_player/controls.rs#L114) |
| `op` | `"zoom"` | Local state/value operations | Handled | [124](../../crates/crysirror-krkr/src/flash_player/controls.rs#L124) |
| `op` | `_` | Local state/value operations | Handled | [137](../../crates/crysirror-krkr/src/flash_player/controls.rs#L137) |

### flash_player/gameswf.rs / transport

```rust
fn transport(rt: &mut Rt, t: Option<H>, name: &str, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under name="play" \| "stop"` | `p.playing != (name == "play")` | Local state/value operations | Handled | [166](../../crates/crysirror-krkr/src/flash_player/gameswf.rs#L166) |
| `name` | `"play" \| "stop"` | Local state/value operations | Handled | [164](../../crates/crysirror-krkr/src/flash_player/gameswf.rs#L164) |
| `name` | `"restart"` | Local state/value operations | Handled | [171](../../crates/crysirror-krkr/src/flash_player/gameswf.rs#L171) |
| `name` | `"back"` | Local state/value operations | Handled | [175](../../crates/crysirror-krkr/src/flash_player/gameswf.rs#L175) |
| `name` | `"next"` | Local state/value operations | Handled | [176](../../crates/crysirror-krkr/src/flash_player/gameswf.rs#L176) |
| `name` | `_` | Local state/value operations | Handled | [177](../../crates/crysirror-krkr/src/flash_player/gameswf.rs#L177) |

### font_resources.rs / signature

```rust
fn signature(rt: &Rt, font: ObjectHandle) -> Result<String>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `key.len() > 4096` | TjsError::runtime | Unsupported: native font binding signature length | [40](../../crates/crysirror-krkr/src/font_resources.rs#L40) |

### gles.rs / adaptor

```rust
fn adaptor(rt: &mut Rt, t: Option<H>, a: Vec<V>) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"makeCurrent"` | Local state/value operations | Handled | [332](../../crates/crysirror-krkr/src/gles.rs#L332) |
| `name` | `"setScreenSize"` | u32::try_from, crysirror_image::rgba_len, V::Integer | Handled | [333](../../crates/crysirror-krkr/src/gles.rs#L333) |
| `name` | `"clearClipRect"` | Local state/value operations | Handled | [340](../../crates/crysirror-krkr/src/gles.rs#L340) |
| `name` | `"setClipRect"` | i32::try_from | Handled | [341](../../crates/crysirror-krkr/src/gles.rs#L341) |
| `name` | `_` | Local state/value operations | Handled | [345](../../crates/crysirror-krkr/src/gles.rs#L345) |

### gles/effects.rs / commands

```rust
fn commands(rt: &Rt, a: &[V]) -> Result<Vec<Stage>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `cmd.as_str()` | `"gamma" \| "adjustGamma"` | gl::gamma_table | Handled | [79](../../crates/crysirror-krkr/src/gles/effects.rs#L79) |
| `cmd.as_str()` | `"light"` | gl::light_table | Handled | [98](../../crates/crysirror-krkr/src/gles/effects.rs#L98) |
| `cmd.as_str()` | `"lut"` | Local state/value operations | Handled | [104](../../crates/crysirror-krkr/src/gles/effects.rs#L104) |
| `cmd.as_str()` | `"grayscale"` | Local state/value operations | Handled | [123](../../crates/crysirror-krkr/src/gles/effects.rs#L123) |
| `cmd.as_str()` | `"colorize"` | Local state/value operations | Handled | [124](../../crates/crysirror-krkr/src/gles/effects.rs#L124) |
| `cmd.as_str()` | `"modulate"` | f64::from | Handled | [130](../../crates/crysirror-krkr/src/gles/effects.rs#L130) |
| `cmd.as_str()` | `"noise"` | Local state/value operations | Handled | [136](../../crates/crysirror-krkr/src/gles/effects.rs#L136) |
| `cmd.as_str()` | `"generateWhiteNoise" \| "whiteNoise"` | Local state/value operations | Handled | [142](../../crates/crysirror-krkr/src/gles/effects.rs#L142) |
| `cmd.as_str()` | `"overcolor"` | f32::from, gl::OVERCOLOR_BASE.wrapping_add | Handled | [145](../../crates/crysirror-krkr/src/gles/effects.rs#L145) |
| `cmd.as_str()` | `"boxBlur"` | gl::box_weights | Handled | [152](../../crates/crysirror-krkr/src/gles/effects.rs#L152) |
| `cmd.as_str()` | `"gaussianBlur"` | gl::gaussian_weights | Handled | [160](../../crates/crysirror-krkr/src/gles/effects.rs#L160) |
| `cmd.as_str()` | `_` | Local state/value operations | Empty handler: Original no-op status not established | [168](../../crates/crysirror-krkr/src/gles/effects.rs#L168) |

### gles/effects.rs / install

```rust
fn install(rt: &mut Rt, h: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"beginStencilClip"` | Local state/value operations | Handled | [202](../../crates/crysirror-krkr/src/gles/effects.rs#L202) |
| `name` | `"endMaskClip"` | Local state/value operations | Handled | [203](../../crates/crysirror-krkr/src/gles/effects.rs#L203) |
| `name` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [207](../../crates/crysirror-krkr/src/gles/effects.rs#L207) |
| `condition; under name=_` | `name == "endEffect" && a.is_empty()` | TjsError::bad_param_count | Unsupported: Unconditional rejection | [229](../../crates/crysirror-krkr/src/gles/effects.rs#L229) |
| `name` | `"beginMaskClip" \| "beginEffect"` | Local state/value operations | Handled | [215](../../crates/crysirror-krkr/src/gles/effects.rs#L215) |
| `name` | `"beginStencilClip"` | Command::Stencil | Handled | [222](../../crates/crysirror-krkr/src/gles/effects.rs#L222) |
| `name` | `"endStencilClip"` | Command::Stencil | Handled | [227](../../crates/crysirror-krkr/src/gles/effects.rs#L227) |
| `name` | `_` | TjsError::bad_param_count, V::Real, f64::from | Handled | [228](../../crates/crysirror-krkr/src/gles/effects.rs#L228) |

### gpu_canvas.rs / State::invalidate

```rust
fn invalidate(&mut self, h: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(c) = self.compositors.remove(&h.0) && let Some((id, _)) = c.target` | self.free | Handled | [96](../../crates/crysirror-krkr/src/gpu_canvas.rs#L96) |

### gpu_canvas/canvas.rs / draw_mesh

```rust
fn draw_mesh(rt: &mut Rt, c: H, a: &[V]) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `obj_of(rt, &a[1]).is_some()` | TjsError::bad_param_count | Handled | [670](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L670) |
| `kind` | `0` | Local state/value operations | Handled | [699](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L699) |
| `kind` | `1 \| 2` | Local state/value operations | Handled | [700](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L700) |
| `kind` | `3` | Local state/value operations | Handled | [701](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L701) |
| `kind` | `4 \| 6` | Local state/value operations | Handled | [702](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L702) |
| `kind` | `5` | Local state/value operations | Handled | [703](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L703) |
| `kind` | `_` | Local state/value operations | Unsupported: drawMesh: unknown primitive type | [704](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L704) |

### gpu_canvas/canvas.rs / ensure_builtin

```rust
fn ensure_builtin(rt: &mut Rt, c: H, name: &str, opacity_one: bool) -> Result<H>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(h) = rt.object_member(c, &key).object_handle().filter(\|h\| rt.host().gpu.shaders.contains_key(&h.0))` | Local state/value operations | Handled | [101](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L101) |

### gpu_canvas/canvas.rs / expand

```rust
fn expand(kind: i64, src: &[u32]) -> Vec<u32>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `kind == 2` | Local state/value operations | Handled | [652](../../crates/crysirror-krkr/src/gpu_canvas/canvas.rs#L652) |

### gpu_canvas/matrix.rs / install32

```rust
fn install32(rt: &mut Rt) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under a.len()=1` | `let Some(m) = matrix32(rt, &a[0])` | Local state/value operations | Handled | [85](../../crates/crysirror-krkr/src/gpu_canvas/matrix.rs#L85) |

### gpu_canvas/matrix.rs / install44

```rust
fn install44(rt: &mut Rt) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under a.len()=1` | `let Some(m) = other4(rt, &a[0])` | Local state/value operations | Handled | [291](../../crates/crysirror-krkr/src/gpu_canvas/matrix.rs#L291) |

### gpu_canvas/resources.rs / install_vertex_buffer

```rust
fn install_vertex_buffer(rt: &mut Rt) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(o) = obj_of(rt, &a[0])` | Local state/value operations | Handled | [766](../../crates/crysirror-krkr/src/gpu_canvas/resources.rs#L766) |

### gpu_canvas/resources.rs / load_mipmap

```rust
fn load_mipmap(rt: &mut Rt, h: H, size: [u32; 2], px: &[u8], list: &[V], a: &[V]) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `kind` | `0` | Local state/value operations | Handled | [301](../../crates/crysirror-krkr/src/gpu_canvas/resources.rs#L301) |
| `kind` | `1 \| 2 \| 4` | Local state/value operations | Handled | [302](../../crates/crysirror-krkr/src/gpu_canvas/resources.rs#L302) |
| `kind` | `3 \| 5 if typeopt == -1.` | Local state/value operations | Handled | [303](../../crates/crysirror-krkr/src/gpu_canvas/resources.rs#L303) |
| `kind` | `6 \| 7` | Local state/value operations | Handled | [304](../../crates/crysirror-krkr/src/gpu_canvas/resources.rs#L304) |
| `kind` | `14 \| 15` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [305](../../crates/crysirror-krkr/src/gpu_canvas/resources.rs#L305) |
| `kind` | `_` | crate::natives::unsupported | Unsupported: Texture mipmap stretch type {kind} / the shared resampling filters | [306](../../crates/crysirror-krkr/src/gpu_canvas/resources.rs#L306) |

### gpu_canvas/resources.rs / texture_ctor

```rust
fn texture_ctor(rt: &mut Rt, t: Option<H>, a: Vec<V>) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `rt.array_elements(o).is_some() && let Some(V::String(name)) = a.get(1)` | Local state/value operations | Handled | [251](../../crates/crysirror-krkr/src/gpu_canvas/resources.rs#L251) |

### host.rs / encode_native_text

```rust
fn encode_native_text(text:&str,mode:&str) -> TjsResult<Vec<u8>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `mode` | `""` | Local state/value operations | Handled | [1576](../../crates/crysirror-krkr/src/host.rs#L1576) |
| `mode` | `"c"\|"c1"` | Local state/value operations | Handled | [1577](../../crates/crysirror-krkr/src/host.rs#L1577) |
| `mode` | `"c2"\|"z"` | Local state/value operations | Handled | [1578](../../crates/crysirror-krkr/src/host.rs#L1578) |
| `mode` | `mode if mode.len()==2&&mode.starts_with('z')&&mode.as_bytes()[1].is_ascii_digit()` | Local state/value operations | Handled | [1579](../../crates/crysirror-krkr/src/host.rs#L1579) |
| `mode` | `_` | TjsError::runtime | Unsupported: native text offset/unknown compression mode is unsupported | [1580](../../crates/crysirror-krkr/src/host.rs#L1580) |

### host.rs / KrkrHost::bind_reserved_layer

```rust
fn bind_reserved_layer(&mut self, handle: ObjectHandle, window: usize, parent: Option<usize>) -> TjsResult<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `id==handle.0` | TjsError::runtime | Unsupported: native parent cycle | [731](../../crates/crysirror-krkr/src/host.rs#L731) |

### host.rs / KrkrHost::canvas_op

```rust
fn canvas_op(&mut self, mut op: Value) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op["op"].as_str() == Some("copy")` | usize::try_from, self.slot_owners.get, self.motion.has_frame, self.layers.get | Handled | [573](../../crates/crysirror-krkr/src/host.rs#L573) |
| `condition` | `matches!( op["op"].as_str(), Some("clear" \| "set" \| "draw" \| "copy" \| "transform_copy" \| "copy_subtree" \| "create") )` | usize::try_from, self.slot_owners.get, self.layers.get_mut, u8::try_from | Handled | [583](../../crates/crysirror-krkr/src/host.rs#L583) |
| `condition` | `let Some(id) = op .get("destination") .or_else(\|\| op.get("id")) .and_then(Value::as_u64)` | usize::try_from, self.slot_owners.get, self.layers.get_mut, u8::try_from | Handled | [587](../../crates/crysirror-krkr/src/host.rs#L587) |
| `condition; under op["op"].as_str()=Some("clear")` | `let Ok(color)=serde_json::from_value::<[u8;4]>(op["color"].clone())` | Local state/value operations | Handled | [602](../../crates/crysirror-krkr/src/host.rs#L602) |
| `op["op"].as_str()` | `Some("clear")` | u8::try_from | Handled | [601](../../crates/crysirror-krkr/src/host.rs#L601) |
| `op["op"].as_str()` | `Some("draw") if l.full_alpha == Some(255)` | Local state/value operations | Handled | [608](../../crates/crysirror-krkr/src/host.rs#L608) |
| `op["op"].as_str()` | `_` | Local state/value operations | Handled | [609](../../crates/crysirror-krkr/src/host.rs#L609) |

### host.rs / KrkrHost::detach_subtree

```rust
fn detach_subtree(&mut self, h: usize) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(w)=self.windows.get_mut(&window_id) && w.chrome.as_ref().is_some_and(\|c\|c[0]["id"]==0x4700_0000u32+tooltip_id)` | self.layer_op | Handled | [987](../../crates/crysirror-krkr/src/host.rs#L987) |

### host.rs / KrkrHost::sync

```rust
fn sync(&mut self) -> TjsResult<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `l.parent.is_none() && let Some(w)=self.windows.get_mut(&l.window) && w.primary==Some(h) && ((!w.output && w.decorated) \|\| w.placement.mode==1 \|\| w.chrome.is_some())` | self.modal_windows.iter, self.stack.application_icon.as_ref | Handled | [1095](../../crates/crysirror-krkr/src/host.rs#L1095) |
| `condition` | `w.placement.mode==0` | Local state/value operations | Handled | [1111](../../crates/crysirror-krkr/src/host.rs#L1111) |
| `condition` | `l.kind == 0` | Local state/value operations | Handled | [1188](../../crates/crysirror-krkr/src/host.rs#L1188) |

### host.rs / KrkrHost::write_binary

```rust
fn write_binary(&mut self, name: &str, mode: &str, bytes: &[u8]) -> TjsResult<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `mode != "b"` | TjsError::runtime | Unsupported: native binary stream mode is unsupported | [1521](../../crates/crysirror-krkr/src/host.rs#L1521) |

### host_plugins.rs / command_execute

```rust
fn command_execute(rt: &mut Rt, _: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!matches!(a[0], Variant::String(_))` | TjsError::invalid_param | Unsupported: Unconditional rejection | [127](../../crates/crysirror-krkr/src/host_plugins.rs#L127) |

### http_plugin/xhr.rs / members

```rust
fn members(rt: &mut Rt, h: ObjectHandle, ole: bool) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `string(&a[0])?.as_str()` | `"GET"` | Local state/value operations | Handled | [51](../../crates/crysirror-krkr/src/http_plugin/xhr.rs#L51) |
| `string(&a[0])?.as_str()` | `"POST"` | Local state/value operations | Handled | [52](../../crates/crysirror-krkr/src/http_plugin/xhr.rs#L52) |
| `string(&a[0])?.as_str()` | `_` | TjsError::runtime | Unsupported: SYNTAX_ERR (Wrong method) | [53](../../crates/crysirror-krkr/src/http_plugin/xhr.rs#L53) |
| `condition` | `name.is_empty() \|\| !name .bytes() .all(\|c\| c.is_ascii_alphanumeric() \|\| b"!#$%&'*+-.^_`\|~".contains(&c)) \|\| value.bytes().any(\|c\| c.is_ascii_control() && c != b'\t')` | TjsError::runtime | Unsupported: SYNTAX_ERR | [97](../../crates/crysirror-krkr/src/http_plugin/xhr.rs#L97) |
| `condition` | `name != "readyState" && r.ready_state < RECEIVING` | Local state/value operations | Unsupported: Unconditional rejection | [189](../../crates/crysirror-krkr/src/http_plugin/xhr.rs#L189) |
| `name` | `"readyState"` | Variant::Integer | Handled | [193](../../crates/crysirror-krkr/src/http_plugin/xhr.rs#L193) |
| `name` | `"status"` | Variant::Integer | Handled | [194](../../crates/crysirror-krkr/src/http_plugin/xhr.rs#L194) |
| `name` | `"statusText"` | Variant::String | Handled | [195](../../crates/crysirror-krkr/src/http_plugin/xhr.rs#L195) |
| `name` | `"responseText" if ole` | Variant::String, super::decode | Handled | [196](../../crates/crysirror-krkr/src/http_plugin/xhr.rs#L196) |
| `name` | `_` | Variant::Octet | Handled | [197](../../crates/crysirror-krkr/src/http_plugin/xhr.rs#L197) |

### httpserv.rs / install

```rust
fn install(rt: &mut Rt) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"port"` | Local state/value operations | Handled | [89](../../crates/crysirror-krkr/src/httpserv.rs#L89) |
| `name` | `"timeout"` | Local state/value operations | Handled | [90](../../crates/crysirror-krkr/src/httpserv.rs#L90) |
| `name` | `_` | Local state/value operations | Handled | [91](../../crates/crysirror-krkr/src/httpserv.rs#L91) |
| `condition` | `name != "codepage"` | Local state/value operations | Handled: read-only property | [95](../../crates/crysirror-krkr/src/httpserv.rs#L95) |

### image_api.rs / begin_chain

```rust
fn begin_chain(
    rt: &mut Rt,
    t: Option<ObjectHandle>,
    effects: Vec<Value>,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!matches!(kind, 1 \| 2)` | Local state/value operations | Unsupported: native image processing blend type / straight-alpha/opaque image profile | [110](../../crates/crysirror-krkr/src/image_api.rs#L110) |
| `condition` | `matches!(kind, 1 \| 2)` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [110](../../crates/crysirror-krkr/src/image_api.rs#L110) |

### image_api.rs / draw_capture

```rust
fn draw_capture(rt:&mut Rt,t:Option<ObjectHandle>,args:Vec<Variant>,op:&str) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op=="getColorRegionRects"` | LayerImageDestination::ColorRegions | Handled | [266](../../crates/crysirror-krkr/src/image_api.rs#L266) |

### image_api.rs / prepare_hit_image

```rust
fn prepare_hit_image(
    rt: &mut Rt, host: &mut dyn HostServices, client: ClientId, id: usize, x: i64, y: i64,
) -> anyhow::Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `kind!=0 \|\| !(1..256).contains(&threshold) \|\| !layer.has_image \|\| layer.kind==1 \|\| layer.full_alpha.is_some() \|\| px<0 \|\| py<0 \|\| px>=layer.image_width \|\| py>=layer.image_height` | Local state/value operations | Handled | [639](../../crates/crysirror-krkr/src/image_api.rs#L639) |

### image_api.rs / queue_chain

```rust
fn queue_chain(
    rt: &mut Rt,
    h: ObjectHandle,
    input: ImageInput,
    effects: Vec<Value>,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `e["kind"] == "flip"` | Local state/value operations | Handled | [754](../../crates/crysirror-krkr/src/image_api.rs#L754) |

### image_api.rs / save_format

```rust
fn save_format(mode:&str) -> Option<SaveFormat>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `mode.to_ascii_lowercase().trim_start_matches('.')` | `"bmp"\|"bmp32"\|"dib"` | SaveFormat::Bmp | Handled | [290](../../crates/crysirror-krkr/src/image_api.rs#L290) |
| `mode.to_ascii_lowercase().trim_start_matches('.')` | `"bmp24"` | SaveFormat::Bmp | Handled | [291](../../crates/crysirror-krkr/src/image_api.rs#L291) |
| `mode.to_ascii_lowercase().trim_start_matches('.')` | `"bmp8"` | SaveFormat::Bmp | Handled | [292](../../crates/crysirror-krkr/src/image_api.rs#L292) |
| `mode.to_ascii_lowercase().trim_start_matches('.')` | `"png"` | Local state/value operations | Handled | [293](../../crates/crysirror-krkr/src/image_api.rs#L293) |
| `mode.to_ascii_lowercase().trim_start_matches('.')` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [294](../../crates/crysirror-krkr/src/image_api.rs#L294) |

### image_api.rs / save_layer_image

```rust
fn save_layer_image(rt:&mut Rt,t:Option<ObjectHandle>,args:Vec<Variant>) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `rt.host().loaded_plugins.contains("krglhwebp.dll") && (mode.to_ascii_lowercase().starts_with("webp") \|\| mode.eq_ignore_ascii_case(".webp"))` | encoder::webp | Handled | [306](../../crates/crysirror-krkr/src/image_api.rs#L306) |
| `mode.to_ascii_lowercase().trim_start_matches('.')` | `m if m.starts_with("gif")` | Local state/value operations | Handled | [312](../../crates/crysirror-krkr/src/image_api.rs#L312) |
| `mode.to_ascii_lowercase().trim_start_matches('.')` | `m if m.starts_with("tiff")` | Local state/value operations | Handled | [313](../../crates/crysirror-krkr/src/image_api.rs#L313) |
| `mode.to_ascii_lowercase().trim_start_matches('.')` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [314](../../crates/crysirror-krkr/src/image_api.rs#L314) |
| `condition` | `matches!(mode.to_ascii_lowercase().trim_start_matches('.'),"jpg"\|"jpeg"\|"tlg"\|"tlg5"\|"tlg6")` | Local state/value operations | Handled | [318](../../crates/crysirror-krkr/src/image_api.rs#L318) |

### image_api/encoder.rs / options

```rust
fn options(rt: &Rt, mime: &str, options: Option<ObjectHandle>) -> Result<SaveFormat>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `(key.as_str(), mime.as_str(), v)` | `("quality", "image/jpeg", _)` | Local state/value operations | Handled | [28](../../crates/crysirror-krkr/src/image_api/encoder.rs#L28) |
| `(key.as_str(), mime.as_str(), v)` | `("depth", _, _)` | Local state/value operations | Handled | [29](../../crates/crysirror-krkr/src/image_api/encoder.rs#L29) |
| `(key.as_str(), mime.as_str(), v)` | `("version", "image/gif", 9 \| 10)` | Local state/value operations | Handled | [30](../../crates/crysirror-krkr/src/image_api/encoder.rs#L30) |
| `(key.as_str(), mime.as_str(), v)` | `("scanmethod", "image/gif", 7 \| 8)` | Local state/value operations | Handled | [31](../../crates/crysirror-krkr/src/image_api/encoder.rs#L31) |
| `(key.as_str(), mime.as_str(), v)` | `("render", "image/jpeg", 11 \| 12)` | Local state/value operations | Handled | [32](../../crates/crysirror-krkr/src/image_api/encoder.rs#L32) |
| `(key.as_str(), mime.as_str(), v)` | `("compression", "image/tiff", 2)` | Local state/value operations | Handled | [33](../../crates/crysirror-krkr/src/image_api/encoder.rs#L33) |
| `(key.as_str(), mime.as_str(), v)` | `("compression", "image/tiff", 3 \| 4)` | Local state/value operations | Handled | [34](../../crates/crysirror-krkr/src/image_api/encoder.rs#L34) |
| `(key.as_str(), mime.as_str(), v)` | `("compression", "image/tiff", 5)` | Local state/value operations | Handled | [35](../../crates/crysirror-krkr/src/image_api/encoder.rs#L35) |
| `(key.as_str(), mime.as_str(), v)` | `("compression", "image/tiff" \| "image/bmp", 6)` | Local state/value operations | Handled | [36](../../crates/crysirror-krkr/src/image_api/encoder.rs#L36) |
| `(key.as_str(), mime.as_str(), v)` | `("transform" \| "tansform", _, 13..=17)` | Local state/value operations | Handled | [37](../../crates/crysirror-krkr/src/image_api/encoder.rs#L37) |
| `(key.as_str(), mime.as_str(), v)` | `_` | Local state/value operations | Unsupported: saveImage / {mime} parameter {key}={v} | [46](../../crates/crysirror-krkr/src/image_api/encoder.rs#L46) |

### image_api/encoder.rs / webp

```rust
fn webp(rt: &Rt, meta: Option<ObjectHandle>) -> Result<SaveFormat>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `key.as_str()` | `"lossless"` | Local state/value operations | Handled | [109](../../crates/crysirror-krkr/src/image_api/encoder.rs#L109) |
| `key.as_str()` | `"quality"` | Local state/value operations | Handled | [110](../../crates/crysirror-krkr/src/image_api/encoder.rs#L110) |
| `key.as_str()` | `"method"` | Local state/value operations | Handled | [111](../../crates/crysirror-krkr/src/image_api/encoder.rs#L111) |
| `key.as_str()` | `"image_hint"` | Local state/value operations | Handled | [112](../../crates/crysirror-krkr/src/image_api/encoder.rs#L112) |
| `key.as_str()` | `"target_size"` | Local state/value operations | Handled | [113](../../crates/crysirror-krkr/src/image_api/encoder.rs#L113) |
| `key.as_str()` | `"target_PSNR"` | Local state/value operations | Handled | [114](../../crates/crysirror-krkr/src/image_api/encoder.rs#L114) |
| `key.as_str()` | `"segments"` | Local state/value operations | Handled | [115](../../crates/crysirror-krkr/src/image_api/encoder.rs#L115) |
| `key.as_str()` | `"sns_strength"` | Local state/value operations | Handled | [116](../../crates/crysirror-krkr/src/image_api/encoder.rs#L116) |
| `key.as_str()` | `"filter_strength"` | Local state/value operations | Handled | [117](../../crates/crysirror-krkr/src/image_api/encoder.rs#L117) |
| `key.as_str()` | `"filter_sharpness"` | Local state/value operations | Handled | [118](../../crates/crysirror-krkr/src/image_api/encoder.rs#L118) |
| `key.as_str()` | `"filter_type"` | Local state/value operations | Handled | [119](../../crates/crysirror-krkr/src/image_api/encoder.rs#L119) |
| `key.as_str()` | `"autofilter"` | Local state/value operations | Handled | [120](../../crates/crysirror-krkr/src/image_api/encoder.rs#L120) |
| `key.as_str()` | `"alpha_compression"` | Local state/value operations | Handled | [121](../../crates/crysirror-krkr/src/image_api/encoder.rs#L121) |
| `key.as_str()` | `"alpha_filtering"` | Local state/value operations | Handled | [122](../../crates/crysirror-krkr/src/image_api/encoder.rs#L122) |
| `key.as_str()` | `"alpha_quality"` | Local state/value operations | Handled | [123](../../crates/crysirror-krkr/src/image_api/encoder.rs#L123) |
| `key.as_str()` | `"pass"` | Local state/value operations | Handled | [124](../../crates/crysirror-krkr/src/image_api/encoder.rs#L124) |
| `key.as_str()` | `"show_compressed"` | Local state/value operations | Handled | [125](../../crates/crysirror-krkr/src/image_api/encoder.rs#L125) |
| `key.as_str()` | `"preprocessing"` | Local state/value operations | Handled | [126](../../crates/crysirror-krkr/src/image_api/encoder.rs#L126) |
| `key.as_str()` | `"partitions"` | Local state/value operations | Handled | [127](../../crates/crysirror-krkr/src/image_api/encoder.rs#L127) |
| `key.as_str()` | `"partition_limit"` | Local state/value operations | Handled | [128](../../crates/crysirror-krkr/src/image_api/encoder.rs#L128) |
| `key.as_str()` | `"emulate_jpeg_size"` | Local state/value operations | Handled | [129](../../crates/crysirror-krkr/src/image_api/encoder.rs#L129) |
| `key.as_str()` | `"thread_level"` | Local state/value operations | Handled | [130](../../crates/crysirror-krkr/src/image_api/encoder.rs#L130) |
| `key.as_str()` | `"low_memory"` | Local state/value operations | Handled | [131](../../crates/crysirror-krkr/src/image_api/encoder.rs#L131) |
| `key.as_str()` | `"near_lossless"` | Local state/value operations | Handled | [132](../../crates/crysirror-krkr/src/image_api/encoder.rs#L132) |
| `key.as_str()` | `"exact"` | Local state/value operations | Handled | [133](../../crates/crysirror-krkr/src/image_api/encoder.rs#L133) |
| `key.as_str()` | `"use_delta_palette"` | Local state/value operations | Handled | [134](../../crates/crysirror-krkr/src/image_api/encoder.rs#L134) |
| `key.as_str()` | `"use_sharp_yuv"` | Local state/value operations | Handled | [135](../../crates/crysirror-krkr/src/image_api/encoder.rs#L135) |
| `key.as_str()` | `"qmin"` | Local state/value operations | Handled | [136](../../crates/crysirror-krkr/src/image_api/encoder.rs#L136) |
| `key.as_str()` | `"qmax"` | Local state/value operations | Handled | [137](../../crates/crysirror-krkr/src/image_api/encoder.rs#L137) |
| `key.as_str()` | `_` | Local state/value operations | Handled | [138](../../crates/crysirror-krkr/src/image_api/encoder.rs#L138) |

### input_delivery.rs / Delivery::posted

```rust
fn posted(
        frame: InputFrame,
        window: ObjectHandle,
        method: &'static str,
        key: i64,
        flags: i64,
    ) -> Self
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `method == "onKeyPress"` | Local state/value operations | Handled | [73](../../crates/crysirror-krkr/src/input_delivery.rs#L73) |

### input_delivery.rs / KrkrVm::prepared_mouse_target

```rust
fn prepared_mouse_target(
        &mut self, delivery: &mut Delivery, host: &mut dyn HostServices,
        x: i64, y: i64, capture: bool,
    ) -> Result<Option<Hit>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!rt.object_valid(ObjectHandle(id)) \|\| rt.object_member(ObjectHandle(id), "__irrOutputLayer").is_truthy()` | Local state/value operations | Handled | [568](../../crates/crysirror-krkr/src/input_delivery.rs#L568) |

### irrlicht.rs / device

```rust
fn device(rt: &mut Rt, name: &'static str, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"DrawDevice"` | Local state/value operations | Handled | [908](../../crates/crysirror-krkr/src/irrlicht.rs#L908) |
| `name` | `"Window"` | Local state/value operations | Handled | [909](../../crates/crysirror-krkr/src/irrlicht.rs#L909) |
| `name` | `_` | Local state/value operations | Handled | [910](../../crates/crysirror-krkr/src/irrlicht.rs#L910) |
| `condition` | `name == "SimpleDevice" && a.get(3).is_some_and(V::is_truthy) && (![w, h] .iter() .all(\|n\| *n > 0 && (*n as u64).is_power_of_two()))` | Local state/value operations | Unsupported: render mode requires power of two dimensions | [916](../../crates/crysirror-krkr/src/irrlicht.rs#L916) |
| `condition` | `name != "SimpleDevice"` | V::Object, V::Integer | Handled | [930](../../crates/crysirror-krkr/src/irrlicht.rs#L930) |
| `condition` | `name == "DrawDevice"` | V::Object, accessors::bind | Handled | [985](../../crates/crysirror-krkr/src/irrlicht.rs#L985) |
| `condition` | `name == "Window"` | accessors::bind | Handled | [1002](../../crates/crysirror-krkr/src/irrlicht.rs#L1002) |
| `condition` | `name == "DrawDevice"` | V::Integer, crate::natives::draw_device_members, crate::classic_device::d3d | Handled | [1039](../../crates/crysirror-krkr/src/irrlicht.rs#L1039) |
| `condition` | `name == "Window"` | V::Integer, TjsError::bad_param_count | Handled | [1076](../../crates/crysirror-krkr/src/irrlicht.rs#L1076) |

### irrlicht.rs / driver_call

```rust
fn driver_call(rt: &mut Rt, d: H, name: &str, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under name="getScreenSize" \| "getCurrentRenderTargetSize"` | `name == "getScreenSize"` | Local state/value operations | Handled | [825](../../crates/crysirror-krkr/src/irrlicht.rs#L825) |
| `condition; under name="createImageFromFile" \| "getTexture" \| "findTexture"` | `name != "createImageFromFile"` | Local state/value operations | Handled | [847](../../crates/crysirror-krkr/src/irrlicht.rs#L847) |
| `condition; under name="createImageFromFile" \| "getTexture" \| "findTexture"` | `v.object_handle().is_some() \|\| name == "findTexture"` | Local state/value operations | Handled | [849](../../crates/crysirror-krkr/src/irrlicht.rs#L849) |
| `condition; under name="getTextureCount" \| "getTextureByIndex" \| "removeAllTextures" \| "removeTexture"` | `name == "getTextureCount"` | V::Integer | Handled | [871](../../crates/crysirror-krkr/src/irrlicht.rs#L871) |
| `condition; under name="getTextureCount" \| "getTextureByIndex" \| "removeAllTextures" \| "removeTexture"` | `name == "getTextureByIndex"` | Local state/value operations | Handled | [874](../../crates/crysirror-krkr/src/irrlicht.rs#L874) |
| `condition; under name="getTextureCount" \| "getTextureByIndex" \| "removeAllTextures" \| "removeTexture"` | `name == "removeAllTextures" \|\| v.object_handle() == Some(obj(a, 0)?)` | Local state/value operations | Handled | [880](../../crates/crysirror-krkr/src/irrlicht.rs#L880) |
| `name` | `"getScreenSize" \| "getCurrentRenderTargetSize"` | V::Object, driver::target, V::Integer | Handled | [823](../../crates/crysirror-krkr/src/irrlicht.rs#L823) |
| `name` | `"createScreenShot"` | driver::target | Handled | [834](../../crates/crysirror-krkr/src/irrlicht.rs#L834) |
| `name` | `"createImage"` | Local state/value operations | Handled | [835](../../crates/crysirror-krkr/src/irrlicht.rs#L835) |
| `name` | `"createImage2"` | Local state/value operations | Handled | [836](../../crates/crysirror-krkr/src/irrlicht.rs#L836) |
| `name` | `"createImage3"` | Local state/value operations | Handled | [837](../../crates/crysirror-krkr/src/irrlicht.rs#L837) |
| `name` | `"createImageFromFile" \| "getTexture" \| "findTexture"` | files::read, crysirror_image::decode_standard | Handled | [845](../../crates/crysirror-krkr/src/irrlicht.rs#L845) |
| `name` | `"addTexture2"` | Local state/value operations | Handled | [857](../../crates/crysirror-krkr/src/irrlicht.rs#L857) |
| `name` | `"addTexture" \| "createRenderTargetTexture"` | Local state/value operations | Handled | [861](../../crates/crysirror-krkr/src/irrlicht.rs#L861) |
| `name` | `"getTextureCount" \| "getTextureByIndex" \| "removeAllTextures" \| "removeTexture"` | V::Integer | Handled | [865](../../crates/crysirror-krkr/src/irrlicht.rs#L865) |
| `name` | `_` | TjsError::invalid_param | Unsupported: Unconditional rejection | [886](../../crates/crysirror-krkr/src/irrlicht.rs#L886) |

### irrlicht.rs / install

```rust
fn install(rt: &mut Rt, _: &str) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"SColor" \| "SColorf"` | Local state/value operations | Handled | [1152](../../crates/crysirror-krkr/src/irrlicht.rs#L1152) |
| `name` | `"position2di" \| "position2df" \| "vector2df" \| "DrawDevice"` | Local state/value operations | Handled | [1153](../../crates/crysirror-krkr/src/irrlicht.rs#L1153) |
| `name` | `"vector3df" \| "SimpleDevice"` | Local state/value operations | Handled | [1154](../../crates/crysirror-krkr/src/irrlicht.rs#L1154) |
| `name` | `"recti"` | Local state/value operations | Handled | [1155](../../crates/crysirror-krkr/src/irrlicht.rs#L1155) |
| `name` | `"Window"` | Local state/value operations | Handled | [1156](../../crates/crysirror-krkr/src/irrlicht.rs#L1156) |
| `name` | `_` | Local state/value operations | Handled | [1157](../../crates/crysirror-krkr/src/irrlicht.rs#L1157) |
| `condition` | `matches!(name, "SimpleDevice" \| "DrawDevice" \| "Window")` | Local state/value operations | Handled | [1162](../../crates/crysirror-krkr/src/irrlicht.rs#L1162) |
| `condition` | `matches!(name, "SimpleDevice" \| "DrawDevice" \| "Window")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [1162](../../crates/crysirror-krkr/src/irrlicht.rs#L1162) |
| `condition` | `matches!( name, "SColorf" \| "SLight" \| "SMaterial" \| "triangle3df" \| "plane3df" )` | V::Object, lighting::construct | Handled | [1164](../../crates/crysirror-krkr/src/irrlicht.rs#L1164) |
| `condition` | `matches!( name, "SColorf" \| "SLight" \| "SMaterial" \| "triangle3df" \| "plane3df" )` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [1164](../../crates/crysirror-krkr/src/irrlicht.rs#L1164) |
| `condition` | `matches!( name, "SEvent" \| "SShader" \| "SViewFrustum" \| "SAttributeReadWriteOptions" )` | V::Object | Handled | [1169](../../crates/crysirror-krkr/src/irrlicht.rs#L1169) |
| `condition` | `matches!( name, "SEvent" \| "SShader" \| "SViewFrustum" \| "SAttributeReadWriteOptions" )` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [1169](../../crates/crysirror-krkr/src/irrlicht.rs#L1169) |
| `condition` | `name == "matrix4"` | math::matrix | Handled | [1181](../../crates/crysirror-krkr/src/irrlicht.rs#L1181) |
| `condition` | `name == "aabbox3df"` | math::bounds | Handled | [1183](../../crates/crysirror-krkr/src/irrlicht.rs#L1183) |

### irrlicht.rs / render

```rust
fn render(rt: &mut Rt, manager: H, driver: H) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `kind == "addCameraSceneNode"` | node::projection, node::flip, node::view | Handled | [339](../../crates/crysirror-krkr/src/irrlicht.rs#L339) |
| `condition; under receiver=else: kind == "addCameraSceneNode"` | `matches!( kind.as_str(), "addEmptySceneNode" \| "shadowVolume" \| "addDummyTransformationSceneNode" )` | Local state/value operations | Handled | [369](../../crates/crysirror-krkr/src/irrlicht.rs#L369) |
| `condition; under receiver=else: kind == "addCameraSceneNode"` | `kind == "addLightSceneNode"` | lighting::point, lighting::world | Handled | [375](../../crates/crysirror-krkr/src/irrlicht.rs#L375) |
| `condition; under receiver=else: kind == "addCameraSceneNode"` | `kind == "addBillboardSceneNode" \|\| text` | driver::color | Handled | [396](../../crates/crysirror-krkr/src/irrlicht.rs#L396) |
| `condition; under receiver=else: kind == "addCameraSceneNode"` | `kind == "addParticleSystemSceneNode"` | particles::advance, lighting::world, mesh::texture, crysirror_scene::primitive_scene::SurfaceEffect::default, immediate::fog | Handled | [406](../../crates/crysirror-krkr/src/irrlicht.rs#L406) |
| `condition; under receiver=else: kind == "addCameraSceneNode"` | `kind == "addTerrainSceneNode"` | driver::color | Handled | [470](../../crates/crysirror-krkr/src/irrlicht.rs#L470) |

### irrlicht.rs / scene_manager

```rust
fn scene_manager(rt: &mut Rt, d: H) -> Result<H>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `key == "guiEnvironment"` | TjsError::invalid_param, V::Integer, events::input, V::Object | Handled | [604](../../crates/crysirror-krkr/src/irrlicht.rs#L604) |
| `name` | `"getMesh"` | V::Object, mesh::load | Handled | [662](../../crates/crysirror-krkr/src/irrlicht.rs#L662) |
| `name` | `"addOctTreeSceneNode" \| "addOctTreeSceneNode2"` | Local state/value operations | Handled | [673](../../crates/crysirror-krkr/src/irrlicht.rs#L673) |
| `name` | `"addDummyTransformationSceneNode"` | services::dummy | Handled | [680](../../crates/crysirror-krkr/src/irrlicht.rs#L680) |
| `name` | `"addCameraSceneNodeMaya"` | V::Integer | Handled | [683](../../crates/crysirror-krkr/src/irrlicht.rs#L683) |
| `name` | `"addToDeletionQueue"` | V::Integer | Handled | [701](../../crates/crysirror-krkr/src/irrlicht.rs#L701) |
| `name` | `"getRootSceneNode"` | Local state/value operations | Handled | [709](../../crates/crysirror-krkr/src/irrlicht.rs#L709) |
| `name` | `"getVideoDriver"` | V::Object | Handled | [710](../../crates/crysirror-krkr/src/irrlicht.rs#L710) |
| `name` | `"clear"` | V::Integer | Handled | [711](../../crates/crysirror-krkr/src/irrlicht.rs#L711) |
| `name` | `"drawAll"` | V::Integer | Handled | [719](../../crates/crysirror-krkr/src/irrlicht.rs#L719) |
| `name` | `_` | Local state/value operations | Empty handler: Original no-op status not established | [730](../../crates/crysirror-krkr/src/irrlicht.rs#L730) |
| `condition` | `matches!(name, "addLightSceneNode" \| "addBillboardSceneNode")` | V::Integer | Handled | [739](../../crates/crysirror-krkr/src/irrlicht.rs#L739) |
| `condition` | `matches!(name, "addLightSceneNode" \| "addBillboardSceneNode")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [739](../../crates/crysirror-krkr/src/irrlicht.rs#L739) |
| `condition` | `name == "addLightSceneNode"` | Local state/value operations | Handled | [741](../../crates/crysirror-krkr/src/irrlicht.rs#L741) |
| `condition` | `matches!( name, "addEmptySceneNode" \| "addLightSceneNode" \| "addBillboardSceneNode" )` | Local state/value operations | Handled | [756](../../crates/crysirror-krkr/src/irrlicht.rs#L756) |
| `condition` | `matches!( name, "addEmptySceneNode" \| "addLightSceneNode" \| "addBillboardSceneNode" )` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [756](../../crates/crysirror-krkr/src/irrlicht.rs#L756) |
| `condition` | `name == "addSphereSceneNode"` | Local state/value operations | Handled | [763](../../crates/crysirror-krkr/src/irrlicht.rs#L763) |
| `condition` | `camera && matches!(key, "scale" \| "rotation") \|\| !camera && key == "target"` | Local state/value operations | Handled | [774](../../crates/crysirror-krkr/src/irrlicht.rs#L774) |
| `condition` | `name == "addAnimatedMeshSceneNode"` | passes::shadow, mesh::joints::install | Handled | [791](../../crates/crysirror-krkr/src/irrlicht.rs#L791) |
| `condition` | `matches!(name, "addSphereSceneNode" \| "addCubeSceneNode")` | V::Real | Handled | [802](../../crates/crysirror-krkr/src/irrlicht.rs#L802) |
| `condition` | `matches!(name, "addSphereSceneNode" \| "addCubeSceneNode")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [802](../../crates/crysirror-krkr/src/irrlicht.rs#L802) |

### irrlicht.rs / transform

```rust
fn transform(rt: &Rt, h: H) -> Result<Transform>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(id) = rt.object_member(h, "__matrix").object_handle()` | node::flip, math::load | Handled | [192](../../crates/crysirror-krkr/src/irrlicht.rs#L192) |

### irrlicht.rs / value

```rust
fn value(rt: &mut Rt, kind: &str, a: &[V]) -> Result<H>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `kind` | `"dimension2di" \| "dimension2df"` | Local state/value operations | Handled | [85](../../crates/crysirror-krkr/src/irrlicht.rs#L85) |
| `kind` | `"SColor"` | Local state/value operations | Handled | [86](../../crates/crysirror-krkr/src/irrlicht.rs#L86) |
| `kind` | `"vector3df"` | Local state/value operations | Handled | [87](../../crates/crysirror-krkr/src/irrlicht.rs#L87) |
| `kind` | `"recti"` | Local state/value operations | Handled | [88](../../crates/crysirror-krkr/src/irrlicht.rs#L88) |
| `kind` | `_` | Local state/value operations | Handled | [89](../../crates/crysirror-krkr/src/irrlicht.rs#L89) |
| `condition` | `matches!(kind, "vector2df" \| "vector3df")` | math::vector_members, accessors::bind | Handled | [94](../../crates/crysirror-krkr/src/irrlicht.rs#L94) |
| `condition` | `matches!(kind, "vector2df" \| "vector3df")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [94](../../crates/crysirror-krkr/src/irrlicht.rs#L94) |
| `condition` | `kind == "vector3df"` | Local state/value operations | Handled | [103](../../crates/crysirror-krkr/src/irrlicht.rs#L103) |
| `condition` | `kind == "vector3df"` | accessors::bind | Handled | [108](../../crates/crysirror-krkr/src/irrlicht.rs#L108) |
| `condition` | `kind == "recti"` | accessors::rect | Handled | [118](../../crates/crysirror-krkr/src/irrlicht.rs#L118) |
| `condition` | `kind.starts_with("dimension")` | accessors::bind, V::Real, V::Integer | Handled | [121](../../crates/crysirror-krkr/src/irrlicht.rs#L121) |
| `condition` | `kind == "SColor"` | accessors::bind, lighting::interpolation, V::Integer, V::Real | Handled | [139](../../crates/crysirror-krkr/src/irrlicht.rs#L139) |

### irrlicht/accessors.rs / node_methods

```rust
fn node_methods(rt: &mut Rt, h: H, m: H, kind: &str) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `kind` | `"addMeshSceneNode" \| "addAnimatedMeshSceneNode" \| "addWaterSurfaceSceneNode" \| "addTerrainSceneNode"` | Local state/value operations | Handled | [64](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L64) |
| `kind` | `"addCameraSceneNode"` | Local state/value operations | Handled | [82](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L82) |
| `kind` | `"addBillboardSceneNode" \| "addBillboardTextSceneNode"` | Local state/value operations | Handled | [105](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L105) |
| `kind` | `_` | Local state/value operations | Handled | [108](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L108) |

### irrlicht/accessors.rs / rect

```rust
fn rect(rt: &mut Rt, h: H) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `key` | `"area"` | i64::from | Handled | [234](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L234) |
| `key` | `"center"` | Local state/value operations | Handled | [235](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L235) |
| `key` | `_` | Local state/value operations | Handled | [236](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L236) |
| `key; under key=_` | `"isRectCollided"` | Local state/value operations | Handled | [277](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L277) |
| `key; under key=_` | `"clipAgainst"` | Local state/value operations | Handled | [280](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L280) |
| `key; under key=_` | `_` | Local state/value operations | Handled | [290](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L290) |
| `key` | `"isValid"` | Local state/value operations | Handled | [266](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L266) |
| `key` | `"repair"` | Local state/value operations | Handled | [267](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L267) |
| `key` | `"isPointInside"` | Local state/value operations | Handled | [268](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L268) |
| `key` | `_` | Local state/value operations | Handled | [274](../../crates/crysirror-krkr/src/irrlicht/accessors.rs#L274) |

### irrlicht/animator.rs / attach

```rust
fn attach(rt: &mut Rt, node: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name == "removeAnimators"` | Local state/value operations | Handled | [63](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L63) |
| `condition` | `name == "addAnimator"` | V::Object | Handled | [71](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L71) |

### irrlicht/animator.rs / methods

```rust
fn methods(rt: &mut Rt, id: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `rt.object_member(id, "__type").to_tjs_string()?.as_str()` | `"createFlyCircleAnimator"` | Local state/value operations | Handled | [103](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L103) |
| `rt.object_member(id, "__type").to_tjs_string()?.as_str()` | `"createFlyStraightAnimator"` | Local state/value operations | Handled | [104](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L104) |
| `rt.object_member(id, "__type").to_tjs_string()?.as_str()` | `"followSpline"` | Local state/value operations | Handled | [105](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L105) |
| `rt.object_member(id, "__type").to_tjs_string()?.as_str()` | `"createRotationAnimator"` | Local state/value operations | Handled | [106](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L106) |
| `rt.object_member(id, "__type").to_tjs_string()?.as_str()` | `"texture"` | Local state/value operations | Handled | [107](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L107) |
| `rt.object_member(id, "__type").to_tjs_string()?.as_str()` | `"createDeleteAnimator"` | Local state/value operations | Handled | [108](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L108) |
| `rt.object_member(id, "__type").to_tjs_string()?.as_str()` | `"createCollisionResponseAnimator"` | Local state/value operations | Handled | [109](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L109) |
| `rt.object_member(id, "__type").to_tjs_string()?.as_str()` | `_` | Local state/value operations | Handled | [110](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L110) |

### irrlicht/animator.rs / tick

```rust
fn tick(rt: &mut Rt, id: H, node: H, now: u64) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `rt.object_member(id, "__type").to_tjs_string()?.as_str()` | `"createCollisionResponseAnimator"` | collision::step | Handled | [138](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L138) |
| `rt.object_member(id, "__type").to_tjs_string()?.as_str()` | `"texture" if args.len() > 2` | Local state/value operations | Handled | [139](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L139) |
| `rt.object_member(id, "__type").to_tjs_string()?.as_str()` | `"followSpline" if args.len() > 2` | crysirror_scene::vertex_animation::cardinal_segment | Handled | [149](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L149) |
| `rt.object_member(id, "__type").to_tjs_string()?.as_str()` | `"texture" \| "followSpline"` | Local state/value operations | Empty handler: Original no-op status not established | [161](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L161) |
| `rt.object_member(id, "__type").to_tjs_string()?.as_str()` | `"createDeleteAnimator"` | V::Integer | Handled | [162](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L162) |
| `rt.object_member(id, "__type").to_tjs_string()?.as_str()` | `"createRotationAnimator"` | std::array::from_fn, V::Integer | Handled | [167](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L167) |
| `rt.object_member(id, "__type").to_tjs_string()?.as_str()` | `"createFlyStraightAnimator"` | std::array::from_fn | Handled | [180](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L180) |
| `rt.object_member(id, "__type").to_tjs_string()?.as_str()` | `"createFlyCircleAnimator"` | std::array::from_fn | Handled | [195](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L195) |
| `rt.object_member(id, "__type").to_tjs_string()?.as_str()` | `_` | Local state/value operations | Unsupported: invalid animator | [216](../../crates/crysirror-krkr/src/irrlicht/animator.rs#L216) |

### irrlicht/bridge.rs / install

```rust
fn install(rt: &mut Rt, module: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(name, "IAttributes" \| "IGUIFont" \| "IAnimationEndCallBack") && let Some(o) = a.first().and_then(object_arg)` | Local state/value operations | Handled | [63](../../crates/crysirror-krkr/src/irrlicht/bridge.rs#L63) |
| `condition` | `matches!(name, "IAttributes" \| "IGUIFont" \| "IAnimationEndCallBack")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [63](../../crates/crysirror-krkr/src/irrlicht/bridge.rs#L63) |

### irrlicht/collision.rs / register

```rust
fn register(rt: &mut Rt, manager: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!( name, "createTriangleSelector" \| "createOctTreeTriangleSelector" )` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [19](../../crates/crysirror-krkr/src/irrlicht/collision.rs#L19) |
| `condition` | `!matches!(a[0], V::Null)` | Local state/value operations | Handled | [46](../../crates/crysirror-krkr/src/irrlicht/collision.rs#L46) |

### irrlicht/driver.rs / install

```rust
fn install(rt: &mut Rt, d: H) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `key` | `"getName"` | V::String | Handled | [186](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L186) |
| `key` | `"getDriverType"` | Local state/value operations | Handled | [187](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L187) |
| `key` | `"getMaximalPrimitiveCount"` | Local state/value operations | Handled | [188](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L188) |
| `key` | `"queryFeature"` | Local state/value operations | Handled | [189](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L189) |
| `key` | `"draw2DImage" \| "draw2DImage2"` | Local state/value operations | Handled | [190](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L190) |
| `key` | `"draw2DLine" \| "draw2DPolygon"` | Local state/value operations | Handled | [191](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L191) |
| `key` | `"setRenderTarget"` | Local state/value operations | Handled | [192](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L192) |
| `key` | `"renameTexture"` | Local state/value operations | Handled | [213](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L213) |
| `key` | `"makeNormalMapTexture"` | pixel_edit::height_normals | Handled | [224](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L224) |
| `key` | `"makeColorKeyTexture" \| "makeColorKeyTexture2"` | pixel_edit::color_key | Handled | [231](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L231) |
| `key` | `"writeImageToFile"` | files::output, crate::plugin_images::write | Handled | [249](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L249) |
| `key` | `_` | TjsError::invalid_param | Unsupported: Unconditional rejection | [254](../../crates/crysirror-krkr/src/irrlicht/driver.rs#L254) |

### irrlicht/events.rs / route

```rust
fn route(
    rt: &mut Rt,
    parent: H,
    msg: i64,
    w: i64,
    point: [i64; 2],
    flags: i64,
) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!key && let Some(h) = rt.object_member(parent, "__drawDevice").object_handle() && rt.host().irr_devices.contains(&h.0) && rt.object_valid(h)` | std::array::from_fn, i64::from | Handled | [214](../../crates/crysirror-krkr/src/irrlicht/events.rs#L214) |

### irrlicht/events.rs / tick

```rust
fn tick(rt: &mut Rt) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `kind == "DrawDevice"` | crate::classic_device::owner | Handled | [105](../../crates/crysirror-krkr/src/irrlicht/events.rs#L105) |
| `condition` | `kind != "SimpleDevice" && rt.object_valid(h) && rt.object_member(h, "__irrVisible").is_truthy()` | Local state/value operations | Handled | [115](../../crates/crysirror-krkr/src/irrlicht/events.rs#L115) |

### irrlicht/files.rs / install

```rust
fn install(rt: &mut Rt, device: H, driver: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op; under op="addZipFileArchive" \| "addPakFileArchive" \| "addFolderFileArchive"` | `"addZipFileArchive"` | Local state/value operations | Handled | [290](../../crates/crysirror-krkr/src/irrlicht/files.rs#L290) |
| `op; under op="addZipFileArchive" \| "addPakFileArchive" \| "addFolderFileArchive"` | `"addPakFileArchive"` | Local state/value operations | Handled | [291](../../crates/crysirror-krkr/src/irrlicht/files.rs#L291) |
| `op; under op="addZipFileArchive" \| "addPakFileArchive" \| "addFolderFileArchive"` | `_` | Local state/value operations | Handled | [292](../../crates/crysirror-krkr/src/irrlicht/files.rs#L292) |
| `condition; under op="createEmptyAttributes" \| "createFileList"` | `op == "createFileList"` | Local state/value operations | Handled | [298](../../crates/crysirror-krkr/src/irrlicht/files.rs#L298) |
| `op` | `"getWorkingDirectory"` | Local state/value operations | Handled | [260](../../crates/crysirror-krkr/src/irrlicht/files.rs#L260) |
| `op` | `"changeWorkingDirectoryTo"` | Local state/value operations | Handled | [264](../../crates/crysirror-krkr/src/irrlicht/files.rs#L264) |
| `op` | `"existFile"` | Local state/value operations | Handled | [274](../../crates/crysirror-krkr/src/irrlicht/files.rs#L274) |
| `op` | `"createAndOpenFile" \| "createAndWriteFile"` | Local state/value operations | Handled | [285](../../crates/crysirror-krkr/src/irrlicht/files.rs#L285) |
| `op` | `"addZipFileArchive" \| "addPakFileArchive" \| "addFolderFileArchive"` | Local state/value operations | Handled | [288](../../crates/crysirror-krkr/src/irrlicht/files.rs#L288) |
| `op` | `"createEmptyAttributes" \| "createFileList"` | Local state/value operations | Handled | [296](../../crates/crysirror-krkr/src/irrlicht/files.rs#L296) |
| `op` | `_` | TjsError::invalid_param | Unsupported: Unconditional rejection | [310](../../crates/crysirror-krkr/src/irrlicht/files.rs#L310) |

### irrlicht/files.rs / resolve

```rust
fn resolve(rt: &Rt, fs: H, name: &str) -> Result<String>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name.contains("://")` | Local state/value operations | Handled | [33](../../crates/crysirror-krkr/src/irrlicht/files.rs#L33) |

### irrlicht/graph.rs / copy_links

```rust
fn copy_links(rt: &mut Rt, mgr: H, map: &BTreeMap<H, H>) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(name.as_str(), "followSpline" \| "texture")` | animator::read, animator::sequence | Handled | [301](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L301) |
| `condition` | `name == "followSpline"` | animator::read | Handled | [302](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L302) |
| `condition` | `name == "createCollisionResponseAnimator"` | Local state/value operations | Handled | [315](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L315) |
| `condition` | `!matches!( name.as_str(), "createDeleteAnimator" \| "createFlyStraightAnimator" \| "createFlyCircleAnimator" \| "createRotationAnimator" )` | Local state/value operations | Unsupported: unknown scene animator | [329](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L329) |

### irrlicht/graph.rs / copy_node

```rust
fn copy_node(rt: &mut Rt, m: H, src: H, parent: H) -> Result<H>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name.as_str()` | `"addCubeSceneNode"` | Local state/value operations | Handled | [77](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L77) |
| `name.as_str()` | `"addSphereSceneNode"` | Local state/value operations | Handled | [78](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L78) |
| `name.as_str()` | `"addCameraSceneNode"` | Local state/value operations | Handled | [79](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L79) |
| `name.as_str()` | `"addTextSceneNode"` | Local state/value operations | Handled | [80](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L80) |
| `name.as_str()` | `"addBillboardTextSceneNode"` | Local state/value operations | Handled | [88](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L88) |
| `name.as_str()` | `"addDummyTransformationSceneNode"` | Local state/value operations | Handled | [98](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L98) |
| `name.as_str()` | `"shadowVolume"` | Local state/value operations | Handled | [99](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L99) |
| `name.as_str()` | `"addBillboardSceneNode"` | Local state/value operations | Handled | [113](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L113) |
| `name.as_str()` | `"addLightSceneNode"` | Local state/value operations | Handled | [129](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L129) |
| `name.as_str()` | `"addEmptySceneNode"` | Local state/value operations | Handled | [139](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L139) |
| `name.as_str()` | `"addParticleSystemSceneNode"` | Local state/value operations | Handled | [140](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L140) |
| `name.as_str()` | `"addSkyDomeSceneNode"` | Local state/value operations | Handled | [141](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L141) |
| `name.as_str()` | `"addTerrainSceneNode" \| "addWaterSurfaceSceneNode" \| "addMeshSceneNode" \| "addAnimatedMeshSceneNode"` | Local state/value operations | Handled | [150](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L150) |
| `name.as_str()` | `_` | Local state/value operations | Unsupported: unknown scene node type | [156](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L156) |
| `name.as_str()` | `"addTerrainSceneNode" \| "addWaterSurfaceSceneNode"` | Local state/value operations | Handled | [159](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L159) |
| `name.as_str()` | `_` | Local state/value operations | Handled | [160](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L160) |
| `condition` | `name == "addTerrainSceneNode"` | Local state/value operations | Handled | [166](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L166) |

### irrlicht/graph.rs / register

```rust
fn register(rt: &mut Rt, m: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `key.as_str(); under op="addSceneNode"` | `"shadowVolume"` | Local state/value operations | Handled | [407](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L407) |
| `key.as_str(); under op="addSceneNode"` | `"text" \| "billboardText"` | Local state/value operations | Handled | [408](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L408) |
| `key.as_str(); under op="addSceneNode"` | `"particleSystem"` | Local state/value operations | Handled | [409](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L409) |
| `key.as_str(); under op="addSceneNode"` | `"cube"` | Local state/value operations | Handled | [410](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L410) |
| `key.as_str(); under op="addSceneNode"` | `"sphere"` | Local state/value operations | Handled | [411](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L411) |
| `key.as_str(); under op="addSceneNode"` | `"terrain" \| "waterSurface" \| "skyBox" \| "mesh" \| "animatedMesh"` | Local state/value operations | Handled | [412](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L412) |
| `key.as_str(); under op="addSceneNode"` | `_` | Local state/value operations | Handled | [415](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L415) |
| `op` | `"getMeshCache"` | Local state/value operations | Handled | [389](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L389) |
| `op` | `"createNewSceneManager"` | Local state/value operations | Handled | [390](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L390) |
| `op` | `"getSceneNodeTypeName"` | V::String | Handled | [393](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L393) |
| `op` | `"addSceneNode"` | Local state/value operations | Handled | [400](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L400) |
| `op` | `_` | Local state/value operations | Handled | [419](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L419) |
| `op` | `"getSceneNodeFromId"` | Local state/value operations | Handled | [428](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L428) |
| `op` | `"getSceneNodeFromName"` | Local state/value operations | Handled | [429](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L429) |
| `op` | `_` | Local state/value operations | Handled | [430](../../crates/crysirror-krkr/src/irrlicht/graph.rs#L430) |

### irrlicht/immediate.rs / draw

```rust
fn draw(rt: &mut Rt, d: H, op: &str, a: &[V]) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op == "drawMeshBuffer"` | mesh::sample_mesh, Vec3::from, lighting::finish, Default::default, passes::attachment | Handled | [89](../../crates/crysirror-krkr/src/irrlicht/immediate.rs#L89) |
| `condition` | `op == "draw3DLine"` | Local state/value operations | Handled | [170](../../crates/crysirror-krkr/src/irrlicht/immediate.rs#L170) |
| `op` | `"draw3DLine"` | animator::read | Handled | [186](../../crates/crysirror-krkr/src/irrlicht/immediate.rs#L186) |
| `op` | `"draw3DBox"` | math::edges, Vec3::from_array, std::array::from_fn | Handled | [190](../../crates/crysirror-krkr/src/irrlicht/immediate.rs#L190) |
| `op` | `_` | Local state/value operations | Handled | [205](../../crates/crysirror-krkr/src/irrlicht/immediate.rs#L205) |

### irrlicht/immediate.rs / install

```rust
fn install(rt: &mut Rt, d: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under op="setTransform" \| "getTransform"` | `op == "getTransform"` | math::matrix | Handled | [250](../../crates/crysirror-krkr/src/irrlicht/immediate.rs#L250) |
| `op` | `"setTransform" \| "getTransform"` | math::matrix, math::load | Handled | [245](../../crates/crysirror-krkr/src/irrlicht/immediate.rs#L245) |
| `op` | `"setClipPlane" \| "enableClipPlane"` | Local state/value operations | Handled | [255](../../crates/crysirror-krkr/src/irrlicht/immediate.rs#L255) |
| `op` | `"setFog"` | Local state/value operations | Handled | [280](../../crates/crysirror-krkr/src/irrlicht/immediate.rs#L280) |
| `op` | `"setMaterial"` | Local state/value operations | Handled | [296](../../crates/crysirror-krkr/src/irrlicht/immediate.rs#L296) |
| `op` | `_` | Local state/value operations | Handled | [314](../../crates/crysirror-krkr/src/irrlicht/immediate.rs#L314) |

### irrlicht/lighting.rs / construct

```rust
fn construct(rt: &mut Rt, name: &str, a: &[V]) -> Result<H>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name == "SColorf"` | Local state/value operations | Handled | [104](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L104) |
| `condition` | `name == "SLight"` | Local state/value operations | Handled | [112](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L112) |
| `condition` | `name == "SMaterial"` | Local state/value operations | Handled | [118](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L118) |
| `condition` | `name == "triangle3df"` | Local state/value operations | Handled | [121](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L121) |
| `condition` | `name == "plane3df"` | Local state/value operations | Handled | [129](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L129) |

### irrlicht/lighting.rs / driver

```rust
fn driver(rt: &mut Rt, d: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `"getMaximalDynamicLightAmount"` | Local state/value operations | Handled | [222](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L222) |
| `op` | `"getDynamicLightCount"` | Local state/value operations | Handled | [223](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L223) |
| `op` | `"getDynamicLight"` | Local state/value operations | Handled | [224](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L224) |
| `op` | `"addDynamicLight"` | Local state/value operations | Handled | [231](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L231) |
| `op` | `_` | Local state/value operations | Handled | [241](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L241) |

### irrlicht/lighting.rs / node

```rust
fn node(rt: &mut Rt, h: H, name: &str, a: &[V]) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under name="addBillboardSceneNode"` | `name == "getColor"` | Local state/value operations | Handled | [179](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L179) |
| `condition; under name="addBillboardSceneNode"` | `name == "setColor2"` | Local state/value operations | Handled | [183](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L183) |
| `name` | `"addLightSceneNode"` | Local state/value operations | Handled | [141](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L141) |
| `name` | `"addBillboardSceneNode"` | Local state/value operations | Handled | [161](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L161) |
| `name` | `_` | Local state/value operations | Handled | [192](../../crates/crysirror-krkr/src/irrlicht/lighting.rs#L192) |

### irrlicht/math.rs / bounds

```rust
fn bounds(rt: &mut Rt, min: Vec3, max: Vec3) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under key="isPointInside" \| "isPointTotalInside"` | `key == "isPointInside"` | Local state/value operations | Handled | [186](../../crates/crysirror-krkr/src/irrlicht/math.rs#L186) |
| `key; under key=_` | `"addInternalBox"` | Local state/value operations | Handled | [196](../../crates/crysirror-krkr/src/irrlicht/math.rs#L196) |
| `key; under key=_` | `"getInterpolated"` | Local state/value operations | Handled | [200](../../crates/crysirror-krkr/src/irrlicht/math.rs#L200) |
| `key; under key=_` | `"isFullInside"` | Local state/value operations | Handled | [204](../../crates/crysirror-krkr/src/irrlicht/math.rs#L204) |
| `key; under key=_` | `_` | Local state/value operations | Handled | [205](../../crates/crysirror-krkr/src/irrlicht/math.rs#L205) |
| `key` | `"getCenter"` | Local state/value operations | Handled | [177](../../crates/crysirror-krkr/src/irrlicht/math.rs#L177) |
| `key` | `"getExtent"` | Local state/value operations | Handled | [178](../../crates/crysirror-krkr/src/irrlicht/math.rs#L178) |
| `key` | `"isEmpty"` | Local state/value operations | Handled | [179](../../crates/crysirror-krkr/src/irrlicht/math.rs#L179) |
| `key` | `"repair"` | Local state/value operations | Handled | [180](../../crates/crysirror-krkr/src/irrlicht/math.rs#L180) |
| `key` | `"isPointInside" \| "isPointTotalInside"` | Local state/value operations | Handled | [184](../../crates/crysirror-krkr/src/irrlicht/math.rs#L184) |
| `key` | `_` | Local state/value operations | Handled | [193](../../crates/crysirror-krkr/src/irrlicht/math.rs#L193) |

### irrlicht/math.rs / matrix

```rust
fn matrix(rt: &mut Rt, m: Mat4) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under key="setTranslation" \| "setInverseTranslation"` | `key == "setTranslation"` | Local state/value operations | Handled | [361](../../crates/crysirror-krkr/src/irrlicht/math.rs#L361) |
| `condition; under key="setRotationDegrees" \| "setInverseRotationDegrees" \| "setRotationRadians" \| "setInverseRotationRadians"` | `key.ends_with("Degrees")` | Local state/value operations | Handled | [373](../../crates/crysirror-krkr/src/irrlicht/math.rs#L373) |
| `condition; under key="setRotationDegrees" \| "setInverseRotationDegrees" \| "setRotationRadians" \| "setInverseRotationRadians"` | `key.contains("Inverse")` | Local state/value operations | Handled | [379](../../crates/crysirror-krkr/src/irrlicht/math.rs#L379) |
| `condition; under key="makeInverse" \| "getInverse" \| "getInversePrimitive"` | `key == "makeInverse"` | Local state/value operations | Handled | [395](../../crates/crysirror-krkr/src/irrlicht/math.rs#L395) |
| `key; under key="translateVect" \| "inverseTranslateVect" \| "inverseRotateVect"` | `"translateVect"` | Local state/value operations | Handled | [408](../../crates/crysirror-krkr/src/irrlicht/math.rs#L408) |
| `key; under key="translateVect" \| "inverseTranslateVect" \| "inverseRotateVect"` | `"inverseTranslateVect"` | Local state/value operations | Handled | [409](../../crates/crysirror-krkr/src/irrlicht/math.rs#L409) |
| `key; under key="translateVect" \| "inverseTranslateVect" \| "inverseRotateVect"` | `_` | Local state/value operations | Handled | [410](../../crates/crysirror-krkr/src/irrlicht/math.rs#L410) |
| `condition; under key="buildCameraLookAtMatrixLH" \| "buildCameraLookAtMatrixRH"` | `key.ends_with("LH")` | Mat4::look_at_lh | Handled | [431](../../crates/crysirror-krkr/src/irrlicht/math.rs#L431) |
| `condition; under key="setTextureScale" \| "setTextureScaleCenter"` | `key.ends_with("Center")` | Local state/value operations | Handled | [444](../../crates/crysirror-krkr/src/irrlicht/math.rs#L444) |
| `condition; under key=_` | `key.contains("Ortho")` | Mat4::orthographic_lh, Mat4::orthographic_rh | Handled | [462](../../crates/crysirror-krkr/src/irrlicht/math.rs#L462) |
| `condition; under key=_` | `key.contains("Fov")` | Local state/value operations | Handled | [469](../../crates/crysirror-krkr/src/irrlicht/math.rs#L469) |
| `key` | `"buildNDCToDCMatrix"` | accessors::rectangle, Mat4::from_scale, Vec3::new, Vec4::new | Handled | [287](../../crates/crysirror-krkr/src/irrlicht/math.rs#L287) |
| `key` | `"buildShadowMatrix"` | Vec3::from, Mat4::from_cols | Handled | [296](../../crates/crysirror-krkr/src/irrlicht/math.rs#L296) |
| `key` | `"buildTextureTransform"` | Mat4::from_cols, Vec4::new | Handled | [310](../../crates/crysirror-krkr/src/irrlicht/math.rs#L310) |
| `key` | `"transformPlane_new"` | Local state/value operations | Handled | [325](../../crates/crysirror-krkr/src/irrlicht/math.rs#L325) |
| `key` | `"getDefinitelyIdentityMatrix"` | Local state/value operations | Handled | [338](../../crates/crysirror-krkr/src/irrlicht/math.rs#L338) |
| `key` | `"setDefinitelyIdentityMatrix"` | Local state/value operations | Handled | [339](../../crates/crysirror-krkr/src/irrlicht/math.rs#L339) |
| `key` | `"isIdentity" \| "isIdentity_integer_base"` | Local state/value operations | Handled | [347](../../crates/crysirror-krkr/src/irrlicht/math.rs#L347) |
| `key` | `"makeIdentity"` | Local state/value operations | Handled | [350](../../crates/crysirror-krkr/src/irrlicht/math.rs#L350) |
| `key` | `"getScale"` | Vec3::new | Handled | [351](../../crates/crysirror-krkr/src/irrlicht/math.rs#L351) |
| `key` | `"getTranslation"` | Local state/value operations | Handled | [352](../../crates/crysirror-krkr/src/irrlicht/math.rs#L352) |
| `key` | `"getRotationDegrees"` | Quat::from_mat4, Vec3::from | Handled | [353](../../crates/crysirror-krkr/src/irrlicht/math.rs#L353) |
| `key` | `"setTranslation" \| "setInverseTranslation"` | Local state/value operations | Handled | [360](../../crates/crysirror-krkr/src/irrlicht/math.rs#L360) |
| `key` | `"setRotationDegrees" \| "setInverseRotationDegrees" \| "setRotationRadians" \| "setInverseRotationRadians"` | Quat::from_euler, Mat4::from_quat | Handled | [368](../../crates/crysirror-krkr/src/irrlicht/math.rs#L368) |
| `key` | `"setbyproduct" \| "setbyproduct_nocheck"` | Local state/value operations | Handled | [386](../../crates/crysirror-krkr/src/irrlicht/math.rs#L386) |
| `key` | `"makeInverse" \| "getInverse" \| "getInversePrimitive"` | Local state/value operations | Handled | [389](../../crates/crysirror-krkr/src/irrlicht/math.rs#L389) |
| `key` | `"interpolate"` | Local state/value operations | Handled | [400](../../crates/crysirror-krkr/src/irrlicht/math.rs#L400) |
| `key` | `"translateVect" \| "inverseTranslateVect" \| "inverseRotateVect"` | Local state/value operations | Handled | [405](../../crates/crysirror-krkr/src/irrlicht/math.rs#L405) |
| `key` | `"transformBox" \| "transformBoxEx"` | Local state/value operations | Handled | [415](../../crates/crysirror-krkr/src/irrlicht/math.rs#L415) |
| `key` | `"buildCameraLookAtMatrixLH" \| "buildCameraLookAtMatrixRH"` | Mat4::look_at_lh, Mat4::look_at_rh | Handled | [426](../../crates/crysirror-krkr/src/irrlicht/math.rs#L426) |
| `key` | `"setTextureTranslate"` | Local state/value operations | Handled | [437](../../crates/crysirror-krkr/src/irrlicht/math.rs#L437) |
| `key` | `"setTextureScale" \| "setTextureScaleCenter"` | Local state/value operations | Handled | [441](../../crates/crysirror-krkr/src/irrlicht/math.rs#L441) |
| `key` | `"setTextureRotationCenter"` | Vec4::new | Handled | [449](../../crates/crysirror-krkr/src/irrlicht/math.rs#L449) |
| `key` | `_` | Mat4::orthographic_lh, Mat4::orthographic_rh, Mat4::perspective_lh, Mat4::perspective_rh | Handled | [456](../../crates/crysirror-krkr/src/irrlicht/math.rs#L456) |

### irrlicht/math.rs / vector_members

```rust
fn vector_members(rt: &mut Rt, h: H, kind: &str) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `(two && name == "horizontalAngle") \|\| (!two && name.starts_with("angle"))` | Local state/value operations | Handled | [40](../../crates/crysirror-krkr/src/irrlicht/math.rs#L40) |
| `condition; under name=_` | `name == "angle"` | Local state/value operations | Handled | [58](../../crates/crysirror-krkr/src/irrlicht/math.rs#L58) |
| `name` | `"lengthSQ"` | Local state/value operations | Handled | [49](../../crates/crysirror-krkr/src/irrlicht/math.rs#L49) |
| `name` | `"horizontalAngle"` | Vec3::new | Handled | [50](../../crates/crysirror-krkr/src/irrlicht/math.rs#L50) |
| `name` | `_` | Local state/value operations | Handled | [58](../../crates/crysirror-krkr/src/irrlicht/math.rs#L58) |
| `name; under name=_` | `"rotateXYBy"` | Quat::from_rotation_z | Handled | [127](../../crates/crysirror-krkr/src/irrlicht/math.rs#L127) |
| `name; under name=_` | `"rotateXZBy"` | Quat::from_rotation_y | Handled | [128](../../crates/crysirror-krkr/src/irrlicht/math.rs#L128) |
| `name; under name=_` | `_` | Quat::from_rotation_x | Handled | [129](../../crates/crysirror-krkr/src/irrlicht/math.rs#L129) |
| `name` | `"dotProduct"` | Local state/value operations | Handled | [89](../../crates/crysirror-krkr/src/irrlicht/math.rs#L89) |
| `name` | `"crossProduct"` | Local state/value operations | Handled | [90](../../crates/crysirror-krkr/src/irrlicht/math.rs#L90) |
| `name` | `"equals"` | Local state/value operations | Handled | [91](../../crates/crysirror-krkr/src/irrlicht/math.rs#L91) |
| `name` | `"getDistanceFrom"` | Local state/value operations | Handled | [96](../../crates/crysirror-krkr/src/irrlicht/math.rs#L96) |
| `name` | `"getDistanceFromSQ"` | Local state/value operations | Handled | [97](../../crates/crysirror-krkr/src/irrlicht/math.rs#L97) |
| `name` | `"normalize"` | Local state/value operations | Handled | [98](../../crates/crysirror-krkr/src/irrlicht/math.rs#L98) |
| `name` | `"invert"` | Local state/value operations | Handled | [99](../../crates/crysirror-krkr/src/irrlicht/math.rs#L99) |
| `name` | `"getAngleWith"` | Local state/value operations | Handled | [100](../../crates/crysirror-krkr/src/irrlicht/math.rs#L100) |
| `name` | `"getInterpolated"` | Local state/value operations | Handled | [110](../../crates/crysirror-krkr/src/irrlicht/math.rs#L110) |
| `name` | `"getInterpolated_quadratic"` | Local state/value operations | Handled | [111](../../crates/crysirror-krkr/src/irrlicht/math.rs#L111) |
| `name` | `"interpolate"` | Local state/value operations | Handled | [115](../../crates/crysirror-krkr/src/irrlicht/math.rs#L115) |
| `name` | `"isBetweenPoints"` | Local state/value operations | Handled | [116](../../crates/crysirror-krkr/src/irrlicht/math.rs#L116) |
| `name` | `_` | Quat::from_rotation_z, Quat::from_rotation_y, Quat::from_rotation_x | Handled | [123](../../crates/crysirror-krkr/src/irrlicht/math.rs#L123) |
| `condition` | `name.starts_with("getInterpolated")` | Local state/value operations | Handled | [134](../../crates/crysirror-krkr/src/irrlicht/math.rs#L134) |

### irrlicht/mesh.rs / alloc

```rust
fn alloc(rt: &mut Rt, r: Arc<Resource>, frame: Option<i64>) -> Result<H>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `key == "getMeshBuffer2"` | TjsError::invalid_param | Handled | [71](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L71) |
| `condition` | `key == "getMeshBuffer" && need_int(&a, 0, key)? != 0` | Local state/value operations | Handled | [87](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L87) |

### irrlicht/mesh.rs / attach

```rust
fn attach(rt: &mut Rt, h: H, name: &str, a: &[V], pos: usize) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(name, "addMeshSceneNode" \| "addAnimatedMeshSceneNode")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [338](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L338) |
| `condition` | `name == "addAnimatedMeshSceneNode"` | Local state/value operations | Handled | [388](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L388) |
| `op` | `"getFrameNr"` | V::Integer | Handled | [407](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L407) |
| `op` | `"getStartFrame"` | Local state/value operations | Handled | [408](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L408) |
| `op` | `"getEndFrame"` | Local state/value operations | Handled | [409](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L409) |
| `op` | `"setCurrentFrame"` | joints::transition | Handled | [410](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L410) |
| `op` | `"setAnimationSpeed"` | V::Real | Handled | [421](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L421) |
| `op` | `"setFrameLoop"` | Local state/value operations | Handled | [425](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L425) |
| `op` | `"setLoopMode"` | V::Integer | Handled | [428](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L428) |
| `op` | `"setMD2Animation"` | V::Integer | Handled | [431](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L431) |
| `op` | `_` | Local state/value operations | Handled | [462](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L462) |

### irrlicht/mesh.rs / build_mesh

```rust
fn build_mesh(rt: &mut Rt, m: H, name: &str, args: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"addSphereMesh"` | Clip::lathe | Handled | [535](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L535) |
| `name` | `"addArrowMesh"` | Clip::lathe | Handled | [554](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L554) |
| `name` | `"addHillPlaneMesh"` | Clip::grid | Handled | [559](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L559) |
| `name` | `"addTerrainMesh"` | u64::from, std::array::from_fn, Clip::grid | Handled | [570](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L570) |
| `name` | `_` | TjsError::invalid_param | Unsupported: Unconditional rejection | [591](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L591) |
| `condition` | `name == "addTerrainMesh" && let Some(tex) = args.get(1).and_then(object_arg)` | V::Object | Handled | [595](../../crates/crysirror-krkr/src/irrlicht/mesh.rs#L595) |

### irrlicht/mesh/buffer.rs / install

```rust
fn install(rt: &mut Rt, buf: H, h: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"getVertexType"` | Local state/value operations | Handled | [114](../../crates/crysirror-krkr/src/irrlicht/mesh/buffer.rs#L114) |
| `name` | `"getVertexCount"` | Local state/value operations | Handled | [115](../../crates/crysirror-krkr/src/irrlicht/mesh/buffer.rs#L115) |
| `name` | `"getIndexCount"` | Local state/value operations | Handled | [116](../../crates/crysirror-krkr/src/irrlicht/mesh/buffer.rs#L116) |
| `name` | `"getMaterial"` | node::material | Handled | [117](../../crates/crysirror-krkr/src/irrlicht/mesh/buffer.rs#L117) |
| `name` | `"append"` | Local state/value operations | Handled | [118](../../crates/crysirror-krkr/src/irrlicht/mesh/buffer.rs#L118) |
| `name` | `_` | TjsError::invalid_param | Unsupported: Unconditional rejection | [122](../../crates/crysirror-krkr/src/irrlicht/mesh/buffer.rs#L122) |

### irrlicht/mesh/joints.rs / install

```rust
fn install(rt: &mut Rt, h: H, m: H) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under op="setJointMode"` | `!(0..=2).contains(&mode)` | Local state/value operations | Unsupported: joint mode | [218](../../crates/crysirror-krkr/src/irrlicht/mesh/joints.rs#L218) |
| `condition; under op=_` | `op == "getJointNode2"` | Local state/value operations | Handled | [238](../../crates/crysirror-krkr/src/irrlicht/mesh/joints.rs#L238) |
| `op` | `"setAnimationEndCallback"` | Local state/value operations | Handled | [204](../../crates/crysirror-krkr/src/irrlicht/mesh/joints.rs#L204) |
| `op` | `"setRenderFromIdentity"` | Local state/value operations | Handled | [207](../../crates/crysirror-krkr/src/irrlicht/mesh/joints.rs#L207) |
| `op` | `"setTransitionTime"` | Local state/value operations | Handled | [208](../../crates/crysirror-krkr/src/irrlicht/mesh/joints.rs#L208) |
| `op` | `"setJointMode"` | Local state/value operations | Handled | [216](../../crates/crysirror-krkr/src/irrlicht/mesh/joints.rs#L216) |
| `op` | `"animateJoints"` | Local state/value operations | Handled | [223](../../crates/crysirror-krkr/src/irrlicht/mesh/joints.rs#L223) |
| `op` | `_` | Local state/value operations | Handled | [234](../../crates/crysirror-krkr/src/irrlicht/mesh/joints.rs#L234) |

### irrlicht/node.rs / install

```rust
fn install(rt: &mut Rt, h: H, m: H, kind: &str) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `kind == "addCameraSceneNode"` | services::frustum, math::matrix | Handled | [107](../../crates/crysirror-krkr/src/irrlicht/node.rs#L107) |
| `condition` | `matches!( kind, "addEmptySceneNode" \| "addCameraSceneNode" \| "addLightSceneNode" )` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [135](../../crates/crysirror-krkr/src/irrlicht/node.rs#L135) |
| `condition; under op="getMaterial"` | `(!geometry && !rt.has_object_member(h, "__arc") && !rt.has_object_member(h, "__emitter")) \|\| need_int(&a, 0, op)? != 0` | Local state/value operations | Unsupported: material index | [173](../../crates/crysirror-krkr/src/irrlicht/node.rs#L173) |
| `condition; under op="getBoundingBox" \| "getTransformedBoundingBox"` | `op == "getBoundingBox"` | Local state/value operations | Handled | [215](../../crates/crysirror-krkr/src/irrlicht/node.rs#L215) |
| `op` | `"getType"` | graph::kind | Handled | [158](../../crates/crysirror-krkr/src/irrlicht/node.rs#L158) |
| `op` | `"isDebugObject"` | Local state/value operations | Handled | [163](../../crates/crysirror-krkr/src/irrlicht/node.rs#L163) |
| `op` | `"getMaterialCount"` | Local state/value operations | Handled | [166](../../crates/crysirror-krkr/src/irrlicht/node.rs#L166) |
| `op` | `"getMaterial"` | Local state/value operations | Handled | [172](../../crates/crysirror-krkr/src/irrlicht/node.rs#L172) |
| `op` | `"setMaterialType"` | Local state/value operations | Handled | [182](../../crates/crysirror-krkr/src/irrlicht/node.rs#L182) |
| `op` | `"addChild"` | Local state/value operations | Handled | [185](../../crates/crysirror-krkr/src/irrlicht/node.rs#L185) |
| `op` | `"removeChild"` | Local state/value operations | Handled | [186](../../crates/crysirror-krkr/src/irrlicht/node.rs#L186) |
| `op` | `"removeAll"` | Local state/value operations | Handled | [195](../../crates/crysirror-krkr/src/irrlicht/node.rs#L195) |
| `op` | `"getAbsolutePosition"` | Local state/value operations | Handled | [204](../../crates/crysirror-krkr/src/irrlicht/node.rs#L204) |
| `op` | `"getRelativeTransformation" \| "getAbsoluteTransformation"` | math::matrix | Handled | [207](../../crates/crysirror-krkr/src/irrlicht/node.rs#L207) |
| `op` | `"updateAbsolutePosition"` | Local state/value operations | Handled | [210](../../crates/crysirror-krkr/src/irrlicht/node.rs#L210) |
| `op` | `"getBoundingBox" \| "getTransformedBoundingBox"` | particles::bounds, math::bounds, collision::shape, Vec3::splat, Vec3::new | Handled | [214](../../crates/crysirror-krkr/src/irrlicht/node.rs#L214) |
| `op` | `"render"` | Local state/value operations | Handled | [240](../../crates/crysirror-krkr/src/irrlicht/node.rs#L240) |
| `op` | `_` | TjsError::invalid_param | Unsupported: Unconditional rejection | [241](../../crates/crysirror-krkr/src/irrlicht/node.rs#L241) |

### irrlicht/passes.rs / attachment

```rust
fn attachment(rt: &mut Rt, d: H) -> Result<&mut DepthStencil>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `buffers.len() >= 16 && !buffers.contains_key(&id)` | Local state/value operations | Unsupported: depth target limit | [11](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L11) |

### irrlicht/passes.rs / install

```rust
fn install(rt: &mut Rt, d: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `"drawStencilShadow"` | Local state/value operations | Handled | [164](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L164) |
| `op` | `"drawStencilShadowVolume"` | Local state/value operations | Handled | [165](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L165) |
| `op` | `"setMaterialRendererName" \| "setTextureCreationFlag" \| "fillMaterialStructureFromAttributes"` | Local state/value operations | Handled | [166](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L166) |
| `op` | `"getMeshManipulator" \| "clearZBuffer" \| "getFPS"` | Local state/value operations | Handled | [169](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L169) |
| `op` | `_` | Local state/value operations | Handled | [170](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L170) |
| `condition; under op="setTextureCreationFlag" \| "getTextureCreationFlag"` | `op == "getTextureCreationFlag"` | Local state/value operations | Handled | [193](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L193) |
| `condition; under op="setMaterialRendererName"` | `id >= 24 && id < integer(rt, d, "__renderers")?` | V::String | Handled | [209](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L209) |
| `op` | `"getMeshManipulator"` | Local state/value operations | Handled | [176](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L176) |
| `op` | `"clearZBuffer"` | Local state/value operations | Handled | [177](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L177) |
| `op` | `"getFPS"` | Local state/value operations | Handled | [178](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L178) |
| `op` | `"getPrimitiveCountDrawn"` | Local state/value operations | Handled | [179](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L179) |
| `op` | `"setTextureCreationFlag" \| "getTextureCreationFlag"` | Local state/value operations | Handled | [190](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L190) |
| `op` | `"setMaterialRendererName"` | V::String | Handled | [206](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L206) |
| `op` | `"createAttributesFromMaterial"` | Local state/value operations | Handled | [217](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L217) |
| `op` | `"fillMaterialStructureFromAttributes"` | Local state/value operations | Handled | [230](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L230) |
| `op` | `"drawStencilShadowVolume"` | animator::read, immediate::depth, immediate::matrix | Handled | [243](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L243) |
| `op` | `"drawStencilShadow"` | driver::color, driver::viewport, driver::target, driver::output | Handled | [263](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L263) |
| `op` | `_` | TjsError::invalid_param | Unsupported: Unconditional rejection | [280](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L280) |

### irrlicht/passes.rs / shadow

```rust
fn shadow(rt: &mut Rt, m: H, h: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!rt.host().irr_meshes.contains_key(&id.0)` | Local state/value operations | Unsupported: mesh required | [79](../../crates/crysirror-krkr/src/irrlicht/passes.rs#L79) |

### irrlicht/scene_io.rs / encode

```rust
fn encode(faces: &[Triangle], kind: i64, flags: i64) -> Result<Vec<u8>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `kind == STL && flags & 2 != 0` | Local state/value operations | Handled | [142](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L142) |

### irrlicht/scene_io.rs / load_node

```rust
fn load_node(rt: &mut Rt, m: H, d: H, p: H, n: Node<'_, '_>, depth: usize) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let (Some(k), Some(v)) = (a.attribute("name"), a.attribute("value"))` | Local state/value operations | Handled | [533](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L533) |
| `op; under op="addBillboardSceneNode" \| "addTextSceneNode" \| "addBillboardTextSceneNode"` | `"addTextSceneNode"` | Local state/value operations | Handled | [597](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L597) |
| `op; under op="addBillboardSceneNode" \| "addTextSceneNode" \| "addBillboardTextSceneNode"` | `"addBillboardTextSceneNode"` | Local state/value operations | Handled | [598](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L598) |
| `op; under op="addBillboardSceneNode" \| "addTextSceneNode" \| "addBillboardTextSceneNode"` | `_` | Local state/value operations | Handled | [601](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L601) |
| `condition; under op="addAnimatedMeshSceneNode" \| "addMeshSceneNode" \| "addWaterSurfaceSceneNode" \| "addTerrainSceneNode"` | `op == "addTerrainSceneNode"` | Local state/value operations | Handled | [614](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L614) |
| `condition; under op="addAnimatedMeshSceneNode" \| "addMeshSceneNode" \| "addWaterSurfaceSceneNode" \| "addTerrainSceneNode"` | `op == "addWaterSurfaceSceneNode"` | Local state/value operations | Handled | [617](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L617) |
| `op` | `"addEmptySceneNode" \| "addDummyTransformationSceneNode"` | Local state/value operations | Handled | [564](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L564) |
| `op` | `"addCubeSceneNode"` | Local state/value operations | Handled | [565](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L565) |
| `op` | `"addSphereSceneNode"` | Local state/value operations | Handled | [566](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L566) |
| `op` | `"addCameraSceneNode"` | Local state/value operations | Handled | [567](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L567) |
| `op` | `"addParticleSystemSceneNode"` | Local state/value operations | Handled | [568](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L568) |
| `op` | `"addLightSceneNode"` | lighting::construct | Handled | [569](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L569) |
| `op` | `"addSkyDomeSceneNode"` | Local state/value operations | Handled | [574](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L574) |
| `op` | `"addBillboardSceneNode" \| "addTextSceneNode" \| "addBillboardTextSceneNode"` | Local state/value operations | Handled | [587](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L587) |
| `op` | `"shadowVolume"` | Local state/value operations | Handled | [604](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L604) |
| `op` | `"addAnimatedMeshSceneNode" \| "addMeshSceneNode" \| "addWaterSurfaceSceneNode" \| "addTerrainSceneNode"` | mesh::generated | Handled | [605](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L605) |
| `op` | `_` | Local state/value operations | Unsupported: unsupported node | [630](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L630) |
| `condition` | `op == "shadowVolume"` | Local state/value operations | Handled | [632](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L632) |

### irrlicht/scene_io.rs / register

```rust
fn register(rt: &mut Rt, m: H, d: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op.starts_with("save")` | files::output, crate::binary_stream::commit | Handled | [243](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L243) |
| `condition` | `matches!(kind, IRR \| STL \| DAE)` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [279](../../crates/crysirror-krkr/src/irrlicht/scene_io.rs#L279) |

### irrlicht/services.rs / install

```rust
fn install(rt: &mut Rt, m: H, d: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `key == "__factory"` | Local state/value operations | Handled | [154](../../crates/crysirror-krkr/src/irrlicht/services.rs#L154) |
| `condition` | `matches!(op, "getSceneNodeFactory" \| "getSceneNodeAnimatorFactory") && need_int(&a, 0, op)? != 0` | Local state/value operations | Handled | [161](../../crates/crysirror-krkr/src/irrlicht/services.rs#L161) |
| `condition` | `matches!(op, "getSceneNodeFactory" \| "getSceneNodeAnimatorFactory")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [161](../../crates/crysirror-krkr/src/irrlicht/services.rs#L161) |
| `op` | `"addBillboardTextSceneNode"` | Local state/value operations | Handled | [181](../../crates/crysirror-krkr/src/irrlicht/services.rs#L181) |
| `op` | `"addTextSceneNode"` | Local state/value operations | Handled | [182](../../crates/crysirror-krkr/src/irrlicht/services.rs#L182) |
| `op` | `"addQuake3SceneNode"` | Local state/value operations | Handled | [183](../../crates/crysirror-krkr/src/irrlicht/services.rs#L183) |
| `op` | `"registerNodeForRendering"` | Local state/value operations | Handled | [184](../../crates/crysirror-krkr/src/irrlicht/services.rs#L184) |
| `op` | `_` | Local state/value operations | Handled | [185](../../crates/crysirror-krkr/src/irrlicht/services.rs#L185) |
| `op` | `"addQuake3SceneNode"` | Local state/value operations | Handled | [191](../../crates/crysirror-krkr/src/irrlicht/services.rs#L191) |
| `op` | `"registerNodeForRendering"` | Local state/value operations | Handled | [224](../../crates/crysirror-krkr/src/irrlicht/services.rs#L224) |
| `op` | `"postEventFromUser"` | TjsError::invalid_param | Handled | [233](../../crates/crysirror-krkr/src/irrlicht/services.rs#L233) |
| `op` | `_` | Local state/value operations | Handled | [251](../../crates/crysirror-krkr/src/irrlicht/services.rs#L251) |

### kag.rs / install_profile

```rust
fn install_profile(rt: &mut Rt, profile: Profile) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name; under name="ignoreCR" \| "processSpecialTags" \| "debugLevel"` | `"ignoreCR"` | Local state/value operations | Handled | [509](../../crates/crysirror-krkr/src/kag.rs#L509) |
| `name; under name="ignoreCR" \| "processSpecialTags" \| "debugLevel"` | `"processSpecialTags"` | Local state/value operations | Handled | [510](../../crates/crysirror-krkr/src/kag.rs#L510) |
| `name; under name="ignoreCR" \| "processSpecialTags" \| "debugLevel"` | `_` | h.wrap, KagError::host | Handled | [511](../../crates/crysirror-krkr/src/kag.rs#L511) |
| `name` | `"ignoreCR" \| "processSpecialTags" \| "debugLevel"` | h.wrap, KagError::host | Handled | [507](../../crates/crysirror-krkr/src/kag.rs#L507) |
| `name` | `"curStorage"` | Local state/value operations | Handled | [521](../../crates/crysirror-krkr/src/kag.rs#L521) |
| `name` | `_` | Local state/value operations | Handled: read-only KAG parser property | [529](../../crates/crysirror-krkr/src/kag.rs#L529) |

### kag_ext.rs / install

```rust
fn install(rt: &mut Rt, c: ObjectHandle, profile: Profile) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `profile == Profile::Ex && !matches!(name, "multiLineTagEnabled" \| "paramMacros")` | Local state/value operations | Handled | [449](../../crates/crysirror-krkr/src/kag_ext.rs#L449) |
| `condition` | `matches!(name, "multiLineTagEnabled" \| "paramMacros")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [449](../../crates/crysirror-krkr/src/kag_ext.rs#L449) |
| `condition` | `name == "attribNameMacros" && profile != Profile::Exb` | Local state/value operations | Handled | [452](../../crates/crysirror-krkr/src/kag_ext.rs#L452) |
| `name` | `"multiLineTagEnabled"` | Variant::Integer | Handled | [463](../../crates/crysirror-krkr/src/kag_ext.rs#L463) |
| `name` | `"numericMacroArgumentsEnabled"` | Variant::Integer | Handled | [464](../../crates/crysirror-krkr/src/kag_ext.rs#L464) |
| `name` | `"localVariablesDepth"` | Variant::Integer | Handled | [467](../../crates/crysirror-krkr/src/kag_ext.rs#L467) |
| `name` | `"whileStackDepth"` | Variant::Integer | Handled | [468](../../crates/crysirror-krkr/src/kag_ext.rs#L468) |
| `name` | `"ifLevel"` | Variant::Integer | Handled | [469](../../crates/crysirror-krkr/src/kag_ext.rs#L469) |
| `name` | `"currentLocalVariables" \| "lf"` | Variant::self_bound | Handled | [470](../../crates/crysirror-krkr/src/kag_ext.rs#L470) |
| `name` | `"prelf"` | Variant::self_bound | Handled | [474](../../crates/crysirror-krkr/src/kag_ext.rs#L474) |
| `name` | `"localVariables"` | Variant::Object | Handled | [477](../../crates/crysirror-krkr/src/kag_ext.rs#L477) |
| `name` | `"attribNameMacros" if p.is_exb()` | Variant::Object | Handled | [478](../../crates/crysirror-krkr/src/kag_ext.rs#L478) |
| `name` | `"pmacros" \| "paramMacros"` | Variant::Object | Handled | [479](../../crates/crysirror-krkr/src/kag_ext.rs#L479) |
| `name` | `"enableNP"` | Variant::Integer | Handled | [480](../../crates/crysirror-krkr/src/kag_ext.rs#L480) |
| `name` | `"fuzzyReturn"` | Variant::Integer | Handled | [481](../../crates/crysirror-krkr/src/kag_ext.rs#L481) |
| `name` | `"returnErrorStorage"` | Variant::String | Handled | [482](../../crates/crysirror-krkr/src/kag_ext.rs#L482) |
| `name` | `_` | Local state/value operations | Unsupported: unknown ExtKAGParser property | [483](../../crates/crysirror-krkr/src/kag_ext.rs#L483) |
| `condition; under name="multiLineTagEnabled" \| "numericMacroArgumentsEnabled"` | `name == "multiLineTagEnabled"` | Local state/value operations | Handled | [488](../../crates/crysirror-krkr/src/kag_ext.rs#L488) |
| `name` | `"multiLineTagEnabled" \| "numericMacroArgumentsEnabled"` | Local state/value operations | Handled | [487](../../crates/crysirror-krkr/src/kag_ext.rs#L487) |
| `name` | `"fuzzyReturn"` | Local state/value operations | Handled | [496](../../crates/crysirror-krkr/src/kag_ext.rs#L496) |
| `name` | `"enableNP"` | Local state/value operations | Handled | [501](../../crates/crysirror-krkr/src/kag_ext.rs#L501) |
| `name` | `"returnErrorStorage"` | Local state/value operations | Handled | [506](../../crates/crysirror-krkr/src/kag_ext.rs#L506) |
| `name` | `_` | Local state/value operations | Handled: ExtKAGParser {name} is read-only | [513](../../crates/crysirror-krkr/src/kag_ext.rs#L513) |

### kag_ext.rs / prepare_tag_values

```rust
fn prepare_tag_values(
    rt: &mut Rt,
    h: ObjectHandle,
    original: &Tag,
    resolved: &Tag,
) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name != "tagname" && name != "cond" && resolved .attributes .iter() .any(\|a\| a.name() == Some(name.as_str()))` | Local state/value operations | Handled | [224](../../crates/crysirror-krkr/src/kag_ext.rs#L224) |

### kag_ext_save.rs / decode

```rust
fn decode(rt: &Rt, h: ObjectHandle, ordered_pairs: bool) -> Result<(NativeExtControl, Vec<Vec<Attribute>>)>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `number(rt, sentinel, key, 4 * 1024 * 1024)? != value` | Local state/value operations | Unsupported: native Ext call/while sentinel mismatch | [327](../../crates/crysirror-krkr/src/kag_ext_save.rs#L327) |

### kaicho_plugin.rs / effect

```rust
fn effect(rt: &mut Rt, name: &str, options: ObjectHandle) -> Result<SubtreeTransitionEffect>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name == "blur"` | Local state/value operations | Handled | [57](../../crates/crysirror-krkr/src/kaicho_plugin.rs#L57) |
| `condition` | `name == "blur"` | Local state/value operations | Handled | [75](../../crates/crysirror-krkr/src/kaicho_plugin.rs#L75) |

### layer_ex.rs / glitch_transition

```rust
fn glitch_transition(rt: &mut Rt, name: &str, options: ObjectHandle, has_source: bool) -> Result<GlitchStart>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name == "loopglitch"` | Local state/value operations | Handled | [273](../../crates/crysirror-krkr/src/layer_ex.rs#L273) |
| `condition` | `name == "glitch"` | Local state/value operations | Handled | [289](../../crates/crysirror-krkr/src/layer_ex.rs#L289) |

### magick.rs / install

```rust
fn install(rt: &mut Rt, _: &str) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"GRAY" \| "MONO"` | Local state/value operations | Handled | [328](../../crates/crysirror-krkr/src/magick.rs#L328) |
| `name` | `"RGBA" \| "QRGBA"` | Local state/value operations | Handled | [329](../../crates/crysirror-krkr/src/magick.rs#L329) |
| `name` | `_` | Local state/value operations | Handled | [330](../../crates/crysirror-krkr/src/magick.rs#L330) |

### magick.rs / new_image

```rust
fn new_image(rt: &mut Rt, s: Option<Surface>) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `key` | `"columns"` | Local state/value operations | Handled | [137](../../crates/crysirror-krkr/src/magick.rs#L137) |
| `key` | `"rows"` | Local state/value operations | Handled | [138](../../crates/crysirror-krkr/src/magick.rs#L138) |
| `key` | `_` | Local state/value operations | Handled | [139](../../crates/crysirror-krkr/src/magick.rs#L139) |
| `name` | `"read"` | crysirror_image::decode_standard, profiles::load | Handled | [172](../../crates/crysirror-krkr/src/magick.rs#L172) |
| `name` | `"display"` | crate::psbfile_plugin::defer_rgba | Handled | [179](../../crates/crysirror-krkr/src/magick.rs#L179) |
| `name` | `"write"` | profiles::write | Handled | [185](../../crates/crysirror-krkr/src/magick.rs#L185) |
| `name` | `_` | pixel_edit::apply | Handled | [190](../../crates/crysirror-krkr/src/magick.rs#L190) |

### magick.rs / operation

```rust
fn operation(rt: &Rt, h: H, name: &str, a: &[V]) -> Result<Edit>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under name="crop" \| "zoom" \| "resize" \| "sample" \| "scale"` | `name == "crop"` | u32::try_from | Handled | [237](../../crates/crysirror-krkr/src/magick.rs#L237) |
| `name` | `"flip" \| "flop"` | Local state/value operations | Handled | [214](../../crates/crysirror-krkr/src/magick.rs#L214) |
| `name` | `"negate"` | Local state/value operations | Handled | [217](../../crates/crysirror-krkr/src/magick.rs#L217) |
| `name` | `"normalize"` | Local state/value operations | Handled | [220](../../crates/crysirror-krkr/src/magick.rs#L220) |
| `name` | `"equalize"` | Local state/value operations | Handled | [221](../../crates/crysirror-krkr/src/magick.rs#L221) |
| `name` | `"trim"` | Local state/value operations | Handled | [222](../../crates/crysirror-krkr/src/magick.rs#L222) |
| `name` | `"opacity"` | Edit::Opacity | Handled | [223](../../crates/crysirror-krkr/src/magick.rs#L223) |
| `name` | `"threshold"` | Edit::Threshold | Handled | [224](../../crates/crysirror-krkr/src/magick.rs#L224) |
| `name` | `"solarize"` | Edit::Solarize | Handled | [225](../../crates/crysirror-krkr/src/magick.rs#L225) |
| `name` | `"blur"` | Edit::Blur | Handled | [226](../../crates/crysirror-krkr/src/magick.rs#L226) |
| `name` | `"sharpen"` | Edit::Sharpen | Handled | [227](../../crates/crysirror-krkr/src/magick.rs#L227) |
| `name` | `"rotate"` | Edit::Rotate | Handled | [228](../../crates/crysirror-krkr/src/magick.rs#L228) |
| `name` | `"contrast"` | Edit::Contrast | Handled | [229](../../crates/crysirror-krkr/src/magick.rs#L229) |
| `name` | `"roll"` | Edit::Roll | Handled | [230](../../crates/crysirror-krkr/src/magick.rs#L230) |
| `name` | `"crop" \| "zoom" \| "resize" \| "sample" \| "scale"` | u32::try_from, f64::from | Handled | [231](../../crates/crysirror-krkr/src/magick.rs#L231) |
| `name` | `_` | TjsError::invalid_param | Unsupported: Unconditional rejection | [275](../../crates/crysirror-krkr/src/magick.rs#L275) |

### magick/colors.rs / factories

```rust
fn factories(rt: &mut Rt, c: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `key == "HSL"` | Local state/value operations | Handled | [8](../../crates/crysirror-krkr/src/magick/colors.rs#L8) |
| `condition` | `key == "scaleDoubleToQuantum"` | V::Integer | Handled | [27](../../crates/crysirror-krkr/src/magick/colors.rs#L27) |

### magick/draw.rs / install

```rust
fn install(rt: &mut Rt, module: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name.ends_with("Color") && let Some(h) = a[0].object_handle()` | V::Octet | Handled | [52](../../crates/crysirror-krkr/src/magick/draw.rs#L52) |
| `condition` | `name == "DashArray"` | V::Object | Handled | [57](../../crates/crysirror-krkr/src/magick/draw.rs#L57) |

### magick/operations.rs / channel

```rust
fn channel(id: i64) -> Result<u8>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `id` | `1 \| 2 \| 4 \| 8` | Local state/value operations | Handled | [51](../../crates/crysirror-krkr/src/magick/operations.rs#L51) |
| `id` | `0 \| 7 \| 15 \| 0x7ffffff` | Local state/value operations | Handled | [52](../../crates/crysirror-krkr/src/magick/operations.rs#L52) |
| `id` | `_` | Local state/value operations | Unsupported: invalid channel | [53](../../crates/crysirror-krkr/src/magick/operations.rs#L53) |

### magick/operations.rs / operation

```rust
fn operation(rt: &mut Rt, h: H, name: &str, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under name="transformOrigin" \| "transformScale" \| "transformReset"` | `name == "transformReset"` | Local state/value operations | Handled | [217](../../crates/crysirror-krkr/src/magick/operations.rs#L217) |
| `condition; under name="transformOrigin" \| "transformScale" \| "transformReset"` | `name == "transformScale"` | Local state/value operations | Handled | [226](../../crates/crysirror-krkr/src/magick/operations.rs#L226) |
| `condition; under name="getPixelColor" \| "setPixelColor"` | `name == "getPixelColor"` | colors::pixel | Handled | [244](../../crates/crysirror-krkr/src/magick/operations.rs#L244) |
| `condition; under name="setAttribute" \| "getAttribute" \| "getDefineValue" \| "setDefineValue" \| "getDefineSet" \| "setDefineSet"` | `name.ends_with("Attribute")` | Local state/value operations | Handled | [270](../../crates/crysirror-krkr/src/magick/operations.rs#L270) |
| `condition; under name="setAttribute" \| "getAttribute" \| "getDefineValue" \| "setDefineValue" \| "getDefineSet" \| "setDefineSet"` | `name.starts_with("get")` | String::new | Handled | [278](../../crates/crysirror-krkr/src/magick/operations.rs#L278) |
| `condition; under name="setAttribute" \| "getAttribute" \| "getDefineValue" \| "setDefineValue" \| "getDefineSet" \| "setDefineSet"` | `name.ends_with("Set")` | Local state/value operations | Handled | [280](../../crates/crysirror-krkr/src/magick/operations.rs#L280) |
| `condition; under name="setAttribute" \| "getAttribute" \| "getDefineValue" \| "setDefineValue" \| "getDefineSet" \| "setDefineSet"` | `name.ends_with("Set") && need_int(a, index, name)? == 0` | Local state/value operations | Handled | [288](../../crates/crysirror-krkr/src/magick/operations.rs#L288) |
| `condition; under name="setAttribute" \| "getAttribute" \| "getDefineValue" \| "setDefineValue" \| "getDefineSet" \| "setDefineSet"` | `name.ends_with("Set")` | String::new | Handled | [294](../../crates/crysirror-krkr/src/magick/operations.rs#L294) |
| `name` | `"transformOrigin" \| "transformScale" \| "transformReset"` | TjsError::bad_param_count, affine::combine | Handled | [216](../../crates/crysirror-krkr/src/magick/operations.rs#L216) |
| `name` | `"getPixelColor" \| "setPixelColor"` | colors::pixel | Handled | [237](../../crates/crysirror-krkr/src/magick/operations.rs#L237) |
| `name` | `"signature"` | crysirror_resource::checksum::sha256 | Handled | [252](../../crates/crysirror-krkr/src/magick/operations.rs#L252) |
| `name` | `"compare"` | Local state/value operations | Handled | [256](../../crates/crysirror-krkr/src/magick/operations.rs#L256) |
| `name` | `"getGamma"` | Local state/value operations | Handled | [262](../../crates/crysirror-krkr/src/magick/operations.rs#L262) |
| `name` | `"setAttribute" \| "getAttribute" \| "getDefineValue" \| "setDefineValue" \| "getDefineSet" \| "setDefineSet"` | String::new | Handled | [268](../../crates/crysirror-krkr/src/magick/operations.rs#L268) |
| `name` | `"fontTypeMetrics"` | Local state/value operations | Handled | [303](../../crates/crysirror-krkr/src/magick/operations.rs#L303) |
| `name` | `k if k.contains("Chroma")` | TjsError::bad_param_count | Handled | [336](../../crates/crysirror-krkr/src/magick/operations.rs#L336) |
| `name` | `_` | Local state/value operations | Empty handler: Original no-op status not established | [360](../../crates/crysirror-krkr/src/magick/operations.rs#L360) |
| `condition; under name="magnify" \| "minify"` | `name == "magnify"` | Local state/value operations | Handled | [370](../../crates/crysirror-krkr/src/magick/operations.rs#L370) |
| `name; under name="border" \| "extent" \| "shave" \| "chop" \| "raise"` | `"extent"` | fx::extent | Handled | [397](../../crates/crysirror-krkr/src/magick/operations.rs#L397) |
| `name; under name="border" \| "extent" \| "shave" \| "chop" \| "raise"` | `"chop"` | fx::chop | Handled | [398](../../crates/crysirror-krkr/src/magick/operations.rs#L398) |
| `name; under name="border" \| "extent" \| "shave" \| "chop" \| "raise"` | `"shave"` | fx::extent | Handled | [399](../../crates/crysirror-krkr/src/magick/operations.rs#L399) |
| `name; under name="border" \| "extent" \| "shave" \| "chop" \| "raise"` | `"raise"` | fx::bevel | Handled | [405](../../crates/crysirror-krkr/src/magick/operations.rs#L405) |
| `name; under name="border" \| "extent" \| "shave" \| "chop" \| "raise"` | `_` | fx::extent | Handled | [409](../../crates/crysirror-krkr/src/magick/operations.rs#L409) |
| `condition; under name="setGamma1" \| "setGamma3"` | `name == "setGamma3"` | Local state/value operations | Handled | [431](../../crates/crysirror-krkr/src/magick/operations.rs#L431) |
| `condition; under name="transparent" \| "opaque"` | `name == "opaque"` | Local state/value operations | Handled | [498](../../crates/crysirror-krkr/src/magick/operations.rs#L498) |
| `condition; under name="floodFillOpacity" \| "matteFloodfill"` | `name == "matteFloodfill"` | Local state/value operations | Handled | [506](../../crates/crysirror-krkr/src/magick/operations.rs#L506) |
| `name; under name="swirl" \| "implode" \| "wave" \| "shear" \| "spread"` | `"swirl"` | Distort::Swirl | Handled | [533](../../crates/crysirror-krkr/src/magick/operations.rs#L533) |
| `name; under name="swirl" \| "implode" \| "wave" \| "shear" \| "spread"` | `"implode"` | Distort::Implode | Handled | [534](../../crates/crysirror-krkr/src/magick/operations.rs#L534) |
| `name; under name="swirl" \| "implode" \| "wave" \| "shear" \| "spread"` | `"wave"` | Distort::Wave | Handled | [535](../../crates/crysirror-krkr/src/magick/operations.rs#L535) |
| `name; under name="swirl" \| "implode" \| "wave" \| "shear" \| "spread"` | `"shear"` | Distort::Shear | Handled | [536](../../crates/crysirror-krkr/src/magick/operations.rs#L536) |
| `name; under name="swirl" \| "implode" \| "wave" \| "shear" \| "spread"` | `_` | Distort::Spread | Handled | [537](../../crates/crysirror-krkr/src/magick/operations.rs#L537) |
| `condition; under name="quantize" \| "segment" \| "map" \| "cycleColormap" \| "getColorMap" \| "setColorMap"` | `name == "map"` | fx::quantize, fx::remap_palette | Handled | [546](../../crates/crysirror-krkr/src/magick/operations.rs#L546) |
| `condition; under name="quantize" \| "segment" \| "map" \| "cycleColormap" \| "getColorMap" \| "setColorMap"` | `name == "segment"` | Local state/value operations | Handled | [551](../../crates/crysirror-krkr/src/magick/operations.rs#L551) |
| `name; under name="quantize" \| "segment" \| "map" \| "cycleColormap" \| "getColorMap" \| "setColorMap"` | `"getColorMap"` | colors::pixel | Handled | [558](../../crates/crysirror-krkr/src/magick/operations.rs#L558) |
| `name; under name="quantize" \| "segment" \| "map" \| "cycleColormap" \| "getColorMap" \| "setColorMap"` | `"setColorMap"` | fx::replace | Handled | [565](../../crates/crysirror-krkr/src/magick/operations.rs#L565) |
| `name; under name="quantize" \| "segment" \| "map" \| "cycleColormap" \| "getColorMap" \| "setColorMap"` | `"cycleColormap"` | fx::map_colors | Handled | [571](../../crates/crysirror-krkr/src/magick/operations.rs#L571) |
| `name; under name="quantize" \| "segment" \| "map" \| "cycleColormap" \| "getColorMap" \| "setColorMap"` | `_` | Local state/value operations | Empty handler: Original no-op status not established | [577](../../crates/crysirror-krkr/src/magick/operations.rs#L577) |
| `condition; under name=_` | `matches!(name, "adaptiveThreshold" \| "shade")` | Local state/value operations | Handled | [582](../../crates/crysirror-krkr/src/magick/operations.rs#L582) |
| `condition; under name=_` | `matches!(name, "adaptiveThreshold" \| "shade")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [582](../../crates/crysirror-krkr/src/magick/operations.rs#L582) |
| `condition; under name=_` | `name == "adaptiveThreshold"` | Local state/value operations | Handled | [587](../../crates/crysirror-krkr/src/magick/operations.rs#L587) |
| `name; under name=_` | `"adaptiveThreshold"` | Local::Threshold | Handled | [593](../../crates/crysirror-krkr/src/magick/operations.rs#L593) |
| `name; under name=_` | `"oilPaint"` | Local state/value operations | Handled | [594](../../crates/crysirror-krkr/src/magick/operations.rs#L594) |
| `name; under name=_` | `"enhance"` | Local state/value operations | Handled | [595](../../crates/crysirror-krkr/src/magick/operations.rs#L595) |
| `name; under name=_` | `"emboss"` | Local state/value operations | Handled | [596](../../crates/crysirror-krkr/src/magick/operations.rs#L596) |
| `name; under name=_` | `"edge"` | Local state/value operations | Handled | [597](../../crates/crysirror-krkr/src/magick/operations.rs#L597) |
| `name; under name=_` | `"charcoal"` | Local state/value operations | Handled | [598](../../crates/crysirror-krkr/src/magick/operations.rs#L598) |
| `name; under name=_` | `"shade"` | Local::Shade | Handled | [599](../../crates/crysirror-krkr/src/magick/operations.rs#L599) |
| `name; under name=_` | `"medianFilter" \| "despeckle"` | Local state/value operations | Handled | [600](../../crates/crysirror-krkr/src/magick/operations.rs#L600) |
| `name; under name=_` | `_` | Local state/value operations | Unsupported: unknown filter | [601](../../crates/crysirror-krkr/src/magick/operations.rs#L601) |
| `name` | `"stegano"` | fx::watermark | Handled | [367](../../crates/crysirror-krkr/src/magick/operations.rs#L367) |
| `name` | `"magnify" \| "minify"` | pixel_edit::apply | Handled | [368](../../crates/crysirror-krkr/src/magick/operations.rs#L368) |
| `name` | `"erase"` | Local state/value operations | Handled | [385](../../crates/crysirror-krkr/src/magick/operations.rs#L385) |
| `name` | `"border" \| "extent" \| "shave" \| "chop" \| "raise"` | fx::extent, fx::chop, fx::bevel | Handled | [391](../../crates/crysirror-krkr/src/magick/operations.rs#L391) |
| `name` | `"channel"` | Local state/value operations | Handled | [418](../../crates/crysirror-krkr/src/magick/operations.rs#L418) |
| `name` | `"setGamma1" \| "setGamma3"` | fx::curve | Handled | [428](../../crates/crysirror-krkr/src/magick/operations.rs#L428) |
| `name` | `"level" \| "levelChannel"` | usize::from, fx::curve | Handled | [443](../../crates/crysirror-krkr/src/magick/operations.rs#L443) |
| `name` | `"modulate"` | fx::modulate | Handled | [458](../../crates/crysirror-krkr/src/magick/operations.rs#L458) |
| `name` | `"sigmoidalContrast"` | fx::curve | Handled | [464](../../crates/crysirror-krkr/src/magick/operations.rs#L464) |
| `name` | `"gaussianBlur"` | pixel_edit::apply, Edit::Blur | Handled | [482](../../crates/crysirror-krkr/src/magick/operations.rs#L482) |
| `name` | `"unsharpmask"` | fx::unsharp | Handled | [483](../../crates/crysirror-krkr/src/magick/operations.rs#L483) |
| `name` | `"texture"` | fx::tile | Handled | [492](../../crates/crysirror-krkr/src/magick/operations.rs#L492) |
| `name` | `"stereo"` | fx::stereo | Handled | [493](../../crates/crysirror-krkr/src/magick/operations.rs#L493) |
| `name` | `"addNoise"` | fx::add_noise | Handled | [494](../../crates/crysirror-krkr/src/magick/operations.rs#L494) |
| `name` | `"transparent" \| "opaque"` | fx::replace | Handled | [495](../../crates/crysirror-krkr/src/magick/operations.rs#L495) |
| `name` | `"floodFillOpacity" \| "matteFloodfill"` | fx::flood_alpha | Handled | [505](../../crates/crysirror-krkr/src/magick/operations.rs#L505) |
| `name` | `"swirl" \| "implode" \| "wave" \| "shear" \| "spread"` | Distort::Swirl, Distort::Implode, Distort::Wave, Distort::Shear, Distort::Spread | Handled | [529](../../crates/crysirror-krkr/src/magick/operations.rs#L529) |
| `name` | `"quantize" \| "segment" \| "map" \| "cycleColormap" \| "getColorMap" \| "setColorMap"` | fx::quantize, fx::remap_palette, colors::pixel, fx::replace, fx::map_colors | Handled | [541](../../crates/crysirror-krkr/src/magick/operations.rs#L541) |
| `name` | `_` | Local::Threshold, Local::Shade, fx::local | Handled | [581](../../crates/crysirror-krkr/src/magick/operations.rs#L581) |

### magick/profiles.rs / set

```rust
fn set(rt: &mut Rt, h: H, name: &str, v: V) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name.is_empty() \|\| name.len() > 128 \|\| data.len() > 8 << 20` | TjsError::invalid_param | Unsupported: Unconditional rejection | [36](../../crates/crysirror-krkr/src/magick/profiles.rs#L36) |
| `condition` | `name == "*"` | Local state/value operations | Handled | [40](../../crates/crysirror-krkr/src/magick/profiles.rs#L40) |

### memfile_plugin.rs / request

```rust
fn request(rt: &mut Rt, request: StorageRequest) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under request.action=StorageAction::ReadBinary` | `!matches!(request.mode.as_str(), "" \| "b")` | Local state/value operations | Unsupported: memfile: offset read stream modes are not mapped | [193](../../crates/crysirror-krkr/src/memfile_plugin.rs#L193) |
| `condition; under request.action=StorageAction::WriteBinary(bytes)` | `!matches!(request.mode.as_str(), "" \| "b")` | Local state/value operations | Unsupported: memfile: offset/append stream modes are not mapped | [207](../../crates/crysirror-krkr/src/memfile_plugin.rs#L207) |

### menus.rs / poll

```rust
fn poll(
    rt: &mut Rt,
    host: &mut dyn crysirror_core::service::HostServices,
    client: crysirror_core::state::ClientId,
) -> anyhow::Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `e.menu_bar == Some(id) && e.widget.owner == client.0` | Local state/value operations | Handled | [901](../../crates/crysirror-krkr/src/menus.rs#L901) |
| `condition` | `!dispatch_message(rt, window, 0x112, command, 0)? && crate::plugin_ports::window_ex::member_in_class_chain( rt, window, "onExSystemMenuSelected", ) && value.object_handle().is_some_and(\|h\|rt.object_valid(h))` | Local state/value operations | Handled | [914](../../crates/crysirror-krkr/src/menus.rs#L914) |
| `condition` | `event.menu_bar != Some(id) \|\| event.widget.owner != client.0` | Local state/value operations | Handled | [946](../../crates/crysirror-krkr/src/menus.rs#L946) |

### menus.rs / set_bitmap

```rust
fn set_bitmap(rt: &mut Rt, h: ObjectHandle, name: &str, value: &Variant) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"bmpChecked"` | Local state/value operations | Handled | [214](../../crates/crysirror-krkr/src/menus.rs#L214) |
| `name` | `"bmpUnchecked"` | Local state/value operations | Handled | [215](../../crates/crysirror-krkr/src/menus.rs#L215) |
| `name` | `_` | Local state/value operations | Handled | [216](../../crates/crysirror-krkr/src/menus.rs#L216) |

### menus.rs / sync

```rust
fn sync(host: &mut KrkrHost) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!specs.iter().any(\|s\| old["id"] == s.id)` | host.ui_op | Handled | [303](../../crates/crysirror-krkr/src/menus.rs#L303) |

### messenger.rs / install

```rust
fn install(rt: &mut Rt) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `v.is_truthy() && !enabled(rt, h) && let V::String(key) = rt.object_member(h, "__storeHWND")` | Local state/value operations | Handled | [176](../../crates/crysirror-krkr/src/messenger.rs#L176) |
| `condition; under mode.to_integer()?=0` | `!matches!(a[2], V::String(_) \| V::Object(_) \| V::Closure(_))` | TjsError::runtime | Unsupported: expected TJS message receiver | [219](../../crates/crysirror-krkr/src/messenger.rs#L219) |
| `mode.to_integer()?` | `0` | TjsError::bad_param_count, TjsError::runtime, V::Object | Handled | [215](../../crates/crysirror-krkr/src/messenger.rs#L215) |
| `mode.to_integer()?` | `1` | Local state/value operations | Handled | [225](../../crates/crysirror-krkr/src/messenger.rs#L225) |
| `mode.to_integer()?` | `_` | TjsError::runtime | Unsupported: invalid registration mode | [228](../../crates/crysirror-krkr/src/messenger.rs#L228) |

### messenger.rs / install_receiver

```rust
fn install_receiver(rt: &mut Rt) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name == "wmrStart"` | Local state/value operations | Handled | [154](../../crates/crysirror-krkr/src/messenger.rs#L154) |

### messenger.rs / receive

```rust
fn receive(rt: &mut Rt, h: H, key: &str, w: i64, l: i64) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `rt.object_valid(h) && let Some(msg)=key.strip_prefix("__msg_i_").and_then(\|s\|s.parse().ok())` | crate::classic_plugins::trace, crate::classic_plugins::tray_message | Handled | [61](../../crates/crysirror-krkr/src/messenger.rs#L61) |

### messenger.rs / send

```rust
fn send(rt: &mut Rt, h: H, name: &str, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name.starts_with("post")` | TjsError::runtime | Handled | [118](../../crates/crysirror-krkr/src/messenger.rs#L118) |

### messenger.rs / store

```rust
fn store(rt: &mut Rt, h: H, key: &str) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `key.len() > 128 \|\| key.contains(['/', '\\', '\0', ':'])` | TjsError::runtime | Unsupported: invalid window key | [52](../../crates/crysirror-krkr/src/messenger.rs#L52) |

### minizip_plugin.rs / zip_add

```rust
fn zip_add(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `method` | `METHOD_STORE` | Local state/value operations | Handled | [242](../../crates/crysirror-krkr/src/minizip_plugin.rs#L242) |
| `method` | `METHOD_DEFLATE \| 1` | Method::Deflate | Handled | [243](../../crates/crysirror-krkr/src/minizip_plugin.rs#L243) |
| `method` | `METHOD_BZIP2 \| 2` | Method::Bzip2 | Handled | [244](../../crates/crysirror-krkr/src/minizip_plugin.rs#L244) |
| `method` | `METHOD_LZMA \| 3` | Method::Lzma | Handled | [245](../../crates/crysirror-krkr/src/minizip_plugin.rs#L245) |
| `method` | `_` | Variant::Integer | Handled | [247](../../crates/crysirror-krkr/src/minizip_plugin.rs#L247) |

### modal_window.rs / KrkrVm::modal_input

```rust
fn modal_input(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
    ) -> Result<InputFrame>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `event.widget.id == modal.widget + 3 && event.kind == "activate"` | Local state/value operations | Handled | [264](../../crates/crysirror-krkr/src/modal_window.rs#L264) |
| `condition` | `let Some(bit) = event .kind .strip_prefix("modal_press_") .and_then(\|s\| s.parse::<u64>().ok())` | Local state/value operations | Handled | [267](../../crates/crysirror-krkr/src/modal_window.rs#L267) |
| `condition` | `let Some(bit) = event .kind .strip_prefix("modal_release_") .and_then(\|s\| s.parse::<u64>().ok())` | Local state/value operations | Handled | [277](../../crates/crysirror-krkr/src/modal_window.rs#L277) |

### motion_plugin.rs / install

```rust
fn install(rt: &mut Rt) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name != "Player"` | Local state/value operations | Handled | [387](../../crates/crysirror-krkr/src/motion_plugin.rs#L387) |
| `condition` | `name != "EmotePlayer"` | Variant::Object | Handled | [398](../../crates/crysirror-krkr/src/motion_plugin.rs#L398) |

### motion_plugin.rs / install_control

```rust
fn install_control(rt: &mut Rt, c: ObjectHandle, emote: bool) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some((_, id)) = name.rsplit_once("::").or_else(\|\| name.rsplit_once('/')) && !id.is_empty()` | Local state/value operations | Handled | [1674](../../crates/crysirror-krkr/src/motion_plugin.rs#L1674) |
| `key` | `"hairScale"` | Local state/value operations | Handled | [1690](../../crates/crysirror-krkr/src/motion_plugin.rs#L1690) |
| `key` | `"partsScale"` | Local state/value operations | Handled | [1691](../../crates/crysirror-krkr/src/motion_plugin.rs#L1691) |
| `key` | `_` | Local state/value operations | Handled | [1692](../../crates/crysirror-krkr/src/motion_plugin.rs#L1692) |
| `key` | `"hairScale"` | Local state/value operations | Handled | [1702](../../crates/crysirror-krkr/src/motion_plugin.rs#L1702) |
| `key` | `"partsScale"` | Local state/value operations | Handled | [1703](../../crates/crysirror-krkr/src/motion_plugin.rs#L1703) |
| `key` | `_` | Local state/value operations | Handled | [1704](../../crates/crysirror-krkr/src/motion_plugin.rs#L1704) |

### motion_plugin.rs / install_player

```rust
fn install_player(rt: &mut Rt, c: ObjectHandle, emote: bool) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `key == "chara"` | Local state/value operations | Handled | [784](../../crates/crysirror-krkr/src/motion_plugin.rs#L784) |
| `condition` | `key != "chara"` | Local state/value operations | Handled | [795](../../crates/crysirror-krkr/src/motion_plugin.rs#L795) |
| `key` | `"playing"` | Local state/value operations | Handled | [819](../../crates/crysirror-krkr/src/motion_plugin.rs#L819) |
| `key` | `"allplaying"` | Local state/value operations | Handled | [820](../../crates/crysirror-krkr/src/motion_plugin.rs#L820) |
| `key` | `_` | Local state/value operations | Handled | [821](../../crates/crysirror-krkr/src/motion_plugin.rs#L821) |
| `key` | `"speed"` | Local state/value operations | Handled | [849](../../crates/crysirror-krkr/src/motion_plugin.rs#L849) |
| `key` | `"tickCount"` | Local state/value operations | Handled | [850](../../crates/crysirror-krkr/src/motion_plugin.rs#L850) |
| `key` | `"frameTickCount"` | Local state/value operations | Handled | [851](../../crates/crysirror-krkr/src/motion_plugin.rs#L851) |
| `key` | `"lastTime"` | Local state/value operations | Handled | [852](../../crates/crysirror-krkr/src/motion_plugin.rs#L852) |
| `key` | `"frameLastTime"` | Local state/value operations | Handled | [853](../../crates/crysirror-krkr/src/motion_plugin.rs#L853) |
| `key` | `"loopTime"` | Local state/value operations | Handled | [854](../../crates/crysirror-krkr/src/motion_plugin.rs#L854) |
| `key` | `"frameLoopTime"` | Local state/value operations | Handled | [855](../../crates/crysirror-krkr/src/motion_plugin.rs#L855) |
| `key` | `"opacity"` | f64::from | Handled | [856](../../crates/crysirror-krkr/src/motion_plugin.rs#L856) |
| `key` | `"visible"` | Local state/value operations | Handled | [857](../../crates/crysirror-krkr/src/motion_plugin.rs#L857) |
| `key` | `"completionType"` | Local state/value operations | Handled | [858](../../crates/crysirror-krkr/src/motion_plugin.rs#L858) |
| `key` | `"colorWeight"` | f64::from | Handled | [859](../../crates/crysirror-krkr/src/motion_plugin.rs#L859) |
| `key` | `"maskMode"` | Local state/value operations | Handled | [860](../../crates/crysirror-krkr/src/motion_plugin.rs#L860) |
| `key` | `_` | Local state/value operations | Handled | [861](../../crates/crysirror-krkr/src/motion_plugin.rs#L861) |
| `condition; under key="lastTime" \| "frameLastTime" if n >= 0.` | `key == "lastTime"` | Local state/value operations | Handled | [874](../../crates/crysirror-krkr/src/motion_plugin.rs#L874) |
| `condition; under key="loopTime" \| "frameLoopTime"` | `key == "loopTime"` | Local state/value operations | Handled | [878](../../crates/crysirror-krkr/src/motion_plugin.rs#L878) |
| `key` | `"lastTime" \| "frameLastTime" if n >= 0.` | Local state/value operations | Handled | [873](../../crates/crysirror-krkr/src/motion_plugin.rs#L873) |
| `key` | `"loopTime" \| "frameLoopTime"` | Local state/value operations | Handled | [876](../../crates/crysirror-krkr/src/motion_plugin.rs#L876) |
| `key` | `"speed" if n >= 0.` | Local state/value operations | Handled | [880](../../crates/crysirror-krkr/src/motion_plugin.rs#L880) |
| `key` | `"tickCount" if n >= 0.` | Local state/value operations | Handled | [881](../../crates/crysirror-krkr/src/motion_plugin.rs#L881) |
| `key` | `"frameTickCount" if n >= 0.` | Local state/value operations | Handled | [882](../../crates/crysirror-krkr/src/motion_plugin.rs#L882) |
| `key` | `"opacity" if (0. ..=255.).contains(&n)` | Local state/value operations | Handled | [883](../../crates/crysirror-krkr/src/motion_plugin.rs#L883) |
| `key` | `"visible"` | Local state/value operations | Handled | [884](../../crates/crysirror-krkr/src/motion_plugin.rs#L884) |
| `key` | `"completionType" if n == 0. \|\| n == 1. \|\| n == 2.` | Local state/value operations | Handled | [885](../../crates/crysirror-krkr/src/motion_plugin.rs#L885) |
| `key` | `"colorWeight"` | Local state/value operations | Handled | [886](../../crates/crysirror-krkr/src/motion_plugin.rs#L886) |
| `key` | `"maskMode" if n == MASK_ALPHA as f64 \|\| n == MASK_STENCIL as f64 \|\| n == 2.` | Local state/value operations | Handled | [887](../../crates/crysirror-krkr/src/motion_plugin.rs#L887) |
| `key` | `_` | Local state/value operations | Unsupported: invalid Motion.Player.{key} value {n} | [890](../../crates/crysirror-krkr/src/motion_plugin.rs#L890) |

### motion_plugin.rs / load

```rust
fn load(rt: &mut Rt, h: ObjectHandle, name: &str) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `rt .host() .motion .loading .as_ref() .is_some_and(\|p\| rt.host().can_suspend \|\| (p.manager == h.0 && p.name == name))` | Local state/value operations | Unsupported: motion load already pending | [486](../../crates/crysirror-krkr/src/motion_plugin.rs#L486) |

### motion_plugin.rs / State::invalidate

```rust
fn invalidate(&mut self, id: usize) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self .loading .as_ref() .is_some_and(\|p\| p.manager == id \|\| p.result.0 == id)` | self.loading.take | Handled | [252](../../crates/crysirror-krkr/src/motion_plugin.rs#L252) |

### motion_plugin/bindings.rs / manager

```rust
fn manager(rt: &mut Rt, c: ObjectHandle) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `key.ends_with("Seed") && !matches!(arg, Variant::Integer(_))` | TjsError::invalid_param | Unsupported: Unconditional rejection | [35](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L35) |
| `condition` | `key.ends_with("Func") && !matches!( arg, Variant::Null \| Variant::Void \| Variant::Object(_) \| Variant::Closure(_) )` | TjsError::invalid_param | Unsupported: Unconditional rejection | [38](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L38) |
| `condition` | `op == "isExistMotion"` | Variant::Integer | Handled | [56](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L56) |

### motion_plugin/bindings.rs / player_members

```rust
fn player_members(rt: &mut Rt, c: ObjectHandle) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under op=_` | `op == "module"` | Local state/value operations | Handled | [608](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L608) |
| `condition; under op=_` | `op == "module"` | Variant::Object | Handled | [625](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L625) |
| `op` | `"left" \| "top"` | Variant::Real, usize::from | Handled | [591](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L591) |
| `op` | `"busy"` | Variant::Integer | Handled | [594](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L594) |
| `op` | `"stealthChara"` | Variant::String | Handled | [600](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L600) |
| `op` | `"playCallback"` | Variant::Integer | Handled | [601](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L601) |
| `op` | `"cameraPosition"` | Local state/value operations | Handled | [606](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L606) |
| `op` | `_` | Arc::ptr_eq, Variant::Object | Handled | [607](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L607) |
| `op` | `"left" \| "top"` | usize::from, crysirror_puppet_eluna::motion::MotionChannel::constant | Handled | [639](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L639) |
| `op` | `"metadata"` | Local state/value operations | Handled | [647](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L647) |
| `op` | `"stealthChara"` | Local state/value operations | Handled | [648](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L648) |
| `op` | `"cameraPosition"` | Local state/value operations | Handled | [649](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L649) |
| `op` | `_` | TjsError::invalid_param | Unsupported: Unconditional rejection | [652](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L652) |
| `condition; under op="getRot" \| "getScale"` | `op == "getRot"` | Local state/value operations | Handled | [711](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L711) |
| `op` | `"show" \| "hide"` | Local state/value operations | Handled | [706](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L706) |
| `op` | `"setVisible"` | Local state/value operations | Handled | [707](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L707) |
| `op` | `"setOpacity"` | Local state/value operations | Handled | [708](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L708) |
| `op` | `"getRot" \| "getScale"` | Variant::Real | Handled | [709](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L709) |
| `op` | `"getColor"` | Variant::Integer | Handled | [716](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L716) |
| `op` | `"isPlaying"` | Variant::Integer | Handled | [717](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L717) |
| `op` | `"alphaOpAdd"` | Variant::Integer | Handled | [718](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L718) |
| `op` | `"isSelectorTarget"` | Variant::Integer | Handled | [726](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L726) |
| `op` | `"deactivateSelectorTarget"` | Variant::Integer | Handled | [731](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L731) |
| `op` | `"emoteEdit"` | Variant::Integer | Handled | [734](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L734) |
| `op` | `"addPlayCallback"` | Variant::Integer | Handled | [738](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L738) |
| `op` | `"create"` | Variant::Integer | Handled | [741](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L741) |
| `op` | `"assignState" \| "calcViewParam"` | Variant::Real, Variant::Object, Variant::Integer | Handled | [754](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L754) |
| `op` | `_` | Local state/value operations | Handled | [760](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L760) |
| `condition` | `matches!(key, "convergeLoopControl" \| "convergeClampControl")` | Variant::Real | Handled | [849](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L849) |

### motion_plugin/bindings.rs / surface

```rust
fn surface(rt: &mut Rt, c: ObjectHandle) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op.starts_with("remove")` | Local state/value operations | Handled | [367](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L367) |
| `condition` | `op.starts_with("register")` | Variant::Object | Handled | [372](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L372) |
| `condition` | `let Some(dest) = target(rt, h) && op == "removeAllTextures"` | Local state/value operations | Handled | [388](../../crates/crysirror-krkr/src/motion_plugin/bindings.rs#L388) |

### motion_plugin/geometry.rs / measure

```rust
fn measure(rt: &mut Rt, h: ObjectHandle, op: &str, args: &[Variant]) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(op, "contains" \| "hitTest")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [184](../../crates/crysirror-krkr/src/motion_plugin/geometry.rs#L184) |
| `op` | `"bounds"` | Local state/value operations | Handled | [233](../../crates/crysirror-krkr/src/motion_plugin/geometry.rs#L233) |
| `op` | `"processedMeshVerticesNum"` | Variant::Integer | Handled | [234](../../crates/crysirror-krkr/src/motion_plugin/geometry.rs#L234) |
| `op` | `_` | Variant::Integer | Handled | [235](../../crates/crysirror-krkr/src/motion_plugin/geometry.rs#L235) |

### motion_plugin/geometry.rs / patch

```rust
fn patch(rt: &mut Rt, op: &str, a: &[Variant]) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `"calcBezierPatch"` | Local state/value operations | Handled | [40](../../crates/crysirror-krkr/src/motion_plugin/geometry.rs#L40) |
| `op` | `"calcBezierPatchList"` | TjsError::bad_param_count | Handled | [41](../../crates/crysirror-krkr/src/motion_plugin/geometry.rs#L41) |
| `op` | `"reverseCalcBezierPatch"` | TjsError::bad_param_count | Handled | [53](../../crates/crysirror-krkr/src/motion_plugin/geometry.rs#L53) |
| `op` | `"calcMeshBounds" \| "calcPatchBounds"` | crysirror_puppet_eluna::motion::point_bounds | Handled | [60](../../crates/crysirror-krkr/src/motion_plugin/geometry.rs#L60) |
| `op` | `_` | Local state/value operations | Empty handler: Original no-op status not established | [67](../../crates/crysirror-krkr/src/motion_plugin/geometry.rs#L67) |
| `condition` | `op == "translatePatch"` | Local state/value operations | Handled | [69](../../crates/crysirror-krkr/src/motion_plugin/geometry.rs#L69) |
| `condition` | `op == "affinePatch"` | Local state/value operations | Handled | [73](../../crates/crysirror-krkr/src/motion_plugin/geometry.rs#L73) |

### motion_plugin/query.rs / channel

```rust
fn channel(e: &EmoteLayerEdit, key: &str) -> Option<f32>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `key` | `"left" \| "x"` | Local state/value operations | Handled | [290](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L290) |
| `key` | `"top" \| "y"` | Local state/value operations | Handled | [291](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L291) |
| `key` | `"angleDeg"` | Local state/value operations | Handled | [292](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L292) |
| `key` | `"angleRad"` | Local state/value operations | Handled | [293](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L293) |
| `key` | `"zoomX" \| "zoomY"` | Local state/value operations | Handled | [294](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L294) |
| `key` | `"slantX" \| "slantY"` | Local state/value operations | Handled | [295](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L295) |
| `key` | `"flipX" \| "flipY"` | Local state/value operations | Handled | [296](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L296) |
| `key` | `"visible"` | Local state/value operations | Handled | [297](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L297) |
| `key` | `"branchVisible"` | Local state/value operations | Handled | [298](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L298) |
| `key` | `"opacity"` | Local state/value operations | Handled | [299](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L299) |
| `key` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [300](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L300) |

### motion_plugin/query.rs / edit

```rust
fn edit(e: &mut EmoteLayerEdit, key: &str, n: f32) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `key` | `"left" \| "x"` | Local state/value operations | Handled | [274](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L274) |
| `key` | `"top" \| "y"` | Local state/value operations | Handled | [275](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L275) |
| `key` | `"angleDeg"` | Local state/value operations | Handled | [276](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L276) |
| `key` | `"angleRad"` | Local state/value operations | Handled | [277](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L277) |
| `key` | `"zoomX" \| "zoomY"` | Local state/value operations | Handled | [278](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L278) |
| `key` | `"slantX" \| "slantY"` | Local state/value operations | Handled | [279](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L279) |
| `key` | `"flipX" \| "flipY"` | Local state/value operations | Handled | [280](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L280) |
| `key` | `"visible"` | Local state/value operations | Handled | [281](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L281) |
| `key` | `"branchVisible"` | Local state/value operations | Handled | [282](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L282) |
| `key` | `"opacity"` | Local state/value operations | Handled | [283](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L283) |
| `key` | `_` | Local state/value operations | Handled | [284](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L284) |

### motion_plugin/query.rs / getter

```rust
fn getter(
    rt: &mut Rt,
    label: &str,
    layer: &PsbValue,
    state: Option<&EmoteStepFrameLayerState>,
    tick: f64,
    scene: Option<&EmoteStaticScene>,
) -> Variant
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `key == "shape"` | geometry::shape | Handled | [223](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L223) |

### motion_plugin/query.rs / install

```rust
fn install(rt: &mut Rt, c: ObjectHandle) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `key == "syncWaiting"` | Local state/value operations | Handled | [393](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L393) |
| `condition` | `key == "syncWaiting"` | Local state/value operations | Handled | [403](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L403) |
| `condition` | `op == "isExistMotion"` | Variant::Integer | Handled | [453](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L453) |
| `condition` | `matches!(op, "getLayerGetter" \| "getLayerGetterList" \| "getLayerSetter") && scene.as_ref().is_none_or(\|s\| s.base_object.is_empty()) && let Some(resource) = &r` | Arc::new | Handled | [482](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L482) |
| `condition` | `matches!(op, "getLayerGetter" \| "getLayerGetterList" \| "getLayerSetter")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [482](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L482) |
| `condition` | `op == "getLayerNames"` | Local state/value operations | Handled | [496](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L496) |
| `condition` | `op == "getCommandList"` | Local state/value operations | Handled | [504](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L504) |
| `condition` | `op == "getLayerGetterList"` | Vec::with_capacity, Variant::Object | Handled | [513](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L513) |
| `condition` | `op == "findSource"` | Local state/value operations | Handled | [528](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L528) |
| `condition` | `op == "getLayerMotion"` | Local state/value operations | Handled | [537](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L537) |
| `condition` | `op == "getLayerSetter"` | Local state/value operations | Handled | [542](../../crates/crysirror-krkr/src/motion_plugin/query.rs#L542) |

### motion_plugin/view.rs / install

```rust
fn install(rt: &mut Rt, c: ObjectHandle) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `key.starts_with("flip")` | Variant::Integer | Handled | [112](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L112) |
| `condition` | `key == "setCameraOffset" && a.len() == 1` | Local state/value operations | Handled | [136](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L136) |
| `condition; under key=_` | `key == "setScale"` | Local state/value operations | Handled | [155](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L155) |
| `key` | `"setZoom"` | Local state/value operations | Handled | [144](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L144) |
| `key` | `"setSlant"` | Local state/value operations | Handled | [145](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L145) |
| `key` | `"setFlip"` | Local state/value operations | Handled | [146](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L146) |
| `key` | `"setCameraOffset"` | Local state/value operations | Handled | [147](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L147) |
| `key` | `"setCoord"` | Local state/value operations | Handled | [148](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L148) |
| `key` | `_` | Local state/value operations | Handled | [155](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L155) |

### motion_plugin/view.rs / View::read

```rust
fn read(&self, key: &str) -> f32
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `key` | `"x"` | Local state/value operations | Handled | [56](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L56) |
| `key` | `"y"` | Local state/value operations | Handled | [57](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L57) |
| `key` | `"angleRad"` | Local state/value operations | Handled | [58](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L58) |
| `key` | `"angleDeg"` | Local state/value operations | Handled | [59](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L59) |
| `key` | `"zoomX" \| "zoomY"` | Local state/value operations | Handled | [60](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L60) |
| `key` | `"slantX" \| "slantY"` | Local state/value operations | Handled | [61](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L61) |
| `key` | `_` | u8::from | Handled | [62](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L62) |

### motion_plugin/view.rs / View::write

```rust
fn write(&mut self, key: &str, n: f32) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `key` | `"x"` | MotionChannel::constant | Handled | [67](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L67) |
| `key` | `"y"` | MotionChannel::constant | Handled | [68](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L68) |
| `key` | `"angleRad"` | MotionChannel::constant | Handled | [69](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L69) |
| `key` | `"angleDeg"` | MotionChannel::constant | Handled | [70](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L70) |
| `key` | `"zoomX" \| "zoomY"` | Local state/value operations | Handled | [71](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L71) |
| `key` | `"slantX" \| "slantY"` | Local state/value operations | Handled | [72](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L72) |
| `key` | `_` | Local state/value operations | Handled | [73](../../crates/crysirror-krkr/src/motion_plugin/view.rs#L73) |

### native_extra.rs / post_input

```rust
fn post_input(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name.as_str()` | `"onKeyDown"` | Local state/value operations | Handled | [268](../../crates/crysirror-krkr/src/native_extra.rs#L268) |
| `name.as_str()` | `"onKeyUp"` | Local state/value operations | Handled | [269](../../crates/crysirror-krkr/src/native_extra.rs#L269) |
| `name.as_str()` | `"onKeyPress"` | Local state/value operations | Handled | [270](../../crates/crysirror-krkr/src/native_extra.rs#L270) |
| `name.as_str()` | `_` | TjsError::runtime | Unsupported: Specified event name is unknown: {name} | [271](../../crates/crysirror-krkr/src/native_extra.rs#L271) |
| `condition` | `method == "onKeyPress"` | Local state/value operations | Handled | [282](../../crates/crysirror-krkr/src/native_extra.rs#L282) |

### native_extra.rs / release_touch

```rust
fn release_touch(
    rt: &mut Rt,
    t: Option<ObjectHandle>,
    a: Vec<Variant>,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `rt.host().extra.touches.get(&id) == Some(&h.0)` | Local state/value operations | Handled | [233](../../crates/crysirror-krkr/src/native_extra.rs#L233) |

### native_extra.rs / State::invalidate

```rust
fn invalidate(&mut self, h: ObjectHandle) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.attention.is_some_and(\|(id, _)\| id == h.0)` | Local state/value operations | Handled | [22](../../crates/crysirror-krkr/src/native_extra.rs#L22) |

### native_members.rs / default_key_down

```rust
fn default_key_down(rt: &mut Rt, h: ObjectHandle, key: i64, shift: i64) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `(key == VK_TAB && shift & TVP_SS_SHIFT != 0 && shift & (TVP_SS_ALT \| TVP_SS_CTRL) == 0) \|\| matches!(key, VK_LEFT \| VK_UP)` | Local state/value operations | Handled | [299](../../crates/crysirror-krkr/src/native_members.rs#L299) |

### native_pad.rs / install

```rust
fn install(rt: &mut Rt) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `*key == "title"` | Local state/value operations | Handled | [116](../../crates/crysirror-krkr/src/native_pad.rs#L116) |
| `condition` | `key.starts_with("font") && v.is_truthy()` | Local state/value operations | Unsupported: Pad.{key} / styled editor text presentation | [192](../../crates/crysirror-krkr/src/native_pad.rs#L192) |
| `condition` | `matches!(key, "width" \| "height") && !(70..=8192).contains(&n) \|\| key == "opacity" && !(0..=255).contains(&n) \|\| key == "showScrollBars" && !(0..=3).contains(&n) \|\| matches!(key, "fontHeight" \| "fontSize") && (!(1..=512).contains(&n.unsigned_abs()))` | TjsError::runtime | Unsupported: Pad property out of range | [201](../../crates/crysirror-krkr/src/native_pad.rs#L201) |
| `condition` | `key == "fontSize"` | Variant::Integer | Handled | [217](../../crates/crysirror-krkr/src/native_pad.rs#L217) |
| `condition` | `key == "fontHeight"` | Variant::Integer | Handled | [223](../../crates/crysirror-krkr/src/native_pad.rs#L223) |

### native_pad.rs / poll

```rust
fn poll(rt: &mut Rt, host: &mut dyn HostServices, client: ClientId) -> anyhow::Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `number(&rt.host().pads.objects[&id], "showScrollBars") & 2 != 0` | serde_json::from_slice, host.query_engine, EngineQuery::UiInteraction, EngineQuery::UiWidget | Handled | [347](../../crates/crysirror-krkr/src/native_pad.rs#L347) |

### native_rect.rs / edges

```rust
fn edges(rt: &Rt, object: ObjectHandle) -> Result<Edges>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!rt.object_valid(object) \|\| !rt.has_object_member(object, FIELDS[0]) \|\| !rt .object_class_infos(object) .iter() .any(\|name\| name == "Rect")` | TjsError::runtime | Unsupported: Rect instance required | [20](../../crates/crysirror-krkr/src/native_rect.rs#L20) |

### native_rect.rs / install

```rust
fn install(rt: &mut Rt) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"setSize"` | Local state/value operations | Handled | [188](../../crates/crysirror-krkr/src/native_rect.rs#L188) |
| `name` | `"setOffset"` | Local state/value operations | Handled | [189](../../crates/crysirror-krkr/src/native_rect.rs#L189) |
| `name` | `"addOffset"` | Local state/value operations | Handled | [195](../../crates/crysirror-krkr/src/native_rect.rs#L195) |
| `name` | `"clear" \| "set"` | Local state/value operations | Handled | [201](../../crates/crysirror-krkr/src/native_rect.rs#L201) |
| `name` | `_` | Local state/value operations | Handled | [202](../../crates/crysirror-krkr/src/native_rect.rs#L202) |
| `condition; under name="clip" \| "union"` | `name == "clip"` | Local state/value operations | Handled | [227](../../crates/crysirror-krkr/src/native_rect.rs#L227) |
| `name` | `"clip" \| "union"` | Local state/value operations | Handled | [226](../../crates/crysirror-krkr/src/native_rect.rs#L226) |
| `name` | `"intersects"` | Local state/value operations | Handled | [239](../../crates/crysirror-krkr/src/native_rect.rs#L239) |
| `name` | `"included"` | Local state/value operations | Handled | [240](../../crates/crysirror-krkr/src/native_rect.rs#L240) |
| `name` | `"equal"` | Local state/value operations | Handled | [243](../../crates/crysirror-krkr/src/native_rect.rs#L243) |
| `name` | `_` | Local state/value operations | Handled | [244](../../crates/crysirror-krkr/src/native_rect.rs#L244) |

### natives.rs / composite_source

```rust
fn composite_source(
    rt: &Rt,
    h: ObjectHandle,
    src: ObjectHandle,
    dest: &LayerState,
    source: &LayerState,
    rect: [i64; 4],
    at: [i64; 2],
    opacity: u8,
    replace: bool,
    mode: i64,
) -> Option<crysirror_core::image_processing::ImageInput>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `(replace, dest.kind == 1, alpha_source)` | `_ if mode == -1` | Local state/value operations | Handled | [3655](../../crates/crysirror-krkr/src/natives.rs#L3655) |
| `(replace, dest.kind == 1, alpha_source)` | `(true, _, _)` | Local state/value operations | Handled | [3656](../../crates/crysirror-krkr/src/natives.rs#L3656) |
| `(replace, dest.kind == 1, alpha_source)` | `(false, false, true)` | Local state/value operations | Handled | [3657](../../crates/crysirror-krkr/src/natives.rs#L3657) |
| `(replace, dest.kind == 1, alpha_source)` | `(false, false, false)` | Local state/value operations | Handled | [3658](../../crates/crysirror-krkr/src/natives.rs#L3658) |
| `(replace, dest.kind == 1, alpha_source)` | `(false, true, true)` | Local state/value operations | Handled | [3659](../../crates/crysirror-krkr/src/natives.rs#L3659) |
| `(replace, dest.kind == 1, alpha_source)` | `(false, true, false)` | Local state/value operations | Handled | [3660](../../crates/crysirror-krkr/src/natives.rs#L3660) |

### natives.rs / draw_face

```rust
fn draw_face(rt: &Rt, h: ObjectHandle) -> i64
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `rt.host().layers.get(&h.0).map_or(2, \|l\| l.kind)` | `1 \| 3 \| 4 \| 5 \| 8 \| 9 \| 10 \| 11` | Local state/value operations | Handled | [2979](../../crates/crysirror-krkr/src/natives.rs#L2979) |
| `rt.host().layers.get(&h.0).map_or(2, \|l\| l.kind)` | `12` | Local state/value operations | Handled | [2980](../../crates/crysirror-krkr/src/natives.rs#L2980) |
| `rt.host().layers.get(&h.0).map_or(2, \|l\| l.kind)` | `_` | Local state/value operations | Handled | [2981](../../crates/crysirror-krkr/src/natives.rs#L2981) |

### natives.rs / font_properties

```rust
fn font_properties(rt: &mut Rt, font: ObjectHandle) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `*name` | `"face"` | Variant::String, String::new | Handled | [1788](../../crates/crysirror-krkr/src/natives.rs#L1788) |
| `*name` | `"height"` | Variant::Integer | Handled | [1789](../../crates/crysirror-krkr/src/natives.rs#L1789) |
| `*name` | `_` | Variant::Integer | Handled | [1790](../../crates/crysirror-krkr/src/natives.rs#L1790) |

### natives.rs / install_layer

```rust
fn install_layer(rt: &mut Rt) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!(0..=31).contains(&kind)` | TjsError::runtime | Unsupported: invalid Layer.type | [1994](../../crates/crysirror-krkr/src/natives.rs#L1994) |
| `condition` | `id == h.0` | TjsError::runtime | Unsupported: native parent cycle | [2722](../../crates/crysirror-krkr/src/natives.rs#L2722) |

### natives.rs / install_scripts

```rust
fn install_scripts(rt: &mut Rt) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name.to_ascii_lowercase().ends_with(".pbd") \|\| rt.host().storage()?.resolve(&name).is_some()` | Local state/value operations | Handled | [901](../../crates/crysirror-krkr/src/natives.rs#L901) |
| `condition` | `matches!(a.get(1), None \| Some(Variant::Void)) \|\| matches!(a.get(1), Some(Variant::String(name)) if name.is_empty())` | Local state/value operations | Handled | [953](../../crates/crysirror-krkr/src/natives.rs#L953) |

### natives.rs / install_window

```rust
fn install_window(rt: &mut Rt) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"minWidth"` | Local state/value operations | Handled | [1287](../../crates/crysirror-krkr/src/natives.rs#L1287) |
| `name` | `"minHeight"` | Local state/value operations | Handled | [1288](../../crates/crysirror-krkr/src/natives.rs#L1288) |
| `name` | `"maxWidth"` | Local state/value operations | Handled | [1289](../../crates/crysirror-krkr/src/natives.rs#L1289) |
| `name` | `_` | Local state/value operations | Handled | [1290](../../crates/crysirror-krkr/src/natives.rs#L1290) |

### natives.rs / layer_copy

```rust
fn layer_copy(
    rt: &mut Rt,
    t: Option<ObjectHandle>,
    a: Vec<Variant>,
    replace: bool,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `rt.host().layer(h)?.kind` | `2 \| 13..=28` | Local state/value operations | Handled | [3340](../../crates/crysirror-krkr/src/natives.rs#L3340) |
| `rt.host().layer(h)?.kind` | `12` | Local state/value operations | Handled | [3341](../../crates/crysirror-krkr/src/natives.rs#L3341) |
| `rt.host().layer(h)?.kind` | `_` | Local state/value operations | Handled | [3342](../../crates/crysirror-krkr/src/natives.rs#L3342) |
| `condition` | `atop && !matches!(mode, 2 \| 13 \| 128 \| 16 \| 17)` | Local state/value operations | Handled | [3371](../../crates/crysirror-krkr/src/natives.rs#L3371) |
| `(atop, mode)` | `(false, _)` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [3386](../../crates/crysirror-krkr/src/natives.rs#L3386) |
| `(atop, mode)` | `_ if copy_main` | Local state/value operations | Handled | [3387](../../crates/crysirror-krkr/src/natives.rs#L3387) |
| `(atop, mode)` | `(true, 2 \| 13 \| 128)` | Local state/value operations | Handled | [3388](../../crates/crysirror-krkr/src/natives.rs#L3388) |
| `(atop, mode)` | `(true, 16)` | Local state/value operations | Handled | [3389](../../crates/crysirror-krkr/src/natives.rs#L3389) |
| `(atop, mode)` | `(true, 17)` | Local state/value operations | Handled | [3390](../../crates/crysirror-krkr/src/natives.rs#L3390) |
| `(atop, mode)` | `(true, m)` | Local state/value operations | Unsupported: {member} holdAlpha mode {m} / keep-alpha canvas blend for this operation mode | [3391](../../crates/crysirror-krkr/src/natives.rs#L3391) |
| `condition` | `!matches!(mode, 2 \| 128) && atop_mode.is_none()` | Local state/value operations | Unsupported: {member} mode {mode} / canvas blend operation modes | [3408](../../crates/crysirror-krkr/src/natives.rs#L3408) |

### natives.rs / layer_get_layer_at

```rust
fn layer_get_layer_at(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `exclude_self && id == h.0` | Local state/value operations | Handled | [2893](../../crates/crysirror-krkr/src/natives.rs#L2893) |
| `condition` | `kind == 1` | TjsError::runtime | Handled | [2901](../../crates/crysirror-krkr/src/natives.rs#L2901) |
| `condition; under receiver=else: kind == 1` | `layer.kind == 1` | Local state/value operations | Handled | [2909](../../crates/crysirror-krkr/src/natives.rs#L2909) |

### natives.rs / layer_instance_defaults

```rust
fn layer_instance_defaults(rt: &mut Rt, h: ObjectHandle, window: ObjectHandle) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `key == "__preLeft"` | Local state/value operations | Handled | [1885](../../crates/crysirror-krkr/src/natives.rs#L1885) |

### natives.rs / layer_node_enabled_plain

```rust
fn layer_node_enabled_plain(rt: &Rt, h: ObjectHandle) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!rt.object_member(ObjectHandle(id), "__lp_enabled").is_truthy()` | Local state/value operations | Handled | [163](../../crates/crysirror-krkr/src/natives.rs#L163) |

### natives.rs / layer_operate_affine

```rust
fn layer_operate_affine(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!matches!(mode, 2 \| 128)` | Local state/value operations | Unsupported: {M} mode {mode} / canvas blend operation modes | [4025](../../crates/crysirror-krkr/src/natives.rs#L4025) |

### natives.rs / layer_operate_stretch

```rust
fn layer_operate_stretch(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!matches!(mode, 2 \| 128)` | Local state/value operations | Unsupported: {M} mode {mode} / canvas blend operation modes | [3922](../../crates/crysirror-krkr/src/natives.rs#L3922) |

### natives.rs / ps_blend

```rust
fn ps_blend(mode: i64) -> Option<crysirror_core::image_processing::PsBlend>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `mode` | `13` | Local state/value operations | Handled | [3530](../../crates/crysirror-krkr/src/natives.rs#L3530) |
| `mode` | `14` | Local state/value operations | Handled | [3531](../../crates/crysirror-krkr/src/natives.rs#L3531) |
| `mode` | `15` | Local state/value operations | Handled | [3532](../../crates/crysirror-krkr/src/natives.rs#L3532) |
| `mode` | `16` | Local state/value operations | Handled | [3533](../../crates/crysirror-krkr/src/natives.rs#L3533) |
| `mode` | `17` | Local state/value operations | Handled | [3534](../../crates/crysirror-krkr/src/natives.rs#L3534) |
| `mode` | `18` | Local state/value operations | Handled | [3535](../../crates/crysirror-krkr/src/natives.rs#L3535) |
| `mode` | `19` | Local state/value operations | Handled | [3536](../../crates/crysirror-krkr/src/natives.rs#L3536) |
| `mode` | `20` | Local state/value operations | Handled | [3537](../../crates/crysirror-krkr/src/natives.rs#L3537) |
| `mode` | `21` | Local state/value operations | Handled | [3538](../../crates/crysirror-krkr/src/natives.rs#L3538) |
| `mode` | `23` | Local state/value operations | Handled | [3539](../../crates/crysirror-krkr/src/natives.rs#L3539) |
| `mode` | `24` | Local state/value operations | Handled | [3540](../../crates/crysirror-krkr/src/natives.rs#L3540) |
| `mode` | `25` | Local state/value operations | Handled | [3541](../../crates/crysirror-krkr/src/natives.rs#L3541) |
| `mode` | `22` | Local state/value operations | Handled | [3542](../../crates/crysirror-krkr/src/natives.rs#L3542) |
| `mode` | `26` | Local state/value operations | Handled | [3543](../../crates/crysirror-krkr/src/natives.rs#L3543) |
| `mode` | `27` | Local state/value operations | Handled | [3544](../../crates/crysirror-krkr/src/natives.rs#L3544) |
| `mode` | `28` | Local state/value operations | Handled | [3545](../../crates/crysirror-krkr/src/natives.rs#L3545) |
| `mode` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [3546](../../crates/crysirror-krkr/src/natives.rs#L3546) |

### offline_plugins/gamepad.rs / current

```rust
fn current(rt: &Rt, p: &Pad) -> Sample
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `rt .host() .rumble .devices .get(&p.key) .is_some_and(\|v\| v.0 == p.generation) && let Some(s) = rt .host() .controllers .iter() .take(4) .find(\|s\| s.id == p.key.1)` | Local state/value operations | Handled | [170](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L170) |

### offline_plugins/gamepad.rs / port_members

```rust
fn port_members(rt: &mut Rt, h: ObjectHandle) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name == "initialize"` | Local state/value operations | Handled | [317](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L317) |
| `condition` | `name == "initialize"` | Local state/value operations | Handled | [320](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L320) |
| `condition` | `name == "finalize"` | Local state/value operations | Handled | [325](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L325) |

### offline_plugins/gamepad.rs / Rumble::snapshot

```rust
fn snapshot(
        &mut self,
        pads: &[crysirror_core::service::ControllerInputSample],
    ) -> Vec<(u32, [u16; 2])>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!pads.iter().take(4).any(\|p\| p.id == id)` | Local state/value operations | Handled | [43](../../crates/crysirror-krkr/src/offline_plugins/gamepad.rs#L43) |

### ole.rs / bind

```rust
fn bind(rt: &mut Rt, h: H, prog: &str) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op != "set"` | Local state/value operations | Handled | [248](../../crates/crysirror-krkr/src/ole.rs#L248) |

### ole.rs / dispatch

```rust
fn dispatch(rt: &mut Rt, h: H, k: Kind, name: &str, set: bool, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `(&p[0], key)` | `(V::String(a), V::String(b)) if mode == 1` | Local state/value operations | Handled | [301](../../crates/crysirror-krkr/src/ole.rs#L301) |
| `(&p[0], key)` | `(a, b)` | Local state/value operations | Handled | [302](../../crates/crysirror-krkr/src/ole.rs#L302) |
| `condition; under (n.as_str(), set)=("item", _) \| ("add" \| "remove", false) \| ("key", true)` | `n == "key" && find(&value).is_some_and(\|j\| j != i)` | Local state/value operations | Unsupported: duplicate key | [348](../../crates/crysirror-krkr/src/ole.rs#L348) |
| `condition; under (n.as_str(), set)=("item", _) \| ("add" \| "remove", false) \| ("key", true)` | `matches!(n.as_str(), "remove" \| "key")` | Local state/value operations | Unsupported: missing key | [364](../../crates/crysirror-krkr/src/ole.rs#L364) |

### ole.rs / install

```rust
fn install(rt: &mut Rt) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `base == "WIN32OLE" && kind(&prog).is_none()` | Local state/value operations | Unsupported: unregistered ProgID | [78](../../crates/crysirror-krkr/src/ole.rs#L78) |

### ole.rs / kind

```rust
fn kind(name: &str) -> Option<Kind>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name.to_ascii_lowercase().as_str()` | `"wscript.shell" \| "wscript.shell.1" \| "{72c24dd5-d70a-438b-8a42-98424b88afb8}"` | Local state/value operations | Handled | [43](../../crates/crysirror-krkr/src/ole.rs#L43) |
| `name.to_ascii_lowercase().as_str()` | `"scripting.filesystemobject" \| "{0d43fe01-f093-11cf-8940-00a0c9054228}"` | Local state/value operations | Handled | [44](../../crates/crysirror-krkr/src/ole.rs#L44) |
| `name.to_ascii_lowercase().as_str()` | `"vbscript.regexp" \| "vbscript.regexp.55"` | Local state/value operations | Handled | [45](../../crates/crysirror-krkr/src/ole.rs#L45) |
| `name.to_ascii_lowercase().as_str()` | `"scripting.dictionary" \| "{ee09b103-97e0-11cf-978f-00a02463e06f}"` | Local state/value operations | Handled | [46](../../crates/crysirror-krkr/src/ole.rs#L46) |
| `name.to_ascii_lowercase().as_str()` | `"adodb.stream" \| "{00000566-0000-0010-8000-00aa006d2ea4}"` | Local state/value operations | Handled | [47](../../crates/crysirror-krkr/src/ole.rs#L47) |
| `name.to_ascii_lowercase().as_str()` | `"{2933bf90-7b36-11d2-b20e-00c04f983e60}" \| "{88d96a05-f192-11d4-a65f-0040963251e5}" \| "microsoft.xmldom" \| "msxml2.domdocument" \| "msxml2.domdocument.3.0" \| "msxml2.domdocument.6.0"` | Local state/value operations | Handled | [48](../../crates/crysirror-krkr/src/ole.rs#L48) |
| `name.to_ascii_lowercase().as_str()` | `"microsoft.xmlhttp" \| "msxml2.xmlhttp" \| "msxml2.xmlhttp.3.0" \| "msxml2.xmlhttp.6.0"` | Local state/value operations | Handled | [54](../../crates/crysirror-krkr/src/ole.rs#L54) |
| `name.to_ascii_lowercase().as_str()` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [57](../../crates/crysirror-krkr/src/ole.rs#L57) |

### ole.rs / regexp

```rust
fn regexp(rt: &mut Rt, h: H, n: &str, set: bool, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `rt.object_member(h, &key)` | `V::Void if n == "pattern"` | V::String, String::new | Handled | [620](../../crates/crysirror-krkr/src/ole.rs#L620) |
| `rt.object_member(h, &key)` | `V::Void` | V::Integer | Handled | [621](../../crates/crysirror-krkr/src/ole.rs#L621) |
| `rt.object_member(h, &key)` | `v` | Local state/value operations | Handled | [622](../../crates/crysirror-krkr/src/ole.rs#L622) |

### ole.rs / stream

```rust
fn stream(rt: &mut Rt, h: H, n: &str, set: bool, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under (n, set)=("savetofile", false)` | `!matches!(mode, 1 \| 2) \|\| (mode == 1 && (storage.save_exists(&path) \|\| storage.resolve(&path).is_some()))` | Local state/value operations | Unsupported: cannot create file | [466](../../crates/crysirror-krkr/src/ole.rs#L466) |

### ole/dom.rs / dispatch

```rust
fn dispatch(rt: &mut Rt, h: H, op: &str, set: bool, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `"preservewhitespace"` | Local state/value operations | Handled | [469](../../crates/crysirror-krkr/src/ole/dom.rs#L469) |
| `op` | `"async" \| "validateonparse" \| "resolveexternals" if !flag` | Local state/value operations | Handled | [470](../../crates/crysirror-krkr/src/ole/dom.rs#L470) |
| `op` | `_` | Local state/value operations | Unsupported: unsupported DOM setting | [471](../../crates/crysirror-krkr/src/ole/dom.rs#L471) |
| `(op,key.as_str()); under op="getproperty" \| "setproperty"` | `("getproperty","selectionlanguage")` | V::String | Handled | [479](../../crates/crysirror-krkr/src/ole/dom.rs#L479) |
| `(op,key.as_str()); under op="getproperty" \| "setproperty"` | `("getproperty","selectionnamespaces")` | V::String | Handled | [480](../../crates/crysirror-krkr/src/ole/dom.rs#L480) |
| `(op,key.as_str()); under op="getproperty" \| "setproperty"` | `("setproperty","selectionlanguage") if arg(a,1)?.to_tjs_string()?.eq_ignore_ascii_case("xpath")` | Local state/value operations | Handled | [481](../../crates/crysirror-krkr/src/ole/dom.rs#L481) |
| `(op,key.as_str()); under op="getproperty" \| "setproperty"` | `("setproperty","selectionnamespaces")` | xpath::declarations | Handled | [482](../../crates/crysirror-krkr/src/ole/dom.rs#L482) |
| `(op,key.as_str()); under op="getproperty" \| "setproperty"` | `_` | Local state/value operations | Unsupported: unsupported MSXML property | [488](../../crates/crysirror-krkr/src/ole/dom.rs#L488) |
| `condition; under op="load" \| "loadxml"` | `op == "load"` | Failure::message | Handled | [497](../../crates/crysirror-krkr/src/ole/dom.rs#L497) |
| `condition; under op=_` | `matches!(op,"appendchild"\|"insertbefore") && doc.tree.is_none()` | Local state/value operations | Handled | [558](../../crates/crysirror-krkr/src/ole/dom.rs#L558) |
| `condition; under op=_` | `matches!(op,"appendchild"\|"insertbefore")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [558](../../crates/crysirror-krkr/src/ole/dom.rs#L558) |
| `op` | `"getproperty" \| "setproperty"` | V::String, xpath::declarations | Partial: unsupported MSXML property | [476](../../crates/crysirror-krkr/src/ole/dom.rs#L476) |
| `op` | `"createelement" \| "createtextnode" \| "createcdatasection" \| "createcomment"` | structure::create | Handled | [491](../../crates/crysirror-krkr/src/ole/dom.rs#L491) |
| `op` | `"load" \| "loadxml"` | Failure::message, Tree::parse, V::Integer | Handled | [494](../../crates/crysirror-krkr/src/ole/dom.rs#L494) |
| `op` | `"async" \| "validateonparse" \| "resolveexternals"` | V::Integer | Handled | [533](../../crates/crysirror-krkr/src/ole/dom.rs#L533) |
| `op` | `"preservewhitespace"` | V::Integer | Handled | [534](../../crates/crysirror-krkr/src/ole/dom.rs#L534) |
| `op` | `"readystate"` | V::Integer | Handled | [535](../../crates/crysirror-krkr/src/ole/dom.rs#L535) |
| `op` | `"parseerror"` | V::Integer, V::String, V::Object | Handled | [540](../../crates/crysirror-krkr/src/ole/dom.rs#L540) |
| `op` | `_` | Arc::new, Tree::empty | Handled | [554](../../crates/crysirror-krkr/src/ole/dom.rs#L554) |

### ole/dom.rs / list

```rust
fn list(rt: &mut Rt, tree: Arc<Tree>, ids: Vec<usize>) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `"reset"` | Local state/value operations | Handled | [380](../../crates/crysirror-krkr/src/ole/dom.rs#L380) |
| `op` | `"nextNode"` | usize::from | Handled | [384](../../crates/crysirror-krkr/src/ole/dom.rs#L384) |
| `op` | `"getNamedItem"` | Local state/value operations | Handled | [389](../../crates/crysirror-krkr/src/ole/dom.rs#L389) |
| `op` | `_` | usize::try_from | Handled | [393](../../crates/crysirror-krkr/src/ole/dom.rs#L393) |

### ole/dom.rs / member

```rust
fn member(rt: &mut Rt, tree: Arc<Tree>, id: usize, op: &str, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under op="setattribute" \| "removeattribute"` | `op == "setattribute"` | Local state/value operations | Handled | [417](../../crates/crysirror-krkr/src/ole/dom.rs#L417) |
| `condition; under op="nextsibling" \| "previoussibling"` | `op == "nextsibling"` | Local state/value operations | Handled | [433](../../crates/crysirror-krkr/src/ole/dom.rs#L433) |
| `condition; under op="selectsinglenode" \| "selectnodes" \| "getelementsbytagname"` | `op == "selectsinglenode"` | Local state/value operations | Handled | [450](../../crates/crysirror-krkr/src/ole/dom.rs#L450) |
| `op` | `"clonenode"` | structure::copy | Handled | [406](../../crates/crysirror-krkr/src/ole/dom.rs#L406) |
| `op` | `"appendchild" \| "insertbefore" \| "replacechild" \| "removechild"` | structure::modify | Handled | [407](../../crates/crysirror-krkr/src/ole/dom.rs#L407) |
| `op` | `"nodename" \| "tagname"` | V::String | Handled | [408](../../crates/crysirror-krkr/src/ole/dom.rs#L408) |
| `op` | `"nodetype"` | V::Integer | Handled | [409](../../crates/crysirror-krkr/src/ole/dom.rs#L409) |
| `op` | `"nodevalue" if matches!(n.ty, 1 \| 9)` | Local state/value operations | Handled | [410](../../crates/crysirror-krkr/src/ole/dom.rs#L410) |
| `op` | `"nodevalue"` | V::String | Handled | [411](../../crates/crysirror-krkr/src/ole/dom.rs#L411) |
| `op` | `"text"` | V::String | Handled | [412](../../crates/crysirror-krkr/src/ole/dom.rs#L412) |
| `op` | `"xml"` | V::String | Handled | [413](../../crates/crysirror-krkr/src/ole/dom.rs#L413) |
| `op` | `"haschildnodes"` | V::Integer | Handled | [414](../../crates/crysirror-krkr/src/ole/dom.rs#L414) |
| `op` | `"setattribute" \| "removeattribute"` | edit::attribute | Handled | [415](../../crates/crysirror-krkr/src/ole/dom.rs#L415) |
| `op` | `"getattribute"` | V::String | Handled | [421](../../crates/crysirror-krkr/src/ole/dom.rs#L421) |
| `op` | `"attributes"` | Local state/value operations | Handled | [424](../../crates/crysirror-krkr/src/ole/dom.rs#L424) |
| `op` | `"childnodes"` | Local state/value operations | Handled | [425](../../crates/crysirror-krkr/src/ole/dom.rs#L425) |
| `op` | `"firstchild"` | Local state/value operations | Handled | [426](../../crates/crysirror-krkr/src/ole/dom.rs#L426) |
| `op` | `"lastchild"` | Local state/value operations | Handled | [427](../../crates/crysirror-krkr/src/ole/dom.rs#L427) |
| `op` | `"parentnode"` | Local state/value operations | Handled | [428](../../crates/crysirror-krkr/src/ole/dom.rs#L428) |
| `op` | `"nextsibling" \| "previoussibling"` | Local state/value operations | Handled | [429](../../crates/crysirror-krkr/src/ole/dom.rs#L429) |
| `op` | `"documentelement"` | Local state/value operations | Handled | [442](../../crates/crysirror-krkr/src/ole/dom.rs#L442) |
| `op` | `"selectsinglenode" \| "selectnodes" \| "getelementsbytagname"` | Arc::ptr_eq | Handled | [447](../../crates/crysirror-krkr/src/ole/dom.rs#L447) |
| `op` | `_` | Local state/value operations | Unsupported: unknown DOM member | [456](../../crates/crysirror-krkr/src/ole/dom.rs#L456) |

### ole/dom.rs / Tree::query

```rust
fn query(&self, id: usize, op: &str, query: &str, namespaces: Option<&BTreeMap<String,String>>) -> Result<Vec<usize>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op == "getelementsbytagname"` | Local state/value operations | Handled | [274](../../crates/crysirror-krkr/src/ole/dom.rs#L274) |

### ole/dom/edit.rs / attribute

```rust
fn attribute(
    rt: &mut Rt,
    tree: &Arc<Tree>,
    id: usize,
    key: &str,
    value: Option<&str>,
) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `node.ty != 1 \|\| key.is_empty() \|\| key.len() > MAX_SOURCE \|\| key == "xmlns" \|\| key.starts_with("xmlns:") \|\| key .chars() .any(\|c\| c.is_whitespace() \|\| "<>/&=\"'".contains(c))` | Local state/value operations | Unsupported: invalid XML attribute | [101](../../crates/crysirror-krkr/src/ole/dom/edit.rs#L101) |

### ole/dom/edit.rs / replace

```rust
fn replace(
    rt: &mut Rt,
    old: &Arc<Tree>,
    range: Range<usize>,
    replacement: &str,
    keep: Option<usize>,
) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `id == 0 \|\| start < range.start \|\| Some(id) == keep` | Local state/value operations | Handled | [63](../../crates/crysirror-krkr/src/ole/dom/edit.rs#L63) |

### ole/dom/structure.rs / create

```rust
fn create(rt: &mut Rt, op: &str, text: &str) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `"createelement" if !text.is_empty() && !text .chars() .any(\|c\| c.is_whitespace() \|\| "<>/=\"'".contains(c))` | Local state/value operations | Handled | [112](../../crates/crysirror-krkr/src/ole/dom/structure.rs#L112) |
| `op` | `"createtextnode"` | edit::escaped | Handled | [120](../../crates/crysirror-krkr/src/ole/dom/structure.rs#L120) |
| `op` | `"createcdatasection" if !text.contains("]]>")` | Local state/value operations | Handled | [121](../../crates/crysirror-krkr/src/ole/dom/structure.rs#L121) |
| `op` | `"createcomment" if !text.contains("--")` | Local state/value operations | Handled | [122](../../crates/crysirror-krkr/src/ole/dom/structure.rs#L122) |
| `op` | `_` | Local state/value operations | Unsupported: invalid XML node | [123](../../crates/crysirror-krkr/src/ole/dom/structure.rs#L123) |

### ole/dom/structure.rs / modify

```rust
fn modify(rt: &mut Rt, old: &Arc<Tree>, parent: usize, op: &str, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op == "removechild"` | Local state/value operations | Handled | [183](../../crates/crysirror-krkr/src/ole/dom/structure.rs#L183) |
| `op` | `"removechild"` | Local state/value operations | Handled | [189](../../crates/crysirror-krkr/src/ole/dom/structure.rs#L189) |
| `op` | `"replacechild"` | Local state/value operations | Handled | [190](../../crates/crysirror-krkr/src/ole/dom/structure.rs#L190) |
| `op` | `"insertbefore"` | Local state/value operations | Handled | [191](../../crates/crysirror-krkr/src/ole/dom/structure.rs#L191) |
| `op` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [192](../../crates/crysirror-krkr/src/ole/dom/structure.rs#L192) |
| `condition` | `op == "replacechild"` | Local state/value operations | Handled | [317](../../crates/crysirror-krkr/src/ole/dom/structure.rs#L317) |

### ole/dom/structure.rs / Tree::reparse

```rust
fn reparse(&self, source:String, mut edges:Vec<usize>) -> Result<Self>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `tree.nodes.get(1).is_none_or(\|n\|n.name!="f"\|\|n.children.len()!=1)` | Local state/value operations | Unsupported: invalid XML fragment | [87](../../crates/crysirror-krkr/src/ole/dom/structure.rs#L87) |

### ole/files.rs / entry

```rust
fn entry(rt: &mut Rt, path: String, folder: bool) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `(key == "Size" && folder) \|\| (matches!(key, "Files" \| "SubFolders") && !folder)` | Local state/value operations | Handled | [92](../../crates/crysirror-krkr/src/ole/files.rs#L92) |
| `key` | `"Name" if !folder` | Local state/value operations | Handled | [104](../../crates/crysirror-krkr/src/ole/files.rs#L104) |
| `key` | `"Attributes"` | Local state/value operations | Handled | [120](../../crates/crysirror-krkr/src/ole/files.rs#L120) |
| `key` | `_` | crate::natives::read_only | Handled | [131](../../crates/crysirror-krkr/src/ole/files.rs#L131) |
| `condition` | `key == "OpenAsTextStream"` | text::open | Handled | [141](../../crates/crysirror-krkr/src/ole/files.rs#L141) |
| `key` | `"Delete"` | Local state/value operations | Handled | [151](../../crates/crysirror-krkr/src/ole/files.rs#L151) |
| `key` | `"Copy"` | Local state/value operations | Handled | [152](../../crates/crysirror-krkr/src/ole/files.rs#L152) |
| `key` | `_` | Local state/value operations | Handled | [153](../../crates/crysirror-krkr/src/ole/files.rs#L153) |
| `condition` | `op == "movefile"` | Local state/value operations | Handled | [158](../../crates/crysirror-krkr/src/ole/files.rs#L158) |

### ole/files.rs / property

```rust
fn property(rt: &mut Rt, h: H, key: &str) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `key; under key="DateCreated" \| "DateLastAccessed" \| "DateLastModified"` | `"DateCreated"` | Local state/value operations | Handled | [36](../../crates/crysirror-krkr/src/ole/files.rs#L36) |
| `key; under key="DateCreated" \| "DateLastAccessed" \| "DateLastModified"` | `"DateLastAccessed"` | Local state/value operations | Handled | [37](../../crates/crysirror-krkr/src/ole/files.rs#L37) |
| `key; under key="DateCreated" \| "DateLastAccessed" \| "DateLastModified"` | `_` | Local state/value operations | Handled | [38](../../crates/crysirror-krkr/src/ole/files.rs#L38) |
| `key` | `"Path"` | Local state/value operations | Handled | [23](../../crates/crysirror-krkr/src/ole/files.rs#L23) |
| `key` | `"Name"` | Local state/value operations | Handled | [24](../../crates/crysirror-krkr/src/ole/files.rs#L24) |
| `key` | `"ParentFolder" if parent.is_empty()` | Local state/value operations | Handled | [25](../../crates/crysirror-krkr/src/ole/files.rs#L25) |
| `key` | `"ParentFolder"` | Local state/value operations | Handled | [26](../../crates/crysirror-krkr/src/ole/files.rs#L26) |
| `key` | `"Size"` | Local state/value operations | Handled | [27](../../crates/crysirror-krkr/src/ole/files.rs#L27) |
| `key` | `"Attributes"` | Local state/value operations | Handled | [32](../../crates/crysirror-krkr/src/ole/files.rs#L32) |
| `key` | `"DateCreated" \| "DateLastAccessed" \| "DateLastModified"` | chrono::NaiveDate::from_ymd_opt, V::Real | Handled | [33](../../crates/crysirror-krkr/src/ole/files.rs#L33) |
| `key` | `"Files" \| "SubFolders"` | Vec::new | Handled | [51](../../crates/crysirror-krkr/src/ole/files.rs#L51) |
| `key` | `_` | Local state/value operations | Unsupported: unknown path property | [69](../../crates/crysirror-krkr/src/ole/files.rs#L69) |

### ole/text.rs / open

```rust
fn open(rt: &mut Rt, path: String, create: bool, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!matches!(mode, 1 \| 2 \| 8)` | Local state/value operations | Unsupported: invalid TextStream mode | [148](../../crates/crysirror-krkr/src/ole/text.rs#L148) |
| `condition` | `(mode != 1 \|\| !exists) && (storage.asset_collision(&path) \|\| crate::storage::overlay_path(&path) .map_err(\|e\| error(&e.to_string()))? .is_none())` | Local state/value operations | Unsupported: invalid TextStream destination | [160](../../crates/crysirror-krkr/src/ole/text.rs#L160) |
| `condition` | `exists && mode != 2` | Local state/value operations | Handled | [168](../../crates/crysirror-krkr/src/ole/text.rs#L168) |
| `condition` | `mode == 8` | Local state/value operations | Handled | [197](../../crates/crysirror-krkr/src/ole/text.rs#L197) |
| `condition` | `mode == 2 \|\| !exists` | crate::binary_stream::commit | Handled | [200](../../crates/crysirror-krkr/src/ole/text.rs#L200) |
| `condition` | `matches!(op, "Close" \| "finalize")` | Local state/value operations | Handled | [221](../../crates/crysirror-krkr/src/ole/text.rs#L221) |
| `condition` | `matches!(op, "Close" \| "finalize")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [221](../../crates/crysirror-krkr/src/ole/text.rs#L221) |
| `condition` | `op.starts_with("Write")` | Local state/value operations | Handled | [229](../../crates/crysirror-krkr/src/ole/text.rs#L229) |
| `name` | `"Line"` | Local state/value operations | Handled | [250](../../crates/crysirror-krkr/src/ole/text.rs#L250) |
| `name` | `"Column"` | Local state/value operations | Handled | [251](../../crates/crysirror-krkr/src/ole/text.rs#L251) |
| `name` | `_ if f.writable` | Local state/value operations | Unsupported: write-only TextStream | [252](../../crates/crysirror-krkr/src/ole/text.rs#L252) |
| `name` | `"AtEndOfLine"` | Local state/value operations | Handled | [253](../../crates/crysirror-krkr/src/ole/text.rs#L253) |
| `name` | `_` | Local state/value operations | Handled | [254](../../crates/crysirror-krkr/src/ole/text.rs#L254) |

### ole/text.rs / TextFile::read

```rust
fn read(&mut self, op: &str, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `"ReadAll"` | Local state/value operations | Handled | [39](../../crates/crysirror-krkr/src/ole/text.rs#L39) |
| `op` | `"ReadLine" \| "SkipLine"` | usize::from | Handled | [40](../../crates/crysirror-krkr/src/ole/text.rs#L40) |
| `op` | `_` | usize::try_from | Handled | [55](../../crates/crysirror-krkr/src/ole/text.rs#L55) |
| `condition` | `op.starts_with("Skip")` | Local state/value operations | Handled | [62](../../crates/crysirror-krkr/src/ole/text.rs#L62) |

### ole/text.rs / TextFile::write

```rust
fn write(&mut self, op: &str, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `"Write"` | Local state/value operations | Handled | [75](../../crates/crysirror-krkr/src/ole/text.rs#L75) |
| `op` | `"WriteLine"` | Local state/value operations | Handled | [76](../../crates/crysirror-krkr/src/ole/text.rs#L76) |
| `op` | `_` | String::new, usize::try_from | Handled | [83](../../crates/crysirror-krkr/src/ole/text.rs#L83) |

### piled_copy.rs / finish_copy

```rust
fn finish_copy(
    rt: &mut Rt,
    destination: ObjectHandle,
    source: ObjectHandle,
    values: [i64; 6],
    raw_image: bool,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!raw_image && rt.host().layer(source)?.kind == 1` | Local state/value operations | Handled | [98](../../crates/crysirror-krkr/src/piled_copy.rs#L98) |
| `condition` | `unproven_opaque_child && rt.host().layer(source)?.kind != 1` | Local state/value operations | Handled | [131](../../crates/crysirror-krkr/src/piled_copy.rs#L131) |

### piled_copy.rs / validate_visible_profile

```rust
fn validate_visible_profile(
    rt: &Rt,
    h: ObjectHandle,
    root: bool,
    visited: &mut BTreeSet<usize>,
    unproven_opaque_child: &mut bool,
) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `kind` | `2 \| 12 \| 17` | Local state/value operations | Empty handler: Original no-op status not established | [351](../../crates/crysirror-krkr/src/piled_copy.rs#L351) |
| `kind` | `1 if root` | Local state/value operations | Empty handler: Original no-op status not established | [352](../../crates/crysirror-krkr/src/piled_copy.rs#L352) |
| `kind` | `1` | Local state/value operations | Handled | [353](../../crates/crysirror-krkr/src/piled_copy.rs#L353) |
| `kind` | `0 if !root && (layer.blank \|\| !layer.has_image)` | Local state/value operations | Empty handler: Original no-op status not established | [358](../../crates/crysirror-krkr/src/piled_copy.rs#L358) |
| `kind` | `_` | Local state/value operations | Unsupported: Layer.piledCopy source type={kind} / normal-alpha, Photoshop screen or proven opaque source content | [359](../../crates/crysirror-krkr/src/piled_copy.rs#L359) |

### plugin_ports/packinone.rs / data_pack_storage_name

```rust
fn data_pack_storage_name(name: &str) -> String
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name .rsplit_once('.') .is_some_and(\|(_, extension)\| extension.eq_ignore_ascii_case("pbd"))` | Local state/value operations | Handled | [1268](../../crates/crysirror-krkr/src/plugin_ports/packinone.rs#L1268) |

### plugin_ports/packinone.rs / walk_png

```rust
fn walk_png(bytes: &[u8], mut segment: impl FnMut(usize, &[u8], &[u8]) -> Option<()>) -> Option<usize>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `kind == b"IEND"` | Local state/value operations | Handled | [1260](../../crates/crysirror-krkr/src/plugin_ports/packinone.rs#L1260) |

### plugin_ports/scripts_ex.rs / clone_scripts_value

```rust
fn clone_scripts_value(
    runtime: &mut Runtime<KrkrHost>,
    value: &Variant,
    cloned: &mut BTreeMap<ObjectHandle, ObjectHandle>,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!matches!(runtime.object_member(source, "clone"), Variant::Void) && let Ok(result) = runtime.call_object_method(source, "clone", Vec::new())` | Local state/value operations | Handled | [734](../../crates/crysirror-krkr/src/plugin_ports/scripts_ex.rs#L734) |

### plugin_ports/scripts_ex.rs / is_hidden_member

```rust
fn is_hidden_member(
    runtime: &Runtime<KrkrHost>,
    object: ObjectHandle,
    key: &str,
) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `runtime.native_member_attributes(object, key) & 0x1000 != 0` | Local state/value operations | Handled | [261](../../crates/crysirror-krkr/src/plugin_ports/scripts_ex.rs#L261) |

### plugin_ports/win32_dialog.rs / install_blob_members

```rust
fn install_blob_members(runtime: &mut Runtime<KrkrHost>, handle: ObjectHandle) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name.starts_with("get")` | Local state/value operations | Handled | [573](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L573) |

### plugin_ports/win32_dialog.rs / install_dialog_statics

```rust
fn install_dialog_statics(runtime: &mut Runtime<KrkrHost>, class: ObjectHandle) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `(name, args.into_iter().next())` | `("getOctetAddress", Some(Variant::Octet(v)))` | Local state/value operations | Handled | [319](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L319) |
| `(name, args.into_iter().next())` | `("getStringAddress", Some(Variant::String(s)))` | TjsError::invalid_param | Handled | [320](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L320) |
| `(name, args.into_iter().next())` | `_` | Variant::Integer | Handled | [324](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L324) |

### plugin_ports/win32_dialog.rs / message_box

```rust
fn message_box(
    rt: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `kind & 0xF` | `0` | Local state/value operations | Handled | [366](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L366) |
| `kind & 0xF` | `1` | Local state/value operations | Handled | [367](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L367) |
| `kind & 0xF` | `2` | Local state/value operations | Handled | [368](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L368) |
| `kind & 0xF` | `3` | Local state/value operations | Handled | [369](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L369) |
| `kind & 0xF` | `4` | Local state/value operations | Handled | [370](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L370) |
| `kind & 0xF` | `5` | Local state/value operations | Handled | [371](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L371) |
| `kind & 0xF` | `6` | Local state/value operations | Handled | [372](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L372) |
| `kind & 0xF` | `other` | crate::natives::unsupported | Unsupported: {M} button set {other} / Win32 message box button sets 0..=6 | [373](../../crates/crysirror-krkr/src/plugin_ports/win32_dialog.rs#L373) |

### plugin_ports/window_ex.rs / menu_item_property_get

```rust
fn menu_item_property_get(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    name: &'static str,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"rightJustify"` | Variant::Integer, i64::from | Handled | [1642](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L1642) |
| `name` | `_` | Variant::Integer | Handled | [1646](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L1646) |

### plugin_ports/window_ex.rs / menu_item_property_set

```rust
fn menu_item_property_set(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    name: &'static str,
    value: Variant,
) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"rightJustify"` | Local state/value operations | Handled | [1668](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L1668) |
| `name` | `_` | Variant::Integer, TjsError::runtime, Variant::Object, crate::menus::set_bitmap | Handled | [1677](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L1677) |

### plugin_ports/window_ex.rs / window_nc_hit_test

```rust
fn window_nc_hit_test(
    _runtime: &mut Runtime<KrkrHost>,
    _this_obj: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `code!=0` | Local state/value operations | Handled | [1416](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L1416) |

### plugin_ports/window_ex.rs / window_property_get

```rust
fn window_property_get(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    name: &'static str,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name; under name="maximizeBox"\|"minimizeBox"\|"maximized"\|"minimized"` | `"maximizeBox"` | Local state/value operations | Handled | [1561](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L1561) |
| `name; under name="maximizeBox"\|"minimizeBox"\|"maximized"\|"minimized"` | `"minimizeBox"` | Local state/value operations | Handled | [1562](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L1562) |
| `name; under name="maximizeBox"\|"minimizeBox"\|"maximized"\|"minimized"` | `"maximized"` | Local state/value operations | Handled | [1563](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L1563) |
| `name; under name="maximizeBox"\|"minimizeBox"\|"maximized"\|"minimized"` | `_` | Local state/value operations | Handled | [1564](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L1564) |
| `name` | `"maximizeBox"\|"minimizeBox"\|"maximized"\|"minimized"` | Variant::Integer | Handled | [1559](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L1559) |
| `name` | `"disableResize" \| "disableMove" \| "enableNCMouseEvent"` | Variant::Integer, i64::from | Handled | [1570](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L1570) |
| `name` | `"exSystemMenu"` | Local state/value operations | Handled | [1576](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L1576) |
| `name` | `_` | Local state/value operations | Handled | [1580](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L1580) |

### plugin_ports/window_ex.rs / window_property_set

```rust
fn window_property_set(
    runtime: &mut Runtime<KrkrHost>,
    this_obj: Option<ObjectHandle>,
    name: &'static str,
    value: Variant,
) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under name="maximizeBox"\|"minimizeBox"\|"maximized"\|"minimized" / name=_` | `enabled!=(w.placement.mode==if max {2}else{1})` | Local state/value operations | Handled | [1606](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L1606) |
| `name; under name="maximizeBox"\|"minimizeBox"\|"maximized"\|"minimized"` | `"maximizeBox"` | Local state/value operations | Handled | [1602](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L1602) |
| `name; under name="maximizeBox"\|"minimizeBox"\|"maximized"\|"minimized"` | `"minimizeBox"` | Local state/value operations | Handled | [1603](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L1603) |
| `name; under name="maximizeBox"\|"minimizeBox"\|"maximized"\|"minimized"` | `_` | Local state/value operations | Handled | [1604](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L1604) |
| `name` | `"disableResize" \| "disableMove" \| "enableNCMouseEvent"` | Local state/value operations | Handled | [1595](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L1595) |
| `name` | `"maximizeBox"\|"minimizeBox"\|"maximized"\|"minimized"` | Local state/value operations | Handled | [1598](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L1598) |
| `name` | `"exSystemMenu"` | crate::menus::reset_system_menu | Handled | [1615](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L1615) |
| `name` | `_` | Local state/value operations | Empty handler: Original no-op status not established | [1623](../../crates/crysirror-krkr/src/plugin_ports/window_ex.rs#L1623) |

### plugins.rs / canonical

```rust
fn canonical(name: &str) -> Result<String>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name.is_empty() \|\| name.len() > 128 \|\| name.contains('\0')` | TjsError::runtime | Unsupported: invalid native plugin name | [16](../../crates/crysirror-krkr/src/plugins.rs#L16) |

### plugins.rs / install

```rust
fn install(rt: &mut Rt, plugins: crysirror_tjs2::runtime::ObjectHandle) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(name.as_str(), "motionplayer.dll" \| "motionplayer_nod3d.dll" \| "emoteplayer.dll")` | crate::motion_plugin::install | Handled | [253](../../crates/crysirror-krkr/src/plugins.rs#L253) |

### plugins.rs / offline_facades_link_in_fresh_clients

```rust
fn offline_facades_link_in_fresh_clients() -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(f.name, "krkrsteam.dll" \| "dmmcloud.dll")` | Local state/value operations | Handled | [343](../../crates/crysirror-krkr/src/plugins.rs#L343) |
| `condition` | `let Err(e) = rt.call_object_method(plugins, "link", vec![Variant::String(key.into())])` | Local state/value operations | Handled | [359](../../crates/crysirror-krkr/src/plugins.rs#L359) |

### pocket.rs / construct

```rust
fn construct(rt: &mut Rt, _: Option<H>, a: Vec<V>) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `key` | `"width"` | Local state/value operations | Handled | [187](../../crates/crysirror-krkr/src/pocket.rs#L187) |
| `key` | `"height"` | Local state/value operations | Handled | [188](../../crates/crysirror-krkr/src/pocket.rs#L188) |
| `key` | `"gpuItems" if s.drawn` | Local state/value operations | Handled | [189](../../crates/crysirror-krkr/src/pocket.rs#L189) |
| `key` | `"gpuVertices" if s.drawn` | Local state/value operations | Handled | [190](../../crates/crysirror-krkr/src/pocket.rs#L190) |
| `key` | `_` | Local state/value operations | Handled | [191](../../crates/crysirror-krkr/src/pocket.rs#L191) |
| `name` | `"post"` | Local state/value operations | Handled | [240](../../crates/crysirror-krkr/src/pocket.rs#L240) |
| `name` | `"receive"` | Local state/value operations | Handled | [247](../../crates/crysirror-krkr/src/pocket.rs#L247) |
| `name` | `"tick"` | Local state/value operations | Handled | [248](../../crates/crysirror-krkr/src/pocket.rs#L248) |
| `name` | `"setPointer"` | TjsError::bad_param_count | Handled | [249](../../crates/crysirror-krkr/src/pocket.rs#L249) |
| `name` | `"drawGPU"` | Local state/value operations | Handled | [256](../../crates/crysirror-krkr/src/pocket.rs#L256) |
| `name` | `_` | V::Integer | Handled | [257](../../crates/crysirror-krkr/src/pocket.rs#L257) |

### pointer.rs / apply

```rust
fn apply(rt: &mut Rt, target: ObjectHandle) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Variant::Integer(v) = rt.object_member(ObjectHandle(id), "__cursor") && v != 0` | Local state/value operations | Handled | [292](../../crates/crysirror-krkr/src/pointer.rs#L292) |

### pointer.rs / install

```rust
fn install(rt: &mut Rt) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `key` | `1` | Local state/value operations | Handled | [179](../../crates/crysirror-krkr/src/pointer.rs#L179) |
| `key` | `2` | Local state/value operations | Handled | [180](../../crates/crysirror-krkr/src/pointer.rs#L180) |
| `key` | `437..=479` | Local state/value operations | Handled | [181](../../crates/crysirror-krkr/src/pointer.rs#L181) |
| `key` | `_` | Local state/value operations | Handled | [182](../../crates/crysirror-krkr/src/pointer.rs#L182) |

### progress.rs / install_dialog

```rust
fn install_dialog(rt: &mut Rt, handle: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"progressValue"` | V::Real | Handled | [251](../../crates/crysirror-krkr/src/progress.rs#L251) |
| `name` | `"progressCanceled"` | V::Integer, i64::from | Handled | [252](../../crates/crysirror-krkr/src/progress.rs#L252) |
| `name` | `_` | V::Integer, i64::from | Handled | [253](../../crates/crysirror-krkr/src/progress.rs#L253) |
| `condition` | `name == "progressValue"` | Local state/value operations | Handled | [259](../../crates/crysirror-krkr/src/progress.rs#L259) |
| `condition` | `name == "progressCanceled"` | Local state/value operations | Handled | [263](../../crates/crysirror-krkr/src/progress.rs#L263) |

### protect_plugin.rs / construct

```rust
fn construct(rt: &mut Rt, h: ObjectHandle, a: Vec<Variant>) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `kind.is_empty() \|\| !kind.chars().all(\|c\| c.is_ascii_lowercase()) \|\| kind == "file"` | Local state/value operations | Unsupported: CompoundStorageMedia: invalid media type | [479](../../crates/crysirror-krkr/src/protect_plugin.rs#L479) |

### psd_plugin.rs / PsdIndex::lookup

```rust
fn lookup(&self, name: &str) -> Option<usize>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(rest) = name.strip_prefix("id/")` | self.ids.get | Handled | [100](../../crates/crysirror-krkr/src/psd_plugin.rs#L100) |

### record_plugins.rs / open_wmv

```rust
fn open_wmv(rt: &mut Rt, t: Option<ObjectHandle>, args: Vec<Variant>) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `crate::storage::overlay_path(&name).map_err(err)?.is_none() \|\| rt.host().storage()?.asset_collision(&name) \|\| rt.host().record.wmv.len() >= 4` | Variant::Integer | Handled | [503](../../crates/crysirror-krkr/src/record_plugins.rs#L503) |

### regex_plugin.rs / compile

```rust
fn compile(rt: &mut Rt, h: H, pattern: String, flags: String, onig: bool) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `key` | `"index" \| "lastIndex"` | V::Integer | Handled | [53](../../crates/crysirror-krkr/src/regex_plugin.rs#L53) |
| `key` | `"matches"` | V::Object | Handled | [54](../../crates/crysirror-krkr/src/regex_plugin.rs#L54) |
| `key` | `_` | V::String, String::new | Handled | [55](../../crates/crysirror-krkr/src/regex_plugin.rs#L55) |

### regex_plugin.rs / install

```rust
fn install(rt: &mut Rt, name: &str) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `method == "_compile"` | Local state/value operations | Handled | [210](../../crates/crysirror-krkr/src/regex_plugin.rs#L210) |

### regex_plugin.rs / invoke

```rust
fn invoke(rt: &mut Rt, h: H, class: H, name: &str, a: Vec<V>) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name == "split"` | V::String, V::Object | Handled | [84](../../crates/crysirror-krkr/src/regex_plugin.rs#L84) |
| `condition` | `name == "replace"` | String::new, V::Object, V::String | Handled | [103](../../crates/crysirror-krkr/src/regex_plugin.rs#L103) |
| `condition` | `name == "match"` | Local state/value operations | Handled | [144](../../crates/crysirror-krkr/src/regex_plugin.rs#L144) |
| `condition` | `name == "test"` | V::Integer | Handled | [173](../../crates/crysirror-krkr/src/regex_plugin.rs#L173) |

### resource_rw.rs / language

```rust
fn language(v: &V, sub: bool) -> Result<u16>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `(sub, n)` | `(_, "NEUTRAL")` | Local state/value operations | Handled | [69](../../crates/crysirror-krkr/src/resource_rw.rs#L69) |
| `(sub, n)` | `( true, "DEFAULT" \| "JAPANESE_JAPAN" \| "CHINESE_TRADITIONAL" \| "ENGLISH_US" \| "KOREAN" \| "GERMAN" \| "FRENCH", )` | Local state/value operations | Handled | [70](../../crates/crysirror-krkr/src/resource_rw.rs#L70) |
| `(sub, n)` | `(true, "SYS_DEFAULT" \| "CHINESE_SIMPLIFIED" \| "ENGLISH_UK")` | Local state/value operations | Handled | [80](../../crates/crysirror-krkr/src/resource_rw.rs#L80) |
| `(sub, n)` | `(true, "CHINESE_HONGKONG")` | Local state/value operations | Handled | [81](../../crates/crysirror-krkr/src/resource_rw.rs#L81) |
| `(sub, n)` | `(true, "CHINESE_SINGAPORE")` | Local state/value operations | Handled | [82](../../crates/crysirror-krkr/src/resource_rw.rs#L82) |
| `(sub, n)` | `(true, "CHINESE_MACAU")` | Local state/value operations | Handled | [83](../../crates/crysirror-krkr/src/resource_rw.rs#L83) |
| `(sub, n)` | `(false, "JAPANESE")` | Local state/value operations | Handled | [84](../../crates/crysirror-krkr/src/resource_rw.rs#L84) |
| `(sub, n)` | `(false, "CHINESE")` | Local state/value operations | Handled | [85](../../crates/crysirror-krkr/src/resource_rw.rs#L85) |
| `(sub, n)` | `(false, "ENGLISH")` | Local state/value operations | Handled | [86](../../crates/crysirror-krkr/src/resource_rw.rs#L86) |
| `(sub, n)` | `(false, "KOREAN")` | Local state/value operations | Handled | [87](../../crates/crysirror-krkr/src/resource_rw.rs#L87) |
| `(sub, n)` | `(false, "GERMAN")` | Local state/value operations | Handled | [88](../../crates/crysirror-krkr/src/resource_rw.rs#L88) |
| `(sub, n)` | `(false, "FRENCH")` | Local state/value operations | Handled | [89](../../crates/crysirror-krkr/src/resource_rw.rs#L89) |
| `(sub, n)` | `(false, "RUSSIAN")` | Local state/value operations | Handled | [90](../../crates/crysirror-krkr/src/resource_rw.rs#L90) |
| `(sub, n)` | `(false, "INVARIANT")` | Local state/value operations | Handled | [91](../../crates/crysirror-krkr/src/resource_rw.rs#L91) |
| `(sub, n)` | `_` | Local state/value operations | Unsupported: unknown language name | [92](../../crates/crysirror-krkr/src/resource_rw.rs#L92) |

### resource_rw.rs / method

```rust
fn method(rt: &mut Rt, t: Option<H>, a: Vec<V>, op: &str, writer: bool) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op == "open"` | Local state/value operations | Handled | [138](../../crates/crysirror-krkr/src/resource_rw.rs#L138) |
| `condition` | `op == "setLang"` | V::Integer | Handled | [146](../../crates/crysirror-krkr/src/resource_rw.rs#L146) |
| `condition` | `op == "close" \|\| op == "finalize"` | PeData::parse, crate::binary_stream::commit | Handled | [156](../../crates/crysirror-krkr/src/resource_rw.rs#L156) |
| `condition` | `writer && op == "close" && a.first().is_none_or(V::is_truthy) && let Some(d) = &file.open && d.dirty` | PeData::parse, crate::binary_stream::commit | Handled | [157](../../crates/crysirror-krkr/src/resource_rw.rs#L157) |
| `condition` | `op == "isExistentResource"` | V::Integer | Handled | [179](../../crates/crysirror-krkr/src/resource_rw.rs#L179) |
| `condition` | `matches!(op, "enumTypes" \| "enumNames" \| "enumLangs")` | Vec::new, Key::Id, V::Object | Handled | [189](../../crates/crysirror-krkr/src/resource_rw.rs#L189) |
| `condition` | `matches!(op, "enumTypes" \| "enumNames" \| "enumLangs")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [189](../../crates/crysirror-krkr/src/resource_rw.rs#L189) |
| `condition` | `op == "enumTypes"` | Local state/value operations | Handled | [190](../../crates/crysirror-krkr/src/resource_rw.rs#L190) |
| `condition` | `op == "enumLangs"` | Local state/value operations | Handled | [195](../../crates/crysirror-krkr/src/resource_rw.rs#L195) |
| `op` | `"enumTypes"` | Local state/value operations | Handled | [208](../../crates/crysirror-krkr/src/resource_rw.rs#L208) |
| `op` | `"enumNames"` | Local state/value operations | Handled | [209](../../crates/crysirror-krkr/src/resource_rw.rs#L209) |
| `op` | `_` | Key::Id | Handled | [210](../../crates/crysirror-krkr/src/resource_rw.rs#L210) |
| `op` | `"clear"` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [228](../../crates/crysirror-krkr/src/resource_rw.rs#L228) |
| `op` | `"writeFromText"` | Local state/value operations | Handled | [229](../../crates/crysirror-krkr/src/resource_rw.rs#L229) |
| `op` | `"writeFromOctet"` | Local state/value operations | Handled | [240](../../crates/crysirror-krkr/src/resource_rw.rs#L240) |
| `op` | `"writeFromFile"` | Local state/value operations | Handled | [246](../../crates/crysirror-krkr/src/resource_rw.rs#L246) |
| `op` | `_` | Local state/value operations | Unsupported: unknown writer operation | [247](../../crates/crysirror-krkr/src/resource_rw.rs#L247) |
| `condition` | `op == "isExistentResource"` | V::Integer | Handled | [303](../../crates/crysirror-krkr/src/resource_rw.rs#L303) |
| `op` | `"readToOctet"` | V::Octet | Handled | [310](../../crates/crysirror-krkr/src/resource_rw.rs#L310) |
| `op` | `"readToText"` | std::str::from_utf8, u16::from_le_bytes, String::from_utf16, V::String | Handled | [311](../../crates/crysirror-krkr/src/resource_rw.rs#L311) |
| `op` | `"readToFile"` | crate::binary_stream::commit, V::Integer | Handled | [326](../../crates/crysirror-krkr/src/resource_rw.rs#L326) |
| `op` | `_` | Local state/value operations | Unsupported: unknown reader operation | [332](../../crates/crysirror-krkr/src/resource_rw.rs#L332) |

### resource_rw/metadata.rs / icon_op

```rust
fn icon_op(rt: &mut Rt, h: H, a: &[V], op: &str, group: bool) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op; under op=_` | `"getID"` | V::Integer | Handled | [66](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L66) |
| `op; under op=_` | `"setID"` | V::Integer | Handled | [67](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L67) |
| `op; under op=_` | `"getHotSpot"` | V::Object | Handled | [68](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L68) |
| `op; under op=_` | `"setHotSpot"` | V::Integer | Handled | [77](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L77) |
| `op; under op=_` | `"getImage"` | V::Octet | Handled | [85](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L85) |
| `op; under op=_` | `"setImage"` | V::Integer | Handled | [86](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L86) |
| `op; under op=_` | `_` | Local state/value operations | Unsupported: unknown icon operation | [95](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L95) |
| `op` | `"fromOctet"` | IconDirectory::parse, V::Integer | Handled | [36](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L36) |
| `op` | `"toOctet"` | V::Octet | Handled | [43](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L43) |
| `op` | `"fromIcon"` | V::Integer | Handled | [44](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L44) |
| `op` | `"toIcon"` | Local state/value operations | Handled | [53](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L53) |
| `op` | `_` | V::Integer, V::Object, V::Octet | Handled | [62](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L62) |

### resource_rw/metadata.rs / install

```rust
fn install(rt: &mut Rt) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `key == "count"` | Local state/value operations | Handled | [226](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L226) |
| `condition` | `key == "count"` | Local state/value operations | Handled: read-only icon count | [233](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L233) |

### resource_rw/metadata.rs / version_op

```rust
fn version_op(rt: &mut Rt, h: H, a: &[V], op: &str) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op == "fromOctet"` | VersionInfo::parse, V::Integer | Handled | [102](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L102) |
| `condition` | `op == "getLangList"` | V::Object, V::Integer | Handled | [109](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L109) |
| `condition` | `op == "toOctet"` | Local state/value operations | Handled | [120](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L120) |
| `op` | `"toOctet"` | V::Octet | Handled | [128](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L128) |
| `op` | `"changeInfo"` | Local state/value operations | Handled | [129](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L129) |
| `op` | `"changeString"` | Local state/value operations | Handled | [133](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L133) |
| `op` | `"addLang"` | Local state/value operations | Handled | [138](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L138) |
| `op` | `"removeLang"` | Local state/value operations | Handled | [139](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L139) |
| `op` | `"copyLang"` | Local state/value operations | Handled | [140](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L140) |
| `op` | `_` | Local state/value operations | Unsupported: unknown version operation | [141](../../crates/crysirror-krkr/src/resource_rw/metadata.rs#L141) |

### richtext_plugin.rs / appearance_call

```rust
fn appearance_call(rt: &mut Rt, h: H, op: &str, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op == "clone"` | Local state/value operations | Handled | [525](../../crates/crysirror-krkr/src/richtext_plugin.rs#L525) |
| `op` | `"addFill"` | Local state/value operations | Handled | [531](../../crates/crysirror-krkr/src/richtext_plugin.rs#L531) |
| `op` | `"addStroke"` | Local state/value operations | Handled | [532](../../crates/crysirror-krkr/src/richtext_plugin.rs#L532) |
| `op` | `"addShadow"` | Local state/value operations | Handled | [533](../../crates/crysirror-krkr/src/richtext_plugin.rs#L533) |
| `op` | `"setColor"` | Local state/value operations | Handled | [534](../../crates/crysirror-krkr/src/richtext_plugin.rs#L534) |
| `op` | `"addColor"` | Local state/value operations | Handled | [535](../../crates/crysirror-krkr/src/richtext_plugin.rs#L535) |
| `op` | `"setOutline"` | Local state/value operations | Handled | [536](../../crates/crysirror-krkr/src/richtext_plugin.rs#L536) |
| `op` | `"addOutline"` | Local state/value operations | Handled | [537](../../crates/crysirror-krkr/src/richtext_plugin.rs#L537) |
| `op` | `"setShadow"` | Local state/value operations | Handled | [538](../../crates/crysirror-krkr/src/richtext_plugin.rs#L538) |
| `op` | `_` | Local state/value operations | Handled | [539](../../crates/crysirror-krkr/src/richtext_plugin.rs#L539) |

### richtext_plugin.rs / atlas_call

```rust
fn atlas_call(rt: &mut Rt, h: H, op: &str, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op; under op="addLayout" \| "addParagraphLayout" \| "addStyledLayout"` | `"addLayout"` | Local state/value operations | Handled | [821](../../crates/crysirror-krkr/src/richtext_plugin.rs#L821) |
| `op; under op="addLayout" \| "addParagraphLayout" \| "addStyledLayout"` | `"addParagraphLayout"` | Local state/value operations | Handled | [826](../../crates/crysirror-krkr/src/richtext_plugin.rs#L826) |
| `op; under op="addLayout" \| "addParagraphLayout" \| "addStyledLayout"` | `_` | Local state/value operations | Handled | [832](../../crates/crysirror-krkr/src/richtext_plugin.rs#L832) |
| `op` | `"clear"` | Local state/value operations | Handled | [812](../../crates/crysirror-krkr/src/richtext_plugin.rs#L812) |
| `op` | `"addLayout" \| "addParagraphLayout" \| "addStyledLayout"` | std::mem::take | Handled | [816](../../crates/crysirror-krkr/src/richtext_plugin.rs#L816) |
| `op` | `"commit"` | Local state/value operations | Handled | [841](../../crates/crysirror-krkr/src/richtext_plugin.rs#L841) |
| `op` | `_` | TjsError::bad_param_count, HAlign::from_i64, VAlign::from_i64 | Handled | [858](../../crates/crysirror-krkr/src/richtext_plugin.rs#L858) |

### richtext_plugin.rs / call

```rust
fn call(rt: &mut Rt, h: H, op: &str, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `kind` | `"RichText.Style"` | Local state/value operations | Handled | [497](../../crates/crysirror-krkr/src/richtext_plugin.rs#L497) |
| `kind` | `"RichText.Appearance"` | Local state/value operations | Handled | [498](../../crates/crysirror-krkr/src/richtext_plugin.rs#L498) |
| `kind` | `"RichText.Layout"` | Local state/value operations | Handled | [499](../../crates/crysirror-krkr/src/richtext_plugin.rs#L499) |
| `kind` | `"RichText.ParagraphLayout"` | Local state/value operations | Handled | [500](../../crates/crysirror-krkr/src/richtext_plugin.rs#L500) |
| `kind` | `"RichText.StyledLayout"` | Local state/value operations | Handled | [501](../../crates/crysirror-krkr/src/richtext_plugin.rs#L501) |
| `kind` | `"RichText.TextureAtlas"` | Local state/value operations | Handled | [502](../../crates/crysirror-krkr/src/richtext_plugin.rs#L502) |
| `kind` | `_` | Local state/value operations | Handled | [503](../../crates/crysirror-krkr/src/richtext_plugin.rs#L503) |

### richtext_plugin.rs / constructor

```rust
fn constructor(rt: &mut Rt, class: &'static Class, make: fn(&mut Rt, &[V]) -> Result<Obj>) -> H
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `class.name == "RichText.TextureAtlas"` | Local state/value operations | Handled | [1278](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1278) |

### richtext_plugin.rs / copy_rects

```rust
fn copy_rects(rt: &mut Rt, rects: &[CopyRect]) -> V
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `r.kind != 0` | V::Integer | Handled | [797](../../crates/crysirror-krkr/src/richtext_plugin.rs#L797) |

### richtext_plugin.rs / layer_method

```rust
fn layer_method(rt: &mut Rt, t: Option<H>, a: Vec<V>, op: &'static str) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `"drawTextEx"` | render::draw_layout | Handled | [685](../../crates/crysirror-krkr/src/richtext_plugin.rs#L685) |
| `op` | `"drawParagraph"` | HAlign::from_i64, VAlign::from_i64, Paragraph::default, render::draw_paragraph | Handled | [695](../../crates/crysirror-krkr/src/richtext_plugin.rs#L695) |
| `op` | `"drawStyledText"` | TjsError::bad_param_count, HAlign::from_i64, VAlign::from_i64, StyledLayout::default, Callbacks::default | Handled | [707](../../crates/crysirror-krkr/src/richtext_plugin.rs#L707) |
| `op` | `"drawTextLayout"` | render::draw_layout | Handled | [729](../../crates/crysirror-krkr/src/richtext_plugin.rs#L729) |
| `op` | `"drawParagraphLayout"` | HAlign::from_i64, VAlign::from_i64, render::draw_paragraph | Handled | [737](../../crates/crysirror-krkr/src/richtext_plugin.rs#L737) |
| `op` | `"drawStyledLayout"` | render::draw_styled | Handled | [747](../../crates/crysirror-krkr/src/richtext_plugin.rs#L747) |
| `op` | `"drawRectEx"` | Local state/value operations | Handled | [754](../../crates/crysirror-krkr/src/richtext_plugin.rs#L754) |
| `op` | `"clearCache"` | Local state/value operations | Handled | [764](../../crates/crysirror-krkr/src/richtext_plugin.rs#L764) |
| `op` | `_` | Local state/value operations | Handled | [768](../../crates/crysirror-krkr/src/richtext_plugin.rs#L768) |

### richtext_plugin.rs / layout_call

```rust
fn layout_call(rt: &mut Rt, h: H, op: &str, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op == "clone"` | Local state/value operations | Handled | [546](../../crates/crysirror-krkr/src/richtext_plugin.rs#L546) |

### richtext_plugin.rs / paragraph_call

```rust
fn paragraph_call(rt: &mut Rt, h: H, op: &str, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `"layout"` | Local state/value operations | Handled | [558](../../crates/crysirror-krkr/src/richtext_plugin.rs#L558) |
| `op` | `"getLineInfo"` | usize::try_from, V::Integer | Handled | [568](../../crates/crysirror-krkr/src/richtext_plugin.rs#L568) |
| `op` | `_` | Local state/value operations | Handled | [581](../../crates/crysirror-krkr/src/richtext_plugin.rs#L581) |

### richtext_plugin.rs / render_call

```rust
fn render_call(rt: &mut Rt, h: H, op: &str, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op; under op="setDefault" \| "setFont" \| "setStyle" \| "setOption"` | `"setDefault"` | Local state/value operations | Handled | [1002](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1002) |
| `op; under op="setDefault" \| "setFont" \| "setStyle" \| "setOption"` | `"setFont"` | Local state/value operations | Handled | [1026](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1026) |
| `op; under op="setDefault" \| "setFont" \| "setStyle" \| "setOption"` | `"setStyle"` | Local state/value operations | Handled | [1038](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1038) |
| `op; under op="setDefault" \| "setFont" \| "setStyle" \| "setOption"` | `_` | Local state/value operations | Handled | [1046](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1046) |
| `op` | `"setRenderSize"` | Local state/value operations | Handled | [988](../../crates/crysirror-krkr/src/richtext_plugin.rs#L988) |
| `op` | `"setDefault" \| "setFont" \| "setStyle" \| "setOption"` | std::mem::take | Handled | [993](../../crates/crysirror-krkr/src/richtext_plugin.rs#L993) |
| `op` | `"resetFont"` | Local state/value operations | Handled | [1074](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1074) |
| `op` | `"resetStyle"` | Local state/value operations | Handled | [1075](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1075) |
| `op` | `"clear"` | Local state/value operations | Handled | [1076](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1076) |
| `op` | `"render"` | V::Integer | Handled | [1077](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1077) |
| `op` | `"newline"` | Local state/value operations | Handled | [1084](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1084) |
| `op` | `"done"` | std::mem::take | Handled | [1085](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1085) |
| `op` | `"drawToLayer"` | TjsError::bad_param_count, GlyphRenderer::default, render::draw_styled | Handled | [1101](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1101) |
| `op` | `"getCharacters"` | Local state/value operations | Handled | [1111](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1111) |
| `op` | `"getKeyWaits"` | Local state/value operations | Handled | [1120](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1120) |
| `op` | `"getResolvedTimings"` | Local state/value operations | Handled | [1124](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1124) |
| `op` | `"calcShowCount"` | V::Integer | Handled | [1128](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1128) |
| `op` | `"calcLineOffset"` | Local state/value operations | Handled | [1132](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1132) |
| `op` | `"getLinkNames"` | V::String | Handled | [1136](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1136) |
| `op` | `"getLinkRects"` | usize::try_from | Handled | [1140](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1140) |
| `op` | `"getLinkCharacters"` | usize::try_from | Handled | [1150](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1150) |
| `op` | `"isLinkContains"` | Local state/value operations | Handled | [1161](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1161) |
| `op` | `_` | V::Integer | Handled | [1165](../../crates/crysirror-krkr/src/richtext_plugin.rs#L1165) |

### richtext_plugin.rs / style_call

```rust
fn style_call(rt: &mut Rt, h: H, op: &str, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `"setFonts"` | Local state/value operations | Handled | [509](../../crates/crysirror-krkr/src/richtext_plugin.rs#L509) |
| `op` | `"setLocale"` | Local state/value operations | Handled | [514](../../crates/crysirror-krkr/src/richtext_plugin.rs#L514) |
| `op` | `_` | Local state/value operations | Handled | [519](../../crates/crysirror-krkr/src/richtext_plugin.rs#L519) |

### richtext_plugin.rs / styled_call

```rust
fn styled_call(rt: &mut Rt, h: H, op: &str, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `"layout"` | TjsError::bad_param_count, HAlign::from_i64, VAlign::from_i64, std::mem::take, Callbacks::default | Handled | [597](../../crates/crysirror-krkr/src/richtext_plugin.rs#L597) |
| `op` | `"resolveAllTimings"` | Local state/value operations | Handled | [613](../../crates/crysirror-krkr/src/richtext_plugin.rs#L613) |
| `op` | `"calcShowCount"` | V::Integer | Handled | [619](../../crates/crysirror-krkr/src/richtext_plugin.rs#L619) |
| `op` | `"getKeyWaits"` | Local state/value operations | Handled | [623](../../crates/crysirror-krkr/src/richtext_plugin.rs#L623) |
| `op` | `_` | Local state/value operations | Handled | [627](../../crates/crysirror-krkr/src/richtext_plugin.rs#L627) |

### script_plugins.rs / install_missing

```rust
fn install_missing(rt: &mut Rt, h: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `o.is_array() && name == "count"` | Local state/value operations | Handled | [296](../../crates/crysirror-krkr/src/script_plugins.rs#L296) |

### script_plugins.rs / squirrel

```rust
fn squirrel(rt: &mut Rt) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name=="callSQ"` | Callable::Global | Handled | [244](../../crates/crysirror-krkr/src/script_plugins.rs#L244) |
| `condition` | `name.starts_with("load")` | Local state/value operations | Handled | [249](../../crates/crysirror-krkr/src/script_plugins.rs#L249) |

### script_plugins/bindings.rs / argument

```rust
fn argument(
    rt: &mut Rt,
    v: &V,
    depth: u32,
    left: &mut usize,
) -> Result<Argument<'static>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(id) = state.sq_functions.get(&h.0)` | Argument::Closure | Handled | [84](../../crates/crysirror-krkr/src/script_plugins/bindings.rs#L84) |

### script_plugins/bindings.rs / install

```rust
fn install(rt: &mut Rt, scripts: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op == "start"` | Local state/value operations | Handled | [212](../../crates/crysirror-krkr/src/script_plugins/bindings.rs#L212) |

### script_plugins/exports.rs / dispatch

```rust
fn dispatch(rt: &mut Rt, ticket: u64, a: &[JsValue]) -> Result<JsValue>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op == "valid"` | JsValue::from | Handled | [182](../../crates/crysirror-krkr/src/script_plugins/exports.rs#L182) |
| `condition; under op.as_str()="call" \| "new"` | `op == "new"` | Local state/value operations | Handled | [252](../../crates/crysirror-krkr/src/script_plugins/exports.rs#L252) |
| `condition; under op.as_str()="call" \| "new"` | `matches!( &value, V::Object(_) \| V::Closure(Closure { this_obj: None, .. }) ) && let Some(o) = a[1].as_object() && let Some(bound) = rt .host() .scripts .exports .original(&o) .and_then(\|v\| v.object_handle())` | V::Closure, Closure::new | Handled | [255](../../crates/crysirror-krkr/src/script_plugins/exports.rs#L255) |
| `condition; under op.as_str()="set" \| "override"` | `op == "override"` | Local state/value operations | Handled | [297](../../crates/crysirror-krkr/src/script_plugins/exports.rs#L297) |
| `op.as_str()` | `"members"` | Vec::with_capacity, JsValue::from_json, Value::Array | Handled | [193](../../crates/crysirror-krkr/src/script_plugins/exports.rs#L193) |
| `op.as_str()` | `"bind"` | JsValue::undefined | Handled | [211](../../crates/crysirror-krkr/src/script_plugins/exports.rs#L211) |
| `op.as_str()` | `"invoke"` | V::Closure, Closure::new | Handled | [223](../../crates/crysirror-krkr/src/script_plugins/exports.rs#L223) |
| `op.as_str()` | `"call" \| "new"` | V::Closure, Closure::new | Handled | [244](../../crates/crysirror-krkr/src/script_plugins/exports.rs#L244) |
| `op.as_str()` | `"get"` | V::Closure, Closure::new | Handled | [272](../../crates/crysirror-krkr/src/script_plugins/exports.rs#L272) |
| `op.as_str()` | `"set" \| "override"` | JsValue::from | Handled | [289](../../crates/crysirror-krkr/src/script_plugins/exports.rs#L289) |
| `op.as_str()` | `"delete"` | JsValue::from | Handled | [304](../../crates/crysirror-krkr/src/script_plugins/exports.rs#L304) |
| `op.as_str()` | `"has"` | JsValue::from | Handled | [305](../../crates/crysirror-krkr/src/script_plugins/exports.rs#L305) |
| `op.as_str()` | `"keys"` | Value::Array, JsValue::from_json | Handled | [312](../../crates/crysirror-krkr/src/script_plugins/exports.rs#L312) |
| `op.as_str()` | `_` | Local state/value operations | Unsupported: unknown TJS dispatch | [320](../../crates/crysirror-krkr/src/script_plugins/exports.rs#L320) |

### script_plugins/exports.rs / export

```rust
fn export(rt: &mut Rt, v: &V) -> Result<JsValue>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `kind == 1` | Local state/value operations | Handled | [133](../../crates/crysirror-krkr/src/script_plugins/exports.rs#L133) |

### script_plugins/perl.rs / Script<'a>::apply

```rust
fn apply(&mut self, a: V, op: &str, b: V) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op == "."` | self.charge, V::String | Handled | [244](../../crates/crysirror-krkr/src/script_plugins/perl.rs#L244) |
| `op` | `"+"` | Local state/value operations | Handled | [252](../../crates/crysirror-krkr/src/script_plugins/perl.rs#L252) |
| `op` | `"-"` | Local state/value operations | Handled | [253](../../crates/crysirror-krkr/src/script_plugins/perl.rs#L253) |
| `op` | `"*"` | Local state/value operations | Handled | [254](../../crates/crysirror-krkr/src/script_plugins/perl.rs#L254) |
| `op` | `"/" \| "%" if b.to_real()? == 0.0` | Local state/value operations | Unsupported: division by zero | [255](../../crates/crysirror-krkr/src/script_plugins/perl.rs#L255) |
| `op` | `"/"` | Local state/value operations | Handled | [256](../../crates/crysirror-krkr/src/script_plugins/perl.rs#L256) |
| `op` | `"%"` | Local state/value operations | Handled | [257](../../crates/crysirror-krkr/src/script_plugins/perl.rs#L257) |
| `op` | `_` | Local state/value operations | Unsupported: unknown operator | [258](../../crates/crysirror-krkr/src/script_plugins/perl.rs#L258) |

### script_plugins/perl.rs / Script<'a>::expr

```rust
fn expr(&mut self, prec: u8, depth: u8) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under self.peek()=s if s.starts_with('$')` | `!key.starts_with('$') && self.take("(")` | Vec::new, self.take, self.expr, self.expect, self.rt.global_handle | Handled | [204](../../crates/crysirror-krkr/src/script_plugins/perl.rs#L204) |
| `op` | `"+" \| "-" \| "."` | Local state/value operations | Handled | [231](../../crates/crysirror-krkr/src/script_plugins/perl.rs#L231) |
| `op` | `"*" \| "/" \| "%"` | Local state/value operations | Handled | [232](../../crates/crysirror-krkr/src/script_plugins/perl.rs#L232) |
| `op` | `_` | Local state/value operations | Handled | [233](../../crates/crysirror-krkr/src/script_plugins/perl.rs#L233) |

### script_plugins/perl.rs / Script<'a>::set

```rust
fn set(&mut self, name: &str, v: V) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name.len() > 256` | Local state/value operations | Unsupported: variable name limit | [137](../../crates/crysirror-krkr/src/script_plugins/perl.rs#L137) |
| `condition` | `map.len() >= 1024 && !map.contains_key(name)` | Local state/value operations | Unsupported: variable limit | [140](../../crates/crysirror-krkr/src/script_plugins/perl.rs#L140) |

### script_plugins/perl.rs / Script<'a>::statement

```rust
fn statement(&mut self) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!( op, "=" \| "+=" \| "-=" \| "*=" \| "/=" \| "%=" \| ".=" \| "++" \| "--" )` | self.next, self.get, V::Integer, self.expr, self.apply | Handled | [277](../../crates/crysirror-krkr/src/script_plugins/perl.rs#L277) |
| `condition` | `matches!( op, "=" \| "+=" \| "-=" \| "*=" \| "/=" \| "%=" \| ".=" \| "++" \| "--" )` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [277](../../crates/crysirror-krkr/src/script_plugins/perl.rs#L277) |
| `condition` | `matches!(op, "++" \| "--")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [282](../../crates/crysirror-krkr/src/script_plugins/perl.rs#L282) |
| `condition` | `op == "="` | Local state/value operations | Handled | [283](../../crates/crysirror-krkr/src/script_plugins/perl.rs#L283) |
| `condition` | `op == "="` | Local state/value operations | Handled | [289](../../crates/crysirror-krkr/src/script_plugins/perl.rs#L289) |

### script_plugins/perl.rs / Script<'a>::string

```rust
fn string(&mut self, token: &str) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under c='$' if double` | `key.len() == 1` | Local state/value operations | Unsupported: expected scalar name | [91](../../crates/crysirror-krkr/src/script_plugins/perl.rs#L91) |

### script_plugins/ruby.rs / run

```rust
fn run(rt: &mut Rt, source: &str) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `code.len() > (8 * 1024 * 1024usize).saturating_sub(state.bytecode)` | Local state/value operations | Unsupported: compiled script budget exceeded | [104](../../crates/crysirror-krkr/src/script_plugins/ruby.rs#L104) |

### script_plugins/sq_classes.rs / dispatch

```rust
fn dispatch(rt: &mut Rt, ticket: u32, args: Vec<Export>) -> Result<Argument<'static>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `ticket == id && op == "tjsIsValid"` | Argument::Owned, Value::Bool | Handled | [62](../../crates/crysirror-krkr/src/script_plugins/sq_classes.rs#L62) |
| `condition; under op="set" \| "tjsOverride"` | `op == "tjsOverride"` | Local state/value operations | Handled | [126](../../crates/crysirror-krkr/src/script_plugins/sq_classes.rs#L126) |
| `op` | `"get"` | V::Closure, Closure::new | Handled | [106](../../crates/crysirror-krkr/src/script_plugins/sq_classes.rs#L106) |
| `op` | `"set" \| "tjsOverride"` | Local state/value operations | Handled | [121](../../crates/crysirror-krkr/src/script_plugins/sq_classes.rs#L121) |
| `op` | `_` | Local state/value operations | Unsupported: invalid TJS member operation | [134](../../crates/crysirror-krkr/src/script_plugins/sq_classes.rs#L134) |

### script_plugins/sq_data.rs / install

```rust
fn install(rt: &mut Rt, h: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `key.is_empty() \|\| matches!( key.as_str(), "__host" \| "suspend" \| "wait" \| "notify" \| "Object" \| "getroottable" )` | Local state/value operations | Unsupported: reserved Squirrel binding | [75](../../crates/crysirror-krkr/src/script_plugins/sq_data.rs#L75) |
| `condition` | `op == "registerSQ"` | Callable::Source, V::String | Handled | [85](../../crates/crysirror-krkr/src/script_plugins/sq_data.rs#L85) |

### script_plugins/threads.rs / fork

```rust
fn fork(rt: &mut Rt, source: Callable<'_>, a: &[V]) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"getCurrentTick"` | Local state/value operations | Handled | [205](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L205) |
| `name` | `"getStatus"` | V::Integer | Handled | [206](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L206) |
| `name` | `"getExitCode"` | Local state/value operations | Handled | [220](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L220) |
| `name` | `_` | Local state/value operations | Handled | [221](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L221) |
| `condition` | `name == "wait"` | Local state/value operations | Handled | [223](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L223) |
| `condition` | `name == "exit"` | V::Integer | Handled | [232](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L232) |
| `name` | `"stop"` | Local state/value operations | Handled | [245](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L245) |
| `name` | `"run"` | Local state/value operations | Handled | [246](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L246) |
| `name` | `"cancelWait"` | Local state/value operations | Handled | [247](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L247) |
| `name` | `"wait"` | Local state/value operations | Handled | [248](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L248) |
| `name` | `_` | Local state/value operations | Handled | [255](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L255) |

### script_plugins/threads.rs / Job::wait

```rust
fn wait(&mut self, args: &[Value], live: &[i64]) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(key) = v.get("__krkr_object").and_then(Value::as_i64)` | self.objects.push | Handled | [57](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L57) |

### script_plugins/threads.rs / State::drain_notifications

```rust
fn drain_notifications(&mut self, exclude: Option<i64>) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(key) = event["key"].as_i64()` | self.notify_object | Handled | [117](../../crates/crysirror-krkr/src/script_plugins/threads.rs#L117) |

### script_plugins/vbs.rs / binary

```rust
fn binary(op: &str, a: V, b: V) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `"&"` | V::String | Handled | [57](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L57) |
| `op` | `"+" if matches!((&a, &b), (V::String(_), V::String(_)))` | Local state/value operations | Handled | [66](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L66) |
| `op` | `"+"` | Local state/value operations | Handled | [67](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L67) |
| `op` | `"-"` | Local state/value operations | Handled | [68](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L68) |
| `op` | `"*"` | Local state/value operations | Handled | [69](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L69) |
| `op` | `"/" if b.to_real()? == 0.` | Local state/value operations | Unsupported: division by zero | [70](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L70) |
| `op` | `"/"` | Local state/value operations | Handled | [71](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L71) |
| `op` | `"\\"` | Local state/value operations | Handled | [72](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L72) |
| `op` | `"mod"` | Local state/value operations | Handled | [73](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L73) |
| `op` | `"^"` | V::Real | Handled | [74](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L74) |
| `op` | `"and"` | Local state/value operations | Handled | [75](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L75) |
| `op` | `"or"` | Local state/value operations | Handled | [76](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L76) |
| `op` | `"xor"` | Local state/value operations | Handled | [77](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L77) |
| `op` | `"eqv"` | Local state/value operations | Handled | [78](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L78) |
| `op` | `"imp"` | Local state/value operations | Handled | [79](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L79) |
| `op` | `"="` | Local state/value operations | Handled | [80](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L80) |
| `op` | `"is"` | Local state/value operations | Handled | [81](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L81) |
| `op` | `"<>"` | Local state/value operations | Handled | [82](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L82) |
| `op` | `"<"` | Local state/value operations | Handled | [83](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L83) |
| `op` | `">"` | Local state/value operations | Handled | [84](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L84) |
| `op` | `"<="` | Local state/value operations | Handled | [85](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L85) |
| `op` | `">="` | Local state/value operations | Handled | [86](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L86) |
| `op` | `_` | Local state/value operations | Unsupported: unknown operator {op} | [87](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L87) |

### script_plugins/vbs.rs / Vm<'_>::assign

```rust
fn assign(&mut self, e: &Expr, v: V, object: bool) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.rt.has_object_member(owner, "__ole_entries") \|\| self.class(owner).is_some_and(\|c\| { c.setters.contains_key(&name) \|\| c.object_setters.contains_key(&name) })` | Local state/value operations | Handled | [229](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L229) |

### script_plugins/vbs.rs / Vm<'_>::expr

```rust
fn expr(&mut self, e: &Expr) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op.to_string().to_lowercase().as_str(); under &e.node=PrefixOp { op, expr }` | `"-"` | Local state/value operations | Handled | [375](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L375) |
| `op.to_string().to_lowercase().as_str(); under &e.node=PrefixOp { op, expr }` | `"+"` | Local state/value operations | Handled | [376](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L376) |
| `op.to_string().to_lowercase().as_str(); under &e.node=PrefixOp { op, expr }` | `"not"` | Local state/value operations | Handled | [377](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L377) |
| `op.to_string().to_lowercase().as_str(); under &e.node=PrefixOp { op, expr }` | `_` | Local state/value operations | Unsupported: Unconditional rejection | [378](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L378) |

### script_plugins/vbs.rs / Vm<'_>::new_instance

```rust
fn new_instance(&mut self, name: &str) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(p) = class.methods.get("class_initialize")` | self.invoke | Handled | [143](../../crates/crysirror-krkr/src/script_plugins/vbs.rs#L143) |

### script_plugins/vbs/intrinsics.rs / builtin

```rust
fn builtin(rt: &mut Rt, k: &str, a: Vec<V>) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under k="replace" \| "split"` | `output.len() + prefix.len() + sub.len() > 16 << 20` | Local state/value operations | Unsupported: string too long | [205](../../crates/crysirror-krkr/src/script_plugins/vbs/intrinsics.rs#L205) |

### script_plugins/vbs/intrinsics.rs / record

```rust
fn record(rt: &mut Rt, global: H, e: TjsError) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `desc.contains("duplicate key")` | Local state/value operations | Handled | [56](../../crates/crysirror-krkr/src/script_plugins/vbs/intrinsics.rs#L56) |

### sound.rs / drive

```rust
fn drive(rt: &mut Rt, h: &mut dyn HostServices, client: ClientId) -> anyhow::Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under op=Op::Play(object) \| Op::Replace(object)` | `matches!(op, Op::Replace(_))` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [823](../../crates/crysirror-krkr/src/sound.rs#L823) |

### sound.rs / install

```rust
fn install(rt: &mut Rt) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `b.opening && !matches!(name, "status" \| "volume" \| "volume2" \| "pan" \| "paused" \| "looping" \| "labels")` | Local state/value operations | Unsupported: WaveSoundBuffer.{name} while an open from a native callback is preparing / synchronous audio metadata inside non-resumable callbacks | [468](../../crates/crysirror-krkr/src/sound.rs#L468) |
| `condition` | `matches!(name, "status" \| "volume" \| "volume2" \| "pan" \| "paused" \| "looping" \| "labels")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [468](../../crates/crysirror-krkr/src/sound.rs#L468) |
| `name` | `"status"` | Variant::String | Handled | [475](../../crates/crysirror-krkr/src/sound.rs#L475) |
| `name` | `"volume"` | Variant::Integer | Handled | [476](../../crates/crysirror-krkr/src/sound.rs#L476) |
| `name` | `"volume2"` | Variant::Integer | Handled | [477](../../crates/crysirror-krkr/src/sound.rs#L477) |
| `name` | `"pan"` | Variant::Integer | Handled | [478](../../crates/crysirror-krkr/src/sound.rs#L478) |
| `name` | `"paused"` | Variant::Integer | Handled | [479](../../crates/crysirror-krkr/src/sound.rs#L479) |
| `name` | `"looping"` | Variant::Integer | Handled | [480](../../crates/crysirror-krkr/src/sound.rs#L480) |
| `name` | `"samplePosition"` | Variant::Integer | Handled | [481](../../crates/crysirror-krkr/src/sound.rs#L481) |
| `name` | `"position"` | Variant::Integer | Handled | [482](../../crates/crysirror-krkr/src/sound.rs#L482) |
| `name` | `"totalSamples"` | Variant::Integer | Handled | [487](../../crates/crysirror-krkr/src/sound.rs#L487) |
| `name` | `"totalTime"` | Variant::Integer | Handled | [490](../../crates/crysirror-krkr/src/sound.rs#L490) |
| `name` | `"frequency"` | Variant::Integer | Handled | [493](../../crates/crysirror-krkr/src/sound.rs#L493) |
| `name` | `"labels"` | Variant::Integer, Variant::Object | Handled | [497](../../crates/crysirror-krkr/src/sound.rs#L497) |
| `name` | `_` | Local state/value operations | Handled | [506](../../crates/crysirror-krkr/src/sound.rs#L506) |
| `condition; under name="volume" \| "volume2"` | `name == "volume"` | Local state/value operations | Handled | [514](../../crates/crysirror-krkr/src/sound.rs#L514) |
| `condition; under name="position" \| "samplePosition"` | `name == "position"` | Local state/value operations | Handled | [570](../../crates/crysirror-krkr/src/sound.rs#L570) |
| `name` | `"volume" \| "volume2"` | Local state/value operations | Handled | [512](../../crates/crysirror-krkr/src/sound.rs#L512) |
| `name` | `"pan"` | Local state/value operations | Handled | [529](../../crates/crysirror-krkr/src/sound.rs#L529) |
| `name` | `"paused"` | Local state/value operations | Handled | [542](../../crates/crysirror-krkr/src/sound.rs#L542) |
| `name` | `"looping"` | Local state/value operations | Handled | [555](../../crates/crysirror-krkr/src/sound.rs#L555) |
| `name` | `"position" \| "samplePosition"` | u64::try_from | Handled | [568](../../crates/crysirror-krkr/src/sound.rs#L568) |
| `name` | `"frequency"` | Local state/value operations | Handled | [586](../../crates/crysirror-krkr/src/sound.rs#L586) |
| `name` | `_` | Local state/value operations | Handled: read-only sound property | [596](../../crates/crysirror-krkr/src/sound.rs#L596) |

### sound.rs / observations

```rust
fn observations(
    rt: &mut Rt,
    h: &mut dyn HostServices,
    client: ClientId,
) -> anyhow::Result<Vec<(usize, &'static str)>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `b.status == "play" && !b.opening && crate::wf_plugins::chain(rt, ObjectHandle(id))? != b.filtered` | Op::Replace | Handled | [939](../../crates/crysirror-krkr/src/sound.rs#L939) |

### sound.rs / Sounds::invalidate

```rust
fn invalidate(&mut self, object: usize) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(op, Op::Release(id) if *id == object)` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [135](../../crates/crysirror-krkr/src/sound.rs#L135) |

### sqlite_plugin.rs / construct

```rust
fn construct(rt: &mut Rt, t: Option<H>, a: Vec<V>) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"lastInsertRowId"` | V::Integer | Handled | [380](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L380) |
| `name` | `"errorCode"` | V::Integer | Handled | [381](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L381) |
| `name` | `_` | V::String | Handled | [382](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L382) |
| `condition` | `!name.starts_with("exec")` | Local state/value operations | Handled | [391](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L391) |

### sqlite_plugin.rs / construct_statement

```rust
fn construct_statement(rt: &mut Rt, t: Option<H>, a: Vec<V>) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"sql"` | V::String | Handled | [492](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L492) |
| `name` | `"count"` | V::Integer | Handled | [493](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L493) |
| `name` | `_` | V::Integer | Handled | [494](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L494) |
| `condition; under name="exec" \| "step" / result?=Err(rc)` | `name == "exec"` | Local state/value operations | Handled | [553](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L553) |
| `condition; under name="exec" \| "step"` | `name == "exec"` | Local state/value operations | Handled | [566](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L566) |
| `condition; under name=_` | `name == "get" && a.is_empty()` | V::Object | Handled | [574](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L574) |
| `name; under name=_` | `"isNull"` | V::Integer, i64::from | Handled | [581](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L581) |
| `name; under name=_` | `"getName"` | V::String | Handled | [582](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L582) |
| `name; under name=_` | `"getType"` | V::Integer | Handled | [583](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L583) |
| `name; under name=_` | `_ if matches!(v, V::Void)` | Local state/value operations | Handled | [590](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L590) |
| `name; under name=_` | `_` | Local state/value operations | Handled | [591](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L591) |
| `name` | `"close"` | Local state/value operations | Handled | [511](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L511) |
| `name` | `"open"` | V::Integer | Handled | [515](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L515) |
| `name` | `"reset"` | V::Integer | Handled | [525](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L525) |
| `name` | `"bindAt"` | V::Integer | Handled | [529](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L529) |
| `name` | `"bind"` | V::Integer | Handled | [533](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L533) |
| `name` | `"exec" \| "step"` | V::Integer, i64::from | Handled | [544](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L544) |
| `name` | `_` | V::Object, V::Integer, i64::from, V::String | Handled | [572](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L572) |

### sqlite_plugin.rs / Statement::bind

```rust
fn bind(&mut self, rt: &Rt, arg: Option<&V>) -> i64
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.bind_at(&v, Some(&V::String(key))) != 0` | Local state/value operations | Handled | [148](../../crates/crysirror-krkr/src/sqlite_plugin.rs#L148) |

### sqlite_plugin/worker.rs / install

```rust
fn install(rt: &mut Rt) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name == "selectResult"` | Local state/value operations | Handled | [229](../../crates/crysirror-krkr/src/sqlite_plugin/worker.rs#L229) |
| `condition` | `name == "abort"` | Local state/value operations | Handled | [245](../../crates/crysirror-krkr/src/sqlite_plugin/worker.rs#L245) |

### sqlite_plugin/worker.rs / Workers::invalidate

```rust
fn invalidate(&mut self, id: usize) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `key == id \|\| j.owner.0 == id` | Local state/value operations | Handled | [41](../../crates/crysirror-krkr/src/sqlite_plugin/worker.rs#L41) |

### storage.rs / Storage::full_uri

```rust
fn full_uri(&self, name: &str) -> Result<String>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name.as_bytes().get(1) == Some(&b':')` | self.media.as_ref, self.root.is_empty | Partial: drive-relative native paths unsupported | [274](../../crates/crysirror-krkr/src/storage.rs#L274) |
| `condition` | `name.starts_with("file://./")` | Local state/value operations | Handled | [302](../../crates/crysirror-krkr/src/storage.rs#L302) |

### storage_plugins.rs / install_save_struct

```rust
fn install_save_struct(rt: &mut Rt) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `class_name == "Scripts" && method == "saveStruct2"` | Local state/value operations | Handled | [75](../../crates/crysirror-krkr/src/storage_plugins.rs#L75) |

### storage_plugins.rs / install_temporaries

```rust
fn install_temporaries(rt: &mut Rt, storages: crysirror_tjs2::runtime::ObjectHandle) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!(0..=MAX as i64).contains(&n) \|\| !storage.save_exists(&name)` | Variant::Integer | Handled | [322](../../crates/crysirror-krkr/src/storage_plugins.rs#L322) |

### storage_plugins/expression.rs / Writer::value

```rust
fn value(&mut self, rt: &Rt, value: &Variant, depth: usize) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.flags & HIDDEN == 0 && is_hidden_member(rt, h, &key)` | Local state/value operations | Handled | [78](../../crates/crysirror-krkr/src/storage_plugins/expression.rs#L78) |

### storage_plugins/fstat.rs / install

```rust
fn install(rt: &mut Rt, storages: ObjectHandle) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op == "resetFileAttributes"` | Local state/value operations | Handled | [130](../../crates/crysirror-krkr/src/storage_plugins/fstat.rs#L130) |

### system_ex.rs / shell_registry

```rust
fn shell_registry(rt: &mut Rt, op: &str, args: &[Variant]) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `"regread"` | Local state/value operations | Handled | [401](../../crates/crysirror-krkr/src/system_ex.rs#L401) |
| `op` | `"regwrite"` | RegValue::Dword, RegValue::Text | Handled | [405](../../crates/crysirror-krkr/src/system_ex.rs#L405) |
| `op` | `"regdelete"` | Local state/value operations | Handled | [415](../../crates/crysirror-krkr/src/system_ex.rs#L415) |
| `op` | `_` | Local state/value operations | Unsupported: Unconditional rejection | [430](../../crates/crysirror-krkr/src/system_ex.rs#L430) |

### text_render_plugin.rs / install

```rust
fn install(rt: &mut Rt) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"fontScale"` | Local state/value operations | Handled | [360](../../crates/crysirror-krkr/src/text_render_plugin.rs#L360) |
| `name` | `"timeScale"` | Local state/value operations | Handled | [361](../../crates/crysirror-krkr/src/text_render_plugin.rs#L361) |
| `name` | `_` | Variant::Integer | Handled | [362](../../crates/crysirror-krkr/src/text_render_plugin.rs#L362) |
| `name` | `"fontScale"` | markup::finite | Handled | [370](../../crates/crysirror-krkr/src/text_render_plugin.rs#L370) |
| `name` | `"timeScale"` | markup::finite | Handled | [371](../../crates/crysirror-krkr/src/text_render_plugin.rs#L371) |
| `name` | `_` | Local state/value operations | Handled | [372](../../crates/crysirror-krkr/src/text_render_plugin.rs#L372) |

### text_render_plugin.rs / output

```rust
fn output(rt: &mut Rt, t: Option<ObjectHandle>, name: &str) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"renderText"` | Local state/value operations | Handled | [190](../../crates/crysirror-krkr/src/text_render_plugin.rs#L190) |
| `name` | `"renderCount"` | Variant::Integer | Handled | [191](../../crates/crysirror-krkr/src/text_render_plugin.rs#L191) |
| `name` | `"renderLines"` | Variant::Integer | Handled | [192](../../crates/crysirror-krkr/src/text_render_plugin.rs#L192) |
| `name` | `"renderDelay"` | Local state/value operations | Handled | [193](../../crates/crysirror-krkr/src/text_render_plugin.rs#L193) |
| `name` | `"renderOver"` | Variant::Integer | Handled | [194](../../crates/crysirror-krkr/src/text_render_plugin.rs#L194) |
| `name` | `"renderLeft"` | Local state/value operations | Handled | [195](../../crates/crysirror-krkr/src/text_render_plugin.rs#L195) |
| `name` | `"renderRight"` | Local state/value operations | Handled | [196](../../crates/crysirror-krkr/src/text_render_plugin.rs#L196) |
| `name` | `"renderTop"` | Local state/value operations | Handled | [197](../../crates/crysirror-krkr/src/text_render_plugin.rs#L197) |
| `name` | `"renderBottom"` | Local state/value operations | Handled | [198](../../crates/crysirror-krkr/src/text_render_plugin.rs#L198) |
| `name` | `"maxScrollOffset"` | Local state/value operations | Handled | [199](../../crates/crysirror-krkr/src/text_render_plugin.rs#L199) |
| `name` | `_` | Variant::Integer | Handled | [200](../../crates/crysirror-krkr/src/text_render_plugin.rs#L200) |

### tft_save.rs / glyph

```rust
fn glyph(rt: &mut Rt, t: Option<H>, a: Vec<V>, name: &str) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name != "setGlyphInfo" && !cell.coverage.is_empty()` | crate::psbfile_plugin::defer_rgba | Handled | [202](../../crates/crysirror-krkr/src/tft_save.rs#L202) |
| `condition` | `name == "renderGlyph"` | V::Integer | Handled | [210](../../crates/crysirror-krkr/src/tft_save.rs#L210) |

### transitions.rs / begin

```rust
fn begin(rt: &mut Rt, t: Option<ObjectHandle>, args: Vec<Variant>) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!matches!(name.as_str(), "crossfade" \| "universal" \| "scroll") && !kaicho && !glitch && !zoom && !scanline` | Local state/value operations | Unsupported: transition {name} / an engine transition implementation | [71](../../crates/crysirror-krkr/src/transitions.rs#L71) |
| `condition` | `name == "universal"` | TjsError::runtime | Handled | [166](../../crates/crysirror-krkr/src/transitions.rs#L166) |
| `condition` | `kaicho \|\| zoom \|\| scanline \|\| name == "scroll"` | Local state/value operations | Handled | [198](../../crates/crysirror-krkr/src/transitions.rs#L198) |

### transitions.rs / exchange_tree

```rust
fn exchange_tree(rt:&mut Rt,a:ObjectHandle,b:ObjectHandle,keep:bool) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `id==a.0` | Local state/value operations | Handled | [469](../../crates/crysirror-krkr/src/transitions.rs#L469) |
| `condition` | `id==b.0` | Local state/value operations | Handled | [469](../../crates/crysirror-krkr/src/transitions.rs#L469) |
| `condition` | `next[&replaced].0==Some(id)` | Local state/value operations | Handled | [507](../../crates/crysirror-krkr/src/transitions.rs#L507) |
| `condition` | `next[&child].0==Some(id)` | Local state/value operations | Handled | [507](../../crates/crysirror-krkr/src/transitions.rs#L507) |
| `condition` | `next[&child].0==Some(id)&&!children.contains(&child)` | Local state/value operations | Handled | [510](../../crates/crysirror-krkr/src/transitions.rs#L510) |

### transitions.rs / scanline_program

```rust
fn scanline_program(
    rt: &mut Rt,
    name: &str,
    options: ObjectHandle,
    dest: ObjectHandle,
    with_children: bool,
) -> Result<crysirror_scene::layer::ScanlineProgram>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `layer.kind; under name="wave"` | `2` | Local state/value operations | Handled | [343](../../crates/crysirror-krkr/src/transitions.rs#L343) |
| `layer.kind; under name="wave"` | `12` | Local state/value operations | Handled | [344](../../crates/crysirror-krkr/src/transitions.rs#L344) |
| `layer.kind; under name="wave"` | `_` | Local state/value operations | Handled | [345](../../crates/crysirror-krkr/src/transitions.rs#L345) |
| `name` | `"wave"` | Local state/value operations | Handled | [336](../../crates/crysirror-krkr/src/transitions.rs#L336) |
| `name` | `"mosaic"` | Local state/value operations | Handled | [348](../../crates/crysirror-krkr/src/transitions.rs#L348) |
| `name` | `"turn"` | Local state/value operations | Handled | [349](../../crates/crysirror-krkr/src/transitions.rs#L349) |
| `name` | `"rotatezoom" \| "rotatevanish"` | Local state/value operations | Handled | [350](../../crates/crysirror-krkr/src/transitions.rs#L350) |
| `name` | `"rotateswap"` | Local state/value operations | Handled | [362](../../crates/crysirror-krkr/src/transitions.rs#L362) |
| `name` | `"ripple"` | Local state/value operations | Handled | [363](../../crates/crysirror-krkr/src/transitions.rs#L363) |
| `name` | `"scanline"` | Local state/value operations | Handled | [370](../../crates/crysirror-krkr/src/transitions.rs#L370) |
| `name` | `"rgbfade"` | Local state/value operations | Handled | [371](../../crates/crysirror-krkr/src/transitions.rs#L371) |
| `name` | `"spin"` | Local state/value operations | Handled | [378](../../crates/crysirror-krkr/src/transitions.rs#L378) |
| `name` | `_` | Local state/value operations | Handled | [379](../../crates/crysirror-krkr/src/transitions.rs#L379) |

### transitions.rs / scanline_provider

```rust
fn scanline_provider(rt: &Rt, name: &str) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"wave" \| "mosaic" \| "turn" \| "rotatezoom" \| "rotatevanish" \| "rotateswap" \| "ripple"` | Local state/value operations | Handled | [299](../../crates/crysirror-krkr/src/transitions.rs#L299) |
| `name` | `"scanline" \| "rgbfade" \| "spin"` | Local state/value operations | Handled | [300](../../crates/crysirror-krkr/src/transitions.rs#L300) |
| `name` | `_` | Local state/value operations | Return only: Boolean/optional result interpreted by the caller | [301](../../crates/crysirror-krkr/src/transitions.rs#L301) |

### varfile_plugin.rs / parts

```rust
fn parts(name: &str) -> Result<Vec<&str>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name.len() > 4096 \|\| name.contains('\0') \|\| !is_uri(name)` | Local state/value operations | Unsupported: invalid URI | [21](../../crates/crysirror-krkr/src/varfile_plugin.rs#L21) |

### varfile_plugin.rs / request

```rust
fn request(rt: &mut Rt, request: StorageRequest) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under request.action=StorageAction::ReadBinary` | `!matches!(request.mode.as_str(), "" \| "b")` | Local state/value operations | Unsupported: offset/read stream modes are not mapped | [121](../../crates/crysirror-krkr/src/varfile_plugin.rs#L121) |
| `condition; under request.action=StorageAction::WriteBinary(bytes)` | `!matches!(request.mode.as_str(), "" \| "b")` | Local state/value operations | Unsupported: offset/append stream modes are not mapped | [136](../../crates/crysirror-krkr/src/varfile_plugin.rs#L136) |

### video.rs / drive

```rust
fn drive(rt: &mut Rt, host: &mut dyn HostServices, client: ClientId) -> anyhow::Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `host.media_request(client, MediaRequest::Stop { id: media }); under request=Request::Stop(id)` | `Ok(_) \| Err(crysirror_core::Error::NotFound)` | Local state/value operations | Empty handler: Original no-op status not established | [690](../../crates/crysirror-krkr/src/video.rs#L690) |
| `host.media_request(client, MediaRequest::Stop { id: media }); under request=Request::Stop(id)` | `Err(e) if e.to_string().contains("media handle not found")` | Local state/value operations | Empty handler: Original no-op status not established | [691](../../crates/crysirror-krkr/src/video.rs#L691) |
| `host.media_request(client, MediaRequest::Stop { id: media }); under request=Request::Stop(id)` | `Err(e)` | Local state/value operations | Unsupported: Unconditional rejection | [692](../../crates/crysirror-krkr/src/video.rs#L692) |

### video.rs / present

```rust
fn present(rt: &mut Rt, h: ObjectHandle) -> anyhow::Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `mode == 1` | Local state/value operations | Handled | [549](../../crates/crysirror-krkr/src/video.rs#L549) |

### visual_plugins/clip.rs / call

```rust
fn call(rt: &mut Rt, h: H, a: Vec<V>, op: &str) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op == "setSeed"` | V::Integer | Handled | [60](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L60) |
| `condition; under op="load" \| "loadOctet"` | `op == "load"` | V::String, V::Integer | Handled | [76](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L76) |
| `op` | `"clearData"` | V::String, String::new | Handled | [69](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L69) |
| `op` | `"load" \| "loadOctet"` | V::String, V::Integer, Document::parse, Box::new | Handled | [74](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L74) |
| `op` | `_` | Local state/value operations | Handled | [101](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L101) |
| `condition` | `matches!( op, "setPixels" \| "addLayer" \| "deleteLayer" \| "dropThumbnail" \| "resizeCanvas" )` | Change::Pixels, crate::province_ex::pixels, Change::Delete, Change::DropThumbnail, Change::Resize | Handled | [110](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L110) |
| `condition` | `matches!( op, "setPixels" \| "addLayer" \| "deleteLayer" \| "dropThumbnail" \| "resizeCanvas" )` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [110](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L110) |
| `op` | `"setPixels"` | Change::Pixels, crate::province_ex::pixels | Handled | [121](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L121) |
| `op` | `"addLayer"` | crate::province_ex::pixels | Handled | [125](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L125) |
| `op` | `"deleteLayer"` | Change::Delete | Handled | [135](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L135) |
| `op` | `"dropThumbnail"` | Change::DropThumbnail | Handled | [136](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L136) |
| `op` | `_` | Change::Resize | Handled | [137](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L137) |
| `condition` | `op == "save"` | crysirror_image::encode_png_pixels, Box::new, crate::binary_stream::commit, V::Integer | Handled | [178](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L178) |
| `condition` | `op == "setCanvasPreview"` | crate::province_ex::pixels, V::Integer | Handled | [200](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L200) |
| `condition` | `op == "setLayerAttr"` | i64::from, V::Integer | Partial: unsupported or excessive CLIP edits | [210](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L210) |
| `condition` | `k == "name"` | Local state/value operations | Handled | [229](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L229) |
| `condition` | `op == "getRoots"` | Local state/value operations | Handled | [254](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L254) |
| `condition` | `op == "getPreviewPNG"` | Local state/value operations | Handled | [257](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L257) |
| `condition` | `op == "getLayerIndexById"` | V::Integer | Handled | [260](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L260) |
| `condition` | `matches!( op, "getLayerData" \| "getLayerDataRaw" \| "getLayerDataMask" \| "getLayerRegion" \| "getBlend" )` | i32::try_from, u8::try_from, String::new, Box::new, crate::psbfile_plugin::defer_rgba | Handled | [270](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L270) |
| `condition` | `matches!( op, "getLayerData" \| "getLayerDataRaw" \| "getLayerDataMask" \| "getLayerRegion" \| "getBlend" )` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [270](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L270) |
| `op` | `"getLayerDataRaw"` | Local state/value operations | Handled | [278](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L278) |
| `op` | `"getLayerDataMask"` | Local state/value operations | Handled | [279](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L279) |
| `op` | `_` | Local state/value operations | Handled | [280](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L280) |
| `condition` | `op == "getLayerRegion"` | i32::try_from, u8::try_from | Handled | [282](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L282) |
| `condition` | `op == "getBlend"` | String::new | Handled | [290](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L290) |
| `op` | `"getLayerName"` | V::String | Handled | [336](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L336) |
| `op` | `"getChildren"` | Local state/value operations | Handled | [337](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L337) |
| `op` | `"getLayerAttribute"` | V::Integer | Handled | [338](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L338) |
| `op` | `"getLayerInfo"` | V::String, V::Integer | Handled | [360](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L360) |
| `op` | `_` | Local state/value operations | Unsupported: unsupported CLIP operation | [400](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L400) |

### visual_plugins/clip.rs / list

```rust
fn list(rt: &Rt, uri: &str) -> Result<Vec<String>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `key == "id/"` | Local state/value operations | Handled | [657](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L657) |

### visual_plugins/clip.rs / lookup

```rust
fn lookup(d: &Document, key: &str) -> Option<usize>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `dir == "id"` | Local state/value operations | Handled | [626](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L626) |

### visual_plugins/clip.rs / request

```rust
fn request(rt: &mut Rt, req: StorageRequest) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!matches!(req.action, StorageAction::ReadBinary) \|\| !matches!(req.mode.as_str(), "" \| "b")` | Local state/value operations | Unsupported: CLIP supports binary reads only | [677](../../crates/crysirror-krkr/src/visual_plugins/clip.rs#L677) |

### visual_plugins/efk.rs / control

```rust
fn control(rt: &mut Rt, h: H, a: &[V], op: &str) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op; under op="setCoord" \| "setZoom" \| "setRotate" \| "setRenderMatrix" \| "setRenderScale" \| "setAngleDeg" \| "setAngleRad" \| "setSpeed"` | `"setCoord"` | Local state/value operations | Handled | [332](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L332) |
| `op; under op="setCoord" \| "setZoom" \| "setRotate" \| "setRenderMatrix" \| "setRenderScale" \| "setAngleDeg" \| "setAngleRad" \| "setSpeed"` | `"setZoom"` | Local state/value operations | Handled | [333](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L333) |
| `op; under op="setCoord" \| "setZoom" \| "setRotate" \| "setRenderMatrix" \| "setRenderScale" \| "setAngleDeg" \| "setAngleRad" \| "setSpeed"` | `"setRotate"` | Local state/value operations | Handled | [334](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L334) |
| `op; under op="setCoord" \| "setZoom" \| "setRotate" \| "setRenderMatrix" \| "setRenderScale" \| "setAngleDeg" \| "setAngleRad" \| "setSpeed"` | `"setRenderMatrix"` | Local state/value operations | Handled | [335](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L335) |
| `op; under op="setCoord" \| "setZoom" \| "setRotate" \| "setRenderMatrix" \| "setRenderScale" \| "setAngleDeg" \| "setAngleRad" \| "setSpeed"` | `"setRenderScale"` | Local state/value operations | Handled | [336](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L336) |
| `op; under op="setCoord" \| "setZoom" \| "setRotate" \| "setRenderMatrix" \| "setRenderScale" \| "setAngleDeg" \| "setAngleRad" \| "setSpeed"` | `"setSpeed"` | Local state/value operations | Handled | [337](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L337) |
| `op; under op="setCoord" \| "setZoom" \| "setRotate" \| "setRenderMatrix" \| "setRenderScale" \| "setAngleDeg" \| "setAngleRad" \| "setSpeed"` | `_` | Local state/value operations | Handled | [338](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L338) |
| `condition; under op="setCoord" \| "setZoom" \| "setRotate" \| "setRenderMatrix" \| "setRenderScale" \| "setAngleDeg" \| "setAngleRad" \| "setSpeed"` | `op == "setAngleRad"` | Local state/value operations | Handled | [342](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L342) |
| `op; under op="getCoord" \| "getZoom" \| "getRotate" \| "getRenderMatrix"` | `"getCoord"` | Local state/value operations | Handled | [353](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L353) |
| `op; under op="getCoord" \| "getZoom" \| "getRotate" \| "getRenderMatrix"` | `"getZoom"` | Local state/value operations | Handled | [354](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L354) |
| `op; under op="getCoord" \| "getZoom" \| "getRotate" \| "getRenderMatrix"` | `"getRotate"` | Local state/value operations | Handled | [355](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L355) |
| `op; under op="getCoord" \| "getZoom" \| "getRotate" \| "getRenderMatrix"` | `_` | Local state/value operations | Handled | [356](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L356) |
| `op; under op="getAngleDeg" \| "getAngleRad" \| "getRenderScale" \| "getSpeed"` | `"getSpeed"` | Local state/value operations | Handled | [379](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L379) |
| `op; under op="getAngleDeg" \| "getAngleRad" \| "getRenderScale" \| "getSpeed"` | `"getRenderScale"` | Local state/value operations | Handled | [380](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L380) |
| `op; under op="getAngleDeg" \| "getAngleRad" \| "getRenderScale" \| "getSpeed"` | `_` | Local state/value operations | Handled | [381](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L381) |
| `condition; under op="getAngleDeg" \| "getAngleRad" \| "getRenderScale" \| "getSpeed"` | `op == "getAngleRad"` | Local state/value operations | Handled | [384](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L384) |
| `condition; under op=_` | `op == "render"` | Local state/value operations | Handled | [392](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L392) |
| `condition; under op=_` | `op == "progress"` | Local state/value operations | Handled | [395](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L395) |
| `op; under op=_` | `"stopRoot"` | Local state/value operations | Handled | [404](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L404) |
| `op; under op=_` | `"progress"` | Local state/value operations | Handled | [405](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L405) |
| `op; under op=_` | `"setTargetLocation"` | Local state/value operations | Handled | [415](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L415) |
| `op; under op=_` | `"setRandomSeed"` | Local state/value operations | Handled | [419](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L419) |
| `op; under op=_` | `"setDynamicInput"` | Local state/value operations | Handled | [420](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L420) |
| `op; under op=_` | `"getDynamicInput"` | V::Real | Handled | [421](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L421) |
| `op; under op=_` | `"sendTrigger"` | Local state/value operations | Handled | [422](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L422) |
| `op; under op=_` | `_` | Local state/value operations | Unsupported: unsupported effect method | [423](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L423) |
| `op` | `"load"` | Local state/value operations | Handled | [288](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L288) |
| `op` | `"clear"` | Local state/value operations | Handled | [289](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L289) |
| `op` | `"loadEffect"` | V::Object | Handled | [293](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L293) |
| `op` | `"play" \| "moveToFrame"` | Default::default | Handled | [308](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L308) |
| `op` | `"stop"` | Local state/value operations | Handled | [328](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L328) |
| `op` | `"setCoord" \| "setZoom" \| "setRotate" \| "setRenderMatrix" \| "setRenderScale" \| "setAngleDeg" \| "setAngleRad" \| "setSpeed"` | V::Real | Handled | [329](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L329) |
| `op` | `"getCoord" \| "getZoom" \| "getRotate" \| "getRenderMatrix"` | Local state/value operations | Handled | [351](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L351) |
| `op` | `"getAngleDeg" \| "getAngleRad" \| "getRenderScale" \| "getSpeed"` | V::Real | Handled | [374](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L374) |
| `op` | `_` | V::Real | Partial: unsupported effect method | [390](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L390) |

### visual_plugins/efk.rs / setup

```rust
fn setup(rt: &mut Rt, h: H, a: &[V]) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `op == "update"` | Local state/value operations | Handled | [446](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L446) |
| `op` | `"beginUpdate" if !d.updating` | Local state/value operations | Handled | [453](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L453) |
| `op` | `"endUpdate" if d.updating` | Local state/value operations | Handled | [457](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L457) |
| `op` | `"update" if !d.updating` | Local state/value operations | Handled | [462](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L462) |
| `op` | `"stopAll"` | Local state/value operations | Handled | [466](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L466) |
| `op` | `"setCapacity" if !d.updating && d.manager.handles().is_empty()` | Device::new | Handled | [467](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L467) |
| `op` | `_` | Local state/value operations | Unsupported: invalid device update sequence | [475](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L475) |

### visual_plugins/efk.rs / Effects::stop

```rust
fn stop(&mut self, h: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some((dev, id)) = self.playing.remove(&h.0) && let Some(d) = self.devices.get_mut(&dev)` | Local state/value operations | Handled | [57](../../crates/crysirror-krkr/src/visual_plugins/efk.rs#L57) |

### visual_plugins/live.rs / call

```rust
fn call(rt: &mut Rt, h: H, a: &[V], name: &str) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"clear"` | Local state/value operations | Handled | [595](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L595) |
| `name` | `"load"` | Files::open, Player::load | Handled | [599](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L599) |
| `name` | `"setExpression" \| "fixExpression"` | Local state/value operations | Handled | [610](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L610) |
| `name` | `"startMotion"` | Local state/value operations | Handled | [611](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L611) |
| `name` | `"loadModel"` | Local state/value operations | Handled | [612](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L612) |
| `name` | `"clone"` | Local state/value operations | Handled | [613](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L613) |
| `name` | `"render"` | MeshSnapshot::new, crate::gles::mesh | Handled | [629](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L629) |
| `name` | `_` | Local state/value operations | Handled | [647](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L647) |
| `name` | `"canSync" \| "isPlaying" \| "isMosaicModel"` | V::Integer | Handled | [651](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L651) |
| `name` | `n if n.ends_with("Count")` | V::Integer | Handled | [652](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L652) |
| `name` | `_` | Local state/value operations | Unsupported: no Live2D model | [653](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L653) |
| `condition; under name="addLipSyncId" \| "addEyeBlinkId"` | `name == "addLipSyncId"` | Local state/value operations | Handled | [822](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L822) |
| `name; under name="setBlinkingMode" \| "setBlinkingSettings" \| "setBlinkingInterval"` | `"setBlinkingMode"` | Local state/value operations | Handled | [846](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L846) |
| `name; under name="setBlinkingMode" \| "setBlinkingSettings" \| "setBlinkingInterval"` | `"setBlinkingInterval"` | Local state/value operations | Handled | [847](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L847) |
| `name; under name="setBlinkingMode" \| "setBlinkingSettings" \| "setBlinkingInterval"` | `_` | Local state/value operations | Handled | [848](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L848) |
| `name` | `"isMosaicModel"` | V::Integer, i64::from | Handled | [658](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L658) |
| `name` | `"setMosaicParam"` | Local state/value operations | Handled | [659](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L659) |
| `name` | `"setScale"` | Local state/value operations | Handled | [667](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L667) |
| `name` | `"getScale"` | V::Real | Handled | [671](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L671) |
| `name` | `"setMatrix"` | Local state/value operations | Handled | [672](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L672) |
| `name` | `"getExpressionCount"` | V::Integer | Handled | [678](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L678) |
| `name` | `"getExpressionName"` | V::String | Handled | [679](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L679) |
| `name` | `"getExpression"` | V::String | Handled | [682](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L682) |
| `name` | `"getMotionGroupCount"` | V::Integer | Handled | [683](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L683) |
| `name` | `"getMotionGroupName"` | V::String | Handled | [684](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L684) |
| `name` | `"getMotionCount"` | V::Integer | Handled | [685](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L685) |
| `name` | `"getMotionName"` | V::String | Handled | [695](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L695) |
| `name` | `"getMotionType"` | V::Integer | Handled | [699](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L699) |
| `name` | `"setMotionType"` | Local state/value operations | Handled | [700](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L700) |
| `name` | `"stopMotion"` | String::new | Handled | [707](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L707) |
| `name` | `"getCurrentMotions"` | V::String, V::Integer | Handled | [720](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L720) |
| `name` | `"isPlaying"` | V::Integer | Handled | [734](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L734) |
| `name` | `"getParameterCount"` | V::Integer | Handled | [742](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L742) |
| `name` | `"getPartCount"` | V::Integer | Handled | [743](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L743) |
| `name` | `"getParameterInfo" \| "getPartInfo"` | V::Real | Handled | [744](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L744) |
| `name` | `"getParameterValue"` | V::Real | Handled | [770](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L770) |
| `name` | `"getPartValue"` | V::Real | Handled | [771](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L771) |
| `name` | `"setParameterType"` | Local state/value operations | Handled | [772](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L772) |
| `name` | `"setDiffParameterValue"` | Local state/value operations | Handled | [782](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L782) |
| `name` | `"setParameterValue"` | Local state/value operations | Handled | [787](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L787) |
| `name` | `"setPartValue"` | Local state/value operations | Handled | [795](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L795) |
| `name` | `"progress"` | Local state/value operations | Handled | [803](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L803) |
| `name` | `"canSync"` | V::Integer | Handled | [807](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L807) |
| `name` | `"sync"` | Local state/value operations | Handled | [808](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L808) |
| `name` | `"setVoiceValue"` | Local state/value operations | Handled | [812](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L812) |
| `name` | `"setVoiceWeight"` | Local state/value operations | Handled | [816](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L816) |
| `name` | `"addLipSyncId" \| "addEyeBlinkId"` | EyeBlink::new | Handled | [820](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L820) |
| `name` | `"setBlinkingMode" \| "setBlinkingSettings" \| "setBlinkingInterval"` | EyeBlink::new | Handled | [840](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L840) |
| `name` | `"getEventCount"` | V::Integer | Handled | [856](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L856) |
| `name` | `"getEventName"` | V::String | Handled | [857](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L857) |
| `name` | `_` | Local state/value operations | Unsupported: unsupported Live2D operation | [858](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L858) |

### visual_plugins/live.rs / Player::start

```rust
fn start(&mut self, group: String, key: &str, options: Options) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `options.loop_flag >= 0 && let Kind::Curves(c) = &mut motion.kind` | Local state/value operations | Handled | [213](../../crates/crysirror-krkr/src/visual_plugins/live.rs#L213) |

### visual_plugins/livliv.rs / call

```rust
fn call(rt: &mut Rt, h: H, a: &[V], op: &str) -> Result<V>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op` | `"available"` | V::Integer | Handled | [390](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L390) |
| `op` | `"load"` | Files::open_root, Box::new, Arc::new, OnceLock::new, LivLiv::start | Handled | [391](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L391) |
| `op` | `"clear"` | V::String, String::new | Handled | [426](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L426) |
| `op` | `"clone"` | LivLiv::start | Handled | [432](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L432) |
| `op` | `"setMatrix"` | Local state/value operations | Handled | [455](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L455) |
| `op` | `"fit"` | TjsError::bad_param_count | Handled | [460](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L460) |
| `op` | `"render"` | V::Integer, crate::gpu_canvas::drawing, crate::gles::active, DrawList::default, Vec::new | Handled | [470](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L470) |
| `op` | `_` | Local state/value operations | Handled | [522](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L522) |
| `condition` | `matches!(op, "progress" \| "resetPhysics" \| "prepare" \| "restoreTextures")` | Local state/value operations | Handled | [526](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L526) |
| `condition` | `matches!(op, "progress" \| "resetPhysics" \| "prepare" \| "restoreTextures")` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [526](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L526) |
| `op` | `"getFrame"` | Local state/value operations | Handled | [531](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L531) |
| `op` | `"setMove"` | Local state/value operations | Handled | [535](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L535) |
| `op` | `"progress"` | Local state/value operations | Handled | [540](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L540) |
| `op` | `"prepare"` | Local state/value operations | Handled | [547](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L547) |
| `op` | `"restoreTextures"` | Local state/value operations | Empty handler: Original no-op status not established | [551](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L551) |
| `op` | `"resetPhysics"` | Local state/value operations | Handled | [552](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L552) |
| `op` | `"setParameter"` | Local state/value operations | Handled | [553](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L553) |
| `op` | `"getParameter"` | V::Real | Handled | [554](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L554) |
| `op` | `"getShownParameter"` | V::Real | Handled | [555](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L555) |
| `op` | `"setTuning"` | V::Integer | Handled | [556](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L556) |
| `op` | `"getTuning"` | V::Real | Handled | [560](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L560) |
| `op` | `"setExpression"` | String::new, V::Integer | Handled | [566](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L566) |
| `op` | `"act"` | V::Integer | Handled | [573](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L573) |
| `op` | `"blink"` | Local state/value operations | Handled | [577](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L577) |
| `op` | `"setToggle"` | V::Integer | Handled | [578](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L578) |
| `op` | `"setLayerVisible"` | Local state/value operations | Handled | [582](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L582) |
| `op` | `"setMouth"` | Local state/value operations | Handled | [590](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L590) |
| `op` | `"lookAt"` | Local state/value operations | Handled | [594](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L594) |
| `op` | `"lookAway"` | Local state/value operations | Handled | [595](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L595) |
| `op` | `"pointer"` | Local state/value operations | Handled | [596](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L596) |
| `op` | `"poke"` | V::Integer | Handled | [602](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L602) |
| `op` | `"touch"` | V::Integer | Handled | [610](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L610) |
| `op` | `"hitTest"` | Local state/value operations | Handled | [620](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L620) |
| `op` | `"getAnchor"` | V::Real | Handled | [624](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L624) |
| `op` | `_` | Local state/value operations | Unsupported: unknown LivLiv operation | [635](../../crates/crysirror-krkr/src/visual_plugins/livliv.rs#L635) |

### visual_plugins/three.rs / collect

```rust
fn collect(
    rt: &Rt,
    h: H,
    chain: &mut Vec<Transform>,
    scene: &mut Scene,
    materials: &mut Vec<Material>,
    remaining: &mut usize,
) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `kind.as_str(); under kind.as_str()="Mesh"` | `"MeshBasicMaterial" \| "MeshLambertMaterial"` | Local state/value operations | Handled | [277](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L277) |
| `kind.as_str(); under kind.as_str()="Mesh"` | `"MeshPhongMaterial"` | Local state/value operations | Handled | [278](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L278) |
| `kind.as_str(); under kind.as_str()="Mesh"` | `"MeshStandardMaterial"` | Local state/value operations | Handled | [282](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L282) |
| `kind.as_str(); under kind.as_str()="Mesh"` | `_` | Local state/value operations | Unsupported: unsupported Threepp material | [286](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L286) |
| `kind.as_str()` | `"Mesh"` | Shape::Box, Shape::Plane, crate::gles::snapshot | Partial: unsupported Threepp geometry / unsupported Threepp material | [256](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L256) |
| `kind.as_str()` | `"DirectionalLight" \| "AmbientLight"` | Local state/value operations | Handled | [307](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L307) |
| `kind.as_str()` | `"Scene" \| "Object3D" \| "Group"` | Local state/value operations | Handled | [312](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L312) |
| `kind.as_str()` | `_` | Local state/value operations | Unsupported: unsupported scene node | [313](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L313) |

### visual_plugins/three.rs / new_vec

```rust
fn new_vec(rt: &mut Rt, values: [f32; 3]) -> H
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under op="length" \| "lengthSq"` | `op == "length"` | Local state/value operations | Handled | [65](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L65) |
| `op; under op="setScalar" \| "multiplyScalar" \| "divideScalar"` | `"setScalar"` | Local state/value operations | Handled | [76](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L76) |
| `op; under op="setScalar" \| "multiplyScalar" \| "divideScalar"` | `"multiplyScalar"` | Local state/value operations | Handled | [77](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L77) |
| `op; under op="setScalar" \| "multiplyScalar" \| "divideScalar"` | `_` | Local state/value operations | Handled | [78](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L78) |
| `condition; under op=_ / op=_` | `op == "add"` | Local state/value operations | Handled | [102](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L102) |
| `op; under op=_` | `"copy"` | Local state/value operations | Handled | [84](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L84) |
| `op; under op=_` | `"equals"` | V::Integer | Handled | [85](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L85) |
| `op; under op=_` | `"dot"` | V::Real, f64::from | Handled | [86](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L86) |
| `op; under op=_` | `"cross"` | Local state/value operations | Handled | [87](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L87) |
| `op; under op=_` | `"lerp"` | Local state/value operations | Handled | [94](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L94) |
| `op; under op=_` | `_` | Local state/value operations | Handled | [100](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L100) |
| `op` | `"set"` | Local state/value operations | Handled | [63](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L63) |
| `op` | `"length" \| "lengthSq"` | V::Real | Handled | [64](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L64) |
| `op` | `"normalize"` | Local state/value operations | Handled | [67](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L67) |
| `op` | `"negate"` | Local state/value operations | Handled | [72](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L72) |
| `op` | `"setScalar" \| "multiplyScalar" \| "divideScalar"` | Local state/value operations | Handled | [73](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L73) |
| `op` | `_` | V::Integer, V::Real, f64::from | Handled | [81](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L81) |

### visual_plugins/three.rs / node

```rust
fn node(rt: &mut Rt, h: H) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `op; under op="setPosition" \| "setRotation" \| "setScale"` | `"setPosition"` | Local state/value operations | Handled | [201](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L201) |
| `op; under op="setPosition" \| "setRotation" \| "setScale"` | `"setScale"` | Local state/value operations | Handled | [202](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L202) |
| `op; under op="setPosition" \| "setRotation" \| "setScale"` | `_` | Local state/value operations | Handled | [203](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L203) |
| `condition; under op=_` | `op.starts_with("rotate")` | Local state/value operations | Handled | [212](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L212) |
| `op` | `"clear"` | Local state/value operations | Handled | [160](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L160) |
| `op` | `"removeFromParent"` | Local state/value operations | Handled | [168](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L168) |
| `op` | `"remove"` | Local state/value operations | Handled | [169](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L169) |
| `op` | `"add"` | V::Object | Handled | [175](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L175) |
| `op` | `"lookAt"` | V::Object | Handled | [195](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L195) |
| `op` | `"setPosition" \| "setRotation" \| "setScale"` | Local state/value operations | Handled | [199](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L199) |
| `op` | `_` | Local state/value operations | Handled | [211](../../crates/crysirror-krkr/src/visual_plugins/three.rs#L211) |

### wf_plugins.rs / oscillator

```rust
fn oscillator(rt: &Rt, h: ObjectHandle, depth: u32) -> Result<Oscillator>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `kind.as_str()` | `"const"` | Local state/value operations | Handled | [443](../../crates/crysirror-krkr/src/wf_plugins.rs#L443) |
| `kind.as_str()` | `"sine"` | Local state/value operations | Handled | [444](../../crates/crysirror-krkr/src/wf_plugins.rs#L444) |
| `kind.as_str()` | `"noise"` | Local state/value operations | Handled | [445](../../crates/crysirror-krkr/src/wf_plugins.rs#L445) |
| `kind.as_str()` | `"blit"` | Local state/value operations | Handled | [449](../../crates/crysirror-krkr/src/wf_plugins.rs#L449) |
| `kind.as_str()` | `"saw"` | Local state/value operations | Handled | [450](../../crates/crysirror-krkr/src/wf_plugins.rs#L450) |
| `kind.as_str()` | `"square"` | Local state/value operations | Handled | [451](../../crates/crysirror-krkr/src/wf_plugins.rs#L451) |
| `kind.as_str()` | `"modulate"` | Local state/value operations | Handled | [452](../../crates/crysirror-krkr/src/wf_plugins.rs#L452) |
| `kind.as_str()` | `"mix"` | Local state/value operations | Handled | [458](../../crates/crysirror-krkr/src/wf_plugins.rs#L458) |
| `kind.as_str()` | `"filter"` | Box::new | Handled | [461](../../crates/crysirror-krkr/src/wf_plugins.rs#L461) |
| `kind.as_str()` | `"loop"` | crate::wv_decoder::mono, f64::from | Handled | [471](../../crates/crysirror-krkr/src/wf_plugins.rs#L471) |
| `kind.as_str()` | `other` | Local state/value operations | Unsupported: unknown oscillator kind {other} | [475](../../crates/crysirror-krkr/src/wf_plugins.rs#L475) |

### wf_plugins.rs / stage

```rust
fn stage(rt: &Rt, f: ObjectHandle, depth: u32) -> Result<Option<WaveFilter>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `kind.as_str()` | `"delay"` | Local state/value operations | Handled | [604](../../crates/crysirror-krkr/src/wf_plugins.rs#L604) |
| `kind.as_str()` | `"verb"` | u32::try_from | Handled | [610](../../crates/crysirror-krkr/src/wf_plugins.rs#L610) |
| `kind.as_str()` | `"eq"` | Local state/value operations | Handled | [618](../../crates/crysirror-krkr/src/wf_plugins.rs#L618) |
| `kind.as_str()` | `"dsp"` | Local state/value operations | Handled | [625](../../crates/crysirror-krkr/src/wf_plugins.rs#L625) |
| `kind.as_str()` | `"limit"` | Local state/value operations | Handled | [629](../../crates/crysirror-krkr/src/wf_plugins.rs#L629) |
| `kind.as_str()` | `"abs"` | Local state/value operations | Handled | [634](../../crates/crysirror-krkr/src/wf_plugins.rs#L634) |
| `kind.as_str()` | `"add"` | Local state/value operations | Handled | [635](../../crates/crysirror-krkr/src/wf_plugins.rs#L635) |
| `kind.as_str()` | `"mul"` | Local state/value operations | Handled | [636](../../crates/crysirror-krkr/src/wf_plugins.rs#L636) |
| `kind.as_str()` | `"ring"` | Local state/value operations | Handled | [637](../../crates/crysirror-krkr/src/wf_plugins.rs#L637) |
| `kind.as_str()` | `"vocoder"` | Local state/value operations | Handled | [638](../../crates/crysirror-krkr/src/wf_plugins.rs#L638) |
| `kind.as_str()` | `other` | Local state/value operations | Unsupported: unknown wave filter kind {other} | [645](../../crates/crysirror-krkr/src/wf_plugins.rs#L645) |

### window_stack.rs / route

```rust
fn route(
    rt: &mut Rt,
    frame: &mut InputFrame,
    previous: u64,
    moved: bool,
) -> anyhow::Result<Option<H>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `pressed != 0 && old != Some(id)` | host.arrange | Handled | [290](../../crates/crysirror-krkr/src/window_stack.rs#L290) |
| `condition` | `moved && !dispatch_message(rt, H(id), 0xa0, hit, screen)? && drag.is_some() && matches!(hit, 2 \| 10..=17)` | crate::plugin_ports::window_ex::adjust_rect | Handled | [328](../../crates/crysirror-krkr/src/window_stack.rs#L328) |
| `condition` | `pressed & bit != 0 && !dispatch_message(rt, H(id), msg, hit, screen)? && bit == left && matches!(hit, 2 \| 8 \| 9 \| 10..=17 \| 20) && (hit != 2 \|\| !crate::plugin_ports::window_ex::state_flag(rt, Some(H(id)), "disableMove"))` | Local state/value operations | Handled | [347](../../crates/crysirror-krkr/src/window_stack.rs#L347) |
| `condition` | `!handled && matches!(code, 8 \| 9) && ended.is_some_and(\|d\| d.1 == code) && let Some(w) = rt.host().windows.get(&id)` | Local state/value operations | Handled | [369](../../crates/crysirror-krkr/src/window_stack.rs#L369) |
| `condition` | `code == 8` | Local state/value operations | Handled | [374](../../crates/crysirror-krkr/src/window_stack.rs#L374) |
| `condition` | `w.placement.mode == 0` | Local state/value operations | Handled | [376](../../crates/crysirror-krkr/src/window_stack.rs#L376) |
| `condition` | `clicked && code == 20 && !handled && !dispatch_message(rt, H(id), 0x10, 0, 0)? && rt.object_valid(H(id))` | Local state/value operations | Handled | [384](../../crates/crysirror-krkr/src/window_stack.rs#L384) |

### window_stack.rs / system_command

```rust
fn system_command(rt: &mut Rt, h: H, command: i64, key: i64) -> anyhow::Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `dispatch_message(rt, h, 0x112, command, key)?` | Local state/value operations | Handled | [170](../../crates/crysirror-krkr/src/window_stack.rs#L170) |
| `command` | `0xf020` | Local state/value operations | Handled | [174](../../crates/crysirror-krkr/src/window_stack.rs#L174) |
| `command` | `0xf030` | Local state/value operations | Handled | [175](../../crates/crysirror-krkr/src/window_stack.rs#L175) |
| `command` | `0xf120` | Local state/value operations | Handled | [176](../../crates/crysirror-krkr/src/window_stack.rs#L176) |
| `command` | `_` | Local state/value operations | Handled | [177](../../crates/crysirror-krkr/src/window_stack.rs#L177) |
| `condition` | `w.placement.mode == 1 && dispatch_message(rt, h, 0x13, 0, 0)?` | Local state/value operations | Handled | [185](../../crates/crysirror-krkr/src/window_stack.rs#L185) |
| `mode` | `1` | Local state/value operations | Handled | [204](../../crates/crysirror-krkr/src/window_stack.rs#L204) |
| `mode` | `2` | Local state/value operations | Handled | [208](../../crates/crysirror-krkr/src/window_stack.rs#L208) |
| `mode` | `_` | Local state/value operations | Handled | [212](../../crates/crysirror-krkr/src/window_stack.rs#L212) |
| `condition` | `mode == 1` | Local state/value operations | Handled | [219](../../crates/crysirror-krkr/src/window_stack.rs#L219) |

### window_stack.rs / WindowState::hit_code

```rust
fn hit_code(&self, x: i64, y: i64) -> i64
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.placement.mode == 1` | Local state/value operations | Handled | [44](../../crates/crysirror-krkr/src/window_stack.rs#L44) |
| `condition` | `!self.resizable \|\| self.placement.mode == 2` | Local state/value operations | Handled | [76](../../crates/crysirror-krkr/src/window_stack.rs#L76) |

### window_stack.rs / WindowState::title_bounds

```rust
fn title_bounds(&self) -> ([i64; 2], i64)
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.placement.mode == 1` | Local state/value operations | Handled | [29](../../crates/crysirror-krkr/src/window_stack.rs#L29) |

### compiler/mir.rs / MirModule::validate

```rust
fn validate(&self) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self .sources .get(span.file.0 as usize) .is_none_or(\|source\| source.id != span.file)` | TjsError::mir | Unsupported: source span references an invalid file | [60](../../crates/crysirror-tjs2/src/compiler/mir.rs#L60) |

### compiler/mir.rs / MirObject::validate_slot

```rust
fn validate_slot(&self, slot: SlotId) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under slot=SlotId::Temp(id)` | `self .frame .temps .get(id.0 as usize) .is_some_and(\|temp\| temp.id == id)` | Local state/value operations | Handled | [604](../../crates/crysirror-tjs2/src/compiler/mir.rs#L604) |
| `condition; under slot=SlotId::Local(id)` | `self .frame .locals .get(id.0 as usize) .is_some_and(\|local\| local.id == id)` | Local state/value operations | Handled | [616](../../crates/crysirror-tjs2/src/compiler/mir.rs#L616) |

### frontend/hir.rs / Analyzer::find_binding

```rust
fn find_binding(&self, name: &str) -> Option<syntax::BindingId>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.bindings[binding.0].name == name` | Local state/value operations | Handled | [639](../../crates/crysirror-tjs2/src/frontend/hir.rs#L639) |

### frontend/hir.rs / Analyzer::push_expr_tasks

```rust
fn push_expr_tasks(
        &mut self,
        expr: &'a mut syntax::Expr,
        tasks: &mut Vec<AnalyzeTask<'a>>,
    ) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under &mut expr.kind=syntax::ExprKind::Unary { op, expr: inner }` | `matches!( op, syntax::UnaryOp::Delete \| syntax::UnaryOp::Increment \| syntax::UnaryOp::Decrement )` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [536](../../crates/crysirror-tjs2/src/frontend/hir.rs#L536) |
| `condition; under &mut expr.kind=syntax::ExprKind::Postfix { op, expr: inner }` | `matches!(op, syntax::UnaryOp::Increment \| syntax::UnaryOp::Decrement)` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [584](../../crates/crysirror-tjs2/src/frontend/hir.rs#L584) |

### frontend/lexer.rs / token_can_be_member_name

```rust
fn token_can_be_member_name(kind: &TokenKind) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!( kind, TokenKind::Ident(_) \| TokenKind::KwBreak \| TokenKind::KwCase \| TokenKind::KwCatch \| TokenKind::KwClass \| TokenKind::KwConst \| TokenKind::KwContinue \| TokenKind::KwDebugger \| TokenKind::KwDefault \| TokenKind::KwDelete \| TokenKind::KwDo \| TokenKind::KwElse \| TokenKind::KwEnum \| TokenKind::KwExport \| TokenKind::KwExtends \| TokenKind::KwFalse \| TokenKind::KwFinally \| TokenKind::KwFor \| TokenKind::KwFunction \| TokenKind::KwGlobal \| TokenKind::KwGoto \| TokenKind::KwGetter \| TokenKind::KwIf \| TokenKind::KwImport \| TokenKind::KwIn \| TokenKind::KwInContextOf \| TokenKind::KwInfinity \| TokenKind::KwInstanceOf \| TokenKind::KwInt \| TokenKind::KwInvalidate \| TokenKind::KwIsValid \| TokenKind::KwNan \| TokenKind::KwNew \| TokenKind::KwNull \| TokenKind::KwOctet \| TokenKind::KwPrivate \| TokenKind::KwProperty \| TokenKind::KwProtected \| TokenKind::KwPublic \| TokenKind::KwReal \| TokenKind::KwReturn \| TokenKind::KwSetter \| TokenKind::KwStatic \| TokenKind::KwString \| TokenKind::KwSuper \| TokenKind::KwSwitch \| TokenKind::KwSynchronized \| TokenKind::KwThis \| TokenKind::KwThrow \| TokenKind::KwTrue \| TokenKind::KwTry \| TokenKind::KwTypeOf \| TokenKind::KwVar \| TokenKind::KwVoid \| TokenKind::KwWhile \| TokenKind::KwWith )` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [1699](../../crates/crysirror-tjs2/src/frontend/lexer.rs#L1699) |

### frontend/lexer.rs / token_starts_case_header

```rust
fn token_starts_case_header(kind: &TokenKind, was_statement_start: bool) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(kind, TokenKind::KwCase \| TokenKind::KwDefault)` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [1884](../../crates/crysirror-tjs2/src/frontend/lexer.rs#L1884) |

### frontend/lexer.rs / token_starts_control_header

```rust
fn token_starts_control_header(kind: &TokenKind, was_statement_start: bool) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!( kind, TokenKind::KwIf \| TokenKind::KwWhile \| TokenKind::KwFor \| TokenKind::KwWith \| TokenKind::KwSwitch \| TokenKind::KwCatch \| TokenKind::KwSynchronized )` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [1867](../../crates/crysirror-tjs2/src/frontend/lexer.rs#L1867) |

### frontend/lexer.rs / token_starts_for_header

```rust
fn token_starts_for_header(kind: &TokenKind, was_statement_start: bool) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(kind, TokenKind::KwFor)` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [1880](../../crates/crysirror-tjs2/src/frontend/lexer.rs#L1880) |

### frontend/lexer.rs / token_starts_statement_after

```rust
fn token_starts_statement_after(
    kind: &TokenKind,
    closes_control_header: bool,
    closes_function_expression_body: bool,
    closes_case_header: bool,
) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!( kind, TokenKind::Semicolon \| TokenKind::LeftBrace \| TokenKind::RightBrace \| TokenKind::KwDo \| TokenKind::KwElse \| TokenKind::KwFinally \| TokenKind::KwPrivate \| TokenKind::KwProtected \| TokenKind::KwPublic \| TokenKind::KwStatic )` | Local state/value operations | Guard / allowlist: Predicate only; execution is defined by its caller | [1899](../../crates/crysirror-tjs2/src/frontend/lexer.rs#L1899) |

### frontend/lexer.rs / CaseHeaderContext::observe

```rust
fn observe(&mut self, kind: &TokenKind) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `kind` | `TokenKind::Colon if self.paren_depth == 0 && self.bracket_depth == 0` | Local state/value operations | Handled | [239](../../crates/crysirror-tjs2/src/frontend/lexer.rs#L239) |
| `kind` | `TokenKind::Question if self.paren_depth == 0 && self.bracket_depth == 0` | Local state/value operations | Handled | [245](../../crates/crysirror-tjs2/src/frontend/lexer.rs#L245) |
| `kind` | `TokenKind::LeftParen` | Local state/value operations | Handled | [248](../../crates/crysirror-tjs2/src/frontend/lexer.rs#L248) |
| `kind` | `TokenKind::RightParen` | self.paren_depth.saturating_sub | Handled | [251](../../crates/crysirror-tjs2/src/frontend/lexer.rs#L251) |
| `kind` | `TokenKind::LeftBracket` | Local state/value operations | Handled | [254](../../crates/crysirror-tjs2/src/frontend/lexer.rs#L254) |
| `kind` | `TokenKind::RightBracket` | self.bracket_depth.saturating_sub | Handled | [257](../../crates/crysirror-tjs2/src/frontend/lexer.rs#L257) |
| `kind` | `_` | Local state/value operations | Empty handler: Original no-op status not established | [260](../../crates/crysirror-tjs2/src/frontend/lexer.rs#L260) |

### frontend/parser.rs / Parser::call_arg_trailing_star_pos

```rust
fn call_arg_trailing_star_pos(&self) -> Option<usize>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `paren_depth == 0 && bracket_depth == 0 && brace_depth == 0 && matches!( &token.kind, TokenKind::Comma \| TokenKind::RightParen \| TokenKind::Eof )` | Local state/value operations | Handled | [1480](../../crates/crysirror-tjs2/src/frontend/parser.rs#L1480) |

### frontend/parser.rs / Parser::parse_function_expression

```rust
fn parse_function_expression(&mut self) -> Result<Expr>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(self.nth(1).kind, TokenKind::Ident(_))` | TjsError::parse, self.nth | Unsupported: function expressions are anonymous in TJS2 | [1126](../../crates/crysirror-tjs2/src/frontend/parser.rs#L1126) |

### runtime/builtins.rs / array_sort

```rust
fn array_sort(
    runtime: &mut Runtime<H>,
    this_obj: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!runtime.heap[handle.0].array_sort_by(\|lhs, rhs\| array_sort_less(lhs, rhs, mode))?` | TjsError::runtime | Unsupported: Array.sort called on a non-array object | [904](../../crates/crysirror-tjs2/src/runtime/builtins.rs#L904) |

### runtime/mod.rs / Runtime<H>::assign_message

```rust
fn assign_message(&mut self, id: &str, message: String) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!matches!(id, "TJSMemberNotFound" \| "TJSMemberNotFoundNoNameGiven" \| "TJSNotImplemented" \| "TJSInvalidParam" \| "TJSBadParamCount" \| "TJSInvalidType" \| "TJSInvalidObject" \| "TJSAccessDenyed" \| "TJSNativeClassCrash" \| "TJSRangeError" \| "TJSNullAccess")` | Local state/value operations | Handled | [1131](../../crates/crysirror-tjs2/src/runtime/mod.rs#L1131) |

### runtime/mod.rs / Runtime<H>::dispatch_delete

```rust
fn dispatch_delete(&mut self, object: ObjectHandle, key: &str) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.heap[object.0].call_missing && let Some(deleted) = H::external_delete(self, object, key)?` | Local state/value operations | Handled | [1228](../../crates/crysirror-tjs2/src/runtime/mod.rs#L1228) |

### runtime/mod.rs / Runtime<H>::is_dictionary_instance

```rust
fn is_dictionary_instance(&self, object: ObjectHandle) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!( self.heap[object.0].kind, ObjectKind::NativeFunction { .. } \| ObjectKind::VmNativeFunction { .. } \| ObjectKind::InterCode { context: BytecodeContextType::Class, .. } )` | Local state/value operations | Handled | [646](../../crates/crysirror-tjs2/src/runtime/mod.rs#L646) |

### runtime/mod.rs / Runtime<H>::localize_error

```rust
fn localize_error(&self, error: &mut TjsError) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `error.kind` | `MemberNotFound if error.message == "Member does not exist"` | Local state/value operations | Handled | [1148](../../crates/crysirror-tjs2/src/runtime/mod.rs#L1148) |
| `error.kind` | `MemberNotFound` | Local state/value operations | Handled | [1149](../../crates/crysirror-tjs2/src/runtime/mod.rs#L1149) |
| `error.kind` | `NotImpl` | Local state/value operations | Handled | [1154](../../crates/crysirror-tjs2/src/runtime/mod.rs#L1154) |
| `error.kind` | `InvalidParam` | Local state/value operations | Handled | [1155](../../crates/crysirror-tjs2/src/runtime/mod.rs#L1155) |
| `error.kind` | `BadParamCount` | Local state/value operations | Handled | [1156](../../crates/crysirror-tjs2/src/runtime/mod.rs#L1156) |
| `error.kind` | `InvalidType` | Local state/value operations | Handled | [1157](../../crates/crysirror-tjs2/src/runtime/mod.rs#L1157) |
| `error.kind` | `InvalidObject` | Local state/value operations | Handled | [1158](../../crates/crysirror-tjs2/src/runtime/mod.rs#L1158) |
| `error.kind` | `AccessDenied` | Local state/value operations | Handled | [1159](../../crates/crysirror-tjs2/src/runtime/mod.rs#L1159) |
| `error.kind` | `NativeClassCrash` | Local state/value operations | Handled | [1160](../../crates/crysirror-tjs2/src/runtime/mod.rs#L1160) |
| `error.kind` | `Runtime if error.message == "The value is out of the range"` | Local state/value operations | Handled | [1161](../../crates/crysirror-tjs2/src/runtime/mod.rs#L1161) |
| `error.kind` | `Runtime if error.message == "Accessing to null object"` | Local state/value operations | Handled | [1162](../../crates/crysirror-tjs2/src/runtime/mod.rs#L1162) |
| `error.kind` | `_` | Local state/value operations | Handled | [1163](../../crates/crysirror-tjs2/src/runtime/mod.rs#L1163) |

### runtime/mod.rs / Runtime<H>::set_shared_native

```rust
fn set_shared_native(
        &mut self,
        object: ObjectHandle,
        key: &'static str,
        name: &str,
        function: F,
    ) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under self.shared_natives.get(key)=None` | `let ObjectKind::NativeFunction { id, .. } = self.heap[handle.0].kind` | self.native_call_trace.native_names.get_mut | Handled | [1961](../../crates/crysirror-tjs2/src/runtime/mod.rs#L1961) |

### runtime/mod.rs / Runtime<H>::write_storage_binary

```rust
fn write_storage_binary(&mut self, name: &str, mode: &str, bytes: &[u8]) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!name.split_once("://").is_some_and(\|(scheme, _)\| { self.storage_media .contains_key(&scheme.to_ascii_lowercase()) })` | self.host.write_binary | Handled | [536](../../crates/crysirror-tjs2/src/runtime/mod.rs#L536) |

### runtime/mod.rs / Runtime<H>::write_storage_text

```rust
fn write_storage_text(&mut self, name: &str, mode: &str, text: &str) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!name.split_once("://").is_some_and(\|(scheme, _)\| { self.storage_media .contains_key(&scheme.to_ascii_lowercase()) })` | self.host.write_text | Handled | [522](../../crates/crysirror-tjs2/src/runtime/mod.rs#L522) |

### runtime/native_dispatch.rs / Runtime<H>::native_prop_set

```rust
fn native_prop_set(
        &mut self,
        target: Variant,
        member: &Variant,
        value: Variant,
        bits: u32,
    ) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `index.is_some_and(\|n\| n >= 1 << 20) \|\| (matches!(name.as_str(), "length" \| "count") && value.to_integer()? > 1 << 20)` | TjsError::runtime | Unsupported: native array size limit | [34](../../crates/crysirror-tjs2/src/runtime/native_dispatch.rs#L34) |
| `condition` | `flags & 0x400 != 0 && self.heap[h.0].array_index_missing(&name)` | TjsError::member_not_found | Unsupported: Unconditional rejection | [40](../../crates/crysirror-tjs2/src/runtime/native_dispatch.rs#L40) |

### runtime/object.rs / Object::get_raw

```rust
fn get_raw(&self, name: &str) -> Option<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under &self.kind=ObjectKind::Array { elements }` | `name == "count" \|\| name == "length"` | Variant::Integer | Handled | [70](../../crates/crysirror-tjs2/src/runtime/object.rs#L70) |

### runtime/object.rs / Object::set

```rust
fn set(&mut self, name: impl Into<String>, value: Variant) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let ObjectKind::Array { elements } = &mut self.kind && (name == "count" \|\| name == "length")` | self.sync_array_members | Handled | [151](../../crates/crysirror-tjs2/src/runtime/object.rs#L151) |

### vm/dispatch.rs / Vm<'bc, 'rt, H>::call_octet_method

```rust
fn call_octet_method(
        &mut self,
        value: Vec<u8>,
        name: &str,
        args: Vec<Variant>,
    ) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `name=="unpack"` | crate::octpack::unpack, Variant::Object, self.runtime.alloc_array_object | Handled | [3063](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L3063) |

### vm/dispatch.rs / Vm<'bc, 'rt, H>::call_primary_class_method

```rust
fn call_primary_class_method(
        &mut self,
        object: ObjectHandle,
        name: &str,
        args: Vec<Variant>,
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!matches!( self.runtime.heap[class_handle.0].kind, ObjectKind::InterCode { context: BytecodeContextType::Class, .. } )` | Local state/value operations | Handled | [2170](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L2170) |

### vm/dispatch.rs / Vm<'bc, 'rt, H>::call_secondary_class_method

```rust
fn call_secondary_class_method(
        &mut self,
        object: ObjectHandle,
        name: &str,
        args: Vec<Variant>,
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!matches!( self.runtime.heap[class_handle.0].kind, ObjectKind::InterCode { context: BytecodeContextType::Class, .. } )` | Local state/value operations | Handled | [2121](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L2121) |

### vm/dispatch.rs / Vm<'bc, 'rt, H>::call_string_method

```rust
fn call_string_method(
        &mut self,
        value: String,
        name: &str,
        args: Vec<Variant>,
    ) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `name` | `"toString"` | Variant::String | Handled | [2849](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L2849) |
| `name` | `"escape"` | Variant::String | Handled | [2850](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L2850) |
| `name` | `"sprintf"` | Variant::String | Handled | [2851](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L2851) |
| `name` | `"toLowerCase"` | TjsError::bad_param_count, Variant::String | Handled | [2852](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L2852) |
| `name` | `"toUpperCase"` | TjsError::bad_param_count, Variant::String | Handled | [2860](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L2860) |
| `name` | `"charAt"` | TjsError::bad_param_count, usize::try_from, Variant::String, String::new | Handled | [2866](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L2866) |
| `name` | `"substr" \| "substring"` | TjsError::bad_param_count, Variant::String | Handled | [2879](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L2879) |
| `name` | `"replace"` | TjsError::bad_param_count, Variant::String, self.runtime.has_object_member, self.runtime.call_object_method, self.string_replace | Handled | [2901](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L2901) |
| `name` | `"indexOf"` | TjsError::bad_param_count, Variant::Integer | Handled | [2922](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L2922) |
| `name` | `"lastIndexOf"` | Variant::Integer | Handled | [2949](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L2949) |
| `name` | `"split"` | TjsError::bad_param_count, self.runtime.has_object_member, self.runtime.call_object_method, self.runtime.alloc_array_object, Variant::Object | Handled | [2962](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L2962) |
| `name` | `"trim"` | TjsError::bad_param_count, Variant::String | Handled | [2994](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L2994) |
| `name` | `"reverse"` | TjsError::bad_param_count, Variant::String | Handled | [3001](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L3001) |
| `name` | `"repeat"` | TjsError::bad_param_count, Variant::String, String::new | Handled | [3008](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L3008) |
| `name` | `_` | TjsError::member_not_found | Unsupported: Unconditional rejection | [3022](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L3022) |

### vm/dispatch.rs / Vm<'bc, 'rt, H>::class_chain_owner

```rust
fn class_chain_owner(
        &mut self,
        handle: ObjectHandle,
        name: &str,
    ) -> Result<Option<ObjectHandle>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.runtime.heap[class_handle.0].get_raw(name).is_some()` | Local state/value operations | Handled | [2014](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L2014) |

### vm/dispatch.rs / Vm<'bc, 'rt, H>::class_chain_provides_member

```rust
fn class_chain_provides_member(&mut self, handle: ObjectHandle, name: &str) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.runtime.heap[class_handle.0].get_raw(name).is_some()` | Local state/value operations | Handled | [2736](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L2736) |

### vm/dispatch.rs / Vm<'bc, 'rt, H>::class_member_for_call

```rust
fn class_member_for_call(
        &mut self,
        class_handle: ObjectHandle,
        instance: ObjectHandle,
        name: &str,
    ) -> Result<Option<Variant>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(member) = self.runtime.heap[class_handle.0].get_raw(name)` | self.bind_proxy_value | Handled | [2033](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L2033) |

### vm/dispatch.rs / Vm<'bc, 'rt, H>::class_member_owner

```rust
fn class_member_owner(
        &mut self,
        class_handle: ObjectHandle,
        name: &str,
        skip_primary: bool,
    ) -> Result<Option<ObjectHandle>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.runtime.heap[class_handle.0].get_raw(name).is_some()` | Local state/value operations | Handled | [1908](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L1908) |

### vm/dispatch.rs / Vm<'bc, 'rt, H>::default_prop_get

```rust
fn default_prop_get(
        &mut self,
        target: Variant,
        caller_this: Option<ObjectHandle>,
    ) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let ObjectKind::InterCode { file_id, object_index, context: BytecodeContextType::Property, } = self.runtime.heap[handle.0].kind` | self.runtime.script_file, self.effective_member_this, self.execute_file_object_with_this, Vec::new, TjsError::access_denied | Unsupported: Unconditional rejection | [811](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L811) |
| `condition` | `let ObjectKind::NativeProperty { id, access } = self.runtime.heap[handle.0].kind` | TjsError::access_denied, TjsError::runtime, self.effective_member_this | Handled | [833](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L833) |

### vm/dispatch.rs / Vm<'bc, 'rt, H>::default_prop_set

```rust
fn default_prop_set(
        &mut self,
        target: Variant,
        value: Variant,
        caller_this: Option<ObjectHandle>,
    ) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let ObjectKind::InterCode { file_id, object_index, context: BytecodeContextType::Property, } = self.runtime.heap[handle.0].kind` | self.runtime.script_file, self.effective_member_this, self.execute_file_object_with_this, TjsError::access_denied | Unsupported: Unconditional rejection | [860](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L860) |
| `condition` | `let ObjectKind::NativeProperty { id, access } = self.runtime.heap[handle.0].kind` | TjsError::access_denied, TjsError::runtime, self.effective_member_this | Handled | [877](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L877) |

### vm/dispatch.rs / Vm<'bc, 'rt, H>::execute_update_property

```rust
fn execute_update_property(
        &mut self,
        frame: &mut Frame,
        object: &CodeObject,
        inst: &Instruction,
    ) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `inst.opcode` | `19 \| 23` | self.data_slot_string, self.operate_property, OpMember::Name | Handled | [1187](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L1187) |
| `inst.opcode` | `20 \| 24` | self.operate_property, OpMember::Value | Handled | [1204](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L1204) |
| `inst.opcode` | `21 \| 25` | self.default_prop_get, self.default_prop_set | Handled | [1221](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L1221) |
| `inst.opcode` | `_` | Local state/value operations | Handled | [1232](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L1232) |

### vm/dispatch.rs / Vm<'bc, 'rt, H>::handle_class_name_matches

```rust
fn handle_class_name_matches(&self, handle: ObjectHandle, name: &str) -> bool
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.runtime.heap[handle.0] .class_infos .iter() .any(\|info\| info == name)` | Local state/value operations | Handled | [3230](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L3230) |

### vm/dispatch.rs / Vm<'bc, 'rt, H>::instance_of

```rust
fn instance_of(&mut self, value: &Variant, class_name: &str) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `class_name == "Class" && matches!( self.runtime.heap[handle.0].kind, ObjectKind::InterCode { context: BytecodeContextType::Class, .. } )` | Local state/value operations | Handled | [3342](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L3342) |

### vm/dispatch.rs / Vm<'bc, 'rt, H>::is_class_in_instance_chain

```rust
fn is_class_in_instance_chain(
        &mut self,
        instance: ObjectHandle,
        class_handle: ObjectHandle,
    ) -> Result<bool>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!( self.runtime.heap[class_handle.0].kind, ObjectKind::InterCode { context: BytecodeContextType::Class, .. } )` | Local state/value operations | Handled | [2073](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L2073) |

### vm/dispatch.rs / Vm<'bc, 'rt, H>::member_in_super_chain

```rust
fn member_in_super_chain(
        &mut self,
        handle: ObjectHandle,
        name: &str,
    ) -> Result<Option<Variant>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let Some(value) = self.runtime.heap[class_handle.0].get_raw(name)` | Local state/value operations | Handled | [793](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L793) |

### vm/dispatch.rs / Vm<'bc, 'rt, H>::octet_property

```rust
fn octet_property(&self, value: &[u8], member: MemberKind<'_>) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under member=MemberKind::Name(name)` | `name == "length"` | Variant::Integer | Handled | [1121](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L1121) |

### vm/dispatch.rs / Vm<'bc, 'rt, H>::operate_property

```rust
fn operate_property(
        &mut self,
        object_value: Variant,
        member: OpMember<'_>,
        rhs: Option<Variant>,
        caller_this: Option<ObjectHandle>,
        op: impl FnOnce(Variant, Option<Variant>) -> Result<Variant>,
    ) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.runtime.is_dictionary_instance(handle) && !self.runtime.heap[handle.0].call_missing && self.runtime.heap[handle.0].get_raw(&name).is_none()` | self.prop_set, DispatchFlags::ensure | Handled | [1345](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L1345) |

### vm/dispatch.rs / Vm<'bc, 'rt, H>::prop_get_handle

```rust
fn prop_get_handle(
        &mut self,
        handle: ObjectHandle,
        name: &str,
        flags: DispatchFlags,
        caller_this: Option<ObjectHandle>,
    ) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let ObjectKind::Proxy { primary, fallback, bind_this, } = self.runtime.heap[handle.0].kind` | self.prop_get_handle, self.bind_proxy_value, self.handle_class_name_matches, Variant::Closure, Closure::new | Handled | [151](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L151) |
| `condition` | `let Some(this_obj) = bind_this && !flags.no_bound_instance_fallback && let Some(value) = self.runtime.heap[this_obj.0].get_raw(name) && !self.runtime.variant_is_property(&value)` | Local state/value operations | Handled | [178](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L178) |
| `condition` | `flags.must_exist && self.runtime.heap[handle.0].array_index_missing(name)` | Local state/value operations | Handled | [200](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L200) |
| `condition` | `let Some(class_handle) = self.super_class_handle(handle)? && (self.is_class_object(handle) \|\| self.runtime.heap[class_handle.0].members.attributes(name) & 0x10000 == 0)` | self.inherited_member_this, self.prop_get_handle, self.bind_proxy_value | Handled | [264](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L264) |
| `condition` | `let Some(this_obj) = bind_this && !flags.must_exist && !flags.no_bound_instance_fallback && let Some(value) = self.runtime.heap[this_obj.0].get_raw(name) && !self.runtime.variant_is_property(&value)` | Local state/value operations | Handled | [285](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L285) |
| `condition` | `bind_this.is_none() && let Variant::Object(native) = &value && matches!( self.runtime.heap[native.0].kind, ObjectKind::NativeFunction { constructable: false, .. } \| ObjectKind::VmNativeFunction { .. } )` | self.is_class_object, self.bind_proxy_value | Handled | [339](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L339) |

### vm/dispatch.rs / Vm<'bc, 'rt, H>::prop_set_handle

```rust
fn prop_set_handle(
        &mut self,
        handle: ObjectHandle,
        name: &str,
        value: Variant,
        flags: DispatchFlags,
        caller_this: Option<ObjectHandle>,
    ) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `let ObjectKind::Proxy { primary, fallback, bind_this, } = self.runtime.heap[handle.0].kind` | self.member_in_super_chain, self.set_bound_member, self.prop_set_handle | Handled | [516](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L516) |
| `condition` | `!flags.ignore_prop && let Some(existing) = self.runtime.heap[handle.0].get_raw(name) && self .property_setter(existing, &value, caller_this)? .is_some()` | Local state/value operations | Handled | [598](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L598) |
| `condition` | `!self.is_class_object(handle) && self.runtime.heap[class_handle.0].members.attributes(name) & 0x10000 != 0` | Local state/value operations | Handled | [610](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L610) |
| `condition` | `let Some(existing) = self.runtime.heap[class_handle.0].get_raw(name) && self .property_setter(existing, &value, receiver)? .is_some()` | Local state/value operations | Handled | [615](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L615) |
| `condition` | `self.runtime.heap[handle.0].array_negative_index_after_wrap(name)` | TjsError::member_not_found | Unsupported: Unconditional rejection | [654](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L654) |

### vm/dispatch.rs / Vm<'bc, 'rt, H>::register_object_members

```rust
fn register_object_members(
        &mut self,
        source: ObjectHandle,
        dest: ObjectHandle,
    ) -> Result<()>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `self.runtime.heap[dest.0].call_missing && self.runtime.heap[dest.0].get_raw(&name).is_none() && self.call_set_missing(dest, &name, value.clone())?` | Local state/value operations | Handled | [3437](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L3437) |

### vm/dispatch.rs / Vm<'bc, 'rt, H>::secondary_class_member_for_call

```rust
fn secondary_class_member_for_call(
        &mut self,
        qualifier: ObjectHandle,
        instance: ObjectHandle,
        name: &str,
    ) -> Result<Option<Variant>>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `!matches!( self.runtime.heap[qualifier.0].kind, ObjectKind::InterCode { context: BytecodeContextType::Class, .. } ) \|\| !self.is_class_in_instance_chain(instance, qualifier)?` | Local state/value operations | Handled | [1801](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L1801) |
| `condition` | `!matches!( self.runtime.heap[class_handle.0].kind, ObjectKind::InterCode { context: BytecodeContextType::Class, .. } )` | Local state/value operations | Handled | [1838](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L1838) |
| `condition` | `let Some(member) = self.runtime.heap[class_handle.0].get_raw(name)` | self.bind_proxy_value | Handled | [1847](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L1847) |

### vm/dispatch.rs / Vm<'bc, 'rt, H>::string_property

```rust
fn string_property(&self, value: &str, member: MemberKind<'_>) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under member=MemberKind::Name(name)` | `name == "length"` | Variant::Integer | Handled | [1078](../../crates/crysirror-tjs2/src/vm/dispatch.rs#L1078) |

### vm/mod.rs / Vm<'bc, 'rt, H>::execute_instruction

```rust
fn execute_instruction(&mut self, ctx: InstructionContext<'_>) -> Result<Step>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition; under inst.opcode=18 \| 22` | `inst.opcode == 18` | Local state/value operations | Handled | [920](../../crates/crysirror-tjs2/src/vm/mod.rs#L920) |
| `condition; under inst.opcode=103 \| 110` | `inst.opcode == 110` | DispatchFlags::ignore_prop | Handled | [1107](../../crates/crysirror-tjs2/src/vm/mod.rs#L1107) |
| `inst.opcode; under inst.opcode=104..=106 \| 111` | `_` | DispatchFlags::default | Handled | [1122](../../crates/crysirror-tjs2/src/vm/mod.rs#L1122) |
| `condition; under inst.opcode=107 \| 112` | `inst.opcode == 112` | DispatchFlags::ignore_prop | Handled | [1130](../../crates/crysirror-tjs2/src/vm/mod.rs#L1130) |
| `inst.opcode; under inst.opcode=108 \| 109 \| 113` | `_` | DispatchFlags::default | Handled | [1144](../../crates/crysirror-tjs2/src/vm/mod.rs#L1144) |
| `condition; under inst.opcode=125` | `let Ok(getter_handle) = self.resolve_object(info.clone()) && matches!( self.runtime.heap[object_handle.0].kind, ObjectKind::InterCode { context: BytecodeContextType::Class, .. } ) && matches!( self.runtime.heap[getter_handle.0].kind, ObjectKind::InterCode { context: BytecodeContextType::SuperClassGetter, .. } )` | TjsError::runtime, self.apply_class_extender, Step::Next | Handled | [1207](../../crates/crysirror-tjs2/src/vm/mod.rs#L1207) |
| `inst.opcode` | `_` | TjsError::runtime | Unsupported: opcode {} ({}) is not implemented in the VM | [1259](../../crates/crysirror-tjs2/src/vm/mod.rs#L1259) |

### vm/mod.rs / Vm<'bc, 'rt, H>::merge_nested_suspend

```rust
fn merge_nested_suspend(&mut self, stack: &mut Vec<CallFrame>, outer: CallFrame, pc: usize) -> ()
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `forward && matches!(inst.opcode, 99..=101)` | Local state/value operations | Handled | [818](../../crates/crysirror-tjs2/src/vm/mod.rs#L818) |

### vm/mod.rs / Vm<'bc, 'rt, H>::run_call_stack

```rust
fn run_call_stack(&mut self, mut stack: Vec<CallFrame>, base_depth: usize) -> Result<Variant>
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `condition` | `matches!(inst_opcode, 99..=102)` | Local state/value operations | Handled | [346](../../crates/crysirror-tjs2/src/vm/mod.rs#L346) |
| `condition; under self.execute_instruction(InstructionContext { object: &call_frame.object, object_handle: call_frame.object_handle, frame: &mut call_frame.frame, inst: &call_frame.instructions[pc], index: pc, next_pc, jump: &call_frame.jump, })=Ok(Step::Next(next))` | `matches!(inst_opcode, 103 \| 107 \| 115)` | Local state/value operations | Handled | [387](../../crates/crysirror-tjs2/src/vm/mod.rs#L387) |
| `condition; under self.execute_instruction(InstructionContext { object: &call_frame.object, object_handle: call_frame.object_handle, frame: &mut call_frame.frame, inst: &call_frame.instructions[pc], index: pc, next_pc, jump: &call_frame.jump, })=Err(error)` | `self.runtime.suspended_call.is_some() && matches!(inst_opcode, 99..=102)` | self.merge_nested_suspend | Handled | [435](../../crates/crysirror-tjs2/src/vm/mod.rs#L435) |

### vm/opcode.rs / binary_family

```rust
fn binary_family(opcode: u8) -> BinaryFamily
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `(opcode - 26) / 4` | `0` | Local state/value operations | Handled | [64](../../crates/crysirror-tjs2/src/vm/opcode.rs#L64) |
| `(opcode - 26) / 4` | `1` | Local state/value operations | Handled | [65](../../crates/crysirror-tjs2/src/vm/opcode.rs#L65) |
| `(opcode - 26) / 4` | `2` | Local state/value operations | Handled | [66](../../crates/crysirror-tjs2/src/vm/opcode.rs#L66) |
| `(opcode - 26) / 4` | `3` | Local state/value operations | Handled | [67](../../crates/crysirror-tjs2/src/vm/opcode.rs#L67) |
| `(opcode - 26) / 4` | `4` | Local state/value operations | Handled | [68](../../crates/crysirror-tjs2/src/vm/opcode.rs#L68) |
| `(opcode - 26) / 4` | `5` | Local state/value operations | Handled | [69](../../crates/crysirror-tjs2/src/vm/opcode.rs#L69) |
| `(opcode - 26) / 4` | `6` | Local state/value operations | Handled | [70](../../crates/crysirror-tjs2/src/vm/opcode.rs#L70) |
| `(opcode - 26) / 4` | `7` | Local state/value operations | Handled | [71](../../crates/crysirror-tjs2/src/vm/opcode.rs#L71) |
| `(opcode - 26) / 4` | `8` | Local state/value operations | Handled | [72](../../crates/crysirror-tjs2/src/vm/opcode.rs#L72) |
| `(opcode - 26) / 4` | `9` | Local state/value operations | Handled | [73](../../crates/crysirror-tjs2/src/vm/opcode.rs#L73) |
| `(opcode - 26) / 4` | `10` | Local state/value operations | Handled | [74](../../crates/crysirror-tjs2/src/vm/opcode.rs#L74) |
| `(opcode - 26) / 4` | `11` | Local state/value operations | Handled | [75](../../crates/crysirror-tjs2/src/vm/opcode.rs#L75) |
| `(opcode - 26) / 4` | `12` | Local state/value operations | Handled | [76](../../crates/crysirror-tjs2/src/vm/opcode.rs#L76) |
| `(opcode - 26) / 4` | `13` | Local state/value operations | Handled | [77](../../crates/crysirror-tjs2/src/vm/opcode.rs#L77) |
| `(opcode - 26) / 4` | `_` | Local state/value operations | Handled | [78](../../crates/crysirror-tjs2/src/vm/opcode.rs#L78) |

### vm/opcode.rs / opcode_form

```rust
fn opcode_form(opcode: u8) -> OpcodeForm
```

| Selector / caller branch | Pattern / condition | Implementation calls | State / restriction | Source |
| --- | --- | --- | --- | --- |
| `(opcode - 26) % 4` | `0` | Local state/value operations | Handled | [84](../../crates/crysirror-tjs2/src/vm/opcode.rs#L84) |
| `(opcode - 26) % 4` | `1` | Local state/value operations | Handled | [85](../../crates/crysirror-tjs2/src/vm/opcode.rs#L85) |
| `(opcode - 26) % 4` | `2` | Local state/value operations | Handled | [86](../../crates/crysirror-tjs2/src/vm/opcode.rs#L86) |
| `(opcode - 26) % 4` | `_` | Local state/value operations | Handled | [87](../../crates/crysirror-tjs2/src/vm/opcode.rs#L87) |
