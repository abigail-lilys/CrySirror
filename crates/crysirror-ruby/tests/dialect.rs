// SPDX-License-Identifier: MPL-2.0
//! Dialect behaviour of the Ruby 1.8 and 1.9 library and compiler. The expected values are
//! what MRI 1.8 / 1.9 answer according to their documentation and source; no MRI interpreter
//! was run for this table. Host-provided names (Win32API, Dir, File, Marshal, load_data)
//! belong to the RGSS adapter and are checked there. "!" expects an exception of that class; "*" accepts anything.
#![cfg(feature = "compat")]

use crysirror_ruby::compile::{compile, CompilerHost, Options};
use crysirror_ruby::{Dialect, Vm};

const CASES: &[(&str, &str, &str, &str)] = &[
    ("when-colon", "x=2; case x\nwhen 1: :a\nwhen 2: :b\nend", ":b", "!SyntaxError"),
    ("str-index", "'abc'[0]", "97", "\"a\""),
    ("str-size-utf8", "'\u{3042}'.size", "3", "1"),
    ("hash-index", "{1=>2}.index(2)", "1", "1"),
    ("array-nitems", "[1,nil,2].nitems", "2", "!NoMethodError"),
    ("obj-id", "o=Object.new; o.object_id.is_a?(Integer)", "true", "true"),
    ("str-each", "a=[]; \"x\\ny\".each{|l| a << l}; a.size", "2", "!NoMethodError"),
    ("kcode", "$KCODE='u'; 1", "1", "1"),
    ("str-bytes", "'ab'.unpack('C*')", "[97, 98]", "[97, 98]"),
    ("sprintf", "sprintf('%03d|%-4s|%.2f|%x', 7, 'ab', 1.005, 255)", "\"007|ab  |1.00|ff\"", "\"007|ab  |1.00|ff\""),
    ("struct", "S=Struct.new(:a,:b); S.new(1,2).b", "2", "2"),
    ("comparable", "class V; include Comparable; attr_reader :v; def initialize(v);@v=v;end; def <=>(o);v<=>o.v;end;end; V.new(1)<V.new(2)", "true", "true"),
    ("sort_by", "[3,1,2].sort_by{|x|-x}", "[3, 2, 1]", "[3, 2, 1]"),
    ("inject", "(1..4).inject{|s,x|s+x}", "10", "10"),
    ("regexp-ja", "'\u{3042}\u{3044}' =~ /\u{3044}/", "3", "1"),
    ("gsub-hash-block", "'a1b2'.gsub(/\\d/){|m| (m.to_i*2).to_s}", "\"a2b4\"", "\"a2b4\""),
    ("define_method", "class DM; define_method(:z){42}; end; DM.new.z", "42", "42"),
    ("method_missing", "class MM; def method_missing(n,*a); n.to_s; end; end; MM.new.foo", "\"foo\"", "\"foo\""),
    ("ivar_get", "o=Object.new; o.instance_variable_set(:@q,5); o.instance_variable_get(:@q)", "5", "5"),
    ("alias_method", "class AM; def a;1;end; alias_method :b,:a; end; AM.new.b", "1", "1"),
    ("rand-range", "srand(1); r=rand(10); r>=0 && r<10", "true", "true"),
    ("integer-chr", "65.chr", "\"A\"", "\"A\""),
    ("float-round", "2.5.round", "3", "3"),
    ("int-div-neg", "-7/2", "-4", "-4"),
    ("string-mul-format", "'%s-%s' % ['a','b']", "\"a-b\"", "\"a-b\""),
    ("time-now", "Time.now.is_a?(Time)", "true", "true"),
    ("objectspace", "ObjectSpace.respond_to?(:each_object)", "true", "true"),
    ("sjis-size", "s=\"\\x82\\xA0\\x82\\xA2\".force_encoding('Shift_JIS'); [s.size, s[1].bytes.to_a, s.reverse.bytes.to_a, s.chars.to_a.size]", "*", "[2, [130, 162], [130, 162, 130, 160], 2]"),
    ("sjis-5c-trail", "s=\"\\x95\\x5C\".force_encoding('Windows-31J'); [s.size, s =~ /\\\\/, s.index(\"\\\\\")]", "*", "[1, nil, nil]"),
    ("sjis-inspect", "\"\\x95\\x5Ca\".force_encoding('SJIS').inspect", "*", "\"\\\"\\\\x{955C}a\\\"\""),
    ("sjis-regexp", "s=\"\\x82\\xA0a\\x82\\xA2\".force_encoding('SJIS'); [s.scan(/./).size, s.gsub(/a/,'b').bytes.to_a, s =~ /a/]", "*", "[3, [130, 160, 98, 130, 162], 1]"),
    ("eucjp-size", "\"\\xA4\\xA2\\xA4\\xA4x\".force_encoding('EUC-JP').size", "*", "3"),
    ("re-recursive-call", "r=/\\A(?<p>\\((?:[^()]|\\g<p>)*\\))\\z/; [r =~ '((a)(b))', r =~ '((a)', r =~ '(()())']", "*", "[0, nil, 0]"),
    ("re-call-capture", "/(\\d+)-\\g<1>/ =~ '12-345'; [$&, $1]", "*", "[\"12-345\", \"345\"]"),
    ("re-cond-num", "r=/\\A(a)?(?(1)b|c)\\z/; [r =~ 'ab', r =~ 'c', r =~ 'ac', r =~ 'b']", "*", "[0, 0, nil, nil]"),
    ("re-cond-name", "[/(?<x>a)?(?(<x>)b|c)/.match('c')[0], /(?<x>a)?(?(<x>)b)/.match('ab')[0]]", "*", "[\"c\", \"ab\"]"),
    ("re-call-relative", "/(a|b\\g<1>c)/.match('bbacc')[0]", "*", "\"bbacc\""),
    ("thread-pass", "$x=[]; t=Thread.new { 3.times { |i| $x << i; Thread.pass }; 42 }; $x << :main; [t.value, $x.size, t.alive?, t.status]", "[42, 4, false, false]", "[42, 4, false, false]"),
    ("thread-mutex", "m=Mutex.new; c=0; ts=(1..4).map { Thread.new { 50.times { m.synchronize { v=c; Thread.pass; c=v+1 } } } }; ts.each { |t| t.join }; c", "200", "200"),
    ("thread-queue", "q=SizedQueue.new(1); t=Thread.new { 3.times { |i| q.push(i*10) }; :p }; [q.pop, q.pop, q.pop, t.value]", "[0, 10, 20, :p]", "[0, 10, 20, :p]"),
    ("thread-exception", "t=Thread.new { raise ArgumentError, 'x' }; begin; t.join; rescue => e; [e.class, t.status]; end", "[ArgumentError, nil]", "[ArgumentError, nil]"),
    ("thread-preempt-kill", "t=Thread.new { while true; end }; sleep 0.01; t.kill; [t.alive?, t.status]", "[false, false]", "[false, false]"),
    ("thread-stop-wakeup", "t=Thread.new { Thread.stop; :w }; sleep 0.01; t.wakeup; t.value", ":w", ":w"),
    ("thread-condvar", "m=Mutex.new; cv=ConditionVariable.new; r=nil; t=Thread.new { m.synchronize { cv.wait(m); r=:woken } }; Thread.pass; m.synchronize { cv.signal }; t.join; r", ":woken", ":woken"),
    ("thread-locals", "Thread.current[:a]=1; [Thread.current[:a], Thread.main.equal?(Thread.current), Thread.list.size]", "[1, true, 1]", "[1, true, 1]"),
    ("objectspace-id2ref", "o=Object.new; [ObjectSpace._id2ref(o.object_id).equal?(o), ObjectSpace._id2ref(:ab.object_id), ObjectSpace._id2ref(5.object_id)]", "[true, :ab, 5]", "[true, :ab, 5]"),
    ("objectspace-finalizer", "$f=[]; FIN=proc{|id| $f << id}; def mkf; ObjectSpace.define_finalizer(Object.new, FIN); nil; end; 50.times { mkf }; 200.times { Array.new(100) }; ObjectSpace.garbage_collect; $f.size > 0", "true", "true"),
    ("utf16le-size", "\"a\\x00\\x42\\x30\".force_encoding('UTF-16LE').size", "*", "2"),
    ("zlib-inflate", "Zlib::Inflate.inflate(Zlib::Deflate.deflate('hi'))", "\"hi\"", "\"hi\""),
    ("catch-throw", "catch(:t){ throw :t, 9 }", "9", "9"),
    ("retry-rescue", "n=0; begin; n+=1; raise 'x' if n<3; rescue; retry; end; n", "3", "3"),
    ("block-local-1.8", "x=1; [5].each{|x|}; x", "5", "1"),
    ("string-succ", "'az'.succ", "\"ba\"", "\"ba\""),
    ("array-pack-str", "[1,2].pack('v*').unpack('v*')", "[1, 2]", "[1, 2]"),
    ("symbol-to_proc", "[1,2].map(&:to_s)", "[\"1\", \"2\"]", "[\"1\", \"2\"]"),
    ("force_encoding", "'a'.respond_to?(:force_encoding)", "false", "true"),
    ("encode-sjis", "\"\u{3042}\".encode('Shift_JIS').bytesize", "!NoMethodError", "2"),
    ("hash-order", "h={}; h[:z]=1; h[:a]=2; h.keys", "*", "[:z, :a]"),
    ("lambda-arity", "lambda{|a,b|}.arity", "2", "2"),
    ("proc-new-return", "def pr; Proc.new{ return 4 }.call; 5; end; pr", "4", "4"),
    ("float-to_s", "(0.1+0.2).to_s", "\"0.3\"", "\"0.30000000000000004\""),
    ("bignum", "(2**70).to_s", "\"1180591620717411303424\"", "\"1180591620717411303424\""),
    ("string-scan", "'a1b22'.scan(/\\d+/)", "[\"1\", \"22\"]", "[\"1\", \"22\"]"),
    ("gsub-backref", "'ab'.gsub(/(a)/, '<\\\\1>')", "\"<a>b\"", "\"<a>b\""),
    ("rescue-modifier", "(raise 'x' rescue 7)", "7", "7"),
    ("ensure", "a=[]; begin; a<<1; ensure; a<<2; end; a", "[1, 2]", "[1, 2]"),
    ("super-implicit", "class SA; def f(x);x;end;end; class SB<SA; def f(x);super;end;end; SB.new.f(3)", "3", "3"),
    ("const-lookup", "module MA; K=1; class C; def k;K;end;end;end; MA::C.new.k", "1", "1"),
    ("string-tr", "'hello'.tr('el','ip')", "\"hippo\"", "\"hippo\""),
    ("each_with_index", "r=[];%w(a b).each_with_index{|s,i|r<<i};r", "[0, 1]", "[0, 1]"),
    ("while-modifier-begin", "i=0; begin; i+=1; end while false; i", "1", "1"),
    ("flip-flop", "(1..10).select{|i| true if (i==3)..(i==5) }", "[3, 4, 5]", "[3, 4, 5]"),
    ("string-unpack-U", "[0x3042].pack('U').unpack('C*')", "[227, 129, 130]", "[227, 129, 130]"),
    ("object-clone-frozen", "s='a'.freeze; s.clone.frozen?", "true", "true"),
    ("dup-ivars", "o=Object.new; o.instance_variable_set(:@a,[1]); o.dup.instance_variable_get(:@a).equal?(o.instance_variable_get(:@a))", "true", "true"),
    ("method-obj", "1.method(:+).call(2)", "3", "3"),
    ("send-private", "class SP; private; def h;8;end;end; SP.new.send(:h)", "8", "8"),
    ("instance_eval", "Object.new.instance_eval{ 6 }", "6", "6"),
    ("class_eval-str", "class CE;end; CE.class_eval('def g; 2; end'); CE.new.g", "2", "2"),
    ("numeric-step", "a=[]; 1.step(5,2){|i|a<<i}; a", "[1, 3, 5]", "[1, 3, 5]"),
    ("string-center", "'ab'.center(6,'*')", "\"**ab**\"", "\"**ab**\""),
    ("array-flatten-compact", "[[1,[nil,2]]].flatten.compact", "[1, 2]", "[1, 2]"),
    ("hash-default-proc", "h=Hash.new{|hh,k|hh[k]=k*2}; h[3]", "6", "6"),
    ("math", "Math.sqrt(16).to_i", "4", "4"),
    ("case-range", "case 5 when 1..3 then :a when 4..6 then :b end", ":b", ":b"),
    ("string-casecmp", "'A'.casecmp('a')", "0", "0"),
    ("eval-binding", "def bb; z=3; binding; end; eval('z', bb)", "3", "3"),
    ("__FILE__", "__FILE__.is_a?(String)", "true", "true"),
    ("global-$!", "begin; raise 'q'; rescue; $!.message; end", "\"q\"", "\"q\""),
    ("exception-backtrace", "begin; raise 'q'; rescue => e; e.backtrace.is_a?(Array); end", "true", "true"),
    ("object-to_a-1.8", "1.to_a", "[1]", "!NoMethodError"),
    ("string-each_char", "'ab'.respond_to?(:each_char)", "*", "true"),
    ("fiber", "f=Fiber.new{Fiber.yield 1; 2}; [f.resume,f.resume]", "!NameError", "[1, 2]"),
    ("zip", "[1,2].zip([3,4], 5..6).any? { |a, b, c| a + b + c > 10 }", "true", "true"),
    ("zip-range", "(1..2).zip([3,4])", "[[1, 3], [2, 4]]", "[[1, 3], [2, 4]]"),
    ("fiber-hidden", "defined?(Fiber).inspect", "\"nil\"", "\"\\\"constant\\\"\""),
];

fn eval_case(dialect: Dialect, src: &str) -> String {
    let mut vm = Vm::with_mrblib().expect("vm");
    vm.dialect = dialect;
    vm.set_host(Box::new(CompilerHost { dialect }));
    crysirror_ruby::compat::install(&mut vm).expect("compat");
    let wrapper = format!(
        "begin\n  $r = eval({src:?}).inspect\nrescue ScriptError, StandardError => e\n  $r = '!' + e.class.to_s\nend\nprint $r"
    );
    let bin = compile(wrapper.as_bytes(), &Options { dialect, ..Default::default() }).expect("wrapper");
    vm.load_and_run(&bin).expect("run");
    String::from_utf8_lossy(&vm.take_output()).into_owned()
}

#[test]
fn dialects_answer_like_mri() {
    let mut bad = Vec::new();
    for (label, src, r18, r19) in CASES {
        for (dialect, want) in [(Dialect::Ruby18, r18), (Dialect::Ruby19, r19)] {
            let got = eval_case(dialect, src);
            let ok = *want == "*" || got == *want || (want.starts_with('!') && got.starts_with(want));
            if !ok {
                bad.push(format!("{label} {dialect:?}: want {want} got {got}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
