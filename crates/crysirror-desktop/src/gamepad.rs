// SPDX-License-Identifier: MPL-2.0
//! Route normalized device events into the desktop player's action map.
use anyhow::Result;
use crysirror_core::service::InputFrame;
use crysirror_engine::input_api::ActionMap;
use crysirror_gamepad::GamepadEvent;

pub struct Backend {
    source: Option<crysirror_gamepad::Backend>,
    navigation: ActionMap,
    pub ready: bool,
}

impl Backend {
    pub fn new() -> Result<Self> {
        Ok(Self {
            source: Some(crysirror_gamepad::Backend::start()?),
            navigation: ActionMap::default(),
            ready: false,
        })
    }

    pub fn poll(&mut self) -> Result<Vec<GamepadEvent>> {
        let Some(source) = &mut self.source else {
            return Ok(Vec::new());
        };
        let events = match source.poll() {
            Ok(None) => return Ok(Vec::new()),
            Ok(Some(events)) => {
                self.ready = true;
                events
            }
            Err(error) => {
                log::warn!("gamepad backend unavailable: {error:#}");
                self.source = None;
                self.ready = false;
                self.navigation
                    .controller_samples()
                    .into_iter()
                    .map(|pad| GamepadEvent::Disconnected { id: pad.id })
                    .collect()
            }
        };
        Ok(events)
    }
    pub fn devices(&self) -> &[crysirror_gamepad::DeviceInfo] {
        self.source.as_ref().map(|s| s.devices()).unwrap_or(&[])
    }
    pub fn apply(&mut self, events: &[GamepadEvent]) -> Result<()> {
        for event in events { self.navigation.inject_gamepad(*event)?; }
        Ok(())
    }
    /// Default south/confirm and D-pad routing for retained UI and native VMs.
    /// Gameplay analog/button actions use the events returned from poll instead.
    pub fn navigation_frame(&mut self, mut input: InputFrame) -> InputFrame {
        let (down, pressed) = self.navigation.navigation_buttons();
        input.buttons_down |= down;
        input.buttons_pressed |= pressed;
        input
    }
    pub fn controller_samples(&self) -> Vec<crysirror_core::service::ControllerInputSample> {
        self.navigation.controller_samples()
    }
    pub fn set_rumble(&self, levels: std::collections::BTreeMap<u32, [u16; 2]>) {
        if let Some(source) = &self.source {
            source.set_rumble(levels);
        }
    }

    pub fn reset_navigation(&mut self) {
        if let Some(source) = &mut self.source {
            source.reset_controls();
        }
        self.navigation.reset_devices();
    }
}
