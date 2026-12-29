# LiveMaker native adapter

[Command and function tables](../../docs/native-api/livemaker.md).

Onboarding mode: **adopt** (ADR 0102). This crate owns the LiveMaker chart
VM: the `*.lpb` project, `*.lsb` command lists, embedded `TpWord` scenario
text, `TLiveParser` expressions, variables, the call stack and the component
objects. Pixels, text, layers and audio go through shared CrySirror services.
No original executable is executed.

The crate is GPL-3.0-or-later because its binary layouts are translated from
pylivemaker (GPL-3.0-or-later). Provenance is in [SOURCE.json](SOURCE.json);
known gaps are on the [wiki page](../../docs/wiki/engines/livemaker.md#known-gaps).

## Evidence base

The binary layouts follow pylivemaker. The current semantic evidence includes the LiveNovel manual, static analysis of the 102 Processing v1.02 executable, and compiled charts from that project and [Shigatsu Youka](https://vndb.org/v27916). Code comments identify native addresses and inferences. The command and function inventory links to the dated verification record.

## Profiles

| Item | Supported | Detection |
| --- | --- | --- |
| Archive | `vf` directory versions 100..=102 (LiveMaker 3 name/offset keystream), compression 0..=3 | `livemaker/vf` in `crysirror-formats-arc` |
| Archive placement | executable + `lv` trailer, standalone `*.dat`, `*.ext` index + `*.dat`, split parts `*.001..*.099` at 1 GiB | launch `detect/livemaker.rs` |
| Chart (`*.lsb`) | versions 103..=117 (LiveMaker 2: 103..=116, LiveMaker 3: 117), with every version gate on the serialized fields | `Script::parse` |
| Project (`*.lpb`) | versions 103..=117 | `Project::parse` |
| Scenario text (`TpWord`) | versions 100..=105 | `TpWord::parse` |
| Images | `Gale100`..`Gale107`, `GaleX200` (frame 0, compression 0..=2) | `livemaker/gal`, `livemaker/galx` |

Other versions are rejected by name.

## Layout

- `lsb.rs` — LSB/LPB readers: all 64 command types, operands, 80-bit floats.
- `tpword.rs` — `TpWord` decorators, conditions, links and body entries.
- `expr.rs` — expression evaluation and the 171-entry `OpeFuncType` table.
- `props.rs` — `PR_*` property ids (0x00..=0xAD).
- `vm.rs` — `Machine`: frames, globals/locals, structured control flow,
  component objects, message boxes, waits and input-raised handlers.
- `lcm.rs` — LiveCinema timelines: image, label, box and sound tracks with
  rotation, zoom, clip and chained keys.
- `wipe.rs` — the 39 Flip wipes: static rules for the shared rule
  crossfade, per-frame masks (mask filter, additive/subtractive colour),
  layer programs (Ripple, Twist), pieces of the outgoing/incoming scene
  (UV crop, transform, distortion, solid colour) and scene images captured
  at the wipe start through the shared presenter (Crack, Blur; the blur is
  the shared `box_blur_clipped`).
- `native_save.rs` — `save.dat` entries: the status stream
  (`STATUSSAVEDATA`) and the shared VF archive container.
- `fire.rs` — TLiveFire heat buffer (FireNew), uploaded as an image.
- `particle.rs` — TLiveParticle emitter and the four particle motions;
  particles show the SOURCE picture or play a LiveMotion (`*.lmt`).
- `mes_layout.rs` — message box layout: measured wrapping, coloured runs,
  ruby above runs, inline images.
- `adapter.rs` — `LiveMakerVm` (`VmAdapter`): worker boot, objects to layers,
  sounds to audio channels, flips, WaveNew as a distorted backdrop,
  afterimages (BLURSPAN/BLURDELAY) and BRIGHTNESS.

## Launch and configuration

`crysirror play <game>` finds the archive (executable, `.dat`, `.ext`) and
mounts it in place at `__livemaker/<stem>`. The project is the single `*.lpb`
entry; its `init_lsb` is the first chart. Client config:
`{project, assets, canvas, font}`, where `assets` maps lower-case logical
paths to mounted paths. Script resource names are matched without case and,
when they have no extension, against `gal/galx/png/jpg/bmp/ogg/wav/mp3/wma/mid`
(inferred).

The configured canvas and project properties determine the scene size. Chart strings use CP932. The adapter writes slots, settings and read-page state under its client-scoped save root.

## Host contracts

| Area | Contract |
| --- | --- |
| Boot | A worker parses the project and its charts before execution. |
| Execution | Commands yield on waits and the instruction budget. Events use the chart call stack. A root chart can return while interactive components remain alive. |
| Graphics | Component order, root screen, parent position and opacity determine shared layer submissions. Captions use font metrics or an authored glyph sheet. |
| Text and input | Text boxes raise playback and event callbacks. The shared UI editor supplies text and selection for Edit and Memo. Mouse button releases track the pressed object. |
| Audio | Shared channels play original assets. A native volume of 1000 gives unity gain. |
| Saves | Status values, read marks and persistent tables live in the native `save.dat` (`STATUSSAVEDATA`), written by GameSave and at shutdown after the project's exit chart; other entries of an existing `save.dat` are kept. `status.json`/`read-pages.json` from earlier CrySirror builds are read only when no `save.dat` exists. Game slots use the adapter's binary format (`slotNNNNN.sav`: magic `CSLMSAV2`, then bincode 1.3 `DefaultOptions` of the VM state, at most 256 MiB) by owner decision; native `GAMESAVEDATA` slots are not interchanged (known gaps 1). |
| Shutdown | Terminate and a window close run the LPB exit chart (engine destructor 0x1964B8), then halt. |

## Platform matrix

| Target | State |
| --- | --- |
| macOS desktop | release compiled; prior synthetic and retail observations |
| Windows / Linux desktop | source implemented, not compiled or run here |
| iOS / Android / browser | not connected (no host evidence) |
| PS Vita / Switch | not connected |
