// SPDX-License-Identifier: MPL-2.0
//! Ordered commands for an embedded SWF. All AVM values and the display tree
//! stay on the worker. Only value copies and one reply port cross the boundary.
use super::*;
pub use ruffle_core::external::Value as MovieValue;
use ruffle_core::{
    Player, StageAlign, StageScaleMode,
    context::{ActionType, UpdateContext},
    tag_utils::SwfSlice,
};

#[derive(Clone, Debug)]
pub struct MovieSettings {
    pub autoplay: bool,
    pub flash_vars: String,
    pub background: Option<u32>,
    pub quality: String,
    pub scale: u8,
    pub align: u8,
    pub menu: bool,
}
impl Default for MovieSettings {
    fn default() -> Self {
        Self {
            autoplay: true,
            flash_vars: String::new(),
            background: None,
            quality: "high".into(),
            scale: 0,
            align: 0,
            menu: true,
        }
    }
}
impl MovieSettings {
    pub(super) fn apply(&self, p: &mut Player) -> Result<()> {
        p.set_quality(
            self.quality
                .parse()
                .map_err(|_| anyhow::anyhow!("unknown Flash quality"))?,
        );
        p.set_scale_mode(match self.scale {
            0 => StageScaleMode::ShowAll,
            1 => StageScaleMode::NoBorder,
            2 => StageScaleMode::ExactFit,
            3 => StageScaleMode::NoScale,
            _ => bail!("unknown Flash scaling mode"),
        });
        p.set_show_menu(self.menu);
        let mut align = StageAlign::empty();
        for (mask, flag) in [
            (1, StageAlign::LEFT),
            (2, StageAlign::RIGHT),
            (4, StageAlign::TOP),
            (8, StageAlign::BOTTOM),
        ] {
            if self.align & mask != 0 {
                align |= flag;
            }
        }
        p.mutate_with_update_context(|c| c.stage.set_align(c, align));
        if let Some(v) = self.background {
            p.set_background_color(Some(ruffle_core::Color {
                r: (v >> 16) as u8,
                g: (v >> 8) as u8,
                b: v as u8,
                a: 255,
            }));
        }
        Ok(())
    }
}

pub enum MovieCommand {
    MouseInside(bool),
    Wheel {
        x: i32,
        y: i32,
        lines: f64,
    },
    Call(String, Vec<MovieValue>),
    GetVariable(String),
    SetVariable(String, String),
    Property {
        target: String,
        index: u8,
        set: Option<MovieValue>,
    },
    Frame {
        target: String,
        frame: u16,
        call: bool,
    },
    Label {
        target: String,
        label: String,
        call: bool,
    },
    Playing {
        target: String,
        play: bool,
    },
    CurrentLabel,
    TargetLabel(String),
    /// A nonzero AVM1 level. None unloads that level.
    LoadLevel {
        level: i32,
        path: Option<VfsPath>,
    },
    Version,
}

impl InlineSwf {
    /// Coalesce presentation changes until the next rendered frame. No AVM
    /// return value is associated with native property assignments.
    pub fn configure(&mut self, settings: MovieSettings) {
        self.settings = Some(settings);
    }
    pub fn start_controlled(
        storage: Arc<dyn ClientStorage>,
        path: VfsPath,
        settings: MovieSettings,
    ) -> Result<Self> {
        let autoplay = settings.autoplay;
        Self::spawn_inline(storage, path, PlaybackScope::Controlled(settings), autoplay)
    }
    /// Enqueue one request behind any previously submitted frame.
    pub fn command(&mut self, cmd: MovieCommand) -> Result<()> {
        ensure!(self.response.is_none(), "Flash command already pending");
        let (tx, rx) = mpsc::sync_channel(1);
        // A script can query Key.isDown before the next frame is submitted.
        // Deliver prior input before the command on the same player thread.
        let request = Request::Control(cmd, std::mem::take(&mut self.events), tx);
        if let Err(mpsc::TrySendError::Full(req) | mpsc::TrySendError::Disconnected(req)) =
            self.worker.requests.try_send(request)
        {
            if let Request::Control(_, events, _) = req {
                self.events = events;
            }
            return Err(anyhow::anyhow!("Flash worker unavailable"));
        }
        self.response = Some(rx);
        Ok(())
    }
    pub fn poll_command(&mut self) -> Result<Option<MovieValue>> {
        let Some(rx) = &self.response else {
            return Ok(None);
        };
        let result = match rx.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => return Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("Flash worker disconnected"))
            }
        };
        self.response = None;
        result.map(Some)
    }
}

// Expose movie callbacks to this client only. No external host or browser calls.
pub(super) struct LocalInterface;
impl ruffle_core::external::ExternalInterfaceProvider for LocalInterface {
    fn call_method(&self, _: &mut UpdateContext<'_>, _: &str, _: &[MovieValue]) -> MovieValue {
        MovieValue::Undefined
    }
    fn on_callback_available(&self, _: &str) {}
    fn get_id(&self) -> Option<String> {
        None
    }
}

// GetVariable and GetProperty are AVM1 string queries. The worker's trace sink
// carries their result only during the synchronous action run, never across ticks.
thread_local! { static QUERY:std::cell::RefCell<Option<Option<String>>>=const{std::cell::RefCell::new(None)}; }
pub(super) fn capture(message: &str) -> bool {
    QUERY.with_borrow_mut(|slot| {
        if let Some(result) = slot {
            *result = (message.len() <= 1 << 20).then(|| message.to_owned());
            true
        } else {
            false
        }
    })
}
struct Query;
impl Drop for Query {
    fn drop(&mut self) {
        QUERY.set(None);
    }
}

fn avm1_actions(cmd: &MovieCommand, version: u8) -> Result<(SwfSlice, bool)> {
    use MovieCommand::*;
    use ruffle_core::swf::{
        SwfStr,
        avm1::{
            types::{Action as A, GotoFrame, GotoLabel, Push, SetTarget, Value as V},
            write::Writer,
        },
    };
    let mut code = vec![];
    let mut writer = Writer::new(&mut code, version);
    fn text(s: &str) -> Result<&SwfStr> {
        ensure!(s.len() <= 30000 && !s.contains('\0'), "invalid AVM1 string");
        Ok(SwfStr::from_utf8_str(s))
    }
    let mut query = false;
    let string = |s| Ok::<_, anyhow::Error>(V::Str(text(s)?));
    match cmd {
        GetVariable(name) => {
            writer.write_action(&A::Push(Push {
                values: vec![string(name)?],
            }))?;
            writer.write_action(&A::GetVariable)?;
            query = true;
        }
        SetVariable(name, value) => {
            writer.write_action(&A::Push(Push {
                values: vec![string(name)?, string(value)?],
            }))?;
            writer.write_action(&A::SetVariable)?;
        }
        Property { target, index, set } => {
            ensure!(*index <= 21, "invalid movie property");
            let mut values = vec![string(target)?, V::Int((*index).into())];
            match set {
                Some(MovieValue::String(s)) => values.push(string(s)?),
                Some(MovieValue::Number(n)) => values.push(V::Double(*n)),
                None => query = true,
                _ => bail!("expected a number or string"),
            }
            writer.write_action(&A::Push(Push { values }))?;
            writer.write_action(if query {
                &A::GetProperty
            } else {
                &A::SetProperty
            })?;
        }
        Frame { target, .. } | Label { target, .. } | Playing { target, .. } => {
            writer.write_action(&A::SetTarget(SetTarget {
                target: text(target)?,
            }))?;
            match cmd {
                Playing { play, .. } => {
                    writer.write_action(if *play { &A::Play } else { &A::Stop })?
                }
                Frame {
                    frame, call: false, ..
                } => writer.write_action(&A::GotoFrame(GotoFrame { frame: *frame }))?,
                Label {
                    label, call: false, ..
                } => writer.write_action(&A::GotoLabel(GotoLabel {
                    label: text(label)?,
                }))?,
                _ => {
                    let arg = if let Label { label, .. } = cmd {
                        string(label)?
                    } else if let Frame { frame, .. } = cmd {
                        V::Int(i32::from(*frame) + 1)
                    } else {
                        unreachable!()
                    };
                    writer.write_action(&A::Push(Push { values: vec![arg] }))?;
                    writer.write_action(&A::Call)?;
                }
            }
        }
        _ => bail!("not an AVM1 command"),
    }
    if query {
        writer.write_action(&A::Trace)?;
    }
    writer.write_action(&A::End)?;
    Ok((
        Arc::new(SwfMovie::fake_with_compressed_data(version, None, code)).into(),
        query,
    ))
}

fn action(version: u8, actions: &[ruffle_core::swf::avm1::types::Action<'_>]) -> Result<SwfSlice> {
    use ruffle_core::swf::avm1::{types::Action, write::Writer};
    let mut code = vec![];
    let mut writer = Writer::new(&mut code, version);
    for op in actions {
        writer.write_action(op)?;
    }
    writer.write_action(&Action::End)?;
    Ok(Arc::new(SwfMovie::fake_with_compressed_data(version, None, code)).into())
}

fn run_action(c: &mut UpdateContext<'_>, bytecode: SwfSlice) -> Result<()> {
    let root = c.stage.root_clip().context("movie has no active root")?;
    c.action_queue.queue_action(
        root,
        ActionType::Normal {
            bytecode,
            name: "embedded movie control",
        },
        false,
    );
    Player::run_actions(c);
    Ok(())
}

pub(super) fn level_action(p: &mut Player, version: u8, level: i32, url: &str) -> Result<()> {
    use ruffle_core::swf::{
        SwfStr,
        avm1::types::{Action, GetUrl},
    };
    let target = format!("_level{level}");
    ensure!(url.len() <= 30000, "level URL too long");
    let code = action(
        version,
        &[Action::GetUrl(GetUrl {
            url: SwfStr::from_utf8_str(url),
            target: SwfStr::from_utf8_str(&target),
        })],
    )?;
    p.mutate_with_update_context(|c| run_action(c, code))
}

pub(super) enum TargetAction {
    ReadLabel,
    InitializeLevel,
}

pub(super) fn target_action(
    p: &mut Player,
    version: u8,
    path: &str,
    op: TargetAction,
) -> Result<MovieValue> {
    use ruffle_core::swf::{
        SwfStr,
        avm1::types::{Action, Push, Value},
    };
    ensure!(
        path.len() <= 30000 && !path.contains('\0'),
        "invalid clip target"
    );
    // Ruffle keeps Activation::resolve_target_display_object private. At
    // f64085e the AVM1 StartDrag opcode resolves the live path and only writes
    // the drag slot. Restore it before any frame or pointer update runs.
    let code = action(
        version,
        &[
            Action::Push(Push {
                values: vec![
                    Value::Int(0),
                    Value::Int(0),
                    Value::Str(SwfStr::from_utf8_str(path)),
                ],
            }),
            Action::StartDrag,
        ],
    )?;
    p.mutate_with_update_context(|c| {
        let before = c.drag_object.take();
        let result = run_action(c, code);
        let resolved = std::mem::replace(c.drag_object, before);
        result?;
        let clip = resolved.and_then(|d| d.display_object.as_movie_clip());
        if matches!(op, TargetAction::InitializeLevel) {
            // The loader preloads the timeline but does not run its first
            // frame. Advance just the new level, preserving the root clock.
            let clip = clip.context("missing loaded SWF level")?;
            if clip.current_frame() == 0 {
                clip.run_frame_avm1(c);
                Player::run_actions(c);
            }
            return Ok(MovieValue::Undefined);
        }
        let label = clip
            .and_then(|clip| clip.current_label())
            .map(|(name, _)| name.to_utf8_lossy().into_owned())
            .unwrap_or_default();
        Ok(MovieValue::String(label))
    })
}

pub(super) fn execute(
    p: &mut Player,
    cmd: MovieCommand,
    version: u8,
    avm2: bool,
) -> Result<MovieValue> {
    use MovieCommand::*;
    match cmd {
        MouseInside(inside) => {
            p.set_mouse_in_stage(inside);
            if !inside {
                p.handle_event(PlayerEvent::MouseLeave);
            }
        }
        Wheel { x, y, lines } => {
            p.handle_event(PlayerEvent::MouseMove {
                x: x.into(),
                y: y.into(),
            });
            p.handle_event(PlayerEvent::MouseWheel {
                delta: ruffle_core::events::MouseWheelDelta::Lines(lines),
            });
        }
        Version => return Ok(MovieValue::Number(version.into())),
        Call(name, args) => {
            ensure!(
                p.mutate_with_update_context(|c| c
                    .external_interface
                    .get_callback(&name)
                    .is_some()),
                "unknown SWF callback {name}"
            );
            return Ok(p.call_internal_interface(&name, args));
        }
        TargetLabel(path) => {
            ensure!(!avm2, "target paths require an AVM1 movie");
            return target_action(p, version, &path, TargetAction::ReadLabel);
        }
        CurrentLabel => {
            return Ok(MovieValue::String(p.mutate_with_update_context(|c| {
                c.stage
                    .root_clip()
                    .and_then(|root| root.as_movie_clip())
                    .and_then(|m| m.current_label())
                    .map(|(s, _)| s.to_utf8_lossy().into_owned())
                    .unwrap_or_default()
            })));
        }
        _ => {
            ensure!(!avm2, "AVM1 timeline operation requires an AVM1 movie");
            let (bytecode, query) = avm1_actions(&cmd, version)?;
            let _guard = Query;
            if query {
                QUERY.set(Some(None));
            }
            p.mutate_with_update_context(|c| run_action(c, bytecode))?;
            if query {
                return Ok(MovieValue::String(
                    QUERY.take().flatten().context("no AVM1 query result")?,
                ));
            }
        }
    }
    Ok(MovieValue::Undefined)
}
