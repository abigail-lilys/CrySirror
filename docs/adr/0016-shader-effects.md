# 0016: Preset effects and developer surface shaders

Status: accepted.

The material system (ADR 0015) supports reusable shader presets, including fog,
and developer-authored surface shaders through shared preset data and a
client-scoped code-asset reference. Source-game material names and graphs remain
outside the renderer's common contract.

## Implementation

`crysirror-scene::effect::ShaderEffect` is validated safe CPU data. The optional
`Material.effect` field preserves the earlier material/snapshot identity when
absent. Presets have bounded numeric parameters and reject unknown fields/kinds:

| Preset | Behavior | Parameters |
|---|---|---|
| fog | Moving two-octave UV noise, density coverage, smooth sheet edges | density, noise_scale, speed, edge_fade |
| fresnel | View-dependent edge emission | power, intensity |
| dissolve | World-space noise coverage and glowing surviving edges | threshold, edge_width, edge_color |

Fog requires blend/additive/premultiplied; dissolve requires mask or transparency.
Unlit, base RGBA, independent opacity and opaque-depth fade compose with presets
through the same material contract. Fog needs authored UVs and is a sheet/surface
shader, not global height/volumetric fog or an original UE shader reconstruction.

Custom data is `{kind:"custom",asset:"fx/effect.wgsl",parameters:[[...],...]} `:
a canonical WGSL path and four vec4 values. No inline source, GPU object, compiled
pipeline or executable pointer enters project/VM/save data. The source is a
separate developer code asset. All reads and GPU cache identities include the
client; the same filename can refer to different code in two client roots.

The hook is `fn crysirror_surface(i: SurfaceInput) -> SurfaceOutput`. ABI v1
supplies sampled linear material inputs, transformed UV0, world position/normal,
view direction, simulation seconds and parameters. It returns color/opacity,
emission, roughness and metallic. Textures are sampled by the engine beforehand;
lighting, alpha mode, cutoff, skinning and blending stay engine-owned. Unlit
materials can supply direct custom colors. See the self-authored
[example and ABI guide](../../examples/shader-effects/README.md).

Color, depth prepass and shadow call the **same** sampling/hook implementation,
using the main camera and world time. Custom alpha/dissolve masks therefore also
cut holes in depth and shadows. Shadow uniforms now carry camera/time alongside
the cascade matrix. Static/skinned and single/two-sided pipeline variants share
one builder. Transparent draw order and HDR/TAA policies from ADR 0015 remain.

`crysirror-wgpu::effect` parses and validates WGSL using pinned Naga 0.20.0
(the existing wgpu generation), validates the public ABI and all three assembled
stages, and returns source/stage diagnostics. Entry points and global variables/
resource bindings are rejected in custom modules. Pure helper functions and
constants are supported. Wrong signatures and engine-name collisions fail the
assembled-stage check. Renderer pipeline creation uses a wgpu validation error
scope, reporting failures with the client and source path.

Limits: 65,536 source bytes, 64 functions and 256 types (including ABI types/
helpers), 32 custom modules per renderer. Modules and source bytes are cached
for the host session; restart to pick up edits. There is no hot reload, shader
graph, arbitrary vertex/fullscreen/compute replacement or custom resource binding
interface. The resource/ABI validation does not impose a GPU execution-time budget.
Initial compilation is synchronous; no asynchronous compilation/performance claim.

Rust, JSON projects, `Entity.setMaterial`, JS/TS and snapshots use the same
material data. Save/restore tests now include preset/custom parameters and paths.
Python validation/inventory supports effect assets, widget material changes and
declared model/scene assets. The sample GLB is self-contained; inventory does
not recursively discover arbitrary glTF dependencies. The UE preview profile
also explicitly copies developer shader assets into the output capability root.
No shader source is embedded into runtime world data.

New developer tools:

- `crysirror shader-check <project> --client <name> --asset <file.wgsl>` resolves
  the same project/client capability roots and checks all three stages without
  creating a GPU, window or VM/save directories.
- MCP `shader_validate` exposes that read-only check. `project_validate` still
  validates data/declared files; shader compilation is a separate operation.
  Captures perform the actual device compilation and rendering.
