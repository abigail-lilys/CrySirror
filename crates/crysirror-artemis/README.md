# crysirror-artemis

[Artemis / pf8 developer reference](../../docs/native-api/artemis.md).

Mode: `adopt`. The native tag stream, the `CLua` host surface and pack/script
policy live here; images, text, layers, audio, storage and Lua execution use
CrySirror services. The adapter holds no second Lua interpreter, renderer,
mixer or decoder.

ABI profile: `artemis-pf8-v1` (Artemis Engine Rev.3083, x86 PE32; `pf8`
volumes whose payload pad is `SHA-1(index)`). That is the only profile with
sample evidence; any other magic is rejected by name.

## Runtime

The host entry point is `crysirror_artemis::adapter::register`, which adds the
`artemis` factory; `Factory` builds `ArtemisVm` from the client config, and
`Config::validate` is also called when a project is loaded. The desktop
detector (`crates/crysirror-launch/src/detect/artemis.rs`) recognises
`root.pfs` by its `pf8` magic plus the pack's own `system.ini`, and reads
`WIDTH`/`HEIGHT`/`FPS`/`BOOT`/`SAVEPATH` from it. The original executable is
never run.

Modules: `pfs` (volume mount, `SHA-1` pad, offset reads), `script` (`.iet` and
`.asb` tag streams, Lua source routing), `bindings` (`Bindings`, the `CLua`
`Host`), `vm` (`Machine`, `Boot`), `host_map` (the per-name contract inventory),
`provider` (the mounted pack published in the client asset namespace) and
`adapter`.

Mounts: `root.pfs` plus every `root.pfs.NNN` patch volume in ascending order
(the sample packs `root.pfs.000` through `root.pfs.002`); a later volume
overrides an earlier name, which is how `.002` patches the pack.
The volumes are opened through the client asset capability on the first
`step`, so each one stays a ranged capability stream (the sample pack is 3 GB)
and a network game directory works the same way as a local one. The same mount
publishes the pack once as the client asset provider (`mount_asset_provider`),
so a `lyc` layer names its pack entry and no frame is uploaded.

Writable namespace: the pack's `SAVEPATH` (`savedata/`) on the client Save
mount. Nothing writes into the read-only asset pack.

Encoding: `system.ini` and the `.tbl` files are UTF-8 (`CHARSET = UTF-8`) and
so are the scripts, except two `.ipt` comments in CP932 whose code is ASCII.
Pack entry names are stored backslash-separated and published with `/`; the
name bytes are never reinterpreted or case-folded.

## Limitations

- `save`/`load` write and read the native `BOWS`/`BOWG`/`BOWX` containers under
  `SAVEPATH` on the client Save mount (`Route::ClientSave`), and
  `export_original_save`/`import_original_save` import/export the `BOWS` slot
  transactionally. The byte layout of the `saveg.dat` script-position frame
  words and an unrecognized container tail is not established, so the writer
  leaves the frames empty and the reader reports tails verbatim. Owner saves are
  never touched.
- `snapshot`/`restore` serialise the adapter-owned non-Lua session state (script
  cursors, variables, layers, tag records) under `ARTMSNAP` schema 1, refuse by
  name before boot or outside a safepoint, and never carry the Lua heap or host
  handles.
- The accepted native surface has an unknown denominator: `macroadd`/`macrodel`
  and luabind register at run time. The static lower bound is 151 rowed native
  tags (the contiguous 146-name table plus five of the six names the constructor
  registers beside it; `lua` is parser-level and has no row), 44 static `CLua`
  bound methods and 5 off-table `e:` calls (223 rows = 151 tags + 49 methods +
  23 `.ast` commands). The native exception rule is not established, so that
  read fails visibly instead of returning decrypted garbage.
- Six names exist in both the native catalogue and `tags.*` (`goto`, `stop`,
  `jump`, `call`, `wait`, `trans`); the framework filter runs first for stream
  commands and a queued tag dispatches natively (`DUAL_PRECEDENCE` in
  `host_map.rs`).

## Platform matrix

States follow the onboarding contract: `not connected`, `source implemented`,
`release compiled`, `behavior observed`.

| Target | State | Evidence |
| --- | --- | --- |
| macOS (arm64, desktop) | release compiled | `cargo test -p crysirror-artemis --release` and `cargo check --release -p crysirror-launch` on 2026-12-05; no window/GPU/audio device is used by these tests. |
| Windows / Linux | source implemented | Portable code only; no build or run was performed on either target. |
| Browser (wasm32) | not connected | No host wiring; local paths and workers are not assumed. |
| PS Vita / Switch | not connected | The VM is device-free, but no host/backend wiring exists for either console. |
| Android / iOS | not connected | No packaging, touch or suspend behaviour has been exercised. |

Behaviour evidence for this adapter so far is the synthetic boot and the
read-only census; the real boot-to-first-wait probe is tracked separately and
is not claimed here.
