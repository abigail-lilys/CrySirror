// SPDX-License-Identifier: MPL-2.0
//! SqliteThread (krkr2_extra_plugin a2b1f666, sqlite3/Main.cpp).
//! Move the connection exclusively to a bounded task. It never receives a VM
//! handle or callback. Commit updates only on the owner after the abort check.
use super::*;
use crysirror_tasks::{Task, TaskPool};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
type Rows = Vec<Vec<Value>>;
struct Job {
    owner: H,
    path: Option<String>,
    phase: i64,
    update: bool,
    progress: Arc<AtomicUsize>,
    reported: usize,
    abort: Arc<AtomicBool>,
    task: Task<(Db, sqlite::Result<Rows>)>,
}
#[derive(Default)]
pub(crate) struct Workers {
    active: BTreeMap<usize, Job>,
    pool: Option<TaskPool>,
}
impl Workers {
    pub(super) fn busy(&self, h: H) -> bool {
        self.active.values().any(|j| j.owner == h)
    }
    pub(super) fn paths(&self) -> impl Iterator<Item = &String> {
        self.active.values().filter_map(|j| j.path.as_ref())
    }
    pub(super) fn len(&self) -> usize {
        self.active.len()
    }
    pub(crate) fn roots(&self, out: &mut Vec<H>) {
        for (&id, j) in &self.active {
            out.extend([H(id), j.owner]);
        }
    }
    pub(super) fn invalidate(&mut self, id: usize) {
        for (&key, j) in &self.active {
            if key == id || j.owner.0 == id {
                j.abort.store(true, Ordering::Release)
            }
        }
    }
}
fn cost(v: &Value) -> usize {
    std::mem::size_of::<Value>()
        + match v {
            Value::Text(s) => s.len(),
            Value::Blob(b) => b.len(),
            _ => 0,
        }
}
fn execute(
    c: &mut Connection,
    sql: &str,
    params: Rows,
    update: bool,
    progress: &AtomicUsize,
    abort: Arc<AtomicBool>,
    cancel: crysirror_tasks::Cancellation,
) -> sqlite::Result<Rows> {
    let mut ticks = 0;
    let stopped = abort.clone();
    c.progress_handler(
        1000,
        Some(move || {
            ticks += 1;
            ticks > 10000 || stopped.load(Ordering::Acquire) || cancel.is_cancelled()
        }),
    )?;
    if update {
        c.execute_batch("BEGIN")?
    }
    let mut stmt = c.prepare(sql)?;
    if stmt.readonly() == update {
        return Err(sqlite::Error::InvalidQuery);
    }
    let mut out = vec![];
    let mut budget = LIMIT;
    let cols = stmt.column_count();
    for (n, row) in params.iter().enumerate() {
        if abort.load(Ordering::Acquire) {
            break;
        }
        stmt.clear_bindings();
        for (i, v) in row.iter().enumerate() {
            stmt.raw_bind_parameter(i + 1, v)?;
        }
        let mut cursor = stmt.raw_query();
        while let Some(row) = cursor.next()? {
            if update {
                continue;
            }
            let mut line = Vec::with_capacity(cols);
            for i in 0..cols {
                let v: Value = row.get(i)?;
                budget = budget
                    .checked_sub(cost(&v))
                    .ok_or(sqlite::Error::InvalidQuery)?;
                line.push(v);
            }
            out.push(line);
            progress.store(out.len(), Ordering::Release);
        }
        if update {
            progress.store(n + 1, Ordering::Release);
        }
    }
    Ok(out)
}
fn launch(rt: &mut Rt, h: H, a: &[V], update: bool) -> Result<V> {
    if rt.host().sql.workers.active.contains_key(&h.0) {
        return Err(err("already running"));
    }
    let owner = rt
        .object_member(h, "__db")
        .object_handle()
        .ok_or_else(|| err("missing database"))?;
    if !db(rt, owner)?.conn.is_autocommit() {
        return Err(err("database in transaction"));
    }
    let args = if update {
        a.get(..1).ok_or_else(TjsError::bad_param_count)?
    } else {
        a
    };
    rt.set_object_member(h, "__state", V::Integer(0));
    rt.set_object_member(h, "__selectResult", V::Void);
    let mut stmt = match prepare(rt, owner, args)? {
        Ok(stmt) => stmt,
        Err(rc) => {
            rt.set_object_member(h, "__errorCode", V::Integer(rc));
            return Ok(V::Integer(0));
        }
    };
    let mut rows = vec![];
    if update {
        let input = a
            .get(1)
            .and_then(object_arg)
            .and_then(|o| rt.array_elements(o))
            .ok_or_else(|| err("expected update rows"))?;
        if input.len() > 65536 {
            return Err(err("SqliteThread row limit"));
        }
        let mut budget = LIMIT;
        for line in input {
            stmt.values.fill(Value::Null);
            if line.object_handle().is_none() || stmt.bind(rt, Some(line)) != 0 {
                rt.set_object_member(h, "__errorCode", V::Integer(25));
                return Ok(V::Integer(0));
            }
            for v in &stmt.values {
                budget = budget
                    .checked_sub(cost(v))
                    .ok_or_else(|| err("SqliteThread data limit"))?;
            }
            rows.push(stmt.values.clone());
        }
    } else {
        rows.push(stmt.values);
    }
    let state = &mut rt.host_mut().sql;
    if state.workers.pool.is_none() {
        state.workers.pool = Some(TaskPool::new("krkr-sql", 2, 8).map_err(err)?);
    }
    let permit = state
        .workers
        .pool
        .as_ref()
        .unwrap()
        .reserve()
        .map_err(err)?;
    let mut d = state
        .db
        .remove(&owner.0)
        .ok_or_else(|| err("database busy"))?;
    let path = d.path.clone();
    let progress = Arc::new(AtomicUsize::new(0));
    let abort = Arc::new(AtomicBool::new(false));
    let (count, stop) = (progress.clone(), abort.clone());
    let sql = stmt.sql;
    let task = permit
        .spawn(move |cancel| {
            let result = execute(&mut d.conn, &sql, rows, update, &count, stop, cancel);
            d.conn.progress_handler(0, None::<fn() -> bool>)?;
            Ok((d, result))
        })
        .map_err(err)?;
    state.workers.active.insert(
        h.0,
        Job {
            owner,
            path,
            phase: 0,
            update,
            progress,
            reported: 0,
            abort,
            task,
        },
    );
    rt.set_object_member(h, "__errorCode", V::Integer(0));
    Ok(V::Integer(1))
}
pub(super) fn install(rt: &mut Rt) {
    let class = rt.alloc_native_constructor(|rt: &mut Rt, t: Option<H>, a: Vec<V>| {
        let win = a
            .first()
            .and_then(object_arg)
            .filter(|o| rt.host().windows.contains_key(&o.0))
            .ok_or_else(|| err("use Window class Object"))?;
        let parent = a
            .get(1)
            .and_then(object_arg)
            .ok_or_else(|| err("use Sqlite class Object"))?;
        db(rt, parent)?;
        let h = owner(rt, t, "SqliteThread");
        rt.set_object_member(h, "__db", V::Object(parent));
        rt.set_object_member(h, "__window", V::Object(win));
        rt.set_object_member(h, "progressUpdateCount", V::Integer(100));
        for name in ["state", "errorCode", "selectResult"] {
            let key = format!("__{name}");
            rt.set_object_member(
                h,
                &key,
                if name == "selectResult" {
                    V::Void
                } else {
                    V::Integer(0)
                },
            );
            rt.register_object_native_property(
                h,
                name,
                move |rt, t| Ok(rt.object_member(this_of(rt, t, name)?, &key)),
                crate::natives::read_only,
            );
        }
        for name in ["select", "update", "abort"] {
            rt.register_object_native(h, name, move |rt: &mut Rt, t, a: Vec<V>| {
                let h = this_of(rt, t, name)?;
                if name == "abort" {
                    if let Some(job) = rt.host().sql.workers.active.get(&h.0) {
                        job.abort.store(true, Ordering::Release)
                    }
                    rt.set_object_member(h, "__selectResult", V::Void);
                    return Ok(V::Void);
                }
                launch(rt, h, &a, name == "update")
            });
        }
        Ok(V::Object(h))
    });
    for (n, name) in ["INIT", "WORKING", "DONE"].into_iter().enumerate() {
        rt.set_object_member(class, name, V::Integer(n as i64));
    }
    rt.add_object_class_info(class, "SqliteThread");
    rt.set_global_member("SqliteThread", V::Object(class));
}
fn event(rt: &mut Rt, h: H, name: &str, n: i64) -> anyhow::Result<()> {
    if rt.object_valid(h) && crate::natives::has_member(rt, h, name) {
        rt.call_object_method(h, name, vec![V::Integer(n)])?;
    }
    Ok(())
}
pub(crate) fn poll(rt: &mut Rt) -> anyhow::Result<()> {
    let ids: Vec<_> = rt.host().sql.workers.active.keys().copied().collect();
    for id in ids {
        let h = H(id);
        let valid = rt.object_valid(h);
        let step = if valid {
            rt.object_member(h, "progressUpdateCount")
                .to_integer()?
                .max(0) as usize
        } else {
            0
        };
        let job = rt.host_mut().sql.workers.active.get_mut(&id).unwrap();
        if job.phase < 2 {
            let phase = job.phase;
            job.phase += 1;
            if valid {
                rt.set_object_member(h, "__state", V::Integer(phase));
                event(rt, h, "onStateChange", phase)?;
            }
            continue;
        }
        let count = job.progress.load(Ordering::Acquire);
        if step != 0
            && job.reported.saturating_add(step) <= count
            && !job.abort.load(Ordering::Acquire)
        {
            let first = job.reported + step;
            let last = first + ((count - first) / step).min(63) * step;
            job.reported = last;
            for n in (first..=last).step_by(step) {
                event(rt, h, "onProgress", n as i64)?;
            }
            continue;
        }
        let Some((mut d, result)) = job.task.try_take()? else {
            continue;
        };
        let job = rt.host_mut().sql.workers.active.remove(&id).unwrap();
        let mut rc = if job.abort.load(Ordering::Acquire) {
            4
        } else {
            result.as_ref().err().map_or(101, code)
        };
        if job.update && !d.conn.is_autocommit() {
            if rc == 101 {
                if let Err(e) = d.conn.execute_batch("COMMIT") {
                    rc = code(&e);
                }
            }
            if rc != 101 && !d.conn.is_autocommit() {
                d.conn.execute_batch("ROLLBACK")?;
            }
        }
        if job.update
            && rc == 101
            && let Some(path) = &d.path
        {
            let image = d.conn.snapshot()?;
            anyhow::ensure!(
                image.len() <= SAVE_LIMIT && rt.host().writes.len() < 64,
                "SqliteThread write budget"
            );
            let write = rt.host().storage()?.begin_write(path, Arc::from(&*image))?;
            rt.host_mut().writes.push_back(write);
        }
        d.code = if rc == 101 { 0 } else { rc };
        d.message = result.as_ref().err().map_or_else(
            || {
                if rc == 4 {
                    "aborted".into()
                } else {
                    "not an error".into()
                }
            },
            ToString::to_string,
        );
        if rt.object_valid(job.owner) {
            rt.host_mut().sql.db.insert(job.owner.0, d);
        }
        if !valid {
            continue;
        }
        if rc == 101 {
            if !job.update {
                let mut rows = vec![];
                for line in result.unwrap() {
                    rows.push(V::Object(
                        rt.alloc_array_object(line.into_iter().map(native).collect()),
                    ));
                }
                let rows = rt.alloc_array_object(rows);
                rt.set_object_member(h, "__selectResult", V::Object(rows));
            }
            event(
                rt,
                h,
                "onProgress",
                job.progress.load(Ordering::Acquire) as i64,
            )?;
        }
        if rt.object_valid(h) {
            rt.set_object_member(h, "__errorCode", V::Integer(rc));
            rt.set_object_member(h, "__state", V::Integer(2));
            event(rt, h, "onStateChange", 2)?;
        }
    }
    Ok(())
}
