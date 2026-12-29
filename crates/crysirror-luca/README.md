# PROTOTYPE LUCA System

Mode: `adopt`. The initial profile covers the trilingual Windows release
of *Harmonia Full HD Edition*. This workspace crate owns the scenario
state machine, native IDs and script event semantics. It has no dependency
on another game VM, graphics backend or output device.

## Direct scripts

Set the optional client configuration field `scenario` to choose an
explicit dialect and directory entry. It opens the named PAK at `root`
or in `root/files`. The example opens the first story script of the Win32
release of *Little Busters! English Edition*. Set `root` to the extracted
installation containing `LITBUS_WIN32.exe` and `files/`. Keep the PAKs and
`movie/` under `files/`. Scripted battles read static tables from the
executable as an asset. CrySirror never runs it. For another release use
its own dialect and native entry name.

```json
{
  "language": "en",
  "font": "default",
  "scenario": { "dialect": "lb_en", "archive": "SCRIPT.PAK", "entry": "SEEN0513" }
}
```

`Scenario::from_pak` exposes the same entry point to embedders.
`Dialect::record` returns the original byte and position. `Dialect::decode`
uses a caller-owned scratch buffer to resolve the VM operation without
changing the backing code. `Operation::Native` carries this common dispatch
number. Override the entire mnemonic dictionary with `scenario.opcodes`
only for a known compatible operand layout. The array starts at byte zero.
Use `UNKNOWN` for a hole. See the [format references](src/profile/README.md)
and the [engine wiki](../../docs/wiki/engines/luca.md) for inspection,
available layouts and limitations.

## Harmonia FHD player

With the `runtime` feature, `adapter::register` installs the `luca`
factory for a 1920 × 1080 client. Set `root` to the asset-relative folder
containing `files` (empty by default), `language` to `ja`, `en` or `zh-CN`,
and optionally set `font` to a project font alias. Installed launches set
`title: true` and `intro: true`. Projects that omit both keep direct entry
at chapter 1 and halt at END. Setting only `title` opens the menu immediately.
`intro` requires `title`. Rust callers constructing `Config` literals should
set `scenario: None` and `intro: false` to retain their existing behavior.

On cold boot the title worker also decodes the localized SYSCG warning.
The owner keeps one startup image at a time in slots `0x4c556100` through
`0x4c556104` and schedules a cancellable decode of the following logo.
The first image is ready before the presentation clock starts. Between
cards the owner holds the outgoing fill until the next decode completes.
After the last card, title music starts under a zoom and staggered menu
fade. The owner samples the native timing and submits changes to shared
layer transforms, opacity and a feathered wipe. On a cleared game the
worker also prepares the temporary close-up with the title images.
The selected item on the cleared title uses a shared oscillator to
modulate the middle sheet column behind its label. Skipping the
animation consumes the press. Restore requests are unavailable until
the temporary layers have retired. Returning from a chapter or the
ending goes straight to the title.

The title holds the scenario at PC zero. A worker reads the selected
SYSCG sheet, logo, backdrop and music bank entry. The owner publishes
images and layers beginning at `0x4c556000` and uses the host music
channel until Start, Exit or a successful staged load. Menu effects use
channel 2 and the installation's SYSSE bank. The Chapter
selector enters completed chapters within this same session. At END
the worker carries the system profile and write guard into a fresh
scenario. The owner retains the registered faces and replaces the
story layers, channels and history with the updated title.
During installed play, W, Escape or a right click opens the system menu at
a manual MESSAGE wait. H opens the manual. The menu uses the two focus rows
of PARTS `system_icon` and SYSSE channel 26. Save and Load select separate
slot modes. A confirmed title return, chapter replay or exit prepares a
new scenario with a copy of the live system profile and write guard. The
owner keeps the held MESSAGE and its layers until this operation succeeds.

Options controls auto timing, master and category volume, voice continuation
and fast-forward scope. With `title: true`, the startup worker reads
`config.dat` from the client save mount. Closing Options publishes changed
settings on the worker. A failed write leaves the live settings and story
intact. Project language still selects text and graphics. Direct scenario
clients ignore this file and use their project timing.
The mixer keeps the player's gain separate from saved script levels.
Story loads retain the live profile and settings. Read-only fast-forward
is the installed default. An unread line in that mode or FFSTOP blocks
a held Ctrl until release.
V in Options opens character levels. The boot worker reads the localized
labels and per-clip masks from PARAM entry 991. In installed mode it also
reads six SYSVOICE previews. The menu owns preview channel 27, separate
from the story voice and menu cues. A restored line uses the current
speaker mix. History uses per-clip attenuation on a single playlist.
The adapter applies archive levels and signed PARAM adjustments through
shared decode gain. Music and system sliders use half the increment of
the master slider. Script and user settings remain independent of clip
corrections.
The manual retains one localized page with its link highlights and
loads another page on demand. The music list plays unlocked archive
entries without modifying unlocks.

With `font: "default"` and FHD font archives present, the startup worker
imports the selected style from the Japanese/English or Simplified
Chinese bank. Each bank defaults to GOTHIC1.
Full pages use the installed 46 px face in Japanese and Chinese, or
44 px in English. Ordinary dialogue and history use the host's 40 px
and 35 px choices respectively. The client waits for all three scoped
precomputed faces before displaying the first page.
A missing selected bank or malformed strike fails startup. Projects without
font archives and projects specifying another alias use the project font.
Overlay labels continue to use the configured host font.

The decode worker reads the two message backgrounds from PARTS once
per session. MWIN0 and NWIN share 11,404,800 bytes of retained RGBA
storage across the live and candidate scenarios. The owner publishes
each surface on first use. CLOSE_WINDOW removes the layers while keeping
the bindings for the next page. Load and rewind retire outgoing bindings
at commit. A reduced project with no font banks, system voice samples
or message art uses the plain panel. An incomplete pair is an error.

The Text page under Options prepares a candidate font set on the worker,
then registers all three faces through the client font service. The preview
owns this set until the user exits Options. If any strike fails,
the menu returns to the active style and leaves the file untouched.
At exit the window repaints its held message before releasing the
old faces. Changing the font, window opacity or read color does not
advance the script, restart voice playback or append a history entry.
Story loads and history jumps keep the live fonts and preferences.
Each MESSAGE keeps its initial read flag until the page ends. A restored
page resolves these flags from the live profile before presentation.
Full pages use one wrapped glyph run with a 65 px baseline pitch.
The script selects a fixed viewport. Additional lines leave earlier
rows in place. The owner builds the run from the client text snapshot
before audio replacement. The same positions apply during reveal,
at the input wait and after a load. Ordinary dialogue returns to text
paint after reveal.

Title mode uses the saved Text speed or the native default of 6.
Direct entry retains instant text. The client prepares the wrapped
page once for a new message and samples the shared `GlyphFade` from
the host clock. Only the new row fades. A manual advance during reveal
completes the text and leaves the MESSAGE receipt outstanding. Authorized
fast-forward may complete both. A restored wait never replays a fade.
Diagnostics expose the stored delay in `options.text_speed` and distinguish
`revealing_text` from the completed `input` wait.

One cancellable worker owns the scenario and its archive readers during
startup, execution and resource preparation. Each completed operation
returns ownership to the client thread. Only this thread submits layers,
media and audio, polls waits and acknowledges the event. The client reserves
audio channel 0 for voice, 1 for music and 2–25 for sound effects. It uses
layers `0x4c550100` and `0x4c550101` for the dialogue window. A voiced
MESSAGE waits for audio publication before accepting input. A continued
caption keeps its voice through a staged pose change or zoom and waits
on the matching finish record. Voice EOF alone cannot turn the page.

FADE_WINDOW animates the panel and text together without blocking.
SELECT and DIALOG hold the current script receipt while the host displays
choices on layers starting at `0x4c550107`. Use the arrow keys and Enter
or click a button. Escape cancels DIALOG. The `dialog` diagnostic covers
both prompts. SELECT uses zero-based row indices. DIALOG writes one-based
button numbers or zero on cancellation.

Press A during reveal or a MESSAGE input wait to toggle auto mode.
The timer uses host logical time, starts after reveal and voice
publication and keeps layer
`0x4c550105` visible while armed. Optional `auto_timing` settings use
the native slider steps. The defaults are `{"base":4,"per_unit":4}`.
`base` ranges from 0 to 12 quarter-second steps. `per_unit` ranges from
0 to 15 eightieths of a second per unit. A manual advance cancels the
timer without completing the message. Review and fast-forward cancel it
as well. LOG_END and script effect waits retain their own clocks.

The optional review overlay uses layers `0x4c550102` through `0x4c550104`
and `0x4c550106` for the localized jump prompt.
Only a completed page enters the client's shared `PageHistory` service.
The host retains at most 500 pages of up to 8192 UTF-8 bytes each.
A continued caption occupies one entry, including when the final
wait carries an empty string. Reviewing leaves the current message and
outstanding VM event in place. History stores up to 64 voice IDs per page.
V replaces the live voice on channel zero with a shared audio playlist.
The worker reads up to 16 MiB of encoded clips on demand. Changing pages
or closing review cancels outstanding reads and stops playback.

J opens a confirmation for a page with an eligible scene record.
Escape returns to review. Enter asks a worker to build an in-memory
story slot from the selected record and older history. The host
uses the same prepared replacement as a slot load. Only the review's
own request can replace the session while review is open. A failed
preparation leaves the old wait and history selected. A committed
jump retains system progress and waits for new input. No slot is written.

At a MESSAGE input wait, C opens the CG gallery and cancels auto.
The worker resolves the gallery table and decodes the UI and unlocked
thumbnails. Selecting an entry requests one full image at a time.
The owner reserves layers and image slots starting at `0x4c554000`
and alternates full views between slots `0x4c554020` and `0x4c554021`.
Escape or right click returns one level. C closes both levels. Closing
drops pending reads and releases the client images. The held MESSAGE
continues to require a fresh input. See the [engine wiki](../../docs/wiki/engines/luca.md#cg-gallery)
for navigation.

At the same wait, L opens the save browser on layers starting
at `0x4c555000`. It lists only the client's save mount and decodes one
sheet on the worker. The owner alternates thumbnail slots starting at
`0x4c555010` and `0x4c555020` and releases the previous sheet after
publication. Press R to load the selected slot. The worker rechecks the
three files against the preview before requesting a runtime restore.
If the current message overlaps a transition, shake or zoom, the browser
retains the selection and lets the stage retire those resources before
the worker reads the files. Escape cancels the pending load.
Neither preview nor load writes to the slot. Escape closes the browser
and cancels outstanding file reads before handoff to the runtime.

The L browser accepts S on slots 001 through 120. The system Save menu
also accepts Enter or a click on a slot. Empty slots start capture immediately.
A readable occupied slot opens a confirmation with Cancel selected. Right
selects Overwrite and Enter confirms. A click on Overwrite also confirms.
The page, slot and preview revision stay fixed while the dialog is open.
Escape returns to the grid. Slots 122 through 254 remain read-only. If the
MESSAGE overlaps a transition, zoom, quake, one-shot sequence or finite
motion, the browser retains the selected position while the host clock
advances the effect. Escape cancels this wait. Once the picture settles,
the owner freezes local script state, picture IDs before localization,
scene transforms and live mixer channels. It requests a
host clock and a layer capture below order [8, 0]. The worker encodes
and parses the slot, checks resources and scans the save mount again.
For new saves all three filenames must be free. Publication reserves all names and
writes the thumbnail, story and metadata in that order. Each write is
atomic. Failed groups use best-effort rollback. The browser can cancel
a pending capture and waits for admitted writes before closing.

At a dialogue wait S or F1 opens Quick Save. F2 opens Quick Load there
or at the main title. Each uses a single confirmation panel for slot 121.
Both ordinary and quick replacements require a readable preview and the
same three file revisions at publication. When storage supports leases,
the worker holds `luca-slot-NNN` for the selected number during creation
or replacement. A busy lease rejects the write. The worker preserves
filename casing and restores earlier parts on failure only while they
still match its own output. The three individual replacements cannot
guarantee recovery after a process crash or exclude external writers.

The native backlog holds up to 500 records. A new page with unsupported
tasks still appears in local review and ages out older pages, but has no
disk record. Imported records keep their original bytes even when review
cannot display them. The separate 30-entry ring tracks JUMPPOINT
checkpoints, including the pending chapter start before the first
completed page. Both rings are newest first on disk. A jump discards
newer history and removes the target until the next acknowledgment.

The SandStorm task reserves
22 child layers starting at `0x4c550200` and seven image handles starting
at `0x4c550300`. The first blinds transition publishes a reusable mask
at `0x4c550400`. WIPE reserves `0x4c550401` for the lifetime of its
transition. Screen shake and zoom use a temporary scene parent
at `0x4c550500` below the dialogue window. The screen tone backdrop at
`0x4c550600` samples scene groups 0–7 before the dialogue is drawn.
SionaHorrorFlash owns the additive flash at `0x4c550601` while slot
(5, 0) owns the task. The mixer alternates thunder on effect slots 7 and 8.
Planes 1–3 use clip parents at `0x4c550051` through `0x4c550053`.
CollapseNoise uses up to 40 child layers at `0x4c550640` through
`0x4c550667`. SoftFilter reuses the background texture on two children
at `0x4c550670` and `0x4c550671`. Removing the parent retires the children.
The player resolves custom fills from SCRIPT's `_colorbg` on the worker.
Animated OTHCG images use a block of 64 publication IDs per slot starting
at `0x4c550700`. The worker packs three white coverage frames into each
RGB texture and keeps colored frames intact. The client advances a shared
frame clock with integer script ticks, changes the selected mask channel
or image, and releases the set when the slot is retired. A full-color
group allocates no mask. Saved sequences use the same worker and
clock as IMAGELOAD. The worker counts the packed textures against
the restored scene's 128 MiB image limit.
The resource worker expands PARTS tone curves to 256 × 1 RGB tables.
The client caches each published table at `0x4c552000 + curve_id` until
stage shutdown. Local TONE gains take priority over the PARTS table.
The shared layer filter applies the selected lookup, then COLORLEVEL,
then the luminance tint. A nonzero packed COLORLEVEL without a tint
uses the color mix alone. A nonzero plane tint overrides its children's
local strengths until cleared.
Native effect slots 0–15 can appear in a save. Slots 16–23 are
temporary. A negative playback index selects the first free temporary
slot. SE_WAIT checks the optional source ID and skips looping effects.
The owner holds one event for the whole selected group and completes it
once all matches finish or the reader stops them. BGM_WAIT_FADE and
SE_WAIT_FADE use the shared mixer’s incoming, gain and stop counters.
Music uses channel 1. A replacement can use channels 28–42 while
the previous tracks fade. BGM_ASYNC_FADE_STOP retires only stopping
tracks. CHAR_VOLUME selects the empty override profile in FHD.
EndRoll reserves layer IDs `0x4c553000` through `0x4c553010`. The
worker splits both scrolling strips into tiles up to 1920 pixels high.
The owner holds the scenario until the music and final fade are complete,
then retires the tiles and resumes the epilogue. Halt and error release outputs.

## Native system data

The worker recognizes a copy of the Harmonia FHD `data000.info` and
`data000.dat` pair in the client's save mount. With neither file present,
the worker initializes the installed script's flag banks in memory.
At a chapter change, END or confirmed menu departure with new progress the owner requests local
civil time and the worker exclusively reserves both names before writing.
Each file is atomic. Initial creation can leave a partial pair after a
crash. A partial or invalid pair fails preparation. Later changes replace
only the data file at the same checkpoints. Existing metadata, including
its timestamp, remains intact.
Use a private copy. A comparison before writing detects intervening
changes but does not provide a cross-process lock.

`save::check_info` validates localized metadata. `save::SystemData::parse`
checks the system file against the installed script and gallery tables.
`Harmonia::gallery` loads native variation groups and image-to-bit
mappings. `SystemData::cg_unlocked` checks an image ID and
`SystemData::gallery_preview` returns the first unlocked variation for
a zero-based page and entry. Each client owns its own progress.
`save::StoryPreview::parse` checks the three story files and returns a
localized label set, local time, thumbnail, current dialogue and script
location. The preview and `save::slot_location` share the same validation.
`save::StoryData::parse` checks the current scenario and both history rings
against the installed chapters, including all active return addresses.
`current`, `rollback` and `backlog` expose native state records. The two
history lists are newest first. `StoryData::assets` groups archive IDs by
media type across all three collections. The player validates picture task
fields on restore. Repacking preserves even unrecognized task bytes.

`StoryData::prepare_scenario` builds a detached script context with a new
session and no outstanding receipt. Its first fetch starts at the stored
byte PC. The caller must keep it separate from the live player until system
progress, native tasks, layers, dialogue and audio are ready to commit.
`StoryData::encode` repacks the original stream without editing its
unidentified sections. `save::encode_thumbnail` expects an already scaled
368 × 208 surface. These operations run on workers and return data to the
caller. Generic runtime snapshots remain unsupported.

The player opts into [staged original restore](../../docs/adr/0099-staged-original-save-restore.md)
from the idle main title or a manual MESSAGE wait. The title's Load
panel has no capture path. Successful replacement retires the panel,
title images and audio together. Failed loads keep the menu live.
The host accepts the native `dataNNN.dat`
bytes. The candidate shares the target client's registered faces or uses
its static project font. It keeps a copy of
current system progress and the original write guard. It reissues the
saved MESSAGE receipt, resolves pictures, sequences and audio, and
rebuilds completed backlog pages. The worker validates sparse screen parents,
picture rows and fill crops and decodes each referenced PARTS curve once.
Picture rows preserve the TONE bits, curve ID, COLORLEVEL and local
SEPIA independently of the effective filter at save time.
The candidate installs parents before children and uses the same filter
commands as a live DRAW. In the six-entry FHD task table, SandStorm
and CollapseNoise attach to a transparent picture. SionaHorrorFlash
and SoftFilter retain their original owner textures. The worker counts
the seven storm textures against the image budget and the thunder source
against the audio budget. MCMOVE, MCFADE and CUSTOMMOVE drift restart
from the saved base pose. History uses the scripted MOVE, SCALE and FADE
destinations even while the renderer interpolates. A full-scene tint
samples the frozen layers below it during thumbnail capture. For a split
line, the saved PC is the empty finish and the caption offset identifies
the earlier voiced MESSAGE.
The adapter checks the intervening instructions and the pair's suffix,
then restores the localized text and voice without replaying scene cues.
The live client retains its existing
layers and channels until the runtime commits all replacements together.
The new audio trackers own the replacement channels, including stops
on message completion and shutdown. A failed candidate leaves the
previous wait available. See the [player limits](../../docs/wiki/engines/luca.md)
for unsupported saved states.

## Opening a Harmonia FHD scenario

Pass the client's readers for `files/SCRIPT.PAK` and `files/PARAM.PAK`
and its `DecodeContext` to `Harmonia::open`. The profile checks the
numbered chapter sequence and the auxiliary table IDs. Each PAK has an
independent numbering space. A single client can mount several packs with
the same first ID. Treat the files as immutable for the session.

Use the shared `crysirror_resource::luca_pak::LucaPak` archive format for
named and numeric lookups. It opens bounded subreaders. The shared
`luca_lzw` module handles word-packed label files and both CZ packing
modes. `crysirror_image::luca_cz::CzImage` retains indexed surfaces for
region reads. Use `region` for font glyphs and large scrolling pictures.
The shared audio decoder accepts an Ogg entry reader directly.

## Execution contract

The session owner calls `Scenario::run` on a worker with its client decode
context and a system variable provider. A chapter jump checks the target
directory entry and instruction boundary before replacing live code.
Each event retains the original byte PC. The owner dispatches its operation
and calls `complete` once with the same event when the host finishes.
Repeating `run` during a wait is an error. Failed loads retain the old
chapter. The instruction budget bounds work between yields.

Use the same `Language` for `Dialogue::localized` and `Opening::images`.
An opening event resolves two image loads against the client's OTHCG bank.
Wait for both resources before applying the pair in order and completing
the event. A missing variant is an error.

### Script state and waiting

A scenario owns its signed and unsigned numeric banks, localized references,
string storage, motion tables and random generator. Assignments and conditional
branches share the integer expression parser. The owner supplies fast-forward
state through #24003 and the FHD profile value through #24005. Unsupported
host queries fail at the instruction that issued them. Use `--opcodes` with
`luca_inspect` to inventory the installed chapter records before tracing.

The session clock keeps frame counts, absolute millisecond deadlines and a
resettable frame counter independent. SE_WAIT_COUNT observes playback without
stopping the source. VOICE waits for publication of a numbered clip or, with
ID zero, for the current clip to finish. Prepared speech uses the ordinary
message speaker groups. The last PRINTF output appears in VM diagnostics.
The resource worker retains at most 128 MiB of explicitly prefetched still
images per client. CLOSE_PRELOAD_FILE releases the worker reference. Live
layers keep their resources until the owner retires them.

### Opening presentation

Construct `Stage::new(&vm)` once for the scenario. Reserve the client's
screen transition and layer IDs starting at `0x4c550000` for the 80
ordinary slots. Build `Pictures` from OTHCG, BGMOVIE and the relevant
still banks. For operations accepted by `Pictures::accepts`, run
`prepare` with the event on a resource worker. Submit the result to
`Stage::submit` on the owner. The stage completes these events itself.
The host advances its media and layer clocks. Call `Stage::poll` with
monotonic simulation milliseconds even while another service holds the
scenario. Never resume the VM while the stage is waiting. On shutdown
call `close` before discarding the client.

The owner holds foreground MOVIE on media handle 368. It presents
the first published picture on layer `0x4c550602`, retires the stream
at end or skip and commits the requested ending picture. FACE uses
message layer `0x4c55010d`. MASK follows the current publication of
an aligned still when its source is replaced. Picture and secondary
screen effects continue at 60 Hz while a message or timer holds the VM.
Finite shakes release WAIT after the resting pose is restored.

IMAGELOAD, INIT and FADE stage changes until DRAW, WAIT or MESSAGE.
IMAGEUPDATE maintains the live anchor across changes in crop and canvas.
The player snapshots effective Ctrl state for each worker handoff. This
supplies #24003 and respects FFSTOP until release. The stage preserves
forced scale and MOVE durations on the fast path. Opacity cycles and
small random displacements continue across message waits. Replacing
the slot retires these non-blocking effects. The shared
layer service owns the pixels, motion tracks and screen transition.
The owner retains replaced resources until the batch commits. An
unsupported effect, placement or layer address fails explicitly.

When using the lower-level movie API independently, call
`MovieSource::prepare` with the bank and decode context on the resource
worker. After preparation, the owner calls `play` with a free client-local
media ID. Keep the scenario event pending until `MovieLayer::surface`
returns a path. The layer's `display` dimensions may differ from the visible
video size. Retire the media handle with `remove` once the layer leaves the
scene.

### Voiced opening logs

For the nonzero system variable 26021 branch, assign an exclusive
`VoiceChannel` to the scenario. Prepare voiced LOG_BEGIN events with
`LogVoice::prepare` against VOICE.PAK on the resource worker. Call
`begin` on the owner and poll until publication. Hand LOG_END to
`end` and poll until natural completion or skip. The channel completes
both events. The host advances the mixer independently. Call `close`
to cancel pending publication and retire playback. Other settings, silent
logs and the ordinary MESSAGE path have separate semantics.

`Operation::Native` requires a handler for the supplied opcode and operand
layout. An execution host must report unsupported commands at the supplied
location. The command-line inspector has an explicit dry trace mode that
acknowledges events without performing their side effects. It never starts
a player or writes save files.

[Game layout and inspection](../../docs/wiki/engines/luca.md) ·
[Native records and operations](../../docs/native-api/luca.md)

## Provenance

CrySirror owns the Rust implementation under the workspace licence.
The [opcode dictionaries](src/profile/README.md) use MIT-licensed
LuckSystem and LucaSystemTools format tables with the original notices.
Evidence for FHD control flow comes from the locally supplied Win64 build
and its data tables. The native reference identifies the branches by RVA.
No game code, executable, fonts, scenario text or assets are bundled.
