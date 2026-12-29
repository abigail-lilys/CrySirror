# Kimaten investigation and scenario execution

## Reviewed scope

New Game uses the existing opening controller through the first 142 messages.
The investigation starts at label 142 in `01.MES`. The reviewed route then
crosses into `01_02.MES`, reaches café dialogue 83–85 and unlocks the first
six notebook entries at labels 183–184. Later scenarios carry the same
machine through investigations, choices and six ending routes. The
profile admits the scripts listed in `src/profile/scenarios.rs`.
The earlier player hashes and
original slot numbers below identify historical comparisons. Validate a
new build through ordinary play with an isolated data directory.

## Profile and addresses

The R21 code baseline is `10d1962c`. Read the installed `01.MES`, `01_02.MES` and `LIBLARY.LIB` from the scoped script mount. The primary label entries are little-endian byte offsets from the end of both tables. Labels in these story modules identify the `0x19` instruction itself. Branch operands are big-endian offsets into the same code body. The two story modules have 492 and 761 labels respectively. The library has no labels. Its 52 registrations use an argument count, an identifier and a `0x16` registration whose operand skips the function body.

The reference executable for these observations has SHA-256 `5cd4c8839bf90546fa229c05e04d8b7c987c2691bcbdf454374ed7719e7bfa0f`. At preferred VA `0x4bd67c` its interpreter fetches an opcode and dispatches through the tables at `0x4bda34` and `0x4bd974`. `0x14` pops the predicate and seeks only on zero. `0x15` always seeks. `0x16` pops both registration values and seeks over the function. `0x17` pops an identifier, then as many arguments as the registration specifies. The last supplied argument occupies local index zero.

The multiplication handler at `0x4a7e90` pops two values and calls the integer multiply at `0x4a7982`. The following byte is a separate opcode. In the message flag expressions, `0x36 0x3d` multiplies and then ORs the integer result with the masked previous value. The OR helper is at `0x4a7a97`. The local store at `0x4aa6e0` likewise uses stack operands. The newline handler at `0x4aafc0` does fetch a byte from the stream. Two third-party catalogues describe different instruction widths. The implemented widths above follow the installed executable. [Silky catalogue](https://github.com/TesterTesterov/mesScriptAsseAndDisassembler/blob/e7301f1b9ff1be15084594b6b4fdbf7c0f72ba41/silky_mes.py) · [AI6WIN catalogue](https://github.com/TesterTesterov/AI6WINScriptTool/blob/ab32ab1937666d401e58a6c2da423dac80fa2b3d/ai6win_mes.py)

The signed comparison at opcode `0x40` pops the right operand and then the left, pushing 1 for left less than or equal to right and 0 otherwise. The dispatch at `0x4bd8e4` reaches `0x4a8770`, with `cmp` at `0x4a87bb` and `setle` at `0x4a87c5`. The six sites include both chapter transfer predicates at `05_04.MES:0x5360` and `06_1.MES:0xfe10`. Equality takes the same branch as a smaller score.

## Script and original-player observations

The library registration pass derives every function's arity, entry and end from the LIB file. Execution maintains a return stack and frame-local operands. A system call can suspend with its instruction PC and arguments intact until the host supplies its result. The interpreter bounds variable indices, strings, stack size, calls and instruction count.

Record service 27 uses the two low words of its key operands. Command 4 at native VA `0x4b9430` copies a range from the secondary tagged bank into the named record. Command 2 at `0x4b90f0` restores that range to a supplied starting slot, and returns 1 for a match or 0 for a missing record. Commands 5 and 6 remove one record or a whole key group. The alternate byte store `0x11` writes a separate bank at native object offset `0x30`. The normal byte bank is at `0x18`.

| Site in 01.MES | Evidence |
| --- | --- |
| Label 142, `0xa2ee` | End of the linear opening. Control reaches the action setup through labels 143 and 144. |
| Label 144, `0xa3c8` | System call 29, group 42. Action availability is populated from the byte flag bank, including 106 and 105. The script stores the result in value register 18, then branches on that register. |
| Label 145, `0xa4b4` | System call 29, group 41. The script supplies the initial CAREA member as an operand. |
| Label 160, `0xbea5` | The later room uses a different CAREA member. Each map contains one byte per logical pixel over 1280 × 720. The initial map contains values 0, 1, 2, 4 and 255. The later map also contains 3. |
| `0x2beaa` | A conjunction checks byte slots 104, 102 and 105 before entering an additional event. Labels 429–432 are inside that event. It sets flag 105 and loops back. |
| Label 433, `0x2c261` | The scenario's movement branch. The original player was observed at label 445 after choosing Move and subsequently at café label 84 in `01_02.MES`. |

On a private copy of the original player, New Game and the skip controls reached the single enabled investigation action. Clicking the empty second action left the menu open. Choosing the first action opened the room cursor, and the bottom-right return button restored the action menu. Re-entering and clicking the wall at logical coordinates approximately (384, 288) triggered the first investigation. The returned room displayed the bag and the second action was now available. Selecting that action returned to the same two-action menu after its dialogue.

Saving from this menu through its toolbar wrote a new record to a previously empty private slot. The main record grew from 4 to 106 bytes and recorded module `01.mes`, label 144 and the updated background. The 14,848-byte flag companion differs from the entry autosave, including the two bytes at offsets 1044 and 1046. These observations cover one save point. Full native slot import/export and other branches require additional evidence. Private slots, game data and captures stay outside the repository.

## Original route and repeatable checkpoints

These checkpoints came from normal interaction with one isolated copy of the original game. Action bytes are read from offsets 940–943 of the saved flag companion. The next column is offsets 1040–1046, corresponding to script byte slots 100–106. Slot numbers identify private evidence only.

| Native slot | Script label | Action bytes | Script bytes 100–106 | Last observed interaction |
| --- | ---: | --- | --- | --- |
| Entry autosave 111 | 142 | 0,0,0,0 | 0,0,0,0,0,0,0 | New Game reached the room before the menu populated |
| Manual 037 | 144 | 1,1,0,0 | 0,0,0,0,1,0,1 | Returned from the initial map, re-entered, examined the wall, then talked once |
| Manual 038 | 144 | 1,1,1,0 | 0,0,1,0,4,1,1 | Talked three more times and examined the wall on the later map |

Talking alone left Move unavailable. After the fourth talk the later map still required a positive wall selection. Choosing Move from the resulting three-action menu advanced into the story. The original showed label 445 (`01.MES` at `0x2da4a`), then café label 84 (`01_02.MES` at `0x4598`). This café dialogue is the post-room comparison point. Later in the same module a notebook-unlock notification was observed at label 232 (`0xecf6`). The intermediate PCs were identified by matching the displayed line against the installed script. They are distinct from the two menu PCs directly recorded in native saves.

## Input, scene and save contracts

The action chooser reads `ACTSELECT.AREA`. Inside a CAREA map the lower-right return button instead uses `AREASELECT.AREA`, rectangle (1172,660) to (1250,717), with exclusive right and bottom edges. At `0x44b78f` the original writes ARGB `0x40ffffe0` to matching label pixels. The adapter publishes that mask as a client-owned image. The standing-plane table at `0x43dcf0` assigns horizontal offsets 0, −400, +400 and +400 to planes 0–3. The first wall dialogue uses plane 2.

The four-byte prefix `SK02` identifies a CrySirror room record in the existing slot sidecar. It is followed by the little-endian scenario label, a SHA-256 of the payload and the UTF-8 JSON payload. The payload includes the named scenario, current instruction and return frames, operand stack, local and global variables, keyed records, pending host call, input wait and scene. Loading parses a detached record, checks instruction boundaries, banks, frames, wait operands and asset scope, then installs the state. Restoring at a choice leaves the selection pending. The eight-byte `SK01` opening cursor and the previously supported native opening record remain readable. The room sidecar does not write any native flag, selection or thumbnail files.

The saved label must reach the scenario call site without executing another
label. A wait inside LIB uses the outermost caller. A parent may suspend
before its first label. Branches can skip labels, as in `04_03.MES` where
label 35 reaches a child call at `0x6e46` beyond label 52. The bounded
instruction walk follows both conditional edges. It checks reachability
without claiming to reconstruct the exact prior branch history.

The validator checks immediate LIB and service IDs and matches each wait's
operands to the script. Selectors may add two literals. At `02_02.MES:0x7800`
the navigation mode is `1 - byte[614]`. The check requires the authored
expression and a matching value in the saved bank. A suspended 21/1 checks
the target and selector at the top of its own frame, preserving earlier
operands for the return.

At a pending choice the outer call is LIB 8 or 9. Its nearest preceding
`0x1a` owns the declarations. The validator evaluates just the bounded
registration prefix in scratch state, using the saved byte flags and the
VM's own predicate and jump rules. It compares the enabled slot IDs and
body addresses before accepting the saved captions. A past registration
may survive a loop or a child call, so only an active choice can use the
current flag bank for this check.

The storage worker reopens the required scene members on the scoped
mounts, checks the background headers and canvas size, and rebinds the
active script and VO track when applicable. The host validates the
detached machine and scene before replacing the live room. A missing
member or mismatched wait leaves the load menu open with a diagnostic.
These checks cover availability and consistency. Media decoding remains
with the shared services. A digest does not authenticate third-party saves.

## Historical desktop evidence for the first room branch

A Windows Release player entered via ordinary `play` and New Game using a recorded input track and the production offscreen WGPU host. The first investigation reached label 149 after selecting the wall. A subsequent build progressed past the voiced line and returned with the bag background and Talk enabled. From that menu the normal Save UI wrote an isolated slot. A fresh player used the title Load button and returned to label 144, PC `0xa3c8`, actions [1,1,0,0] and investigation flags [0,0,0,0,0,0,1]. A third process loaded the same slot and opened the later map at label 160, PC `0xbea5`. This run used executable SHA-256 `3be9c1eb1bf8837374471399c7f9b5c1f960a358c6a03d537d0f9db43919b647`. Later source changes to hotspot highlighting, standing placement and dialogue input require their own desktop replay.

The same three-process route passed on the clean `3da970cd` build, executable SHA-256 `287fa880aaa39057a873eb2c023e186562199efd43e4fd8689df3336d381009f`. The later map reported wall ID 4 under the pointer. The installed-script test also exercises three different initial targets and three orders of the four later hotspots, including two visits per target. Before any talks none of these orders unlocks Move.

### First Talk and timed standing controls

The earlier desktop build stopped at `01.MES:0x1fabc` on label 345. Service 29 extension 1007 registers a named `.VO` member from the data mount. The original loader at `0x465fc0` reads little-endian records. Type 3 describes a standing plane, expression banks, face, arm, blush, action and idle. Each record specifies whether it starts enabled, its linked record index and an absolute time from the start of the message. The original update at `0x466680` tests the clock, and the message-exit handler at `0x466550` follows pending links and publishes the terminal state. The record writer at `0x468960` updates the same per-plane variable records subsequently read by the scenario library.

The installed first Talk track changes bank at 4,771 ms and returns to the first bank at 6,246 ms. The real-script regression compares natural playback and an early acknowledgement with the flags in original slot 037. It also checks that a restored mid-line clock resumes from its saved position. The save contains the member name, digest, elapsed time and applied-event flags. The loader reopens the original asset through the scoped data mount. Unreviewed event forms report their record index and type.

The desktop build from `bfb21365`, SHA-256 `cb0551868015b79dbf43948a90fa599a8cdc5b86ec1f3dabfe5d72f7be3dbaa6`, used ordinary title Load on that New Game-derived slot. First Talk returned to label 144 at `0xa3c8` with the same action mask and seven flags as original slot 037. Three talks completed. During the fourth talk, the player reported group 40/100 at `01.MES:0x2884d`, label 405. The standing transition at native `0x43c810` schedules visibility, alpha and interpolated player colour for two objects over the script's 16 steps.

### Standing exit and message-window handoff

At `01.MES` label 272 the third inspection reaches SYS 29/1007/0 at
`0x17f7c` and then waits at `0x18031`. The type-3 loader at `0x46612c`
consumes nine payload words even when the bank count is -1. In that case
there are no name fields. The next header follows the transition word.
The reviewed form leaves five expression and motion fields unchanged and
links to a disabled type-4 pair on the same speech clock. The current
plane, retained curve, recorded banks and linked pair must agree.

Loading the VO does not retire the resident standing layer. A matching
plane remains visible while the curve and destination banks are prepared.
The new action starts on the speech clock and does not consume worker time.
The exit task at `0x4683b9` uses twelve updates. The existing player moves
outwards on side planes and fades from 255 to zero. Only its own LIB keys
are cleared. Transition code 4 carries speech state across separate players
(`0x4686e7` and `0x43eac0`). The adapter stages both destination banks and
uses the same page samples and playing voice throughout the transition.
For this cue, the exit is due at 1,253 ms and the message face is due at
1,520 ms. Both the completed exit and the absolute time gate are required.
The new face fades in over sixteen updates. Acknowledgement finishes both
links once before the script hides the face and reaches label 273. A tap
on the first message-portrait update waits for publication. An input that
only reveals unfinished text cannot also acknowledge that page.

On live hosts the two fades use separate 60 Hz effect origins on the
speech timeline. A fast presentation loop must not finish a fade in the
first few display refreshes. The message clock keeps running between
effect updates. Repeated timestamps are inert and a stall still advances
each active record at most once per visit. Fixed-step hosts already supply
their own logical ticks. A restored fade samples its saved step first.

SK02 stores the exit step separately from the authored position. Restore
checks the source digest, phase, model ownership and mounted curve before
publishing the replacement. `room::voice::tests` covers synthetic early
exit, corruption and resume, with an opt-in installed script test through
label 274. Independent chains mixed with a handoff and shorter portrait
payloads remain unsupported. In particular a same-stem audio or CSV
reference does not establish a VO load.

### Scenario transfer

Native service 21/0 pops a scoped script name at `0x4b99e0` and installs the new module via `0x4b9a80`. The adapter suspends at the transfer instruction, reads and verifies the target on the storage worker, preserves the VM's variable banks and library records, then starts executing at the first instruction of the new module. Reading history is keyed by module. A restored café checkpoint reopens the named script before validating the saved PC and return frames.

The installed-module boundary test starts at the actual operand at `01.MES:0x32346`, crosses the dispatch at `0x3235b` and enters `01_02.MES` before its first label. The prelude reaches the LIB frame wait at `0x75`. The desktop replay subsequently reached the original café comparison point and restored a cold save there. See the route evidence.

### Fourth Talk colour reference

The native standing controller sends `0x808080ff → 0xffffffff` to the outgoing object and the reverse endpoints to the incoming one. The interpolation callback at `0x443360` computes the channels separately. The standing object passes the resulting packed colour to the E-mote player at `0x43e4ce`, in addition to tweening the two objects' opacity. Using the private driver with identical fixed-clock playback, `0x808080ff` produced the same full image as omitting the setter. Capturing without a subsequent player update also retained the prior frame.

At RGB input 160 (alpha 255), native D3D9 draws changed the neutral vertex RGB byte from 128 to 200. For the two room banks TB00_H0007 and TB01_H0007, 3,696 of 4,336 and 3,184 of 3,564 triangle-strip vertex submissions respectively changed this way. The remaining submitted colours stayed at their neutral values. On a separate fixed-blink model, atlas-rectangle matching located the colour change in normal and darken draws. Multiply draws and white stencil submissions retained their values. The private reference includes each draw's packed colours. A single opacity ramp on the assembled portrait cannot reproduce these observations.

The fourth Talk loads TA00 → TB01 at label 405 and TB01 → TB00 at label 412. In both cases the outgoing object stays behind the incoming one for 16 authored updates. At step 8 the two object alphas are 128 and 127, and the RGB inputs are 191 and 192. The scene retains the outgoing pose until the incoming resource is ready. A message checkpoint can retain both poses and the current interpolation step.

### Background surfaces

The wall branch and the next scenario use the full-screen cover (service 20), a script timer (26/0), and independent effect channels (16). A query of `/Config/AutoRead` in the wall event reads the player setting. Under the cover, LIB copies a prepared opaque background to surface 0. Group 12/11 joins the preparation. The room reset also asks the CG, sprite and auxiliary controllers to retire their objects when their lists are empty.

At label 475, LIB stages BG002_01 over BG002_02 on surface 6. Service 19 edits the auxiliary surface, sets visibility and a rule, supplies a duration, allocates the first free task group, attaches the surface, joins it and releases the group. Only then does the script copy surface 6 to surface 0 and retire surface 6. The mask member is chosen by the script's two-digit index. For this event, 19.BIN contains 921,600 encoded grayscale bytes (SHA-256 `fe95baf2e7285860ed145d251d4893e17e8a344200967faaa814a4d757cfa48f`). Both AKBs have an opaque full-canvas 1280 × 720 BGR payload. Native code at `0x4ccf40` increments a floating phase by 512 / (steps − 1). At `0x4cd860` the opaque incoming surface uses the truncated phase minus the stored rule byte, saturated to 0–255. The adapter can express this with a shared Scene channel mask and stored-byte compositing.

### Notebook state

The first room's action menu and the café comparison point precede acquisition. At label 183 in 01_02.MES the installed script sets byte 899 and writes 2 to bytes 900–905 and 1900–1905. It queues the unlock notification and six authored entry notifications through group 44. The original window still displayed them when sampled at label 232. The native row table at `0x535eb0` maps the first six rows to 900–905. Selecting a row at `0x48220d` writes 1 to its flag, then opens ARCHIVE_W followed by the two-digit row number (starting at 01). The notebook hit areas come from NOTEBOOK.AREA.

In the isolated original window the first six entries initially displayed NEW. Selecting the first removed its marker and displayed its article. Clicking locked row seven kept the first article selected. The first six article images have different visible heights before any later evidence is unlocked. Rows read from and write back to the same scenario byte bank saved in an SK02 checkpoint.

Group 44 collects notification text, clears the pending list, and publishes batches. The native presenter at `0x46d0d0` measures the longest CP932 string in a batch. At `0x46cc15` the timer compares against 4,000 ms. Group 10/15 temporarily highlights the toolbar's notebook button. Native routine `0x475170` runs up to five 400 ms intervals, redrawing the normal and active button cells. The script plays its notification on effect lane 4. The installed-script test reaches acquisition after the café, selects read and locked entries, bounds article scrolling, and round-trips the edited flags. Later article expansions have separate native content rules.

In the original window, selecting the second article exposes 640 logical pixels of text in a 523-pixel viewport. One down-arrow click moved its source offset from 0 to 10. A track click at y=400 moved it to 66, and a single wheel step then moved it to 76. The 51-pixel thumb travels within a 508-pixel track. Disabled body arrows use the fourth atlas state. All measurements used the same full-window transform to the logical canvas.

The notebook, system and audio settings, save, load and message history share the suspended investigation as their return point. The original notebook's Settings and Return controls returned directly to the same story line. CrySirror's existing history view also serves investigation lines. Each published line retains its voice and a bounded interpreter checkpoint so jumping can restore variables, wait, module and scene. The history holds up to 256 investigation lines and 8 MiB of checkpoint payloads. Loading a slot starts a fresh session history. The original log window has a different three-row layout and additional controls.

## Main-scenario dynamic CG

The scenario interpreter dispatches service 29/group 48 from the live operand stack. Selector 0 prepares a new player without publishing it. Selectors 1 and 15 independently update its difference and main timelines. Selector 2 presents it over the previous player using the signed integer 32-update opacity ramp. Selector 3 consumes the duration on the stack and retires the outgoing player after its fade. An empty controller accepts the same library dismissal. A fresh load owns a new generation even when it names the same PSB. Recollection and scenario playback share model selection, timeline projection, image placement and opacity arithmetic.

The reference dispatcher is at preferred VA 0x49c500. The dispatcher reads SceneSkip. The loader at 0x43bab0 resolves the E-mote DATA specification. Presentation at 0x43b160 reads IsEmote_CG. The scenario also queries IsEmote_CG itself and selects the corresponding AKB. The adapter retains the authored background independently of both CG layers and keeps the message portrait, standing, audio and VO controllers separate. The host prepares textures through its task pool before completing the suspended load. The two planes own independent resources and release their images when retired.

SK02 retains the authored player specification, generation and track commands at stable message waits. Restore reconstructs the players against the asset mount. Pre-existing SK02 files initialize an empty controller. The running interpreter exclusively owns its suspended operand stack. Neither the standby player nor a mid-fade script call is exposed as a save-menu checkpoint. Animation phase is reconstructed from the authored tracks. The renderer and E-mote evaluator use the existing shared implementation.

After the 01_02 scenario transfers into 02, group 40/31 at 0x255 clears the standing preload store. In the reference executable the branch at 0x49c265 calls the cache clear at 0x4409a0. This operation preserves live player ownership. The first stable message in 02 is label 1, PC 0x2d9. The following chapter is described below.

The selector table in the verified executable identifies the persistent recall flags. At the end of 01_02 the script stores 1 in byte 3101 at PC 0x3f082 before loading the next module. Stable story grants are written atomically to individual client save markers. The title recall menu combines these grants with the imported native system flags. Loading an earlier slot cannot revoke a previously earned scene.

### Returning from a recollection

The Scene branch of OMAKE.MES loads the menu background and calls LIB 13
with track 21 at 0x5b7. SCMODE.MES selects each of the eight scenarios via
service 21/1. Both confirming an exit and consuming the last page return to
the collection loop. In a static recollection a trailing cover or hold can
outlive the last page. Its completion runs after the usual menu music update,
so the return itself releases the scene audio and selects the menu track.
Selecting the same track again leaves the active loop alone.

## Chapter transfers and apartment investigation

The Kimaten profile admits reviewed scenario resources by canonical asset name and SHA-256. Opening play, asynchronous scenario loads and detached SK02 restoration use the same bounded read and verifier. Service 21 selector 0 transfers to the target bytecode at PC 0 after validating the suspended call. It clears the operand stack and active label. Native variables and typed records survive. The room archives the departing module's acknowledged labels and restores the destination's label set on a revisit. A self-transfer keeps the current set. Selector 1 retains a separate return context, described below.

In the installed profile, both routes present messages 1 through 265 of 02.MES. Service 21/0 at PC 0x2028d loads 02_02.MES. A new module can run initialization before offering a saveable checkpoint. Here the first interactive wait is group 42 mode 0 at label 2, PC 0x241. Script bytes 0 to 3 enable the individual actions. The native dispatcher shares its four numbered choices with mode 1. Mode 0 omits the auxiliary control. The apartment reuses the group 41 numbered hotspot map, the original dialogue interpreter, notebook and VO services. Its conversation and investigation return to the action menu. After those activities, selecting Move reaches group 43 at label 75, PC 0x7800. The reference executable opens a distinct six-door selector there. The movement selector reads MAPSELECT.AREA and returns control to the suspended script.

The logical operators 0x3a and 0x3b test whether each integer operand is exactly 1. In the reference executable the corresponding handlers are at 0x4a8276 and 0x4a8366. Other integer values, including negative values and counters greater than one, must retain their distinct behavior.

SK02 retains slot-owned variables, notebook entries, typed records and active presentation. Acknowledging a room message also records its module and label in the client save root. Those immutable per-line facts allow read-only skipping after an older slot is restored. Opening-page read bits, permanent recall grants and user settings keep their existing separate owners. Restoring a page alone never records a read or grants another recall. The native save-file serialization and exact disk flush schedule remain separate from this host representation.

## Apartment doors and returning scenarios

Service 29/group 43 uses the six MAPSELECT.AREA door IDs in file order. The visual room numbers are 101, 102, 103, 201, 202 and 203. Bytes 0–5 enable slots independently and bytes 810–815 select their marked artwork. A completed press and release on the same enabled door returns 1–6. Mode 1 additionally permits return button 0x100, right click or Escape to return 100. In mode 0 the script requires a door selection. Branch destinations and subsequent eligibility come from the MES program. Group 42 compacts enabled actions into display order while preserving their original return values.

Service 21/1 saves the parent module name and digest, suspended service instruction, next PC, label, operand stack, library frames and staged choices. Script variables, notebook flags and typed records remain live across the call. End in a child resumes the parent's next instruction. A transfer through 21/0 starts a fresh chain. A detached SK02 restore reopens admitted modules, validates each digest, checks the suspended instruction, return address and child name, then publishes the restored room. Older SK02 payloads default to an empty chain. Pointer presses remain transient. Native SAVE records use a different encoding. Type 0 entries under key 65535 encode the parent and return PC, followed by a type 1 active module and label.

The B apartment uses the secondary label table and executed option declarations. Script conditions govern option membership. The authored option body provides its caption. Topics can return to the enclosing investigation. Two numbered CAREA maps implement the A apartment objects and the B character inspection. Only traced surface 19/13 priority modes are admitted for the temporary background under the standing. The first verified checkpoint after both apartments is the door selection in 02_04.MES at label 2.
