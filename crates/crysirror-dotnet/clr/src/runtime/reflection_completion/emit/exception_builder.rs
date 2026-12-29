//! ILGenerator exception clauses retain instruction indexes and real type
//! operands. The automatically emitted leave/endfilter/endfinally instructions
//! also contribute their actual encodings to ILOffset.
use super::*;

pub(super) const REGIONS: u32 = 0xf725_0020;
pub(super) const OPEN_REGIONS: u32 = 0xf725_0021;
const START: u32 = 0xf725_0022;
const TRY_END: u32 = 0xf725_0023;
const END: u32 = 0xf725_0024;
const STATE: u32 = 0xf725_0025;
const HANDLERS: u32 = 0xf725_0026;
const END_LABEL: u32 = 0xf725_0027;
const FINALLY_LABEL: u32 = 0xf725_0028;
const FILTER_START: u32 = 0xf725_0029;
const CATCH_TYPE: u32 = 0xf725_002a;

#[derive(Clone)]
pub(in crate::runtime::reflection_completion) struct Clause {
    pub(super) try_start: usize,
    pub(super) try_end: usize,
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) filter: Option<usize>,
    pub(super) catch_type: Option<TypeHandle>,
    /// ECMA clause bits: catch=0, filter=1, finally=2, fault=4.
    pub(super) kind: i32,
}

impl Runtime {
    pub(super) fn emit_define_label(&mut self, method: &Value) -> VmResult<Value> {
        let labels = self.emit_get(method, LABELS)?;
        let index = self.array_elements(&labels)?.len();
        if index > i32::MAX as usize {
            return Err(Error::ResourceLimit("emitted label count".into()).into());
        }
        self.emit_append(&labels, Value::I32(-1))?;
        Ok(self.emit_value_record(LABEL_TYPE, INDEX, index as i32))
    }

    pub(super) fn emit_mark_label(&mut self, method: &Value, label: &Value) -> VmResult<()> {
        let index = self.emit_record(label, LABEL_TYPE, INDEX)? as usize;
        let labels = self.emit_get(method, LABELS)?;
        let values = self.array_elements(&labels)?;
        if index >= values.len() || values[index].as_i32()? >= 0 {
            return Err(self.emit_error(
                "System.ArgumentException",
                "invalid or already marked label",
                None,
            ));
        }
        let position = self.array_elements(&self.emit_get(method, CODE)?)?.len();
        self.write_byref(
            &ManagedByRef::ArrayElement {
                array: labels.as_object()?,
                index,
            },
            Value::I32(position as i32),
        )?;
        Ok(())
    }

    fn emit_exception_position(&self, method: &Value) -> Result<i32> {
        i32::try_from(self.array_elements(&self.emit_get(method, CODE)?)?.len())
            .map_err(|_| Error::ResourceLimit("emitted exception position".into()))
    }

    fn emit_exception_close_previous(&mut self, region: &Value, at: i32) -> VmResult<()> {
        if self.emit_get(region, TRY_END)?.as_i32()? < 0 {
            self.emit_set(region, TRY_END, Value::I32(at))?;
        }
        if let Some(previous) = self
            .array_elements(&self.emit_get(region, HANDLERS)?)?
            .last()
        {
            if self.emit_get(previous, START)?.as_i32()? >= 0 {
                self.emit_set(previous, END, Value::I32(at))?;
            }
        }
        Ok(())
    }

    pub(super) fn emit_exception_builder(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        params: &[&str],
        returned: &str,
        method: &Value,
    ) -> Option<VmResult<Option<Value>>> {
        if !matches!(
            e.name.as_str(),
            "BeginExceptionBlock"
                | "BeginCatchBlock"
                | "BeginExceptFilterBlock"
                | "BeginFinallyBlock"
                | "BeginFaultBlock"
                | "EndExceptionBlock"
        ) {
            return None;
        }
        Some((|| {
            let name = e.name.as_str();
            if name == "BeginExceptionBlock" {
                if !params.is_empty() || returned != LABEL_TYPE {
                    return Err(emit_unsupported(e));
                }
                let label = self.emit_define_label(method)?;
                let handlers = self.emit_array("System.Object", Vec::new())?;
                self.transient_roots.push(handlers.clone());
                let region = self.emit_object(
                    "UnityClr.EmittedExceptionRegion",
                    vec![
                        (START, Value::I32(self.emit_exception_position(method)?)),
                        (TRY_END, Value::I32(-1)),
                        (END, Value::I32(-1)),
                        (STATE, Value::I32(0)),
                        (HANDLERS, handlers),
                        (END_LABEL, label.clone()),
                        (FINALLY_LABEL, Value::Null),
                    ],
                )?;
                self.transient_roots.push(region.clone());
                self.emit_append(&self.emit_get(method, REGIONS)?, region.clone())?;
                self.emit_append(&self.emit_get(method, OPEN_REGIONS)?, region)?;
                return Ok(Some(label));
            }
            if returned != "System.Void"
                || (name == "BeginCatchBlock" && params != ["System.Type"])
                || (name != "BeginCatchBlock" && !params.is_empty())
            {
                return Err(emit_unsupported(e));
            }
            let open_array = self.emit_get(method, OPEN_REGIONS)?;
            let mut open = self.array_elements(&open_array)?;
            let Some(region) = open.last().cloned() else {
                return Err(self.emit_error(
                    "System.NotSupportedException",
                    "not in an exception block",
                    None,
                ));
            };
            let state = self.emit_get(&region, STATE)?.as_i32()?;
            let end_label = self.emit_get(&region, END_LABEL)?;
            if name == "EndExceptionBlock" {
                open.pop();
                let array = self.emit_array("System.Object", open)?;
                self.emit_set(method, OPEN_REGIONS, array)?;
                if state == 0 || state == 1 {
                    return Err(self.emit_error(
                        "System.InvalidOperationException",
                        "exception block has no completed handler",
                        None,
                    ));
                }
                if state == 2 {
                    self.emit_append_instruction(
                        method,
                        by_code(0xdd).unwrap(),
                        end_label.clone(),
                        1,
                        4,
                    )?;
                } else if state == 3 || state == 4 {
                    self.emit_append_instruction(
                        method,
                        by_code(0xdc).unwrap(),
                        Value::Null,
                        0,
                        0,
                    )?;
                } else {
                    return Err(invalid_il().into());
                }
                let at = self.emit_exception_position(method)?;
                self.emit_exception_close_previous(&region, at)?;
                let labels = self.array_elements(&self.emit_get(method, LABELS)?)?;
                let label = if labels[self.emit_record(&end_label, LABEL_TYPE, INDEX)? as usize]
                    .as_i32()?
                    >= 0
                {
                    self.emit_get(&region, FINALLY_LABEL)?
                } else {
                    end_label
                };
                self.emit_mark_label(method, &label)?;
                self.emit_set(&region, END, Value::I32(at))?;
                self.emit_set(&region, STATE, Value::I32(5))?;
                return Ok(None);
            }
            if name == "BeginCatchBlock" && state == 1 {
                if !matches!(args[1], Value::Null) {
                    return Err(self.emit_error(
                        "System.ArgumentException",
                        "a filtered handler must not declare an exception type",
                        None,
                    ));
                }
                self.emit_append_instruction(method, by_code(0xfe11).unwrap(), Value::Null, 0, 0)?;
                let handler = self
                    .array_elements(&self.emit_get(&region, HANDLERS)?)?
                    .last()
                    .cloned()
                    .ok_or_else(invalid_il)?;
                self.emit_set(
                    &handler,
                    START,
                    Value::I32(self.emit_exception_position(method)?),
                )?;
                self.emit_set(&region, STATE, Value::I32(2))?;
                return Ok(None);
            }
            if !matches!(state, 0 | 2) {
                return Err(Error::Unsupported(
                    "ill-formed ordering of emitted exception clauses".into(),
                )
                .into());
            }
            let catch_type = if name == "BeginCatchBlock" {
                if matches!(args[1], Value::Null) {
                    return Err(self.emit_error(
                        "System.ArgumentNullException",
                        "exception type is null",
                        Some("exceptionType"),
                    ));
                }
                Value::Token(RuntimeToken::Type(self.reflected_type(&args[1])?.into()))
            } else {
                Value::Null
            };
            let kind = match name {
                "BeginCatchBlock" => 0,
                "BeginExceptFilterBlock" => 1,
                "BeginFinallyBlock" => 2,
                "BeginFaultBlock" => 4,
                _ => unreachable!(),
            };
            if kind == 2 {
                if state != 0 {
                    self.emit_append_instruction(
                        method,
                        by_code(0xdd).unwrap(),
                        end_label.clone(),
                        1,
                        4,
                    )?;
                }
                self.emit_exception_close_previous(&region, self.emit_exception_position(method)?)?;
                self.emit_mark_label(method, &end_label)?;
                let finally_label = self.emit_define_label(method)?;
                self.emit_set(&region, FINALLY_LABEL, finally_label.clone())?;
                self.emit_append_instruction(method, by_code(0xdd).unwrap(), finally_label, 1, 4)?;
            } else {
                self.emit_append_instruction(method, by_code(0xdd).unwrap(), end_label, 1, 4)?;
                self.emit_exception_close_previous(&region, self.emit_exception_position(method)?)?;
            }
            let at = self.emit_exception_position(method)?;
            // Finally protects the entire combined try/catch region. A catch
            // or fault protects only the original try range.
            let try_end = if kind == 2 {
                at
            } else {
                self.emit_get(&region, TRY_END)?.as_i32()?
            };
            let handler = self.emit_object(
                "UnityClr.EmittedExceptionClause",
                vec![
                    (START, Value::I32(if kind == 1 { -1 } else { at })),
                    (END, Value::I32(-1)),
                    (FILTER_START, Value::I32(if kind == 1 { at } else { -1 })),
                    (CATCH_TYPE, catch_type),
                    (FLAGS, Value::I32(kind)),
                    (TRY_END, Value::I32(try_end)),
                ],
            )?;
            self.emit_append(&self.emit_get(&region, HANDLERS)?, handler)?;
            self.emit_set(
                &region,
                STATE,
                Value::I32(match kind {
                    0 => 2,
                    1 => 1,
                    2 => 3,
                    _ => 4,
                }),
            )?;
            Ok(None)
        })())
    }

    pub(super) fn emit_exception_clauses(
        &mut self,
        body: &Value,
        code_len: usize,
    ) -> VmResult<Vec<Clause>> {
        let mut clauses = Vec::new();
        for region in self.array_elements(&self.emit_get(body, REGIONS)?)? {
            if self.emit_get(&region, STATE)?.as_i32()? != 5 {
                return Err(invalid_il().into());
            }
            let start = self.emit_get(&region, START)?.as_i32()? as usize;
            for handler in self.array_elements(&self.emit_get(&region, HANDLERS)?)? {
                let filter = self.emit_get(&handler, FILTER_START)?.as_i32()?;
                let catch_type = match self.emit_get(&handler, CATCH_TYPE)? {
                    Value::Null => None,
                    Value::Token(RuntimeToken::Type(ty)) => Some(Arc::unwrap_or_clone(ty)),
                    _ => return Err(invalid_il().into()),
                };
                let clause = Clause {
                    try_start: start,
                    try_end: self.emit_get(&handler, TRY_END)?.as_i32()? as usize,
                    start: self.emit_get(&handler, START)?.as_i32()? as usize,
                    end: self.emit_get(&handler, END)?.as_i32()? as usize,
                    filter: (filter >= 0).then_some(filter as usize),
                    catch_type,
                    kind: self.emit_get(&handler, FLAGS)?.as_i32()?,
                };
                if clause.try_start >= clause.try_end
                    || clause.try_end > clause.start
                    || clause.start >= clause.end
                    || clause.end > code_len
                    || clause
                        .filter
                        .is_some_and(|filter| filter < clause.try_end || filter >= clause.start)
                {
                    return Err(invalid_il().into());
                }
                clauses.push(clause);
            }
        }
        Ok(clauses)
    }
}
