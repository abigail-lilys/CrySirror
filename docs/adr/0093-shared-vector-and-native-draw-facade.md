# ADR 0093: Shared vector geometry and native LayerExDraw facade

Status: accepted.

## Decision and ownership

The native adapter holds only Appearance/Path/transform semantic state. Shared
crysirror-image::vector_geometry owns rectangle/polygon/connected-line authoring,
Append matrix composition and transformed filled bounds; runtime::vector exposes
that same safe API without a VM. Existing VectorPath/tiny-skia raster executes on
the shared image worker. An Appearance becomes at most 16 ordered vector effects
in one worker product, preserving brush offsets/order and atomic publication.
No private renderer/painter or composed legacy screen is imported.

The profile maps GdiPlus.Appearance solid brushes, GdiPlus.Path line/rectangle/
polygon figures, returned RectF fields/edge getters and Layer drawPath/Rectangle/
Polygon/Line(s), clear, transform/viewTransform set/reset/translate/scale/rotate.
Bounds follow offset -> transform -> viewTransform Append semantics and union all
painted figures, independent of visible clipping. Only filled linear geometry is
claimed; GDI stroke widths/caps/joins, curve/ellipse bounds and text are not aliased
to superficially similar operations. Non-AA modes, disabled auto-update, metafile
recording, brush objects/pens and overridden Layer.update callbacks fail visibly.
256 Appearance objects and 256 Path objects, 8192 path commands and 16 brushes are explicit
admission bounds; the original built-in update identity is captured before any script executes;
original object invalidation releases semantic state even if
script finalizers omit their native base. Native shapes contain no pixels.

The shared vector kernel also preserves untouched straight RGBA pixels exactly
when round-tripping through tiny-skia's premultiplied representation; vector draws
must not quantize unrelated semitransparent background pixels. The test suite adds
independent geometry/pixel checks plus native transform/bounds/worker publication
and finalizer tests. These second-batch tests were provided to the integrating
owner before a unified release run; no unexecuted test is reported as a pass.
