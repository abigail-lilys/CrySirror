# crysirror-puppet-physics

Secondary motion for 2D puppets, the "ragdoll" layer that Live2D, E-mote,
LivLiv and the engine's own `crysirror-puppet` rigs share: hair, cloth,
tails and soft parts that swing after the model moves.

Mode: **adopt** (ADR 0102). A shared capability crate, usable without any
VM or puppet format. No GPU, window or audio dependency; `unsafe` is
forbidden.

## Modules

| Module | What it holds | Used by |
| --- | --- | --- |
| `step` | fixed-step splitting (remainder steps, equal sub-steps, tick accumulator) | `crysirror-puppet` rigs, LivLiv |
| `normalize` | parameter range to unit range about the default, or about the range middle (Cubism) | rigs, `strand` |
| `track` | smoothed anchor velocity and acceleration | `chain` |
| `pendulum` | damped angular pendulums with weighted inputs | `crysirror-puppet` `eval.rs` |
| `spring` | per-variable damped springs pushed by motion and linked variables (E-mote inertia) | `crysirror-puppet-eluna::inertia`, `crysirror-catsystem2` M2 driver |
| `emote` | E-mote `EPBustControl` springs, `EPPendControl` two-segment pendulums with bend, `EPWindControl` pulses, the shared output response, and `EmotePhysicsSnapshot` | `crysirror-codec-emote` (eluna player), `crysirror-puppet-eluna::motion::MotionControl` |
| `strand` | Cubism 4 `physics3.json` particle strands | `crysirror-puppet-live2d::physics` |
| `hair2` | Cubism 2 `PhysicsHair` two-point pendulums (`physics_hair`) | `crysirror-puppet-live2d::framework2` |
| `chain` | two-segment spring pairs and the hair field, Verlet point chains and their multi-bone skin (`skinOf`), pendulum sway, lash bounce and eye jelly | `crysirror-puppet::livliv` |
| `livliv` | LivLiv facial and glasses relief, torso twist, talk coupling, the full-body pose, hip and hem springs, hanging hair cells | `crysirror-puppet::livliv` |
| `soft` | LivLiv soft parts (`rig.parts`): ears, cheeks and masses, their fields, dents and pulls | `crysirror-puppet::livliv` |

## Contracts

- Each solver keeps its original's arithmetic: precision (f32 rigs and
  E-mote, f64 Cubism and LivLiv), operation order and quirks. Moving the
  Cubism solvers here was checked bit for bit against the previous
  in-crate copies with the Haru (Cubism 4) and Shizuku (Cubism 2) sample
  models over 600 frames of driven input.
- Solvers read and write parameters through `ParameterStore`,
  `hair2::Hair2Store` or closures; no puppet model type is referenced.
- Running state is serialisable (`serde`): `strand::StrandSnapshot`,
  `hair2::Hair2Snapshot`, `emote::EmotePhysicsSnapshot`, `spring::InertiaSolver` (whole),
  `pendulum::PendulumState`, `chain::{Chain, HairField, SpringPair, Sway,
  LashSpring, EyeJelly}`. `restore` refuses a snapshot of a different
  shape. Bit-exact resumption needs a serializer that round-trips floats
  exactly (bincode does; `serde_json` without `float_roundtrip` may lose the
  last bit of an f64).
- Unknown `physics3.json` input/output types fail the parse; unknown
  Cubism 2 types fall back to x/angle as the framework does, and
  `Hairs2::unknown_types` reports them for the caller to log.

## Provenance

| Part | Original |
| --- | --- |
| `strand` | Cubism Web Framework build in `live2dframework.js` (2019, Live2D Open Software License), `CubismPhysics`; reverse-implemented behaviour, no framework code is shipped |
| `hair2` | Cubism 2.1 core `live2d.min.js` 2.1.00_1 `PhysicsHair` and `Live2DFramework_21.js` `L2DPhysics` (behaviour) |
| `spring` | E-mote inertia as the CatSystem2 M2 driver and the eluna player drive it |
| `emote` | the E-mote driver DLL's physics controls as recovered for `crysirror-codec-emote` (sub_101D4300, sub_10201AB0, sub_10202260, sub_1021A4F0, sub_1021AAE0, sub_1021B1B0); moved unchanged |
| `chain`, `livliv`, `soft` | wamsoft/krkrlivliv `167b98e4e495274f8a39b3aad992563d3035758b`, `src/core/Dynamics.cpp`, `Parts.cpp` and `Puppet.cpp`, a C++ port of the LivLiv Player runtime; Apache-2.0, Copyright 2026 LivLiv; [notice](../../docs/third-party/livliv-notice.txt), [licence](../../docs/third-party/livliv-license.txt) |
| `pendulum`, `normalize`, `step`, `track` | CrySirror |

## Known gaps

