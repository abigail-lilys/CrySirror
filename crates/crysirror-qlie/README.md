# QLIE

Integration mode is `adopt`.

[Opcode and syscall implementation list](../../docs/native-api/qlie.md).

The native `.s` interpreter calls CrySirror's resource, Layer, Canvas, UI,
image-processing, Media and Audio services. The desktop host owns the window,
input and output devices. No original engine executable or DLL is loaded.

```sh
./target/release/crysirror play ~/Downloads/game-QLIE-5
```

Detection reads the original `GameData/*.pack` files, mounts them in data/patch
order and reads the canvas size from `System/Etc/Game.txt`. Installation sources
do not need to be unpacked or converted into a project file first.

Resource support includes FilePack 3.1 names, embedded key files and data ciphers;
ABMP nested resources; DPNG tiled images; old compact and current animation keys;
native external value banks, image replacement;
and archive-backed audio/video. Image decoding and media preparation run on the
shared engine workers. Native collision tracks become UI hit rectangles, and
named button motions respond to engine-owned interaction state.

The interpreter retains native variables, arrays, expressions, include scope,
branches, loops, calls and waits. Reader replacement and ET/NT commands execute
inside the same VM. Formatted messages use shared cell layout, font resources,
positioned glyphs and engine reveal clocks. Native `*MesSurface` bindings place
those glyphs within the original ABMP animation hierarchy. Ruby, width conversion,
line-breaking rules and formatted numbers use the shared text crate.

`Layers.setParent` preserves an owned node's paint and clocks while changing its
parent. `Layers.advanceTime` advances one client's automatic layer motion, text
reveal and transitions, independently of other clients and external producers.
Both APIs also work in authored CrySirror scenes without this adapter.
Camera oscillation uses shared `ScalarOscillator` signals and versioned Layer
external-motion producers. Constant-colour screen filtering uses the shared
`RgbLookup::screen_constant_byte256` arithmetic and image workers. Quote-aware
native data splitting preserves nested filter and generator parameters.

Onboarding mode: `adopt` (ADR 0102). The crate keeps native VM, resource,
wait and save policy; reusable algorithms live in shared crates.

Saves (`dat`/`mdat`/`tdat` `s`/`l`) write the native IMOSAVE110 envelope
(signature, encrypted key tag, version, TDateTime, metadata strings, JPEG
thumbnail at `ThumWidth`x`ThumHeight` q94, checksum) around a tagged
CrySirror VM-state body. Restores rebuild objects, layers, cameras, image
replacements and looping sounds through engine jobs. The original 6D5218
story stream still requires a VM state mapping. Local `SystemData.dat` takes
precedence. With no local profile, the adapter looks for the read-only asset
`pcsavedata/SystemData.dat` or `pcsavedata/systemdata.dat` (ANSI or Unicode
IMOSYSDATA12). To select a different file within the game directory, set the
QLIE client configuration field `pc_system_data_path` or run
`crysirror play GAME --qlie-pc-system-data import/SystemData.dat`. An explicit
path replaces automatic lookup. A missing or invalid explicit source reports an
error when the profile is empty. The option leaves the local save root unchanged.

Only PC imports filter shared variables. The adapter recognizes settings by
common option names and `svar` declarations in configuration scripts and
`ConfigValueInit` blocks. It keeps file and label logs and recognized progress
flags, including clear and gallery unlocks. Game-specific names can be
ambiguous. The installation remains read-only. A native file in the save mount is protected from
replacement. The app writes its own tagged data and
`GameData/System/Config.txt` only in the save mount.

Shared mechanisms used by this adapter: `pointer_swipe` (drag, fling and
gesture direction), `pcm_filters` (echo, reverb, chorus, volume,
distortion, noise, 3-band EQ, mono, pitch shift, time scale, AGC),
`box_downscale` (thumbnails), `tiled_transform` (transition-rule pose and
range stretch) and `lane_feedback` (save, pack and list-file streams).

Input follows the native device: skey bindings, `inp\k2`/`kl2` and click
checks evaluate key codes in their 5C8074 mode (pressed, click release,
repeat and hold after `KeyCallbackTime`, down, released, down without drag)
with the exact Ctrl/Alt/Shift set; gesture keys 0x100..0x121 come from the
shared swipe tracker under `MouseGestureEnable`. `inp\i` blocks input,
`sk` posts synthetic keys, `ms` and `MouseHideTime` drive cursor
visibility. The cfg engine-setting record (505FE8 defaults, 50786C
persistence) is complete apart from `fnl`.

Scene transitions cover alpha, rule-image (with the `fdp` pose), animated
ABMP, colour-blend and mosaic modes. ABMP dual-image rule drawing uses the
shared affine mask filter; pixel parity has not been verified.

Remaining gaps (2026-11-07). The packed method codes each native
dispatcher accepts and the 61 statements of 6D648C were enumerated from the
executable and compared with this adapter's handlers; every enumerated
method and statement has a handler. Single-character methods dispatched by
`switch` tables are not all enumerated. Behaviour notes:
- twitter `auth`/`post` are logged and ignored (the Twitter v1.1 posting
  API is retired); its settings methods work.
- Native waits keep absolute host deadlines instead of per-frame
  countdowns; `msd`/`?msd` convert between the two. Stored records for
  non-running frames apply when that frame runs again.
- `bsno` reads its four key literals, name and SHA-256 from the game's own
  executable (the literals are not copied into this source).
- `sys\r` resets objects, effects, readers and banks (svar, registry,
  read flags and process strings survive) and jumps to `label` in `file`.
- Platform differences: `fnl` lists the host's font aliases where native
  enumerates Windows families for `system*` entries; `sv` sums the 128
  decoded samples of each probe (the native sum also covers 128 stale
  buffer samples whose values are not reproducible).
- Host-specific values without a CrySirror counterpart are kept and
  reported but have no effect: cfg TaskTray/Multicore/CRC/DirectSound/
  BGImage/close-dialog settings and TouchDeviceMode, sys `hdr` (output
  limiter), snd `pm`, eff `mb` (full-redraw request), skey `dc`, image `ss`
  (5D0498 stores four values nothing reads).
- `reg` keeps a registry of the game's own keys in the save capability
  (`Registry.json`); keys of other software are not visible.
- Saves keep each sounding voice's position, remaining loops and pause
  state (TssSaveData) and a message's reveal position (TMLSaveData);
  picture-glyph sheets are reloaded on restore.
- Not implemented: importing original-engine save bodies (TImoSaveData).
  The authorized test installation contains no original save to work
  from.

## Missing or undecodable assets

An asset that cannot be acquired or decoded degrades only the object that
asked for it: an image slot stays empty, a voice or sound is skipped, a video
object ends without a picture, a text file loads as an empty list and a
picture-glyph sheet falls back to plain text. Each distinct gap is logged once
and listed under `unavailable_capabilities` in the VM diagnostics; it is not a
VM-step error and does not end the story. `cfg` reads without a host
counterpart answer 0 with the same reporting, so a settings query this build
has not seen cannot abort a run; unknown cfg *commands* and unknown script
methods remain visible errors. The shared Media service follows the same rule:
a failed decoder fails only its own resource slot.

Format and syntax references:
[QLIE analysis](https://habr.com/en/articles/426431/),
[QlieScript.cs](https://github.com/arcusmaximus/VNTranslationTools/blob/main/VNTextPatch.Shared/Scripts/QlieScript.cs),
[qlie-unpack](https://github.com/rafi441/qlie-unpack),
[QlieKit](https://github.com/Inori/FuckGalEngine/tree/master/QLIE).

## Script and display compatibility

The VM resolves ordinary and once-only (`@@@!`) include sites in source
order. A fallthrough header resumes at its include site. A jump out of a
textual include unwinds synthetic frames and preserves the calling routine.
Raw `@@` labels retain punctuation. Commands that produce results read
their inputs before clearing the previous result banks.

On first launch the adapter can seed settings from a shipped
`GameData/System/config.txt`. Existing profiles keep user settings.
An unnamed default `Font[0]` entry can inherit shipped font settings while
retaining a custom line interval. Writes go to client save storage.

QLIE uses [rasterized glyph views](../../docs/FRAME_PIPELINE.md#glyph-views)
for surface-wide rules. The shared CPU effect limit is 12,582,912 pixels.
Queued filters retain their input until admission. Memory pressure allows
three retries, then the adapter warns and keeps the last completed image.
The shared video queue permits up to 256 MiB. Active frames keep their
reservation until the last copy drops. If retained frames alone prevent
the next frame from fitting for one second, the affected stream fails
and the VM can continue.

## Inspecting assets

Run `cargo run --release -p crysirror-desktop --example qlie_dump -- GAME OUT .s`
to export scripts through the player's QLIE mounts. Choose the game directory
or an executable inside it. Use a separate output directory. A leading dot
selects a file suffix, other filters match substrings, and omitting the
filter selects the whole catalog. When a directory lacks a launch plan,
the tool can still read standalone packs. Export uses temporary save storage.

## Fan translations

For patched games, place an optional UTF-8 file named
`crysirror-qlie-translation.json` in the game asset root. Enable only the
conventions used by that patch. Both switches default to false.

```json
{
  "gbk_wrappers": true,
  "relaxed_ruby": true
}
```

- `gbk_wrappers` recognizes GBK names and tags between CP932 `【】` or `％％`
  delimiters in mixed-encoding `.s` scripts. Ambiguous half-width kana alone
  cannot establish mixed encoding. Unicode and text catalogs keep their
  existing decoding rules.
- `relaxed_ruby` skips incomplete `[rb]` tags and uses the first two operands
  when a patch supplies extras. The default reader requires exactly two.

The resource worker asks [crysirror-translation](../crysirror-translation/src/qlie.rs)
to read the profile through the client's asset mount. The profile is limited
to 4096 bytes. Invalid JSON, unknown options and storage errors other than
a missing file stop preparation. Each client retains its own settings.
The profile leaves the project format and native save layout unchanged.

The decoding and ruby cases are adapted from AAAA1111-Lab's
[delimiter handling](https://github.com/AAAA1111-Lab/CrySirror/commit/dccad5c608b78e88d778def00a33784d029c015f)
and [ruby tags](https://github.com/AAAA1111-Lab/CrySirror/commit/3153da0670842d952e65886302016868b6b5ceda).
