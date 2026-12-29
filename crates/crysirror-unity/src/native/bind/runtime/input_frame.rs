// SPDX-License-Identifier: MPL-2.0
use super::{InputState, key_code};
use crate::managed::Value as Field;
use crate::native::{
    R,
    assets::{Files, Source},
};
use anyhow::Context;
use crysirror_core::service::{InputFrame, buttons};
use glam::Vec2;
use std::sync::LazyLock;

#[derive(Clone, Debug)]
pub(super) struct Axis {
    name: String,
    positive: [Option<i32>; 2],
    negative: [Option<i32>; 2],
    kind: i64,
    coordinate: i64,
    joystick: i64,
    dead: f32,
    gravity: f32,
    sensitivity: f32,
    snap: bool,
    invert: bool,
    raw: f32,
    value: f32,
}

fn absent(name: &str) -> crysirror_dotnet::clr::Error {
    crysirror_dotnet::clr::Error::Managed {
        type_name: "System.ArgumentException".into(),
        message: format!("Input Axis {name} is not set up."),
        stack_trace: Vec::new(),
    }
}

static KEYS: LazyLock<Vec<(u64, i32)>> = LazyLock::new(|| {
    buttons::NAMES
        .iter()
        .filter_map(|&(name, mask)| {
            let unity_name = match mask {
                buttons::SHIFT => "left shift",
                buttons::CTRL => "left ctrl",
                buttons::ALT => "left alt",
                buttons::PAGE_UP => "page up",
                buttons::PAGE_DOWN => "page down",
                buttons::MOUSE_LEFT => "mouse 0",
                buttons::MOUSE_RIGHT => "mouse 1",
                buttons::MOUSE_MIDDLE => "mouse 2",
                _ => name,
            };
            key_code(unity_name).map(|code| (mask, code))
        })
        .collect()
});

// Later releases write through an out argument. Never replace a managed
// property wrapper with an arity-only direct-return binding.
pub(super) fn direct_mouse_position(vm: &super::Runtime, version: &str) -> Option<String> {
    use crysirror_dotnet::clr::metadata::TypeSig;
    const INPUT: &str = "UnityEngine.Input";
    let name = "get_mousePosition";
    if version.starts_with("1.") {
        return super::super::early_wrappers::target(vm, INPUT, name, 0);
    }
    let (id, asm) = vm.assemblies().find(|(_, a)| a.name == "UnityEngine")?;
    let m = asm
        .method(vm.find_method(id, INPUT, name, 0).ok()?.token)
        .ok()?;
    let sig = &m.signature;
    if asm.type_name(m.owner).ok()? != INPUT
        || m.body.is_some()
        || m.flags & 0x0410 != 0x10
        || m.impl_flags & 0x1000 == 0
        || m.impl_flags & 3 == 3
        || sig.has_this
        || sig.explicit_this
        || sig.generic_arity != 0
        || sig.sentinel.is_some()
        || !sig.params.is_empty()
        || !matches!(sig.return_type, TypeSig::ValueType(t) if asm.type_name(t).is_ok_and(|n| n == "UnityEngine.Vector3"))
    {
        return None;
    }
    Some(name.into())
}

impl InputState {
    pub(crate) fn load(files: &Files, file: usize) -> anyhow::Result<Self> {
        let mut result = Self::default();
        let Some(info) = files.files[file]
            .file
            .objects
            .iter()
            .find(|o| o.class_id == 13)
        else {
            return Ok(result);
        };
        let source = Source {
            file,
            path_id: info.path_id,
        };
        if files.tree(source).is_none() {
            return Ok(result);
        }
        let fields = files.decode(source)?;
        for axis in fields.array("m_Axes").context("InputManager.m_Axes")? {
            let Field::Struct(a) = axis else {
                anyhow::bail!("invalid InputAxis record")
            };
            let key = |field| a.string(field).and_then(key_code);
            result.axes.push(Axis {
                name: a.string("m_Name").context("InputAxis.m_Name")?.to_owned(),
                positive: [key("positiveButton"), key("altPositiveButton")],
                negative: [key("negativeButton"), key("altNegativeButton")],
                gravity: a.float("gravity").context("InputAxis.gravity")? as f32,
                sensitivity: a.float("sensitivity").context("InputAxis.sensitivity")? as f32,
                snap: a.bool("snap").unwrap_or(false),
                invert: a.bool("invert").unwrap_or(false),
                kind: a.int("type").context("InputAxis.type")?,
                joystick: a.int("joyNum").unwrap_or(0),
                dead: a.float("dead").unwrap_or_default() as f32,
                coordinate: a.int("axis").context("InputAxis.axis")?,
                raw: 0.,
                value: 0.,
            });
        }
        Ok(result)
    }

    /// The axes a new project defines, without keys.
    #[cfg(test)]
    pub(crate) fn add_default_axes(&mut self) {
        for name in ["Horizontal", "Vertical", "Submit", "Cancel", "Mouse X", "Mouse Y", "Mouse ScrollWheel"] {
            self.axes.push(Axis {
                name: name.to_owned(), positive: [None; 2], negative: [None; 2], gravity: 3., sensitivity: 3.,
                snap: true, invert: false, kind: 0, joystick: 0, dead: 0.001, coordinate: 0, raw: 0., value: 0.,
            });
        }
    }

    // ResetInputAxes masks one input frame. Keep the physical level for
    // next frame's edge detection, even across repeated calls in one tick.
    /// Pointer motion of this frame in pixels, y up.
    pub(crate) fn mouse_motion(&self) -> [f32; 2] {
        self.mouse_delta.to_array()
    }

    pub(super) fn reset_axes(&mut self) {
        if self.held_before_reset.is_none() {
            self.held_before_reset = Some(std::mem::take(&mut self.keys));
        }
        self.keys.clear();
        self.keys_down.clear();
        self.keys_up.clear();
        self.buttons.fill(false);
        self.pressed.fill(false);
        self.released.fill(false);
        self.scroll = Vec2::ZERO;
        self.mouse_delta = Vec2::ZERO;
        for axis in &mut self.axes {
            axis.raw = 0.;
            axis.value = 0.;
        }
    }

    pub(crate) fn update_axes(&mut self, dt: f32) {
        if self.held_before_reset.is_some() {
            return;
        }
        for axis in &mut self.axes {
            let sign = if axis.invert { -1. } else { 1. };
            if axis.kind == 0 {
                let held =
                    |keys: &[Option<i32>]| keys.iter().flatten().any(|key| self.keys.contains(key));
                axis.raw = sign
                    * (i32::from(held(&axis.positive)) - i32::from(held(&axis.negative))) as f32;
                if axis.snap && axis.value * axis.raw < 0. {
                    axis.value = 0.;
                }
                let rate = if axis.raw == 0. {
                    axis.gravity
                } else {
                    axis.sensitivity
                };
                let limit = (rate * dt).max(0.);
                axis.value += (axis.raw - axis.value).clamp(-limit, limit);
            } else if axis.kind == 1 {
                axis.raw = sign
                    * axis.sensitivity
                    * match axis.coordinate {
                        0 => self.mouse_delta.x,
                        1 => self.mouse_delta.y,
                        2 => self.scroll.y,
                        _ => 0.,
                    };
                axis.value = axis.raw;
            } else if axis.kind == 2 {
                let value = sign * self.tracking.axis(axis.joystick, axis.coordinate);
                axis.raw = if value.abs() <= axis.dead { 0. } else { value };
                axis.value = axis.raw;
            }
        }
    }

    pub(super) fn axis_value(&self, name: &str, raw: bool) -> R<f32> {
        self.configured_axis_value(name, raw)
            .ok_or_else(|| absent(name))
    }

    pub(super) fn configured_axis_value(&self, name: &str, raw: bool) -> Option<f32> {
        self.axes
            .iter()
            .filter(|a| a.name == name)
            .map(|a| if raw { a.raw } else { a.value })
            .reduce(|a, b| if b.abs() > a.abs() { b } else { a })
    }

    pub(super) fn axis_button(&self, name: &str, edge: usize) -> R<bool> {
        self.configured_axis_button(name, edge)
            .ok_or_else(|| absent(name))
    }

    pub(super) fn configured_axis_button(&self, name: &str, edge: usize) -> Option<bool> {
        let keys = match edge {
            0 => &self.keys,
            1 => &self.keys_down,
            _ => &self.keys_up,
        };
        self.axes
            .iter()
            .filter(|a| a.name == name)
            .map(|a| a.positive.iter().flatten().any(|key| keys.contains(key)))
            .reduce(|a, b| a || b)
    }
    /// Host pointer coordinates use the canvas top-left. Unity uses the
    /// bottom-left, including when a cursor moves outside the game window.
    pub(crate) fn receive(&mut self, input: InputFrame, height: f32) {
        if let Some(held) = self.held_before_reset.take() {
            self.keys = held;
        }
        self.mouse = Vec2::new(input.pointer_x as f32, height - input.pointer_y as f32);
        self.mouse_delta = self
            .last_mouse
            .replace(self.mouse)
            .map_or(Vec2::ZERO, |last| self.mouse - last);
        self.keys_down.clear();
        self.keys_up.clear();
        for &(mask, code) in KEYS.iter() {
            let was_down = self.keys.contains(&code);
            let down = input.buttons_down & mask != 0;
            let pressed = !was_down && (down || input.buttons_pressed & mask != 0);
            if pressed {
                self.keys_down.insert(code);
            }
            if !down && (was_down || pressed) {
                self.keys_up.insert(code);
            }
            if down {
                self.keys.insert(code);
            } else if was_down {
                self.keys.remove(&code);
            }
        }
        for (index, code) in [323, 324, 325].into_iter().enumerate() {
            self.buttons[index] = self.keys.contains(&code);
            self.pressed[index] = self.keys_down.contains(&code);
            self.released[index] = self.keys_up.contains(&code);
        }
        self.scroll.y = i32::from(input.buttons_pressed & buttons::WHEEL_UP != 0) as f32
            - i32::from(input.buttons_pressed & buttons::WHEEL_DOWN != 0) as f32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fire_axis() -> Axis {
        Axis {
            name: "Fire".into(),
            positive: [Some(323), None],
            negative: [None, None],
            kind: 0,
            coordinate: 0,
            joystick: 0,
            dead: 0.,
            gravity: 1.,
            sensitivity: 1.,
            snap: false,
            invert: false,
            raw: 0.,
            value: 0.,
        }
    }

    #[test]
    fn reset_masks_one_frame_preserving_cursor_and_held_edges() {
        let mut state = InputState::default();
        state.axes.push(fire_axis());
        let frame = InputFrame {
            buttons_down: buttons::MOUSE_LEFT | buttons::ESCAPE,
            buttons_pressed: buttons::MOUSE_LEFT | buttons::ESCAPE | buttons::WHEEL_UP,
            pointer_x: 70,
            pointer_y: 10,
        };
        state.receive(frame, 720.);
        state.update_axes(0.25);
        assert_eq!(state.axis_value("Fire", false).unwrap(), 0.25);
        assert!(state.axis_button("Fire", 1).unwrap());
        state.reset_axes();
        state.reset_axes();
        state.inject_button(0, true);
        state.update_axes(1.);
        assert!(state.keys.is_empty() && state.keys_down.is_empty() && state.keys_up.is_empty());
        assert_eq!(state.scroll, Vec2::ZERO);
        assert_eq!(state.mouse, Vec2::new(70., 710.));
        for edge in 0..3 {
            assert!(!state.axis_button("Fire", edge).unwrap());
        }
        for raw in [false, true] {
            assert_eq!(state.axis_value("Fire", raw).unwrap(), 0.);
        }
        assert!(state.axis_value("Missing", true).is_err());
        state.receive(
            InputFrame {
                buttons_pressed: 0,
                ..frame
            },
            720.,
        );
        state.update_axes(0.125);
        assert_eq!(state.axis_value("Fire", false).unwrap(), 0.125);
        assert!(state.buttons[0] && state.keys_down.is_empty());
        state.reset_axes();
        state.receive(InputFrame::default(), 720.);
        assert!(state.released[0] && state.keys_up.contains(&27));
    }

    #[test]
    #[ignore = "set UNITY_FRAMEWORK_VERSION and UNITY_FRAMEWORK_DIR to original Unity Mono assemblies"]
    fn original_reset_input_axes() -> anyhow::Result<()> {
        use crysirror_dotnet::clr::{Runtime, Value};
        use std::{env, fs, path::PathBuf};
        const I: &str = "UnityEngine.Input";
        let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
        let version = env::var("UNITY_FRAMEWORK_VERSION")?;
        let mut vm = Runtime::with_game_config(Default::default());
        if matches!(version.as_str(), "3.0.0f5" | "3.1.0f4") {
            let corlib = vm.load_assembly(&fs::read(dir.join("mscorlib.dll"))?)?;
            vm.select_core_library_types(corlib, &[])?;
        }
        let mut input = None;
        for name in [
            "UnityEngine.dll",
            "UnityEngine.CoreModule.dll",
            "UnityEngine.InputModule.dll",
            "Unity.Scripting.dll",
            "UnityEngine.ManagedKernelModule.dll",
            "UnityEngine.ScriptingModule.dll",
            "UnityEngine.InputLegacyModule.dll",
        ] {
            let path = dir.join(name);
            if path.is_file() {
                let id = vm.load_assembly(&fs::read(path)?)?;
                if vm.find_method(id, I, "ResetInputAxes", 0).is_ok() {
                    input = Some(id);
                }
            }
        }
        let id = input.context("missing Input.ResetInputAxes")?;
        let e = crate::native::session::empty_engine(&version, [800, 450]);
        crate::native::bind::install(&mut vm, &e);
        e.input()?.axes.push(fire_axis());
        let held = InputFrame {
            buttons_down: buttons::MOUSE_LEFT,
            pointer_x: 64,
            pointer_y: 10,
            ..Default::default()
        };
        e.input()?.receive(held, 450.);
        e.input()?.update_axes(0.25);
        for (level, down, value) in [(1, 1, 0.25), (0, 0, 0.), (1, 0, 0.125)] {
            let mouse = vm.invoke_static(id, I, "get_mousePosition", &[])?.unwrap();
            assert_eq!(
                e.layouts.vec3(&mut vm, &mouse)?,
                glam::Vec3::new(64., 440., 0.)
            );
            let fire = Value::Object(vm.string("Fire")?);
            for (name, arg, want) in [
                ("GetAxis", fire.clone(), Value::F32(value)),
                ("GetAxisRaw", fire.clone(), Value::F32(level as f32)),
                ("GetButton", fire.clone(), Value::I32(level)),
                ("GetButtonDown", fire, Value::I32(down)),
                ("GetMouseButton", Value::I32(0), Value::I32(level)),
            ] {
                if version == "1.2.2" && name == "GetAxisRaw" {
                    assert!(vm.find_method(id, I, name, 1).is_err());
                    continue;
                }
                assert_eq!(vm.invoke_static(id, I, name, &[arg])?, Some(want), "{name}");
            }
            if down == 1 {
                assert_eq!(vm.invoke_static(id, I, "ResetInputAxes", &[])?, None);
            } else if level == 0 {
                e.input()?.receive(held, 450.);
                e.input()?.update_axes(0.125);
            }
        }
        Ok(())
    }

    #[test]
    fn host_edges_match_unity_keyboard_and_mouse_queries() {
        let mut state = InputState::default();
        let frame = InputFrame {
            buttons_down: buttons::MOUSE_LEFT | buttons::ESCAPE,
            buttons_pressed: buttons::MOUSE_LEFT | buttons::ESCAPE | buttons::WHEEL_DOWN,
            pointer_x: 70,
            pointer_y: 10,
        };
        state.receive(frame, 720.);
        assert_eq!(state.mouse, Vec2::new(70., 710.));
        assert_eq!(state.scroll.y, -1.);
        assert!(state.buttons[0] && state.pressed[0] && state.keys_down.contains(&27));
        state.receive(
            InputFrame {
                buttons_pressed: 0,
                ..frame
            },
            720.,
        );
        assert!(state.buttons[0] && !state.pressed[0] && state.keys.contains(&27));
        assert!(state.keys_down.is_empty());
        state.receive(InputFrame::default(), 720.);
        assert!(state.released[0] && state.keys_up.contains(&27));
        state.receive(
            InputFrame {
                buttons_pressed: buttons::MOUSE_RIGHT,
                ..Default::default()
            },
            720.,
        );
        assert!(state.pressed[1] && state.released[1] && !state.buttons[1]);
    }
}
