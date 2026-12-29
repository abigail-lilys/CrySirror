//! Presentation of staged static layers and joined native effects.
use super::*;
use crysirror_vfx::{
    screen::ScreenSpriteOptions,
    sprite_reveal::{self, RevealSprite},
};
const FULL: [u32; 4] = [0, 0, 1280, 720];
fn sprite(position: [f32; 2], scale: f32, radians: f32) -> RevealSprite {
    RevealSprite {
        position,
        scale: [scale; 2],
        radians,
        start_tick: 0,
        fade_ticks: 0,
    }
}
fn batch(
    v: &mut View,
    id: u32,
    path: &str,
    size: [u32; 2],
    sprites: &[RevealSprite],
) -> Result<()> {
    let opts = ScreenSpriteOptions {
        canvas: [1280, 720],
        anchor: [0.5; 2],
    };
    let frame = sprite_reveal::pack(path, size, &opts, sprites, 128)?;
    v.layer(id, FULL, json!({"kind":"mesh","frame":frame}), None);
    Ok(())
}
fn actor(v: &mut View, id: u32, a: &stage::Actor, rect: [f32; 4], opacity: u8) {
    for (idx, member) in std::iter::once(&a.body).chain(a.face.iter()).enumerate() {
        let item = &mut v.layer(
            id + idx as u32,
            FULL,
            json!({"kind":"image","asset":member}),
            None,
        )["layer"];
        item["rect"] = json!(rect);
        item["opacity"] = json!(opacity);
        item["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
    }
}
impl Session {
    pub(super) fn stage(&mut self, v: &mut View) -> Result<()> {
        let flow = &self.flow;
        if let Some([x, y]) = flow.shift {
            v.screen_shift(&flow.bg.path, x, y);
            for id in [655, 656] {
                v.0.get_mut(&id).unwrap()["layer"]["order"] = json!([7, id]);
            }
        }
        let next = flow.pending.as_ref();
        let alpha = if let Some(Wait::Stage(t)) = &self.wait {
            t.opacity()
        } else {
            0
        };
        for i in (0..=2).rev() {
            let base = 11 + (2 - i) as u32 * 4;
            let old = flow.planes.get(&i);
            let new = next.and_then(|set| set.get(&i));
            if let Some(a) = old {
                let opacity = if next.is_none() || new == old {
                    255
                } else {
                    255 - alpha
                };
                let mut rect = a.rect(i);
                // 4692a0 builds a four-step relative gesture and 469320
                // restores the original anchor on release.
                if let Some((slot, axis, amount)) = flow.gesture
                    && slot == i
                {
                    let step = (u32::from(alpha) * 4).div_ceil(255).min(3) as usize;
                    let [x, y] = if axis == 0 {
                        [0, [-amount / 2, -amount, -amount / 2, 0][step]]
                    } else {
                        [[-amount, amount, 0, 0][step], 0]
                    };
                    rect[0] += x as f32;
                    rect[1] += y as f32;
                }
                actor(v, base, a, rect, opacity);
            }
            if let Some(a) = new
                && new != old
            {
                let mut rect = a.rect(i);
                if let Some(b) = old
                    && a.body == b.body
                    && a.face == b.face
                {
                    let from = b.rect(i);
                    for k in 0..4 {
                        rect[k] = from[k] + (rect[k] - from[k]) * alpha as f32 / 255.;
                    }
                    v.0.remove(&base);
                    v.0.remove(&(base + 1));
                    actor(v, base + 2, a, rect, 255);
                } else {
                    actor(v, base + 2, a, rect, alpha)
                }
            }
        }
        if let Some(t) = flow.snow {
            let seed = flow.vm.random_seed.context("missing effect seed")?;
            let flakes = self
                .snow
                .get_or_insert_with(|| snow::Snow::new(seed))
                .publish(seed, t);
            if !flakes.is_empty() {
                batch(v, 23, "silky/layer/SNOWBALL.AKB", [64, 64], &flakes)?;
            }
        } else {
            self.snow = None;
        }
        if let Some(Wait::Transition(t)) = &self.wait {
            let k = t.step as f32 / t.steps as f32;
            match &t.effect {
                EffectKind::Spin(reveal) => {
                    let z = if *reveal { k } else { 1. - k };
                    v.panel(24, FULL, [0, 0, 0, 255]);
                    if z > 0. {
                        batch(
                            v,
                            25,
                            &flow.bg.path,
                            [1280, 720],
                            &[sprite([640., 360.], z, spin_angle(t.step, *reveal))],
                        )?;
                    }
                    let op = v.layer(
                        26,
                        FULL,
                        json!({"kind":"image","asset":"silky/layer/WHITE.AKB"}),
                        None,
                    );
                    op["layer"]["filter"] = json!({"mask":{"asset":self.rules[&17],"channel":"red","scale":-1.0,"offset":((1.-z)*512.) as u32}});
                }
                EffectKind::Flash(id) => {
                    let op = v.layer(
                        24,
                        FULL,
                        json!({"kind":"image","asset":"silky/layer/BLACK.AKB"}),
                        None,
                    );
                    op["layer"]["filter"] = json!({"mask":{"asset":self.rules[id],"channel":"red","scale":-1.0,"offset":(512.*k)as u32}});
                }
                EffectKind::Impact => {
                    let z = 1.2 - 0.2 * k;
                    // The captured canvas is drawn over the unchanged scene.
                    for id in 4..=22 {
                        let Some(mut op) = v.0.get(&id).cloned() else {
                            continue;
                        };
                        let layer = &mut op["layer"];
                        let [x, y, w, h]: [f32; 4] = serde_json::from_value(layer["rect"].clone())?;
                        layer["id"] = json!(300 + id);
                        layer["order"] = json!([24, id]);
                        layer["rect"] =
                            json!([640. + (x - 640.) * z, 360. + (y - 360.) * z, w * z, h * z]);
                        layer["opacity"] = json!(((1. - k) * 255.) as u8);
                        v.0.insert(300 + id, op);
                    }
                }
                EffectKind::Slash(path) => {
                    v.pic(24, FULL, path);
                    let a = if t.step < 4 {
                        t.step as f32 / 4.
                    } else {
                        (10 - t.step) as f32 / 6.
                    };
                    v.0.get_mut(&24).unwrap()["layer"]["opacity"] = json!((a * 255.) as u8);
                }
            }
        } else if flow.white {
            v.panel(24, FULL, [255; 4]);
        }
        Ok(())
    }
}

// CFutureAnime 475f30. The outgoing spin has a fixed 16-update
// period. The incoming spin decelerates at 32, 64 and 128.
fn spin_angle(step: u32, reveal: bool) -> f32 {
    let period = if reveal {
        match step {
            0..32 => 16,
            32..64 => 32,
            64..128 => 64,
            _ => 128,
        }
    } else {
        16
    };
    (360. - (step % period) as f32 * 360. / period as f32)
        .trunc()
        .to_radians()
}
#[test]
fn incoming_spin_doubles_the_period_at_each_breakpoint() {
    for (step, deg) in [(8, 180.), (32, 360.), (48, 180.), (80, 270.), (160, 270.)] {
        assert!((spin_angle(step, true).to_degrees() - deg).abs() < 0.001);
    }
    assert!((spin_angle(48, false).to_degrees() - 360.).abs() < 0.001);
}
