# CrySirror PocketJS overlay

Shared capability for adopted adapters. The owner loads a PocketJS ABI 12
package and advances an isolated guest on each tick.
The guest has a private UI tree, bounded mailbox and no filesystem or network
transport. The result is an RGBA layer resource. The calling adapter owns
layer handles, event delivery, presentation and session destruction.

The two JavaScript binding files and MIT notice in bindings/ come from
wamsoft/pocketjs bbe698f60199d70a8b1b238f945507a4f695029c, engine/guest-web/src.
At load time the module declarations are joined inside a private function.
The Rust PocketJS libraries supply bundle validation, UI operations, layout
and rasterization of the overlay draw list. They own no display or event loop.

A client may pass a coverage rasterizer to `Overlay::load_with_fonts`.
Glyphs for empty slots are cached per overlay. Package and guest-provided
font atlases take priority. The callback owns no VM or UI handles.

## Guest selection

The guest validates both QJBC envelopes and selects a program separately for
the UI and the optional worker. The registered PocketJS 0.17 profile is
`esp-idf-quickjs-ng-0.14.0` (format 25, little-endian 32-bit NaN boxing).
A foreign digest requires source for that realm. A malformed envelope or a
fault after selection aborts loading. The canonical KiriKiri 0.16.2 guest
(wamsoft/kzpocket a6e71a096e04fde8ffa0849b10051f11a91e298c, PocketView.cpp)
has no registered serialized-code profile.

Source-only UI continues to use Boa. When bytecode is selected or a worker
is declared, a Rust Wasmi interpreter runs the pinned QuickJS-NG wasm32
guest. The package never supplies Wasm code. The worker runs in its own JS
runtime and uses PocketJS's channel bridge. Its plan must declare
`domains.worker.entry` and `features["runtime.worker"]`. Each tick steps the
worker, latches its messages, then calls the UI frame. The worker has no
host drivers, file, database, network or UI operations. Its clock advances
with the overlay. Device-specific worker services remain unavailable.

The guest has 64 MiB maximum linear memory and separate 24 MiB UI and 8 MiB
worker heaps. Wasmi meters initialization and every tick. A trap stops the
guest. The script-to-host bridge checks array extents and types and reuses
the same UI, font, asset and mailbox operations as Boa. Only the owner
supplies the guest executable, never the application.

## Rebuilding the guest

Run `sh guest/build.sh /absolute/quickjs /absolute/pocketjs /absolute/wasi-sdk`
from this directory. Use the source revisions in the script and WASI SDK 25.
The script builds the Wasm reactor, copies both MIT notices, then builds
PocketJS's official host compiler and regenerates the two stripped test
scripts. The normal Rust build requires neither a C compiler for this guest
nor network access to those repositories.
