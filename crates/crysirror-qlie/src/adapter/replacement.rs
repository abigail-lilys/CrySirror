//! Native TImoReader replacement/ET/NT policy. Labels prefixed @@! bypass
//! reader preprocessing. The generated operations run through the ordinary
//! VM, including original ImoScripter functions, rather than a translated VN.
use super::*;
impl QlieVm {
    pub(super) fn rewrite_line(&self, line: &str, manager: &str) -> Result<String> {
        let Some(rep) = self.objects.get(manager) else {
            return Ok(line.to_owned());
        };
        let mut result = line.to_owned();
        if !rep.locked {
            for from in rep.lines.iter().rev() {
                let to = rep
                    .table
                    .get(from)
                    .context("QLIE replacement entry missing")?;
                let mode = rep
                    .properties
                    .get(&format!("rule:{from}"))
                    .and_then(|v| v.first())
                    .map(Value::integer)
                    .transpose()?
                    .unwrap_or(0);
                if from.is_empty() {
                    continue;
                }
                if mode == 0 {
                    let regex = rep
                        .regex_rules
                        .get(from)
                        .context("QLIE compiled literal rule missing")?;
                    //4E4434 selects Delphi IgnoreCase and suppresses ReplaceAll
                    //when the replacement itself contains the pattern. Output
                    //is never recursively searched by the shared span copier.
                    let one = regex.is_match(to);
                    let matches = regex
                        .find_iter(&result)
                        .take(if one { 1 } else { usize::MAX })
                        .map(|matched| (matched.range(), to.as_bytes()))
                        .collect::<Vec<_>>();
                    result = String::from_utf8(crysirror_text::byte_replace::replace_spans_bytes(
                        result.as_bytes(),
                        &matches,
                        1024 * 1024,
                        &|| Ok(()),
                    )?)?;
                } else {
                    let regex = rep
                        .regex_rules
                        .get(from)
                        .context("QLIE compiled replacement rule missing")?;
                    result = match mode {
                        1 => {
                            if regex.is_match(&result) {
                                to.clone() + &result
                            } else {
                                result
                            }
                        }
                        2 => regex.replace_all(&result, to.as_str()).into_owned(),
                        3 => {
                            let mut matches = regex.find_iter(&result).peekable();
                            if matches.peek().is_none() {
                                result
                            } else {
                                let mut output = String::new();
                                for matched in matches {
                                    output += to;
                                    output += matched.as_str();
                                    ensure!(
                                        output.len() <= 1024 * 1024,
                                        "QLIE capture output budget"
                                    );
                                }
                                output
                            }
                        }
                        _ => bail!("unsupported QLIE replacement mode {mode}"),
                    };
                }
                ensure!(
                    result.len() <= 1024 * 1024,
                    "QLIE replacement output budget"
                );
            }
        }
        let prefix = |key: &str| {
            rep.properties
                .get(key)
                .and_then(|v| v.first())
                .map(Value::text)
                .unwrap_or_default()
        };
        if result.is_empty() {
            result = prefix("nt");
        }
        if result
            .chars()
            .next()
            .is_some_and(|c| !matches!(c, '\\' | ' ' | '\t' | '/' | '@'))
        {
            result = prefix("et") + &result;
        }
        Ok(result)
    }
    pub(super) fn expand_line(&mut self, m: &mut Machine, ins: &Instruction) -> Result<bool> {
        if !ins.preprocess {
            return Ok(true);
        }
        if m.frame.path.starts_with("scenario/") {
            let key = (m.frame.path.clone(), ins.line);
            self.last_read = self.read_lines.contains(&key);
            if !self.objects.get("llog").is_some_and(|o| o.locked) {
                ensure!(
                    self.read_lines.len() < 1_000_000,
                    "QLIE read line history budget"
                );
                self.read_lines.insert(key);
            }
        }
        let line = if ins.op == "blank" {
            String::new()
        } else if ins.op == "text" {
            ins.args[0].clone()
        } else if ins.args.is_empty() {
            ins.op.clone()
        } else {
            format!("{},{}", ins.op, ins.args.join(","))
        };
        let source = self.rewrite_line(&line, &Self::builtin("rep", m.source_thread_kind()))?;
        if source.is_empty() {
            return Ok(true);
        }
        ensure!(
            source.starts_with('\\'),
            "QLIE reader produced unhandled text: {source}"
        );
        m.inject(&source, BTreeMap::new())?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::{Config, Object, QlieVm, ThreadKind};
    use crate::machine::Machine;
    use crate::program::Program;
    use crysirror_core::{
        Error, Result as CoreResult,
        path::VfsPath,
        service::{FileSystem, HostServices},
        state::{ClientId, Command},
    };
    use std::collections::BTreeMap;
    use std::sync::Arc;

    struct NoopHost;
    impl FileSystem for NoopHost {
        fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
            Err(Error::NotFound)
        }
        fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
            Ok(())
        }
    }
    impl HostServices for NoopHost {
        fn now_ms(&self) -> u64 {
            0
        }
        fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
            Ok(())
        }
    }

    fn current(machine: &Machine) -> Instruction {
        machine.current().unwrap().expect("instruction")
    }

    /// Reads one caret macro line through a registered replacement rule and
    /// returns the generated command's arguments and the parameter its handler
    /// receives.
    fn read_macro(macro_line: &str) -> (Vec<String>, String) {
        let source = format!(
            "@@top\n\\a,\"^step\",\"\\subp,@@!step,,0\"\n{macro_line}\n@@!step\n\\var,str,got\n\\cal,got=ParamStr[0]\n\\ret\n"
        );
        let program = Arc::new(Program::parse_text("startup.s", &source).unwrap());
        let mut machine = Machine::new(
            BTreeMap::from([("startup.s".into(), program.clone())]),
            "startup.s",
        )
        .unwrap();
        machine.object_types.insert("rep".into(), "rep".into());
        machine.frame.selection = vec!["rep".into()];
        machine.scope = "rep".into();
        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: "startup.s".into(),
                canvas: [1280, 720],
                assets: BTreeMap::new(),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();
        vm.objects.insert(
            "rep".into(),
            Object {
                kind: "rep".into(),
                thread: ThreadKind::Game,
                ..Default::default()
            },
        );
        assert!(
            vm.object_method(&mut NoopHost, &mut machine, &program.code[0])
                .unwrap()
        );

        // The macro line is reader text until the rule rewrites it.
        assert_eq!(program.code[1].op, "text");
        assert!(vm.expand_line(&mut machine, &program.code[1]).unwrap());
        let generated = current(&machine);
        let args = generated.args.clone();
        assert_eq!(generated.op, "subp");
        assert!(machine.control(&generated).unwrap());
        assert_eq!(machine.frame.path, "startup.s");
        for op in ["var", "cal"] {
            let handler = current(&machine);
            assert_eq!(handler.op, op);
            assert!(machine.control(&handler).unwrap());
        }
        let parameter = machine.value("got").unwrap().text();
        (args, parameter)
    }

    #[test]
    fn caret_macro_field_with_a_stray_closer_reaches_its_handler() {
        // Bracket balance never fails a native command (6C0E28): the generated
        // subp keeps a filename ending in a stray `)` as an argument of its own,
        // keeps splitting after it, and passes the remainder to its handler.
        let (args, parameter) = read_macro("^step,$LOOP,file:SE/a(b)c)");
        assert_eq!(args, ["@@!step", "", "0", "$LOOP", "file:SE/a(b)c)"]);
        assert_eq!(parameter, "0,$LOOP,file:SE/a(b)c)");
        let (args, parameter) = read_macro("^step,file:SE/a(b)c),$LOOP,tail");
        assert_eq!(
            args,
            ["@@!step", "", "0", "file:SE/a(b)c)", "$LOOP", "tail"]
        );
        assert_eq!(parameter, "0,file:SE/a(b)c),$LOOP,tail");
    }
}
