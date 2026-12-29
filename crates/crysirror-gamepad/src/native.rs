// SPDX-License-Identifier: MPL-2.0
use crate::{GamepadEvent, GamepadFamily, MAX_GAMEPADS, PadAxis, PadButton};
use anyhow::{Context, Result};
use gilrs::{Axis, Button, EventType, Gilrs};
use gilrs::ff::{BaseEffect, BaseEffectType, Effect, EffectBuilder, Repeat, Replay, Ticks};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant, SystemTime},
};

// Two persistent effects per active pad. Finite playback stops the hardware
// even if the player stops polling while paused or during teardown.
struct Motors {
    effects: [Effect; 2],
    levels: [u16; 2],
    last: Option<Instant>,
}
impl Motors {
    fn new(gilrs: &mut Gilrs, pad: gilrs::GamepadId) -> Option<Self> {
        let duration = Ticks::from_ms(500);
        let mut make = |kind| {
            EffectBuilder::new()
                .gamepads(&[pad])
                .add_effect(BaseEffect {
                    kind,
                    scheduling: Replay {
                        play_for: duration,
                        ..Default::default()
                    },
                    ..Default::default()
                })
                .repeat(Repeat::For(duration))
                .finish(gilrs)
                .ok()
        };
        Some(Self {
            effects: [
                make(BaseEffectType::Strong {
                    magnitude: u16::MAX,
                })?,
                make(BaseEffectType::Weak {
                    magnitude: u16::MAX,
                })?,
            ],
            levels: [0; 2],
            last: None,
        })
    }
    fn update(&mut self, levels: [u16; 2]) -> std::result::Result<(), gilrs::ff::Error> {
        let renew = self
            .last
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(250));
        for (index, effect) in self.effects.iter().enumerate() {
            let level = levels[index];
            if level != self.levels[index] {
                effect.set_gain(f32::from(level) / f32::from(u16::MAX))?;
                if level == 0 {
                    effect.stop()?;
                }
            }
            if level > 0 && (renew || self.levels[index] == 0) {
                effect.play()?;
            }
        }
        if renew {
            self.last = Some(Instant::now());
        }
        self.levels = levels;
        Ok(())
    }
}
impl Drop for Motors {
    fn drop(&mut self) {
        for effect in &self.effects {
            let _ = effect.stop();
        }
    }
}

pub(super) type DeviceEvent = (SystemTime, GamepadEvent);

pub(super) struct Driver {
    motors: BTreeMap<u32, Motors>,
    gilrs: Gilrs,
    pending: Vec<DeviceEvent>,
    announced: BTreeSet<u32>,
}
fn id(value: gilrs::GamepadId) -> Result<u32> {
    u32::try_from(usize::from(value)).context("gamepad ID exceeds engine range")
}
/// Label detection is deliberately a name heuristic, with an explicit engine
/// override. It is not a promise that a third-party pad has a particular layout.
fn family(name: &str) -> GamepadFamily {
    let n = name.to_lowercase();
    if [
        "dualsense",
        "dualshock",
        "playstation",
        "sony",
        "ps3 controller",
        "ps4 controller",
        "ps5 controller",
    ]
    .iter()
    .any(|s| n.contains(s))
    {
        GamepadFamily::Playstation
    } else if ["xbox", "x-box", "xinput", "microsoft"]
        .iter()
        .any(|s| n.contains(s))
    {
        GamepadFamily::Xbox
    } else if ["nintendo", "joy-con", "switch pro"]
        .iter()
        .any(|s| n.contains(s))
    {
        GamepadFamily::Nintendo
    } else {
        GamepadFamily::Generic
    }
}
fn device_family(vendor: Option<u16>, mapped_name: &str, os_name: &str) -> GamepadFamily {
    // Prefer native identity: many Sony pads identify simply as Wireless Controller.
    match vendor {
        Some(0x054c) => GamepadFamily::Playstation,
        Some(0x057e) => GamepadFamily::Nintendo,
        Some(0x045e) => GamepadFamily::Xbox,
        _ => {
            let mapped = family(mapped_name);
            if mapped == GamepadFamily::Generic {
                family(os_name)
            } else {
                mapped
            }
        }
    }
}
fn button(value: Button) -> Option<PadButton> {
    use PadButton as P;
    Some(match value {
        Button::South => P::South,
        Button::East => P::East,
        Button::West => P::West,
        Button::North => P::North,
        Button::LeftTrigger => P::LeftShoulder,
        Button::RightTrigger => P::RightShoulder,
        Button::LeftTrigger2 => P::LeftTrigger,
        Button::RightTrigger2 => P::RightTrigger,
        Button::Select => P::Select,
        Button::Start => P::Start,
        Button::Mode => P::Guide,
        Button::LeftThumb => P::LeftStick,
        Button::RightThumb => P::RightStick,
        Button::DPadUp => P::DpadUp,
        Button::DPadDown => P::DpadDown,
        Button::DPadLeft => P::DpadLeft,
        Button::DPadRight => P::DpadRight,
        _ => return None,
    })
}
fn axis(value: Axis) -> Option<PadAxis> {
    use PadAxis as P;
    Some(match value {
        Axis::LeftStickX => P::LeftX,
        Axis::LeftStickY => P::LeftY,
        Axis::RightStickX => P::RightX,
        Axis::RightStickY => P::RightY,
        Axis::LeftZ => P::LeftTrigger,
        Axis::RightZ => P::RightTrigger,
        Axis::DPadX => P::DpadX,
        Axis::DPadY => P::DpadY,
        _ => return None,
    })
}
// GilRs 0.11 delivers ButtonChanged for digital edges as well as analog
// pressure. Its accompanying ButtonPressed is a threshold notification with
// no pressure value. Converting that to 1.0 would manufacture a full press.
fn control(id: u32, event: EventType) -> Option<GamepadEvent> {
    match event {
        EventType::ButtonChanged(b, v, _) if v.is_finite() => {
            button(b).map(|button| GamepadEvent::Button {
                id,
                button,
                value: v.clamp(0., 1.),
            })
        }
        EventType::AxisChanged(a, v, _) if v.is_finite() => {
            axis(a).map(|axis| GamepadEvent::Axis {
                id,
                axis,
                value: v.clamp(-1., 1.),
            })
        }
        _ => None,
    }
}

impl Driver {
    pub fn new() -> Result<Self> {
        let gilrs = Gilrs::new()
            .map_err(|e| anyhow::anyhow!("initialize optional gamepad backend: {e}"))?;
        let mut driver = Self {
            motors: BTreeMap::new(),
            gilrs,
            pending: Vec::new(),
            announced: BTreeSet::new(),
        };
        let mut initial = Vec::new();
        driver.enumerate(&mut initial)?;
        driver.pending = initial;
        Ok(driver)
    }

    pub fn set_rumble(&mut self, levels: BTreeMap<u32, [u16; 2]>) {
        self.motors
            .retain(|id, _| levels.get(id).is_some_and(|v| *v != [0; 2]));
        for (key, pair) in levels {
            if pair == [0, 0] || !self.announced.contains(&key) {
                continue;
            }
            if let std::collections::btree_map::Entry::Vacant(slot) = self.motors.entry(key) {
                let Some(pad) = self.gilrs.gamepads().find_map(|(native, pad)| {
                    (id(native).ok() == Some(key) && pad.is_ff_supported()).then_some(native)
                }) else {
                    continue;
                };
                let Some(motors) = Motors::new(&mut self.gilrs, pad) else {
                    continue;
                };
                slot.insert(motors);
            }
            if self
                .motors
                .get_mut(&key)
                .is_some_and(|motor| motor.update(pair).is_err())
            {
                self.motors.remove(&key);
            }
        }
    }

    fn enumerate(&mut self, out: &mut Vec<DeviceEvent>) -> Result<()> {
        let now = SystemTime::now();
        for (native_id, pad) in self.gilrs.gamepads() {
            if self.announced.len() >= MAX_GAMEPADS {
                break;
            }
            let id = id(native_id)?;
            if self.announced.insert(id) {
                let family = device_family(pad.vendor_id(), pad.name(), pad.os_name());
                out.push((now, GamepadEvent::Connected { id, family }));
            }
        }
        Ok(())
    }

    pub fn devices(&self) -> Vec<crate::DeviceInfo> {
        self.gilrs.gamepads().filter_map(|(native_id, pad)| {
            let id = id(native_id).ok()?;
            self.announced.contains(&id).then(|| crate::DeviceInfo {
                id, name: pad.name().to_owned(),
                model: pad.uuid().iter().map(|b| format!("{b:02x}")).collect(),
            })
        }).collect()
    }

    pub fn poll(&mut self) -> Result<Vec<DeviceEvent>> {
        let mut out = std::mem::take(&mut self.pending);
        let mut slot_freed = false;
        for _ in 0..4096 {
            let Some(event) = self.gilrs.next_event() else {
                break;
            };
            let id = id(event.id)?;
            if matches!(event.event, EventType::Disconnected) {
                self.motors.remove(&id);
                if self.announced.remove(&id) {
                    out.push((event.time, GamepadEvent::Disconnected { id }));
                    slot_freed = true;
                }
                continue;
            }
            if !self.announced.contains(&id) {
                if self.announced.len() >= MAX_GAMEPADS {
                    continue;
                }
                let pad = self.gilrs.gamepad(event.id);
                if !pad.is_connected() {
                    continue;
                }
                let family = device_family(pad.vendor_id(), pad.name(), pad.os_name());
                self.announced.insert(id);
                out.push((event.time, GamepadEvent::Connected { id, family }));
            }
            if let Some(control) = control(id, event.event) {
                out.push((event.time, control));
            }
        }
        if slot_freed {
            self.enumerate(&mut out)?;
        }
        self.gilrs.inc();
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn threshold_notification_does_not_turn_partial_trigger_travel_into_a_full_press() {
        let b = Button::LeftTrigger2;
        let code = b.to_nec().unwrap();
        assert_eq!(control(1, EventType::ButtonPressed(b, code)), None);
        assert_eq!(
            control(1, EventType::ButtonChanged(b, 0.8, code)),
            Some(GamepadEvent::Button {
                id: 1,
                button: PadButton::LeftTrigger,
                value: 0.8
            })
        );
        assert_eq!(control(1, EventType::ButtonReleased(b, code)), None);
        assert_eq!(
            control(1, EventType::ButtonChanged(b, 0.0, code)),
            Some(GamepadEvent::Button {
                id: 1,
                button: PadButton::LeftTrigger,
                value: 0.0
            })
        );
    }

    #[test]
    fn labels_follow_device_identity_and_emulated_mode() {
        use GamepadFamily::*;
        for (vendor, mapped, os, expected) in [
            (Some(0x054c), "", "Wireless Controller", Playstation),
            (Some(0x057e), "", "Pro Controller", Nintendo),
            (None, "Generic X-Box pad", "", Xbox),
            (Some(0x2dc8), "8BitDo M30 Xbox", "8BitDo", Xbox),
            (None, "Logitech F310", "XInput Controller", Xbox),
            (None, "Steam Virtual Gamepad", "", Generic),
            (None, "USB Gamepad", "", Generic),
        ] {
            assert_eq!(device_family(vendor, mapped, os), expected);
        }
    }
    #[test]
    fn labels_and_native_controls_map_without_a_device() {
        assert_eq!(family("Sony DualSense"), GamepadFamily::Playstation);
        assert_eq!(family("Xbox Wireless"), GamepadFamily::Xbox);
        assert_eq!(family("Nintendo Switch Pro"), GamepadFamily::Nintendo);
        assert_eq!(family("Unidentified USB"), GamepadFamily::Generic);
        assert_eq!(button(Button::LeftTrigger), Some(PadButton::LeftShoulder));
        assert_eq!(button(Button::LeftTrigger2), Some(PadButton::LeftTrigger));
        assert_eq!(axis(Axis::LeftStickX), Some(PadAxis::LeftX));
        assert_eq!(axis(Axis::Unknown), None);
    }
}
