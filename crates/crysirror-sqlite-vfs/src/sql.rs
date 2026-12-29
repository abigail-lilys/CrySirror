// SPDX-License-Identifier: MPL-2.0
//! Bound statements over one private pager. Rows are copied at the caller's
//! step boundary. No engine type or storage name escapes the connection.
use super::*;
use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex},
};
use turso_core::{self as coredb, LimboError, NonNan, Numeric, Value as Scalar};
use turso_parser::{
    ast::{Cmd, Stmt},
    parser::Parser,
};
#[derive(Debug)]
pub enum Error {
    InvalidQuery,
    NoRow,
    NotDatabase,
    ReadOnly,
    Database(LimboError),
}
pub type Result<T> = std::result::Result<T, Error>;
impl From<LimboError> for Error {
    fn from(e: LimboError) -> Self {
        Self::Database(e)
    }
}
impl std::error::Error for Error {}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidQuery => f.write_str("invalid or disallowed database query"),
            Self::NoRow => f.write_str("query returned no rows"),
            Self::NotDatabase => f.write_str("file is not a database"),
            Self::ReadOnly => f.write_str("attempt to write a readonly database"),
            Self::Database(e) => write!(f, "{e}"),
        }
    }
}
impl Error {
    pub fn code(&self) -> i64 {
        use LimboError as L;
        match self {
            Self::ReadOnly | Self::Database(L::ReadOnly) => 8,
            Self::Database(L::ParseError(msg)) if msg.contains("query_only mode") => 8,
            Self::NotDatabase | Self::Database(L::NotADB) => 26,
            Self::Database(L::Busy) => 5,
            Self::Database(L::Interrupt) => 9,
            Self::Database(L::Corrupt(_)) => 11,
            Self::Database(L::DatabaseFull(_)) => 13,
            Self::Database(L::TooBig) => 18,
            Self::Database(L::Constraint(_) | L::ForeignKeyConstraint(_)) => 19,
            _ => 1,
        }
    }
}
#[derive(Debug, Clone)]
pub enum Value {
    Null,
    Integer(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}
impl Value {
    fn encode(&self) -> Result<Scalar> {
        Ok(match self {
            Self::Null => Scalar::Null,
            Self::Integer(i) => Scalar::Numeric(Numeric::Integer(*i)),
            Self::Real(n) => {
                NonNan::new(*n).map_or(Scalar::Null, |f| Scalar::Numeric(Numeric::Float(f)))
            }
            Self::Text(s) => Scalar::build_text(s.clone()),
            Self::Blob(b) => Scalar::from_blob(b.clone()),
        })
    }
    fn decode(v: &Scalar, limit: usize) -> Result<Self> {
        Ok(match v {
            Scalar::Null => Self::Null,
            Scalar::Numeric(Numeric::Integer(n)) => Self::Integer(*n),
            Scalar::Numeric(Numeric::Float(f)) => Self::Real(f64::from(*f)),
            Scalar::Text(t) if t.as_str().len() <= limit => Self::Text(t.as_str().to_owned()),
            Scalar::Blob(b) if b.len() <= limit => Self::Blob(b.to_vec()),
            _ => return Err(Error::InvalidQuery),
        })
    }
}
macro_rules! convert {
    ($ty:ty,$variant:ident,$value:ident,$expr:expr) => {
        impl From<$ty> for Value {
            fn from($value: $ty) -> Self {
                Self::$variant($expr)
            }
        }
    };
}
convert!(i64, Integer, v, v);
convert!(u32, Integer, v, v.into());
convert!(i32, Integer, v, v.into());
convert!(f64, Real, v, v);
convert!(String, Text, v, v);
convert!(&str, Text, v, v.into());
convert!(Vec<u8>, Blob, v, v);
convert!(&[u8], Blob, v, v.to_vec());
impl<T: Clone + Into<Value>> From<&T> for Value {
    fn from(v: &T) -> Self {
        v.clone().into()
    }
}
pub trait Read: Sized {
    fn read(v: Value) -> Result<Self>;
}
impl Read for Value {
    fn read(v: Value) -> Result<Self> {
        Ok(v)
    }
}
impl Read for i64 {
    fn read(v: Value) -> Result<Self> {
        match v {
            Value::Integer(n) => Ok(n),
            _ => Err(Error::InvalidQuery),
        }
    }
}
impl Read for f64 {
    fn read(v: Value) -> Result<Self> {
        match v {
            Value::Integer(n) => Ok(n as f64),
            Value::Real(n) => Ok(n),
            _ => Err(Error::InvalidQuery),
        }
    }
}
impl Read for bool {
    fn read(v: Value) -> Result<Self> {
        Ok(i64::read(v)? != 0)
    }
}
impl Read for String {
    fn read(v: Value) -> Result<Self> {
        match v {
            Value::Text(s) => Ok(s),
            _ => Err(Error::InvalidQuery),
        }
    }
}
impl Read for Vec<u8> {
    fn read(v: Value) -> Result<Self> {
        match v {
            Value::Blob(b) => Ok(b),
            _ => Err(Error::InvalidQuery),
        }
    }
}
impl<T: Read> Read for Option<T> {
    fn read(v: Value) -> Result<Self> {
        if matches!(v, Value::Null) {
            Ok(None)
        } else {
            T::read(v).map(Some)
        }
    }
}
pub trait Params {
    fn values(self) -> Vec<Value>;
}
impl Params for [(); 0] {
    fn values(self) -> Vec<Value> {
        vec![]
    }
}
impl Params for Vec<Value> {
    fn values(self) -> Vec<Value> {
        self
    }
}
macro_rules! parameters {
    ($($n:literal),*)=>{$(impl<T:Into<Value>> Params for [T;$n]{fn values(self)->Vec<Value>{self.into_iter().map(Into::into).collect()}})*}
}
parameters!(1, 2, 3, 4, 5, 6, 7, 8, 9, 10);
#[macro_export]
macro_rules! params{($($v:expr),* $(,)?)=>{vec![$($crate::Value::from(&$v)),*]}}
pub trait OptionalExtension<T> {
    fn optional(self) -> Result<Option<T>>;
}
impl<T> OptionalExtension<T> for Result<T> {
    fn optional(self) -> Result<Option<T>> {
        match self {
            Err(Error::NoRow) => Ok(None),
            v => v.map(Some),
        }
    }
}

fn allowed(cmd: &Cmd) -> bool {
    let stmt = match cmd {
        Cmd::Stmt(s) | Cmd::Explain(s) | Cmd::ExplainQueryPlan(s) => s,
    };
    matches!(
        stmt,
        Stmt::Select(_)
            | Stmt::Begin { .. }
            | Stmt::Commit { .. }
            | Stmt::Rollback { .. }
            | Stmt::Savepoint { .. }
            | Stmt::Release { .. }
            | Stmt::CreateTable { .. }
            | Stmt::CreateIndex { .. }
            | Stmt::AlterTable(_)
            | Stmt::DropTable { .. }
            | Stmt::DropIndex { .. }
            | Stmt::CreateView { .. }
            | Stmt::DropView { .. }
            | Stmt::CreateTrigger { .. }
            | Stmt::DropTrigger { .. }
            | Stmt::Insert { .. }
            | Stmt::Delete { .. }
            | Stmt::Update(_)
            | Stmt::Reindex { .. }
            | Stmt::Analyze { .. }
    )
}
pub struct Connection {
    handle: Option<pager::Handle>,
    readonly: bool,
    limit: usize,
}
impl Connection {
    pub fn new(reader: Arc<dyn AssetReader>, readonly: bool, limit: usize) -> Result<Self> {
        let size = reader.len().map_err(|_| Error::InvalidQuery)?;
        let mut header = [0u8; 16];
        let mut n = 0;
        while n < header.len() && n < (size as usize) {
            let read = reader
                .read_at(n as u64, &mut header[n..])
                .map_err(|_| Error::InvalidQuery)?;
            if read == 0 || read > header.len() - n {
                break;
            }
            n += read;
        }
        let handle = if size != 0 && header != *b"SQLite format 3\0" {
            None
        } else {
            Some(pager::open(reader, readonly, limit as u64)?)
        };
        Ok(Self {
            handle,
            readonly,
            limit,
        })
    }
    pub fn image(bytes: &[u8], readonly: bool, limit: usize) -> Result<Self> {
        if bytes.len() > limit {
            return Err(Error::InvalidQuery);
        }
        Self::new(Arc::new(MemoryAssetReader(bytes.into())), readonly, limit)
    }
    pub fn open_in_memory() -> Result<Self> {
        Self::image(&[], false, 64 << 20)
    }
    fn handle(&self) -> Result<&pager::Handle> {
        self.handle.as_ref().ok_or(Error::NotDatabase)
    }
    /// Limit application-visible blobs separately from the page overlay.
    pub fn limit_values(&mut self, bytes: usize) {
        self.limit = self.limit.min(bytes);
    }
    pub fn limit_pages(&self, count: u32) -> Result<()> {
        if !self.readonly && self.handle.is_some() {
            let count = count.min(self.handle()?.page_cap);
            if count == 0 {
                return Err(Error::InvalidQuery);
            }
            self.handle()?
                .db
                .execute(&format!("PRAGMA max_page_count={count}"))?;
        }
        Ok(())
    }
    pub fn prepare(&self, sql: &str) -> Result<Statement> {
        let h = self.handle()?;
        if sql.len() > 1 << 20 {
            return Err(Error::InvalidQuery);
        }
        let mut parser = Parser::new(sql.as_bytes());
        let cmd = parser
            .next_cmd()
            .map_err(|_| Error::InvalidQuery)?
            .ok_or(Error::InvalidQuery)?;
        if !allowed(&cmd)
            || parser
                .next_cmd()
                .map_err(|_| Error::InvalidQuery)?
                .is_some()
        {
            return Err(Error::InvalidQuery);
        }
        // Sorts and compound SELECTs may write transient b-trees. Those are
        // private scratch space, not writes to the asset.
        let readonly = matches!(
            cmd,
            Cmd::Explain(_)
                | Cmd::ExplainQueryPlan(_)
                | Cmd::Stmt(
                    Stmt::Select(_)
                        | Stmt::Begin { .. }
                        | Stmt::Commit { .. }
                        | Stmt::Rollback { .. }
                        | Stmt::Savepoint { .. }
                        | Stmt::Release { .. }
                )
        );
        if self.readonly && !readonly {
            return Err(Error::ReadOnly);
        }
        let s = h.db.prepare(sql)?;
        if s.parameters_count() > 32766 || s.num_columns() > 2048 {
            return Err(Error::InvalidQuery);
        }
        let names = (0..s.num_columns())
            .map(|n| s.get_column_name(n).into_owned())
            .collect();
        let params = (1..=s.parameters_count())
            .map(|i| s.parameters().name(NonZeroUsize::new(i).unwrap()))
            .collect();
        Ok(Statement {
            readonly,
            s,
            names,
            params,
            limit: self.limit,
        })
    }
    pub fn is_autocommit(&self) -> bool {
        self.handle.as_ref().is_none_or(|h| h.db.get_auto_commit())
    }
    pub fn last_insert_rowid(&self) -> i64 {
        self.handle.as_ref().map_or(0, |h| h.db.last_insert_rowid())
    }
    pub fn snapshot(&self) -> Result<Vec<u8>> {
        Ok(self.handle()?.snapshot()?)
    }
    pub fn progress_handler<F: FnMut() -> bool + Send + 'static>(
        &self,
        n: i32,
        callback: Option<F>,
    ) -> Result<()> {
        let cb = callback.map(|f| {
            let f = Mutex::new(f);
            Box::new(move || f.lock().map_or(true, |mut guard| guard()))
                as Box<dyn Fn() -> bool + Send + Sync>
        });
        self.handle()?.db.set_progress_handler(n.max(0) as u64, cb);
        Ok(())
    }
    pub fn execute_batch(&self, sql: &str) -> Result<()> {
        if sql.len() > 1 << 20 {
            return Err(Error::InvalidQuery);
        }
        let mut parser = Parser::new(sql.as_bytes());
        while let Some(cmd) = parser.next_cmd().map_err(|_| Error::InvalidQuery)? {
            if !allowed(&cmd) {
                return Err(Error::InvalidQuery);
            }
        }
        self.handle()?.db.execute(sql)?;
        Ok(())
    }
    pub fn execute(&self, sql: &str, args: impl Params) -> Result<usize> {
        let mut s = self.prepare(sql)?;
        let mut q = s.query(args)?;
        while q.next()?.is_some() {}
        Ok(self.handle()?.db.changes() as usize)
    }
    pub fn query_row<T>(
        &self,
        sql: &str,
        args: impl Params,
        f: impl FnOnce(&Row) -> Result<T>,
    ) -> Result<T> {
        let mut stmt = self.prepare(sql)?;
        let mut q = stmt.query(args)?;
        f(q.next()?.ok_or(Error::NoRow)?)
    }
}
pub struct Statement {
    readonly: bool,
    s: coredb::Statement,
    names: Vec<String>,
    params: Vec<Option<String>>,
    limit: usize,
}
impl std::fmt::Debug for Statement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Statement")
    }
}
impl Statement {
    pub fn column_names(&self) -> impl Iterator<Item = &str> {
        self.names.iter().map(String::as_str)
    }
    pub fn column_count(&self) -> usize {
        self.names.len()
    }
    pub fn parameter_count(&self) -> usize {
        self.params.len()
    }
    pub fn parameter_name(&self, i: usize) -> Option<&str> {
        self.params.get(i.checked_sub(1)?)?.as_deref()
    }
    pub fn readonly(&self) -> bool {
        self.readonly
    }
    pub fn raw_bind_parameter(&mut self, i: usize, value: &Value) -> Result<()> {
        if i > self.parameter_count()
            || match value {
                Value::Text(v) => v.len() > self.limit,
                Value::Blob(v) => v.len() > self.limit,
                _ => false,
            }
        {
            return Err(Error::InvalidQuery);
        }
        let i = NonZeroUsize::new(i).ok_or(Error::InvalidQuery)?;
        self.s.bind_at(i, value.encode()?);
        Ok(())
    }
    pub fn clear_bindings(&mut self) {
        self.s.clear_bindings()
    }
    pub fn raw_query(&mut self) -> Rows<'_> {
        Rows {
            stmt: self,
            row: Row(vec![]),
        }
    }
    pub fn query(&mut self, args: impl Params) -> Result<Rows<'_>> {
        let values = args.values();
        if self.params.len() != values.len() {
            return Err(Error::InvalidQuery);
        }
        for (i, v) in values.iter().enumerate() {
            self.raw_bind_parameter(i + 1, v)?
        }
        Ok(self.raw_query())
    }
    pub fn query_map<T>(
        &mut self,
        args: impl Params,
        mut f: impl FnMut(&Row) -> Result<T>,
    ) -> Result<impl Iterator<Item = Result<T>>> {
        let mut q = self.query(args)?;
        Ok(std::iter::from_fn(move || {
            q.next().transpose().map(|r| r.and_then(&mut f))
        }))
    }
}
pub struct Row(Vec<Value>);
impl Row {
    pub fn get<I: TryInto<usize>, T: Read>(&self, i: I) -> Result<T> {
        T::read(
            self.0
                .get(i.try_into().map_err(|_| Error::InvalidQuery)?)
                .ok_or(Error::InvalidQuery)?
                .clone(),
        )
    }
}
pub struct Rows<'a> {
    stmt: &'a mut Statement,
    row: Row,
}
impl Rows<'_> {
    pub fn next(&mut self) -> Result<Option<&Row>> {
        let Some(row) = self.stmt.s.run_one_step_blocking(|| Ok(()), || Ok(()))? else {
            return Ok(None);
        };
        self.row.0.clear();
        for value in row.get_values() {
            self.row.0.push(Value::decode(value, self.stmt.limit)?)
        }
        Ok(Some(&self.row))
    }
}
impl Drop for Rows<'_> {
    fn drop(&mut self) {
        let _ = self.stmt.s.reset();
    }
}
