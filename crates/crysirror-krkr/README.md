# CrySirror KiriKiri adapter

Mode: `adopt`.

The adapter owns TJS bindings, KAG control flow, plug-in semantics and native
save policy. Client-scoped CrySirror services own rendering, text, images,
audio, media, storage and host input. Plug-in names select built-in bindings.
Game DLLs are data and are never loaded as host code.

The optional `flash` feature connects FlashPlayer, krflash and gameswf's
script-clocked `SWFMovie` to the shared Ruffle worker on supported desktop
targets. HTTP, loopback serving and capture require
independent host grants. See the [adapter contract](../../docs/KIRIKIRI.md)
and [engine wiki](../../docs/wiki/engines/krkr.md).

SQLite plug-ins open database images from storage through
`crysirror_io::sqlite_image`; read-only opens use the storage search like
`sqlite3_xp3_vfs`.

Kirikiri Z's GPU-mode `Canvas` classes (`src/gpu_canvas*`) record device
operations on the VM and run them on one `krkr.gpu` worker that owns every
surface; pixels come from `crysirror_image::gpu_raster`, `mesh2d` and
`gl_effect`. `GLCompositor.capture` suspends the VM until the readback is in
the layer.
