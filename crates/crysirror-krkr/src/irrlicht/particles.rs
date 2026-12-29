// SPDX-License-Identifier: MPL-2.0
//! Pinned Irrlicht CParticleSystemSceneNode and CParticleBoxEmitter. The
//! plug-in exposes the default box emitter and a disabled emitter only.
use super::*;
use glam::{Mat4, Vec3};
struct Particle {
    start: Vec3,
    birth: u64,
    end: u64,
    shade: u8,
}
pub(crate) struct Emitter {
    last: Option<u64>,
    elapsed: u64,
    seed: u32,
    particles: Vec<Particle>,
}
impl Emitter {
    fn new(seed: u32) -> Self {
        Self {
            last: None,
            elapsed: 0,
            seed: seed.max(1),
            particles: vec![],
        }
    }
    fn random(&mut self, n: u32) -> u32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        self.seed % n
    }
    fn step(&mut self, now: u64, world: Mat4, visible: bool) {
        let Some(last) = self.last.replace(now) else {
            return;
        };
        self.particles.retain(|p| p.end >= now);
        if !visible || last >= now {
            return;
        }
        self.elapsed = self.elapsed.saturating_add(now - last);
        let rate = 5 + self.random(5);
        let count = self.elapsed as f32 * rate as f32 / 1000.;
        if count <= 1. {
            return;
        }
        self.elapsed = 0;
        for _ in 0..(count.round() as usize)
            .min(20)
            .min(128usize.saturating_sub(self.particles.len()))
        {
            let p = Vec3::new(
                self.random(1500) as f32 * 0.01 - 10.,
                self.random(3000) as f32 * 0.01,
                self.random(2000) as f32 * 0.01 - 10.,
            );
            let start = world.transform_point3(p);
            let end = now.saturating_add(2000 + self.random(2000) as u64);
            let shade = self.random(256) as u8;
            self.particles.push(Particle {
                start,
                birth: last,
                end,
                shade,
            });
        }
    }
}
impl Particle {
    fn center(&self, now: u64) -> Vec3 {
        self.start + Vec3::Y * (now.saturating_sub(self.birth) as f32 * 0.03)
    }
}
pub(super) fn register(rt: &mut Rt, m: H) {
    rt.register_object_native(
        m,
        "addParticleSystemSceneNode",
        move |rt: &mut Rt, _, a: Vec<V>| {
            let enabled = a
                .first()
                .is_none_or(|v| matches!(v, V::Void) || v.is_truthy());
            let result = rt.call_object_method(
                m,
                "addEmptySceneNode",
                a.iter().skip(1).take(5).cloned().collect(),
            )?;
            let h = result.object_handle().ok_or_else(TjsError::invalid_param)?;
            rt.add_object_class_info(h, "IParticleSystemSceneNode");
            rt.set_object_member(h, "__kind", V::String("addParticleSystemSceneNode".into()));
            rt.set_object_member(h, "__emitter", V::Integer(enabled.into()));
            if enabled {
                rt.host_mut()
                    .irr_particles
                    .insert(h.0, Emitter::new(h.0 as u32));
            }
            Ok(result)
        },
    );
}

pub(super) fn advance(rt: &mut Rt, h: H, world: Mat4, visible: bool) -> Vec<([f32; 3], u8)> {
    let now = rt.host().now;
    let Some(e) = rt.host_mut().irr_particles.get_mut(&h.0) else {
        return vec![];
    };
    e.step(now, world, visible);
    if !visible {
        return vec![];
    }
    e.particles
        .iter()
        .map(|p| (p.center(now).into(), p.shade))
        .collect()
}

pub(super) fn bounds(rt: &Rt, h: H, transform: Mat4) -> Result<(Vec3, Vec3)> {
    let world = node::absolute(rt, h, false)?;
    let inverse = world.inverse();
    if !inverse.is_finite() {
        return Err(err("singular particle transform"));
    }
    let mut lo = world.w_axis.truncate();
    let mut hi = lo;
    if let Some(e) = rt.host().irr_particles.get(&h.0) {
        for p in &e.particles {
            let c = p.center(rt.host().now);
            let c = Vec3::new(c.x, c.y, -c.z);
            lo = lo.min(c);
            hi = hi.max(c);
        }
    }
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for x in [lo.x - 2.5, hi.x + 2.5] {
        for y in [lo.y - 2.5, hi.y + 2.5] {
            for z in [lo.z - 2.5, hi.z + 2.5] {
                let v = (transform * inverse).transform_point3(Vec3::new(x, y, z));
                min = min.min(v);
                max = max.max(v);
            }
        }
    }
    Ok((min, max))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn irrlicht_particle_clock_and_world_space() {
        let mut e = Emitter::new(49);
        let pose = Mat4::from_translation(Vec3::X * 100.);
        e.step(10, pose, true);
        e.step(260, pose, true);
        let count = e.particles.len();
        assert!(count >= 1);
        e.step(260, Mat4::IDENTITY, true);
        assert_eq!(e.particles.len(), count);
        let p = &e.particles[0];
        assert!(p.center(260).x >= 90.);
        assert!((p.center(360).y - p.center(260).y - 3.).abs() < 0.001);
        e.step(5000, Mat4::IDENTITY, false);
        assert!(e.particles.is_empty());
    }
}
