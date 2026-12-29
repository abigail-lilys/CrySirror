# CrySirror documentation

Start with the [Engine Wiki](wiki/README.md) for a specific engine. Each page
points to the source and dated validation instead of repeating a project-wide
coverage table. A registered adapter or bound API is not a tested game.

## Play games

| Topic | Guide |
| --- | --- |
| Start a game, choose fonts and save locations, or use network storage | [Desktop player](DESKTOP_API.md) |
| Find an adapter, launch guide or native reference | [Engine Wiki](wiki/README.md) |
| Archive formats and KiriKiri automatic decryption | [Software heritage](SOFTWARE_HERITAGE.md) |
| KAG scenarios, graphics extensions, movies and supported DLL interfaces | [KiriKiri plug-ins](KIRIKIRI.md#plug-in-compatibility) |
| BGI installed-game and installation-media directories | [BGI / Ethornell](BGI.md) |
| macOS, iOS and Android application packages | [Native applications](NATIVE_PACKAGING.md) |

## Engine APIs and authoring

| Topic | Guide |
| --- | --- |
| Engine classes, properties and commands | [api.json](api/api.json), [crysirror.d.ts](api/crysirror.d.ts) |
| JavaScript / TypeScript bindings | [TypeScript declarations](api/crysirror.d.ts) |
| Machine-readable API definitions | [api.json](api/api.json) |
| World, layers, UI, text and audio | [Engine systems](ENGINE_SYSTEMS.md) |
| Scene recipes and behaviours | [TS/JS authoring](AUTHORING.md) |
| MCP project tools | [MCP](MCP.md) |
| Images, archives, audio and video formats | [Resources](RESOURCES.md) |
| Image processing and composition | [Bitmap operations](BITMAPS.md) |
| Rigid bodies, collision and character control | [Physics](PHYSICS.md) |
| Rendering, streaming and profiling | [Frame pipeline](FRAME_PIPELINE.md) |
| Project imports | [Local imports](LOCAL_GAME_IMPORT.md) |

## Embedding and development

- [Architecture and data ownership](ARCHITECTURE.md)
- [Asynchronous services](ASYNC_SERVICES.md)
- [Memory budgets and resource ownership](MEMORY_MANAGEMENT.md)
- [NFS/SMB storage, readers and cache ownership](NETWORK_STORAGE.md)
- [PS Vita characteristics](../platform/psv/PLATFORM.md) / [Switch characteristics](../platform/switch/PLATFORM.md)
- [Engine integration contracts](ENGINE_ONBOARDING.md)
- [Native opcode and syscall implementation lists](native-api/README.md)
- [Integrated engines: upstream versions, local changes and rendering](INTEGRATED_ENGINES.md)
- [Framework saves](SAVE_FORMAT.md)
- [Original save restoration contract](adr/0099-staged-original-save-restore.md)
- [Platform lifecycle and packaging](NATIVE_PACKAGING.md)
- [Game child-window visual and interaction design](design/IN_GAME_WINDOWS.md)
- [RealLive adapter APIs](native-api/reallive.md)
- [API reference generation](api/README.md)
- [Architecture decisions](adr/README.md)
- [Application icons](../icon/README.md)
