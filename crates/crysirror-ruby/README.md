# crysirror-ruby

Ruby for engine-hosted scripts: a RITE (mruby 4.1) bytecode VM, a Rust compiler from Ruby
source to that bytecode, and the MRI 1.8 / 1.9 behaviour RPG Maker XP, VX and VX Ace
programs rely on. It is a language runtime rather than an engine adapter; the RGSS adapter
([`crysirror-rgss`](../crysirror-rgss/README.md), mode **adopt**) is its first user.

## Provenance

| Part | Origin | Licence |
| --- | --- | --- |
| VM (`src/` except `compile/`, `compat/`, `regexp/engine.rs`) | SabiRuby 0.9.0 from crates.io, repository commit `a3a798df4626e747ac913a9e7b590207b411c223` (`github.com/sabiruby/sabiruby`) | MIT ([LICENSE](LICENSE)), mruby core library bytecode MIT ([LICENSE-mruby](LICENSE-mruby)) |
| `src/compile/` | CrySirror. The code generator follows mruby-compiler `codegen.c` (mruby 4.1.0-rc, commit `3cf73ee`, MIT) for register, call, catch-table and loop layouts | MPL-2.0 |
| `src/regexp/engine.rs`, `src/compat/` | CrySirror | MPL-2.0 |

The forked SabiRuby files keep their upstream MIT licence; CrySirror's own files are MPL-2.0. Upstream documentation is kept in [`docs/`](docs) and [UPSTREAM-README.md](UPSTREAM-README.md).

## What CrySirror changed

- **Compiler (feature `compiler`).** `compile::compile` parses with lib-ruby-parser 4.0.6
  (pure Rust) and lowers the tree to RITE 0400 with debug lines and local names. No C
  compiler is involved. Locals are assigned per scope from source offsets, so a block sees
  an outer local only if it was introduced before the block.
- **Dialects (`Vm::dialect`).** `Mruby` (default), `Ruby18`, `Ruby19`:

  | Behaviour | Ruby18 | Ruby19 |
  | --- | --- | --- |
  | Strings | byte sequences; `str[i]` is the byte value | UTF-8 or binary, plus a named encoding per string (`HeapObject::enc`) |
  | `?a` | Integer | String |
  | `when x:` / `if x:` | accepted | syntax error |
  | Block parameter named like an outer local | assigns the outer local | shadows it |
  | `foo(:a => 1)` | one Hash argument | one Hash argument |
  | `Float#to_s` | `%.15g` with `.0` | shortest round trip |
  | `Hash#inspect` | `{:a=>1}` | `{:a=>1}` |
  | `$!` | set while rescuing | set while rescuing |
  | Regexp | characters are UTF-8 (`$KCODE = "u"`), offsets in bytes, `\w` takes multibyte characters | per subject encoding |

- **Regexp engine.** `regexp/engine.rs` is a backtracking matcher for Onigmo syntax:
  backreferences (numbered and named), lookahead, bounded lookbehind, atomic groups,
  possessive and lazy quantifiers, counted repetition, nested and intersected classes, POSIX
  brackets and common `\p{…}` properties. A search has a step budget of 2×10⁸.
- **Library (feature `compat`).** `compat::install` adds Zlib (deflate, inflate, gzip, crc32,
  adler32, streams, GzipReader/Writer), `Encoding` with `encode`/`force_encoding`/
  `valid_encoding?` for UTF-8, binary, US-ASCII, Shift_JIS/Windows-31J, EUC-JP, UTF-16/32,
  Windows-1252 and the other WHATWG encodings, `Range#step`, `Hash#index`, and the 1.8 methods
  (`String#each`, `Object#to_a`, `Array#nitems`, `indexes`, string-valued reflection lists).

## Checks

```sh
cargo test --release -p crysirror-ruby --features compat --test compiler
cargo run --release -p crysirror-ruby --features compat --example rb -- --18 -e 'p ?A'
```

`tests/compiler.rs` runs 80 programs through both this compiler and the reference C
compiler (dev-dependency `sabiruby-compiler`) on the same VM and compares their output.
`RB_GC_STRESS=1` runs them with a collection at every allocation. `RB_NREGS_DIR=<dir>`
checks that every method's register count covers the reference's for the `.rb` files in a
directory.

## Known gaps

- Character indexing, `each_char`, `inspect` and regexp matching follow the string's
  encoding for UTF-8, Shift_JIS/Windows-31J, EUC-JP, GBK, Big5, EUC-KR and UTF-16/32;
  other named single-byte encodings index by byte.
- Lookbehind needs a bounded width, as in Onigmo. Subexpression calls (`\g<name>`,
  `\g<n>`, relative calls, recursion up to depth 4096) and conditionals (`(?(n)..|..)`,
  `(?(<name>)..)`) are implemented.
- The 1.8/1.9 dialects provide `Thread`, `ThreadGroup`, `Mutex`, `ConditionVariable`,
  `Queue` and `SizedQueue` on mruby-task (`compat/thread.rb`), and `ObjectSpace._id2ref`
  and finalizers. Threads are preempted at task timeslices, but not while a native frame
  (a C-implemented method calling back into Ruby) is on their stack; `Thread#raise` on
  another thread is delivered when that thread next blocks or passes. A host gives
  threads time at its own points (RGSS: after every frame). Ruby 1.8 has no `Fiber`;
  Enumerator keeps a private reference for external iteration (`zip`, `next`).
- Native extensions and the MRI standard library beyond the pieces above are not
  provided.
