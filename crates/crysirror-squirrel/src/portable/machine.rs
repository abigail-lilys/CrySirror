// SPDX-License-Identifier: MPL-2.0
//! Checked register execution. No bytecode-provided values are addresses.
use super::*;
mod builtins;
mod format;
#[derive(Default)]
pub(super) struct Task {
    start: Option<(V, Vec<V>)>,
    frames: Vec<Frame>,
    resume: i32,
}
#[derive(Clone)]
pub(super) struct Frame {
    generator: Option<V>,
    vargs: Vec<V>,
    function: Func,
    slots: Vec<V>,
    pc: usize,
    ret: i32,
    instance: Option<V>,
    traps: Vec<(usize, i32)>,
}
impl Task {
    pub fn new(f: V, a: Vec<V>) -> Self {
        Self {
            start: Some((f, a)),
            ..Default::default()
        }
    }
    pub fn roots(&self, out: &mut Vec<V>) {
        if let Some((f, args)) = &self.start {
            out.push(f.clone());
            out.extend_from_slice(args)
        }
        for frame in &self.frames {
            frame.roots(out)
        }
    }
}
enum Action {
    Yield(V),
    Resume(i32, V),
    Next,
    Call(i32, V, V, Vec<V>),
    Return(V),
    Pause(i32, V),
    Throw(V),
}
impl Frame {
    pub(super) fn roots(&self, out: &mut Vec<V>) {
        out.extend_from_slice(&self.slots);
        out.extend_from_slice(&self.vargs);
        out.extend_from_slice(&self.function.outer);
        out.extend_from_slice(&self.function.defaults);
        out.push(self.function.env.clone());
        out.extend(self.instance.clone());
        out.extend(self.generator.clone());
    }
    fn get(&self, h: &Heap, r: i32) -> Result<V> {
        let v = self.slots.get(r as usize).context("source register")?;
        Ok(if matches!(v, Cell(_)) {
            h.unbox(v)
        } else {
            v.clone()
        })
    }
    fn set(&mut self, h: &mut Heap, r: i32, v: V) -> Result<()> {
        if r == 255 {
            return Ok(());
        }
        let dest = self.slots.get_mut(r as usize).context("target register")?;
        if let Cell(_) = dest {
            *h.obj_mut(dest)? = Object::Boxed(v)
        } else {
            *dest = v
        }
        Ok(())
    }
    fn capture(&mut self, h: &mut Heap, r: i32) -> Result<V> {
        let dest = self
            .slots
            .get_mut(r as usize)
            .context("invalid capture register")?;
        if !matches!(dest, Cell(_)) {
            *dest = Cell(h.alloc(Object::Boxed(dest.clone()))?.id()?)
        }
        Ok(dest.clone())
    }
    fn jump(&mut self, by: i32) -> Result<()> {
        self.pc = self
            .pc
            .checked_add_signed(by as isize)
            .context("bad jump")?;
        Ok(())
    }
    fn step(&mut self, h: &mut Heap, host: &mut Callback, refs: &[V]) -> Result<Action> {
        let code = Rc::clone(&self.function.code);
        let &Op(op, a, b, c, d) = code.ops.get(self.pc).context("program counter")?;
        self.pc += 1;
        macro_rules! read {
            ($i:expr) => {
                self.get(h, $i)?
            };
        }
        macro_rules! put {
            ($i:expr,$v:expr) => {{
                let v = $v;
                self.set(h, $i, v)?
            }};
        }
        let value = match op {
            0 => return Ok(Action::Next),
            1 => code.literal(b)?,
            2 => I(b.into()),
            3 => F(f32::from_bits(b as u32).into()),
            4 => {
                put!(c, code.literal(d)?);
                code.literal(b)?
            }
            5 | 6 => {
                ensure!(d > 0, "missing receiver");
                let args = (1..d)
                    .map(|i| self.get(h, c + i))
                    .collect::<Result<Vec<_>>>()?;
                return Ok(Action::Call(a, read!(b), read!(c), args));
            }
            7 | 8 => {
                let key = if op == 8 { code.literal(b)? } else { read!(b) };
                let object = read!(c);
                let f = h.member(&object, &key, c == 0, host, refs)?;
                put!(d, object);
                f
            }
            9 => h.member(&read!(c), &code.literal(b)?, c == 0, host, refs)?,
            10 => read!(b),
            11 | 13 | 58 => {
                let mut object = read!(b);
                let k = read!(c);
                let v = read!(d);
                if op == 13 && h.lookup(&object, &k).is_none() {
                    ensure!(
                        b == 0 && h.lookup(&Obj(0), &k).is_some(),
                        "assignment to unknown slot {}",
                        k.text().unwrap_or_default()
                    );
                    object = Obj(0)
                }
                if let Some(Field(id)) = h.lookup(&object, &k) {
                    return Ok(Action::Call(a, Host(id), object, vec![string("set"), k, v]));
                }
                h.rawput(&object, k, v.clone())?;
                if op == 58 {
                    return Ok(Action::Next);
                }
                v
            }
            12 => h.native("rawdelete", read!(b), vec![read!(c)])?,
            14 => h.member(&read!(b), &read!(c), b == 0, host, refs)?,
            15 | 16 => {
                let right = if d == 0 { read!(b) } else { code.literal(b)? };
                B(read!(c).same(&right) == (op == 15))
            }
            17..=22 | 40 => binary(op, d, &read!(c), &read!(b))?,
            23 => return Ok(Action::Return(if a == 255 { Null } else { read!(b) })),
            24 => {
                ensure!((0..=255).contains(&b), "null count");
                for i in 0..b {
                    put!(a + i, Null)
                }
                return Ok(Action::Next);
            }
            25 => Obj(0),
            26 => B(b != 0),
            27 => {
                put!(a, read!(b));
                put!(c, read!(d));
                return Ok(Action::Next);
            }
            28..=30 => {
                if op == 28
                    || if op == 29 {
                        !binary(40, d, &read!(c), &read!(a))?.truth()
                    } else {
                        !read!(a).truth()
                    }
                {
                    self.jump(b)?
                }
                return Ok(Action::Next);
            }
            31 | 32 => {
                let cell = self.function.outer.get(b as usize).context("outer index")?;
                if op == 31 {
                    let v = read!(c);
                    *h.obj_mut(cell)? = Object::Boxed(v.clone());
                    v
                } else {
                    h.unbox(cell)
                }
            }
            33 => match d {
                0 => h.map("table", Null)?,
                1 => h.list(vec![])?,
                2 => h.map("class", if b < 0 { Null } else { read!(b) })?,
                _ => bail!("invalid object kind"),
            },
            34 => {
                let value = match c {
                    0 => read!(b),
                    1 => code.literal(b)?,
                    2 => I(b.into()),
                    3 => F(f32::from_bits(b as u32).into()),
                    4 => B(b != 0),
                    _ => bail!("invalid array literal"),
                };
                h.native("append", read!(a), vec![value])?;
                return Ok(Action::Next);
            }
            35..=39 => {
                let slot = matches!(op, 35 | 36 | 38);
                let (obj, key) = if slot {
                    (
                        read!(if op == 35 { (b as u32 >> 16) as i32 } else { b }),
                        read!(c),
                    )
                } else {
                    (Null, Null)
                };
                let old = if slot {
                    h.member(&obj, &key, false, host, refs)?
                } else {
                    read!(b)
                };
                let updated = if op == 35 {
                    binary(
                        match d as u8 {
                            b'+' => 17,
                            b'-' => 18,
                            b'*' => 19,
                            b'/' => 20,
                            b'%' => 21,
                            _ => bail!("compound op"),
                        },
                        0,
                        &old,
                        &read!(b & 65535),
                    )?
                } else {
                    binary(17, 0, &old, &I(d as i8 as i64))?
                };
                if slot {
                    if let Some(Field(id)) = h.lookup(&obj, &key) {
                        if op >= 38 {
                            put!(a, old);
                        }
                        return Ok(Action::Call(
                            if op >= 38 { 255 } else { a },
                            Host(id),
                            obj,
                            vec![string("set"), key, updated],
                        ));
                    }
                    h.rawput(&obj, key, updated.clone())?
                } else {
                    put!(b, updated.clone())
                }
                if op == 37 {
                    return Ok(Action::Next);
                }
                if op >= 38 { old } else { updated }
            }
            41 => B(h.lookup(&read!(b), &read!(c)).is_some()),
            42 => {
                let class = read!(b);
                let mut o = read!(c);
                let mut found = false;
                if h.kind(&o) == "instance" {
                    for _ in 0..64 {
                        let Object::Map { base, .. } = h.obj(&o)? else {
                            break;
                        };
                        if base == &class {
                            found = true;
                            break;
                        }
                        if base == &Null {
                            break;
                        }
                        o = base.clone()
                    }
                }
                B(found)
            }
            43 | 44 => {
                let x = read!(c);
                if x.truth() != (op == 44) {
                    return Ok(Action::Next);
                }
                self.jump(b)?;
                x
            }
            45 => match read!(b) {
                I(v) => I(v.wrapping_neg()),
                F(f) => F(-f),
                _ => bail!("numeric operand"),
            },
            46 => B(!read!(b).truth()),
            47 => I(!read!(b).int()?),
            48 => {
                let sub = code.children.get(b as usize).context("nested code")?;
                let mut outer = vec![];
                for (up, k, _) in &sub.outer {
                    outer.push(if sub.legacy && *k < 0 {
                        h.get(&read!(0), &string(&sub.outer[outer.len()].2), true)?
                    } else if *up {
                        self.function
                            .outer
                            .get(*k as usize)
                            .context("parent capture")?
                            .clone()
                    } else {
                        if sub.legacy {
                            self.get(h, *k)?
                        } else {
                            self.capture(h, *k)?
                        }
                    });
                }
                let defaults = sub
                    .defaults
                    .iter()
                    .map(|&k| self.get(h, k))
                    .collect::<Result<_>>()?;
                let env = if c == 255 { Null } else { read!(c) };
                h.alloc(Object::Function(Func {
                    code: sub.clone(),
                    outer,
                    defaults,
                    env,
                }))?
            }
            49 => {
                ensure!(self.generator.is_some(), "yield outside generator");
                let result = if a == 255 { Null } else { read!(b) };
                if !code.legacy {
                    self.slots
                        .get_mut(c as usize..)
                        .context("yield slots")?
                        .fill(Null);
                }
                return Ok(Action::Yield(result));
            }
            50 => return Ok(Action::Resume(a, read!(b))),
            51 => {
                let i = match read!(c + 2) {
                    Null => 0,
                    I(n) if n >= 0 => n as usize,
                    _ => bail!("invalid iteration state"),
                };
                let target = read!(a);
                if let Ok(Object::Generator { dead, .. }) = h.obj(&target) {
                    if *dead {
                        self.jump(b)?;
                        return Ok(Action::Next);
                    }
                    put!(c, I(i as i64));
                    put!(
                        c + 2,
                        I(i64::try_from(i)?
                            .checked_add(1)
                            .context("iterator overflow")?)
                    );
                    return Ok(Action::Resume(c + 1, target));
                }
                let next = match &target {
                    S(s) => h.code_unit(s, i).map(|v| (I(i as i64), v)),
                    _ => match h.obj(&target)? {
                        Object::Map { items, .. } => items.get(i).cloned(),
                        Object::List(items) => items.get(i).map(|v| (I(i as i64), v.clone())),
                        _ => bail!("not iterable"),
                    },
                };
                if let Some((k, v)) = next {
                    put!(c, k);
                    put!(c + 1, h.unbox(&v));
                    put!(c + 2, I(i as i64 + 1));
                    self.jump(1)?;
                } else {
                    self.jump(b)?
                }
                return Ok(Action::Next);
            }
            52 => {
                if let Object::Generator { dead: true, .. } = h.obj(&read!(a))? {
                    self.jump(b.checked_sub(1).context("iterator jump")?)?;
                }
                return Ok(Action::Next);
            }
            53 => {
                let v = read!(b);
                let o = h.obj(&v)?;
                ensure!(
                    matches!(o, Object::Map { .. } | Object::List(_)),
                    "object cannot be cloned"
                );
                h.alloc(o.clone())?
            }
            54 => string(h.kind(&read!(b))),
            55 => {
                ensure!(self.traps.len() < 64, "trap limit");
                self.traps.push((
                    self.pc
                        .checked_add_signed(b as isize)
                        .context("trap offset")?,
                    a,
                ));
                return Ok(Action::Next);
            }
            56 => {
                self.traps.truncate(
                    self.traps
                        .len()
                        .checked_sub(a as usize)
                        .context("trap count")?,
                );
                return Ok(Action::Next);
            }
            57 => return Ok(Action::Throw(read!(a))),
            59 => {
                let class = h.native("getclass", read!(0), vec![])?;
                h.native("getbase", class, vec![])?
            }
            60 => {
                for v in self
                    .slots
                    .get_mut(b as usize..)
                    .context("closing register")?
                {
                    if matches!(v, Cell(_)) {
                        *v = h.unbox(v)
                    }
                }
                return Ok(Action::Next);
            }
            // Private opcodes lowered from Squirrel 2.2.4 by the reader.
            61 => {
                if read!(a).truth() {
                    self.jump(b)?
                }
                return Ok(Action::Next);
            }
            62 => I(self.vargs.len() as i64),
            63 => self
                .vargs
                .get(read!(b).int()? as usize)
                .cloned()
                .context("vararg index")?,
            64 => h.native("getbase", read!(b), vec![])?,
            65 => {
                let v = binary(d as u8, 0, &read!(b), &read!(c))?;
                put!(b, v.clone());
                v
            }
            66 => h.native("setdelegate", read!(b), vec![read!(c)])?,
            _ => bail!("unsupported Squirrel instruction {op:#x}"),
        };
        put!(a, value);
        Ok(Action::Next)
    }
}
fn binary(op: u8, mode: i32, a: &V, b: &V) -> Result<V> {
    if op == 17 && (matches!(a, S(_)) || matches!(b, S(_))) {
        let mut s = a.text()?;
        s.push_str(&b.text()?);
        ensure!(s.len() <= 1 << 20, "string size");
        return Ok(string(&s));
    }
    if op == 40 {
        let order = match (a, b) {
            (S(x), S(y)) => x.cmp(y),
            (I(x), I(y)) => x.cmp(y),
            _ if a.same(b) => std::cmp::Ordering::Equal,
            (Null, _) => std::cmp::Ordering::Less,
            (_, Null) => std::cmp::Ordering::Greater,
            _ => a
                .float()?
                .partial_cmp(&b.float()?)
                .context("not comparable")?,
        };
        return Ok(match mode {
            0 => B(order.is_gt()),
            2 => B(order.is_ge()),
            3 => B(order.is_lt()),
            4 => B(order.is_le()),
            5 => I(order as i64),
            _ => bail!("comparison"),
        });
    }
    if let (I(x), I(y)) = (a, b) {
        return Ok(I(match op {
            17 => x.wrapping_add(*y),
            18 => x.wrapping_sub(*y),
            19 => x.wrapping_mul(*y),
            20 => x.checked_div(*y).context("invalid division")?,
            21 => x.checked_rem(*y).context("invalid remainder")?,
            22 => match mode {
                0 => x & y,
                2 => x | y,
                3 => x ^ y,
                4 => x.wrapping_shl(*y as u32),
                5 => x.wrapping_shr(*y as u32),
                6 => (*x as u64).wrapping_shr(*y as u32) as i64,
                _ => bail!("bit operation"),
            },
            _ => bail!("integer operation"),
        }));
    }
    let (x, y) = (a.float()?, b.float()?);
    Ok(F(match op {
        17 => x + y,
        18 => x - y,
        19 => x * y,
        20 => x / y,
        21 => x % y,
        _ => bail!("numeric operation"),
    }))
}
impl Interpreter {
    fn begin(
        &mut self,
        task: &mut Task,
        dst: i32,
        mut f: V,
        mut this: V,
        mut args: Vec<V>,
    ) -> Result<Option<V>> {
        ensure!(task.frames.len() < 128, "call depth");
        let mut instance = None;
        for _ in 0..16 {
            match f {
                Native("call" | "acall") => {
                    if f == Native("acall") {
                        let Object::List(values) =
                            self.heap.obj(args.first().context("missing arguments")?)?
                        else {
                            bail!("acall requires array")
                        };
                        args = values.clone();
                    }
                    ensure!(!args.is_empty(), "call receiver");
                    f = this;
                    this = args.remove(0);
                }
                Native(name) => return Ok(Some(self.heap.native(name, this, args)?)),
                Helper(name, bind) => {
                    let ticket = self.heap.receiver(&this).context("missing host receiver")?;
                    if bind && args.len() == 1 {
                        let mut function = self.heap.get(&this, &args[0], false)?;
                        if let Ok(Object::Function(mut fun)) = self.heap.obj(&function).cloned() {
                            fun.env = this.clone();
                            function = self.heap.alloc(Object::Function(fun))?;
                        }
                        args.push(function)
                    }
                    args.insert(0, string(name));
                    f = Host(ticket);
                }
                Host(id) => {
                    let args = args.iter().map(|v| self.output(v)).collect::<Result<_>>()?;
                    let result = (self.host)(id, args)?;
                    if let Argument::Instance { ticket, fields } = result {
                        let Object::Map {
                            kind: "instance",
                            receiver,
                            ..
                        } = self.heap.obj_mut(&this)?
                        else {
                            bail!("constructor receiver")
                        };
                        ensure!(receiver.is_none(), "duplicate construction");
                        *receiver = Some(ticket);
                        ensure!(
                            self.heap.receivers.len() < 4096
                                && !self.heap.receivers.contains_key(&ticket),
                            "host instance limit or duplicate receiver"
                        );
                        self.heap.receivers.insert(ticket, this.clone());
                        for name in fields {
                            let key = string(&name);
                            if self.heap.lookup(&this, &key).is_none() {
                                self.heap.rawput(&this, key, Field(ticket))?
                            }
                        }
                        return Ok(Some(this));
                    }
                    return Ok(Some(self.heap.argument(&result, &self.refs, 0)?));
                }
                _ if self.heap.kind(&f) == "class" => {
                    this = self.heap.map("instance", f.clone())?;
                    instance = Some(this.clone());
                    let Some(cons) = self.heap.lookup(&f, &string("constructor")) else {
                        return Ok(instance);
                    };
                    f = cons;
                }
                _ => {
                    let Object::Function(function) = self.heap.obj(&f)?.clone() else {
                        bail!("value not callable")
                    };
                    let code = &function.code;
                    let generator = code.generator;
                    let count = code.params.len() - 1 - usize::from(code.variadic && !code.legacy);
                    ensure!(
                        args.len() + function.defaults.len() >= count
                            && (code.variadic || args.len() <= count),
                        "{} argument count",
                        code.name
                    );
                    if args.len() < count {
                        args.extend_from_slice(
                            &function.defaults[function.defaults.len() - (count - args.len())..],
                        )
                    }
                    let mut vargs = vec![];
                    if code.variadic {
                        let extra = args.split_off(count);
                        if code.legacy {
                            vargs = extra;
                        } else {
                            args.push(self.heap.list(extra)?)
                        }
                    }
                    let mut slots = Vec::with_capacity(code.slots as usize);
                    slots.push(if function.env != Null {
                        function.env.clone()
                    } else {
                        this
                    });
                    slots.append(&mut args);
                    slots.resize(code.slots as usize, Null);
                    let frame = Frame {
                        generator: None,
                        vargs,
                        function,
                        slots,
                        pc: 0,
                        ret: dst,
                        instance,
                        traps: vec![],
                    };
                    if generator {
                        let cost = frame.slots.len()
                            + frame.function.outer.len()
                            + frame.function.defaults.len()
                            + 3;
                        return Ok(Some(self.heap.alloc(Object::Generator {
                            frame: Some(Box::new(frame)),
                            dead: false,
                            cost,
                        })?));
                    }
                    task.frames.push(frame);
                    return Ok(None);
                }
            }
        }
        bail!("indirect call depth")
    }
    pub(super) fn run(&mut self, task: &mut Task, wake: V, mut budget: u64) -> Result<(bool, V)> {
        if let Some((f, args)) = task.start.take() {
            if let Some(value) = self.begin(task, 255, f, Obj(0), args)? {
                return Ok((false, value));
            }
        } else {
            task.frames
                .last_mut()
                .context("missing thread frame")?
                .set(&mut self.heap, task.resume, wake)?
        }
        loop {
            ensure!(budget > 0, "Squirrel instruction budget exhausted");
            budget -= 1;
            let frame = task.frames.last_mut().context("empty call stack")?;
            let mut action = frame
                .step(&mut self.heap, &mut self.host, &self.refs)
                .unwrap_or_else(|e| Action::Throw(string(&e.to_string())));
            if let Action::Call(dst, f, receiver, args) = action {
                if f == Native("suspend") {
                    action = Action::Pause(dst, args.first().cloned().unwrap_or_default())
                } else {
                    action = match self.begin(task, dst, f, receiver, args) {
                        Ok(Some(v)) => {
                            task.frames
                                .last_mut()
                                .unwrap()
                                .set(&mut self.heap, dst, v)?;
                            Action::Next
                        }
                        Ok(None) => Action::Next,
                        Err(e) => Action::Throw(string(&e.to_string())),
                    }
                }
            }
            if let Action::Resume(dst, id) = action {
                action = match self.heap.obj_mut(&id) {
                    Ok(Object::Generator {
                        frame: slot,
                        dead: false,
                        ..
                    }) if slot.is_some() && task.frames.len() < 128 => {
                        let mut next = *slot.take().unwrap();
                        next.generator = Some(id);
                        next.ret = dst;
                        task.frames.push(next);
                        Action::Next
                    }
                    _ => Action::Throw(string("cannot resume generator")),
                }
            }
            match action {
                Action::Resume(..) => unreachable!(),
                Action::Yield(v) => {
                    let mut frame = task.frames.pop().context("yield without frame")?;
                    let owner = frame.generator.take().context("missing generator")?;
                    let dst = frame.ret;
                    if let Object::Generator { frame: slot, .. } = self.heap.obj_mut(&owner)? {
                        *slot = Some(Box::new(frame));
                    }
                    task.frames.last_mut().context("missing caller")?.set(
                        &mut self.heap,
                        dst,
                        v,
                    )?;
                }
                Action::Next => (),
                Action::Return(v) => {
                    let end = task.frames.pop().unwrap();
                    if let Some(g) = end.generator
                        && let Object::Generator { dead, .. } = self.heap.obj_mut(&g)?
                    {
                        *dead = true;
                    }
                    let result = end.instance.unwrap_or(v);
                    if let Some(parent) = task.frames.last_mut() {
                        parent.set(&mut self.heap, end.ret, result)?
                    } else {
                        return Ok((false, result));
                    }
                }
                Action::Pause(dst, v) => {
                    task.resume = dst;
                    return Ok((true, v));
                }
                Action::Throw(value) => {
                    let mut stack = vec![];
                    loop {
                        let Some(frame) = task.frames.last_mut() else {
                            bail!(
                                "{} at {stack:?}",
                                value.text().unwrap_or_else(|_| "script error".into())
                            )
                        };
                        if let Some((pc, slot)) = frame.traps.pop() {
                            frame.pc = pc;
                            frame.set(&mut self.heap, slot, value)?;
                            break;
                        }
                        stack.push((frame.function.code.name.clone(), frame.pc));
                        if let Some(g) = &frame.generator
                            && let Object::Generator { dead, .. } = self.heap.obj_mut(g)?
                        {
                            *dead = true;
                        }
                        task.frames.pop();
                    }
                }
                Action::Call(..) => unreachable!(),
            }
        }
    }
}
