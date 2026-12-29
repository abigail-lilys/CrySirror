// SPDX-License-Identifier: MPL-2.0
//! Local variable tables. The parser has already decided which names are variables; this
//! pass decides which scope owns each one and in what register order, the way Prism's
//! `locals` lists do for the reference code generator.

use alloc::{format, vec::Vec};

use lib_ruby_parser::nodes::*;
use lib_ruby_parser::traverse::visitor::{self, Visitor};
use lib_ruby_parser::Node;

/// A name and the source offset where it was introduced. A nested block can see an outer
/// local only if it was introduced before the block starts.
#[derive(Clone, Debug)]
pub struct Local {
    pub name: Vec<u8>,
    pub at: usize,
}

/// Hidden local holding the state of the flip-flop that starts at `at`.
pub fn flip_flop_name(at: usize) -> Vec<u8> {
    format!("\0ff{at}").into_bytes()
}

/// Names introduced in the body of one scope, in order of appearance. Nested scopes are
/// not entered; `for` bodies are, since they share the enclosing scope.
pub struct Collector<'a> {
    pub out: Vec<Local>,
    /// Flip-flop state belongs to the method-level scope, including flip-flops written in
    /// nested blocks; block collectors leave them to it.
    pub hard: bool,
    pub start: usize,
    /// Whether a name is already visible from enclosing scopes at the given offset.
    pub visible: &'a dyn Fn(&[u8]) -> bool,
}

impl Collector<'_> {
    fn declare(&mut self, name: &[u8], at: usize) {
        if self.out.iter().any(|l| l.name == name) || (self.visible)(name) {
            return;
        }
        self.out.push(Local { name: name.to_vec(), at });
    }
}

impl Visitor for Collector<'_> {
    fn on_lvasgn(&mut self, node: &Lvasgn) {
        self.declare(node.name.as_bytes(), node.expression_l.begin);
        visitor::visit_lvasgn(self, node);
    }
    fn on_i_flip_flop(&mut self, node: &IFlipFlop) {
        if self.hard {
            self.declare(&flip_flop_name(node.expression_l.begin), self.start);
        }
        visitor::visit_i_flip_flop(self, node);
    }
    fn on_e_flip_flop(&mut self, node: &EFlipFlop) {
        if self.hard {
            self.declare(&flip_flop_name(node.expression_l.begin), self.start);
        }
        visitor::visit_e_flip_flop(self, node);
    }
    fn on_match_var(&mut self, node: &MatchVar) {
        self.declare(node.name.as_bytes(), node.expression_l.begin);
    }
    fn on_def(&mut self, _: &Def) {}
    fn on_defs(&mut self, node: &Defs) {
        self.visit(&node.definee);
    }
    fn on_class(&mut self, node: &Class) {
        self.visit(&node.name);
        if let Some(s) = &node.superclass {
            self.visit(s);
        }
    }
    fn on_module(&mut self, node: &Module) {
        self.visit(&node.name);
    }
    fn on_s_class(&mut self, node: &SClass) {
        self.visit(&node.expr);
    }
    fn on_block(&mut self, node: &Block) {
        self.visit(&node.call);
        if self.hard {
            let mut f = FlipFlops(Vec::new());
            if let Some(b) = &node.body {
                f.visit(b);
            }
            for at in f.0 {
                self.declare(&flip_flop_name(at), self.start);
            }
        }
    }
    fn on_numblock(&mut self, node: &Numblock) {
        self.visit(&node.call);
        if self.hard {
            let mut f = FlipFlops(Vec::new());
            f.visit(&node.body);
            for at in f.0 {
                self.declare(&flip_flop_name(at), self.start);
            }
        }
    }
    fn on_postexe(&mut self, _: &Postexe) {}
}

/// Offsets of the flip-flops inside nested blocks, up to the next method-level scope.
struct FlipFlops(Vec<usize>);

impl Visitor for FlipFlops {
    fn on_i_flip_flop(&mut self, node: &IFlipFlop) {
        self.0.push(node.expression_l.begin);
        visitor::visit_i_flip_flop(self, node);
    }
    fn on_e_flip_flop(&mut self, node: &EFlipFlop) {
        self.0.push(node.expression_l.begin);
        visitor::visit_e_flip_flop(self, node);
    }
    fn on_def(&mut self, _: &Def) {}
    fn on_defs(&mut self, _: &Defs) {}
    fn on_class(&mut self, _: &Class) {}
    fn on_module(&mut self, _: &Module) {}
    fn on_s_class(&mut self, _: &SClass) {}
}

/// Walks an optional body.
pub fn collect(body: Option<&Node>, c: &mut Collector<'_>) {
    if let Some(b) = body {
        c.visit(b);
    }
}
