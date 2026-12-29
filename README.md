<p align="center">
  <img src="icon/crysirror.svg" width="160" height="160" alt="CrySirror logo">
</p>

<h1 align="center">CrySirror</h1>

<p align="center">A data-driven Rust 3D engine with JS/TS scripting, native VN compatibility and MCP tools.</p>

CrySirror provides shared rendering, physics, animation, audio, text, UI and asset
systems for building games. Scenes and behaviours can be described as data or
controlled through Rust and JavaScript/TypeScript APIs. The desktop host uses
**wgpu + winit**, targeting Windows, Linux and macOS.

[Pre-release downloads](https://github.com/xmoezzz/CrySirror/releases/tag/pre-release) · [Packaging](docs/NATIVE_PACKAGING.md)

## Capabilities

| System | Features |
| --- | --- |
| 3D rendering | PBR/HDR, image-based lighting, local lights and shadows, fog, SSAO, TAA, bloom and tone mapping. |
| Ray tracing | Hardware ray queries, dynamic BLAS/TLAS, alpha-tested shadows, soft shadows, glossy reflections and diffuse GI on supported devices. |
| World and animation | Entity hierarchies, transforms, skeletal animation, blending, animation graphs and level sequences. |
| Physics | Rapier 3D rigid bodies, colliders, CCD, joints, character control, queries and collision events. |
| Visual effects | Modular CPU/GPU particles, sprite/mesh/ribbon rendering, sub-emitters and flipbooks. |
| 2D and UI | Retained layers and canvases, transforms, clipping, blending, filters, transitions, widgets and menus. |
| Text | Font resources/fallback, shaping, bidi, rich text, ruby, vertical layout, outlines/shadows and typewriter reveal. |
| Audio | SFX pools, music streaming, buses/ducking, fades, 3D spatial processing, acoustic BVHs, HRTF, reverb and early reflections. |
| Assets | glTF/GLB, FBX, PMX and VRM import; archive mounts, native image/audio/video codecs and asynchronous preparation. |
| Scripting and tools | Boa + Oxc JS/TS lifecycle scripts, data-driven projects, profiling and MCP project operations. |

[Engine systems](docs/ENGINE_SYSTEMS.md) · [Rendering and frame pipeline](docs/FRAME_PIPELINE.md) · [Resource formats](docs/RESOURCES.md)

## APIs

Rust callers, JS/TS behaviours and native adapters use the same engine services
and engine-owned resources.

| Entry point | Documentation |
| --- | --- |
| Engine classes and commands — World/Entity, Layers/Canvases, Text, Audio, Physics and Vfx | [API reference](docs/api/api.json) |
| JavaScript / TypeScript bindings | [TypeScript declarations](docs/api/crysirror.d.ts) |
| Rust application lifecycle and public engine facade | [crysirror-engine](crates/crysirror-engine/src/lib.rs) |
| Machine-readable API schema | [api.json](docs/api/api.json) |
| MCP inspection, validation, editing, shader checks, trace, capture and packaging | [MCP tools](docs/MCP.md) |
| Offline TS/JS scene recipes | [Authoring guide](docs/AUTHORING.md) |

## Supported game engines

Open an installed game with `crysirror play "/path/to/game"`. Select an engine
to find games, VNDB links and the furthest point verified in CrySirror.

| A–Cr | Cu–N | N–Si | So–Y |
| --- | --- | --- | --- |
| [AliceSoft System 1 to 3.0](docs/wiki/engines/system3.md), [3.5 to 3.9](docs/wiki/engines/system35.md), [System 4](docs/wiki/engines/system4.md) | [Custom Maid 3D 2](docs/wiki/engines/cm3d2.md) | [N-System](docs/wiki/engines/nsystem.md) | [SoftPAL](docs/wiki/engines/softpal.md) |
| [AmanatsuLocation](docs/wiki/engines/amanatsu.md) | [Custom Order Maid 3D 2](docs/wiki/engines/com3d2.md) | [Pasture / Prison](docs/wiki/engines/pasture.md) | [SRPG Studio](docs/wiki/engines/srpgstudio.md) |
| [Aoi / AGS](docs/wiki/engines/aoi.md) | [elf AI5 / AI5WIN / AIWIN / AI6WIN](docs/wiki/engines/ai5win.md) | [QLIE](docs/wiki/engines/qlie.md) | [SugarPot](docs/wiki/engines/sugarpot.md) |
| [Artemis](docs/wiki/engines/artemis.md) | [EntisGLS](docs/wiki/engines/entisgls.md) / [Entis GDS 1](docs/wiki/engines/entisgls.md#entis-gds-1) | [RealLive](docs/wiki/engines/reallive.md) | [System-NNN](docs/wiki/engines/system-nnn.md) |
| [AVG32](docs/wiki/engines/avg32.md) | [ExHibit](docs/wiki/engines/exhibit.md) | [Ren'Py](docs/wiki/engines/renpy.md) | [TyranoScript](docs/wiki/engines/tyrano.md) |
| [BGI / Ethornell](docs/wiki/engines/bgi.md) | [Flash](docs/wiki/engines/flash.md) | [RFVP / FAVORITE View Point](docs/wiki/engines/rfvp.md) | [Unity](docs/wiki/engines/unity.md) |
| [Bishop / BSXX](docs/wiki/engines/bishop.md) | [ILLUSION (AI2)](docs/wiki/engines/illusion.md) | [RPG Maker 2000 / 2003](docs/wiki/engines/rpg2k.md) | [Visual Novel Maker](docs/wiki/engines/vnm.md) |
| [CatSystem2](docs/wiki/engines/catsystem2.md) | [KID](docs/wiki/engines/kid.md) | [RPG Maker MV / MZ](docs/wiki/engines/rmmv.md) | [WillPlus / AdvHD](docs/wiki/engines/willplus.md) |
| [Circus](docs/wiki/engines/circus.md) | [KiriKiri / TJS / KAG](docs/wiki/engines/krkr.md) | [RPG Maker XP / VX / VX Ace](docs/wiki/engines/rgss.md) | [WOLF RPG Editor](docs/wiki/engines/wolf.md) |
| [CMVS / CVNS](docs/wiki/engines/cmvs.md) | [Leaf](docs/wiki/engines/leaf.md) | [RScript](docs/wiki/engines/rscript.md) | [YU-RIS / ERIS](docs/wiki/engines/yuris.md) |
| [Cocos2d](docs/wiki/engines/cocos2d.md) | [LiveMaker](docs/wiki/engines/livemaker.md) | [Siglus](docs/wiki/engines/siglus.md) |  |
| [CrySirror Script v1](docs/wiki/engines/crysirror-script-v1.md) | [LUCA System](docs/wiki/engines/luca.md) | [Silky MES](docs/wiki/engines/silky.md) |  |
|  | [MAGES.](docs/wiki/engines/mages.md) |  |  |
|  | [Majiro](docs/wiki/engines/majiro.md) |  |  |
|  | [Malie](docs/wiki/engines/malie.md) |  |  |
|  | [minori](docs/wiki/engines/minori.md) |  |  |
|  | [N2System](docs/wiki/engines/n2system.md) |  |  |
|  | [Naughty Dog / Uncharted](docs/wiki/engines/naughty-dog.md) |  |  |
|  | [NScripter](docs/wiki/engines/nscripter.md) |  |  |

## Try CrySirror

Requires Rust 1.95 or newer and the platform's graphics/input/audio libraries.

```sh
cargo build --release --locked
./target/release/crysirror run examples/desktop/systems.json --no-audio
./target/release/crysirror play /path/to/game
```

The desktop build includes the native adapters and format providers. Installed
games are detected and mounted in place. See the [desktop guide](docs/DESKTOP_API.md)
for launch options, headless rendering and project setup.

Games can also be opened from `smb://server/share/game` or `nfs://server/export/game`
with on-demand network reads and local saves; see [SMB](docs/DESKTOP_API.md#games-on-an-smb-share)
and [NFS launch options](docs/DESKTOP_API.md#games-on-an-nfs-export).

[Native application packages](docs/NATIVE_PACKAGING.md) describe the macOS app, iOS and Android frontends and their local Release build commands.

[Documentation](docs/README.md) · [Architecture](docs/ARCHITECTURE.md)

## License

CrySirror-authored code uses MPL-2.0. Adopted and third-party components retain
their applicable licenses. See the root [LICENSE](LICENSE) and the notices
alongside each component's source.
