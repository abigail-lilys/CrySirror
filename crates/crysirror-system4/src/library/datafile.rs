//! `Data` reads structures from a packed table of the archives, `DataFile`
//! a set of tables with labels (GDAT).
use super::{Answer, Desk, Reader, float, inflate, int, text, truth, word};
use crate::{
    assets::Class,
    vm::heap::{Object, PageKind},
};
use anyhow::{Context, Result, bail};
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Data {
    open: Option<(Arc<Vec<u8>>, usize)>,
}
impl Data {
    pub(super) fn call(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "Exist" => {
                let assets = desk
                    .bridge
                    .assets
                    .as_ref()
                    .context("the game's archives are not open")?;
                truth(assets.path(Class::Data, desk.int(0)?)?.is_some())
            }
            "Open" => {
                let number = desk.int(0)?;
                let Some(file) = desk.numbered(Class::Data, number)? else {
                    return int(0);
                };
                let raw = desk.work(move |_| {
                    Ok(word(&file, 0)
                        .and_then(|size| inflate(&file[4..], size as usize))
                        .map(Arc::new))
                })?;
                match raw.as_ref() {
                    Some(raw) => {
                        self.open = Some((raw.clone(), 0));
                        int(1)
                    }
                    None => {
                        log::warn!("System4 Data: table {number} is damaged");
                        int(0)
                    }
                }
            }
            "Close" => truth(self.open.take().is_some()),
            "Read" => {
                let Some((bytes, at)) = &mut self.open else {
                    return int(0);
                };
                if *at >= bytes.len() {
                    return int(0);
                }
                let slot = desk.page(0)?;
                let mut reader = Reader { bytes, at: *at };
                read_structure(desk, slot, &mut reader, 0)?;
                *at = reader.at;
                int(1)
            }
            _ => Ok(None),
        }
    }
}
fn read_structure(
    desk: &mut Desk<'_>,
    slot: i32,
    from: &mut Reader<'_>,
    depth: usize,
) -> Result<()> {
    let PageKind::Structure(structure) = desk.machine.heap.page(slot)?.kind else {
        bail!("Data.Read needs a structure");
    };
    if depth > 16 {
        bail!("Data.Read: structures nest too deeply");
    }
    let program = desk.machine.program.clone();
    for (i, member) in program.structures[structure].members.iter().enumerate() {
        let i = i as i32;
        match member.kind {
            10 | 11 | 47 => {
                let value = from.int().context("Data.Read: the table ends early")?;
                desk.machine.heap.set(slot, i, value)?;
            }
            12 => {
                let value = from.text().context("Data.Read: the table ends early")?;
                let old = desk.machine.heap.get(slot, i)?;
                let new = desk.machine.heap.alloc(Object::String(Arc::new(value)))?;
                desk.machine.heap.set(slot, i, new)?;
                desk.machine.release_text(old)?;
            }
            13 => {
                let child = desk.machine.heap.get(slot, i)?;
                read_structure(desk, child, from, depth + 1)?;
            }
            kind => bail!("Data.Read: a member of type {kind}"),
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Cell {
    kind: i32,
    index: usize,
}
#[derive(Default)]
struct Tables {
    labels: Vec<Vec<u8>>,
    tables: Vec<Vec<Vec<Cell>>>,
    ints: Vec<i32>,
    floats: Vec<i32>,
    texts: Vec<Vec<u8>>,
}
impl Tables {
    fn parse(raw: &[u8]) -> Option<Self> {
        let mut r = Reader::new(raw);
        r.magic(b"GDAT")?;
        if r.int()? != 1 {
            return None;
        }
        let mut out = Self::default();
        r.magic(b"LABL")?;
        for _ in 0..r.items(1)? {
            out.labels.push(r.text()?);
        }
        r.magic(b"DATA")?;
        for _ in 0..r.items(4)? {
            let mut table = Vec::new();
            for _ in 0..r.items(4)? {
                let mut row = Vec::new();
                for _ in 0..r.items(8)? {
                    row.push(Cell {
                        kind: r.int()?,
                        index: r.int()?.try_into().ok()?,
                    });
                }
                table.push(row);
            }
            out.tables.push(table);
        }
        while r.at < raw.len() {
            match r.take(4)? {
                b"INT_" => {
                    for _ in 0..r.items(4)? {
                        out.ints.push(r.int()?);
                    }
                }
                b"FLOT" => {
                    for _ in 0..r.items(4)? {
                        out.floats.push(r.int()?);
                    }
                }
                b"STRG" => {
                    for _ in 0..r.items(1)? {
                        out.texts.push(r.text()?);
                    }
                }
                _ => return None,
            }
        }
        Some(out)
    }
    fn table(&self, table: i32) -> Option<&Vec<Vec<Cell>>> {
        self.tables.get(usize::try_from(table).ok()?)
    }
    fn row(&self, table: i32, row: i32) -> Option<&Vec<Cell>> {
        self.table(table)?.get(usize::try_from(row).ok()?)
    }
    fn cell(&self, [table, row, column]: [i32; 3], kind: i32) -> Option<usize> {
        let cell = self.row(table, row)?.get(usize::try_from(column).ok()?)?;
        (cell.kind == kind).then_some(cell.index)
    }
    /// The first row whose cell in a column fits.
    fn search(&self, table: i32, column: i32, fits: impl Fn(Cell) -> bool) -> i32 {
        let (Some(table), Ok(column)) = (self.table(table), usize::try_from(column)) else {
            return -1;
        };
        let found = table
            .iter()
            .position(|row| row.get(column).is_some_and(|c| fits(*c)));
        found.map_or(-1, |n| n as i32)
    }
}

#[derive(Default)]
pub(super) struct DataFile {
    open: Option<Arc<Tables>>,
}
impl DataFile {
    pub(super) fn call(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        if name == "Open" {
            let number = desk.int(0)?;
            let Some(file) = desk.numbered(Class::Data, number)? else {
                log::warn!("System4 DataFile: no table {number}");
                return int(0);
            };
            let tables = desk.work(move |_| {
                if file.get(..4) != Some(b"DD\x01\x01") || file.len() < 8 {
                    return Ok(None);
                }
                let mut packed = file[8..].to_vec();
                crysirror_resource::legacy_stream::mt19937_1998_xor(&mut packed, 4_588_163);
                let raw = word(&file, 4).and_then(|size| inflate(&packed, size as usize));
                Ok(raw.and_then(|raw| Tables::parse(&raw)).map(Arc::new))
            })?;
            let Some(tables) = tables.as_ref() else {
                log::warn!("System4 DataFile: table {number} is damaged");
                return int(0);
            };
            self.open = Some(tables.clone());
            return int(1);
        }
        let none = Tables::default();
        let data = self.open.as_deref().unwrap_or(&none);
        match name {
            "SarchLabel" => {
                let label = desk.text(0)?;
                int(data
                    .labels
                    .iter()
                    .position(|l| *l == label)
                    .map_or(-1, |n| n as i32))
            }
            "GetNumofVertical" => int(data.table(desk.int(0)?).map_or(-1, |t| t.len() as i32)),
            "GetNumofHorizontal" => int(data
                .row(desk.int(0)?, desk.int(1)?)
                .map_or(-1, |r| r.len() as i32)),
            "SarchString" => {
                let wanted = desk.text(2)?;
                let fits = |c: Cell| c.kind == 2 && data.texts.get(c.index) == Some(&wanted);
                int(data.search(desk.int(0)?, desk.int(1)?, fits))
            }
            "SarchInt" => {
                let wanted = desk.int(2)?;
                let fits = |c: Cell| c.kind == 0 && data.ints.get(c.index) == Some(&wanted);
                int(data.search(desk.int(0)?, desk.int(1)?, fits))
            }
            "GetInt" => int(data
                .cell(desk.ints(0)?, 0)
                .and_then(|i| data.ints.get(i))
                .copied()
                .unwrap_or(-1)),
            "GetFloat" => match data.cell(desk.ints(0)?, 3).and_then(|i| data.floats.get(i)) {
                Some(bits) => int(*bits),
                None => float(-1.0),
            },
            "GetString" => text(
                data.cell(desk.ints(0)?, 2)
                    .and_then(|i| data.texts.get(i))
                    .cloned()
                    .unwrap_or_default(),
            ),
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_keep_rows_cells_and_values() {
        let mut raw = b"GDAT\x01\0\0\0LABL\x01\0\0\0one\0DATA\x01\0\0\0\x02\0\0\0".to_vec();
        for row in 0..2 {
            raw.extend(3i32.to_le_bytes());
            for (kind, index) in [(0, row), (2, row), (3, 0)] {
                raw.extend(i32::to_le_bytes(kind));
                raw.extend(i32::to_le_bytes(index));
            }
        }
        raw.extend(b"INT_\x02\0\0\0\x07\0\0\0\x09\0\0\0FLOT\x01\0\0\0");
        raw.extend(1.5f32.to_le_bytes());
        raw.extend(b"STRG\x02\0\0\0a\0b\0");
        let data = Tables::parse(&raw).unwrap();
        assert_eq!(data.labels, [b"one".to_vec()]);
        assert_eq!(data.cell([0, 1, 0], 0).map(|i| data.ints[i]), Some(9));
        assert_eq!(data.cell([0, 1, 0], 2), None);
        assert_eq!(
            data.search(0, 1, |c| c.kind == 2 && data.texts[c.index] == b"b"),
            1
        );
        assert_eq!(data.search(0, 5, |_| true), -1);
        assert_eq!(f32::from_bits(data.floats[0] as u32), 1.5);
        for end in 0..raw.len() {
            // A file that breaks off is refused or keeps only whole sections.
            let _ = Tables::parse(&raw[..end]);
        }
        raw.push(0);
        assert!(Tables::parse(&raw).is_none());
    }
}
