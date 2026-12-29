// SPDX-License-Identifier: MPL-2.0
//! Cotopha EMC records and byte-addressed object-mode code.
use crate::value::Value;
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, sync::Arc};

pub(crate) type Text = Arc<str>;
pub(crate) const STRING_LIMIT: usize = 262144;
pub(crate) struct Reader<'a> {
    pub data: &'a [u8],
    pub at: usize,
}
impl<'a> Reader<'a> {
    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.at.checked_add(n).context("CSX offset overflow")?;
        let bytes = self
            .data
            .get(self.at..end)
            .with_context(|| format!("short CSX at {:#x}", self.at))?;
        self.at = end;
        Ok(bytes)
    }
    pub fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    pub fn word(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
    }
    pub(crate) fn string(&mut self, n: u32) -> Result<Text> {
        ensure!(n as usize <= STRING_LIMIT, "CSX string limit");
        let s = self.take(n as usize * 2)?;
        let chars = s.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]]));
        Ok(char::decode_utf16(chars)
            .collect::<Result<String, _>>()?
            .into())
    }
    pub fn literal(&mut self, constants: &[Text]) -> Result<Text> {
        let len = self.word()?;
        if len == 0x80000000 {
            return constants
                .get(self.word()? as usize)
                .cloned()
                .context("CSX constant index");
        }
        self.string(len)
    }
    fn addresses(&mut self) -> Result<Vec<usize>> {
        let count = self.word()?;
        ensure!(count <= 65536, "CSX function list limit");
        (0..count).map(|_| Ok(self.word()? as usize)).collect()
    }
}

/// The first two tables are global and data. Nested data and array indices
/// share the same per-instance slot arena, separate from the call stack.
#[derive(Default, Clone)]
pub(crate) struct Table {
    pub(crate) class: Option<Text>,
    pub(crate) elements: Option<(Option<u32>, Arc<crate::classes::DefaultValue>)>,
    pub(crate) by_name: BTreeMap<Text, usize>,
    pub(crate) slots: Vec<usize>,
}
#[derive(Default)]
pub(crate) struct Variables {
    pub scene: crate::sprite::Scene,
    pub(crate) tables: Vec<Table>,
    pub(crate) classes: crate::classes::Classes,
    pub segments: crate::sakura::Segments,
    pub slots: Vec<Value>,
    free_tables: Vec<usize>,
    free_slots: Vec<usize>,
}
impl Variables {
    pub fn lookup(&mut self, table: usize, key: Value) -> Result<usize> {
        if let Some((bound, def)) = self
            .tables
            .get(table)
            .context("Cotopha table")?
            .elements
            .clone()
        {
            match (&key, bound) {
                (Value::Int(n), Some(limit)) => {
                    let index = usize::try_from(*n)?;
                    ensure!(
                        index < 262144 && (limit == 0 || index < limit as usize),
                        "Cotopha array bounds {limit}, index {index}"
                    );
                    while self.tables[table].slots.len() <= index {
                        let v = self.instantiate(&def, 0)?;
                        self.add(table, None, v)?;
                    }
                }
                (Value::Str(k), None)
                    if !k.is_empty() && !self.tables[table].by_name.contains_key(k) =>
                {
                    let v = self.instantiate(&def, 0)?;
                    self.add(table, Some(k.clone()), v)?;
                }
                _ => {}
            }
        }
        let t = self.tables.get(table).context("Cotopha table index")?;
        match key {
            Value::Int(n) => t
                .slots
                .get(usize::try_from(n)?)
                .copied()
                .context("Cotopha element index"),
            Value::Str(name) => t
                .by_name
                .get(&name)
                .copied()
                .with_context(|| format!("unknown Cotopha variable {name}")),
            _ => anyhow::bail!("non-scalar subscript"),
        }
    }
    pub fn global_layout(&self) -> Result<(Vec<Text>, Vec<usize>)> {
        let t = &self.tables[0];
        let names = t
            .by_name
            .iter()
            .map(|(n, i)| (*i, n.clone()))
            .collect::<BTreeMap<_, _>>();
        let keys = t
            .slots
            .iter()
            .map(|i| names.get(i).cloned().context("unnamed global"))
            .collect::<Result<_>>()?;
        Ok((keys, t.slots.clone()))
    }
    pub fn global_constant(&self, key: &str) -> Result<Value> {
        let i = self
            .tables
            .first()
            .and_then(|t| t.by_name.get(key))
            .context("unknown expression constant")?;
        let v = self.slots[*i].clone().operand();
        ensure!(
            matches!(v, Value::Str(_) | Value::Int(_) | Value::Real(_)),
            "non-scalar expression constant"
        );
        Ok(v)
    }
    pub fn missing(&self, t: usize, key: &Value) -> Result<bool> {
        let table = self.tables.get(t).context("invalid table")?;
        Ok(match key {
            Value::Str(name) => !table.by_name.contains_key(name),
            Value::Int(i) => *i < 0 || (*i as u64) >= table.slots.len() as u64,
            _ => anyhow::bail!("expected a tag or integer"),
        })
    }
    pub fn remove_hash(&mut self, t: usize, key: &str) -> Result<()> {
        let table = self.tables.get_mut(t).context("invalid hash")?;
        ensure!(
            t >= 2 && matches!(table.elements, Some((None, _))),
            "expected hash"
        );
        if let Some(i) = table.by_name.remove(key) {
            table.slots.retain(|&slot| slot != i);
            self.slots[i] = Value::Null;
        }
        Ok(())
    }
    pub fn clear_hash(&mut self, t: usize) -> Result<()> {
        let table = self.tables.get_mut(t).context("invalid hash")?;
        ensure!(
            t >= 2 && table.class.is_none() && matches!(table.elements, Some((None, _))),
            "expected hash"
        );
        table.by_name.clear();
        for slot in table.slots.drain(..) {
            self.slots[slot] = Value::Null;
        }
        Ok(())
    }
    pub fn array_call(&mut self, t: usize, name: &str, args: &[Value]) -> Result<Value> {
        let count = self.length(t)?;
        ensure!(
            t >= 2 && self.class_name(t).is_none() && self.tables[t].by_name.is_empty(),
            "invalid array receiver"
        );
        match (name, args) {
            ("GetLength", []) => return Ok(Value::Int(count as i64)),
            ("IsEmpty", [key]) => return Ok(Value::boolean(self.missing(t, key)?)),
            ("Remove", _) if args.len() <= 2 => {
                let start = args
                    .first()
                    .map(Value::integer)
                    .transpose()?
                    .unwrap_or(0)
                    .clamp(0, count as i64) as usize;
                let n = args.get(1).map(Value::integer).transpose()?.unwrap_or(-1);
                let end = if n == -1 {
                    count
                } else {
                    start.saturating_add(n.max(0) as usize).min(count)
                };
                for slot in self.tables[t].slots.drain(start..end) {
                    self.slots[slot] = Value::Null;
                }
            }
            ("Swap", [a, b]) => {
                let a = usize::try_from(a.integer()?)?;
                let b = usize::try_from(b.integer()?)?;
                ensure!(a < count && b < count, "array swap index");
                self.tables[t].slots.swap(a, b);
            }
            ("Push", [item]) | ("Insert", [_, item]) => {
                let idx = if name == "Push" {
                    count
                } else {
                    usize::try_from(args[0].integer()?)?
                };
                ensure!(idx <= count, "array insert index");
                self.add(t, None, item.clone())?;
                self.tables[t].slots[idx..].rotate_right(1);
            }
            ("Pop", []) | ("Detach", [_]) => {
                let idx = if name == "Pop" {
                    count.checked_sub(1)
                } else {
                    usize::try_from(args[0].integer()?).ok()
                };
                let Some(idx) = idx.filter(|&i| i < count) else {
                    return Ok(Value::Null);
                };
                let slot = self.tables[t].slots.remove(idx);
                return Ok(std::mem::replace(&mut self.slots[slot], Value::Null));
            }
            _ => anyhow::bail!("unsupported Array.{name}/{}", args.len()),
        }
        Ok(Value::Int(0))
    }
    pub fn length(&self, table: usize) -> Result<usize> {
        Ok(self
            .tables
            .get(table)
            .context("Cotopha table index")?
            .slots
            .len())
    }
    pub fn field_name(&self, class: &str, index: usize) -> Option<&str> {
        self.classes
            .get(class)?
            .fields
            .get(index)
            .map(|(name, _)| name.as_ref())
    }
    pub fn new_hash(&mut self) -> Result<Value> {
        use crate::classes::DefaultValue;
        self.instantiate(&DefaultValue::Hash(Arc::new(DefaultValue::Reference)), 0)
    }
    pub fn new_array(&mut self) -> Result<Value> {
        Ok(Value::Table(self.allocate()?))
    }
    pub fn dimension(&mut self, t: usize, shape: &[u32], value: Value) -> Result<()> {
        use crate::classes::DefaultValue;
        ensure!(
            t >= 2 && self.class_name(t).is_none() && self.length(t)? == 0,
            "dimension requires an empty array"
        );
        let mut def = match value {
            Value::Null => DefaultValue::Reference,
            Value::Table(id) => {
                DefaultValue::Instance(self.class_name(id).context("array prototype type")?.into())
            }
            Value::Int(_) | Value::Real(_) | Value::Str(_) => DefaultValue::Scalar(value),
            _ => anyhow::bail!("unsupported array prototype"),
        };
        if matches!(self.tables[t].elements, Some((None, _))) {
            ensure!(shape.is_empty(), "array dimensions on a hash");
            self.tables[t].elements = Some((None, Arc::new(def)));
            return Ok(());
        }
        let (first, rest) = shape.split_first().context("array dimension")?;
        for &n in rest.iter().rev() {
            def = DefaultValue::Dimension(n, Arc::new(def), vec![]);
        }
        self.tables[t].elements = Some((Some(*first), Arc::new(def)));
        Ok(())
    }
    // Mark script references without relocating either kind of index.
    // An operand can outlive the table containing the slot it references.
    pub fn collect(
        &mut self,
        mut roots: Vec<Value>,
        results: &BTreeMap<usize, Value>,
    ) -> Vec<bool> {
        let mut tables = vec![false; self.tables.len()];
        let mut slots = vec![false; self.slots.len()];
        roots.extend([Value::Table(0), Value::Table(1)]);
        while let Some(root) = roots.pop() {
            match root {
                Value::Table(id) if id < tables.len() && !tables[id] => {
                    tables[id] = true;
                    if let Some(result) = results.get(&id) {
                        roots.push(result.clone());
                    }
                    roots.extend(self.tables[id].slots.iter().copied().map(Value::Slot));
                }
                Value::Slot(i) if i < slots.len() && !slots[i] => {
                    slots[i] = true;
                    if matches!(self.slots[i], Value::Table(_) | Value::Slot(_)) {
                        roots.push(self.slots[i].clone());
                    }
                }
                _ => {}
            }
        }
        self.free_tables.clear();
        self.free_slots.clear();
        for (id, live) in tables.iter().enumerate().rev() {
            if !live {
                self.tables[id] = Table::default();
                self.free_tables.push(id);
            }
        }
        for (id, live) in slots.iter().enumerate().rev() {
            if !live {
                self.slots[id] = Value::Null;
                self.free_slots.push(id);
            }
        }
        tables
    }
    // Stage an object graph without running constructors or touching live devices.
    pub(crate) fn staged_arena(&self) -> Self {
        Self {
            tables: self.tables.clone(),
            classes: self.classes.clone(),
            slots: self.slots.clone(),
            free_tables: self.free_tables.clone(),
            free_slots: self.free_slots.clone(),
            ..Self::default()
        }
    }
    pub(crate) fn commit_arena(&mut self, staged: Self) {
        self.tables = staged.tables;
        self.slots = staged.slots;
        self.free_tables = staged.free_tables;
        self.free_slots = staged.free_slots;
    }
    pub(crate) fn allocate(&mut self) -> Result<usize> {
        if let Some(i) = self.free_tables.pop() {
            return Ok(i);
        }
        ensure!(self.tables.len() < 65536, "Cotopha table count");
        self.tables.push(Table::default());
        Ok(self.tables.len() - 1)
    }
    pub(crate) fn add(&mut self, id: usize, name: Option<Text>, value: Value) -> Result<()> {
        let slot = if let Some(i) = self.free_slots.pop() {
            i
        } else {
            ensure!(self.slots.len() < 262144, "Cotopha variable count");
            self.slots.push(Value::Null);
            self.slots.len() - 1
        };
        let table = &mut self.tables[id];
        if let Some(name) = name.filter(|key| !key.is_empty()) {
            ensure!(
                table.by_name.insert(name.clone(), slot).is_none(),
                "duplicate Cotopha variable {name} in table {id}"
            );
        }
        table.slots.push(slot);
        self.slots[slot] = value;
        Ok(())
    }
    pub fn copy_structure(&mut self, dst: usize, src: usize) -> Result<()> {
        if dst == src {
            return Ok(());
        }
        if dst >= 2
            && src >= 2
            && [src, dst].into_iter().all(|t| {
                self.class_name(t).is_none()
                    && self.tables[t].by_name.is_empty()
                    && !matches!(self.tables[t].elements, Some((None, _)))
            })
        {
            let items = self.tables[src]
                .slots
                .iter()
                .map(|&i| self.slots[i].clone())
                .collect::<Vec<_>>();
            ensure!(
                self.slots.len() - self.free_slots.len() + items.len() <= 262144,
                "array copy limit"
            );
            self.array_call(dst, "Remove", &[])?;
            self.tables[dst].elements = self.tables[src].elements.clone();
            for v in items {
                self.add(dst, None, v)?;
            }
            return Ok(());
        }
        let name = self.class_name(dst).context("non-structure assignment")?;
        ensure!(
            self.class_name(src) == Some(name) && !self.tables[dst].slots.is_empty(),
            "incompatible structure assignment to {name}"
        );
        let mut changes = Vec::new();
        for (&d, &s) in self.tables[dst].slots.iter().zip(&self.tables[src].slots) {
            changes.push((d, self.slots[d].assign(self.slots[s].clone().operand())?));
        }
        for (i, v) in changes {
            self.slots[i] = v;
        }
        Ok(())
    }
    pub fn store_fields(
        &mut self,
        table: usize,
        class: &str,
        fields: &[(&str, i32)],
    ) -> Result<()> {
        ensure!(
            self.class_name(table) == Some(class),
            "assignment to incompatible {class} instance"
        );
        let mut writes = Vec::new();
        for &(key, n) in fields {
            let i = self.lookup(table, Value::Str(key.into()))?;
            writes.push((i, self.slots[i].assign(Value::Int(n.into()))?));
        }
        for (i, v) in writes {
            self.slots[i] = v;
        }
        Ok(())
    }
    pub fn class_at(&self, index: u32) -> Result<(Text, Arc<crate::classes::Class>)> {
        self.classes
            .iter()
            .find(|(_, c)| c.index == index as usize)
            .map(|(n, c)| (n.clone(), c.clone()))
            .context("invalid class index")
    }
    pub fn mouse_offset(&self, id: usize) -> Option<u32> {
        self.classes
            .get(self.class_name(id)?)?
            .interfaces
            .get("SpriteMouseInterface")
            .copied()
    }
    pub fn virtual_method(&self, id: usize, base: &str, slot: usize, name: &str) -> Result<usize> {
        let concrete = self.class_name(id).context("missing script receiver")?;
        let class = &self.classes[concrete];
        let offset = *class
            .interfaces
            .get(base)
            .with_context(|| format!("{concrete} does not implement {base}"))?
            as usize;
        let (actual, pc) = class
            .indexed
            .get(offset.checked_add(slot).context("method overflow")?)
            .context("invalid virtual slot")?;
        ensure!(
            actual.as_ref() == name,
            "wrong virtual method {actual}, expected {name}"
        );
        pc.with_context(|| format!("unbound virtual method {concrete}.{name}"))
    }
    pub fn mouse_method(&self, id: usize, slot: usize, key: &str) -> Result<usize> {
        let name = self.class_name(id).context("missing mouse receiver")?;
        let offset = self
            .mouse_offset(id)
            .context("missing SpriteMouseInterface")?;
        let (method, pc) = self.classes[name]
            .indexed
            .get(offset as usize + slot)
            .context("mouse method index")?;
        ensure!(
            method.as_ref() == key,
            "invalid mouse interface method {method}, expected {key}"
        );
        pc.context("unbound mouse callback")
    }
    pub fn class_name(&self, id: usize) -> Option<&str> {
        self.tables.get(id)?.class.as_deref()
    }
    pub fn method(&self, id: usize, name: &Text, nargs: usize) -> Result<Option<usize>> {
        let Some(class) = self.class_name(id) else {
            return Ok(None);
        };
        let Some(pcs) = self.classes[class].methods.get(&(name.clone(), nargs)) else {
            return Ok(None);
        };
        ensure!(
            pcs.len() == 1,
            "ambiguous Cotopha method {class}.{name}/{nargs}"
        );
        Ok(Some(pcs[0]))
    }
    pub fn create(&mut self, class: &Text, depth: u32) -> Result<Value> {
        ensure!(depth <= 32, "recursive Cotopha class {class}");
        if matches!(
            class.as_ref(),
            "Window" | "Sprite" | "MovieSprite" | "SuperSprite" | "MessageSprite" | "Resource"
        ) {
            return self.scene.create(class);
        }
        if class.as_ref() == "File" && !self.classes.contains_key(class) {
            let id = self.allocate()?;
            self.tables[id].class = Some(class.clone());
            return Ok(Value::Table(id));
        }
        let def = self
            .classes
            .get(class)
            .with_context(|| format!("unsupported Cotopha class {class}"))?
            .clone();
        let id = self.allocate()?;
        self.tables[id].class = Some(class.clone());
        // The native class tag retains identity. Dispatch rejects unbound
        // host methods. Script fields use independent storage per instance.
        if !def.native {
            for (name, init) in &def.fields {
                let value = self
                    .instantiate(init, depth + 1)
                    .with_context(|| format!("{class}.{name}"))?;
                self.add(id, Some(name.clone()), value)?;
            }
        }
        Ok(Value::Table(id))
    }
    fn instantiate(&mut self, desc: &crate::classes::DefaultValue, depth: u32) -> Result<Value> {
        use crate::classes::DefaultValue::*;
        ensure!(depth <= 32, "Cotopha instance nesting limit");
        Ok(match desc {
            Scalar(v) => v.clone(),
            Instance(class) => self.create(class, depth)?,
            Array(items) => {
                let id = self.allocate()?;
                for item in items {
                    let value = self.instantiate(item, depth + 1)?;
                    self.add(id, None, value)?;
                }
                Value::Table(id)
            }
            Dimension(bound, def, items) => {
                let id = self.allocate()?;
                self.tables[id].elements = Some((Some(*bound), def.clone()));
                for item in items {
                    let value = self.instantiate(item, depth + 1)?;
                    self.add(id, None, value)?;
                }
                Value::Table(id)
            }
            Hash(def) => {
                let id = self.allocate()?;
                self.tables[id].elements = Some((None, def.clone()));
                Value::Table(id)
            }
            Reference => Value::Null,
            Void => anyhow::bail!("void Cotopha variable"),
        })
    }
    fn object(&mut self, r: &mut Reader, bits: u32, depth: u32) -> Result<Value> {
        let desc = r.descriptor(bits, depth)?;
        self.instantiate(&desc, depth)
    }
    fn read(&mut self, mut r: Reader, bits: u32, id: usize) -> Result<()> {
        let count = r.word()?;
        ensure!(count <= 262144, "Cotopha variable count");
        for _ in 0..count {
            let n = r.word()?;
            let name = r.string(n)?;
            let length = if id == 1 { r.word()? } else { u32::MAX };
            let value = if length & 0x80000000 != 0 {
                self.object(&mut r, bits, 0)?
            } else {
                let nested = self.allocate()?;
                for _ in 0..length {
                    let n = r.word()?;
                    let key = r.string(n)?;
                    let v = self.object(&mut r, bits, 0)?;
                    self.add(nested, Some(key), v)?;
                }
                Value::Table(nested)
            };
            self.add(id, Some(name), value)?;
        }
        Ok(())
    }
}

pub(crate) struct Image {
    pub code: Vec<u8>,
    pub variables: Variables,
    pub constants: Vec<Text>,
    pub imports: Vec<Text>,
    pub functions: BTreeMap<Text, usize>,
    pub startup: Vec<usize>,
    pub stack_limit: usize,
}
impl Image {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        ensure!(crate::is_cotopha(bytes), "expected Cotopha Image file");
        let mut input = Reader {
            data: bytes,
            at: 64,
        };
        let mut records = BTreeMap::new();
        while input.at < bytes.len() {
            let key = input.take(8)?;
            let n = usize::try_from(u64::from_le_bytes(input.take(8)?.try_into()?))?;
            ensure!(
                records.len() < 128 && records.insert(key, input.take(n)?).is_none(),
                "duplicate or excessive CSX records"
            );
        }
        let record = |key: &[u8]| records.get(key).map(|&data| Reader { data, at: 0 });
        // Older images have no header record. ReadExecution selects the
        // 32-bit object reader for them and uses the named function table.
        let (bits, stack_limit, entry, init) = if let Some(mut header) = record(b"header  ") {
            let version = header.word()?;
            let bits = header.word()?;
            ensure!(
                version == 1 && matches!(bits, 32 | 64),
                "unsupported Cotopha header {version}, integer base {bits}"
            );
            header.take(8)?;
            let stack_limit = header.word()?.clamp(1, 65536) as usize;
            header.word()?;
            (bits, stack_limit, header.word()?, header.word()?)
        } else {
            (32, 4096, u32::MAX, u32::MAX)
        };
        let code = record(b"image   ").context("missing CSX image")?.data;
        let mut constants = Vec::new();
        if let Some(mut table) = record(b"conststr") {
            let count = table.word()?;
            ensure!(count <= 262144, "CSX constant count");
            for _ in 0..count {
                let n = table.word()?;
                constants.push(table.string(n)?);
                let refs = table.word()?;
                table.take((refs as usize).checked_mul(4).context("CSX references")?)?;
            }
        }
        let mut imports = Vec::new();
        if let Some(mut table) = record(b"impnativ") {
            let mut seen = false;
            while table.at < table.data.len() {
                let key = table.take(8)?;
                let n = usize::try_from(u64::from_le_bytes(table.take(8)?.try_into()?))?;
                let data = table.take(n)?;
                if key == b"nativfnc" {
                    ensure!(!seen, "duplicate native import list");
                    seen = true;
                    let mut names = Reader { data, at: 0 };
                    let count = names.word()?;
                    ensure!(count <= 65536, "native import count");
                    for _ in 0..count {
                        let len = names.word()?;
                        imports.push(names.string(len)?);
                    }
                }
            }
        }
        let mut functions = BTreeMap::new();
        let mut startup = Vec::new();
        let mut shutdown = Vec::new();
        if let Some(mut table) = record(b"function") {
            startup = table.addresses()?;
            shutdown = table.addresses()?;
            let count = table.word()?;
            ensure!(count <= 65536, "CSX function count");
            for _ in 0..count {
                let pc = table.word()? as usize;
                let n = table.word()?;
                let name = table.string(n)?;
                ensure!(
                    functions.insert(name, pc).is_none(),
                    "duplicate CSX function"
                );
            }
        }
        if let Some(mut table) = record(b"funcinfo") {
            let count = table.word()?;
            ensure!(count <= 65536, "CSX extended function count");
            for _ in 0..count {
                let _flags = table.word()?;
                let pc = table.word()? as usize;
                let _size = table.word()?;
                let extra = table.word()? as usize;
                let n = table.word()?;
                let name = table.string(n)?;
                table.take(extra)?;
                functions.insert(name, pc);
            }
        }
        let mut variables = Variables::default();
        if let Some(mut classes) = record(b"classinf") {
            variables.classes = classes.classes(code.len())?;
        }
        // Reserve both roots before expanding nested globals.
        variables.allocate()?;
        variables.allocate()?;
        for (id, key) in [b"global  ", b"data    "].into_iter().enumerate() {
            if let Some(table) = record(key) {
                variables.read(table, bits, id)?
            }
        }
        if let Some(mut native) = record(b"initnfnc") {
            let init = native.addresses()?;
            ensure!(
                native.addresses()?.is_empty(),
                "Sakura2 shutdown routines unsupported"
            );
            variables.segments.globals =
                record(b"imgglobl").map_or_else(Vec::new, |v| v.data.to_vec());
            variables.segments.constants =
                record(b"imgconst").map_or_else(Vec::new, |v| v.data.to_vec());
            variables.segments.initialize(code, &init, stack_limit)?;
        }
        let init = if init == u32::MAX {
            functions.get("@Initialize").copied()
        } else {
            Some(init as usize)
        };
        if let Some(addr) = init
            && !startup.contains(&addr)
        {
            startup.push(addr)
        }
        let main = if entry != u32::MAX {
            entry as usize
        } else {
            *functions
                .get("main")
                .or_else(|| functions.get("Main"))
                .context("missing Cotopha entry point")?
        };
        startup.push(main);
        startup.extend(shutdown);
        ensure!(
            startup.iter().all(|&pc| pc < code.len()),
            "Cotopha entry outside image"
        );
        startup.reverse();
        Ok(Self {
            code: code.to_vec(),
            variables,
            imports,
            functions,
            constants,
            startup,
            stack_limit,
        })
    }
}
