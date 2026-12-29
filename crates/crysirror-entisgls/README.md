# EntisGLS

Mode: `adopt`. Entis GDS 1 and Cotopha share a host but use different program
formats. The GDS adapter reads the GDE resource and export tables, interprets
the CLW scenario dialect and calls bounded flag procedures through the Rust
x86 interpreter. The shared image service uses the local EGLD1 scalar codec
in guest memory. No native executable or OS imports run on the host.

The `entisgds` configuration contains asset-relative `script` and `codec` paths.
The launcher selects this adapter from the versioned GDE header. It requires
the original 1998 EGLD1 build and a merged CD installation with the original
graphics, wavs and streams directories. Codecs run as cancellable client tasks.
The guest has a fixed memory ceiling and instruction budget. Unknown layouts,
commands and codec revisions return errors. The game-specific CLW menu and
control flow are adapter policies. Color, mask and crop output use shared
image and scene services.

The `entisgls` adapter interprets a subset of the EntisGLS 3
Cotopha object VM. It never launches a game executable or loads a DLL.

The shared launcher recognizes the Entis signature and Cotopha Image file
description in a loose `Script.csx` at the installation root or under
`System/`. If both are absent, the launcher checks top-level NOA archives
through the shared `entis/noa` reader. A unique matching archive is mounted
at `__entis/`. Other NOA providers have separate mount points. The factory
accepts an asset-relative `script` and an optional list of lookup roots
in `archives`. The VM resolves `$(CURRENT)` relative to its asset root. A client-owned
worker opens the asset through the host, reads up to 64 MiB, and returns
the parsed program to the VM. Argument strings and symbol names use UTF-16LE.
File writes use atomic replacements under the client save mount. Asset
mounts stay read-only. The reader checks save storage before assets.

## Native contract

The reference is the EntisGLS3/GLS3 source in the official
[EntisGLS 4.07.03 distribution](https://www.entis.jp/gls/download.html).
The crate contains independent Rust code. Use the following files from that
version for the native ABI.

- `glscs_execution_image.{h,cpp}` defines the header, function lists, constant
  strings, data and global objects. Object PCs are offsets in bytes from
  `image`. A legacy image without a header uses 32-bit serialized integers.
  Entry selection uses the header or the named main function. Prologues and
  epilogues run in table order.
- `glsscript.h`, `ctscriptplugin.h` and `glscs_context.cpp` define opcode,
  mode, type and operator numbers. Calls pop the first argument first.
  ExCall uses the opposite order. Conditional jumps consume their test,
  branch relative to the end of the displacement and optionally retain
  a boolean on a taken jump. True is -1. A failed instruction reports its PC.
- `glscsobj_integer.{h,cpp}` defines signed and unsigned storage masks.
  The sign bit in a signed mask is bit 63. Integer literals use their
  encoded operand width, while typed global values occupy eight bytes
  in 64-bit execution images.
- `glscsobj_window.{h,cpp}` defines MessageBox styles and result numbers.
  The VM returns control to shared host UI until activation. Sleep uses the
  simulation clock and Trace uses the client log.
- `glsctprsrc.cpp` and `glscsobj_sprite.cpp` describe LoadImage, AttachImage
  and sprite membership. The client worker queries shared image metadata
  before the VM resumes with a load status. The VM keeps the receiver alive
  until completion. Attachment retains the image path and frame sequence.
  The shared ERI decoder provides the signed origin and a vertical strip of
  image frames. Following `glssurfitem.cpp`, BeginAnimation advances logical
  sequence indices over the playback interval. The adapter selects the
  corresponding physical frame with a UV rectangle. The display
  list tracks object lifetimes by weak reference and rejects parent cycles.
  Client-owned layers inherit position, opacity and visibility from their
  parents. Child priorities and insertion order determine sibling order.
- `glsmsgsprite.cpp` and `glscsobj_sprite.cpp` define message lifetime,
  output timing, visibility and position. The interpreter tracks the script
  objects and submits text to retained layers. The shared engine owns text
  layout, font handling and rendering.

- `glscs_sakura2_processor.cpp` specifies register data initializers. The
  interpreter bounds reads and writes to guest data segments. The supported
  store instructions require a destination in the global segment.
- `glscs_execution_image.cpp` describes the forward class list and packed
  method descriptors. Member indices use declaration order. Script-defined
  fields are instantiated per object, with lazily materialized typed arrays.
  Import names select Rust handlers. Unsupported imports stop at the call.
- `glsctpfile.cpp`, `wndbase.cpp` and `glssurfdesc.cpp` define file modes,
  input maps and form pages. The host worker opens read-only assets and
  skin NOAs. Each skin uses a client-scoped mount for its image references.
  The scene retains form children and routes keyboard and pointer selection
  through the window command queue. The simulation clock drives transitions
  and timeouts. Page offsets are relative to the parent. Pointer input is
  converted from logical canvas coordinates before hit testing.
  Form items are declared front to back. The scene traverses controls in
  declaration order for keyboard focus and paints them in reverse order,
  so a trailing background stays behind the buttons.
  At publication the primary display supplies the host canvas size and a
  one-shot window size request. Explicit dimensions take precedence.
  When omitted, a centered camera or a top-level form at the origin with
  a full-size background supplies the extent. Smaller popups cannot
  shrink this inferred extent. Detached sprite copies stay in source pixels.
- `glsctpsystem.cpp` describes thread entry and waits. Named functions and
  `ThreadProcedure.Run` use separate guest stacks over shared variables.
  Sleep, join and event waits yield to the VM scheduler. Collection traces
  operand slots, callbacks, thread frames and pending waits before recycling
  table and slot indices. Native handles retain their owners across host calls.
- `glscsobj_string.cpp`, `eslstring.cpp` and `glsctpfile.cpp` define code-unit
  indexing, token cursors and binary reads. File encodings belong to individual
  receivers. The default text encoding is Shift JIS.
  `glscs_rosetta.cpp` describes the global and shared namespaces exposed
  to `String.Execute`. The bounded expression interpreter commits guest
  variable updates only after the whole expression succeeds.
- `sprite.cpp` and `egl2d.h` define the fixed-point position and perspective
  flags. The adapter samples chained paths with the shared cubic evaluator
  and publishes projected transforms to the host. It culls points behind
  the near plane and projections beyond the native coordinate range.
  Rotation and camera roll use the same curve clock. Shading from
  `glssupsprite.cpp` is approximated with a shared per-image filter.
- `glsctprsrc.cpp` defines sound resource lifetime and volume envelopes.
  The adapter polls preparation and playback receipts independently.
  A cancellable task identifies MIO by its stream header and prepares it
  with the shared archive audio decoder. Ordinary streams stay file-backed.
  Group gain and per-resource stereo volume use separate mixer controls.
- `glsctpfile.cpp` and `glscs_context.cpp` define the title and context
  records. The adapter emits `ccontext` and accepts both `ccontext` and
  ERISA-N `context `. `vm/save/stack.rs` maps the return words, call flags
  and catch blocks from `glscsobj_stack.cpp` and `glscs_context.cpp` onto
  VM frames. Graph references use guest member paths. The optional
  `crysched` record preserves startup continuations, worker order and
  outstanding wait durations relative to the new simulation clock.
  Only validated, detached state replaces the current context.
- `glscsobj_sprite.cpp` defines DrawImage transforms. The adapter freezes
  the source in a detached layer transaction before publishing a new image.
  `glsspcsprite.cpp` defines MovieSprite. Its player holds a client media
  handle until close or receiver release.

See the [engine page](../../docs/wiki/engines/entisgls.md) for coverage.
