// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::natives::{read_only, this_of};
use crysirror_core::service::{
    ControllerAxis as A, ControllerButton as B, ControllerInputSample as Sample,
};
// krkrz/gamepad 567f7a3eccef00de1ad3bf5f22e7d7d528e5de42, Main.cpp
// and GamePadXInputDevice.h. A port refresh replaces snapshots, but a held
// controller object must still address the same device until disconnect.
#[derive(Default)]
pub(crate) struct Rumble {
    serial: u64,
    pads: std::collections::BTreeMap<usize, Pad>,
    devices: std::collections::BTreeMap<(usize, u32), (u64, [u16; 2])>,
}
impl Rumble {
    pub fn release(&mut self, port: ObjectHandle) {
        self.pads.remove(&port.0);
        if self
            .devices
            .range((port.0, 0)..=(port.0, u32::MAX))
            .next()
            .is_some()
        {
            self.devices.retain(|&(owner, _), _| owner != port.0);
        }
    }
    fn bind(&mut self, key: (usize, u32)) -> u64 {
        self.devices
            .entry(key)
            .or_insert_with(|| {
                self.serial += 1;
                (self.serial, [0; 2])
            })
            .0
    }
    pub fn snapshot(
        &mut self,
        pads: &[crysirror_core::service::ControllerInputSample],
    ) -> Vec<(u32, [u16; 2])> {
        let mut output = std::collections::BTreeMap::new();
        self.devices.retain(|&(_, id), (_, levels)| {
            if !pads.iter().take(4).any(|p| p.id == id) {
                return false;
            }
            if *levels != [0, 0] {
                let mixed = output.entry(id).or_insert([0u16; 2]);
                for i in 0..2 {
                    mixed[i] = mixed[i].max(levels[i]);
                }
            }
            true
        });
        output.into_iter().collect()
    }
}

// The native plug-in calls the D-pad counters "degital".
const DIGITAL: [(&str, &str, B, u32); 14] = [
    ("degitalUpCount", "DpadUp", B::DpadUp, 1),
    ("degitalDownCount", "DpadDown", B::DpadDown, 2),
    ("degitalLeftCount", "DpadLeft", B::DpadLeft, 4),
    ("degitalRightCount", "DpadRight", B::DpadRight, 8),
    ("buttonStartCount", "Start", B::Start, 16),
    ("buttonBackCount", "Back", B::Select, 32),
    ("buttonLeftThumbCount", "LeftThumb", B::LeftStick, 64),
    ("buttonRightThumbCount", "RightThumb", B::RightStick, 128),
    (
        "buttonLeftShoulderCount",
        "LeftShoulder",
        B::LeftShoulder,
        256,
    ),
    (
        "buttonRightShoulderCount",
        "RightShoulder",
        B::RightShoulder,
        512,
    ),
    ("buttonACount", "A", B::South, 4096),
    ("buttonBCount", "B", B::East, 8192),
    ("buttonXCount", "X", B::West, 16384),
    ("buttonYCount", "Y", B::North, 32768),
];
const ANALOG: [(&str, &str, A); 6] = [
    ("leftThumbStickX", "LeftAxisX", A::LeftX),
    ("leftThumbStickY", "LeftAxisY", A::LeftY),
    ("rightThumbStickX", "RightAxisX", A::RightX),
    ("rightThumbStickY", "RightAxisY", A::RightY),
    ("leftTrigger", "LeftTrigger", A::LeftTrigger),
    ("rightTrigger", "RightTrigger", A::RightTrigger),
];
const DIRECTIONS: [&str; 10] = [
    "analogLeftLeftCount",
    "analogLeftRightCount",
    "analogLeftDownCount",
    "analogLeftUpCount",
    "analogRightLeftCount",
    "analogRightRightCount",
    "analogRightDownCount",
    "analogRightUpCount",
    "buttonLeftTriggerCount",
    "buttonRightTriggerCount",
];

struct Pad {
    key: (usize, u32),
    generation: u64,
    keys: u32,
    axes: [f64; 6],
    counts: [i32; 24],
}
impl Pad {
    fn sample(&mut self, sample: &Sample, advance: bool) {
        let mut held = [false; 24];
        self.keys = 0;
        for (i, (_, _, button, mask)) in DIGITAL.into_iter().enumerate() {
            held[i] = sample.buttons[button as usize] > 0.;
            if held[i] {
                self.keys |= mask;
            }
        }
        for (i, (_, _, axis)) in ANALOG.into_iter().enumerate() {
            let raw = f64::from(sample.axes[axis as usize]);
            let v = if i < 4 {
                // GamePadXInputDevice.cpp rescales each signed axis outside its dead zone.
                let threshold = if i < 2 { 7849. } else { 8689. };
                let dead = threshold / if raw < 0. { 32768. } else { 32767. };
                let v = raw.signum() * ((raw.abs() - dead) / (1. - dead)).max(0.);
                held[14 + 2 * i] = v < 0.;
                held[15 + 2 * i] = v > 0.;
                v
            } else {
                let b = if i == 4 {
                    B::LeftTrigger
                } else {
                    B::RightTrigger
                };
                let v = raw.max(f64::from(sample.buttons[b as usize]));
                held[18 + i] = v > 0.;
                v
            };
            self.axes[i] = v;
            if v != 0. {
                self.keys |= 1 << (16 + i);
            }
        }
        // GamepadInputContext.cpp counts calls, not host frames.
        if advance {
            for (n, on) in self.counts.iter_mut().zip(held) {
                *n = match (on, *n > 0) {
                    (true, false) => 1,
                    (true, true) => n.saturating_add(1),
                    (false, true) => 0,
                    (false, false) => n.saturating_sub(1),
                };
            }
        }
    }
}
fn state(rt: &Rt, t: Option<ObjectHandle>) -> Result<&Pad> {
    let h = this_of(rt, t, "Gamepad")?;
    rt.host()
        .rumble
        .pads
        .get(&h.0)
        .ok_or_else(|| TjsError::runtime("Gamepad needs a controller from GamepadPort"))
}
fn current(rt: &Rt, p: &Pad) -> Sample {
    if rt
        .host()
        .rumble
        .devices
        .get(&p.key)
        .is_some_and(|v| v.0 == p.generation)
        && let Some(s) = rt
            .host()
            .controllers
            .iter()
            .take(4)
            .find(|s| s.id == p.key.1)
    {
        return s.clone();
    }
    Sample::default()
}
fn arrays(rt: &mut Rt, pad: ObjectHandle, s: &Sample) {
    for (key, values) in [
        ("buttons", s.buttons.as_slice()),
        ("axes", s.axes.as_slice()),
    ] {
        let a = rt.alloc_array_object(
            values
                .iter()
                .map(|v| Variant::Real(f64::from(*v)))
                .collect(),
        );
        rt.set_object_member(pad, key, Variant::Object(a));
    }
}
fn members(rt: &mut Rt, h: ObjectHandle) {
    rt.register_object_native(h, "update", |rt: &mut Rt, t, _| {
        let s = current(rt, state(rt, t)?);
        let h = this_of(rt, t, "Gamepad")?;
        rt.host_mut()
            .rumble
            .pads
            .get_mut(&h.0)
            .unwrap()
            .sample(&s, true);
        arrays(rt, h, &s);
        Ok(Variant::Void)
    });
    rt.register_object_native_property(
        h,
        "name",
        move |rt, _| {
            Ok(Variant::String(format!(
                "Controller {}",
                state(rt, Some(h))?.key.1
            )))
        },
        read_only,
    );
    rt.register_object_native_property(
        h,
        "type",
        move |rt, _| {
            state(rt, Some(h))?;
            Ok(Variant::Integer(1))
        },
        read_only,
    );
    rt.register_object_native_property(
        h,
        "keyState",
        move |rt, _| Ok(Variant::Integer(state(rt, Some(h))?.keys.into())),
        read_only,
    );
    for (i, (name, _, _)) in ANALOG.into_iter().enumerate() {
        rt.register_object_native_property(
            h,
            name,
            move |rt, _| Ok(Variant::Real(state(rt, Some(h))?.axes[i])),
            read_only,
        );
    }
    for (i, name) in DIGITAL.iter().map(|v| v.0).chain(DIRECTIONS).enumerate() {
        rt.register_object_native_property(
            h,
            name,
            move |rt, _| Ok(Variant::Integer(state(rt, Some(h))?.counts[i].into())),
            read_only,
        );
    }
    const MOTORS: [&str; 2] = ["leftVibration", "rightVibration"];
    for (motor, name) in MOTORS.into_iter().enumerate() {
        rt.register_object_native_property_with_access(
            h,
            name,
            crysirror_tjs2::runtime::NativePropertyAccess::WriteOnly,
            |_, _| Err(TjsError::access_denied()),
            move |rt, _, value| {
                let level = value.to_real()?.clamp(0., 1.);
                let Pad {
                    key, generation, ..
                } = *state(rt, Some(h))?;
                if let Some((serial, levels)) = rt.host_mut().rumble.devices.get_mut(&key)
                    && *serial == generation
                {
                    levels[motor] = (level * f64::from(u16::MAX)) as u16;
                }
                Ok(())
            },
        );
    }
}
fn controller(rt: &mut Rt, t: Option<ObjectHandle>, key: (usize, u32), generation: u64) -> Variant {
    let h = bound_instance(rt, t, "Gamepad");
    let mut pad = Pad {
        key,
        generation,
        keys: 0,
        axes: [0.; 6],
        counts: [0; 24],
    };
    let s = current(rt, &pad);
    pad.sample(&s, false);
    rt.host_mut().rumble.pads.insert(h.0, pad);
    members(rt, h);
    rt.set_object_member(h, "id", Variant::Integer(key.1.into()));
    arrays(rt, h, &s);
    Variant::Object(h)
}
fn refresh(rt: &mut Rt, port: ObjectHandle) {
    let ids = rt
        .host()
        .controllers
        .iter()
        .take(4)
        .map(|s| Variant::Integer(s.id.into()))
        .collect();
    let list = rt.alloc_array_object(ids);
    rt.set_object_member(port, "__pads", Variant::Object(list));
}
fn devices(rt: &Rt, h: ObjectHandle) -> &[Variant] {
    rt.object_member(h, "__pads")
        .object_handle()
        .and_then(|l| rt.array_elements(l))
        .unwrap_or_default()
}
fn port_members(rt: &mut Rt, h: ObjectHandle) {
    for name in ["initialize", "update", "finalize"] {
        rt.register_object_native_with_arg_count(
            h,
            name,
            NativeArgCount::AtLeast(if name == "initialize" { 1 } else { 0 }),
            move |rt: &mut Rt, t, a: Vec<Variant>| {
                let port = this_of(rt, t, "GamepadPort")?;
                if name == "initialize" {
                    a.first()
                        .ok_or_else(TjsError::bad_param_count)?
                        .to_integer()?;
                }
                if name == "finalize" {
                    rt.host_mut().rumble.release(port);
                    rt.delete_object_member(port, "__pads");
                } else {
                    refresh(rt, port);
                }
                Ok(Variant::Void)
            },
        );
    }
    rt.register_object_native_with_arg_count(
        h,
        "getController",
        NativeArgCount::AtLeast(1),
        |rt: &mut Rt, t, a: Vec<Variant>| {
            let port = this_of(rt, t, "GamepadPort")?;
            let index = a
                .first()
                .ok_or_else(TjsError::bad_param_count)?
                .to_integer()?;
            let Some(&Variant::Integer(id)) = devices(rt, port).get(index as usize) else {
                return Ok(Variant::Null);
            };
            let key = (port.0, id as u32);
            let generation = rt.host_mut().rumble.bind(key);
            Ok(controller(rt, None, key, generation))
        },
    );
    rt.register_object_native_property(
        h,
        "count",
        |rt, t| {
            Ok(Variant::Integer(
                devices(rt, this_of(rt, t, "GamepadPort")?).len() as i64,
            ))
        },
        read_only,
    );
    refresh(rt, h);
}
pub(crate) fn install_gamepad(rt: &mut Rt) {
    if rt.global_member("GamepadPort").object_handle().is_some() {
        return;
    }
    let port = rt.alloc_native_constructor(|rt: &mut Rt, t, _| {
        let h = bound_instance(rt, t, "GamepadPort");
        port_members(rt, h);
        Ok(Variant::Object(h))
    });
    rt.add_object_class_info(port, "GamepadPort");
    port_members(rt, port);
    rt.set_global_member("GamepadPort", Variant::Object(port));
    // Replace the original private device pointer with a live client-local handle.
    let pad = rt.alloc_native_constructor_with_arg_count(
        NativeArgCount::AtLeast(1),
        |rt: &mut Rt, t, a: Vec<Variant>| {
            let Pad {
                key, generation, ..
            } = *state(
                rt,
                a.first()
                    .ok_or_else(TjsError::bad_param_count)?
                    .object_handle(),
            )?;
            Ok(controller(rt, t, key, generation))
        },
    );
    rt.add_object_class_info(pad, "Gamepad");
    members(rt, pad);
    rt.set_global_member("Gamepad", Variant::Object(pad));
    for (s, n) in [
        ("DInput", 3),
        ("FFDInput", 2),
        ("XInput", 1),
        ("TouchNo", 0),
        ("TouchDown", 1),
        ("TouchLiftoff", 0),
        ("DIDisable", 44),
    ] {
        rt.set_global_member(&format!("gp{s}"), Variant::Integer(n));
    }
    for (_, s, _, mask) in DIGITAL {
        rt.set_global_member(&format!("gpButton{s}"), Variant::Integer(mask.into()));
    }
    for (i, (_, s, _)) in ANALOG.into_iter().enumerate() {
        rt.set_global_member(&format!("gp{s}"), Variant::Integer(1 << (16 + i)));
    }
    for (i, s) in [
        "AxisX", "AxisY", "AxisZ", "AxisRotX", "AxisRotY", "AxisRotZ", "Slider_0", "Slider_1",
        "POV_0", "POV_1", "POV_2", "POV_3",
    ]
    .into_iter()
    .enumerate()
    {
        rt.set_global_member(&format!("gpDI{s}"), Variant::Integer(i as i64));
    }
    for i in 1..=32 {
        rt.set_global_member(&format!("gpDIButton{i}"), Variant::Integer(11 + i));
    }
}
