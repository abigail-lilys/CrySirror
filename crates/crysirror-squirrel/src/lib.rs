// SPDX-License-Identifier: MPL-2.0
//! Bounded, single-owner Squirrel source sessions with an explicit host callback.
/// Explicit call arguments. Ordinary dictionaries never create host bindings.
pub enum Argument<'a> {
    Data(&'a serde_json::Value),
    Owned(serde_json::Value),
    List(Vec<Argument<'a>>),
    Table(Vec<(String, Argument<'a>)>),
    Closure(u32),
    Host(u32),
    /// Return the original guest instance associated with this host ticket.
    Receiver(u32),
    /// The constructor callback returns an Instance. Helpers dispatch by name
    /// with the receiver ticket, optionally binding a method named by argument 0.
    Class {
        constructor: u32,
        helpers: Vec<(&'static str, bool)>,
    },
    /// Only a class constructor may attach these fields to a live receiver.
    Instance {
        ticket: u32,
        fields: Vec<String>,
    },
}

/// A script chunk, named function, or session-local compiled closure.
pub enum Callable<'a> {
    Source(&'a str),
    Bytecode(&'a [u8]),
    Global(&'a str),
    Closure(u32),
}

mod export;
mod portable;
pub use export::Export;
pub use portable::Interpreter;

// The pinned compiler is only used as an independent ABI oracle in tests.
#[cfg(all(test, feature = "native-reference", not(target_arch = "wasm32")))]
mod bytecode;
#[cfg(all(test, feature = "native-reference", not(target_arch = "wasm32")))]
#[allow(dead_code)]
mod native;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    #[test]
    fn typed_host_instance_and_subclass() {
        let mut n = 0i64;
        let mut vm = Interpreter::with_bindings(move |ticket, args| {
            Ok(match ticket {
                0 => Argument::Class {
                    constructor: 1,
                    helpers: vec![("valid", false), ("hook", true)],
                },
                1 => {
                    n = args[0].as_i64().unwrap();
                    Argument::Instance {
                        ticket: 2,
                        fields: vec!["number".into()],
                    }
                }
                2 => Argument::Owned(match args[0].as_str().unwrap() {
                    "get" => json!(n),
                    "set" => {
                        n = args[2].as_i64().unwrap();
                        json!(n)
                    }
                    "valid" => json!(true),
                    "hook" => args[2]["$function"].clone(),
                    _ => panic!(),
                }),
                _ => panic!(),
            })
        })
        .unwrap();
        vm.bind("makeClass", Argument::Host(0)).unwrap();
        let script = r#"local C=makeClass("Base");
            class Child extends C {
                constructor(n) {base.constructor(n);}
                function plus(a) {return this.number+a;}
            }
            local o=Child(40);o.number+=1;
            assert(o.valid());return o.hook("plus");"#;
        let hook = vm.invoke(Callable::Source(script), &[], 10000).unwrap();
        assert_eq!(
            vm.invoke(
                Callable::Closure(hook.as_u64().unwrap() as u32),
                &[json!(1)],
                10000
            )
            .unwrap(),
            json!(42)
        );
    }
    #[test]
    fn nested_receiver_exports_are_session_bound() {
        let mut vm = Interpreter::with_exports(|id, args| {
            Ok(match id {
                0 => Argument::Class {
                    constructor: 1,
                    helpers: vec![],
                },
                1 => Argument::Instance {
                    ticket: 2,
                    fields: vec![],
                },
                3 => {
                    assert_eq!(args, [Export::Array(vec![Export::Receiver(2)])]);
                    Argument::Receiver(2)
                }
                _ => panic!(),
            })
        })
        .unwrap();
        vm.bind("makeClass", Argument::Host(0)).unwrap();
        vm.bind("unwrap", Argument::Host(3)).unwrap();
        let script = "local C=makeClass(); obj <- C(); return {items=[obj,unwrap([obj])]};";
        let result = vm
            .invoke_typed(Callable::Source(script), &[], 10000)
            .unwrap();
        let Export::Table(ref items) = result else {
            panic!()
        };
        assert_eq!(items["items"], Export::Array(vec![Export::Receiver(2); 2]));
        assert!(result.into_json().is_err());
        let job = vm.fork("return [obj];", &[]).unwrap();
        assert_eq!(
            vm.step_typed(job, &Value::Null, 10000).unwrap(),
            (false, Export::Array(vec![Export::Receiver(2)]))
        );
        vm.release_receiver(2);
        let error = vm
            .invoke_typed(Callable::Source("return [obj];"), &[], 10000)
            .unwrap_err();
        assert!(error.to_string().contains("expired host receiver"));
    }
    #[test]
    fn win32_string_units() {
        let mut vm = Interpreter::new(|_| Ok(Value::Null))
            .unwrap()
            .with_utf16_strings();
        let script = r#"local s="日本😀語";local a=[];foreach(v in s)a.append(v);
            return [s.len(),s.mblen(),s.mbnext(5),s.find("語",2),s[1],s.substr(-3,2),
                s.mbsubstr(0,2),s.charAt(-1),s.slice(1,-1),a];"#;
        assert_eq!(
            vm.invoke(Callable::Source(script), &[], 10000).unwrap(),
            json!([
                5,
                5,
                0,
                4,
                26412,
                "😀",
                "日本",
                "語",
                "本😀",
                [26085, 26412, 55357, 56832, 35486]
            ])
        );
    }
    #[test]
    fn bindings_and_binary_endianness() {
        let mut vm = Interpreter::with_bindings(|ticket, args| {
            assert_eq!(ticket, 9);
            Ok(Argument::Owned(json!(args[0].as_i64().unwrap() * 2)))
        })
        .unwrap();
        let args = [Argument::Host(9)];
        assert_eq!(
            vm.invoke_bound(Callable::Source("return vargv[0](21);"), &args, 10000)
                .unwrap(),
            json!(42)
        );
        let job = vm.fork_bound("return vargv[0](20);", &args).unwrap();
        assert_eq!(
            vm.step(job, &Value::Null, 10000).unwrap(),
            (false, json!(40))
        );
        let src = r#"local n=2;return function(m=3){return "text"+(n+m);};"#;
        let be = vm.bytecode(src, true).unwrap();
        let le = vm.bytecode(src, false).unwrap();
        assert_eq!(&be[2..6], b"SQIR");
        assert_eq!(&le[2..6], b"RIQS");
        assert!(be.windows(4).any(|w| w == b"text"));
        assert_eq!(be.len(), le.len());
    }
    #[test]
    fn suspended_frames_retain_locals_and_share_the_owner_root() {
        let mut vm = Interpreter::new(|_| Ok(Value::Null)).unwrap();
        vm.eval("x <- 10;", 10000).unwrap();
        let id = vm
            .fork(
                "local a=vargv[0]; local b=suspend(a);return x+a+b;",
                &[json!(2)],
            )
            .unwrap();
        assert_eq!(vm.step(id, &Value::Null, 10000).unwrap(), (true, json!(2)));
        vm.eval("x = 20;", 10000).unwrap();
        assert_eq!(vm.step(id, &json!(3), 10000).unwrap(), (false, json!(25)));
        assert!(vm.step(id, &Value::Null, 10000).is_err());
    }
    #[test]
    fn closures_arguments_and_return_values_are_session_local() {
        let mut vm = Interpreter::new(|_| Ok(Value::Null)).unwrap();
        let id = vm.compile("return vargv[0].x + vargv[1];").unwrap();
        assert!(vm.invoke(Callable::Closure(id), &[], 10000).is_err());
        assert_eq!(
            vm.invoke(Callable::Closure(id), &[json!({"x":42}), json!(3)], 10000)
                .unwrap(),
            json!(45)
        );
        vm.eval("function data(x) {return [x, null, true];}", 10000)
            .unwrap();
        assert_eq!(
            vm.invoke(Callable::Global("data"), &[json!("abc")], 10000)
                .unwrap(),
            json!(["abc", null, true])
        );
    }
}

#[cfg(test)]
mod portable_tests {
    use super::*;
    use serde_json::{Value, json};

    fn exercise(bytes: &[u8]) {
        let mut vm = Interpreter::new(|_| Ok(Value::Null)).unwrap();
        let id = vm.load_bytecode(bytes).unwrap();
        let result = vm
            .invoke(Callable::Closure(id), &[json!(40)], 10_000)
            .unwrap();
        let closure = result["$function"].as_u64().unwrap() as u32;
        for want in [42, 44] {
            assert_eq!(
                vm.invoke(Callable::Closure(closure), &[], 10000).unwrap(),
                want
            );
        }
    }

    #[test]
    fn generators_switch_and_do_while() {
        let mut vm = Interpreter::new(|_| Ok(Value::Null)).unwrap();
        let src = r#"
            function series(n) { local i=0; do {
                ++i; switch(i) { case 2: continue; case 3: yield 30;break; default: yield i; }
            }while(i<n); return 77; }
            local g=series(3),out=[g.getstatus()];
            out.append(resume g); out.append(resume g); out.append(resume g);out.append(g.getstatus());
            foreach(k,v in series(4))out.append(k*100+v);
            return out;"#;
        let bytes = vm.bytecode(src, false).unwrap();
        assert_eq!(
            vm.invoke(Callable::Bytecode(&bytes), &[], 10000).unwrap(),
            json!(["suspended", 1, 30, 77, "dead", 1, 130, 204])
        );
    }
    #[test]
    #[ignore = "provide 2.2.4 compiler outputs via CRYSIRROR_SQ224_FIXTURES"]
    fn reads_legacy_closures() {
        let dir = std::path::PathBuf::from(std::env::var_os("CRYSIRROR_SQ224_FIXTURES").unwrap());
        for file in ["little.bin", "big.bin"] {
            let data = std::fs::read(dir.join(file)).unwrap();
            let mut vm = Interpreter::new(|_| Ok(Value::Null)).unwrap();
            assert_eq!(
                vm.invoke(Callable::Bytecode(&data), &[json!(81)], 50000)
                    .unwrap(),
                json!([12, 20, 1, 81])
            );
        }
    }
    #[test]
    fn legacy_export_uses_win32_layout() {
        let mut vm = Interpreter::new(|_| Ok(Value::Null)).unwrap();
        for big in [false, true] {
            let bytes = vm
                .bytecode_224(
                    r#"function f(n){return n*2;}return [f(vargv[0]),"猫",vargv[1]];"#,
                    big,
                )
                .unwrap();
            assert_eq!(&bytes[10..14], b"TRAP");
            assert_eq!(
                vm.invoke(Callable::Bytecode(&bytes), &[json!(21), json!(5)], 10000)
                    .unwrap(),
                json!([42, "猫", 5])
            );
        }
    }
    #[test]
    fn kirikiri_string_and_math_libraries() {
        let mut vm = Interpreter::new(|_| Ok(Value::Null)).unwrap();
        let src = r#"local x=split("x,;yy",";,");srand(1);return [vargc,format("%s/%04d/%#X/%+.2f/%%",strip(" a "),-12,42,2.75),max(1,4,3),min(2,-8,0),x,rand()];"#;
        let data = vm.bytecode_224(src, false).unwrap();
        assert_eq!(
            vm.invoke(Callable::Bytecode(&data), &[json!(1)], 20000)
                .unwrap(),
            json!([1, "a/-012/0X2A/+2.75/%", 4, -8, ["x", "yy"], 41])
        );
    }
    const CAPTURE: &str = "local n=vargv[0]; return function(step=2){n+=step;return n;};";

    #[test]
    fn bytecode_crosses_sessions_and_rejects_invalid_streams() {
        let mut vm = Interpreter::new(|_| Ok(Value::Null)).unwrap();
        for big in [true, false] {
            let bytes = vm.bytecode(CAPTURE, big).unwrap();
            exercise(&bytes);
            for n in 0..bytes.len() {
                assert!(vm.load_bytecode(&bytes[..n]).is_err());
            }
            let mut bad = bytes;
            bad.push(1);
            assert!(vm.load_bytecode(&bad).is_err());
        }
        assert!(vm.eval("while(true){}", 50).is_err());
        assert!(vm.eval(&"(".repeat(1000), 1000).is_err());
    }

    #[test]
    fn guest_objects_and_suspended_frames() {
        let mut vm = Interpreter::new(|_| Ok(Value::Null)).unwrap();
        let source = r#"
            class Token {
                key = null;
                constructor(x) { key=x; }
                function read() { return key; }
            }
            local o=Token(7);
            local sum=0;
            foreach(i,v in [1,2,3]) sum += v;
            local wake=suspend([sum,o.read()]);
            try { throw wake; } catch(e) { return o.read()+e; }
        "#;
        let bytes = vm.bytecode(source, true).unwrap();
        let id = vm.fork_callable(Callable::Bytecode(&bytes), &[]).unwrap();
        assert_eq!(
            vm.step(id, &Value::Null, 10000).unwrap(),
            (true, json!([6, 7]))
        );
        assert_eq!(vm.step(id, &json!(35), 10000).unwrap(), (false, json!(42)));
    }

    #[cfg(all(feature = "native-reference", not(target_arch = "wasm32")))]
    #[test]
    fn reads_pinned_compiler_output() {
        let mut reference = native::Interpreter::new(|_| Ok(Value::Null)).unwrap();
        for big in [true, false] {
            exercise(&reference.bytecode(CAPTURE, big).unwrap());
            let mut vm = Interpreter::new(|_| Ok(Value::Null)).unwrap();
            let bytes = reference
                .bytecode("local a=0;foreach(i,v in [10,11,12,9]) a+=v;return a;", big)
                .unwrap();
            assert_eq!(
                vm.invoke(Callable::Bytecode(&bytes), &[], 10000).unwrap(),
                42
            );
        }
    }
}
