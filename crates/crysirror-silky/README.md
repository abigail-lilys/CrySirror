# Silky MES

Mode: `adopt`. Reviewed profiles are `kimaten-patch-title` and [`fuyukuru-101`](FUYUKURU.md).
Use `crysirror play PATH/kimaten_patch.exe` for Kimagure Temptation.
For Fuyukuru, pass the selected Japanese executable
as described in the [1.01 installation guide](FUYUKURU.md).
The executable is read as data. Detection checks the digest and startup marker,
respects explicit executable selection and mounts each required ARC separately.
Unsupported revisions fail visibly. No installed game is included.

## Kimaten profile

Title, opening, settings, slots, portrait viewer, CG gallery and authored scene recall.
After the opening, the bounded MES interpreter runs the first investigation,
the move to the café and acquisition of the investigation notebook. The
same interpreter runs subsequent investigations, choices, nested scenarios,
dynamic CG, movie and staff sequences through six endings. CrySirror
`SK02` sidecars preserve pending actions, hotspots, evidence, navigation,
choices and dialogue. The title collections include CG, Scene and Music.

## Native contract

The executable's embedded startup setting names `start.mes`. MES string instruction operands used by this profile are NUL-terminated, with PCs relative to the end of the two little-endian label tables. A bounded worker checks the executable, both modules and the startup library against the reviewed revision. It resolves the startup library and next module from START at code offsets 0x3b2 and 0x700. In MAIN the background binding at 0x5d0 and atlas binding at 0x618 feed the title controller reached at the call at 0x650.

Native initialization at preferred VA 0x492890 loads `TITLE.AREA` and draws six buttons. Each little-endian record holds an ID and two corners. The native draw routine at 0x493010 uses the ID to index position and size tables. Its source Y is the base Y plus the button height times the state. Continue and Load use row 3 on a first visit. The adapter reads the tables from the user's PE and checks their geometry against the AREA and image dimensions. It publishes retained image layers and atlas UVs to the shared scene service. Resource indexing, LZSS, AKB decoding, rendering and physical input belong to CrySirror.

The native title update at 0x493940 staggers the six button entrances by 100 ms. After a 5000 ms hold, it chooses a different expression from cells 0, 1, 2 and 4 of `TITLEA_P.AKB`. The 447×341 expression at (602, 13) fades in at 16 alpha units per update and becomes the base for the next fade. The adapter samples the entrance and fade on the host clock at 16 ms intervals and uses shared image layers for compositing. The visual selection is random and does not reproduce the original generator's seed.

## Ownership and validation

The launcher owns detection and scoped mounts. The adapter owns the executable
profile, script decisions, native input and wait policy, and slot interpretation.
Decoding, animated models, rendering and device output use shared services.
The adapter uses the presentation clock for portrait animation. Fixed-step
hosts fall back to logical time. A replacement pose is published only when
the required assets are ready. Opening checkpoints and native save data have
distinct layouts. Use an isolated data directory for compatibility testing.

Run `cargo test --release --locked -p crysirror-silky --lib` for synthetic
regressions. The ignored integration cases need local, revision-matched inputs.
Set `KIMATEN_SCENE_SCRIPTS` to the reviewed MES/LIB directory and
`KIMATEN_ROOM_CUES` to its matching VO directory for the room checks.
Model checks use `KIMATEN_PORTRAIT_MODELS` and `KIMATEN_CG_MODELS`.
Before running with `-- --include-ignored --test-threads=1`, supply the
per-test local chapter checkpoints for both routes, particle references
and movie inputs named in the ignored tests. Use fresh copies of saves
and an isolated `--data-dir` for player runs.
See [scope and limitations].

The [MES contract](ROOM_MES.md) documents operands, waits and chapter transfers.

Later modules use the same service and save boundary. The optional movie ARC
is mounted when present. Playback needs the corresponding movie assets.
The adapter selects source-frame loop markers, native volume increments,
the presentation schedule and profile-specific particle parameters. The
shared services do not infer those choices from the game name.

The CG, Scene and Music menus resolve IDs 0xa00 through 0xa02 against
the two other destinations. A transition from Music ends preview playback
and restores the menu track. Exit returns to Bonus. Collection navigation
does not grant progress. Six ending markers survive a return to MAIN and
a subsequent restart. Synthetic cases exercise input, locking and lifecycle.

## Known gaps

This is a revision-specific adapter. Other Silky editions, unrestricted
save interchange, every optional route and exact frame timing on all
devices remain unverified. Unsupported program layouts and unknown services
must remain explicit. Private reference drivers, captures, progress data and
local checkpoint injection are outside the package.

Windows checks cover one installed revision. The six ending checks use
separate late-game saves. Voice completion, transition cadence, unmeasured
animation phases and platform-specific shader behavior still require
case-by-case evidence. Console hardware needs independent validation.
Room history uses the existing backlog layout and starts afresh on a slot load.

`SK02` resumes a matching suspended MES call in CrySirror. Native room
slot import and export, including the companion flags, selections and
thumbnails, remain outside this profile.

