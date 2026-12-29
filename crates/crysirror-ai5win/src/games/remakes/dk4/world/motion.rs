//! Scripted town walks share the VM clock. Each actor has an independent
//! duration, but queued walks start together at Util 11000/20.
use super::*;

pub(super) struct Walk {
    pub id: Option<u32>,
    pub from: [f32; 2],
    pub to: [f32; 2],
    pub ms: u64,
}

impl Walk {
    fn at(&self, elapsed: u64) -> [f32; 2] {
        if elapsed >= self.ms {
            return self.to;
        }
        let t = elapsed as f32 / self.ms as f32;
        std::array::from_fn(|i| self.from[i] + (self.to[i] - self.from[i]) * t)
    }
    fn heading(&self) -> f32 {
        (self.to[0] - self.from[0]).atan2(self.to[1] - self.from[1])
    }
}
pub(super) fn duration(e: &Engine, time: u32) -> u64 {
    u64::from(time) * if e.m.u8(1227) == 1 { 100 } else { 1000 }
}
impl World {
    pub(super) async fn walk(&mut self, e: &mut Engine, walks: Vec<Walk>) -> R {
        let total = walks.iter().map(|v| v.ms).max().unwrap_or(0);
        let start = e.now();
        loop {
            let elapsed = if e.any_held(&[Key::Ctrl, Key::Enter, Key::Cancel]) {
                total
            } else {
                e.now().saturating_sub(start)
            };
            for w in &walks {
                let [x, z] = w.at(elapsed);
                if let Some(id) = w.id {
                    for obj in self.objects.iter_mut().filter(|o| o.id == id) {
                        obj.pos[0] = x;
                        obj.pos[2] = z;
                        if w.from != w.to {
                            obj.angle = w.heading();
                        }
                    }
                } else {
                    self.pos = [cell(x), cell(z)];
                    if w.from != w.to {
                        self.heading = w.heading();
                    }
                }
            }
            self.draw(e)?;
            if elapsed >= total {
                return Ok(());
            }
            e.peek().await?;
        }
    }

    // 4d2fd0 and 4d30e0 rotate on the horizontal plane and preserve
    // the previous orientation until the paired restore.
    pub(super) async fn turn(&mut self, e: &mut Engine, id: u32, restore: bool) -> R {
        let mut turns = Vec::new();
        for (i, obj) in self
            .objects
            .iter_mut()
            .enumerate()
            .filter(|(_, o)| o.id == id && o.turnable)
        {
            let target = if restore {
                let Some(angle) = obj.previous.take() else {
                    continue;
                };
                angle
            } else {
                obj.previous = Some(obj.angle);
                let dx = coord(self.pos[0]) - obj.pos[0];
                let dz = coord(self.pos[1]) - obj.pos[2];
                dx.atan2(dz)
            };
            let delta = target - obj.angle;
            turns.push((i, obj.angle, delta.sin().atan2(delta.cos())));
        }
        if turns.is_empty() {
            return Ok(());
        }
        let start = e.now();
        loop {
            let t = if e.any_held(&[Key::Ctrl, Key::Enter, Key::Cancel]) {
                1.
            } else {
                (e.now().saturating_sub(start) as f32 / 500.).min(1.)
            };
            for &(i, from, delta) in &turns {
                self.objects[i].angle = from + delta * t;
            }
            self.draw(e)?;
            if t >= 1. {
                return Ok(());
            }
            e.peek().await?;
        }
    }
}

#[cfg(test)]
#[test]
fn queued_walks_finish_independently() {
    let a = Walk {
        id: Some(1),
        from: [0., 2.],
        to: [4., 0.],
        ms: 2000,
    };
    let b = Walk { ms: 500, ..a };
    assert_eq!(a.at(1000), [2., 1.]);
    assert_eq!(b.at(1000), b.to);
    assert_eq!(Walk { ms: 0, ..a }.at(0), a.to);
}
