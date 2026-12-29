// SPDX-License-Identifier: MPL-2.0
//! Win64 0x2760B0, 0x2761E0 and 0x57330. One client-local pulse,
//! published on the admitted frame only. No device IDs enter save data.
use super::*;

pub(super) struct Pulse {
    strength: f32,
    until: Option<u64>,
}
impl Pulse {
    pub(super) fn parse(args: &[u8], now: u64) -> Result<Option<Self>> {
        ensure!(
            (4..=12).contains(&args.len()) && args.len() % 2 == 0,
            "invalid LUCA VIB_PLAY length"
        );
        let strength = f32::from_le_bytes(args[..4].try_into()?);
        ensure!(strength.is_finite(), "invalid LUCA motor level");
        let mut options = [0i16; 4];
        for (n, bytes) in options.iter_mut().zip(args[4..].chunks_exact(2)) {
            *n = i16::from_le_bytes(bytes.try_into()?);
        }
        let [ticks, _, _, _] = options;
        ensure!(
            ticks >= 0 && options[1..] == [0; 3],
            "unsupported LUCA vibration envelope"
        );
        Ok((strength > 0.).then(|| Self {
            strength: strength.min(1.),
            until: (ticks != 0).then(|| now.saturating_add((ticks as u64 * 1000).div_ceil(60))),
        }))
    }

    pub(super) fn publish(
        current: &mut Option<Self>,
        host: &mut dyn HostServices,
        client: ClientId,
        setting: u8,
        muted: bool,
    ) {
        let Some(pulse) = current else { return };
        if pulse.until.is_some_and(|end| host.now_ms() >= end) {
            *current = None;
            host.set_controller_rumble(client, &[]);
            return;
        }
        let scale = match setting {
            1 => 0.4,
            2 => 0.7,
            3 => 1.,
            _ => 0.,
        };
        let motor = (pulse.strength * scale * 65535.) as u16;
        let mut motors = Vec::new();
        if motor > 0
            && !muted
            && let Ok(input) = host.input_sources(client)
            && let Some(pad) = input.sources.controllers.first()
        {
            motors.push((pad.id, [motor; 2]));
        }
        host.set_controller_rumble(client, &motors);
    }
}
