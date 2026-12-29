// SPDX-License-Identifier: MPL-2.0
//! Cotopha classinf is a forward declaration list followed by the
//! corresponding definitions. Method records use the packed 32-bit ABI
//! even when the script's default Integer is 64 bits.
use crate::image::{Reader, Text};
use crate::value::Value;
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Clone)]
pub(crate) enum DefaultValue {
    Scalar(Value),
    Instance(Text),
    Array(Vec<DefaultValue>),
    Dimension(u32, Arc<DefaultValue>, Vec<DefaultValue>),
    Hash(Arc<DefaultValue>),
    Reference,
    Void,
}
#[derive(Default)]
pub(crate) struct Class {
    pub index: usize,
    pub indexed: Vec<(Text, Option<usize>)>,
    pub fields: Vec<(Text, DefaultValue)>,
    pub methods: BTreeMap<(Text, usize), Vec<usize>>,
    pub native: bool,
    pub interfaces: BTreeMap<Text, u32>,
}
pub(crate) type Classes = BTreeMap<Text, Arc<Class>>;

impl Reader<'_> {
    fn name(&mut self) -> Result<Text> {
        let n = self.word()?;
        self.string(n)
    }
    fn count(&mut self) -> Result<u32> {
        let n = self.word()?;
        ensure!(n <= 262144, "excessive Cotopha item count");
        Ok(n)
    }
    pub(crate) fn descriptor(&mut self, bits: u32, depth: u32) -> Result<DefaultValue> {
        ensure!(depth <= 32, "Cotopha nesting limit");
        let ty = self.word()?;
        let int =
            |r: &mut Reader| -> Result<i64> { Ok(i64::from_le_bytes(r.take(8)?.try_into()?)) };
        let item = match ty {
            0 => return Ok(DefaultValue::Instance(self.name()?)),
            1 | 8 | 18 if bits == 64 => {
                if ty == 8 {
                    self.take(5)?;
                }
                let def = self.descriptor(bits, depth + 1)?;
                return Ok(if ty == 18 {
                    DefaultValue::Hash(Arc::new(def))
                } else {
                    DefaultValue::Reference
                });
            }
            2 | 17 => {
                let mut bounds = vec![];
                let mut default = DefaultValue::Void;
                if ty == 17 {
                    default = self.descriptor(bits, depth + 1)?;
                    let dims = self.word()?;
                    ensure!(dims <= 32, "Cotopha array dimensions");
                    for _ in 0..dims {
                        bounds.push(self.word()?);
                    }
                }
                let mut items = Vec::new();
                for _ in 0..self.count()? {
                    items.push(self.descriptor(bits, depth + 1)?);
                }
                if let Some((&first, rest)) = bounds.split_first() {
                    for &bound in rest.iter().rev() {
                        default = DefaultValue::Dimension(bound, Arc::new(default), vec![]);
                    }
                    return Ok(DefaultValue::Dimension(first, Arc::new(default), items));
                }
                return Ok(DefaultValue::Array(items));
            }
            3 => return Ok(DefaultValue::Hash(Arc::new(DefaultValue::Reference))),
            4 if bits == 32 => Value::Int(self.word()? as i32 as i64),
            4 => Value::Int(int(self)?),
            5 | 19 | 20 => Value::Real(f64::from_le_bytes(self.take(8)?.try_into()?)),
            6 => Value::Str(self.name()?),
            7 if bits == 64 => {
                let mask = int(self)?;
                let n = int(self)?;
                if mask == -1 {
                    Value::Int(n)
                } else {
                    Value::Masked(n, mask)
                }
            }
            10..=16 if bits == 64 => Value::typed_integer(ty as u8, int(self)?)?,
            u32::MAX => return Ok(DefaultValue::Void),
            _ => bail!("unsupported Cotopha object type {ty}"),
        };
        Ok(DefaultValue::Scalar(item))
    }
    fn type_info(&mut self) -> Result<DefaultValue> {
        self.word()?;
        self.descriptor(64, 0)
    }
    pub fn classes(&mut self, code_len: usize) -> Result<Classes> {
        let mut names = vec![];
        let mut known = BTreeSet::new();
        for _ in 0..self.count()? {
            let name = self.name()?;
            ensure!(known.insert(name.clone()), "duplicate CSX class {name}");
            names.push(name);
        }
        let mut classes = Classes::new();
        for (index, name) in names.into_iter().enumerate() {
            let native = self.word()? & 0x8000_0000 != 0;
            let _local = self.name()?;
            ensure!(self.name()? == name, "classinf definition order for {name}");
            for _ in 0..self.count()? {
                self.word()?;
                ensure!(known.contains(&self.name()?), "unknown Cotopha base class");
            }
            let mut interfaces = BTreeMap::new();
            for _ in 0..self.count()? {
                let cast = self.name()?;
                ensure!(known.contains(&cast), "unknown Cotopha cast class");
                let desc = [
                    self.word()?,
                    self.word()?,
                    self.word()?,
                    self.word()?,
                    self.word()?,
                ];
                if desc[0] == 0 && desc[1] == 0 {
                    interfaces.insert(cast, desc[3]);
                }
            }
            let mut class = Class {
                index,
                native,
                interfaces,
                ..Class::default()
            };
            for _ in 0..self.count()? {
                let field = self.name()?;
                class.fields.push((field, self.type_info()?));
            }
            for _ in 0..self.count()? {
                self.word()?;
                let method = self.name()?;
                let _global = self.name()?;
                self.type_info()?;
                let argc = self.count()?;
                for _ in 0..argc {
                    self.type_info()?;
                }
                let _owner = self.name()?;
                let kind = self.word()?;
                self.take(20)?;
                let pc = self.word()? as usize;
                self.take(12)?;
                let bound = !native && kind == 1 && pc != u32::MAX as usize;
                class.indexed.push((method.clone(), bound.then_some(pc)));
                if bound {
                    ensure!(
                        pc < code_len,
                        "Cotopha method {name}.{method} outside image"
                    );
                    class
                        .methods
                        .entry((method, argc as usize))
                        .or_default()
                        .push(pc);
                }
            }
            let extra = self.word()? as usize;
            self.take(extra).context("truncated class extensions")?;
            classes.insert(name, Arc::new(class));
        }
        ensure!(self.at == self.data.len(), "unexpected classinf trailer");
        Ok(classes)
    }
}
