// SPDX-License-Identifier: MPL-2.0
//! A directory chooser inside the current client's mounted tree. Paging
//! replaces the pending dialog without resuming the waiting TJS frame.
use super::*;
use crate::natives::object_arg;
use crysirror_scene::ui::dialog::{DialogButton, DialogSpec};
use crysirror_tjs2::runtime::ObjectHandle;
const PAGE: usize = 3;
pub(crate) struct Picker {
    pub(crate) params: ObjectHandle,
    title: String,
    root: String,
    path: String,
    page: usize,
    children: Vec<String>,
}
pub(crate) fn select(rt: &mut Rt, _: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant> {
    let params = a
        .first()
        .and_then(object_arg)
        .ok_or_else(TjsError::invalid_param)?;
    let field = |key: &str| match rt.object_member(params, key) {
        Variant::Void | Variant::Null => Ok(String::new()),
        v => v.to_tjs_string(),
    };
    let title = field("title")?;
    let files = rt.host().storage()?;
    let qualify = |s: &str| {
        files
            .full_uri(&format!("{s}{}", if s.ends_with('/') { "" } else { "/" }))
            .map_err(error)
    };
    let root = qualify(&field("rootDir")?)?;
    let name = field("name")?;
    let path = if name.is_empty() {
        root.clone()
    } else {
        qualify(&name)?
    };
    let path = if path.starts_with(&root)
        && files
            .metadata(&path)
            .map_err(error)?
            .is_some_and(|m| m.is_directory)
    {
        path
    } else {
        root.clone()
    };
    let mut state = Picker {
        params,
        title,
        root,
        path,
        page: 0,
        children: vec![],
    };
    let dialog = state.dialog(rt)?;
    let wait = crate::message_dialog::open(rt, "Storages.selectDirectory", dialog)?;
    rt.host_mut().directory_picker = Some(state);
    Ok(wait)
}

impl Picker {
    fn dialog(&mut self, rt: &Rt) -> Result<DialogSpec> {
        let entries = rt
            .host()
            .storage()?
            .directory_entries(&self.path)
            .map_err(error)?;
        let dirs: Vec<_> = entries
            .into_iter()
            .filter(|n| {
                n.ends_with('/')
                    && !n[..n.len() - 1].contains(['/', '\\', ':', '>'])
                    && !matches!(n.as_str(), "./" | "../" | "/")
            })
            .collect();
        self.page = self.page.min(dirs.len().saturating_sub(1) / PAGE);
        self.children = dirs
            .iter()
            .skip(self.page * PAGE)
            .take(PAGE)
            .cloned()
            .collect();
        let mut buttons = Vec::new();
        let mut add = |id, label: &str| {
            buttons.push(DialogButton {
                id,
                label: label.chars().take(60).collect(),
            })
        };
        add(0, "Cancel");
        add(1, "OK");
        if self.path != self.root {
            add(2, "..");
        }
        if self.page > 0 {
            add(3, "<");
        }
        if (self.page + 1) * PAGE < dirs.len() {
            add(4, ">");
        }
        for (i, n) in self.children.iter().enumerate() {
            add(i as u32 + 5, n);
        }
        Ok(DialogSpec {
            id: 0,
            title: self.title.clone(),
            message: self.path.clone(),
            buttons,
            default: 1,
            cancel: Some(0),
            font: rt.host().font.clone(),
            text_size: 16,
        })
    }
    pub(crate) fn advance(mut self, rt: &mut Rt, button: u32) -> Result<bool> {
        match button {
            0 | 1 => {
                if button == 1 {
                    rt.set_object_member(self.params, "name", Variant::String(self.path));
                }
                rt.set_resume_value(Variant::Integer(button.into()));
                return Ok(true);
            }
            2 if self.path != self.root => {
                let parent = self
                    .path
                    .trim_end_matches('/')
                    .rsplit_once('/')
                    .ok_or_else(TjsError::invalid_param)?
                    .0;
                self.path = format!("{parent}/");
                self.page = 0;
            }
            3 => self.page = self.page.saturating_sub(1),
            4 => self.page += 1,
            5..=7 => {
                self.path.push_str(
                    self.children
                        .get((button - 5) as usize)
                        .ok_or_else(TjsError::invalid_param)?,
                );
                self.page = 0;
            }
            _ => return Err(TjsError::invalid_param()),
        }
        if !self.path.starts_with(&self.root) {
            return Err(TjsError::invalid_param());
        }
        let dialog = self.dialog(rt)?;
        crate::message_dialog::show(rt, "Storages.selectDirectory", dialog)?;
        rt.host_mut().directory_picker = Some(self);
        Ok(false)
    }
}
