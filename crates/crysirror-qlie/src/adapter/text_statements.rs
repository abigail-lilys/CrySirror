//! 6D648C statements without a wait: regular-expression split/replace,
//! half-width conversion and width, debug channel and object lookup.
//!
//! - `bspl,text,pattern` (68B25C): split; ResultInt0 the part count,
//!   ResultStr0..15 the parts.
//! - `btra,pattern,replacement,text` (68B34C, as `bsub` with its arguments
//!   in this order): replace every match.
//! - `hanc,text` (4E7678): half-width conversion; `hlen,text` (4E6C2C):
//!   column count; `hpos,needle,text` (52E62A / 48941C): 1-based column
//!   position of first match (0 when empty/absent); `hcpy,text,start,len`
//!   (52E736): 1-based column substring.
//! - `dout`, `dmon`, `dbrk` do nothing in the release player; `drun,clear`
//!   empties the reader's debug text and `drun[,file]` answers it in
//!   ResultStr0 (always empty, since `dout` writes nothing).
//! - `fobj,name` (6D8766): when variable `name` holds an object, ResultObj0
//!   is that object.
use super::*;

fn regex(pattern: &str) -> Result<regex::Regex> {
    Ok(regex::RegexBuilder::new(pattern).size_limit(1024 * 1024).build()?)
}

impl QlieVm {
    pub(super) fn text_statement(&mut self, m: &mut Machine, op: &str, a: &[String]) -> Result<bool> {
        let text = |m: &mut Machine, i: usize| -> Result<String> {
            a.get(i).map(|v| m.eval(v).map(|v| v.text())).transpose().map(|v| v.unwrap_or_default())
        };
        match op {
            "bspl" => {
                ensure!(a.len() == 2, "QLIE regex split ABI");
                let (input, pattern) = (text(m, 0)?, text(m, 1)?);
                let parts: Vec<String> = regex(&pattern)?.split(&input).map(str::to_owned).collect();
                m.result(0, Value::Int(i32::try_from(parts.len())?));
                for (i, part) in parts.into_iter().take(16).enumerate() {
                    m.result_text(i, part);
                }
            }
            "btra" => {
                ensure!(a.len() == 3, "QLIE regex translation ABI");
                let (pattern, replacement, input) = (text(m, 0)?, text(m, 1)?, text(m, 2)?);
                let result = regex(&pattern)?.replace_all(&input, replacement.as_str()).into_owned();
                ensure!(result.len() <= 1024 * 1024, "QLIE regex output limit");
                m.result_text(0, result);
            }
            "hanc" => {
                let input = text(m, 0)?;
                m.result_text(0, crysirror_text::legacy_width::to_halfwidth(&input));
            }
            "hlen" => {
                let input = text(m, 0)?;
                m.result(0, Value::Int(i32::try_from(crysirror_text::legacy_width::columns(&input))?));
            }
            "hpos" => {
                ensure!(a.len() == 2, "QLIE half-width position ABI");
                let needle = text(m, 0)?.to_lowercase();
                let haystack = text(m, 1)?.to_lowercase();
                let position = if needle.is_empty() {
                    0
                } else {
                    haystack
                        .find(&needle)
                        .map(|byte| crysirror_text::legacy_width::columns(&haystack[..byte]) + 1)
                        .unwrap_or(0)
                };
                m.result(0, Value::Int(i32::try_from(position)?));
            }
            "hcpy" => {
                ensure!(a.len() == 3, "QLIE half-width substring ABI");
                let input = text(m, 0)?;
                let start = m.eval(&a[1])?.integer()?.max(1) as usize - 1;
                let length = m.eval(&a[2])?.integer()?.max(0) as usize;
                let end = start.saturating_add(length);
                let mut col = 0usize;
                let mut out = String::new();
                for ch in input.chars() {
                    let width = if crysirror_text::legacy_width::is_single_column(ch) {
                        1
                    } else {
                        2
                    };
                    if col >= end {
                        break;
                    }
                    if col >= start && col + width <= end {
                        out.push(ch);
                    }
                    col += width;
                }
                m.result_text(0, out);
            }
            "dout" | "dmon" | "dbrk" => {}
            "drun" => {
                let command = text(m, 0)?.to_lowercase();
                if command == "clear" {
                    self.global_strings.remove("debug");
                }
                if command == "file" || command.is_empty() {
                    let debug = self.global_strings.get("debug").cloned().unwrap_or_default();
                    m.result_text(0, debug);
                }
            }
            "fobj" => {
                ensure!(a.len() == 1, "QLIE object lookup ABI");
                let name = text(m, 0)?;
                let value = m.key(&name).ok().and_then(|key| m.value(&key).ok());
                if let Some(value) = value.filter(|v| m.object_types.contains_key(&v.text())) {
                    m.result_obj(0, value);
                } else {
                    m.result_obj(0, Value::Int(0));
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Config, Machine, QlieVm, Value};
    use crate::program::Program;
    use crysirror_core::state::ClientId;
    use std::{collections::BTreeMap, sync::Arc};

    #[test]
    fn hpos_and_hcpy_count_legacy_columns_and_match_case_insensitively() {
        let script = concat!(
            "\u{feff}@@top\n",
            "\t\\hpos,\"\\\\\",\"abc\\\\def\"\n",
            "\t\\hpos,\"\\\\\",\"漢ｱ\\\\B\"\n",
            "\t\\hpos,\"ABC\",\"あabc\"\n",
            "\t\\hpos,\"\\\\\",\"表\"\n",
            "\t\\hpos,\"\",\"abc\"\n",
            "\t\\hcpy,\"A漢ｱB\",2,3\n",
            "\t\\hcpy,\"A漢ｱB\",0,100\n",
        );
        let program = Arc::new(Program::parse("startup.s", script.as_bytes()).unwrap());
        let mut machine = Machine::new(
            BTreeMap::from([("startup.s".into(), program.clone())]),
            "startup.s",
        )
        .unwrap();
        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: "startup.s".into(),
                canvas: [800, 600],
                assets: BTreeMap::from([("startup.s".into(), "startup.s".into())]),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();

        let int0 = |m: &Machine| {
            m.thread_globals()
                .get("resultint[0]")
                .and_then(|v| v.integer().ok())
        };
        let str0 = |m: &Machine| m.thread_globals().get("resultstr[0]").map(Value::text);

        for idx in 0..7 {
            let ins = &program.code[idx];
            assert!(vm.text_statement(&mut machine, &ins.op, &ins.args).unwrap());
            match idx {
                0 => assert_eq!(int0(&machine), Some(4)),
                1 => assert_eq!(int0(&machine), Some(4)), // '漢'(2) + 'ｱ'(1) + 1 = 4
                2 => assert_eq!(int0(&machine), Some(3)), // 'あ'(2) + 1 = 3, case-insensitive
                3 => assert_eq!(int0(&machine), Some(0)), // '表' does not false-match '\\'
                4 => assert_eq!(int0(&machine), Some(0)), // empty needle -> 0
                5 => assert_eq!(str0(&machine).as_deref(), Some("漢ｱ")),
                6 => assert_eq!(str0(&machine).as_deref(), Some("A漢ｱB")),
                _ => unreachable!(),
            }
        }
    }
}
