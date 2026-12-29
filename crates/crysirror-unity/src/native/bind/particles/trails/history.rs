// SPDX-License-Identifier: MPL-2.0
//! Win64 2021.3.33f1, ParticleSystem update at RVA b10ff0.
//! The fourth coordinate is the sample clock. Expiry looks ahead one
//! endpoint so a partly visible segment survives until its newer end dies.
use super::*;
use glam::Vec3;

#[derive(Default)]
pub(crate) struct History {
    pub(super) data: Arc<Data>,
    pub(super) last: Option<f64>,
    ids: Vec<u64>,
}

impl Data {
    pub(super) fn checked_layout(&self) -> R<(usize, usize)> {
        let bad = || host("invalid ParticleSystem trail storage");
        let n = usize::try_from(self.capacity).map_err(|_| bad())?;
        let s = usize::try_from(self.stride).map_err(|_| bad())?;
        if (n != 0 && s == 0)
            || n.checked_mul(s).is_none_or(|x| x > self.positions.len())
            || [self.front.len(), self.back.len(), self.counts.len()]
                .into_iter()
                .any(|x| x < n)
            || (!self.offsets.is_empty() && self.offsets.len() < n)
        {
            return Err(bad());
        }
        for i in 0..n {
            if self.counts[i] as usize > s
                || self.front[i] as usize >= s
                || self.back[i] as usize >= s
            {
                return Err(bad());
            }
        }
        Ok((n, s))
    }

    fn reserve(&mut self, n: usize, stride: usize) -> R<()> {
        let (old, s) = self.checked_layout()?;
        let n = n.max(old);
        let stride = stride.max(s).max(4);
        if old == n && stride == s {
            return Ok(());
        }
        let len = n
            .checked_mul(stride)
            .filter(|&l| l <= i32::MAX as usize / 16)
            .ok_or_else(|| host("ParticleSystem trail history exceeds managed array limit"))?;
        let mut points = Vec::new();
        points
            .try_reserve_exact(len)
            .map_err(|_| host("cannot allocate ParticleSystem trail history"))?;
        points.resize(len, [0.; 4]);
        if stride == s {
            points[..old * s].copy_from_slice(&self.positions[..old * s]);
        } else {
            // acc2a2 re-packs every row when ANY circular buffer grows.
            for i in 0..old {
                let count = self.counts[i] as usize;
                for j in 0..count {
                    points[i * stride + j] =
                        self.positions[i * s + (self.back[i] as usize + j) % s];
                }
                self.back[i] = 0;
                self.front[i] = ((count + stride - 1) % stride) as i32;
            }
        }
        self.positions = points;
        self.back.resize(n, 0);
        self.front.resize(n, stride as i32 - 1);
        self.counts.resize(n, 0);
        if !self.offsets.is_empty() {
            self.offsets.resize(n, 0.);
        }
        self.capacity = n as i32;
        self.stride = stride as i32;
        Ok(())
    }

    fn reset_row(&mut self, i: usize) {
        self.counts[i] = 0;
        self.front[i] = self.stride - 1;
        self.back[i] = 0;
        if let Some(v) = self.offsets.get_mut(i) {
            *v = 0.;
        }
    }

    fn swap_rows(&mut self, i: usize, j: usize) {
        let s = self.stride as usize;
        for k in 0..s {
            self.positions.swap(i * s + k, j * s + k);
        }
        self.front.swap(i, j);
        self.back.swap(i, j);
        self.counts.swap(i, j);
        if !self.offsets.is_empty() {
            self.offsets.swap(i, j);
        }
    }

    fn step(
        &mut self,
        i: usize,
        pos: Vec3,
        now: f32,
        life: f32,
        distance: f32,
        selected: bool,
    ) -> R<()> {
        let s = self.stride as usize;
        while self.counts[i] > 0 {
            let next = (self.back[i] as usize + usize::from(self.counts[i] > 1)) % s;
            if now <= self.positions[i * s + next][3] + life {
                break;
            }
            self.back[i] = (self.back[i] + 1) % self.stride;
            self.counts[i] -= 1;
        }
        if !selected {
            return Ok(());
        }
        if self.counts[i] != 0 {
            let front = self.positions[i * s + self.front[i] as usize];
            if pos.distance_squared(Vec3::from_slice(&front)) <= distance * distance {
                return Ok(());
            }
        }
        if self.counts[i] == self.stride {
            self.reserve(self.capacity as usize, s * 2)?;
        }
        self.front[i] = (self.front[i] + 1) % self.stride;
        self.positions[i * self.stride as usize + self.front[i] as usize] =
            pos.extend(now).to_array();
        self.counts[i] += 1;
        Ok(())
    }
}

// Win64 b11311, per-particle random selection is stable across frames.
fn selected(seed: u32, ratio: f32) -> bool {
    ratio > 0. && random(seed) <= ratio
}
pub(super) fn random(seed: u32) -> f32 {
    let u = seed.wrapping_sub(0x75400ca0);
    let d = (u << 11) ^ u;
    let y = 0x6ab51b9du32.wrapping_mul(u).wrapping_add(0x714acb3f);
    let r = ((((y >> 11) ^ d) >> 8) ^ y ^ d) & 0x7fffff;
    r as f32 / 8388607.
}

impl History {
    fn align(&mut self, ids: Vec<u64>, capacity: usize) -> R<&mut Data> {
        let data = Arc::make_mut(&mut self.data);
        data.reserve(capacity.max(ids.len()), 4)?;
        // SetTrails initially addresses current particles by slot. Subsequent
        // compaction must carry history with each survivor, not the old slot.
        if !self.ids.is_empty() && self.ids != ids {
            let mut indices = HashMap::new();
            for (i, id) in self.ids.iter().enumerate() {
                indices.entry(*id).or_insert_with(Vec::new).push(i);
            }
            for v in indices.values_mut() {
                v.reverse();
            }
            let mut at: Vec<_> = (0..data.capacity as usize).collect();
            let mut origin = at.clone();
            for (i, id) in ids.iter().enumerate() {
                if let Some(src) = indices.get_mut(id).and_then(Vec::pop) {
                    let j = at[src];
                    if i != j {
                        data.swap_rows(i, j);
                        at.swap(origin[i], origin[j]);
                        origin.swap(i, j);
                    }
                }
            }
            // Reset only after all moves so an inserted particle cannot
            // overwrite a survivor that will move later in the same tick.
            for (i, id) in ids.iter().enumerate() {
                if self.ids.get(origin[i]) != Some(id) {
                    data.reset_row(i);
                }
            }
            for i in ids.len()..self.ids.len() {
                data.reset_row(i);
            }
        }
        self.ids = ids;
        Ok(data)
    }
}

#[test]
fn wrapped_history_follows_surviving_particle() -> R<()> {
    let mut h = History::default();
    let data = h.align(vec![10, 20], 2)?;
    for i in 1..=6 {
        let x = i as f32;
        data.step(1, Vec3::X * x, x, 2., 0., true)?;
    }
    assert_eq!(data.back[1], 2);
    data.step(0, Vec3::Y, 6., 10., 0., true)?;
    data.step(1, Vec3::X * 7., 7., 10., 0., true)?;
    assert_eq!(data.stride, 8);
    assert_eq!(data.positions[0], [0., 1., 0., 6.]);
    let data = h.align(vec![30, 10, 20], 3)?;
    assert_eq!(data.counts, [0, 1, 5]);
    let data = h.align(vec![20], 1)?;
    assert_eq!(data.counts, [5, 0, 0]);
    assert_eq!(
        data.positions[..5].iter().map(|p| p[0]).collect::<Vec<_>>(),
        [3., 4., 5., 6., 7.]
    );
    assert!(!selected(7, 0.));
    assert!(selected(7, 1.));
    data.back[0] = -1;
    assert!(data.reserve(1, 4).is_err());
    Ok(())
}

#[cfg(all(test, feature = "il2cpp-guest"))]
#[test]
#[ignore = "requires original Win64 UnityPlayer.dll 2021.3.33f1"]
fn original_guest_trail_steps() -> Result<(), Box<dyn std::error::Error>> {
    use crysirror_guest_x64::{Files, Machine, Stat};
    use std::{fs, sync::Arc};
    struct Empty;
    impl Files for Empty {
        fn read(&self, _: &str) -> Option<Arc<Vec<u8>>> {
            None
        }
        fn stat(&self, _: &str) -> Option<Stat> {
            None
        }
    }

    let bytes = fs::read(std::env::var("UNITY_MIXER_PLAYER")?)?;
    assert_eq!(
        bytes.get(0xb10ff0 - 0xc00..0xb10ff4 - 0xc00),
        Some(&[0x48, 0x8b, 0xc4, 0x48][..]),
        "requires 2021.3.33f1 Win64"
    );
    let mut m = Machine::new(Box::new(Empty), false)?;
    let base = 0x180000000u64;
    for (addr, size, delta) in [
        (0xb10000usize, 0x2000, 0xc00),
        (0xac8000, 0x1000, 0xc00),
        (0x16e4000, 0x2000, 0x1600),
        (0x1734000, 0x5000, 0x1600),
    ] {
        m.map(base + addr as u64, size as u64)?;
        m.write(
            base + addr as u64,
            &bytes[(addr - delta)..(addr + size - delta)],
        )?;
        if delta == 0xc00 {
            m.executable(base + addr as u64, size as u64)?;
        }
    }
    m.start()?;
    let a = m.alloc(8192)?;
    m.write(a, &[0; 8192])?;
    let p = a + 1024;
    let root = a + 320;
    let time = a + 512;
    m.w64(root + 0x10, root + 32)?;
    m.w32(a + 0x14, 1f32.to_bits())?;
    m.w32(a + 0x24, 0.5f32.to_bits())?;
    m.w32(a + 0x38, 0.5f32.to_bits())?;
    m.w32(a + 0xf0, 1)?;
    m.w32(time, 0.25f32.to_bits())?;
    for (off, field) in [
        (0, 0),
        (0x20, 8),
        (0x40, 16),
        (0x380, 24),
        (0x3c0, 32),
        (0x3e0, 40),
        (0x600, 256),
        (0x620, 64),
        (0x640, 72),
        (0x660, 80),
    ] {
        m.w64(p + off, a + 4096 + field)?;
    }
    m.w32(a + 4096 + 40, 1f32.to_bits())?;
    m.w64(p + 0x18, 2)?;
    m.w64(p + 0x630, 1)?;
    m.w64(p + 0x680, 1)?;
    m.w64(p + 0x688, 4)?;
    let mut state = Data::default();
    state.reserve(1, 4)?;
    let mut now = 0f32;
    for x in [0f32, 0.5, 0.6, 1.2, 1.8, 2.4, 3.0, 3.0, 3.0, 3.0, 3.1] {
        m.w32(a + 4096, x.to_bits())?;
        m.call(base + 0xb10ff0, &[a, root, p, 0, 1, time])?;
        let f = m.r64(a + 4160)?;
        let b = m.r64(a + 4168)?;
        let n = m.r64(a + 4176)?;
        now += 0.25;
        state.step(0, Vec3::X * x, now, 0.5, 0.5, true)?;
        assert_eq!(
            (f, b, n),
            (
                state.front[0] as u64,
                state.back[0] as u64,
                state.counts[0] as u64
            ),
            "time {now}"
        );
        for (j, row) in state.positions.iter().enumerate() {
            for (k, v) in row.iter().enumerate() {
                assert_eq!(
                    m.r32(a + 4352 + j as u64 * 16 + k as u64 * 4)?,
                    v.to_bits(),
                    "time {now}, slot {j}.{k}"
                );
            }
        }
    }
    for seed in [0u32, 1, 2, 5, 7, 42, 343, 1234567, u32::MAX] {
        let edge = random(seed);
        for ratio in [
            0.,
            0.25,
            0.5,
            0.75,
            1.,
            edge,
            f32::from_bits(edge.to_bits().saturating_sub(1)),
        ] {
            m.w32(a + 4096 + 24, seed)?;
            m.w32(a + 0x14, ratio.to_bits())?;
            m.w64(a + 4160, 3)?;
            m.w64(a + 4168, 0)?;
            m.w64(a + 4176, 0)?;
            m.call(base + 0xb10ff0, &[a, root, p, 0, 1, time])?;
            assert_eq!(
                m.r64(a + 4176)?,
                u64::from(selected(seed, ratio)),
                "seed {seed}, ratio {ratio}"
            );
        }
    }
    Ok(())
}

impl History {
    pub(super) fn restored(data: Data, now: f64) -> Self {
        Self {
            data: Arc::new(data),
            last: Some(now),
            ids: vec![],
        }
    }
}

pub(in crate::native::bind::particles) fn sample(e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    let fields = effective_fields(e, vm, id)?;
    if let Some(module) = fields.fields("TrailModule")
        && module.bool("enabled") == Some(true)
        && module.int("mode").unwrap_or(0) == 0
    {
        advance(e, id, module)?;
    }
    Ok(())
}

pub(crate) fn advance(e: &Engine, id: i32, module: &Fields) -> R<()> {
    let now = elapsed(e, id)?;
    if !now.is_finite()
        || e.particles()?
            .trails
            .get(&id)
            .is_some_and(|h| h.last == Some(now))
    {
        return Ok(());
    }
    let Some(frame) = published_frame(e, id)? else {
        return Ok(());
    };
    let rows = live(e, id)?;
    let mut state = e.particles()?;
    let h = state.trails.entry(id).or_default();
    if h.last.is_some_and(|t| t > now) {
        *h = History::default();
    }
    if rows.is_empty() && h.ids.is_empty() {
        return Ok(());
    }
    let distance = module.float("minVertexDistance").unwrap_or(0.2) as f32;
    let ratio = module.float("ratio").unwrap_or(1.) as f32;
    let world = frame.local && module.bool("worldSpace").unwrap_or(false);
    let by_size = module.bool("sizeAffectsLifetime").unwrap_or(false);
    let curve = module.fields("lifetime").map(crate::particles::MinMax);
    let data = h.align(rows.iter().map(|p| p.id).collect(), rows.len())?;
    for (i, p) in rows.iter().enumerate() {
        let mut xyz = unity_point(&frame, Vec3::from(p.position), true);
        if world {
            xyz = frame.unity.transform_point3(xyz);
        }
        let t = if p.lifetime > 0. {
            (p.age / p.lifetime).clamp(0., 1.)
        } else {
            1.
        };
        let scale = if by_size { p.size[0] } else { 1. };
        let [a, b] = curve.as_ref().map_or([1.; 2], |c| c.range(t));
        let factor = a + (b - a) * random(p.id as u32);
        data.step(
            i,
            xyz,
            now as f32,
            p.lifetime * factor * scale,
            distance,
            selected(p.id as u32, ratio),
        )?;
    }
    h.last = Some(now);
    Ok(())
}
