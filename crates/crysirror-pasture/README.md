# crysirror-pasture

Pasture: the private engine behind パスチャーソフト titles, and its first
title archive (`Prison` / `cabi`) for CrySirror.

**Onboarding mode: logic port.** Pasture ships no script or bytecode carrier:
a title is i386 code plus literals inside `game.exe`, so there is no VM to
adopt and no operation catalogue to enumerate. The implemented title archive's
logic is reimplemented in Rust here, against CrySirror's shared services. The
binary is not a NekoPack title (see
[`docs/native-api/pasture.md`](../../docs/native-api/pasture.md) §1).

## Boundary: engine format and title archive

| Layer | What it is | Where |
| --- | --- | --- |
| Engine (`pasture`) | PE32 i386 image, `.tad` picture containers, exe-embedded UTF-16LE text pool, the 261-word `system.dat`, the HLSL shader pair, `system/save.dat` record layout | recognised from the folder structure; shared by the engine's titles |
| Title archive (`prison-i386-2026-06`) | The `Prison` build's RVA tables, day/economy/trust/outbreak rules, save slot layout, HUD line and audio trigger schedule | the only implemented archive; everything under `rules`, `save`, `story`, `render` and `audio_sites` |

Only one title archive exists, so `Config::validate` accepts one ABI profile and
the executable digest selects that archive at boot. A build outside
[`text::TITLE_ARCHIVES`](src/text.rs) is refused by name with every implemented
archive listed: the port never runs another title under these RVA tables.

Second-hand evidence for the shared engine (⚠️ forum posts, not re-measured
here): other パスチャーソフト titles ship the same `system.dat` (Sodom-R) and
`.tad` (Cyborpunk Crisis) files, and the circle's catalogue is about 41 titles.
No second title was analysed, so the format layer is what those posts support;
this crate's rules and tables remain one archive's.

The porting inventory is [`rules::BEHAVIOURS`](src/rules.rs): one row per
behaviour group of the reference's §4 tables, each with its first RVA and either
an implementation or a named `Open` source failure. A row that is not
implemented fails with its name and RVA; nothing is skipped silently.

## Entry

```sh
./target/release/crysirror play "/path/to/game-pasture-Prison"
```

Launch detection reads the folder only:

| Gate | Value |
| --- | --- |
| Structural fingerprint (engine) | `system/system.dat` ∧ `pic/**/*.tad` ∧ `Shaders/*.hlsl` ∧ `game.exe` ∧ no archive container |
| Title archive (digest) | SHA-256 of `game.exe` = `9c5f86d6448d4767ce56bd10c10f85fc30f4ca23be909268f28445fb4bd5da67` → `prison-i386-2026-06` |
| Fingerprint matched, archive not | `unsupported Pasture title archive <digest>` with the implemented archives listed |

The structure is the engine's identity; the digest is the title selector. The
reference build has no `VS_VERSIONINFO` and no export directory to key on, and
every RVA table in this crate belongs to one archive.

## Profile

| Profile | Binary | Architecture | Boundary |
| --- | --- | --- | --- |
| `pasture-i386-2026-06` (engine ABI); title archive `prison-i386-2026-06` | `game.exe` 926,720 B, SHA-256 above, PDB `Prison.pdb` | PE32 i386, image base `0x400000` | Native logic ported to Rust; window, clock, devices and output owned by the CrySirror host |

`Config::validate` refuses any profile other than the ABI profile, because the
title archive is selected from the executable, not configured. A second build is
a second set of RVA tables and a new archive, not an option.

## Mounts

| Mount | Contents | Access |
| --- | --- | --- |
| `Mount::Asset` (game folder) | `game.exe` (read only, hashed and scanned), `pic/**/*.tad`, `sound/{bgm,se,voice}/*.wav`, `system/system.dat`, `Shaders/*.hlsl` | read-only |
| `Mount::Save` (client namespace) | `pasture_NNN.sav` per numbered slot, `pasture_autosave.sav` | writable, one atomic blob per write |

The installation directory is never written. The text pool is not extracted to
disk: it is rebuilt in memory from the user's own executable at boot. The
`pasture_` save names are the title archive's namespace and stay unchanged, so
saves written by the implemented archive keep loading.

## Writable namespace

`HostServices::storage(ClientId)` plus `write_atomic` on `Mount::Save`
(`crysirror-core::service`). A [`SaveBlob`](src/save.rs) is one atomic write:
magic, schema, the 1,044-byte `system.dat` blob and the port section. A partial
or foreign blob fails before any live state is replaced.

The original `system.dat` (`fread(..., 0x414, ...)` @ `0x40f1b`) is imported and
exported byte-for-byte. An original `save.dat` is imported by
`save::import_original` as its native image: 21 records of `0xC18` bytes
(`0xFDF8 = 21 x 0xC18` @ `0x40f56`, base VA `0xc4beca8`), one `write_atomic`
blob in the client Save namespace, never the installation. The spans the
archive fixes are named in `save::SLOT_SPANS`/`save::RECORD_SPANS` (day at
`+8`, 13 records at `+0x2f4`, onset/cooldown/trust words); every other span is
carried verbatim. `save::OriginalSaveDat::{decode_slot, encode_slot,
restore_game_state, load_into_game_state, export_game_state}` maps the image to
and from the port's `GameState` losslessly while preserving the three
zero-reference reserved holes (`+0x014..+0x018`, `+0x038..+0x03C`,
`+0x078..+0x088`) is resolved and
[`tests/save.rs`](tests/save.rs) pins the round trip.

## Encoding policy

- The text pool is UTF-16LE inside `game.exe`; the port reads it as UTF-16LE and
  addresses segments by RVA, never by an extracted id table.
- `wsprintfW` conversions are the pool's own set: `%d`, `%s`, `%%`.
- Native path literals use `\`; they are translated to `/` only when building a
  `VfsPath`. No code-page conversion happens anywhere: the program is a
  wide-char build and the port carries no Shift-JIS/GBK decoder.

## Limits

- Zero behavioural evidence from the original program: `game.exe` is never
  executed, and nothing here is a screen or audio observation.
- One title archive only. The engine's other titles share the format layer, not
  the RVA tables, rules or save layout; they need their own archive.
- The session starts on the native screen mode `0xc4bc2ec`: boot (0) switches to
  the title (1) on its terminal store, the title draws `pic\title.tad` segments
  0/1, the five label segments 3–7 and, under the selected label, the segment-2
  highlight ribbon (`push 2` at `0x4458a`, `882..1172 x 241..267`; the labels
  keep their own `902..1152 x 208..268` quad), and the game (2) draws the `DAY
  %d` HUD. The title menu maps hits at `x in [902,1152]` and `y` within `+/-30`
  of `238 + 85i`; item 0 starts or resumes, item 1 opens the DATA list, item 3
  opens the settings screen (menu state 4, `0x444095`) and item 4 halts the
  session. Item 2 opens the gallery (`crate::gallery::GalleryScreen`, title
  sub-state 3): the category strip, the nine portrait tabs, the 9 × 3 case grid,
  the two arrows and the viewer, with the unlocked-array seam and the two
  container loads. The menu labels are bar textures (no text is stored), the
  `V1.01` version text is not drawn (its literal+colour text family is not one
  of the ported `wsprintfW` sites), and arrow keys have no native poll site, so
  the port binds the delivery frame's D-pad to the same selection word
  (`input::DELIVERY_KEYS`, `title::TitleScreen::navigate`). The new-game start
  is day = 1 (`0x4084c6`) and week = 1 (`0x4084e4`); "continue" resumes the
  autosave record when its day word is non-zero, the branch declaration the
  design's §08.14 item 6 requires.
- The DATA screen is one screen object shared by both entries (`0xc4bde84`): the
  title's item 1 opens it in the load direction (`0xc4bde84 = 1`, `0x44400e`)
  and the game's command-bar item 4 in the save direction (`0x42a2c2`), storing
  game screen state `0x14` (`0x42b2b8` region). It reads the 21 `0xC18` records'
  day word and their `DATA  %d` (`-AUTOSAVE-` on record 0, `0x424b95`) labels;
  the viewport is five rows (`0x423b12`) over the recovered row bands (`y = 193
  + 80i +/- 40`, `x in [204,1076]`), the top row clamps to `0..16`, and the
  wheel, the scrollbar (`[1097,1131] x [132,580]`, step `448/17`) and its two
  arrows step the viewport. A row click enables the action bar (save is offered
  only on the game side and never on the autosave row; load and the delete strip
  work in both directions, `0x423ad0`), and every commit runs through a
  two-button confirmation (states 4 save / 5 overwrite / 6 load / 7 delete,
  `0x423e31`): save writes one slot and stores the record index in
  `system.dat[0]` (`0x430a90`, word store `0x430b07`), load copies the record
  back over the live block (controller target 2, `0x40856a`) and drops the
  presented script page (a record does not carry one), delete clears the slot
  and stores `-1` when the deleted record was the tracked one (`0x430b60`,
  `0x4310be`). All writes stay on `Mount::Save`. The draw body `0x424270` also
  queues the screen's container art before the texts: `sys.tad` segment 0
  (window, `187,91,906,530`), 1 (one four-pixel separator per row at `row +
  38`), 2 (the hovered row's band), 3 (the selected row's marker), 4 (an
  occupied row's delete strip), 5/6/7 (a confirmation button's resting, hovered
  and frame layers), 8 (the track), 9 (the thumb) and `0xa`/`0xb` (the arrows);
  `map.tad` `0xb` (the corner icon); `ward.tad` 1 and 3 (the row icons);
  `item.tad` `8 + hover` (the action buttons) and `0xe`/`0xf` (the close
  button). Deferred art and record residuals without a behaviour row of their
  own: the six per-row icon slots (`pic\unit\<n>.tad` segment 0 at `828 + 25i`
  from the unmodelled record words `0xc4bee78 + 0x30i`), the delete strip's
  hover texture coordinates (`0x477760` against `0x4777b0`), and the two unnamed
  record fields (`+0` `%d` at x 225 and `+0x18` `%d%%` at x 370, not
  interpreted).
- The settings screen (`0x42ec50` update, `0x42f7a0` draw; `crate::settings`)
  edits the five `system.dat` words the body owns: the two-state radio word at
  slot 1 (`0xc4ceaa4`) and the three volume words at slots 2–4 (`0xc4ceaa8`,
  0..=100, reset 80). The volumes apply as shared-mixer gains (`value / 100` on
  the bgm/se/voice channels) and each control replays its measured `se`/voice
  site. A confirmed in-game return carries the controller's destination 0 to
  `Screens::enter_title` — the native return-to-title path
  (`0x40818f`–`0x408206`); the native black fade around that switch is the
  deferred transition render (known difference). The native writes the
  1,044-byte blob back to `system\system.dat`; the port keeps the words in the
  live table (snapshots carry it) and never writes the asset mount — a recorded
  difference. The screen's container art (`pic\menu\{sys,item,map}.tad`) is not
  drawn; only the three value texts sit at their measured boxes (`(836, row -
  20, 200, 40)`, 24 px).
- The game command bar (`0x42a0d0` update, `0x42bf10` draw; `pic\menu\map.tad`
  at RVA `0x76398`) has the six measured slots (`x in [1168,1246]`, `y = 135 +
  82i +/- 39`, hover word `0xc4bdf88` 1-based): the hovered slot draws highlight
  segment 6 and the icons are segments `7 + i`. Slot 0 opens the commission
  board (game screen state 4, entry `0x42a19f`;
  `crate::game::CommissionScreen`): the four 16-byte records at `0xc4bcef0`, the
  `x 962..1052 / y = 193 + 81i +/- 21` hit strip, the close box and the
  right-press close, the per-frame day-expiry shift at `0x426e19`, and the
  recovered draws (title, empty marker, row label/DAY/fee/execute, hover
  segments 6/7). The record writer is not located, so a fresh board is empty;
  the id→action table is wired: 1..5 open the person picker
  (`crate::rooms::AssignRoom`), 6 opens the skills page, and 7 opens the timed
  execution (`crate::rooms::ExecutionRoom`, state `0xa`) over an assigned record
  that passes the `0x7690` readiness predicate. Slot 2 opens the network hub
  (state 6, `crate::game:: NetworkScreen`): the eight unlock words at
  `0xc4bc3cc`, the five service labels at `0x4a2dc0`, the two in-game cell boxes
  gated on the page word `0xc4bdf6c`, and the recovered page-0 draws; cell 1
  opens the shop (`crate::rooms::ShopRoom`, sub-page 1) and cell 2 the live grid
  (`crate::rooms::LiveRoom`, sub-page 2), and each close clears the hub's
  sub-page word. Slot 3 opens the skills page (state 7,
  `crate::game::SkillsScreen`): the nine static rows of `0x47bfa8`, the icon
  strip, the learned seam and the draws; a click settles through
  `SkillsScreen::settle` (spend, learn, exchange or refusal) and the adapter
  plays its se and applies the commission-6 removal and network slot-5 unlock.
  Slot 4 opens the DATA screen in the save direction; slot 5 opens the settings
  screen (the sixth arm after the SIX-slot loop, `cmp [esi+0x30],6` @
  `0x42a340`, store `0x42a3aa`; 08.19 corrects the earlier "no dispatch" reading
  of `0x42a286`, which is slot 4's own arm). Deferred art variants without a
  behaviour of their own: the hovered icon's segment `13 + i` (`0x42c27d`), the
  per-slot alert badge segment `0x2b` (`0x42c3b4`) and the hovered tooltip from
  the label table (`0x4a348c`). The design prose's `115`/`573` and close-button
  `132` do not match their own cited constants; the port follows the measured
  constants `135` (`0x476c74`), `563` (`0x476ecc`) and `140` (`0x476c80`).
- The new-game start loads the intro **script page** from the user's own
  `game.exe` `.data`: 24-byte records at VA `0x488a78` whose kind word is 0
  (text line), 1 (scene command) or `0x16` (page boundary), with the voice word
  at `+0x0C` and the text pointer at `+0x14` resolving into the rebuilt pool.
  The line loop is the measured one (`0x38d40`–`0x38ff7`): the reveal counter
  grows one UTF-16 unit per tick (`0x38f07`), the Ctrl release completes it
  without advancing (`0x38f21`–`0x38f3f`), and the confirm mask (left press
  `0x4a3ff1` or the Ctrl key-up bytes `0x4a3d8a/8b`) only advances a fully
  revealed line (`0x38f47`). The port presents each line whole through the
  shared text service — the per-unit typewriter draw is the recorded known
  difference — and draws the line as the native pair: the black pass at box
  `(122,544,1080,40)` first, the white pass at `(120,542,1080,40)` second,
  `SimHei` at 28 px.
- The page scheduler (`0x315a0`) is decoded as a data table
  ([`src/schedule.rs`](src/schedule.rs)): two dispatch spines on the page base
  VA (`cmp edx` at `0x315c6`, 196 keys; `cmp eax` at `0x35f1a`, 67 keys). 70
  rows are linear and apply their measured operations (stores, `se` sites,
  `0x431120` page loads, effect-object resets, recorded helper calls); 193 rows
  branch on game state inside the case body and fail by name with the case/body
  RVA. A page whose row loads nothing closes after its effect is recorded — the
  native script object's post-boundary lifetime (`0x3b14b`) is a recorded
  difference. The intro row (`0x488a78`, se 7, transition 1, the 440/510
  overlay) and the measured load chain `0x488ad8` → `0x488ec8` run end to end;
  the intro-to-prologue handoff itself is the prologue body's transition-`0x0f`
  gate at `0x1b909`/`0x1ba3f`, not a scheduler row.
- A story frame draws no background, and that is the copy's data, not an
  omission: the record census (4,041 records over the 263 page keys) shows the
  pages the intro/prologue walk plays carry text, speaker, choice, marker and
  boundary records only, no arm of the story body's state machine binds a
  `pic\*.tad` picture, the effect arm's object is drawn with quads and text, and
  a frame starts from the black clear `0x477780` = (0,0,0,1). Inside
  `dialogue-sequencing` the residual closed in 04.3 (2026-12-12): all 263
  `schedule::ROWS` are decoded with `open: None`, the story body (`0x36bd0`)
  executes record kinds 2/3/4/`0x0a`/`0x0b`/`0x0c`/`0x0d`/`0x11`/`0x14`, and the
  five scene bodies (`0x42c9f`/`0x10000a`/`0x1baa0`/`0xf1bd`/`0x421d5`) route
  through `resolve_scene`/`open_scene`; record kinds and page bases outside the
  decoded tables still fail by name with their RVA. `0xc4bdf58 == 0`,
  `0x42e23d`/`0x42e244`). The sequencing stream now runs, but the port does not
  model the two gate words across ticks (scheduler rows carry them as recorded
  effect words), so the bridge stays: the bar draws on every game frame (HUD,
  dialogue line, then the bar) and its input is routed before the dialogue
  advance, so a click that hits the bar or the DATA screen does not consume a
  script line. The bridge is deleted when the two gate words become live state.
- Quick save/load: the program binds no such keys — its window procedure polls
  only the three modifiers (`0x444a1a`–`0x444b9d`) and the three mouse buttons
  (`0x425bc1`/`0x425bf9`/`0x425c2a`), and no other key-state source is imported.
  The port invents no F5/F9 binding; the delivery table's
  `quicksave`/`quickload` steps are mapped onto the DATA screen's save and load
  confirmations and are recorded as such there.
- The `sound\{bgm,se,voice}` trigger sites are inline in the recovered logic.
  All 186 loader calls are registered ([`audio::TRIGGERS`](src/audio_sites.rs))
  and every one carries a `Resolution`: 176 name their file in their own bytes,
  and the ten non-immediate rows carry the decoded shape their block reads
  (eight take a run-time `TriggerContext` — a roll, a page word or a record
  voice word — and two are pinned to one file by a guard).
  [`audio::play_cue`](src/audio.rs) resolves either kind with the group's loop
  policy, so BGM loops and SE/Voice one-shot. The three channel groups are
  declared at boot and start silent; the title gallery's viewer init fires the
  roll and bank cues, and no gameplay scene has been played against the original
  program, so nothing here claims a sound of the original was heard.
- Original-save compatibility is limited to `system.dat`; no retail (unpatched)
  layout was inspected.

## Platform matrix

| Target | State | Evidence class |
| --- | --- | --- |
| Desktop (macOS, Windows, Linux; wgpu + winit) | built and unit-tested; no original-program comparison | compilation + synthetic fixtures only |
| Switch (deko3d/NVN) and PS Vita (GXM) | shared render/audio path only; this adapter adds no platform code | not built for this change |

The adapter owns no window, no device, no pixel decoder, no audio decoder and no
shader: composition, text shaping and mixing come from `crysirror-scene`,
`crysirror-wgpu`, `crysirror-text` and `crysirror-audio`.
