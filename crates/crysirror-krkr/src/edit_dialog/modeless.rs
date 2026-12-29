// SPDX-License-Identifier: MPL-2.0
//! Modeless templates live in the same client as the script. Tab children
//! are actual widget descendants. The UI removes a subtree in one operation.
use super::*;

pub(super) fn find(rt: &Rt, h: ObjectHandle) -> Option<&Prompt> {
    let host = rt.host();
    host.input_prompt
        .as_ref()
        .filter(|p| p.owner == h)
        .or_else(|| host.modeless_dialogs.get(&h))
}
pub(super) fn find_mut(rt: &mut Rt, h: ObjectHandle) -> Option<&mut Prompt> {
    let host = rt.host_mut();
    host.input_prompt
        .as_mut()
        .filter(|p| p.owner == h)
        .or_else(|| host.modeless_dialogs.get_mut(&h))
}
pub(super) fn forget_children(rt: &mut Rt, h: ObjectHandle) {
    let mut pending = vec![h];
    while let Some(parent) = pending.pop() {
        rt.host_mut().modeless_dialogs.retain(|&id, p| {
            if p.parent == Some(parent) {
                pending.push(id);
                false
            } else {
                true
            }
        })
    }
}
pub(super) fn close(rt: &mut Rt, h: ObjectHandle) -> bool {
    if let Some(p) = rt.host_mut().modeless_dialogs.remove(&h) {
        forget_children(rt, h);
        rt.host_mut().ui_op(json!({"op":"remove","id":p.root}));
        return true;
    }
    false
}
pub(crate) fn finalize(rt: &mut Rt, t: Option<ObjectHandle>, _: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "WIN32Dialog.finalize")?;
    close(rt, h);
    Ok(Variant::Void)
}
fn notify(rt: &mut Rt, h: ObjectHandle, name: &str, msg: i64, word: i64) -> Result<()> {
    let old = rt.host().can_suspend;
    rt.host_mut().can_suspend = false;
    let result = callbacks::invoke(rt, h, name, msg, word).and_then(|_| callbacks::paint(rt, h));
    rt.host_mut().can_suspend = old;
    result.map(|_| ())
}
pub(crate) fn open(rt: &mut Rt, h: ObjectHandle) -> Result<Variant> {
    if find(rt, h).is_some() || rt.host().modeless_dialogs.len() >= 32 {
        return Err(TjsError::runtime("dialog already open or modeless limit"));
    }
    build_template(rt, h, true)?;
    if let Err(e) = notify(rt, h, "onInit", 0x110, 0) {
        close(rt, h);
        return Err(e);
    }
    Ok(Variant::Integer(0))
}
pub(crate) fn poll_children(
    rt: &mut Rt,
    host: &mut dyn HostServices,
    client: ClientId,
    modal: Option<ObjectHandle>,
) -> anyhow::Result<()> {
    if rt.host().modeless_dialogs.is_empty() {
        return Ok(());
    }
    // Query innermost panels first. UiSubtreeEvents consumes all descendants.
    let mut order = vec![];
    for (&id, p) in &rt.host().modeless_dialogs {
        let mut top = p.parent;
        let mut depth = 0;
        while let Some(next) = top.and_then(|h| rt.host().modeless_dialogs.get(&h)) {
            top = next.parent;
            depth += 1;
        }
        if top == modal {
            order.push((depth, id))
        }
    }
    order.sort_unstable();
    for (_, h) in order.into_iter().rev() {
        let Some(p) = find(rt, h) else { continue };
        let (root, default) = (p.root, p.default);
        let events: Vec<UiEvent> = serde_json::from_slice(
            &host.query_engine(client, EngineQuery::UiSubtreeEvents(root))?,
        )?;
        if let Some(word) = read_command(rt, host, client, h, default, &events, None)? {
            if modal.is_some() {
                rt.park_suspended_call()?;
            }
            let sent = notify(rt, h, "onCommand", 0x111, word);
            if modal.is_some() {
                rt.restore_parked_call(Variant::Void)?;
            }
            sent?;
        }
    }
    Ok(())
}
pub(crate) fn select(rt: &mut Rt, t: Option<ObjectHandle>, args: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "WIN32Dialog.selectTab")?;
    let child = args[1]
        .object_handle()
        .ok_or_else(TjsError::invalid_param)?;
    let mut ancestor = Some(h);
    while let Some(parent) = ancestor {
        if parent == child {
            return Err(TjsError::runtime("cyclic dialog parent"));
        }
        ancestor = find(rt, parent).and_then(|p| p.parent);
    }
    let id = args[0].to_integer()?;
    let [x, y, w, height] = control(rt, h, id).ok_or_else(TjsError::invalid_param)?.rect;
    let panel = find(rt, h).unwrap().root + 1;
    let p = rt
        .host_mut()
        .modeless_dialogs
        .get_mut(&child)
        .ok_or_else(|| TjsError::runtime("selectTab needs an open modeless dialog"))?;
    p.parent = Some(h);
    let root = p.root;
    let r = [x + 2., y + 24., (w - 4.).max(1.), (height - 26.).max(1.)];
    p.rect = r;
    let host = rt.host_mut();
    host.ui_op(json!({"op":"put","widget":{"id":root,"parent":panel,"rect":r,"z":25,"color":[0,0,0,0],"keyboard_focusable":false}}));
    host.ui_op(json!({"op":"set_rect","id":root+1,"rect":[0,0,r[2],r[3]]}));
    host.ui_op(json!({"op":"set_visible","id":root+1,"visible":true}));
    Ok(Variant::Integer(0))
}
