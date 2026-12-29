// SPDX-License-Identifier: MPL-2.0
//! `cargo run --example rb --features compiler -- [--18|--19] file.rb|-e code`
use crysirror_ruby::compile::{compile, CompilerHost, Options};
use crysirror_ruby::{Dialect, Vm};

fn main() {
    let mut dialect = Dialect::Mruby;
    let mut src = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--18" => dialect = Dialect::Ruby18,
            "--19" => dialect = Dialect::Ruby19,
            "-e" => src = args.next().unwrap_or_default().into_bytes(),
            f => src = std::fs::read(f).expect("read"),
        }
    }
    let bin = match compile(&src, &Options { dialect, ..Default::default() }) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("compile error: {e}");
            std::process::exit(1);
        }
    };
    let mut vm = Vm::with_mrblib().expect("vm");
    vm.dialect = dialect;
    vm.set_host(Box::new(CompilerHost { dialect }));
    #[cfg(feature = "compat")]
    if let Err(e) = crysirror_ruby::compat::install(&mut vm) {
        eprintln!("compat: {}", vm.describe_error(&e));
        std::process::exit(3);
    }
    let r = vm.load_and_run(&bin);
    print!("{}", String::from_utf8_lossy(&vm.take_output()));
    if let Err(e) = r {
        eprintln!("error: {}", vm.describe_error(&e));
        std::process::exit(2);
    }
}
