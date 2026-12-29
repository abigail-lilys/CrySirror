// SPDX-License-Identifier: MPL-2.0
//! Tasks of compiled projects: `TASK[]`, `TASKINFO[]`, `TASKEND[]`
//! (manual `control/task*.html`, `basic/task.html`; 0.5xx adds
//! `TASK[TINT…]` parameters read as `@_TINT(n)`, `TASK[RESTART]`, and
//! `TASKINFO[FILENO LINE0 FILE0 FILENO0 TEXTLINE NEXTVOICE]`). A task runs
//! until it waits; `E=0` parks it without ending it.
use super::{Fiber, Runtime, TaskId, syn};
use anyhow::{Context, Result, bail, ensure};

/// Tasks besides SYSTEM.
const TASK_BUDGET: usize = 256;

impl Runtime {
    fn compiled_task_id(&self, a: &syn::Args) -> Result<Option<TaskId>> {
        let Some(raw) = a.get("ID") else { return Ok(self.current_id.clone()) };
        let id = self.cg_text(raw)?.to_ascii_uppercase();
        ensure!(!id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control), "invalid YU-RIS task ID {id:?}");
        Ok((id != "SYSTEM").then_some(TaskId::Name(id)))
    }

    fn task_exists(&self, id: &Option<TaskId>) -> bool {
        id.is_none() || id == &self.current_id || id.as_ref().is_some_and(|id| self.tasks.contains_key(id))
    }

    pub(super) fn compiled_task(&mut self, raw: &str) -> Result<()> {
        let a = syn::args(raw)?;
        let id = self.compiled_task_id(&a)?;
        if let Some(var) = a.get("SCRIPTPOS") {
            // Restore a script position saved by TASKINFO[SCRIPTPOS].
            let name = Self::string_name(var)?;
            let super::ScriptString::Position(pos) = self.read_string(&name)? else {
                bail!("TASK SCRIPTPOS needs saved position data");
            };
            let pos = pos.clone();
            let target = self.task_mut(&id)?;
            target.pc = pos.pc;
            target.repeats = pos.repeats;
            target.calls = pos.calls;
            target.click = false;
            target.text_tail = None;
            target.wait_us = None;
            target.wait_cursor_us = None;
            return Ok(());
        }
        let mut tints = [0i64; 16];
        let mut tflts = [0f64; 16];
        let mut tstrs: [String; 16] = Default::default();
        let mut given = false;
        for (k, v) in &a {
            for (prefix, kind) in [("TINT", 0), ("TFLT", 1), ("TSTR", 2)] {
                let Some(n) = k.strip_prefix(prefix) else { continue };
                let slot = if n.is_empty() { 1 } else { n.parse::<usize>()? };
                ensure!((1..=16).contains(&slot), "TASK {k}");
                match kind {
                    0 => tints[slot - 1] = self.value(v)?.int(),
                    1 => tflts[slot - 1] = self.value(v)?.f64(),
                    _ => tstrs[slot - 1] = self.string_expr(v)?,
                }
                given = true;
            }
        }
        let task_a = a.get("A").map(|v| self.value(v).map(|v| v.int())).transpose()?;
        // `TASK[RESTART=1]` (`0x44ff2c`) asks the scheduler for another pass
        // in this frame; its Z is the pass bound, not a priority change.
        if a.get("RESTART").map(|v| self.value(v).map(|v| v.int() != 0)).transpose()?.unwrap_or(false) && !a.contains_key("#") {
            self.current.yield_now = true;
            return Ok(());
        }
        let enable = a.get("E").map(|v| self.value(v).map(|v| v.int() != 0)).transpose()?;
        let priority = a.get("Z").map(|v| self.value(v).map(|v| v.int())).transpose()?;
        let restart = a.get("RESTART").map(|v| self.value(v).map(|v| v.int() != 0)).transpose()?.unwrap_or(false);
        let label = a.get("#").map(|v| self.label_target(v)).transpose()?;
        let start = match &label {
            Some(l) => Some(*self.program.as_ref().unwrap().labels.get(l).with_context(|| format!("missing YU-RIS task label {l}"))?),
            None => None,
        };
        let exists = self.task_exists(&id);
        if let Some(pc) = start.filter(|_| !exists || restart) {
            let tid = id.clone().context("cannot create the YU-RIS SYSTEM task")?;
            ensure!(self.current_id.as_ref() != Some(&tid), "TASK cannot restart its own task");
            ensure!(self.tasks.len() < TASK_BUDGET || self.tasks.contains_key(&tid), "YU-RIS task budget");
            let mut fiber = Fiber { pc, priority: priority.unwrap_or(1) as i32, ..Default::default() };
            fiber.tints = tints;
            fiber.tflts = tflts;
            fiber.tstrs = tstrs;
            fiber.task_a = task_a.unwrap_or(0);
            fiber.disabled = enable == Some(false);
            self.tasks.insert(tid, fiber);
            return Ok(());
        }
        if !exists {
            // Changing a task that does not exist is ignored by release builds.
            return Ok(());
        }
        // 0.220 (0x403ee0) visits each priority once per engine frame.
        // A reader resuming a higher-Z producer has already passed its
        // turn. Two host polls may map to that same frame. Waking it on
        // the second poll would clear the first line before the next read.
        let reader_z = if self.current_id.is_some() { self.current.priority } else { 100 };
        let next_frame = (enable == Some(true) && matches!(self.release(), 220 | 225 | 238))
            .then(|| self.frame_deadline(1));
        let fiber = self.task_mut(&id)?;
        if let Some(e) = enable {
            if fiber.disabled && fiber.priority > reader_z && let Some(at) = next_frame {
                fiber.wait_us = Some(fiber.wait_us.unwrap_or(0).max(at));
            }
            fiber.disabled = !e;
        }
        if let Some(z) = priority {
            fiber.priority = z as i32;
        }
        if given {
            fiber.tints = tints;
            fiber.tflts = tflts;
            fiber.tstrs = tstrs;
        }
        if let Some(v) = task_a {
            fiber.task_a = v;
        }
        Ok(())
    }

    pub(super) fn compiled_task_info(&mut self, raw: &str) -> Result<()> {
        let a = syn::args(raw)?;
        let out = a.get("LET").context("TASKINFO needs LET")?.clone();
        let id = self.compiled_task_id(&a)?;
        if a.contains_key("SCRIPTPOS") {
            let task = self.task(&id)?;
            let position = super::ScriptPosition { pc: task.pc, repeats: task.repeats.clone(), calls: task.calls.clone() };
            return self.put_string_value(&out, super::ScriptString::Position(position), false, false);
        }
        let mut query = None;
        for (k, v) in &a {
            if !matches!(k.as_str(), "ID" | "LET") && self.value(v)?.int() != 0 {
                query = Some(k.clone());
            }
        }
        let query = query.context("TASKINFO without a query")?;
        if query == "EXIST" {
            return self.store_number(&out, syn::Value::Int(i64::from(self.task_exists(&id))));
        }
        if !self.task_exists(&id) {
            return self.store_number(&out, syn::Value::Int(0));
        }
        let f = self.task(&id)?;
        let (file, line, calls, repeats, disabled, priority) = (f.last.clone(), f.line, f.calls.len(), f.repeats.len(), f.disabled, f.priority);
        // FILE0/LINE0 address the outermost GOSUB caller.
        let outer = f.calls.first().map(|c| c.return_pc);
        let outer_line = outer.and_then(|pc| self.program.as_ref()?.code.get(pc.saturating_sub(1)).map(|l| (l.path.clone(), l.number)));
        match query.as_str() {
            "FILE" => return self.store_string(&out, file, false, false),
            "FILE0" => return self.store_string(&out, outer_line.map(|l| l.0).unwrap_or(file), false, false),
            _ => {}
        }
        let index = |path: &str| -> i64 {
            self.program.as_ref().and_then(|p| p.files.iter().position(|f| f == path)).map_or(-1, |i| i as i64)
        };
        let value = match query.as_str() {
            "E" => i64::from(!disabled),
            "A" => self.task(&id)?.task_a,
            // No handling in the 0.555 dispatcher: LET is left untouched.
            "GOLABEL" | "GOSUBLABEL" | "TEXTPOS" => return Ok(()),
            "Z" => i64::from(priority),
            "LINE" => line as i64,
            "LINE0" => outer_line.as_ref().map_or(line, |l| l.1) as i64,
            "FILENO" => index(&file),
            "FILENO0" => outer_line.as_ref().map_or_else(|| index(&file), |l| index(&l.0)),
            "GOSUBNEST" => calls as i64,
            "LOOPNEST" => repeats as i64,
            "IFNEST" => 0,
            // Scenario state of the 0.5xx text engine, kept by ERIS itself.
            "TEXTLINE" | "NEXTVOICE" => 0,
            other => bail!("unsupported TASKINFO query {other}"),
        };
        self.store_number(&out, syn::Value::Int(value))
    }

    pub(super) fn compiled_task_end(&mut self, raw: &str) -> Result<()> {
        let a = syn::args(raw)?;
        let id = self.compiled_task_id(&a)?;
        match &id {
            None => bail!("TASKEND of the SYSTEM task"),
            Some(_) if id == self.current_id => self.current.done = true,
            Some(id) => {
                self.tasks.remove(id);
            }
        }
        Ok(())
    }
}
