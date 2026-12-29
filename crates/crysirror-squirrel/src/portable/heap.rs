// SPDX-License-Identifier: MPL-2.0
//! Session-owned guest heap. References are indices, not host addresses.
//! Collect between entries with suspended frames and exported closures rooted.
use super::*;
#[derive(Clone)]
pub(super) struct Func {
    pub code: Rc<Code>,
    pub outer: Vec<V>,
    pub defaults: Vec<V>,
    pub env: V,
}
#[derive(Clone)]
pub(super) enum Object {
    List(Vec<V>),
    Map {
        kind: &'static str,
        receiver: Option<u32>,
        base: V,
        items: Vec<(V, V)>,
    },
    Generator {
        frame: Option<Box<Frame>>,
        dead: bool,
        cost: usize,
    },
    Function(Func),
    Boxed(V),
}
#[derive(Default)]
pub(super) struct Heap {
    objects: HashMap<u32, Object>,
    seq: u32,
    pub(super) receivers: HashMap<u32, V>,
    pub(super) wide: bool,
    // Keep one conversion alive for indexed loops over a guest string.
    utf16: std::cell::RefCell<Option<(Rc<str>, Rc<[u16]>)>>,
    pub(super) random: u32,
    pub(super) units: usize,
}
impl V {
    pub fn id(&self) -> Result<u32> {
        match self {
            Obj(i) | Cell(i) => Ok(*i),
            _ => bail!("object required"),
        }
    }
    pub fn int(&self) -> Result<i64> {
        match self {
            I(i) => Ok(*i),
            F(f) => Ok(*f as i64),
            B(b) => Ok(*b as i64),
            S(s) => Ok(s.parse()?),
            _ => bail!("integer required"),
        }
    }
    pub fn float(&self) -> Result<f64> {
        match self {
            F(f) => Ok(*f),
            S(s) => Ok(s.parse()?),
            _ => Ok(self.int()? as f64),
        }
    }
    pub fn text(&self) -> Result<String> {
        Ok(match self {
            S(s) => s.to_string(),
            I(i) => i.to_string(),
            F(f) => f.to_string(),
            B(b) => b.to_string(),
            Null => "null".into(),
            _ => bail!("expected scalar"),
        })
    }
    pub fn truth(&self) -> bool {
        !matches!(self, Null | B(false) | I(0) | F(0.))
    }
    pub fn same(&self, v: &V) -> bool {
        self == v || matches!((self,v),(I(i),F(f))|(F(f),I(i)) if *i as f64==*f)
    }
}
impl Object {
    fn size(&self) -> usize {
        match self {
            Self::Generator { cost, .. } => *cost,
            Self::List(items) => items.len(),
            Self::Map { items, .. } => 2 * items.len(),
            Self::Function(f) => f.outer.len() + f.defaults.len() + 1,
            _ => 1,
        }
    }
    fn roots(&self, out: &mut Vec<V>) {
        match self {
            Self::Generator { frame, .. } => {
                if let Some(f) = frame {
                    f.roots(out);
                }
            }
            Self::Boxed(v) => out.push(v.clone()),
            Self::Function(f) => {
                out.extend_from_slice(&f.outer);
                out.extend_from_slice(&f.defaults);
                out.push(f.env.clone())
            }
            Self::List(v) => out.extend_from_slice(v),
            Self::Map { base, items, .. } => {
                out.push(base.clone());
                for (k, v) in items {
                    out.push(k.clone());
                    out.push(v.clone())
                }
            }
        }
    }
}
impl Heap {
    pub fn new() -> Result<Self> {
        let mut h = Self {
            random: 1,
            ..Self::default()
        };
        h.map("table", Null)?;
        for k in [
            "getroottable",
            "suspend",
            "array",
            "assert",
            "type",
            "print",
            "error",
            "printf",
            "format",
            "strip",
            "lstrip",
            "rstrip",
            "split",
            "srand",
            "rand",
            "iabs",
            "fabs",
            "asin",
            "acos",
            "atan",
            "atan2",
            "log10",
            "min",
            "max",
            "abs",
            "sqrt",
            "floor",
            "ceil",
            "sin",
            "cos",
            "pow",
            "log",
            "exp",
            "tan",
            "PI",
        ] {
            h.rawput(
                &Obj(0),
                string(k),
                if k == "PI" {
                    F(std::f64::consts::PI)
                } else {
                    Native(k)
                },
            )?;
        }
        h.rawput(&Obj(0), string("RAND_MAX"), I(32767))?;
        Ok(h)
    }
    pub fn collect<'a>(&mut self, refs: &[V], jobs: impl Iterator<Item = &'a Task>) {
        let mut work = vec![Obj(0)];
        work.extend_from_slice(refs);
        work.extend(self.receivers.values().cloned());
        for task in jobs {
            task.roots(&mut work)
        }
        let mut seen = std::collections::HashSet::new();
        self.units = 0;
        while let Some(v) = work.pop() {
            if let Ok(id) = v.id()
                && seen.insert(id)
                && let Some(obj) = self.objects.get(&id)
            {
                self.units += obj.size();
                obj.roots(&mut work)
            }
        }
        self.objects.retain(|k, _| seen.contains(k))
    }
    pub fn alloc(&mut self, o: Object) -> Result<V> {
        self.units += o.size();
        ensure!(
            self.units <= 524288 && self.objects.len() < 65536,
            "Squirrel heap budget"
        );
        let id = self.seq;
        self.seq = id.checked_add(1).context("object limit")?;
        self.objects.insert(id, o);
        Ok(Obj(id))
    }
    pub fn map(&mut self, kind: &'static str, base: V) -> Result<V> {
        self.alloc(Object::Map {
            kind,
            base,
            receiver: None,
            items: vec![],
        })
    }
    pub fn list(&mut self, items: Vec<V>) -> Result<V> {
        self.alloc(Object::List(items))
    }
    pub fn function(&mut self, code: Rc<Code>, outer: Vec<V>, defaults: Vec<V>) -> Result<V> {
        self.alloc(Object::Function(Func {
            code,
            outer,
            defaults,
            env: Null,
        }))
    }
    pub fn obj(&self, v: &V) -> Result<&Object> {
        self.objects.get(&v.id()?).context("expired object")
    }
    pub fn obj_mut(&mut self, v: &V) -> Result<&mut Object> {
        self.objects.get_mut(&v.id()?).context("expired object")
    }
    pub fn unbox(&self, v: &V) -> V {
        match v {
            Weak(id) => {
                if self.objects.contains_key(id) {
                    Obj(*id)
                } else {
                    Null
                }
            }
            Cell(_) => {
                if let Ok(Object::Boxed(x)) = self.obj(v) {
                    x.clone()
                } else {
                    Null
                }
            }
            _ => v.clone(),
        }
    }
    pub fn kind(&self, v: &V) -> &'static str {
        match v {
            I(_) => "integer",
            F(_) => "float",
            B(_) => "bool",
            Null => "null",
            S(_) => "string",
            Native(_) | Host(_) | Helper(..) => "function",
            Weak(_) => "weakref",
            _ => match self.obj(v) {
                Ok(Object::Generator { .. }) => "generator",
                Ok(Object::List(_)) => "array",
                Ok(Object::Map { kind, .. }) => kind,
                Ok(Object::Function(_)) => "function",
                _ => "null",
            },
        }
    }
    pub fn callable(&self, v: &V) -> bool {
        matches!(self.kind(v), "function" | "class")
    }
    pub fn rawput(&mut self, o: &V, k: V, v: V) -> Result<()> {
        ensure!(k != Null, "null key");
        self.units += 2;
        ensure!(self.units <= 524288, "Squirrel slot budget");
        match self.obj_mut(o)? {
            Object::Map { items, .. } => {
                if let Some(pair) = items.iter_mut().find(|(key, _)| key.same(&k)) {
                    pair.1 = v
                } else {
                    ensure!(items.len() < 16384, "table limit");
                    items.push((k, v))
                }
            }
            Object::List(a) => *a.get_mut(k.int()? as usize).context("array index")? = v,
            _ => bail!("invalid slot"),
        }
        Ok(())
    }
    pub(super) fn wide_string(&self, s: &Rc<str>) -> Rc<[u16]> {
        let mut cache = self.utf16.borrow_mut();
        if let Some((key, units)) = &*cache {
            if Rc::ptr_eq(key, s) {
                return units.clone();
            }
        }
        let units: Rc<[u16]> = s.encode_utf16().collect::<Vec<_>>().into();
        *cache = Some((s.clone(), units.clone()));
        units
    }
    pub(super) fn code_unit(&self, s: &Rc<str>, i: usize) -> Option<V> {
        if self.wide {
            self.wide_string(s).get(i).map(|&v| I(v.into()))
        } else {
            s.as_bytes().get(i).map(|&v| I(v.into()))
        }
    }
    pub fn receiver(&self, o: &V) -> Option<u32> {
        if let Ok(Object::Map { receiver, .. }) = self.obj(o) {
            *receiver
        } else {
            None
        }
    }
    pub fn member(
        &mut self,
        o: &V,
        k: &V,
        root: bool,
        host: &mut Callback,
        refs: &[V],
    ) -> Result<V> {
        match self.get(o, k, root)? {
            Field(ticket) => {
                let result = host(
                    ticket,
                    vec![Export::String("get".into()), Export::String(k.text()?)],
                )?;
                self.argument(&result, refs, 0)
            }
            value => Ok(value),
        }
    }
    pub fn lookup(&self, o: &V, k: &V) -> Option<V> {
        let mut target = o;
        for _ in 0..64 {
            match target {
                S(s) => {
                    return self.code_unit(s, k.int().ok()? as usize);
                }
                _ => match self.obj(target).ok()? {
                    Object::Map { items, base, .. } => {
                        if let Some((_, v)) = items.iter().find(|(key, _)| key.same(k)) {
                            return Some(self.unbox(v));
                        }
                        target = base;
                    }
                    Object::List(items) => {
                        return items.get(k.int().ok()? as usize).map(|v| self.unbox(v));
                    }
                    _ => return None,
                },
            }
        }
        None
    }
    pub fn get(&self, o: &V, k: &V, root: bool) -> Result<V> {
        if let Some(v) = self.lookup(o, k) {
            return Ok(v);
        }
        if let S(s) = k {
            let methods: &[&'static str] = match self.kind(o) {
                "table" | "class" | "instance" => &[
                    "len",
                    "clear",
                    "rawget",
                    "rawset",
                    "rawdelete",
                    "rawin",
                    "getclass",
                    "getbase",
                    "getdelegate",
                    "setdelegate",
                    "keys",
                    "values",
                ],
                "array" => &[
                    "len", "clear", "append", "push", "extend", "pop", "insert", "remove", "top",
                    "reverse", "slice", "find", "resize", "sort", "join",
                ],
                "string" => &[
                    "len", "find", "tolower", "toupper", "slice", "split", "strip", "replace",
                ],
                "function" => &["bindenv", "call", "acall"],
                "generator" => &["getstatus"],
                "weakref" => &["ref"],
                _ => &[],
            };
            if self.wide && matches!(o, S(_)) {
                for method in ["charAt", "substr", "mblen", "mbsubstr", "mbnext"] {
                    if method == s.as_ref() {
                        return Ok(Native(method));
                    }
                }
            }
            for &method in methods
                .iter()
                .chain(["weakref", "tostring", "tointeger", "tofloat", "tochar"].iter())
            {
                if method == s.as_ref() {
                    return Ok(Native(method));
                }
            }
        }
        if root && let Some(v) = self.lookup(&Obj(0), k) {
            return Ok(v);
        }
        bail!(
            "missing {} member {}",
            self.kind(o),
            k.text().unwrap_or_default()
        )
    }
    pub fn json(&mut self, v: &Json, depth: usize) -> Result<V> {
        ensure!(depth < 48, "argument nesting");
        Ok(match v {
            Json::Null => Null,
            Json::Bool(b) => B(*b),
            Json::Number(n) => n
                .as_i64()
                .map_or_else(|| F(n.as_f64().unwrap_or_default()), I),
            Json::String(s) => string(s),
            Json::Array(a) => {
                let values = a
                    .iter()
                    .map(|v| self.json(v, depth + 1))
                    .collect::<Result<_>>()?;
                self.list(values)?
            }
            Json::Object(map) => {
                let obj = self.map("table", Null)?;
                for (k, v) in map {
                    let value = self.json(v, depth + 1)?;
                    self.rawput(&obj, string(k), value)?
                }
                obj
            }
        })
    }
    pub fn argument(&mut self, a: &Argument<'_>, refs: &[V], depth: usize) -> Result<V> {
        ensure!(depth < 48, "argument nesting");
        Ok(match a {
            Argument::Owned(v) => self.json(v, depth)?,
            Argument::Data(v) => self.json(v, depth)?,
            Argument::Closure(n) => refs.get(*n as usize).context("unknown closure")?.clone(),
            Argument::Host(id) => Host(*id),
            Argument::Receiver(id) => self.receivers.get(id).context("expired instance")?.clone(),
            Argument::Class {
                constructor,
                helpers,
            } => {
                let class = self.map("class", Null)?;
                self.rawput(&class, string("constructor"), Host(*constructor))?;
                for &(name, bind) in helpers {
                    self.rawput(&class, string(name), Helper(name, bind))?;
                }
                class
            }
            Argument::Instance { .. } => bail!("unexpected host instance"),
            Argument::List(items) => {
                let values = items
                    .iter()
                    .map(|v| self.argument(v, refs, depth + 1))
                    .collect::<Result<_>>()?;
                self.list(values)?
            }
            Argument::Table(items) => {
                let table = self.map("table", Null)?;
                for (k, a) in items {
                    let v = self.argument(a, refs, depth + 1)?;
                    self.rawput(&table, string(k), v)?
                }
                table
            }
        })
    }
}
impl Interpreter {
    pub(super) fn output(&mut self, v: &V) -> Result<Export> {
        self.convert(v, 0, &mut 16384, &mut (8usize << 20))
    }
    fn convert(
        &mut self,
        v: &V,
        depth: u32,
        left: &mut usize,
        bytes: &mut usize,
    ) -> Result<Export> {
        ensure!(depth < 48 && *left > 0, "result depth or item budget");
        *left -= 1;
        if let Some(ticket) = self.heap.receiver(v) {
            ensure!(
                self.heap.receivers.get(&ticket) == Some(v),
                "expired host receiver"
            );
            return Ok(Export::Receiver(ticket));
        }
        if self.heap.callable(v) {
            return Ok(Export::Function(self.save(v.clone())?));
        }
        Ok(match v {
            Null => Export::Null,
            B(b) => Export::Bool(*b),
            I(i) => Export::Integer(*i),
            F(f) => Export::Float(*f),
            S(s) => {
                *bytes = bytes.checked_sub(s.len()).context("result bytes")?;
                Export::String(s.to_string())
            }
            Obj(_) => match self.heap.obj(v)?.clone() {
                Object::List(a) => Export::Array(
                    a.iter()
                        .map(|v| self.convert(&self.heap.unbox(v), depth + 1, left, bytes))
                        .collect::<Result<_>>()?,
                ),
                Object::Map { items, .. } => {
                    let mut map = std::collections::BTreeMap::new();
                    for (k, v) in items {
                        let key = k.text()?;
                        *bytes = bytes.checked_sub(key.len()).context("result bytes")?;
                        map.insert(
                            key,
                            self.convert(&self.heap.unbox(&v), depth + 1, left, bytes)?,
                        );
                    }
                    Export::Table(map)
                }
                _ => bail!("invalid guest result"),
            },
            Weak(_) => self.convert(&self.heap.unbox(v), depth + 1, left, bytes)?,
            _ => bail!("invalid guest result"),
        })
    }
}
