// SPDX-License-Identifier: MPL-2.0
//! Full runtime session ownership and immutable host products.
#[path = "editbox.rs"]
mod editbox;
use super::{Config, backend};
use anyhow::{Context, Result, bail, ensure};
use backend::{
    host::SiglusHost,
    runtime::{
        input::{VmKey, VmMouseButton},
        native_ui::{NativeMessageBoxRequest, NativeUiBackend},
    },
};
use crysirror_core::{
    Error,
    service::{
        DesktopRequest, DesktopRequestJob, DesktopRequestState, DesktopResponse, EngineQuery,
        HostServices, InputFrame, buttons, extended_keys,
    },
    state::{ClientId, Color, Command, Rect, Sprite, Visual, VisualNode},
    vm::{VmAdapter, VmYield},
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, mpsc},
};
// Desktop virtual keys are unambiguous. The mobile character bridge also
// accepts lowercase ASCII, which overlaps Windows F1 through F11.
pub(super) const KEY_CODES: &[(u64, VmKey)] = &[
    (buttons::ENTER, VmKey::Enter),
    (buttons::SPACE, VmKey::Space),
    (buttons::LEFT, VmKey::ArrowLeft),
    (buttons::RIGHT, VmKey::ArrowRight),
    (buttons::UP, VmKey::ArrowUp),
    (buttons::DOWN, VmKey::ArrowDown),
    (buttons::TAB, VmKey::Tab),
    (buttons::SHIFT, VmKey::Shift),
    (buttons::CTRL, VmKey::Control),
    (buttons::ALT, VmKey::Alt),
    (buttons::ESCAPE, VmKey::Escape),
    (buttons::BACKSPACE, VmKey::Backspace),
    (buttons::HOME, VmKey::Home),
    (buttons::END, VmKey::End),
    (buttons::PAGE_UP, super::PAGEUP),
    (buttons::PAGE_DOWN, super::PAGEDOWN),
    (buttons::INSERT, super::INSERT),
    (buttons::DELETE, VmKey::Delete),
    (buttons::KEY_A, VmKey::Letter('A')),
    (buttons::KEY_B, VmKey::Letter('B')),
    (buttons::KEY_C, VmKey::Letter('C')),
    (buttons::KEY_D, VmKey::Letter('D')),
    (buttons::KEY_E, VmKey::Letter('E')),
    (buttons::KEY_F, VmKey::Letter('F')),
    (buttons::KEY_H, VmKey::Letter('H')),
    (buttons::KEY_I, VmKey::Letter('I')),
    (buttons::KEY_J, VmKey::Letter('J')),
    (buttons::KEY_L, VmKey::Letter('L')),
    (buttons::KEY_M, VmKey::Letter('M')),
    (buttons::KEY_N, VmKey::Letter('N')),
    (buttons::KEY_Q, VmKey::Letter('Q')),
    (buttons::KEY_R, VmKey::Letter('R')),
    (buttons::KEY_S, VmKey::Letter('S')),
    (buttons::KEY_T, VmKey::Letter('T')),
    (buttons::KEY_V, VmKey::Letter('V')),
    (buttons::KEY_W, VmKey::Letter('W')),
    (buttons::KEY_Z, VmKey::Letter('Z')),
    (buttons::KEY_0, VmKey::Digit(0)),
    (buttons::KEY_1, VmKey::Digit(1)),
    (buttons::KEY_2, VmKey::Digit(2)),
    (buttons::KEY_3, VmKey::Digit(3)),
    (buttons::KEY_4, VmKey::Digit(4)),
    (buttons::KEY_5, VmKey::Digit(5)),
    (buttons::KEY_6, VmKey::Digit(6)),
    (buttons::KEY_7, VmKey::Digit(7)),
    (buttons::KEY_8, VmKey::Digit(8)),
    (buttons::KEY_9, VmKey::Digit(9)),
    (buttons::F1, VmKey::F(1)),
    (buttons::F2, VmKey::F(2)),
    (buttons::F3, VmKey::F(3)),
    (buttons::F4, VmKey::F(4)),
    (buttons::F5, VmKey::F(5)),
    (buttons::F6, VmKey::F(6)),
    (buttons::F7, VmKey::F(7)),
    (buttons::F8, VmKey::F(8)),
    (buttons::F9, VmKey::F(9)),
    (buttons::F10, VmKey::F(10)),
    (buttons::F11, VmKey::F(11)),
    (buttons::F12, VmKey::F(12)),
];
pub(super) const EXTRA_KEYS: &[(u64, VmKey)] = &[
    (extended_keys::KEY_G, VmKey::Letter('G')),
    (extended_keys::KEY_K, VmKey::Letter('K')),
    (extended_keys::KEY_O, VmKey::Letter('O')),
    (extended_keys::KEY_P, VmKey::Letter('P')),
    (extended_keys::KEY_U, VmKey::Letter('U')),
    (extended_keys::KEY_X, VmKey::Letter('X')),
    (extended_keys::KEY_Y, VmKey::Letter('Y')),
    (extended_keys::PLUS, super::PLUS),
    (extended_keys::MINUS, super::MINUS),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Sample {
    pad: u32,
    frame: InputFrame,
    extended: u64,
}

// Siglus exposes one 32-bit JOYPAD array. Fold simultaneous holds before
// deriving edges so a second controller cannot release the first one's key.
fn controller_mask(pads: &[crysirror_core::service::ControllerInputSample]) -> u32 {
    use crysirror_core::service::{ControllerAxis as Axis, ControllerButton as Button};
    let mut mask = 0;
    for pad in pads {
        for (key, bit) in [
            (Button::South, 0),
            (Button::East, 1),
            (Button::West, 2),
            (Button::North, 3),
            (Button::LeftStick, 4),
            (Button::RightStick, 5),
            (Button::LeftShoulder, 6),
            (Button::RightShoulder, 7),
            (Button::LeftTrigger, 8),
            (Button::RightTrigger, 9),
            (Button::Start, 10),
            (Button::Select, 11),
            (Button::DpadLeft, 12),
            (Button::DpadUp, 13),
            (Button::DpadRight, 14),
            (Button::DpadDown, 15),
            (Button::Guide, 24),
        ] {
            if pad.buttons[key as usize] >= 0.5 {
                mask |= 1 << bit;
            }
        }
        for (axis, negative, positive) in [
            (Axis::LeftX, 16, 18),
            (Axis::LeftY, 19, 17),
            (Axis::RightX, 20, 22),
            (Axis::RightY, 23, 21),
            (Axis::DpadX, 12, 14),
            (Axis::DpadY, 15, 13),
        ] {
            let value = pad.axes[axis as usize];
            if value.abs() >= 0.5 {
                mask |= 1 << if value < 0.0 { negative } else { positive };
            }
        }
    }
    mask
}

const FRAME: u32 = 0x5100_0000;
const DIALOG: u32 = FRAME + 1;
pub(in crate::adapter) fn create(client: ClientId, config: Config) -> Result<Box<dyn VmAdapter>> {
    Ok(Box::new(IntegratedVm::new(client, config)?))
}
enum Control {
    Tick {
        now: u64,
        inputs: Vec<Sample>,
        text: Option<editbox::Update>,
        focused: bool,
        cancel_input: bool,
    },
    Dialog {
        request: u64,
        value: i64,
    },
    Stop,
}
struct Product {
    copy: Option<String>,
    cursor: Option<(i32, i32)>,
    editbox: Option<editbox::Target>,
    frame: Option<backend::assets::RgbaImage>,
    pcm: Vec<[f32; 2]>,
    requests: Vec<NativeMessageBoxRequest>,
    halted: bool,
    diagnostic: String,
}
enum Output {
    Ready([u32; 2]),
    Frame(Product),
    Failed(String),
}
struct Ui(Arc<Mutex<VecDeque<NativeMessageBoxRequest>>>);
impl NativeUiBackend for Ui {
    fn show_system_messagebox(&self, request: NativeMessageBoxRequest) {
        let mut queue = self.0.lock().expect("Siglus host UI queue poisoned");
        assert!(queue.len() < 16, "Siglus host UI queue budget");
        queue.push_back(request);
    }
}
// Keep this last in Worker. Disconnect both bounded queues and the bootstrap
// channel before waiting for the VM to finish its exit save.
struct SessionExit(Option<std::thread::JoinHandle<()>>);
impl Drop for SessionExit {
    fn drop(&mut self) {
        if let Some(thread) = self.0.take() {
            let _ = thread.join();
        }
    }
}

struct Worker {
    storage: Option<mpsc::SyncSender<Arc<dyn crysirror_core::service::ClientStorage>>>,
    commands: mpsc::SyncSender<Control>,
    output: mpsc::Receiver<Output>,
    _session: SessionExit,
}
impl Worker {
    fn new(config: Config) -> Result<Self> {
        let (storage, storage_rx) =
            mpsc::sync_channel::<Arc<dyn crysirror_core::service::ClientStorage>>(1);
        let (commands, incoming) = mpsc::sync_channel(2);
        let (outgoing, output) = mpsc::sync_channel(2);
        let thread = std::thread::Builder::new()
            .name("crysirror-siglus-session".into())
            .spawn(move || {
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<()> {
                        let storage = storage_rx
                            .recv()
                            .context("resource capability disconnected")?;
                        let (mut session, mut output, [w, h]) = super::open(&config, storage)?;
                        let ui = Arc::new(Mutex::new(VecDeque::new()));
                        session.install_host_ui(Arc::new(Ui(ui.clone())));
                        outgoing
                            .send(Output::Ready([w, h]))
                            .map_err(|_| anyhow::anyhow!("Siglus owner disconnected"))?;
                        let mut previous_extended = 0;
                        let mut previous_pad = 0;
                        let (mut previous, mut pointer, mut last_time) = (0u64, None, None);
                        let mut global = Some(session.persist_global_if_changed(None));
                        while let Ok(control) = incoming.recv() {
                            match control {
                                Control::Stop => break,
                                Control::Dialog { request, value } => {
                                    session.submit_native_messagebox_result(request, value)
                                }
                                Control::Tick {
                                    now,
                                    inputs,
                                    text,
                                    focused,
                                    cancel_input,
                                } => {
                                    if cancel_input {
                                        previous = 0;
                                        previous_extended = 0;
                                        previous_pad = 0;
                                        pointer = None;
                                        super::cancel(&mut session);
                                    }
                                    super::focus(&mut session, focused);
                                    if let Some(update) = text {
                                        update.apply(&mut session);
                                    }
                                    let mut copy = None;
                                    for Sample {
                                        frame: input,
                                        extended,
                                        pad,
                                    } in inputs
                                    {
                                        let down = input.buttons_down as u64;
                                        let pressed =
                                            input.buttons_pressed as u64 | (down & !previous);
                                        let released = previous & !down;
                                        for &(bit, key) in KEY_CODES {
                                            if pressed & bit != 0 {
                                                session.key_down(key);
                                            }
                                            if released & bit != 0 {
                                                session.key_up(key);
                                            }
                                        }
                                        let changed = extended ^ previous_extended;
                                        for &(bit, key) in EXTRA_KEYS {
                                            if changed & bit != 0 {
                                                if extended & bit != 0 {
                                                    session.key_down(key);
                                                } else {
                                                    session.key_up(key);
                                                }
                                            }
                                        }
                                        previous_extended = extended;
                                        let mut edges = pad ^ previous_pad;
                                        while edges != 0 {
                                            let button = edges.trailing_zeros();
                                            session.controller_button(
                                                button as usize,
                                                pad & (1 << button) != 0,
                                                false,
                                            );
                                            edges &= edges - 1;
                                        }
                                        previous_pad = pad;
                                        if pointer != Some([input.pointer_x, input.pointer_y]) {
                                            session.mouse_move(
                                                input.pointer_x as f64,
                                                input.pointer_y as f64,
                                            );
                                            pointer = Some([input.pointer_x, input.pointer_y]);
                                        }
                                        if focused && changed & extended & extended_keys::KEY_P != 0
                                        {
                                            if let Some(text) = super::copy_message(&mut session) {
                                                copy = Some(text);
                                            }
                                        }
                                        for (bit, button) in [
                                            (buttons::MOUSE_LEFT, VmMouseButton::Left),
                                            (buttons::MOUSE_RIGHT, VmMouseButton::Right),
                                            (buttons::MOUSE_MIDDLE, VmMouseButton::Middle),
                                        ] {
                                            if pressed & bit != 0 {
                                                session.mouse_down(button);
                                            }
                                            if released & bit != 0 {
                                                session.mouse_up(button);
                                            }
                                        }
                                        if pressed & buttons::WHEEL_UP != 0 {
                                            session.mouse_wheel(120);
                                        }
                                        if pressed & buttons::WHEEL_DOWN != 0 {
                                            session.mouse_wheel(-120);
                                        }
                                        // A press/release within one host sample still needs
                                        // a native release on the next sample.
                                        previous = down | pressed;
                                    }
                                    let dt = last_time
                                        .map(|last: u64| now.saturating_sub(last))
                                        .unwrap_or(0)
                                        .min(1000);
                                    last_time = Some(now);
                                    let halted = session.step(dt as u32)?;
                                    global = Some(session.persist_global_if_changed(global));
                                    let (frame, pcm) =
                                        output.collect(&mut session, dt as usize * 48)?;
                                    let requests = ui
                                        .lock()
                                        .map_err(|_| anyhow::anyhow!("Siglus UI queue poisoned"))?
                                        .drain(..)
                                        .collect();
                                    if outgoing
                                        .send(Output::Frame(Product {
                                            copy,
                                            cursor: super::cursor(&mut session),
                                            editbox: editbox::Target::current(&mut session),
                                            frame,
                                            pcm,
                                            requests,
                                            halted,
                                            diagnostic: super::diagnostics(&mut session),
                                        }))
                                        .is_err()
                                    {
                                        break;
                                    }
                                }
                            }
                        }
                        super::finish(&mut session)
                    }));
                let error = match result {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(format!("{e:#}")),
                    Err(_) => Some("Siglus session panicked".into()),
                };
                if let Some(error) = error {
                    if let Err(mpsc::SendError(Output::Failed(error))) =
                        outgoing.send(Output::Failed(error))
                    {
                        log::error!("Siglus session shutdown: {error}");
                    }
                }
            })?;
        Ok(Self {
            storage: Some(storage),
            commands,
            output,
            _session: SessionExit(Some(thread)),
        })
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.commands.try_send(Control::Stop);
    }
}
#[derive(Default)]
struct PendingInput {
    frames: Vec<Sample>,
    last: Option<(u64, Sample)>,
    cancel_input: bool,
    held: u64,
    held_extended: u64,
    held_pad: u32,
}

impl PendingInput {
    fn take_tick(&mut self, now: u64, focused: bool, text: Option<editbox::Update>) -> Control {
        Control::Tick {
            now,
            inputs: std::mem::take(&mut self.frames),
            text,
            focused,
            cancel_input: std::mem::take(&mut self.cancel_input),
        }
    }

    fn sample(
        &mut self,
        now: u64,
        mut input: InputFrame,
        extended: u64,
        pad: u32,
        focused: bool,
        modal: bool,
    ) -> Result<()> {
        if !focused || modal {
            // An entire deactivate/reactivate pair may occur while a render
            // is outstanding. Keep cancellation until the next worker tick.
            if let Some((_, previous)) = self.last.take() {
                self.cancel_input = true;
                self.held |= previous.frame.buttons_down;
            }
            self.held |= input.buttons_down;
            // The shared UI may have masked all supplemental keys. Their
            // source only supplies held bits, so re-arm each after release.
            self.held_extended = u64::MAX;
            self.held_pad = u32::MAX;
            self.frames.clear();
            return Ok(());
        }
        // A held dialog key or an old press across focus loss must not
        // become a new decision. A fresh explicit press is independent.
        self.held &= input.buttons_down & !input.buttons_pressed;
        input.buttons_down &= !self.held;
        self.held_extended &= extended;
        self.held_pad &= pad;
        let input = Sample {
            pad: pad & !self.held_pad,
            frame: input,
            extended: extended & !self.held_extended,
        };
        let sample = (now, input);
        if self.last != Some(sample) {
            self.last = Some(sample);
            if input.frame.buttons_pressed != 0 || self.frames.last() != Some(&input) {
                ensure!(self.frames.len() < 4096, "Siglus pending input budget");
                self.frames.push(input);
            }
        }
        Ok(())
    }
}

/// Serialize OS writes so a slow request cannot overwrite a later copy.
/// Repeated presses while a job runs keep only the most recent message.
#[derive(Default)]
struct MessageCopy {
    job: Option<Box<dyn DesktopRequestJob>>,
    queued: Option<String>,
}

impl MessageCopy {
    fn poll(&mut self, host: &mut dyn HostServices, client: ClientId) {
        if let Some(job) = self.job.as_mut() {
            match job.poll() {
                Ok(DesktopRequestState::Pending) => return,
                Ok(DesktopRequestState::Ready(DesktopResponse::ClipboardWritten)) => {}
                Ok(_) => log::warn!("Unexpected Siglus clipboard response"),
                Err(error) => log::warn!("Siglus message copy failed: {error}"),
            }
            self.job = None;
        }
        if let Some(text) = self.queued.take() {
            match host.begin_desktop_request(client, DesktopRequest::ClipboardWrite { text }) {
                Ok(job) => self.job = Some(job),
                Err(error) => log::warn!("Siglus message copy unavailable: {error}"),
            }
        }
    }
}

struct IntegratedVm {
    copy: MessageCopy,
    client: ClientId,
    worker: Worker,
    ready: bool,
    pending: bool,
    halted: bool,
    size: [u32; 2],
    input: PendingInput,
    editbox: Option<editbox::Target>,
    text_session: Option<editbox::Session>,
    diagnostic: String,
    dialog: Option<NativeMessageBoxRequest>,
    requests: VecDeque<NativeMessageBoxRequest>,
    font: String,
}
impl IntegratedVm {
    fn new(client: ClientId, config: Config) -> Result<Self> {
        let font = config.font.clone().unwrap_or_else(|| "default".into());
        Ok(Self {
            client,
            worker: Worker::new(config)?,
            copy: MessageCopy::default(),
            ready: false,
            pending: false,
            halted: false,
            size: [1, 1],
            input: PendingInput::default(),
            editbox: None,
            text_session: None,
            diagnostic: String::new(),
            dialog: None,
            requests: VecDeque::new(),
            font,
        })
    }
    fn submit(&self, host: &mut dyn HostServices, value: Value) -> Result<()> {
        host.submit_engine(self.client, 1, &serde_json::to_vec(&value)?)?;
        Ok(())
    }
    fn poll(&mut self, host: &mut dyn HostServices) -> Result<()> {
        loop {
            match self.worker.output.try_recv() {
                Ok(Output::Ready(size)) => {
                    self.ready = true;
                    self.size = size;
                }
                Ok(Output::Failed(error)) => bail!("{error}"),
                Ok(Output::Frame(product)) => {
                    self.pending = false;
                    if let Some((x, y)) = product.cursor
                        && host.window_focused(self.client)?.unwrap_or(true)
                        && matches!(
                            host.ui_input_owned(self.client),
                            Ok(false) | Err(Error::Unsupported(_))
                        )
                    {
                        match host.warp_pointer(self.client, x, y) {
                            Ok(()) | Err(Error::Unsupported(_)) => {}
                            Err(error) => log::warn!("Siglus cursor move failed: {error}"),
                        }
                    }
                    if product.copy.is_some() {
                        self.copy.queued = product.copy;
                    }
                    self.halted = product.halted;
                    self.editbox = product.editbox;
                    self.diagnostic = product.diagnostic;
                    self.requests.extend(product.requests);
                    if let Some(frame) = product.frame {
                        self.size = [frame.width, frame.height];
                        let asset = host.present_surface(
                            self.client,
                            FRAME,
                            frame.width,
                            frame.height,
                            &frame.rgba,
                        )?;
                        host.submit(
                            self.client,
                            &[Command::PutVisual {
                                id: FRAME,
                                node: VisualNode {
                                    z: 0,
                                    visual: Visual::Sprite(Sprite {
                                        asset,
                                        bounds: Rect {
                                            x: 0,
                                            y: 0,
                                            width: frame.width,
                                            height: frame.height,
                                        },
                                        tint: Color([255; 4]),
                                    }),
                                },
                            }],
                        )?;
                    }
                    if !product.pcm.is_empty() {
                        host.submit_pcm(self.client, 48000, &product.pcm)?;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) if self.halted => break,
                Err(_) => bail!("Siglus session disconnected"),
            }
        }
        Ok(())
    }
    fn ui(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if let Some(dialog) = self.dialog.as_ref() {
            // Modal widgets own the raw InputFrame. Consume only this
            // dialog's retained edges, including a press and a release
            // delivered between two script worker completions.
            let events: Vec<Value> = serde_json::from_slice(
                &host.query_engine(self.client, EngineQuery::UiSubtreeEvents(DIALOG))?,
            )?;
            let mut choice = None;
            let mut cancel = false;
            for event in events {
                match event["kind"].as_str() {
                    Some("activate") => {
                        choice = event["widget"]["id"]
                            .as_u64()
                            .and_then(|id| id.checked_sub(u64::from(DIALOG + 10)))
                            .and_then(|index| dialog.buttons.get(index as usize));
                    }
                    Some("escape") => {
                        self.input.held |= buttons::ESCAPE;
                        cancel = true;
                    }
                    Some("right_click") => {
                        self.input.held |= buttons::MOUSE_RIGHT;
                        cancel = true;
                    }
                    Some("enter") => self.input.held |= buttons::ENTER,
                    Some("space") => self.input.held |= buttons::SPACE,
                    _ => {}
                }
            }
            // As in SystemMessageBoxModalState::cancel_value, cancellation
            // selects the last button, including a single-button notice.
            if let Some(button) = if cancel {
                dialog.buttons.last()
            } else {
                choice
            } {
                self.worker
                    .commands
                    .try_send(Control::Dialog {
                        request: dialog.request_id,
                        value: button.value,
                    })
                    .context("Siglus dialog reply")?;
                self.submit(host, json!({"ui":[{"op":"remove","id":DIALOG}]}))?;
                self.dialog = None;
            }
        }
        if self.dialog.is_none() {
            if let Some(request) = self.requests.pop_front() {
                ensure!(
                    (1..=16).contains(&request.buttons.len()),
                    "Siglus dialog button count"
                );
                // Use original canvas coordinates for both paint and input.
                // Shrink the panel and button row on low-resolution canvases.
                let [width, height] = self.size;
                let w = (width - 2 * (width / 32).min(24)).min(800);
                let h = (height - 2 * (height / 12).min(32)).min(320);
                let x = (width - w) / 2;
                let y = ((height - h) / 2).min(32);
                let inset = (w / 24).min(16);
                let inner = w - 2 * inset;
                let count = request.buttons.len() as u32;
                let gap = (inner / (3 * count)).min(8);
                let button_width = ((inner - gap * (count - 1)) / count).min(112);
                let button_height = (h / 5).min(40);
                let button_y = h - button_height - (h / 12).min(20);
                let title_y = (h / 16).min(12);
                let body_y = (h / 5).min(64);
                let body_height = (button_y - body_y).saturating_sub(title_y).min(160);
                let text_size = (button_width / 5).clamp(8, 18);
                let mut ui = vec![
                    json!({"op":"put","widget":{"id":DIALOG,"rect":[0,0,self.size[0],self.size[1]],"modal":true,"color":[0,0,0,160],"z":2147479000,
                    "keyboard_focusable":false,"key_event_scope":true,"key_events":[
                        {"buttons":buttons::ESCAPE,"event":"escape"},
                        {"buttons":buttons::MOUSE_RIGHT,"event":"right_click"},
                        {"buttons":buttons::ENTER,"event":"enter"},
                        {"buttons":buttons::SPACE,"event":"space"}
                    ]}}),
                    json!({"op":"put","widget":{"id":DIALOG+1,"parent":DIALOG,"rect":[x,y,w,h],"color":[36,36,44,255],"keyboard_focusable":false}}),
                    json!({"op":"put","widget":{"id":DIALOG+2,"parent":DIALOG+1,"kind":"label","rect":[inset,title_y,inner,(body_y-title_y).min(48)],"font":self.font,"text":request.title}}),
                    json!({"op":"put","widget":{"id":DIALOG+3,"parent":DIALOG+1,"kind":"label","rect":[inset,body_y,inner,body_height],"font":self.font,"text":request.message}}),
                ];
                for (i, button) in request.buttons.iter().enumerate() {
                    let button_x = inset + i as u32 * (button_width + gap);
                    ui.push(json!({"op":"put","widget":{
                        "id":DIALOG+10+i as u32,"parent":DIALOG+1,"kind":"button",
                        "rect":[button_x,button_y,button_width,button_height],
                        "font":self.font,"text":button.label,"text_size":text_size
                    }}));
                }
                self.submit(host, json!({"ui":ui}))?;
                self.dialog = Some(request);
            }
        }
        Ok(())
    }
}
impl VmAdapter for IntegratedVm {
    fn engine_id(&self) -> &'static str {
        "siglus"
    }
    fn snapshot_schema(&self) -> u32 {
        1
    }
    fn preparation_pending(&self) -> bool {
        !self.ready
    }
    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        _budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        let mut run = || -> Result<VmYield> {
            if let Some(sender) = self.worker.storage.take() {
                sender
                    .try_send(host.storage(self.client)?)
                    .map_err(|_| anyhow::anyhow!("resource capability delivery failed"))?;
            }
            let was_ready = self.ready;
            self.poll(host)?;
            self.copy.poll(host, self.client);
            let was_modal = self.dialog.is_some();
            self.ui(host)?;
            let focused = host.window_focused(self.client)?.unwrap_or(true);
            let modal = was_modal
                || self.dialog.is_some()
                || match host.ui_input_owned(self.client) {
                    Ok(owned) => owned,
                    Err(Error::Unsupported(_)) => false,
                    Err(error) => return Err(error.into()),
                };
            let (input, extended, pad) = match host.input_sources(self.client) {
                Ok(observation) => {
                    let sources = observation.sources;
                    // Take physical keys before generic gamepad navigation was
                    // merged. Otherwise a remapped controller also sends Enter.
                    let frame = if sources.controller_backend {
                        sources.keyboard_pointer
                    } else {
                        input
                    };
                    (
                        frame,
                        sources.extended_keys,
                        controller_mask(&sources.controllers),
                    )
                }
                Err(Error::Unsupported(_)) => (input, 0, 0),
                Err(error) => return Err(error.into()),
            };
            self.input
                .sample(host.now_ms(), input, extended, pad, focused, modal)?;
            let admit = self.ready && was_ready && !self.pending;
            // Retire capture immediately on blur, even with a frame in flight.
            // Only drain text when the worker can consume it on this tick.
            let text = if self.halted || !focused || modal || self.input.cancel_input {
                editbox::Session::sync(&mut self.text_session, host, self.client, None)?
            } else if admit {
                editbox::Session::sync(&mut self.text_session, host, self.client, self.editbox)?
            } else {
                None
            };
            if self.halted {
                return Ok(VmYield::Halted);
            }
            if admit {
                self.worker
                    .commands
                    .try_send(self.input.take_tick(host.now_ms(), focused, text))
                    .context("Siglus frame admission")?;
                self.pending = true;
            }
            Ok(VmYield::WaitUntil(host.now_ms().saturating_add(1)))
        };
        run().map_err(|e| Error::Io(format!("Siglus integrated: {e:#}")))
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported(
            "Siglus integrated snapshots; use native saves",
        ))
    }
    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported(
            "Siglus integrated snapshots; use native saves",
        ))
    }
    fn diagnostics(&self) -> Vec<u8> {
        serde_json::to_vec(&json!({"runtime":"siglus-integrated","backend":super::NAME,"ready":self.ready,"worker_pending":self.pending,"native":self.diagnostic})).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controller_input_combines_holds_and_rearms_after_focus_loss() -> Result<()> {
        use crysirror_core::service::{ControllerAxis, ControllerButton, ControllerInputSample};
        let mut first = ControllerInputSample::default();
        first.buttons[ControllerButton::South as usize] = 1.0;
        first.axes[ControllerAxis::LeftY as usize] = -0.8;
        let mut second = ControllerInputSample::default();
        second.buttons[ControllerButton::South as usize] = 1.0;
        second.buttons[ControllerButton::DpadUp as usize] = 1.0;
        let pad = controller_mask(&[first, second.clone()]);
        assert_eq!(pad, 1 | (1 << 13) | (1 << 19));
        let held = controller_mask(&[second]);
        assert_eq!(held, 1 | (1 << 13));
        let mut queue = PendingInput::default();
        for (time, buttons, focused) in [
            (0, pad, true),
            (1, pad, false),
            (2, held, true),
            (3, 0, true),
            (4, held, true),
        ] {
            queue.sample(time, InputFrame::default(), 0, buttons, focused, false)?;
        }
        assert!(queue.cancel_input);
        assert_eq!(
            queue.frames.iter().map(|v| v.pad).collect::<Vec<_>>(),
            [0, held]
        );
        Ok(())
    }

    #[test]
    fn supplemental_keys_keep_short_presses_and_cancel_held_decisions() -> Result<()> {
        let mut queue = PendingInput::default();
        let x = extended_keys::KEY_X;
        for (i, (extra, focused)) in [
            (x, true),
            (0, false),
            (x, true),
            (0, true),
            (x, true),
            (0, true),
        ]
        .into_iter()
        .enumerate()
        {
            queue.sample(i as u64, InputFrame::default(), extra, 0, focused, false)?;
        }
        let Control::Tick {
            inputs,
            cancel_input,
            ..
        } = queue.take_tick(6, true, None)
        else {
            unreachable!()
        };
        assert!(cancel_input);
        assert_eq!(
            inputs.iter().map(|f| f.extended).collect::<Vec<_>>(),
            [0, x, 0]
        );
        Ok(())
    }

    #[test]
    fn intervening_focus_loss_or_modal_discards_pending_edges_once() -> Result<()> {
        for (focused, modal) in [(false, false), (true, true)] {
            let mut queue = PendingInput::default();
            let press = InputFrame {
                buttons_pressed: buttons::ENTER,
                buttons_down: buttons::ENTER,
                pointer_x: 74,
                ..InputFrame::default()
            };
            let held = InputFrame {
                buttons_pressed: 0,
                ..press
            };
            let idle = InputFrame {
                buttons_down: 0,
                ..held
            };
            queue.sample(1, press, 0, 0, true, false)?;
            queue.sample(2, idle, 0, 0, focused, modal)?;
            queue.sample(3, held, 0, 0, true, false)?;
            let Control::Tick {
                inputs,
                cancel_input,
                ..
            } = queue.take_tick(3, true, None)
            else {
                unreachable!()
            };
            assert!(cancel_input);
            assert_eq!(
                inputs,
                [Sample {
                    frame: idle,
                    extended: 0,
                    pad: 0,
                }]
            );
            queue.sample(4, held, 0, 0, true, false)?;
            queue.sample(5, press, 0, 0, true, false)?;
            queue.sample(5, press, 0, 0, true, false)?;
            queue.sample(6, idle, 0, 0, true, false)?;
            let Control::Tick {
                inputs,
                cancel_input,
                ..
            } = queue.take_tick(6, true, None)
            else {
                unreachable!()
            };
            assert!(!cancel_input);
            assert_eq!(
                inputs,
                [idle, press, idle].map(|frame| Sample {
                    frame,
                    extended: 0,
                    pad: 0
                })
            );
        }
        Ok(())
    }
}
