// SPDX-License-Identifier: MPL-2.0
//! The Rust compiler against the reference C mruby-compiler: each program runs on the same
//! VM through both and must print the same thing.
#![cfg(feature = "compiler")]

use crysirror_ruby::compile::{compile, CompilerHost, Options};
use crysirror_ruby::{Dialect, Vm};

fn run(bin: &[u8], dialect: Dialect) -> String {
    let mut vm = Vm::with_mrblib().expect("vm");
    vm.dialect = dialect;
    vm.gc_stress = std::env::var("RB_GC_STRESS").is_ok();
    vm.set_host(Box::new(CompilerHost { dialect }));
    let r = vm.load_and_run(bin);
    let mut out = String::from_utf8_lossy(&vm.take_output()).into_owned();
    if let Err(e) = r {
        out.push_str(&format!("<error {e}>"));
    }
    out
}

fn ours(src: &str, dialect: Dialect) -> String {
    match compile(src.as_bytes(), &Options { dialect, ..Default::default() }) {
        Ok(bin) => run(&bin, dialect),
        Err(e) => format!("<compile error {e}>"),
    }
}

fn reference(src: &str) -> String {
    let opts = sabiruby_compiler::Options { filename: "(eval)".into(), debug_info: true, ..Default::default() };
    match sabiruby_compiler::compile(src.as_bytes(), &opts) {
        Ok(bin) => run(&bin, Dialect::Mruby),
        Err(e) => format!("<reference compile error {e:?}>"),
    }
}

pub const PROGRAMS: &[&str] = &[
    "p 1, -2, 300, 70000, 5_000_000_000, 2**70, 0x1f, 0b101, 017, 1.5, -0.0",
    "a = [1, 2, *[3, 4], 5]; p a; h = {:a => 1, 'b' => [2]}; p h; p :sym, :\"d#{1}y\"",
    "x = 3; s = \"a#{x}b#{x * 2}\"; p s; p 'q', `echo` rescue p $!.class",
    "def f(a, b = a + 1, *r, c, d: 4, **k, &blk) [a, b, r, c, d, k, blk && blk.call] end; p f(1, 2); p f(1, 2, 3, 4, d: 5, z: 6) { 7 }",
    "def g(a, (b, c), *d) [a, b, c, d] end; p g(1, [2, 3], 4, 5)",
    "r = [1, 2, 3].map { |v| v * 2 }; p r; p [[1, 2], [3, 4]].map { |a, b| a + b }",
    "i = 0; while i < 5; i += 1; next if i == 2; break if i == 4; end; p i; j = 10; j -= 1 until j < 5; p j",
    "i = 0; begin; i += 1; end while i < 3; p i; begin; i += 10; end while false; p i",
    "def h; [1, 2, 3].each { |x| return x * 10 if x == 2 }; :none; end; p h",
    "p [1, 2, 3].each_with_index.map { |x, i| x * i }",
    "case 5 when 1, 2 then p :a when 3..6 then p :b else p :c end; case 'x' when String then p :s end",
    "def m; yield 1, 2; end; m { |a, b| p [a, b] }; m { |*a| p a }",
    "class A; attr_accessor :v; def initialize(v) @v = v end; def <=>(o) v <=> o.v end; include Comparable; end; p A.new(1) < A.new(2); a = A.new(3); a.v += 1; p a.v; a.v ||= 9; p a.v",
    "class B < Array; def sum2; inject(0) { |s, x| s + x } end; end; b = B.new([1,2,3]); p b.sum2",
    "module M; C = 5; def self.f; C * 2; end; end; p M.f, M::C; M::D = 7; p M::D",
    "x = [1, 2]; x[0] += 5; x[1] ||= 3; p x; h = {}; h[:k] ||= []; h[:k] << 1; p h",
    "a, b, *c = 1, 2, 3, 4; p [a, b, c]; d, (e, f) = 1, [2, 3]; p [d, e, f]; g, h = [7, 8]; p g, h",
    "begin; raise ArgumentError, 'bad'; rescue TypeError; p :t; rescue ArgumentError => e; p e.message; else; p :else; ensure; p :ens; end",
    "def r; n = 0; begin; n += 1; raise 'x' if n < 3; rescue; retry; end; n; end; p r",
    "x = (raise 'q' rescue 42); p x",
    "def e; return 1; ensure; p :ensured; end; p e",
    "p defined?(x), defined?(@y), defined?(String), defined?(puts), defined?(zzz), defined?(1)",
    "s = 'hello world'; p s =~ /o (w)/; p $~[1], $1, $~.pre_match",
    "p [1, 2, 3].select(&:odd?); pr = proc { |a| a + 1 }; p pr.call(1); l = ->(a, b) { a * b }; p l.(2, 3)",
    "def k(*a) a end; p k(*[1, 2], 3); p k()",
    "x = 0; [1, 2].each { |i| x += i }; p x; y = 10; 3.times { y += 1 }; p y",
    "for i in 1..3; p i; end; for a, b in [[1, 2], [3, 4]]; p a + b; end; p i",
    "p(1 == 1 && 2 > 1 || false); p !true, (not false); p nil.to_a, 5.between?(1, 10)",
    "class C; def method_missing(n, *a) [n, a] end; end; p C.new.foo(1)",
    "class D; def ==(o) true end; end; p D.new == 1, D.new != 1",
    "a = 1; b = a > 0 ? :pos : :neg; p b; p (1..10).step(3).to_a",
    "p [3, 1, 2].sort { |a, b| b <=> a }, [1, 2, 3, 4].partition(&:even?)",
    "str = +''; 3.times { |i| str << i.to_s }; p str; p 'abc'.sub(/b/) { |m| m.upcase }",
    "def blk(&b) b end; p blk {}.class, blk.nil?",
    "class E; def initialize; @a = 1; end; def a; @a; end; end; class F < E; def initialize; super; @b = 2; end; def a; super + 10; end; end; p F.new.a",
    "class G; def f(x) x * 2 end; end; class H < G; def f(x) super end; end; p H.new.f(4)",
    "$g = 5; $g += 1; p $g; @iv = 1; @iv *= 3; p @iv",
    "class K; @@c = 1; def self.c; @@c += 1; end; end; p K.c, K.c",
    "x = nil; p x&.length, 'ab'&.length",
    "p [[1, [2, 3]]].map { |a, (b, c)| a + b + c }",
    "def opt(a, b = 2, c = 3) [a, b, c] end; p opt(1), opt(1, 5), opt(1, 5, 6)",
    "loop_result = loop do break 99 end; p loop_result; p [1,2,3].each { |x| break x * 3 if x == 2 }",
    "h = Hash.new { |hh, k| hh[k] = k * 2 }; p h[3]; p({a: 1}.map { |k, v| [k, v] })",
    "p 7 / 2, -7 / 2, 7 % 3, 2 ** 10, 10.0 / 4, 1 << 4",
    "x = 5; r = if x > 3 then :big else :small end; p r; u = unless x > 3 then 1 else 2 end; p u",
    "a = [1, 2, 3]; a[1..2] = [9]; p a; p a.first, a[-1]",
    "def mm; yield; end; v = 1; mm { v = 2 }; p v",
    "p __LINE__; p __FILE__",
    "obj = Object.new; def obj.hi; :hi; end; p obj.hi; class << obj; def ho; :ho; end; end; p obj.ho",
    "class L; private; def sec; 1 end; public; def pub; sec end; end; p L.new.pub; begin; L.new.sec; rescue NoMethodError => e; p :private; end",
    "alias_target = 1; class N; def a; 1 end; alias b a; alias_method :c, :a; end; p N.new.b, N.new.c",
    "p [1, 2, 3].inject(:+), %w(a b c), %i(x y)",
    "s = <<EOS\nheredoc #{1 + 1}\nEOS\np s",
    "i = 0; until i >= 3 do i += 1 end; p i; p (i = 5 if false)",
    "def nest; [1, 2].each { |a| [3, 4].each { |b| return [a, b] if b == 4 } }; end; p nest",
    "c = 0; [1, 2, 3].each do |x| next if x == 2; c += x end; p c",
    "fib = ->(n) { n < 2 ? n : fib.(n - 1) + fib.(n - 2) }; p fib.(15)",
    "p (1..4).each_slice(2).to_a, [1, 2, 3].zip([4, 5, 6])",
    "a = *1..3; p a; b, = [5, 6]; p b",
    "z = 1; eval('z += 1'); p z; p eval('[z, 3]')",
    "x = 10; y = binding; p eval('x * 2', y)",
    "begin; [1].fetch(5); rescue IndexError, KeyError => e; p e.class; end",
    "class Foo; X = 1; class Bar; def x; X; end; end; end; p Foo::Bar.new.x",
    "p((1..Float::INFINITY).lazy.map { |x| x * 2 }.first(3))",
    "def kw(a:, b: 2) [a, b] end; p kw(a: 1), kw(b: 3, a: 4)",
    "t = 0; [[1, 2], [3, 4]].each { |(a, b)| t += a * b }; p t",
    "ff = (1..10).select { |i| (i == 3)..(i == 5) }; p ff",
    "p [1, nil, 2].compact.map(&:to_s).join('-')",
    "def bp(&b) [1, 2].map(&b) end; p bp { |x| x + 1 }",
    "module Mo; def mo; :mo end; end; class Cl; include Mo; end; p Cl.new.mo, Cl.ancestors.include?(Mo)",
    "x = [1, 2, 3]; x.map! { |v| v * v }; p x; p x.each_slice(2).map(&:sum)",
    "s = 'a,b'; first, second = s.split(','); p first + second",
    "def ret_multi; return 1, 2; end; p ret_multi",
    "v = [1, 2, 3].each_with_object([]) { |i, acc| acc << i * 2 }; p v",
    "class Pt; attr_reader :x; def initialize(x) @x = x end; def +(o) Pt.new(x + o.x) end; end; p (Pt.new(1) + Pt.new(2)).x",
    "begin; raise 'outer'; rescue => e; begin; raise 'inner'; rescue => e2; p [e.message, e2.message]; end; end",
    "def deep(n) n == 0 ? 0 : 1 + deep(n - 1) end; p deep(200)",
    "a = 0; 1.upto(3) { |i| a += i }; p a; 3.downto(1) { |i| a -= i }; p a",
    "o = Struct.new(:a, :b).new(1, 2); p o.a + o.b; o.a = 5; p o.to_a",
    "catch(:done) { 10.times { |i| throw :done if i == 3 } }; p :caught",
];

#[test]
fn matches_reference_compiler() {
    let mut failures = Vec::new();
    let only: Option<usize> = std::env::var("RB_ONLY").ok().and_then(|v| v.parse().ok());
    for (i, src) in PROGRAMS.iter().enumerate() {
        if only.is_some_and(|o| o != i) {
            continue;
        }
        let want = reference(src);
        let got = ours(src, Dialect::Mruby);
        if want != got {
            failures.push(format!("#{i}: {src}\n  reference: {want:?}\n  ours:      {got:?}"));
        }
    }
    assert!(failures.is_empty(), "{} mismatches:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn print_outputs() {
    if std::env::var("RB_PRINT").is_err() {
        return;
    }
    for (i, src) in PROGRAMS.iter().enumerate() {
        println!("#{i} {:?}", ours(src, Dialect::Mruby));
    }
}

fn irep_shapes(bin: &[u8]) -> Vec<(u16, u16, usize)> {
    let r = crysirror_ruby::rite::parse(bin).expect("rite");
    fn walk(r: &crysirror_ruby::rite::Rite, i: usize, out: &mut Vec<(u16, u16, usize)>) {
        let ir = &r.ireps[i];
        out.push((ir.nlocals, ir.nregs, ir.lines.first().map(|l| l.1 as usize).unwrap_or(0)));
        for c in &ir.reps {
            walk(r, *c, out);
        }
    }
    let mut out = Vec::new();
    walk(&r, r.root, &mut out);
    out
}

#[test]
fn register_counts_cover_reference() {
    let Ok(dir) = std::env::var("RB_NREGS_DIR") else { return };
    let mut bad = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let path = e.unwrap().path();
        if path.extension().and_then(|x| x.to_str()) != Some("rb") {
            continue;
        }
        let src = std::fs::read(&path).unwrap();
        let opts = sabiruby_compiler::Options { filename: "(eval)".into(), debug_info: true, ..Default::default() };
        let Ok(r) = sabiruby_compiler::compile(&src, &opts) else { continue };
        let Ok(o) = compile(&src, &Options::default()) else { bad.push(format!("{path:?}: ours failed")); continue };
        let (a, b) = (irep_shapes(&r), irep_shapes(&o));
        if a.len() != b.len() {
            bad.push(format!("{path:?}: {} vs {} ireps", a.len(), b.len()));
            continue;
        }
        for (i, (x, y)) in a.iter().zip(&b).enumerate() {
            if y.1 < x.1 {
                bad.push(format!("{path:?} irep {i} line {}: nregs ref {} ours {} (nlocals {} / {})", x.2, x.1, y.1, x.0, y.0));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
