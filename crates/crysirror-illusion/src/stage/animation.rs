// SPDX-License-Identifier: MPL-2.0
//! Native keys give absolute times. Between-key linear interpolation,
//! normalized colours and inclusive row-major atlas ranges are compatibility
//! policy. Unknown light fields and texture parameter pairs remain intact.
use crate::tracks::{LightKey, MaterialKey, TextureControl, TextureMode};
use anyhow::{Result, ensure};
use crysirror_scene::primitive_scene::{Light, Material, Primitive, Shading, Shape};
use glam::{Vec3, Vec4};

pub(super) fn ordered<T>(values: &[T], time: impl Fn(&T) -> i32) -> Result<()> {
    ensure!(
        !values.is_empty()
            && values
                .windows(2)
                .all(|pair| time(&pair[0]) < time(&pair[1])),
        "ILLUSION track needs increasing key times"
    );
    Ok(())
}

fn sample<T>(keys: &[T], tick: f64, time: impl Fn(&T) -> i32) -> (&T, &T, f32) {
    let i = keys.partition_point(|k| f64::from(time(k)) <= tick);
    let left = &keys[i.saturating_sub(1)];
    let right = &keys[i.min(keys.len() - 1)];
    let start = f64::from(time(left));
    let end = f64::from(time(right));
    (
        left,
        right,
        if start == end {
            0.
        } else {
            ((tick - start) / (end - start)) as f32
        },
    )
}
fn rgb(v: Vec3) -> [u8; 3] {
    v.to_array().map(|v| (v.clamp(0., 1.) * 255.).round() as u8)
}

pub(super) fn material(keys: &[MaterialKey], tick: f64, object: &mut Primitive) -> Material {
    let (a, b, t) = sample(keys, tick, |k| k.time);
    let color = Vec4::from(a.diffuse).lerp(b.diffuse.into(), t);
    object.color = rgb(color.truncate());
    object.opacity = color.w.clamp(0., 1.);
    Material {
        shading: Shading::Phong {
            specular: rgb(Vec3::from(a.specular).lerp(b.specular.into(), t)),
            shininess: (a.power * (1. - t) + b.power * t).max(0.),
        },
        emissive: rgb(Vec3::from(a.emissive).lerp(b.emissive.into(), t)),
        ..Default::default()
    }
}

pub(super) fn light(keys: &[LightKey], tick: f64, mut base: Light) -> Light {
    let (a, b, t) = sample(keys, tick, |k| k.time);
    base.color = rgb(Vec3::from(a.color).lerp(b.color.into(), t));
    base
}

impl TextureControl {
    /// Indices are zero-based. Manual mode accepts an explicit host selection.
    /// Stop freezes the initial pattern. Playback uses the caller's native
    /// tick rate and an interval of at least one tick.
    pub fn pattern(&self, tick: u64, manual: Option<u32>) -> Result<u32> {
        let [columns, rows] = self.patterns;
        ensure!(
            columns > 0 && rows > 0 && self.start >= 0 && self.end >= 0 && self.wait >= 0,
            "invalid ILLUSION texture grid"
        );
        let size = columns
            .checked_mul(rows)
            .ok_or_else(|| anyhow::anyhow!("ILLUSION texture grid overflow"))?;
        ensure!(
            self.start < size && self.end < size,
            "ILLUSION texture range outside atlas"
        );
        let low = self.start.min(self.end) as u32;
        let high = self.start.max(self.end) as u32;
        let span = u64::from(high - low) + 1;
        let elapsed = if self.stop != 0 {
            0
        } else {
            tick / self.wait.max(1) as u64
        };
        let offset = match self.mode {
            TextureMode::Manual => {
                let selected = manual.unwrap_or(self.start as u32);
                ensure!(
                    selected < size as u32,
                    "manual ILLUSION pattern outside atlas"
                );
                return Ok(selected);
            }
            TextureMode::Loop => elapsed % span,
            TextureMode::Once => elapsed.min(span - 1),
            _ => anyhow::bail!("unverified ILLUSION texture animation mode {:?}", self.mode),
        } as u32;
        Ok(if self.direction < 0 || self.start > self.end {
            high - offset
        } else {
            low + offset
        })
    }

    pub(super) fn apply(
        &self,
        object: &mut Primitive,
        tick: u64,
        manual: Option<u32>,
    ) -> Result<()> {
        let pattern = self.pattern(tick, manual)?;
        let Some(texture) = &object.texture else {
            anyhow::bail!("ILLUSION texture target has no atlas")
        };
        let [cols, rows] = self.patterns.map(|v| v as u32);
        let [w, h] = texture.size;
        ensure!(
            w > 0 && h > 0 && w % cols == 0 && h % rows == 0,
            "ILLUSION atlas has fractional cells"
        );
        let Shape::Mesh(faces) = &mut object.shape else {
            anyhow::bail!("ILLUSION atlas needs a mesh")
        };
        let [cw, ch] = [w / cols, h / rows];
        let [x, y] = [(pattern % cols) * cw, (pattern / cols) * ch];
        // Inset the two edges by a half texel to keep the shared bilinear
        // sampler within this cell. Each pose starts with the original UVs.
        for (_, uv) in std::sync::Arc::make_mut(faces).iter_mut().flatten() {
            uv[0] = (x as f32 + 0.5 + uv[0].clamp(0., 1.) * (cw - 1) as f32) / w as f32;
            uv[1] = (y as f32 + 0.5 + uv[1].clamp(0., 1.) * (ch - 1) as f32) / h as f32;
        }
        Ok(())
    }
}
