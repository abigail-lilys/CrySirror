# Naughty Dog / Uncharted

[Engine Wiki](../README.md) · Adapter ID: `naughty-dog`

## Game status

| Game or project | Status and evidence | What the test reached |
| --- | --- | --- |
| Uncharted 2: Among Thieves | Gameplay | New Game reached the train escape and Flynn flashback on BCAS20097. Later checkpoint tests do not establish campaign completion. |
| Uncharted: Drake's Fortune | Level viewer and retail CPU-host checks | Title and New Game navigation, original startup film with audio, and opening story/checkpoint assets. Campaign completion is not verified. |
| Uncharted 3: Drake's Deception | Title and script checks | Campaign menu and early London scripts under development. Full pub combat remains unverified. Level viewer available. |

Switch water shader checks cover offline compilation and loading. The Ryujinx boot smoke passed disc detection and the autosave warning with a controlled font input. A subsequent private build reached the actual fixed temple title camera and presented title frames, including the packaged halo passes. Physical Switch, image parity, and gameplay remain unverified.

## Which installation do I open?

Pass the folder containing `PS3_GAME`, not a single PSARC. The detector checks
for `pakNN.psarc` and `pakNN.txt` in `PS3_GAME/USRDIR/build/main`: `pak19`
(Uncharted), `pak22` (Uncharted 2) or `pak23` (Uncharted 3). `--level NAME`
opens a manifest level in the viewer.

```sh
./target/release/crysirror play "/path/to/disc" --detect-only
./target/release/crysirror play "/path/to/disc" --data-dir "/path/to/test-saves"
```

## What can I verify?

For BCAS20097, a clean New Game replay reached Flynn's flashback after the
first train escape. P189
records the inputs, build and results. It does not establish full Chapter 1
or visual parity. A direct checkpoint start is useful for isolating bugs,
but does not verify the route into that checkpoint.

The UC1 CPU-host checks use the retail `pak19`/DC1 installation, not a
UC2 scene or a screenshot comparison. The temple's ordinary path table
keeps the original stored IDs, even when a descriptive name property no
longer hashes to that ID. The PS3 loader passes the whole 20-byte record
at `eabe8 → 1ab900` and lookup reads `SplineData+8` at `1a49f8/1a4a50`.
This restores all five ordinary paths in `temple-0a-ingame` without
automatically enabling its two typed sound paths. Dive Boat reaches the first two stock
boat arrivals and their opening crew motions. Three occupants on the two
opening boats used to stop on the last frame of their rise. Their original
successor enters a looping body with two joint-local aim offsets, and the
renderer now consumes the same ordered layers at the authored neutral
aim parameters. This does not establish target tracking, hit transitions
or defeat. Drake's neutral Dive Boat body loop comes from the retail GRAF v4 player database, not the sequel
DC animation table. The graph layers the stock `idle` joint delta
over `idle-base-big2`, with the original 30 Hz entry sample held on
the delta. The UC1 executable's own IceAnimation command confirms
local joint composition. The CPU host verifies standing head motion
and a changed wrist pose without moving the character up or down;
the first-wave Metal capture shows the resulting neutral stance.
The exact Amazon primary checkpoint now uses that same neutral graph
on hero-default. The separate stock Sullivan base and two additive look
layers are unchanged. All twenty still-entry and steady-run leaves are
loaded with alignment channels into the original shared Player library.
The original controller's scalar ground-speed calculation is separately
checked, including its walking scale, running thresholds and turn
reduction. The original one-argument walk-mode callback writes the current
player's request and cannot change a replacement player. The run graph
resolves eight authored leaves and eight live blend factors. The controller’s
four idle-to-run directions select different stock clip pairs, including
walk-mode alternatives. All 12 distinct entry clips bind to the original
player rig and decode with root keys. The stock WalkMode chooses the slow
leaf for walk or waist-deep wading, and its optional alternate needs both
original gates. The original two-part turn scalar is also isolated and
tested. The ordinary free-camera lane now uses the original left-stick
radial input (inner 0.5, outer 1). OldPlayer calls `11cf98` to assemble its
input at +1240, `11c460` measures the mapped stick radius, and `11d0bc`
stamps it at state +1876 before `28fe78` squares it for the active ground
controller. The installed Amazon session accepts real host device-source
samples and distinguishes .4/.75/1/0 as power 0/.25/1/0; .4 does not move the
player. Aim, fixed/rail cameras, deck and explicit scripted movement keep
their own entries. The present foreground task uses native bits at +0x28
to publish the first blend write (or preserve the previous write). The
Amazon entrance's original 0xc8 clears it. The original second spring's
independent +104 timestamp is not set from arbitrary input. The native
scalar also writes two distinct animation-controller parameters at +0x1c
and +0x20, so neither is used as a direct velocity. The stock run graph's
eight input routes and three first-child weight overrides are decoded;
the nine +0x20 pacing branches feed the original animation phase rather
than position. The original two-child blend consumes both root streams
at `376c88`. Stock `move` and `run-tense` blend their final root Z to
2.3270261 m at half weight. This is an asset-root check, not movement
through collision. The normal ground velocity must still be connected
to the full live blend producers and the remaining root/physics receiver;
the existing 6 m/s fallback is not the stock speed. The first Elena Takes Cover
cue writes the original skill mask and fighting mode on her live continue
instance. Selecting and animating the cover pose still needs the original
NPC controller. The C1 boat follows its own enter and exit clips and retires
only after both completion receipts. The authored 12-second boarding command
starts the two separately bound diver jumps at the live hull heading saved at
dispatch. At 20 seconds, its independent dialogue cue plays Elena's stock
line before Drake's, using actual source retirement, not a nominal wait.
The six later C swimmer templates carry their original outfits and mapped
entry clips. Both group commands select exactly one eligible swimmer after
the original region exclusions and random draw; their stock entry animations
are visible in the CPU host. On the two C births the original arrival
edge (BCUS98103 `38d858`) leaves the last jump key and fades over 0.2 s into
the real pirate idle and three initial aim-strip samples at frames 0, 6 and
2. The samples are composed in that order before the outer blend, rather
than truncating one to fit the host layer budget. Original poses match on
all six stock outfits at sampled blend weights, and both entries are
observed in the mounted first-wave task. These two live actors get separate
initial virtual sidearms from the original AI archetype and factory, each
with eight loaded rounds. The original first-wave zero-alive gate still
waits for actual defeats of the current spawner incarnations.

Jungle A-1's first attack is now admitted after all three of its original
factories are resident. The original exit from `spawn_pirate47_48-1`
sets the atom and the unmodified AI callback calls `spawn-entity` twice
(`pirate-47/48`), then `spawn-npc-in-combat` for `pirate-182`. These
actors are hidden beforehand. The two jumper states reach the same
verified arrival pose after their own stock jumps; the third has no
authored jump entry and receives the separate post-birth combat request.
The CPU-host test directs only the contact sample. It does not simulate
the original AI's skill choice, attacks or death, or assert that the
third actor's initial combat animation runs.

These verified pirate outfits are native class 1 and do not register
the virtual `holster` reserved for classes 5 and 6. Their original
factory therefore uses `rightHand` (BCUS98103 `3cf658..3cf7cc`).
The NPC rig registers that alias as the identity offset on
`r_hand_prop_attachment` (`3b20f4..3b2128`), not Drake's offset
on his wrist. Each living actor gets one original pistol scene following
its own runtime joint, with no attachment on the three dormant Jungle
templates. This is a held mesh, not active targeting, shooting, or damage.

The capsule catalog reads 42 native settings tables (614 shapes) from
`characters-collision-settings.bin`. The original NPC target initializer
selects the exact costume name before its stock fallback
(`3b2684..3b2970`); Jungle A-1 and the first boat wave retain the 15
records belonging to each actual performer. The executable's 13 locator
aliases, including the offset head/neck and rotated spine, are distinct
from the raw joint names. The six Original Drake GRAF grab/draw exports
also bind their actual rig clips; the CD header, not the ANIM item flag,
identifies the two additive variants. None of that admits the live
MoveSequencer attachment transition or shot/health dispatch.

The second-wave checkpoint reuses Drake's original player-1
position and selects Elena’s checkpoint-specific continue-2 instance. It has
12 separate E/F swimmer spawners with four authored outfits and separate
port/starboard positions. Stock E1/E2 and F1 mount their own hull and crew
clips rather than replaying C1. The directed CPU check at this checkpoint
verifies original E1 entry and exit, both crew actions, exactly two eligible
port swimmers, E1 platform retirement and the strict less-than-two live
gate. The live swimmer inherits its original boarder-control profile and
loses that profile when its current incarnation retires. Hiding/revealing
an already living swimmer does not overwrite its profile or entry clip
clock. A crew jump keeps its copied world anchor across a missing hull-pose sample. A render
hide preserves its animation clock; actual hull retirement clears it.
With a directed retirement, the host reaches the later F1/E2 entries and
Drake's following line, then waits at the next retail condition. The verified end-of-table
callback maps first → second → turret
without ending the common lane. A directed terminal-receipt test verifies
that mapping, while an actual battle, boat crew receipts, and first-to-second
passage are not verified. The separate turret checkpoint verifies Elena's
restored skills and four-metre zone, re-arming the swim-failure cue, and
the original D1 hull and seaplane drawables. D1's named attachment now
receives the original scene parameter in row 4, tied to its current hull
incarnation. This is only the guest parameter write, not a simulation of
the attachment. The parent rescue cue at encounter row 5 starts D1's
original enter and idle on their individual animation receipts, then
requests D1's non-waiting exit. The separate float-clock seaplane track
starts the stock flyby after 6.7 seconds. The original wheelhouse rig
owns its independent smoke, fire1, fire2 and fire3 transitions. Its art is
loaded while dormant; actual common-task activation owns the factory birth.
All eight animations were observed on their named actors using stock assets
in the CPU host, which stops at row 17 waiting for the rescue cue.
The 7- and 32-second parallel dialogues each produce both original voices
in order, with the next voice waiting for the first source to finish.
The flyby has a third, separate Elena → Drake → Elena dialogue lane:
its two authored waits precede cue activation; the last line starts
only after the second voice finishes and the authored pause elapses.
All seven voices resolved to stock PCM in the CPU host.
The rescue's stock prop lane advances crane 1, crate 1, crate 2, then
crane 2 on their own authored waits and leaves the third crate idle.
The cranes' sixteen stock foreground pieces follow the animation joints;
the crates' foreground joint is stationary. Retail's separate nav-blocker
setting clears the owned blocker field, not the art joint. This does not
verify camera shake, independent rumble or OldPlayer cover-edge refresh.
D1's named gunner draws with a body and two independent pose axes.
The other stock occupant, crew-d-a, uses the retail default outfit
pir-gdr-1a (the second model in its registered non-random archetype).
The host samples its transition, reload-begin and held reload-idle on
the same live hull heading. The 3-second rescue timer sends the original
go-attack event. The passenger's visual controller waits on the original
clock thresholds before reload-end and the attack animation; it does not
publish an NPC attack, damage, death or IGC receipt. The next 23.5-second
timer fires the original seaplane music child, whose non-looping samples
are observed in the real mixer. The later original timer runs through its
8, 1, 1.2 and 0.6 second waits. It requests the 35-degree markers, temporarily
locks that live player's input and releases both camera requests and the lock.
Start remains available. In the stock CPU run the player stays inside the main
camera region, so its priority 10 still wins over the two priority-9 requests.
D1's original jump command reaches the live hull after go-attack. The gunner
plays the original non-looping jump from the copied *hull body* position and
orientation, rather than following the animated heading socket, with the
original 0.2-second pose blend. This is not proof of NPC landing, health or
combat. The stock aircraft flyby arms a 12-second wait before the rescue
director offers the live seaplane as a contextual process and assigns its
nine zero-valued depth-of-field fields. These are not screen-global zeros:
each field belongs to the same priority-102 director contribution, with
the native old-weight × frame-delta × 5 recurrence. A separate one-second
wait starts the original three voice lines. Losing the aircraft invalidates
its weak offer without dropping the director's contribution or speech.
The cue relinquishes both at the original rescue/sinking handoff.
The playable aircraft look, actual blur, particles and natural combat
are not verified. In the directed stock checkpoint, timer row 28 runs
after the same player regains control. It explicitly deactivates the
rescue cue (native 0x4e5930 → 0x4db290), so the D1 hull does not queue
a late exit after the in-progress idle animation.

The sinking deck is the next lane from that checkpoint. The original
encounter observes the retired rescue instance and activates its sinking
cue. Seven exact plates play their own square or round blowoff clips;
a separate directed test checks that four other plates stay idle and both
authored collision joints follow the requested motion. The original
under-deck sound row resolves the live wheelhouse root and converts
−1 dB to a 0.89125 linear gain. Its five non-looping sample bodies decode;
the original 48 kHz grain start frames are 0, 22200, 22200, 24400 and
35400. Their neutral pitch words are 4340, 4340, 4096, 574 and 683
at unity 4096. Two simultaneous voices share immutable source data,
but have distinct pitch, pan and fractional cursors. The installed stock
bank and EBOOT verify all five dry voice end frames, input envelopes,
and their initial pan words. Both original sound SPU images provide the
same 17-entry table, and their verified two-speaker output orders slots
1 and 6 at 90° and 270°. The CPU checks include both ends of the source
span and the original integer gain mapping for a supplied handler gain.
The positioned listener consumes the original camera-basis slot order and
uses the original inverse-sine and azimuth reduction rather than stereo
balance. The mounted mono SPU also provides a 256-phase, four-tap
resampler, not linear interpolation; its fixed-quantum tap output matches
the decoded SPU for 32 checks at all four authored pitch values.
The mounted `sound1/config/prototypes.txt` has a named override for
`explo-undr-deck`: 5–200 m linear attenuation, −1 dB and duck group 2.
It overrides the default 5–100 m curve. The host worker prepares five
individual PCM sources from the supplied disc, including their delayed
sample starts, the observed 16-frame attack and four-tap filter. All five
start at one output frame. The installed-game mixer test captures a
nonzero initial explosion on one stereo side and observes it switch on a
live 180° camera turn without seeking the voices. Resetting the cue stops
all five in the next mix buffer. The original duck/reverb buses, absolute
hardware amplitude and physical PS3 stereo device output have not been
matched. No other multi-tone Scream program is admitted by this route.
The nearby original shake is a 450-tick procedural lens rotation, not the sequel camera clip.
It changes the forward and up vectors without moving the eye, changing
FOV or replacing the active camera. Its quaternion matches the original
PPC branch for supplied phase seeds. The two separate half-second waits
start the stock shake/audio commands, then signal the two-line voice
child. The directed test requires Elena's speech receipt before Drake's
line and verifies the two stock PCM sources and subtitles. The same local
signal starts Drake's original 71-frame `hero-gets-scared` action on the
stock Dive Boat suit; a separate one-second wait restarts that clip at
phase zero without blending through locomotion again. The first 0.2-second
entry uses the original CutsceneController fader's smoothstep. The directed
CPU test checks that original bytecode submits the clip at the expected
weight and that a stale player generation cannot accept it. The sinking
cue retires once its three parent tracks finish (native 0x4e34a4 →
0x4db3e0); its two-line child has its own lifetime. The original turret
task's completion callback retires the parallel common task and advances
to movie-1. A mounted CPU test follows that original sequence through
the 1280×720 movie decoder and the audible archived English companion.
This starts from the turret checkpoint, not from a naturally cleared
first wave. Controller rumble remains unverified.

At the first-wave checkpoint, boat A1 starts its original four-line
Elena/Drake voice child after 0.75 seconds. The CPU mixer observes all
four distinct disc streams in script order and does not start a line
before the previous source retires. The subsequent voice reaction and
A/B departures still require the original crew-killed signal.

UC1 does not ship the sequel's damage-settings table. CrySirror loads
its separate weapon chain and player settings (23 definitions and 23
profiles in this disc), rather than accepting sequel integer damage
defaults. The original starting-set path reads three 12-byte rows,
not the sequel's four 16-byte rows. The original reset native changes
the saved template without changing the live weapon. On the mounted original
Dive Boat first wave, the pistol starts with 8 loaded and 16 in reserve.
The saved template's 40 is capped to the separate restore limit of 24
before the runtime splits the total into magazine and reserve. The
loaded-plus-reserve cap remains 40. The settings have 17 ammo-pool
definitions, and different weapons can reference the same definition
without sharing magazine size. The fixed turret lacks a pool.
The live Drake carries the stock skinned pistol at the original
holster locator. Its drawable includes the original fire and empty-fire
tracks. The drawn-pistol locator was checked against four stock poses: it
composes two original offsets from the right wrist. The check does not
establish live draw transitions, reload, trigger or hit behavior.
The mounted original `player-aim-settings.bin` keeps four distinct Aiming3
profiles, selected by profile ID with the original exported default on a
miss. The Controls page adjusts the original eleven sensitivity detents
without wrapping and applies the selected value to the decoded tuning.
The CPU check covers the native sensitivity interpolation/scales and the
unscaled settings pair passed to the next routine. BCUS98103 Controls
also has independent Camera Horizontal/Vertical selectors (0x6464f8
and 0x6465c0): Normal and Flipped invert only their respective axes
in the admitted free-look path. Reset Controls restores Normal/Normal
and the middle sensitivity detent. Aiming Horizontal/Vertical remain
disabled; the page still uses host layout and settings are session-only.
UC1 also loads its own four original no-cover zoom packets rather than
interpreting the sequel's distance and lens fields at those offsets. The
retail camera selector distinguishes both shoulder sides and weapon lanes.
OldPlayer's two steering values blend only with a live zoom-camera weight,
and the camera multiplies its separate post-camera packet by that weight's
complement. The mounted title entry verifies the original packet values and
the half-weight arithmetic. The weapon family is read from the original
weapon definition. The same family selects both the correct no-cover
packet and a named controller node in the original player-base GRAF
(pistol, long gun, shotgun, or grenade). The game does not use the draw
clip name for that lookup. This does not establish the gameplay over-shoulder
zoom or draw transition.

The ordinary free follow owner now uses its retail type-11 right-stick
path: radial input conditioning (0.2 to 0.9), independent axis defaults,
lateral-pressure attenuation of pitch, and the authored 60°/s yaw and
90°/s pitch rates with the stock ordinary pitch limits. The original process
scheduler supplies the frame delta at `1256b4`; the LookAround callback
consumes it at `4fffc8`. The installed Amazon checkpoint test waits for
the stock event to release its camera, then compares the guest heading and
the final presented camera: both turn 6° in a 100 ms right-stick sample.
Scripted, scoped, swim and traversal camera owners are separate; this does
not give them authority from a fixed pad sample.
The original player GRAF also supplies the stationary, forward and
backward aiming moves. Their weapon-animation nodes, edge order, and
four authored slot values are kept distinct from the weapon-action
controller. On initialization the original controller requests the
stationary graph at movement length squared at or below 0.25, and the
forward graph above it; this boundary does not use a raw stick value.
The later selection uses a 60-degree entry sector from idle and a zero-dot
crossing once moving. The regional gate is separate: the retail
`no-look-around-1` volume in Jungle A-3 blocks the route by its authored
property, not the area name. The host checks the native plane shape in the
current package frame without waiting for a contact script. L2 no longer
spends UC1 inventory through the sequel's immediate grenade shortcut; the
native UC1 grenade action itself still needs its controller.
The title mounts the graph and all 45 unique pose clips decode on both
the stock Drake and divesuit outfits. The stationary graph uses a
no-arms base, a full-weight neutral weapon layer, and two independent
pitch layers wired to `*aim-ctrl*` outputs 0 and 9. The native scalar
projection preserves the directed yaw and independently normalized
pitch. Its optional mode-edge spring uses the original ten substeps;
1,920 scalar input cases agreed bit-for-bit with the retail PPU loop.
The camera owner, graph scheduling and live input remain separate:
these CPU checks do not make the player aim in a running level.
The zoom packet's shoulder sample has distinct tilted/horizontal bases
and interpolates by the raw primary weight, not the maximum used by
OldPlayer's steering query. The script's aim time is a separate 300 Hz
skill field; the camera predicate instead needs a live, matching
type-10 camera receipt and does not accept a type-11 LookAround request.
The stock type-11 packets separately cap pitch for walking, swimming and
jetski travel. Their input trims pitch under lateral stick pressure rather
than using the script's radial dead zone. The numeric free and targeted
candidates use the original signed angles and shortest-seam blend.
Only ordinary grounded free follow is installed; the targeted owner
and transition remain unbound. The contextual registry
keeps the original 37 ordered rows; lookup uses each row's target SID,
not the export SID or a deduplicated list. Installed Jungle A-1 mounts
a region gated on a particular live subnode, not its eligible or completed
state. Region contact expands by 0.1 relative to its own package origin.
These are input/candidate checks, not a working L2 view or HUD hint.
Original area lighting now has its own UC1 data path. The retail DC
export shares a TypeId with the sequel but has a different class and
shorter body. The legacy reader uses the group's two verified fields
(ambient scale and maximum sun-shadow distance); the sequel reader
rejects UC1 before reading across record boundaries. A camera region
can submit a stable record or a timed mix at priority 10, while a
valid one- or three-argument `set-render-settings` submits at 140.
Stock Dive Boat and Jungle A-0 area records resolve at package-relative
camera positions. The only admitted conditional area program is the
exact Dive Boat reflection selector: its stock callback asks WaterMgr
for unit 14, whose plane is translated by the original level origin and
script offset. UC1's false request clears the current selection, unlike
the sequel. The renderer submits the original receiver with the true
opposite-eye scene when the stock reflection region is active. The
Dive Boat material translates its 74 vertex instructions and 0x1280-byte
fragment program, retains 43 constant bindings and samples the native
mip-filtered reflection at T12. The primary scene publishes LogLuv color
and metric eye-space depth separately; the shader samples both. The
authored nine near mesh chunks use the retail spectrum (a 64×64 SPU
trace is the displacement oracle). Moving the tenth, far water unit
does not move the near chunks.

The original centered T11 wake buffer is 256×256 over the stock 150 m
region. Both water-motion switches and the exact rig are checked before
a Dive Boat StateObject can submit its twelve emissions from seven
animated joint locations. Outside the region, a mist boat produces no
texture write. In an installed-disc Metal comparison of the same
second-wave frame, replacing just T11 with zero removes the measured
wake contribution. The separate moving-history mode has only kernel
validation and is not represented by the centered texture. The complete
shared original RNG history, alternate debug emitter path and other
WaterMgr producers are not implemented.

The original Dive Boat sky has a separate material for the primary and
the reflected camera. Both shader banks, the 1,088-vertex dome and five
textures are recoverable from the stock package. Main sky rotation and
sun angles come from the native regional publisher. The renderer has
separately verified main and planar sky targets. The normal runtime
selects this dome at its original package origin only while the active
Dive Boat camera, WaterMgr receiver and the stock 1×/120 m sky settings
agree. The original sky is visible with the water receiver on Metal in
the second wave without any diagnostic option. Other regions retain
their previous sky route; the current render has not been compared
against a matching PS3 frame.

The retail ordinary motion-blur pass reads `mb-intensity` from the
active camera's render profile and rejects zero before sampling.
All 285 regular profiles on BCUS98103 specify zero, including Dive
Boat. Twenty-five of 1,053 cutscene profiles are nonzero. The original
engine also has distinct chase/planar/radial paths. The stock motion
UV, history-copy/blend, sample gather and two common final composite
shaders have been decoded, and the original A/R/G packed depth
sampler interface has a Metal readback test. In a directed Metal
test, the depth prepass produces a 4-pixel motion vector and the
retail blend adds one quarter of the supplied prior 8-pixel vector,
so the retail color gather uses a 6-pixel history sample. The stock
no-radius branch preserves the input color. This is not gameplay.
Two original Facility-1 `CutScene` spawners feed callbacks that
submit a nonzero profile at entry. The installed copy lacks the
`cutscene7` packages referenced by the original realtime loader.
The original final composition is not yet active in gameplay.
Depth of field is a separate post-process path, not implied by the
sky or the motion settings.

The original UC1 pad reporting now has its own script-stick path.
The host preserves simultaneous L1/L2/R1 as the retail engine's
0x100/0x200/0x400, while `pad-get-info` emits its separate single
priority bit per button field. Its stick vectors go through the retail
radial dead zone (0.5) and clamp at unit length; other games keep their
existing path. A targeted CPU test checks all three inputs and the
native output under partial, central, and fully deflected sticks.
Registered live boarders and Elena use the original fractional vitality.
The UC1 script death command now addresses a literal, resident NPC and
respects its death veto. The mounted test verifies a vetoed command, one
accepted logical death, and no inherited death after a fresh birth.
This does not establish corpse physics, weapon hits, or boat crew deaths
during normal combat. Native A1, A2 and B1 boats own four independent
weak passenger slots after their driver and gunner. Authored A1/A2
names can repeat, but a slot only resolves against the same live object
birth. The mounted first wave has two occupied and two empty A1
passenger slots, with no occupancy for the not-yet-born A2.

The separate common lane now applies the original ocean
camera's five-second heave and ten-second Z rotation to the composed view.
It retains the camera lease across real wave edges and removes it when the
common lane ends. Dive Boat's original camera load region now acquires its
displayed package set, including the previously skipped `dive-ocean`.
Its one ocean and nine detail units use authored water profile 14
(`dive-boat`). The boat contact query tests enabled XZ bounds newest-first,
not render triangles. In the shipped scene both mist anchors resolve to a
detail unit. The original state setter changes only the newest matching
unit, even though nine units share that ID; scene contact can still select
older units and falls back to the ocean wherever no detail unit is active.
The pirate boat's original 41 foreground pieces follow hull joint 3.
The CPU host verifies the C1 platform collision activates with birth and
retires on its kill event. Both crewless mist boats now use the owning
water level's original origin and three-contact height reduction, publish
their original hulls and activate those colliders without a static fallback.
The remaining shared-lane step arms the original swim-failure cue on the
live primary player after the authored timer, rather than starting the cue
on land. Its four original script lanes and both clip assets are validated.
The player resolves the paired animation's authored reference relative to
his live pose, and the original drowning pirate is prepared invisibly.
Dive Boat now reads its separate original 22×1×22 water collision grid:
484 cells, nine pieces and 1,216 recorded water triangles. Four sampled
wet positions, dry deck, outside-grid and excessive depth were checked.
Dive Boat's entry and active surface-contact tests use separate stock
probe origins, respect the same native swim-enable switch, and do not
reuse a prior player's contact after replacement. Disabling WaterUnit ID 100
detaches its registered physics river without deleting all same-ID draw
references. The Jungle A-1 waterfall
runs the original enter/exit swim callbacks for the current player.
In the installed-disc CPU host test, wet entry births the original puppet
and publishes both original animations at the player-relative authored
anchor. The cue sends Fail after 1.5 seconds of paired playback. The stock
Dive Boat task selector waits another four seconds on the tested
non-combat path, then reloads the same checkpoint with a fresh Player.
This does not verify the original camera, rumble, swimmer AI, crew-death
signals, or first-wave completion. The Jungle A-0 introduction
is completed by the shipped region in Jungle A-1. The resident-level
handoff keeps the active player, and Jungle A-1 runs its first AI manager
on the authored side branch. Leaving the original spawn volume sets the
first wave's signal. All three authored costumes are prepared invisibly,
and the two jumpers have individually verified entry animation bindings.
The cover tutorial uses the original AI contact, running-task requirement,
one-use quota and five-second window. Full Pirate controller births and
subsequent combat are not verified; the signal does not finish the encounter.
Jungle A-0 and A-1 now use the original static Type-E geometry: 5,752
and 31,344 faces respectively, with the original packet surface words
and package frames rather than collision synthesized from render meshes.
The combined mounted A-1 Continue fixture crosses the original contour
with physical pad input, retaining actor 260 at incarnation 0, and
records a gravity descent to the lower shelf at about (13.624, 1.029,
13.846). This is a proven terrain intake and host motion, not the entire
original world-sweep/Fall reducer or swimming.
The Jungle A-0 gate's single-frame Triangle prompt resolves its two original
materials from `particle.pak`. Parsing the separate UC1 button table no
longer depends on the incompatible sequel combat HUD records. A mounted
CPU test checks the script-facing request, original 64,560 placement,
pulsing back, full-opacity foreground and expiration without another
request. The seven unmirrored foreground animation profiles now also use
their original frame rates, offsets and frame-by-frame requests.
A focused host test on the retail SixAxis shake cue resolves both
original textures, steps through the `+10, 0, −10, 0` vertical offsets,
and resets the cycle when the request drops. The mirrored, scaling
and sound-enabled button routes are separate.

The stock Dive Boat sidearm has independent hip and right-wrist mount
frames. A directed CPU test on the real first-wave player supplies the
original current-action receipt. The first queued action (tag 1) does
not move the sidearm. Tag 2 on lane 1, for the live player and weapon,
retires the hip mount before showing the wrist mount. The controller
reads the queued tag at +8, not the animation lifecycle state at +4.
The original holster script reverses the transition, and retiring that
player generation hides both. The held owner draws the original pistol
panel from four `particle.pak` materials and clears it when the owner
stows the weapon. The separate UC1 DC layout contains 17 magazine
profiles. Ordinary magazines put each shadow before its colored round,
including the enlarged last loaded round, and attenuate the empty slot's
alpha without dimming its RGB. The held pistol also draws the native
loaded-plus-reserve number through its slot-one retail `game3.fnt`
page. The stock 8 loaded + 16 reserve displays 24, with the leading
space positioning the two digit quads. A total below magazine capacity
uses the original opaque red, and holstering clears both number and
magazine. This verifies presentation after a directed controller
handoff. Physical draw/aim, live ammunition updates, separate reticle
modes, non-English numeric face selection and other weapons remain open.
The A-1 waterfall camera issues the original fixed view using the retail
marker, FOV, and timed blend. This is checked through CPU camera commands,
not by matching gameplay captures. At the completed A-0 gate checkpoint,
the CPU host places the original gate and lock in their authored final poses.
The gate uses the retail UC1 triangle records and the same joint pose for
collision as its mesh; the lock's completed state disables its collision.
This does not establish the live kick sequence or subsequent navigation.
The A-0 introduction also plays the original Drake voice line on its main
IGC track after the authored 0.3-second delay. The retail voice-table layout
keeps sound, facial animation and localized subtitle IDs separate. For the
supported single-line profile, the host admits only keys present in the
mounted speech archive. UC1's optional `speech_language` selects an
installed voice pack independently of the numeric text `language` (English
by default). The mixer plays the original line; this does not draw gameplay
subtitles, animate speech or finish either IGC track.
UC1's Options → Language page uses the original Text, Subtitles and
Speech labels. The Speech row switches among installed language archives
and leaves the text catalog unchanged, with the original bounded selector.
The CPU host verifies navigation through all eight installed packs, the
stock Japanese glyphs and the selected opening movie mix at the mixer.
Text and Subtitles are not interactive on this page. The Speech choice
is session-only; PS3 settings persistence and region-specific lists have
not been reproduced.

Options → Game exposes the distinct original On/Off switch used by
the movie caption chooser (BCUS98103 menu at 0x645e90 and playback at
0xfbe94). The Language menu's subtitle language selector is separate.
The retail movie rows use the real presented picture index, the UC1
four opening quotation keys, and the original selection and draw
gates. The original English quotations are whitespace because the
film already has the lettering. The game3 ANSI font maps the stock
French œ and other Latin punctuation to its own glyph slots; the two
French dictionaries with standalone ANSI œ retain their original IDs.
This does not establish voiced gameplay subtitle presentation, pause
menu parity, cross-session settings persistence or original menu layout.

The Amazon entry selects nine on-disc particle placements through the
original UC1 DC00 bank (496 groups, 848 emitter records). The material
table is also resolved by the exact original case-sensitive name ID.
Ordinary and monastery rays use native shader 126, with their own
textures plus sunlight shadow/map matrices and primary-depth inputs;
mist has a different program and current-depth input. The 126 translation
covers all 50 vertex and 79 fragment instructions, 13 texture fetches,
and nine relocated constant slots. The 126/128 WGSL and both original
texture chains pass validation at the original Amazon entry. Originally
authored fields select the file-sampler and PrimaryDepth filtering.
Independently replayed native cull math checks the camera-facing axial
basis, four size/pivot matrix columns and strict near/far opacity ranges.
Sunlight is a depth-compare input, not the renderer's screen shadow mask.
The four native 1216² regions share a 2432² depth atlas, and the same
sun fit produces the four-texel FP matrix lookup. The receiver samples
the alpha-bearing primary depth separately. Only a draw with both
current-frame sun resources and the current owning camera can run.
The ordinary axial emitters use the original four PPU quad vertices,
COL0 with native visibility, and the FP's authored texture/filter states.
At the installed Amazon entrance, Metal draws four beams with zero
pipeline errors. Setting only their write masks to zero keeps the same
four draw packets, but removes changes of at least 20 RGB levels from
36,211 pixels around the jungle light shafts. This verifies visible
composition and the real scene inputs, not PS3 raster parity.

Amazon's four persistent waterfall mist owners use the separate native
material 162, not the shaft or a later title's effects. The retail
birth stream, original immediate-quad position/UV/normal channels,
volumetric camera and near-clip packet, 72 vertex / 66 fragment
instructions, five texture fetches, two authored nine-mip textures
and current camera D24 sampling (bytes A/R/G) are live. The original
fragment equality and conditional discard are retained. On M4 Max
Metal the mounted waterfall diagnostic lens submits four mist draws
without errors, and a same-frame write-mask control isolates visible
mist around the rocks. The comparison is an engine probe, not a
matched PS3 image or an original gameplay camera. Native global
random-seed order and the large ray's dust are not covered.

Amazon's separate `part-jungle-falls-splash4` emitter uses retail
material `General/Particles/splashfoam/Default`, not mist material 162.
Its independently replayed particle-update SPU applies a 30–80 metre
distance ramp to the rate, quantizes the birth interval in 1/256th of
a native 60 Hz tick and caps this emitter at 100 simultaneous records.
The original 22 birth and 30 update commands drive the projected
billboards' size, rotation, color and lifetime. Selectors 102/104 use
19 VP / 38 FP instructions, two original seven-mip BC1 textures and the
current camera's packed D24. The four owners supply individual batches,
not hand-placed droplets. On the installed Amazon level, after the
6000 ms diagnostic lens has run for 1.7 seconds, Metal receives 90 live
particles per owner and four spray draws without pipeline errors.
Disabling only spray color writes in that same frame changes 25,631
pixels by at least three RGB levels (peak 68). This is evidence of
separate visible composition, not exact PS3 pixels, cross-emitter RNG
ordering, SPU frame cadence, or support for other particle variants.

The separate waterfall sheet in Amazon's `temple-0a.pak` uses its own
stock material under the normal receiver camera. Its four fragments
(1,794 vertices, 2,540 triangles) retain the ten placed joints, packed
unsigned vertex colors, and three nine-mip textures, including the BC2
height mask. Selectors 15/16 share a 61-instruction vertex program
and a 274-instruction fragment program with 21 relocated constant rows
and 15 texture fetches. The fragment receives the live sunlight depth
atlas, its matrix lookup, and the alpha-bearing primary depth. One
Metal test at the mounted waterfall produced one sheet and four mist
draws with no errors, and masking only the sheet's RGB writes isolated
58,077 differences of at least 20 RGB levels in the vertical falls.
The ordinary forward color pass is covered; original distance-LOD fade
dispatch, the projected variant, and matched PS3 raster parity are not.

### Amazon entrance director

The installed `temple-0/amazon-entrance` task owns the three-track
`temple-amazon-intro` (manager cue `0x78f7f04c`). Only this exact 37-row
definition is admitted. Drake and Sullivan both play the original 431-frame
performances on the mounted `igc-amazon-intro-ap-1`; task retirement requires
both actual motion receipts, the four original voice-process receipts, and the
main-to-player `done` signal. The 6-frame, 15 Hz Sullivan nod is a separate
authored additive leaf. It composes over the held end pose without resetting or
substituting his full-body animation.

The named `camera-amazon-intro-igc-1` is an original fixed camera marker with a
75° horizontal lens, not a diagnostic camera. Its priority-7 lens is held for
the stock 2-second row, then the `camera-fade-out` receiver supplies the
original 3-second transition. A mounted CPU-host run issued the matching lens,
played both voice channels, and naturally selected `amazon-intro` at 31.776 s.
The real Metal capture at 14.688 s used that original lens with no pipeline
errors. In a second mounted run using the World 0 streaming selectors, the
camera held for 1.984 s, the parent selected `amazon-intro` at 31.840 s, and
Temple 0B and its movie contact were installed by 31.936 s while preserving
the existing player entity. The original `level-load-15` region loads the
Temple sky before the entrance completes and adds Temple 0B only afterward.
The independent child dialogue starts on the parent signal without blocking
this handoff.

The Temple 0A approach region changes the live player's request to walk and
restores run on exit. A separate stock region disables swimming only during
player contact. Temple 0B's `03a-amazon-intro-1` only requests the movie on
a new player contact while `amazon-intro` is active; neither a held contact
nor finishing the entrance cinematic starts the movie. A directed mounted
test verified the contacts; a separate mounted run played the original movie
without input or skip. All 1,049 video frames were presented, the companion PCM
was audible, and both transports retired before the stock Drake/Sullivan
`temple-found` checkpoint was admitted. It did not exercise an uninterrupted
walk between the two rooms or the head-target pose response.

Temple 0's post-movie graph has two active arms. `temple-found` keeps the
foreground cast, and `break-entrance` has no cast or state process. The
chapter does not advance until both complete. A directed test drives the
authored statue IGC's completion row and the foreground receipt in both
orders. Separately, the installed `temple-found` checkpoint mounts the
statue's original one-frame idle pose with two physical parts and 24
source collision triangles. The settled state restores the original
`push-chunk` end pose with the separate `col_end` compound; a directed
stock-asset test raycasts each of its four 12-triangle children using its
authored transform. The installed Temple 0B checkpoint also verifies
the original contact, a fresh Triangle press (not a held button), and
paired Drake and statue clips with the statue's phase-zero reference.
Its moving collision joint follows the clip; the same entity then takes
the 48-triangle compound and its last authored pose. Only the
`break-entrance` arm completes, and Drake's input returns. This CPU test
directs the contact position only. It does not exercise uninterrupted
progress to the next chapter or verify the statue shot, rumble, or
Sullivan's follow-up movement. His separate audio track plays the original
`amz10-sul-01` two seconds after the action, verified against all 47,124
archived PCM frames and the live voice receipt. The Temple 0B Sullivan
continuation instantiates its original archetype and Amazon outfit as
one live ally. The separate `igc-find-temple-1` contact starts the first
rubble cue. The mounted fixture verifies the full route to the original
`igc-sullivan-pos-4` marker, advancing the mounted walk layers from
authored root motion, and the independent 169,624-frame AMZ02 line on
that ally's mixer channel. The audio track then waits for actual arrival,
takes the stock five-second delay and runs the three AMZ03 lines in order.
The patrol uses the original `ai.bin` +0x10 spline identities and raw
Temple 0B knot lists, not the generic rail follower. Mounted evidence
covers the first physical knots, same-route reissue, and dispatch of
the third route. On the separate lookout contact, that live patrol retires,
Sullivan walks to the original marker and the two original AMZ06 lines
reach the mixer in order. Dynamic gaze and complete third-route traversal
are not verified. A separate mounted path crosses the original World 0
camera region, streams Temple 1, then enters its actual player completion
volume. Both Temple 0 task arms complete through their own producers.
The next foreground is the playable `temple-intro`; `forward-trip` stays
a separate running marker until the stock Dais Room end. Drake and Sullivan
are both instantiated from their native continuation roles. The authored
`cutscene-03c-temple-entrance-1` contact opens the original 03c film.
The original Temple 1 and return-package approach volume switches to walk
only while that task is active, and restores run on exit. The mounted 03c
transport separately presented all 2,207 source frames with original PCM,
then retired both streams naturally and started `temple-intro-post` with its
two authored continuation actors. The separate `igc-sullivan-flashlight-2` contact reaches Sullivan's original
121,520-frame AMZ10 line while Temple Found is still active; it does not
give either actor a light. The separately authored `activate-flashlight-1`
equipment volume recognizes both tasks and both relocated package variants.
On mounted Temple 1 it hands out distinct Drake/Sullivan ownership records;
Sullivan's skinned `flashlight.pak` follows his live pelvis using the original
target-to-bone entry and initial local frame. Drake's native birth clears his
mesh visibility, and his later visibility owner is not implemented. The
stock model source joint, both original halo packets and all six lens-flare
passes are checked without substituting a generic light. The projected
receiver, wrist-switch playback and bat flight remain unimplemented.
The first Temple door's actual `open-door-2` volume completes only
`temple-intro-post` and prepares the original live Sullivan at
`igc-sullivan-pos-22`; `forward-trip` remains independent. Its authored
opening and dropping tracks use their own cue-level input tables and move
the original 12 door / 44 chain collision triangles on the animated joints.
In the mounted test, the actual volume exit then admitted Sullivan's own
navigation order to `position-71`, verified against the relocated Temple 1
NAV and original receiver tolerance. He starts the independent door, chain
and full-body motions. The mounted cart uses the original two AP tracks,
the five-point spline and its joint-bound collision. A Triangle hold and
early release preserve the achieved rail fraction; a second hold past
0.38 continues after release and emits the original cue past 0.99. The
mounted continuation verifies the original let-go speech receipt, three
independent closing tracks, delayed crushed-cart birth, its two terminal
collision bodies and Drake's jump/door-down receipts before restoring
controls. Positioned door and chain requests reach the native joints,
but their multi-grain bank programs are not yet audible. Cart rumble,
camera shake and the cart navigation blocker are not confirmed. The
mounted follow-up proves the original Journal contact, its two voiced
Drake lines and native HUD: L2 starts the spoken prompt, while Select
opens the original skinned book, plays Drake's reader and idle clips,
and Select again retires the book before restoring controls. This
does not verify the original Journal cinematic or focused light.
After the original post-reading voice gate, the same mounted chain
verifies both Sullivan paths, the independently skinned matchbox,
Sullivan's lighting motion and two original 75-degree camera sources:
an immediate priority-zero cut followed by the priority-two 2.5-second
blend. The later camera release returns control. The hidden brazier
StateObject starts six original flame materials under the selected
Temple room's fog. The directed mounted chain verifies live program
packets and the independent 61-frame travelling-fire motion reaching
its terminal pose. The real IGC flag calls then move the three mounted
hanging lamps (3–5) into their original looping burning skins. Lamp 2
does not exist in these packages and is not synthesized. The separate
flicker emitter now publishes the native type-6 point light to the
renderer with the authored radius, RGB, and 256-entry radial transfer.
A 1280×720 Metal capture at 62.424s compares the same real retail
camera/scene with just that light removed. The pillar and ceiling show
the dynamic contribution; 401,129 pixels change by at least 3 RGB
levels. This does not establish PS3 pixel parity, native shadows, or
frustum-visible flame sprites.

The follow-up compared the stock Temple 1 stone material normal program
(FP51, fingerprint `8ccdc7ff4030d586`) with its color resolve program
(FP55, `602bc5c7c779e77f`). The normal pass uses T0 green height,
two different AG normal textures at T1/T2 and the authored vertex
mask exponent. The color pass reads WorldNormal T12, diffuse T13 and
separate specular T14; its material masks are T4/T5. Post `0x3e`
independently computes N·L for diffuse, and reflected-view specular
using the exponent packed into normal alpha. The stock stone's 21
decodes to 21.1121 through the 8-bit intermediate. The host now mounts
both exact normals and the height mask for these identified original
draws only. The same camera/light Metal A/B at 62.522s changes 108
pixels by at least three RGB levels after removing each no-light
control; the peak lighting-only change is four levels. The comparison
also changes the stone import's tangent basis. It is Mac-only evidence
of a modest normal correction, not restored stone/specular parity.

The stock FlickerLight is not proved inherently unshadowed. Type-6
packet +0x50 = 2 passes via PPU `4D3BD4` to the live object's +0x5E,
then `9E00C/9E024` to its record allocator at `175CE0`. On the tested
static branch, `1763C0→176824` interprets this nonzero mode as an
optional slot request; `176430` marks an admitted slot and `176A58`
can write a −1 slot. The separate stock sphere-shadow pass is post
`0x57`; this does not prove that its slot was granted in a captured PS3
frame. CrySirror currently omits this conditional shadow path and
the separate T14 material resolve. Particle color passes have
their own retail additive/LESS-EQUAL depth contract. At the earlier
61.674s camera replay source flame billboards reached the Mac GPU but
did not pass actual scene depth; switching depth off diagnostically
is not release behavior or proof of the original occluder.
Sullivan's lighting terminal is now
retained through animation retirement. The mounted `door-1` task
completes after its own 3s + 4s waits (7.05s observed after terminal),
not when the camera or travelling fire releases. The same mounted chain
then retains Sullivan across the actual `burn-scaffold` successor;
he follows the authored NAV route before three distinct stock lines
reach the English mixer in the 15/20/4-second sequence, without
relocking Drake. The newly routed raw prompt is not proof of its
delayed HUD/contextual-look behavior. Separately, at the stock
`burn-scaffold` checkpoint the exact native event on the real
Temple 1 scaffold starts its 196-frame burn and completes the task
into `calendar`. Its original 16-triangle moving collision remains
through overflow and the following 1.000-second wait, then the same
entity takes the named 38-triangle `col-end` body. An independent
fixture starts at the lamp's real posed foreground joint and observes
the original directional 69-frame animation; the authored 1.500s
state timer delivers the scaffold event. It rejects another entity,
an invalid joint, and repeated contact during the same reaction. This
does not yet verify a physical input-to-contact path in Temple or
the original navmesh change. The cold burn-scaffold checkpoint also
uses the mounted main-floor region's native Follow2 request and the
original type-E floor, not the generic orbit lens: the mounted fit
published 183 stationary frames (75° horizontal FOV). Only the two
loaded Temple 1 packages participate; cache-list names are not loaded
collision. Moving Follow2 is not asserted, and this narrow cold scope
preserves the two preceding natural door-camera cuts. Calendar's two
retail enter regions now start and stop the original Sullivan cue.
The mounted receiver checks his live NAV route plus all five original
grab, point, point-idle, put-back and put-back tail skins. A separate
equipment fixture keeps the same drawable generation through the live
pelvis → wrist → pelvis pose and rejects Drake's different owner.
The cold Calendar checkpoint does not invent earlier equipment, a
stand-in beam or Calendar completion. An independently directed,
mounted Calendar pillar event uses the original 1.5× fall and
2.400-second intermediate phase. It retains the original 192
articulated triangles on the same entity, installs all 348 terminal
triangles at the measured 3.400-second overflow, and offers the
retail Sullivan descent cue. The original three-knot typed ladder is
registered but not enabled before the actual descent. The source
check accepts all 18 cue rows and the original 289-frame 30 Hz
located clip; it distinguishes the lower look target from the
lower navigation goal. A directed chapter handoff retains the
original World-0 scope. The installed checkpoint camera then
selects `level-load-13`, loads the real Temple 2 gameplay package,
and resolves both original lower targets in the Temple coordinate
frame. The loader tracks non-drawable package residency separately
from the visible geometry list. The original hints volume arms three
distinct retail barrel owners. A directed event on an armed barrel runs
the four original cascade rows in order and retires all three barrel
owners. The pillar cue locks and restores Drake's controls around his
mounted reaction and submits the original 0.4 camera rotation.
A separately directed Sullivan approach receipt admits the installed
ladder clip, lowering his same actor by 11.023 m in 9.650 seconds;
the player is not moved and the ladder remains disabled in that fixture.
Projectile admission, blast presentation, the live run to the ladder
and Calendar completion remain outside these checks. These are directed
contacts, not an uninterrupted end-to-end playthrough. The Temple 0B jump-edge
camera independently consumes its original contact: priority 10, a
75-degree fixed lens, a three-second blend, and release on exit. This
does not admit the nearby crossing-only, follow, or pivot cameras.
The native crumble block uses two joint-bound collision groups rather than
a visual proxy. The stock fallback trigger starts the fast crumble clip
without freezing Drake, updates both groups on the same body, and retains
the last pose at overflow. A separate two-piece region owns the original
priority-15, 75-degree fixed shot with its two-second blend. The installed
Temple fixture verifies the two independent release tracks: leaving that
region, and the block reaching `block-in-place`. The ordinary branch
starts from Drake landing on the actual joint support. Its separate
375-tick (1.25-second) input slot suppresses motion and action inputs
without suppressing the camera stick. The mounted fixture checks input
through the scheduled release tick; the native sticky-pusher motion and
release still lack a parity check.

## Implementation and references

- [Adapter guide](../../../crates/crysirror-naughty-dog/README.md)
- [Implementation](../../../crates/crysirror-naughty-dog/src)
- [Installed-game detector](../../../crates/crysirror-launch/src/detect/naughty_dog.rs)

## UC1 reticle

The independent UC1 reticle table has 19 weapon profiles. It is loaded on
boot from the original `HudSettings+0x24` table, with the original dot
pair, weapon-specific frame pair, and separate optional direction-line
textures. A mounted host test uploads the four ordinary pistol textures.
A reticle request is a different frame bit from magazine visibility.
A directed frame on the live first-wave pistol renders its four
unrotated quads in the real engine and expires when the request is
not repeated. The physical aim request is not yet connected, and this
does not enable a default crosshair.

## Known gaps

- **Retail runtime.** Determine native package variant/overlay and streaming priority. Recover typed geometry, VRAM textures and material bindings, scene object placement, animation, camera and physics from their matching data.
