// SPDX-License-Identifier: MPL-2.0
//! Keep the platform session on the presenter thread. The worker publishes
//! a caret and receives only text belonging to the same native editbox.
use super::{ClientId, HostServices, Result, SiglusHost};
use crysirror_core::service::{TextInputSessionHandle, TextInputSessionSpec};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub(super) struct Target {
    field: (u32, usize),
    area: [i32; 4],
}

impl Target {
    pub(super) fn current(host: &mut SiglusHost) -> Option<Self> {
        let (field, area) = super::super::editbox(host)?;
        Some(Self { field, area })
    }
}

#[derive(Default, Clone, PartialEq, Eq)]
struct Preedit {
    disabled: bool,
    text: Arc<String>,
    cursor: Option<(usize, usize)>,
}

pub(super) struct Update {
    committed: Arc<String>,
    composition: Option<Preedit>,
}

impl Update {
    pub(super) fn apply(self, host: &mut SiglusHost) {
        if !self.committed.is_empty() {
            host.text_input(&self.committed);
        }
        if let Some(preedit) = self.composition {
            // An empty preedit can precede a commit on the next frame.
            // Preserve the selected range until commit or actual disable.
            if preedit.disabled {
                host.ime_disabled();
            } else {
                host.ime_preedit(&preedit.text, preedit.cursor);
            }
        }
    }
}

pub(super) struct Session {
    field: (u32, usize),
    handle: TextInputSessionHandle,
    preedit: Preedit,
}

impl Session {
    pub(super) fn sync(
        active: &mut Option<Self>,
        host: &mut dyn HostServices,
        client: ClientId,
        target: Option<Target>,
    ) -> Result<Option<Update>> {
        if let Some(session) = active
            && target.is_none_or(|next| next.field != session.field)
        {
            host.release_text_input_session(client, session.handle)?;
            *active = None;
        }
        let Some(target) = target else {
            return Ok(None);
        };
        let spec = TextInputSessionSpec {
            capture: true,
            cursor_area: Some(target.area),
            ..Default::default()
        };
        let Some(session) = active else {
            *active = Some(Self {
                field: target.field,
                handle: host.open_text_input_session(client, spec)?,
                preedit: Preedit::default(),
            });
            return Ok(None);
        };
        let info = host.text_input_session_info(client, session.handle)?;
        if info.spec != spec {
            host.configure_text_input_session(client, session.handle, spec)?;
        }
        let preedit = Preedit {
            disabled: info.platform_ime_enabled == Some(false) && info.preedit.is_empty(),
            text: info.preedit,
            cursor: info.preedit_cursor,
        };
        let committed = !info.committed.is_empty();
        if !committed && preedit == session.preedit {
            return Ok(None);
        }
        // A commit clears the old native composition. The presenter may
        // already hold the start of the next one in the same host tick.
        let composition = (!committed || !preedit.text.is_empty()).then(|| preedit.clone());
        session.preedit = preedit;
        Ok(Some(Update {
            committed: if committed {
                host.take_text_input_committed(client, session.handle)?
            } else {
                info.committed
            },
            composition,
        }))
    }
}
