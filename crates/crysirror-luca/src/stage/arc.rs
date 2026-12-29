// SPDX-License-Identifier: MPL-2.0
//! Win64 0x1953C0, 0x11F5C0 and 0x116B50. This profile uses only the
//! forced vertical half-turn from 0 to 180 degrees on ordinary pictures.
use super::*;
use crysirror_scene::animation::{ScalarOscillator, SignalFade, Waveform};

#[derive(Clone)]
pub(super) struct ArcMotion {
    pub(super) address: Address,
    signal: ScalarOscillator,
    radius: f32,
    start_ms: u64,
    base: [f32; 4],
}

impl ArcMotion {
    pub(super) fn parse(data: &[u8]) -> Result<Self> {
        let &[
            group,
            index,
            lo,
            hi,
            0,
            0,
            180,
            0,
            0,
            0,
            0,
            0,
            a,
            b,
            c,
            d,
            1,
            0,
        ] = data
        else {
            bail!("unsupported LUCA ARC layout")
        };
        let frames = i16::from_le_bytes([lo, hi]);
        let radius = f32::from_le_bytes([a, b, c, d]);
        ensure!(
            frames > 0 && radius.abs() <= 32767.,
            "invalid LUCA ARC timing or radius"
        );
        let signal = ScalarOscillator {
            waveform: Waveform::Sine,
            absolute: false,
            period_ms: 2 * frames as u64,
            duration_ms: frames as u64,
            delay_ms: 0,
            sustained: false,
            fade: SignalFade::None,
            seed: 0,
        };
        signal.validate()?;
        Ok(Self {
            address: Address::new(group as i8, index as i8)?,
            signal,
            radius,
            start_ms: 0,
            base: [0.; 4],
        })
    }
    pub(super) fn begin(
        &mut self,
        now: u64,
        client: ClientId,
        host: &mut dyn HostServices,
    ) -> Result<()> {
        let layer: crysirror_scene::layer::LayerSpec = serde_json::from_slice(
            &host.query_engine(client, EngineQuery::Layer(self.address.id()))?,
        )?;
        self.base = layer.rect;
        self.start_ms = now;
        Ok(())
    }
    // A pose change can share the DRAW with ARC. Move the resting
    // rectangle by the pivot delta without baking the current bob into it.
    pub(super) fn reanchor(&mut self, old: &Picture, new: &Picture) {
        for axis in 0..2 {
            self.base[axis] += old.pivot[axis] - new.pivot[axis];
            self.base[axis + 2] = new.rect[axis + 2];
        }
    }
    pub(super) fn sample(&self, now: u64, commands: &mut Vec<Value>) -> Result<bool> {
        let elapsed = now.saturating_sub(self.start_ms).saturating_mul(60) / 1000;
        let mut rect = self.base;
        let delta = -self.radius * self.signal.sample(elapsed, 0)?;
        if delta != 0. {
            rect[1] += delta + delta.signum() * 0.001;
        }
        commands.push(json!({"op":"set_rect","id":self.address.id(),"rect":rect}));
        Ok(self.signal.complete(elapsed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pose_change_reanchors_both_midpoint_and_resting_rect() -> Result<()> {
        let picture = |pivot, size: [f32; 2]| Picture {
            plane: 0,
            pivot,
            update: true,
            resource: Resource::Still(String::new(), 1),
            rect: [0., 0., size[0], size[1]],
        };
        let mut arc =
            ArcMotion::parse(&[3, 0, 60, 0, 0, 0, 180, 0, 0, 0, 0, 0, 0, 0, 64, 193, 1, 0])?;
        arc.base = [75., 100., 500., 900.];
        arc.reanchor(
            &picture([100., 200.], [500., 900.]),
            &picture([80., 220.], [480., 920.]),
        );
        let mut commands = Vec::new();
        assert!(!arc.sample(500, &mut commands)?);
        let middle: [f32; 4] = serde_json::from_value(commands[0]["rect"].clone())?;
        assert!((middle[1] - 92.).abs() < 0.002);
        assert!(arc.sample(1000, &mut commands)?);
        let end: [f32; 4] = serde_json::from_value(commands[1]["rect"].clone())?;
        assert_eq!(end, [95., 80., 480., 920.]);
        Ok(())
    }
}
