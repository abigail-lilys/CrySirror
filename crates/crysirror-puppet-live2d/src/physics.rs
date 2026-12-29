// SPDX-License-Identifier: MPL-2.0
//! Cubism 4 physics (`physics3.json`) over a framework model. The strands
//! and their arithmetic (the 2019 Cubism Web Framework build's
//! `CubismPhysics`, quirks included) live in the shared
//! `crysirror_puppet_physics::strand`; this adapter maps them onto the
//! core's f32 parameter array.
use crate::framework::FrameworkModel;
use anyhow::Result;
use crysirror_puppet_physics::{
    ParameterStore,
    strand::{StrandSnapshot, Strands},
};

struct Store<'a>(&'a mut FrameworkModel);
impl ParameterStore for Store<'_> {
    fn index(&self, id: &str) -> Option<usize> {
        self.0.parameter_index(id)
    }
    fn value(&self, index: usize) -> f64 {
        self.0.get(index)
    }
    fn range(&self, index: usize) -> (f64, f64) {
        let p = &self.0.core.moc().parameters;
        (f64::from(p.min[index]), f64::from(p.max[index]))
    }
    fn set(&mut self, index: usize, value: f64) {
        self.0.core.parameters[index] = value as f32;
    }
}

#[derive(Clone, Debug)]
pub struct Physics {
    strands: Strands,
}

impl Physics {
    pub fn parse(json: &[u8]) -> Result<Self> {
        Ok(Self { strands: Strands::parse(json)? })
    }
    /// Gravity and wind of the runtime options (defaults (0, −1), (0, 0)).
    pub fn set_forces(&mut self, gravity: [f64; 2], wind: [f64; 2]) {
        (self.strands.gravity, self.strands.wind) = (gravity, wind);
    }
    /// `CubismPhysics.evaluate`.
    pub fn evaluate(&mut self, model: &mut FrameworkModel, dt: f64) {
        self.strands.evaluate(&mut Store(model), dt);
    }
    pub fn snapshot(&self) -> StrandSnapshot {
        self.strands.snapshot()
    }
    pub fn restore(&mut self, snapshot: &StrandSnapshot) -> Result<()> {
        self.strands.restore(snapshot)
    }
}
