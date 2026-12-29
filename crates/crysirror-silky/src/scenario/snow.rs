//! Group 115. CSnowEffect (472780, 472ad0) owns a pool independent
//! of the script RNG. Reconstruct it from the session seed and presentation
//! tick, without serializing the renderer or running an unbounded replay.
use crysirror_core::random::Mt19937;
use crysirror_vfx::sprite_reveal::RevealSprite;

// Re-seed the visual-only pool after ten minutes on the same effect.
pub(super) const PERIOD: u32 = 36_000;
#[derive(Clone, Copy)]
struct Flake {
    p: [f32; 2],
    velocity: [f32; 2],
    scale: f32,
    age: u32,
}
pub(super) struct Snow {
    rng: Mt19937,
    flakes: [Option<Flake>; 100],
    next: u32,
    tick: u32,
}
impl Snow {
    pub fn new(seed: u32) -> Self {
        Self {
            rng: Mt19937::new(seed),
            flakes: [None; 100],
            next: 0,
            tick: 0,
        }
    }
    fn step(&mut self) {
        self.tick += 1;
        if self.tick >= self.next
            && let Some(i) = self.flakes.iter().position(Option::is_none)
        {
            let mut draw = |range: u32| (self.rng.next_u32() % range) as f32;
            let x = 120. + draw(1000);
            let vx = draw(100) * 0.01 - 0.5;
            let (vy, scale) = if i % 30 == 4 {
                (1.3 + draw(220) * 0.01, 0.5 + draw(30) * 0.01)
            } else {
                (0.3 + draw(100) * 0.01, 0.2 + draw(20) * 0.01)
            };
            self.flakes[i] = Some(Flake {
                p: [x, -64.],
                velocity: [vx, vy],
                scale,
                age: 0,
            });
            self.next = self.tick + (self.rng.next_u32() % 200 * 60).div_ceil(1000);
        }
        for slot in &mut self.flakes {
            if let Some(f) = slot {
                f.age += 1;
                for i in 0..2 {
                    f.p[i] += f.velocity[i];
                }
                if !(-100.0..=1380.).contains(&f.p[0]) || f.p[1] >= 820. {
                    *slot = None
                }
            }
        }
    }
    pub fn publish(&mut self, seed: u32, tick: u32) -> Vec<RevealSprite> {
        if self.tick > tick {
            *self = Self::new(seed);
        }
        while self.tick < tick {
            self.step()
        }
        let mut sprites = Vec::new();
        for f in self.flakes.iter().flatten() {
            if f.p[1] < -32. || f.p[1] > 790. {
                continue;
            }
            for j in 0..f.age.min(10) {
                let position = std::array::from_fn(|i| f.p[i] - f.velocity[i] * j as f32);
                let scale = [f.scale - 0.01 * j as f32; 2];
                // Use the shared reveal ramp with a 255-tick denominator
                // to encode the ten native byte opacities at publication.
                sprites.push(RevealSprite {
                    position,
                    scale,
                    radians: 0.,
                    start_tick: 10 * j,
                    fade_ticks: 255,
                });
            }
        }
        sprites
    }
}
#[test]
fn restoring_the_effect_does_not_consume_vm_random_numbers() {
    let mut a = Snow::new(781);
    for _ in 0..410 {
        a.step();
    }
    let live = a.publish(781, 410);
    let restored = Snow::new(781).publish(781, 410);
    assert!((10..=1000).contains(&live.len()));
    assert_eq!(live.len(), restored.len());
    for (i, (p, q)) in live.iter().zip(restored).enumerate() {
        assert_eq!(p.position, q.position);
        assert_eq!(p.scale, q.scale);
        assert_eq!(p.opacity(128), 128 - 10 * (i % 10) as u8);
    }
    assert!(a.publish(781, 0).is_empty());
}
