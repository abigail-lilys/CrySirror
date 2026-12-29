# crysirror-indexed

CPU image capabilities for clients that work with palette indices. The crate
uses the standard library and has no VM, host, storage or device dependency.

- `alice` decodes signatureless GL3, VSP, 200-line VSP and early PMS pages.
  Callers supply the layout and coordinate convention. A partial result
  carries a `cut` flag.
- `Sheet` stores indices and allocates a direct-colour plane on demand.
  Keyed copies test indices only. Clipping accounts for both ends of the
  copy and overlapping copies read the original pixels.
- `raster::Image` supports raw 32-bit words, straight ARGB blending, RGB565
  conversion, scaling, flips, lines, discs and flood fill. Its clipping
  preserves the source-to-destination offset. `copy_plane_within` moves
  overlapping rows without a temporary image and also accepts byte planes.
- `raster::mosaic`, `veil` and `smear` process immutable inputs or a single
  borrowed destination. The caller supplies timing and compositing order.
- `Coverage` caches the closest palette colour for each coverage step and
  background index during a run of text. The palette is borrowed immutably.
- `Sheet::rgba` resolves the visible rows, scaling and fade into an owned
  output buffer. No drawing operation mutates a source borrowed by a worker.

Use `Sheet::indexed`, `Sheet::rgb` or `Sheet::new` to construct surfaces.
Adapters choose native coordinates, banks, front and back roles, input
waits and publication times. See [source credits](SOURCE.json).
