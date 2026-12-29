# crysirror-effekseer

Effekseer effect playback as a shared, device-free capability: loading of
`.efkefc`/`.efk` effects, `.efkmodel` models, `.efkcurve` curves and
`.efkmat` materials, the instance simulation of the Effekseer manager,
vertex generation of the renderer bases into world-space triangles, and the
fragment stages of the 1.52 OpenGL renderer as GLSL programs with their
per-vertex varyings. Hosts project and draw the triangles themselves; RPG
Maker MZ uses it through [`crysirror-rmmv`](../crysirror-rmmv)
(`effects.rs`).

Source: a Rust port of the Effekseer 1.70e runtime (`Dev/Cpp/Effekseer`) and
renderer bases (`Dev/Cpp/EffekseerRendererCommon`), tag `170e`, commit
`92fdeb34`, MIT; see [LICENSE-Effekseer](LICENSE-Effekseer). The 1.52
runtime semantics (`Runtime::V152`), the lighting/material vertex data and
the shader generator follow Effekseer 1.52m (`cef844fb`, MIT) built with
`__EFFEKSEER_BUILD_VERSION16__`, as RPG Maker MZ's effekseer.wasm is; where
that build differs from 1.52m (the material lighting term), the shader text
the wasm generates is followed. Module comments name the original files.

| Module | Original |
| --- | --- |
| `effect` | `Effekseer.Effect.cpp` `LoadBody`, `IO/Effekseer.EfkEfcFactory.cpp`, `Model/ProceduralModelParameter.h` |
| `node` | `Effekseer.EffectNode*.cpp` loaders |
| `value`, `curve`, `transform`, `spawn`, `render_common`, `params` | `Effekseer.InternalStruct.h`, `Parameter/*`, `Effekseer.FCurves.cpp` |
| `script` | `Effekseer.InternalScript.cpp` (dynamic equations) |
| `forcefield`, `noise` | `ForceField/ForceFields.*`, `Noise/*` |
| `model`, `nurbs` | `Model/Model.cpp`, `Effekseer.Curve.h` |
| `manager` | `Effekseer.Manager.cpp`, `Effekseer.Instance*.cpp` |
| `draw` | `InstanceContainer::Draw`, the node kinds' `Rendering` |
| `manager_v152` | 1.52 `Effekseer.Instance.cpp`, `Effekseer.InstanceGroup.cpp` (lifecycle, generation, transform, track colour) |
| `render` | `Sprite/Ring/Ribbon/Track/ModelRendererBase`, `CommonUtils`, `StandardRenderer` (material state) |
| `material` | `Material/Effekseer.Material.cpp`, `Effekseer.CompiledMaterial.cpp` (1.52) |
| `material_eval` | The material vertex stage of `GLSL.h` (generic code evaluated on the CPU for `worldPositionOffset`) |
| `procedural` | `Model/ProceduralModelGenerator.cpp`, `Model/SplineGenerator.cpp` |
| `coordinate` | The left-handed conversions of `EffectNode.cpp`, `Translation.h`, `Rotation.cpp`, `SpawnMethod.h`, `EffectNodeRing.cpp` |
| `shaders` | EffekseerRendererGL standard shaders, `EffekseerMaterialCompiler/GLSL/GLSL.h` (fragment stage) |
| `math` | `SIMD::Mat43f`, `Quaternionf`, `Effekseer::SinCos` |

## Contract

- **Formats.** Binary versions up to 1710 (`version::SUPPORTED`); newer ones
  fail. A body must be read to its last byte or the load fails. Unknown node,
  parameter, colour, scalar, procedural-model and turbulence types fail.
- **Playback.** `Manager` follows the original: draw sets in handle order,
  instances in per-generation chunks of 16 (so random draws happen in the
  same sequence), groups, containers, triggers, LODs, kill rules, local and
  global force fields, dynamic equations and fades. Effects play in the
  right-handed coordinate system. Effects without a default seed take one
  from a fixed LCG (the original calls the C library's `rand()`).
  `viewer_position` (LODs, rotate-to-viewpoint) stays at the origin unless
  set, as the original's layer parameter.
- **1.52 runtime.** `Manager::set_runtime(Runtime::V152)` follows the 1.52
  core instead: one random state per effect shared by its instances,
  children generated inside their parent's update, positions evaluated from
  the living time, the old gravity/attraction and turbulence, immediate
  removal, unnormalized rotation axes and the node-level track colour. The
  1.52 core has no viewer position or LODs and no emissive scaling.
  `Effect::load_up_to` selects the newest body a runtime reads.
- **Output.** `Manager::render(handle)` returns batches in drawing order:
  world positions, RGBA8 colours, the colour-texture UV, texture path, blend
  mode, sampling, depth flags, culling and emissive scaling. Lit
  (`Lighting`) and material batches also carry each vertex's lighting frame
  as the 1.52 vertex shaders pass it on (`PackVector3DF` bytes for
  sprites, rings, ribbons and tracks; normalized rotated model vectors),
  material batches the second UV set and the instance custom data.
  `shaders::program` and `shaders::varyings` give a batch's fragment
  program (unlit, lit, or the material's generated stage), its parameter
  block and per-vertex varyings; `Manager::shading_frame` supplies the
  camera and clip transform. A material batch whose node uniform/texture
  counts differ from the material's draws nothing, as in the original; a
  material that does not load draws unlit and untextured, as the original's
  null material. Material code that offsets vertex positions
  (`worldPositionOffset`) runs on the CPU through
  `shaders::apply_world_position_offset` (`material_eval`: the generated
  straight-line GLSL subset, texture reads through a host sampler); code
  outside that subset fails visibly. Batches carry the node's depth test and
  write. Inputs the unlit/lit/material shaders do not cover are listed per
  batch (`Unsupported`) instead of approximated: distortion, alpha / blend /
  UV-distortion textures, flipbook interpolation, alpha cutoff, falloff,
  soft particles (none of which the 1.52 GL shaders read), missing models.
- **Procedural models.** `LoadedEffect::new` generates them as the original
  does while loading (`procedural::generate`): rotated profiles swept into
  meshes or ribbon strands, tilt/wave/curl noise, averaged normals and
  tangents, the colour grid with noise, the axis change and UV rectangle.
- **Coordinate system.** Right-handed by default. A left-handed manager
  (`Manager::set_coordinate_system`) plays effects loaded with
  `LoadedEffect::with_coordinate_system`, which converts their parameters as
  the original does while loading. Translation F-curves, force fields and
  model emitters flip Z at run time. Renderers negate the depth-sort front
  and the lighting-frame normals, and mirror model matrices in Z. Checked
  on the 1.70e runtime; MZ's context is right-handed.
- **Not implemented.** The refraction pass (it needs a background texture;
  the 1.52 renderer skips it without one), sound playback (requests are
  queued by `take_sounds` for hosts) and `UpdateHandleToMoveToFrame`.

## Validation

`cargo test --release -p crysirror-effekseer`. The sample tests read the
Effekseer repository's sample effects and its TestData submodule from
`local/reference/` (not distributed) and pass vacuously without them: every
runtime sample loads completely; six development-format files the 1.70e
runtime cannot read either are listed and must fail; every sample plays on
the 1.52 runtime; every material outside the later `Materials_17` format
loads, and those offsetting positions evaluate.
`examples/efk_dump.rs` and `examples/efk_vdump.rs` print the renderer
parameters and vertices in the format of the local reference harness used
there.

Platforms: pure Rust without device or platform dependencies; compiled
on desktop only. Drawing the `shaders` programs needs runtime shader
translation. The Switch build cooks the fixed unlit/lit programs ahead of
time; material programs and the PS Vita backend have no path.
