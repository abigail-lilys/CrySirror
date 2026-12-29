# 0043: Arcade vehicle controller

Status: accepted.

## Context

The NFS Carbon canyon needs
cars that hold the road, slide under the handbrake and stop at barriers.
NFS-style handling is arcade: predictable grip and drift matter more than a
tyre model. Rapier offers a raycast vehicle for dynamic bodies, but the
engine has no dynamic bodies yet. A kinematic controller on the existing
character sweep is deterministic and needs no solver.

## Decision

`crysirror-engine::vehicle` with `Entity.setVehicle(spec)` and
`Entity.drive(input, dt)`:
- **Suspension.** Four wheel rays, at ±wheelbase/2 and ±track/2 around the
  body, are cast from just above it. With at least two contacts, the body
  rides at `ride_height` above the mean contact, and pitch and roll follow
  the contact plane. Otherwise gravity applies.
- **Drive.**
  - Throttle acceleration falls off toward `max_speed`.
  - Reverse input brakes before it reverses.
  - Service brake and linear drag apply.
- **Steering.** A bicycle model: yaw rate = v / wheelbase · tan δ. The
  maximum wheel angle shrinks with speed (`steer_falloff`). Positive steer
  turns toward +X of the heading (yaw 0 faces +Z).
- **Grip and drift.** The world velocity is kept through the turn, and only
  its sideways component is damped, by `exp(−grip·dt)`. The handbrake uses
  the much lower `handbrake_grip`, so drifts come out of the model rather
  than being scripted.
- **Collision.** The body moves through the existing character sweep, with
  step and slope limits. When it is blocked, the velocity keeps only the
  motion that actually happened, so walls absorb speed.
- The entity transform gets the position and an XYZ Euler rotation from
  yaw, pitch and roll. The state (velocity, yaw, pitch, roll, grounded)
  lives in `EngineState.vehicles` and is **not saved**; that is the next
  step.
- **Tool.** `tools/road_centerline.py` gives AI drivers a road centreline
  from glTF road meshes:
  - top-down rasterization with heights, so stacked roads stay apart;
  - an edge-distance transform;
  - a centring-cost Dijkstra to the geodesically farthest cell.

## Gaps

- Saving vehicle state.
- Dynamic bodies and car-to-car contact.
- Tyre and surface types from materials.
- Wheels as separate visuals that spin and steer.
- Audio (engine RPM).
- Dynamic bodies would also allow a Rapier raycast-vehicle variant.
