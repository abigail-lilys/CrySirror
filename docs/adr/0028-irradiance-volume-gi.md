# 0028: Dynamic diffuse GI with rasterized irradiance probes

Status: accepted.

## Context

Indirect diffuse light came only from the global environment SH. That is
wrong in every interior: emissive surfaces and local lights do not light
their surroundings, and a room is lit by a sky it cannot see. UE5 solves this
with Lumen. Our first step is an independently implemented, dynamically
refreshed irradiance volume. It reuses the reflection-capture rendering
(ADR 0024), needs no ray tracing hardware, and adds no bind group slots.

## Decision

- **Component.** `EntitySpec.irradiance_volume = {extent, counts = [8,4,8],
  intensity = 1, probes_per_frame = 8, revision}`, at most 4096 probes.
  - Commands and script: `WorldCommand::SetIrradianceVolume`, spawn field
    `irradianceVolume`, `Entity.setIrradianceVolume`, property
    `irradianceVolume`.
  - Validated, and mirrored in `tools/engine_schema.py`.
  - The renderer uses the first volume by key.
- **Probes.**
  - A regular grid including the box corners.
  - Each frame `probes_per_frame` probes are refreshed round-robin. Each one
    renders the six 128² capture faces with the full forward shading: local
    lights, emissive, sky and the volume itself. Because each refresh reads
    the previous result, bounces accumulate.
  - `gi_project.wgsl` projects the faces (every 4th texel, weighted by solid
    angle) onto L1 SH and convolves them to irradiance (A0 = π, A1 = 2π/3).
- **Storage.** A third section of the binding-12 shadow-data buffer, after
  the tile matrices and the VSM page table: four vec4 per probe (r, g, b and
  a valid flag). It is cleared when the volume or its revision changes.
- **Shading.** `gi_irradiance` uses trilinear interpolation over valid
  probes with a backface weight `((dot(dir,n)+1)/2)² + 0.2`. Positions are
  clamped into the volume, so walls and floors on its boundary get GI. The
  result fades to the environment SH over one cell outside the volume. The
  volume holds absolute irradiance, so the environment intensity scales only
  the fallback and the specular IBL term.
- Captures render at least 3 refreshes per probe, capped at 64 frames.

## Visibility, classification and refresh cost

- **Capture output.** Irradiance captures set `misc.w`.
  - Opaque surfaces then write the hit distance to alpha, negative for back
    faces; back faces write no radiance.
  - The sky writes 0, which counts as a miss.
  - Captures draw every opaque primitive double-sided so that back faces
    become visible. A legitimately double-sided material seen from behind
    therefore also counts as a back face.
- **Visibility.** `gi_project.wgsl` stores 8×8 octahedral distance moments
  per probe: (mean, mean²) over 4×4 directions per texel. Misses and
  distances are clamped to twice the cell diagonal. The data is in a fourth
  binding-12 section after the probe states (`GI_VIS`, 512 B per probe).
- **Shading.** `gi_irradiance` biases the point by
  `(0.2·n + 0.8·v)·0.3·min cell` and samples the moments bilinearly, with
  octahedral border wrapping. It multiplies the probe weight by the cubed
  Chebyshev bound when the point is farther than the mean. It then crushes
  weights below 0.2, as in DDGI. `IrradianceVolumeSpec.visibility = false`
  restores the unclassified behaviour.
- **Classification.** Probes whose solid-angle-weighted back-face fraction
  exceeds 0.25 are marked unusable and skipped by the interpolation. Probes
  are not relocated.
- **Cost.**
  - Irradiance faces are 32² (`probes::GI_FACE`), down from 128².
  - Draws whose bounding sphere is outside a 90° face frustum are skipped.
  - Each sweep refreshes probes in order of distance to the camera.
  - After three complete sweeps without a change to lights, static object
    transforms, material overrides, the sun or the environment, the rate
    drops to `idle_probes_per_frame` (default 0). A sweep that was in
    progress during a change does not count. Skinned meshes are excluded
    from the change hash.
  - The capture MSAA targets now store instead of discarding. With
    Discard, wgpu 0.20's per-encoder discard tracking rescanned its growing
    list on every pass, so capture passes cost O(n²) per frame. Sampling
    the OLY100 run found this was the main CPU cost.
- `PbrRenderer::gi_stats()` (probes, refreshed, totals, sweeps, converged)
  is reported by the desktop `render` JSON. `debug_gi_probe_states()` reads
  the per-probe states back for tests.
- Capture warm-up is now the maximum of the TAA, SSR, GI and VSM needs. It
  was previously the first matching rule, which let TAA cap GI at 16
  frames.

### Remaining

- Probe relocation; back-face handling for double-sided materials.
- Sun shadows in captures (see above).
- Per-probe coarse LOD cuts. Captures still draw the camera's unculled
  cluster cut, which is the main remaining cost.
- Surface cache, SDF or hardware tracing; specular GI.
