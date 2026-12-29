// SPDX-License-Identifier: MPL-2.0
//! Puppet secondary motion, the "ragdoll" layer shared by every 2D puppet
//! runtime CrySirror reads: Live2D Cubism 2 and 4, E-mote, LivLiv and the
//! engine's own `crysirror-puppet` rigs.
//!
//! Each runtime's solver is kept with its original arithmetic (precision,
//! operation order and quirks), because saved motion and tests depend on
//! it; what they share lives in common modules:
//!
//! - [`step`]: fixed-step splitting of a frame delta;
//! - [`normalize`]: parameter range to unit range and back;
//! - [`track`]: smoothed velocity and acceleration of a moving anchor;
//! - [`pendulum`]: damped angular pendulums driven by weighted inputs;
//! - [`spring`]: per-variable damped springs pushed by motion and links
//!   (E-mote inertia);
//! - [`strand`]: Cubism 4 `physics3.json` particle strands;
//! - [`hair2`]: Cubism 2 `PhysicsHair` two-point pendulums;
//! - [`emote`]: E-mote bust springs, two-segment pendulums with bend and
//!   wind pulses (`EPBustControl`, `EPPendControl`, `EPWindControl`);
//! - [`chain`]: two-segment spring pairs, Verlet point chains, pendulum
//!   sway and blink-bounce springs (LivLiv `Dynamics.cpp`, `stepChains`);
//! - [`livliv`]: LivLiv facial relief, torso twist, talk coupling, the
//!   full-body hem wave and coverage fields (`Dynamics.cpp`);
//! - [`soft`]: LivLiv soft parts: ear springs and twitches, cheek
//!   pinches, soft-mass sway (`Parts.cpp`).
//!
//! Solvers read and write model parameters through [`ParameterStore`] or
//! closures, never through a runtime's model type. Every running state is
//! a serialisable snapshot (`serde`) so engines can save and restore it.
//! No GPU, window or audio dependency and no unsafe code.
#![forbid(unsafe_code)]

pub mod chain;
pub mod emote;
pub mod hair2;
pub mod livliv;
pub mod normalize;
pub mod pendulum;
pub mod soft;
pub mod spring;
pub mod step;
pub mod strand;
pub mod track;

/// Indexed parameter access of a model, in doubles.
pub trait ParameterStore {
    /// Index of parameter `id`, if the model has it.
    fn index(&self, id: &str) -> Option<usize>;
    /// Current value of parameter `index`.
    fn value(&self, index: usize) -> f64;
    /// `(minimum, maximum)` of parameter `index`.
    fn range(&self, index: usize) -> (f64, f64);
    /// Stores a value; the store keeps its own precision.
    fn set(&mut self, index: usize, value: f64);
}
