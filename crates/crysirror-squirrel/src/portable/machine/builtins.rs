// SPDX-License-Identifier: MPL-2.0
use super::*;
impl Heap {
    pub(in crate::portable) fn native(&mut self, name: &str, o: V, args: Vec<V>) -> Result<V> {
        let arg = |i: usize| args.get(i).context("missing argument");
        let num = |i: usize| arg(i)?.float();
        let index = |i: usize| -> Result<usize> { Ok(usize::try_from(arg(i)?.int()?)?) };
        Ok(match name {
            "getroottable" => Obj(0),
            "assert" => {
                ensure!(arg(0)?.truth(), "assertion failed");
                arg(0)?.clone()
            }
            "error" => bail!("{}", arg(0)?.text()?),
            "type" => string(self.kind(arg(0)?)),
            "getstatus" => match self.obj(&o)? {
                Object::Generator { dead: true, .. } => string("dead"),
                Object::Generator { frame: None, .. } => string("running"),
                Object::Generator { .. } => string("suspended"),
                _ => bail!("expected generator"),
            },
            "printf" | "format" => {
                let s = format::render(&args)?;
                if name == "printf" {
                    eprint!("{s}");
                    Null
                } else {
                    string(&s)
                }
            }
            "print" => {
                eprint!("{}", arg(0)?.text()?);
                Null
            }
            "array" => {
                let size = index(0)?;
                ensure!(size <= 65536, "array limit");
                self.list(vec![args.get(1).cloned().unwrap_or_default(); size])?
            }
            "min" | "max" => {
                let mut best = arg(0)?;
                for v in &args[1..] {
                    if binary(40, if name == "min" { 3 } else { 0 }, v, best)?.truth() {
                        best = v;
                    }
                }
                best.clone()
            }
            "abs" if matches!(arg(0)?, I(_)) => I(arg(0)?.int()?.wrapping_abs()),
            "iabs" => I(arg(0)?.int()?.wrapping_abs()),
            "abs" | "fabs" => F(num(0)?.abs()),
            "asin" => F(num(0)?.asin()),
            "acos" => F(num(0)?.acos()),
            "atan" => F(num(0)?.atan()),
            "atan2" => F(num(0)?.atan2(num(1)?)),
            "log10" => F(num(0)?.log10()),
            "srand" => {
                self.random = arg(0)?.int()? as u32;
                Null
            }
            "rand" => {
                self.random = self.random.wrapping_mul(214013).wrapping_add(2531011);
                I(((self.random >> 16) & 32767).into())
            }
            "sqrt" => F(num(0)?.sqrt()),
            "floor" => F(num(0)?.floor()),
            "ceil" => F(num(0)?.ceil()),
            "sin" => F(num(0)?.sin()),
            "cos" => F(num(0)?.cos()),
            "pow" => F(num(0)?.powf(num(1)?)),
            "log" => F(num(0)?.ln()),
            "exp" => F(num(0)?.exp()),
            "tan" => F(num(0)?.tan()),
            "len" => I(match &o {
                S(s) if self.wide => self.wide_string(&s).len(),
                S(s) => s.len(),
                _ => match self.obj(&o)? {
                    Object::Map { items, .. } => items.len(),
                    Object::List(a) => a.len(),
                    _ => bail!("len"),
                },
            } as i64),
            "weakref" => {
                if let Obj(n) = o {
                    Weak(n)
                } else {
                    o
                }
            }
            "ref" => self.unbox(&o),
            "tointeger" => I(
                if let S(s) = &o
                    && !args.is_empty()
                {
                    i64::from_str_radix(s, arg(0)?.int()?.clamp(2, 36) as u32)?
                } else {
                    o.int()?
                },
            ),
            "tofloat" => F(o.float()?),
            "tostring" => string(&o.text()?),
            "tochar" => string(
                &char::from_u32(o.int()? as u32)
                    .context("character")?
                    .to_string(),
            ),
            "tolower" => string(&o.text()?.to_lowercase()),
            "toupper" => string(&o.text()?.to_uppercase()),
            "strip" | "lstrip" | "rstrip" => {
                let s = if matches!(&o, S(_)) {
                    o.text()?
                } else {
                    arg(0)?.text()?
                };
                string(match name {
                    "lstrip" => s.trim_start(),
                    "rstrip" => s.trim_end(),
                    _ => s.trim(),
                })
            }
            "split" if !matches!(&o, S(_)) => {
                let sep = arg(1)?.text()?;
                ensure!(!sep.is_empty(), "empty separators string");
                let text = arg(0)?.text()?;
                let set = sep.chars().collect::<std::collections::HashSet<_>>();
                let items = text
                    .split(|c| set.contains(&c))
                    .filter(|t| !t.is_empty())
                    .take(65537)
                    .map(string)
                    .collect::<Vec<_>>();
                ensure!(items.len() <= 65536, "split size");
                self.list(items)?
            }
            "split" => {
                let sep = arg(0)?.text()?;
                let s = o.text()?;
                let parts = s.split(&sep).take(65537).map(string).collect::<Vec<_>>();
                ensure!(parts.len() <= 65536, "split size");
                self.list(parts)?
            }
            "replace" => {
                let (s, k, v) = (o.text()?, arg(0)?.text()?, arg(1)?.text()?);
                ensure!(
                    s.matches(&k).count().saturating_mul(v.len()) <= 1 << 20,
                    "replace size"
                );
                string(&s.replace(&k, &v))
            }
            "find" if self.wide && matches!(o, S(_)) => {
                let S(s) = &o else { unreachable!() };
                let start = if args.len() > 1 { arg(1)?.int()? } else { 0 };
                let units = self.wide_string(s);
                let Some(tail) = units.get(start as usize..).filter(|v| !v.is_empty()) else {
                    return Ok(Null);
                };
                // Search linearly and convert the match offset back to SQChar units.
                let text = String::from_utf16_lossy(tail);
                text.find(&arg(0)?.text()?)
                    .map_or(Null, |i| I(start + text[..i].encode_utf16().count() as i64))
            }
            "charAt" | "substr" | "mblen" | "mbsubstr" | "mbnext" => {
                let S(s) = &o else { bail!("expected string") };
                let units = self.wide_string(s);
                let n = if name.starts_with("mb") {
                    units.iter().position(|&u| u == 0).unwrap_or(units.len())
                } else {
                    units.len()
                };
                if name == "mblen" {
                    return Ok(I(n as i64));
                }
                let i = match args.first() {
                    None | Some(Null) => 0,
                    Some(v) => v.int()?,
                };
                if name == "mbnext" {
                    return Ok(I((i >= 0 && (i as usize) < n) as i64));
                }
                let start = if i < 0 {
                    n.checked_add_signed(i.try_into()?)
                        .context("substring start")?
                } else {
                    usize::try_from(i)?
                };
                let end = if name == "charAt" {
                    start.checked_add(1).context("character index")?
                } else if args.len() > 1 {
                    start.checked_add(index(1)?).context("substring size")?
                } else {
                    n
                };
                string(&String::from_utf16_lossy(
                    units[..n].get(start..end).context("substring range")?,
                ))
            }
            "find" => {
                let start = if args.len() > 1 { index(1)? } else { 0 };
                let needle = arg(0)?;
                let found = if let S(s) = &o {
                    s.get(start..)
                        .and_then(|tail| tail.find(&needle.text().ok()?))
                } else if let Object::List(items) = self.obj(&o)? {
                    items
                        .get(start..)
                        .and_then(|a| a.iter().position(|v| v.same(needle)))
                } else {
                    None
                };
                found.map_or(Null, |n| I((n + start) as i64))
            }
            "slice" => {
                let bounds = |n: usize| -> Result<std::ops::Range<usize>> {
                    let at = |i: usize, default: usize| -> Result<usize> {
                        let Some(a) = args.get(i) else {
                            return Ok(default);
                        };
                        let k = a.int()?;
                        Ok(if k < 0 {
                            n.saturating_add_signed(k as isize)
                        } else {
                            k as usize
                        })
                    };
                    Ok(at(0, 0)?..at(1, n)?)
                };
                match &o {
                    S(s) if self.wide => {
                        let units = self.wide_string(s);
                        string(&String::from_utf16_lossy(
                            units.get(bounds(units.len())?).context("string slice")?,
                        ))
                    }
                    S(s) => string(s.get(bounds(s.len())?).context("string slice")?),
                    _ => {
                        let Object::List(a) = self.obj(&o)? else {
                            bail!("slice")
                        };
                        self.list(a.get(bounds(a.len())?).context("slice index")?.to_vec())?
                    }
                }
            }
            "getbase" | "getclass" | "getdelegate" => {
                let Object::Map { base, .. } = self.obj(&o)? else {
                    bail!("no base")
                };
                base.clone()
            }
            "setdelegate" => {
                let v = arg(0)?.clone();
                ensure!(v == Null || self.kind(&v) == "table", "invalid delegate");
                let mut current = &v;
                for _ in 0..64 {
                    if current == &Null {
                        break;
                    }
                    ensure!(current != &o, "delegate cycle");
                    let Object::Map { base, .. } = self.obj(current)? else {
                        bail!("delegate type")
                    };
                    current = base;
                }
                ensure!(current == &Null, "delegate chain limit");
                let Object::Map { base, .. } = self.obj_mut(&o)? else {
                    bail!("no base")
                };
                *base = v;
                o
            }
            "bindenv" => {
                let Object::Function(mut f) = self.obj(&o)?.clone() else {
                    bail!("script function required")
                };
                f.env = arg(0)?.clone();
                self.alloc(Object::Function(f))?
            }
            "rawset" => {
                self.rawput(&o, arg(0)?.clone(), arg(1)?.clone())?;
                o
            }
            "rawget" => self.lookup(&o, arg(0)?).context("missing key")?,
            "rawin" => B(self.lookup(&o, arg(0)?).is_some()),
            "rawdelete" => {
                let k = arg(0)?;
                let Object::Map { items, .. } = self.obj_mut(&o)? else {
                    bail!("table required")
                };
                if let Some(i) = items.iter().position(|(key, _)| key.same(k)) {
                    items.remove(i).1
                } else {
                    Null
                }
            }
            "keys" | "values" => {
                let Object::Map { items, .. } = self.obj(&o)? else {
                    bail!("table required")
                };
                self.list(
                    items
                        .iter()
                        .map(|(k, v)| {
                            if name == "keys" {
                                k.clone()
                            } else {
                                self.unbox(v)
                            }
                        })
                        .collect(),
                )?
            }
            "clear" => {
                match self.obj_mut(&o)? {
                    Object::Map { items, .. } => items.clear(),
                    Object::List(a) => a.clear(),
                    _ => bail!("clear"),
                };
                o
            }
            "extend" | "insert" | "push" | "append" | "pop" | "top" | "remove" | "resize"
            | "reverse" | "join" | "sort" => {
                let extra = if name == "extend" {
                    let Object::List(a) = self.obj(arg(0)?)? else {
                        bail!("array required")
                    };
                    a.clone()
                } else {
                    vec![]
                };
                let size = if name == "resize" { index(0)? } else { 0 };
                ensure!(size <= 65536, "array limit");
                self.units += 1 + extra.len() + size;
                ensure!(self.units <= 524288, "guest heap budget");
                let Object::List(a) = self.obj_mut(&o)? else {
                    bail!("array required")
                };
                match name {
                    "append" | "push" => a.push(arg(0)?.clone()),
                    "extend" => a.extend(extra),
                    "resize" => a.resize(size, args.get(1).cloned().unwrap_or_default()),
                    "reverse" => a.reverse(),
                    "sort" => {
                        ensure!(args.is_empty(), "custom sort requires a script comparator");
                        a.sort_by(|x, y| {
                            if let (S(l), S(r)) = (x, y) {
                                l.cmp(r)
                            } else {
                                x.float()
                                    .unwrap_or_default()
                                    .total_cmp(&y.float().unwrap_or_default())
                            }
                        })
                    }
                    "join" => {
                        let mut s = String::new();
                        let sep = arg(0)?.text()?;
                        for (i, v) in a.iter().enumerate() {
                            if i > 0 {
                                s.push_str(&sep)
                            }
                            s.push_str(&v.text()?);
                            ensure!(s.len() <= 1 << 20, "string size")
                        }
                        return Ok(string(&s));
                    }
                    "insert" => {
                        let i = index(0)?;
                        ensure!(i <= a.len(), "array index");
                        a.insert(i, arg(1)?.clone())
                    }
                    "remove" => {
                        let i = index(0)?;
                        ensure!(i < a.len(), "array index");
                        return Ok(a.remove(i));
                    }
                    "pop" => return a.pop().context("empty array"),
                    _ => return a.last().cloned().context("empty array"),
                }
                ensure!(a.len() <= 65536, "array size");
                o
            }
            _ => bail!("unknown builtin {name}"),
        })
    }
}
