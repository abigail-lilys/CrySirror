// SPDX-License-Identifier: MPL-2.0
//! Only a committed host restore may discard the live wait and review layers.
use super::*;
use crysirror_core::native_restore::{OriginalRestoreStatus, OriginalRestoreTicket};
use serde_json::Value;

pub(super) enum Rewind {
    Idle,
    Confirm,
    Encoding(Task<Arc<[u8]>>),
    Ready(Arc<[u8]>),
    Requested(OriginalRestoreTicket, Arc<[u8]>),
    Failed(String),
}
impl Rewind {
    pub(super) fn loading(&self) -> bool {
        matches!(
            self,
            Self::Encoding(_) | Self::Ready(_) | Self::Requested(..)
        )
    }
}

impl Window {
    pub(in crate::adapter) fn accepts_restore(&self, bytes: &Arc<[u8]>) -> bool {
        !self.reviewing()
            || matches!(&self.rewind, Rewind::Requested(_, queued) if Arc::ptr_eq(queued,bytes))
    }

    pub(in crate::adapter) fn review_retirement(&self, layers: &mut Vec<Value>) {
        if self.reviewing() {
            layers.extend(REVIEW.map(|id| json!({"op":"remove","id":id})));
        }
    }

    pub(in crate::adapter) fn rewind_status(&self) -> Option<Value> {
        Some(match &self.rewind {
            Rewind::Idle => return None,
            Rewind::Confirm => json!({"state":"confirm"}),
            Rewind::Failed(error) => json!({"state":"failed","error":error}),
            _ => json!({"state":"loading"}),
        })
    }

    fn destination(&self, vm: &Scenario) -> Option<&Bookmark> {
        let target = &self.history.selected_metadata()?.bookmark;
        (vm.assigned(26008).unwrap_or(0) == 0 && target.available()).then_some(target)
    }

    pub(super) fn rewind_hint(&self, vm: &Scenario, font: &str) -> Value {
        let labels = match self.rewind {
            Rewind::Idle if self.destination(vm).is_none() => {
                ["Review only", "閲覧のみ", "仅供回看"]
            }
            Rewind::Idle => ["[J] Resume here", "[J] ここから再開", "[J] 从此页继续"],
            Rewind::Confirm => [
                "Discard later pages and resume here?    Enter to confirm    Esc to cancel",
                "これ以降の履歴を消して再開しますか？　Enter で決定　Esc で取消",
                "清除后续记录并从此页继续？　Enter 确认　Esc 取消",
            ],
            Rewind::Failed(_) => [
                "Could not resume. Press Esc to return to history.",
                "再開できませんでした。Esc で履歴に戻ります。",
                "跳转失败。按 Esc 返回历史记录。",
            ],
            _ => ["Loading...", "ロード中...", "正在读取..."],
        };
        let text = labels[match self.language {
            Language::English => 0,
            Language::Japanese => 1,
            Language::SimplifiedChinese => 2,
        }];
        json!({"op":"put","layer":{"id":REVIEW[3],"rect":[570,32,1240,50],"order":[9,3],
            "paint":{"kind":"text","text":text,"font":font,"size":28}}})
    }

    pub(super) fn cancel_rewind(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
    ) -> Result<()> {
        if let Rewind::Requested(ticket, _) = self.rewind {
            host.cancel_original_save_restore_request(client, ticket)?;
            host.release_original_save_restore_request(client, ticket)?;
        }
        self.rewind = Rewind::Idle;
        Ok(())
    }

    pub(super) fn rewind_input(
        &mut self,
        host: &mut dyn HostServices,
        vm: &Scenario,
        pressed: u64,
        font: &str,
        pool: &TaskPool,
        stage: &mut Stage,
    ) -> Result<bool> {
        if matches!(self.rewind, Rewind::Idle)
            && (pressed & buttons::KEY_J == 0 || self.destination(vm).is_none())
        {
            return Ok(false);
        }
        let before = std::mem::discriminant(&self.rewind);
        if pressed & (buttons::ESCAPE | buttons::MOUSE_RIGHT) != 0 {
            self.cancel_rewind(host, vm.client)?;
        } else if let Err(error) = self.poll_rewind(host, vm, pressed, pool, stage) {
            self.rewind = Rewind::Failed(format!("{error:#}"));
        }
        if before != std::mem::discriminant(&self.rewind) {
            submit(host, vm.client, json!([self.rewind_hint(vm, font)]))?;
        }
        Ok(true)
    }

    fn poll_rewind(
        &mut self,
        host: &mut dyn HostServices,
        vm: &Scenario,
        pressed: u64,
        pool: &TaskPool,
        stage: &mut Stage,
    ) -> Result<()> {
        let client = vm.client;
        match &mut self.rewind {
            Rewind::Idle => {
                self.stop_replay(host)?;
                self.rewind = Rewind::Confirm;
            }
            Rewind::Confirm if pressed & buttons::ENTER != 0 => {
                let target = self
                    .destination(vm)
                    .context("missing LUCA jump target")?
                    .clone();
                let backlog = self.backlog.clone();
                let game = self.game.clone();
                self.rewind = Rewind::Encoding(pool.spawn(move |cancel| {
                    let cx = DecodeContext::new(client).with_cancellation(cancel);
                    backlog.rewind(&game, &cx, target)
                })?);
            }
            Rewind::Encoding(job) => {
                if let Some(bytes) = job.poll_owner()? {
                    self.rewind = Rewind::Ready(bytes);
                }
            }
            Rewind::Ready(bytes) if stage.settle_for_restore(host)? => {
                let ticket = host.request_original_save_restore(client, bytes.clone())?;
                self.rewind = Rewind::Requested(ticket, bytes.clone());
            }
            Rewind::Requested(ticket, _) => {
                // Success replaces us. Only the old VM can receive a failure.
                let status = host.original_save_restore_request_status(client, *ticket)?;
                if matches!(
                    status,
                    OriginalRestoreStatus::Preparing | OriginalRestoreStatus::Ready
                ) {
                    return Ok(());
                }
                host.release_original_save_restore_request(client, *ticket)?;
                match status {
                    OriginalRestoreStatus::Failed(error) => return Err(error.into()),
                    OriginalRestoreStatus::Cancelled => bail!("LUCA history jump cancelled"),
                    _ => bail!("unexpected LUCA history restore receipt"),
                }
            }
            _ => {}
        }
        Ok(())
    }
}
