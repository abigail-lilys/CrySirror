# ILLUSION legacy 3D engines

[Engine Wiki](../README.md) · [Native formats and state](../../../crates/crysirror-illusion/README.md)

## Discovery

Use `crysirror play <directory-or-executable> --detect-only`. The
[detector](../../../crates/crysirror-launch/src/detect/illusion.rs)
runs after existing engines, including [Unity](unity.md). It looks for
a 32-bit x86 player with an ILLUSION registry path and native ground-map
and camera references, together with a validated ground map or paired
external index. The executable is read as data. Different executable
names, pack stems and numbers of packs are allowed. The 2004 AI2 registry
profile identifies Jinkou Shoujo 2. Other matching players report
`legacy-x86` without asserting compatibility with another title.

## AI2 startup and controls

An installation with the scenery pack, ground maps 00 through 09 and
the opening resources (`AI2_03_00.pp`, `AI2_03_01.pp`, `AI2_07_00.pp`)
boots through [the original menu layouts](../../../crates/crysirror-illusion/src/ai2/opening.rs).
The title, setup and direct scene use a 1280×960 canvas. Pointer tracks
use the same pixel coordinates. The 832×960 portrait is rendered beside
the panel at native scale. The title camera holds still during setup.
Click or press Escape to skip the logo. Choose the first title item to
begin setup. The name keyboards take one to six kana. Right click deletes
the last kana. Click the confirmation cell or press Enter to accept.
Use the vertical tabs to change editor pages, select a field and pick a
row. Click outside the list to close it. Drag the RGB sliders or use the
palette on the face and hair pages. Drag the portrait to turn or tilt it.
Press Down once to fit the hair and again for a full-length view. Up
returns to the face. Right click resets the camera for the current tab.
The red End tab advances to the second name. Confirm the pair to enter
the first environment. Escape during setup returns to the title.

The October 2004 [editor packs](../../../crates/crysirror-illusion/src/ai2/editor.rs)
supply the front, back and side hair (AI2_05_00 through AI2_05_02) and
eyebrows (AI2_00_01). A recognized AIX_03_00 adds two front and four
back styles to the base ten and seven. The last three skin choices share
a face texture set.

The body and blood type tabs show the standing model when AI2_08_00 and
AI2_00_01 are recognized. Drag the body slider to update the clothes and
skeleton together. On the body tab, click one of the three outfit icons
or use Left and Right. The outfit presets are a CrySirror editor addition.
They use the installed garment meshes and textures. The shared cloth solver
moves the shirt hem, skirt and long hair in the standing view. Switching
outfits or resuming after a pause resets the particles to the current pose.

### Companion and scene controls

With the matching clothing and texture packs, setup transfers the selected
head, hair, body and outfit to a [companion](../../../crates/crysirror-illusion/src/ai2/player/partner.rs).
The scene draws the rig and scenery with shared depth. The companion walks
between connected waypoints. In the house, the installed point bank supplies
activity destinations. These are CrySirror controls.

| Input | Action |
| --- | --- |
| C | Call the companion along the recorded route toward the player. Play the optional `DATA/call.wav` through the host mixer. |
| Z | Greet within 52 map units. Each gesture adds one point to the heart meter and gradually shortens following distance. |
| T | Toggle following the player. The footprint marks active following. |
| R | Track the companion with the camera. Turn manually to release tracking. |
| F1 | Pause to adjust call volume, reversed turning or the status display. Change rows with Up and Down and values with Left and Right. Enter or F1 saves, Escape cancels. |
| F5 | Save the last reached waypoint, facing, setup, companion waypoint, facing, heart meter and follow preference. |
| F6 | Save the scene recording since entry. The limit is 108,000 simulation steps. |
| Escape | Return to the title from gameplay or playback. |

Clicking the companion greets at close range or calls from farther away.
The call drives selector 89 with the current distance, route state and
heading. The scene uses a greeting gesture for its response pose.

The second title item resumes a [checkpoint](../../../crates/crysirror-illusion/src/ai2/checkpoint.rs).
The third opens the last [scene recording](../../../crates/crysirror-illusion/src/ai2/replay.rs).
Choose a row and press Enter. Playback uses the recorded inputs and simulation
intervals, ignores live movement, and holds the last frame until Escape.
Recordings contain no game assets and require the same installation.

The client save mount holds `ai2-waypoint.cs`, `ai2-replay.cs` and
`ai2-options.cs`. Existing October 2004 `DataFile/<name>/<name>_dNN.aid`
records also supply setup and the closest navigation node. After loading
one of those records, F5 additionally writes `ai2-export.aid` on the save
mount. It updates known setup, area and player pose fields in a copy of the
imported record. Opaque fields retain their imported values, so the copy
cannot represent a new native world or resume an in-flight action.

## AI2 direct scene playback

Use `crysirror play <directory-or-executable>` on an AI2 installation
with an OBJM scene pack (`DATA/AI2_01.pp`) and ground maps 00 through
09. Without the opening resources, the `ai2-scene` entry opens the first
environment directly. Left and Right turn the camera. Up, Enter or left click follows the closest
forward route heading, and Down requests the opposite direction. Hold a
direction to continue past the next waypoint. Right click on the ground
at rest to travel to the nearest waypoint along its recorded path.
The shared physics world checks the ground hit. At rest, Space follows the
shortest recorded route to an exit and loads the linked scene. The
viewer projects each `Exit_mNN` frame onto the nearest connected waypoint.
Arrival uses the reciprocal exit when available. Tab or Page Down advances
to the next area and Page Up returns to the previous area.

The [scene player](../../../crates/crysirror-illusion/src/ai2/player.rs)
pairs ground map N with model `m(N+1)_00.x`. It binds the walk and wait
program to the route table and places a first-person camera above its
moving position. This camera, travel speed and scene selection are viewer
controls that apply after setup or during direct scene playback.

Without an assembled companion, press R in the house (area 1) with
`AI2_08_02.pp` present to follow a
separate route actor. Press R again or move to return to the observer.
This viewer control issues the [roam request](../../../crates/crysirror-illusion/src/ai2/roam.rs)
and repeats it when the activity ends. The actor executes selectors
55–57 against the house point groups. The observer checkpoint does not
save the route actor. The original daily schedule and partner appearance
are separate from this control.

## Resource layouts

| Layout | Meaning |
| --- | --- |
| `OBJM` | Hierarchical rigid meshes, material colors, UVs and BMP/TGA textures in the AI2 scenery pack. |
| `AI2_08_02.pp` | Two sets of named point hierarchies per area in DirectX text and OBJM format. Only the primary set supplies destinations for activity selection. |
| `gmap-10` | Up to ten indexed collision mesh parts, triangle planes, 27-byte navigation nodes, recorded routes and lengths. A missing path stays unreachable. Route cost uses the XZ plane. |
| `camera-7` | A bank of up to 20 seven-float camera presets. Camera selection wraps and each bank retains its own cursor. |
| `index-128` | A table of 128 little-endian positions and 128 corresponding 512-byte blocks. The first position is 20. Occupancy and pack bounds are validated. Slot counts do not give resource counts. |
| `points-5x50` | Five groups of three-component points with trailing used counts. |
| `settings-12` | Twelve little-endian configuration words. Unidentified options retain their original values. |

The preset editor consumes CrySirror input press edges. S appends the
current pose, F inserts at the cursor, R applies a preset and advances,
D removes the last applied preset and W rewinds. These bindings apply
only to the editor phase. Collision submission skips zero-area triangles
without renumbering entries in the original meshes.

The player references DirectX `.X` files with the `xof 0302txt 0032`
header. The shared reader supports uncompressed text and binary 0302/0303
geometry, UVs, rigid transforms, skinning, matrix and TRS keys. The host
can advance independent animation sets on the same rig. Clip time uses
the declared tick rate or an explicit rate supplied by the caller.
Discovery reports loose `.X` meshes in the data folder, native tracks in
the 0302 text export layout and bounded WAVE sources. The host does not
play audio during detection.

## Scene playback

[Stage](../../../crates/crysirror-illusion/src/stage.rs) consumes an
explicit camera preset, native tick rate, named geometry, selected
animation tracks, lights and textures supplied by its caller. Frame
updates combine camera input, stored-route movement, skeletal motion,
material and lighting keys, and atlas selection. The caller controls
walking speed and camera editing mode. Pausing freezes these updates.
The shared renderer receives a scene and a matching material list.

Linear interpolation of native material and light colour keys and
row-major atlas coordinates are compatibility choices. Manual, loop and
one-shot tracks select cells within the supplied image. Native positions
are converted to the shared scene basis at the rendering boundary.

## Jinkou Shoujo 2 behavior and scene dispatch

The October 22, 2004 x86 build starts in mode 17. The
[scene director](../../../crates/crysirror-illusion/src/ai2/scene.rs)
models the logo fade, four-second hold and skip, title (0), two setup
phases (2), cancellation and entry to gameplay (1). The opening player supplies menu events, setup choices and UI resources. The main loop at
`0x43cf30` clamps frame time to 99 ms and smooths fades over six samples.

[Action selection](../../../crates/crysirror-illusion/src/ai2/program.rs)
at `0x485320` expands 50 selectors into actor-local sequences. It reads
the primary or alternate intent. Direct calls supply a selector ID, any
saved sequence fields and the random sample for selector 92.

The [planner](../../../crates/crysirror-illusion/src/ai2/decision.rs)
uses six saturating counters, a priority floor and a decision lock.
The day animation at `0x41f2c0` signals hour changes, including midnight.
Every third hour can advance the counters at `0x4aa6e0`. A roam request
at `0x4a7a50` chooses selector 55, 56 or 57. A fixed location or a
map/group/kind object key resolves to a caller-bound ground point,
orientation and pose. Actor targets are sampled before movement.

Selector 18 changes destinations within a sequence. On map 4 it can
insert one of two detours before or after the return walk. The actor
owns this expanded sequence. Frame publication also commits the random
stream, day clock, scene requests and one-shot sound cues.

[Dining](../../../crates/crysirror-illusion/src/ai2/dining.rs) starts
with selector 27. Intents 28 and 29 keep its program cursor. Actions
47, 49 and 51 bind locations 51, 52 and 53. Action 54 extends the sequence
according to player area, height, visibility and distance. The invitation
waits for the scene's engagement and acknowledgment. The timeout branch
uses the original 0.01-per-millisecond scale. Dish and food state controls
the opacity of the corresponding named scene objects.

[Map selection](../../../crates/crysirror-illusion/src/stage/control/areas.rs)
uses the eleven area levels, caller-supplied map entries and object transforms.
For an unrestricted location request, the controller samples an eligible
map before selecting a transform. It excludes the interiors of blocked
rectangles and fails if no transform remains. Sampling from the allowed
set can consume fewer random draws than the original retry loop.

[Encounters](../../../crates/crysirror-illusion/src/ai2/encounter.rs)
can extend an active program with approach, response or departure slots.
Action 137 selects the farthest bound object within 110 degrees of player
heading, falling back to random object and transform selection. The scene
owner supplies visibility, reaction choice and external animation feedback.

[Execution](../../../crates/crysirror-illusion/src/ai2.rs) uses a slot
index at actor offset `+0xefc`, a count at `+0xf00` and up to 256
32-bit action IDs at `+0xf04`. The per-action timer and threshold are
single-precision seconds at `+0x4378` and `+0x437c`. The update at
`0x485010` consumes one result from `0x48c000` per frame. Return 0
continues, 1 selects the next action and 2 ends the sequence. The
terminal PC depends on the action.

| Action IDs | Behavior |
| --- | --- |
| 0, 4, 15, 21, 29, 49, 51, 94, 128, 131, 145, 148 | Route progress and arrival with host-resolved waypoints |
| 7, 9, 116, 117, 118, 137, 138 | Tracked movement, proximity, priority interruption and departure |
| 47, 48, 50, 53, 54, 55, 106, 107, 108, 112, 113 | Kitchen and table routes, serving, player invitation, waiting, fading and cleanup |
| 119, 120, 121, 125, 132, 133, 134, 136 | Approach and signal sequences, animation cues and dynamic branches |
| 32, 33, 35, 52, 96, 97, 99, 100, 114, 129, 130 | Location turns, rest by game hours, timed poses and interaction signals |
| 36, 37, 38, 115, 146, 147, 149, 150 | Round trip, scene handoffs, fades and map 4 detours |
| 42, 44, 45, 46 | Approach triggers, timing, pose and prop changes, sound requests |
| 1, 5, 66 | Timed waits, including target facing for 5 and 66 |
| 12, 13, 20, 22, 23, 24, 93, 152 | Pose, time, interruption, proximity and target-dependent transitions |
| 151, 153, 155 | Route poses, effect and voice requests, target-height placement and timed scene cues |
| 92, 101, 154 | Explicit completion or slot advance |

## Known gaps

The direct scene entry supports the ten paired base environments. The
eleventh navigation map has no established model pairing. The scene
reader infers texture bindings by filename order, file type and size.
Unused images and palette variants can make the mapping ambiguous.
Animated props, scrolling textures, original lighting, full sound banks
and original camera matching remain outside this entry. The separate index
payloads are opaque. The actor interpreter is specific to AI2.
A common scenario language across titles has not been established.
Priority 1 and 5 handling includes selected reactions. The full autonomous
reaction picker, fixed location and exclusion bindings, and some programs
such as selectors 5 and 90 remain incomplete. The invitation approach
uses a reachable waypoint near the player. Direct collision probes and
the original fallback search are not reproduced. The scene owner must
bind native places, clips, props and sound resources, and service scene
transitions. The editor uses a short standing animation and three
clothed presets. Cloth weights and body colliders are approximations.
Details covered by clothes and blood type remain profile data. The
companion uses bounded idle, walking and greeting clips. The heart
meter and route choices approximate interaction. Full native relationships,
daily schedules and activity-specific poses still need bindings. New native
AID creation, original recording formats, the full voice and music event
tables and original option semantics remain unresolved. Unsupported actions fail with the action ID and slot.
Installations without the paired scene layout remain recognition-only.
