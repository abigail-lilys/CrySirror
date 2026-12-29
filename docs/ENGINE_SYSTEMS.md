# Engine-owned systems

CrySirror owns World, Layer, UI, Text, Audio/SFX, input, assets, scheduling and
persistence. Data projects and compatibility frontends use these services.
Siglus/RFVP keep their own interpreters, values/opcodes, syscall dispatch,
resource policy, exact waits, native text rules and original save formats.

## Implemented systems

This table describes source ownership, not test results. Actual compilation
and behavior evidence belongs in dated validation reports for
the matching build and hardware.

| System | Engine implementation | Current limits |
|---|---|---|
| World | crysirror-scene: scoped generational entity handles, transactional spawn/despawn/mutations, parent transforms, visibility, velocity/angular velocity, fixed 16 ms updates, tween tracks and render extraction | Typed entity records rather than a general query ECS; model/terrain/animation/physics/gameplay described in ADR 0012/0014 |
| Animation/input | Actual complete Siglus IntEvent and InputState ports; delayed one-shot/loop/ping-pong easing, game/real time, button/key stock lifecycle | Native behavioral algorithms are preserved; adapter clock/unit translation still needs native validation |
| Layer | Retained affine 3D hierarchy, scoped mutation batches, transform/pivot/anchor, camera/billboard/culling projection, inherited visibility/opacity/clips, explicit order pair, UV ranges and five blend pipelines | Rotations use radians. Clips use axis-aligned scissors around the four transformed corners. Camera-facing billboard parents require the World hierarchy. Native effects and shaders are outside this layer. |
| UI | Panel/Label/Button/Toggle/Slider, parent tree, absolute/row/column layout, padding/gap, clipping, hit testing, focus, Tab/Down navigation, pointer capture/release, modal routing, value/events and World actions | No theme editor/accessibility/complex layout; callbacks are checked typed world data, not JS; native message/menu/backlog behavior remains in adapters |
| Text | crysirror-text owns font resources, fixed-cell and shaped/bidi layout, rich text/ruby/vertical layout, reveal and CPU SDF data; shared glyph raster and renderer caches own coverage | Generic text capabilities do not supply every native layout rule; GPU/3D SDF integration remains separate (ADR 0031/0033) |
| Audio/SFX | crysirror-audio owns pools/priorities, random containers, buses/ducking, envelopes, streaming and worker-backed decode/mix/output; crysirror-acoustics owns BVHs, direct paths, SOFA/HRIR HRTF, late reverb and first-order reflected paths | Explicit HRTF/convolution latency and bounded acoustic profiles; direct propagation delay and per-path Doppler remain separate gaps; native wait/save fidelity is adapter-specific (ADR 0067–0084) |
| Assets | Capability directories/read-at providers, native format registries, bounded asynchronous image/model/resource preparation and owner publication; streaming cells use explicit readiness and residency | No general asset GUID/cook database; remaining GPU upload and subsystem migration are documented in ASYNC_SERVICES.md and FRAME_PIPELINE.md |
| Material | Safe CPU PBR description in crysirror-scene, shared by importers, project entities, Rust/JS/TS mutations and snapshots; scoped textures, unlit, opacity, UV0 transforms and soft depth intersections | Fog/Fresnel/Dissolve and custom WGSL surface hooks exist (ADR 0016); no material graph or per-slot override registry; raw cube/triangle UVs are zero |
| Renderer | Independent wgpu PBR/HDR/IBL/CSM/SSAO/TAA, shared retained overlays, compute tracing and capability-gated hardware BLAS/TLAS queries; native RT includes bounded shadows, reflections and GI | Sorted transparency and explicit hit-material limits; device eligibility, actual pixels and multi-platform performance need separate evidence (ADR 0051/0055–0060) |

The shared CPU package contains real migrated source, not an alias for a native
VM. Exact commits, source SHA256 and changes are recorded in
[crysirror-scene/SOURCE_NOTES.md](../crates/crysirror-scene/SOURCE_NOTES.md). Original
algorithms are compiled in a temporary differential driver; the port is compared
against them rather than only against newly authored expected values.

Current material behavior: `examples/materials` is a script-free native project;
all five alpha modes reach actual pixels. Texture paths and GPU caches use the
owning client. `Entity.setMaterial(null)` restores original geometry materials.
Invalid changes roll back; save/restore preserves logical data. Python/MCP
validation and declared asset inventory include material textures. Actual
compilation, CPU/GPU results and remaining limits: [ADR 0015](adr/0015-engine-materials-transparency.md).

## Layer transforms and canvas draws

Retained layers compose ancestor transforms in world space before projection.
Rotating a parent around X or Y gives a flat child depth even when both
layers have zero Z translation. A child can counter-rotate into view while
its parent remains edge-on.

Layer motion accepts scale endpoints from −4096 to 4096, including zero
and negative values. A flat sprite still covers its rectangle when only
its depth scale is zero. Opacity endpoints must stay within 0 to 255.
An invalid endpoint rejects the entire batch.

Creating a canvas fills it with opaque black. Each `draw_subtree` appends
a snapshot above earlier content, applying the root transform and group
opacity once to the snapshot.

## Colored text spans

Rust adapters can pass a client-scoped text measurement snapshot to
`Paint::wrapped_spans`. It calls `TextMeasurement::position_wrapped` once
for the combined string. The CPU layout uses the same simple horizontal
wrapping, tabs, kerning and line breaks as ordinary text with the same
face and pixel bounds. The result is a clipped `GlyphRun` with per-glyph
RGBA colors. The snapshot can run on a worker without a renderer. The
owner retains the font through presentation and submits the layer.

`Paint::wrapped_spans_with_pitch` accepts a positive baseline pitch in
pixels for a face with uniform rows. It keeps the measured ascent,
horizontal positions, wrapping and blank rows, and rejects nonuniform
baselines or a row starting outside the supplied height. The result
uses the existing clipped glyph run on every host.

`GlyphFade` samples a static, plain-color positioned run at an integer
time supplied by the caller. It preserves the visible prefix, skips
caller-selected zero-duration scalars and rounds each baseline's
duration to a whole number of caller-defined time quanta. A sample
returns the visible glyphs with the leading cell's alpha scaled by
its progress. On completion the owner presents the full paint. This
Rust helper has no independent timer or serialized layer state.

## Data and execution

A Rust host holding a rooted managed delegate can invoke it synchronously
with `Runtime::call_delegate`. The CLR resolves bound targets in invocation
order and stops on a thrown exception. Release subsystem locks before making
this call because the delegate can reenter host bindings. The method adds no
reflective script command or project data field.

Native adapters can set live channel gains and retained media gains together
through `HostServices::set_playback_gains`. The runtime validates each
client-owned media slot and all gains before applying the mixer update. Missing
audio channels stay empty, and transport fades and media clocks keep running.
For a single playback clock with different levels per segment, the Rust
playlist program accepts `AudioPlaylistNode::ClipWithGain { index, gain }`.
The linear factor ranges from zero to one. It multiplies decode gain
without changing duration, seek offsets or repeat boundaries. An ordinary
`Clip(index)` retains unity gain. For example, LUCA history can combine
several speakers on one page and apply the live dialogue bus only once.

This workspace Rust enum extension requires exhaustive matches to handle
the new leaf like `Clip` for indexing, reachability and remapping, including
System-NNN MML. It uses the existing PlayPlaylist service and worker on
all hosts. No JS, project, save or native ABI version changes are needed.

Native adapters can also prepare a detached batch of playable audio sources
and commit it with `HostServices::replace_audio_channels`. The runtime checks
that each recipe fits the requested client channel set, settles the selected
slots as a batch and leaves other channel handles and transport intact.

Native adapters can opt a channel into a bounded stereo source meter when
admitting playback. The mixer observes pre-gain PCM, quantizes it to signed
16-bit samples, and keeps per-window mean absolute levels. It advances the
window on its own sample clock using a caller-specified reference frame
duration. A meter measures available source PCM, so pauses and starvation
hold its window. Reads use the oldest slot in the fixed history, with zeroes
before that slot fills. Meter history belongs to the live voice and publishes
with the completed mixer frame.

`HostServices::audio_fade_in_frames` observes the remaining initial or
resume fade in output frames. LUCA fade waits and System 3.5 music status
need the actual envelope because starvation can advance transport without
advancing the fade. The optional Rust method returns `None` for an absent
voice or a host without this observation. The runtime publishes it with
the same mixer snapshot as `audio_info`. Existing playback records,
gain and stop counters, JS commands and save formats are unchanged.

The opt-in PCM16 fader quantizes own gain and transport attenuation before
applying a wrapping secondary gain and independent stereo coefficients.
It clamps each computed channel gain to unity and uses signed arithmetic
shifts on the PCM16 samples. A prepared replacement installs these controls
with its source. The scoped live update changes the secondary multiplier or
the stereo coefficients without replacing playback. Ordinary float faders
use the existing path.

The PCM16 device stage is a retained client mixer control. It scales the
secondary product before stereo attenuation on live and future opted-in
voices. A reader-backed media slot can carry the opt-in fader to its
embedded track. It keeps the fader when its playback channel is regenerated,
including pause/resume and seek.

Indexed movie playback can select a picture directly using the embedded PCM
cursor or, for a silent resource, the session clock. The media worker retains
one outstanding index request. Reader-backed CMV callers can select native
rate, 30 Hz even-frame delivery or adaptive 30 Hz delivery. A scoped media
audio clock distinguishes an absent track, inactive PCM and a running
source position in milliseconds.

Reader-backed resident PCM preparation uses the shared channel-audio
reservation and a host worker pool. An optional unknown-length cap acts on
the source PCM16 layout. The original reader can be retired after decode.
The slot owner and each playback instance share one immutable PCM
allocation. Its budget stays charged through the last playback clone.

The scoped audio channel retirement control keeps a slot allocated until
the next nonempty mixer render. Source activity immediately reflects the
pending retirement. Callers can cancel it before that render. The owner
observes slot removal after the render result is published.
Retained sources can resume at their existing decoder cursor. At EOF they
can report active until the next nonempty mix without producing PCM. A
rewind holds the decoder, gain and retirement clocks for the allocated
voice. The owner publishes the rewind and new loop mode together on
the scoped seek receipt.

`ClientSpec.systems` holds `entities`, `layers` and `widgets`. Each object's ID
is local to that client. Parents and UI action targets cannot access another
client's objects. All installs/mutation batches stage and validate before commit.
The public WorldCommand, LayerCommand and UiCommand APIs also support dynamic
engine callers without depending on a compatibility VM.

The runtime installs these systems, routes UI before VMs, then advances the world
on a fixed step even after every data VM halts. UI consumes the button frame when
it owns interaction. World tweens explicitly choose game time or real time; client
pause stops motion/game-time tweens, while real-time tweens continue. Ticks are
bounded to 60 seconds when a dynamic world exists. Accumulated fractional time is
saved so chunking and restore preserve fixed-step behavior.

Every render extracts transformed triangles from the world plus immutable layer
primitives. Raster and compute consume the same resulting scene. GPU/device
objects never enter these data records. The renderer alone owns vertex buffers,
textures, pipelines and scissors; winit remains in the desktop frontend.

The shared wgpu renderer prewarms normal unfiltered quads. Other quad and
puppet pipelines are created on first use and shared with subtree renderers
on the same device and target format. Offline console capture tools call
`Renderer::prewarm_layer_pipelines` to collect all fixed variants regardless
of which layers a project draws. The renderer profile's `draw_pipelines`
section reports CPU time for setup (including shader modules and prewarm)
and first use. These timings exclude adapter and device acquisition.

Snapshots include World hierarchy, entity generations, animation clocks/tracks,
layer records, UI values/focus/events and fixed-step remainder. Projects using
systems use services schema 2; legacy flat projects retain schema 1. Restore
checks client registration, state invariants and render extraction before any
live swap. Transient UI pointer/key capture is reset and held input must first
release; device state and audio sample cursors are not restored.

## Run the implementation

```sh
cargo run -p crysirror-desktop -- run examples/desktop/systems.json --no-audio
cargo run -p crysirror-desktop -- render examples/desktop/systems.json \
  --frames 64 --output dist/engine-systems.png --renderer compute-raytrace
cargo run -p crysirror-desktop -- trace examples/desktop/systems.json \
  --frames 64 --press-at 0
```

The two top buttons pause/resume the world. Tab selects the next control; Enter
activates it. Mouse activates on matching release, toggle stores state, slider
responds to dragging or Left/Right. The demo contains only our test images.
`systems-text.json` adds text; supply a font with `--font /absolute/licensed.ttf`
or configure an explicitly licensed project font. No local font is distributed.

The MCP server accepts the same systems schema for validated project replacement
and asset inventory. With a configured executable, `engine_trace` exposes actual
fresh-session world/UI state; `scene_capture` selects raster/compute rendering.
Both accept bounded frames, step_ms and press_at (Enter pulses). These are
repeatable new sessions, not an in-process live game control API.

## Validation and scope

Implementation, compilation and behavior evidence are separated in validation reports.
GPU tests explicitly exercise dynamic extraction on both paths, actual blend
pixels and clipping. CPU tests cover scoped/stale handles, hierarchy rollback,
fixed steps, pause clocks, UI release/focus/modal/slider, input consumption,
mutation rollback and saved state. These establish this engine profile; they do
not establish original Siglus/RFVP execution or a complete AAA engine.

## Modular VFX

`crysirror-vfx` owns authored systems, typed parameters, CPU simulation and GPU
tick planning. Runtime workers publish immutable products; wgpu owns resident
GPU execution and Sprite/Mesh/Ribbon drawing. `Vfx.play` and `Entity.setVfx`
store the same `EntitySpec.vfx` data as native `WorldCommand::SetVfx` calls.
Legacy `particles` lowers into this service rather than a renderer-owned CPU
simulator. Interactive updates poll tasks; offline capture uses an explicit
completion fence. Stop preserves living particles, pause freezes simulation
and revision changes restart it. MCP validation and scoped resource inventory
also understand the VFX declarations.

The [VFX laboratory](../examples/aaa-vfx/README.md) supplies runnable CPU/GPU
effects and a 100k resident stress example. [ADR 0064](adr/0064-modular-vfx-cpu-gpu.md)
documents supported modules, bounded histories/events and remaining Niagara
gaps, including exact checkpoints and GPU child/ribbon support.
