// SPDX-License-Identifier: MPL-2.0
//! E-mote inertia: spring-driven model variables that sway when a model
//! moves or a linked variable changes. The solver lives in the shared
//! `crysirror_puppet_physics::spring`; this module keeps its old path for
//! the players and drivers that use it.
pub use crysirror_puppet_physics::spring::*;
