// SPDX-License-Identifier: MPL-2.0
//! The built-in test provider is explicitly driven by the VR module. Its
//! controller state shares InputManager mappings, never host keyboard events.
use super::*;
use crate::native::{
    math::{bool_arg, f32_arg},
    text,
};
use std::collections::BTreeMap;
const MOCK: &str = "UnityEngine.Internal.VR.VRTestMock";
const T: &str = "UnityEngine.XR.InputTracking";

#[derive(Default, Clone, Debug)]
pub(crate) struct Tracking {
    automation: Automation,
    pub(super) registry: super::subsystems::Registry,
    pub(super) nodes: BTreeMap<i32, (Vec3, Quat)>,
    pads: Vec<(String, [f32; 28])>,
    origin: Vec3,
    yaw: Quat,
    disabled: bool,
}
impl Tracking {
    // Linux GetJoystickIsPreconfigured compares connected device names with
    // strcmp, not an axis mapping or a case-insensitive substring.
    pub(crate) fn named_controller(&self, name: &[u8]) -> bool {
        let c_name = |s: &[u8]| s.iter().position(|b| *b == 0).unwrap_or(s.len());
        let key = &name[..c_name(name)];
        self.pads.iter().any(|(pad, _)| {
            let bytes = pad.as_bytes();
            &bytes[..c_name(bytes)] == key
        })
    }
    #[cfg(test)]
    pub(crate) fn set_test_controller(&mut self, name: Option<&str>) {
        self.pads.clear();
        if let Some(name) = name {
            self.pads.push((name.to_owned(), [0.; 28]));
        }
    }
    pub(crate) fn names(&self) -> Vec<String> {
        self.pads.iter().map(|p| p.0.clone()).collect()
    }
    pub(crate) fn axis(&self, pad: i64, index: i64) -> f32 {
        self.pads
            .iter()
            .enumerate()
            .filter(|(i, _)| pad == 0 || pad == *i as i64 + 1)
            .filter_map(|(_, (_, axes))| axes.get(index as usize).copied())
            .max_by(|a, b| a.abs().total_cmp(&b.abs()))
            .unwrap_or_default()
    }
    fn controller(&self, name: &str) -> R<usize> {
        self.pads
            .iter()
            .position(|p| p.0 == name)
            .ok_or_else(|| host("unknown VR test controller"))
    }
    fn pose(&self, node: i32) -> (Vec3, Quat) {
        let Some(&(p, q)) = self.nodes.get(&node) else {
            return (Vec3::ZERO, Quat::IDENTITY);
        };
        (
            if self.disabled {
                Vec3::ZERO
            } else {
                self.yaw * (p - self.origin)
            },
            self.yaw * q,
        )
    }
    fn states(&self, e: &Engine, vm: &mut Runtime) -> R<Vec<Value>> {
        let mut states = Vec::new();
        if self.registry.suspended(){return Ok(vec![])}
        for &node in self.nodes.keys() {
            let (pos, rot) = self.pose(node);
            let ty = e.managed_type(vm, "UnityEngine.XR.XRNodeState")?;
            let Value::Struct(mut s) = vm.default_value(&ty)? else {
                return Err(host("XRNodeState"));
            };
            for field in vm.instance_fields(&ty)? {
                let name = vm
                    .assembly(field.assembly)?
                    .field(field.token)?
                    .name
                    .clone();
                let value = match name.as_str() {
                    "m_Type" => Value::I32(node),
                    "m_AvailableFields" => Value::I32(if self.disabled { 2 } else { 3 }),
                    "m_Tracked" => Value::I32(1),
                    "m_UniqueID" => Value::I64(i64::from(node) + 1),
                    "m_Position" => e.layouts.new_vec3(vm, pos)?,
                    "m_Rotation" => {
                        e.layouts
                            .make(vm, "UnityEngine.Quaternion", &rot.to_array())?
                    }
                    _ => continue,
                };
                s.fields.insert(field, value);
            }
            states.push(Value::Struct(s));
        }
        Ok(states)
    }
}
fn node(n: i32) -> R<i32> {
    if (0..=8).contains(&n) {
        Ok(n)
    } else {
        Err(host("unknown XR node"))
    }
}
fn key(i: &mut super::super::runtime::InputState, code: i32, down: bool) {
    if down {
        if i.keys.insert(code) {
            i.keys_down.insert(code);
        }
    } else if i.keys.remove(&code) {
        i.keys_up.insert(code);
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    automation(vm, e);
    on(vm, e, MOCK, &["Reset"], 0, true, |e, _, _| {
        let mut i = e.input()?;
        i.tracking = Tracking::default();
        i.keys.retain(|key| !(330..510).contains(key));
        i.keys_up.retain(|key| !(330..510).contains(key));
        i.keys_down.retain(|key| !(330..510).contains(key));
        i.update_axes(0.);
        Ok(None)
    });
    on(vm, e, MOCK, &["AddTrackedDevice"], 1, true, |e, vm, a| {
        e.input()?
            .tracking
            .nodes
            .entry(node(a[0].as_i32()?)?)
            .or_insert((Vec3::ZERO, Quat::IDENTITY));
        super::subsystems::discover(e,vm)?;
        Ok(None)
    });
    for (ix, name) in [
        "LeftEye",
        "RightEye",
        "CenterEye",
        "Head",
        "LeftHand",
        "RightHand",
        "TrackedDevice",
    ]
    .into_iter()
    .enumerate()
    {
        let offset = usize::from(ix == 6);
        // 2019.4 (CBEC90..CBEF90) rewrites only a node AddTrackedDevice
        // registered; an unknown node leaves the device list unchanged.
        on(vm, e, MOCK, &[&format!("Update{name}_Injected")], offset + 2, true, move |e, vm, a| {
            let n = if offset == 1 { a[0].as_i32()? } else { ix as i32 };
            let p = e.layouts.vec3(vm, &a[offset])?;
            let q = e.layouts.quat(vm, &a[offset + 1])?;
            if let Some(slot) = e.input()?.tracking.nodes.get_mut(&n) {
                *slot = (p, q);
            }
            Ok(None)
        });
        on(
            vm,
            e,
            MOCK,
            &[&format!("INTERNAL_CALL_Update{name}")],
            offset + 2,
            true,
            move |e, vm, a| {
                let n = if offset == 1 {
                    node(a[0].as_i32()?)?
                } else {
                    ix as i32
                };
                let p = e.layouts.vec3(vm, &a[offset])?;
                let q = e.layouts.quat(vm, &a[offset + 1])?;
                e.input()?.tracking.nodes.insert(n, (p, q));
                Ok(None)
            },
        );
    }
    on(vm, e, MOCK, &["AddController"], 1, true, |e, vm, a| {
        let name = text(vm, &a[0])?;
        let mut i = e.input()?;
        if i.tracking.pads.iter().all(|p| p.0 != name) {
            if i.tracking.pads.len() >= 8 {
                return Err(host("all Unity joystick slots occupied"));
            }
            i.tracking.pads.push((name.clone(), [0.; 28]));
            drop(i);
            super::super::runtime::native_events::controller(e, vm, &name)?;
        }
        Ok(None)
    });
    on(
        vm,
        e,
        MOCK,
        &["UpdateControllerAxis"],
        3,
        true,
        |e, vm, a| {
            let mut i = e.input()?;
            let pad = i.tracking.controller(&text(vm, &a[0])?)?;
            let axis = a[1].as_i32()? as usize;
            *i.tracking.pads[pad]
                .1
                .get_mut(axis)
                .ok_or_else(|| host("joystick axis out of range"))? =
                f32_arg(&a[2])?.clamp(-1., 1.);
            i.update_axes(0.);
            Ok(None)
        },
    );
    on(
        vm,
        e,
        MOCK,
        &["UpdateControllerButton"],
        3,
        true,
        |e, vm, a| {
            let mut i = e.input()?;
            let pad = i.tracking.controller(&text(vm, &a[0])?)?;
            let b = a[1].as_i32()?;
            if !(0..20).contains(&b) {
                return Err(host("joystick button out of range"));
            }
            key(&mut i, 350 + 20 * pad as i32 + b, bool_arg(&a[2])?);
            let held =
                (0..i.tracking.pads.len()).any(|p| i.keys.contains(&(350 + 20 * p as i32 + b)));
            key(&mut i, 330 + b, held);
            i.update_axes(0.);
            Ok(None)
        },
    );
    on(
        vm,
        e,
        T,
        &[
            "GetLocalPosition_Injected",
            "INTERNAL_CALL_GetLocalPosition",
        ],
        2,
        true,
        |e, vm, a| {
            let n = a[0].as_i32()?;
            let p = if singleton_node(e, n, "GetLocalPosition") {
                e.input()?.tracking.pose(n).0
            } else {
                Vec3::ZERO
            };
            e.layouts.put_vec3(vm, &a[1], p)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        T,
        &[
            "GetLocalRotation_Injected",
            "INTERNAL_CALL_GetLocalRotation",
        ],
        2,
        true,
        |e, vm, a| {
            let n = a[0].as_i32()?;
            let q = if singleton_node(e, n, "GetLocalRotation") {
                e.input()?.tracking.pose(n).1
            } else {
                Quat::IDENTITY
            };
            e.layouts.put_quat(vm, &a[1], q)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        T,
        &["GetNodeStates_Internal", "GetNodeStatesInternal"],
        1,
        true,
        |e, vm, a| {
            let tracking = e.input()?.tracking.clone();
            let values = tracking.states(e, vm)?;
            vm.list_assign(a[0].as_object()?, values)?;
            Ok(None)
        },
    );
    on(vm, e, T, &["GetNodeName"], 1, true, |e, vm, a| {
        let ix = a[0].as_i64()?.wrapping_sub(1);
        if (0..=8).contains(&ix) && e.input()?.tracking.nodes.contains_key(&(ix as i32)) {
            e.string(
                vm,
                [
                    "LeftEye",
                    "RightEye",
                    "CenterEye",
                    "Head",
                    "LeftHand",
                    "RightHand",
                    "GameController",
                    "TrackingReference",
                    "HardwareTracker",
                ][ix as usize],
            )
        } else {
            Ok(Some(Value::Null))
        }
    });
    on(vm, e, T, &["GetDeviceIdAtXRNode"], 1, true, |_, _, _| {
        Ok(Some(Value::I64(-1)))
    });
    on(
        vm,
        e,
        T,
        &["GetDeviceIdsAtXRNode_Internal"],
        2,
        true,
        |_, vm, a| {
            empty_list(vm, &a[1])?;
            Ok(None)
        },
    );
    on(vm, e, T, &["Recenter"], 0, true, |e, _, _| {
        let mut i = e.input()?;
        let t = &mut i.tracking;
        if let Some(&(p, q)) = t.nodes.get(&3).or_else(|| t.nodes.get(&2)) {
            t.origin = p;
            t.yaw = Quat::from_rotation_y(-q.to_euler(glam::EulerRot::YXZ).0);
        }
        Ok(None)
    });
    on(
        vm,
        e,
        T,
        &["get_disablePositionalTracking"],
        0,
        true,
        |e, _, _| Ok(boolean(e.input()?.tracking.disabled)),
    );
    on(
        vm,
        e,
        T,
        &["set_disablePositionalTracking"],
        1,
        true,
        |e, _, a| {
            e.input()?.tracking.disabled = bool_arg(&a[0])?;
            Ok(None)
        },
    );
}

#[test]
#[ignore = "requires the 2018.2 framework modules only"]
fn tracked_devices_and_pads() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use std::{fs, path::PathBuf};
    let dir = PathBuf::from(std::env::var_os("UNITY_MODULES_2018").unwrap());
    let mut vm = Runtime::with_game_config(Default::default());
    let mut load = |module: &str| {
        vm.load_assembly(&fs::read(dir.join(format!("UnityEngine.{module}Module.dll"))).unwrap())
    };
    let core = load("Core")?;
    let xr = load("XR")?;
    let vr = load("VR")?;
    let e = session::empty_engine("2018.2.21f1", [640, 480]);
    bind::install(&mut vm, &e);
    let p = Vec3::new(1., 2., 3.);
    let rot = Quat::from_rotation_y(0.45);
    let pos = e.layouts.new_vec3(&mut vm, p)?;
    for (setter, getter, hand) in [
        ("SetBodyPosition", "GetBodyPosition", None),
        ("SetHeadRotation", "GetHeadRotation", None),
        ("SetHandPosition", "GetHandPosition", Some(1)),
    ] {
        let mut args = hand.into_iter().map(Value::I32).collect::<Vec<_>>();
        args.push(pos.clone());
        vm.invoke_static(vr, AUTO, setter, &args)?;
        args.pop();
        let v = vm.invoke_static(vr, AUTO, getter, &args)?.unwrap();
        assert_eq!(e.layouts.vec3(&mut vm, &v)?, p);
    }
    let left = vm
        .invoke_static(vr, AUTO, "GetHandPosition", &[Value::I32(0)])?
        .unwrap();
    assert_eq!(e.layouts.vec3(&mut vm, &left)?, Vec3::ZERO);
    vm.invoke_static(vr, AUTO, "Reset", &[])?;
    let body = vm.invoke_static(vr, AUTO, "GetBodyPosition", &[])?.unwrap();
    assert_eq!(e.layouts.vec3(&mut vm, &body)?, Vec3::ZERO);
    let q = e
        .layouts
        .make(&mut vm, "UnityEngine.Quaternion", &rot.to_array())?;
    let get = |vm: &mut Runtime, n| -> anyhow::Result<Vec3> {
        let v = vm
            .invoke_static(xr, T, "GetLocalPosition", &[Value::I32(n)])?
            .unwrap();
        Ok(e.layouts.vec3(vm, &v)?)
    };
    assert_eq!(get(&mut vm, 3)?, Vec3::ZERO);
    for (n, label) in [
        "LeftEye",
        "RightEye",
        "CenterEye",
        "Head",
        "LeftHand",
        "RightHand",
    ]
    .iter()
    .enumerate()
    {
        vm.invoke_static(vr, MOCK, "AddTrackedDevice", &[Value::I32(n as i32)])?;
        vm.invoke_static(
            vr,
            MOCK,
            &format!("Update{label}"),
            &[pos.clone(), q.clone()],
        )?;
        assert_eq!(get(&mut vm, n as i32)?, p);
        let got = vm
            .invoke_static(xr, T, "GetLocalRotation", &[Value::I32(n as i32)])?
            .unwrap();
        assert_eq!(e.layouts.quat(&mut vm, &got)?, rot);
    }
    vm.invoke_static(vr, MOCK, "UpdateTrackedDevice", &[Value::I32(8), pos, q])?;
    assert_eq!(e.input()?.tracking.states(&e, &mut vm)?.len(), 7);
    vm.invoke_static(xr, T, "Recenter", &[])?;
    assert_eq!(get(&mut vm, 3)?, Vec3::ZERO);
    for (index, label) in ["one", "two"].into_iter().enumerate() {
        let pad = e.string(&mut vm, label)?.unwrap();
        vm.invoke_static(vr, MOCK, "AddController", std::slice::from_ref(&pad))?;
        vm.invoke_static(
            vr,
            MOCK,
            "UpdateControllerAxis",
            &[
                pad.clone(),
                Value::I32(2),
                Value::F32(if index == 0 { 0.25 } else { -0.5 }),
            ],
        )?;
        vm.invoke_static(
            vr,
            MOCK,
            "UpdateControllerButton",
            &[pad, Value::I32(1), Value::I32(1)],
        )?;
    }
    assert_eq!(e.input()?.tracking.axis(0, 2), -0.5);
    assert_eq!(e.input()?.tracking.axis(1, 2), 0.25);
    let names = vm
        .invoke_static(core, "UnityEngine.Input", "GetJoystickNames", &[])?
        .unwrap();
    let names = vm.array_values(&names)?;
    assert_eq!(text(&vm, &names[1])?, "two");
    let held = |vm: &mut Runtime, n| -> anyhow::Result<i32> {
        Ok(vm
            .invoke_static(core, "UnityEngine.Input", "GetKeyInt", &[Value::I32(n)])?
            .unwrap()
            .as_i32()?)
    };
    assert_eq!(held(&mut vm, 331)?, 1);
    let pad = e.string(&mut vm, "one")?.unwrap();
    vm.invoke_static(
        vr,
        MOCK,
        "UpdateControllerButton",
        &[pad, Value::I32(1), Value::I32(0)],
    )?;
    assert_eq!(held(&mut vm, 351)?, 0);
    assert_eq!(held(&mut vm, 331)?, 1);
    vm.invoke_static(vr, MOCK, "Reset", &[])?;
    assert_eq!(held(&mut vm, 331)?, 0);
    assert!(e.input()?.tracking.nodes.is_empty());
    Ok(())
}

const AUTO: &str = "UnityEngine.XR.WSA.HolographicAutomation";
#[derive(Default, Clone, Debug)]
struct Automation {
    body: Vec3,
    head_degrees: Vec3,
    hands: [Vec3; 2],
    active: [bool; 2],
    visible: [bool; 2],
    body_yaw: f32,
    height: f32,
    diameter: f32,
}
fn hand(v: &Value) -> R<usize> {
    match v.as_i32()? {
        0 => Ok(0),
        1 => Ok(1),
        _ => Err(host("invalid GestureHand")),
    }
}
fn automation(vm: &mut Runtime, e: &Shared) {
    // 2019.4 CCAF30 copies the player's all-ones invalid vector (NaN bit
    // patterns); CCAF50 copies the identity rotation. Neither reads the
    // simulated hand state.
    on(vm, e, AUTO, &["GetControllerPosition_Injected"], 2, true, |e, vm, a| {
        e.layouts.put_vec3(vm, &a[1], Vec3::splat(f32::from_bits(u32::MAX)))?;
        Ok(None)
    });
    on(vm, e, AUTO, &["GetHandOrientation_Injected"], 2, true, |e, vm, a| {
        let q = e.layouts.make(vm, "UnityEngine.Quaternion", &Quat::IDENTITY.to_array())?;
        crate::native::math::put(vm, &a[1], q)?;
        Ok(None)
    });
    // WSA simulation stores degrees and absolute positions. It is independent
    // of device-space XR poses and recentering.
    on(
        vm,
        e,
        AUTO,
        &["Initialize", "Reset", "Shutdown"],
        0,
        true,
        |e, _, _| {
            e.input()?.tracking.automation = Automation::default();
            Ok(None)
        },
    );
    for (i, name) in ["BodyPosition", "HeadRotation", "HandPosition"]
        .into_iter()
        .enumerate()
    {
        for write in [false, true] {
            let method = format!("{}{name}_Injected", if write { "Set" } else { "Get" });
            let n = if i == 2 { 2 } else { 1 };
            on(vm, e, AUTO, &[&method], n, true, move |e, vm, a| {
                let index = if i == 2 { hand(&a[0])? } else { 0 };
                let mut input = e.input()?;
                let s = &mut input.tracking.automation;
                let slot = match i {
                    0 => &mut s.body,
                    1 => &mut s.head_degrees,
                    _ => &mut s.hands[index],
                };
                if write {
                    *slot = e.layouts.vec3(vm, &a[n - 1])?;
                } else {
                    e.layouts.put_vec3(vm, &a[n - 1], *slot)?;
                }
                Ok(None)
            });
        }
    }
    for (i, key) in ["BodyRotation", "BodyHeight", "HeadDiameter"]
        .into_iter()
        .enumerate()
    {
        for write in [false, true] {
            let name = format!("{}{key}", if write { "Set" } else { "Get" });
            on(
                vm,
                e,
                AUTO,
                &[&name],
                usize::from(write),
                true,
                move |e, _, a| {
                    let mut input = e.input()?;
                    let s = &mut input.tracking.automation;
                    let slot = match i {
                        0 => &mut s.body_yaw,
                        1 => &mut s.height,
                        _ => &mut s.diameter,
                    };
                    if write {
                        *slot = f32_arg(&a[0])?;
                        Ok(None)
                    } else {
                        Ok(Some(Value::F32(*slot)))
                    }
                },
            );
        }
    }
    on(vm, e, AUTO, &["GetHandActivated"], 1, true, |e, _, a| {
        Ok(crate::native::math::boolean(
            e.input()?.tracking.automation.active[hand(&a[0])?],
        ))
    });
    on(vm, e, AUTO, &["SetHandActivated"], 2, true, |e, _, a| {
        let i = hand(&a[0])?;
        let mut input = e.input()?;
        let s = &mut input.tracking.automation;
        s.active[i] = bool_arg(&a[1])?;
        if !s.active[i] {
            s.visible[i] = false
        }
        Ok(None)
    });
    on(vm, e, AUTO, &["GetHandVisible"], 1, true, |e, _, a| {
        Ok(crate::native::math::boolean(
            e.input()?.tracking.automation.visible[hand(&a[0])?],
        ))
    });
    on(vm, e, AUTO, &["EnsureHandVisible"], 1, true, |e, _, a| {
        let i = hand(&a[0])?;
        let mut input = e.input()?;
        let s = &mut input.tracking.automation;
        s.active[i] = true;
        s.visible[i] = true;
        Ok(None)
    });
}
