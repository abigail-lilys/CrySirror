// SPDX-License-Identifier: MPL-2.0
//! Ruby source to RITE bytecode, in Rust: lib-ruby-parser builds the syntax tree and
//! [`codegen`] lowers it to the instructions [`Vm`](crate::Vm) runs. Replaces the C
//! mruby-compiler that SabiRuby links, and adds the Ruby 1.8 / 1.9 dialects.

mod codegen;
mod dump;
mod scope;

use alloc::{string::String, vec::Vec};

use lib_ruby_parser::{ErrorLevel, Parser, ParserOptions};

use crate::vm::Dialect;

/// What a compilation needs beyond the source.
pub struct Options<'a> {
    pub filename: &'a str,
    /// Line number of the first source line.
    pub line: u32,
    pub dialect: Dialect,
    /// Local variable names visible to an `eval` string, innermost frame first.
    pub scopes: &'a [Vec<Vec<u8>>],
}

impl Default for Options<'_> {
    fn default() -> Self {
        Options { filename: "(eval)", line: 1, dialect: Dialect::Mruby, scopes: &[] }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompileError {
    pub line: u32,
    pub message: String,
}

impl core::fmt::Display for CompileError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

/// Compiles a program (or an `eval` string) to a RITE binary.
pub fn compile(src: &[u8], opts: &Options<'_>) -> Result<Vec<u8>, CompileError> {
    let mut patched: Option<Vec<u8>> = None;
    // Ruby 1.8 reads `?` followed by a raw high byte as that byte; the parser only takes
    // UTF-8, so it sees a placeholder and the generator reads the byte from `src`.
    if opts.dialect == Dialect::Ruby18 {
        for i in 1..src.len() {
            if src[i - 1] == b'?' && src[i] >= 0x80 {
                patched.get_or_insert_with(|| src.to_vec())[i] = b'~';
            }
        }
    }
    for _ in 0..4096 {
        let text = patched.as_deref().unwrap_or(src);
        match compile_once(text, src, opts) {
            Err(Retry(at)) => patched.get_or_insert_with(|| src.to_vec())[at] = b';',
            Ok(r) => return r,
        }
    }
    Err(CompileError { line: 0, message: "too many Ruby 1.8 clause separators".into() })
}

struct Retry(usize);

fn compile_once(text: &[u8], src: &[u8], opts: &Options<'_>) -> Result<Result<Vec<u8>, CompileError>, Retry> {
    let parser = Parser::new(text.to_vec(), ParserOptions { buffer_name: opts.filename.into(), decoder: None, record_tokens: false });
    for scope in opts.scopes {
        for name in scope {
            if let Ok(n) = core::str::from_utf8(name) {
                if !n.is_empty() {
                    parser.static_env.declare(n);
                }
            }
        }
    }
    let result = parser.do_parse();
    let mut g = codegen::Gen::new(src, opts.filename.as_bytes(), opts.line, opts.dialect, opts.scopes);
    if let Some(d) = result.diagnostics.iter().find(|d| d.level == ErrorLevel::Error) {
        let message = d.render_message();
        // Ruby 1.8 also separates a `when`/`if` condition from its body with `:`.
        if opts.dialect == Dialect::Ruby18 && message.contains("tCOLON") && text.get(d.loc.begin) == Some(&b':') {
            return Err(Retry(d.loc.begin));
        }
        let line = g.line_starts.partition_point(|s| *s <= d.loc.begin) as u32 + opts.line.saturating_sub(1);
        return Ok(Err(CompileError { line, message: alloc::format!("syntax error, {message}") }));
    }
    Ok(g.program(result.ast.as_deref()).and_then(|root| dump::dump(&root, opts.filename.as_bytes(), true).map_err(|message| CompileError { line: 0, message })))
}

/// A [`Host`](crate::host::Host) that compiles `eval` strings with this compiler and reads
/// no files.
pub struct CompilerHost {
    pub dialect: Dialect,
}

impl crate::host::Host for CompilerHost {
    fn compile(&mut self, src: &[u8], opts: &crate::host::EvalOptions<'_>) -> Result<Vec<u8>, String> {
        compile(src, &Options { filename: opts.filename, line: opts.line, dialect: self.dialect, scopes: opts.scopes }).map_err(|e| alloc::format!("{e}"))
    }
}
