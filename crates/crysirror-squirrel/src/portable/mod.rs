// SPDX-License-Identifier: MPL-2.0
//! Portable Squirrel 3 closures. The VM owns all references and coroutine stacks.
//! Instruction layout and stream tags follow vendor/squirrel at f9267f2f.
use super::{Argument, Callable, Export};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value as Json;
use std::{collections::HashMap, rc::Rc};
mod compiler;
mod heap;
mod lex;
mod machine;
mod stream;
use V::*;
use heap::*;
use machine::*;

#[derive(Clone, Debug, Default, PartialEq)]
enum V {
    #[default]
    Null,
    B(bool),
    I(i64),
    F(f64),
    S(Rc<str>),
    Obj(u32),
    Weak(u32),
    Cell(u32),
    Host(u32),
    Helper(&'static str, bool),
    Field(u32),
    Native(&'static str),
}
fn string(s: &str) -> V {
    S(s.into())
}
#[derive(Clone, Copy, Debug)]
struct Op(u8, i32, i32, i32, i32);
#[derive(Default, Debug)]
struct Code {
    legacy: bool,
    name: String,
    pool: Vec<V>,
    params: Vec<String>,
    outer: Vec<(bool, i32, String)>,
    defaults: Vec<i32>,
    ops: Vec<Op>,
    children: Vec<Rc<Code>>,
    slots: i32,
    variadic: bool,
    generator: bool,
}
impl Code {
    fn literal(&self, i: i32) -> Result<V> {
        self.pool
            .get(i as usize)
            .cloned()
            .context("invalid literal")
    }
}
type Callback = Box<dyn FnMut(u32, Vec<Export>) -> Result<Argument<'static>>>;
pub struct Interpreter {
    heap: Heap,
    refs: Vec<V>,
    jobs: HashMap<u32, Task>,
    host: Callback,
}
impl Interpreter {
    pub fn new(mut f: impl FnMut(Vec<Json>) -> Result<Json> + 'static) -> Result<Self> {
        let mut vm = Self::with_bindings(move |_, a| Ok(Argument::Owned(f(a)?)))?;
        vm.heap.rawput(&Obj(0), string("__host"), Host(0))?;
        Ok(vm)
    }
    /// Use the Win32 Unicode build's SQChar indexing and extended string delegates.
    pub fn with_utf16_strings(mut self) -> Self {
        self.heap.wide = true;
        self
    }
    pub fn with_bindings(
        mut f: impl FnMut(u32, Vec<Json>) -> Result<Argument<'static>> + 'static,
    ) -> Result<Self> {
        Self::with_exports(move |id, args| {
            f(
                id,
                args.into_iter()
                    .map(Export::into_json)
                    .collect::<Result<_>>()?,
            )
        })
    }
    /// Preserve typed arguments, including receivers inside callback parameters.
    pub fn with_exports(
        f: impl FnMut(u32, Vec<Export>) -> Result<Argument<'static>> + 'static,
    ) -> Result<Self> {
        Ok(Self {
            heap: Heap::new()?,
            refs: vec![],
            jobs: HashMap::new(),
            host: Box::new(f),
        })
    }
    /// Install an explicit global in this session, without encoding capabilities in JSON.
    pub fn bind(&mut self, name: &str, arg: Argument<'_>) -> Result<()> {
        let v = self.heap.argument(&arg, &self.refs, 0)?;
        self.heap.rawput(&Obj(0), string(name), v)
    }
    pub fn bytecode(&mut self, text: &str, big: bool) -> Result<Vec<u8>> {
        stream::write(&compiler::compile(text)?, big)
    }
    /// Compile the Win32 KiriKiri Squirrel 2.2.4 closure stream.
    pub fn bytecode_224(&mut self, text: &str, big: bool) -> Result<Vec<u8>> {
        stream::write_legacy(&compiler::compile(text)?, big)
    }
    fn save(&mut self, v: V) -> Result<u32> {
        ensure!(self.refs.len() < 16384, "closure budget");
        self.refs.push(v);
        Ok(self.refs.len() as u32 - 1)
    }
    fn gc(&mut self) {
        self.heap.collect(&self.refs, self.jobs.values())
    }
    /// Drop the host's strong reference. Guest code may still query invalidation.
    pub fn release_receiver(&mut self, id: u32) {
        self.heap.receivers.remove(&id);
    }
    /// Resolve a guest extension of a host object. A returned function keeps
    /// its receiver even when the host calls it outside the original frame.
    pub fn receiver_slot(&mut self, id: u32, name: &str) -> Result<Option<Json>> {
        self.receiver_slot_export(id, name)?
            .map(Export::into_json)
            .transpose()
    }
    pub fn receiver_slot_export(&mut self, id: u32, name: &str) -> Result<Option<Export>> {
        let receiver = self
            .heap
            .receivers
            .get(&id)
            .context("expired instance")?
            .clone();
        let Some(mut value) = self.heap.lookup(&receiver, &string(name)) else {
            return Ok(None);
        };
        if matches!(value, Field(_) | Host(_) | Helper(..) | Native(_)) {
            return Ok(None);
        }
        if let Ok(Object::Function(mut f)) = self.heap.obj(&value).cloned() {
            f.env = receiver;
            if let Some(n)=self.refs.iter().position(|slot|matches!(self.heap.obj(slot),Ok(Object::Function(saved)) if Rc::ptr_eq(&saved.code,&f.code)&&saved.env==f.env&&saved.outer==f.outer&&saved.defaults==f.defaults)) {
                return Ok(Some(Export::Function(n as u32)));
            }
            value = self.heap.alloc(Object::Function(f))?;
        }
        Ok(Some(self.output(&value)?))
    }
    /// Write only declared guest slots. Host properties belong to their owner.
    pub fn put_receiver_slot(&mut self, id: u32, name: &str, arg: &Argument<'_>) -> Result<bool> {
        let receiver = self
            .heap
            .receivers
            .get(&id)
            .context("expired instance")?
            .clone();
        let key = string(name);
        match self.heap.lookup(&receiver, &key) {
            None | Some(Field(_) | Host(_) | Helper(..) | Native(_)) => Ok(false),
            _ => {
                let v = self.heap.argument(arg, &self.refs, 0)?;
                self.heap.rawput(&receiver, key, v)?;
                Ok(true)
            }
        }
    }
    pub fn resolve(&mut self, name: &str) -> Result<u32> {
        let v = self.heap.get(&Obj(0), &string(name), false)?;
        ensure!(self.heap.callable(&v), "not callable");
        self.save(v)
    }
    pub fn compile(&mut self, text: &str) -> Result<u32> {
        self.gc();
        let v = self
            .heap
            .function(Rc::new(compiler::compile(text)?), vec![], vec![])?;
        self.save(v)
    }
    /// Decode a checked, owner-local closure. Never pass untrusted bytes to a native backend.
    pub fn load_bytecode(&mut self, data: &[u8]) -> Result<u32> {
        self.gc();
        let code = stream::read(data)?;
        let v = self.heap.function(code, vec![], vec![])?;
        self.save(v)
    }
    fn target(&mut self, t: Callable<'_>) -> Result<V> {
        match t {
            Callable::Source(s) => {
                self.heap
                    .function(Rc::new(compiler::compile(s)?), vec![], vec![])
            }
            Callable::Bytecode(bytes) => self.heap.function(stream::read(bytes)?, vec![], vec![]),
            Callable::Global(s) => self.heap.get(&Obj(0), &string(s), false),
            Callable::Closure(i) => self
                .refs
                .get(i as usize)
                .cloned()
                .context("unknown closure"),
        }
    }
    pub fn invoke(&mut self, t: Callable<'_>, a: &[Json], budget: u64) -> Result<Json> {
        self.invoke_bound(t, &a.iter().map(Argument::Data).collect::<Vec<_>>(), budget)
    }
    fn args(&mut self, a: &[Argument<'_>]) -> Result<Vec<V>> {
        ensure!(a.len() <= 254, "argument limit");
        a.iter()
            .map(|arg| self.heap.argument(arg, &self.refs, 0))
            .collect()
    }
    pub fn invoke_bound(
        &mut self,
        t: Callable<'_>,
        a: &[Argument<'_>],
        budget: u64,
    ) -> Result<Json> {
        self.invoke_export(t, a, budget, |_| {
            bail!("host object requires a typed receiver")
        })
    }
    /// Return host objects out of band so a guest dictionary cannot forge a ticket.
    pub fn invoke_export<T: From<Json>>(
        &mut self,
        t: Callable<'_>,
        a: &[Argument<'_>],
        budget: u64,
        receiver: impl FnOnce(u32) -> Result<T>,
    ) -> Result<T> {
        match self.invoke_typed(t, a, budget)? {
            Export::Receiver(ticket) => receiver(ticket),
            other => Ok(other.into_json()?.into()),
        }
    }
    /// Return session-local references at any depth without encoding them in data.
    pub fn invoke_typed(
        &mut self,
        t: Callable<'_>,
        a: &[Argument<'_>],
        budget: u64,
    ) -> Result<Export> {
        self.gc();
        let f = self.target(t)?;
        let args = self.args(a)?;
        let mut task = Task::new(f, args);
        let (paused, v) = self.run(&mut task, Null, budget)?;
        ensure!(!paused, "suspend outside a thread");
        self.output(&v)
    }
    pub fn fork(&mut self, text: &str, a: &[Json]) -> Result<u32> {
        self.fork_bound(text, &a.iter().map(Argument::Data).collect::<Vec<_>>())
    }
    pub fn fork_bound(&mut self, text: &str, a: &[Argument<'_>]) -> Result<u32> {
        self.fork_callable(Callable::Source(text), a)
    }
    pub fn fork_callable(&mut self, target: Callable<'_>, a: &[Argument<'_>]) -> Result<u32> {
        self.gc();
        let id = (0..64)
            .find(|n| !self.jobs.contains_key(n))
            .context("thread limit")?;
        let v = self.target(target)?;
        let args = self.args(a)?;
        self.jobs.insert(id, Task::new(v, args));
        Ok(id)
    }
    pub fn step(&mut self, id: u32, wake: &Json, budget: u64) -> Result<(bool, Json)> {
        self.step_with(id, wake, budget, Export::into_json)
    }
    pub fn step_typed(&mut self, id: u32, wake: &Json, budget: u64) -> Result<(bool, Export)> {
        self.step_with(id, wake, budget, Ok)
    }
    fn step_with<T>(
        &mut self,
        id: u32,
        wake: &Json,
        budget: u64,
        convert: impl FnOnce(Export) -> Result<T>,
    ) -> Result<(bool, T)> {
        self.gc();
        let mut task = self.jobs.remove(&id).context("inactive thread")?;
        let wake = self.heap.json(wake, 0)?;
        let (paused, v) = self.run(&mut task, wake, budget)?;
        let exit = convert(self.output(&v)?)?;
        if paused {
            self.jobs.insert(id, task);
        }
        Ok((paused, exit))
    }
    pub fn cancel(&mut self, id: u32) -> Result<()> {
        self.jobs.remove(&id).context("inactive thread")?;
        Ok(())
    }
    pub fn eval(&mut self, text: &str, budget: u64) -> Result<()> {
        self.invoke(Callable::Source(text), &[], budget).map(drop)
    }
    pub fn call(&mut self, name: &str, budget: u64) -> Result<()> {
        self.invoke(Callable::Global(name), &[], budget).map(drop)
    }
    pub fn callback(&mut self, id: u32, budget: u64) -> Result<()> {
        self.invoke(Callable::Closure(id), &[], budget).map(drop)
    }
}
