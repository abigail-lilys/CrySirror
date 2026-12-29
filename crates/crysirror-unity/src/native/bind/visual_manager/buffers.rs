// SPDX-License-Identifier: MPL-2.0
//! Managed UIElements keeps a pointer to each property descriptor. Resizing
//! replaces the payload, never the descriptor cached by the managed registry.
//! VisualNodeProperty<T>.Get indexes this payload by handle.Id - 1.
use super::*;

#[derive(Default)]
pub(super) struct Buffers {
    properties: [Column; 6],
    children: HashMap<i32, List>,
    classes: HashMap<i32, List>,
    panels: HashMap<i32, usize>,
}
#[derive(Default)]
struct Column {
    descriptor: usize,
    data: usize,
    stride: usize,
    capacity: usize,
    enabled: Option<usize>,
}
fn handle(id: i32, version: i32) -> [u8; 8] {
    let mut b = [0; 8];
    b[..4].copy_from_slice(&id.to_le_bytes());
    if id != 0 {
        b[4..].copy_from_slice(&version.to_le_bytes());
    }
    b
}
fn word(vm: &mut Runtime, address: usize) -> R<i32> {
    Ok(i32::from_le_bytes(
        vm.read_native(address, 4)?.try_into().unwrap(),
    ))
}
fn free(vm: &mut Runtime, p: &mut usize) -> R<()> {
    if *p != 0 {
        vm.release_domain_storage(*p)?;
        *p = 0;
    }
    Ok(())
}
impl Column {
    fn row(&self, id: i32) -> Option<usize> {
        (id > 0 && id as usize <= self.capacity)
            .then(|| self.data + (id as usize - 1) * self.stride)
    }
    fn grow(&mut self, vm: &mut Runtime, count: usize) -> R<()> {
        if count <= self.capacity || self.descriptor == 0 {
            return Ok(());
        }
        let capacity = count
            .checked_next_power_of_two()
            .ok_or_else(|| host("UI property capacity"))?;
        let size = self
            .stride
            .checked_mul(capacity)
            .ok_or_else(|| host("UI property bytes"))?;
        let addr = vm.allocate_domain_storage(size, 8)?;
        let result = (|| -> R<()> {
            let used = self.capacity * self.stride;
            if used != 0 {
                let prior = vm.read_native(self.data, used)?;
                vm.write_native(addr, &prior)?;
            }
            vm.fill_guest_memory(addr + used, 0, size - used)?;
            vm.write_native(self.descriptor, &addr.to_le_bytes())
        })();
        if let Err(e) = result {
            vm.release_domain_storage(addr)?;
            return Err(e);
        }
        free(vm, &mut self.data)?;
        self.data = addr;
        self.capacity = capacity;
        Ok(())
    }
}
// Both VisualNodeChildrenData and VisualNodeClassData overlay 32 inline
// bytes with an allocated vector. The discriminant is bit 31 at byte 16.
#[derive(Default)]
struct List {
    header: usize,
    heap: usize,
    capacity: usize,
}
impl List {
    fn write(&mut self, vm: &mut Runtime, header: usize, bytes: &[u8], width: usize) -> R<()> {
        let mut image = [0; 32];
        if bytes.len() <= 32 {
            image[..bytes.len()].copy_from_slice(bytes);
            free(vm, &mut self.heap)?;
            self.capacity = 0;
        } else {
            if self.capacity < bytes.len() {
                let cap = bytes
                    .len()
                    .checked_next_power_of_two()
                    .ok_or_else(|| host("UI list capacity"))?;
                let addr = vm.allocate_domain_storage(cap, 8)?;
                free(vm, &mut self.heap)?;
                self.heap = addr;
                self.capacity = cap;
            }
            vm.write_native(self.heap, bytes)?;
            image[..8].copy_from_slice(&self.heap.to_le_bytes());
            image[8..12].copy_from_slice(&((bytes.len() / width) as u32).to_le_bytes());
            image[12..16].copy_from_slice(&((self.capacity / width) as u32).to_le_bytes());
            image[16..20].copy_from_slice(&i32::MIN.to_le_bytes());
        }
        vm.write_native(header, &image)
    }
    fn release(mut self, vm: &mut Runtime) -> R<()> {
        free(vm, &mut self.heap)?;
        free(vm, &mut self.header)
    }
}
impl Buffers {
    fn release(&mut self, vm: &mut Runtime) -> R<()> {
        for x in self.properties.iter_mut() {
            free(vm, &mut x.data)?;
            free(vm, &mut x.descriptor)?;
        }
        for (_, list) in self.children.drain().chain(self.classes.drain()) {
            list.release(vm)?;
        }
        for (_, p) in self.panels.drain() {
            vm.release_domain_storage(p)?;
        }
        Ok(())
    }
}
impl Tree {
    fn property(&mut self, vm: &mut Runtime, t: &Types, index: i32) -> R<usize> {
        // Registration order in VisualManager.Initialize, checked against
        // each UIElementsModule. Let the guest runtime determine sizeof(T).
        let name = [
            "VisualNodeData",
            "VisualNodePseudoStateData",
            "VisualNodeClassData",
            "VisualNodeRenderData",
            "VisualNodeTextData",
            "VisualNodeImguiData",
        ]
        .get(index as usize)
        .ok_or_else(|| host("UI property index"))?;
        let c = &mut self.buffers.properties[index as usize];
        if c.descriptor == 0 {
            let ty = vm.find_type(t.node.assembly, &format!("UnityEngine.UIElements.{name}"))?;
            c.stride = vm
                .unmanaged_size(&ty)?
                .filter(|n| *n > 0)
                .ok_or_else(|| host("UI property layout"))?;
            if index == 0 {
                for field in vm.instance_fields(&ty)? {
                    if vm.assembly(ty.assembly)?.field(field.token)?.name == "Enabled" {
                        c.enabled = vm.field_native_offset(&field)?;
                    }
                }
                if c.enabled.is_none_or(|n| n >= c.stride || n < 24) {
                    return Err(host("VisualNodeData.Enabled offset"));
                }
            }
            if c.stride < [24, 12, 32, 4, 8, 8][index as usize] {
                return Err(host("UI property stride"));
            }
            c.descriptor = vm.allocate_domain_storage(8, 8)?;
        }
        if c.capacity == 0 {
            c.grow(vm, self.last as usize)?;
            for id in self.nodes.keys().copied().collect::<Vec<_>>() {
                self.write_node(vm, id)?;
            }
        }
        Ok(self.buffers.properties[index as usize].descriptor)
    }
    fn write_node(&mut self, vm: &mut Runtime, id: i32) -> R<()> {
        let Some(n) = self.nodes.get(&id) else {
            return Ok(());
        };
        for (i, c) in self.buffers.properties.iter_mut().enumerate() {
            c.grow(vm, id as usize)?;
            let Some(p) = c.row(id) else { continue };
            match i {
                0 => {
                    vm.write_native(p, &handle(n.panel, self.version))?;
                    vm.write_native(p + 20, &n.callback_interest.to_le_bytes())?;
                    vm.write_native(p + c.enabled.unwrap(), &[u8::from(!n.disabled)])?;
                }
                1 => vm.write_native(p, &n.pseudo.to_le_bytes())?,
                2 => {
                    let bytes: Vec<_> = n.classes.iter().flat_map(|x| x.to_le_bytes()).collect();
                    self.buffers
                        .classes
                        .entry(id)
                        .or_default()
                        .write(vm, p, &bytes, 4)?;
                }
                3 => vm.write_native(p, &n.hints.to_le_bytes())?,
                4 => {
                    vm.write_native(p, &n.direction.to_le_bytes())?;
                    vm.write_native(p + 4, &n.local_direction.to_le_bytes())?;
                }
                _ => {} // IMGUI data is managed-owned.
            }
        }
        Ok(())
    }
    fn read_node(&mut self, vm: &mut Runtime, id: i32) -> R<()> {
        let Some(n) = self.nodes.get_mut(&id) else {
            return Ok(());
        };
        for (i, c) in self.buffers.properties.iter().enumerate() {
            let Some(p) = c.row(id) else { continue };
            match i {
                0 => {
                    n.panel = word(vm, p)?;
                    n.callback_interest = word(vm, p + 20)?;
                    n.disabled = vm.read_native(p + c.enabled.unwrap(), 1)?[0] == 0;
                }
                1 => n.pseudo = word(vm, p)?,
                3 => n.hints = word(vm, p)?,
                4 => {
                    n.direction = word(vm, p)?;
                    n.local_direction = word(vm, p + 4)?;
                }
                _ => {}
            }
        }
        Ok(())
    }
    fn children_ptr(&mut self, vm: &mut Runtime, id: i32) -> R<usize> {
        let n = self
            .nodes
            .get(&id)
            .ok_or_else(|| host("invalid visual node"))?;
        let list = self.buffers.children.entry(id).or_default();
        if list.header == 0 {
            list.header = vm.allocate_domain_storage(32, 8)?;
        }
        let bytes: Vec<_> = n
            .children
            .iter()
            .flat_map(|&k| handle(k, self.version))
            .collect();
        list.write(vm, list.header, &bytes, 8)?;
        Ok(list.header)
    }
    fn panel_ptr(&mut self, vm: &mut Runtime, id: i32) -> R<usize> {
        let root = *self
            .panels
            .get(&id)
            .ok_or_else(|| host("invalid visual panel"))?;
        let p = self.buffers.panels.entry(id).or_default();
        if *p == 0 {
            *p = vm.allocate_domain_storage(16, 8)?;
            vm.fill_guest_memory(*p, 0, 16)?;
        }
        vm.write_native(*p, &handle(root, self.version))?;
        Ok(*p)
    }
}

impl Domain {
    pub(super) fn buffered(
        &mut self,
        t: &Types,
        vm: &mut Runtime,
        op: &str,
        a: &[Value],
    ) -> R<Option<Value>> {
        if op == "Internal_Create" {
            return self.call(t, vm, op, a);
        }
        let ptr = a[0].as_native_int()?;
        let tree = self
            .managers
            .get_mut(&ptr)
            .ok_or_else(|| host("invalid visual manager"))?;
        let mut changed = Vec::new();
        match op {
            "Internal_Destroy" => tree.buffers.release(vm)?,
            "GetPropertyPtr" => {
                return Ok(Some(Value::NativeInt(
                    tree.property(vm, t, a[1].as_i32()?)? as isize,
                )));
            }
            "GetChildrenPtr" => {
                let id = tree.read(vm, &a[1], &t.node)?;
                return Ok(Some(Value::NativeInt(tree.children_ptr(vm, id)? as isize)));
            }
            "GetPanelDataPtr" => {
                let id = tree.read(vm, &a[1], &t.panel)?;
                return Ok(Some(Value::NativeInt(tree.panel_ptr(vm, id)? as isize)));
            }
            "GetRootContainer" | "SetRootContainer" | "ContainsPanel" | "RemovePanel" => {
                let id = tree.read(vm, &a[1], &t.panel)?;
                if let Some(p) = tree.buffers.panels.get(&id) {
                    if let Some(root) = tree.panels.get_mut(&id) {
                        *root = word(vm, *p)?;
                    }
                }
                if op == "RemovePanel" {
                    changed.extend(tree.nodes.keys().copied());
                }
            }
            "ClearNodes" | "ClearPanels" => changed.extend(tree.nodes.keys().copied()),
            "AddPanel" | "AddNode" | "get_Root" => {}
            _ if a.len() > 1 && !CALLBACKS.iter().any(|c| c.0 == op) => {
                let id = tree.read(vm, &a[1], &t.node)?;
                changed.push(id);
                if let Some(node) = tree.nodes.get(&id) {
                    if node.parent != 0 {
                        changed.push(node.parent);
                    }
                    if matches!(op, "RemoveNode" | "ClearChildren") {
                        changed.extend(node.children.iter().copied());
                    }
                }
                if matches!(op, "AddChild" | "InsertChildAtIndex" | "RemoveChild") {
                    let child = tree.read(vm, a.last().unwrap(), &t.node)?;
                    if let Some(node) = tree.nodes.get(&child) {
                        changed.push(child);
                        if node.parent != 0 {
                            changed.push(node.parent);
                        }
                    }
                }
            }
            _ => {}
        }
        changed.sort_unstable();
        changed.dedup();
        for &id in &changed {
            tree.read_node(vm, id)?;
        }
        let result = self.call(t, vm, op, a)?;
        let Some(tree) = self.managers.get_mut(&ptr) else {
            return Ok(result);
        };
        if op == "AddNode" {
            changed.push(tree.last);
        }
        for id in changed {
            if tree.nodes.contains_key(&id) {
                tree.write_node(vm, id)?;
                if tree.buffers.children.contains_key(&id) {
                    tree.children_ptr(vm, id)?;
                }
            } else {
                if let Some(l) = tree.buffers.children.remove(&id) {
                    l.release(vm)?;
                }
                if let Some(l) = tree.buffers.classes.remove(&id) {
                    l.release(vm)?;
                }
                for c in &tree.buffers.properties {
                    if let Some(p) = c.row(id) {
                        vm.fill_guest_memory(p, 0, c.stride)?;
                    }
                }
            }
        }
        if matches!(
            op,
            "RemovePanel" | "ClearPanels" | "RemoveNode" | "ClearNodes" | "SetRootContainer"
        ) {
            for id in tree.buffers.panels.keys().copied().collect::<Vec<_>>() {
                if tree.panels.contains_key(&id) {
                    tree.panel_ptr(vm, id)?;
                } else if let Some(p) = tree.buffers.panels.remove(&id) {
                    vm.release_domain_storage(p)?;
                }
            }
        }
        Ok(result)
    }
}
