# ADR 0045: Persistent shared Rapier physics

Status: accepted.

## Decision

`crysirror-physics` wraps Rapier3D **0.22.0** directly. Rapier performs rigid-body integration, broadphase/narrowphase collision detection, constraint solving, continuous collision detection, sleeping, joint constraints and character sweeps. CrySirror does not introduce a replacement solver. This crate has `#![forbid(unsafe_code)]` and no window, GPU or audio-device dependency. That restriction concerns CrySirror's adapter code, not a claim that every transitive numerical dependency contains no unsafe code.

One client owns one persistent `PhysicsWorld`. Each world retains its `PhysicsPipeline`, islands, `BroadPhaseMultiSap`, narrowphase, CCD solver, body/collider sets, impulse/multibody joint sets and query pipeline. Public handles include client, world nonce and native slot generation; stale and foreign-world handles fail. Entity keys carry the engine entity generation. Native pointers never become project data.

Unchanged authored descriptions retain body and collider handles and do not teleport moving bodies. In-place material, shape and body-property changes retain handles when collider count is unchanged. Changing collider count replaces that body's colliders; removing a body also removes its attached joints. Repeated shapes share cached Rapier shapes in a bounded cache, with full equality checks after hash matches. Queries incrementally apply modified/removed collider handles and avoid rebuilding the whole tree on every query.

Runtime calls `step_fixed(dt)` inside each 16 ms World fixed step, including pure data projects. Physics-owned entities skip World's ordinary velocity integration. App behavior fixed hooks do not add another physics step. The separate backend `advance(seconds)` API supports a bounded accumulator, caps catch-up work and reports dropped time; Runtime does not run that second accumulator alongside World.

## Implemented service surface

- Fixed, dynamic, position-based kinematic and velocity-based kinematic bodies; gravity scaling, damping, CCD, enabled state, sleep/wake, translation/rotation locks, force/torque/impulse and optional world application point.
- Density-driven collider mass or an explicit **total body mass**, distributed by each collider's density and volume. Changing one collider's shape recomputes all shares of an explicit total mass. Forces persist until cleared, following Rapier semantics.
- Cuboids, balls, capsules, triangle meshes, convex hulls and row-major heightfields; friction, restitution, sensor state and collision groups. Dynamic concave meshes/heightfields reject explicitly rather than substituting another volume.
- Native fixed, spherical, revolute and prismatic impulse joints; revolute/prismatic limits and motors. Joint update retains its handle. A spherical joint currently exposes anchors and contact behavior, without a cone/twist authoring layer.
- Closest ray and convex-shape/sphere sweeps; overlap queries; group, sensor, ignored-body, static-only and character filters. Disabled bodies/colliders disappear from queries immediately after authoring edits.
- Rapier character controller with explicit skin offset, step height/width, snap-to-ground, slope/slide and optional dynamic-body impulses. It returns an adjusted displacement; the engine applies that displacement exactly once.
- Bounded contact start/stop, sensor enter/exit, force and sleep/wake event queues. Removed colliders emit logical stop/exit events before owner metadata is discarded. Entity keys remain in events after handle invalidation. Queue overflow is reported in statistics.

Positive nonuniform scale is baked into boxes and explicit geometry. Nonuniform balls/capsules, reflection, perspective and sheared transforms fail visibly. A rotated parent/child combination that introduces shear must be baked into explicit geometry by an importer or authoring tool. Translation magnitude cannot relax the shear tolerance.

## Dormant-world optimization

Rapier's sleeping remains the normal active-world mechanism. An adapter-level tick skips Rapier only when there are no kinematic bodies, no joints of either kind, no pending mutations, no dirty/removed query colliders and every dynamic body is disabled or sleeping with an already reported activation state. The optimization never integrates or moves a body.

Kinematic targets, velocities, forces, impulses, wake/sleep, gravity changes, authored body/collider changes, removals and joint operations mark pending work. A query flush does not erase that work: a newly overlapping static sensor still goes through the next native pipeline tick. Joint-bearing and kinematic worlds always execute Rapier even when their current velocity is zero. `simulation_steps`, `pipeline_steps` and `idle_steps` distinguish logical ticks from actual native pipeline work.

## Remaining boundaries

This is a shared rigid-body foundation, not evidence of a complete production physics toolchain. It does not yet provide soft bodies, cloth, fluids, deformation, a ragdoll editor, fracture authoring, navigation, network rollback, cross-platform determinism or bit-identical serialization of Rapier's contact/solver caches. Scene snapshots may reconstruct logical bodies, poses, velocities and joints; native warm-start/island state is not an exact saved continuation. Engine/runtime integration and scene save behavior require their own tests and are not inferred from backend unit tests.
