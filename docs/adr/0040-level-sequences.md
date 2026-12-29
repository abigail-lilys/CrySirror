# 0040: Level sequences

Status: accepted.

## Context

Animated level objects require sequence playback. The inspected GoW III WAD has 332
ANM-related records, for example `ANM_chainl1`, `ANM_gearplatupcd`,
`ANM_sparkleflame1` and `ANM_screenshaker` (kind `0x00010034`). Inspection
of `ANM_sparkleflame1` shows:
- a 1/30 s frame step (`0x3d088889`);
- half-float channel data;
- channel descriptor tables;
- the level-space position (155.4, −24.8, −314.8).

The binding of these records to mesh nodes and the compression are not
decoded, and guessing them is not allowed. The engine still
lacked the generic tool a level needs to move: a keyed timeline over the
camera, transforms and lights, like UE Level Sequences or Unity Timeline.

## Decision

- **`crysirror-scene::sequence`.** A `SequenceSpec` has a duration,
  looping, a speed of 0..16, an optional camera track, entity tracks and
  events.
  - Camera keys hold eye, target and an optional fov, with optional shake
    noise.
  - Track properties are translation, rotation, scale, light intensity,
    light colour, light range and visible.
  - Interpolation is linear, step, smooth, or a spline: cubic Hermite with
    Catmull-Rom tangents for uneven key spacing.
  - Optional smooth value noise (amplitude, frequency, seed) adds flicker,
    sway or shake.
  - Events fire when their time is crossed, including over loop wraps.
- **World state.**
  - `WorldCommand::PlaySequence {name, sequence, start_ms}` and
    `StopSequence`.
  - Up to 32 sequences per client, stored in `ClientWorld`.
  - Sequences advance on the fixed 16 ms step, hold while the client is
    paused, and are saved and validated.
  - Tracks write entity transforms and light fields. Camera tracks write
    the shared view camera, so playing a camera sequence requires a camera
    to be set.
  - Light tracks on entities without lights, and missing entities, fail at
    submit.
- **API.** `World.playSequence`, `stopSequence`, `sequenceStatus` and
  `sequenceEvents` (events are consumed when read). Mirrored in
  `tools/engine_schema.py`.
- **Desktop.** `render --movie-frames N --movie-dir D` writes N consecutive
  frames with one renderer, so caches and history carry over as in a
  running game.

## Gaps

- Decode GoW ANM: the channel layout, compression and node binding. Then
  map native animations onto sequences or skeletal clips.
- More track kinds: material parameters, particles on/off, audio cues,
  sub-sequences and blending between sequences.
- An editor or curve tools. Sequences are data only.
