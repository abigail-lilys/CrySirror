# crysirror-illusion

Mode **adopt**. This crate owns ILLUSION legacy resource layouts and
native state transitions. The caller owns game and save capabilities,
performs bounded reads off the event thread and publishes a complete
resource only after parsing succeeds. No original executable is loaded.

A layout name identifies an observed binary representation. The same
title can contain several layouts. Player profiles and case-insensitive
file discovery live in [launch](../crysirror-launch/src/detect/illusion.rs).
A profile selects a compatible reader independently of the install name.

- [OBJM scenery](src/objm.rs) reads the contiguous AI2 scenery stream.
  Mesh and frame references are opaque keys local to the model. The
  [direct scene entry](src/ai2/player.rs) uses the shared primitive
  renderer with repeating UVs, the shared image decoders and a recorded
  Gmap route. The host holds the current image until the observer moves.
  [Controls and limitations](../../docs/wiki/engines/illusion.md#ai2-direct-scene-playback).
- [DirectX models](src/model.rs) select native ticks and looping for
  independent scene instances. The [shared reader](../crysirror-scene/src/milkshape/interchange/directx/clips.rs)
  resolves skeletal meshes, UVs, weights and separate animation sets. It
  accepts additional uncompressed .X motion for the same named frames.
  See Microsoft's [AnimationSet](https://learn.microsoft.com/windows/win32/direct3d9/animationset)
  and [AnimTicksPerSecond](https://learn.microsoft.com/windows/win32/direct3d9/animtickspersecond)
  templates. Without an explicit timebase, the caller must supply one.
- [Stage](src/stage.rs) accepts a camera bank, lens, clock rate and
  named actor and light bindings supplied by the caller. Each actor
  advances its own pose and optional route. Camera preset input runs only
  when editing is active. An immutable frame owns its shared scene and
  materials. `step_with` publishes state only after the host accepts the
  frame, so cancellation preserves the time, input cursor and route.
- [Native animation tracks](src/tracks.rs) read the 0302 exporter's
  per-line material and light keys plus texture control records. Targets
  retain their original name bytes.
- [Gmap10](src/gmap.rs) provides indexed geometry, triangle planes,
  nodes and pairwise navigation paths. It attaches static colliders to
  a client-owned CrySirror physics world and provides collision geometry
  for CrySirror primitive scenes. Native coordinates stay left-handed
  until the scene conversion.
- [Camera7](src/camera.rs) models independent preset banks, selection,
  edits and little-endian persistence. The host supplies the lens.
- [Settings12 and point groups](src/state.rs) preserve configuration
  words and expose XZ working coordinates.
- [Index128 and loose audio](src/lib.rs) validate external positions
  and open RIFF sources through CrySirror's shared audio decoder.

## AI2 actor and scene execution

The 2004 x86 profile uses a native scene state machine and a per-actor
[behavior interpreter](src/ai2.rs). Build a sequence with
`Program::select`, supply observations, and install it with
`Actor::start_behavior`. A resolved route uses `Actor::walk`. Bind native
poses to the model's clips with `Actor::bind_pose`. Stage publication
commits the walk, clip and behavior cursor together. Actor state is
independent even when actors share a program or model.

For autonomous movement, install a [Controller](src/stage/control.rs) with a
ground map, starting node, movement speed and seeded [Planner](src/ai2/decision.rs).
Bind each available fixed location or object transform to a Place. A roam
request chooses an activity and transform. Other decisions use priority
counters, mood and scene inputs. Stage samples the actors before movement.
Use Actor::set_target for another actor, and Stage::day_clock for a looping
day animation. Frame::motions carries per-tick scene, sound and pose requests.
The scene owner acknowledges requested transitions through Observations.
Failed publication rolls back the clock, random stream and all actors.

[Points](src/ai2/points.rs) reads the mixed text and OBJM location pack.
Each hierarchy has a named root and groups of transforms. `Points::bind`
projects the primary bank onto a ground map for the controller. Secondary
transforms remain independently accessible. The direct player can follow
a roaming actor in the house, using the planner to provide the pose and
the point transform to provide the heading.

Use `Controller::bind_area` for additional ground maps and their arrival
nodes, `bind_in` for area-specific places, and `exclude_rect` for blocked
object positions. `Stage::visible_area` filters rendering while hidden
actors continue updating. The dining sequence drives the named table
objects directly. Supply `DiningInput` for external player and interaction
state. Sound requests in the frame need host audio bindings.

[Opening](src/ai2/opening.rs) drives the AI2 title, name keyboards and
editor from packed UI pictures. Scene rendering and pointer input use
1280×960 pixels. The keyboard alone maps to 1024×768 design units. Face morphs are matched by mesh
identity. The [editor](src/ai2/editor.rs) reads the October 2004 brow and
hair ranges through client storage. Weighted hair vertices use bone-local
positions and FRAM joint transforms. The preview retains its scene across
camera changes. The [B01 rig](src/objm/wardrobe.rs) samples
bounded intervals of ANIM, binds clothing by submesh envelope and
attaches the customized head to the animated head joint. The VM samples
the standing pose at 40 ms intervals. [Panel bindings](src/objm/wardrobe/motion.rs)
weld UV seams, pin attachment points and supply animated leg and torso
capsules to `crysirror-physics`. The preview and [scene companion](src/ai2/player/partner.rs) own separate
particle state. The scene camera and companion move independently. The
selected head and rig survive the transition from setup to play. Animated
geometry joins the map for a single depth-tested render and is then released.

[Checkpoints](src/ai2/checkpoint.rs) use the client save mount. Version 4
adds a companion waypoint, yaw, bond and following flag. Version 3 stores the outfit alongside the version 2 size slider. Earlier versions
select the first outfit and version 1 starts with the slider centered.
Native AID loading reads a bounded subset of the original sections and
never dereferences actor addresses. Native export preserves unknown fields
in the imported template. [Scene recordings](src/ai2/replay.rs) restrict
playback to simulation controls and exclude save and host commands. The
[launcher](../crysirror-launch/src/illusion.rs) owns storage, option sprites
and asynchronous call playback.

[Director](src/ai2/scene.rs) consumes host input and completed menu
events. Drive the corresponding stage inside its `step_with` callback
and return the presentation result. The [engine wiki](../../docs/wiki/engines/illusion.md)
lists the supported action IDs and the limits of game execution.
