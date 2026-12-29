// SPDX-License-Identifier: MPL-2.0
//! KiriKiri message calls wait on the shared UI dialog and resume with the
//! chosen button value. WIN32Dialog and System use their own result numbers.
use crate::natives::{Rt, unsupported};
use crysirror_core::{
    service::{EngineQuery, HostServices},
    state::ClientId,
};
use crysirror_scene::ui::{
    UiEvent,
    dialog::{DialogButton, DialogSpec},
};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle, Variant},
};
use serde_json::json;

pub(crate) fn confirm(rt: &mut Rt, _: Option<ObjectHandle>, args: Vec<Variant>) -> Result<Variant> {
    let text = |index: usize| match args.get(index) {
        None | Some(Variant::Void) => Ok(String::new()),
        Some(value) => value.to_tjs_string(),
    };
    let dialog = DialogSpec {
        id: 0,
        title: text(1)?,
        message: text(0)?,
        buttons: vec![
            DialogButton {
                id: 1,
                label: "Yes".into(),
            },
            DialogButton {
                id: 0,
                label: "No".into(),
            },
        ],
        default: 0,
        cancel: Some(0),
        font: rt.host().font.clone(),
        text_size: 18,
    };
    open(rt, "System.confirm", dialog)
}

pub(crate) fn open(rt: &mut Rt, method: &str, dialog: DialogSpec) -> Result<Variant> {
    open_modal(rt, method, dialog, None)
}
pub(crate) fn open_modal(
    rt: &mut Rt,
    method: &str,
    dialog: DialogSpec,
    help: Option<(u32, Option<ObjectHandle>)>,
) -> Result<Variant> {
    let host = rt.host_mut();
    if !host.can_suspend {
        return Err(unsupported(method, "a resumable TJS boundary"));
    }
    display(rt, method, dialog, help)?;
    rt.request_suspend();
    Ok(Variant::Integer(0))
}

pub(crate) fn show(rt: &mut Rt, method: &str, dialog: DialogSpec) -> Result<()> {
    display(rt, method, dialog, None)
}
fn display(
    rt: &mut Rt,
    method: &str,
    mut dialog: DialogSpec,
    help: Option<(u32, Option<ObjectHandle>)>,
) -> Result<()> {
    let host = rt.host_mut();
    if host.dialog_pending.is_some() {
        return Err(TjsError::runtime(format!(
            "{method}: a message box is already open"
        )));
    }
    dialog.id = host.dialog_serial % 65535 + 1;
    dialog
        .validate()
        .map_err(|e| TjsError::runtime(format!("{method}: {e}")))?;
    host.dialog_help = help;
    host.ui_op(json!({"op": "open_dialog", "dialog": dialog,"help":help.map(|(id,_)|id)}));
    host.dialog_serial = dialog.id;
    host.dialog_pending = Some(dialog.id);
    Ok(())
}

pub(crate) fn poll(
    rt: &mut Rt,
    host: &mut dyn HostServices,
    client: ClientId,
) -> anyhow::Result<bool> {
    let Some(id) = rt.host().dialog_pending else {
        return Ok(true);
    };
    let bytes = host
        .query_engine(client, EngineQuery::DialogEvents)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let events: Vec<UiEvent> = serde_json::from_slice(&bytes)?;
    let Some(event) = events
        .iter()
        .find(|e| e.widget.owner == client.0 && e.widget.id == id)
    else {
        return Ok(false);
    };
    if let Some((id, owner)) = rt.host().dialog_help
        && id == event.value as u32
    {
        if let Some(owner) = owner
            && rt.object_valid(owner)
        {
            // WM_HELP. Native HELPINFO pointers cannot cross the host boundary.
            crate::plugin_ports::window_ex::dispatch_message(rt, owner, 0x53, 0, 0)?;
        }
        return Ok(false);
    }
    rt.host_mut().dialog_help = None;
    rt.host_mut().dialog_pending = None;
    if let Some(picker) = rt.host_mut().directory_picker.take() {
        return picker
            .advance(rt, event.value as u32)
            .map_err(|e| anyhow::anyhow!("{e}"));
    }
    let now = rt.host().now;
    let result = rt
        .host_mut()
        .record
        .dialog_result(id, event.value as i64, now);
    rt.set_resume_value(Variant::Integer(result));
    Ok(true)
}
