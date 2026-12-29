use super::*;
mod ordinal;

impl Runtime {
    fn global_comparison_kind(&self, kind: i32) -> Result<(String, i32)> {
        Ok(match kind {
            0 | 1 => (self.globalization_current_name(false)?, kind),
            2 | 3 => (String::new(), kind - 2),
            4 => (String::new(), ORDINAL_OPTION),
            5 => (String::new(), IGNORE_ORDINAL_OPTION),
            _ => return Err(argument("comparisonType")),
        })
    }
    pub(super) fn global_string_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        p: &[&str],
        r: &str,
    ) -> VmResult<Option<Value>> {
        if !e.owner.generic_args.is_empty() {
            return Err(unsupported(e));
        }
        if e.name == "Compare" && !e.signature.has_this && r == "System.Int32" && p.get(1) == Some(&"System.String") {
            let (name, flags) = if p == ["System.String", "System.String"] {
                (self.globalization_current_name(false)?, 0)
            } else if p == ["System.String", "System.String", "System.Boolean"] {
                (
                    self.globalization_current_name(false)?,
                    i32::from(args[2].as_i32()? != 0),
                )
            } else if p == ["System.String", "System.String", "System.StringComparison"] {
                self.global_comparison_kind(args[2].as_i32()?)?
            } else if p == ["System.String", "System.String", "System.Boolean", CULTURE] {
                let name = if matches!(args[3], Value::Null) {
                    self.globalization_current_name(false)?
                } else {
                    self.global_culture_argument(&args[3])?
                };
                (name, i32::from(args[2].as_i32()? != 0))
            } else if p
                == [
                    "System.String",
                    "System.String",
                    CULTURE,
                    "System.Globalization.CompareOptions",
                ]
            {
                let name = if matches!(args[2], Value::Null) {
                    self.globalization_current_name(false)?
                } else {
                    self.global_culture_argument(&args[2])?
                };
                (name, args[3].as_i32()?)
            } else {
                return Err(unsupported(e));
            };
            if flags == ORDINAL_OPTION && p == ["System.String", "System.String", "System.StringComparison"] {
                return Ok(Some(Value::I32(self.ordinal_compare(&args[0], &args[1])?)));
            }
            return Ok(Some(Value::I32(
                self.global_compare_text(&name, flags, &args[0], &args[1])?,
            )));
        }
        // Compare(strA, indexA, strB, indexB, length[, ...]): the substrings
        // of at most `length` characters from each index.
        if e.name == "Compare"
            && !e.signature.has_this
            && r == "System.Int32"
            && p.len() >= 5
            && p[..5] == ["System.String", "System.Int32", "System.String", "System.Int32", "System.Int32"]
        {
            let (name, flags) = match &p[5..] {
                [] => (self.globalization_current_name(false)?, 0),
                ["System.Boolean"] => (self.globalization_current_name(false)?, i32::from(args[5].as_i32()? != 0)),
                ["System.StringComparison"] => self.global_comparison_kind(args[5].as_i32()?)?,
                ["System.Boolean", CULTURE] => {
                    let name = if matches!(args[6], Value::Null) { self.globalization_current_name(false)? } else { self.global_culture_argument(&args[6])? };
                    (name, i32::from(args[5].as_i32()? != 0))
                }
                [CULTURE, "System.Globalization.CompareOptions"] => {
                    let name = if matches!(args[5], Value::Null) { self.globalization_current_name(false)? } else { self.global_culture_argument(&args[5])? };
                    (name, args[6].as_i32()?)
                }
                _ => return Err(unsupported(e)),
            };
            if flags == ORDINAL_OPTION && p[5..] == ["System.StringComparison"] {
                return Ok(Some(Value::I32(self.ordinal_compare_range(args, false)?)));
            }
            let (index_a, index_b, length) = (args[1].as_i32()?, args[3].as_i32()?, args[4].as_i32()?);
            if length < 0 || index_a < 0 || index_b < 0 {
                return Err(managed("System.ArgumentOutOfRangeException", "length or index is negative").into());
            }
            let sub = |vm: &mut Runtime, v: &Value, index: i32| -> VmResult<Value> {
                if matches!(v, Value::Null) {
                    return Ok(Value::Null);
                }
                let text = vm.string_value(v)?;
                let start = index as usize;
                if start > text.len() {
                    return Err(managed("System.ArgumentOutOfRangeException", "index exceeds the string length").into());
                }
                let end = start + (length as usize).min(text.len() - start);
                let value = Value::Object(vm.string_utf16(text[start..end].to_vec())?);
                vm.transient_roots.push(value.clone());
                Ok(value)
            };
            let mark = self.transient_roots.len();
            let result = (|| {
                let a = sub(self, &args[0], index_a)?;
                let b = sub(self, &args[2], index_b)?;
                Ok(Some(Value::I32(self.global_compare_text(&name, flags, &a, &b)?)))
            })();
            self.transient_roots.truncate(mark);
            return result;
        }
        if e.name == "CompareTo"
            && e.signature.has_this
            && (p == ["System.String"] || p == ["System.Object"])
            && r == "System.Int32"
        {
            if !matches!(args[1], Value::Null) && !self.global_type(&args[1], "System.String")? {
                return Err(argument("object must be a string").into());
            }
            return Ok(Some(Value::I32(
                self.globalization_compare_current_strings(&args[0], &args[1])?,
            )));
        }
        if e.name == "Equals"
            && r == "System.Boolean"
            && ((!e.signature.has_this
                && p == ["System.String", "System.String", "System.StringComparison"])
                || (e.signature.has_this && p == ["System.String", "System.StringComparison"]))
        {
            let (name, flags) = self.global_comparison_kind(args[2].as_i32()?)?;
            return Ok(Some(Value::I32(i32::from(
                self.global_compare_text(&name, flags, &args[0], &args[1])? == 0,
            ))));
        }
        if e.signature.has_this
            && r == "System.String"
            && matches!(
                e.name.as_str(),
                "ToUpper" | "ToLower" | "ToUpperInvariant" | "ToLowerInvariant"
            )
        {
            let invariant = e.name.ends_with("Invariant");
            if !(p.is_empty() || !invariant && p == [CULTURE]) {
                return Err(unsupported(e));
            }
            let name = if invariant {
                String::new()
            } else if p.is_empty() {
                self.globalization_current_name(false)?
            } else if matches!(args[1], Value::Null) {
                self.globalization_current_name(false)?
            } else {
                self.global_culture_argument(&args[1])?
            };
            let text = self.string_value(&args[0])?;
            self.global_work(text.len())?;
            let transformed = icu::change_case(&text, e.name.starts_with("ToUpper"), &name, false)?;
            return Ok(Some(Value::Object(self.string_utf16(transformed)?)));
        }
        Err(unsupported(e))
    }
}
