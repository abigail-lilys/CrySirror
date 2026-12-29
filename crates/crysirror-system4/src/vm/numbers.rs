// Format as in xsystem4 src/hll/iarray.c at 5d7336a6eee9, (C) 2019 Nunuhara
// Cabbage; Rust (C) 2026 CrySirror contributors.
//! Values written as a row of numbers: how libraries hand their state to a
//! script, and how some of them keep structures in files.
use super::{
    Machine,
    heap::{self, Object, Page, PageKind},
};
use crate::ain::Variable;
use anyhow::{Context, Result, bail, ensure};
use std::sync::Arc;

/// Numbers that are read one after the other.
pub(crate) struct Numbers<'a> {
    values: &'a [i32],
    at: usize,
}
impl<'a> Numbers<'a> {
    pub(crate) fn new(values: &'a [i32]) -> Self {
        Self { values, at: 0 }
    }
    /// Numbers that begin with a name.
    pub(crate) fn named(values: &'a [i32], name: &str) -> Option<Self> {
        let mut out = Self::new(values);
        for b in name.bytes().chain([0]) {
            (out.int()? == i32::from(b)).then_some(())?;
        }
        Some(out)
    }
    pub(crate) fn int(&mut self) -> Option<i32> {
        let v = *self.values.get(self.at)?;
        self.at += 1;
        Some(v)
    }
    pub(crate) fn float(&mut self) -> Option<f32> {
        Some(f32::from_bits(self.int()? as u32))
    }
    /// A number of things that still follow, each of at least one number.
    pub(crate) fn count(&mut self) -> Option<usize> {
        let n = usize::try_from(self.int()?).ok()?;
        (n <= self.values.len() - self.at).then_some(n)
    }
    pub(crate) fn text(&mut self) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        loop {
            match self.int()? {
                0 => return Some(out),
                c @ 0x100..=0xffff => out.extend([c as u8, (c >> 8) as u8]),
                c => out.push(c as u8),
            }
        }
    }
    pub(crate) fn is_end(&self) -> bool {
        self.at == self.values.len()
    }
}
/// The start of a row of numbers with a name.
pub(crate) fn named(name: &str) -> Vec<i32> {
    name.bytes().chain([0]).map(i32::from).collect()
}
/// Two bytes of one character make one number.
pub(crate) fn put_text(out: &mut Vec<i32>, text: &[u8]) {
    let mut at = 0;
    while let Some(&lead) = text.get(at).filter(|b| **b != 0) {
        let double = matches!(lead, 0x81..=0x9f | 0xe0..=0xfc)
            .then(|| text.get(at + 1))
            .flatten();
        out.push(double.map_or(i32::from(lead as i8), |trail| {
            i32::from(lead) | i32::from(*trail) << 8
        }));
        at += 1 + usize::from(double.is_some());
    }
    out.push(0);
}

impl Machine {
    /// Writes the members of a structure; `typed` puts its type before each.
    pub(crate) fn put_structure(&self, slot: i32, typed: bool, out: &mut Vec<i32>) -> Result<()> {
        self.put_members(slot, typed, out, 0)
    }
    fn put_members(&self, slot: i32, typed: bool, out: &mut Vec<i32>, depth: usize) -> Result<()> {
        ensure!(
            depth < 64 && out.len() <= heap::MAX_VALUES,
            "a structure that is too large to write"
        );
        let page = self.heap.page(slot)?;
        let PageKind::Structure(index) = page.kind else {
            bail!("a structure is expected");
        };
        let members = &self
            .program
            .structures
            .get(index)
            .context("structure index")?
            .members;
        for (var, value) in members.iter().zip(&page.values) {
            if typed {
                out.push(var.kind);
            }
            self.put_value(var.kind, *value, out, depth)?;
        }
        Ok(())
    }
    fn put_value(&self, kind: i32, value: i32, out: &mut Vec<i32>, depth: usize) -> Result<()> {
        match kind {
            0 | 10 | 11 | 47 => out.push(value),
            12 => put_text(out, &self.heap.string(value)?),
            13 => self.put_members(value, false, out, depth + 1)?,
            kind if heap::is_array(kind) => {
                ensure!(depth < 64, "an array that is too deep to write");
                let Some(page) = self.heap.page_opt(value)? else {
                    out.push(0);
                    return Ok(());
                };
                let PageKind::Array { kind, rank, .. } = page.kind else {
                    bail!("an array is expected");
                };
                let element = if rank > 1 {
                    kind
                } else {
                    heap::element_kind(kind)?
                };
                out.push(i32::try_from(page.values.len())?);
                for value in &page.values {
                    self.put_value(element, *value, out, depth + 1)?;
                }
            }
            _ => bail!("a value of type {kind} cannot be written"),
        }
        Ok(())
    }
    /// Reads the members of a structure over those it has. Nothing changes when
    /// the numbers do not describe one; the answer is then `false`.
    pub(crate) fn take_structure(
        &mut self,
        slot: i32,
        typed: bool,
        from: &mut Numbers<'_>,
    ) -> Result<bool> {
        let PageKind::Structure(index) = self.heap.page(slot)?.kind else {
            bail!("a structure is expected");
        };
        let Some(new) = self.take_members(index, typed, from, 0)? else {
            return Ok(false);
        };
        let kinds: Vec<i32> = self.program.structures[index]
            .members
            .iter()
            .map(|v| v.kind)
            .collect();
        let old = std::mem::replace(&mut self.heap.page_mut(slot)?.values, new);
        for (kind, value) in kinds.into_iter().zip(old) {
            self.discard(kind, value)?;
        }
        Ok(true)
    }
    fn discard(&mut self, kind: i32, value: i32) -> Result<()> {
        if heap::owns_heap(kind) {
            self.discard_global_value(value, &|| Ok(()))
        } else {
            Ok(())
        }
    }
    fn take_members(
        &mut self,
        index: usize,
        typed: bool,
        from: &mut Numbers<'_>,
        depth: usize,
    ) -> Result<Option<Vec<i32>>> {
        let program = self.program.clone();
        let members = &program
            .structures
            .get(index)
            .context("structure index")?
            .members;
        let mut values = Vec::with_capacity(members.len());
        for var in members {
            let fits = !typed || from.int() == Some(var.kind);
            let value = if fits {
                self.take_value(var, from, depth)?
            } else {
                None
            };
            let Some(value) = value else {
                for (var, value) in members.iter().zip(values) {
                    self.discard(var.kind, value)?;
                }
                return Ok(None);
            };
            values.push(value);
        }
        Ok(Some(values))
    }
    fn take_value(
        &mut self,
        var: &Variable,
        from: &mut Numbers<'_>,
        depth: usize,
    ) -> Result<Option<i32>> {
        ensure!(depth < 64, "a value that is too deep to read");
        let object = match var.kind {
            0 | 10 | 11 | 47 => return Ok(from.int()),
            12 => match from.text() {
                Some(text) => Object::String(Arc::new(text)),
                None => return Ok(None),
            },
            13 => {
                let index = usize::try_from(var.structure)?;
                let Some(values) = self.take_members(index, false, from, depth + 1)? else {
                    return Ok(None);
                };
                Object::Page(Some(Page {
                    kind: PageKind::Structure(index),
                    values,
                }))
            }
            kind if heap::is_array(kind) => {
                let Some(count) = from.count() else {
                    return Ok(None);
                };
                let rank = usize::try_from(var.rank)?.max(1);
                let element = Variable {
                    kind: if rank > 1 {
                        kind
                    } else {
                        heap::element_kind(kind)?
                    },
                    rank: rank as i32 - 1,
                    ..var.clone()
                };
                let mut values = Vec::with_capacity(count);
                for _ in 0..count {
                    let Some(value) = self.take_value(&element, from, depth + 1)? else {
                        for value in values {
                            self.discard(element.kind, value)?;
                        }
                        return Ok(None);
                    };
                    values.push(value);
                }
                let kind = PageKind::Array {
                    kind,
                    structure: var.structure,
                    rank,
                };
                Object::Page((count > 0).then_some(Page { kind, values }))
            }
            kind => bail!("a value of type {kind} cannot be read"),
        };
        Ok(Some(self.heap.alloc(object)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ain::{Program, Structure};

    fn var(kind: i32, structure: i32, rank: i32) -> Variable {
        Variable {
            name: vec![],
            kind,
            structure,
            rank,
            group: None,
        }
    }
    fn machine() -> Machine {
        let structure = |members| Structure {
            name: vec![],
            constructor: -1,
            destructor: -1,
            members,
        };
        Machine::new(Arc::new(Program {
            version: 5,
            structures: vec![
                structure(vec![
                    var(10, -1, 0),
                    var(12, -1, 0),
                    var(17, 1, 1),
                    var(14, -1, 2),
                    var(13, 1, 0),
                ]),
                structure(vec![var(47, -1, 0), var(12, -1, 0)]),
            ],
            globals: vec![var(13, 0, 0)],
            code: vec![0x2f, 0],
            functions: vec![crate::ain::Function {
                name: b"main".to_vec(),
                address: 0,
                is_label: false,
                return_kind: 0,
                return_structure: -1,
                arguments: 0,
                crc: 0,
                variables: vec![],
            }],
            ..Default::default()
        }))
        .unwrap()
    }
    #[test]
    fn structures_survive_as_numbers() {
        let mut m = machine();
        let slot = m.heap.get(0, 0).unwrap();
        let mut row = vec![-7];
        put_text(&mut row, b"\x82\xa0a");
        assert_eq!(row, [-7, 0xa082, 0x61, 0]);
        // Two structures, two rows of numbers, one structure.
        row.extend([2, 1, 0x62, 0, 0, 0, 2, 1, 5, 2, 6, 7, 1, 0x63, 0]);
        let live = m.heap.live_slots();
        assert!(
            m.take_structure(slot, false, &mut Numbers::new(&row))
                .unwrap()
        );
        let mut again = Vec::new();
        m.put_structure(slot, false, &mut again).unwrap();
        assert_eq!(again, row);
        let more = m.heap.live_slots();
        assert!(more > live);
        // What is cut short changes nothing and leaves nothing behind.
        for end in 0..row.len() {
            assert!(
                !m.take_structure(slot, false, &mut Numbers::new(&row[..end]))
                    .unwrap()
            );
        }
        assert_eq!(m.heap.live_slots(), more);
        let mut typed = Vec::new();
        m.put_structure(slot, true, &mut typed).unwrap();
        assert_eq!(typed[..2], [10, -7]);
        assert!(
            m.take_structure(slot, true, &mut Numbers::new(&typed))
                .unwrap()
        );
        assert!(
            !m.take_structure(slot, true, &mut Numbers::new(&row))
                .unwrap()
        );
        assert_eq!(m.heap.live_slots(), more);
    }
}
