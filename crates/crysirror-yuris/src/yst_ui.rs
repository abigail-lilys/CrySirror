// SPDX-License-Identifier: MPL-2.0
//! Plain YST menu/dialog policy on CrySirror's retained UI.
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    service::{EngineQuery, HostServices},
    state::ClientId,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};

const MENU: u32 = 1;
const DIALOG: u32 = 1;

struct MenuItem {
    id: u32,
    parent: String,
    group: bool,
    label: String,
    enabled: bool,
    checked: bool,
    visible: bool,
    order: i32,
    code: Option<i32>,
}

#[derive(Default)]
pub(super) struct Menus {
    items: BTreeMap<String, MenuItem>,
    mapped: BTreeMap<u32, i32>,
    pending: VecDeque<i32>,
    shown: bool,
}

pub(super) struct MenuDecl {
    pub id: String,
    pub label: String,
    pub enabled: bool,
    pub checked: bool,
    pub visible: bool,
    pub order: i32,
    pub code: Option<i32>,
}
impl Menus {
    pub fn define(&mut self, d: MenuDecl) -> Result<()> {
        let group = d.id.ends_with('/');
        let id = d.id.trim_end_matches('/');
        ensure!(
            id.len() <= 128
                && id.split('/').count() <= 8
                && id.split('/').all(|p| !p.is_empty()
                    && p != "."
                    && p != ".."
                    && !p.chars().any(char::is_control))
                && d.label.len() <= 256,
            "invalid YST menu identifier or label"
        );
        ensure!(
            !group || d.code.is_none(),
            "YST menu group has an activation code"
        );
        let key = id.to_ascii_uppercase();
        let parent = key
            .rsplit_once('/')
            .map(|(base, _)| base)
            .unwrap_or_default();
        ensure!(
            parent.is_empty() || self.items.get(parent).is_some_and(|i| i.group),
            "missing YST menu parent {parent}"
        );
        let index = if let Some(found) = self.items.get(&key) {
            ensure!(
                found.group == group,
                "cannot change kind of a YST menu item"
            );
            found.id
        } else {
            ensure!(self.items.len() < 256, "YST menu budget");
            1 + self.items.len() as u32
        };
        self.items.insert(
            key.clone(),
            MenuItem {
                id: index,
                parent: parent.into(),
                group,
                label: d.label,
                enabled: d.enabled,
                checked: d.checked,
                visible: d.visible,
                order: d.order,
                code: d.code,
            },
        );
        Ok(())
    }
    fn descendants(&self, parent: &str) -> Vec<Value> {
        let mut entries = self
            .items
            .iter()
            .filter(|(_, i)| i.parent == parent)
            .collect::<Vec<_>>();
        entries.sort_by_key(|(_, i)| (i.order, i.id));
        entries.into_iter().map(|(key,i)| json!({
            // An empty NAME is a separator line.
            "id":i.id,"label":if i.label.is_empty() { "-".to_owned() } else { i.label.clone() },"separator":i.label.is_empty(),"enabled":i.enabled,"checked":i.checked,"visible":i.visible,
            "children":self.descendants(key),
        })).collect()
    }
    pub fn show(
        &mut self,
        h: &mut dyn HostServices,
        c: ClientId,
        canvas: [u32; 2],
        font: &str,
    ) -> Result<()> {
        let entries = self.descendants("");
        ensure!(
            !entries.is_empty(),
            "YST MENUID applied before MENU definitions"
        );
        h.submit_engine(
            c,
            1,
            &serde_json::to_vec(&json!({"ui":[{"op":"set_menu","menu":{
                "id":MENU,"rect":[0,0,canvas[0],24],"font":font,"cell_width":108,
                "text_size":16,"items":entries
            }}]}))?,
        )?;
        self.mapped = self
            .items
            .values()
            .filter_map(|i| i.code.map(|code| (i.id, code)))
            .collect();
        self.shown = true;
        Ok(())
    }
    pub fn poll(&mut self, h: &mut dyn HostServices, c: ClientId) -> Result<()> {
        if !self.shown {
            return Ok(());
        }
        let events: Vec<Value> =
            serde_json::from_slice(&h.query_engine(c, EngineQuery::MenuEvents)?)?;
        for e in events {
            if e["kind"] == "menu_activate"
                && e["menu_bar"] == MENU
                && e["widget"]["owner"] == c.0
                && let Some(id) = e["widget"]["id"]
                    .as_u64()
                    .and_then(|v| u32::try_from(v).ok())
                && let Some(code) = self.mapped.get(&id)
            {
                ensure!(self.pending.len() < 64, "YST menu event budget");
                self.pending.push_back(*code);
            }
        }
        Ok(())
    }
    pub fn next(&mut self) -> Option<i32> {
        self.pending.pop_front()
    }
    /// `MENUINFO`: EXIST, NAME (as text), E, A (256/0), Z, CHECK, CODE.
    pub fn info(&self, id: &str, query: &str) -> Option<Result<i64, String>> {
        let key = id.trim_end_matches('/').to_ascii_uppercase();
        let item = self.items.get(&key);
        Some(match query {
            "EXIST" => Ok(i64::from(item.is_some())),
            "NAME" => Err(item.map(|i| i.label.clone()).unwrap_or_default()),
            "E" => Ok(item.map_or(0, |i| i64::from(i.visible))),
            "A" => Ok(item.map_or(0, |i| if i.enabled { 256 } else { 0 })),
            "Z" => Ok(item.map_or(0, |i| i64::from(i.order))),
            "CHECK" => Ok(item.map_or(0, |i| i64::from(i.checked))),
            "CODE" => Ok(item.and_then(|i| i.code).map_or(0, i64::from)),
            _ => return None,
        })
    }
    /// `MENUEND`: remove an item or group with its descendants.
    pub fn remove(&mut self, id: &str) -> bool {
        let key = id.trim_end_matches('/').to_ascii_uppercase();
        let prefix = format!("{key}/");
        let before = self.items.len();
        self.items.retain(|k, _| *k != key && !k.starts_with(&prefix));
        before != self.items.len()
    }
    /// Current declaration of an item, for partial MENU updates.
    pub fn existing(&self, id: &str) -> Option<MenuDecl> {
        let key = id.trim_end_matches('/').to_ascii_uppercase();
        self.items.get(&key).map(|i| MenuDecl {
            id: id.to_owned(),
            label: i.label.clone(),
            enabled: i.enabled,
            checked: i.checked,
            visible: i.visible,
            order: i.order,
            code: i.code,
        })
    }
    pub fn is_shown(&self) -> bool {
        self.shown
    }
    /// `MENUACT[CONTEXT=1]`: open the menu as a popup at the cursor.
    pub fn open_context(&mut self, h: &mut dyn HostServices, c: ClientId, canvas: [u32; 2], font: &str, at: [f32; 2]) -> Result<()> {
        if !self.shown {
            self.show(h, c, canvas, font)?;
        }
        h.submit_engine(c, 1, &serde_json::to_vec(&json!({"ui":[{"op":"open_menu","id":MENU,"position":at}]}))?)?;
        Ok(())
    }
}

pub(super) struct Dialog {
    pub from_task: Option<super::yst::TaskId>,
    pub destination: Option<String>,
    pub yes_no: bool,
    /// 0.5xx button sets (labels left to right); empty = the 0.4xx
    /// OK / YESNO forms.
    pub labels: Vec<&'static str>,
    /// 0.5xx `DIALOG[INPUT]` (`IDD_YSI`): the LETSTR target. The box has
    /// a prompt, one edit field and an OK button only (no close button).
    pub input: Option<Option<String>>,
}

const INPUT_PANEL: u32 = 0x5953_4900;
const INPUT_FIELD: u32 = INPUT_PANEL + 1;
const INPUT_OK: u32 = INPUT_PANEL + 2;
impl Dialog {
    pub fn open(
        &self,
        h: &mut dyn HostServices,
        c: ClientId,
        caption: &str,
        text: &str,
        font: &str,
        default: u32,
    ) -> Result<()> {
        let (buttons, cancel) = if !self.labels.is_empty() {
            let buttons: Vec<_> = self.labels.iter().enumerate().map(|(i, l)| json!({"id":i as u32 + 1,"label":l})).collect();
            (json!(buttons), self.labels.len() as u32)
        } else if self.yes_no {
            (
                json!([{"id":1,"label":"はい"},{"id":2,"label":"いいえ"}]),
                2,
            )
        } else {
            (json!([{"id":1,"label":"OK"}]), 1)
        };
        h.submit_engine(
            c,
            1,
            &serde_json::to_vec(&json!({"ui":[{"op":"open_dialog","dialog":{
                "id":DIALOG,"title":caption,"message":text,"buttons":buttons,
                "default":default,"cancel":cancel,"font":font,"text_size":20
            }}]}))?,
        )?;
        Ok(())
    }
    /// Show the input box: caption, prompt, edit field with DEFSTR and a
    /// character limit (`EM_LIMITTEXT`; 0 is the control default).
    pub fn open_input(h: &mut dyn HostServices, c: ClientId, canvas: [u32; 2], caption: &str, prompt: &str, default: &str, limit: u32, font: &str) -> Result<()> {
        let (w, ht) = (520.min(canvas[0] as i32 - 20).max(200), 200);
        let (x, y) = ((canvas[0] as i32 - w) / 2, (canvas[1] as i32 - ht) / 2);
        let max = if limit == 0 { 30_000 } else { limit };
        let ops = json!({"ui":[
            {"op":"put","widget":{"id":INPUT_PANEL,"kind":"panel","rect":[x,y,w,ht],"color":[236,236,236,255],"modal":true,"z":30000}},
            {"op":"put","widget":{"id":INPUT_PANEL + 3,"parent":INPUT_PANEL,"kind":"label","rect":[12,8,w - 24,28],"text":caption,"font":font,"text_size":18,"color":[0,0,0,0]}},
            {"op":"put","widget":{"id":INPUT_PANEL + 4,"parent":INPUT_PANEL,"kind":"label","rect":[12,44,w - 24,48],"text":prompt,"font":font,"text_size":18,"color":[0,0,0,0]}},
            {"op":"put","widget":{"id":INPUT_FIELD,"parent":INPUT_PANEL,"kind":"text_field","rect":[12,100,w - 24,36],"text":default,"max_length":max,"font":font,"text_size":20}},
            {"op":"put","widget":{"id":INPUT_OK,"parent":INPUT_PANEL,"kind":"button","rect":[w - 112,150,100,36],"text":"OK","font":font,"text_size":18}},
            {"op":"focus","id":INPUT_FIELD}
        ]});
        h.submit_engine(c, 1, &serde_json::to_vec(&ops)?)?;
        Ok(())
    }

    /// The committed text once OK is activated; the box is removed.
    pub fn poll_input(h: &mut dyn HostServices, c: ClientId) -> Result<Option<String>> {
        let value: Value = serde_json::from_slice(&h.query_engine(c, EngineQuery::UiInteraction(INPUT_OK))?)?;
        if value.is_null() || value["activated"] != true {
            return Ok(None);
        }
        let field: Value = serde_json::from_slice(&h.query_engine(c, EngineQuery::UiWidget(INPUT_FIELD))?)?;
        let text = field["text"].as_str().unwrap_or("").to_owned();
        h.submit_engine(c, 1, &serde_json::to_vec(&json!({"ui":[{"op":"remove","id":INPUT_PANEL}]}))?)?;
        Ok(Some(text))
    }

    pub fn poll(&self, h: &mut dyn HostServices, c: ClientId) -> Result<Option<u32>> {
        let events: Vec<Value> =
            serde_json::from_slice(&h.query_engine(c, EngineQuery::DialogEvents)?)?;
        for e in events {
            if e["kind"] == "dialog_result"
                && e["widget"]["id"] == DIALOG
                && e["widget"]["owner"] == c.0
            {
                let n = e["value"].as_f64().context("missing YST dialog result")?;
                let count = if self.labels.is_empty() { 1 + u32::from(self.yes_no) } else { self.labels.len() as u32 };
                ensure!(n >= 1. && n <= f64::from(count), "invalid YST dialog result");
                return Ok(Some(n as u32));
            }
        }
        Ok(None)
    }
}
