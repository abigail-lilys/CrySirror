// SPDX-License-Identifier: MPL-2.0
//! Build a detached Cotopha graph first. Resolve paths only after all
//! stack frames, globals and worker objects exist.
use super::*;
use crate::{classes::DefaultValue as Def, image::Variables};
use std::collections::VecDeque;

fn finish(r: &Reader) -> Result<()> {
    ensure!(r.at == r.data.len(), "trailing context data");
    Ok(())
}
fn count(r: &mut Reader, max: usize) -> Result<usize> {
    let n = r.word()? as usize;
    ensure!(n <= max, "context count limit");
    Ok(n)
}
fn u64le(r: &mut Reader) -> Result<u64> {
    Ok(u64::from_le_bytes(r.take(8)?.try_into()?))
}
fn reference(r: &mut Reader) -> Result<Vec<u32>> {
    ensure!(
        r.word()? == 0 && r.word()? == u32::MAX && r.word()? == 0,
        "offset context reference"
    );
    let mode = r.word()?;
    let n = count(r, 32)?;
    let mut path = vec![mode];
    for _ in 0..n {
        path.push(r.word()?);
    }
    Ok(path)
}
fn cpu(r: &mut Reader, code: usize, active: bool) -> Result<usize> {
    let pc = r.word()? as usize;
    ensure!(
        (!active || pc < code)
            && r.word()? == 0
            && matches!((active, r.word()?), (true, 1 | 2) | (false, 0)),
        "invalid context PC or status"
    );
    r.take(8 + 16 + 256 * 8)?;
    Ok(pc)
}

struct Decoder {
    arena: Variables,
    file: usize,
    code: usize,
    limit: usize,
    workers: Vec<Fiber>,
    events: BTreeMap<usize, bool>,
    results: BTreeMap<usize, Value>,
    // Placeholder slot numbers outside the bounded arena only exist
    // during decoding. None can reach the VM.
    paths: Vec<Vec<u32>>,
    markers: Vec<usize>,
    task: Fiber,
}
impl Decoder {
    fn new(vm: &Vm, file: usize, pc: usize) -> Self {
        Self {
            arena: vm.variables.staged_arena(),
            file,
            code: vm.image.code.len(),
            limit: vm.image.stack_limit,
            workers: vec![],
            events: BTreeMap::new(),
            results: BTreeMap::new(),
            paths: vec![],
            markers: vec![],
            task: Fiber {
                pc,
                ..Default::default()
            },
        }
    }
    fn object(&mut self, r: &mut Reader, depth: u8) -> Result<Value> {
        ensure!(depth < 32, "context object nesting");
        let ty = r.byte()?;
        match ty {
            1 => {
                let path = reference(r)?;
                if path == [0] {
                    return self.object(r, depth + 1);
                }
                ensure!(
                    r.byte()? == 255 && self.paths.len() < 262144,
                    "invalid context reference"
                );
                self.paths.push(path);
                Ok(Value::Slot(usize::MAX - self.paths.len() + 1))
            }
            0 | 2 | 3 => {
                let class = if ty == 0 { Some(read_str(r)?) } else { None };
                if class.as_deref() == Some("File") {
                    ensure!(
                        self.file != usize::MAX && read_str(r)?.is_empty(),
                        "non-detached file"
                    );
                    r.take(24)?;
                    ensure!(r.word()? == 0, "embedded file unsupported");
                    return Ok(Value::Table(self.file));
                }
                let id = self.arena.allocate()?;
                self.arena.tables[id].class = class.clone();
                match class.as_deref() {
                    Some("ThreadEvent") => {
                        match r.word()? {
                            u32::MAX => {}
                            v @ 0..=1 => {
                                self.events.insert(id, v != 0);
                            }
                            _ => bail!("invalid event"),
                        }
                        return Ok(Value::Table(id));
                    }
                    Some("Thread") => {
                        self.thread(r, id, depth + 1)?;
                        return Ok(Value::Table(id));
                    }
                    Some(name) => ensure!(
                        self.arena.classes.get(name).is_some_and(|c| !c.native),
                        "unsupported context class {name}"
                    ),
                    None => {}
                }
                let n = count(r, 262144)?;
                for _ in 0..n {
                    let key = if ty == 3 { Some(read_str(r)?) } else { None };
                    ensure!(key.as_ref().is_none_or(|k| !k.is_empty()), "empty hash key");
                    let v = self.object(r, depth + 1)?;
                    self.arena.add(id, key, v)?;
                }
                let has_default = r.data.get(r.at) != Some(&255);
                let def = self.object(r, depth + 1)?;
                let bound = if ty == 3 {
                    None
                } else {
                    let size = r.word()?;
                    ensure!(
                        size == 0x80000000 || size as usize >= n,
                        "invalid array bound"
                    );
                    Some(if size == 0x80000000 { 0 } else { size })
                };
                if ty == 3 || has_default || bound != Some(0) {
                    let prototype = self.prototype(def, 0)?;
                    self.arena.tables[id].elements = Some((bound, Arc::new(prototype)));
                }
                if let Some(key) = class {
                    let fields = &self.arena.classes[&key].fields;
                    ensure!(
                        count(r, n)? == n && n == fields.len(),
                        "structure layout changed"
                    );
                    let t = &mut self.arena.tables[id];
                    for (i, (name, _)) in fields.iter().enumerate() {
                        ensure!(read_str(r)? == *name, "structure field changed");
                        t.by_name.insert(name.clone(), t.slots[i]);
                    }
                }
                Ok(Value::Table(id))
            }
            _ => {
                r.at -= 1;
                read_object(r, self.file)
            }
        }
    }
    fn prototype(&self, v: Value, depth: u8) -> Result<Def> {
        ensure!(depth < 32, "array default depth");
        Ok(match v {
            Value::Null => Def::Reference,
            Value::Table(id) => {
                let t = &self.arena.tables[id];
                if let Some(name) = &t.class {
                    ensure!(
                        self.arena.classes.get(name).is_some_and(|c| !c.native),
                        "native prototype"
                    );
                    Def::Instance(name.clone())
                } else {
                    let values = t
                        .slots
                        .iter()
                        .map(|&s| self.prototype(self.arena.slots[s].clone(), depth + 1))
                        .collect::<Result<_>>()?;
                    match &t.elements {
                        Some((Some(n), d)) => Def::Dimension(*n, d.clone(), values),
                        Some((None, d)) => Def::Hash(d.clone()),
                        None => Def::Array(values),
                    }
                }
            }
            Value::Slot(_) | Value::Ref(_) => bail!("nonlocal array prototype"),
            scalar => Def::Scalar(scalar),
        })
    }
    fn array(&mut self, r: &mut Reader, max: usize, depth: u8) -> Result<Vec<Value>> {
        let n = count(r, max)?;
        let vals = (0..n)
            .map(|_| self.object(r, depth))
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            r.byte()? == 255 && r.word()? == 0x80000000,
            "typed root array"
        );
        Ok(vals)
    }
    fn thread(&mut self, r: &mut Reader, id: usize, depth: u8) -> Result<()> {
        ensure!(depth < 32, "thread nesting");
        let active = match r.word()? {
            0 => false,
            1 | 2 => true,
            _ => bail!("worker status"),
        };
        ensure!(
            r.word()? <= 1 && read_str(r)?.is_empty(),
            "custom thread exception handler"
        );
        ensure!(
            reference(r)? == [0] && r.byte()? == 255,
            "object thread procedure"
        );
        let pc = cpu(r, self.code, active)?;
        let result = self.object(r, depth)?;
        ensure!(r.word()? == 0, "extended worker processor");
        let mut f = Fiber {
            owner: Some(id),
            pc,
            stack: self.array(r, self.limit - 1, depth)?,
            ..Default::default()
        };
        stack::unpack(r, &mut f, self.code)?;
        f.frame.args = self.array(r, 256, depth)?;
        if active {
            ensure!(self.workers.len() < 32, "too many workers");
            self.workers.push(f)
        } else if result != Value::Null {
            self.results.insert(id, result);
        }
        Ok(())
    }
    fn resolve(&self, path: &[u32]) -> Result<Value> {
        let mut it = path.iter().copied();
        let mode = it.next().context("empty context path")?;
        let mut value = match mode {
            3 | 4 => Value::Table(mode as usize - 3),
            1 => {
                let raw = it.next().context("missing stack index")? as usize;
                let i = raw
                    .checked_sub(self.markers.partition_point(|&k| k < raw))
                    .context("stack index")?;
                ensure!(
                    self.markers.binary_search(&raw).is_err(),
                    "reference to return address"
                );
                let v = self.task.stack.get(i).context("stack path")?;
                if matches!(v, Value::Table(_)) {
                    v.clone()
                } else {
                    Value::Ref(i)
                }
            }
            6 => self
                .task
                .frame
                .args
                .get(it.next().context("missing argument")? as usize)
                .context("argument path")?
                .clone(),
            _ => bail!("invalid reference mode {mode}"),
        };
        for index in it {
            let Value::Table(t) = value else {
                bail!("non-container context path")
            };
            let s = *self
                .arena
                .tables
                .get(t)
                .and_then(|t| t.slots.get(index as usize))
                .context("context slot path")?;
            value = match &self.arena.slots[s] {
                Value::Table(id) => Value::Table(*id),
                _ => Value::Slot(s),
            };
        }
        ensure!(
            !matches!(value,Value::Slot(i) if i>=262144),
            "unresolved reference"
        );
        Ok(value)
    }
    fn fix(&mut self) -> Result<()> {
        let resolved = self
            .paths
            .iter()
            .map(|p| self.resolve(p))
            .collect::<Result<Vec<_>>>()?;
        let fix = |v: &mut Value| -> Result<()> {
            if let Value::Slot(i) = v
                && *i >= 262144
            {
                *v = resolved
                    .get(usize::MAX - *i)
                    .context("reference index")?
                    .clone();
            }
            Ok(())
        };
        for value in self.arena.slots.iter_mut().chain(self.results.values_mut()) {
            fix(value)?;
        }
        for f in std::iter::once(&mut self.task).chain(&mut self.workers) {
            for v in f.stack.iter_mut().chain(&mut f.frame.args) {
                fix(v)?;
            }
        }
        Ok(())
    }
    fn schedule(&mut self, r: &mut Reader, now: u64) -> Result<VecDeque<Fiber>> {
        ensure!(r.word()? == 1, "scheduler version");
        for _ in 0..count(r, 65536)? {
            let a = r.word()? as usize;
            ensure!(a < self.code, "startup address");
            self.task.startup.push(a);
        }
        let n = count(r, 32)?;
        ensure!(n == self.workers.len(), "worker count");
        let mut workers = std::mem::take(&mut self.workers)
            .into_iter()
            .map(Some)
            .collect::<Vec<_>>();
        let mut queue = VecDeque::new();
        for _ in 0..n {
            let mut f = workers
                .get_mut(r.word()? as usize)
                .and_then(Option::take)
                .context("worker order")?;
            f.wake = now.saturating_add(u64le(r)?);
            f.event_result = match r.word()? {
                u32::MAX => None,
                v @ 0..=1 => Some(v.into()),
                _ => bail!("worker result"),
            };
            for (dest, name) in [(&mut f.event_wait, "ThreadEvent"), (&mut f.join, "Thread")] {
                let size = count(r, 32)?;
                if size == 0 {
                    continue;
                }
                let path = (0..size).map(|_| r.word()).collect::<Result<Vec<_>>>()?;
                let Value::Table(id) = self.resolve(&path)? else {
                    bail!("missing wait owner")
                };
                ensure!(self.arena.class_name(id) == Some(name), "wrong wait owner");
                let ms = u64le(r)?;
                *dest = Some((id, (ms != u64::MAX).then(|| now.saturating_add(ms))));
            }
            ensure!(
                f.event_wait.is_none() || f.join.is_none(),
                "conflicting waits"
            );
            queue.push_back(f);
        }
        finish(r)?;
        Ok(queue)
    }
}

pub(super) fn restore(vm: &mut Vm, file: usize, data: &[u8], now: u64) -> Result<usize> {
    let ctx = records(data, "Cotopha Script Context")?;
    let get = |key: &[u8; 8]| -> Result<Reader<'_>> {
        Ok(Reader {
            data: ctx.get(key).context("missing context record")?,
            at: 0,
        })
    };
    let mut heap = get(b"heap    ")?;
    ensure!(
        heap.word()? == 12 && heap.take(12)? == [0; 12],
        "nonempty Sakura2 object heap"
    );
    finish(&heap)?;
    let mut processor = get(b"context ")?;
    let code = vm.image.code.len();
    let pc = cpu(&mut processor, code, true)?;
    ensure!(
        processor.byte()? == 255 && processor.word()? == 0,
        "extended processor"
    );
    finish(&processor)?;
    let mut d = Decoder::new(vm, file, pc);
    let mut global = get(b"global  ")?;
    let (keys, slots) = d.arena.global_layout()?;
    ensure!(
        global.word()? as usize == keys.len(),
        "global count changed"
    );
    for key in keys {
        ensure!(key == read_str(&mut global)?, "global name changed");
    }
    let values = d.array(&mut global, slots.len(), 0)?;
    ensure!(values.len() == slots.len(), "global value count");
    finish(&global)?;
    for (i, v) in slots.into_iter().zip(values) {
        d.arena.slots[i] = v;
    }
    let mut stack = get(b"stack   ")?;
    d.task.stack = d.array(&mut stack, d.limit - 1, 0)?;
    d.markers = stack::unpack(&mut stack, &mut d.task, d.code)?;
    finish(&stack)?;
    let mut args = get(b"argument")?;
    d.task.frame.args = d.array(&mut args, 256, 0)?;
    finish(&args)?;
    d.fix()?;
    let queue = if ctx.contains_key(b"crysched") {
        d.schedule(&mut get(b"crysched")?, now)?
    } else {
        d.workers.into()
    };
    vm.variables.commit_arena(d.arena);
    vm.task = d.task;
    vm.queue = queue;
    vm.events = d.events;
    vm.results = d.results;
    vm.collect();
    Ok(pc)
}

pub(super) fn title(vm: &mut Vm, data: &[u8], dest: Option<Value>) -> Result<()> {
    let mut d = Decoder::new(vm, usize::MAX, 0);
    let mut r = Reader { data, at: 0 };
    let v = d.object(&mut r, 0)?;
    finish(&r)?;
    ensure!(
        d.paths.is_empty() && d.workers.is_empty() && d.events.is_empty() && d.results.is_empty(),
        "nonlocal title"
    );
    let dst = match dest {
        Some(Value::Slot(i)) => d.arena.slots.get_mut(i),
        Some(Value::Ref(i)) => vm.task.stack.get_mut(i),
        _ => None,
    }
    .context("title destination")?;
    if let (Value::Table(to), Value::Table(from)) = (&*dst, &v) {
        let (to, from) = (*to, *from);
        ensure!(
            to >= 2 && d.arena.class_name(to) == d.arena.class_name(from),
            "incompatible title type"
        );
        let src = &d.arena.tables[from];
        let hash = |t: &crate::image::Table| matches!(t.elements, Some((None, _)));
        ensure!(
            hash(src) == hash(&d.arena.tables[to]),
            "incompatible title container"
        );
        d.arena.tables[to] = src.clone();
    } else {
        *dst = dst.assign(v)?;
    }
    vm.variables.commit_arena(d.arena);
    Ok(())
}
