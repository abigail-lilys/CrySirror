# 0025: Authored reflection probes and GoW III environment cubemaps

Status: accepted.

## Context

GoW III materials bind a texture at sampler slot 22 that was previously
unmapped. Inspecting the OLY100 WAD (tool output, not guessed) shows:
- 4 distinct slot-22 textures across 384 material bindings. One texture
  serves 339 materials, one serves 36, and the last two serve 5 and 4.
- All four have DDS caps2 0xFE00 (cubemap, all six faces), 128², DXT5,
  8 mips inline. The payload equals six face-major mip chains
  (6 × 21872 + 204 header = 131436 bytes).
- The dominant cube shows the OLY100 hall itself: dome, statue, and the
  round floor with its blue centre.
- Decoded alpha is 0 everywhere and is not interpreted.

## Decision

- **Authored probes.** `ReflectionProbeSpec` gains `source` (a relative
  equirect Radiance `.hdr` asset) and `parallax` (default true; false gives
  infinitely distant reflections). A sourced probe skips the engine capture.
  Its image gets the same box-filtered mip chain and GGX prefilter as the
  environment (shared `equirect_levels`/`upload_levels`, refactored out of
  the environment loader). Slot bookkeeping keys sourced probes by
  `source:<client>:<asset>`.
- **`tools/gow3_cubemaps.py`.**
  - Splits each slot-22 cube into six DDS faces, normalizing the native
    header flags as `dds_preview` does, and decodes them with the engine
    codec (`transcode`).
  - Verifies the D3D face order and orientation from content: the mean
    colour difference across all 12 cube edges must be below 2/3 of the best
    of 20 permuted face orders. Otherwise it refuses.
  - Writes a 512×256 equirect `.hdr` with the engine prefilter's direction
    convention, treating colour as sRGB LDR.
  - A global mirror of the whole cube is not detectable by seams and is
    reported as unverified.
  - Output stays outside the repository.

## Gaps

- Per-material cubemap selection (a material-level reflection override).
- The capture positions of the native cubes are unknown, so no box
  parallax.
- The alpha channel and possible HDR scale of native cubes.
- `TX93C2CE91` is not converted.
