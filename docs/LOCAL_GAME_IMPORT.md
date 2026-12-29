# Local God of War III / Ashen Vow import trial

Latest GoW follow-up (2026-11-04): native character geometry and rigid attachments
now load as a static bind-pose preview. One OLY100 scene + Kratos regression pack
is retained under `local/work/gow3/scene-character-regression`; the full disc and
old intermediate material were pruned with owner authorization. See
character loading, current limits and validation.
The dated commands below describe historical inputs/paths that may no longer
exist after that cleanup.

Executed on 2026-10-25, macOS arm64, Apple M5 / Metal. These are offline
asset-conversion tools feeding CrySirror's existing desktop renderer. The
original Windows/PS3 executables were not run. This adds no console backend.
User files in Downloads were read only. All extracted assets, recovered schemas,
converted scenes and screenshots remain under the gitignored `local/` directory (see local/README.md), outside
this source export. The checked-in evidence contains metadata and test logs.

## Implemented tools and reproducibility

- `ue-import schemas <shipping.exe> <output.usmap>`: export the existing
  reflection recovery into standard uncompressed v4 schemas. Byte-enum metadata,
  inheritance, static-array dimensions, nested types and explicit enum values
  are retained. Two new Rust tests verify encoding/decoding.
- `tools/ue_scene_bridge`: developer-only C# exporter over an external pinned
  CUE4Parse checkout. It does not add .NET or CUE4Parse to the Rust player.
- `tools/ue_preview.py`: convert bridge geometry, optional base-color textures
  and instance data into a glTF plus an executable CrySirror preview project.
- `tools/psarc.py`: bounded read-only PSARC 1.4/zlib listing and selected-file
  extraction. Output is explicit, external to the source tree, staged and
  published without replacing existing files. It never auto-extracts archive
  paths, which may have an absolute-path flag.
- `tools/gow3_wad.py`: bounded inspection of the observed PS3 big-endian WAD
  record framing. Tags remain opaque. This does not decode meshes, EDGE streams,
  textures or level placement. Unknown level blocks fail with offsets/context.

External references inspected in full checkouts:

- [CUE4Parse](https://github.com/FabianFG/CUE4Parse/tree/460fc477bad0f9db3cfc387365a6699ee246377e),
  Apache-2.0, commit `460fc477bad0f9db3cfc387365a6699ee246377e`.
  Its core and texture-conversion libraries run externally with managed
  decompression/texture decoding. Native CMake builds are disabled.
- [psarc-tool](https://github.com/AlexAltea/psarc-tool/tree/9e8e2e5ce4c58155e8be06c812cd72794997f396),
  commit `9e8e2e5ce4c58155e8be06c812cd72794997f396`, inspected as a format
  reference. No implementation was copied or linked. The new Python reader
  uses the observed big-endian TOC and per-block size table.

On this machine .NET SDK 10.0.402 is installed only in
`local/toolchains/dotnet`, with no PATH/system changes. Build products and
NuGet dependencies are external. The upstream .NET build reports warnings;
this is a local developer trial, not a vetted distributable dependency bundle.

The executed workflow, with the external references already at those revisions:

```sh
cargo build --release -p crysirror-ue-import

target/release/ue-import schemas \
  "$HOME/Downloads/ashen-vow-windows-demo/Portfolio/Binaries/Win64/Portfolio-Win64-Shipping.exe" \
  "local/work/ashen/recovered.usmap"

# Keep .NET's intermediate products outside the source export.
mkdir -p "local/work/ashen/bridge"
cp tools/ue_scene_bridge/Program.cs tools/ue_scene_bridge/Bridge.csproj \
  "local/work/ashen/bridge/"
"local/toolchains/dotnet/dotnet" build \
  "local/work/ashen/bridge/Bridge.csproj" -c Release \
  -p:CUE4PARSE_SKIP_NATIVE=true \
  -p:Cue4ParseRoot="local/reference/CUE4Parse"

"local/toolchains/dotnet/dotnet" \
  "local/work/ashen/bridge/bin/Release/net10.0/Bridge.dll" \
  "$HOME/Downloads/ashen-vow-windows-demo/Portfolio/Content/Paks" \
  "local/work/ashen/recovered.usmap" \
  Portfolio/Content/Maps/FantasyCastle/Map/L_FantasyCastle \
  "local/work/ashen/castle-textured"

python3 tools/ue_preview.py \
  "local/work/ashen/castle-textured" \
  "local/work/ashen/castle-textured-preview" \
  --eye 110 85 85 --target -30 25 -65 \
  --omit-mesh /Game/Maps/FantasyCastle/Meshes/SM_Fog_Plane.SM_Fog_Plane

target/release/crysirror render \
  "local/work/ashen/castle-textured-preview/project.json" \
  --script "local/work/ashen/castle-textured-preview/preview.ts" \
  --frames 1 \
  --output "local/work/ashen/castle-textured-preview/castle.png" \
  --data-dir "local/work/ashen/castle-textured-preview/state"
```

For God of War III the supplied extracted `PS3_GAME/USRDIR` directory was used;
the redundant 37 GB ISO did not need to be mounted or modified. For example:

```sh
python3 tools/psarc.py list \
  "$HOME/Downloads/God of War III (Japan)/God of War III (Japan)/PS3_GAME/USRDIR/RES.PSARC"
python3 tools/psarc.py extract \
  "$HOME/Downloads/God of War III (Japan)/God of War III (Japan)/PS3_GAME/USRDIR/RES.PSARC" \
  --entry /WAD/PS3_BE/R_HERO00.WAD \
  --output "local/work/gow3/another-hero.wad"
python3 tools/gow3_wad.py "local/work/gow3/another-hero.wad"
```

