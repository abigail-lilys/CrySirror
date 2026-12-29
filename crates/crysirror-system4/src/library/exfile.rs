//! `MainEXFile`: the game's database, one `.ex` file of values, tables, lists
//! and trees beside the program.
use super::{Answer, Desk, Outcome, Reader, inflate, int, truth};
use anyhow::Context;
use crysirror_core::path::{Mount, VfsPath};
use std::{collections::HashMap, sync::Arc};

const DEPTH: usize = 64;

#[derive(Debug)]
enum Value {
    Int(i32),
    Float(i32),
    Text(Vec<u8>),
    Table(Table),
    List(Vec<usize>),
    /// Children by name, and whether a child is a value.
    Tree(Vec<(Vec<u8>, bool, usize)>),
}
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Cell {
    Int(i32),
    Text(Vec<u8>),
}
#[derive(Debug)]
struct Table {
    fields: Arc<Vec<Field>>,
    rows: Vec<Vec<usize>>,
}
#[derive(Debug)]
struct Field {
    kind: i32,
    name: Vec<u8>,
    index: bool,
    fields: Arc<Vec<Field>>,
}
/// All values of a file. A value's handle is its place, and handles count from
/// 1 in the order a walk through the file meets them.
#[derive(Debug, Default)]
pub(super) struct Database {
    values: Vec<Value>,
    blocks: HashMap<Vec<u8>, usize>,
}

struct Parser<'a> {
    from: Reader<'a>,
    values: Vec<Value>,
    /// Some files have the number of rows before the number of columns.
    rows_first: bool,
}
impl Parser<'_> {
    fn text(&mut self) -> Option<Vec<u8>> {
        let n = usize::try_from(self.from.int()?).ok()?;
        let bytes = self.from.take(n)?;
        Some(bytes.split(|b| *b == 0).next().unwrap_or(&[]).to_vec())
    }
    fn fields(&mut self, depth: usize) -> Option<Arc<Vec<Field>>> {
        if depth > DEPTH {
            return None;
        }
        let mut fields = Vec::new();
        for _ in 0..self.from.items(16)? {
            let kind = self.from.int()?;
            if !(1..=4).contains(&kind) {
                return None;
            }
            let name = self.text()?;
            let has_value = self.from.int()? != 0;
            let index = self.from.int()? != 0;
            if has_value {
                // A default that no function gives out: read past it.
                let mark = self.values.len();
                self.value(kind, &Arc::default(), depth + 1)?;
                self.values.truncate(mark);
            }
            let inner = if kind == 4 {
                self.fields(depth + 1)?
            } else {
                Arc::default()
            };
            fields.push(Field {
                kind,
                name,
                index,
                fields: inner,
            });
        }
        Some(Arc::new(fields))
    }
    fn table(&mut self, fields: Arc<Vec<Field>>, depth: usize) -> Option<Table> {
        let (first, second) = (self.from.items(0)?, self.from.items(0)?);
        self.rows_first |= first != fields.len() && second == fields.len();
        let rows_first = self.rows_first;
        let (columns, rows) = if rows_first {
            (second, first)
        } else {
            (first, second)
        };
        if columns != fields.len() || rows.checked_mul(columns.max(1))? > self.from.bytes.len() {
            return None;
        }
        let mut out = Vec::with_capacity(rows);
        for _ in 0..rows {
            let mut row = Vec::with_capacity(columns);
            for field in fields.iter() {
                let kind = self.from.int()?;
                row.push(self.value(kind, &field.fields, depth + 1)?);
            }
            out.push(row);
        }
        Some(Table { fields, rows: out })
    }
    /// Reads a value and gives its handle.
    fn value(&mut self, kind: i32, fields: &Arc<Vec<Field>>, depth: usize) -> Option<usize> {
        if depth > DEPTH {
            return None;
        }
        let at = self.values.len();
        self.values.push(Value::Int(0));
        let value = match kind {
            1 => Value::Int(self.from.int()?),
            2 => Value::Float(self.from.int()?),
            3 => Value::Text(self.text()?),
            4 => {
                let fields = if fields.is_empty() {
                    self.fields(depth + 1)?
                } else {
                    fields.clone()
                };
                Value::Table(self.table(fields, depth)?)
            }
            5 => {
                let mut items = Vec::new();
                for _ in 0..self.from.items(8)? {
                    let kind = self.from.int()?;
                    self.from.int()?;
                    items.push(self.value(kind, &Arc::default(), depth + 1)?);
                }
                Value::List(items)
            }
            _ => return None,
        };
        self.values[at] = value;
        Some(at)
    }
    /// Reads a tree node: its name, whether it is a value, and its handle.
    fn node(&mut self, depth: usize) -> Option<(Vec<u8>, bool, usize)> {
        if depth > DEPTH {
            return None;
        }
        let at = self.values.len();
        self.values.push(Value::Tree(Vec::new()));
        let name = self.text()?;
        match self.from.int()? {
            0 => {
                let mut children = Vec::new();
                for _ in 0..self.from.items(8)? {
                    children.push(self.node(depth + 1)?);
                }
                self.values[at] = Value::Tree(children);
                Some((name, false, at))
            }
            1 => {
                let kind = self.from.int()?;
                self.from.int()?;
                let name = self.text()?;
                let value = self.value(kind, &Arc::default(), depth + 1)?;
                self.from.int()?;
                Some((name, true, value))
            }
            _ => None,
        }
    }
}
impl Database {
    fn unpack(file: &[u8]) -> Option<(i32, Vec<u8>)> {
        let mut r = Reader::new(file);
        r.magic(b"HEAD")?;
        r.take(4)?;
        r.magic(b"EXTF")?;
        r.take(4)?;
        let blocks = r.int()?;
        r.magic(b"DATA")?;
        let packed = usize::try_from(r.int()?).ok()?;
        let size = usize::try_from(r.int()?).ok()?;
        let turned = r.take(packed)?.iter().map(|b| {
            let ones = b.count_ones();
            if ones % 2 == 0 {
                b.rotate_right(ones)
            } else {
                b.rotate_left(ones)
            }
        });
        Some((blocks, inflate(&turned.collect::<Vec<_>>(), size)?))
    }
    fn parse(blocks: i32, raw: &[u8]) -> Option<Self> {
        let mut p = Parser {
            from: Reader::new(raw),
            values: vec![Value::Int(0)],
            rows_first: false,
        };
        let mut names = HashMap::new();
        for _ in 0..blocks {
            let kind = p.from.int()?;
            let size = usize::try_from(p.from.int()?).ok()?;
            let end = p.from.at.checked_add(size)?;
            let name = p.text()?;
            let handle = if kind == 6 {
                p.node(0)?.2
            } else {
                p.value(kind, &Arc::default(), 0)?
            };
            if p.from.at != end {
                return None;
            }
            names.entry(name).or_insert(handle);
        }
        Some(Self {
            values: p.values,
            blocks: names,
        })
    }
    /// The cells of some columns of a table, for each row that has all of them.
    pub(super) fn columns<const N: usize>(&self, table: &str, names: [&str; N]) -> Vec<[Cell; N]> {
        let table = self
            .blocks
            .get(table.as_bytes())
            .and_then(|n| self.values.get(*n));
        let Some(Value::Table(table)) = table else {
            return Vec::new();
        };
        let Some(places) = names
            .map(|n| table.fields.iter().position(|f| f.name == n.as_bytes()))
            .into_iter()
            .collect::<Option<Vec<_>>>()
        else {
            return Vec::new();
        };
        let cell = |row: &Vec<usize>, place: usize| match self.values.get(*row.get(place)?)? {
            Value::Int(n) => Some(Cell::Int(*n)),
            Value::Text(text) => Some(Cell::Text(text.clone())),
            _ => None,
        };
        table
            .rows
            .iter()
            .filter_map(|row| {
                places
                    .iter()
                    .map(|p| cell(row, *p))
                    .collect::<Option<Vec<_>>>()?
                    .try_into()
                    .ok()
            })
            .collect()
    }
    pub(super) fn read(file: &[u8]) -> Option<Self> {
        let (blocks, raw) = Self::unpack(file)?;
        Self::parse(blocks, &raw)
    }
    fn get(&self, handle: i32) -> Option<&Value> {
        usize::try_from(handle)
            .ok()
            .filter(|h| *h > 0)
            .and_then(|h| self.values.get(h))
    }
    fn tree(&self, path: &[u8]) -> Option<&Vec<(Vec<u8>, bool, usize)>> {
        match self.get(self.find(path))? {
            Value::Tree(children) => Some(children),
            _ => None,
        }
    }
    /// The handle of `block.node.node`, or 0.
    fn find(&self, path: &[u8]) -> i32 {
        let mut parts = path.split(|b| *b == b'.').filter(|p| !p.is_empty());
        let Some(mut at) = parts.next().and_then(|name| self.blocks.get(name)).copied() else {
            return 0;
        };
        for part in parts {
            let Value::Tree(children) = &self.values[at] else {
                return 0;
            };
            let Some(child) = children.iter().find(|c| c.0 == part) else {
                return 0;
            };
            at = child.2;
        }
        at as i32
    }
    fn table(&self, handle: i32) -> Option<&Table> {
        match self.get(handle)? {
            Value::Table(t) => Some(t),
            _ => None,
        }
    }
    fn kind(&self, handle: i32) -> i32 {
        self.get(handle).map_or(0, |v| match v {
            Value::Int(_) => 1,
            Value::Float(_) => 2,
            Value::Text(_) => 3,
            Value::Table(_) => 4,
            Value::List(_) => 5,
            Value::Tree(_) => 6,
        })
    }
    fn row(&self, handle: i32, kind: i32, fits: impl Fn(&Value) -> bool) -> i32 {
        let Some(t) = self.table(handle) else {
            return -1;
        };
        let Some(column) = t
            .fields
            .iter()
            .position(|f| f.index)
            .filter(|c| t.fields[*c].kind == kind)
        else {
            return -1;
        };
        t.rows
            .iter()
            .position(|r| fits(&self.values[r[column]]))
            .map_or(-1, |n| n as i32)
    }
    fn row_of_int(&self, handle: i32, key: i32) -> i32 {
        self.row(handle, 1, |v| matches!(v, Value::Int(i) if *i == key))
    }
    fn row_of_text(&self, handle: i32, key: &[u8]) -> i32 {
        self.row(handle, 3, |v| matches!(v, Value::Text(t) if t == key))
    }
    fn cell(&self, handle: i32, row: i32, column: i32) -> i32 {
        let cell = |t: &Table| {
            Some(
                *t.rows
                    .get(usize::try_from(row).ok()?)?
                    .get(usize::try_from(column).ok()?)?,
            )
        };
        self.table(handle).and_then(cell).unwrap_or(0) as i32
    }
    fn named_cell(&self, handle: i32, row: i32, column: &[u8]) -> i32 {
        let column = self
            .table(handle)
            .and_then(|t| t.fields.iter().position(|f| f.name == column));
        column.map_or(0, |c| self.cell(handle, row, c as i32))
    }
    fn item(&self, handle: i32, index: i32) -> i32 {
        match self.get(handle) {
            Some(Value::List(items)) => usize::try_from(index)
                .ok()
                .and_then(|i| items.get(i))
                .map_or(0, |h| *h as i32),
            _ => 0,
        }
    }
}

#[derive(Default)]
pub(super) struct MainEx {
    open: Option<Arc<Database>>,
}
impl MainEx {
    fn load(&mut self, desk: &mut Desk<'_>) -> Outcome<Arc<Database>> {
        if let Some(open) = &self.open {
            return Ok(open.clone());
        }
        let storage = desk.host.storage(desk.owner)?;
        let base = desk.files.base_name().to_lowercase();
        let found = desk.work(move |_| {
            let mut names = storage.list(Mount::Asset, "")?;
            names.sort();
            let name = names
                .into_iter()
                .find(|n| {
                    let n = n.to_lowercase();
                    n.starts_with(&base) && n.ends_with(".ex")
                })
                .context("the game's .ex file is missing")?;
            let path = VfsPath::new(Mount::Asset, &name)?;
            let reader = storage.open_asset(&path)?;
            let bytes = crysirror_resource::read_all(reader.as_ref(), super::FILE_LIMIT)?;
            Ok(Arc::new(Database::read(&bytes).with_context(|| {
                format!("{name} is damaged or of an unknown kind")
            })?))
        })?;
        self.open = Some(found.as_ref().clone());
        Ok(found.as_ref().clone())
    }
    pub(super) fn call(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        if name == "ReloadDebugEXFile" {
            return truth(false);
        }
        let data = self.load(desk)?;
        match name {
            "Handle" => return int(data.find(&desk.text(0)?)),
            "GetNodeNameCount" | "GetEXNameCount" => {
                let leaves = name == "GetEXNameCount";
                let path = desk.text(0)?;
                return int(data
                    .tree(&path)
                    .map_or(0, |c| c.iter().filter(|c| c.1 == leaves).count() as i32));
            }
            "GetNodeName" | "GetEXName" => {
                let leaves = name == "GetEXName";
                let (path, index) = (desk.text(0)?, desk.int(1)?);
                let found = usize::try_from(index)
                    .ok()
                    .and_then(|i| data.tree(&path)?.iter().filter(|c| c.1 == leaves).nth(i));
                return match found {
                    Some(child) => {
                        desk.set_text(2, child.0.clone())?;
                        truth(true)
                    }
                    None => truth(false),
                };
            }
            _ => {}
        }
        // Later versions name the value in every call instead of its handle.
        let root = if desk.is_text(0) {
            data.find(&desk.text(0)?)
        } else {
            desk.int(0)?
        };
        match name {
            "Row" => return int(data.table(root).map_or(0, |t| t.rows.len() as i32)),
            "Col" => {
                return int(match data.get(root) {
                    Some(Value::List(items)) => items.len() as i32,
                    Some(Value::Table(t)) => t.fields.len() as i32,
                    _ => 0,
                });
            }
            "GetRowAtIntKey" => return int(data.row_of_int(root, desk.int(1)?)),
            "GetRowAtStringKey" => return int(data.row_of_text(root, &desk.text(1)?)),
            _ => {}
        }
        // The rest is one way to choose a value and one question about it.
        let (way, question) = ["IA2", "SA2", "RA2", "A2", "A"]
            .iter()
            .find_map(|way| Some((*way, name.strip_prefix(way)?)))
            .unwrap_or(("", name));
        if !matches!(
            question,
            "Handle" | "Type" | "Exists" | "Int" | "Float" | "String"
        ) {
            return Ok(None);
        }
        let (handle, out) = match way {
            "" => (root, 1),
            "A" => (data.item(root, desk.int(1)?), 2),
            "A2" => (data.cell(root, desk.int(1)?, desk.int(2)?), 3),
            "RA2" => (data.named_cell(root, desk.int(1)?, &desk.text(2)?), 3),
            "IA2" => (
                data.named_cell(root, data.row_of_int(root, desk.int(1)?), &desk.text(2)?),
                3,
            ),
            _ => (
                data.named_cell(root, data.row_of_text(root, &desk.text(1)?), &desk.text(2)?),
                3,
            ),
        };
        match (question, data.get(handle)) {
            ("Handle", _) => int(handle),
            ("Type", _) => int(data.kind(handle)),
            ("Exists", found) => truth(found.is_some()),
            ("Int", Some(Value::Int(v))) | ("Float", Some(Value::Float(v))) => {
                desk.set(out, *v)?;
                truth(true)
            }
            ("String", Some(Value::Text(v))) => {
                desk.set_text(out, v.clone())?;
                truth(true)
            }
            _ => truth(false),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn put(out: &mut Vec<u8>, n: i32) {
        out.extend(n.to_le_bytes());
    }
    fn name(out: &mut Vec<u8>, text: &str) {
        put(out, text.len() as i32);
        out.extend(text.as_bytes());
    }
    fn block(out: &mut Vec<u8>, kind: i32, title: &str, body: impl FnOnce(&mut Vec<u8>)) {
        let mut inner = Vec::new();
        name(&mut inner, title);
        body(&mut inner);
        put(out, kind);
        put(out, inner.len() as i32);
        out.extend(inner);
    }

    #[test]
    fn values_tables_and_trees_are_found() {
        let mut raw = Vec::new();
        block(&mut raw, 1, "one", |b| put(b, 5));
        block(&mut raw, 4, "units", |b| {
            put(b, 2);
            for (kind, title, index) in [(1, "id", 1), (3, "name", 0)] {
                put(b, kind);
                name(b, title);
                put(b, 0);
                put(b, index);
            }
            // Three rows of two columns, columns first.
            put(b, 2);
            put(b, 3);
            for (id, title) in [(10, "a"), (20, "b"), (30, "c")] {
                put(b, 1);
                put(b, id);
                put(b, 3);
                name(b, title);
            }
        });
        block(&mut raw, 6, "root", |b| {
            name(b, "root");
            put(b, 0);
            put(b, 1);
            name(b, "");
            put(b, 1);
            put(b, 1);
            put(b, 0);
            name(b, "leaf");
            put(b, 77);
            put(b, 0);
        });
        let data = Database::parse(3, &raw).unwrap();
        assert_eq!(data.find(b"one"), 1);
        let units = data.find(b"units");
        assert_eq!(units, 2);
        let row = data.row_of_int(units, 20);
        assert_eq!(row, 1);
        let cell = data.named_cell(units, row, b"name");
        assert!(matches!(data.get(cell), Some(Value::Text(t)) if t == b"b"));
        // Handles count every value: the table, then its cells row by row.
        assert_eq!(cell, 2 + 4);
        assert_eq!(data.named_cell(units, 3, b"name"), 0);
        assert!(matches!(
            data.get(data.find(b"root.leaf")),
            Some(Value::Int(77))
        ));
        assert_eq!(data.find(b"root.none"), 0);
        let rows = data.columns("units", ["name", "id"]);
        assert_eq!(
            (rows.len(), &rows[1]),
            (3, &[Cell::Text(b"b".to_vec()), Cell::Int(20)])
        );
        assert!(
            data.columns("units", ["name", "none"]).is_empty()
                && data.columns("one", ["id"]).is_empty()
        );
        for end in 0..raw.len() {
            assert!(Database::parse(3, &raw[..end]).is_none());
        }
    }
}
