// SPDX-License-Identifier: MPL-2.0
//! MSGBK_ITEM uses the same BUTTON.ACTION and BUTTON.SE tables as stage buttons.
//! Keep capture on the history entry, even if scrolling reuses its sprite.
use super::ui::MsgBackHitAction;
use super::{
    ButtonSeEvent, CommandContext, TNM_BTN_STATE_HIT, TNM_BTN_STATE_NORMAL, TNM_BTN_STATE_PUSH,
    tables,
};

impl MsgBackHitAction {
    fn item(self) -> &'static str {
        match self {
            Self::Close => "CLOSE_BTN",
            Self::Up => "MSG_UP_BTN",
            Self::Down => "MSG_DOWN_BTN",
            Self::Slider => "SLIDER",
            Self::ReplayKoe(_) => "KOE_BTN",
            Self::Load(_) => "LOAD_BTN",
        }
    }
}

impl CommandContext {
    pub(super) fn history_button_pattern(
        &self,
        action: MsgBackHitAction,
    ) -> tables::ButtonActionPattern {
        let no = self.gameexe_i64_default(&format!("MSGBK_ITEM.{}.ACTION", action.item()), -1);
        let Some(template) = usize::try_from(no)
            .ok()
            .and_then(|n| self.tables.button_action_templates.get(n))
        else {
            return tables::ButtonActionPattern::default();
        };
        let buttons = &self.ui.msg_back;
        let state = if buttons.pressed == Some(action)
            && (buttons.hovered == Some(action) || action == MsgBackHitAction::Slider)
        {
            TNM_BTN_STATE_PUSH
        } else if buttons.hovered == Some(action) {
            TNM_BTN_STATE_HIT
        } else {
            TNM_BTN_STATE_NORMAL
        };
        template.state[state as usize]
    }

    fn play_history_button_se(&mut self, action: MsgBackHitAction, event: ButtonSeEvent) {
        let no = self.gameexe_i64_default(&format!("MSGBK_ITEM.{}.SE", action.item()), -1);
        self.play_button_template_se(no, event);
    }

    pub(super) fn hover_history_button(&mut self) -> Option<MsgBackHitAction> {
        let hit = self
            .ui
            .msg_back_hit_action(self.input.mouse_x, self.input.mouse_y);
        if hit != self.ui.msg_back.hovered {
            self.ui.msg_back.hovered = hit;
            if let Some(action) = hit
                && self.ui.msg_back.pressed.is_none()
            {
                self.play_history_button_se(action, ButtonSeEvent::Hit);
            }
        }
        hit
    }

    pub(super) fn press_history_button(&mut self) -> bool {
        let Some(action) = self.hover_history_button() else {
            return false;
        };
        self.ui.msg_back.pressed = Some(action);
        self.play_history_button_se(action, ButtonSeEvent::Push);
        if action == MsgBackHitAction::Slider {
            let sys = &mut self.globals.syscom;
            sys.msg_back_slider_dragging = true;
            sys.msg_back_slider_drag_start_mouse = self.input.mouse_y;
            sys.msg_back_slider_drag_start_pos = sys.msg_back_slider_pos;
        }
        true
    }

    pub(super) fn release_history_button(&mut self) {
        let Some(action) = self.ui.msg_back.pressed else {
            return;
        };
        let hit = self.hover_history_button();
        self.ui.msg_back.pressed = None;
        if hit != Some(action) && action != MsgBackHitAction::Slider {
            return;
        }
        self.play_history_button_se(action, ButtonSeEvent::Decide);
        match action {
            MsgBackHitAction::Close => self.close_msg_back_proc(),
            MsgBackHitAction::Up => self.msg_back_move_target(-1),
            MsgBackHitAction::Down => self.msg_back_move_target(1),
            MsgBackHitAction::ReplayKoe(index) => self.replay_msg_back_koe(index),
            MsgBackHitAction::Load(index) => self.request_backlog_load(index),
            MsgBackHitAction::Slider => {}
        }
    }
}
