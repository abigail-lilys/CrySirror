// SPDX-License-Identifier: MPL-2.0
//! ECSContext::SaveObject. A reference is a path through guest containers,
//! never a process address or a CrySirror table number.
use super::*;
use crate::classes::DefaultValue as Def;
use stack::Packed;

type Path = Vec<u32>;
fn reference(b: &mut Vec<u8>, path: &[u32]) {
    for v in [0, u32::MAX, 0, path[0], (path.len() - 1) as u32] {
        word(b, v)
    }
    for &v in &path[1..] {
        word(b, v)
    }
    b.push(255);
}
fn processor(b: &mut Vec<u8>, pc: usize, active: bool, now: u64) -> Result<()> {
    word(b, pc.try_into()?);
    word(b, 0);
    word(b, u32::from(active));
    b.extend(now.to_le_bytes());
    b.extend([0; 16 + 256 * 8]);
    Ok(())
}
pub(super) struct Encoder<'a> {
    vm: &'a Vm,
    file: usize,
    now: u64,
    seen: BTreeMap<usize, Path>,
    slots: BTreeMap<usize, Path>,
    workers: Vec<usize>,
    anchors: BTreeMap<usize, Path>,
    in_thread: bool,
}
impl<'a> Encoder<'a> {
    pub fn new(vm: &'a Vm, file: usize, now: u64) -> Self {
        let mut slots = BTreeMap::new();
        for (i, t) in vm.variables.tables.iter().take(2).enumerate() {
            for (j, &s) in t.slots.iter().enumerate() {
                slots.insert(s, vec![3 + i as u32, j as u32]);
            }
        }
        Self {
            vm,
            file,
            now,
            slots,
            seen: BTreeMap::from([(0, vec![3]), (1, vec![4])]),
            workers: vec![],
            anchors: BTreeMap::new(),
            in_thread: false,
        }
    }
    // A Thread object may precede the event or array that its arguments
    // reference. Index the primary context before writing any workers.
    fn root(&mut self, v: &Value, path: &mut Path) -> Result<()> {
        let Value::Table(id) = v else { return Ok(()) };
        if *id < 2 || self.anchors.contains_key(id) {
            return Ok(());
        }
        ensure!(path.len() <= 32, "context graph depth");
        self.anchors.insert(*id, path.clone());
        let vars = &self.vm.variables;
        for (i, &s) in vars
            .tables
            .get(*id)
            .context("invalid context table")?
            .slots
            .iter()
            .enumerate()
        {
            path.push(i as u32);
            self.slots.entry(s).or_insert_with(|| path.clone());
            self.root(&vars.slots[s], path)?;
            path.pop();
        }
        Ok(())
    }
    fn prototype(&self, b: &mut Vec<u8>, def: &Def, depth: u8) -> Result<()> {
        ensure!(depth < 32, "array prototype depth");
        match def {
            Def::Reference => {
                b.push(1);
                reference(b, &[0]);
            }
            Def::Scalar(v) => object(b, v, usize::MAX)?,
            Def::Dimension(n, d, items) if items.is_empty() => {
                b.push(2);
                word(b, 0);
                self.prototype(b, d, depth + 1)?;
                bound(b, *n);
            }
            Def::Hash(d) => {
                b.push(3);
                word(b, 0);
                self.prototype(b, d, depth + 1)?;
            }
            Def::Instance(name) => {
                let c = self
                    .vm
                    .variables
                    .classes
                    .get(name)
                    .filter(|c| !c.native)
                    .context("native array prototype")?;
                b.push(0);
                string(b, name);
                word(b, c.fields.len() as u32);
                for (_, v) in &c.fields {
                    self.prototype(b, v, depth + 1)?;
                }
                tail(b);
                names(
                    b,
                    &c.fields.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>(),
                );
            }
            _ => bail!("unsupported context prototype"),
        }
        ensure!(b.len() <= LIMIT, "prototype size");
        Ok(())
    }
    fn value(&mut self, b: &mut Vec<u8>, v: &Value, path: &mut Path, p: &Packed) -> Result<()> {
        ensure!(
            path.len() <= 32 && b.len() <= LIMIT,
            "context nesting or size"
        );
        let t = match v {
            Value::Ref(i) => {
                ensure!(p.index(*i) < p.values.len(), "dangling stack reference");
                b.push(1);
                reference(b, &[1, p.index(*i) as u32]);
                return Ok(());
            }
            Value::Slot(i) => {
                ensure!(path[0] != 0, "title reference into live context");
                b.push(1);
                reference(b, self.slots.get(i).context("unrooted reference")?);
                return Ok(());
            }
            Value::Table(t) => *t,
            Value::Fields(class, fields) => {
                b.push(0);
                string(b, class);
                word(b, fields.len() as u32);
                for &(_, v) in fields.iter() {
                    object(b, &Value::Int(v as i64), self.file)?;
                }
                tail(b);
                word(b, fields.len() as u32);
                for &(k, _) in fields.iter() {
                    string(b, k);
                }
                return Ok(());
            }
            _ => return object(b, v, self.file),
        };
        if self.in_thread
            && let Some(anchor) = self.anchors.get(&t)
        {
            b.push(1);
            reference(b, anchor);
            return Ok(());
        }
        if let Some(old) = self.seen.get(&t) {
            ensure!(path[0] != 0, "title has a nonlocal reference");
            b.push(1);
            reference(b, old);
            return Ok(());
        }
        self.seen.insert(t, path.clone());
        if t == self.file {
            return object(b, v, t);
        }
        let vm = self.vm;
        let table = vm.variables.tables.get(t).context("stale table")?;
        let hash = matches!(table.elements, Some((None, _)));
        let class = table.class.as_deref();
        if let Some(name) = class {
            ensure!(
                path[0] != 0 || !matches!(name, "Thread" | "ThreadEvent" | "File"),
                "live object in title"
            );
            b.push(0);
            string(b, name);
            match name {
                "ThreadEvent" => {
                    word(b, vm.events.get(&t).map_or(u32::MAX, |&v| v as u32));
                    return Ok(());
                }
                "Thread" => return self.thread(b, t, path),
                _ => ensure!(
                    vm.variables.classes.get(name).is_some_and(|c| !c.native),
                    "unsupported native context class {name}"
                ),
            }
        } else {
            b.push(if hash { 3 } else { 2 });
        }
        let by_slot = table
            .by_name
            .iter()
            .map(|(name, &i)| (i, name))
            .collect::<BTreeMap<_, _>>();
        word(b, table.slots.len() as u32);
        for (i, &slot) in table.slots.iter().enumerate() {
            if hash {
                string(b, by_slot.get(&slot).context("unnamed hash key")?);
            }
            path.push(i as u32);
            self.slots.insert(slot, path.clone());
            self.value(b, &vm.variables.slots[slot], path, p)?;
            path.pop();
        }
        if let Some((size, def)) = &table.elements {
            self.prototype(b, def, 0)?;
            if let Some(n) = size {
                bound(b, *n);
            }
        } else {
            tail(b);
        }
        if class.is_some() {
            word(b, table.slots.len() as u32);
            for slot in &table.slots {
                string(b, by_slot.get(slot).context("unnamed field")?);
            }
        }
        Ok(())
    }
    fn array(
        &mut self,
        b: &mut Vec<u8>,
        vals: &[Value],
        path: &mut Path,
        p: &Packed,
    ) -> Result<()> {
        word(b, vals.len().try_into()?);
        for (i, v) in vals.iter().enumerate() {
            path.push(i as u32);
            self.value(b, v, path, p)?;
            path.pop();
        }
        tail(b);
        Ok(())
    }
    fn thread(&mut self, b: &mut Vec<u8>, id: usize, path: &mut Path) -> Result<()> {
        // ECSThread::SAVE_DATA, exception name and null procedure reference.
        // Named worker functions continue at their processor PC.
        let vm = self.vm;
        let worker = vm.queue.iter().find(|w| w.owner == Some(id));
        let inactive = Fiber::default();
        let f = worker.unwrap_or(&inactive);
        let active = worker.is_some();
        if active {
            self.workers.push(id);
        }
        word(b, active as u32);
        word(b, 0);
        string(b, "");
        reference(b, &[0]);
        processor(b, f.pc, active, self.now)?;
        let p = Packed::new(f, vm.image.stack_limit)?;
        // ECSThread::Save passes the owning context into ECSStack::Save.
        // Local worker addresses have no path in that context.
        ensure!(
            !self.in_thread
                && !f
                    .stack
                    .iter()
                    .chain(&f.frame.args)
                    .any(|v| matches!(v, Value::Ref(_))),
            "thread-local reference outside owner context"
        );
        self.in_thread = true;
        let seen = self.seen.clone();
        let slots = self.slots.clone();
        let mut local = vec![1];
        ensure!(path.len() < 32, "thread nesting");
        self.value(b, vm.results.get(&id).unwrap_or(&Value::Null), path, &p)?;
        word(b, 0);
        self.array(b, &p.values, &mut local, &p)?;
        p.scopes(b, f)?;
        self.array(b, &f.frame.args, &mut vec![6], &p)?;
        self.in_thread = false;
        self.seen = seen;
        self.slots = slots;
        Ok(())
    }
    pub fn title(mut self, b: &mut Vec<u8>, value: &Value) -> Result<()> {
        // LoadContextTitle runs before the suspended caller exists.
        // The title must not refer to its stack, file or threads.
        let empty = Packed::new(&Fiber::default(), self.vm.image.stack_limit)?;
        self.value(b, value, &mut vec![0], &empty)
    }
    pub fn context(mut self, pc: usize) -> Result<Vec<u8>> {
        let vm = self.vm;
        let mut ctx = header("Cotopha Script Context");
        let mut b = vec![];
        processor(&mut b, pc, true, self.now)?;
        b.push(255);
        word(&mut b, 0);
        record(&mut ctx, b"context ", &b)?;
        let packed = Packed::new(&vm.task, vm.image.stack_limit)?;
        let (keys, slots) = vm.variables.global_layout()?;
        b.clear();
        names(&mut b, &keys);
        let globals = slots
            .iter()
            .map(|&i| vm.variables.slots[i].clone())
            .collect::<Vec<_>>();
        for (mode, values) in [(3, &globals), (1, &packed.values), (6, &vm.task.frame.args)] {
            for (i, v) in values.iter().enumerate() {
                self.root(v, &mut vec![mode, i as u32])?;
            }
        }
        self.array(&mut b, &globals, &mut vec![3], &packed)?;
        record(&mut ctx, b"global  ", &b)?;
        b.clear();
        self.array(&mut b, &packed.values, &mut vec![1], &packed)?;
        packed.scopes(&mut b, &vm.task)?;
        record(&mut ctx, b"stack   ", &b)?;
        b.clear();
        self.array(&mut b, &vm.task.frame.args, &mut vec![6], &packed)?;
        record(&mut ctx, b"argument", &b)?;
        b.clear();
        word(&mut b, 12);
        b.extend([0; 12]);
        record(&mut ctx, b"heap    ", &b)?;
        ensure!(
            self.workers.len() == vm.queue.len(),
            "worker has no serialized owner"
        );
        // The native CPU context lacks the host scheduler's outstanding
        // waits. Keep their remaining durations in a separate EMC record.
        if !vm.queue.is_empty() || !vm.task.startup.is_empty() {
            b.clear();
            word(&mut b, 1);
            word(&mut b, vm.task.startup.len() as u32);
            for &entry in &vm.task.startup {
                word(&mut b, entry.try_into()?);
            }
            word(&mut b, vm.queue.len() as u32);
            for f in &vm.queue {
                let owner = f.owner.context("missing worker owner")?;
                word(
                    &mut b,
                    self.workers
                        .iter()
                        .position(|&t| t == owner)
                        .context("worker index")? as u32,
                );
                b.extend(f.wake.saturating_sub(self.now).to_le_bytes());
                word(&mut b, f.event_result.unwrap_or(-1) as u32);
                for wait in [f.event_wait, f.join] {
                    if let Some((id, end)) = wait {
                        let path = self.seen.get(&id).context("unrooted worker wait")?;
                        word(&mut b, path.len() as u32);
                        for &i in path {
                            word(&mut b, i);
                        }
                        b.extend(
                            end.map_or(u64::MAX, |t| t.saturating_sub(self.now))
                                .to_le_bytes(),
                        );
                    } else {
                        word(&mut b, 0);
                    }
                }
            }
            record(&mut ctx, b"crysched", &b)?;
        }
        Ok(ctx)
    }
}
fn bound(b: &mut Vec<u8>, n: u32) {
    word(b, if n == 0 { 0x80000000 } else { n });
}
fn tail(b: &mut Vec<u8>) {
    b.push(255);
    bound(b, 0);
}
