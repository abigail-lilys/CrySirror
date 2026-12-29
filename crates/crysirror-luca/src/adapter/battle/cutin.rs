// SPDX-License-Identifier: MPL-2.0
//! Win32 0x56C1A0 cases 10 and 500. Native deck order and the selected
//! weapon survive the animation. Reel braking and overlay timing are approximate.
use super::*;

pub(super) const FIRST: u32 = 64;
pub(in crate::adapter) struct Cutin {
    pub(super) selector: u16,
    decks: [Vec<i16>; 2],
    brake: Option<u64>,
}
impl Cutin {
    pub(super) fn prepare(
        selector: u16,
        vm: &Scenario,
        bank: &dyn Archive,
        cx: &DecodeContext,
    ) -> Result<Action> {
        let mut scene = Self {
            selector,
            decks: Default::default(),
            brake: None,
        };
        let mut sprites = vec![];
        if selector == 500 {
            for (i, (asset, size)) in [
                (30175, [256, 176]),
                (30176, [912, 176]),
                (30177, [560, 48]),
                (30178, [256, 256]),
                (30179, [256, 256]),
            ]
            .into_iter()
            .enumerate()
            {
                sprites.push(Sprite::crop(
                    bank,
                    FIRST + i as u32,
                    asset,
                    [0, 0],
                    size,
                    [0, 0],
                    cx,
                )?);
            }
        } else {
            for side in 0..2u16 {
                let count = vm.assigned(6254 + side).unwrap_or(0);
                ensure!(
                    (0..=30).contains(&count),
                    "invalid weapon deck size {count}"
                );
                for slot in 0..count as u16 {
                    let weapon = vm.assigned(22122 + side * 30 + slot).unwrap_or(0);
                    ensure!((0..142).contains(&weapon), "invalid weapon ID {weapon}");
                    scene.decks[side as usize].push(weapon);
                    sprites.push(Sprite::crop(
                        bank,
                        FIRST + u32::from(side * 30 + slot),
                        30280 + weapon as u32,
                        [0, 0],
                        [128, 128],
                        [0, 0],
                        cx,
                    )?);
                }
            }
        }
        Ok(Action::Cutin(scene, sprites))
    }

    // 0x572390. One reel per side at 120 units per item. Stagger the
    // brakes by 60 ticks and retain the selected slot through confirmation.
    fn travel(&self, t: u64, side: usize) -> u64 {
        let stop = self.brake.unwrap_or(90) + side as u64 * 60;
        let dt = t.saturating_sub(stop).min(128);
        16 * t.min(stop) + dt * (257 - dt) / 16
    }
    fn slot(&self, t: u64, side: usize) -> usize {
        let len = self.decks[side].len().max(1);
        (len - ((self.travel(t, side) + 60) / 120) as usize % len) % len
    }
    pub(super) fn update(
        &mut self,
        vm: &mut Scenario,
        event: &Event,
        t: u64,
        advance: bool,
        skip: bool,
    ) -> Result<bool> {
        if self.selector == 500 {
            return Ok(skip || t >= 105);
        }
        if self.brake.is_none() && (t >= 90 || advance || skip) {
            self.brake = Some(t.min(90));
        }
        let Some(stop) = self.brake else {
            return Ok(false);
        };
        if !skip && (t < stop + 188 || !advance) {
            return Ok(false);
        }
        for side in 0..2 {
            if let Some(&item) = self.decks[side].get(self.slot(stop + 188, side)) {
                vm.battle_counter(event, 8162 + side as u16, i32::from(item))?;
            }
        }
        Ok(true)
    }
    pub(super) fn draw(&self, id: u32, s: &Published, t: u64) -> serde_json::Value {
        let i = (id - FIRST) as usize;
        let mut visible = true;
        let mut crop = [0, 0, s.size[0], s.size[1]];
        let rect = if self.selector == 10 {
            let side = i / 30;
            let len = self.decks[side].len() as i32;
            let span = len * 120;
            let delta = (120 * (i % 30) as i32 + self.travel(t, side) as i32 + span / 2)
                .rem_euclid(span)
                - span / 2;
            visible = delta.abs() <= 300;
            let r = 64. - delta.unsigned_abs().min(240) as f32 * 0.125;
            [
                640. + delta as f32 - r,
                252. + side as f32 * 188. - r,
                2. * r,
                2. * r,
            ]
        } else {
            // 0x5761C0. The sight closes on the right edge of the strip.
            match i {
                0 => [0., 378., 1280., 176.],
                1 => [800. * (t.min(40) as f32 / 40. - 1.), 378., 912., 176.],
                2 => {
                    crop = [0, (t as u32 % 3) * 16, 560, 16];
                    [((t * 40) % 1840) as f32 - 560., 446., 560., 16.]
                }
                3 | 4 => {
                    let u = t.min(45) as f32 / 45.;
                    let r = if i == 3 {
                        128.
                    } else {
                        visible = t >= 45;
                        128. * (1.3 - 0.8 * (t % 15) as f32 / 15.)
                    };
                    [300. + 822. * u - r, 90. + 212. * u - r, 2. * r, 2. * r]
                }
                _ => unreachable!(),
            }
        };
        json!({"op":"put","layer":{"id":BASE+id,"order":[52,i],"rect":rect.map(|x|x*1.5),"source_crop":crop,"visible":visible,"paint":{"kind":"image","asset":s.path}}})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reels_stop_at_the_visible_item() {
        let scene = Cutin {
            selector: 10,
            decks: [vec![1, 2, 3], vec![4, 5, 6, 7]],
            brake: Some(23),
        };
        for side in 0..2 {
            let end = 23 + 128 + 60 * side as u64;
            assert_eq!(scene.slot(end, side), scene.slot(end + 1000, side));
            assert!(scene.slot(end, side) < scene.decks[side].len());
        }
    }
}
