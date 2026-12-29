# KiriKiri / TJS / KAG

[Engine Wiki](../README.md) · Adapter ID: `krkr`

## Game status

| Game or project | Status and evidence | What the test reached |
| --- | --- | --- |
| [AMBITIOUS MISSION](https://vndb.org/v33036) | Story | The Windows PC release passed the first story click and rendered a scene. |
| [AMBITIOUS MISSION After Episode 1 Kaguya & Atena](https://vndb.org/v42712) | Story | The first story click rendered a scene on Windows with Vulkan. |
| [AMBITIOUS MISSION After Episode 2 Yae & Nijimu & Charl](https://vndb.org/v46789) | Story | The second episode also passed the first story click on Windows. |

[PSB and M2 Motion](../../KIRIKIRI.md) share the package reader and the
portable puppet renderer. Motion feedback accumulates on the player's target.
Outlines use translated silhouettes. Cross-model joins use compatible emitter
slots for renamed children. Script snapshots retain optional physics fields.

[Classic plug-ins and PocketUI](../../KIRIKIRI.md#plug-in-compatibility) use
client storage, the retained layer renderer and isolated script contexts.
PocketUI accepts ABI 12 source or QuickJS-NG 0.14.0 format 25 bytecode,
including a declared worker with channel messaging. Other bytecode profiles
require a source fallback. External worker drivers are unavailable.
It accepts baked atlases or project font coverage. Irrlicht supports OBJ, MD2, MS3D, B3D, uncompressed DirectX .x, IrrMesh, procedural geometry,
texture targets, custom camera projections, point lights, fog, billboards,
clipped wire outlines, scene and subtree cloning, sky domes, box emitters and ellipsoid collisions.
Terrain height maps use a fixed grid of up to 181 cells per axis. Particle
timing uses the simulation clock and a per-node random sequence. Immediate mesh draws share target depth and stencil buffers. Bone controls
use MS3D, B3D and DirectX .x rigs. The .x reader accepts text and binary 0302/0303 streams.
B3D and .x imports retain rig, geometry and UV data without format-specific materials.
Materials share one set of texture coordinates. The original TJS GUI wrapper exposes
draw hooks without widget factories. Child windows support local input coordinates,
mouse capture and transparent forwarding.

Flash controls use a Ruffle worker. On Vita and Switch a software renderer handles 2D drawing. Stage3D, Pixel Bender and bitmap cache filters are unavailable there. AVM1 targeting requires an AVM1
movie. FlashPlayer can load, replace and unload local AVM1 levels and read
labels on nested clips. Additional levels share a 32 MiB uncompressed SWF
budget with a maximum of 32 active levels. ActiveX browser hosting and
profiling services are unsupported. Layer pixel
tickets refer to client-owned Blob views and cannot serve as OS pointers.

WIN32Dialog routes Help and F1 to the owner while keeping the modal call suspended. Lists expose visible
rows, scrolling and fixed-height owner drawing. Extended selection toggles
individual rows. Header, toolbar and link controls use child widgets and send commands or notifications.
Tooltips, rebars and pagers operate within one dialog. Month calendars and date-picker popups support range-checked day selection, month navigation and change notifications.
SysAnimate32 uses a small silent AVI preview. NativeFontCtl uses the project font. WindowEx placement, caption menus, icons and overlays use the game canvas.
Two-layer solids, light maps and detail maps use the base mesh UVs. Scene XML preserves node hierarchy and geometry. The seven built-in animator types retain parameters and restart on load.
Custom serializers, elapsed time and collision world references do not round-trip. Mesh exports flatten the current pose.
Native GUI controls, additional mesh formats and independent UV sets remain unavailable. Magick++ drawing
uses the shared canvas. Tray callbacks use the notification inside the
game window. VBScript uses local dispatch and a bounded interpreter.
The Rust Squirrel VM supports source, 2.2.4 and 3.2 closures, UTF-16 indexing and live TJS instances nested in arrays and tables. SQLite-format images use the Rust Turso pager. GLSL translation
uses Naga on all hosts. WebP uses Rust codecs with approximate preprocessing,
image hints and rate control. Multi-track audio applies the filter chain
independently to each stereo stem before gain changes.

Two Windows plug-in compatibility gaps remain in the [native API](../../native-api/krkr.md).

- **WSH** — `Scripts.execWSH` and `Scripts.execStorageWSH` use built-in
  JScript and VBScript support. RubyScript support is partial and PerlScript
  supports scalar expressions and TJS calls. `Scripts.addProgId` maps aliases
  to these engines. It cannot load external Windows scripting engines.
- **WIN32OLE / ActiveX** — `WIN32OLE` supports selected ProgIDs through
  portable implementations. It cannot instantiate arbitrary external COM
  objects or host native ActiveX controls. Calls to `get`, `set` and `invoke`
  on an unbound object fail.

Known gaps include SWF playback on hosts without the Flash feature. The gameswf `drawSWF` scales the
stage-sized frame instead of rendering vectors at the layer size; scroll, scanline and zoom-fade subtree
transitions on console packages lacking the current composite shader.
The layerExDraw EMF reader needs embedded pixels for source-dependent blits.
External driver escapes and OpenGL commands cannot replay on the portable canvas.
The host colour profile replaces device-specific ICM settings. Hatch patterns in
three-input raster operations use their foreground colour. EMF+ export flattens
destination-dependent operations. StrokeFillPath uses the most recent brush
and pen slots when no style data is present. Flood fill needs locally resolved
pixels. A post-draw script override of Layer.update runs after publication and
cannot start another suspended operation during that callback.
Directed pens choose sides in path coordinates. Closed contour winding uses the control polygon.
Embedded images use their intrinsic resolution. Filter kernels, tone curves,
eye correction, flattened gradient contours and font fallback can differ
from GDI+. Driver glyph indices require the matching font face. Intersecting asymmetric pen bands
and custom caps can differ at cusps. Decorative hatch tiles, synthetic font
styles and line breaks can differ from the native rasterizer.

The [plug-in contract](../../KIRIKIRI.md#plug-in-compatibility) lists the
supported members. AVI playback uses the [shared video reader](../../../crates/crysirror-video/README.md#riffavi).
Scalable MPEG-4 layers are unavailable.
[Recording](../../../crates/crysirror-video/README.md#recording) uses built-in DIB, MJPEG and
WMV3 codecs. WMV3 motion search uses exact even-pixel matches. Subpixel estimation and system codec configuration remain unavailable. The original
videoEncoder exposes video samples only and layerExAVI queues a single WAV buffer. Other limitations include
late publication of live DSP ramps, unsupported ICC colour spaces, approximate warp
presets and smart filters, unsupported Liquify grid formats, missing displacement maps,
legacy Illustrator text and graphics state transforms,
PDF fonts without embedded glyphs,
extensions outside the supported Squirrel VM and delegate set, export of mutable captures to Squirrel 2.2.4, additional OLE classes,
Steam and DMM online services, OS-level secondary windows, system menu handles,
private Win32 control procedures, native item image lists and direct device-context drawing. Named custom buttons and toggles share the host UI and support owner draw, focus, pointer and keyboard activation. Modeless dialogs and tab children share the game canvas. Owner drawing uses the retained bitmap sampler.
The V8 debugger hooks return immediately under Boa. Gamepad vibration is available
on the winit player where gilrs supports the device. macOS, Vita and Switch ignore it.
List and combo controls cycle through choices. ResourceWriter silently discards the entire edit on close
when it would require growing the PE resource directory.

Wamsoft graphics plug-ins use offscreen captures. `krkrgles` evaluates its
GL blend, effect, mask and stencil passes on the CPU with the plug-in's shader
arithmetic; it exposes no GL entry points (`GLGetProcAddress`), and a capture
callback cannot read a Layer whose image is still being prepared. The Kirikiri Z
GPU-mode `Canvas` classes draw on the host's GPU program device, script GLSL programs included.
Vita and Switch require [offline compilation](../../CONSOLE_SHADERS.md#canvas-glsl-es) of script pairs or numeric templates. New shader structure needs a new native package.
Incomplete native built-in packages retain CPU built-ins only. GPU uploads fit irregular mipmaps to the hardware halving chain.
`VertexBuffer.lock` maps a scoped byte buffer. Native pointer dereferencing and device pointers are unavailable. The output window’s GPU draw-device texture uses the host layer snapshot. Persistent targets, active transitions and puppet layers require a presenter with isolated frame capture. Puppet secondary motion (Live2D, E-mote, LivLiv) runs on the shared
[puppet physics crate](../../../crates/crysirror-puppet-physics/README.md). `krkrlive2d` lacks proprietary driver packages. `krkrlivliv` runs the full LivLiv character; its text watermark is drawn
through `Window.mainWindow` and a Layer, so a game without a main window cannot load such a package. `krkreffekseer` lacks custom materials, distortion,
lighting, scene depth sampling and sound. `krkrthreepp` has primitive meshes
and direct lighting without VRM, skinning or environment maps.
Recursive CTEs are unavailable in the embedded SQL dialect. SQLite pages stream from storage where possible. Encoded wrappers and non-streaming providers
can require a full read. Atomic saves require a contiguous image of at most 256 MiB.
`krkr_richtext` draws no colour (bitmap/COLR) glyphs and has no locale-specific
fallback or line breaking.
`clipfile` uses the source RGBA tile grid and supports clipping to pass-through groups.
Additional tonal adjustments approximate CSP. Gradient mapping requires an RGB table or integer stops.

<!-- vndb:begin -->

## Unverified games (4,707)

[VNDB catalog](../README.md#vndb-catalog) · 2026-12-15 · KiriKiri / KRKR2/KAG3

At least one release uses the listed engine. **Unverified** means this page has no CrySirror run result for that game.

| Browse by title | Games |
| --- | ---: |
| [&#42;&#42;&#42;&#42;&#42; – Boku Dake no Live &#126;Risei](../games/krkr/01.md) | 400 |
| [Boku Dake no Nikuyoku Fi – Echi x Fechi! &#126;Jiraikei](../games/krkr/02.md) | 400 |
| [echo. – Haramimura: When a Wife](../games/krkr/03.md) | 400 |
| [Hara☆Min!! &#126;Saimin Nakad – Iroha](../games/krkr/04.md) | 400 |
| [Isamashii Chibi no Iinaz – Koibito Swapping &#126;Shin'y](../games/krkr/05.md) | 400 |
| [&#126;Koidamazume&#126; – Mamiya-kunchi no Itsutsu](../games/krkr/06.md) | 400 |
| [Mamono Hunter Youko - Do – Neko no Namae wa Saemon](../games/krkr/07.md) | 400 |
| [NEKOPARA After – Ou no Mimi ni wa Todokan](../games/krkr/08.md) | 400 |
| [Our Little Secret! Heart – Seitenkan (The Sex Chang](../games/krkr/09.md) | 400 |
| [Seitenshi ☆ Level Drain – SWAN SONG](../games/krkr/10.md) | 400 |
| [Swapping Onsen Ryokou&#126; O – VenusBlood GAIA](../games/krkr/11.md) | 400 |
| [VenusBlood HOLLOW – Zwei Trigger](../games/krkr/12.md) | 307 |

<!-- vndb:end -->

## Implementation and references

- [Technical reference](../../native-api/krkr.md)
- [Implementation](../../../crates/crysirror-krkr/src)

