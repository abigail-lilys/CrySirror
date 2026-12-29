# Flash playback

Mode: `integrated`. The standalone adapter and embedded player were extracted
from `crysirror-bgi-integrated`. Ruffle owns SWF execution and offscreen
rendering. The engine owns scoped storage, presentation, input and PCM output.
The embedding client owns its worker and admits one outstanding frame at a time.
The embedded navigator admits the scoped companion FLV of a .flv.swf movie.
For controlled AVM1 playback, each explicit `LoadLevel` command also admits
one validated SWF from the client's asset mount for one loader request. The
new level shares the existing stage and clock. `TargetLabel` resolves a live
clip path. Both operations stay on the worker.

`InlineSwf::start_with` takes `InlineOptions`: `transparent` renders without
the stage background so the host composites the frame over its own pixels,
and `timeline_transport` stops only the root timeline. `tick_frames(n)`
advances exactly `n` frame durations for hosts that own the movie clock.

Vita and Switch use the software 2D backend. Enable the `software` feature
to select it on desktop for offscreen playback. Other desktop builds use
Ruffle's wgpu renderer. The software backend handles shapes, textures,
gradients, color transforms, masks, bitmap caching and common blend modes.
It has no Stage3D or Pixel Bender implementation. Bitmap cache filters are
skipped, and subtract and invert use approximate blends. Frames transfer as
straight RGBA through the same worker boundary on both backends.
