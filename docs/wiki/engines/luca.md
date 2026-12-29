# PROTOTYPE LUCA System

[Engine Wiki](../README.md) · [Adapter](../../../crates/crysirror-luca/README.md) · [Native reference](../../native-api/luca.md)

## Selecting a script format

Use the explicit `scenario` object in the [client configuration](../../../crates/crysirror-luca/README.md#direct-scripts)
for a named script entry outside the Harmonia FHD installation profile.
The player uses the project's font and the common 1920 × 1080 canvas.
It opens optional image, voice, music and effect archives under the usual
subdirectories when present. A referenced asset must exist. Title, intro,
Harmonia settings, original saves and gallery access are disabled.

The inspector can list dictionaries and unbound opcode bytes without a game.
With a dialect and a PAK path it lists entry names. Append one or more
scenario names to count original instructions and report conversion errors.
Choose actual scenario entries from that directory. Auxiliary data such as
`_varnum` is not executable.

```sh
cargo run --locked --release -p crysirror-luca --example luca_inspect -- --dialects
cargo run --locked --release -p crysirror-luca --example luca_inspect -- --unmapped
cargo run --locked --release -p crysirror-luca --example luca_inspect -- --dialect lb_en /games/example/SCRIPT.PAK
cargo run --locked --release -p crysirror-luca --example luca_inspect -- --dialect lb_en /games/example/SCRIPT.PAK SEEN0513
cargo run --locked --release -p crysirror-luca --example luca_inspect -- --dialect lb_en /games/example/SCRIPT.PAK --all-seen
cargo run --locked --release -p crysirror-luca --example luca_inspect -- --dialect lb_en /games/example/SCRIPT.PAK _SAYAVOICE
```

Scanning never runs a script. Use `--all-seen` to scan entries named
`SEEN` followed by four digits. The inspector counts broken record
boundaries, operand conversion failures and missing player bindings
separately. A broken boundary stops that entry. For LB_EN the binding
check resolves each TASK against the local `_TASK` directory, checks
BTFUNC selectors, and reports game calls without a player handler.
It prints the first failure per opcode in each category and exits with
an error if any were found. Variable values, branches and resource
availability still require execution.

## [Little Busters!](https://vndb.org/v5) (English Edition)

Pass the extracted game directory or `LITBUS_WIN32.exe` to `play`.
The launcher validates `SEEN0513` in `files/SCRIPT.PAK` and opens the
story in English. Use `--nls ja` for Japanese.

```sh
crysirror play ~/Downloads/game-luca-Little-Busters-English-Edition/
crysirror play ~/Downloads/game-luca-Little-Busters-English-Edition/LITBUS_WIN32.exe --nls ja
```

For an explicit project select `lb_en` with language `en` or `ja` and
entry `SEEN0513`. Set the project root to the installation containing
`LITBUS_WIN32.exe` and `files/`. Keep the flat image, battle, music, sound
and split voice PAKs alongside `files/SCRIPT.PAK`, and the WebM clips in
`files/movie/`. The direct player starts in the story with the project
font. It reads static battle tables from the recognized Win32 executable
without running it. It leaves installation settings and saves alone.

The LB_EN dictionary covers bytes 00–6A. Empty records for EQUV,
FRAMEON, FRAMEOFF, GM and the reserved final slot advance the PC.
EX consumes its optional word. Unknown bytes and malformed records
still report errors. The player loads `_TALKNAME` and `_SAYAVOICE` when
present. Shooting tasks use the latter for localized damage reactions.
LOG adds a review entry and UNDO_CLEAR preserves the text. MOVE2 changes
a secondary offset independently of MOVE. FW retains its image until
the script replaces or clears it.

The story player resolves tasks by name. `task::BattleVS` introduces
the opponents and `task::Calender` shows the date. `task::Meigen` uses
language-specific image pairs and `task::Mission` overlays a banner.
Scripted battles use character poses, animated stats and HP meters,
bilingual logs, voices and timed effects. Ordinary choices retain answers
within the session.

For `task::InfoSelect`, use the arrow keys and Enter or Space, or click a
button. Fast-forward leaves this choice to the player. For `task::MgNA`,
press Enter, Space or the left mouse button to dismiss the instructions.
Press again while the two meters are moving to stop them together. The
meters stay visible during dialogue until the result animation starts.

In baseball practice, press Enter, Space or the left mouse button to
start pitching. Press again as each ball reaches the plate to swing.
Escape or the right mouse button ends the drill early. Confirm the
`task::PtParameterUp` results to return to the story. `task::Popup` shows
localized messages, equipment and titles. The battle VM assigns primary
and secondary titles from the release's own tables. `task::Anime` plays
timed OTHCG overlays during dialogue and supports explicit waits.
`task::Densen` plays three staggered overlays. `task::Moji` shows
animated Japanese or English captions on one or two lines.

In a match meeting, switch between batting and fielding with Left and
Right. Use Up and Down to select a player, then confirm two rows to swap
them. Confirm the last row to finish. During a match, choose a tactic
from the available rows. When the script permits conceding, press Escape
during a match animation, then Enter to give up or Escape to resume.

In the maze, Left and Right turn, Up moves forward and Down backs up.
Aim with the mouse or arrow keys and fire with a click, Enter or Space.
In the timing game, confirm when the indicator crosses the green area.
For a timed story choice the script receives the timeout branch after
three seconds.

In a weapon draw, confirm to slow the reels and confirm again when both
stop. Use the arrows and Enter or click to choose an accessory. Empty
slots keep their original positions and cannot be selected.
See the [native records](../../native-api/luca.md) for selector coverage.

## [Harmonia](https://vndb.org/v16510) (Full HD Edition)

The Windows release with Japanese, English and Simplified Chinese text
has `HarmoniaFHD.exe` beside a `files` directory. Keep `SCRIPT.PAK`,
`PARAM.PAK`, `SYSSE.PAK` and the image, music, sound, voice and font
directories in their original locations. Other editions may use different
engines.

Pass the installation folder or its executable to the desktop launcher.
The launcher checks the script and parameter archives before selecting LUCA.

```sh
crysirror play "/games/Harmonia Full HD Edition" --nls zh-CN
```

The launcher shows the localized warning and four studio logos before
opening the title menu. Press Enter, Space or the left mouse button
to skip one card, or hold Ctrl to advance through all five. The title
music starts as the background zooms out and the menu items fade in.
After the first half second, press again to finish the animation with
Start selected. This press does not begin the story. A cleared game
uses a different close-up, a white fade and a pulsing highlight behind
the selected item. Returning to the title
during play bypasses the startup sequence.

Select with Up and Down or the
pointer. Confirm with Enter, Space or a left click. Escape or a right
click returns from a submenu. Start enters the first chapter. The
title reopens after the ending with updated system progress.

- Load or L opens a read-only slot browser. Click a filled slot or
  press Enter or R to load it.
- Chapter replays completed chapters, numbered 00 through 08.
- Options opens the same settings as the in-story menu.
- Manual opens the localized 15-page guide. Use the wheel, Page Up,
  Page Down or the arrow keys to turn pages. Click a link to jump.
- Extras opens Gallery and Music. C also opens Gallery. Music shows
  unlocked tracks by archive name. Leaving Music restores the title theme.
- Exit ends the session.

Simplified Chinese is the default.
Use `--nls ja` or `--nls en` for Japanese or English. Press Enter, Space
or the left mouse button to advance narration or skip an active opening
voice. While letters are appearing, the first press finishes the text.
Press again to continue. Hold Ctrl to repeat. Release Ctrl after a script
fast-forward stop.

Dialogue defaults to the installation's GOTHIC1 bitmap fonts. Japanese and
English share a bank. Simplified Chinese uses the FONTZC bank. The
player selects 40 px for ordinary dialogue and 35 px for history.
Full pages use 46 px for Japanese and Chinese or 44 px for English. A cross-language load uses the current language's
glyphs. Host labels use the project font.

Ordinary dialogue uses the installed MWIN0 artwork at the bottom of
the screen. Full pages use NWIN. New lines appear 65 pixels apart
without moving the preceding lines. The chapter four intertitle
occupies its own vertically centered row. Loading a slot restores the script's window
mode. English dialogue has a wider text area to fit longer captions.

Press A while text appears or at a dialogue wait to turn on automatic
reading. The AUTO label and timer start when the message is fully
visible and any voice has started. Voice and text waits overlap. Press A again
or use a normal advance button to return to manual reading on that line.
Opening history cancels auto mode. Hold Ctrl for fast-forward.

## System menu

In an installed game, press W, Escape or the right mouse button at a
manual dialogue wait. During auto reading, Escape or a right click first
cancels auto. W opens the menu directly. Use the arrow keys and Enter or
click an icon. Escape and right click go back. Closing the menu leaves
the same line on screen.

- **Save** opens the slot grid. Click a slot or select it and press
  Enter. An occupied slot asks for confirmation before saving.
- **Load** opens the read-only browser. Click a filled slot or press Enter.
- **Quick Save** and **Quick Load** open a preview of slot 121.
  Press Enter or click the action button to confirm. Escape cancels.
- **Options** changes playback settings, including for the held line.
- **Manual** opens the guide. H also opens it from the story or main title.
- **Chapter** restarts a completed chapter. **Title** returns to the
  title screen. **Exit** ends the session. Confirm with Right and Enter
  or click the action button. Cancel is selected initially.

These three actions save changed system progress, including gallery unlocks.
Save to a story slot first if you want to resume at the current line.
If publishing progress fails, the menu stays open with the story intact.

## Options

Use Up and Down or the wheel to select a row. Press Left or Right to
adjust it, or click a slider or switch. W opens a reset prompt with
Cancel selected. Right then Enter restores defaults. Escape goes back.
Leaving Options saves changes in `config.dat` in the game's CrySirror
save folder. Returning from Voice levels alone keeps the changes in memory.
Story loads keep the current settings. If another program changes the file
during play, the menu reports a save failure. You can continue with the
live settings. The launcher still selects the language.

- Auto delay and delay per unit control the reading timer.
- Press T or click **Text** to preview the font, window transparency
  and read colors. Press T or Escape to return. Leaving Options
  applies the changes to the current dialogue without advancing it.
  Japanese and English share five font choices. Simplified Chinese
  remembers its own choice of three. Projects with a custom font
  keep that font.
- On the Text page, move **Text speed** to the right for faster text.
  The rightmost position shows the entire message immediately. Speed
  changes take effect on the next message. Loading a slot always shows
  the saved message in full.
- Turn on **Mark read text** and choose one of 20 colors. Marking is
  off by default. A page can show previously read lines in your chosen
  color alongside new lines in white. Changing colors keeps the same
  line breaks. W on the Text page resets only these text options,
  including the current language bank's font and window transparency.
- Master volume affects music, effects, dialogue and system sounds.
  Each category also has its own level. Muting leaves the playback
  clock running, including the wait for speech to finish.
- Press V in Options or click **Voice levels** for Shiona, Tipi, Rei,
  Madd and Misc. Adjust the selected volume with Left or Right. Press
  Space or click the name to hear a sample. Misc alternates between
  two samples. V or Escape returns to Options and stops the preview.
  These levels affect dialogue, narration and message log replay.
- Voice on advance defaults to Stop. Continue lets a voice finish over
  a silent line. A new voice replaces it.
- Fast-forward defaults to read text only. Ctrl stops at an unread
  line according to the current profile's chapter flags. Release Ctrl
  before starting another fast-forward or after loading a story. Choose
  all text to skip unread lines too.

## Message log

While waiting on a line, press M, Up or Page Up, or scroll up to review earlier
pages. Press V on a page marked [V] to replay its voice clips in order.
Replay replaces any voice still playing on the current line. Moving to
another page stops replay. Down, Page Down or scrolling down moves toward the
current line. Escape, a mouse click, Space or Enter closes review without
advancing the story. History retains up to 500 completed pages, each
with up to 8192 bytes of UTF-8 text.

On pages marked **[J]**, press J to resume from that page. Press Enter
to confirm or Escape to return to the log. Confirming discards later
pages from the current playthrough. The selected line waits for fresh
input. Saved slots, read flags and gallery unlocks stay intact. If the
scene cannot be restored, press Escape and choose another page. Pages
marked **Review only** have no available jump target.

## CG gallery

Press C at a dialogue wait to open the gallery. This cancels auto reading
and holds the current line. Each page shows up to six entries. The
completion rate counts unlocked variations across all 23 entries.

| Action | Controls |
| --- | --- |
| Select an entry | Arrow keys or pointer |
| Change pages | Page Up, Page Down, wheel or the bottom arrows |
| Open an unlocked image | Enter, Space or left click |
| Cycle unlocked variations | Left, Right, wheel, Enter or left click |
| Inspect the extra-tall image | Space switches between fit and actual size. Up and Down pan vertically. |
| Return to the grid or leave the grid | Escape or right click |
| Return directly to the current dialogue | C |

Opening the gallery never unlocks an image. New unlocks are saved at
chapter changes, on a confirmed menu departure and at the end of the story.

## Story saves

At a dialogue wait, S or F1 opens Quick Save. F2 opens Quick Load from
the story or main title. Confirming Quick Save replaces the previous
quick save, including an older CrySirror save numbered 121. An incomplete,
unreadable or changed save blocks replacement. Keep a backup before
replacing an important save. Each file is written separately.

Press L during a dialogue wait to open the client's private save mount.
This cancels auto reading. Slots 001 through 120 appear in groups of
twelve. Existing saves numbered 122–254 appear after these pages for
loading only. Move with the arrow keys or point at a slot to read its timestamp and localized caption.
When the description is blank, the preview uses the saved dialogue references
to retrieve text in the current language.
Use Page Up, Page Down, the wheel or the bottom arrows to turn pages.
Press Escape, L or the right mouse button to return to the same line.

Highlight a slot and press S to save. An empty slot saves immediately.
For an occupied slot, check the number, thumbnail and caption. Cancel is
selected initially. Press Right then Enter or click **Overwrite** to
replace that save. Escape returns to the same slot without writing.
Incomplete, unreadable or changed saves cannot be overwritten. Close and
reopen the browser if another session updated the slot.

Wait for the new thumbnail to appear. The host must support scene
capture. The browser waits for transitions, short animations and finite
screen or layer motions to finish before capture. Escape cancels that
wait. Saving keeps the current line on screen.

The player writes the story, three language descriptions and an RGB
thumbnail. Each file is published separately. An interruption may leave
an incomplete slot. The browser never searches Steam or the game's
original save folder. Keep separate copies of any original saves.

Press R to load the highlighted slot. Selecting a thumbnail alone only
changes the preview. The browser marks incomplete files, incompatible
script builds and invalid return addresses with the game's broken-data
image. The browser waits for any transition, shake or zoom to finish
before checking all three files again. Escape cancels the wait.
If the files changed,
close and reopen the browser to refresh them.

Loading supports ordinary MESSAGE waits with plain text, static pictures,
solid fills and the game's OTHCG sequences. Saves preserve the letterbox
bars, clipped screen planes,
additive layers, PARTS curves, luminance tints and local COLORLEVEL.
TONE can temporarily replace a PARTS curve with per-channel gains.
Setting all three to zero turns a picture black while preserving its
opacity. A plane tint overrides the local tint until cleared. Both
strengths and the original curve survive a save and load.
Rain returns at the saved intensity and restarts its one-second cycle.
SandStorm recreates the scrolling tiles. CollapseNoise restores its
density. SoftFilter rebuilds its two copies of the background.
SionaHorrorFlash starts a new four-second delay before the first
flash. Thunder already playing restarts on its saved channel.
Repeating movement, random drift and opacity cycles restart at their
base positions or opacity. A one-shot flash disappears on load.
Loading restores the current page in your selected language,
restarts its voice and supported music and effects, and imports completed
pages from all 500 possible backlog rows. A voiced line split by a pose
change, zoom or shake resumes at the final click wait. It appears only
once in history. Your system progress stays
in place. Press a fresh advance key to continue the restored line.
If preparation fails, press Escape to resume the original story. The
player leaves the slot files untouched.

## Inspecting an installation

For read-only inspection from the repository root, run

```sh
cargo run --locked --release -p crysirror-luca --example luca_inspect -- "/games/Harmonia Full HD Edition" --opcodes --trace --images --audio --movies
```

Without options the inspector checks archive entry ranges, chapter labels
and dialogue records. It prints counts without scenario text. The optional
checks use the installation and any explicitly supplied save directory.

- `--saves "/path/to/save-copy"` checks the native system pair and
  story slots in a separate directory. It prints read point counts,
  EndRoll status, unlocked image counts and chapter/byte positions. For
  story slots it also reports rollback and backlog lengths, picture and
  caption counts, music ID and active sound effect count. It checks the
  368 × 208 RGB thumbnail and looks up image, music, sound effect and
  voice references from the current record and both history rings in
  the installation. Slot 255 is reserved.
- `--opcodes` counts each opcode byte across the nine chapters, including
  branches skipped during normal play. It reports operand lengths, chapter
  counts and the first matching byte PC. Auxiliary tables are separate.
- `--trace` follows both values of the system condition used by the story,
  checks media IDs and opening image pairs for all three languages, and
  acknowledges external events immediately.
- `--images` decodes CZ pictures and font atlases. Large indexed surfaces
  expand in strips.
- `--audio` reads the audio banks through the shared decoder and checks
  voice references. No output device is opened.
- `--movies` checks the BGMOVIE directory, decodes the MVT streams from
  their original archive ranges, and checks frame geometry and timestamps.
  The optional host test uses `CRYSIRROR_TEST_HARMONIA_FHD` as the game root
  and exercises the opening pair through CrySirror's media workers.

## Story playback

The adapter stages ordinary images, movie surfaces, solid fills and
localized opening pairs through CrySirror layers. It supports delayed
opacity changes, reset on fade completion, group clears, default crossfades,
staggered vertical blinds, mode 13 rule wipes and frame or effect waits. A background can pan
and scale while narration waits for input. The voiced LOG branch uses the
shared audio worker and waits for mixer playback. Music and sound effects
have separate channels with fades and loop regions. The player reads
clip levels from audio archives and per-voice corrections from PARAM.
The Misc slider controls 22 child roles. Imported settings retain each
child's own level. Clip corrections also apply to voice replay and
restored playback.

A spoken line stays on screen when its voice finishes. Continuing
lines can change a character pose or zoom the scene without repeating
a voice. Sound waits can target one channel or a group and can filter by
source ID. Advance stops the matching one-shot sounds and leaves looping
effects alone. Music and sound effect fade waits follow the mixer.
Only the first sixteen effect slots persist in saves. Temporary effects
on slots 16–23 can continue during capture and end on restore.

The second chapter uses
multi-line narration pages and a scrolling dust effect. Each page retains
earlier lines until a MESSAGE finishes the page. Scene shake and zoom
leave the text window stationary. The script can use a different scale
duration during fast-forward.

Later chapters use a luminance tint below the text window, additive
flashes, vertical character arcs and sound effect fade waits. The rain
layer cycles independently of dialogue. It follows a paired shake and
stays still during a shake addressed only to the main screen.
Chapter eight plays three short image sequences. Each lasts half a
second and disappears on fast-forward.

The letterbox sequence crops solid fills in display pixels. The player
applies the title's PARTS curves before per-slot luminance tinting.
SionaHorrorFlash adds lightning and delayed thunder while its picture
is active. Opacity cycles and random drift keep moving during dialogue.
COLORLEVEL can lighten the next background before the first DRAW.

The final chapters use repeated vertical movement, CollapseNoise,
clipped screen planes, full turns, a custom background color and
SoftFilter. The EndRoll task
scrolls the credits over music, then returns control to the script for
the epilogue. The last END halts the player.

To exercise the story player with a local installation, run

```sh
CRYSIRROR_TEST_HARMONIA_FHD="/games/Harmonia Full HD Edition" cargo test --locked --release -p crysirror-luca --test player --test stage -- --include-ignored
```

The player tests compare displayed pages in Japanese, English and Simplified Chinese,
including captions split by pose changes. They check opening playback,
voice lifetime, layer anchoring, scrolling, scene effects and chapter
changes. The stage tests isolate fixed-time animation, movie playback
and voice completion.

## Progress

The player reads `data000.dat` and `data000.info` in the game's private
CrySirror save mount. With both files absent, it creates the pair at the
first chapter change or END with new progress. Completed points, gallery
and music unlocks and script variables persist across launches. Exiting
mid-chapter can lose progress since the last chapter change.

The player never scans Steam directories. Use a separate copy to import
existing progress. Each file is published atomically. An interruption
during initial creation can leave a partial pair, which stops startup.
Keep a backup of both files together.

## Known gaps

The [direct script layouts](../../native-api/luca.md#script-dialects)
share the VM's numeric banks, expression rules and presentation handlers.
Per-release variable initialization, alternate audio and image banks,
canvas sizes and native save layouts require separate verification.
LB_EN uses a generic dialogue panel. The Windows game places Save and
Load in a separate system menu. The direct player has no LB_EN system
menu, title screen, native save or load support, persistent choice
history or support for some battle controls. Baseball contact, fielding,
training bonuses, weapon reel timing and battle effects are approximate.
The side scripts for weapon commentary, inline popup icons and the
original title-history flags for LBFUNC are missing. Random draws use a
fixed seed. Animation easing, opacity, Densen fade timing and Moji
backdrop colours are approximate. The maze uses a top-down view.
Shooting trajectories, damage intervals, timing windows, scoreboard
layout and ending scroll speed are approximations. Inline message
styles and scene-specific audio cues vary from the Windows release.
BTFUNC 300 accepts class indices and the literal indices used in
`SEEN8590`. SG_QUAKE approximates
screen 9 with the text and panel layers and uses a triangular waveform
for modes 1 and 5.

The CL text format, legacy LOG operands,
FLOWERS CS2 commands and release-specific task handlers remain unbound.
Unsupported operations stop at the original PC. The built-in language
selection exposes Japanese, English and Simplified Chinese. Extra French
and traditional Chinese columns are consumed only during decoding.

The [native operation table](../../native-api/luca.md#scenario) describes
the accepted layouts for Harmonia FHD. EQUV (02), FRAMEON (4C), FRAMEOFF
(4D) and FW (4E) have names but no confirmed dispatch in this executable.
The player records their location and follows the FHD loop for empty
records. Nonempty layouts fail. Other LUCA builds may differ.

TASKSCRVAR recognizes the six installed tasks. EX accepts 998 during
ordinary play. Demo control and alternate character volume profiles
remain unsupported. MOVIE handles named MVT entries in BGMOVIE, default
control and an optional final still or fill. External sound IDs, other
movie containers and alternate control modes remain unsupported.

MASK supports aligned stills in the same group. The source channel,
sampling at moving edges, FACE placement and RASTER amplitude still
need comparison with native output. EVSCROLL retains the permission
bit. The host has no matching manual pan control. SHAKE and SHAKELIST
accept zero motor strength. MCARC requires integral radii. PEND and
SCALECOSSIN target secondary screens. Saves reject active portraits,
picture rotation cycles, shakes, pendulums and oscillating scale.

Named expression functions, the two host string slots, task suspension
with WAIT_COUNT −1, positive MESSAGE_WAIT timing, timed voice waits and
delayed volume envelopes remain unsupported. Motion list registration
does not provide timed spline playback or triangle clipping. SELECT accepts plain lists of up to nine choices. Conditional
rows, persistent choice history and read tracking remain unsupported.
DIALOG supports modes 0 and 2. Mode 8 and the original artwork, cues and
transitions for these overlays remain unsupported.
Dynamic strings and modified literal tables cannot be saved in FHD slots.

The adapter handles the story's specific task layouts and screen planes.
Arbitrary secondary screen motion and general UVWH cropping remain
unsupported. TONE accepts finite, nonnegative RGB gains. Layer saturation
and contrast support reductions.
Enhancement, screen-wide inversion and combinations with curves or tint
remain unsupported. SWAP accepts static stills and fills. Lightning, drift and
noise use fixed random seeds. Combined color effects, per-child plane tint,
SoftFilter, flash composition, wipe edges, rain and the credit fades need
native pixel comparison. Replay-specific credit controls are missing.
The mixer uses floating-point gain. Native rounding, limiting at high
levels, optional credit-track adjustments and Windows readback of a newly
created `config.dat` need comparison. Only the FHD layout with 27 roles
and standard slider steps is supported. The native order of the two
Misc voice previews needs comparison.
Story loads require the main title or a manual dialogue wait, an
available dialogue font and a saved
MESSAGE with control 3 or 11. A split wait requires a matching voiced
control 5 caption and a recognized sequence of intervening commands.
Loading supports translation, clipping, size, pivot and repeated rotation
on screens 1 through 3 and a global tint on screen zero. Textured crops, simultaneous motion channels,
movies, an active EndRoll task
and unknown private task data cannot be restored. The player tracks
up to 30 chapter checkpoints. Jumps use completed dialogue pages.
Chapter starts have no separate selector. Up to 500 backlog records
survive a load and save, including rows hidden from review.
When you advance during a pan, fade or zoom, the history stores the
destination scene. Pages with unsupported scene data remain readable
during play but are omitted from the saved history.
Audio restarts without the exact sample position.
Negative callback labels and migration between script builds remain unsupported.
Compatibility with the original Windows player's slot reader still
needs verification.
New system files omit original host task state.
Voice collection data remains unsupported.
Gallery controls use a host overlay. Native menu transitions and exact
cursor placement still need comparison. History uses a host overlay.
Startup timing, skip input, the wipe edge and the highlight phase
after changing pages still need comparison with the Windows player.
The use of the preloaded title copy image (60041) remains unconfirmed.
The intertitle opacity, horizontal spacing, color blending and frame timing
of letter fades at wrapped line breaks need Windows comparison.
Chapter, Music and Options use player layouts. Music labels use archive
names. The system menu uses the installed English icon sheet with
localized selection text. Gesture shortcuts and the original confirmation
graphics are unavailable. The player keeps L for slots,
C for gallery and Space for dialogue advance.
The host panel still controls
line breaks and speaker presentation. The original label layout, exact
baseline placement and antialiasing need comparison. The shared glyph
cache quantizes alpha to 65 levels.
Auto timing uses plain text lengths and the observed mixer end time.
Controller vibration supports simple pulses on the first connected pad.
Shaped envelopes, device selection and physical response need comparison.
Steam achievements stay local to diagnostics. Exact blending, window timing, skip behavior and motion
curves still need comparison with the native window.
