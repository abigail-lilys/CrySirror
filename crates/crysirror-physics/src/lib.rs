// SPDX-License-Identifier: MPL-2.0
//! Persistent CPU rigid-body simulation. No device, window or scene dependency.
#![forbid(unsafe_code)]
pub mod cloth;
mod contacts;
mod axis_joint;
mod joints;
mod queries;
mod shapes;
mod shape_query;
mod slide;
pub use slide::slide_ellipsoid;
pub use shape_query::{
    ShapeQuery, SurfaceHit, SweepRefinement, overlap_ball_triangle, sweep_ball_triangle,
    sweep_ball_triangle_projected,
};
mod types;
mod world;
pub use axis_joint::{AxisDrive, AxisJoint, AxisJointState, AxisMotion};
pub use contacts::{ContactPhase, ContactPoint, ContactTracker, TouchingPair, Transition};
pub use types::*;
pub use world::PhysicsWorld;

pub use shapes::decompose_transform;
