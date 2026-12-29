// SPDX-License-Identifier: MPL-2.0
//! WC_TREEVIEWW (win32dialog d2c94f61). Handles identify nodes within one
//! tree, independent of which rows are materialized in the dialog.
use super::*;
use std::collections::BTreeMap;
const ROOT: u32 = 0xffff0000;
const FIRST: u32 = 0xffff0001;
const LAST: u32 = 0xffff0002;
const SORT: u32 = 0xffff0003;
#[derive(Default)]
struct Node {
    parent: u32,
    children: Vec<u32>,
    label: String,
    state: u32,
    image: u32,
    selected_image: u32,
    param: u32,
    hint: u32,
}
#[derive(Default)]
pub(in crate::edit_dialog) struct Tree {
    nodes: BTreeMap<u32, Node>,
    visible: Vec<u32>,
    seq: u32,
    caret: u32,
    bytes: usize,
    indent: Option<usize>,
    pub(in crate::edit_dialog) change: Option<Vec<i64>>,
}
impl Tree {
    fn select(&mut self, key: u32) {
        if let Some(n) = self.nodes.get_mut(&self.caret) {
            n.state &= !2
        }
        self.caret = key;
        if key != 0 {
            self.nodes.get_mut(&key).unwrap().state |= 2;
        }
    }
    fn item(&self, k: u32) -> [i64; 10] {
        if k == 0 {
            return [0; 10];
        }
        let n = &self.nodes[&k];
        [
            0x1e,
            k.into(),
            n.state.into(),
            0xffffffff,
            0,
            0,
            n.image.into(),
            n.selected_image.into(),
            0,
            n.param.into(),
        ]
    }
    fn drop_branch(&mut self, key: u32) {
        let mut queue = vec![key];
        while let Some(k) = queue.pop() {
            if k == self.caret {
                self.caret = 0
            }
            if let Some(n) = self.nodes.remove(&k) {
                self.bytes -= n.label.len();
                queue.extend(n.children)
            }
        }
    }
    fn expand_path(&mut self, k: u32) {
        let mut current = k;
        while current != 0 {
            let p = self.nodes[&current].parent;
            if p != 0 {
                self.nodes.get_mut(&p).unwrap().state |= 32
            }
            current = p;
        }
    }
    fn next(&self, what: i64, key: u32, top: usize) -> Option<u32> {
        match what {
            0 => self.nodes.get(&0)?.children.first().copied(),
            1 | 2 => {
                let siblings = &self.nodes[&self.nodes.get(&key)?.parent].children;
                let i = siblings.iter().position(|k| *k == key)?;
                siblings
                    .get(if what == 1 { i + 1 } else { i.checked_sub(1)? })
                    .copied()
            }
            3 => Some(self.nodes.get(&key)?.parent),
            4 => self.nodes.get(&key)?.children.first().copied(),
            5 => self.visible.get(top).copied(),
            6 | 7 => {
                let i = self.visible.iter().position(|k| *k == key)?;
                self.visible
                    .get(if what == 6 { i + 1 } else { i.checked_sub(1)? })
                    .copied()
            }
            9 => Some(self.caret),
            10 => self.visible.last().copied(),
            _ => None,
        }
    }
}
fn rebuild(c: &mut Control) {
    let t = c.list.tree.as_mut().unwrap();
    c.items.clear();
    c.list.data.clear();
    c.selected = -1;
    t.visible.clear();
    let mut stack = vec![(0, 0usize)];
    while let Some((k, depth)) = stack.pop() {
        let Some(n) = t.nodes.get(&k) else { continue };
        let expanded = k == 0 || n.state & 32 != 0;
        if k != 0 {
            if t.caret == k {
                c.selected = t.visible.len() as i64;
            }
            t.visible.push(k);
            let prefix = if n.children.is_empty() && n.hint == 0 {
                "  "
            } else if expanded {
                "▾ "
            } else {
                "▸ "
            };
            let offset = (depth.saturating_sub(1) * t.indent.unwrap_or(16) / 8).min(128);
            c.items
                .push(format!("{}{}{}", " ".repeat(offset), prefix, n.label));
            c.list.data.push(Item {
                data: n.param as i32 as i64,
                ..Default::default()
            });
        }
        if expanded {
            stack.extend(n.children.iter().rev().map(|&child| (child, depth + 1)))
        }
    }
    c.list.top = c.list.top.min(limit(c));
    c.dirty = true;
}
pub(super) fn click(c: &mut Control, index: usize) {
    let t = c.list.tree.as_mut().unwrap();
    let k = t.visible[index];
    let old = t.item(t.caret);
    t.select(k);
    let n = t.nodes.get_mut(&k).unwrap();
    if !n.children.is_empty() {
        n.state ^= 32
    }
    t.change = Some(
        [1].into_iter()
            .chain(old)
            .chain(t.item(k))
            .chain([0, 0])
            .collect(),
    );
    rebuild(c);
}
pub(in crate::edit_dialog) fn message(
    rt: &mut Rt,
    h: ObjectHandle,
    id: i64,
    msg: i64,
    w: i64,
    l: i64,
) -> Result<Variant> {
    let insert = matches!(msg, 0x1100 | 0x1132);
    let get = matches!(msg, 0x110c | 0x113e);
    let ansi = matches!(msg, 0x1100 | 0x110c | 0x110d);
    let mut fields = if insert || get || matches!(msg, 0x110d | 0x113f) {
        blob::fields(rt, l)?
    } else {
        vec![]
    };
    let start = if insert { 2 } else { 0 };
    let mut text = String::new();
    if insert || get || matches!(msg, 0x110d | 0x113f) {
        if fields.len() < start + 10 {
            return Err(TjsError::runtime("short TVITEM"));
        }
        if fields[start] & 1 != 0 && !get {
            text = blob::string_field(rt, l, fields[start + 4], ansi)?;
        }
    }
    let c = control(rt, h, id).ok_or_else(TjsError::invalid_param)?;
    let top = c.list.top;
    let page = capacity(c);
    let t = c.list.tree.as_mut().unwrap();
    t.nodes.entry(0).or_default();
    let key = l as u32;
    let mut result = 1;
    let mut show = None;
    match msg {
        0x1100 | 0x1132 | 0x110c | 0x110d | 0x113e | 0x113f => {
            let (header, a) = fields.split_at_mut(start);
            let mask = a[0];
            let mut k = a[1];
            if insert {
                if t.nodes.len() > 4096
                    || text.len() > 65536
                    || t.bytes + text.len() > 8 * 1024 * 1024
                {
                    return Ok(I(0));
                }
                let p = if header[0] == ROOT { 0 } else { header[0] };
                let Some(parent) = t.nodes.get(&p) else {
                    return Ok(I(0));
                };
                let pos = match header[1] {
                    FIRST => 0,
                    LAST | 0 => parent.children.len(),
                    SORT => parent
                        .children
                        .iter()
                        .position(|k| t.nodes[k].label > text)
                        .unwrap_or(parent.children.len()),
                    s => match parent.children.iter().position(|&v| v == s) {
                        Some(i) => i + 1,
                        None => return Ok(I(0)),
                    },
                };
                if t.seq >= 0x7fffffff {
                    return Ok(I(0));
                }
                t.seq += 1;
                k = t.seq;
                result = k as i64;
                t.nodes.get_mut(&p).unwrap().children.insert(pos, k);
                t.nodes.insert(
                    k,
                    Node {
                        parent: p,
                        ..Default::default()
                    },
                );
            }
            if k == 0 {
                return Ok(I(0));
            }
            let Some(n) = t.nodes.get_mut(&k) else {
                return Ok(I(0));
            };
            if get {
                if mask & 8 != 0 {
                    a[2] = n.state & a[3]
                }
                if mask & 2 != 0 {
                    a[6] = n.image
                }
                if mask & 32 != 0 {
                    a[7] = n.selected_image
                }
                if mask & 64 != 0 {
                    a[8] = if n.children.is_empty() { n.hint } else { 1 }
                }
                if mask & 4 != 0 {
                    a[9] = n.param
                }
                let label = n.label.clone();
                view::put(rt, l, &fields)?;
                if mask & 1 != 0 {
                    blob::put_field(rt, l, 16, fields[4], fields[5], ansi, &label)?;
                }
                return Ok(I(1));
            }
            if mask & 1 != 0 {
                let bytes = t.bytes - n.label.len() + text.len();
                if text.len() > 65536 || bytes > 8 * 1024 * 1024 {
                    return Ok(I(0));
                }
                t.bytes = bytes;
                n.label = text;
            }
            if mask & 2 != 0 {
                n.image = a[6]
            }
            if mask & 32 != 0 {
                n.selected_image = a[7]
            }
            if mask & 64 != 0 {
                n.hint = a[8]
            }
            if mask & 4 != 0 {
                n.param = a[9]
            }
            if mask & 8 != 0 {
                n.state = (n.state & !a[3]) | (a[2] & a[3]);
                if a[3] & 2 != 0 {
                    if n.state & 2 != 0 {
                        t.select(k)
                    } else if t.caret == k {
                        t.select(0)
                    }
                }
            }
        }
        0x1101 => {
            if key == 0 || key == ROOT {
                t.drop_branch(0);
                t.nodes.entry(0).or_default();
            } else if let Some(n) = t.nodes.get(&key) {
                let parent = n.parent;
                t.nodes
                    .get_mut(&parent)
                    .unwrap()
                    .children
                    .retain(|&v| v != key);
                t.drop_branch(key);
            } else {
                return Ok(I(0));
            }
        }
        0x1102 if key != 0 => {
            let Some(node) = t.nodes.get_mut(&key) else {
                return Ok(I(0));
            };
            match w & 3 {
                1 => node.state &= !32,
                2 => node.state |= 32,
                3 => node.state ^= 32,
                _ => return Ok(I(0)),
            }
            if w & 0x8003 == 0x8001 {
                for child in std::mem::take(&mut node.children) {
                    t.drop_branch(child)
                }
            }
        }
        0x1105 => return Ok(I((t.nodes.len() - 1) as i64)),
        0x1106 => return Ok(I(t.indent.unwrap_or(16) as i64)),
        0x1107 => t.indent = Some(w.clamp(0, 512) as usize),
        0x110a => return Ok(I(t.next(w, key, top).unwrap_or(0).into())),
        0x110b if w == 9 && t.nodes.contains_key(&key) => {
            t.select(key);
            t.expand_path(key);
            show = Some(key)
        }
        0x110b if w == 5 && t.nodes.contains_key(&key) => {
            t.expand_path(key);
            show = Some(key)
        }
        0x1110 => return Ok(I(page as i64)),
        0x1113 => {
            let p = if key == ROOT { 0 } else { key };
            let Some(node) = t.nodes.get(&p) else {
                return Ok(I(0));
            };
            let mut children = node.children.clone();
            children.sort_by(|a, b| t.nodes[a].label.cmp(&t.nodes[b].label));
            t.nodes.get_mut(&p).unwrap().children = children;
        }
        0x1114 if key != 0 && t.nodes.contains_key(&key) => {
            t.expand_path(key);
            show = Some(key)
        }
        0x111b => {
            result = c.list.height as i64;
            c.list.height = if w as i32 == -1 {
                22
            } else {
                w.clamp(1, 512) as usize
            }
        }
        0x111c => return Ok(I(c.list.height as i64)),
        0x1127 => {
            return Ok(I(
                (t.nodes.get(&(w as u32)).map_or(0, |n| n.state) & key).into()
            ));
        }
        _ => return Ok(I(0)),
    }
    rebuild(c);
    if let Some(key) = show
        && let Some(i) = c
            .list
            .tree
            .as_ref()
            .unwrap()
            .visible
            .iter()
            .position(|k| *k == key)
    {
        if msg == 0x110b && w == 5 {
            c.list.top = i.min(limit(c))
        } else {
            reveal(c, i)
        }
    }
    Ok(I(result))
}
