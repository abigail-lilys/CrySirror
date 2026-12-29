//! Native cooperative readers (70A1D8/70A488). Reader-owned host state is
//! suspended along with the VM stack; shared resources remain engine owned.
use super::*;

/// Native `\ds` pointer-proximity display gate (`TImoObjectDataImage`
/// `+0xC36/+0xC3A` stored pointer against `+0xC3E..+0xC4A` rect) plus touch
/// wake-up and empty-space manual-collapse state.
#[derive(Default)]
pub(super) struct DisplaySpaceState {
    /// `None` before any real pointer activity (native initializes stored
    /// coordinates to `(-10000, -10000)`, whereas host `InputFrame` starts at
    /// `(0, 0)`).
    pointer: Option<[i32; 2]>,
    /// Set when the user collapses an already-visible `\ds` region by pressing
    /// empty space inside it; cleared upon leaving all active `\ds` regions or
    /// initiating a fresh left press inside one.
    manually_collapsed: bool,
    /// Last raw pointer position observed from `InputFrame`.
    last_raw_pointer: Option<[i32; 2]>,
    /// Suppresses `MOUSE_LEFT` until release after a tap that woke up or
    /// manually collapsed a `\ds` region, preventing accidental dialogue
    /// advance, click-release edges, or blind clicks on just-shown widgets.
    pub(super) suppress_left_until_release: bool,
}

pub(super) struct HostContext {
    wait: Option<Wait>,
    stop_poll: Option<(usize, StopWait)>,
    frame_event: Option<FrameEvent>,
    last_frame_event: Option<u64>,
    selection: Vec<String>,
    scope_next: usize,
    button_callbacks: std::collections::VecDeque<String>,
    skip_until: u64,
    capture: bool,
    second_capture: bool,
    capture_waiting: bool,
    effect_priority: i32,
    effect_clock: bool,
    rule_fade: Option<(String, f32, bool)>,
    animated_fade: Option<u64>,
    paused_at: u64,
}
impl HostContext {
    /// Reader waits only; capture/fade state names device canvases and is
    /// not part of a reader save.
    pub(super) fn to_saved(&self) -> super::save_state::SavedHost {
        super::save_state::SavedHost::new(
            self.wait.clone(),
            self.stop_poll.clone(),
            self.frame_event.clone(),
            self.selection.clone(),
            self.scope_next,
            self.button_callbacks.iter().cloned().collect(),
            self.skip_until,
            self.paused_at,
        )
    }
    pub(super) fn from_saved(saved: super::save_state::SavedHost, paused_at: u64) -> Self {
        let mut context = Self::empty(paused_at);
        let (wait, stop_poll, frame_event, selection, scope_next, buttons, skip_until) =
            saved.rebased(paused_at);
        context.wait = wait;
        context.stop_poll = stop_poll;
        context.frame_event = frame_event;
        context.selection = selection;
        context.scope_next = scope_next;
        context.button_callbacks = buttons.into();
        context.skip_until = skip_until;
        context
    }
    pub(super) fn empty(paused_at: u64) -> Self {
        Self {
            wait: None,
            stop_poll: None,
            frame_event: None,
            last_frame_event: None,
            selection: Vec::new(),
            scope_next: 0,
            button_callbacks: Default::default(),
            skip_until: 0,
            capture: false,
            second_capture: false,
            capture_waiting: false,
            effect_priority: 65535,
            effect_clock: false,
            rule_fade: None,
            animated_fade: None,
            paused_at,
        }
    }
    pub(super) fn exchange_graphic(&mut self, vm: &mut QlieVm) {
        std::mem::swap(&mut self.capture, &mut vm.capture);
        std::mem::swap(&mut self.second_capture, &mut vm.second_capture);
        std::mem::swap(&mut self.capture_waiting, &mut vm.capture_waiting);
        std::mem::swap(&mut self.effect_priority, &mut vm.effect_priority);
        std::mem::swap(&mut self.effect_clock, &mut vm.effect_clock);
        std::mem::swap(&mut self.rule_fade, &mut vm.rule_fade);
        std::mem::swap(&mut self.animated_fade, &mut vm.animated_fade);
    }
}
/// 6E3AB0 defaults callback routing to the system reader; only an explicit
/// `self` target executes inside the current reader's include scope.
pub(super) struct Callback {
    pub action: String,
    pub label: String,
    pub file: String,
    pub same_reader: bool,
}
impl Callback {
    pub(super) fn default_label(&self) -> Option<&'static str> {
        match self.action.as_str() {
            "config" => Some("@@!Config"),
            "configvolume" => Some("@@!ConfigVolume"),
            "configvoice" => Some("@@!ConfigVoice"),
            "save" => Some("@@!Save"),
            "load" => Some("@@!Load"),
            "log" | "backlog" => Some("@@!Log"),
            "menu" => Some("@@!Menu"),
            "reset" => Some("@@!Reset"),
            "exit" => Some("@@!ext"),
            "quicksave" => Some("@@!QuickSave"),
            "quickload" => Some("@@!QuickLoad"),
            "selectload" => Some("@@!SelectLoad"),
            _ => None,
        }
    }
    /// Actions the engine itself services without a script entry. They either
    /// drive a host-side toggle (view/auto/skip/...) or are dispatched through a
    /// dedicated adapter path; none of them can be entered as a script label.
    pub(super) fn is_host_action(&self) -> bool {
        matches!(
            self.action.as_str(),
            "custom"
                | "screen"
                | "formclose"
                | "view"
                | "auto"
                | "skip"
                | "logskip"
                | "scenereturn"
                | "minimize"
        )
    }
    pub(super) fn lock_mask(&self) -> i32 {
        match self.action.as_str() {
            "save" | "quicksave" => 4,
            "load" | "quickload" | "selectload" => 8,
            "config" | "configvolume" | "configvoice" => 16,
            "log" | "backlog" => 32,
            "view" => 64,
            "auto" => 128,
            "skip" | "logskip" => 256,
            "jump" | "scenereturn" => 512,
            "menu" => 1024,
            "reset" => 2048,
            _ => 0,
        }
    }
    pub(super) fn has_entry(&self) -> bool {
        !self.label.is_empty() || self.default_label().is_some() || self.is_host_action()
    }
}
impl QlieVm {
    /// Stable widget owner root. Its zero-coverage plane makes the panel
    /// pointer-transparent while retaining a subtree/clip authority for saves.
    pub(super) fn put_thread_ui_root(
        &mut self,
        h: &mut dyn HostServices,
        thread: ThreadKind,
    ) -> Result<()> {
        let root = self.root_layer_for(thread);
        self.submit(
            h,
            json!({"ui":[{"op":"put","widget":{
                "id":root,"rect":[0,0,self.config.canvas[0],self.config.canvas[1]],
                "kind":"panel","interaction_only":true,"keyboard_focusable":false,
                "hit_mask":{"size":[1,1],"coverage":[0],"threshold":1,
                    "source_from_local":[0,0,0,0,0,0,0,0,1]}
            }}]}),
        )
    }
    fn start_system_reader(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        label: &str,
        advance: bool,
    ) -> Result<()> {
        let first = if advance {
            m.enter_system(label)?
        } else {
            m.enter_system_event(label)?
        };
        self.system_input_active = true;
        if first {
            self.game_pause_ms = Some(h.now_ms());
            self.paused_random = self.random.clone();
            self.suspended_host = Some(self.take_host_context(h.now_ms()));
            self.thread_ui(h, ThreadKind::Game, false)?;
            self.submit(h,json!({"layers":[{"op":"set_clock_paused","id":1,"paused":true},{"op":"set_visible","id":1,"visible":false}]}))?;
        } else {
            self.discard_system_objects(h)?;
        }
        m.reset_system_globals();
        self.host_thread = ThreadKind::System;
        let root = self.root_layer_for(ThreadKind::System);
        if !self.system_root {
            self.submit(h,json!({"layers":[{"op":"put","layer":{"id":root,"rect":[0,0,self.config.canvas[0],self.config.canvas[1]],"transform":{"z":1000,"canvas_projection":{"plane":1000,"near":50,"far":5000,"near_clamp":true,"affine_uv":true}},"order":[i32::MIN,0],"paint":{"kind":"solid","color":[0,0,0,255]}}}]}))?;
            self.put_thread_ui_root(h, ThreadKind::System)?;
            self.system_root = true;
        }
        self.submit(
            h,
            json!({"layers":[{"op":"set_visible","id":root,"visible":true}]}),
        )?;
        self.selection.clear();
        Ok(())
    }
    /// 708048/707F0C dispatch system actions through 70A1D8, not through a
    /// subroutine call in whichever game file registered the input widget.
    /// 708048: system requests are not subject to the input locks.
    pub(super) fn dispatch_system_request(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        callback: Callback,
    ) -> Result<()> {
        self.dispatch_callback_checked(h, m, callback, false)
    }
    pub(super) fn dispatch_callback(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        callback: Callback,
    ) -> Result<()> {
        self.dispatch_callback_checked(h, m, callback, true)
    }
    fn dispatch_callback_checked(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        callback: Callback,
        check_locks: bool,
    ) -> Result<()> {
        let locks = self
            .objects
            .get(&Self::builtin("sys", m.thread_kind()))
            .and_then(|o| o.properties.get("lk"))
            .and_then(|v| v.first())
            .map(Value::integer)
            .transpose()?
            .unwrap_or(0);
        if check_locks && locks & callback.lock_mask() != 0 {
            return Ok(());
        }
        // A recognized host-side action with no explicit label (view/auto/skip/...)
        // has no script entry to jump to, so dispatch skips it instead of failing
        // the scene (e.g. back-gesture releasing a key bound to "view"). Unknown
        // actions with no label still fail visibly so typos cannot hide silently.
        let label = if callback.label.is_empty() {
            match callback.default_label() {
                Some(label) => label,
                None if callback.is_host_action() => return Ok(()),
                None => anyhow::bail!(
                    "unsupported QLIE native input action {} without a script entry",
                    callback.action
                ),
            }
        } else {
            &callback.label
        };
        if !callback.same_reader && (!callback.action.is_empty()) {
            ensure!(
                callback.default_label().is_some() || callback.is_host_action(),
                "unsupported QLIE native input action {}",
                callback.action
            );
            self.start_system_reader(h, m, label, false)?;
            // The native dispatcher clears delivered key/button edges after a
            // system action. The opening Escape cannot also cancel its new UI.
            self.input.buttons_pressed = 0;
            self.consume_key_edges();
            self.last_frame_event = Some(h.now_ms());
            return Ok(());
        }
        self.last_frame_event = Some(h.now_ms());
        let context = FrameEvent {
            depth: m.stack.len(),
            wait: self.wait.take(),
            poll: self.stop_poll.take(),
            scope: m.scope.clone(),
            selection: self.selection.clone(),
            scope_next: self.scope_next,
        };
        let resume = m.frame.pc;
        // Timer/OnFrame events interrupt between arbitrary instructions and
        // keep the reader's call receipt: Result banks return restored
        // (routine +8/+104, 6EA164). Button/key actions deliver ResultBtn*.
        let results = callback.action.is_empty().then(|| m.capture_call_results());
        m.jump(label, Some(&callback.file), Some(vec![]), false)?;
        if let Some(results) = results {
            m.set_call_results(context.depth, results);
        }
        // jump advanced the interrupted reader before pushing the call and
        // any textual include frames. Resume that reader at its original PC.
        m.stack[context.depth].pc = resume;
        self.frame_event = Some(context);
        Ok(())
    }
    /// 6A9ABB: an object renders only when its `out` group shares a bit with
    /// the owning reader's System output mask (+360). `eff` is engine-internal.
    pub(super) fn output_mask_for(&self, thread: ThreadKind) -> i32 {
        self.objects
            .get(&Self::builtin("sys", thread))
            .and_then(|s| s.properties.get("out"))
            .and_then(|v| v.first())
            .and_then(|v| v.integer().ok())
            .unwrap_or(0xFFFFFFF)
    }
    /// Engine-owned structural layers (`eff`, `cam`, `camex`) stay outside
    /// per-object `visible` / `sys\out` toggling: camera parents are always
    /// created visible while `Object.visible` remains `false`.
    pub(super) fn is_structural_layer_kind(kind: &str) -> bool {
        matches!(kind, "eff" | "cam" | "camex")
    }
    pub(super) fn has_managed_layer_visibility(o: &Object) -> bool {
        !Self::is_structural_layer_kind(&o.kind) && !o.properties.contains_key("bar/owner")
    }
    pub(super) fn output_mask_allows_with(o: &Object, mask: i32) -> bool {
        if Self::is_structural_layer_kind(&o.kind) {
            return true;
        }
        let default = if o.kind == "theora" { 0xFFFFFFF } else { 255 };
        let group = o
            .properties
            .get("out")
            .and_then(|v| v.first())
            .and_then(|v| v.integer().ok())
            .unwrap_or(default);
        group & mask != 0
    }
    /// Active `\ds` display-space rectangle `[left, top, width, height]` relative
    /// to the object's origin. Empty extents (`width == 0 || height == 0`) disable
    /// the gate, matching native `TImoObjectDataImage` draw checks.
    pub(super) fn object_display_space_rect(o: &Object) -> Option<[i32; 4]> {
        let values = o.properties.get("ds")?;
        if values.len() < 4 {
            return None;
        }
        let rect = [
            values[0].integer().ok()?,
            values[1].integer().ok()?,
            values[2].integer().ok()?,
            values[3].integer().ok()?,
        ];
        (rect[2] > 0 && rect[3] > 0).then_some(rect)
    }
    fn point_in_display_space_rect(o: &Object, rect: [i32; 4], point: [i32; 2]) -> bool {
        let left = i64::from(o.position[0]) + i64::from(rect[0]);
        let top = i64::from(o.position[1]) + i64::from(rect[1]);
        let right = left + i64::from(rect[2]);
        let bottom = top + i64::from(rect[3]);
        let (px, py) = (i64::from(point[0]), i64::from(point[1]));
        px >= left && px < right && py >= top && py < bottom
    }
    pub(super) fn display_space_allows_with(o: &Object, pointer: Option<[i32; 2]>) -> bool {
        let Some(rect) = Self::object_display_space_rect(o) else {
            return true;
        };
        pointer.is_some_and(|point| Self::point_in_display_space_rect(o, rect, point))
    }
    pub(super) fn effective_display_space_pointer(&self) -> Option<[i32; 2]> {
        (!self.display_space.manually_collapsed)
            .then_some(self.display_space.pointer)
            .flatten()
    }
    pub(super) fn reset_display_space_state(&mut self) {
        self.display_space.pointer = None;
        self.display_space.manually_collapsed = false;
        self.display_space.suppress_left_until_release = false;
        self.display_space.last_raw_pointer = Some([self.input.pointer_x, self.input.pointer_y]);
    }
    /// Updates `\ds` pointer state from the filtered `InputFrame`, guarding the
    /// wake-up tap (so hidden widgets/dialogue are not triggered blindly) and
    /// toggling manual collapse when left-pressing empty space inside an
    /// already-expanded `\ds` region.
    pub(super) fn update_display_space_input(&mut self) {
        use crysirror_core::service::buttons as B;
        const MOUSE: u64 = B::MOUSE_LEFT | B::MOUSE_RIGHT | B::MOUSE_MIDDLE;

        let raw_point = [self.input.pointer_x, self.input.pointer_y];
        let raw_down = self.input.buttons_down;
        let raw_pressed = self.input.buttons_pressed;
        let mouse_down = raw_down & MOUSE != 0;
        let mouse_pressed = raw_pressed & MOUSE != 0;
        let left_down = raw_down & B::MOUSE_LEFT != 0;
        let left_pressed = raw_pressed & B::MOUSE_LEFT != 0;
        let prev_raw = self.display_space.last_raw_pointer;
        let pointer_moved = prev_raw.is_some_and(|prev| prev != raw_point);

        let thread = self.input_thread();
        let out_mask = self.output_mask_for(thread);
        let prev_effective = self.effective_display_space_pointer();
        let scan_active = self.rebuild.is_none();
        let mut any_hit_now = false;
        let mut any_newly_revealed = false;
        if scan_active {
            for o in self.objects.values() {
                if o.thread != thread
                    || !o.created
                    || !o.visible
                    || !Self::output_mask_allows_with(o, out_mask)
                {
                    continue;
                }
                let Some(rect) = Self::object_display_space_rect(o) else {
                    continue;
                };
                if Self::point_in_display_space_rect(o, rect, raw_point) {
                    any_hit_now = true;
                    let was_shown = prev_effective
                        .is_some_and(|p| Self::point_in_display_space_rect(o, rect, p));
                    if !was_shown {
                        any_newly_revealed = true;
                    }
                }
            }
        }

        if self.display_space.suppress_left_until_release {
            self.display_space.pointer = Some(raw_point);
            if !any_hit_now {
                self.display_space.manually_collapsed = false;
            }
            if left_down {
                self.input.buttons_pressed &= !B::MOUSE_LEFT;
                self.input.buttons_down &= !B::MOUSE_LEFT;
            } else {
                self.display_space.suppress_left_until_release = false;
            }
            self.display_space.last_raw_pointer = Some(raw_point);
            return;
        }

        let activated =
            pointer_moved || mouse_down || mouse_pressed || (prev_raw.is_none() && raw_point != [0, 0]);
        if activated {
            self.display_space.pointer = Some(raw_point);
            if !any_hit_now {
                self.display_space.manually_collapsed = false;
            } else if left_pressed {
                let hits_visible_widget = self.objects.values().any(|o| {
                    o.thread == thread
                        && o.created
                        && !o.locked
                        && matches!(o.kind.as_str(), "btn" | "sbtn" | "bar")
                        && o.visible
                        && Self::output_mask_allows_with(o, out_mask)
                        && Self::display_space_allows_with(o, prev_effective)
                        && self.input_mask_allows(o)
                        && Self::collision_hit_object(o, raw_point[0], raw_point[1])
                });
                if !hits_visible_widget {
                    self.display_space.manually_collapsed = !any_newly_revealed;
                    self.input.buttons_pressed &= !B::MOUSE_LEFT;
                    self.input.buttons_down &= !B::MOUSE_LEFT;
                    self.display_space.suppress_left_until_release = left_down;
                }
            }
        }
        self.display_space.last_raw_pointer = Some(raw_point);
    }
    /// Logical + output-group visibility without `\ds` pointer gating, matching
    /// native animation clock advancement (`\ds` skips rendering only).
    pub(super) fn is_object_output_visible(&self, o: &Object) -> bool {
        o.visible && Self::output_mask_allows_with(o, self.output_mask_for(o.thread))
    }
    pub(super) fn is_object_visible(&self, o: &Object) -> bool {
        self.is_object_output_visible(o)
            && Self::display_space_allows_with(o, self.effective_display_space_pointer())
    }
    /// Freeze an object's timeline when its effective visibility drops to false
    /// and resume from that offset when it becomes visible again.
    pub(super) fn transition_object_clock_visibility(
        o: &mut Object,
        was_visible: bool,
        now_visible: bool,
        now: u64,
    ) {
        if was_visible == now_visible {
            return;
        }
        if was_visible && !o.properties.contains_key("tmp") {
            let speed = o
                .properties
                .get("ps")
                .and_then(|v| v.first())
                .and_then(|v| v.integer().ok())
                .unwrap_or(100)
                .max(0) as u64;
            o.offset = o.offset.saturating_add(
                now.saturating_sub(o.started).saturating_mul(speed) / 100,
            );
        }
        o.started = now;
    }
    pub(super) fn sync_thread_output_visibility(
        &mut self,
        h: &mut dyn HostServices,
        thread: ThreadKind,
        previous_mask: i32,
    ) -> Result<()> {
        let mask = self.output_mask_for(thread);
        let host_now = h.now_ms();
        let paused_at = (thread == ThreadKind::Game && self.system_input_active)
            .then_some(self.game_pause_ms)
            .flatten();
        let mut layers = Vec::new();
        let mut ui = Vec::new();
        let mut layer_updates = Vec::new();
        let mut ui_updates = Vec::new();
        let ds_pointer = self.effective_display_space_pointer();
        for (id, o) in &self.objects {
            if o.thread != thread || !o.created || !Self::has_managed_layer_visibility(o) {
                continue;
            }
            let visible = o.visible
                && Self::output_mask_allows_with(o, mask)
                && Self::display_space_allows_with(o, ds_pointer);
            if o.layer_visible != Some(visible) {
                layers.push(json!({"op":"set_visible","id":o.layer,"visible":visible}));
                layer_updates.push((id.clone(), visible));
            }
            if o.ui_registered {
                let widget_visible = visible && (o.kind == "bar" || o.hit_bounds.is_some());
                if o.ui_visible != Some(widget_visible) {
                    ui.push(json!({"op":"set_visible","id":o.layer,"visible":widget_visible}));
                    ui_updates.push((id.clone(), widget_visible));
                }
            }
        }
        if !layers.is_empty() || !ui.is_empty() {
            self.submit(h, json!({"layers":layers,"ui":ui}))?;
            for (id, visible) in layer_updates {
                if let Some(o) = self.objects.get_mut(&id) {
                    o.layer_visible = Some(visible);
                }
            }
            for (id, visible) in ui_updates {
                if let Some(o) = self.objects.get_mut(&id) {
                    o.ui_visible = Some(visible);
                }
            }
        }
        if previous_mask != mask {
            for o in self
                .objects
                .values_mut()
                .filter(|o| o.thread == thread && !Self::is_structural_layer_kind(&o.kind))
            {
                let was = o.visible && Self::output_mask_allows_with(o, previous_mask);
                let now_vis = o.visible && Self::output_mask_allows_with(o, mask);
                let clock_now = paused_at.map_or(host_now, |paused| paused.max(o.started));
                Self::transition_object_clock_visibility(o, was, now_vis, clock_now);
            }
        }
        Ok(())
    }
    /// 6A1B64: a button reacts only when its +3053 group intersects the
    /// owning reader's System input mask (+364).
    pub(super) fn input_mask_allows(&self, o: &Object) -> bool {
        let group = o
            .properties
            .get("in")
            .and_then(|v| v.first())
            .and_then(|v| v.integer().ok())
            .unwrap_or(255);
        let mask = self
            .objects
            .get(&Self::builtin("sys", o.thread))
            .and_then(|s| s.properties.get("in"))
            .and_then(|v| v.first())
            .and_then(|v| v.integer().ok())
            .unwrap_or(0xFFFFFFF);
        group & mask != 0
    }
    pub(super) fn input_thread(&self) -> ThreadKind {
        if self.system_input_active {
            ThreadKind::System
        } else {
            ThreadKind::Game
        }
    }
    pub(super) fn visual_time(&self, thread: ThreadKind, started: u64, now: u64) -> u64 {
        if thread == ThreadKind::Game && self.system_input_active {
            self.game_pause_ms.map_or(now, |paused| paused.max(started))
        } else {
            now
        }
    }
    pub(super) fn host_object_roots(&self) -> Vec<String> {
        fn roots(
            out: &mut Vec<String>,
            selection: &[String],
            event: &Option<FrameEvent>,
            buttons: &std::collections::VecDeque<String>,
        ) {
            out.extend(selection.iter().cloned());
            out.extend(buttons.iter().cloned());
            if let Some(event) = event {
                out.push(event.scope.clone());
                out.extend(event.selection.iter().cloned());
            }
        }
        let mut out = vec![];
        roots(
            &mut out,
            &self.selection,
            &self.frame_event,
            &self.button_callbacks,
        );
        for context in self.suspended_host.iter().chain(self.cross_host.iter()) {
            roots(
                &mut out,
                &context.selection,
                &context.frame_event,
                &context.button_callbacks,
            );
        }
        out
    }
    pub(super) fn builtin(name: &str, thread: ThreadKind) -> String {
        Machine::context_builtin(name, thread).unwrap_or_else(|| name.into())
    }
    pub(super) fn root_layer_for(&self, thread: ThreadKind) -> u32 {
        match thread {
            ThreadKind::Game => 1,
            ThreadKind::System => 0x70000000,
        }
    }
    pub(super) fn capture_id(&self, offset: u32) -> u32 {
        (match self.host_thread {
            ThreadKind::Game => 0x10000000,
            ThreadKind::System => 0x11000000,
        }) + offset
    }
    fn take_host_context(&mut self, now: u64) -> HostContext {
        HostContext {
            wait: self.wait.take(),
            stop_poll: self.stop_poll.take(),
            frame_event: self.frame_event.take(),
            last_frame_event: self.last_frame_event.take(),
            selection: std::mem::take(&mut self.selection),
            scope_next: std::mem::take(&mut self.scope_next),
            button_callbacks: std::mem::take(&mut self.button_callbacks),
            skip_until: std::mem::take(&mut self.skip_until),
            capture: std::mem::take(&mut self.capture),
            second_capture: std::mem::take(&mut self.second_capture),
            capture_waiting: std::mem::take(&mut self.capture_waiting),
            effect_priority: std::mem::replace(&mut self.effect_priority, 65535),
            effect_clock: std::mem::take(&mut self.effect_clock),
            rule_fade: self.rule_fade.take(),
            animated_fade: self.animated_fade.take(),
            paused_at: now,
        }
    }
    pub(super) fn restore_host_context(&mut self, mut saved: HostContext, now: u64) {
        let delta = now.saturating_sub(saved.paused_at);
        fn shift_wait(wait: &mut Option<Wait>, delta: u64) {
            match wait {
                Some(Wait::Clock(t) | Wait::FixedClock(t)) => *t = t.saturating_add(delta),
                Some(Wait::Stop(s)) => s.deadline = s.deadline.map(|t| t.saturating_add(delta)),
                Some(Wait::Time { deadline, .. }) => *deadline = deadline.saturating_add(delta),
                Some(Wait::Button { deadline }) => *deadline = deadline.map(|t| t.saturating_add(delta)),
                Some(Wait::Sound { .. } | Wait::Message | Wait::Wave { .. }) | None => {}
            }
        }
        shift_wait(&mut saved.wait, delta);
        if let Some((_, stop)) = &mut saved.stop_poll {
            stop.deadline = stop.deadline.map(|t| t.saturating_add(delta));
        }
        if let Some(event) = &mut saved.frame_event {
            shift_wait(&mut event.wait, delta);
            if let Some((_, stop)) = &mut event.poll {
                stop.deadline = stop.deadline.map(|t| t.saturating_add(delta));
            }
        }
        self.wait = saved.wait;
        self.stop_poll = saved.stop_poll;
        self.frame_event = saved.frame_event;
        self.last_frame_event = saved.last_frame_event;
        self.selection = saved.selection;
        self.scope_next = saved.scope_next;
        self.button_callbacks = saved.button_callbacks;
        self.skip_until = saved.skip_until.saturating_add(delta);
        self.capture = saved.capture;
        self.second_capture = saved.second_capture;
        self.capture_waiting = saved.capture_waiting;
        self.effect_priority = saved.effect_priority;
        self.effect_clock = saved.effect_clock;
        self.rule_fade = saved.rule_fade;
        self.animated_fade = saved.animated_fade;
        for o in self
            .objects
            .values_mut()
            .filter(|o| o.thread == self.host_thread)
        {
            let object_delta = now.saturating_sub(saved.paused_at.max(o.started));
            o.started = o.started.saturating_add(object_delta);
            if let Some(group) = &mut o.generator {
                group.resume_clock(saved.paused_at, now);
            }
            if let Some(position) = &mut o.native_position {
                position.resume_clock(saved.paused_at, now);
            }
        }
    }
    pub(super) fn thread_ui(
        &mut self,
        h: &mut dyn HostServices,
        thread: ThreadKind,
        active: bool,
    ) -> Result<()> {
        let updates = self
            .objects
            .iter()
            .filter(|(_, o)| o.thread == thread && o.ui_registered)
            .filter_map(|(id, o)| {
                let enabled = active && !o.locked && self.input_mask_allows(o);
                (o.ui_enabled != Some(enabled)).then(|| (id.clone(), o.layer, enabled))
            })
            .collect::<Vec<_>>();
        if !updates.is_empty() {
            let commands = updates
                .iter()
                .map(|(_, layer, enabled)| json!({"op":"set_enabled","id":layer,"enabled":enabled}))
                .collect::<Vec<_>>();
            self.submit(h, json!({"ui":commands}))?;
            for (id, _, enabled) in updates {
                if let Some(o) = self.objects.get_mut(&id) {
                    o.ui_enabled = Some(enabled);
                }
            }
        }
        Ok(())
    }
    pub(super) fn destroy_thread_captures(&mut self, h: &mut dyn HostServices) -> Result<()> {
        let captures = [
            std::mem::take(&mut self.capture).then_some(self.capture_id(0)),
            std::mem::take(&mut self.second_capture).then_some(self.capture_id(2)),
        ]
        .into_iter()
        .flatten()
        .flat_map(|id| {
            [
                json!({"op":"hide","layer":id}),
                json!({"op":"destroy","id":id}),
            ]
        })
        .collect::<Vec<_>>();
        if !captures.is_empty() {
            self.submit(h, json!({"canvases":captures}))?;
        }
        if std::mem::take(&mut self.effect_clock) {
            self.remove_layer_if_present(h, self.capture_id(1))?;
        }
        Ok(())
    }
    pub(super) fn discard_system_objects(&mut self, h: &mut dyn HostServices) -> Result<()> {
        let ids = self
            .objects
            .iter()
            .filter(|(_, o)| o.thread == ThreadKind::System)
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in ids {
            if let Some(object) = self.objects.remove(&id) {
                self.free_object(h, object)?;
            }
        }
        self.destroy_thread_captures(h)?;
        self.take_host_context(h.now_ms());
        Ok(())
    }
    pub(super) fn thread_instruction(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        ins: &Instruction,
    ) -> Result<bool> {
        match ins.op.as_str() {
            "srct" => {
                ensure!(ins.args.len() == 1, "QLIE source-thread ABI");
                m.set_source_thread(m.eval(&ins.args[0])?.integer()?)?;
                // Builtin selection uses a native ID in the selected thread's
                // manager. Switching the source manager changes that target
                // even when another scp has not been issued yet.
                let remap = |id: &str| {
                    let name = id.strip_prefix("system/").unwrap_or(id);
                    Machine::context_builtin(name, m.source_thread_kind())
                        .unwrap_or_else(|| id.into())
                };
                let scope = remap(&m.scope);
                self.selection = self.selection.iter().map(|id| remap(id)).collect();
                m.frame.selection = self.selection.clone();
                m.scope = scope;
            }
            "thrd" => {
                ensure!((1..=2).contains(&ins.args.len()), "QLIE thread-switch ABI");
                let selector = m.eval(&ins.args[0])?.integer()?;
                match selector {
                    1 => {
                        let label = ins
                            .args
                            .get(1)
                            .map(|s| m.eval_label(s))
                            .transpose()?
                            .unwrap_or_default();
                        self.start_system_reader(h, m, &label, true)?;
                    }
                    0 => {
                        ensure!(
                            self.suspended_host.is_some(),
                            "QLIE no paused GameThread host"
                        );
                        m.resume_game()?;
                        self.discard_system_objects(h)?;
                        self.host_thread = ThreadKind::Game;
                        self.system_input_active = false;
                        self.game_pause_ms = None;
                        self.paused_random = None;
                        let saved = self.suspended_host.take().unwrap();
                        self.restore_host_context(saved, h.now_ms());
                        if let Some(pending) = self
                            .objects
                            .get_mut("sys")
                            .and_then(|o| o.properties.remove("pending/rsr"))
                        {
                            self.wait = None;
                            self.stop_poll = None;
                            self.frame_event = None;
                            let label = pending.first().map(Value::text).unwrap_or_default();
                            let target = (!label.is_empty()).then_some(label.as_str());
                            if !matches!(m.return_named(target), Ok(true)) && !label.is_empty() {
                                m.jump(&label, None, None, false)?;
                            }
                        }
                        self.submit(h,json!({"layers":[{"op":"set_clock_paused","id":1,"paused":false},{"op":"set_visible","id":1,"visible":true},{"op":"set_visible","id":self.root_layer_for(ThreadKind::System),"visible":false}]}))?;
                        self.thread_ui(h, ThreadKind::Game, true)?;
                    }
                    _ => bail!("unsupported QLIE thread selector {selector}"),
                }
            }
            "tsub" => {
                ensure!(!ins.args.is_empty(), "QLIE thread-subroutine ABI");
                let label = m.eval_label(&ins.args[0])?;
                let file = ins
                    .args
                    .get(1)
                    .filter(|s| !s.is_empty())
                    .map(|s| m.eval(s).map(|v| v.text()))
                    .transpose()?;
                let parameters = ins
                    .args
                    .iter()
                    .skip(2)
                    .map(|s| m.call_parameter(s))
                    .collect::<Result<Vec<_>>>()?;
                let cross = m.thread_kind() == ThreadKind::System;
                m.call_game(&label, file.as_deref(), parameters)?;
                if cross {
                    ensure!(
                        self.cross_host.is_none(),
                        "QLIE recursive cross-thread host call"
                    );
                    self.cross_host = Some(self.take_host_context(h.now_ms()));
                    self.host_thread = ThreadKind::Game;
                    // The callee operates on game graphics without consuming the
                    // paused reader's wait or event continuation.
                    let game = self
                        .suspended_host
                        .as_ref()
                        .context("QLIE paused game host absent")?;
                    self.capture = game.capture;
                    self.second_capture = game.second_capture;
                    self.capture_waiting = game.capture_waiting;
                    self.effect_priority = game.effect_priority;
                    self.effect_clock = game.effect_clock;
                    self.rule_fade = game.rule_fade.clone();
                    self.animated_fade = game.animated_fade;
                    self.selection = m.frame.selection.clone();
                }
            }
            _ => unreachable!(),
        }
        Ok(true)
    }
    pub(super) fn unwind_cross_host(&mut self, now: u64) {
        if let Some(saved) = self.cross_host.take() {
            if let Some(game) = self.suspended_host.as_mut() {
                game.capture = self.capture;
                game.second_capture = self.second_capture;
                game.capture_waiting = self.capture_waiting;
                game.effect_priority = self.effect_priority;
                game.effect_clock = self.effect_clock;
                game.rule_fade = self.rule_fade.take();
                game.animated_fade = self.animated_fade.take();
            }
            self.take_host_context(now);
            self.host_thread = ThreadKind::System;
            self.restore_host_context(saved, now);
        }
    }
    pub(super) fn finish_thread_call(
        &mut self,
        h: &mut dyn HostServices,
        m: &Machine,
    ) -> Result<()> {
        if m.thread_kind() == ThreadKind::System {
            if let Some(saved) = self.cross_host.take() {
                // Keep native changes to game graphic state, but leave the
                // suspended reader's original input wait untouched.
                let game = self
                    .suspended_host
                    .as_mut()
                    .context("QLIE paused game host absent")?;
                game.capture = self.capture;
                game.second_capture = self.second_capture;
                game.capture_waiting = self.capture_waiting;
                game.effect_priority = self.effect_priority;
                game.effect_clock = self.effect_clock;
                game.rule_fade = self.rule_fade.take();
                game.animated_fade = self.animated_fade.take();
                self.take_host_context(h.now_ms());
                self.host_thread = ThreadKind::System;
                self.restore_host_context(saved, h.now_ms());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod callback_tests {
    use super::*;
    use crate::adapter::objects::cfg_query_tests::{vm, Host};

    #[test]
    fn nested_inline_callback_resumes_interrupted_branch_with_original_result() {
        let mut vm = vm();
        let mut m = vm.machine.take().unwrap();
        for (name, source) in [
            ("startup.s", "@@@middle.s\n@@!reset\n\t\\jmp,@@!done\n\t\\ret\n@@!done\n\t\\stop\n"),
            ("middle.s", "@@@events.s\n"),
            ("events.s", "@@!onframe\n\t\\ret\n"),
        ] {
            let p = Program::parse_text(name, source).unwrap();
            m.programs.insert(p.path.clone(), Arc::new(p));
        }
        m.reset_to("startup.s", "@@!reset").unwrap();
        m.result_text(0, "caller");
        vm.dispatch_callback(&mut Host, &mut m, Callback {
            action: String::new(), file: "self".into(),
            label: "@@!onframe".into(), same_reader: true,
        }).unwrap();
        assert_eq!(m.frame.path, "events.s");
        m.result_text(0, "event");
        let ret = m.current().unwrap().unwrap();
        assert!(m.control(&ret).unwrap());
        assert!(m.stack.is_empty());
        let branch = m.current().unwrap().unwrap();
        assert_eq!(branch.op, "jmp");
        assert_eq!(m.value("resultstr[0]").unwrap().text(), "caller");
        assert!(m.control(&branch).unwrap());
        assert_eq!(m.current().unwrap().unwrap().op, "stop");
    }
}

#[cfg(test)]
mod tests {
    use super::Callback;

    fn callback(action: &str, label: &str) -> Callback {
        Callback {
            action: action.into(),
            label: label.into(),
            file: String::new(),
            same_reader: false,
        }
    }

    /// A key bound to "view" with no script body is legal: the engine services it
    /// as a host-side toggle. It must be accepted by has_entry and have no script
    /// label, so dispatch skips it instead of failing the scene (the back-gesture
    /// regression).
    #[test]
    fn host_actions_need_no_script_entry() {
        let view = callback("view", "");
        assert!(view.has_entry());
        assert!(view.is_host_action());
        assert_eq!(view.default_label(), None);

        for action in [
            "custom",
            "screen",
            "formclose",
            "auto",
            "skip",
            "logskip",
            "scenereturn",
            "minimize",
        ] {
            let c = callback(action, "");
            assert!(c.has_entry(), "{action} must be accepted without a label");
            assert_eq!(c.default_label(), None, "{action} has no script label");
        }
    }

    /// Known system actions keep their default script labels.
    #[test]
    fn system_actions_have_default_labels() {
        assert_eq!(callback("save", "").default_label(), Some("@@!Save"));
        assert_eq!(callback("load", "").default_label(), Some("@@!Load"));
        assert_eq!(callback("menu", "").default_label(), Some("@@!Menu"));
        assert!(!callback("save", "").is_host_action());
    }

    /// An unknown action with no label and no default must not be admitted, so a
    /// typo stays visible instead of silently doing nothing.
    #[test]
    fn unknown_actions_are_rejected() {
        let c = callback("definitely-not-an-action", "");
        assert!(!c.has_entry());
        assert!(!c.is_host_action());
        assert_eq!(c.default_label(), None);
    }

    /// An explicit label always makes the callback actionable, whatever its action.
    #[test]
    fn explicit_label_is_authoritative() {
        let c = callback("definitely-not-an-action", "script.s#entry");
        assert!(c.has_entry());
    }

    #[test]
    fn cross_thread_sys_rsr_unwinds_game_thread_on_thrd_zero() {
        use super::super::ThreadKind;
        use crysirror_core::{
            path::VfsPath,
            service::{FileSystem, HostServices},
            state::{ClientId, Command},
            Result as CoreResult,
        };
        use std::{collections::BTreeMap, sync::Arc};

        struct NoopHost;
        impl FileSystem for NoopHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                unreachable!()
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                unreachable!()
            }
        }
        impl HostServices for NoopHost {
            fn now_ms(&self) -> u64 {
                0
            }
            fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
                Ok(())
            }
            fn submit_engine(&mut self, _: ClientId, _: u32, _: &[u8]) -> CoreResult<()> {
                Ok(())
            }
        }

        let game_prog = Arc::new(
            crate::program::Program::parse(
                "startup.s",
                b"@@top\n\t\\sub,@@scene,self\n\t\\cal,x=1\n\t\\ret\n@@scene\n\t\\thrd,1,\"@@!Sys\"\n\t\\ret\n",
            )
            .unwrap(),
        );
        let sys_prog = Arc::new(
            crate::program::Program::parse(
                "sysstartup.s",
                b"@@!Top\n@@!Sys\n\t\\srct,1\n\t\\scp,sys\n\t\\rsr\n\t\\srct,0\n\t\\thrd,0\n",
            )
            .unwrap(),
        );
        let programs = BTreeMap::from([
            ("startup.s".into(), game_prog.clone()),
            ("sysstartup.s".into(), sys_prog.clone()),
        ]);
        let mut machine = super::super::Machine::new(programs, "startup.s").unwrap();
        let mut vm = super::super::QlieVm::new(
            ClientId(1),
            super::super::Config {
                script: "startup.s".into(),
                canvas: [800, 600],
                assets: BTreeMap::from([
                    ("startup.s".into(), "startup.s".into()),
                    ("sysstartup.s".into(), "sysstartup.s".into()),
                ]),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();
        let sys_game = super::super::QlieVm::builtin("sys", ThreadKind::Game);
        vm.objects.insert(
            sys_game.clone(),
            super::super::Object {
                kind: "sys".into(),
                thread: ThreadKind::Game,
                layer: 1,
                gain: 1.0,
                ..Default::default()
            },
        );
        machine.object_types.insert(sys_game, "sys".into());

        let mut host = NoopHost;
        // Game calls @@scene (frame_stack pushes @@top pc=1) and enters System @@!Sys
        assert!(machine.control(&game_prog.code[0]).unwrap());
        assert_eq!(machine.stack.len(), 1);
        assert!(vm.thread_instruction(&mut host, &mut machine, &game_prog.code[3]).unwrap());
        assert_eq!(machine.thread_kind(), ThreadKind::System);

        // System executes \srct,1 \scp,sys \rsr \srct,0 \thrd,0
        let ins = machine.current().unwrap().unwrap();
        assert!(vm.thread_instruction(&mut host, &mut machine, &ins).unwrap());
        machine.frame.pc += 1;
        let ins = machine.current().unwrap().unwrap();
        assert!(vm.native(&mut host, &mut machine, &ins).unwrap());
        machine.frame.pc += 1;
        let ins = machine.current().unwrap().unwrap();
        assert!(vm.native(&mut host, &mut machine, &ins).unwrap());
        assert!(vm.objects["sys"].properties.contains_key("pending/rsr"));
        machine.frame.pc += 1;
        let ins = machine.current().unwrap().unwrap();
        assert!(vm.thread_instruction(&mut host, &mut machine, &ins).unwrap());
        machine.frame.pc += 1;
        let ins = machine.current().unwrap().unwrap();
        assert!(vm.thread_instruction(&mut host, &mut machine, &ins).unwrap());

        // GameThread resumed and unwound back to caller frame right after \sub,@@scene (pc=1)
        assert_eq!(machine.thread_kind(), ThreadKind::Game);
        assert_eq!(machine.stack.len(), 0);
        assert_eq!(machine.frame.pc, 1);
    }

    #[test]
    fn srct_resolves_scp_and_vexs_against_suspended_game_thread() {
        use super::super::*;
        use crysirror_core::{
            Result as CoreResult,
            path::VfsPath,
            service::{FileSystem, HostServices},
            state::{ClientId, Command},
        };
        struct NoopHost;
        impl FileSystem for NoopHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                unreachable!()
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                unreachable!()
            }
        }
        impl HostServices for NoopHost {
            fn now_ms(&self) -> u64 {
                0
            }
            fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
                Ok(())
            }
            fn submit_engine(&mut self, _: ClientId, _: u32, _: &[u8]) -> CoreResult<()> {
                Ok(())
            }
        }

        let game_prog = Arc::new(
            crate::program::Program::parse("startup.s", b"@@top\n\t\\thrd,1,\"@@!Sys\"\n\t\\ret\n")
                .unwrap(),
        );
        let sys_prog = Arc::new(
            crate::program::Program::parse(
                "sysstartup.s",
                concat!(
                    "@@!Top\n",
                    "@@!Sys\n",
                    "\t\\vexs,GameSprite\n",
                    "\t\\srct,1\n",
                    "\t\\vexs,GameSprite\n",
                    "\t\\vexs,MissingVar\n",
                    "\t\\scp,GameSprite\n",
                    "\t\\?e\n",
                    "\t\\srct,0\n",
                )
                .as_bytes(),
            )
            .unwrap(),
        );
        let programs = BTreeMap::from([
            ("startup.s".into(), game_prog.clone()),
            ("sysstartup.s".into(), sys_prog),
        ]);
        let mut machine = Machine::new(programs, "startup.s").unwrap();
        machine
            .globals
            .insert("gamesprite".into(), Value::Text("object/77".into()));
        machine.object_types.insert("object/77".into(), "img".into());

        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: "startup.s".into(),
                canvas: [1280, 720],
                assets: BTreeMap::new(),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();
        vm.objects.insert(
            "object/77".into(),
            Object {
                kind: "img".into(),
                thread: ThreadKind::Game,
                visible: true,
                layer: 77,
                ..Default::default()
            },
        );

        let mut host = NoopHost;
        assert!(vm.thread_instruction(&mut host, &mut machine, &game_prog.code[0]).unwrap());
        assert_eq!(machine.thread_kind(), ThreadKind::System);

        // Without \srct,1, the game thread's gvar is invisible to System.
        let ins = machine.current().unwrap().unwrap();
        assert!(machine.control(&ins).unwrap());
        assert_eq!(machine.value("ResultInt[0]").unwrap(), Value::Int(0));

        // \srct,1 targets the suspended Game thread for \vexs and \scp while keeping results on System.
        let ins = machine.current().unwrap().unwrap();
        assert!(vm.thread_instruction(&mut host, &mut machine, &ins).unwrap());
        machine.frame.pc += 1;

        let ins = machine.current().unwrap().unwrap();
        assert!(machine.control(&ins).unwrap());
        assert_eq!(machine.value("ResultInt[0]").unwrap(), Value::Int(1));

        let ins = machine.current().unwrap().unwrap();
        assert!(machine.control(&ins).unwrap());
        assert_eq!(machine.value("ResultInt[0]").unwrap(), Value::Int(0));

        let ins = machine.current().unwrap().unwrap();
        assert!(vm.native(&mut host, &mut machine, &ins).unwrap());
        assert_eq!(machine.scope, "object/77");
        machine.frame.pc += 1;

        let ins = machine.current().unwrap().unwrap();
        assert!(vm.native(&mut host, &mut machine, &ins).unwrap());
        assert_eq!(machine.value("ResultInt[0]").unwrap(), Value::Int(1));
        machine.frame.pc += 1;

        // \srct,0 restores System source context.
        let ins = machine.current().unwrap().unwrap();
        assert!(vm.thread_instruction(&mut host, &mut machine, &ins).unwrap());
        assert_eq!(machine.source_thread_kind(), ThreadKind::System);
    }
}
