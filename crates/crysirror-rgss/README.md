# RPG Maker XP, VX and VX Ace

Onboarding mode is **adopt**. The adapter executes the project's Ruby sections inside the CrySirror process. CrySirror owns the window, clock, input, image resources, layer presenter, PCM mixer and per-installation save storage.

```sh
cargo build --locked --release -p crysirror-desktop --bin crysirror
./target/release/crysirror play "/path/to/project"
```

| Editor | Script extension | Archive | Default canvas and rate |
| --- | --- | --- | --- |
| XP / RGSS1 | `.rxdata` | `Game.rgssad` | 640×480 at 40 Hz |
| VX / RGSS2 | `.rvdata` | `Game.rgss2a` | 544×416 at 60 Hz |
| VX Ace / RGSS3 | `.rvdata2` | `Game.rgss3a` | 544×416 at 60 Hz |

The launcher reads the `Scripts` entry in `Game.ini` and checks the RGSS library generation when present. The shared archive mount supplies packed assets. The adapter validates Marshal 4.8 script tuples, inflates the zlib sections with size limits and executes them in file order. Scripts can inspect the section IDs, names and compressed bytes and edit later sections in `$RGSS_SCRIPTS`.

Scripts run on [`crysirror-ruby`](../crysirror-ruby/README.md), CrySirror's Ruby runtime: a RITE VM forked from SabiRuby 0.9.0 (MIT) and a Rust compiler from Ruby source, with no C compiler or external Ruby. XP and VX run the Ruby 1.8 dialect (byte strings, `?a` integers, `when x:`, block parameters that assign outer locals, `$KCODE = "u"` regular expressions); VX Ace runs the Ruby 1.9 dialect (string encodings, `encode`, Fiber). Both have Zlib, `$!`, MRI `inspect` formats and an Onigmo-syntax regular expression engine with backreferences and lookaround. The adapter's own Ruby library (`src/*.rb`) is compiled in the VM's native dialect. The original Ruby 1.8.1 and 1.9.2 interpreters serve as separate test oracles.

## Host boundaries

- A per-session Ruby worker yields on graphics, audio and instruction slices. The host advances the scene clock and delivers button state and edge events.
- Bitmaps use shared image operations and font services. Sprites submit cropped, ordered layers. Windows slice a windowskin for the background, frame and cursor, then clip the contents. Tilemaps resolve editor tile IDs, select 16-pixel autotile quarters and submit the visible cells. On VX and Ace a detached host layer capture implements `Graphics.snap_to_bitmap`, including while the previous scene is frozen. On Ace the low four shadow bits select half-opacity quadrants between map layers 1 and 2.
- BGM, BGS and sound effects use the host audio preparation and playback services. Music and ambient channels loop. Concurrent effects use separate channel IDs.
- `Win32API` resolves through the shared [`crysirror-win32`](../crysirror-win32/README.md) export registry. Guest x86 code (machine code in Ruby strings, callbacks, window and timer procedures, guest threads, SEH/C++ exception frames, COM methods and DLLs shipped in the game folder) runs on [`crysirror-x86`](../crysirror-x86/README.md) inside the Ruby worker's slices, over checked guest memory. Imports trap back to the same host implementations; guest threads run cooperatively while the main thread waits or presents a frame. Game DLLs are mapped from the game folder, bound to built-in system DLLs and initialized (TLS callbacks, `DllMain`) on the guest CPU; an import no built-in DLL provides fails visibly when called.
- `load_data`, `save_data`, `File.open` and `Marshal` read the supported native object records and write into the client's save root. A file opened for writing commits atomically on close. A failing block discards its staged replacement. The project's own scripts determine the records in a slot.

## Compatibility scope

Knight-Blade (XP), Legionwood Final Edition (VX) and Crysalis (Ace) executed their original scripts through title, map events, saving and restarting. Desktop hosts can mount the declared standard RTP from `CRYSIRROR_RGSS1_RTP`, `CRYSIRROR_RGSS2_RTP` or `CRYSIRROR_RGSS3_RTP`, each pointing to a directory containing Graphics/Audio. MIDI synthesis reads the GM bank selected with `CRYSIRROR_MIDI_SOUNDFONT`. Scoped desktop plug-in mappings cover the fullscreen chord, INI reads, the player window, thumbnail capture and keyboard-state queries. `GetKeyState` reports the frame the last `Input.update` consumed and `GetAsyncKeyState` the live state, as Win32 separates thread and asynchronous key state. Other native calls fail explicitly. XP and Ace also completed an original battle and returned to the map. Remaining coverage includes full Ruby-version parity, all stock RPG class defaults, further battle and effect paths and additional platforms. Browser launch requires a separate solution for the blocking Ruby worker and native compiler. Original-game acceptance · Authored project tests

The clean-room adapter uses the pinned mkxp-z implementation as a behavioral reference for tile ordering, shapes, script tables and input timing. Its GPL engine and renderer are not distributed here. [Pinned mkxp-z reference](https://github.com/mkxp-z/mkxp-z/tree/a8f9d9ee331034b7778d0f6c3a5603de8b87388f)

[Per-edition member inventory](COMPATIBILITY.md) · Battle, rendering, audio, input and fourth-project evidence
