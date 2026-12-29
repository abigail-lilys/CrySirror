// SPDX-License-Identifier: MPL-2.0
//! Win32 PT. The scene clock and controls belong to the owner. Field,
//! actors, language atlases and effects are resolved on the worker.
use super::*;

pub(super) struct Practice {
    day: i32,
    drill: i32,
    pitches: u32,
    stop: u32,
    remaining: u32,
    hits: u32,
    start: Option<u64>,
    swung: Option<u64>,
    contact: bool,
    elapsed: u64,
    hit: Clip,
}
fn pitches(day: i32, drill: i32) -> (u32, u32) {
    // 0x59C810 tracks remaining balls and the stop value separately.
    match (day, drill) {
        (15, 10..=12) => (30 - drill as u32, 29 - drill as u32),
        (15, 0) => (17, 0),
        (17, 20) => (20, 10),
        (17, 21) => (10, 0),
        (17, 30..=32) => (20, 19),
        _ => (20, 0),
    }
}
impl Assets {
    // 0x5C6B20. Use cropped PT assets for the localized labels and gains.
    pub(in crate::adapter) fn results(
        vm: &Scenario,
        mode: u8,
        bank: &dyn Archive,
        effects: &dyn Archive,
        language: Language,
        cx: &DecodeContext,
    ) -> Result<Self> {
        let en = u32::from(language == Language::English);
        let mut tiles = vec![];
        let mut add = |id, xy| -> Result<()> {
            let src = crate::stage::read_cz(bank, id, cx)?;
            let size = src.size();
            let image = Arc::new(RgbaImage::new(
                cx.client,
                size,
                src.region([0, 0], size)?.rgba.into(),
            )?);
            tiles.push(Tile { image, xy });
            Ok(())
        };
        add(31132 + 2 * u32::from(mode) + en, [0, 0])?;
        let roster: Vec<_> = vm.practice_roster().collect();
        ensure!(!roster.is_empty(), "PtParameterUp without an active roster");
        for row in 0..roster.len().div_ceil(5) {
            add(31130 + en, [0, 128 + 300 * row as i32])?;
        }
        let position = |i: usize| [210 + 200 * (i as i32 % 5), 104 + 300 * (i as i32 / 5)];
        for (i, &actor) in roster.iter().enumerate() {
            let variant = actor == 9 || (actor == 8 && vm.assigned(149).unwrap_or(0) == 0);
            add(31139 + u32::from(actor) + u32::from(variant), position(i))?;
        }
        let atlas = crate::stage::read_cz(bank, 31138, cx)?;
        for (i, actor) in roster.into_iter().enumerate() {
            let [x, y] = position(i);
            for stat in 0..7 {
                let gain = vm.assigned(6076 + stat * 15 + actor).unwrap_or(0);
                if gain <= 0 {
                    continue;
                }
                ensure!(gain <= 9, "invalid PtParameterUp gain");
                let size = [28, 18];
                let region = atlas.region([32, gain as u32 * 18], size)?;
                tiles.push(Tile {
                    image: Arc::new(RgbaImage::new(cx.client, size, region.rgba.into())?),
                    xy: [x + 130, y + 44 + 24 * i32::from(stat)],
                });
            }
        }
        Ok(Self {
            tiles,
            kind: Kind::Results(Clip::load(effects, 201980, cx, 8 << 20)?),
        })
    }

    pub(in crate::adapter) fn practice(
        vm: &Scenario,
        data: &[u8],
        bank: &dyn Archive,
        effects: &dyn Archive,
        language: Language,
        cx: &DecodeContext,
    ) -> Result<Self> {
        ensure!(data.len() == 12, "invalid PT arguments");
        let day = i32::from_le_bytes(data[..4].try_into()?);
        let light = i32::from_le_bytes(data[4..8].try_into()?);
        let drill = i32::from_le_bytes(data[8..].try_into()?);
        ensure!(
            (1..=31).contains(&day) && (0..=2).contains(&light) && (0..=32).contains(&drill),
            "invalid PT {day}/{light}/{drill}"
        );
        let (mut remaining, stop) = pitches(day, drill);
        if vm.assigned(1024) == Some(1) {
            remaining = u32::try_from(vm.assigned(6527).unwrap_or_default())?;
            ensure!(
                remaining > stop && remaining <= 99,
                "invalid custom practice length"
            );
        }
        let field = if day == 17 && (drill == 10 || drill >= 30) {
            31117
        } else {
            31114
        };
        let en = u32::from(language == Language::English);
        let mut tiles = Vec::new();
        for id in [
            field + light as u32,
            31005,
            31006,
            31004,
            31153 + en,
            31155 + en,
            31152,
            31007 + en,
            31003,
        ] {
            let src = crate::stage::read_cz(bank, id, cx)?;
            let size = src.size();
            let region = src.region([0, 0], size)?;
            tiles.push(Tile {
                image: Arc::new(RgbaImage::new(cx.client, size, region.rgba.into())?),
                xy: [0, 0],
            });
        }
        Ok(Self {
            tiles,
            kind: Kind::Practice(Box::new(Practice {
                day,
                drill,
                remaining,
                stop,
                pitches: remaining - stop,
                hits: 0,
                start: None,
                swung: None,
                contact: false,
                elapsed: 0,
                hit: Clip::load(effects, 201923, cx, 8 << 20)?,
            })),
        })
    }
}

impl Practice {
    pub(super) fn status(&self) -> serde_json::Value {
        json!({"drill":self.drill,"remaining":self.remaining,"hits":self.hits,
            "ready":self.start.is_none(),"elapsed":self.elapsed,"swung":self.swung.is_some()})
    }
    // The shared stage runs at 59.94 ticks. Contact, sprite paths and
    // fielding are approximate until the full native collision model is bound.
    const PLATE: u64 = 72;
    pub(super) fn poll(
        &mut self,
        host: &mut dyn HostServices,
        vm: &mut Scenario,
        mixer: &mut Mixer,
        event: &Event,
        sprites: &[Sprite],
        t: u64,
        input: InputFrame,
    ) -> Result<bool> {
        let pressed = input.buttons_pressed & ADVANCE != 0;
        if input.buttons_pressed & (buttons::ESCAPE | buttons::MOUSE_RIGHT) != 0 {
            vm.finish_practice(event, self.day, self.drill, self.pitches, self.hits)?;
            return Ok(true);
        }
        if self.start.is_none() && pressed {
            self.start = Some(t);
        }
        self.elapsed = self.start.map_or(0, |start| t.saturating_sub(start));
        let mut tick = self.elapsed;
        if tick > 0 && tick <= Self::PLATE + 10 && pressed && self.swung.is_none() {
            self.swung = Some(tick);
        }
        if tick >= Self::PLATE
            && !self.contact
            && self.swung.is_some_and(|n| n.abs_diff(Self::PLATE) <= 9)
        {
            self.contact = true;
            self.hits += 1;
            mixer.task_effect(host, 201923, 25, self.hit.clone(), 1.)?;
        }
        if tick >= 136 {
            self.remaining -= 1;
            if self.remaining <= self.stop {
                vm.finish_practice(event, self.day, self.drill, self.pitches, self.hits)?;
                return Ok(true);
            }
            self.swung = None;
            self.contact = false;
            self.start = Some(t);
            self.elapsed = 0;
            tick = 0;
        }
        let mut layers = vec![];
        let mut tile =
            |i: usize, asset: usize, rect: [f32; 4], crop: [u32; 4], visible: bool| -> Result<()> {
                let s = &sprites[asset];
                ensure!(
                    crop[0] + crop[2] <= s.size[0] && crop[1] + crop[3] <= s.size[1],
                    "invalid PT atlas {asset}"
                );
                layers.push(
                    json!({"op":"put","layer":{"id":BASE+i as u32,"order":[60,i],
                "rect":rect.map(|n|n*1.5),"source_crop":crop,"visible":visible,
                "paint":{"kind":"image","asset":s.path}}}),
                );
                Ok(())
            };
        tile(0, 0, [0., 0., 1280., 720.], [0, 0, 1280, 720], true)?;
        let plate = if self.day == 17 && (self.drill == 10 || self.drill >= 30) {
            640.
        } else {
            1010.
        };
        let throw = (tick.saturating_sub(6) / 4).min(11) as u32;
        tile(
            1,
            2,
            [plate - 58., 143., 115., 102.],
            [throw % 6 * 144, throw / 6 * 128, 144, 128],
            true,
        )?;
        let swing = self.swung.map_or(0, |s| 1 + ((tick - s) / 3).min(5) as u32);
        tile(
            2,
            1,
            [plate - 172., 456., 216., 192.],
            [swing * 144, 0, 144, 128],
            true,
        )?;
        let (x, y, r) = if self.contact {
            let u = tick.saturating_sub(Self::PLATE) as f32 / 64.;
            let direction = (self.swung.unwrap_or(Self::PLATE) as f32 - 72.) * 24.;
            (
                plate + (direction - 460.) * u,
                542. - 264. * u - 720. * u * (1. - u),
                13. - 8. * u,
            )
        } else {
            let u = tick.saturating_sub(24) as f32 / 48.;
            (plate, 213. + 329. * u - 144. * u * (1. - u), 6. + 7. * u)
        };
        tile(
            3,
            3,
            [x - r, y - r, r * 2., r * 2.],
            [0, 0, 16, 16],
            tick >= 24 && (self.contact || tick < 84),
        )?;
        tile(4, 4, [1020., 30., 64., 24.], [0, 0, 64, 24], true)?;
        let width = sprites[5].size[0];
        tile(
            5,
            5,
            [1184., 25., width as f32, 32.],
            [0, 0, width, 32],
            true,
        )?;
        for (k, n) in [self.remaining / 10, self.remaining % 10]
            .into_iter()
            .enumerate()
        {
            tile(
                6 + k,
                6,
                [1096. + k as f32 * 36., 20., 42., 42.],
                [0, n * 42, 48, 42],
                k == 1 || n != 0,
            )?;
        }
        tile(
            8,
            7,
            [plate - 120., 344., 240., 42.],
            [0, if self.contact { 0 } else { 140 }, 200, 35],
            tick >= 84,
        )?;
        tile(
            9,
            8,
            [plate - 16., 403., 32., 32.],
            [0, 0, 16, 16],
            self.start.is_none(),
        )?;
        host.submit_engine(
            vm.client,
            1,
            &serde_json::to_vec(&json!({"layers":layers}))?,
        )?;
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drill_limits() {
        for d in 10..=12 {
            let (start, end) = pitches(15, d);
            assert_eq!(start - end, 1);
        }
        assert_eq!(pitches(15, 0), (17, 0));
        assert_eq!(pitches(17, 20), (20, 10));
        assert_eq!(pitches(17, 21), (10, 0));
        assert_eq!(pitches(18, 0), (20, 0));
    }
}
