# ADR 0090: Shared worker image resources and native effect facades

Status: accepted.

## Decision

Image algorithms belong to crysirror-image, not to a VM. Add reusable gamma,
grayscale, invert, flips, deterministic noise, separable Gaussian blur, sine row
sampling, vector fill/stroke, perspective projection and transitions. tiny-skia
0.12.0 provides the Rust vector rasterizer; CrySirror validates path/transform
budgets and converts through premultiplied pixels. Blur and projective bilinear
sampling preserve alpha correctly. Paths support line/quadratic/cubic contours,
affine transforms, winding and strokes. This is not a GDI/font/metafile emulator.
Mask and midpoint-blur transitions have an explicit engine definition, not a
claim of complete KaichoTrans compatibility. These operations produce CPU image
resources; they do not silently become renderer GPU shader passes.

Core exposes device-free ImageResource leases, ImageInput and owner-polled
ImageProcess completion through ImageMetadata::begin_process. Runtime reserves
its existing asset CPU worker pool and a shared 512 MiB processing budget before
admission. Inputs are immutable, scoped by client, and at most 4194304 pixels;
chains contain 1–16 validated operations and at most 64 KiB JSON. Encoded assets
are capped at 64 MiB each. Conservative scratch/output charges remain live until
worker/result release. Admission failure leaves published state unchanged.
Cancellation is checked between rows/passes and vector raster calls; a single
tiny-skia call or legacy image decode is not preemptible. Polling never joins a
worker. Ready/error results are retained. Dropping a task requests cancellation.

Asset inputs use capability-relative paths, expected dimensions and an optional
observed encoded-content fingerprint. Native loadImages records that fingerprint;
worker processing rejects a changed asset instead of mutating a later version.
Published resource inputs retain exact pixel snapshots. Metadata/discovery still
have synchronous boundaries; this is one stage of ADR 0050, not full-engine async.

Public Bitmap.beginEffect/beginTransition/beginRowCopy return bounded scoped job
tickets. effectStatus publishes only when client, runtime epoch and destination
revision still match. cancelEffect releases jobs. JavaScript awaits the same jobs
through applyEffectAsync/transitionAsync/rowCopyAsync, never a second implementation.
Transition/source/mask inputs remain snapshots if their original slots change.

## Native mappings

The optional KiriKiri adapter serializes native parameters to this shared service,
parks the original TJS stack at a resumable boundary and resumes only after owner
publication. adjustGamma, doGrayScale, flipLR/flipUD admit ordinary straight-alpha
or opaque loaded, processed or uniform images. Flips also call Core RegionMap.flip
for interaction provinces, preserving overlap order. Composed Canvas/text readback,
unsupported native blend/clip operations and nonresumable callbacks fail visibly.

`layerExRaster.dll` maps `copyRaster` to shared image workers. Both paths
advance the sine phase from the destination clip top, truncate displacements
toward zero and preserve uncovered pixels. Distinct layers use two immutable
image inputs. For self-copy the worker owns one mutable output and reads it
in increasing x order, allowing overlapping writes to feed later reads.
Size mismatch and zero lines or cycle remain no-ops.
No C++ plugin, alternate renderer or legacy composed screen is loaded. Other
plugins can map only when shared capabilities and exact native semantics exist.

Individual processed images are published through existing HostServices surfaces
and ordinary Canvas Image paints. This is a reusable image operation, not hosting
a legacy framebuffer. Derived bitmap resources/job receipts are not original VM
saves, and no save-compatibility extension is claimed.
