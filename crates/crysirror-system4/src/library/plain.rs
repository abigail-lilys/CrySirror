//! Structures and arrays of a script as whole values, and their members by name.
use super::Desk;
use crate::{
    ain::Program,
    vm::heap::{Object, Page, PageKind},
};
use anyhow::{Context, Result, bail, ensure};
use std::sync::Arc;

const MAX_DEPTH: usize = 16;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Plain {
    /// A number, a truth value or the bits of a fraction.
    Number(i32),
    Text(Vec<u8>),
    Structure(usize, Vec<Plain>),
    /// A flat array; one that was never allocated has no elements.
    Array {
        kind: i32,
        structure: i32,
        items: Option<Vec<Plain>>,
    },
}
impl Plain {
    pub(crate) fn float(value: f32) -> Self {
        Self::Number(value.to_bits() as i32)
    }
    /// An empty value of a structure.
    pub(crate) fn empty(program: &Program, structure: usize) -> Result<Self> {
        Self::empty_at(program, structure, 0)
    }
    fn empty_at(program: &Program, structure: usize, depth: usize) -> Result<Self> {
        ensure!(depth < MAX_DEPTH, "structures nest too deeply");
        let members = &program
            .structures
            .get(structure)
            .context("there is no such structure")?
            .members;
        let members = members.iter().map(|m| {
            Ok(match m.kind {
                10 | 11 | 47 => Self::Number(0),
                12 => Self::Text(Vec::new()),
                13 => Self::empty_at(program, usize::try_from(m.structure)?, depth + 1)?,
                14..=17 | 50 => Self::Array {
                    kind: m.kind,
                    structure: m.structure,
                    items: None,
                },
                kind => bail!("a member of type {kind}"),
            })
        });
        Ok(Self::Structure(structure, members.collect::<Result<_>>()?))
    }
}
/// The number of a structure by its name.
pub(crate) fn structure(program: &Program, name: &[u8]) -> Result<usize> {
    let found = program.structures.iter().position(|s| s.name == name);
    found.with_context(|| {
        format!(
            "the script has no structure {}",
            String::from_utf8_lossy(name)
        )
    })
}
/// The place of a member in its structure.
pub(crate) fn member(program: &Program, structure: usize, name: &str) -> Result<usize> {
    let structure = &program.structures[structure];
    let found = structure
        .members
        .iter()
        .position(|m| m.name == name.as_bytes());
    found.with_context(|| {
        format!(
            "the structure {} has no {name}",
            String::from_utf8_lossy(&structure.name)
        )
    })
}

impl Desk<'_> {
    /// Where a member is: its page and its place there. `path` may lead
    /// through several structures, as in `"m_dsd.fxyz.x"`.
    pub(crate) fn member(&self, mut page: i32, path: &str) -> Result<(i32, i32)> {
        let mut names = path.split('.').peekable();
        while let Some(name) = names.next() {
            let PageKind::Structure(structure) = self.machine.heap.page(page)?.kind else {
                bail!("there is no structure to look for {name} in");
            };
            let at = member(&self.machine.program, structure, name)? as i32;
            if names.peek().is_none() {
                return Ok((page, at));
            }
            page = self.machine.heap.get(page, at)?;
        }
        bail!("a member has no name")
    }
    pub(crate) fn field(&self, page: i32, path: &str) -> Result<i32> {
        let (page, at) = self.member(page, path)?;
        self.machine.heap.get(page, at)
    }
    pub(crate) fn field_real(&self, page: i32, path: &str) -> Result<f32> {
        Ok(f32::from_bits(self.field(page, path)? as u32))
    }
    pub(crate) fn set_field(&mut self, page: i32, path: &str, value: i32) -> Result<()> {
        let (page, at) = self.member(page, path)?;
        self.machine.heap.set(page, at, value)
    }
    /// The elements of an array that is a member.
    pub(crate) fn field_items(&self, page: i32, path: &str) -> Result<Vec<i32>> {
        let array = self.field(page, path)?;
        Ok(self
            .machine
            .heap
            .page_opt(array)?
            .map_or(Vec::new(), |p| p.values.clone()))
    }

    /// The whole value in a page.
    pub(crate) fn plain(&self, page: i32) -> Result<Plain> {
        self.plain_at(page, (0, -1), 0)
    }
    /// The same, for an array that may not be allocated: its declared kind is given.
    pub(crate) fn plain_array(&self, page: i32, kind: i32) -> Result<Plain> {
        self.plain_at(page, (kind, -1), 0)
    }
    fn plain_at(&self, page: i32, (kind, structure): (i32, i32), depth: usize) -> Result<Plain> {
        ensure!(depth < MAX_DEPTH, "values nest too deeply");
        let Some(found) = self.machine.heap.page_opt(page)? else {
            return Ok(Plain::Array {
                kind,
                structure,
                items: None,
            });
        };
        let value = |value: i32, kind: i32, structure: i32| {
            Ok(match kind {
                10 | 11 | 47 => Plain::Number(value),
                12 => Plain::Text(self.machine.heap.string(value)?.to_vec()),
                13..=17 | 50 => self.plain_at(value, (kind, structure), depth + 1)?,
                kind => bail!("a value of type {kind}"),
            })
        };
        match found.kind {
            PageKind::Structure(number) => {
                let members = &self.machine.program.structures[number].members;
                let values = found
                    .values
                    .iter()
                    .zip(members)
                    .map(|(v, m)| value(*v, m.kind, m.structure));
                Ok(Plain::Structure(number, values.collect::<Result<_>>()?))
            }
            PageKind::Array {
                kind,
                structure,
                rank: 1,
            } => {
                let of = crate::vm::heap::element_kind(kind)?;
                let values = found.values.iter().map(|v| value(*v, of, structure));
                Ok(Plain::Array {
                    kind,
                    structure,
                    items: Some(values.collect::<Result<_>>()?),
                })
            }
            _ => bail!("the page is neither a structure nor a flat array"),
        }
    }
    fn contents(&mut self, value: &Plain) -> Result<Object> {
        Ok(match value {
            Plain::Number(_) => bail!("a number has no page"),
            Plain::Text(text) => Object::String(Arc::new(text.clone())),
            Plain::Structure(number, members) => {
                let values = members
                    .iter()
                    .map(|m| self.make(m))
                    .collect::<Result<_>>()?;
                Object::Page(Some(Page {
                    kind: PageKind::Structure(*number),
                    values,
                }))
            }
            Plain::Array { items: None, .. } => Object::Page(None),
            Plain::Array {
                kind,
                structure,
                items: Some(items),
            } => {
                let values = items.iter().map(|m| self.make(m)).collect::<Result<_>>()?;
                Object::Page(Some(Page {
                    kind: PageKind::Array {
                        kind: *kind,
                        structure: *structure,
                        rank: 1,
                    },
                    values,
                }))
            }
        })
    }
    /// The value as it stands in a variable.
    pub(crate) fn make(&mut self, value: &Plain) -> Result<i32> {
        if let Plain::Number(value) = value {
            return Ok(*value);
        }
        let object = self.contents(value)?;
        self.machine.heap.alloc(object)
    }
    /// Puts a new value into a page that variables already refer to.
    pub(crate) fn put(&mut self, page: i32, value: &Plain) -> Result<()> {
        let old = self.machine.heap.page_opt(page)?.cloned();
        let Object::Page(new) = self.contents(value)? else {
            bail!("a text does not fit into a page");
        };
        self.machine.heap.set_page(page, new)?;
        old.map_or(Ok(()), |old| self.forget_members(&old, 0))
    }
    /// Frees what the members of a page held. These are plain values: their
    /// structures have no destructors.
    fn forget_members(&mut self, page: &Page, depth: usize) -> Result<()> {
        ensure!(depth < MAX_DEPTH, "values nest too deeply");
        let program = self.machine.program.clone();
        for (i, value) in page.values.iter().enumerate() {
            let kind = match page.kind {
                PageKind::Structure(number) => program.structures[number].members[i].kind,
                PageKind::Array { kind, rank: 1, .. } => crate::vm::heap::element_kind(kind)?,
                _ => bail!("the page is neither a structure nor a flat array"),
            };
            match kind {
                12 => self.machine.release_text(*value)?,
                13..=17 | 50 if *value != -1 => {
                    let slot = self.machine.heap.slot_mut(*value)?;
                    if slot.references > 1 {
                        slot.references -= 1;
                        continue;
                    }
                    let inner = self.machine.heap.page_opt(*value)?.cloned();
                    self.machine.heap.free(*value)?;
                    if let Some(inner) = inner {
                        self.forget_members(&inner, depth + 1)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}
