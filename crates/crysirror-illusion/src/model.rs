// SPDX-License-Identifier: MPL-2.0
//! Loose DirectX .X geometry and native clip selection. The observed x86
//! profile names .X files and emits "xof 0302txt 0032". The shared reader
//! also handles standard 0303 and uncompressed binary token streams.
use anyhow::{Context, Result, ensure};
use crysirror_scene::{
    milkshape::{DirectXAsset, DirectXClip},
    primitive_scene::Shape,
};
use std::sync::Arc;
use std::time::Duration;

pub struct Model {
    asset: DirectXAsset,
}

impl Model {
    pub fn load(mesh: &[u8], motion: Option<&[u8]>) -> Result<Self> {
        Ok(Self {
            asset: DirectXAsset::parse(mesh, motion)?,
        })
    }
    pub fn joints(&self) -> usize {
        self.asset.joints().len()
    }
    pub fn clips(&self) -> &[DirectXClip] {
        self.asset.clips()
    }

    /// DirectX meshes use the same native coordinates as the maps. Reflect
    /// Z only at the scene boundary and preserve each corner's original UV.
    pub fn sample(&self, clip: Option<usize>, tick: f32) -> Result<Shape> {
        let mut triangles = self.asset.skin(clip, tick)?;
        for tri in &mut triangles {
            for (point, _) in tri.iter_mut() {
                point[2] = -point[2];
            }
            tri.swap(1, 2);
        }
        Ok(Shape::Mesh(triangles.into()))
    }
}

#[derive(Clone, Copy)]
struct Playing {
    index: usize,
    rate: u32,
    looping: bool,
}

/// The host owns elapsed time. Instances share immutable bind geometry and
/// clip keys but never playback cursors.
#[derive(Clone)]
pub struct ModelInstance {
    model: Arc<Model>,
    playing: Option<Playing>,
    elapsed: Duration,
}
impl ModelInstance {
    pub fn new(model: Arc<Model>) -> Self {
        Self {
            model,
            playing: None,
            elapsed: Duration::ZERO,
        }
    }
    pub fn select(&mut self, index: usize, looping: bool, legacy_rate: Option<u32>) -> Result<()> {
        let clip = self
            .model
            .clips()
            .get(index)
            .context("ILLUSION clip out of range")?;
        let rate = clip
            .ticks_per_second
            .or(legacy_rate)
            .context("X clip requires a native tick rate")?;
        ensure!(rate > 0, "invalid ILLUSION tick rate");
        self.playing = Some(Playing {
            index,
            rate,
            looping,
        });
        self.elapsed = Duration::ZERO;
        Ok(())
    }
    pub fn reset(&mut self) {
        self.playing = None;
        self.elapsed = Duration::ZERO;
    }
    pub fn step(&mut self, delta: Duration) -> Result<Shape> {
        let Some(playing) = self.playing else {
            return self.model.sample(None, 0.);
        };
        let elapsed = self
            .elapsed
            .checked_add(delta)
            .context("ILLUSION time overflow")?;
        let end = self.model.clips()[playing.index].last_tick as u128 * 1_000_000_000;
        let time = elapsed.as_nanos() * u128::from(playing.rate);
        let tick = if playing.looping && end > 0 {
            time % end
        } else {
            time.min(end)
        };
        let shape = self
            .model
            .sample(Some(playing.index), tick as f32 / 1_000_000_000.)?;
        self.elapsed = elapsed;
        Ok(shape)
    }
}

#[cfg(test)]
mod tests;
