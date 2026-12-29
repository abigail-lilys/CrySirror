// SPDX-License-Identifier: MPL-2.0
//! Linux Mono UIElements.VisualManager. Opaque manager identities are local to a
//! single CLR domain. No guest IntPtr is treated as a host address.
use super::{
    R, Runtime, Shared, Value,
    binding_spans::Allocator,
    extras::{get_field, put_fields},
    managed_utf16, matches_static_icall,
};
use crate::native::{host, lock};
use crysirror_dotnet::clr::{TypeHandle, metadata::TypeSig, runtime::MethodKey};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use crysirror_dotnet::clr::{heap::RootedObject, value::ManagedByRef};
const STORE: &str = "UnityEngine.UIElements.VisualNodeClassNameStore";
const CALLBACKS: [(&str, &str); 5] = [
    (
        "SetHierarchyChangedCallback",
        "NativeHierarchyChangedDelegate",
    ),
    ("SetVersionChangedCallback", "NativeVersionChangedDelegate"),
    ("SetBlurCallback", "NativeVisualNodeDelegate"),
    ("SetChildAddedCallback", "NativeVisualNodeChildDelegate"),
    ("SetChildRemovedCallback", "NativeVisualNodeChildDelegate"),
];

#[derive(Default)]
struct Names {
    names: Vec<String>,
    ids: HashMap<String, i32>,
}
impl Names {
    fn insert(&mut self, s: &str) -> R<i32> {
        if let Some(id) = self.ids.get(s) {
            return Ok(*id);
        }
        let id = i32::try_from(self.names.len() + 1).map_err(|_| host("UI class name capacity"))?;
        self.names.push(s.to_owned());
        self.ids.insert(s.to_owned(), id);
        Ok(id)
    }
}

mod buffers;
const OWNER: &str = "UnityEngine.UIElements.VisualManager";
const NODE: &str = "UnityEngine.UIElements.VisualNodeHandle";
const PANEL: &str = "UnityEngine.UIElements.VisualPanelHandle";
const PROFILES: &[(&str, u128)] = &[
    ("2023.2.22f1", 0x40de5a0b46898a4cb458481761b663a8),
    ("6000.0.85f2", 0x7eaca36fffe7d849b44fba1d74cf51af),
    ("6000.1.17f1", 0xe6cede2fe3bd4544b81d209f46965578),
    ("6000.2.15f1", 0x00e8b5235bd8b349a937ac5ba82020b3),
    ("6000.3.30f1", 0xc9a2b86b316b3a468251e37c0a709174),
    ("6000.4.12f1", 0x5e2f4efe87393c4796d558cd5c0d9288),
];

#[derive(Default)]
struct Domain {
    serial: i32,
    managers: HashMap<isize, Tree>,
    stores: HashMap<isize, Names>,
}
#[derive(Default)]
struct Tree {
    buffers: buffers::Buffers,
    version: i32,
    last: i32,
    nodes: HashMap<i32, Node>,
    panels: HashMap<i32, i32>,
    callbacks: [Option<RootedObject>; 5],
    events: Vec<Event>,
}
#[derive(Default)]
struct Node {
    parent: i32,
    children: Vec<i32>,
    panel: i32,
    name: String,
    classes: Vec<i32>,
    disabled: bool,
    callback_interest: i32,
    pseudo: i32,
    hints: i32,
    direction: i32,
    local_direction: i32,
}
struct Event {
    kind: usize,
    id: i32,
    detail: i32,
}
impl Event {
    fn invoke(
        &self,
        vm: &mut Runtime,
        ty: &TypeHandle,
        ptr: isize,
        callback: RootedObject,
    ) -> R<()> {
        let mut roots = Vec::new();
        let mut boxed = |vm: &mut Runtime, id: i32| -> R<Value> {
            let blank = vm.default_value(ty)?;
            let obj = vm.box_value(blank, ty)?.as_object()?;
            roots.push(vm.root(obj)?);
            let value = Value::ByRef(ManagedByRef::Boxed(obj));
            put_fields(
                vm,
                &value,
                &[
                    ("m_Id", Value::I32(id)),
                    ("m_Version", Value::I32(ptr as i32)),
                ],
            )?;
            Ok(value)
        };
        let mut args = vec![Value::NativeInt(ptr), boxed(vm, self.id)?];
        match self.kind {
            0 | 1 => args.push(Value::I32(self.detail)),
            3 | 4 => args.push(boxed(vm, self.detail)?),
            _ => {}
        }
        vm.call_delegate(callback.object(), &args)?;
        Ok(())
    }
}
const ROOT: i32 = 1;
impl Node {
    fn add_class(&mut self, id: i32) -> bool {
        if self.classes.contains(&id) {
            return false;
        }
        self.classes.push(id);
        true
    }
    fn remove_class(&mut self, id: i32) -> bool {
        if let Some(index) = self.classes.iter().position(|&x| x == id) {
            self.classes.remove(index);
            true
        } else {
            false
        }
    }
}
impl Tree {
    fn new(version: i32) -> Self {
        Self {
            version,
            last: ROOT,
            nodes: HashMap::from([(ROOT, Node::default())]),
            ..Default::default()
        }
    }
    // 2023.2 Linux player: InsertChildAtIndex +0x30e, RemoveChildAtIndex
    // +0xfe, ClearChildren +0x113. Hierarchy/version require a live panel;
    // child callbacks use the parent's VisualNodeData.CallbackInterest.
    fn notify(&mut self, kind: usize, id: i32, detail: i32) {
        if self.callbacks[kind].is_none() {
            return;
        }
        let Some(n) = self.nodes.get(&id) else { return };
        let active = match kind {
            0 | 1 => n.panel != 0,
            2 => self.callbacks[1].is_some(),
            3 => n.callback_interest & 1 != 0,
            4 => n.callback_interest & 2 != 0,
            _ => false,
        };
        if active {
            self.events.push(Event { kind, id, detail })
        }
    }
    fn child_event(&mut self, parent: i32, child: i32, remove: bool, bulk: bool) {
        self.notify(0, child, i32::from(remove));
        self.notify(1, child, 4);
        if !bulk {
            self.notify(1, parent, 4);
        }
        self.notify(if remove { 4 } else { 3 }, parent, child);
    }
    fn next(&mut self) -> R<i32> {
        self.last = self
            .last
            .checked_add(1)
            .ok_or_else(|| host("visual handle limit"))?;
        Ok(self.last)
    }
    fn detach(&mut self, child: i32) -> bool {
        let Some(node) = self.nodes.get_mut(&child) else {
            return false;
        };
        let parent = std::mem::take(&mut node.parent);
        if parent == 0 {
            return false;
        }
        self.nodes
            .get_mut(&parent)
            .unwrap()
            .children
            .retain(|&i| i != child);
        self.child_event(parent, child, true, false);
        true
    }
    fn clear(&mut self, id: i32) -> bool {
        let Some(node) = self.nodes.get_mut(&id) else {
            return false;
        };
        let children = std::mem::take(&mut node.children);
        if children.is_empty() {
            return false;
        }
        for child in children {
            self.nodes.get_mut(&child).unwrap().parent = 0;
            self.child_event(id, child, true, true);
        }
        self.notify(1, id, 4);
        true
    }
    fn attach(&mut self, parent: i32, child: i32, index: Option<usize>) -> bool {
        let Some(node) = self.nodes.get(&parent) else {
            return false;
        };
        if child == ROOT
            || !self.nodes.contains_key(&child)
            || index.is_some_and(|i| i > node.children.len())
        {
            return false;
        }
        let mut cursor = parent;
        while cursor != 0 {
            if cursor == child {
                return false;
            }
            cursor = self.nodes[&cursor].parent;
        }
        if self.nodes[&child].parent == parent && index.is_none() {
            return false;
        }
        self.detach(child);
        let list = &mut self.nodes.get_mut(&parent).unwrap().children;
        list.insert(index.unwrap_or(list.len()).min(list.len()), child);
        self.nodes.get_mut(&child).unwrap().parent = parent;
        self.child_event(parent, child, false, false);
        true
    }
    fn remove(&mut self, id: i32) -> bool {
        if id == ROOT || !self.nodes.contains_key(&id) {
            return false;
        }
        self.detach(id);
        self.clear(id);
        self.nodes.remove(&id);
        for p in self.panels.values_mut() {
            if *p == id {
                *p = 0
            }
        }
        true
    }
    fn read(&self, vm: &Runtime, v: &Value, ty: &TypeHandle) -> R<i32> {
        let val = managed_utf16::typed_referenced_value(vm, v, ty)?;
        let id = get_field(vm, &val, "m_Id")?.as_i32()?;
        let version = get_field(vm, &val, "m_Version")?.as_i32()?;
        Ok(if id == 0 && version == 0 {
            0
        } else if version == self.version && id > 0 {
            id
        } else {
            -1
        })
    }
    fn output(&self, vm: &mut Runtime, arg: &Value, ty: &TypeHandle, id: i32) -> R<Option<Value>> {
        managed_utf16::typed_referenced_value(vm, arg, ty)?;
        put_fields(
            vm,
            arg,
            &[
                ("m_Id", Value::I32(id)),
                (
                    "m_Version",
                    Value::I32(if id == 0 { 0 } else { self.version }),
                ),
            ],
        )?;
        Ok(None)
    }
}

#[derive(Clone)]
struct Types {
    node: TypeHandle,
    panel: TypeHandle,
    span: TypeHandle,
    alloc: Allocator,
}
fn boolean(b: bool) -> R<Option<Value>> {
    Ok(Some(Value::I32(i32::from(b))))
}

impl Domain {
    fn call(&mut self, t: &Types, vm: &mut Runtime, op: &str, a: &[Value]) -> R<Option<Value>> {
        if op == "Internal_Create" {
            self.serial = self
                .serial
                .checked_add(1)
                .ok_or_else(|| host("visual manager limit"))?;
            let ptr = self.serial as isize;
            self.managers.insert(ptr, Tree::new(self.serial));
            self.stores.insert(-ptr, Names::default());
            return Ok(Some(Value::NativeInt(ptr)));
        }
        let ptr = a[0].as_native_int()?;
        if op == "Internal_Destroy" {
            self.managers
                .remove(&ptr)
                .ok_or_else(|| host("unknown VisualManager"))?;
            self.stores.remove(&ptr.wrapping_neg());
            return Ok(None);
        }
        let m = self
            .managers
            .get_mut(&ptr)
            .ok_or_else(|| host("invalid VisualManager"))?;
        if let Some(slot) = CALLBACKS.iter().position(|c| c.0 == op) {
            let raw = a[1].as_native_int()?;
            m.callbacks[slot] = if raw == 0 {
                None
            } else {
                let ty =
                    vm.find_type(t.node.assembly, &format!("{OWNER}+{}", CALLBACKS[slot].1))?;
                Some(vm.root(vm.game_callback(raw, &ty)?)?)
            };
            return Ok(None);
        }
        match op {
            "GetClassNameStore" => return Ok(Some(Value::NativeInt(-ptr))),
            "NodeCount" => return Ok(Some(Value::I32(m.nodes.len() as i32 - 1))),
            "PanelCount" => return Ok(Some(Value::I32(m.panels.len() as i32))),
            "get_Root" => return m.output(vm, &a[1], &t.node, ROOT),
            "AddNode" | "AddPanel" => {
                let id = m.next()?;
                let node = op == "AddNode";
                m.output(vm, &a[1], if node { &t.node } else { &t.panel }, id)?;
                if node {
                    m.nodes.insert(id, Node::default());
                } else {
                    m.panels.insert(id, 0);
                }
                return Ok(None);
            }
            "ClearPanels" => {
                m.panels.clear();
                for n in m.nodes.values_mut() {
                    n.panel = 0
                }
                return Ok(None);
            }
            "ClearNodes" => {
                m.nodes.clear();
                m.nodes.insert(ROOT, Node::default());
                for p in m.panels.values_mut() {
                    *p = 0
                }
                return Ok(None);
            }
            "ContainsPanel" | "RemovePanel" | "GetRootContainer" | "SetRootContainer" => {
                let id = m.read(vm, &a[1], &t.panel)?;
                if op == "ContainsPanel" {
                    return boolean(m.panels.contains_key(&id));
                }
                if op == "RemovePanel" {
                    if m.panels.remove(&id).is_none() {
                        return boolean(false);
                    }
                    for n in m.nodes.values_mut() {
                        if n.panel == id {
                            n.panel = 0
                        }
                    }
                    return boolean(true);
                }
                if op == "GetRootContainer" {
                    let root = *m
                        .panels
                        .get(&id)
                        .ok_or_else(|| host("invalid visual panel"))?;
                    return m.output(vm, &a[2], &t.node, root);
                }
                let root = m.read(vm, &a[2], &t.node)?;
                if root != 0 && !m.nodes.contains_key(&root) {
                    return boolean(false);
                }
                let Some(p) = m.panels.get_mut(&id) else {
                    return boolean(false);
                };
                *p = root;
                return boolean(true);
            }
            _ => {}
        }
        let id = m.read(vm, &a[1], &t.node)?;
        if op == "ContainsNode" {
            return boolean(m.nodes.contains_key(&id));
        }
        if op == "RemoveNode" {
            return boolean(m.remove(id));
        }
        let n = m
            .nodes
            .get(&id)
            .ok_or_else(|| host("invalid visual node"))?;
        match op {
            "GetChildrenCount" => return Ok(Some(Value::I32(n.children.len() as i32))),
            "GetParent" => return m.output(vm, &a[2], &t.node, n.parent),
            "GetPanel" => return m.output(vm, &a[2], &t.panel, n.panel),
            "SetPanel" => {
                let panel = m.read(vm, &a[2], &t.panel)?;
                if panel != 0 && !m.panels.contains_key(&panel) {
                    return Err(host("invalid visual panel"));
                }
                m.nodes.get_mut(&id).unwrap().panel = panel;
            }
            "AddChild" | "InsertChildAtIndex" | "RemoveChild" | "IndexOfChild" => {
                let child = m.read(vm, a.last().unwrap(), &t.node)?;
                let pos = n.children.iter().position(|&i| i == child);
                if op == "IndexOfChild" {
                    return Ok(Some(Value::I32(pos.map_or(-1, |i| i as i32))));
                }
                if op == "RemoveChild" {
                    return boolean(pos.is_some() && m.detach(child));
                }
                let index = if op == "InsertChildAtIndex" {
                    Some(a[2].as_i32()? as usize)
                } else {
                    None
                };
                return boolean(m.attach(id, child, index));
            }
            "RemoveChildAtIndex" => {
                let Some(&child) = n.children.get(a[2].as_i32()? as usize) else {
                    return boolean(false);
                };
                return boolean(m.detach(child));
            }
            "ClearChildren" => return boolean(m.clear(id)),
            "RemoveFromParent" => return boolean(m.detach(id)),
            "GetName" => t.alloc.write_string(vm, &a[2], &n.name)?,
            "SetName" | "AddToClassList" | "RemoveFromClassList" | "ClassListContains" => {
                let text = managed_utf16::read(vm, &a[2], &t.span, 1 << 20)?.unwrap_or_default();
                let node = m.nodes.get_mut(&id).unwrap();
                if op == "SetName" {
                    if node.name != text {
                        node.name = text;
                        m.notify(1, id, 16);
                    }
                } else if text.is_empty() {
                    return boolean(false);
                } else {
                    let names = self.stores.get_mut(&-ptr).unwrap();
                    let class = if op == "AddToClassList" {
                        names.insert(&text)?
                    } else if let Some(&class) = names.ids.get(&text) {
                        class
                    } else {
                        return boolean(false);
                    };
                    let changed = match op {
                        "AddToClassList" => node.add_class(class),
                        "RemoveFromClassList" => node.remove_class(class),
                        _ => return boolean(node.classes.contains(&class)),
                    };
                    if changed {
                        m.notify(1, id, 16)
                    }
                    return boolean(changed);
                }
            }
            "ClearClassList" => {
                let classes = &mut m.nodes.get_mut(&id).unwrap().classes;
                let changed = !classes.is_empty();
                classes.clear();
                if changed {
                    m.notify(1, id, 16)
                }
                return boolean(changed);
            }
            "IsEnabled" => return boolean(!n.disabled),
            "IsEnabledInHierarchy" => {
                let mut cursor = id;
                while cursor != 0 {
                    let node = &m.nodes[&cursor];
                    if node.disabled {
                        return boolean(false);
                    }
                    cursor = node.parent;
                }
                return boolean(true);
            }
            "SetEnabled" => {
                let disabled = a[2].as_i32()? == 0;
                if n.disabled == disabled {
                    return Ok(None);
                }
                m.nodes.get_mut(&id).unwrap().disabled = disabled;
                let mut stack = vec![id];
                while let Some(key) = stack.pop() {
                    let node = &m.nodes[&key];
                    let off = node.disabled
                        || (node.parent != 0 && m.nodes[&node.parent].pseudo & 0x20 != 0);
                    if off == (node.pseudo & 0x20 != 0) {
                        continue;
                    }
                    stack.extend(node.children.iter().rev().copied());
                    let node = m.nodes.get_mut(&key).unwrap();
                    let changed = if off && node.disabled {
                        let class = self
                            .stores
                            .get_mut(&-ptr)
                            .unwrap()
                            .insert("unity-disabled")?;
                        node.add_class(class)
                    } else {
                        self.stores[&-ptr]
                            .ids
                            .get("unity-disabled")
                            .is_some_and(|&class| node.remove_class(class))
                    };
                    node.pseudo = (node.pseudo & !0x20) | if off { 0x20 } else { 0 };
                    if changed {
                        m.notify(1, key, 16)
                    }
                    if off {
                        m.notify(2, key, 0)
                    }
                }
            }
            "SetPseudoStates" => m.nodes.get_mut(&id).unwrap().pseudo = a[2].as_i32()?,
            "SetRenderHints" => {
                let value = a[2].as_i32()?;
                if value != n.hints {
                    m.nodes.get_mut(&id).unwrap().hints = value;
                    m.notify(1, id, 0x4000)
                }
            }
            "SetLanguageDirection" => m.nodes.get_mut(&id).unwrap().direction = a[2].as_i32()?,
            "SetLocalLanguageDirection" => {
                m.nodes.get_mut(&id).unwrap().local_direction = a[2].as_i32()?
            }
            "GetPseudoStates" => return Ok(Some(Value::I32(n.pseudo))),
            "GetRenderHints" => return Ok(Some(Value::I32(n.hints))),
            "GetLanguageDirection" => return Ok(Some(Value::I32(n.direction))),
            "GetLocalLanguageDirection" => return Ok(Some(Value::I32(n.local_direction))),
            _ => return Err(host("unknown VisualManager operation")),
        }
        Ok(None)
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, allocator: Option<&Allocator>) {
    let Some(alloc) = allocator.cloned() else {
        return;
    };
    let Some((asm, _)) = vm.assemblies().find(|(_, a)| {
        a.name == "UnityEngine.UIElementsModule"
            && PROFILES.contains(&(
                e.unity_version.as_str(),
                u128::from_be_bytes(a.module_version_id),
            ))
    }) else {
        return;
    };
    let (Ok(owner), Ok(node), Ok(panel)) = (
        vm.find_type(asm, OWNER),
        vm.find_type(asm, NODE),
        vm.find_type(asm, PANEL),
    ) else {
        return;
    };
    let Some(raw) = vm
        .find_method(asm, OWNER, "SetName_Injected", 3)
        .ok()
        .and_then(|m| {
            vm.assembly(asm)
                .ok()?
                .method(m.token)
                .ok()?
                .signature
                .params
                .get(2)
                .cloned()
        })
    else {
        return;
    };
    let Some((span_sig, span)) = managed_utf16::parameter(vm, asm, &raw) else {
        return;
    };
    let types = Types {
        node,
        panel,
        span,
        alloc,
    };
    let domain = Arc::new(Mutex::new(Domain::default()));
    use TypeSig::{Bool, ByRef, I, I4, ValueType, Void};
    let n = ByRef(Box::new(ValueType(types.node.token)));
    let p = ByRef(Box::new(ValueType(types.panel.token)));
    let mut methods = vec![
        ("GetChildrenPtr", vec![I, n.clone()], I),
        ("GetPropertyPtr", vec![I, I4], I),
        (
            "GetPanelDataPtr",
            vec![I, p.clone()],
            TypeSig::Ptr(Box::new(Void)),
        ),
        ("Internal_Create", vec![], I),
        ("Internal_Destroy", vec![I], Void),
        ("get_Root", vec![I, n.clone()], Void),
        ("GetClassNameStore", vec![I], I),
        ("NodeCount", vec![I], I4),
        ("PanelCount", vec![I], I4),
        ("AddNode", vec![I, n.clone()], Void),
        ("AddPanel", vec![I, p.clone()], Void),
        ("ClearNodes", vec![I], Void),
        ("ClearPanels", vec![I], Void),
        ("RemovePanel", vec![I, p.clone()], Bool),
        ("ContainsPanel", vec![I, p.clone()], Bool),
        ("GetRootContainer", vec![I, p.clone(), n.clone()], Void),
        ("SetRootContainer", vec![I, p.clone(), n.clone()], Bool),
        ("GetPanel", vec![I, n.clone(), p.clone()], Void),
        ("SetPanel", vec![I, n.clone(), p.clone()], Void),
        ("GetChildrenCount", vec![I, n.clone()], I4),
        ("GetParent", vec![I, n.clone(), n.clone()], Void),
        ("IndexOfChild", vec![I, n.clone(), n.clone()], I4),
        ("AddChild", vec![I, n.clone(), n.clone()], Bool),
        ("RemoveChild", vec![I, n.clone(), n.clone()], Bool),
        (
            "InsertChildAtIndex",
            vec![I, n.clone(), I4, n.clone()],
            Bool,
        ),
        ("RemoveChildAtIndex", vec![I, n.clone(), I4], Bool),
        ("SetEnabled", vec![I, n.clone(), Bool], Void),
        ("GetName", vec![I, n.clone(), span_sig.clone()], Void),
        ("SetName", vec![I, n.clone(), span_sig.clone()], Void),
    ];
    for op in [
        "RemoveNode",
        "ContainsNode",
        "ClearChildren",
        "RemoveFromParent",
        "ClearClassList",
        "IsEnabled",
        "IsEnabledInHierarchy",
    ] {
        methods.push((op, vec![I, n.clone()], Bool));
    }
    for op in ["AddToClassList", "RemoveFromClassList", "ClassListContains"] {
        methods.push((op, vec![I, n.clone(), span_sig.clone()], Bool));
    }
    let mut enums = Vec::new();
    for (get, set, ty) in [
        (
            "GetPseudoStates",
            "SetPseudoStates",
            "UnityEngine.UIElements.PseudoStates",
        ),
        (
            "GetRenderHints",
            "SetRenderHints",
            "UnityEngine.UIElements.RenderHints",
        ),
        (
            "GetLanguageDirection",
            "SetLanguageDirection",
            "UnityEngine.UIElements.LanguageDirection",
        ),
        (
            "GetLocalLanguageDirection",
            "SetLocalLanguageDirection",
            "UnityEngine.UIElements.LanguageDirection",
        ),
    ] {
        let Ok(handle) = vm.find_type(asm, ty) else {
            continue;
        };
        let sig = ValueType(handle.token);
        enums.push((sig.clone(), ty));
        methods.push((get, vec![I, n.clone()], sig.clone()));
        methods.push((set, vec![I, n.clone(), sig], Void));
    }
    for (op, _) in CALLBACKS {
        methods.push((op, vec![I, I], Void));
    }
    install_store(vm, asm, &domain, &types, &span_sig);
    for (op, params, result) in methods {
        let name = if op.starts_with("Internal_") {
            op.to_owned()
        } else {
            format!("{op}_Injected")
        };
        if !vm
            .find_method(asm, OWNER, &name, params.len())
            .and_then(|m| vm.assembly(asm)?.method(m.token))
            .is_ok_and(|m| m.owner == owner.token && matches_static_icall(m, &params, &result))
            || vm.has_any_binding(OWNER, &name, params.len(), true)
        {
            continue;
        }
        let keys = params
            .iter()
            .map(|sig| match sig {
                I => "System.IntPtr",
                I4 => "System.Int32",
                Bool => "System.Boolean",
                x if x == &n => "UnityEngine.UIElements.VisualNodeHandle&",
                x if x == &p => "UnityEngine.UIElements.VisualPanelHandle&",
                x if x == &span_sig => "UnityEngine.Bindings.ManagedSpanWrapper&",
                x => enums.iter().find(|(t, _)| t == x).unwrap().1,
            })
            .collect::<Vec<_>>();
        let domain = domain.clone();
        let types = types.clone();
        vm.bind(MethodKey::new(OWNER, &name, &keys, true), move |vm, a| {
            let ptr = a
                .first()
                .map(Value::as_native_int)
                .transpose()?
                .unwrap_or(0);
            let (result, events) = {
                let mut state = lock(&domain, "visual manager")?;
                let result = state.buffered(&types, vm, op, a);
                let events = state
                    .managers
                    .get_mut(&ptr)
                    .map(|m| std::mem::take(&mut m.events))
                    .unwrap_or_default();
                (result?, events)
            };
            // Never enter IL with the domain mutex held. A callback may
            // unregister another callback, mutate the tree or destroy it.
            for event in events {
                let callback = lock(&domain, "visual manager")?
                    .managers
                    .get(&ptr)
                    .and_then(|m| m.callbacks[event.kind].clone());
                if let Some(callback) = callback {
                    event.invoke(vm, &types.node, ptr, callback)?
                }
            }
            Ok(result)
        });
    }
}

#[cfg(test)]
mod tests;

// Each manager owns a VisualNodeClassNameStore; managed wrappers borrow
// its identity. Standalone stores have their own lifetime. Insert and
// GetClassNameId follow the 2023.2 Linux player at 140cb50 / 140d200.
fn install_store(
    vm: &mut Runtime,
    asm: usize,
    domain: &Arc<Mutex<Domain>>,
    t: &Types,
    span: &TypeSig,
) {
    use TypeSig::{I, I4, Void};
    let Ok(owner) = vm.find_type(asm, STORE) else {
        return;
    };
    for (name, params, ret) in [
        ("Internal_Create", vec![], I),
        ("Internal_Destroy", vec![I], Void),
        ("Insert_Injected", vec![I, span.clone()], I4),
        ("GetClassNameId_Injected", vec![I, span.clone()], I4),
        ("GetClassName_Injected", vec![I, I4, span.clone()], Void),
    ] {
        if !vm
            .find_method(asm, STORE, name, params.len())
            .and_then(|m| vm.assembly(asm)?.method(m.token))
            .is_ok_and(|m| m.owner == owner.token && matches_static_icall(m, &params, &ret))
            || vm.has_any_binding(STORE, name, params.len(), true)
        {
            continue;
        }
        let keys = params
            .iter()
            .map(|sig| match sig {
                I => "System.IntPtr",
                I4 => "System.Int32",
                _ => "UnityEngine.Bindings.ManagedSpanWrapper&",
            })
            .collect::<Vec<_>>();
        let domain = domain.clone();
        let t = t.clone();
        vm.bind(MethodKey::new(STORE, name, &keys, true), move |vm, a| {
            let mut d = lock(&domain, "visual manager")?;
            if name == "Internal_Create" {
                d.serial = d
                    .serial
                    .checked_add(1)
                    .ok_or_else(|| host("class store capacity"))?;
                let id = d.serial as isize;
                d.stores.insert(id, Names::default());
                return Ok(Some(Value::NativeInt(id)));
            }
            let id = a[0].as_native_int()?;
            if name == "Internal_Destroy" {
                if id <= 0 || d.stores.remove(&id).is_none() {
                    return Err(host("unowned class store"));
                }
                return Ok(None);
            }
            let store = d
                .stores
                .get_mut(&id)
                .ok_or_else(|| host("invalid class store"))?;
            if name == "GetClassName_Injected" {
                let index = usize::try_from(a[1].as_i32()?)
                    .ok()
                    .and_then(|i| i.checked_sub(1));
                let text = index
                    .and_then(|i| store.names.get(i))
                    .ok_or_else(|| host("invalid visual class ID"))?;
                t.alloc.write_string(vm, &a[2], text)?;
                return Ok(None);
            }
            let text = managed_utf16::read(vm, &a[1], &t.span, 1 << 20)?.unwrap_or_default();
            let value = if name == "Insert_Injected" {
                store.insert(&text)?
            } else {
                store.ids.get(&text).copied().unwrap_or(-1)
            };
            Ok(Some(Value::I32(value)))
        });
    }
}
