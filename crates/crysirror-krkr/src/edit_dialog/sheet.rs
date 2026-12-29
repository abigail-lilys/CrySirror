// SPDX-License-Identifier: MPL-2.0
//! One modal caller across lazily initialized property pages. Inactive
//! pages keep their widget subtrees, so edits survive page switches.
use super::*;
pub(super) struct Sheet {
    pages: Vec<ObjectHandle>,
    saved: Vec<Option<Prompt>>,
    active: usize,
    next: Option<usize>,
    caption: String,
}
impl Prompt {
    pub(crate) fn roots(&self, out: &mut Vec<ObjectHandle>) {
        out.push(self.owner);
        if let Some(s) = &self.sheet {
            out.extend(&s.pages)
        }
    }
}
pub(crate) fn open(rt: &mut Rt, _: Option<ObjectHandle>, args: Vec<Variant>) -> Result<Variant> {
    let pages = args[1]
        .object_handle()
        .and_then(|h| rt.array_elements(h))
        .ok_or_else(TjsError::invalid_param)?;
    if pages.is_empty() || pages.len() > 32 {
        return Err(TjsError::invalid_param());
    }
    let owners = pages
        .iter()
        .map(|v| {
            v.object_handle()
                .filter(|&o| {
                    rt.object_member(o, "__hasDialogTemplate")
                        .object_handle()
                        .is_some()
                })
                .ok_or_else(TjsError::invalid_param)
        })
        .collect::<Result<Vec<_>>>()?;
    let opt = |k: &str| {
        args[2]
            .object_handle()
            .map(|o| rt.object_member(o, k))
            .unwrap_or_default()
    };
    let caption = opt("caption").to_tjs_string()?;
    let mut active = opt("page").to_integer()? as usize;
    if active >= owners.len() {
        active = 0
    }
    let s = Sheet {
        saved: (0..owners.len()).map(|_| None).collect(),
        pages: owners,
        active,
        next: None,
        caption,
    };
    open_template(rt, s.pages[active])?;
    install(rt, s)?;
    Ok(Variant::Void)
}
fn install(rt: &mut Rt, s: Sheet) -> Result<()> {
    let prompt = rt
        .host()
        .input_prompt
        .as_ref()
        .ok_or_else(TjsError::invalid_param)?;
    let root = prompt.root;
    let [w, h] = rt.host().canvas.map(|n| n as f32);
    let font = rt.host().font.clone();
    if !s.caption.is_empty() {
        rt.host_mut()
            .ui_op(json!({"op":"set_text","id":root+2,"text":s.caption}));
    }
    let label = format!("{} / {}", s.active + 1, s.pages.len());
    for (i, title) in ["<", &label, ">", "OK", "Cancel"].into_iter().enumerate() {
        let width = (w / 5.).min(104.);
        let x = (w - 5. * width) * 0.5 + i as f32 * width;
        rt.host_mut().ui_op(json!({"op":"put","widget":{"id":root+300+i as u32,"parent":root,
            "kind":if i==1{"label"}else{"button"},"rect":[x,(h-30.).max(0.),width.max(1.),30.],"z":20,
            "font":font,"text":title,"text_size":14,"text_color":[15,24,36,255],"text_inset":[6,4],
            "color":[219,227,241,255],"keyboard_focusable":i!=1,"keyboard_activation":i!=1}}));
    }

    rt.host_mut().input_prompt.as_mut().unwrap().sheet = Some(s);
    Ok(())
}
pub(super) fn cleanup(rt: &mut Rt) {
    if let Some(s) = rt
        .host_mut()
        .input_prompt
        .as_mut()
        .and_then(|p| p.sheet.take())
    {
        for p in s.saved.into_iter().flatten() {
            modeless::forget_children(rt, p.owner);
            rt.host_mut().ui_op(json!({"op":"remove","id":p.root}))
        }
    }
}
pub(super) fn switch(rt: &mut Rt) -> Result<()> {
    let Some(p) = rt.host_mut().input_prompt.as_mut() else {
        return Ok(());
    };
    let Some(s) = &mut p.sheet else { return Ok(()) };
    let Some(i) = s.next.take() else {
        return Ok(());
    };
    if std::mem::take(&mut p.message_result) != 0 || i >= s.pages.len() || i == s.active {
        return Ok(());
    }
    let mut current = rt.host_mut().input_prompt.take().unwrap();
    let mut s = current.sheet.take().unwrap();
    let root = current.root;
    rt.host_mut()
        .ui_op(json!({"op":"set_visible","id":root,"visible":false}));
    s.saved[s.active] = Some(current);
    let old = s.active;
    s.active = i;
    if let Some(mut p) = s.saved[i].take() {
        rt.host_mut()
            .ui_op(json!({"op":"set_visible","id":p.root,"visible":true}));
        p.sheet = Some(s);
        rt.host_mut().input_prompt = Some(p);
    } else {
        if let Err(e) = build_template(rt, s.pages[i], false) {
            s.active = old;
            let mut prev = s.saved[old].take().unwrap();
            prev.sheet = Some(s);
            rt.host_mut().input_prompt = Some(prev);
            rt.host_mut()
                .ui_op(json!({"op":"set_visible","id":root,"visible":true}));
            return Err(e);
        }
        install(rt, s)?;
    }
    Ok(())
}
pub(super) fn command(rt: &mut Rt, op: i64) -> anyhow::Result<bool> {
    let p = rt.host_mut().input_prompt.as_mut().unwrap();
    let s = p.sheet.as_mut().unwrap();
    match op {
        0 => s.next = Some(s.active.saturating_sub(1)),
        2 => s.next = Some(s.active + 1),
        3 | 4 => {
            p.closed = Some(if op == 3 { 1 } else { 2 });
            rt.park_suspended_call()?;
            return finish_command(rt);
        }
        _ => (),
    }
    switch(rt)?;
    Ok(false)
}
pub(crate) fn message(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant> {
    let owner = this_of(rt, t, "propSheetMessage")?;
    let Some(p) = rt
        .host_mut()
        .input_prompt
        .as_mut()
        .filter(|p| p.owner == owner)
    else {
        return Ok(Variant::Integer(0));
    };
    let Some(s) = p.sheet.as_mut() else {
        return Ok(Variant::Integer(0));
    };
    let msg = a[0].to_integer()?;
    let w = a[1].to_integer()?;
    match msg {
        0x465 if (0..s.pages.len() as i64).contains(&w) => s.next = Some(w as usize),
        0x471 => match w {
            0 => s.next = Some(s.active.saturating_sub(1)),
            1 => s.next = Some(s.active + 1),
            2 | 3 => p.closed = Some(1),
            5 => p.closed = Some(2),
            _ => return Ok(Variant::Integer(0)),
        },
        0x476 => return Ok(Variant::Integer((p.root + 1) as i64)),
        0x478 => {
            s.caption = a[2].to_tjs_string()?;
            let id = p.root + 2;
            let title = s.caption.clone();
            rt.host_mut()
                .ui_op(json!({"op":"set_text","id":id,"text":title}));
        }
        0x468 | 0x46d => rt.set_object_member(
            owner,
            "__sheetChanged",
            Variant::Integer((msg == 0x468).into()),
        ),
        _ => return Ok(Variant::Integer(0)),
    }
    Ok(Variant::Integer(1))
}
