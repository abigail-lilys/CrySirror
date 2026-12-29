// SPDX-License-Identifier: MPL-2.0
//! Sqlite and SqliteStatement, krkr2_extra_plugin a2b1f666/sqlite3/Main.cpp.
//! One connection per native owner. Files page in through
//! TJS storage and committed images leave through the engine write queue.
use crate::natives::{Rt, object_arg, this_of};
use crysirror_io::sqlite_image::{Limits, MISUSE, Unopened};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle as H, Variant as V},
};
use crysirror_sqlite_vfs::{self as sqlite,Connection,Value};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
};

pub(crate) mod worker;
const LIMIT: usize = 16 << 20;
// Query batches are independent of file size. Only writable files must
// fit the host's contiguous atomic-write payload.
const SAVE_LIMIT: usize = 256 << 20;
const LIMITS: Limits = Limits {
    max_bytes: SAVE_LIMIT,
    max_pages: (SAVE_LIMIT / 4096) as u32,
};
#[derive(Default)]
pub(crate) struct State {
    db: BTreeMap<usize, Db>,
    statements: BTreeMap<usize, Statement>,
    pub(crate) workers: worker::Workers,
}
impl State {
    pub fn invalidate(&mut self, id: usize) {
        self.workers.invalidate(id);
        self.db.remove(&id);
        self.statements.remove(&id);
    }
}
struct Db {
    conn: Connection,
    path: Option<String>,
    code: i64,
    message: String,
    dirty: bool,
    /// A read-only open whose storage file was missing or unreadable
    /// (sqlite3_xp3_vfs `xp3Open` returned `SQLITE_CANTOPEN`). The handle
    /// stays usable; every statement reports `SQLITE_MISUSE` and the
    /// connection keeps the open error, as `sqlite3_prepare16_v2` leaves it.
    unopened: bool,
}
#[derive(Default)]
struct Statement {
    sql: String,
    params: Vec<Option<String>>,
    values: Vec<Value>,
    next: usize,
    columns: Vec<String>,
    rows: Option<VecDeque<Vec<V>>>,
    current: Vec<V>,
}
fn err(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(e.to_string())
}
fn code(e: &sqlite::Error) -> i64 { e.code() }
fn connection(rt: &mut Rt, name: &str, ro: bool) -> Result<Connection> {
    let reader = if crate::media::exists(rt, name).is_some() {
        None
    } else {
        rt.host().storage()?.database_reader(name).map_err(err)?
    };
    let reader = match reader {
        Some(reader) => reader,
        None => Arc::new(crysirror_core::service::MemoryAssetReader(
            rt.read_storage_binary(name, "")?.into(),
        )),
    };
    let limits = Limits {
        max_pages: if ro {
            u32::MAX - 1
        } else {
            (SAVE_LIMIT / 512) as u32
        },
        ..LIMITS
    };
    crysirror_io::sqlite_image::paged(reader, ro, limits).map_err(err)
}
fn val(v: &V) -> Value {
    match v {
        V::Integer(i) => Value::Integer(*i),
        V::Real(x) => Value::Real(*x),
        V::String(s) => Value::Text(s.clone()),
        V::Octet(b) => Value::Blob(b.clone()),
        _ => Value::Null,
    }
}
fn native(v: Value) -> V {
    match v {
        Value::Null => V::Void,
        Value::Integer(i) => V::Integer(i),
        Value::Real(x) => V::Real(x),
        Value::Text(s) => V::String(s),
        Value::Blob(b) => V::Octet(b),
    }
}
impl Statement {
    fn prepare(c: &Connection, sql: String) -> sqlite::Result<Self> {
        let stmt = c.prepare(&sql)?;
        let columns = stmt.column_names().map(str::to_owned).collect();
        let n = stmt.parameter_count();
        let params = (1..=n)
            .map(|i| stmt.parameter_name(i).map(str::to_owned))
            .collect();
        Ok(Self {
            sql,
            columns,
            params,
            values: vec![Value::Null; n],
            ..Default::default()
        })
    }
    fn bind_at(&mut self, v: &V, key: Option<&V>) -> i64 {
        let index = match key {
            Some(V::String(s)) => self.params.iter().position(|n| n.as_ref() == Some(s)),
            Some(V::Integer(i)) => usize::try_from(*i).ok(),
            Some(V::Real(f)) if *f >= 0. => Some(*f as usize),
            _ => Some(self.next),
        };
        let Some(i) = index.filter(|i| *i < self.values.len()) else {
            return 25;
        };
        self.values[i] = val(v);
        self.next = i + 1;
        0
    }
    fn bind(&mut self, rt: &Rt, arg: Option<&V>) -> i64 {
        let Some(h) = arg.and_then(object_arg) else {
            return 0;
        };
        if let Some(a) = rt.array_elements(h) {
            if a.len() > self.values.len() {
                return 25;
            }
            for (slot, v) in self.values.iter_mut().zip(a) {
                *slot = val(v);
            }
        } else {
            for (key, v) in rt.object_members(h) {
                if self.bind_at(&v, Some(&V::String(key))) != 0 {
                    return 25;
                }
            }
        }
        self.next = 0;
        0
    }
    fn reset(&mut self) {
        self.next = 0;
        self.current.clear();
        self.rows = None;
    }
    fn column(&self, v: &V) -> Option<usize> {
        match v {
            V::String(s) => self.columns.iter().position(|n| n.eq_ignore_ascii_case(s)),
            _ => usize::try_from(v.to_integer().ok()?)
                .ok()
                .filter(|i| *i < self.columns.len()),
        }
    }
}
// Collect only the rows requested by the caller. No sqlite borrow crosses a
// callback or a suspend point. A statement cursor holds a bounded snapshot.
fn query(
    db: &mut Db,
    s: &Statement,
    cap: usize,
    can_write: bool,
) -> sqlite::Result<VecDeque<Vec<V>>> {
    let mut ticks = 0;
    db.conn.progress_handler(
        1000,
        Some(move || {
            ticks += 1;
            ticks > 5000
        }),
    )?;
    let mut stmt = db.conn.prepare(&s.sql)?;
    let write = !stmt.readonly();
    if db.path.is_some() && !can_write && (write || db.dirty) {
        return Err(sqlite::Error::InvalidQuery);
    }
    for (i, v) in s.values.iter().enumerate() {
        stmt.raw_bind_parameter(i + 1, v)?;
    }
    let cols = stmt.column_count();
    let mut cursor = stmt.raw_query();
    let mut rows = VecDeque::new();
    let mut cost = 0;
    while let Some(row) = cursor.next()? {
        if cap == 0 {
            continue;
        }
        let mut values = Vec::with_capacity(cols);
        for i in 0..cols {
            let v: Value = row.get(i)?;
            cost += std::mem::size_of::<V>()
                + match &v {
                    Value::Blob(b) => b.len(),
                    Value::Text(t) => t.len(),
                    _ => 0,
                };
            if cost > LIMIT {
                return Err(sqlite::Error::InvalidQuery);
            }
            values.push(native(v));
        }
        rows.push_back(values);
        if rows.len() == cap {
            break;
        }
    }
    db.dirty |= write;
    Ok(rows)
}
fn db(rt: &mut Rt, h: H) -> Result<&mut Db> {
    if rt.host().sql.workers.busy(h) {
        return Err(err("database busy"));
    }
    rt.host_mut()
        .sql
        .db
        .get_mut(&h.0)
        .ok_or_else(|| err("use Sqlite class Object"))
}
fn run(
    rt: &mut Rt,
    h: H,
    s: &Statement,
    cap: usize,
) -> Result<std::result::Result<VecDeque<Vec<V>>, i64>> {
    let can_write = rt.host().can_suspend && rt.host().writes.len() < 64;
    let d = db(rt, h)?;
    let rows = match query(d, s, cap, can_write) {
        Ok(r) => r,
        Err(e) => {
            d.code = code(&e);
            d.message = e.to_string();
            return Ok(Err(d.code));
        }
    };
    d.code = 0;
    d.message = "not an error".into();
    if let Some(path) = d.path.clone().filter(|_| d.dirty && d.conn.is_autocommit()) {
        let bytes: Arc<[u8]> = Arc::from(&*d.conn.snapshot().map_err(err)?);
        if bytes.len() > SAVE_LIMIT {
            return Err(err("Sqlite database size limit"));
        }
        let job = rt
            .host()
            .storage()?
            .begin_write(&path, bytes)
            .map_err(err)?;
        db(rt, h)?.dirty = false;
        rt.host_mut().writes.push_back(job);
        rt.request_suspend();
    }
    Ok(Ok(rows))
}
fn owner(rt: &mut Rt, t: Option<H>, name: &str) -> H {
    let h = t
        .map(|v| rt.bound_this(v).unwrap_or(v))
        .filter(|v| *v != rt.global_handle())
        .unwrap_or_else(|| rt.alloc_ordinary_object());
    rt.add_object_class_info(h, name);
    h
}
fn prepare(rt: &mut Rt, h: H, a: &[V]) -> Result<std::result::Result<Statement, i64>> {
    let sql = a
        .first()
        .ok_or_else(TjsError::bad_param_count)?
        .to_tjs_string()?;
    let d = db(rt, h)?;
    if d.unopened {
        return Ok(Err(MISUSE));
    }
    let mut s = match Statement::prepare(&d.conn, sql) {
        Ok(s) => s,
        Err(e) => {
            d.code = code(&e);
            d.message = e.to_string();
            return Ok(Err(d.code));
        }
    };
    let rc = s.bind(rt, a.get(1));
    if rc != 0 {
        let d = db(rt, h)?;
        d.code = rc;
        d.message = "bind parameter out of range".into();
        return Ok(Err(rc));
    }
    Ok(Ok(s))
}
fn construct(rt: &mut Rt, t: Option<H>, a: Vec<V>) -> Result<V> {
    let name = a
        .first()
        .ok_or_else(TjsError::bad_param_count)?
        .to_tjs_string()?;
    let ro = a.get(1).is_some_and(V::is_truthy);
    let memory = name.is_empty() || name == ":memory:";
    if rt.host().sql.db.len() + rt.host().sql.workers.len() >= 32 {
        return Err(err("Sqlite connection budget"));
    }
    let path = (!ro && !memory).then_some(name.clone());
    if let Some(p) = &path {
        let target = crate::storage::overlay_path(p)
            .map_err(err)?
            .ok_or_else(|| err("Sqlite requires a save path"))?;
        if rt.host().storage()?.asset_collision(p) {
            return Err(err("cannot overwrite a game asset"));
        }
        let state = &rt.host().sql;
        if state
            .db
            .values()
            .filter_map(|d| d.path.as_ref())
            .chain(state.workers.paths())
            .any(|other| {
                crate::storage::overlay_path(other).ok().flatten().as_ref() == Some(&target)
            })
        {
            return Err(err("database is already open for writing"));
        }
    }
    // krkr2 sqlite3/Main.cpp: a read-only database opens through the
    // storage layer (sqlite3_xp3_vfs, TVPCreateIStream with a placed-path
    // search, so archives and patches apply). A failed open does not throw.
    let mut unopened = None;
    let blank = || crysirror_io::sqlite_image::connection(None, ro, LIMITS).map_err(err);
    let conn = if memory {
        blank()?
    } else if ro {
        let found = crate::natives::storage_exists(rt, &name)?;
        match found.then(|| connection(rt, &name, true)) {
            Some(Ok(conn)) => conn,
            failure => {
                if let Some(Err(e)) = failure {
                    rt.host_mut()
                        .push_log(format!("Sqlite: cannot open {name}: {e}"));
                }
                unopened = Some(Unopened::default());
                blank()?
            }
        }
    } else if rt.host().storage()?.save_exists(&name) {
        connection(rt, &name, false)?
    } else {
        blank()?
    };
    let h = owner(rt, t, "Sqlite");
    rt.host_mut().sql.db.insert(
        h.0,
        Db {
            conn,
            path,
            code: unopened.as_ref().map_or(0, |u| u.code),
            message: unopened
                .as_ref()
                .map_or_else(|| "not an error".into(), |u| u.message.clone()),
            dirty: false,
            unopened: unopened.is_some(),
        },
    );
    for name in ["lastInsertRowId", "errorCode", "errorMessage"] {
        rt.register_object_native_property(
            h,
            name,
            move |rt, t| {
                let h = this_of(rt, t, name)?;
                let d = db(rt, h)?;
                Ok(match name {
                    "lastInsertRowId" => V::Integer(d.conn.last_insert_rowid()),
                    "errorCode" => V::Integer(d.code),
                    _ => V::String(d.message.clone()),
                })
            },
            move |_, _, _| Err(err(format!("{name} read-only"))),
        );
    }
    for name in ["exec", "execValue", "begin", "commit", "rollback"] {
        rt.register_object_native(h, name, move |rt: &mut Rt, t, mut a: Vec<V>| {
            let h = this_of(rt, t, name)?;
            if !name.starts_with("exec") {
                a = vec![V::String(name.into())];
            }
            let scalar = name == "execValue";
            let callback = a.get(2).filter(|v| v.object_handle().is_some()).cloned();
            let fail = if scalar { V::Void } else { V::Integer(0) };
            let Ok(s) = prepare(rt, h, &a)? else {
                return Ok(fail);
            };
            let cap = if scalar {
                1
            } else if callback.is_some() {
                usize::MAX
            } else {
                0
            };
            let Ok(rows) = run(rt, h, &s, cap)? else {
                return Ok(fail);
            };
            if scalar {
                return Ok(rows.into_iter().flatten().next().unwrap_or(V::Void));
            }
            if let Some(cb) = callback {
                for row in rows {
                    rt.call_function(cb.clone(), row)?;
                }
            }
            Ok(V::Integer(1))
        });
    }
    Ok(V::Object(h))
}
pub(crate) fn install(rt: &mut Rt) {
    let class = rt.alloc_native_constructor(construct);
    rt.add_object_class_info(class, "Sqlite");
    for (i,n) in "OK ERROR INTERNAL PERM ABORT BUSY LOCKED NOMEM READONLY INTERRUPT IOERR CORRUPT NOTFOUND FULL CANTOPEN PROTOCOL EMPTY SCHEMA TOOBIG CONSTRAINT MISMATCH MISUSE NOLFS AUTH FORMAT RANGE NOTADB".split_whitespace().enumerate(){
        rt.set_object_member(class,&format!("SQLITE_{n}"),V::Integer(i as i64));
    }
    rt.set_object_member(class, "SQLITE_ROW", V::Integer(100));
    rt.set_object_member(class, "SQLITE_DONE", V::Integer(101));
    rt.set_global_member("Sqlite", V::Object(class));
    let stmt = rt.alloc_native_constructor(construct_statement);
    rt.add_object_class_info(stmt, "SqliteStatement");
    for (i, n) in ["INTEGER", "FLOAT", "TEXT", "BLOB", "NULL"]
        .iter()
        .enumerate()
    {
        rt.set_object_member(stmt, &format!("SQLITE_{n}"), V::Integer(i as i64 + 1));
    }
    rt.set_global_member("SqliteStatement", V::Object(stmt));
    worker::install(rt);
}
fn statement(rt: &mut Rt, h: H) -> Result<&mut Statement> {
    rt.host_mut()
        .sql
        .statements
        .get_mut(&h.0)
        .ok_or_else(|| err("SqliteStatement is closed"))
}
fn construct_statement(rt: &mut Rt, t: Option<H>, a: Vec<V>) -> Result<V> {
    let parent = a
        .first()
        .and_then(object_arg)
        .ok_or_else(|| err("use Sqlite class Object"))?;
    db(rt, parent)?;
    let h = owner(rt, t, "SqliteStatement");
    rt.set_object_member(h, "__sqlite_owner", V::Object(parent));
    if a.len() > 1 {
        let s = prepare(rt, parent, &a[1..])?.map_err(|_| err("failed to open state"))?;
        rt.host_mut().sql.statements.insert(h.0, s);
    }
    rt.register_object_native(h, "missing", |rt: &mut Rt, t, a: Vec<V>| {
        let h = this_of(rt, t, "SqliteStatement.missing")?;
        let [write, key, slot, ..] = a.as_slice() else {
            return Err(TjsError::bad_param_count());
        };
        if write.is_truthy() {
            return Ok(V::Integer(0));
        }
        let Some(s) = rt.host().sql.statements.get(&h.0) else {
            return Ok(V::Integer(0));
        };
        let Some(i) = s.column(key) else {
            return Ok(V::Integer(0));
        };
        let v = s.current.get(i).cloned().unwrap_or(V::Void);
        // TJS supplies an anonymous value property as the out parameter.
        let tmp = rt.alloc_ordinary_object();
        rt.set_object_member(tmp, "value", slot.clone());
        rt.put_object_member(tmp, "value", v)?;
        Ok(V::Integer(1))
    });
    rt.set_object_call_missing(h, "missing");
    for name in ["sql", "columnCount", "count"] {
        rt.register_object_native_property(
            h,
            name,
            move |rt, t| {
                let h = this_of(rt, t, name)?;
                let s = statement(rt, h)?;
                Ok(match name {
                    "sql" => V::String(s.sql.clone()),
                    "count" => V::Integer(s.current.len() as i64),
                    _ => V::Integer(s.columns.len() as i64),
                })
            },
            move |_, _, _| Err(err(format!("{name} read-only"))),
        );
    }
    for name in [
        "open", "close", "bind", "bindAt", "reset", "exec", "step", "isNull", "get", "getType",
        "getName",
    ] {
        rt.register_object_native(h, name, move |rt: &mut Rt, t, a: Vec<V>| {
            let h = this_of(rt, t, name)?;
            let parent = rt
                .object_member(h, "__sqlite_owner")
                .object_handle()
                .ok_or_else(|| err("missing Sqlite owner"))?;
            match name {
                "close" => {
                    rt.host_mut().sql.statements.remove(&h.0);
                    Ok(V::Void)
                }
                "open" => {
                    rt.host_mut().sql.statements.remove(&h.0);
                    match prepare(rt, parent, &a)? {
                        Ok(s) => {
                            rt.host_mut().sql.statements.insert(h.0, s);
                            Ok(V::Integer(0))
                        }
                        Err(rc) => Ok(V::Integer(rc)),
                    }
                }
                "reset" => {
                    statement(rt, h)?.reset();
                    Ok(V::Integer(0))
                }
                "bindAt" => Ok(V::Integer(
                    statement(rt, h)?
                        .bind_at(a.first().ok_or_else(TjsError::bad_param_count)?, a.get(1)),
                )),
                "bind" => {
                    let mut s = rt
                        .host_mut()
                        .sql
                        .statements
                        .remove(&h.0)
                        .ok_or_else(|| err("SqliteStatement is closed"))?;
                    let rc = s.bind(rt, a.first());
                    rt.host_mut().sql.statements.insert(h.0, s);
                    Ok(V::Integer(rc))
                }
                "exec" | "step" => {
                    if statement(rt, h)?.rows.is_none() {
                        let mut s = rt.host_mut().sql.statements.remove(&h.0).unwrap();
                        let result = run(rt, parent, &s, usize::MAX);
                        if let Ok(Ok(_)) = &result {
                            s.current.clear();
                        }
                        rt.host_mut().sql.statements.insert(h.0, s);
                        match result? {
                            Err(rc) => return Ok(V::Integer(if name == "exec" { rc } else { 0 })),
                            Ok(rows) => statement(rt, h)?.rows = Some(rows),
                        }
                    }
                    let s = statement(rt, h)?;
                    let row = s.rows.as_mut().and_then(VecDeque::pop_front);
                    let rc = if let Some(v) = row {
                        s.current = v;
                        100
                    } else {
                        s.reset();
                        101
                    };
                    Ok(V::Integer(if name == "exec" {
                        rc
                    } else {
                        i64::from(rc == 100)
                    }))
                }
                _ => {
                    let s = statement(rt, h)?;
                    if name == "get" && a.is_empty() {
                        let row = s.current.clone();
                        return Ok(V::Object(rt.alloc_array_object(row)));
                    }
                    let i = s.column(a.first().ok_or_else(TjsError::bad_param_count)?);
                    let v = i.and_then(|i| s.current.get(i)).cloned().unwrap_or(V::Void);
                    Ok(match name {
                        "isNull" => V::Integer(i64::from(matches!(v, V::Void))),
                        "getName" => i.map_or(V::Void, |i| V::String(s.columns[i].clone())),
                        "getType" => V::Integer(match v {
                            V::Integer(_) => 1,
                            V::Real(_) => 2,
                            V::String(_) => 3,
                            V::Octet(_) => 4,
                            _ => 5,
                        }),
                        _ if matches!(v, V::Void) => a.get(1).cloned().unwrap_or(V::Void),
                        _ => v,
                    })
                }
            }
        });
    }
    Ok(V::Object(h))
}
