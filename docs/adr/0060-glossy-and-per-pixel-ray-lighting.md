# 0060: Glossy reflections and per-pixel ray-traced diffuse GI

Status: accepted.

## Decision

- `Environment.reflections.ray_traced` traces GGX-distributed reflection rays
  using material roughness from the existing prepass. `ray_samples` (default
  16, 1–64) bounds work; exact mirrors use one ray. The output is a normalized
  NdotL-weighted split-sum prefilter with hit coverage. The forward BRDF LUT
  applies Fresnel/Smith once, as for the prefiltered environment. This is a
  glossy radiance estimate, not a full microfacet path tracer. Native glossy
  reflections survive beyond the old screen-space roughness fade.
- `Environment.ray_traced_gi = { samples: 8, max_distance: 30, intensity: 1 }`
  enables diffuse GI at every opaque/alpha-tested visible pixel. `samples`
  is bounded to 1–64. Cosine-weighted hemisphere rays integrate hit radiance
  and the actual environment on misses. It requires the explicit hardware
  rendering path; it does not silently substitute raster or probe GI.
- **Binding budget:** the existing SSR sampled texture becomes a two-layer
  array: layer 0 is specular radiance/coverage, layer 1 diffuse irradiance.
  Both have separate 2D render/storage views. The PBR stage still uses the
  same 16 sampled-texture bindings. Captures disable both screen contributions
  so reflection and GI probe captures do not recursively sample the screen.
- The shared RT hit-lighting helper reads the existing uploaded `GpuLight`
  buffer, independent of camera cluster lists. It evaluates point/spot,
  rectangle and volume-light attenuation using the engine's light semantics;
  finite emitters use a visibility ray from the bounce point. Reflection,
  per-pixel diffuse and probe GI use this one helper. The existing 4096-light
  upload budget still applies; performance scales with the lights and rays.
- Probe bounce reads use an immutable GPU copy taken before the whole update
  (including all job chunks). Workgroups write the current volume but never
  read each other's in-flight writes. GI history is renderer-owned, transient
  and reused; no GPU handles enter project/save data.
- RT capability negotiation now requests **six** storage buffers per shader
  stage, only after checking the adapter's actual limit. This is reported with
  other RT limits. The raster path retains the downlevel baseline.
- Hit normals use the inverse-transpose transform for nonuniform scales.
  Environment intensity scales the sky radiance; it no longer extinguishes
  absolute local reflection-probe/RT radiance when set to zero.

## Ownership and scheduling

All resources and operations belong to CrySirror and work without a VM. The
frame owner encodes AS preparation, probe refresh, screen-ray computation and
forward sampling in explicit dependency order on the GPU queue. CPU workers
never own a device pointer. No CPU/GPU join was added to interactive rendering;
readbacks and timestamp completion fences are confined to explicit offline
validation/benchmark calls.

## Limits

Per-pixel GI currently estimates one diffuse bounce; the existing probe path
accumulates additional diffuse bounces over sweeps. Offscreen hit shading uses
baked base colour, constant emission, direct sun/local lights and SH ambient;
normal maps, emissive textures, hit specular BSDFs, transmission and blended
surfaces are still outside that profile. The screen rays use geometric normals.
The material atlas remains 128² per tile. There is no dedicated diffuse-GI or
glossy denoiser yet; default TAA may filter their final contribution. The fixed
stratified sequence is stable across captures, with Monte Carlo noise remaining
at low sample counts. Enabling per-pixel GI replaces the visible surface's probe
irradiance rather than adding both and double-counting diffuse energy.
