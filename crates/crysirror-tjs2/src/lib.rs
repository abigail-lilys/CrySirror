// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
#![forbid(unsafe_code)]

//! TJS2 compatibility crate.
//!
//! The crate is intentionally split around an explicit compatibility pipeline:
//!
//! ```text
//! source -> frontend -> HIR -> MIR -> bytecode -> verifier -> VM
//! binary .tjs2 ------------------------^
//! ```
//!
//! Source compilation includes MIR lowering and bytecode emission. Both source
//! and installed binary scripts execute in the portable interpreter after
//! verification; decoded instructions and branch indices are cached per object.
//! This pipeline does not emit or execute host machine code. Native plugin
//! facades and archive extraction filters are separate compatibility boundaries.

pub mod bytecode;
pub mod compiler;
pub mod debug;
pub mod decompile;
pub mod error;
pub mod frontend;
mod octpack;
pub mod runtime;
pub mod vm;

pub use compiler::{compile_source_to_bytecode, compile_source_to_mir, execute_source};
pub use error::{
    Result, Span, TjsError, TjsErrorContext, TjsErrorKind, TjsMemberAccess, TjsMemberOperation,
    TjsSourceLocation, TjsStackFrame,
};
pub use frontend::{
    Diagnostic, DiagnosticSeverity, FrontendOptions, FrontendOutput, SourceLocation,
    analyze_script, parse_expression, parse_script,
};
