// SPDX-License-Identifier: MIT
//! Bishop script execution: the `boot.lua` start-up sequence on the shared
//! `crysirror_lua` VM, then the `BSXScript 3.3` bytecode program; the 0x48-byte
//! record machine of the Enigma protection shell stays as a separate seam.
//!
//! ## Start-up order (census E21-5, E27-6)
//!
//! 1. `data/embed.bsa` is mounted and its one entry, `boot.lua` (1,237 B of
//!    UTF-8 Lua source), runs. It seeds `math.randomseed( os.time() )`,
//!    declares the key constants, `split`, and the `CommonData`/`PrivateData`
//!    store/restore helpers, and asks the engine to load six system units
//!    through `LoadExScript`.
//! 2. `data/bsxx.dat` supplies the scene flow (`bishop-bsx-3.3`). It is a
//!    **single-byte-opcode bytecode** container (design §02.10.6): the code
//!    block `[0x100, 0x169469)` decodes into 128,338 instructions over 46
//!    opcode values. It is executed here and never by a Lua chunk loader.
//!
//! The Lua half is not a second interpreter: it is the shared
//! [`crysirror_lua::Lua`] VM, opened in the dialect the profile constant names
//! ([`DIALECT`], `Dialect::Lua51`: `boot.lua` is Lua 5.1 source). The native
//! half stays here because BSXScript is not a Lua format at all — none of the
//! shared front ends (`lua51`, `luajit`, `chunk`, `compile`) accepts it, and a
//! Lua chunk loader is never asked to.
//!
//! ## BSXScript program execution (design §02.10.6; 02.10d/02.10e)
//!
//! [`BsxProgram`] decodes the container, the 2,010-entry label table, the
//! object and script-variable operand tables and every instruction length, and
//! validates the label mapping before the machine runs. The executor lands the
//! forms the bytecode evidence fixes:
//!
//! - `0x38 <id>` is the label marker. Its position at a label entry, its
//!   identity operand and its once-per-label rule are byte-proven
//!   (2,010/2,010); executing it records [`Machine::current_label`] and
//!   advances the program counter. No other effect is claimed.
//! - `0x12` mov writes one typed value into one typed destination. The operand
//!   layout is measured over all 53,067 sample instances ([`SCRIPT_MOV`]):
//!   destination kinds 2 engine register / 3 script variable / 4 argument
//!   register, source kinds 0 integer / 1 object-name reference / 3 variable /
//!   5 temp. Every id range-checks against the descriptor 2/3 name table or
//!   the descriptor 6/7 variable table, whose counts (18,209 / 168) match the
//!   operand ranges exactly. Source kind 5 is the runtime `temp` file
//!   (0x105, three dwords; `[obj+0x20]`), not a boolean constant: the mov
//!   handler 0x44A359 reads `[temp+id*4]` at 0x44A3FB, and all 215 sites read
//!   temp 1 directly after an arithmetic site that writes it
//!   (`bsx-runtime-opcodes.tsv`; design §02.10.9.6).
//! - `0x08 <label>` is the guard that precedes an optional block: all nine
//!   sites guard a block whose last instruction ends on the named label, the
//!   blocks carry live 0x04/0x05/0x06 branches and no other entry, so control
//!   enters the block on the normal path ([`Machine::exec_guard`]). The
//!   engine-owned skip direction stays undecoded.
//! - `0x03 <label>` is an unconditional goto (the external BSXScript_Tool
//!   names the form, the sample's 103 sites all target label entries), `0x09
//!   <label>` is a subroutine call and `0x0A` a return (all 5,208 call sites
//!   target label entries; 1,835 of the 1,924 `0x0A` sites end a label block,
//!   and `init_variable` — the first label `opening` calls — ends exactly on
//!   the next label's marker). The call frame carries the post-call pc **and**
//!   the caller's label word: 0x44A139 → 0x44BD30 stores both on the script
//!   stack (`+0x18` base, `+0xC` sp) and 0x44A14F → 0x44B230 restores the
//!   label into `+0x1B0` before the pc, so the label word follows the caller
//!   across a call. `0x04 <offset>` is an unconditional jump to a
//!   decoder-validated instruction boundary (all 778 sites); [`Machine`] keeps
//!   the call frames on a bounded stack and refuses an empty return.
//! - the conditional jumps `0x05`/`0x06` (`true jump`/`false jump` in the
//!   tool, 0/1,410 sample sites) test `temp[0]`: the runtime handlers
//!   0x44A10C/0x44A11A branch on `temp[0] != 0` / `== 0`. Outside the
//!   Game-scene execution policy they stay the named stop.
//! - `0x1E`–`0x32`, `0x35`/`0x37`/`0x3F`–`0x41` are the compact **engine
//!   command** form, not the record VM's flag/flow family: each is preceded by
//!   an exact contiguous run of `0x12` argument-register writes (measured over
//!   the whole sample; the arity table sits on [`command_argument_count`]), and
//!   the argument values are engine resources (`0x2C` = BGM names `bgm04`, `0x2E`
//!   = SE names `se09232`, `0x30` = voice names `03_03999_008`, `0x1E` = scene
//!   names `black`/`bg01001ab`, `0x37` = expression strings such as
//!   `is animeted #result , 1`). The numeric overlap with the record VM is a
//!   different opcode space — this stream's `0x1D` is display-message with
//!   `4×v2+v1+6` operands (37,000 sites) while record `0x1D` is CLC at handler
//!   0x754E46, and this stream's `0x12` is a typed mov while record `0x12` is
//!   the string-op handler 0x754950. The command table is not in the readable
//!   image (the unpacked `kkmp.final.bin` carries no `bsxx`/`BSXScript`
//!   constant and no 0x42-entry opcode table; the only dispatch tables in the
//!   clean region belong to the record VM, the RTL and the expression lexer).
//!   Three commands are executed under a **declared mapping** (module §
//!   "Compact command mapping"): `0x1E` starts the named object's animation
//!   track (its `eyecatch_<name>.txt` keyframe timeline when one is mounted),
//!   `0x27` commits the picture and `0x35` waits. The rest stay refused by name with
//!   their measured arguments.
//! - `0x1E(name, mode)` is the one command the shipped data ties to a decoded
//!   asset family: all 5,177 sites carry a descriptor 2/3 name (`black`,
//!   `warning`, …), and `black`/`bar`/`logo` resolve to `eyecatch_*.txt`
//!   keyframe timelines in `define.bsa`. The corpus measures the argument
//!   domains (arg1 always a name; arg2 in `{1, 2, 11, 16, 17, …}`, 16 at 2,106
//!   of 5,177 sites). The timeline sampling is [`crate::image::EyecatchTimeline`];
//!   the object→track catalog is installed through [`Machine::mount_eyecatch`],
//!   because nothing in the readable program names a `define.bsa` mount.
//! - `0x27` (7,036 sites) and `0x35` (28 sites) both carry two integer
//!   arguments: a transition id or a wait mode, then a time in tenths of a
//!   second. Read from the engine (module § "Compact command mapping"): `0x27`
//!   commits the picture and goes on, `0x35` holds the script.
//! - `0x37` (26 sites) carries one name argument: the engine-entry bodies end
//!   on it (`title` → `title`, `opening` → `op`, `staffroll` → `staffroll`,
//!   `map_main` → `custom map`) and the `eyecatch_*` blocks use expression
//!   strings (`is animeted #result , 1`, `random bg`, `ActionType1`). Fetch
//!   handler 0x44AA64 advances the pc by one and returns `0x37`; command 28
//!   (0x40E489) resolves the staged name id through 0x403EA0 and either
//!   activates a loaded scene (0x418C10) or calls the `CBSXCoreBasic` named
//!   dispatcher (0x40F8F0, vtable+0xEC), whose readable table registers
//!   `title`/`staffroll`/`custom map` (`title` → 0x417680). The four entry-body
//!   sites hand off to the adapter scene manager under the declared rewrite of
//!   design §02.10.8 ([`crate::entry`]) and record
//!   the post-site pc as the scene's continuation; the other 22 sites stay the
//!   named stop.
//! - `0x33 <slot> <value> <message>` / `0x34 <-1>` are the **select family**
//!   (86 / 43 sites, 43 menus of two options): `0x33` stages the option into
//!   the script's menu queue (handler 0x44A680; every site stages
//!   `arg1 = -2`, `arg2 = <value>` with the two preceding movs and names its
//!   caption as a message-pool index), and `0x34` runs the choice handler
//!   (0x40F21F) whose write-back (0x44B2F0) stores the picked option's value
//!   into the API variable the container aliases to id 1000 — script variable
//!   4 `#select_type` in the sample, which the caller compares right after
//!   the call ([`Machine::exec_select_option`]/[`Machine::exec_select_end`]).
//! - the script-variable file starts from the measured engine state: cell 0
//!   (`#day`) `-1`, every other cell `0` ([`initial_variables`]; the runtime
//!   dump of the CScript variable array at 0x3F82EA8 reads `-1, 0, 0, …`).
//!   The program's own `init_variable` leaves `#idea` untouched and `night`
//!   only ever steps it, so a variable the program never writes still reads
//!   as `0`; unset temp cells keep their named refusal.
//! - every other opcode is refused by name with its code offset and the
//!   `BSX semantics` key outside the Game-scene execution policy:
//!   the comparison/arithmetic 18-byte operators
//!   (`0x0C`–`0x11`/`0x13`–`0x19`/`0x3A`–`0x3C`), the 12-byte
//!   `0x1A`–`0x1C`/`0x3D`, the select family and the `0x36`/`0x3E` payloads
//!   (`0x34`/`0x36`'s operand is the `0xFFFFFFFF` sentinel in all 43/83 sample
//!   occurrences) and the `0x01`/`0x02`/`0x0B` control bytes. The
//!   runtime interpreter recovers their effects (design §02.10.9.6: shared
//!   handler 0x44A166, step handler 0x44A513, neg/not 0x44A451/0x44A5BE), and
//!   the Game-scene execution policy runs them; the boot/title/strict faces
//!   keep this stop.
//! - the 02.12 batch decodes the control forms from the runtime handler bytes
//!   (dispatch table 0x44AB14, `bsx-runtime-opcodes.tsv`). `0x00` is the
//!   script-end form: handler 0x44A7CB calls 0x449F80, which zeroes the
//!   variable array/stack pointer, clears the label/pending/guard fields,
//!   destroys the queued select records and resumes the pc at label `boot`
//!   (0x44B280 lookup of the UTF-16 constant 0x574604). All 12 sample sites
//!   end a scene body (`morning` ×4, the eight `map_*` bodies); the Game policy
//!   runs that reset and the strict face records [`ScriptEnd`] and halts at the
//!   site. The host loop's command 0 calls `vtable+0x114`, which resolves to
//!   `CFreeSightControl`'s system-key handler 0x40E1B0 (a no-op for the
//!   post-message state), not a scene continuation. `0x36` is the 5-byte replay
//!   command 27 at 0x40F354): a non-negative operand is a label id that the
//!   resolver 0x403EC0 turns into the label's name (82 sample sites, ids
//!   0x745–0x7D7), and `0xFFFFFFFF` takes the scene's `vtable+0x34` path (one
//!   site, `scene_replay_end`); under the Game-scene policy the machine records
//!   the site and the resolved label and advances. `0x07` shares the
//!   `0x08` handler 0x44A0D8 — the two differ only in the byte the handler
//!   stores at `+0x1B8`, which nothing inside the interpreter reads — so both
//!   forms advance 5 and no skip is modelled.
//! - `0x39`/`0x40`/`0x41` have no sample site and take the command refusal
//!   without an arity; `0x01`/`0x02` (debug prints, handlers 0x44A7DE/0x44A7F0)
//!   and `0x0B` (frame-base clear, 0x44A15B) have no sample site either and
//!   keep their named refusal with the handler evidence named in it.
//!
//! The label graph is therefore: `boot`(2) → `boot_end`(3) is the only label
//! edge out of `boot`; `title`(4) and `opening`(5) have **zero** label-edge
//! references; `opening`(5) → `L00_001`(6) is its only edge. `title`/`opening`
//! are engine entries, not a static chain; the engine's own selection rule is
//! undecoded, so the adapter selects the start
//! label and the `title`/`opening` entries by their exact names through
//! [`Machine::entry`]/[`Machine::enter`].
//!
//! ## Compact command mapping (`0x1E`/`0x27`/`0x35`/`0x2C`–`0x31`, declared)
//!
//! The command table is recovered only at the opcode→vtable level
//! (dispatch 0x40F4E0 with the byte index 0x40F570, design §02.10.9.6), so the
//! wired commands run under a **declared mapping** — an adapter decision
//! labelled as such, pinned by tests, never presented as an observed engine
//! effect. What the sample does fix:
//!
//! | Fact | Measure |
//! | --- | --- |
//! | `0x1E` arg1 | a descriptor 2/3 name at every one of 5,177 sites |
//! | `0x1E` arg2 | integer; `16` ×2,106, `1` ×1,879, `2` ×1,036, `11`/`17` … |
//! | `0x27` args | integer pairs; `(1,5)` ×5,153, `(0,0)` ×1,513, `(1,3)` ×364, `(25,3)` ×355, `(26,20)` ×1, `(1,10)` ×5 |
//! | `0x35` args | integer pairs; `(1,0)` ×13 (all `*_replay_begin`), `(0,5)` ×7, `(2,1)` ×7, `(0,150)` ×1 (`boot`) |
//! | `boot` sequence | `0x1e(black,1) 0x27(1,5) 0x1e(warning,1) 0x27(26,20) 0x35(0,150) 0x1e(black,1) 0x27(1,10)`; `boot_end` `0x1e(black,1) 0x27(0,0)` |
//! | `black` cross-reference | `eyecatch_black.txt`: fps 29.97, frames 0–150, opacity 0→100 |
//!
//! The declared reading: `0x1E` attaches the named object's animation track
//! and starts it at the track's first frame (objects without a mounted track
//! play nothing — the corpus names 18,209 objects but `define.bsa` carries 15
//! `eyecatch_*.txt` tracks, so "no track" is a measured state, not an error);
//! `0x27` and `0x35` are read from the engine (`snskdl.exe`, SHA-256
//! `3aafb764…`): both times are tenths of a second, `0x27` starts a transition
//! and goes on, and only `0x35` holds the script (`Machine::exec_commit`,
//! `Machine::exec_wait`). `boot`'s `0x35(0,150)` is therefore 15 seconds unless
//! a click ends it. What stays undeclared: what the leading integer of `0x1E`
//! selects, and how the sampled opacity/position reach a
//! screen — the machine exposes the per-frame samples ([`EyecatchPlayback`]),
//! and no `Command` visual is fabricated (the shared `Visual` enum has no
//! solid/alpha rectangle). All of it stays under `BSX semantics`.
//!
//! ### Game-scene background (`0x1E` `bg*` objects, executed)
//!
//! `bsxx.cfg` carries the background rows `bg signature = bg0[0-3][0-9]{3}a[a-z]`
//! and `sfx bg = (bg[0-9]{5})a([a-z]),$1b$2`; the retail sample measures 65
//! `bg*` names staged by `0x1e` (`bg04001ab` in `L07_001`, `bg01001ab` and
//! `bg01001bb` in `L02_000`, …), all of shape `bg<5 digits><a|b><letter>`,
//! and the `Graphics.bsa` index carries 98 `bg/bg*.bsg` entries covering all
//! 65. Under the Game-scene policy a `bg*` object's `bg/<name>.bsg` entry
//! (or the `sfx bg` substitute) is decoded from the volume's capability
//! stream with [`crate::image::decode_background`] (flat `BSS-Graphics` or
//! `BSS-Composition` layers) and drawn through
//! `HostServices::publish_image_resource` + the shared `Visual::Sprite`
//! surface at z [`BACKGROUND_Z`], below every text layer. Before the script
//! stages its first `bg*` object the Game scene draws the copy's own first
//! `bg/*.bsg` entry (else `system/title/title_base.bsg`) so a play frame is
//! never black text on an empty canvas; the swap rule is the config's own
//! signature, a declared reading of `game scene`.
//!
//! ### Audio family (`0x2C`–`0x31`, executed)
//!
//! The six audio opcodes are executed in both policies through the shared
//! audio commands ([`crate::audio`], 07.1). The argument layout is measured on
//! every site; the handler shape fixes the family and its fade argument:
//!
//! | Opcode | Sites | Staged argument | Handler evidence |
//! | --- | ---: | --- | --- |
//! | `0x2C` BGM play | 452 | `arg2` = BGM name (all sites `bgmNN`), `arg1` = 5 | 0x40ED6F resolves the name (0x403EA0), logs the UTF-16 `BGM : %s` at 0x5749AC, stores the name id at `scene+0x6C74` and scales `arg1` by 0.1 (0x57E9A8) |
//! | `0x2D` BGM stop | 213 | `arg1` = 5 (212) or 10 (1) | 0x40EE04 sets `scene+0x6C74 = -1` and scales `arg1` by 0.1 (0x57E9A8) |
//! | `0x2E` SE play | 811 | `arg1` = SE name (all `seNNNNN`) | 0x40EE4B resolves the name and plays the entry |
//! | `0x2F` SE stop | 474 | `arg1` = -1 at every site | 0x40EF0A takes the negative path for the whole family |
//! | `0x30` voice play | 1,432 | `arg1` = voice name (`NN_NNNNN_NNN`) | 0x40EFCE resolves the name and stores the current voice at `scene+0x6C94` |
//! | `0x31` voice stop | 1,220 | `arg1` = -1 (1,172) or a voice name (48) | 0x40F0A9 takes the negative path for the whole family |
//!
//! All three start commands loop until stopped. Read in `snskdl.exe` (SHA-256
//! `3aafb764…`): `0x2E` passes the loop counter -1 (0x40F054) to the effect
//! player 0x464180, which stores it in the track at +0x68 (0x4642EB); `0x32`
//! calls the same player with its own second argument, so it is the one-shot
//! form. `0x30` starts a kind 5 voice (0x40F1FB), and the voice player sets the
//! same field to 0 for kind 4 and to -1 for every other kind
//! (0x469216..0x46921D). `0x2C` loops unless the name starts with `*`, which is
//! dropped and means play once (0x40EF2C..0x40EF37). A `0x2E` name that already
//! loops starts nothing (0x40F03F). The channels are BGM 0 / SE 1 / voice 2 (a
//! port convention, not a native measurement). The native fade ramps have no shared
//! timed ramp: a BGM stop submits the fade target as one `SetAudioGain 0`
//! before `StopAudio` only when the channel is live, and every note records the
//! native fade in tenths. A name that does not resolve to a mounted audio
//! entry is a visible recorded miss and the flow continues (the shipped
//! `sesys.bsa` carries four system sounds, while the script's `seNNNNN` names
//! are not in the copy). `0x32` (a name plus an integer 0) stays a recorded
//! no-op: its extra argument is not assigned. Everything else stays under
//! `audio`.
//!
//! ## Enigma record VM (design §02.10.6; record form from §02.10.5)
//!
//! The 0x48-byte record program is **not** `data/bsxx.dat`: it is the
//! protection shell's statically resident virtualisation program inside the
//! packed engine (204/210 full dumps byte-identical; the earliest dump already
//! carries it). The 102-value record catalogue and its evaluation below stay
//! valid for that VM; [`Machine::with_record_program`] is the seam that
//! installs a record stream, and the shipped image is not extracted yet, so no
//! production boot feeds the record machine.
//!
//! | Offset | Field |
//! | --- | --- |
//! | 0x00 | `u32` opcode |
//! | 0x04 | `u32` flag-mask for the arithmetic family (`ADD`/`SUB`/`CMP` 0x9F, `INC`/`DEC` 0x9E, `AND`/`OR`/`XOR` 0x811A); native target for op `0x231` |
//! | 0x08 | `u32` argument pointer; byte 0 is the string prefix (0xF2/0xF3), byte 1 the 0x49 SEH sub-form of later leaves |
//! | 0x0C, 0x20, 0x34 | three 0x14-byte slots: `kind` @+0 (0 = nil, 0x8C register, 0x8D memory, 0x8F/0x91 relocated immediate, 0x90 immediate), `ref_a` @+4, `ref_b` @+8, `reloc` @+0xC, `width` @+0xD (8/16/32/64; 64 reads and writes as 32), `u8` @+0xE (observed 0x20, no read path), `stride` @+0xF (0 acts as 1), `addend` @+0x10 |
//!
//! A `0x8C` slot names a register through the engine's 53-entry accessor
//! table (getter 0x752AE2, setter 0x752E04): 0 is nil, 1–4 are AL/CL/DL/BL,
//! 5–8 AH/CH/DH/BH, 9–20 the low bytes of dwords 4–15, 21–36 the low words of
//! dwords 0–15 and 37–52 the full dwords 0–15. The register file is sixteen
//! dwords at ctx+0x00..0x3C; the string instructions keep their source and
//! target cursors in dwords 10 and 11 (r10/r11), not in ESI/EDI.
//!
//! ## Dispatch census and the decoded range
//!
//! The engine dispatches `0x00..=0x39` through the table at 0x753B90 (58
//! entries), `0x3A` and `0x3B..=0x4F` through 0x753C96 (21), `0x50` and
//! `0x51..=0x5A` through 0x753D08 (10), the chained `0x5B` through the
//! comparison chain (0x753CEA), `0x5C..=0x5F`, `0x60`, `0x61`, `0x65`, `0x66`
//! and `0x232` through the comparison chain, and `0x231` inline. `0x233` has
//! no handler: the chain 0x753D5E–0x753D86 tests `0x61`, `0x65`, `0x66` and
//! `0x232` (`sub eax,0x1CC`), then the tail `jmp 0x753B36` loops back.
//!
//! The census is graded range by range with the design §02.10.1 vocabulary
//! (`已证语义` proven semantics, `仅形态` form only, `未解码` undecoded): the
//! ten dispatch ranges are all `已证语义`, every value anchored to its handler
//! RVA or a 02.8 round record, and the eight local ❓ shapes below stay named
//! refusals until their supplementary evidence lands. The graded doc table
//! sits on [`DISPATCH`]; `OPCODE_CATALOG` and `UNDISPATCHED_GAPS` are its
//! machine-readable twins (per value, and the values the chain never reaches).
//!
//! `Record::execute` evaluates every dispatched value as the design gate froze
//! it (§02.10.5): DEC/INC/NOP/SHLD/SHRD/BSWAP/IDIV/DIV/IMUL/MUL/NEG/NOT, the
//! string family `0x0D..=0x1B` with its REP prefixes, STC/CLC/STD/CLD/CDQ/CMC,
//! the shifts and rotates `0x22..=0x29`, LOOP, JMP and Jcc `0x2C..=0x3B`, the
//! sixteen SETcc forms `0x3C..=0x4B`, ADC/ADD/SBB/SUB/CMP `0x4C..=0x50`,
//! LEA/MOV `0x51`/`0x52`, MOVZX/MOVSX/XCHG/XOR/AND/TEST/OR `0x53..=0x59`,
//! PUSH/POP `0x5A`/`0x5B` (including the `args` byte-1 SEH-chain sub-form of
//! both), PUSHF/POPF/PUSHSTATE/POPSTATE `0x5C..=0x5F`, CALLHOST `0x60`,
//! RET/YIELD `0x61`, JECXZ-16/32 `0x65`/`0x66`, PUSHARG+JMP `0x232` and the
//! inline NATIVECALL `0x231`. The arithmetic and logic families update the
//! virtual EFLAGS word at ctx+0x50 through the engine's mask grammar (select
//! bits 0x1/0x2/0x4/0x8/0x10/0x80, force-clear 0x100..0x8000, force-set
//! 0x10000..0x800000; helpers 0x75358C, 0x7539A8, 0x753538/0x753544). The
//! stack pointer is dword 4 (ctx+0x10, per the entry thunk 0x757A34); PUSH/POP
//! address the same sparse guest memory as the `0x8D` slots, and the SEH chain
//! head is the engine's ctx+0x40 cell.
//!
//! The call and misc handlers materialise host pointers with the payload base
//! at [0x7D98B0] (`0x60`/`0x61`/`0x232`) and [0x7D98AC] (the inline `0x231`),
//! both `0x5FD000` in the dumped image; the 02.8 round125 VMCALL probe
//! confirmed the materialisation at run time
//! (`0x00022764 + 0x005FD000 = 0x0061F764`). The two call forms route their
//! materialised target through [`Machine::step_native`] into
//! [`system::call_native`](crate::system::call_native) with the machine and
//! host seam: the target maps to its `native:<rva>` row and an `Open` row
//! fails with the row id and its gap after the frozen setup (the pushed
//! argument token and the target, or the argument pointer, are named). No such
//! row is `Handled` yet, so every record still stops by name; a variable-slot
//! 0x60 target keeps its dynamic-id refusal, and `0x61`
//! refuses with the value it would return to the host.
//!
//! ## Six-unit registry (design §02.10.3)
//!
//! `LoadExScript(name)` no longer refuses every unit: the six rewritten
//! modules in [`crate::units`] are registered by their verbatim names
//! (`ScrollBar`, `CHInfoWindow`, `territory`, `training`, `day_result`,
//! `check_achievement`). The call records the name, loads the unit into
//! [`Machine::units`] and returns the unit's **entry table**: a shared-VM Lua
//! table of host functions (one id per entry) whose metatable `__index` is a
//! host function that fails with the unit, the unknown entry and the declared
//! entries, so an unknown entry never resolves to nil. A second load of the
//! same unit is idempotent — same table, same state — because
//! [`Machine::boot`] only flags `booted` on success, so a boot script that
//! re-runs after a mid-boot failure must not be poisoned by its own earlier
//! `LoadExScript` calls (`bishop_rewritten_units_reach_title_frame` pins the
//! choice). An unknown unit name fails naming the request and the six names;
//! it is not an empty table and not nil. The unit tables and state live
//! together in [`crate::units::Units`], and every observable effect goes
//! through shared commands (`HostServices::submit`) and the shared
//! `InputFrame` — no unit owns a renderer, mixer, window or event loop.
//!
//! Everything else in the record VM still fails by name with its program
//! counter:
//!
//! - `0x00` redispatches in place and has no observed effect model;
//! - BSWAP with a 16-bit operand returns 0 in the engine (original gap), so
//!   the width is refused instead of guessed;
//! - 32-bit IDIV/DIV goes through the engine's signed 64÷64 helpers
//!   (0x74D128/0x74D1A4) whose sign contract is unresolved;
//! - a `0x2B` record through a non-immediate slot exits to the host, and the
//!   host continuation contract is not decoded;
//! - a `0x52` record with a non-zero `args` byte 1 loads or stores through
//!   the x86 VM data segment (helpers 0x752980/0x752984, `fs:[address]`),
//!   whose segment base is undetermined; address 0 aliases the ctx+0x40 SEH
//!   head, but the rest cannot be resolved, so the form is refused;
//! - slots that carry `reloc` are refused until the data-segment leaf
//!   implements the operand path (base cell [0x7D98B0]);
//! - `0x233` has no handler and is refused as an unknown instruction.
//!
//! `opcodes` and `native calls` track the opcode gap;
//! `script registry` the absent native unit bodies,
//! `unit entries`/`-parameters`/`-input` the rewrite's provisional
//! entry surface.

use crate::archive::BsaArchive;
use crate::audio::{
    AUDIO_CHANNELS, AudioAction, AudioCatalog, AudioRole, audio_command,
};
use crate::entry::{EntryHandoff, EntryKind};
use crate::image::{
    EyecatchTimeline, background_asset, background_fallback_asset, decode_background,
    is_background_object,
};
use crate::save::{MachineSession, SavedMessage};
use crate::script::{BsxInstruction, BsxLabel, BsxProgram, MARKER};
use crate::units::{UNITS, Unit, Units};
use anyhow::{Context, Result, anyhow, bail, ensure};
use crysirror_core::{
    image_processing::RgbaImage,
    path::{Mount, VfsPath},
    service::{
        AssetReader, HostServices, InputFrame, MemoryAssetReader, SIMPLE_TEXT_LAYOUT, buttons,
    },
    state::{ClientId, Color, Command, Rect, Sprite, TextRun, Visual, VisualNode},
    vm::VmYield,
};
use crysirror_lua::{Dialect, Lua, TableRef, Value};
use crysirror_image::ImageSurface;
use crysirror_resource::{DecodeContext, FormatRegistry, read_all};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// The script container profile this machine executes.
pub const PROFILE: &str = "bishop-bsx-3.3";
/// Lua dialect of `boot.lua` (profile constant, `docs/native-api/bishop.md`:
/// Lua 5.1 source, `string.gmatch`/`#`/`math.randomseed` usage).
pub const DIALECT: Dialect = Dialect::Lua51;
/// The boot volume, asset-root relative: `data/embed.bsa` holds `boot.lua`.
pub const BOOT_ARCHIVE: &str = "data/embed.bsa";
/// The one entry of the boot volume.
pub const BOOT_SCRIPT: &str = "boot.lua";
/// The compiled scene flow.
pub const SCRIPT_PACK: &str = "data/bsxx.dat";
/// The start label's name in the program's label table (id 2 in the sample).
pub const BOOT_LABEL: &str = "boot";
/// Native canvas extent (`bsxx.cfg`: `width = 1024`, `height = 768`).
pub const CANVAS: [u32; 2] = [1024, 768];
/// The face every `Visual::Text` this adapter submits names.
///
/// `bsxx.cfg` `[default font]` declares `fontface = ＭＳ 明朝`,
/// `eudcfontface = bsxx.ttf`, `size = 17`. The shipped `data/bsxx.ttf` is the
/// EUDC face only (`あいうえ`, `♪`, `＠`, `U+E000..=U+E003`; 11 glyphs), and
/// the Mincho face is a Windows system font the install does not ship, so
/// neither name resolves through a host font alias. The face the host does
/// register is `"default"` (`crysirror-launch` `load_fonts`), which is what
/// every engine's adapter text names; the retail title face itself stays
/// unproven. An empty face is never an option: the
/// shared state rejects it (`invalid: text style`,
/// `crysirror_core::state::SceneState::apply_batch`) and no service
/// substitutes a face.
pub const TEXT_FACE: &str = "default";

/// A frame boundary between the boot script and the scene flow.
const LOAD_EXSCRIPT: u32 = 0;
const OUTPUT_DATA: u32 = 1;
const INPUT_DATA: u32 = 2;
/// The shared VM reports exhausted instruction budget as an error; the adapter
/// turns it into [`VmYield::BudgetExhausted`] so the host keeps the tick.
const BUDGET_ERROR: &str = "instruction budget exhausted";

// Register-file dword indices (ctx+0x00..0x3C). The first eight dwords are the
// x86 registers in pushal order (entry thunk 0x757A34); the string
// instructions use r10/r11 as their ESI/EDI cursors (design §02.10.5, handler
// 0x754950).
const EAX: usize = 0;
const ECX: usize = 1;
const EDX: usize = 2;
const EBX: usize = 3;
const STACK_POINTER: usize = 4;
const EBP: usize = 5;
const ESI: usize = 6;
const EDI: usize = 7;
const STRING_SOURCE: usize = 10;
const STRING_TARGET: usize = 11;
const REGISTER_FILE: usize = 16;

// x86 EFLAGS bits the record machine models (ctx+0x50).
const FLAG_CF: u32 = 0x1;
const FLAG_PF: u32 = 0x4;
const FLAG_AF: u32 = 0x10;
const FLAG_ZF: u32 = 0x40;
const FLAG_SF: u32 = 0x80;
const FLAG_DF: u32 = 0x400;
const FLAG_OF: u32 = 0x800;

/// Machine configuration. Serialised from a client spec, so unknown keys are
/// refused rather than ignored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// BSA volumes in mount order, asset-root relative. When the boot volume
    /// `data/embed.bsa` is listed its `boot.lua` runs first; the programs of
    /// 2014 to 2020 have no Lua and ship no such volume.
    pub archives: Vec<String>,
    /// Native canvas extent.
    pub canvas: [u32; 2],
}

impl Config {
    fn uses_data_dir(&self) -> bool {
        self.archives
            .iter()
            .any(|archive| archive.starts_with("data/"))
    }

    fn find_volume(&self, filename: &str) -> Option<&str> {
        self.archives
            .iter()
            .find(|archive| {
                archive
                    .rsplit('/')
                    .next()
                    .is_some_and(|base| base.eq_ignore_ascii_case(filename))
            })
            .map(String::as_str)
    }

    pub fn script_pack(&self) -> &'static str {
        if self.uses_data_dir() {
            SCRIPT_PACK
        } else {
            crate::bootstrap::ROOT_SCRIPT_PACK
        }
    }

    pub fn boot_volume(&self) -> Option<&str> {
        let expected = if self.uses_data_dir() {
            BOOT_ARCHIVE
        } else {
            "embed.bsa"
        };
        self.archives
            .iter()
            .find(|archive| archive.eq_ignore_ascii_case(expected))
            .map(String::as_str)
    }

    pub fn graphics_archive(&self) -> &str {
        self.find_volume("Graphics.bsa").unwrap_or_else(|| {
            if self.uses_data_dir() {
                crate::title_scene::GRAPHICS_ARCHIVE
            } else {
                "Graphics.bsa"
            }
        })
    }

    pub fn config_archive(&self) -> &str {
        self.find_volume("define.bsa").unwrap_or_else(|| {
            if self.uses_data_dir() {
                crate::title_scene::CONFIG_ARCHIVE
            } else {
                "define.bsa"
            }
        })
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(!self.archives.is_empty(), "Bishop archive list is empty");
        for archive in &self.archives {
            let path = VfsPath::new(Mount::Asset, archive)?;
            ensure!(
                path.relative() == archive,
                "Bishop archive path `{archive}` is not canonical"
            );
        }
        ensure!(
            self.canvas.iter().all(|axis| (1..=8192).contains(axis)),
            "Bishop canvas dimensions {:?} are out of range",
            self.canvas
        );
        Ok(())
    }
}

/// One value the `0x12` mov stores, in the form its operand names.
///
/// The numeric width is the operand's `u32` (the sample writes `0xFFFFFFFF`
/// as the `-1` literal in 2,232 sites, so the value is signed). Source kind 5
/// is not a value form of its own: it reads the interpreter's `temp` file
/// (runtime kind 0x105, three dwords, `[obj+0x20]`), so a kind-5 mov stores
/// the integer its producer wrote (`CScript::Fetch` 0x44A090, mov handler
/// 0x44A359 reading `[temp+id*4]` at 0x44A3FB; `bsx-runtime-opcodes.tsv`,
/// design §02.10.9.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptValue {
    /// Source kind 0: a literal integer (`0xFFFFFFFF` is `-1`).
    Integer(i32),
    /// Source kind 1: an id in the descriptor 2/3 object-name table.
    Name(u32),
}

/// The `0x12` mov destination file.
///
/// Destination kinds measured on the sample: 2 = the one engine register
/// (`mov` sites: 0xd91 `-1`, 0x246d an integer), 3 = a descriptor 6/7 script
/// variable (ids 0..=167), 4 = an argument register 1..=4. The script-variable
/// file starts from the state the running engine was dumped with: cell 0
/// (`#day` in the sample) is `-1` and every other cell is `0`
/// ([`initial_variables`], runtime dump of the CScript variable array at
/// 0x3F82EA8). Argument registers and the engine register stay unset until a
/// mov writes them; an unset temp cell is likewise refused, never read as
/// zero.
#[derive(Clone, Debug, Default)]
struct ScriptStore {
    variables: Vec<Option<ScriptValue>>,
    registers: [Option<ScriptValue>; SCRIPT_ARGUMENT_REGISTERS],
    engine: Option<ScriptValue>,
}

/// The script-variable file's measured initial state.
///
/// The runtime dump of the title state (02.10, `image.run1.bin` companion
/// regions: the 168-dword array the CScript object points at, 0x3F82EA8)
/// reads `-1, 0, 0, …`: `#day` carries the new-game sentinel `-1` and every
/// other variable is zero. The program corroborates the zero half: its own
/// `init_variable` body deliberately leaves 8 variables untouched (including
/// `#idea`, which only ever steps with `0x1B`), so the engine must define
/// those cells before the first read. The dump does not say whether the
/// `-1` is attached to the first cell or to the name `#day`; the adapter
/// starts cell 0 at `-1`.
fn initial_variables(count: usize) -> Vec<Option<ScriptValue>> {
    let mut variables = vec![Some(ScriptValue::Integer(0)); count];
    if let Some(first) = variables.first_mut() {
        *first = Some(ScriptValue::Integer(-1));
    }
    variables
}

/// The argument-register count: `0x12` destination kind 4 ids span 1..=4.
const SCRIPT_ARGUMENT_REGISTERS: usize = 4;

/// The interpreter's `temp` file: three dwords (`[obj+0x20]`, runtime operand
/// kind 0x105). The 18-byte operators write `temp[destTemp]` (handler
/// 0x44A166 tail), the 12-byte step/value forms mirror into it (0x44A513,
/// 0x44A451, 0x44A5BE), and the jumps test `temp[0]` (0x44A10C/0x44A11A).
const TEMP_SLOTS: usize = 3;

/// The runtime operand kinds of the 18-byte operators (`u16` at +6 and +0xC;
/// `bsx-runtime-opcodes.tsv`, kind tables 0x44AC1C/0x44AC38): 0x100 immediate,
/// 0x102 engine cell, 0x103 script variable, 0x104 local stack, 0x105 temp,
/// 0x106 double array. The adapter models the three the sample's operator
/// sites carry (0x100, 0x103, 0x105); every other kind fails by name.
const OPERAND_IMMEDIATE: u16 = 0x100;
const OPERAND_VARIABLE: u16 = 0x103;
const OPERAND_TEMP: u16 = 0x105;

/// One `boot.lua` save helper (design §02.10.10): the script's own
/// `StoreCommonData`/`RestoreCommonData` functions, which call the
/// `OutputData`/`InputData` bindings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveHelper {
    StoreCommon,
    RestoreCommon,
}

impl SaveHelper {
    /// The exact global name the shipped `boot.lua` declares.
    pub fn global(self) -> &'static str {
        match self {
            Self::StoreCommon => "StoreCommonData",
            Self::RestoreCommon => "RestoreCommonData",
        }
    }
}

/// The save operation a `boot.lua` helper requested. The binding records the
/// request; the adapter consumes it at the machine tick boundary, where the
/// scene is known and the store can be written or applied (design §02.10.10.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveRequest {
    Output { slot: u32 },
    Input { slot: u32 },
}

/// The machine's own tick.
/// It is the machine's own tick constant, not an observed engine rate.
pub const FRAME_MS: u64 = 16;

/// One `0x1E` playback: the named object's animation track.
///
/// The declared mapping (module § "Compact command mapping"): the track starts
/// at its first frame and is sampled by owner ticks against the document's
/// own clock. The engine's use of the trailing `continue` flag is not decoded,
/// so nothing loops; the playback holds its last frame and reports
/// [`EyecatchPlayback::finished`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EyecatchPlayback {
    object: String,
    mode: i32,
    track: Option<Arc<EyecatchTimeline>>,
    started_ms: u64,
    frame: u32,
    finished: bool,
}

impl EyecatchPlayback {
    /// The object name the `0x1E` name argument carried.
    pub fn object(&self) -> &str {
        &self.object
    }

    /// The `0x1E` second argument, recorded; what it selects is undecoded.
    pub fn mode(&self) -> i32 {
        self.mode
    }

    /// The mounted keyframe track, when the object has one.
    pub fn track(&self) -> Option<&EyecatchTimeline> {
        self.track.as_deref()
    }

    /// The timeline frame the playback is on.
    pub fn frame(&self) -> u32 {
        self.frame
    }

    /// True once the playback passes the track's last frame; it then holds.
    pub fn finished(&self) -> bool {
        self.finished
    }

    /// The `opacity` channel at the current frame, when the track has one.
    pub fn opacity(&self) -> Option<i64> {
        self.track.as_ref()?.opacity_at(self.frame)
    }

    /// The `pos` channel at the current frame, when the track has one.
    pub fn pos(&self) -> Option<(i64, i64)> {
        self.track.as_ref()?.pos_at(self.frame)
    }
}

/// One executed `0x27` commit or `0x35` wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimedCommand {
    /// The opcode (`0x27` or `0x35`).
    pub op: u8,
    /// The first argument: the transition id for `0x27`, the wait mode for
    /// `0x35`.
    pub mode: i32,
    /// The second argument, in tenths of a second.
    pub tenths: i32,
    /// When the transition or the wait is over, in host milliseconds.
    pub until_ms: u64,
}

/// The `0x12` mov form (design §02.10.6 calls it mov; the operand layout is
/// measured here over all 53,067 sample instances):
///
/// | Offset | Field |
/// | --- | --- |
/// | 0x00 | opcode `0x12` |
/// | 0x01..0x05 | zero in every instance |
/// | 0x06 | destination kind: 2 engine / 3 variable / 4 argument register |
/// | 0x07 | constant 1 in every instance (the kind's high byte: 0x01xx) |
/// | 0x08 | `u32` destination id |
/// | 0x0C | source kind: 0 integer / 1 name reference / 3 variable / 5 temp |
/// | 0x0D | constant 1 in every instance (the kind's high byte: 0x01xx) |
/// | 0x0E | `u32` source value |
const SCRIPT_MOV: u8 = 0x12;
const SCRIPT_MOV_DEST_KIND: usize = 6;
const SCRIPT_MOV_DEST_ID: usize = 8;
const SCRIPT_MOV_SOURCE_KIND: usize = 12;
const SCRIPT_MOV_SOURCE_VALUE: usize = 14;

/// The runtime 18-byte operator layout (`bsx-runtime-opcodes.tsv`): `u16`
/// opcode at +0, `u32 destTemp` at +2, first operand `u16 kind`/`u32 value` at
/// +6/+8, second at +0xC/+0xE. The `0x12` mov reads the same fields under its
/// own names (destination at +6/+8, source at +0xC/+0xE), and the constant
/// `1` bytes its layout recorded at +7/+0xD are the high halves of those
/// `u16` kinds (0x01xx).
const BINARY_FIRST_KIND: usize = 6;
const BINARY_FIRST_VALUE: usize = 8;
const BINARY_SECOND_KIND: usize = 0x0C;
const BINARY_SECOND_VALUE: usize = 0x0E;

/// The `0x08` guard opcode (see [`Machine::step_program`]).
const SCRIPT_GUARD: u8 = 0x08;
/// `0x07`: the same Fetch handler as [`SCRIPT_GUARD`] (dispatch table 0x44AB14
/// names 0x44A0D8 for both). The handler resolves the `u32` label operand to
/// its code offset, stores it at `CScript+0x1B4` and stores the byte
/// `opcode == 8` at `+0x1B8` (0x44A0E6..0x44A0F0); the `0x38` marker clears
/// both when execution reaches the named label (0x44AA89..0x44AA97). No
/// interpreter path reads `+0x1B8` (the only other references serialise it),
/// so the two forms have the same control effect: advance 5.
const SCRIPT_GUARD_ALIAS: u8 = 0x07;
/// `0x00`: the script-end form. Fetch handler 0x44A7CB calls 0x449F80, which
/// zeroes the variable array/stack pointer, clears the label/pending/guard
/// fields, destroys the queued select records and resumes the pc at the
/// label named by the UTF-16 constant `boot` (0x574604, lookup 0x44B280).
/// Handler 0x44A7CB returns 0, which the host loop 0x40E400 dispatches to
/// command index 0 (`vtable+0x114` = `CFreeSightControl`'s system-key handler
/// 0x40E1B0, a no-op for the post-message state). All 12 sample sites are the
/// last instruction of a scene body (`morning` ×4 and the eight `map_*`
/// bodies). Under the Game-scene policy the machine runs the measured reset;
/// outside it the form keeps the recorded halt.
const SCRIPT_END: u8 = 0x00;
/// `0x36`: the 5-byte replay host command. Fetch handler 0x44AA2D advances the
/// pc by 5 and returns 0x36, which the host loop dispatches to command index
/// 27 (0x40F354). That handler reads the `u32` operand at +1: a negative
/// operand calls the scene's `vtable+0x34` (0x40F35E); a non-negative operand
/// is a **label id**, resolved to its UTF-16 name by 0x403EC0 (`[script+0x60]`
/// entry `id`, name offset at `[entry+4]` into the `[script+0x64]` area; an id
/// outside the table resolves to the empty-string constant 0x574210) and
/// passed to `(scene+0x558)`'s `vtable+0x10` (0x40F36C) — a replay seek to the
/// named label. Measured: 82 of the 83 sample sites carry a label id in
/// 0x745–0x7D7, one (`scene_replay_end`@0x36cb4) carries `0xFFFFFFFF`.
const SCRIPT_REPLAY: u8 = 0x36;
/// `0x03 <label>`: unconditional goto to the label's marker entry.
const SCRIPT_GOTO: u8 = 0x03;
/// `0x09 <label>`: subroutine call; the next pc goes on the return stack.
const SCRIPT_CALL: u8 = 0x09;
/// `0x0A`: return to the address the last [`SCRIPT_CALL`] pushed.
const SCRIPT_RETURN: u8 = 0x0A;
/// `0x04 <offset>`: unconditional jump to a code-block offset.
const SCRIPT_JUMP: u8 = 0x04;
/// `0x05`/`0x06 <offset>`: conditional true/false jumps on `temp[0]`
/// (`0x44A10C`/`0x44A11A`). Outside the Game-scene execution policy they stay
/// the named stop, and inside it they execute
/// the runtime branch of design §02.10.9.6.
const SCRIPT_TRUE_JUMP: u8 = 0x05;
const SCRIPT_FALSE_JUMP: u8 = 0x06;
/// `0x1B`: the 12-byte unary step-up form. The runtime handler 0x44A513 adds
/// +1 to the target cell (`cmp byte [edi], 0x1b` at 0x44A559) and mirrors the
/// new value into `temp[destTemp]`; every sample site names a script variable
/// (kind 0x103; 218 sites, slot 1 = `#time`). Design §02.10.9.6.
const SCRIPT_TIMER_ADVANCE: u8 = 0x1B;
/// `0x1C`: the step-down twin of [`SCRIPT_TIMER_ADVANCE`] (handler 0x44A513,
/// −1 branch; one sample site).
const SCRIPT_TIMER_RETREAT: u8 = 0x1C;
/// `0x1A` / `0x3D`: the 12-byte unary value forms, `temp[d] = -a` (handler
/// 0x44A451, kind table 0x44ACFC) and `temp[d] = ~a` (0x44A5BE, 0x44AD2C).
/// No sample site; the forms are modelled only for the operand kinds the
/// corpus carries (0x100/0x103/0x105).
const SCRIPT_NEGATE: u8 = 0x1A;
const SCRIPT_NOT: u8 = 0x3D;
/// The comparison forms of the 18-byte operator family. The corpus fixes the
/// set: all 1,410 `0x05`/`0x06` sites are preceded by one of these (0x0F has
/// no sample site). The runtime opcode table 0x44AC98 maps them to
/// `setg`/`setl`/`setge`/`setle`/`setne`/`sete` (0x44A264..0x44A2CB), so the
/// directions are observed, not declared (design §02.10.9.6).
const SCRIPT_COMPARISONS: [u8; 6] = [0x0C, 0x0D, 0x0E, 0x0F, 0x10, 0x11];
/// `0x37 <name>`: the entry-body tail. Fetch handler 0x44AA64 advances one
/// byte; command 28 (0x40E489) resolves the staged name and hands it plus the
/// post-site pc to the scene dispatcher. The four engine-entry bodies hand off
/// to the adapter scene manager (design §02.10.8, `crate::entry`); every other
/// site is a recorded no-op inside the Game-scene execution policy (design
/// §02.10.9.6 keeps the compact-command declaration) and the named stop outside
/// it.
const SCRIPT_ENTRY_COMMAND: u8 = 0x37;
/// `0x1D`: display message. Its operands are measured (variant, message-table
/// index and, for a variant `>= 1` site, the speaker-name index), and the text
/// it names is the container's own 37,086-entry message pool, so the machine
/// executes it: the line reaches the shared text surface and waits for input.
const SCRIPT_MESSAGE: u8 = 0x1D;
/// The shared visual id of the game message line (the title scene owns its own
/// ids; the diagnostic line keeps [`crate::title_scene::DIAGNOSTIC_VISUAL_ID`]).
pub const MESSAGE_VISUAL_ID: u32 = 0x7100;
/// The shared visual id of the select menu this batch declares (option rows
/// with a cursor; see [`Machine::exec_select_end`]).
pub const SELECT_VISUAL_ID: u32 = 0x7101;
/// The shared visual id of the current line's speaker name (a variant `>= 1`
/// `0x1d` line carries one).
pub const SPEAKER_VISUAL_ID: u32 = 0x7102;
/// The shared visual id of the backlog (message-history) page.
pub const BACKLOG_VISUAL_ID: u32 = 0x7103;
/// The shared visual id of the auto/skip mode indicator.
pub const AUTO_STATUS_VISUAL_ID: u32 = 0x7104;
/// The shared visual id base of the Game-scene background layers. Layer 0
/// sits at z [`BACKGROUND_Z`], below the message text (z 0x2000), the speaker
/// (z 0x2100) and the select menu.
pub const BACKGROUND_VISUAL_BASE: u32 = 0x7000;
/// How many sprite layers one Game-scene background may publish.
pub const BACKGROUND_LAYER_LIMIT: usize = 16;
/// The image-resource id base the Game-scene background layers publish under.
const BACKGROUND_IMAGE_ID: u32 = 0x71000;
/// The background z: below every text layer of the Game scene.
pub const BACKGROUND_Z: i32 = 0x0100;
/// Lines one backlog page shows.
pub const BACKLOG_PAGE_LINES: usize = 8;
/// Message-history lines the machine keeps (oldest dropped first).
pub const HISTORY_LIMIT: usize = 512;
/// How long auto mode leaves one line on screen before advancing it.
pub const AUTO_ADVANCE_MS: u64 = 1_500;
/// `0x33 <slot> <value> <message>`: one option of the pending select menu.
/// The handler (0x44A680) stages the current `arg1`/`arg2` beside the three
/// operands into a 24-byte record (`0xFFFF 0xFFFF slot arg1 arg2 value
/// message`) and queues it on the script object (`+0x194`); every sample site
/// stages `arg1 = -2` and `arg2 = <value>` with the two `0x12` movs that
/// precede it (86/86 sites, both operands 1/2).
const SCRIPT_SELECT_OPTION: u8 = 0x33;
/// `0x34 <u32>`: closes the option block and runs the choice handler
/// (host command index 25, 0x40F21F). The operand is `-1` at all 43 sample
/// sites and is stored at script+0x1AC (0x44A9FF). The handler resolves the
/// picked option's record, writes the record's `value` into the API variable
/// id [`SELECTION_RESULT_ID`] (0x44B2F0 → 0x44B404/0x44B41D through the
/// container alias table entry `1000 → script variable 4`), and returns.
const SCRIPT_SELECT_END: u8 = 0x34;
/// The API variable id the select write-back targets; the container's alias
/// table maps it to the script variable the post-select comparison reads
/// (`#select_type`, slot 4 in the sample).
pub const SELECTION_RESULT_ID: u32 = 1000;
/// The `0x33` mode whose value is argument 2 instead of the second operand.
///
/// Argument 1 selects the form (`snskdl.exe` 0x44A74B..0x44A769): 0 and up make
/// the second operand a label the pick jumps to, -1 takes the value from
/// argument 2, and every other value (the sample stages -2) keeps the operand.
const SELECT_OPTION_MODE_STAGED: i32 = -1;
/// Safety valve on the return stack, not a claim about the engine: a script
/// that recurses this deep is treated as a defect instead of exhausting memory.
const RETURN_STACK_LIMIT: usize = 65_536;

/// One `0x1D` display-message line the script put on screen.
///
/// `index` is the message-table operand and [`MessageLine::translation_key`] is
/// the localization key the 09.1e extractor produces
/// (`bishop:bsxx.dat#msg:<index>`); `character` is the variant `>= 1` speaker
/// index into the descriptor 10/11 speaker table. `text` is the decoded UTF-16LE
/// body of the message pool — the script's own string, never an adapter
/// caption.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageLine {
    pub index: u32,
    pub variant: u8,
    pub character: Option<u32>,
    pub character_name: Option<String>,
    pub text: String,
    /// The code-block offset of the instruction that displayed the line.
    pub pc: u32,
}

impl MessageLine {
    /// The 09.4 translation key of this line.
    pub fn translation_key(&self) -> String {
        format!("{TRANSLATION_PREFIX}{}", self.index)
    }
}

/// One option registered by a `0x33` instruction.
///
/// `slot` is the instruction's first operand (a global option counter, 0..=85
/// across the sample), `value` the second operand (1 or 2 in every sampled
/// menu; the number the post-select `#select_type` comparison names), and
/// `message` the third operand — a message-pool index whose text is the
/// option label (measured: the 86 operands pair up into the game's choice
/// captions by message index (`bishop:bsxx.dat#msg:<index>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChoiceOption {
    pub slot: u32,
    pub value: u32,
    pub message: u32,
    pub text: String,
    /// The code offset a pick goes to, for an option that names a label.
    pub jump: Option<u32>,
}

impl ChoiceOption {
    /// The 09.4 translation key of the option label.
    pub fn translation_key(&self) -> String {
        format!("{TRANSLATION_PREFIX}{}", self.message)
    }
}

/// The localization key prefix of one message-pool entry (09.1e/09.4).
pub const TRANSLATION_PREFIX: &str = "bishop:bsxx.dat#msg:";

/// One `0x00` script-end site: the code offset and the label whose body ended.
///
/// The `0x00` handler resets the script object and resumes at the `boot` label
/// (0x449F80 → 0x44B280 with the UTF-16 constant 0x574604). The record keeps
/// the site that ended; the strict face also leaves the pc on the byte and
/// halts, while the Game policy resumes at `boot`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptEnd {
    /// The label body the site belongs to (the greatest label entry at or
    /// before the pc; the engine's own `CScript+0x1B0` holds only the last
    /// `0x38` marker that ran). Empty when no label precedes the site.
    pub label: String,
    /// The code-block offset of the `0x00` instruction.
    pub pc: u32,
}

/// One `0x09` call frame: the return pc and the caller's label word.
///
/// Fetch handler 0x44A139 reads the target id operand and calls 0x44BD30 with
/// the post-call pc; that helper stores the pc at `[stack+sp]`, then stores
/// `CScript+0x1B0` (the caller's label word) at `[stack+sp+1]`, then sets the
/// pc to the target label entry. The `0x0A` return (0x44A14F → 0x44B230) pops
/// the label word back into `+0x1B0` **before** it pops the pc, so the label
/// word follows the caller across every call and return.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CallFrame {
    /// The pc the return resumes at (`site + 5`).
    pc: usize,
    /// The caller's `CScript+0x1B0` at the call. `None` when the frame was
    /// restored from a rewritten save: schema 1 carries return addresses only.
    label: Option<u32>,
}

/// The Bishop machine over the shared Lua VM: `boot.lua` first, then the
/// `BSXScript 3.3` bytecode program (production) or the Enigma record program
/// (the [`Machine::with_record_program`] seam).
///
/// Nothing runs in [`Machine::new`]: the first [`Machine::step`] mounts the boot
/// volume through the shared `FormatRegistry`, runs `boot.lua` in [`DIALECT`],
/// and opens the program, so two boots of the same inputs reach the same state.
pub struct Machine {
    client: ClientId,
    config: Config,
    lua: Lua,
    /// `LoadExScript` requests in call order.
    chain: Vec<String>,
    /// The six rewritten units: load state and per-unit state.
    units: Units,
    /// `LoadExScript` entry tables, one per loaded unit (same table across
    /// loads, so a second `LoadExScript` is idempotent).
    unit_tables: BTreeMap<Unit, TableRef>,
    /// The production `bishop-bsx-3.3` program opened at boot.
    program: Option<Arc<BsxProgram>>,
    /// The Enigma record program installed through
    /// [`Machine::with_record_program`]; when present it is the post-boot
    /// stream instead of `data/bsxx.dat`.
    record_program: Option<Arc<[u8]>>,
    /// Byte offset of the next instruction/record inside the active stream.
    pc: usize,
    booted: bool,
    halted: bool,
    core: Core,
    /// The label word `CScript+0x1B0`: the operand of the last executed `0x38`
    /// marker (or the entry selected by [`Machine::enter`]), restored from the
    /// call frame by `0x0A` and cleared by the `0x00` reset.
    current_label: Option<u32>,
    /// The `0x12` mov destination file: the 168 script variables of the
    /// descriptor 6/7 table, the argument registers 1–4 and the one engine
    /// register. Sized from the program when it opens.
    script: ScriptStore,
    /// Call frames pushed by `0x09` calls, popped by `0x0A` returns.
    return_stack: Vec<CallFrame>,
    /// A REP-prefixed string record stopped between iterations (budget or
    /// frame boundary); the cursors, the count and the condition live in the
    /// record machine, so the same record continues at the same pc.
    rep_pending: bool,
    /// Object→keyframe-track catalog installed through
    /// [`Machine::mount_eyecatch`]: the decoded `eyecatch_<object>.txt`
    /// documents of `define.bsa`. An object absent here has no track (a
    /// measured state: 18,209 object names, 15 documents).
    eyecatch_tracks: BTreeMap<String, Arc<EyecatchTimeline>>,
    /// The `0x1E` playback started by the script, advanced by owner ticks.
    eyecatch: Option<EyecatchPlayback>,
    /// The last `0x27` commit or `0x35` wait the script executed, for evidence.
    last_timed: Option<TimedCommand>,
    /// The deadline of the `0x35` wait the script is held by.
    timed_wait: Option<u64>,
    /// When the transition the last `0x27` started is over.
    transition_until: u64,
    /// The last `0x37` engine-entry handoff recorded by a step (02.10g): the
    /// current label names the entry body and the machine suspends at the
    /// site. Taken by the adapter's scene manager through
    /// [`Machine::take_entry_handoff`].
    handoff: Option<EntryHandoff>,
    /// The `0x00` script-end site the last step recorded. A script end halts
    /// the stream, so [`Machine::enter`] and a restored session clear it.
    script_end: Option<ScriptEnd>,
    /// The site of the recorded handoff, retained after the record is taken so
    /// [`Machine::advance_past_handoff`] can move the pc past the one-byte
    /// command.
    handoff_pc: Option<usize>,
    /// True from an entry-body handoff until [`Machine::advance_past_handoff`]
    /// or [`Machine::enter`]: the machine executes nothing and each step is a
    /// frame wait.
    suspended: bool,
    /// The last `0x1D` line the script displayed.
    message: Option<MessageLine>,
    /// True while that line waits for the player: the pc already sits on the
    /// next instruction, and the machine executes nothing until a confirm,
    /// direction or cancel key arrives.
    message_wait: bool,
    /// The displayed message history (backlog), oldest first. Bounded by
    /// [`HISTORY_LIMIT`]; it is adapter UI state, not script state, so a
    /// schema-1 save does not carry it.
    history: Vec<MessageLine>,
    /// True while the backlog page is drawn.
    backlog_open: bool,
    /// Lines scrolled back from the newest history entry.
    backlog_scroll: usize,
    /// The (end, length) page the backlog layer last drew, for redraw dedupe.
    backlog_drawn: Option<(usize, usize)>,
    /// Auto-advance mode (KEY_A): a waiting line advances after
    /// [`AUTO_ADVANCE_MS`].
    auto_advance: bool,
    /// Skip mode (CTRL): a waiting line advances on the next tick.
    skip: bool,
    /// Owner time the displayed line reached the screen (auto-advance base).
    message_shown_ms: u64,
    /// The auto/skip indicator text the status layer last drew.
    status_drawn: Option<String>,
    /// Whether the current line's speaker layer is on screen.
    speaker_drawn: bool,
    /// The options the `0x33` sites registered for the pending `0x34` menu.
    choices: Vec<ChoiceOption>,
    /// The highlighted option row while [`Machine::choice_wait`] holds.
    choice_focus: usize,
    /// True while the select menu waits for the player's pick: the pc already
    /// sits past the `0x34` instruction, and the machine executes nothing
    /// until a confirm arrives.
    choice_wait: bool,
    /// Whether the declared game text has started.
    text_started: bool,
    /// The Game-scene execution policy (design §02.10.9): when on, the
    /// operators of the game flow run their recovered runtime semantics.
    /// Off in Boot/Title and in every strict
    /// VM path, where the same operators keep their named refusal.
    game_execution: bool,
    /// The interpreter's `temp` file (runtime kind 0x105: three dwords at
    /// `[obj+0x20]`). Every 18-byte operator writes its result to
    /// `temp[destTemp]` and the 12-byte step/value forms mirror into it, so
    /// the file is the condition source the jumps read: `0x05` branches when
    /// `temp[0] != 0`, `0x06` when `temp[0] == 0` (0x44A10C/0x44A11A). An
    /// unwritten cell is `None`; a consumer over one is refused by name,
    /// never read as zero.
    temp: [Option<i32>; TEMP_SLOTS],
    /// One note per declared-semantics site: the operator, its site and what
    /// the rewrite did. Kept in execution order for diagnostics.
    execution_notes: Vec<String>,
    /// The sites a note was already recorded for (once per site).
    noted_sites: BTreeSet<(u8, u32)>,
    /// Save operations the boot script's `OutputData`/`InputData` bindings
    /// recorded (design §02.10.10). The adapter consumes them at the tick
    /// boundary; a request recorded before the session booted is refused there
    /// instead of writing an empty session.
    save_requests: Vec<SaveRequest>,
    /// The BGM/SE/voice entry index of the mounted audio volumes and its
    /// visible miss log (07.1). Empty until the boot tick
    /// mounts the configured `*.bsa` audio volumes.
    audio: AudioCatalog,
    /// Which shared mixer channels the machine last started, in
    /// [`AudioRole::channel`] order. The guard exists so a native fade-to-stop
    /// can submit `SetAudioGain` only on a live channel (the shared model
    /// refuses a gain on an absent voice).
    audio_live: [bool; AUDIO_CHANNELS],
    /// The effect name `0x2E` loops; starting it again changes nothing.
    looping_effect: Option<String>,
    /// The lazily opened `data/Graphics.bsa` capability stream the Game-scene
    /// background objects (`0x1e` `bg*`) read through. `None` until the first
    /// background lookup; `graphics_missing` records a host without the volume
    /// so the lookup is not repeated.
    graphics: Option<Arc<BsaArchive>>,
    graphics_missing: bool,
    /// The Game-scene background object the last `0x1e` staged (`bg04001ab`,
    /// …) and the number of shared sprite layers it currently draws.
    background_object: Option<String>,
    background_layers: usize,
}

impl Machine {
    pub fn new(client: ClientId, config: Config) -> Result<Self> {
        config.validate()?;
        let mut lua = Lua::with_dialect(DIALECT);
        for (id, name) in [
            (LOAD_EXSCRIPT, "LoadExScript"),
            (OUTPUT_DATA, "OutputData"),
            (INPUT_DATA, "InputData"),
        ] {
            let function = lua.host_function(id);
            lua.set_global(name, function)?;
        }
        Ok(Self {
            client,
            config,
            lua,
            chain: Vec::new(),
            units: Units::default(),
            unit_tables: BTreeMap::new(),
            program: None,
            record_program: None,
            pc: 0,
            booted: false,
            halted: false,
            core: Core::default(),
            current_label: None,
            script: ScriptStore::default(),
            return_stack: Vec::new(),
            rep_pending: false,
            eyecatch_tracks: BTreeMap::new(),
            eyecatch: None,
            last_timed: None,
            timed_wait: None,
            transition_until: 0,
            handoff: None,
            script_end: None,
            handoff_pc: None,
            suspended: false,
            message: None,
            message_wait: false,
            history: Vec::new(),
            backlog_open: false,
            backlog_scroll: 0,
            backlog_drawn: None,
            auto_advance: false,
            skip: false,
            message_shown_ms: 0,
            status_drawn: None,
            speaker_drawn: false,
            choices: Vec::new(),
            choice_focus: 0,
            choice_wait: false,
            text_started: false,
            game_execution: false,
            temp: [None; TEMP_SLOTS],
            execution_notes: Vec::new(),
            noted_sites: BTreeSet::new(),
            save_requests: Vec::new(),
            audio: AudioCatalog::default(),
            audio_live: [false; AUDIO_CHANNELS],
            looping_effect: None,
            graphics: None,
            graphics_missing: false,
            background_object: None,
            background_layers: 0,
        })
    }

    /// A machine whose post-boot stream is an Enigma record program.
    ///
    /// Design §02.10.6 separates the two VMs: `data/bsxx.dat` is bytecode, and
    /// the 0x48-byte record program is the protection shell's statically
    /// resident start-up program inside the packed engine. The shipped record
    /// image is not extracted yet, so nothing in production installs one; the
    /// constructor is the landing seam for that image and keeps the 02.11
    /// catalogue executable on synthetic record streams.
    pub fn with_record_program(client: ClientId, config: Config, code: Vec<u8>) -> Result<Self> {
        let mut machine = Self::new(client, config)?;
        machine.record_program = Some(Arc::from(code));
        Ok(machine)
    }

    /// The dialect the scripts ran in.
    pub fn dialect(&self) -> Dialect {
        self.lua.dialect
    }

    /// A global of the running VM, for evidence and diagnostics.
    pub fn global(&self, name: &str) -> Value {
        self.lua.global(name)
    }

    /// The `LoadExScript` unit requests the boot script made, in call order.
    pub fn boot_chain(&self) -> &[String] {
        &self.chain
    }

    /// The six rewritten units: load state, scroll offset and info window.
    pub fn units(&self) -> &Units {
        &self.units
    }

    /// Byte offset of the next instruction/record inside the active stream.
    pub fn pc(&self) -> usize {
        self.pc
    }

    /// The decoded `bishop-bsx-3.3` program, once the machine booted on the
    /// production path.
    pub fn program(&self) -> Option<&BsxProgram> {
        self.program.as_deref()
    }

    /// The label of the last executed `0x38` marker (or the entry selected by
    /// [`Machine::enter`]); `0x0A` restores the caller's value from the call
    /// frame.
    pub fn current_label(&self) -> Option<u32> {
        self.current_label
    }

    /// One `0x12` destination script variable (descriptor 6/7 id), or `None`
    /// until the program writes it.
    pub fn script_variable(&self, id: u32) -> Option<ScriptValue> {
        self.script.variables.get(id as usize).copied().flatten()
    }

    /// One descriptor 6/7 script variable resolved by its name (`#day`,
    /// `#museum_cg_rate`, `@museum_state`, …). The table is the loaded
    /// program's own; an absent name returns `None`.
    pub fn script_variable_named(&self, name: &str) -> Option<ScriptValue> {
        let program = self.program.as_deref()?;
        let id = program
            .variables()
            .iter()
            .position(|entry| entry == name)? as u32;
        self.script_variable(id)
    }

    /// One `0x12` destination argument register (id 1..=4), or `None` until
    /// the program writes it.
    pub fn script_argument(&self, id: u32) -> Option<ScriptValue> {
        (1..=SCRIPT_ARGUMENT_REGISTERS as u32)
            .contains(&id)
            .then(|| self.script.registers[id as usize - 1])
            .flatten()
    }

    /// The `0x12` engine register (destination kind 2, the only id the sample
    /// uses), or `None` until the program writes it.
    pub fn script_engine(&self) -> Option<ScriptValue> {
        self.script.engine
    }

    /// The machine half of a rewritten save (design §02.10.10): the script
    /// store, program counter, current label, return stack, the `temp[0]`
    /// condition predicate, execution policy and displayed line, as schema v1
    /// carries them.
    ///
    /// The schema-1 `condition` field is `temp[0]`'s predicate: the only
    /// condition source the runtime has is the temp file, and a jump reads it
    /// as non-zero / zero (0x44A10C/0x44A11A). The exact cell value is not
    /// carried: every stop the save can be taken at sits on an instruction
    /// that refuses before consuming its operands (the 215 kind-5 reads and
    /// all 1,410 jumps directly follow their writer in code order), so the
    /// restored session repeats the same refusal with the same outcome.
    pub fn session_state(&self) -> Result<MachineSession> {
        ensure!(
            !self.choice_wait,
            "Bishop rewritten save cannot be taken while the select menu waits; the schema does \
             not carry the pending options"
        );
        let program = self.program.as_deref().context(
            "Bishop machine has no BSXScript program to snapshot; the rewritten save needs the \
             booted session",
        )?;
        let label_name = self
            .current_label
            .and_then(|id| program.label(id))
            .map(|label| label.name.clone());
        Ok(MachineSession {
            pc: self.pc as u64,
            label: self.current_label,
            label_name,
            variables: self.script.variables.clone(),
            registers: self.script.registers.to_vec(),
            engine: self.script.engine,
            return_stack: self
                .return_stack
                .iter()
                .map(|frame| frame.pc as u64)
                .collect(),
            condition: self.temp[0].map(|value| value != 0),
            game_execution: self.game_execution,
            text_started: self.text_started,
            message: self.message.as_ref().map(SavedMessage::from_line),
            message_wait: self.message_wait,
        })
    }

    /// Restores one schema-1 machine session (design §02.10.10.2).
    ///
    /// Every field is validated against the freshly booted program *before*
    /// anything is written: the variable count must equal the descriptor 6/7
    /// table's, `pc` and every return address must be instruction boundaries,
    /// and a stored label id must name the stored label name. A snapshot that
    /// fails any check leaves the live session untouched and fails by name.
    pub fn restore_session_state(&mut self, session: &MachineSession) -> Result<()> {
        let program = self.program.as_deref().context(
            "Bishop machine has no BSXScript program to restore into; a rewritten save loads only \
             after the boot tick",
        )?;
        ensure!(
            session.variables.len() == program.variables().len(),
            "Bishop rewritten save carries {} script variables; the program's descriptor 6/7 table \
             has {}",
            session.variables.len(),
            program.variables().len()
        );
        ensure!(
            session.registers.len() == SCRIPT_ARGUMENT_REGISTERS,
            "Bishop rewritten save carries {} argument registers; the machine has \
             {SCRIPT_ARGUMENT_REGISTERS}",
            session.registers.len()
        );
        let code_len = program.code().len() as u64;
        ensure!(
            session.pc < code_len,
            "Bishop rewritten save pc 0x{:x} is outside the 0x{code_len:x}-byte code block",
            session.pc
        );
        let pc = session.pc as usize;
        program.instruction_at(pc as u32).with_context(|| {
            format!(
                "Bishop rewritten save pc 0x{:x} is not an instruction boundary",
                session.pc
            )
        })?;
        match session.label {
            Some(id) => {
                let label = program.label(id).with_context(|| {
                    format!(
                        "Bishop rewritten save names label {id}, outside the {}-label table",
                        program.labels().len()
                    )
                })?;
                if let Some(name) = &session.label_name {
                    ensure!(
                        &label.name == name,
                        "Bishop rewritten save label {id} is `{}`, not the stored `{name}`",
                        label.name
                    );
                }
            }
            None => ensure!(
                session.label_name.is_none(),
                "Bishop rewritten save names `{}` without a label id",
                session.label_name.as_deref().unwrap_or_default()
            ),
        }
        for address in &session.return_stack {
            ensure!(
                *address < code_len
                    && program.instruction_at(*address as u32).is_some(),
                "Bishop rewritten save return address 0x{address:x} is not an instruction \
                 boundary"
            );
        }
        if let Some(message) = &session.message {
            ensure!(
                u64::from(message.pc) < code_len,
                "Bishop rewritten save message pc 0x{:x} is outside the code block",
                message.pc
            );
        }

        let mut registers = [None; SCRIPT_ARGUMENT_REGISTERS];
        registers.copy_from_slice(&session.registers);
        self.script = ScriptStore {
            variables: session.variables.clone(),
            registers,
            engine: session.engine,
        };
        self.pc = pc;
        self.current_label = session.label;
        self.return_stack = session
            .return_stack
            .iter()
            .map(|address| CallFrame {
                pc: *address as usize,
                // Schema 1 carries the return addresses and nothing else, so a
                // restored frame's caller label is unknown rather than the
                // callee's: the next `0x0A` clears the word to `None`, which
                // the next `0x38` marker fills in again.
                label: None,
            })
            .collect();
        self.temp = [
            session.condition.map(|nonzero| if nonzero { 1 } else { 0 }),
            None,
            None,
        ];
        self.game_execution = session.game_execution;
        self.text_started = session.text_started;
        self.message = session.message.as_ref().map(SavedMessage::to_line);
        self.message_wait = session.message_wait;
        self.timed_wait = None;
        self.transition_until = 0;
        // The backlog and the auto/skip modes are adapter UI state the schema
        // does not carry: the restored line is the history, the modes start
        // off, and the speaker layer is not on screen until a line redraws it.
        self.history = self.message.clone().into_iter().collect();
        self.backlog_open = false;
        self.backlog_scroll = 0;
        self.backlog_drawn = None;
        self.auto_advance = false;
        self.skip = false;
        self.status_drawn = None;
        self.speaker_drawn = false;
        self.message_shown_ms = 0;
        // A restored session starts at the saved instruction, not at a
        // handoff site or a mid-record continuation the schema does not carry.
        self.halted = false;
        self.suspended = false;
        self.handoff = None;
        self.script_end = None;
        self.handoff_pc = None;
        self.rep_pending = false;
        self.eyecatch = None;
        self.last_timed = None;
        Ok(())
    }

    /// Runs one `boot.lua` save helper with the slot as its argument and
    /// returns the request the `OutputData`/`InputData` binding recorded.
    ///
    /// The helper is the script's own (`StoreCommonData`/`RestoreCommonData`
    /// from the shipped `boot.lua`), so the script-visible call surface stays
    /// the script's; the binding only records, and the adapter applies the
    /// store operation where the scene is known (design §02.10.10.3). A boot
    /// script without the helper fails by name instead of inventing the call.
    pub fn call_save_helper(
        &mut self,
        host: &mut dyn HostServices,
        helper: SaveHelper,
        slot: u32,
    ) -> Result<SaveRequest> {
        crate::save::rewrite_slot_path(slot)?;
        ensure!(
            self.booted,
            "Bishop {} can run only after the boot tick; the rewritten save needs a booted \
             session",
            helper.global()
        );
        ensure!(
            self.save_requests.is_empty(),
            "Bishop {} cannot run while an unconsumed script save request is queued",
            helper.global()
        );
        let function = self.lua.global(helper.global());
        if self.config.boot_volume().is_none() && !matches!(function, Value::Function(_)) {
            return Ok(match helper {
                SaveHelper::StoreCommon => SaveRequest::Output { slot },
                SaveHelper::RestoreCommon => SaveRequest::Input { slot },
            });
        }
        ensure!(
            matches!(function, Value::Function(_)),
            "Bishop boot script defines no `{}` global; the rewritten save calls the script's own \
             save helper instead of inventing one",
            helper.global()
        );
        let client = self.client;
        let now = host.now_ms();
        let argument = Value::str(&slot.to_string());
        let run = {
            let Machine {
                lua,
                chain,
                units,
                unit_tables,
                save_requests,
                ..
            } = self;
            lua.budget = 100_000;
            let mut bridge = Bridge {
                chain,
                units,
                tables: unit_tables,
                save_requests,
                client,
                now,
                host,
            };
            lua.call(&function, vec![argument], &mut bridge)
        };
        run.with_context(|| format!("Bishop boot helper `{}`", helper.global()))?;
        ensure!(
            self.save_requests.len() == 1,
            "Bishop boot helper `{}` recorded {} save requests; exactly one OutputData/InputData \
             call is the helper contract",
            helper.global(),
            self.save_requests.len()
        );
        let request = self.save_requests.remove(0);
        let expected = match helper {
            SaveHelper::StoreCommon => SaveRequest::Output { slot },
            SaveHelper::RestoreCommon => SaveRequest::Input { slot },
        };
        ensure!(
            request == expected,
            "Bishop boot helper `{}` recorded {request:?}, not {expected:?}",
            helper.global()
        );
        Ok(request)
    }

    /// Takes one save request the bindings recorded, once the session booted.
    /// Requests recorded before the boot completed are not surfaced: there was
    /// no session to save (the adapter refuses them by name at the tick).
    pub fn take_save_request(&mut self) -> Option<SaveRequest> {
        if !self.booted || self.save_requests.is_empty() {
            return None;
        }
        Some(self.save_requests.remove(0))
    }

    /// Records one `OutputData`/`InputData` call made through the native-call
    /// seam ([`crate::system::call_native`]).
    ///
    /// The same slot contract the live binding applies (`save_slot_argument`):
    /// the helper's caller-supplied stream handle is the slot, an integer or
    /// decimal string `0..=26`, and the second argument (the script's data
    /// table, recorded and not interpreted) must be present. A request recorded
    /// before the session boots is refused by the adapter at the tick boundary,
    /// exactly like one recorded by the script.
    pub fn record_save_binding(&mut self, output: bool, args: &[Value]) -> Result<()> {
        let name = if output { "OutputData" } else { "InputData" };
        let slot = save_slot_argument(args.first())?;
        ensure!(
            args.get(1).is_some(),
            "Bishop {name} expects the script's data table as its second argument; the rewritten \
             save records the call and does not interpret the table"
        );
        self.save_requests.push(if output {
            SaveRequest::Output { slot }
        } else {
            SaveRequest::Input { slot }
        });
        Ok(())
    }

    /// Installs one decoded `eyecatch_<object>.txt` timeline under its object
    /// name (`black`, `warning`, …), the key the `0x1E` name argument carries.
    ///
    /// The catalog lives outside the program: nothing in `data/bsxx.dat` names
    /// a `define.bsa` mount, so the adapter mounts the 15 documents and this
    /// seam is how they reach the machine. An object without a mounted track
    /// plays with no keyframes (measured state: 18,209 object names, 15
    /// timelines).
    pub fn mount_eyecatch(&mut self, object: &str, timeline: EyecatchTimeline) {
        self.eyecatch_tracks
            .insert(object.to_string(), Arc::new(timeline));
    }

    /// The `0x1E` playback the script started, with its sampled channels.
    pub fn eyecatch(&self) -> Option<&EyecatchPlayback> {
        self.eyecatch.as_ref()
    }

    /// The last `0x27` commit or `0x35` wait the script executed.
    pub fn last_timed(&self) -> Option<TimedCommand> {
        self.last_timed
    }

    /// The last `0x1D` line the script displayed, for evidence and diagnostics.
    pub fn message(&self) -> Option<&MessageLine> {
        self.message.as_ref()
    }

    /// Whether the displayed line is waiting for the player.
    pub fn message_wait(&self) -> bool {
        self.message_wait
    }

    /// The displayed message history (backlog), oldest first.
    pub fn history(&self) -> &[MessageLine] {
        &self.history
    }

    /// Whether the backlog page is open.
    pub fn backlog_open(&self) -> bool {
        self.backlog_open
    }

    /// Whether auto-advance mode is on.
    pub fn auto_advance(&self) -> bool {
        self.auto_advance
    }

    /// Whether skip mode is on.
    pub fn skip_mode(&self) -> bool {
        self.skip
    }

    /// The options the `0x33` sites registered for the pending menu.
    pub fn choices(&self) -> &[ChoiceOption] {
        &self.choices
    }

    /// The highlighted option row while [`Machine::choice_wait`] holds.
    pub fn choice_focus(&self) -> usize {
        self.choice_focus
    }

    /// Whether the select menu is waiting for the player's pick.
    pub fn choice_wait(&self) -> bool {
        self.choice_wait
    }

    /// Whether the declared game text has started.
    pub fn text_started(&self) -> bool {
        self.text_started
    }

    /// Turns on the Game-scene execution policy (design §02.10.9).
    ///
    /// The true operator semantics the runtime dump recovered (design
    /// §02.10.9.6: `0x1B`/`0x1C` step, the six comparison forms, the
    /// arithmetic/logic family, `0x1A`/`0x3D`, and `temp[0]` jumps) apply
    /// only while the machine advances the Game scene's flow. The
    /// boot/title/entry paths and every strict VM test keep the named
    /// refusals.
    pub fn begin_game_execution(&mut self) -> Result<()> {
        ensure!(
            self.booted,
            "Bishop machine cannot start the Game-scene execution policy before the boot tick"
        );
        self.game_execution = true;
        Ok(())
    }

    /// Whether the Game-scene execution policy is on.
    pub fn game_execution(&self) -> bool {
        self.game_execution
    }

    /// The declared-semantics notes, one per site, in execution order.
    pub fn execution_notes(&self) -> &[String] {
        &self.execution_notes
    }

    /// The mounted audio entry index and its miss log (07.1).
    pub fn audio(&self) -> &AudioCatalog {
        &self.audio
    }

    /// Whether the shared mixer channel was last started by an audio command.
    pub fn audio_channel_live(&self, channel: u32) -> bool {
        usize::try_from(channel)
            .ok()
            .and_then(|index| self.audio_live.get(index))
            .copied()
            .unwrap_or(false)
    }

    /// Stops all three audio families as one shared batch.
    ///
    /// The adapter calls this when a scene handoff leaves the script audio
    /// behind (Title) and when a rewritten save replaces the session, so a
    /// channel started by the previous scene does not keep playing over the
    /// next one. The scene service accepts a stop on an empty channel.
    pub fn stop_all_audio(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let commands: Vec<Command> = AudioRole::ALL
            .iter()
            .map(|role| AudioCatalog::stop_command(*role))
            .collect();
        host.submit(self.client, &commands)
            .context("Bishop audio channel reset")?;
        self.audio_live = [false; AUDIO_CHANNELS];
        self.looping_effect = None;
        Ok(())
    }

    /// The Game-scene background object the script staged, if any.
    pub fn background(&self) -> Option<&str> {
        self.background_object.as_deref()
    }

    /// How many shared sprite layers the Game-scene background draws.
    pub fn background_layers(&self) -> usize {
        self.background_layers
    }

    /// Opens `data/Graphics.bsa` once as a capability stream.
    ///
    /// The streaming `ClientStorage::open_read` path is preferred (the retail
    /// volume is 231 MB, so entries are range-read through the host file and
    /// the volume is never materialised); an in-memory host without it falls
    /// back to `host.read`. A copy without the volume is `None` and is not
    /// retried.
    fn graphics_archive(
        &mut self,
        host: &mut dyn HostServices,
    ) -> Result<Option<Arc<BsaArchive>>> {
        if let Some(archive) = &self.graphics {
            return Ok(Some(archive.clone()));
        }
        if self.graphics_missing {
            return Ok(None);
        }
        let name = self.config.graphics_archive();
        let path = VfsPath::new(Mount::Asset, name)?;
        let stream = host
            .storage(self.client)
            .and_then(|storage| storage.open_read(&path));
        let reader: Arc<dyn AssetReader> = match stream {
            Ok(reader) => reader,
            Err(crysirror_core::Error::Unsupported(_)) => match host.read(self.client, &path) {
                Ok(bytes) => Arc::new(MemoryAssetReader(Arc::from(bytes))),
                Err(crysirror_core::Error::NotFound) => {
                    self.graphics_missing = true;
                    return Ok(None);
                }
                Err(error) => {
                    return Err(error).with_context(|| format!("Bishop asset `{name}`"));
                }
            },
            Err(crysirror_core::Error::NotFound) => {
                self.graphics_missing = true;
                return Ok(None);
            }
            Err(error) => return Err(error).with_context(|| format!("Bishop asset `{name}`")),
        };
        let context = DecodeContext::new(self.client);
        let archive = BsaArchive::open(reader, &context)
            .with_context(|| format!("Bishop `{name}` index"))?;
        let archive = Arc::new(archive);
        self.graphics = Some(archive.clone());
        Ok(Some(archive))
    }

    /// Records a decorative background diagnostic once per site.
    fn note_background(&mut self, instruction: &BsxInstruction, note: String) {
        self.note_once_keyed(instruction, "game scene", note);
    }

    /// Publishes decoded background layers as shared `Visual::Sprite` nodes
    /// (after `HostServices::publish_image_resource`), replacing the previous
    /// background's layers.
    fn publish_background(
        &mut self,
        host: &mut dyn HostServices,
        object: &str,
        asset: &str,
        surfaces: Vec<ImageSurface>,
    ) -> Result<()> {
        ensure!(
            !surfaces.is_empty(),
            "Bishop background `{object}` (`{asset}`) decoded no layers"
        );
        ensure!(
            surfaces.len() <= BACKGROUND_LAYER_LIMIT,
            "Bishop background `{object}` (`{asset}`) carries {} layers, beyond the \
             {BACKGROUND_LAYER_LIMIT}-layer publication limit",
            surfaces.len()
        );
        let canvas = Rect {
            x: 0,
            y: 0,
            width: CANVAS[0],
            height: CANVAS[1],
        };
        let count = surfaces.len();
        let mut commands = Vec::with_capacity(count + self.background_layers);
        for (layer, surface) in surfaces.into_iter().enumerate() {
            let image = RgbaImage::new(
                self.client,
                [surface.width, surface.height],
                Arc::from(surface.rgba),
            )?;
            let published = host
                .publish_image_resource(
                    self.client,
                    BACKGROUND_IMAGE_ID + layer as u32,
                    Arc::new(image),
                )
                .with_context(|| {
                    format!("Bishop background `{object}` (`{asset}`) layer {layer} publication")
                })?;
            commands.push(Command::PutVisual {
                id: BACKGROUND_VISUAL_BASE + layer as u32,
                node: VisualNode {
                    z: BACKGROUND_Z + layer as i32,
                    visual: Visual::Sprite(Sprite {
                        asset: published.path,
                        bounds: canvas,
                        tint: Color([0xFF, 0xFF, 0xFF, 0xFF]),
                    }),
                },
            });
        }
        for layer in count..self.background_layers {
            commands.push(Command::RemoveVisual {
                id: BACKGROUND_VISUAL_BASE + layer as u32,
            });
        }
        host.submit(self.client, &commands)
            .with_context(|| format!("Bishop background `{object}` (`{asset}`) draw"))?;
        self.background_object = Some(object.to_owned());
        self.background_layers = count;
        Ok(())
    }

    /// `0x1e(name, mode)` with a Game-scene background object (the measured
    /// `bg<5 digits><a|b><letter>` shape; `bsxx.cfg`'s `bg signature`/`sfx bg`
    /// rows): reads the object's `Graphics.bsa` `bg/<name>.bsg` entry (or the
    /// config's `sfx bg` substitute) and draws it as shared sprites. A volume
    /// or entry the copy does not carry is a recorded decorative note: the
    /// previous background stays on screen and the session continues.
    fn show_background(
        &mut self,
        host: &mut dyn HostServices,
        instruction: &BsxInstruction,
        object: &str,
    ) -> Result<()> {
        if self.background_object.as_deref() == Some(object) {
            return Ok(());
        }
        let archive = match self.graphics_archive(host) {
            Ok(Some(archive)) => archive,
            Ok(None) => {
                self.note_background(
                    instruction,
                    format!(
                        "background `{object}`: `{}` is not mounted, so the Game scene keeps its \
                         current backdrop",
                        self.config.graphics_archive()
                    ),
                );
                return Ok(());
            }
            Err(error) => {
                self.note_background(
                    instruction,
                    format!(
                        "background `{object}`: `{}` cannot be opened ({error:#}); the Game scene \
                         keeps its current backdrop",
                        self.config.graphics_archive()
                    ),
                );
                return Ok(());
            }
        };
        let mut candidates = vec![background_asset(object)];
        if let Some(fallback) = background_fallback_asset(object) {
            candidates.push(fallback);
        }
        let asset = candidates
            .into_iter()
            .find(|path| archive.entry(path).is_some());
        let Some(asset) = asset else {
            self.note_background(
                instruction,
                format!(
                    "background `{object}`: `{}` is not in the `{}` index (nor the bsxx.cfg \
                     `sfx bg` substitute); the Game scene keeps its current backdrop",
                    background_asset(object),
                    self.config.graphics_archive()
                ),
            );
            return Ok(());
        };
        match archive
            .read(&asset)
            .and_then(|bytes| decode_background(&bytes))
        {
            Ok(surfaces) => self.publish_background(host, object, &asset, surfaces),
            Err(error) => {
                self.note_background(
                    instruction,
                    format!(
                        "background `{object}` (`{asset}`) cannot be decoded ({error:#}); the \
                         Game scene keeps its current backdrop"
                    ),
                );
                Ok(())
            }
        }
    }

    /// Draws a real background when the Game scene shows a line before the
    /// script stages its first `0x1e` `bg*` object (the first lines of
    /// `L07_001`, or a session restored straight into Game text).
    ///
    /// The fallback is the first `bg/*.bsg` entry of the copy's `Graphics.bsa`
    /// index (else the title backdrop `system/title/title_base.bsg`): both are
    /// the copy's own images, never a black canvas, and the note records that
    /// the script has not chosen this background yet.
    fn ensure_background(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if self.background_layers > 0 {
            return Ok(());
        }
        let archive = match self.graphics_archive(host) {
            Ok(Some(archive)) => archive,
            _ => return Ok(()),
        };
        let asset = archive
            .index()
            .entries
            .iter()
            .find(|entry| entry.path.starts_with("bg/") && entry.path.ends_with(".bsg"))
            .map(|entry| entry.path.clone())
            .or_else(|| {
                archive
                    .entry(crate::title_scene::BACKGROUND_ASSET)
                    .map(|entry| entry.path.clone())
            });
        let Some(asset) = asset else {
            return Ok(());
        };
        let object = asset
            .strip_prefix("bg/")
            .and_then(|path| path.strip_suffix(".bsg"))
            .unwrap_or(asset.as_str())
            .to_owned();
        match archive
            .read(&asset)
            .and_then(|bytes| decode_background(&bytes))
        {
            Ok(surfaces) => {
                self.publish_background(host, &object, &asset, surfaces)?;
                if !self
                    .execution_notes
                    .iter()
                    .any(|note| note.contains("fallback background"))
                {
                    self.execution_notes.push(format!(
                        "fallback background `{object}` (`{asset}`): the script has not staged a \
                         `0x1e` bg object yet, so the Game scene draws the copy's own backdrop \
                         instead of a black canvas"
                    ));
                }
                Ok(())
            }
            Err(error) => {
                if !self
                    .execution_notes
                    .iter()
                    .any(|note| note.contains("fallback background"))
                {
                    self.execution_notes.push(format!(
                        "fallback background `{object}` (`{asset}`) cannot be decoded ({error:#}); \
                         the Game scene keeps its current backdrop"
                    ));
                }
                Ok(())
            }
        }
    }

    /// Starts the declared game text at the program's first display-message
    /// instruction and returns its code-block offset.
    ///
    /// This is a **declared rewrite**, not an observed engine behaviour
    /// (`entry rewrite` covers the entry choice,
    /// `game scene` this text start): the prologue label's own
    /// body carries no `0x1D` at all (measured), so the first line cannot come
    /// from executing `prologue` alone, and which story scene the engine
    /// selects after it is still the adapter's choice. The operator semantics
    /// the following flow meets are recovered from the runtime interpreter
    /// (design §02.10.9.6), but they settle the flow's arithmetic, not the
    /// retail scene selection. The measured anchor used instead is
    /// the program's first display-message instruction — the same site the
    /// message pool's entry 0 belongs to (sample: pc 0x37b35 in
    /// `L00_001_replay_begin`, `bishop:bsxx.dat#msg:0`).
    pub fn begin_declared_game_text(&mut self) -> Result<u32> {
        ensure!(
            !self.text_started,
            "Bishop declared game text already started; the retail flow selection stays undecoded, \
             so a restart would need a new decision"
        );
        let program = self.program.clone().context(
            "Bishop machine has no BSXScript program before boot",
        )?;
        let site = program.first_message_site().context(
            "Bishop BSXScript program carries no 0x1d display-message instruction; the declared \
             game text needs one",
        )?;
        self.pc = site as usize;
        self.halted = false;
        self.suspended = false;
        self.handoff = None;
        self.script_end = None;
        self.handoff_pc = None;
        self.message = None;
        self.message_wait = false;
        self.timed_wait = None;
        self.transition_until = 0;
        self.return_stack.clear();
        self.text_started = true;
        // The declared text start is a Game-scene path: the operators the
        // following flow meets run the recovered runtime semantics (design
        // §02.10.9.6). The switch is the one entry point, not a second write
        // of its flag.
        self.begin_game_execution()?;
        self.temp = [None; TEMP_SLOTS];
        Ok(site)
    }

    /// Resolves an engine entry by its exact label name.
    ///
    /// `title` and `opening` have zero label-edge references in the sample, so
    /// they are engine entries, not a static chain; the engine's own selection
    /// rule is undecoded and this adapter seam
    /// selects by the label's own name instead of inventing an id or an event.
    pub fn entry(&self, name: &str) -> Result<&BsxLabel> {
        let program = self.program.as_deref().context(
            "Bishop machine has no BSXScript program before boot",
        )?;
        program.label_named(name).with_context(|| {
            format!(
                "Bishop BSXScript program has no entry label `{name}`; the engine's entry-selection rule is undecoded, so the adapter selects by name"
            )
        })
    }

    /// Enters an engine entry label and returns its id.
    ///
    /// The program counter moves to the label's `0x38` marker; the next
    /// [`Machine::step`] executes the marker and then either the Game-scene
    /// execution policy (when [`Machine::begin_game_execution`] is on) or the
    /// named refusal of the first unproven instruction.
    pub fn enter(&mut self, name: &str) -> Result<u32> {
        ensure!(
            self.booted,
            "Bishop machine cannot enter `{name}` before the boot tick"
        );
        let label = self.entry(name)?.clone();
        self.pc = label.code_offset as usize;
        self.halted = false;
        self.current_label = Some(label.id);
        self.handoff = None;
        self.script_end = None;
        self.handoff_pc = None;
        self.suspended = false;
        // A fresh engine entry has no caller to return to, and no temp cell
        // carries across entries.
        self.return_stack.clear();
        self.temp = [None; TEMP_SLOTS];
        Ok(label.id)
    }

    /// Takes the entry-body handoff the last step recorded (02.10g), if any.
    ///
    /// The machine keeps the recorded site until [`Machine::advance_past_handoff`]
    /// or [`Machine::enter`], so taking the record does not resume anything.
    pub fn take_entry_handoff(&mut self) -> Option<EntryHandoff> {
        self.handoff.take()
    }

    /// The `0x00` script-end site the machine reached, if any.
    ///
    /// The end halts the stream (`Machine::halted`) and leaves the pc on the
    /// `0x00` byte; [`Machine::enter`] and a restored session clear the record.
    pub fn script_end(&self) -> Option<&ScriptEnd> {
        self.script_end.as_ref()
    }

    /// Whether an entry-body handoff suspended the machine at its site.
    pub fn suspended(&self) -> bool {
        self.suspended
    }

    /// Resumes after a recorded handoff: clears the suspension and moves the
    /// pc to the handoff's measured continuation (`site + 1`).
    ///
    /// Fetch handler 0x44AA64 increments `[script+8]` by one and returns the
    /// `0x37` opcode, and command 28 hands the resulting pc to the named scene
    /// dispatcher; a scene resumes the script there when it returns. Every
    /// entry body records that value, so any of the four may resume; the
    /// adapter decides when (on the title confirm for `title`, immediately for the `op` movie,
    /// never for the two `Open` scenes).
    pub fn advance_past_handoff(&mut self) -> Result<()> {
        let Some(pc) = self.handoff_pc else {
            bail!(
                "Bishop machine has no recorded entry handoff to advance past"
            );
        };
        let program = self.program.as_deref().context(
            "Bishop machine has no BSXScript program to advance the handoff in",
        )?;
        let Some(instruction) = program.instruction_at(pc as u32) else {
            bail!(
                "Bishop BSXScript handoff site 0x{pc:x} is not an instruction boundary"
            );
        };
        ensure!(
            instruction.op == SCRIPT_ENTRY_COMMAND,
            "Bishop BSXScript handoff site 0x{pc:x} holds opcode 0x{:02x}, not the 0x37 entry command",
            instruction.op
        );
        let continuation = pc as u32 + u32::from(instruction.length);
        self.pc = continuation as usize;
        self.suspended = false;
        self.handoff = None;
        self.handoff_pc = None;
        Ok(())
    }

    pub fn halted(&self) -> bool {
        self.halted
    }

    /// The sixteen-dword register file, for evidence and diagnostics.
    pub fn registers(&self) -> [u32; REGISTER_FILE] {
        self.core.registers
    }

    /// The virtual EFLAGS word (ctx+0x50), for evidence and diagnostics.
    pub fn flags(&self) -> u32 {
        self.core.flags
    }

    /// The configuration in force.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Advances one owner tick.
    ///
    /// `budget` is the instruction allowance: it becomes the shared VM's
    /// per-call instruction budget for `boot.lua`, and admission for the
    /// post-boot stream. One instruction, record, or iteration of a
    /// REP-prefixed string record, consumes one unit. Exhaustion is a yield,
    /// not an error.
    pub fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> Result<VmYield> {
        if self.halted {
            return Ok(VmYield::Halted);
        }
        // An entry-body handoff suspends the machine at the `0x37` site: the
        // pc does not advance and no instruction (not even the next label's
        // marker) executes.
        if self.suspended {
            return Ok(VmYield::WaitUntil(host.now_ms() + FRAME_MS));
        }
        let now = host.now_ms();
        // The text/UI surface consumes this frame first: the backlog page, the
        // auto/skip toggles and the wheel, all driven by the shared
        // `InputFrame` (07.4).
        if self.tick_ui(host, input)? {
            return Ok(VmYield::WaitUntil(now + FRAME_MS));
        }
        // A displayed line waits for the player: confirm, a direction or cancel
        // advances it, auto mode advances after [`AUTO_ADVANCE_MS`] and skip
        // mode on the next tick.
        if self.message_wait {
            let manual = message_advance(input);
            let automatic = self.skip
                || (self.auto_advance
                    && now >= self.message_shown_ms.saturating_add(AUTO_ADVANCE_MS));
            if !manual && !automatic {
                return Ok(VmYield::WaitUntil(now + FRAME_MS));
            }
            if manual {
                self.auto_advance = false;
                self.skip = false;
                self.draw_status(host)?;
            }
            self.message_wait = false;
        }
        // A `0x35` wait ends at its deadline or on a click: the engine's input
        // handlers move the deadline into the past (`snskdl.exe` 0x40BE95,
        // 0x40C6C6).
        if let Some(until) = self.timed_wait {
            let click = input.buttons_pressed & buttons::MOUSE_LEFT != 0;
            if now < until && !click && !message_advance(input) {
                return Ok(VmYield::WaitUntil(until.min(now + FRAME_MS)));
            }
            self.timed_wait = None;
        }
        // A select menu waits for the player: directions move the highlighted
        // row, a confirm writes the selection cell.
        if self.choice_wait && !self.advance_choice(host, input)? {
            return Ok(VmYield::WaitUntil(now + FRAME_MS));
        }
        // The rewritten units consume the owner tick: timed window expiry
        // first, then pointer input into a scroll-offset event. Before boot no
        // unit is loaded, so the call is a no-op.
        self.units.tick(self.client, input, now, host)?;
        // The message window consumes a scroll-bar offset as its backlog
        // position; the unit keeps the last event for diagnostics when no
        // history exists yet.
        if !self.history.is_empty() {
            if let Some(offset) = self.units.take_scroll_event() {
                self.open_backlog_at(offset, host)?;
                return Ok(VmYield::WaitUntil(now + FRAME_MS));
            }
        }
        // The `0x1E` playback samples its track against the same owner tick.
        self.advance_eyecatch(now);
        let budget = u64::from(budget);
        if !self.booted {
            if let Some(yielded) = self.boot(host, budget)? {
                return Ok(yielded);
            }
            return Ok(VmYield::WaitUntil(host.now_ms() + FRAME_MS));
        }
        if let Some(records) = self.record_program.clone() {
            return self.step_records(&records, host, budget);
        }
        let Some(program) = self.program.clone() else {
            bail!("Bishop machine booted without a program stream");
        };
        self.step_program(&program, host, now, budget)
    }

    /// Advances the `0x1E` playback to the frame the owner clock has reached.
    ///
    /// The track's own `fps` is the clock (`interval_ms`); a playback past the
    /// track's last frame holds that frame and reports `finished`. Nothing
    /// loops: the documents' `continue` flag is recorded but its engine use is
    /// not decoded.
    fn advance_eyecatch(&mut self, now: u64) {
        let Some(playback) = &mut self.eyecatch else {
            return;
        };
        let Some(track) = &playback.track else {
            return;
        };
        let interval = track.interval_ms().max(1);
        let elapsed = now.saturating_sub(playback.started_ms);
        let advanced = u32::try_from(elapsed / interval).unwrap_or(u32::MAX);
        let frame = track.begin.saturating_add(advanced);
        playback.frame = frame.min(track.end);
        playback.finished = frame >= track.end;
    }

    /// The text/UI input surface (07.4): auto/skip toggles, the backlog page
    /// and the wheel. Returns true when the frame is consumed by the backlog
    /// (the machine then executes nothing this tick).
    ///
    /// Mapping (declared; the native key table is unreadable): `KEY_A` toggles
    /// auto, `CTRL` toggles skip, `TAB` opens/closes the backlog, `PAGE_UP`/
    /// `WHEEL_UP` scroll one page back, `PAGE_DOWN`/`WHEEL_DOWN` one page
    /// forward, `ESCAPE`/`ENTER` close it. Wheel-up with a history closes and
    /// opens the backlog at the newest page.
    fn tick_ui(&mut self, host: &mut dyn HostServices, input: InputFrame) -> Result<bool> {
        let pressed = input.buttons_pressed;
        let mut toggled = false;
        if pressed & buttons::KEY_A != 0 {
            self.auto_advance = !self.auto_advance;
            toggled = true;
        }
        if pressed & buttons::CTRL != 0 {
            self.skip = !self.skip;
            toggled = true;
        }
        if toggled {
            self.draw_status(host)?;
        }
        if self.backlog_open {
            if pressed & (buttons::ESCAPE | buttons::ENTER | buttons::TAB) != 0 {
                self.close_backlog(host)?;
                return Ok(true);
            }
            let max = self.history.len().saturating_sub(1);
            let mut moved = false;
            if pressed & (buttons::PAGE_UP | buttons::WHEEL_UP) != 0 {
                self.backlog_scroll = (self.backlog_scroll + BACKLOG_PAGE_LINES).min(max);
                moved = true;
            }
            if pressed & (buttons::PAGE_DOWN | buttons::WHEEL_DOWN) != 0 {
                self.backlog_scroll = self.backlog_scroll.saturating_sub(BACKLOG_PAGE_LINES);
                moved = true;
            }
            if moved {
                self.draw_backlog(host)?;
            }
            return Ok(true);
        }
        if pressed & buttons::TAB != 0 {
            if !self.history.is_empty() {
                self.open_backlog(host)?;
            }
            return Ok(true);
        }
        if pressed & buttons::WHEEL_UP != 0 && !self.history.is_empty() {
            self.open_backlog(host)?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Opens the backlog at the newest page.
    fn open_backlog(&mut self, host: &mut dyn HostServices) -> Result<()> {
        self.backlog_open = true;
        self.backlog_drawn = None;
        self.draw_backlog(host)
    }

    /// Opens the backlog at the scroll-bar offset the message window received.
    fn open_backlog_at(&mut self, offset: i64, host: &mut dyn HostServices) -> Result<()> {
        let max = self.history.len().saturating_sub(1);
        let scroll = usize::try_from(offset.max(0)).unwrap_or(0).min(max);
        self.backlog_scroll = scroll;
        self.backlog_open = true;
        self.backlog_drawn = None;
        self.draw_backlog(host)
    }

    /// Closes the backlog and removes its layer.
    fn close_backlog(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if self.backlog_open {
            host.submit(
                self.client,
                &[Command::RemoveVisual {
                    id: BACKLOG_VISUAL_ID,
                }],
            )
            .context("Bishop backlog hides its page")?;
        }
        self.backlog_open = false;
        self.backlog_drawn = None;
        Ok(())
    }

    /// Draws the visible backlog page (the newest `BACKLOG_PAGE_LINES` lines
    /// ending at the scroll position).
    fn draw_backlog(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let end = self.history.len().saturating_sub(self.backlog_scroll);
        let start = end.saturating_sub(BACKLOG_PAGE_LINES);
        if end == 0 {
            return Ok(());
        }
        let key = (end, end - start);
        if self.backlog_drawn == Some(key) {
            return Ok(());
        }
        let mut text = format!(
            "记录 (backlog)  第 {}-{} 行 / 共 {} 行\n\n",
            start + 1,
            end,
            self.history.len()
        );
        for line in &self.history[start..end] {
            if let Some(speaker) = visible_speaker(line.character_name.as_deref()) {
                text.push_str(speaker);
                text.push_str("：");
            }
            text.push_str(&line.text);
            text.push('\n');
        }
        text.push_str("\nPAGE_UP/PAGE_DOWN · WHEEL · ESC 关闭");
        host.submit(
            self.client,
            &[Command::PutVisual {
                id: BACKLOG_VISUAL_ID,
                node: VisualNode {
                    z: 0x2F00,
                    visual: Visual::Text(TextRun {
                        text,
                        font: TEXT_FACE.to_owned(),
                        size_px: 24,
                        bounds: Rect {
                            x: 64,
                            y: 48,
                            width: 896,
                            height: 660,
                        },
                        color: Color([0xFF, 0xFF, 0xFF, 0xFF]),
                        layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
                    }),
                },
            }],
        )
        .context("Bishop backlog page")?;
        self.backlog_drawn = Some(key);
        Ok(())
    }

    /// The auto/skip indicator text currently in force.
    fn status_text(&self) -> Option<&'static str> {
        match (self.auto_advance, self.skip) {
            (false, false) => None,
            (true, false) => Some("AUTO"),
            (false, true) => Some("SKIP"),
            (true, true) => Some("AUTO  SKIP"),
        }
    }

    /// Publishes or removes the auto/skip indicator layer.
    fn draw_status(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let text = self.status_text();
        if self.status_drawn.as_deref() == text {
            return Ok(());
        }
        let command = match text {
            Some(text) => Command::PutVisual {
                id: AUTO_STATUS_VISUAL_ID,
                node: VisualNode {
                    z: 0x3100,
                    visual: Visual::Text(TextRun {
                        text: text.to_owned(),
                        font: TEXT_FACE.to_owned(),
                        size_px: 24,
                        bounds: Rect {
                            x: 760,
                            y: 16,
                            width: 240,
                            height: 40,
                        },
                        color: Color([0xFF, 0xE0, 0x60, 0xFF]),
                        layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
                    }),
                },
            },
            None => Command::RemoveVisual {
                id: AUTO_STATUS_VISUAL_ID,
            },
        };
        host.submit(self.client, &[command])
            .context("Bishop auto/skip indicator")?;
        self.status_drawn = text.map(str::to_owned);
        Ok(())
    }

    /// Removes every game-scene text layer and resets the adapter UI state.
    ///
    /// The adapter calls this when the Game scene ends (a return to Title), so
    /// a message, its speaker, a select menu, the backlog or the auto/skip
    /// indicator do not survive into the next scene. Audio is a separate reset
    /// ([`Machine::stop_all_audio`]) because the channels belong to the scene
    /// that started them.
    pub fn clear_game_visuals(&mut self, host: &mut dyn HostServices) -> Result<()> {
        self.message = None;
        self.message_wait = false;
        self.timed_wait = None;
        self.transition_until = 0;
        self.choices.clear();
        self.choice_focus = 0;
        self.choice_wait = false;
        self.history.clear();
        self.remove_text_layers(host)?;
        self.remove_background(host)
    }

    /// Removes the Game-scene background layers (the return-to-title route
    /// and the scene reset); the next Game scene draws its own.
    fn remove_background(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if self.background_layers > 0 {
            let commands: Vec<Command> = (0..self.background_layers)
                .map(|layer| Command::RemoveVisual {
                    id: BACKGROUND_VISUAL_BASE + layer as u32,
                })
                .collect();
            host.submit(self.client, &commands)
                .context("Bishop game background reset")?;
        }
        self.background_object = None;
        self.background_layers = 0;
        Ok(())
    }

    /// Removes the text layers but keeps the script's displayed line and
    /// pending select menu, then redraws them.
    ///
    /// A rewritten-save load uses this before replacing the session: a refused
    /// slot leaves the live scene visually coherent (the same line and menu are
    /// republished), while a successful load republishes its own saved line
    /// through [`Machine::redraw_message`].
    pub fn clear_scene_layers(&mut self, host: &mut dyn HostServices) -> Result<()> {
        self.remove_text_layers(host)?;
        self.redraw_message(host)?;
        if self.choice_wait {
            self.submit_choice_menu(host)?;
        }
        Ok(())
    }

    /// Republishes the current displayed line and its speaker after a layer
    /// reset (a restored save carries the line, not the layer).
    pub fn redraw_message(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if self.game_execution {
            self.ensure_background(host)?;
        }
        let Some(line) = self.message.clone() else {
            return Ok(());
        };
        let mut commands = vec![Command::PutVisual {
            id: MESSAGE_VISUAL_ID,
            node: VisualNode {
                z: 0x2000,
                visual: Visual::Text(TextRun {
                    text: line.text.clone(),
                    font: TEXT_FACE.to_owned(),
                    size_px: 28,
                    bounds: Rect {
                        x: 64,
                        y: 560,
                        width: 896,
                        height: 140,
                    },
                    color: Color([0xFF, 0xFF, 0xFF, 0xFF]),
                    layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
                }),
            },
        }];
        if let Some(speaker) = visible_speaker(line.character_name.as_deref()) {
            commands.push(Command::PutVisual {
                id: SPEAKER_VISUAL_ID,
                node: VisualNode {
                    z: 0x2100,
                    visual: Visual::Text(TextRun {
                        text: speaker.to_owned(),
                        font: TEXT_FACE.to_owned(),
                        size_px: 28,
                        bounds: Rect {
                            x: 64,
                            y: 500,
                            width: 400,
                            height: 48,
                        },
                        color: Color([0xFF, 0xE0, 0x60, 0xFF]),
                        layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
                    }),
                },
            });
            self.speaker_drawn = true;
        } else {
            self.speaker_drawn = false;
        }
        host.submit(self.client, &commands)
            .context("Bishop message redraw")?;
        Ok(())
    }

    /// The layer-only half of the resets: removes the five text layers, the
    /// units' layers and the transient backlog/auto/skip state.
    fn remove_text_layers(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let commands: Vec<Command> = [
            MESSAGE_VISUAL_ID,
            SPEAKER_VISUAL_ID,
            SELECT_VISUAL_ID,
            BACKLOG_VISUAL_ID,
            AUTO_STATUS_VISUAL_ID,
        ]
        .into_iter()
        .map(|id| Command::RemoveVisual { id })
        .collect();
        host.submit(self.client, &commands)
            .context("Bishop game text layers reset")?;
        self.units.clear_visuals(self.client, host)?;
        self.backlog_open = false;
        self.backlog_scroll = 0;
        self.backlog_drawn = None;
        self.auto_advance = false;
        self.skip = false;
        self.status_drawn = None;
        self.speaker_drawn = false;
        self.message_shown_ms = 0;
        Ok(())
    }

    /// Advances the Enigma record stream (the [`Machine::with_record_program`]
    /// seam). One record, or one REP iteration, consumes one budget unit.
    fn step_records(
        &mut self,
        code: &[u8],
        host: &mut dyn HostServices,
        budget: u64,
    ) -> Result<VmYield> {
        let records = code.len() / RECORD_LEN;
        if self.pc >= code.len() {
            self.halted = true;
            return Ok(VmYield::Halted);
        }
        if budget == 0 {
            return Ok(VmYield::BudgetExhausted);
        }
        let mut spent = 0u64;
        while spent < budget {
            if self.pc >= code.len() {
                self.halted = true;
                return Ok(VmYield::Halted);
            }
            let record = Record::decode(code, self.pc)?;
            let flow = if matches!(record.op, 0x60 | NATIVE_CALL) {
                self.step_native(&record, host)?
            } else {
                record.execute(&mut self.core, self.pc, &mut self.rep_pending)?
            };
            match flow {
                Flow::Next => {
                    self.pc += RECORD_LEN;
                    self.rep_pending = false;
                }
                Flow::Again => {}
                Flow::Jump(index) => {
                    ensure!(
                        (index as usize) < records,
                        "Bishop script pc 0x{:x}: jump target record {index} leaves the {records}-record stream",
                        self.pc
                    );
                    self.pc = index as usize * RECORD_LEN;
                    self.rep_pending = false;
                }
            }
            spent += 1;
        }
        Ok(VmYield::BudgetExhausted)
    }

    /// Advances the `BSXScript 3.3` bytecode program.
    ///
    /// Executed forms: the `0x38` label marker (records
    /// [`Machine::current_label`]), the `0x12` mov (writes the typed
    /// destination file, see [`ScriptStore`]), the `0x08` guard and its `0x07`
    /// alias (both advance; see [`Machine::exec_guard`]), the `0x00` script end
    /// (resets to label `boot` under the Game policy; records [`ScriptEnd`] and
    /// halts on the strict face; see [`Machine::exec_script_end`]), the
    /// transfers `0x03`/`0x09`/`0x0A`/`0x04` (goto/call/return/jump), the
    /// compact commands `0x1E` (start the named object's animation track) and
    /// `0x27`/`0x35` (transition commit and wait), the
    /// audio family `0x2C`–`0x31` (BGM/SE/voice play and stop through the
    /// shared `PlayAudio`/`StopAudio`/`SetAudioGain` commands, see
    /// [`Machine::exec_audio`]), `0x1D` (display message — its operands and
    /// its text source are both measured, so the line reaches the shared text
    /// surface and waits for input), and
    /// `0x37` inside the four engine-entry bodies as a recorded handoff that
    /// suspends the machine and records the scene name and its continuation
    /// (`crate::entry`).
    /// The remaining commands are refused by name with their measured argument
    /// registers. Every other opcode stops here by name with its code offset
    /// and `BSX semantics`; a refused instruction does not advance
    /// the program counter.
    ///
    /// Under the Game-scene execution policy ([`Machine::begin_game_execution`],
    /// design §02.10.9) the operators the game flow meets run their recovered
    /// runtime semantics (design §02.10.9.6): `0x1B`/`0x1C` step their script
    /// variable, the comparison forms (`0x0C`–`0x11`) set `temp[destTemp]` and
    /// the next `0x05`/`0x06` branches on `temp[0]`, the arithmetic/logic
    /// family (`0x13`–`0x19`/`0x3A`–`0x3C`) and `0x1A`/`0x3D` compute into
    /// the temp file, `0x36` records its replay operand and advances, and
    /// unread compact commands are recorded no-ops. Every
    /// executed definition records one note per site.
    /// Operators outside that table keep
    /// their named refusal in both policies.
    fn step_program(
        &mut self,
        program: &BsxProgram,
        host: &mut dyn HostServices,
        now: u64,
        budget: u64,
    ) -> Result<VmYield> {
        let code = program.code();
        if self.pc >= code.len() {
            self.halted = true;
            return Ok(VmYield::Halted);
        }
        if budget == 0 {
            return Ok(VmYield::BudgetExhausted);
        }
        let mut spent = 0u64;
        while spent < budget {
            if self.pc >= code.len() {
                self.halted = true;
                return Ok(VmYield::Halted);
            }
            let Some(instruction) = program.instruction_at(self.pc as u32) else {
                bail!(
                    "Bishop BSXScript pc 0x{:x} is not an instruction boundary (the decoder names every non-boundary label)",
                    self.pc
                );
            };
            match instruction.op {
                SCRIPT_END => {
                    self.exec_script_end(program, instruction)?;
                    if self.halted {
                        return Ok(VmYield::Halted);
                    }
                    // The Game policy resumed the pc at `boot`; keep steps
                    // moving this tick, exactly as the host loop re-enters
                    // Fetch after command 0.
                }
                MARKER => {
                    let Some(id) = program.instruction_operand(instruction) else {
                        bail!(
                            "Bishop BSXScript label marker at code offset 0x{:x} has no u32 operand (length {}), which the decoder admits only for the 0x38 form",
                            instruction.offset,
                            instruction.length
                        );
                    };
                    self.current_label = Some(id);
                    self.pc += instruction.length as usize;
                }
                SCRIPT_MOV => {
                    self.exec_mov(program, instruction)?;
                }
                SCRIPT_GUARD | SCRIPT_GUARD_ALIAS => {
                    self.exec_guard(instruction);
                }
                SCRIPT_GOTO => {
                    self.exec_goto(program, instruction)?;
                }
                SCRIPT_CALL => {
                    self.exec_call(program, instruction)?;
                }
                SCRIPT_RETURN => {
                    self.exec_return(instruction)?;
                }
                SCRIPT_JUMP => {
                    self.exec_jump(program, instruction)?;
                }
                0x1E => {
                    self.exec_eyecatch_start(program, host, instruction, now)?;
                }
                0x27 => {
                    return self.exec_commit(program, instruction, now);
                }
                0x35 => {
                    return self.exec_wait(program, host, instruction, now);
                }
                SCRIPT_MESSAGE => {
                    self.exec_message(program, host, instruction, now)?;
                    return Ok(VmYield::WaitUntil(now + FRAME_MS));
                }
                op if audio_command(op).is_some() => {
                    self.exec_audio(program, host, instruction)?;
                }
                SCRIPT_SELECT_OPTION if self.game_execution => {
                    self.exec_select_option(program, instruction)?;
                }
                SCRIPT_SELECT_END if self.game_execution => {
                    return self.exec_select_end(program, host, instruction, now);
                }
                SCRIPT_TRUE_JUMP | SCRIPT_FALSE_JUMP if self.game_execution => {
                    self.exec_game_jump(program, instruction)?;
                }
                SCRIPT_TIMER_ADVANCE | SCRIPT_TIMER_RETREAT if self.game_execution => {
                    self.exec_game_step(program, instruction)?;
                }
                SCRIPT_NEGATE | SCRIPT_NOT if self.game_execution => {
                    self.exec_game_unary(program, instruction)?;
                }
                op if self.game_execution && SCRIPT_COMPARISONS.contains(&op) => {
                    self.exec_game_compare(program, instruction)?;
                }
                op if self.game_execution && game_binary_operator(op) => {
                    self.exec_game_binary(program, instruction)?;
                }
                SCRIPT_ENTRY_COMMAND => {
                    if let Some((kind, name_id, name)) =
                        self.staged_scene(program, instruction)?
                    {
                        self.exec_entry_handoff(program, instruction, kind, name_id, name)?;
                        return Ok(VmYield::WaitUntil(now + FRAME_MS));
                    }
                    if self.game_execution {
                        self.exec_game_record(instruction)?;
                    } else {
                        return Err(unproven_instruction(program, instruction, &self.script));
                    }
                }
                op if self.game_execution && game_recorded_command(op) => {
                    self.exec_game_record(instruction)?;
                }
                SCRIPT_REPLAY if self.game_execution => {
                    self.exec_game_replay(program, instruction)?;
                }
                _ => return Err(unproven_instruction(program, instruction, &self.script)),
            }
            spent += 1;
        }
        Ok(VmYield::BudgetExhausted)
    }

    /// `0x1B`/`0x1C`: the 12-byte step forms — `temp[d] = ++var` / `--var`.
    ///
    /// Runtime evidence (design §02.10.9.6): handler 0x44A513 dispatches the
    /// operand kind (0x102–0x106) to the cell's address, adds +1 when the
    /// opcode byte is `0x1B` and −1 otherwise (`cmp byte [edi], 0x1b` /
    /// `add [cell], ecx` at 0x44A559), then mirrors the new cell into
    /// `temp[destTemp]` (`[edi+2]`). All 219 sample sites name a script
    /// variable (kind 0x103) and step with 32-bit wrapping. The variable file
    /// starts from the measured state ([`initial_variables`]), so a cell the
    /// program never writes reads as `0` (cell 0 as `-1`); a variable a
    /// restored session left absent, and any non-integer value, fails by
    /// name instead, and the note is recorded once per site.
    fn exec_game_step(&mut self, program: &BsxProgram, instruction: &BsxInstruction) -> Result<()> {
        let at = instruction.offset as usize;
        let op = instruction.op;
        let dest = result_slot(program, instruction)?;
        let kind = read_u16_at(program.code(), at + 6);
        ensure!(
            kind == OPERAND_VARIABLE,
            "Bishop BSXScript pc 0x{at:x}: 0x{op:02x} step form carries operand kind 0x{kind:03x}, not the measured script-variable kind 0x103"
        );
        let id = read_u32_at(program.code(), at + 8);
        let form = if op == SCRIPT_TIMER_ADVANCE {
            "0x1b timer form"
        } else {
            "0x1c step-down form"
        };
        let name = program
            .variable(id)
            .with_context(|| {
                format!(
                    "Bishop BSXScript pc 0x{at:x}: {form} names script variable {id} outside the {}-entry descriptor 6/7 table",
                    program.variables().len()
                )
            })?
            .to_owned();
        let current = self.script_integer(id as usize, program, at, form)?;
        let next = if op == SCRIPT_TIMER_ADVANCE {
            current.wrapping_add(1)
        } else {
            current.wrapping_sub(1)
        };
        self.script.variables[id as usize] = Some(ScriptValue::Integer(next));
        self.temp[dest] = Some(next);
        let verb = if op == SCRIPT_TIMER_ADVANCE {
            "timer advance"
        } else {
            "timer step down"
        };
        self.note_once(
            instruction,
            format!(
                "{verb}: script variable {id} `{name}` {current} -> {next}, temp[{dest}] = {next} (observed semantics, handler 0x44a513, design §02.10.9.6)"
            ),
        );
        self.pc += instruction.length as usize;
        Ok(())
    }

    /// One comparison form under the Game-scene execution policy.
    ///
    /// Runtime evidence (design §02.10.9.6): the shared handler 0x44A166
    /// loads both operands through the kind tables (0x44AC1C/0x44AC38), the
    /// opcode table 0x44AC98 dispatches `0x0C`–`0x11` to
    /// `setg`/`setl`/`setge`/`setle`/`setne`/`sete`
    /// (0x44A264..0x44A2CB), and the result 0/1 goes to `temp[destTemp]`
    /// (`[edi+2]`); the next `0x05`/`0x06` tests `temp[0]`
    /// (0x44A10C/0x44A11A). Operand kinds are the runtime kinds the corpus
    /// carries (0x100 integer, 0x103 script variable, 0x105 temp); anything
    /// else fails by name, as does an unset temp cell (the variable file is
    /// initialized, [`initial_variables`]).
    fn exec_game_compare(
        &mut self,
        program: &BsxProgram,
        instruction: &BsxInstruction,
    ) -> Result<()> {
        let at = instruction.offset as usize;
        let op = instruction.op;
        let dest = result_slot(program, instruction)?;
        let (a, a_text) = self.operator_operand(
            program,
            at,
            at + BINARY_FIRST_KIND,
            at + BINARY_FIRST_VALUE,
            &format!("comparison 0x{op:02x} operand 1"),
        )?;
        let (b, b_text) = self.operator_operand(
            program,
            at,
            at + BINARY_SECOND_KIND,
            at + BINARY_SECOND_VALUE,
            &format!("comparison 0x{op:02x} operand 2"),
        )?;
        let relation = comparison_relation(op);
        let condition = match relation {
            "==" => a == b,
            "!=" => a != b,
            ">=" => a >= b,
            ">" => a > b,
            "<=" => a <= b,
            "<" => a < b,
            other => unreachable!("observed comparison relation {other}"),
        };
        let flag = if condition { 1 } else { 0 };
        self.temp[dest] = Some(flag);
        self.note_once(
            instruction,
            format!(
                "comparison 0x{op:02x}: {a_text} {relation} {b_text} -> temp[{dest}] = {flag} (observed semantics, handler 0x44a166, design §02.10.9.6)"
            ),
        );
        self.pc += instruction.length as usize;
        Ok(())
    }

    /// One arithmetic/logic form under the Game-scene execution policy.
    ///
    /// Runtime evidence (design §02.10.9.6): the same shared handler 0x44A166
    /// loads both operands and the opcode table 0x44AC98 dispatches
    /// `0x13` or, `0x14` and, `0x15` add, `0x16` sub, `0x17` imul,
    /// `0x18` idiv quotient, `0x19` idiv remainder, `0x3A` xor, `0x3B` shl,
    /// `0x3C` sar (0x44A2D0..0x44A354), writing `temp[destTemp]`. The 32-bit
    /// x86 forms wrap; the shift count is `b & 31` (`shl`/`sar esi, cl`);
    /// `idiv` by zero and `i32::MIN / -1` raise #DE, which is not a script
    /// value, so both fail by name instead of inventing one.
    fn exec_game_binary(
        &mut self,
        program: &BsxProgram,
        instruction: &BsxInstruction,
    ) -> Result<()> {
        let at = instruction.offset as usize;
        let op = instruction.op;
        let dest = result_slot(program, instruction)?;
        let (a, a_text) = self.operator_operand(
            program,
            at,
            at + BINARY_FIRST_KIND,
            at + BINARY_FIRST_VALUE,
            &format!("operator 0x{op:02x} operand 1"),
        )?;
        let (b, b_text) = self.operator_operand(
            program,
            at,
            at + BINARY_SECOND_KIND,
            at + BINARY_SECOND_VALUE,
            &format!("operator 0x{op:02x} operand 2"),
        )?;
        let (value, name) = match op {
            0x13 => (a | b, "or"),
            0x14 => (a & b, "and"),
            0x15 => (a.wrapping_add(b), "add"),
            0x16 => (a.wrapping_sub(b), "sub"),
            0x17 => (a.wrapping_mul(b), "imul"),
            0x18 => (self.divide(a, b, at, op)?, "idiv quotient"),
            0x19 => (self.divide(a, b, at, op)?, "idiv remainder"),
            0x3A => (a ^ b, "xor"),
            0x3B => ((a as u32).wrapping_shl(b as u32) as i32, "shl"),
            0x3C => (a.wrapping_shr(b as u32), "sar"),
            other => unreachable!("0x{other:02x} is not an arithmetic operator"),
        };
        self.temp[dest] = Some(value);
        self.note_once(
            instruction,
            format!(
                "operator 0x{op:02x} {name}: {a_text}, {b_text} -> temp[{dest}] = {value} (observed semantics, handler 0x44a166, design §02.10.9.6)"
            ),
        );
        self.pc += instruction.length as usize;
        Ok(())
    }

    /// `0x1A`/`0x3D`: the 12-byte value forms — `temp[d] = -a` / `~a`
    /// (handlers 0x44A451/0x44A5BE, kind tables 0x44ACFC/0x44AD2C; design
    /// §02.10.9.6). No sample site exists, so only the operand kinds the
    /// corpus carries (0x100/0x103/0x105) are modelled; anything else fails
    /// by name.
    fn exec_game_unary(
        &mut self,
        program: &BsxProgram,
        instruction: &BsxInstruction,
    ) -> Result<()> {
        let at = instruction.offset as usize;
        let op = instruction.op;
        let dest = result_slot(program, instruction)?;
        let (a, a_text) = self.operator_operand(
            program,
            at,
            at + 6,
            at + 8,
            &format!("operator 0x{op:02x} operand"),
        )?;
        let (value, name) = if op == SCRIPT_NEGATE {
            (a.wrapping_neg(), "neg")
        } else {
            (!a, "not")
        };
        self.temp[dest] = Some(value);
        self.note_once(
            instruction,
            format!(
                "operator 0x{op:02x} {name}: {a_text} -> temp[{dest}] = {value} (observed semantics, handler 0x44a451/0x44a5be, design §02.10.9.6)"
            ),
        );
        self.pc += instruction.length as usize;
        Ok(())
    }

    /// One operand of an 18-byte (or 12-byte) operator, read through the
    /// runtime kind tables (kind `u16` at `kind_at`, value `u32` at
    /// `value_at`; design §02.10.9.6): 0x100 integer, 0x103 script variable,
    /// 0x105 temp. The other runtime kinds (0x102 engine cell, 0x104 local
    /// stack, 0x106 double array) carry no measured operator site and fail by
    /// name, as does an unset variable or temp cell — never read as zero.
    fn operator_operand(
        &self,
        program: &BsxProgram,
        at: usize,
        kind_at: usize,
        value_at: usize,
        form: &str,
    ) -> Result<(i32, String)> {
        let code = program.code();
        let kind = read_u16_at(code, kind_at);
        let value = read_u32_at(code, value_at);
        match kind {
            OPERAND_IMMEDIATE => Ok((value as i32, format!("integer {}", value as i32))),
            OPERAND_VARIABLE => {
                let id = value;
                let name = program
                    .variable(id)
                    .with_context(|| {
                        format!(
                            "Bishop BSXScript pc 0x{at:x}: {form} names script variable {id} outside the {}-entry descriptor 6/7 table",
                            program.variables().len()
                        )
                    })?
                    .to_owned();
                let integer = self.script_integer(id as usize, program, at, form)?;
                Ok((
                    integer,
                    format!("script variable {id} `{name}` = {integer}"),
                ))
            }
            OPERAND_TEMP => {
                let id = value as usize;
                ensure!(
                    id < TEMP_SLOTS,
                    "Bishop BSXScript pc 0x{at:x}: {form} reads temp[{id}], outside the {TEMP_SLOTS}-entry temp file the runtime carries (handler 0x44a166)"
                );
                let Some(integer) = self.temp[id] else {
                    bail!(
                        "Bishop BSXScript pc 0x{at:x}: {form} reads temp[{id}] before any executed instruction wrote it; the rewrite does not treat an unset cell as zero"
                    );
                };
                Ok((integer, format!("temp[{id}] = {integer}")))
            }
            other => bail!(
                "Bishop BSXScript pc 0x{at:x}: {form} carries operand kind 0x{other:03x}, not a measured operator form (0x100 integer, 0x103 script variable, 0x105 temp)"
            ),
        }
    }

    /// Native `idiv` for `0x18`/`0x19`: 32-bit signed division truncating
    /// toward zero, remainder with the dividend's sign. A zero divisor and
    /// `i32::MIN / -1` both raise #DE in the native handler (`cdq; idiv ecx`
    /// at 0x44A33B/0x44A33C), which has no script value, so both are refused
    /// by name.
    fn divide(&self, a: i32, b: i32, at: usize, op: u8) -> Result<i32> {
        ensure!(
            b != 0,
            "Bishop BSXScript pc 0x{at:x}: operator 0x{op:02x} divides {a} by zero; the native handler's `idiv` raises #DE (0x44a339/0x44a349), which is not a script value"
        );
        ensure!(
            !(a == i32::MIN && b == -1),
            "Bishop BSXScript pc 0x{at:x}: operator 0x{op:02x} overflows 32-bit `idiv` ({a} / {b}); the native handler raises #DE (0x44a339/0x44a349), which is not a script value"
        );
        Ok(if op == 0x18 { a / b } else { a % b })
    }

    /// `0x05`/`0x06 <offset>` under the Game-scene execution policy: branch
    /// on `temp[0]`.
    ///
    /// Runtime evidence (design §02.10.9.6): `0x05` jumps when
    /// `temp[0] != 0`, `0x06` when `temp[0] == 0` (0x44A10C/0x44A11A). The
    /// file is not consumed by the jump, and an unset `temp[0]` is refused by
    /// name — the rewrite never reads an unwritten cell as zero.
    fn exec_game_jump(&mut self, program: &BsxProgram, instruction: &BsxInstruction) -> Result<()> {
        let at = instruction.offset as usize;
        let form = if instruction.op == SCRIPT_TRUE_JUMP {
            "true"
        } else {
            "false"
        };
        let Some(value) = self.temp[0] else {
            bail!(
                "Bishop BSXScript pc 0x{at:x}: {form} jump 0x{:02x} reads temp[0], which no executed instruction wrote; the runtime branch tests temp[0] != 0 / == 0 and the rewrite does not treat an unset cell as zero",
                instruction.op
            );
        };
        let Some(target) = program.instruction_operand(instruction) else {
            bail!(
                "Bishop BSXScript condition jump at code offset 0x{at:x} has no u32 offset operand (length {})",
                instruction.length
            );
        };
        // The decoder validated the offset on an instruction boundary; keep
        // the check here so a hand-built stream cannot leave it.
        ensure!(
            program.instruction_at(target).is_some(),
            "Bishop BSXScript pc 0x{at:x}: condition jump target 0x{target:x} is not an instruction boundary"
        );
        let branch = if instruction.op == SCRIPT_TRUE_JUMP {
            value != 0
        } else {
            value == 0
        };
        if branch {
            self.pc = target as usize;
        } else {
            self.pc += instruction.length as usize;
        }
        Ok(())
    }

    /// `0x2C`–`0x31`: the BGM/SE/voice play/stop family, wired to the shared
    /// `Command::{PlayAudio, StopAudio, SetAudioGain}` surface (07.1).
    ///
    /// Measured over the whole sample: `0x2C` carries a BGM name in `arg2`
    /// (452 sites, `bgm04`…) and a constant `arg1 = 5`; its handler
    /// 0x40ED6F resolves the name through 0x403EA0, logs `BGM : %s` (the
    /// UTF-16 constant 0x5749AC), stores the name id at `scene+0x6C74` and
    /// scales `arg1` by 0.1 (0x57E9A8) before the selector call, so the
    /// integer is a fade-in in tenths of a second. `0x2D` clears the stored
    /// BGM id and scales its own argument the same way (213 sites, 5 or 10).
    /// `0x2E` names an SE (811 sites), `0x2F` stops the family with `-1`
    /// (474/474); `0x30` names a voice (1,432 sites, `03_03999_008`) and
    /// `0x31` stops it with `-1` (1,172 of 1,220; the other 48 stage a name).
    ///
    /// The declared parts (whole mapping evidence in the module § "Compact
    /// command mapping"): the native fade ramps have no shared timed ramp, so
    /// a BGM stop applies the fade target as one `SetAudioGain 0` before
    /// `StopAudio` only when the channel is live; a name that does not resolve
    /// to a mounted audio entry is a visible recorded miss, not a session stop
    /// (the shipped `sesys.bsa` carries only four system sounds while the
    /// script names `seNNNNN` entries that are not in the copy). The command
    /// advances in both execution policies: it is a resource operation, not a
    /// flow operator.
    fn exec_audio(
        &mut self,
        program: &BsxProgram,
        host: &mut dyn HostServices,
        instruction: &BsxInstruction,
    ) -> Result<()> {
        let at = instruction.offset as usize;
        let Some((role, action)) = audio_command(instruction.op) else {
            bail!(
                "Bishop BSXScript pc 0x{at:x}: opcode 0x{:02x} is not an audio command",
                instruction.op
            );
        };
        match action {
            AudioAction::Play => self.exec_audio_play(program, host, instruction, role)?,
            AudioAction::Stop => self.exec_audio_stop(program, host, instruction, role)?,
        }
        self.pc += instruction.length as usize;
        Ok(())
    }

    /// One audio start (`0x2C`/`0x2E`/`0x30`): resolve the staged name and
    /// submit its `PlayAudio` on the family channel. All three loop until
    /// stopped, except a BGM name with a leading `*` (module § "Audio family").
    fn exec_audio_play(
        &mut self,
        program: &BsxProgram,
        host: &mut dyn HostServices,
        instruction: &BsxInstruction,
        role: AudioRole,
    ) -> Result<()> {
        let at = instruction.offset as usize;
        let staged = self.audio_name_argument(program, instruction, role)?;
        let (name, looping) = match staged.strip_prefix('*') {
            Some(once) if role == AudioRole::Bgm => (once.to_owned(), false),
            _ => (staged, true),
        };
        if role == AudioRole::Se && self.looping_effect.as_deref() == Some(name.as_str()) {
            self.note_once_keyed(
                instruction,
                "audio",
                format!("SE `{name}` already loops; the engine starts nothing"),
            );
            return Ok(());
        }
        let fade_tenths = if role == AudioRole::Bgm {
            self.audio_integer_argument(1)
        } else {
            None
        };
        match self.audio.play_command(role, &name, looping) {
            Ok(command) => {
                let asset = match &command {
                    Command::PlayAudio { voice, .. } => voice.asset.relative().to_owned(),
                    _ => String::new(),
                };
                host.submit(self.client, &[command]).with_context(|| {
                    format!(
                        "Bishop {} play `{name}` at pc 0x{at:x}",
                        role.label()
                    )
                })?;
                self.mark_audio_live(role.channel(), true);
                if role == AudioRole::Se {
                    self.looping_effect = Some(name.clone());
                }
                let fade = fade_tenths.map_or_else(
                    || "none staged".to_string(),
                    |tenths| {
                        format!(
                            "native fade-in {tenths}/10 s (handler 0x40ed6f scales arg1 by 0.1 at \
                             0x57e9a8)"
                        )
                    },
                );
                self.note_once_keyed(
                    instruction,
                    "audio",
                    format!(
                        "{} `{name}` plays as `{asset}` on shared channel {} ({}; {fade}; the \
                         shared PlayAudio carries no timed ramp)",
                        role.label(),
                        role.channel(),
                        if looping { "looping" } else { "once" },
                    ),
                );
            }
            Err(error) => {
                // A missing entry is a visible miss: the flow keeps running and
                // the miss is recorded once per site and in the catalog.
                self.note_once_keyed(
                    instruction,
                    "audio",
                    format!(
                        "{} `{name}` does not play: {error:#}",
                        role.label()
                    ),
                );
            }
        }
        Ok(())
    }

    /// One audio stop (`0x2D`/`0x2F`/`0x31`): submit the family's
    /// `StopAudio`; a live BGM channel with a measured fade first receives the
    /// fade target as `SetAudioGain 0` (the shared surface has no timed ramp).
    fn exec_audio_stop(
        &mut self,
        program: &BsxProgram,
        host: &mut dyn HostServices,
        instruction: &BsxInstruction,
        role: AudioRole,
    ) -> Result<()> {
        let at = instruction.offset as usize;
        let argument = self.audio_argument_text(program, 1);
        let fade_tenths = if role == AudioRole::Bgm {
            self.audio_integer_argument(1).unwrap_or(0).max(0)
        } else {
            0
        };
        let mut commands = Vec::new();
        let mut fade_note = String::new();
        if fade_tenths > 0 && self.audio_channel_live(role.channel()) {
            commands.push(AudioCatalog::gain_command(role, 0)?);
            fade_note = format!(
                "; the native fade is {fade_tenths}/10 s (handler 0x40ee04 scales the argument by \
                 0.1 at 0x57e9a8), so the fade target is one SetAudioGain 0 before the stop"
            );
        }
        commands.push(AudioCatalog::stop_command(role));
        host.submit(self.client, &commands).with_context(|| {
            format!(
                "Bishop {} stop at pc 0x{at:x}",
                role.label()
            )
        })?;
        self.mark_audio_live(role.channel(), false);
        self.note_once_keyed(
            instruction,
            "audio",
            format!(
                "{} stop on shared channel {} (native 0x{:02x} argument {argument}{fade_note})",
                role.label(),
                role.channel(),
                instruction.op
            ),
        );
        Ok(())
    }

    /// The descriptor 2/3 name one audio play stages: `arg2` for BGM
    /// (`0x2C`), `arg1` for SE and voice.
    fn audio_name_argument(
        &self,
        program: &BsxProgram,
        instruction: &BsxInstruction,
        role: AudioRole,
    ) -> Result<String> {
        let at = instruction.offset as usize;
        let slot = if role == AudioRole::Bgm { 2usize } else { 1 };
        let Some(value) = self.script.registers[slot - 1] else {
            bail!(
                "Bishop BSXScript pc 0x{at:x}: {} play command 0x{:02x} stages no argument \
                 register {slot}; every sample site writes it with a 0x12 mov first",
                role.label(),
                instruction.op
            );
        };
        match value {
            ScriptValue::Name(id) => program
                .name(id)
                .map(str::to_owned)
                .with_context(|| {
                    format!(
                        "Bishop BSXScript pc 0x{at:x}: {} play command 0x{:02x} names object {id}, \
                         outside the {}-entry descriptor 2/3 table",
                        role.label(),
                        instruction.op,
                        program.names().len()
                    )
                }),
            ScriptValue::Integer(integer) => bail!(
                "Bishop BSXScript pc 0x{at:x}: {} play command 0x{:02x} carries integer \
                 {integer} in argument register {slot}, not a descriptor 2/3 name",
                role.label(),
                instruction.op
            ),
        }
    }

    /// One staged argument as diagnostic text (integer, resolved name or
    /// unset).
    fn audio_argument_text(&self, program: &BsxProgram, slot: usize) -> String {
        match self.script.registers.get(slot - 1).copied().flatten() {
            Some(ScriptValue::Integer(integer)) => integer.to_string(),
            Some(ScriptValue::Name(id)) => program
                .name(id)
                .map(|name| format!("name `{name}`"))
                .unwrap_or_else(|| format!("name[{id}]")),
            None => "<unset>".to_owned(),
        }
    }

    /// The integer staged in one argument register, when it holds one.
    fn audio_integer_argument(&self, slot: usize) -> Option<i32> {
        match self.script.registers.get(slot.checked_sub(1)?).copied().flatten() {
            Some(ScriptValue::Integer(integer)) => Some(integer),
            _ => None,
        }
    }

    /// Records whether a family channel was last started, for the fade guard.
    fn mark_audio_live(&mut self, channel: u32, live: bool) {
        if let Some(slot) = usize::try_from(channel)
            .ok()
            .and_then(|index| self.audio_live.get_mut(index))
        {
            *slot = live;
        }
        if channel == crate::audio::SE_CHANNEL && !live {
            self.looping_effect = None;
        }
    }

    /// An unread compact command under the Game-scene execution policy:
    /// record it once and advance, changing nothing.
    ///
    /// The runtime command table is recovered only at the opcode→handler /
    /// vtable level (dispatch 0x40F4E0 with the byte index 0x40F570; design
    /// §02.10.9.6 keeps the compact commands under the declaration — the
    /// runtime carries no per-command name table), so the rewrite neither
    /// writes a variable nor starts a resource from them. The note names the
    /// site and the measured arity; it is recorded once per site.
    fn exec_game_record(&mut self, instruction: &BsxInstruction) -> Result<()> {
        let arity = command_argument_count(instruction.op)
            .map_or_else(|| "unmeasured".to_string(), |count| count.to_string());
        self.note_once(
            instruction,
            format!(
                "recorded, not executed: compact command 0x{:02x} (measured arity {arity}); the command table is recovered only at the opcode→vtable level, and the declaration keeps this site (design §02.10.9.6)",
                instruction.op
            ),
        );
        self.pc += instruction.length as usize;
        Ok(())
    }

    /// Reads one script variable as an integer for the operator semantics.
    ///
    /// The boot-time variable file is initialized ([`initial_variables`]), so
    /// the absent-cell path is reachable only through a restored session that
    /// carries a null cell; it fails by name rather than reading zero, and a
    /// non-integer value does the same.
    fn script_integer(
        &self,
        id: usize,
        program: &BsxProgram,
        at: usize,
        form: &str,
    ) -> Result<i32> {
        let value = self.script.variables.get(id).copied().flatten();
        let name = program.variable(id as u32).unwrap_or("?");
        match value {
            Some(ScriptValue::Integer(value)) => Ok(value),
            Some(other) => bail!(
                "Bishop BSXScript pc 0x{at:x}: {form} reads script variable {id} `{name}`, which holds {other:?}, not an integer"
            ),
            None => bail!(
                "Bishop BSXScript pc 0x{at:x}: {form} reads script variable {id} `{name}` before any executed instruction wrote it; the rewrite does not treat an unset variable as zero"
            ),
        }
    }

    /// Records one declared-semantics note per site.
    fn note_once(&mut self, instruction: &BsxInstruction, note: String) {
        self.note_once_keyed(instruction, "game execution", note);
    }

    /// [`Machine::note_once`] with the gap the note belongs to (a script
    /// end is a bytecode-semantics fact, not a Game-scene policy one).
    fn note_once_keyed(&mut self, instruction: &BsxInstruction, key: &str, note: String) {
        if self
            .noted_sites
            .insert((instruction.op, instruction.offset))
        {
            self.execution_notes.push(format!(
                "pc 0x{:x}: {note} ({key})",
                instruction.offset
            ));
        }
    }

    /// `0x00`: the script-end form — reset the script to label `boot`.
    ///
    /// Fetch handler 0x44A7CB calls 0x449F80 and returns 0. 0x449F80 is not a
    /// bare re-initialisation: it zeroes the 168-cell variable array
    /// (`memset([script+0x40], 0, [script+0x44]*4)`), the stack pointer
    /// (`+0xC`), `+0xC0..+0xC8` and the 200-byte `+0xCC` block, sets the label
    /// (`+0x1B0`) to `-1`, the pending target (`+0x1B4`) and guard byte
    /// (`+0x1B8`) to 0, destroys the `+0x194` record vector through 0x44C0C0,
    /// then resolves the UTF-16 string `boot` at 0x574604 through 0x44B280
    /// (label-name lookup) and writes `[script+8] = label_table[index].entry`
    /// — the program counter resumes at the `boot` label. The host loop then
    /// dispatches command index 0 to `vtable+0x114`; that slot belongs to
    /// `CFreeSightControl` (RTTI 0x57636C → 0x59A26C) and 0x40E1B0 is its
    /// system-key handler, whose state gate (`[0x5A1900] & 0xF0`, game state
    /// in {1,3,4,9,8}) returns for the post-message state 0/2 the same
    /// command 3 set — the call carries no argument and is not the
    /// continuation.
    ///
    /// Under the Game-scene execution policy the rewrite runs the measured
    /// reset and resumes at `boot`; a program
    /// without that label fails by name. Outside the policy (Boot/Title and
    /// every strict VM path) the form keeps the recorded halt, so a synthetic
    /// fixture still stops at its site instead of re-entering `boot`. All 12
    /// sample sites are the last instruction of a scene body (`morning` ×4,
    /// the eight `map_*` bodies).
    fn exec_script_end(
        &mut self,
        program: &BsxProgram,
        instruction: &BsxInstruction,
    ) -> Result<()> {
        let label = program
            .label_at(instruction.offset)
            .map(|label| label.name.clone())
            .unwrap_or_default();
        if !self.game_execution {
            self.note_once_keyed(
                instruction,
                "BSX semantics",
                format!(
                    "script end: handler 0x44a7cb calls 0x449f80, which zeroes the variable array and stack pointer, clears the label/pending/guard fields and resumes the pc at label `boot` (0x44b280 lookup of the UTF-16 constant 0x574604); the strict face records the end of label `{label}` and halts at the site"
                ),
            );
            self.script_end = Some(ScriptEnd {
                label,
                pc: instruction.offset,
            });
            self.halted = true;
            return Ok(());
        }
        let boot = program.label_named("boot").with_context(|| {
            format!(
                "Bishop BSXScript pc 0x{:x}: 0x00 resets the script to label `boot` (0x449f80 resolves the UTF-16 constant 0x574604 through 0x44b280), but the program's {} labels carry no `boot` entry",
                instruction.offset,
                program.labels().len()
            )
        })?;
        let boot_pc = boot.code_offset;
        // The measured reset: 0x449F80 zeroes the variable array, the stack
        // pointer, +0xC0..+0xC8 and +0xCC..(200 bytes), sets the label to -1
        // and clears the pending target/guard byte; 0x44C0C0 destroys the
        // queued select records. The argument array itself is not memset; the
        // stack pointer reset makes it unreachable and the program writes a
        // slot before every read, so the rewrite clears its register file
        // rather than carrying stale values.
        for cell in &mut self.script.variables {
            *cell = Some(ScriptValue::Integer(0));
        }
        self.script.registers = [None; SCRIPT_ARGUMENT_REGISTERS];
        self.current_label = None;
        self.return_stack.clear();
        self.choices.clear();
        self.choice_focus = 0;
        self.choice_wait = false;
        self.message = None;
        self.message_wait = false;
        self.timed_wait = None;
        self.transition_until = 0;
        self.history.clear();
        self.backlog_open = false;
        self.backlog_scroll = 0;
        self.backlog_drawn = None;
        self.auto_advance = false;
        self.skip = false;
        self.status_drawn = None;
        self.speaker_drawn = false;
        self.message_shown_ms = 0;
        self.rep_pending = false;
        self.suspended = false;
        self.halted = false;
        // The declared-text bookkeeping re-arms with the reset: the session is
        // a fresh script run, not a continuation of the declared start.
        self.text_started = false;
        self.pc = boot_pc as usize;
        self.script_end = Some(ScriptEnd {
            label,
            pc: instruction.offset,
        });
        self.note_once_keyed(
            instruction,
            "BSX semantics",
            format!(
                "script end: handler 0x44a7cb calls 0x449f80 (variable array zeroed, stack pointer 0, label -1, pending/guard 0, select records destroyed) and resumes at label `boot` pc 0x{boot_pc:x} (0x44b280 lookup of the UTF-16 constant 0x574604); the host-loop vtable+0x114 call is CFreeSightControl's system-key handler 0x40e1b0, not the continuation"
            ),
        );
        Ok(())
    }

    /// `0x36`: the 5-byte replay host command under the Game-scene policy.
    ///
    /// Fetch handler 0x44AA2D advances 5 and returns 0x36; command index 27
    /// (0x40F354) reads the `u32` operand at +1. A negative operand calls the
    /// scene's `vtable+0x34` (0x40F35E). A non-negative operand is a label id:
    /// resolver 0x403EC0 reads the label table at `[script+0x60]`, takes the
    /// name offset from `[entry+4]` into the `[script+0x64]` UTF-16 name area
    /// (an id outside the table yields the empty-string constant 0x574210),
    /// and 0x40F36C passes that name to `(scene+0x558)`'s `vtable+0x10` — a
    /// replay seek to the named label. The rewrite has no scene object, so it
    /// records the site, the operand and the resolved label and advances,
    /// exactly like the other unexecuted compact commands.
    fn exec_game_replay(
        &mut self,
        program: &BsxProgram,
        instruction: &BsxInstruction,
    ) -> Result<()> {
        ensure!(
            instruction.length == 5,
            "Bishop BSXScript pc 0x{:x}: 0x36 carries length {}; the runtime handler 0x44aa2d advances exactly 5",
            instruction.offset,
            instruction.length
        );
        let operand = read_u32_at(program.code(), instruction.offset as usize + 1);
        let target = if (operand as i32) < 0 {
            "the negative operand calls the scene's vtable+0x34 (0x40f35e)".to_string()
        } else {
            let name = program
                .label(operand)
                .map(|label| format!("`{}`", label.name))
                .unwrap_or_else(|| {
                    "outside the label table, so 0x403ec0 resolves the empty-string constant 0x574210"
                        .to_string()
                });
            format!(
                "the non-negative operand is label id {operand} {name}, which (scene+0x558)'s vtable+0x10 receives as its name (resolver 0x403ec0, call 0x40f36c)"
            )
        };
        self.note_once(
            instruction,
            format!(
                "recorded, not executed: 0x36 replay host command with operand 0x{operand:08x}; Fetch handler 0x44aa2d advances 5 and host command 27 (0x40f354) has {target}, which the rewrite cannot execute without the scene object"
            ),
        );
        self.pc += instruction.length as usize;
        Ok(())
    }

    /// `0x1D`: display message — the one command whose operands and text source
    /// are both measured, so the machine executes it instead of refusing it.
    ///
    /// Measured layout (design §02.10.6, cross-checked with
    /// `crskycode/BSXScript_Tool`'s `OpcodeDisplayMessage` ⚠️): variant at +1,
    /// message-table index `u32` at +2, and for a variant `>= 1` site a speaker
    /// index `u32` at +6. The text is the container's own message pool entry
    /// (`bishop:bsxx.dat#msg:<index>`), decoded from UTF-16LE. The line is
    /// published through the shared text surface (`Visual::Text` with
    /// `SIMPLE_TEXT_LAYOUT`) and the machine waits for input; the pc advances
    /// past the instruction, so the next step starts at the following one.
    /// An unknown variant, an index outside the message table or an
    /// undecodable body fails by name — never a blank or fabricated line.
    fn exec_message(
        &mut self,
        program: &BsxProgram,
        host: &mut dyn HostServices,
        instruction: &BsxInstruction,
        now: u64,
    ) -> Result<()> {
        let operands = program.message_operands(instruction)?;
        let text = program.message(operands.message)?;
        let character_name = match operands.character {
            Some(id) => {
                let speaker = program.speaker(id).with_context(|| {
                    format!(
                        "Bishop BSXScript pc 0x{:x}: 0x1d speaker name {id} is outside the {}-entry descriptor 10/11 table",
                        instruction.offset,
                        program.speakers().len()
                    )
                })?;
                visible_speaker(Some(speaker)).map(str::to_owned)
            }
            None => None,
        };
        let line = MessageLine {
            index: operands.message,
            variant: operands.variant,
            character: operands.character,
            character_name,
            text,
            pc: instruction.offset,
        };
        // The play scene draws the copy's own backdrop under the line even
        // before the script stages its first `0x1e` `bg*` object
        // (`Machine::ensure_background`), so a scene frame is never black
        // text on an empty canvas.
        if self.game_execution {
            self.ensure_background(host)?;
        }
        let node = VisualNode {
            z: 0x2000,
            visual: Visual::Text(TextRun {
                text: line.text.clone(),
                font: TEXT_FACE.to_owned(),
                size_px: 28,
                bounds: Rect {
                    x: 64,
                    y: 560,
                    width: 896,
                    height: 140,
                },
                color: Color([0xFF, 0xFF, 0xFF, 0xFF]),
                layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
            }),
        };
        let mut commands = vec![Command::PutVisual {
            id: MESSAGE_VISUAL_ID,
            node,
        }];
        // The speaker name is its own shared text layer (the retail window has
        // a name box; the adapter owns its geometry). A line without a speaker
        // removes the previous name instead of leaving it over the new line.
        match &line.character_name {
            Some(speaker) => {
                commands.push(Command::PutVisual {
                    id: SPEAKER_VISUAL_ID,
                    node: VisualNode {
                        z: 0x2100,
                        visual: Visual::Text(TextRun {
                            text: speaker.clone(),
                            font: TEXT_FACE.to_owned(),
                            size_px: 28,
                            bounds: Rect {
                                x: 64,
                                y: 500,
                                width: 400,
                                height: 48,
                            },
                            color: Color([0xFF, 0xE0, 0x60, 0xFF]),
                            layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
                        }),
                    },
                });
                self.speaker_drawn = true;
            }
            None if self.speaker_drawn => {
                commands.push(Command::RemoveVisual {
                    id: SPEAKER_VISUAL_ID,
                });
                self.speaker_drawn = false;
            }
            None => {}
        }
        host.submit(self.client, &commands)
            .with_context(|| format!("Bishop message line {}", line.translation_key()))?;
        self.pc = instruction.offset as usize + instruction.length as usize;
        self.history.push(line.clone());
        if self.history.len() > HISTORY_LIMIT {
            let drop = self.history.len() - HISTORY_LIMIT;
            self.history.drain(..drop);
        }
        self.message = Some(line);
        self.message_wait = true;
        self.message_shown_ms = now;
        Ok(())
    }

    /// `0x33 <slot> <value> <message>`: registers one select-menu option.
    ///
    /// Handler 0x44A680 reads the current `arg1`/`arg2` beside the three
    /// `u32` operands (+1 slot, +5 value, +9 message) into a 24-byte record
    /// and queues it on the script object (`this+0x194`). Every sample site
    /// stages `arg1 = -2` and `arg2 = <value>` (86/86, both values 1/2);
    /// [`SELECT_OPTION_MODE_STAGED`] has the other two forms. The third operand
    /// is a message-pool index: the 86 values pair up into the game's choice
    /// captions.
    fn exec_select_option(
        &mut self,
        program: &BsxProgram,
        instruction: &BsxInstruction,
    ) -> Result<()> {
        let at = instruction.offset as usize;
        ensure!(
            instruction.length == 13,
            "Bishop BSXScript pc 0x{at:x}: 0x33 carries length {}; the measured form is 13 bytes",
            instruction.length
        );
        let slot = read_u32_at(program.code(), at + 1);
        let value = read_u32_at(program.code(), at + 5);
        let message = read_u32_at(program.code(), at + 9);
        let [arg1, arg2] = self.command_arguments(instruction)?;
        let ScriptValue::Integer(mode) = arg1 else {
            bail!(
                "Bishop BSXScript pc 0x{at:x}: 0x33 argument 1 is {}, not the integer mode every sample site stages",
                argument_text(program, arg1)
            );
        };
        let (value, jump) = match mode {
            0.. => {
                let label = program.label(value).with_context(|| {
                    format!(
                        "Bishop BSXScript pc 0x{at:x}: 0x33 option target label {value} is outside the {}-label table",
                        program.labels().len()
                    )
                })?;
                (value, Some(label.code_offset))
            }
            SELECT_OPTION_MODE_STAGED => {
                let ScriptValue::Integer(staged) = arg2 else {
                    bail!(
                        "Bishop BSXScript pc 0x{at:x}: 0x33 argument 2 is {}, not the integer value mode -1 takes from it",
                        argument_text(program, arg2)
                    );
                };
                (staged as u32, None)
            }
            _ => (value, None),
        };
        let text = program.message(message)?;
        self.choices.push(ChoiceOption {
            slot,
            value,
            message,
            text: text.clone(),
            jump,
        });
        self.note_once(
            instruction,
            format!(
                "select option: slot {slot}, value {value}, message {message} `{text}` (record fields 0x44a680; the 0x34 handler writes the pick into alias id {SELECTION_RESULT_ID})"
            ),
        );
        self.pc += instruction.length as usize;
        Ok(())
    }

    /// `0x34 <u32>`: closes the option block and waits for the player.
    ///
    /// Handler 0x44A9FF stores the operand (the `-1` sentinel at all 43 sample
    /// sites) at script+0x1AC and hands control to host command 25
    /// (0x40F21F). The picked option's record is matched by its value
    /// (0x44B2F0) and the record's value field is written into the API
    /// variable the container alias table maps id [`SELECTION_RESULT_ID`] to
    /// (0x44B404/0x44B41D; the sample resolves 1000 → script variable 4
    /// `#select_type`). The machine surfaces the menu, waits for the pick, and
    /// writes the same cell; the script's own comparison after the call then
    /// takes its branch. The menu visual is the adapter's declared layout.
    fn exec_select_end(
        &mut self,
        program: &BsxProgram,
        host: &mut dyn HostServices,
        instruction: &BsxInstruction,
        now: u64,
    ) -> Result<VmYield> {
        let at = instruction.offset as usize;
        let operand = read_u32_at(program.code(), at + 1);
        ensure!(
            operand == u32::MAX,
            "Bishop BSXScript pc 0x{at:x}: 0x34 operand is 0x{operand:08x}, not the -1 sentinel every sample site carries"
        );
        ensure!(
            !self.choices.is_empty(),
            "Bishop BSXScript pc 0x{at:x}: 0x34 closes a menu with no registered 0x33 options; every sample site registers two, and the empty-menu handler path has no site"
        );
        ensure!(
            self.choices.iter().all(|choice| choice.jump.is_some())
                || program.alias(SELECTION_RESULT_ID).is_some(),
            "Bishop BSXScript pc 0x{at:x}: the container has no alias for API variable id {SELECTION_RESULT_ID}, so the selection write-back has no destination; the engine resolves it through the header alias table (0x44b2f0)"
        );
        self.submit_choice_menu(host)?;
        self.choice_focus = 0;
        self.choice_wait = true;
        self.pc += instruction.length as usize;
        self.note_once(
            instruction,
            format!(
                "select menu: {} option(s) surface and wait for the player's pick (host command 25, 0x40f21f)",
                self.choices.len()
            ),
        );
        Ok(VmYield::WaitUntil(now + FRAME_MS))
    }

    /// One owner tick while the select menu waits: a direction key moves the
    /// highlighted row, a confirm picks it and writes the selection cell.
    fn advance_choice(&mut self, host: &mut dyn HostServices, input: InputFrame) -> Result<bool> {
        let pressed = input.buttons_pressed;
        let count = self.choices.len();
        if pressed & (buttons::UP | buttons::LEFT) != 0 {
            self.choice_focus = (self.choice_focus + count - 1) % count;
            self.submit_choice_menu(host)?;
            return Ok(false);
        }
        if pressed & (buttons::DOWN | buttons::RIGHT) != 0 {
            self.choice_focus = (self.choice_focus + 1) % count;
            self.submit_choice_menu(host)?;
            return Ok(false);
        }
        if pressed & (buttons::ENTER | buttons::SPACE | buttons::MOUSE_LEFT) == 0 {
            return Ok(false);
        }
        let pick = self.choices[self.choice_focus].clone();
        let index = self.choice_focus;
        // A label option jumps and writes nothing; the others write the value
        // (`snskdl.exe` 0x44B479..0x44B4B0 and 0x44B4CC).
        if let Some(target) = pick.jump {
            self.pc = target as usize;
            self.execution_notes
                .push(format!("select: pick {index} jumps to pc 0x{target:x}"));
        } else {
            self.write_selection(pick.value)?;
            self.write_selection_cells(&pick, index)?;
        }
        host.submit(self.client, &[Command::RemoveVisual { id: SELECT_VISUAL_ID }])?;
        self.choices.clear();
        self.choice_focus = 0;
        self.choice_wait = false;
        Ok(true)
    }

    /// Writes the picked value into the API variable the container aliases to
    /// [`SELECTION_RESULT_ID`] (the engine's write path 0x44B2F0 matches the
    /// record by value and stores its value field at 0x44B41D).
    fn write_selection(&mut self, value: u32) -> Result<()> {
        let program = self
            .program
            .as_deref()
            .context("Bishop select menu waited without an open program")?;
        let alias = program
            .alias(SELECTION_RESULT_ID)
            .with_context(|| {
                format!(
                    "Bishop select menu: no container alias maps API variable id {SELECTION_RESULT_ID}"
                )
            })?
            .clone();
        ensure!(
            alias.kind == 0x103,
            "Bishop select menu: alias id {SELECTION_RESULT_ID} names kind 0x{:04x}, and only the script-variable kind 0x103 has a destination in this machine",
            alias.kind
        );
        let slot = alias.slot as usize;
        ensure!(
            slot < self.script.variables.len(),
            "Bishop select menu: alias id {SELECTION_RESULT_ID} names script variable {slot}, outside the {}-entry file",
            self.script.variables.len()
        );
        self.script.variables[slot] = Some(ScriptValue::Integer(value as i32));
        let name = program.variable(alias.slot).unwrap_or("?");
        self.execution_notes.push(format!(
            "select: pick value {value} -> script variable {slot} `{name}` (container alias id {SELECTION_RESULT_ID}; write path 0x44b2f0)"
        ));
        Ok(())
    }

    /// Writes the pick into the descriptor 6/7 cells the script names
    /// `#select_value` and `#result` (07.4).
    ///
    /// The native handler writes only the container alias (id 1000 →
    /// `#select_type`). The two cells are a **declared adapter write-back**:
    /// `#select_value` receives the picked option's `value` operand and
    /// `#result` the picked row's zero-based index, both resolved by name in
    /// the loaded table — a copy without those names records the absence
    /// instead of inventing a cell. The caller's own `#select_type`
    /// comparison is unaffected.
    fn write_selection_cells(&mut self, pick: &ChoiceOption, index: usize) -> Result<()> {
        let program = self
            .program
            .as_deref()
            .context("Bishop select menu waited without an open program")?;
        let mut written: Vec<String> = Vec::new();
        for (name, value) in [("#select_value", pick.value as i32), ("#result", index as i32)] {
            if let Some(id) = program.variables().iter().position(|entry| entry == name) {
                self.script.variables[id] = Some(ScriptValue::Integer(value));
                written.push(format!("{name} = {value}"));
            }
        }
        self.execution_notes.push(if written.is_empty() {
            "select: the descriptor 6/7 table names neither `#select_value` nor `#result`; the declared write-back skipped both".to_owned()
        } else {
            format!(
                "select: declared write-back {} (the native handler writes alias id {SELECTION_RESULT_ID} only)",
                written.join(", ")
            )
        });
        Ok(())
    }

    /// Publishes the option rows with the cursor on the focused row.
    ///
    /// The engine draws the choices through its native window; the adapter's
    /// layout here is a declared rewrite face (stacked rows above the message
    /// area), recorded under `select family`.
    fn submit_choice_menu(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let mut text = String::new();
        for (index, option) in self.choices.iter().enumerate() {
            if index > 0 {
                text.push('\n');
            }
            text.push_str(if index == self.choice_focus { "▶ " } else { "　 " });
            text.push_str(&option.text);
        }
        let node = VisualNode {
            z: 0x1f00,
            visual: Visual::Text(TextRun {
                text,
                font: TEXT_FACE.to_owned(),
                size_px: 26,
                bounds: Rect {
                    x: 64,
                    y: 300,
                    width: 896,
                    height: 200,
                },
                color: Color([0xFF, 0xFF, 0xFF, 0xFF]),
                layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
            }),
        };
        host.submit(
            self.client,
            &[Command::PutVisual {
                id: SELECT_VISUAL_ID,
                node,
            }],
        )
        .context("Bishop select menu visual")
    }

    /// `0x1E(name, mode)`: starts the named object's animation track.
    ///
    /// The declared mapping (module § "Compact command mapping"): arg1 must be
    /// a descriptor 2/3 name and arg2 an integer; the mounted
    /// `eyecatch_<name>.txt` track becomes the active playback, starting on
    /// its first frame at the current owner tick. An object without a mounted
    /// track plays no keyframes (`track()` stays `None`); that is a measured
    /// state of the corpus (18,209 names, 15 timelines), not an error.
    ///
    /// Under the Game-scene execution policy a `bg*` name that matches the
    /// measured background shape (`bg<5 digits><a|b><letter>`, the config's
    /// `bg signature`/`sfx bg` rows) is the scene's background switch: the
    /// object's `Graphics.bsa` `bg/<name>.bsg` entry is decoded
    /// ([`decode_background`]) and drawn as shared sprites
    /// ([`Machine::show_background`]). A missing or undecodable asset stays a
    /// recorded decorative note, never a silent black frame or a session
    /// stop. The effects beyond the sampling stay under
    /// `BSX semantics`.
    fn exec_eyecatch_start(
        &mut self,
        program: &BsxProgram,
        host: &mut dyn HostServices,
        instruction: &BsxInstruction,
        now: u64,
    ) -> Result<()> {
        let [arg1, arg2] = self.command_arguments(instruction)?;
        let ScriptValue::Name(id) = arg1 else {
            bail!(
                "Bishop BSXScript pc 0x{:x}: 0x1e argument 1 is {}, not the name operand every sample site stages",
                instruction.offset,
                argument_text(program, arg1)
            );
        };
        let ScriptValue::Integer(mode) = arg2 else {
            bail!(
                "Bishop BSXScript pc 0x{:x}: 0x1e argument 2 is {}, not the integer every sample site stages",
                instruction.offset,
                argument_text(program, arg2)
            );
        };
        let Some(object) = program.name(id) else {
            bail!(
                "Bishop BSXScript pc 0x{:x}: 0x1e names object {id}, outside the {}-entry descriptor 2/3 table",
                instruction.offset,
                program.names().len()
            );
        };
        let track = self.eyecatch_tracks.get(object).cloned();
        let start_frame = track.as_ref().map(|track| track.begin).unwrap_or(0);
        self.eyecatch = Some(EyecatchPlayback {
            object: object.to_string(),
            mode,
            track,
            started_ms: now,
            frame: start_frame,
            finished: false,
        });
        self.pc += instruction.length as usize;
        if self.game_execution && is_background_object(object) {
            self.show_background(host, instruction, object)?;
        }
        Ok(())
    }

    /// The two integers a `0x27`/`0x35` site stages.
    fn timed_arguments(
        &self,
        program: &BsxProgram,
        instruction: &BsxInstruction,
    ) -> Result<(i32, i32)> {
        match self.command_arguments(instruction)? {
            [ScriptValue::Integer(first), ScriptValue::Integer(tenths)] => Ok((first, tenths)),
            [first, second] => bail!(
                "Bishop BSXScript pc 0x{:x}: 0x{:02x} stages ({}, {}), not the integer pair every sample site stages",
                instruction.offset,
                instruction.op,
                argument_text(program, first),
                argument_text(program, second)
            ),
        }
    }

    /// `0x27(transition, tenths)`: shows what the layer commands set up, with a
    /// transition over `tenths` × 100 ms.
    ///
    /// The command never blocks: the handler scales the time by 100
    /// (`snskdl.exe` 0x40ECA0), clears the id while skip is on (0x40ECBD),
    /// starts the transition (0x40ED4F, 0x4108F0) and returns, and the host
    /// loop runs one command per frame. Id 0 or time 0 is a cut (0x4108F9,
    /// 0x41090A). The transition itself is not drawn here; its end is kept
    /// because `0x35` mode 2 waits for it.
    fn exec_commit(
        &mut self,
        program: &BsxProgram,
        instruction: &BsxInstruction,
        now: u64,
    ) -> Result<VmYield> {
        let (transition, tenths) = self.timed_arguments(program, instruction)?;
        let duration = if transition == 0 || self.skip {
            0
        } else {
            tenths_ms(tenths)
        };
        self.transition_until = now.saturating_add(duration);
        self.last_timed = Some(TimedCommand {
            op: instruction.op,
            mode: transition,
            tenths,
            until_ms: self.transition_until,
        });
        self.pc += instruction.length as usize;
        Ok(VmYield::WaitUntil(now + FRAME_MS))
    }

    /// `0x35(mode, tenths)`: holds the script.
    ///
    /// Modes 0 and 1 wait `tenths` × 100 ms (`snskdl.exe` 0x40F490: the clock
    /// plus the product goes to `scene+0x6CF0`, which the frame update compares
    /// with the clock at 0x40B5FA). Mode 2 waits until running effects end
    /// (-1, 0x40F4B1..0x40F4BA, tested at 0x40B584); the transition is the only
    /// such effect this machine tracks. Mode 1, and mode 2 with time 0, also
    /// turn skip and auto off (0x40F458..0x40F47C). Any other mode stores -2
    /// and is ended by something this machine does not model, so it is refused.
    fn exec_wait(
        &mut self,
        program: &BsxProgram,
        host: &mut dyn HostServices,
        instruction: &BsxInstruction,
        now: u64,
    ) -> Result<VmYield> {
        let (mode, tenths) = self.timed_arguments(program, instruction)?;
        let until_ms = match mode {
            0 | 1 => now.saturating_add(tenths_ms(tenths)),
            2 => self.transition_until.max(now),
            _ => bail!(
                "Bishop BSXScript pc 0x{:x}: 0x35 wait mode {mode} is ended by an engine event this machine does not model (modes 0 to 2 are)",
                instruction.offset
            ),
        };
        if mode == 1 || (mode == 2 && tenths == 0) {
            self.skip = false;
            self.auto_advance = false;
            self.draw_status(host)?;
        }
        self.last_timed = Some(TimedCommand {
            op: instruction.op,
            mode,
            tenths,
            until_ms,
        });
        self.timed_wait = Some(until_ms);
        self.pc += instruction.length as usize;
        Ok(VmYield::WaitUntil(until_ms.min(now + FRAME_MS)))
    }

    /// The scene a `0x37` site stages, if its staged name is one of the four
    /// measured scene names.
    ///
    /// The engine key is the name operand, not the label word: command 28
    /// (0x40E489) reads `arg1` and hands it to the scene dispatcher, and
    /// `CScript+0x1B0` is not an input of that path at all (0x44AA64 only
    /// advances the pc by one before returning `0x37`). A `0x37` inside a
    /// callee therefore still names its own scene, and one after a `0x0A`
    /// return sees whatever the caller's label word is. The containing
    /// label is read from the label index (`label_at`) and is used only to
    /// refuse a mis-staged name inside an engine-entry body: such a site fails
    /// by name instead of silently becoming a recorded no-op.
    fn staged_scene(
        &self,
        program: &BsxProgram,
        instruction: &BsxInstruction,
    ) -> Result<Option<(EntryKind, u32, String)>> {
        let in_entry_body = program
            .label_at(instruction.offset)
            .is_some_and(|label| EntryKind::from_label(&label.name).is_some());
        let argument = self.argument_register(instruction, 1)?;
        let ScriptValue::Name(name_id) = argument else {
            if in_entry_body {
                bail!(
                    "Bishop BSXScript pc 0x{:x}: 0x37 stages {}, not the descriptor 2/3 name every site stages; the handoff records the staged name",
                    instruction.offset,
                    argument_text(program, argument)
                );
            }
            return Ok(None);
        };
        let Some(name) = program.name(name_id) else {
            bail!(
                "Bishop BSXScript pc 0x{:x}: 0x37 names object {name_id}, outside the {}-entry descriptor 2/3 table",
                instruction.offset,
                program.names().len()
            );
        };
        match EntryKind::from_scene_name(name) {
            Some(kind) => Ok(Some((kind, name_id, name.to_string()))),
            None if in_entry_body => bail!(
                "Bishop BSXScript pc 0x{:x}: 0x37 stages name {name_id} `{name}`, not one of the four measured scene names `title`, `op`, `staffroll` or `custom map` that the entry bodies stage",
                instruction.offset
            ),
            None => Ok(None),
        }
    }

    /// Records the entry-body handoff and suspends the machine at the site
    /// (design §02.10.8.1).
    ///
    /// The scene key is the staged name operand: command 28 (0x40E489) reads
    /// `arg1`, resolves it through the descriptor 2/3 name table (0x403EA0) and
    /// hands that string plus the post-site pc to the `CBSXCoreBasic` named
    /// dispatcher (0x40F8F0, vtable+0xEC). The four measured sites stage
    /// `title` (id 2), `op` (3), `staffroll` (9) and `custom map` (68). The
    /// recorded `continuation` is the pc after the one-byte command, which
    /// Fetch handler 0x44AA64 already advanced.
    fn exec_entry_handoff(
        &mut self,
        program: &BsxProgram,
        instruction: &BsxInstruction,
        kind: EntryKind,
        name_id: u32,
        name: String,
    ) -> Result<()> {
        ensure!(
            instruction.length == 1,
            "Bishop BSXScript pc 0x{:x}: 0x37 carries length {}; Fetch handler 0x44aa64 advances exactly one byte before returning the opcode",
            instruction.offset,
            instruction.length
        );
        let pc = instruction.offset as usize;
        let continuation = instruction.offset + u32::from(instruction.length);
        self.handoff = Some(EntryHandoff {
            label: program
                .label_at(instruction.offset)
                .map(|label| label.name.clone())
                .unwrap_or_default(),
            kind,
            name_id,
            name,
            pc,
            continuation,
        });
        self.handoff_pc = Some(pc);
        self.suspended = true;
        Ok(())
    }

    /// The `arg1..arg2` argument registers a compact command consumes.
    ///
    /// The arity is the one [`command_argument_count`] measured; a register
    /// the script never wrote is refused by name instead of fabricating a
    /// value.
    fn command_arguments(&self, instruction: &BsxInstruction) -> Result<[ScriptValue; 2]> {
        Ok([
            self.argument_register(instruction, 1)?,
            self.argument_register(instruction, 2)?,
        ])
    }

    fn argument_register(&self, instruction: &BsxInstruction, id: usize) -> Result<ScriptValue> {
        self.script.registers[id - 1].with_context(|| {
            format!(
                "Bishop BSXScript pc 0x{:x}: 0x{:02x} reads argument register {id} before any 0x12 mov wrote it",
                instruction.offset, instruction.op
            )
        })
    }

    /// `0x03 <label>`: unconditional goto to the label's marker entry.
    ///
    /// The operand is a label id validated by [`BsxProgram::open`] (every
    /// label entry is its own `0x38 <id>` marker), so the jump lands on the
    /// marker the engine's own tables name.
    fn exec_goto(&mut self, program: &BsxProgram, instruction: &BsxInstruction) -> Result<()> {
        let target = instruction_operand(program, instruction, "0x03 goto")?;
        let label = program.label(target).with_context(|| {
            format!(
                "Bishop BSXScript pc 0x{:x}: 0x03 goto target label {target} is outside the {}-label table",
                instruction.offset,
                program.labels().len()
            )
        })?;
        self.pc = label.code_offset as usize;
        Ok(())
    }

    /// `0x09 <label>`: push the call frame, then enter the label's marker.
    ///
    /// Measured over the whole sample: all 5,208 call sites name a label whose
    /// entry is a marker, and 1,835 of the 1,924 `0x0A` returns end a label
    /// block — `init_variable`, the first label `opening` calls, ends exactly
    /// before the next label's marker. The stack is bounded as a defect guard,
    /// not as a semantic claim about the engine.
    ///
    /// The frame carries the caller's label word, not just the pc: 0x44A139
    /// reads the target id and calls 0x44BD30, which pushes the post-call pc
    /// and then `CScript+0x1B0`, and 0x44B230 restores `+0x1B0` from the same
    /// frame on `0x0A`. The callee's own `0x38` marker overwrites the word
    /// while the callee runs; the return is what brings the caller's back.
    fn exec_call(&mut self, program: &BsxProgram, instruction: &BsxInstruction) -> Result<()> {
        let target = instruction_operand(program, instruction, "0x09 call")?;
        let label = program.label(target).with_context(|| {
            format!(
                "Bishop BSXScript pc 0x{:x}: 0x09 call target label {target} is outside the {}-label table",
                instruction.offset,
                program.labels().len()
            )
        })?;
        ensure!(
            self.return_stack.len() < RETURN_STACK_LIMIT,
            "Bishop BSXScript pc 0x{:x}: 0x09 call nests beyond the {RETURN_STACK_LIMIT}-entry return stack",
            instruction.offset
        );
        self.return_stack.push(CallFrame {
            pc: instruction.offset as usize + instruction.length as usize,
            label: self.current_label,
        });
        self.pc = label.code_offset as usize;
        Ok(())
    }

    /// `0x0A`: restore the pc and the label word from the matching `0x09`
    /// frame.
    ///
    /// 0x44B230 pops the caller's label word into `CScript+0x1B0` and then the
    /// return pc into `+8`, so a `0x37` (or any other command) after a
    /// returned call sees the caller's label, not the callee's.
    fn exec_return(&mut self, instruction: &BsxInstruction) -> Result<()> {
        let Some(frame) = self.return_stack.pop() else {
            bail!(
                "Bishop BSXScript pc 0x{:x}: 0x0A return has no matching 0x09 call frame",
                instruction.offset
            );
        };
        self.current_label = frame.label;
        self.pc = frame.pc;
        Ok(())
    }

    /// `0x04 <offset>`: unconditional jump to a code-block offset.
    ///
    /// [`BsxProgram::open`] already refused an operand that is not an
    /// instruction boundary (all 778 sample sites land on one), so the target
    /// needs no second map here.
    fn exec_jump(&mut self, program: &BsxProgram, instruction: &BsxInstruction) -> Result<()> {
        let target = instruction_operand(program, instruction, "0x04 jump")?;
        self.pc = target as usize;
        Ok(())
    }

    /// Executes the `0x12` mov: one typed source value into one typed
    /// destination (operand layout in [`SCRIPT_MOV`]).
    ///
    /// Destination and source kinds are refused by name when outside the
    /// measured set, and every id is range-checked against the table it
    /// indexes, so a shape the sample never shows cannot pass as a value the
    /// engine would produce.
    fn exec_mov(&mut self, program: &BsxProgram, instruction: &BsxInstruction) -> Result<()> {
        let code = program.code();
        let at = instruction.offset as usize;
        let dest_kind = code[at + SCRIPT_MOV_DEST_KIND];
        let dest_id = u32::from_le_bytes([
            code[at + SCRIPT_MOV_DEST_ID],
            code[at + SCRIPT_MOV_DEST_ID + 1],
            code[at + SCRIPT_MOV_DEST_ID + 2],
            code[at + SCRIPT_MOV_DEST_ID + 3],
        ]);
        let source_kind = code[at + SCRIPT_MOV_SOURCE_KIND];
        let source_value = u32::from_le_bytes([
            code[at + SCRIPT_MOV_SOURCE_VALUE],
            code[at + SCRIPT_MOV_SOURCE_VALUE + 1],
            code[at + SCRIPT_MOV_SOURCE_VALUE + 2],
            code[at + SCRIPT_MOV_SOURCE_VALUE + 3],
        ]);
        let value = match source_kind {
            // Source kind 0 is the literal integer form; 0xFFFFFFFF is the
            // sample's -1 (2,232 sites), so the operand is signed.
            0 => ScriptValue::Integer(source_value as i32),
            1 => {
                ensure!(
                    (source_value as usize) < program.names().len(),
                    "Bishop BSXScript pc 0x{at:x}: 0x12 mov source names object {source_value}, outside the {}-entry descriptor 2/3 table",
                    program.names().len()
                );
                ScriptValue::Name(source_value)
            }
            3 => {
                let id = source_value as usize;
                ensure!(
                    id < program.variables().len(),
                    "Bishop BSXScript pc 0x{at:x}: 0x12 mov source variable {source_value} is outside the {}-entry descriptor 6/7 table",
                    program.variables().len()
                );
                self.script.variables[id].with_context(|| {
                    format!(
                        "Bishop BSXScript pc 0x{at:x}: 0x12 mov reads script variable {source_value} `{}` before any instruction wrote it",
                        program.variables()[id]
                    )
                })?
            }
            // Source kind 5 reads the interpreter's temp file (runtime kind
            // 0x105, three dwords at [obj+0x20]; mov handler 0x44A359 reading
            // [temp+id*4] at 0x44A3FB). All 215 sample sites read temp 1
            // directly after an arithmetic site that writes it, so the stored
            // value is the integer its producer computed.
            5 => {
                let id = source_value as usize;
                ensure!(
                    id < TEMP_SLOTS,
                    "Bishop BSXScript pc 0x{at:x}: 0x12 mov source temp {source_value} is outside the {TEMP_SLOTS}-entry temp file the runtime carries"
                );
                let Some(integer) = self.temp[id] else {
                    bail!(
                        "Bishop BSXScript pc 0x{at:x}: 0x12 mov reads temp[{id}] before any executed instruction wrote it; the rewrite does not treat an unset cell as zero"
                    );
                };
                ScriptValue::Integer(integer)
            }
            other => bail!(
                "Bishop BSXScript pc 0x{at:x}: 0x12 mov source kind {other} is not a measured form (0 integer, 1 name, 3 variable, 5 temp)"
            ),
        };
        match dest_kind {
            2 => {
                ensure!(
                    dest_id == 0,
                    "Bishop BSXScript pc 0x{at:x}: 0x12 mov engine register {dest_id} is outside the one measured id 0"
                );
                self.script.engine = Some(value);
            }
            3 => {
                ensure!(
                    (dest_id as usize) < self.script.variables.len(),
                    "Bishop BSXScript pc 0x{at:x}: 0x12 mov destination variable {dest_id} is outside the {}-entry descriptor 6/7 table",
                    self.script.variables.len()
                );
                self.script.variables[dest_id as usize] = Some(value);
            }
            4 => {
                ensure!(
                    (1..=SCRIPT_ARGUMENT_REGISTERS as u32).contains(&dest_id),
                    "Bishop BSXScript pc 0x{at:x}: 0x12 mov argument register {dest_id} is outside 1..=4, the ids every sample site uses"
                );
                self.script.registers[dest_id as usize - 1] = Some(value);
            }
            other => bail!(
                "Bishop BSXScript pc 0x{at:x}: 0x12 mov destination kind {other} is not a measured form (2 engine, 3 variable, 4 argument register)"
            ),
        }
        self.pc += instruction.length as usize;
        Ok(())
    }

    /// Executes the `0x08` guard and its `0x07` alias: control enters the
    /// block between the guard and the label it names.
    ///
    /// All nine sample sites are `0x08 <label>` placed directly before a block
    /// whose last instruction ends on that label's marker (`boot`→`boot_end`,
    /// `staffroll`→`staffroll_end`, each `eyecatch*`→`eyecatch*_end`), and the
    /// blocks are live: they carry the sample's own 0x04/0x05/0x06 branches
    /// (56 targets inside the `eyecatch` block alone), while no branch or
    /// label entry reaches them from outside the guard. An unconditional
    /// `goto next-label` would make those blocks unreachable and a `call`
    /// would need a `0x0A` return before the label's marker; neither holds.
    /// The runtime handler (0x44A0D8 for both opcodes) writes the resolved
    /// target to `CScript+0x1B4` and the byte `opcode == 8` to `+0x1B8`; the
    /// `0x38` marker clears both when execution reaches the named label, and
    /// nothing inside the interpreter (0x44A000–0x44AC00) reads `+0x1B8`.
    /// The machine therefore takes the entered path for both forms and models
    /// no skip, and the block's exit stays the engine's own (`0x05`/`0x06`
    /// branches); a skip direction is never claimed.
    fn exec_guard(&mut self, instruction: &BsxInstruction) {
        self.pc += instruction.length as usize;
    }

    /// Runs one native-call record through the `system::call_native` seam.
    ///
    /// The frozen setup runs first: CALLHOST (0x60) resolves the three slots,
    /// materialises `slot0 + [0x7D98B0]` and pushes `slot1 + [0x7D98B0]` as
    /// the continuation token; NATIVECALL (0x231) materialises
    /// `[rec+4] + [0x7D98AC]` and keeps its argument block at `rec+8`. The
    /// target then maps to its `native:<rva>` inventory id and dispatches with
    /// this machine and the host. Every census row is `Open`, so the call
    /// fails with the row id and its gap; an unlisted target fails as not
    /// in the inventory. A `Handled` row would still stop here: the host
    /// continuation of 0x60 and the return-to-program-index contract of 0x231
    /// are not decoded, so neither is guessed. The variable-slot 0x60 form has
    /// no static id and keeps its refusal.
    fn step_native(&mut self, record: &Record, host: &mut dyn HostServices) -> Result<Flow> {
        let pc = self.pc;
        if record.op == NATIVE_CALL {
            let target = record.target.wrapping_add(PAYLOAD_BASE);
            let id = crate::system::target_id(target);
            match crate::system::call_native(self, host, &id, &[]) {
                Ok(_) => bail!(
                    "Bishop script pc 0x{pc:x}: native call 0x{:08x} (+ the payload base at 0x7D98AC = 0x{target:08x}) with args @0x{:x} reached `{id}`, but the record's return-to-program-index contract is not decoded",
                    record.target,
                    pc + 8
                ),
                Err(error) => bail!(
                    "Bishop script pc 0x{pc:x}: native call 0x{:08x} (+ the payload base at 0x7D98AC = 0x{target:08x}) with args @0x{:x} is not bound: {error:#}",
                    record.target,
                    pc + 8
                ),
            }
        }
        let slot = record.slots[0];
        ensure!(
            matches!(slot.kind, KIND_IMMEDIATE | KIND_REGISTER | KIND_MEMORY),
            "Bishop script pc 0x{pc:x}: CALLHOST slot 0 kind 0x{:x} is not a census form (0x90 immediate, 0x8c/0x8d variable)",
            slot.kind
        );
        let value = self.core.slot_value(slot, pc)?;
        let target = if slot.kind == KIND_IMMEDIATE {
            value.wrapping_add(PAYLOAD_BASE)
        } else {
            value
        };
        let argument = self.core.slot_value(record.slots[1], pc)?;
        self.core.slot_value(record.slots[2], pc)?;
        let token = argument.wrapping_add(PAYLOAD_BASE);
        self.core.push(token, 4);
        if slot.kind != KIND_IMMEDIATE {
            bail!(
                "Bishop script pc 0x{pc:x}: CALLHOST target 0x{target:08x} through variable slot kind 0x{:x} (ref_a 0x{:x}) has no static host binding; the argument token 0x{token:08x} was pushed",
                slot.kind,
                slot.ref_a
            );
        }
        let id = crate::system::target_id(target);
        match crate::system::call_native(self, host, &id, &[]) {
            Ok(_) => bail!(
                "Bishop script pc 0x{pc:x}: CALLHOST target 0x{target:08x} (slot 0 addend 0x{:08x} + the payload base at 0x7D98B0) reached `{id}`, but the host continuation token 0x{token:08x} contract is not decoded",
                slot.addend
            ),
            Err(error) => bail!(
                "Bishop script pc 0x{pc:x}: CALLHOST target 0x{target:08x} (slot 0 addend 0x{:08x} + the payload base at 0x7D98B0) is not bound: {error:#}; the argument token 0x{token:08x} was pushed",
                slot.addend
            ),
        }
    }

    /// Mounts the boot volume and runs the start-up script, then opens the
    /// post-boot stream: the production `BSXScript` program (positioned at the
    /// `boot` label) or the pre-installed Enigma record program. `Some` reports
    /// a yield raised while booting.
    fn boot(&mut self, host: &mut dyn HostServices, budget: u64) -> Result<Option<VmYield>> {
        if let Some(boot_archive) = self.config.boot_volume().map(str::to_owned) {
            if let Some(yielded) = self.run_boot_script(host, &boot_archive, budget)? {
                return Ok(Some(yielded));
            }
        }
        self.open_program(host)?;
        self.booted = true;
        Ok(None)
    }

    /// Runs `boot.lua` from the boot volume. `Some` reports budget exhaustion.
    fn run_boot_script(
        &mut self,
        host: &mut dyn HostServices,
        boot_archive: &str,
        budget: u64,
    ) -> Result<Option<VmYield>> {
        let volume = self.read_asset(host, boot_archive)?;
        let script = open_boot_script(self.client, boot_archive, volume)?;
        let name = format!("{boot_archive}:{BOOT_SCRIPT}");
        let chunk = self.lua.load_any(&script, &name).with_context(|| {
            format!("Bishop boot script `{name}` is not a {PROFILE} Lua chunk")
        })?;
        let now = host.now_ms();
        let client = self.client;
        let run = {
            let Machine {
                lua,
                chain,
                units,
                unit_tables,
                save_requests,
                ..
            } = self;
            lua.budget = budget;
            let mut bridge = Bridge {
                chain,
                units,
                tables: unit_tables,
                save_requests,
                client,
                now,
                host,
            };
            lua.call(&chunk, Vec::new(), &mut bridge)
        };
        if let Err(error) = run {
            if exhausted(&error) {
                return Ok(Some(VmYield::BudgetExhausted));
            }
            return Err(error.context(format!("Bishop boot script `{name}`")));
        }
        Ok(None)
    }

    /// Mounts the audio volumes and opens the post-boot stream.
    fn open_program(&mut self, host: &mut dyn HostServices) -> Result<()> {
        // The audio volumes are declared beside the boot volume. Mounting is
        // the boot tick's job because the script audio commands resolve
        // against the mounted entries (07.1).
        self.audio = AudioCatalog::mount(self.client, host, &self.config.archives)?;
        if self.record_program.is_some() {
            self.pc = 0;
        } else {
            let script_pack = self.config.script_pack();
            let bytes = self.read_asset(host, script_pack)?;
            let program = BsxProgram::open(&bytes)
                .with_context(|| format!("Bishop script pack `{script_pack}`"))?;
            let start = program
                .label_named(BOOT_LABEL)
                .with_context(|| {
                    format!(
                        "Bishop BSXScript program has no start label `{BOOT_LABEL}`; the adapter selects the start label by its exact name"
                    )
                })?
                .clone();
            self.pc = start.code_offset as usize;
            self.current_label = Some(start.id);
            self.return_stack.clear();
            self.script = ScriptStore {
                variables: initial_variables(program.variables().len()),
                ..ScriptStore::default()
            };
            self.program = Some(Arc::new(program));
        }
        Ok(())
    }

    fn read_asset(&self, host: &mut dyn HostServices, name: &str) -> Result<Vec<u8>> {
        let path = VfsPath::new(Mount::Asset, name)?;
        host.read(self.client, &path)
            .with_context(|| format!("Bishop asset `{name}`"))
    }
}

/// A script time in tenths of a second as milliseconds; a negative time is
/// already over.
fn tenths_ms(tenths: i32) -> u64 {
    u64::try_from(tenths).unwrap_or(0) * 100
}

/// Whether an input frame advances the displayed line.
///
/// The retail key table beyond `boot.lua`'s four key constants is unreadable,
/// so the mapping is the adapter's own: confirm, a
/// direction, space or cancel advance; everything else keeps the frame.
fn message_advance(input: InputFrame) -> bool {
    const ADVANCE: u64 = crysirror_core::service::buttons::ENTER
        | crysirror_core::service::buttons::SPACE
        | crysirror_core::service::buttons::UP
        | crysirror_core::service::buttons::DOWN
        | crysirror_core::service::buttons::LEFT
        | crysirror_core::service::buttons::RIGHT
        | crysirror_core::service::buttons::ESCAPE;
    input.buttons_pressed & ADVANCE != 0
}

/// One transfer form's `u32` operand, named when the encoding lacks it.
fn instruction_operand(
    program: &BsxProgram,
    instruction: &BsxInstruction,
    form: &str,
) -> Result<u32> {
    program.instruction_operand(instruction).with_context(|| {
        format!(
            "Bishop BSXScript pc 0x{:x}: {form} form has no u32 operand (length {})",
            instruction.offset, instruction.length
        )
    })
}

/// The measured argument-register count of each compact engine command.
///
/// Measured over the whole sample: every site of these opcodes is immediately
/// preceded by an exact contiguous run `arg1..argN` of `0x12` writes with
/// destination kind 4, and the run length is fixed per opcode (the sample has
/// 5,177 `0x1e`, 7,036 `0x27`, 1,885 `0x1f`, … sites, all of the same arity).
/// This is the operand *layout*, not the command's effect. `0x39`/`0x40`/`0x41`
/// have no sample site, so even their arity is unmeasured.
fn command_argument_count(op: u8) -> Option<u8> {
    match op {
        0x1E => Some(2),
        0x1F => Some(4),
        0x21 | 0x22 => Some(2),
        0x23 => Some(3),
        0x26 | 0x27 => Some(2),
        0x28 => Some(3),
        0x2A | 0x2B => Some(4),
        0x2C => Some(2),
        0x2D..=0x31 => Some(1),
        0x32 => Some(2),
        0x35 => Some(2),
        0x37 => Some(1),
        0x3F => Some(2),
        _ => None,
    }
}

/// The observed relation of one comparison form (design §02.10.9.6).
///
/// The runtime opcode table 0x44AC98 maps `0x0C`–`0x11` to the handler's
/// `setg`/`setl`/`setge`/`setle`/`setne`/`sete` bodies
/// (0x44A264..0x44A2CB), so the directions are read from the interpreter, not
/// declared by the adapter. `0x0F` has no sample site and is executed only if
/// a program carries one.
fn comparison_relation(op: u8) -> &'static str {
    match op {
        0x11 => "==",
        0x10 => "!=",
        0x0C => ">",
        0x0D => "<",
        0x0E => ">=",
        0x0F => "<=",
        other => unreachable!("0x{other:02x} is not a comparison form"),
    }
}

/// Whether the Game-scene execution policy computes this 18-byte operator.
///
/// The arithmetic/logic family the runtime handler 0x44A166 dispatches
/// (opcode table 0x44AC98): `0x13` or, `0x14` and, `0x15` add, `0x16` sub,
/// `0x17` imul, `0x18` idiv, `0x19` remainder, `0x3A` xor, `0x3B` shl,
/// `0x3C` sar (design §02.10.9.6).
fn game_binary_operator(op: u8) -> bool {
    matches!(op, 0x13..=0x19 | 0x3A..=0x3C)
}

/// Whether the Game-scene execution policy records this compact command.
///
/// The runtime command table is recovered only at the opcode→vtable level
/// (design §02.10.9.6), so these forms still record one note and change
/// nothing. The audio family (`0x2C`–`0x31`) is no longer in this set: it runs
/// through [`Machine::exec_audio`] in both policies. The forms outside this set
/// keep their named refusal (control bytes, payloads, the unmeasured `0x39`).
fn game_recorded_command(op: u8) -> bool {
    matches!(op, 0x1F..=0x26 | 0x28..=0x2B | 0x32 | 0x3F..=0x41)
}

/// The `temp[destTemp]` slot one operator writes (`u32` at +2), checked
/// against the three-dword file the runtime container carries
/// (`[obj+0x20]`; `bsx-runtime-opcodes.tsv`).
fn result_slot(program: &BsxProgram, instruction: &BsxInstruction) -> Result<usize> {
    let at = instruction.offset as usize;
    let dest = read_u32_at(program.code(), at + 2) as usize;
    ensure!(
        dest < TEMP_SLOTS,
        "Bishop BSXScript pc 0x{at:x}: operator 0x{:02x} writes temp[{dest}], outside the {TEMP_SLOTS}-entry temp file the runtime carries (handler 0x44a166)",
        instruction.op
    );
    Ok(dest)
}

/// The little-endian `u16` at `at` (0 when the slice is short, matching the
/// decoder's operand reads).
fn read_u16_at(code: &[u8], at: usize) -> u16 {
    code.get(at..at + 2)
        .map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
        .unwrap_or_default()
}

/// The little-endian `u32` at `at` (0 when the slice is short).
fn read_u32_at(code: &[u8], at: usize) -> u32 {
    code.get(at..at + 4)
        .map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
        .unwrap_or_default()
}

/// One argument-register value as the refusal message names it.
fn argument_text(program: &BsxProgram, value: ScriptValue) -> String {
    match value {
        ScriptValue::Integer(integer) => integer.to_string(),
        ScriptValue::Name(id) => match program.name(id) {
            Some(name) => format!("name[{id}] `{name}`"),
            None => format!("name[{id}]"),
        },
    }
}

/// The named refusal for one bytecode instruction whose effect is not decoded.
///
/// The message carries the opcode, its code-block offset and the
/// `BSX semantics` key. Form-specific facts measured on the
/// sample (the label-edge target, the `0x34`/`0x36` `0xFFFFFFFF` sentinel,
/// the `0x3E` item count, the command argument registers) are named, never
/// interpreted.
fn unproven_instruction(
    program: &BsxProgram,
    instruction: &BsxInstruction,
    script: &ScriptStore,
) -> anyhow::Error {
    let op = instruction.op;
    let pc = instruction.offset;
    let operand = program.instruction_operand(instruction);
    let form = match op {
        0x05 | 0x06 => format!(
            "the {} jump form to code offset 0x{:x}; the runtime branch tests temp[0] (0x44a10c/0x44a11a), which the preceding 18-byte operator writes, but this machine executes condition jumps only under the Game-scene execution policy (BSXScript_Tool names this form `{}`)",
            if op == SCRIPT_TRUE_JUMP { "true" } else { "false" },
            operand.unwrap_or_default(),
            if op == SCRIPT_TRUE_JUMP { "true jump" } else { "false jump" }
        ),
        0x0C..=0x11 | 0x13..=0x19 | 0x3A..=0x3C => {
            "the 18-byte operator family (0x12 mov executes); the runtime handler 0x44a166 settles the operator effects, but they run only under the Game-scene execution policy, and outside it every one keeps this named stop".to_string()
        }
        0x1A..=0x1C | 0x3D => {
            let operand = program.unary_operand(instruction);
            let slot = match program.variable(operand.id) {
                Some(name) => format!("variable[{}] `{name}`", operand.id),
                None => format!("id {} (outside the variable table)", operand.id),
            };
            format!(
                "the 12-byte unary form; its operand field is the 0x12 destination field (kind {}, width {}, {slot}) at all 219 sample sites, and the runtime handlers 0x44a513/0x44a451/0x44a5be settle its effect, but it runs only under the Game-scene execution policy",
                operand.kind, operand.width
            )
        }
        0x1F..=0x26 | 0x28..=0x32 | 0x37 | 0x3F..=0x41 => match command_argument_count(op) {
            Some(count) => {
                let arguments = (1..=count)
                    .map(|id| match script.registers[id as usize - 1] {
                        Some(value) => format!("arg{id} = {}", argument_text(program, value)),
                        None => format!("arg{id} = <unset>"),
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(
                    "the compact engine-command form with {count} argument register(s) ({arguments}); the per-command effects are not recovered (the runtime command table is known only at the opcode→vtable level, 0x40f4e0/0x40f570), and the record VM's 0x1e–0x32 handler table is a different opcode space (its 0x1d at handler 0x754e46 is CLC while this stream's 0x1d displays a message)"
                )
            }
            None => "the compact engine-command form; it has no sample site, so even its argument-register count is unmeasured".to_string(),
        },
        0x39 => {
            "the 0x39 stub host command; its Fetch handler 0x44aad3 advances the pc by 1 and returns 0x39, which the host loop dispatches to command index 0x1e (0x40e5f4), and it has no sample site, so the host handler's own effect is not measured".to_string()
        }
        0x33 => {
            "the 13-byte select-option form; the runtime handler 0x44a680 reads the staged arg1/arg2 and the three operands into the menu queue, and the machine executes it only under the Game-scene execution policy".to_string()
        }
        0x34 => {
            "the 5-byte select-end form; the runtime handler 0x44a9ff stores its operand and runs the choice handler (0x40f21f), and the machine executes it only under the Game-scene execution policy".to_string()
        }
        0x36 => match operand {
            Some(u32::MAX) => {
                "the 5-byte replay host command with the 0xffffffff operand (1 of 83 sample sites, `scene_replay_end`@0x36cb4); Fetch handler 0x44aa2d advances 5 and host command 27 (0x40f354) calls the scene's vtable+0x34 on the negative path, and the machine executes it only under the Game-scene execution policy".to_string()
            }
            Some(value) => format!(
                "the 5-byte replay host command with label id {value} (82 of 83 sample sites carry ids in 0x745–0x7d7); Fetch handler 0x44aa2d advances 5, resolver 0x403ec0 reads the label's name, and host command 27 (0x40f354) passes it to (scene+0x558)'s vtable+0x10, and the machine executes it only under the Game-scene execution policy"
            ),
            None => "the 5-byte replay host command; its operand is not decoded".to_string(),
        },
        0x3E => format!(
            "the list payload form ({} items); its Fetch handler 0x44a858 advances 5+4*count and returns 0x3e (host command index 0x1f, 0x40f1a7), and the retail code block carries no site",
            operand.unwrap_or_default()
        ),
        0x01 => {
            "the 0x01 debug form; its Fetch handler 0x44a7de advances the pc by 1 and returns 1, which the host loop 0x40e400 dispatches to command index 1 — a debug print through [0x562380] (0x40e4f1) — and it has no sample site".to_string()
        }
        0x02 => {
            "the 0x02 debug form; its Fetch handler 0x44a7f0 returns 2 without advancing the pc, which the host loop dispatches to command index 2 — the same debug print (0x40e507) — and it has no sample site".to_string()
        }
        0x0B => {
            "the 0x0b frame form; its handler 0x44a15b clears the frame base at script+0xc, which the local-stack operand kind 0x104 indexes, and no sample site carries that kind".to_string()
        }
        _ => "an opcode outside the length table (the decoder refuses it before execution)"
            .to_string(),
    };
    anyhow!(
        "Bishop BSXScript pc 0x{pc:x}: opcode 0x{op:02x} is not executed: {form}"
    )
}

const NARRATION_SPEAKER: &str = "\\B";

fn visible_speaker(speaker: Option<&str>) -> Option<&str> {
    speaker.filter(|name| *name != NARRATION_SPEAKER)
}

/// Opens the boot volume through the shared format registry and reads its
/// `boot.lua` entry. The volume is small (1,274 B in the sample); large volumes
/// stay with ranged readers.
fn open_boot_script(client: ClientId, boot_archive: &str, volume: Vec<u8>) -> Result<Vec<u8>> {
    let mut registry = FormatRegistry::default();
    crate::archive::register_formats(&mut registry)?;
    let context = DecodeContext::new(client);
    let source: Arc<dyn AssetReader> = Arc::new(MemoryAssetReader(Arc::from(volume)));
    let (_, archive) = registry.open(source, Some(crate::archive::FORMAT_ID), &context)?;
    let entry = archive.resolve(BOOT_SCRIPT).with_context(|| {
        format!("Bishop boot volume `{boot_archive}` has no `{BOOT_SCRIPT}` entry")
    })?;
    let reader = archive.open(entry, &context)?;
    read_all(reader.as_ref(), context.limits.max_entry_size)
}

/// The shared VM's budget error, mapped to a yield.
fn exhausted(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| cause.to_string().contains(BUDGET_ERROR))
}

/// Lua host bindings the boot script reaches.
///
/// Ids 0–2 are the three named globals; `0x10 + unit` is a unit's
/// unknown-entry `__index` fallback and `0x100 + unit*0x20 + entry` one entry
/// host function (six units, at most 0x20 declared entries each).
struct Bridge<'a> {
    chain: &'a mut Vec<String>,
    units: &'a mut Units,
    tables: &'a mut BTreeMap<Unit, TableRef>,
    save_requests: &'a mut Vec<SaveRequest>,
    client: ClientId,
    now: u64,
    host: &'a mut dyn HostServices,
}

/// The unit index in `boot.lua` order; the host-id layout below uses it.
fn unit_index(unit: Unit) -> u32 {
    UNITS
        .iter()
        .position(|candidate| *candidate == unit)
        .expect("every Unit is in UNITS") as u32
}

const UNIT_ENTRY_BASE: u32 = 0x100;
const UNIT_ENTRY_STRIDE: u32 = 0x20;
const UNIT_FALLBACK_BASE: u32 = 0x10;

fn unit_entry_host_id(unit: Unit, entry: usize) -> u32 {
    UNIT_ENTRY_BASE + unit_index(unit) * UNIT_ENTRY_STRIDE + entry as u32
}

fn unit_fallback_host_id(unit: Unit) -> u32 {
    UNIT_FALLBACK_BASE + unit_index(unit)
}

/// The (unit, declared entry) a host id names, if it is in an entry range.
fn unit_entry_from_host_id(id: u32) -> Option<(Unit, usize)> {
    let offset = id.checked_sub(UNIT_ENTRY_BASE)?;
    let unit = UNITS.get((offset / UNIT_ENTRY_STRIDE) as usize)?;
    let entry = (offset % UNIT_ENTRY_STRIDE) as usize;
    (entry < unit.entries().len()).then_some((*unit, entry))
}

/// The unit whose unknown-entry fallback a host id names.
fn unit_fallback_from_host_id(id: u32) -> Option<Unit> {
    let offset = id.checked_sub(UNIT_FALLBACK_BASE)?;
    UNITS.get(offset as usize).copied()
}

impl Bridge<'_> {
    /// Loads one unit into the registry and returns its entry table.
    ///
    /// The table is built once: the second `LoadExScript` returns the same
    /// table (the idempotent choice, pinned by
    /// `bishop_rewritten_units_reach_title_frame`) and only the call order
    /// records the repeat.
    fn load_unit(&mut self, lua: &mut Lua, unit: Unit) -> Result<TableRef> {
        if let Some(table) = self.tables.get(&unit) {
            return Ok(*table);
        }
        let table = lua.new_table();
        for (index, entry) in unit.entries().iter().enumerate() {
            let function = lua.host_function(unit_entry_host_id(unit, index));
            lua.set_field(table, entry.name, function)?;
        }
        let meta = lua.new_table();
        let fallback = lua.host_function(unit_fallback_host_id(unit));
        lua.set_field(meta, "__index", fallback)?;
        lua.table_mut(table)?.meta = Some(meta);
        self.tables.insert(unit, table);
        self.units.load(unit);
        Ok(table)
    }
}

impl crysirror_lua::Host for Bridge<'_> {
    fn call(&mut self, lua: &mut Lua, id: u32, args: Vec<Value>) -> Result<Vec<Value>> {
        match id {
            LOAD_EXSCRIPT => {
                let Some(Value::Str(name)) = args.first() else {
                    bail!("Bishop LoadExScript expects a unit name string");
                };
                let name = String::from_utf8_lossy(name).into_owned();
                let Some(unit) = Unit::from_script_name(&name) else {
                    let names: Vec<&str> = UNITS.iter().map(|unit| unit.script_name()).collect();
                    bail!(
                        "Bishop LoadExScript unit `{name}` is not one of the six rewritten units ({}); names are matched verbatim",
                        names.join(", ")
                    );
                };
                self.chain.push(name);
                let table = self.load_unit(lua, unit)?;
                Ok(vec![Value::Table(table)])
            }
            OUTPUT_DATA | INPUT_DATA => {
                let name = if id == OUTPUT_DATA {
                    "OutputData"
                } else {
                    "InputData"
                };
                let slot = save_slot_argument(args.first())?;
                let data = args.get(1).with_context(|| {
                    format!(
                        "Bishop {name} expects the script's data table as its second argument; \
                         the rewritten save does not interpret it but will not accept a missing \
                         one"
                    )
                })?;
                ensure!(
                    matches!(data, Value::Table(_)),
                    "Bishop {name} second argument is a {}, not the script's data table; the \
                     rewritten save records the call and does not interpret the table",
                    data.type_name()
                );
                self.save_requests.push(if id == OUTPUT_DATA {
                    SaveRequest::Output { slot }
                } else {
                    SaveRequest::Input { slot }
                });
                Ok(Vec::new())
            }
            id if unit_entry_from_host_id(id).is_some() => {
                let (unit, entry) = unit_entry_from_host_id(id).expect("checked above");
                self.units
                    .call(unit, entry, &args, self.now, self.client, self.host)
            }
            id if unit_fallback_from_host_id(id).is_some() => {
                let unit = unit_fallback_from_host_id(id).expect("checked above");
                let name = match args.get(1) {
                    Some(Value::Str(bytes)) => String::from_utf8_lossy(bytes).into_owned(),
                    Some(other) => String::from_utf8_lossy(&other.display()).into_owned(),
                    None => String::new(),
                };
                Err(crate::units::unknown_entry(unit, &name))
            }
            other => bail!("unknown Bishop Lua host function id {other}"),
        }
    }
}

/// The slot a `boot.lua` save helper passes to `OutputData`/`InputData`.
///
/// The shipped `boot.lua` forwards its own `_out`/`_in` argument verbatim, so
/// the adapter defines that caller-supplied stream handle as the slot name
/// (design §02.10.10.3). An integer `0..=26` or a decimal string is accepted;
/// anything else fails by name rather than guessing a slot.
fn save_slot_argument(value: Option<&Value>) -> Result<u32> {
    let slot = match value {
        Some(Value::Int(value)) if (0..=i64::from(crate::save::SLOT_LAST)).contains(value) => {
            *value as u32
        }
        Some(Value::Num(value))
            if value.fract() == 0.0
                && (0.0..=f64::from(crate::save::SLOT_LAST)).contains(value) =>
        {
            *value as u32
        }
        Some(Value::Str(bytes)) => {
            let text = String::from_utf8_lossy(bytes);
            let slot: u32 = text.parse().with_context(|| {
                format!(
                    "Bishop rewritten save slot `{text}` is not a decimal slot name"
                )
            })?;
            ensure!(
                slot <= crate::save::SLOT_LAST,
                "Bishop rewritten save slot {slot} is outside no000..=no{:03}",
                crate::save::SLOT_LAST
            );
            slot
        }
        other => bail!(
            "Bishop OutputData/InputData slot argument is {}, not an integer or decimal string; \
             the rewritten save defines the helper's caller-supplied stream handle as the slot",
            other.map(Value::type_name).unwrap_or("missing")
        ),
    };
    Ok(slot)
}

/// The record machine's mutable state: the sixteen-dword register file, the
/// virtual EFLAGS word, the saved SEH chain head (ctx+0x40, the cell the 0x49
/// PUSH/POP sub-form moves) and the guest memory the `0x8D` slot form
/// addresses.
#[derive(Clone, Debug, Default)]
pub(crate) struct Core {
    registers: [u32; REGISTER_FILE],
    flags: u32,
    seh_head: u32,
    memory: Memory,
}

/// A sparse guest address space. The engine's loader materialises objects in
/// its own heap; this side has no loader yet, so an address exists once a
/// record wrote it. Reads of unwritten addresses fail by name instead of
/// returning a fabricated zero.
#[derive(Clone, Debug, Default)]
pub(crate) struct Memory {
    bytes: BTreeMap<u32, u8>,
}

impl Memory {
    fn read(&self, address: u32, bytes: u8, pc: usize) -> Result<u32> {
        let mut value = 0u32;
        for index in 0..u32::from(bytes) {
            let at = address.wrapping_add(index);
            let byte = self.bytes.get(&at).copied().with_context(|| {
                format!(
                    "Bishop script pc 0x{pc:x}: VM memory read at 0x{at:x} \
                     ({bytes} byte{} at address 0x{address:x}) is unmapped",
                    if bytes == 1 { "" } else { "s" }
                )
            })?;
            value |= u32::from(byte) << (index * 8);
        }
        Ok(value)
    }

    fn write(&mut self, address: u32, bytes: u8, value: u32) {
        for index in 0..u32::from(bytes) {
            let at = address.wrapping_add(index);
            self.bytes.insert(at, (value >> (index * 8)) as u8);
        }
    }
}

/// The record form's slot kinds (design §02.10.5). Kind 0 is the absent slot
/// the handler branch checks (`cmp [ebx+0xc], 0`): it reads as nil and writes
/// are discarded.
const KIND_NIL: u32 = 0;
const KIND_REGISTER: u32 = 0x8C;
const KIND_MEMORY: u32 = 0x8D;
const KIND_IMMEDIATE_RELOC: u32 = 0x8F;
const KIND_IMMEDIATE: u32 = 0x90;
const KIND_IMMEDIATE_RELOC_ALT: u32 = 0x91;

/// How the flag helper combines its two operands (the 0/1 stack argument of
/// 0x75358C): 0 is a subtraction (DEC/SUB/CMP/SBB, SHRD, SHR, SAR), 1 an
/// addition (INC/ADD/ADC, SHLD, SHL).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Sub,
    Add,
}

/// What the next program counter is.
enum Flow {
    /// The next record in the stream.
    Next,
    /// Repeat the same record (one REP string iteration completed).
    Again,
    /// The record index named by the record's slot 0 (`esi = slot0.addend`).
    Jump(u32),
}

impl Core {
    fn set_flag(&mut self, flag: u32, on: bool) {
        if on {
            self.flags |= flag;
        } else {
            self.flags &= !flag;
        }
    }

    /// The engine's flag grammar (0x75358C): force-clear bits 0x100..0x8000,
    /// force-set bits 0x10000..0x800000, then the select bits 0x1 CF, 0x2 PF,
    /// 0x4 AF, 0x8 ZF, 0x10 SF and 0x80 OF. The operands are `a`, `b` and the
    /// result, at the record's operand width.
    fn update_flags(&mut self, mask: u32, width: u8, mode: Mode, a: u32, b: u32, result: u32) {
        const FLAGS: [u32; 8] = [
            FLAG_CF, FLAG_PF, FLAG_AF, FLAG_ZF, FLAG_SF, 0x100, FLAG_DF, FLAG_OF,
        ];
        for (index, flag) in FLAGS.iter().enumerate() {
            if mask & (0x100 << index) != 0 {
                self.flags &= !flag;
            }
        }
        for (index, flag) in FLAGS.iter().enumerate() {
            if mask & (0x10000 << index) != 0 {
                self.flags |= flag;
            }
        }
        let width = effective_width(width);
        let value_mask = width_mask(width);
        let sign = sign_bit(width);
        let (a, b, result) = (a & value_mask, b & value_mask, result & value_mask);
        if mask & 0x1 != 0 {
            let carry = match mode {
                Mode::Sub => result > a,
                Mode::Add => result < a,
            };
            self.set_flag(FLAG_CF, carry);
        }
        if mask & 0x2 != 0 {
            self.set_flag(FLAG_PF, (result as u8).count_ones() % 2 == 0);
        }
        if mask & 0x4 != 0 {
            self.set_flag(FLAG_AF, (a ^ b ^ result) & 0x10 != 0);
        }
        if mask & 0x8 != 0 {
            self.set_flag(FLAG_ZF, result == 0);
        }
        if mask & 0x10 != 0 {
            self.set_flag(FLAG_SF, result & sign != 0);
        }
        if mask & 0x80 != 0 {
            let overflow = match mode {
                Mode::Sub => (a ^ b) & (a ^ result) & sign != 0,
                Mode::Add => (a ^ b ^ sign) & (result ^ b) & sign != 0,
            };
            self.set_flag(FLAG_OF, overflow);
        }
    }

    /// One register through the 53-entry accessor table (getter 0x752AE2).
    fn accessor_get(&self, accessor: u32, pc: usize) -> Result<u32> {
        let value = match accessor {
            0 => 0,
            1..=4 => self.registers[(accessor - 1) as usize] & 0xff,
            5..=8 => (self.registers[(accessor - 5) as usize] >> 8) & 0xff,
            9..=20 => self.registers[(accessor - 5) as usize] & 0xff,
            21..=36 => self.registers[(accessor - 21) as usize] & 0xffff,
            37..=52 => self.registers[(accessor - 37) as usize],
            other => bail!(
                "Bishop script pc 0x{pc:x}: register accessor {other} is outside the 53-entry table"
            ),
        };
        Ok(value)
    }

    /// One register write through the 53-entry setter table (0x752E04); byte,
    /// word and dword accessors replace their part of the dword.
    fn accessor_set(&mut self, accessor: u32, value: u32, pc: usize) -> Result<()> {
        match accessor {
            0 => {}
            1..=4 => {
                let register = &mut self.registers[(accessor - 1) as usize];
                *register = (*register & !0xff) | (value & 0xff);
            }
            5..=8 => {
                let register = &mut self.registers[(accessor - 5) as usize];
                *register = (*register & !0xff00) | ((value & 0xff) << 8);
            }
            9..=20 => {
                let register = &mut self.registers[(accessor - 5) as usize];
                *register = (*register & !0xff) | (value & 0xff);
            }
            21..=36 => {
                let register = &mut self.registers[(accessor - 21) as usize];
                *register = (*register & !0xffff) | (value & 0xffff);
            }
            37..=52 => self.registers[(accessor - 37) as usize] = value,
            other => bail!(
                "Bishop script pc 0x{pc:x}: register accessor {other} is outside the 53-entry table"
            ),
        }
        Ok(())
    }

    /// The address of a `0x8D` slot: `accessor(refA) + accessor(refB) * stride
    /// + addend`, with a zero stride acting as one. Relocation resolution is
    /// part of the VM data-segment operand path and is refused until that leaf
    /// lands.
    fn slot_address(&self, slot: Slot, pc: usize) -> Result<u32> {
        let base = self.accessor_get(slot.ref_a, pc)?;
        let index = self.accessor_get(slot.ref_b, pc)?;
        let stride = u32::from(slot.stride.max(1));
        ensure!(
            !slot.reloc,
            "Bishop script pc 0x{pc:x}: operand slot reloc is refused until the VM data-segment leaf implements the operand path (base cell 0x7D98B0)"
        );
        Ok(base
            .wrapping_add(index.wrapping_mul(stride))
            .wrapping_add(slot.addend))
    }

    /// The value of one operand slot (resolver 0x753244).
    fn slot_value(&self, slot: Slot, pc: usize) -> Result<u32> {
        match slot.kind {
            KIND_NIL => Ok(0),
            KIND_REGISTER => self.accessor_get(slot.ref_a, pc),
            KIND_IMMEDIATE => Ok(slot.addend),
            KIND_IMMEDIATE_RELOC | KIND_IMMEDIATE_RELOC_ALT => {
                ensure!(
                    !slot.reloc,
                    "Bishop script pc 0x{pc:x}: operand slot reloc is refused until the VM data-segment leaf implements the operand path (base cell 0x7D98B0)"
                );
                Ok(slot.addend)
            }
            KIND_MEMORY => {
                let address = self.slot_address(slot, pc)?;
                self.memory
                    .read(address, bytes_for_width(slot.width), pc)
            }
            other => bail!(
                "Bishop script pc 0x{pc:x}: operand slot kind 0x{other:x} is not a record form (nil, 0x8c, 0x8d, 0x8f, 0x90, 0x91)"
            ),
        }
    }

    /// Writes one operand slot (helper 0x7533EC): only register and memory
    /// slots are writable; nil and immediate slots discard the value.
    fn slot_write(&mut self, slot: Slot, value: u32, pc: usize) -> Result<()> {
        match slot.kind {
            KIND_REGISTER => self.accessor_set(slot.ref_a, value, pc),
            KIND_MEMORY => {
                let address = self.slot_address(slot, pc)?;
                self.memory
                    .write(address, bytes_for_width(slot.width), value);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// `ESP -= bytes`, then the value at the new ESP (PUSH 0x757612 and
    /// PUSHSTATE 0x75776C). The stack lives in the same guest memory the
    /// `0x8D` slots address.
    fn push(&mut self, value: u32, bytes: u8) {
        let esp = self.registers[STACK_POINTER].wrapping_sub(u32::from(bytes));
        self.registers[STACK_POINTER] = esp;
        self.memory.write(esp, bytes, value);
    }

    /// The value at ESP, then `ESP += bytes` (POP 0x7576A1 and POPSTATE
    /// 0x757820). Reading an address no record wrote fails by name rather
    /// than returning a fabricated zero.
    fn pop(&mut self, bytes: u8, pc: usize) -> Result<u32> {
        let esp = self.registers[STACK_POINTER];
        let value = self.memory.read(esp, bytes, pc)?;
        self.registers[STACK_POINTER] = esp.wrapping_add(u32::from(bytes));
        Ok(value)
    }
}

fn effective_width(width: u8) -> u8 {
    match width {
        8 => 8,
        16 => 16,
        _ => 32,
    }
}

fn width_mask(width: u8) -> u32 {
    match width {
        8 => 0xff,
        16 => 0xffff,
        _ => 0xffff_ffff,
    }
}

fn sign_bit(width: u8) -> u32 {
    match width {
        8 => 0x80,
        16 => 0x8000,
        _ => 0x8000_0000,
    }
}

fn bytes_for_width(width: u8) -> u8 {
    match width {
        8 => 1,
        16 => 2,
        _ => 4,
    }
}

fn rotate_left(value: u32, count: u32, width: u8) -> u32 {
    let mask = width_mask(width);
    let count = count % u32::from(width);
    if count == 0 {
        value & mask
    } else {
        ((value << count) | (value >> (u32::from(width) - count))) & mask
    }
}

fn rotate_right(value: u32, count: u32, width: u8) -> u32 {
    let mask = width_mask(width);
    let count = count % u32::from(width);
    if count == 0 {
        value & mask
    } else {
        ((value >> count) | (value << (u32::from(width) - count))) & mask
    }
}

/// A materialised BSXScript record, in the census form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Record {
    pub op: u32,
    /// `u32` @0x04: flag mask for the arithmetic family, native target for op
    /// `0x231`.
    pub target: u32,
    /// `u32` @0x08: argument word (string prefix in byte 0).
    pub args: u32,
    pub slots: [Slot; 3],
}

/// One 0x14-byte operand slot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Slot {
    pub kind: u32,
    pub ref_a: u32,
    pub ref_b: u32,
    pub reloc: bool,
    /// 8, 16, 32 or 64 bits; 64 reads and writes as 32.
    pub width: u8,
    /// `ref_b` element step; 0 acts as 1.
    pub stride: u8,
    pub addend: u32,
}

pub(crate) const RECORD_LEN: usize = 0x48;
const SLOT_LEN: usize = 0x14;
const SLOT_AT: usize = 0x0C;
const NATIVE_CALL: u32 = 0x231;
/// The payload base the call and misc handlers add when they materialise host
/// pointers: `[0x7D98B0]` for CALLHOST/RET-YIELD/PUSHARG+JMP (0x7578D4,
/// 0x757979, 0x757935) and `[0x7D98AC]` for the inline NATIVECALL (0x753B4D;
/// its `mov ecx, [0x7D98AC]` sits at 0x753B52).
/// Both cells hold `0x5FD000` in the dumped image, and the 02.8 round125
/// VMCALL probe confirmed the materialisation at run time
/// (`0x00022764 + 0x005FD000 = 0x0061F764`). Reloc operand slots do not use
/// this constant; their data-segment path belongs to that leaf.
const PAYLOAD_BASE: u32 = 0x005F_D000;

impl Record {
    /// Decodes one record at `pc`. Truncated records and operand widths outside
    /// 8/16/32/64 bits fail by name.
    pub(crate) fn decode(code: &[u8], pc: usize) -> Result<Self> {
        let rest = code.get(pc..).context("Bishop record offset")?;
        ensure!(
            rest.len() >= RECORD_LEN,
            "Bishop script pc 0x{pc:x}: truncated record (0x{:x} of 0x{RECORD_LEN:x} bytes)",
            rest.len()
        );
        let mut slots = [Slot::default(); 3];
        for (index, slot) in slots.iter_mut().enumerate() {
            let at = SLOT_AT + index * SLOT_LEN;
            let width = rest[at + 0x0D];
            ensure!(
                matches!(width, 8 | 16 | 32 | 64),
                "Bishop script pc 0x{pc:x}: slot {index} operand width {width} is not 8, 16, 32 or 64 bits"
            );
            *slot = Slot {
                kind: u32::from_le_bytes(rest[at..at + 4].try_into()?),
                ref_a: u32::from_le_bytes(rest[at + 4..at + 8].try_into()?),
                ref_b: u32::from_le_bytes(rest[at + 8..at + 0x0C].try_into()?),
                reloc: rest[at + 0x0C] != 0,
                width,
                stride: rest[at + 0x0F],
                addend: u32::from_le_bytes(rest[at + 0x10..at + 0x14].try_into()?),
            };
        }
        Ok(Self {
            op: u32::from_le_bytes(rest[..4].try_into()?),
            target: u32::from_le_bytes(rest[4..8].try_into()?),
            args: u32::from_le_bytes(rest[8..0x0C].try_into()?),
            slots,
        })
    }

    /// Evaluates one record against the machine core.
    ///
    /// Every dispatched value follows design §02.10.5; the surfaces the
    /// design leaves open (host/native bindings, the 0x61 continuation, the
    /// `0x2B` host exit, reloc operands, 0x00 and the 32-bit divides) and
    /// undispatched values fail by name with their program counter instead of
    /// guessing an effect.
    fn execute(&self, core: &mut Core, pc: usize, rep_pending: &mut bool) -> Result<Flow> {
        match self.op {
            0x00 => bail!(
                "Bishop script pc 0x{pc:x}: opcode 0x00 redispatches in place with no observed effect model (design §02.10.5)"
            ),
            0x01 | 0x02 => self.step_inc_dec(core, pc),
            0x03 => Ok(Flow::Next),
            0x04 => self.step_shld(core, pc),
            0x05 => self.step_shrd(core, pc),
            0x06 => self.step_bswap(core, pc),
            0x07 => self.step_divide(core, pc, true),
            0x08 => self.step_divide(core, pc, false),
            0x09 => self.step_multiply(core, pc, true),
            0x0A => self.step_multiply(core, pc, false),
            0x0B => self.step_neg(core, pc),
            0x0C => self.step_not(core, pc),
            0x0D..=0x1B => self.step_string(core, pc, rep_pending),
            0x1C => {
                core.flags |= FLAG_CF;
                Ok(Flow::Next)
            }
            0x1D => {
                core.flags &= !FLAG_CF;
                Ok(Flow::Next)
            }
            0x1E => {
                core.flags |= FLAG_DF;
                Ok(Flow::Next)
            }
            0x1F => {
                core.flags &= !FLAG_DF;
                Ok(Flow::Next)
            }
            0x20 => {
                core.registers[EDX] = if core.registers[EAX] & 0x8000_0000 != 0 {
                    u32::MAX
                } else {
                    0
                };
                Ok(Flow::Next)
            }
            0x21 => {
                core.flags ^= FLAG_CF;
                Ok(Flow::Next)
            }
            0x22..=0x29 => self.step_rotate_shift(core, pc),
            0x2A => {
                // LOOP (0x756136): ECX-1, jump when it is not zero.
                let counter = core.registers[ECX].wrapping_sub(1);
                core.registers[ECX] = counter;
                if counter != 0 {
                    Ok(Flow::Jump(self.slots[0].addend))
                } else {
                    Ok(Flow::Next)
                }
            }
            0x2B => {
                // JMP (0x756153): kind 0x90 jumps to its record index; any
                // other slot exits to the host, and that continuation contract
                // is not decoded.
                if self.slots[0].kind == KIND_IMMEDIATE {
                    Ok(Flow::Jump(self.slots[0].addend))
                } else {
                    bail!(
                        "Bishop script pc 0x{pc:x}: opcode 0x2b exits to the host through slot kind 0x{:x}; the host continuation contract is not decoded",
                        self.slots[0].kind
                    )
                }
            }
            0x2C..=0x3B => self.step_jcc(core),
            0x3C..=0x4B => self.step_setcc(core, pc),
            0x4C..=0x50 => self.step_arithmetic(core, pc),
            0x51 => self.step_lea(core, pc),
            0x52 => self.step_mov(core, pc),
            0x53 | 0x54 => self.step_extend(core, pc),
            0x55 => self.step_xchg(core, pc),
            0x56..=0x59 => self.step_logic(core, pc),
            0x5A => self.step_push(core, pc),
            0x5B => self.step_pop(core, pc),
            0x5C => {
                // PUSHF (0x757736): push the ctx+0x50 EFLAGS word.
                let flags = core.flags;
                core.push(flags, 4);
                Ok(Flow::Next)
            }
            0x5D => {
                // POPF (0x757751): pop the ctx+0x50 EFLAGS word.
                core.flags = core.pop(4, pc)?;
                Ok(Flow::Next)
            }
            0x5E => {
                // PUSHSTATE (0x75776C): EAX, ECX, EDX, EBX, the saved SP,
                // EBP, ESI, EDI, four bytes each.
                let saved = core.registers[STACK_POINTER];
                for index in [EAX, ECX, EDX, EBX] {
                    core.push(core.registers[index], 4);
                }
                core.push(saved, 4);
                for index in [EBP, ESI, EDI] {
                    core.push(core.registers[index], 4);
                }
                Ok(Flow::Next)
            }
            0x5F => {
                // POPSTATE (0x757820): the pushes above in reverse order,
                // then SP restored from the saved value.
                core.registers[EDI] = core.pop(4, pc)?;
                core.registers[ESI] = core.pop(4, pc)?;
                core.registers[EBP] = core.pop(4, pc)?;
                let saved = core.pop(4, pc)?;
                core.registers[EBX] = core.pop(4, pc)?;
                core.registers[EDX] = core.pop(4, pc)?;
                core.registers[ECX] = core.pop(4, pc)?;
                core.registers[EAX] = core.pop(4, pc)?;
                core.registers[STACK_POINTER] = saved;
                Ok(Flow::Next)
            }
            0x60 | NATIVE_CALL => bail!(
                "Bishop script pc 0x{pc:x}: the call forms are dispatched by Machine::step_native with the machine/host seam; a bare record evaluation has no host binding"
            ),
            0x61 => self.step_ret_yield(pc),
            0x65 => Ok(self.step_jecxz(core, false)),
            0x66 => Ok(self.step_jecxz(core, true)),
            0x232 => self.step_pusharg(core, pc),
            op if dispatched(op) => bail!(
                "Bishop script pc 0x{pc:x}: instruction 0x{op:02x} reaches an engine handler (census E21-6) but has no decoded semantics"
            ),
            op => bail!("Bishop script pc 0x{pc:x}: unknown BSXScript instruction 0x{op:x}"),
        }
    }

    fn slots3(&self, core: &Core, pc: usize) -> Result<[u32; 3]> {
        Ok([
            core.slot_value(self.slots[0], pc)?,
            core.slot_value(self.slots[1], pc)?,
            core.slot_value(self.slots[2], pc)?,
        ])
    }

    /// DEC (0x01, 0x756D1B) and INC (0x02, 0x756C71): slot 0 -/+ 1, written
    /// back with the record's flag mask.
    fn step_inc_dec(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        let [value, _, _] = self.slots3(core, pc)?;
        let width = effective_width(self.slots[0].width);
        let mask = width_mask(width);
        let (result, mode) = if self.op == 0x01 {
            (value.wrapping_sub(1) & mask, Mode::Sub)
        } else {
            (value.wrapping_add(1) & mask, Mode::Add)
        };
        core.slot_write(self.slots[0], result, pc)?;
        core.update_flags(self.target, self.slots[0].width, mode, value, 1, result);
        Ok(Flow::Next)
    }

    /// SHLD (0x04, 0x753D8D): the (v1:v0) pair shifted left by `v2 & 0x1F`;
    /// the low half goes back to slot 0. Helper 0x753AA4 uses 16-bit halves
    /// only for a 16-bit slot and dword halves otherwise. Flags combine the
    /// original slot 0 and slot 1 values with the shifted result in the
    /// handler's addition mode.
    fn step_shld(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        let [low_value, high_value, count] = self.slots3(core, pc)?;
        let width = effective_width(self.slots[0].width);
        let pair_width = if width == 16 { 16 } else { 32 };
        let mask = width_mask(pair_width);
        let mut low = low_value & mask;
        let mut high = high_value & mask;
        for _ in 0..(count & 0x1f) {
            low = ((low << 1) | (high >> (u32::from(pair_width) - 1))) & mask;
            high = (high << 1) & mask;
        }
        core.slot_write(self.slots[0], low, pc)?;
        core.update_flags(
            self.target,
            self.slots[0].width,
            Mode::Add,
            low_value,
            high_value,
            low,
        );
        Ok(Flow::Next)
    }

    /// SHRD (0x05, 0x753E15): the (v1:v0) pair shifted right by `v2 & 0x1F`;
    /// the low half goes back to slot 0 (helper 0x753A20); the flag helper
    /// combines the original slot values in the handler's subtraction mode.
    fn step_shrd(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        let [low_value, high_value, count] = self.slots3(core, pc)?;
        let width = effective_width(self.slots[0].width);
        let pair_width = if width == 16 { 16 } else { 32 };
        let mask = width_mask(pair_width);
        let mut low = low_value & mask;
        let mut high = high_value & mask;
        for _ in 0..(count & 0x1f) {
            low = ((low >> 1) | ((high & 1) << (u32::from(pair_width) - 1))) & mask;
            high = (high >> 1) & mask;
        }
        core.slot_write(self.slots[0], low, pc)?;
        core.update_flags(
            self.target,
            self.slots[0].width,
            Mode::Sub,
            low_value,
            high_value,
            low,
        );
        Ok(Flow::Next)
    }

    /// BSWAP (0x06, 0x753E9D): byte-swaps the 32-bit slot value. The engine's
    /// helper (0x7539CC) returns 0 for a 16-bit operand, an original gap the
    /// design table leaves open, so that width is refused.
    fn step_bswap(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        ensure!(
            self.slots[0].width != 16,
            "Bishop script pc 0x{pc:x}: BSWAP with a 16-bit operand returns 0 in the engine (original gap, design §02.10.5); the width is not modelled"
        );
        let [value, _, _] = self.slots3(core, pc)?;
        core.slot_write(self.slots[0], value.swap_bytes(), pc)?;
        Ok(Flow::Next)
    }

    /// IDIV (0x07, 0x753EFF) and DIV (0x08, 0x754098). The 8- and 16-bit
    /// widths divide a 16- or 32-bit dividend implicitly (AX, DX:AX) and store
    /// quotient and remainder in AX/EAX and AH/DX; the 32-bit width goes
    /// through the engine's signed 64÷64 helpers and is refused.
    fn step_divide(&self, core: &mut Core, pc: usize, signed: bool) -> Result<Flow> {
        let [divisor, _, _] = self.slots3(core, pc)?;
        match effective_width(self.slots[0].width) {
            8 => {
                let dividend = core.accessor_get(21, pc)?; // AX
                let divisor = divisor & 0xff;
                ensure!(
                    divisor != 0,
                    "Bishop script pc 0x{pc:x}: {} divides by zero",
                    if signed { "IDIV" } else { "DIV" }
                );
                let (quotient, remainder) = if signed {
                    let dividend = dividend as u16 as i16 as i32;
                    let divisor = divisor as u8 as i8 as i32;
                    let quotient = dividend.checked_div(divisor).with_context(|| {
                        format!("Bishop script pc 0x{pc:x}: IDIV quotient overflows")
                    })?;
                    (quotient as u32, (dividend % divisor) as u32)
                } else {
                    let dividend = dividend & 0xffff;
                    (dividend / divisor, dividend % divisor)
                };
                core.accessor_set(1, quotient & 0xff, pc)?; // AL
                core.accessor_set(5, remainder & 0xff, pc)?; // AH
            }
            16 => {
                let high = core.accessor_get(23, pc)?; // DX (low word)
                let low = core.accessor_get(21, pc)?; // AX
                let dividend = ((high & 0xffff) << 16) | (low & 0xffff);
                let divisor = divisor & 0xffff;
                ensure!(
                    divisor != 0,
                    "Bishop script pc 0x{pc:x}: {} divides by zero",
                    if signed { "IDIV" } else { "DIV" }
                );
                let (quotient, remainder) = if signed {
                    let dividend = dividend as i32;
                    let divisor = divisor as u16 as i16 as i32;
                    let quotient = dividend.checked_div(divisor).with_context(|| {
                        format!("Bishop script pc 0x{pc:x}: IDIV quotient overflows")
                    })?;
                    (quotient as u32, (dividend % divisor) as u32)
                } else {
                    (dividend / divisor, dividend % divisor)
                };
                core.accessor_set(21, quotient & 0xffff, pc)?; // AX
                core.accessor_set(23, remainder & 0xffff, pc)?; // DX
            }
            _ => bail!(
                "Bishop script pc 0x{pc:x}: {} with a 32-bit operand divides through 0x74D128/0x74D1A4 (signed 64÷64); the sign contract is unresolved",
                if signed { "IDIV" } else { "DIV" }
            ),
        }
        Ok(Flow::Next)
    }

    /// IMUL (0x09, 0x754239) and MUL (0x0A, 0x7545D8), one operand: the
    /// implicit AL/AX/EAX times slot 0, stored to AX / DX:AX / EDX:EAX with
    /// the high half non-zero (MUL) or not sign-extending the low half (IMUL)
    /// setting CF and OF. The two- and three-operand IMUL handler branches are
    /// outside the frozen one-operand catalogue and fail by name.
    fn step_multiply(&self, core: &mut Core, pc: usize, signed: bool) -> Result<Flow> {
        let [operand, _, _] = self.slots3(core, pc)?;
        let width = effective_width(self.slots[0].width);
        if signed && width != 8 {
            ensure!(
                self.slots[0].kind != KIND_NIL,
                "Bishop script pc 0x{pc:x}: IMUL without a destination slot leaves the handler's product cell undefined"
            );
            ensure!(
                self.slots[1].kind == KIND_NIL && self.slots[2].kind == KIND_NIL,
                "Bishop script pc 0x{pc:x}: IMUL with slots 1/2 populated selects the two/three-operand handler branch, outside the frozen one-operand catalogue"
            );
        }
        let overflow = match width {
            8 => {
                let accumulator = core.accessor_get(1, pc)?; // AL
                if signed {
                    let product =
                        (accumulator as u8 as i8 as i16) * (operand as u8 as i8 as i16);
                    core.accessor_set(21, product as u16 as u32, pc)?; // AX
                    product != (product as u8 as i8 as i16)
                } else {
                    let product = (accumulator as u8 as u16) * (operand as u8 as u16);
                    core.accessor_set(21, u32::from(product), pc)?;
                    product > 0xff
                }
            }
            16 => {
                let accumulator = core.accessor_get(21, pc)?; // AX
                if signed {
                    let product = (accumulator as u16 as i16 as i32)
                        * (operand as u16 as i16 as i32);
                    core.accessor_set(21, (product as u32) & 0xffff, pc)?; // AX
                    core.accessor_set(23, ((product as u32) >> 16) & 0xffff, pc)?; // DX
                    product != (product as i16 as i32)
                } else {
                    let product = (accumulator & 0xffff) * (operand & 0xffff);
                    core.accessor_set(21, product & 0xffff, pc)?;
                    core.accessor_set(23, product >> 16, pc)?;
                    product >> 16 != 0
                }
            }
            _ => {
                let accumulator = core.accessor_get(37, pc)?; // EAX
                if signed {
                    let product = (accumulator as i32 as i64) * (operand as i32 as i64);
                    core.accessor_set(37, product as u32, pc)?; // EAX
                    core.accessor_set(39, (product >> 32) as u32, pc)?; // EDX
                    product != (product as i32 as i64)
                } else {
                    let product = u64::from(accumulator) * u64::from(operand);
                    core.accessor_set(37, product as u32, pc)?;
                    core.accessor_set(39, (product >> 32) as u32, pc)?;
                    product >> 32 != 0
                }
            }
        };
        core.set_flag(FLAG_CF, overflow);
        core.set_flag(FLAG_OF, overflow);
        Ok(Flow::Next)
    }

    /// NEG (0x0B, 0x754829): 0 - slot 0 written back, flags as a subtraction.
    fn step_neg(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        let [value, _, _] = self.slots3(core, pc)?;
        let mask = width_mask(effective_width(self.slots[0].width));
        let result = 0u32.wrapping_sub(value) & mask;
        core.slot_write(self.slots[0], result, pc)?;
        core.update_flags(self.target, self.slots[0].width, Mode::Sub, 0, value, result);
        Ok(Flow::Next)
    }

    /// NOT (0x0C, 0x7548D0): bitwise complement written back, no flags.
    fn step_not(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        let [value, _, _] = self.slots3(core, pc)?;
        let mask = width_mask(effective_width(self.slots[0].width));
        core.slot_write(self.slots[0], !value & mask, pc)?;
        Ok(Flow::Next)
    }

    /// The string family 0x0D..=0x1B (handler 0x754950): MOVS, STOS, LODS,
    /// CMPS and SCAS at byte/word/dword width, cursors in r10/r11, REP
    /// prefixes 0xF2/0xF3 counted by ECX. A prefixed record performs one
    /// iteration per budget unit; the cursors, count and ZF condition in the
    /// core make the same record a faithful continuation.
    fn step_string(&self, core: &mut Core, pc: usize, rep_pending: &mut bool) -> Result<Flow> {
        let bytes = match self.op {
            0x0D | 0x10 | 0x13 | 0x16 | 0x19 => 1,
            0x0E | 0x11 | 0x14 | 0x17 | 0x1A => 2,
            _ => 4,
        };
        let bits = bytes * 8;
        let mask = width_mask(bits);
        let prefix = (self.args & 0xff) as u8;
        let repeat = matches!(prefix, 0xF2 | 0xF3);
        if repeat && core.registers[ECX] == 0 {
            return Ok(Flow::Next);
        }
        match self.op {
            0x0D..=0x0F => {
                let value = core
                    .memory
                    .read(core.registers[STRING_SOURCE], bytes, pc)?;
                core.memory
                    .write(core.registers[STRING_TARGET], bytes, value);
            }
            0x10..=0x12 => {
                let value = core.accessor_get(accumulator_accessor(bytes), pc)?;
                core.memory
                    .write(core.registers[STRING_TARGET], bytes, value);
            }
            0x13..=0x15 => {
                let value = core
                    .memory
                    .read(core.registers[STRING_SOURCE], bytes, pc)?;
                core.accessor_set(accumulator_accessor(bytes), value, pc)?;
            }
            0x16..=0x18 => {
                let source = core
                    .memory
                    .read(core.registers[STRING_SOURCE], bytes, pc)?;
                let target = core
                    .memory
                    .read(core.registers[STRING_TARGET], bytes, pc)?;
                core.update_flags(0x9F, bits, Mode::Sub, source, target, source.wrapping_sub(target) & mask);
            }
            0x19..=0x1B => {
                let accumulator = core.accessor_get(accumulator_accessor(bytes), pc)?;
                let target = core
                    .memory
                    .read(core.registers[STRING_TARGET], bytes, pc)?;
                core.update_flags(0x9F, bits, Mode::Sub, accumulator, target, accumulator.wrapping_sub(target) & mask);
            }
            _ => unreachable!("string opcode range"),
        }
        let delta = if core.flags & FLAG_DF != 0 {
            0u32.wrapping_sub(u32::from(bytes))
        } else {
            u32::from(bytes)
        };
        let (update_source, update_target) = match self.op {
            0x0D..=0x0F | 0x16..=0x18 => (true, true),
            0x10..=0x12 | 0x19..=0x1B => (false, true),
            _ => (true, false),
        };
        if update_source {
            core.registers[STRING_SOURCE] = core.registers[STRING_SOURCE].wrapping_add(delta);
        }
        if update_target {
            core.registers[STRING_TARGET] = core.registers[STRING_TARGET].wrapping_add(delta);
        }
        if repeat {
            let remaining = core.registers[ECX].wrapping_sub(1);
            core.registers[ECX] = remaining;
            let continued = match self.op {
                0x16..=0x1B => {
                    let zero = core.flags & FLAG_ZF != 0;
                    if prefix == 0xF3 { zero } else { !zero }
                }
                _ => true,
            };
            if continued && remaining > 0 {
                *rep_pending = true;
                return Ok(Flow::Again);
            }
        }
        *rep_pending = false;
        Ok(Flow::Next)
    }

    /// RCR/RCL/SHL/SAR/ROL/ROR/SHR (0x22..=0x29; 0x28 aliases SHL). Rotates
    /// move through CF and set CF/OF in the loop; SHL/SHR/SAR finish with the
    /// record's flag mask through the generic helper. The count is
    /// `(v1 & 0xFF) % 32`.
    fn step_rotate_shift(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        let [value, raw_count, _] = self.slots3(core, pc)?;
        let width = effective_width(self.slots[0].width);
        let mask = width_mask(width);
        let count = (raw_count & 0xff) % 32;
        let value = value & mask;
        // The handler feeds the count to x86 shifts (SHL/SHR/SAR) whose
        // pre-shift is undefined above the operand width; the mask is %32, so
        // a narrow slot can carry such a count. Counts up to the width are
        // well defined by the handler's two shifts and are evaluated below.
        if matches!(self.op, 0x24 | 0x25 | 0x28 | 0x29) && count > u32::from(width) {
            bail!(
                "Bishop script pc 0x{pc:x}: shift count {count} exceeds the {width}-bit operand; the handler's pre-shift is undefined at that count"
            );
        }
        match self.op {
            0x22 => {
                // RCR (0x754EDC): rotate right through CF.
                let mut result = value;
                for _ in 0..count {
                    let carry_in = core.flags & FLAG_CF != 0;
                    let carry_out = result & 1 != 0;
                    result = (result >> 1)
                        | if carry_in { sign_bit(width) } else { 0 };
                    core.set_flag(FLAG_CF, carry_out);
                }
                if count == 1 {
                    core.set_flag(FLAG_OF, (result ^ value) & sign_bit(width) != 0);
                }
                core.slot_write(self.slots[0], result, pc)?;
            }
            0x23 => {
                // RCL (0x755167): rotate left through CF.
                let mut result = value;
                for _ in 0..count {
                    let carry_in = core.flags & FLAG_CF != 0;
                    let carry_out = result & sign_bit(width) != 0;
                    result = ((result << 1) & mask) | u32::from(carry_in);
                    core.set_flag(FLAG_CF, carry_out);
                }
                if count == 1 {
                    core.set_flag(FLAG_OF, (result ^ value) & sign_bit(width) != 0);
                }
                core.slot_write(self.slots[0], result, pc)?;
            }
            0x24 | 0x28 => {
                // SHL (0x7553DE, aliased by 0x28).
                if count == 0 {
                    let helper_mask = self.target & !(0x2 | 0x8 | 0x10);
                    core.slot_write(self.slots[0], value, pc)?;
                    core.update_flags(helper_mask, self.slots[0].width, Mode::Add, value, raw_count, value);
                } else {
                    let result = if count >= u32::from(width) {
                        0
                    } else {
                        (value << count) & mask
                    };
                    let carry = count <= u32::from(width)
                        && (value >> (u32::from(width) - count)) & 1 != 0;
                    core.set_flag(FLAG_CF, carry);
                    if count == 1 {
                        core.set_flag(FLAG_OF, (result ^ value) & sign_bit(width) != 0);
                    }
                    core.slot_write(self.slots[0], result, pc)?;
                    core.update_flags(self.target, self.slots[0].width, Mode::Add, value, raw_count, result);
                }
            }
            0x25 => {
                // SAR (0x755657): arithmetic right shift with sign fill.
                if count == 0 {
                    let helper_mask = self.target & !(0x2 | 0x8 | 0x10);
                    core.slot_write(self.slots[0], value, pc)?;
                    core.update_flags(helper_mask, self.slots[0].width, Mode::Sub, value, raw_count, value);
                } else {
                    let signed = match width {
                        8 => (value as u8 as i8) as i32,
                        16 => (value as u16 as i16) as i32,
                        _ => value as i32,
                    };
                    let result = ((signed >> count.min(31)) as u32) & mask;
                    let carry = ((signed as u32) >> (count - 1)) & 1 != 0;
                    core.set_flag(FLAG_CF, carry);
                    if count == 1 {
                        core.set_flag(FLAG_OF, (result ^ value) & sign_bit(width) != 0);
                    }
                    core.slot_write(self.slots[0], result, pc)?;
                    core.update_flags(self.target, self.slots[0].width, Mode::Sub, value, raw_count, result);
                }
            }
            0x26 => {
                // ROL (0x75592F): the handler pre-rotates by (count-1) mod
                // width, takes CF from the pre-rotated top bit, then rotates
                // once more.
                let mut result = value;
                if count != 0 {
                    let pre = rotate_left(value, (count - 1) & (u32::from(width) - 1), width);
                    let carry = pre & sign_bit(width) != 0;
                    result = rotate_left(pre, 1, width);
                    core.set_flag(FLAG_CF, carry);
                    if count == 1 {
                        core.set_flag(FLAG_OF, (result ^ value) & sign_bit(width) != 0);
                    }
                }
                core.slot_write(self.slots[0], result, pc)?;
            }
            0x27 => {
                // ROR (0x755BF1): mirror of ROL.
                let mut result = value;
                if count != 0 {
                    let pre = rotate_right(value, (count - 1) & (u32::from(width) - 1), width);
                    let carry = pre & 1 != 0;
                    result = rotate_right(pre, 1, width);
                    core.set_flag(FLAG_CF, carry);
                    if count == 1 {
                        core.set_flag(FLAG_OF, (result ^ value) & sign_bit(width) != 0);
                    }
                }
                core.slot_write(self.slots[0], result, pc)?;
            }
            _ => {
                // SHR (0x755EB2).
                if count == 0 {
                    let helper_mask = self.target & !(0x2 | 0x8 | 0x10);
                    core.slot_write(self.slots[0], value, pc)?;
                    core.update_flags(helper_mask, self.slots[0].width, Mode::Sub, value, raw_count, value);
                } else {
                    let result = if count >= u32::from(width) {
                        0
                    } else {
                        value >> count
                    };
                    let carry = count <= u32::from(width)
                        && (value >> (count - 1)) & 1 != 0;
                    core.set_flag(FLAG_CF, carry);
                    if count == 1 {
                        core.set_flag(FLAG_OF, (result ^ value) & sign_bit(width) != 0);
                    }
                    core.slot_write(self.slots[0], result, pc)?;
                    core.update_flags(self.target, self.slots[0].width, Mode::Sub, value, raw_count, result);
                }
            }
        }
        Ok(Flow::Next)
    }

    /// Jcc 0x2C..=0x3B, one handler per condition (0x7561D8..0x75645A). The
    /// target is the record index in slot 0's addend.
    fn step_jcc(&self, core: &Core) -> Result<Flow> {
        Ok(if condition(self.op - 0x2C, core) {
            Flow::Jump(self.slots[0].addend)
        } else {
            Flow::Next
        })
    }

    /// SETcc 0x3C..=0x4B, one handler per condition (0x756490..0x7569A6):
    /// slot 0 receives 1 when its condition holds and 0 otherwise. The handler
    /// queries the flag word through 0x7539C4 and writes through the slot
    /// helper, so a nil or immediate slot discards the value.
    fn step_setcc(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        let value = u32::from(condition(self.op - 0x3C, core));
        core.slot_write(self.slots[0], value, pc)?;
        Ok(Flow::Next)
    }

    /// ADC (0x4C, 0x756A08), ADD (0x4D, 0x756BCF), SBB (0x4E, 0x756DC5),
    /// SUB (0x4F, 0x756F86) and CMP (0x50, 0x757028): `v0 ± v1 ± CF` at slot
    /// 0's width, written back except for CMP, then the record's flag mask
    /// through the generic helper (addition mode for ADC/ADD, subtraction for
    /// SBB/SUB/CMP; the helper's carry rule is `result < v0` / `result > v0`).
    fn step_arithmetic(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        let [left, right, _] = self.slots3(core, pc)?;
        let mask = width_mask(effective_width(self.slots[0].width));
        let carry = u32::from(core.flags & FLAG_CF != 0);
        let (result, mode) = match self.op {
            0x4C => ((left.wrapping_add(right).wrapping_add(carry)) & mask, Mode::Add),
            0x4D => ((left.wrapping_add(right)) & mask, Mode::Add),
            0x4E => ((left.wrapping_sub(right).wrapping_sub(carry)) & mask, Mode::Sub),
            _ => ((left.wrapping_sub(right)) & mask, Mode::Sub),
        };
        if self.op != 0x50 {
            core.slot_write(self.slots[0], result, pc)?;
        }
        core.update_flags(self.target, self.slots[0].width, mode, left, right, result);
        Ok(Flow::Next)
    }

    /// LEA (0x51, 0x7570A0): slot 0 receives slot 1's address. The resolver
    /// 0x753244 returns the computed address instead of the memory value for a
    /// `0x8D` slot 1 of a `0x51` record (0x75334D–0x75335A), so no read
    /// happens there; every other slot kind resolves normally.
    fn step_lea(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        core.slot_value(self.slots[0], pc)?;
        let value = if self.slots[1].kind == KIND_MEMORY {
            core.slot_address(self.slots[1], pc)?
        } else {
            core.slot_value(self.slots[1], pc)?
        };
        core.slot_value(self.slots[2], pc)?;
        core.slot_write(self.slots[0], value, pc)?;
        Ok(Flow::Next)
    }

    /// MOV (0x52, 0x7570FA). With `args` byte 1 clear, slot 0 receives slot 1
    /// through the resolver. A non-zero sub-form byte takes the handler's
    /// indirect branch, which loads or stores through the x86 VM data segment
    /// (helpers 0x752980/0x752984, `fs:[address]`); address 0 aliases the
    /// ctx+0x40 SEH head, but the segment base is not determined, so that
    /// branch is refused by name.
    fn step_mov(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        let sub_form = self.sub_form();
        if sub_form != 0 {
            bail!(
                "Bishop script pc 0x{pc:x}: MOV sub-form byte 0x{sub_form:02x} (args 0x{:08x}) loads or stores through the x86 VM data segment (helpers 0x752980/0x752984, fs:[address]); the segment base is not determined (design §02.10.5)",
                self.args
            );
        }
        core.slot_value(self.slots[0], pc)?;
        let value = core.slot_value(self.slots[1], pc)?;
        core.slot_value(self.slots[2], pc)?;
        core.slot_write(self.slots[0], value, pc)?;
        Ok(Flow::Next)
    }

    /// MOVZX (0x53, 0x757240) and MOVSX (0x54, 0x7572D1): the source widens
    /// into slot 0. The handler branches on the raw width bytes — a 16-bit
    /// destination extends an 8-bit source, a 32-bit destination extends an
    /// 8- or 16-bit source, and every other pair passes the resolved source
    /// through unchanged. The 16-bit destination keeps its upper half zero
    /// (the handler's `mov word` into a zeroed cell), so a full-dword slot
    /// written at width 16 receives the 16-bit sign extension, not 32 bits.
    fn step_extend(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        core.slot_value(self.slots[0], pc)?;
        let value = core.slot_value(self.slots[1], pc)?;
        core.slot_value(self.slots[2], pc)?;
        let (dst, src) = (self.slots[0].width, self.slots[1].width);
        let extended = match (self.op, dst, src) {
            (0x53, 16, 8) | (0x53, 32, 8) => value & 0xff,
            (0x53, 32, 16) => value & 0xffff,
            (0x54, 16, 8) => u32::from((value as u8 as i8 as i16) as u16),
            (0x54, 32, 8) => (value as u8 as i8) as i32 as u32,
            (0x54, 32, 16) => (value as u16 as i16) as i32 as u32,
            _ => value,
        };
        core.slot_write(self.slots[0], extended, pc)?;
        Ok(Flow::Next)
    }

    /// XCHG (0x55, 0x757360): slot 0 and slot 1 swap through the write
    /// helper, each at its own width (the handler's two enabled slot writes).
    fn step_xchg(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        let left = core.slot_value(self.slots[0], pc)?;
        let right = core.slot_value(self.slots[1], pc)?;
        core.slot_value(self.slots[2], pc)?;
        core.slot_write(self.slots[0], right, pc)?;
        core.slot_write(self.slots[1], left, pc)?;
        Ok(Flow::Next)
    }

    /// XOR (0x56, 0x7573B4), AND (0x57, 0x757456), TEST (0x58, 0x7574F8) and
    /// OR (0x59, 0x757570): a bitwise combine at slot 0's width, written back
    /// except for TEST. The handlers call the flag helper in its subtraction
    /// mode; the sample mask 0x811A force-clears CF and OF and selects
    /// PF/ZF/SF, which the generic helper reproduces regardless of mode.
    fn step_logic(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        let [left, right, _] = self.slots3(core, pc)?;
        let mask = width_mask(effective_width(self.slots[0].width));
        let result = match self.op {
            0x56 => left ^ right,
            0x57 | 0x58 => left & right,
            _ => left | right,
        } & mask;
        if self.op != 0x58 {
            core.slot_write(self.slots[0], result, pc)?;
        }
        core.update_flags(self.target, self.slots[0].width, Mode::Sub, left, right, result);
        Ok(Flow::Next)
    }

    /// PUSH (0x5A, 0x757612): `ESP -= width`, then the slot value. The
    /// handler's `args` byte-1 sub-form (0x49 in the samples) skips the
    /// resolver and pushes the saved SEH chain head at ctx+0x40 instead.
    fn step_push(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        if self.sub_form() != 0 {
            let saved = core.seh_head;
            core.push(saved, 4);
            return Ok(Flow::Next);
        }
        let [value, _, _] = self.slots3(core, pc)?;
        core.push(value, bytes_for_width(self.slots[0].width));
        Ok(Flow::Next)
    }

    /// POP (0x5B, 0x7576A1, reached through the comparison chain at
    /// 0x753CEA): read at ESP into slot 0, then `ESP += width`. The `args`
    /// byte-1 sub-form pops the value into the ctx+0x40 SEH chain head.
    fn step_pop(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        if self.sub_form() != 0 {
            core.seh_head = core.pop(4, pc)?;
            return Ok(Flow::Next);
        }
        let value = core.pop(bytes_for_width(self.slots[0].width), pc)?;
        core.slot_write(self.slots[0], value, pc)?;
        Ok(Flow::Next)
    }

    /// RET/YIELD (0x61, 0x757979): the handler returns slot 0's raw addend
    /// plus the payload base to the host (`mov eax, [ebx+0x1c]; add eax,
    /// [0x7D98B0]`). The continuation contract at the returned VM-thunk
    /// address is not decoded, so the record is refused with that value.
    fn step_ret_yield(&self, pc: usize) -> Result<Flow> {
        let value = self.slots[0].addend.wrapping_add(PAYLOAD_BASE);
        bail!(
            "Bishop script pc 0x{pc:x}: RET/YIELD returns 0x{value:08x} to the host (slot 0 addend 0x{:08x} + the payload base at 0x7D98B0); the host continuation contract is not decoded",
            self.slots[0].addend
        )
    }

    /// JECXZ-16 (0x65, 0x756193) and JECXZ-32 (0x66, 0x7561B6): jump to slot
    /// 0's record index when CX (accessor 0x16, the low word of ECX) or ECX
    /// (accessor 0x26, the full dword) is zero; otherwise fall through.
    fn step_jecxz(&self, core: &Core, full: bool) -> Flow {
        let zero = if full {
            core.registers[ECX] == 0
        } else {
            core.registers[ECX] & 0xffff == 0
        };
        if zero {
            Flow::Jump(self.slots[0].addend)
        } else {
            Flow::Next
        }
    }

    /// PUSHARG+JMP (0x232, 0x757935, reached through the comparison chain's
    /// `sub eax,0x1cc; je`): resolve the three slots, push slot 1's value plus
    /// the payload base (0x757959–0x75796F) as the continuation token, then
    /// continue at slot 0's raw record index (E27-4: the small immediate is
    /// never re-based).
    fn step_pusharg(&self, core: &mut Core, pc: usize) -> Result<Flow> {
        let [_, argument, _] = self.slots3(core, pc)?;
        core.push(argument.wrapping_add(PAYLOAD_BASE), 4);
        Ok(Flow::Jump(self.slots[0].addend))
    }

    /// `args` byte 1: the sub-form selector (0x49 = SEH chain cell in the
    /// samples, design §02.10.5 record model).
    fn sub_form(&self) -> u8 {
        (self.args >> 8) as u8
    }
}

/// The sixteen x86 condition codes shared by Jcc `0x2C..=0x3B` and SETcc
/// `0x3C..=0x4B`, in handler order: 0 Z, 1 NZ, 2 S, 3 NS, 4 P, 5 NP, 6 O,
/// 7 NO, 8 L, 9 GE, 10 LE, 11 G, 12 B, 13 AE, 14 BE, 15 A. Each handler
/// queries the flag word through 0x7539C4 and combines the bits below.
fn condition(code: u32, core: &Core) -> bool {
    let zf = core.flags & FLAG_ZF != 0;
    let sf = core.flags & FLAG_SF != 0;
    let cf = core.flags & FLAG_CF != 0;
    let pf = core.flags & FLAG_PF != 0;
    let of = core.flags & FLAG_OF != 0;
    match code {
        0 => zf,
        1 => !zf,
        2 => sf,
        3 => !sf,
        4 => pf,
        5 => !pf,
        6 => of,
        7 => !of,
        8 => sf != of,
        9 => sf == of,
        10 => zf || sf != of,
        11 => !zf && sf == of,
        12 => cf,
        13 => !cf,
        14 => cf || zf,
        15 => !cf && !zf,
        _ => unreachable!("condition code"),
    }
}

fn accumulator_accessor(bytes: u8) -> u32 {
    match bytes {
        1 => 1,  // AL
        2 => 21, // AX
        _ => 37, // EAX
    }
}

/// The opcode ranges the engine dispatches (design §02.10.5): each table holds
/// 58 entries (0x753B90), 21 (0x753C96) and 10 (0x753D08); the comparison
/// chain adds `0x5B` (`cmp eax,0x5B; je 0x7576A1`), `0x60`, `0x61`, `0x65`,
/// `0x66` and `0x232` (`sub eax,0x1cc; je`), and the main loop dispatches
/// `0x231` inline. The 102 values below are the frozen reachable census;
/// `0x233` has no handler and is not part of it.
///
/// Each range carries its design §02.10.1 grade (`已证语义` proven semantics,
/// `仅形态` form only, `未解码` undecoded), every value its handler RVA or
/// 02.8 round record, and the ❓ shapes the freeze leaves local. The eight ❓
/// values stay named refusals in `Record::execute`:
///
/// | # | Range | Grade | Per-value evidence (handler RVA / round record) | ❓ |
/// |---|---|---|---|---|
/// | 1 | `0x00–0x39` | 已证语义 | `0x00` 0x753b36 (loop top; 2 samples never executed) · `0x01` 0x756d1b · `0x02` 0x756c71 · `0x03` 0x753d87 · `0x04` 0x753d8d · `0x05` 0x753e15 · `0x06` 0x753e9d · `0x07` 0x753eff · `0x08` 0x754098 · `0x09` 0x754239 · `0x0a` 0x7545d8 · `0x0b` 0x754829 · `0x0c` 0x7548d0 · `0x0d`–`0x1b` 0x754950 · `0x1c` 0x754e2e · `0x1d` 0x754e46 · `0x1e` 0x754e5e · `0x1f` 0x754e76 · `0x20` 0x754e8e · `0x21` 0x754eb1 · `0x22` 0x754edc · `0x23` 0x755167 · `0x24` 0x7553de · `0x25` 0x755657 · `0x26` 0x75592f · `0x27` 0x755bf1 · `0x28` 0x7553de (SHL alias) · `0x29` 0x755eb2 · `0x2a` 0x756136 · `0x2b` 0x756153 · `0x2c` 0x7561d8 (round128/130 record 0xcf342f) · `0x2d` 0x7561fa · `0x2e` 0x75621c · `0x2f` 0x75623e · `0x30` 0x756260 · `0x31` 0x756282 · `0x32` 0x7562a4 · `0x33` 0x7562c6 · `0x34` 0x7562e8 · `0x35` 0x75631c · `0x36` 0x756350 · `0x37` 0x756398 · `0x38` 0x7563e0 · `0x39` 0x756402 | `0x00`, `0x06`, `0x07`, `0x08`, `0x2b` |
/// | 2 | `0x3a` | 已证语义 | `0x3a` 0x756424 (chain `je 0x753b7e`) | — |
/// | 3 | `0x3b–0x4f` | 已证语义 | `0x3b` 0x75645a · `0x3c` 0x756490 · `0x3d` 0x7564de · `0x3e` 0x75652c · `0x3f` 0x75657a · `0x40` 0x7565c8 · `0x41` 0x756616 · `0x42` 0x756664 · `0x43` 0x7566b2 · `0x44` 0x756700 · `0x45` 0x756760 · `0x46` 0x7567c0 · `0x47` 0x756834 · `0x48` 0x7568a8 · `0x49` 0x7568f6 · `0x4a` 0x756944 · `0x4b` 0x7569a6 · `0x4c` 0x756a08 · `0x4d` 0x756bcf (round130 record 0xcc6d77) · `0x4e` 0x756dc5 · `0x4f` 0x756f86 | — |
/// | 4 | `0x50` | 已证语义 | `0x50` 0x757028 (round130 record 0xcf33e7) | — |
/// | 5 | `0x51–0x5a` | 已证语义 | `0x51` 0x7570a0 · `0x52` 0x7570fa · `0x53` 0x757240 · `0x54` 0x7572d1 · `0x55` 0x757360 · `0x56` 0x7573b4 (round130 record 0xca7967) · `0x57` 0x757456 · `0x58` 0x7574f8 · `0x59` 0x757570 · `0x5a` 0x757612 | `0x52`, `0x55` |
/// | 6 | `0x5b` | 已证语义 | `0x5b` 0x7576a1 (chain `cmp eax,0x5b; je 0x7576a1` at 0x753cea; 2,042 samples) | — |
/// | 7 | `0x5c–0x5f` | 已证语义 | `0x5c` 0x757736 · `0x5d` 0x757751 (round130 pushfd/popfd) · `0x5e` 0x75776c · `0x5f` 0x757820 (base-relative push order, errata) | — |
/// | 8 | `0x60–0x61` | 已证语义 | `0x60` 0x7578d4 (round125 `0x00022764 + 0x5FD000 = 0x61F764`) · `0x61` 0x757979 (974 samples) | `0x61` |
/// | 9 | `0x65–0x66` | 已证语义 | `0x65` 0x756193 · `0x66` 0x7561b6 | — |
/// | 10 | `0x231–0x232` | 已证语义 | `0x231` inline 0x753b4d (target `[rec+4] + [0x7d98ac]`, args rec+8) · `0x232` 0x757935 (token push 0x757960–0x75796f; chain `sub eax,0x1cc`) | — |
///
/// The chain never reaches `0x62–0x64`, `0x67–0x230` or `0x233` and above;
/// they stay `未解码` (no located handler) and fail as unknown instructions,
/// not as census refusals. `UNDISPATCHED_GAPS` pins them.
///
/// ❓ Supplementary-evidence list — read-only static evidence only
/// (disassembly, dumps, existing emulation logs; 02.8 is final and adds no
/// original-runtime probes):
///
/// - `0x00` — redispatches in place; 2 samples, never observed executing.
///   Prove the halt/placeholder meaning from the loop top 0x753b36 and a
///   loader trace.
/// - `0x06` — a 16-bit BSWAP returns 0 through helper 0x7539cc (original
///   gap). Prove the helper branch; the width is refused until then.
/// - `0x07` — 32-bit IDIV divides through 0x74d128; prove the signed 64÷64
///   sign contract before admitting the width.
/// - `0x08` — 32-bit DIV shares 0x74d128 and may deviate from x86 DIV for a
///   dividend ≥ 2^31; prove the helper before admitting the width.
/// - `0x2b` — a non-immediate slot exits to the host; prove the continuation
///   from the exit path 0x757985→0x7579b2 and the thunk page.
/// - `0x52` — `args` byte 1 loads or stores through `fs:[address]`
///   (0x752980/0x752984); the segment base is undetermined (address 0
///   aliases ctx+0x40). Prove the base from the fs-selector writes.
/// - `0x55` — the double-slot write is named XCHG (0x757360); behaviour
///   acceptance is pending the two-writer census.
/// - `0x61` — RET/YIELD returns a VM-thunk address (0x757979); prove the
///   host continuation contract at that thunk.
///
/// ⊘ No value may gain semantics from generic x86/VM-family common sense; a
/// shape outside the proven model stays a named refusal in `Record::execute`.
pub const DISPATCH: &[(u32, u32)] = &[
    (0x00, 0x39),
    (0x3A, 0x3A),
    (0x3B, 0x4F),
    (0x50, 0x50),
    (0x51, 0x5A),
    (0x5B, 0x5B),
    (0x5C, 0x5F),
    (0x60, 0x61),
    (0x65, 0x66),
    (0x231, 0x232),
];

/// The design §02.10.1 grade of a range or value.
///
/// - `Proven` (`已证语义`): every reachable value's effect model is proven by a
///   handler body or a runtime record and implemented;
/// - `FormOnly` (`仅形态`): the handler entry and body are located, but at
///   least one value's overall effect is unproven;
/// - `Undecoded` (`未解码`): no handler is located.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpcodeGrade {
    Proven,
    FormOnly,
    Undecoded,
}

impl OpcodeGrade {
    /// The design's vocabulary label, as used by the tables here and in
    /// `docs/native-api/bishop.md`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Proven => "已证语义",
            Self::FormOnly => "仅形态",
            Self::Undecoded => "未解码",
        }
    }
}

/// One graded `DISPATCH` range: its grade, and the table or chain that
/// dispatches it.
#[derive(Clone, Copy, Debug)]
pub struct OpcodeRange {
    pub low: u32,
    pub high: u32,
    pub grade: OpcodeGrade,
    pub evidence: &'static str,
}

/// The ten dispatch ranges with their design §02.10.1 grade (10 区间). All are
/// `已证语义`; the per-value evidence and the ❓ shapes are on [`DISPATCH`].
pub const OPCODE_RANGES: &[OpcodeRange] = &[
    OpcodeRange {
        low: 0x00,
        high: 0x39,
        grade: OpcodeGrade::Proven,
        evidence: "table @0x753b90 (58 entries); handlers 0x753b36/0x753d87..0x756402",
    },
    OpcodeRange {
        low: 0x3A,
        high: 0x3A,
        grade: OpcodeGrade::Proven,
        evidence: "chain 0x753b75-0x753b7e: je 0x756424",
    },
    OpcodeRange {
        low: 0x3B,
        high: 0x4F,
        grade: OpcodeGrade::Proven,
        evidence: "table @0x753c96 (21 entries); handlers 0x75645a..0x756f86",
    },
    OpcodeRange {
        low: 0x50,
        high: 0x50,
        grade: OpcodeGrade::Proven,
        evidence: "chain 0x753c78: je 0x757028; round130 record 0xcf33e7",
    },
    OpcodeRange {
        low: 0x51,
        high: 0x5A,
        grade: OpcodeGrade::Proven,
        evidence: "table @0x753d08 (10 entries); handlers 0x7570a0..0x757612",
    },
    OpcodeRange {
        low: 0x5B,
        high: 0x5B,
        grade: OpcodeGrade::Proven,
        evidence: "chain 0x753cea: cmp eax,0x5b; je 0x7576a1",
    },
    OpcodeRange {
        low: 0x5C,
        high: 0x5F,
        grade: OpcodeGrade::Proven,
        evidence: "chain 0x753d30-0x753d53: 0x757736/0x757751/0x75776c/0x757820",
    },
    OpcodeRange {
        low: 0x60,
        high: 0x61,
        grade: OpcodeGrade::Proven,
        evidence: "chain 0x753d30/0x753d5e: 0x7578d4/0x757979; round125 target 0x61f764",
    },
    OpcodeRange {
        low: 0x65,
        high: 0x66,
        grade: OpcodeGrade::Proven,
        evidence: "chain sub eax,4; dec eax: 0x756193/0x7561b6",
    },
    OpcodeRange {
        low: 0x231,
        high: 0x232,
        grade: OpcodeGrade::Proven,
        evidence: "inline 0x753b4d; chain sub eax,0x1cc: 0x757935",
    },
];

/// One dispatched value with its grade, evidence anchor and ❓ shape. `open`
/// is empty when the frozen effect model has no local gap.
#[derive(Clone, Copy, Debug)]
pub struct OpcodeEntry {
    pub op: u32,
    pub grade: OpcodeGrade,
    /// Handler RVA, or the 02.8 round record that observed the value.
    pub evidence: &'static str,
    /// The ❓ local shape; empty when the effect model is complete.
    pub open: &'static str,
}

/// The 102 dispatched values, ascending, one entry each (the machine-readable
/// twin of the [`DISPATCH`] doc table).
pub const OPCODE_CATALOG: &[OpcodeEntry] = &[
    OpcodeEntry { op: 0x0000, grade: OpcodeGrade::Proven, evidence: "loop top 0x753b36; 2 samples, never observed", open: "halt/placeholder meaning unobserved; prove from 0x753b36 loop-top and a loader trace" },
    OpcodeEntry { op: 0x0001, grade: OpcodeGrade::Proven, evidence: "handler 0x756d1b", open: "" },
    OpcodeEntry { op: 0x0002, grade: OpcodeGrade::Proven, evidence: "handler 0x756c71", open: "" },
    OpcodeEntry { op: 0x0003, grade: OpcodeGrade::Proven, evidence: "handler 0x753d87", open: "" },
    OpcodeEntry { op: 0x0004, grade: OpcodeGrade::Proven, evidence: "handler 0x753d8d", open: "" },
    OpcodeEntry { op: 0x0005, grade: OpcodeGrade::Proven, evidence: "handler 0x753e15", open: "" },
    OpcodeEntry { op: 0x0006, grade: OpcodeGrade::Proven, evidence: "handler 0x753e9d", open: "16-bit operand returns 0 in helper 0x7539cc (original gap); width refused" },
    OpcodeEntry { op: 0x0007, grade: OpcodeGrade::Proven, evidence: "handler 0x753eff", open: "32-bit path divides through 0x74d128; signed 64/64 sign contract unresolved" },
    OpcodeEntry { op: 0x0008, grade: OpcodeGrade::Proven, evidence: "handler 0x754098", open: "32-bit path through 0x74d128 may deviate from x86 DIV for dividend >= 2^31" },
    OpcodeEntry { op: 0x0009, grade: OpcodeGrade::Proven, evidence: "handler 0x754239", open: "" },
    OpcodeEntry { op: 0x000a, grade: OpcodeGrade::Proven, evidence: "handler 0x7545d8", open: "" },
    OpcodeEntry { op: 0x000b, grade: OpcodeGrade::Proven, evidence: "handler 0x754829", open: "" },
    OpcodeEntry { op: 0x000c, grade: OpcodeGrade::Proven, evidence: "handler 0x7548d0", open: "" },
    OpcodeEntry { op: 0x000d, grade: OpcodeGrade::Proven, evidence: "handler 0x754950", open: "" },
    OpcodeEntry { op: 0x000e, grade: OpcodeGrade::Proven, evidence: "handler 0x754950", open: "" },
    OpcodeEntry { op: 0x000f, grade: OpcodeGrade::Proven, evidence: "handler 0x754950", open: "" },
    OpcodeEntry { op: 0x0010, grade: OpcodeGrade::Proven, evidence: "handler 0x754950", open: "" },
    OpcodeEntry { op: 0x0011, grade: OpcodeGrade::Proven, evidence: "handler 0x754950", open: "" },
    OpcodeEntry { op: 0x0012, grade: OpcodeGrade::Proven, evidence: "handler 0x754950", open: "" },
    OpcodeEntry { op: 0x0013, grade: OpcodeGrade::Proven, evidence: "handler 0x754950", open: "" },
    OpcodeEntry { op: 0x0014, grade: OpcodeGrade::Proven, evidence: "handler 0x754950", open: "" },
    OpcodeEntry { op: 0x0015, grade: OpcodeGrade::Proven, evidence: "handler 0x754950", open: "" },
    OpcodeEntry { op: 0x0016, grade: OpcodeGrade::Proven, evidence: "handler 0x754950", open: "" },
    OpcodeEntry { op: 0x0017, grade: OpcodeGrade::Proven, evidence: "handler 0x754950", open: "" },
    OpcodeEntry { op: 0x0018, grade: OpcodeGrade::Proven, evidence: "handler 0x754950", open: "" },
    OpcodeEntry { op: 0x0019, grade: OpcodeGrade::Proven, evidence: "handler 0x754950", open: "" },
    OpcodeEntry { op: 0x001a, grade: OpcodeGrade::Proven, evidence: "handler 0x754950", open: "" },
    OpcodeEntry { op: 0x001b, grade: OpcodeGrade::Proven, evidence: "handler 0x754950", open: "" },
    OpcodeEntry { op: 0x001c, grade: OpcodeGrade::Proven, evidence: "handler 0x754e2e", open: "" },
    OpcodeEntry { op: 0x001d, grade: OpcodeGrade::Proven, evidence: "handler 0x754e46", open: "" },
    OpcodeEntry { op: 0x001e, grade: OpcodeGrade::Proven, evidence: "handler 0x754e5e", open: "" },
    OpcodeEntry { op: 0x001f, grade: OpcodeGrade::Proven, evidence: "handler 0x754e76", open: "" },
    OpcodeEntry { op: 0x0020, grade: OpcodeGrade::Proven, evidence: "handler 0x754e8e", open: "" },
    OpcodeEntry { op: 0x0021, grade: OpcodeGrade::Proven, evidence: "handler 0x754eb1", open: "" },
    OpcodeEntry { op: 0x0022, grade: OpcodeGrade::Proven, evidence: "handler 0x754edc", open: "" },
    OpcodeEntry { op: 0x0023, grade: OpcodeGrade::Proven, evidence: "handler 0x755167", open: "" },
    OpcodeEntry { op: 0x0024, grade: OpcodeGrade::Proven, evidence: "handler 0x7553de", open: "" },
    OpcodeEntry { op: 0x0025, grade: OpcodeGrade::Proven, evidence: "handler 0x755657", open: "" },
    OpcodeEntry { op: 0x0026, grade: OpcodeGrade::Proven, evidence: "handler 0x75592f", open: "" },
    OpcodeEntry { op: 0x0027, grade: OpcodeGrade::Proven, evidence: "handler 0x755bf1", open: "" },
    OpcodeEntry { op: 0x0028, grade: OpcodeGrade::Proven, evidence: "handler 0x7553de", open: "" },
    OpcodeEntry { op: 0x0029, grade: OpcodeGrade::Proven, evidence: "handler 0x755eb2", open: "" },
    OpcodeEntry { op: 0x002a, grade: OpcodeGrade::Proven, evidence: "handler 0x756136", open: "" },
    OpcodeEntry { op: 0x002b, grade: OpcodeGrade::Proven, evidence: "handler 0x756153", open: "non-immediate slot exits to the host; continuation at 0x757985..0x7579b2 undecoded" },
    OpcodeEntry { op: 0x002c, grade: OpcodeGrade::Proven, evidence: "handler 0x7561d8; round128/130 record 0xcf342f (ZF 0x40)", open: "" },
    OpcodeEntry { op: 0x002d, grade: OpcodeGrade::Proven, evidence: "handler 0x7561fa", open: "" },
    OpcodeEntry { op: 0x002e, grade: OpcodeGrade::Proven, evidence: "handler 0x75621c", open: "" },
    OpcodeEntry { op: 0x002f, grade: OpcodeGrade::Proven, evidence: "handler 0x75623e", open: "" },
    OpcodeEntry { op: 0x0030, grade: OpcodeGrade::Proven, evidence: "handler 0x756260", open: "" },
    OpcodeEntry { op: 0x0031, grade: OpcodeGrade::Proven, evidence: "handler 0x756282", open: "" },
    OpcodeEntry { op: 0x0032, grade: OpcodeGrade::Proven, evidence: "handler 0x7562a4", open: "" },
    OpcodeEntry { op: 0x0033, grade: OpcodeGrade::Proven, evidence: "handler 0x7562c6", open: "" },
    OpcodeEntry { op: 0x0034, grade: OpcodeGrade::Proven, evidence: "handler 0x7562e8", open: "" },
    OpcodeEntry { op: 0x0035, grade: OpcodeGrade::Proven, evidence: "handler 0x75631c", open: "" },
    OpcodeEntry { op: 0x0036, grade: OpcodeGrade::Proven, evidence: "handler 0x756350", open: "" },
    OpcodeEntry { op: 0x0037, grade: OpcodeGrade::Proven, evidence: "handler 0x756398", open: "" },
    OpcodeEntry { op: 0x0038, grade: OpcodeGrade::Proven, evidence: "handler 0x7563e0", open: "" },
    OpcodeEntry { op: 0x0039, grade: OpcodeGrade::Proven, evidence: "handler 0x756402", open: "" },
    OpcodeEntry { op: 0x003a, grade: OpcodeGrade::Proven, evidence: "handler 0x756424", open: "" },
    OpcodeEntry { op: 0x003b, grade: OpcodeGrade::Proven, evidence: "handler 0x75645a", open: "" },
    OpcodeEntry { op: 0x003c, grade: OpcodeGrade::Proven, evidence: "handler 0x756490", open: "" },
    OpcodeEntry { op: 0x003d, grade: OpcodeGrade::Proven, evidence: "handler 0x7564de", open: "" },
    OpcodeEntry { op: 0x003e, grade: OpcodeGrade::Proven, evidence: "handler 0x75652c", open: "" },
    OpcodeEntry { op: 0x003f, grade: OpcodeGrade::Proven, evidence: "handler 0x75657a", open: "" },
    OpcodeEntry { op: 0x0040, grade: OpcodeGrade::Proven, evidence: "handler 0x7565c8", open: "" },
    OpcodeEntry { op: 0x0041, grade: OpcodeGrade::Proven, evidence: "handler 0x756616", open: "" },
    OpcodeEntry { op: 0x0042, grade: OpcodeGrade::Proven, evidence: "handler 0x756664", open: "" },
    OpcodeEntry { op: 0x0043, grade: OpcodeGrade::Proven, evidence: "handler 0x7566b2", open: "" },
    OpcodeEntry { op: 0x0044, grade: OpcodeGrade::Proven, evidence: "handler 0x756700", open: "" },
    OpcodeEntry { op: 0x0045, grade: OpcodeGrade::Proven, evidence: "handler 0x756760", open: "" },
    OpcodeEntry { op: 0x0046, grade: OpcodeGrade::Proven, evidence: "handler 0x7567c0", open: "" },
    OpcodeEntry { op: 0x0047, grade: OpcodeGrade::Proven, evidence: "handler 0x756834", open: "" },
    OpcodeEntry { op: 0x0048, grade: OpcodeGrade::Proven, evidence: "handler 0x7568a8", open: "" },
    OpcodeEntry { op: 0x0049, grade: OpcodeGrade::Proven, evidence: "handler 0x7568f6", open: "" },
    OpcodeEntry { op: 0x004a, grade: OpcodeGrade::Proven, evidence: "handler 0x756944", open: "" },
    OpcodeEntry { op: 0x004b, grade: OpcodeGrade::Proven, evidence: "handler 0x7569a6", open: "" },
    OpcodeEntry { op: 0x004c, grade: OpcodeGrade::Proven, evidence: "handler 0x756a08", open: "" },
    OpcodeEntry { op: 0x004d, grade: OpcodeGrade::Proven, evidence: "handler 0x756bcf; round130 record 0xcc6d77 (mask 0x9f)", open: "" },
    OpcodeEntry { op: 0x004e, grade: OpcodeGrade::Proven, evidence: "handler 0x756dc5", open: "" },
    OpcodeEntry { op: 0x004f, grade: OpcodeGrade::Proven, evidence: "handler 0x756f86", open: "" },
    OpcodeEntry { op: 0x0050, grade: OpcodeGrade::Proven, evidence: "handler 0x757028; round130 record 0xcf33e7 (ZF)", open: "" },
    OpcodeEntry { op: 0x0051, grade: OpcodeGrade::Proven, evidence: "handler 0x7570a0", open: "" },
    OpcodeEntry { op: 0x0052, grade: OpcodeGrade::Proven, evidence: "handler 0x7570fa", open: "args byte 1 loads/stores through fs:[address] (0x752980/0x752984); segment base undetermined; address 0 aliases ctx+0x40" },
    OpcodeEntry { op: 0x0053, grade: OpcodeGrade::Proven, evidence: "handler 0x757240", open: "" },
    OpcodeEntry { op: 0x0054, grade: OpcodeGrade::Proven, evidence: "handler 0x7572d1", open: "" },
    OpcodeEntry { op: 0x0055, grade: OpcodeGrade::Proven, evidence: "handler 0x757360", open: "double-slot write named XCHG (0x757360); behaviour acceptance pending" },
    OpcodeEntry { op: 0x0056, grade: OpcodeGrade::Proven, evidence: "handler 0x7573b4; round130 record 0xca7967 (mask 0x811a)", open: "" },
    OpcodeEntry { op: 0x0057, grade: OpcodeGrade::Proven, evidence: "handler 0x757456", open: "" },
    OpcodeEntry { op: 0x0058, grade: OpcodeGrade::Proven, evidence: "handler 0x7574f8", open: "" },
    OpcodeEntry { op: 0x0059, grade: OpcodeGrade::Proven, evidence: "handler 0x757570", open: "" },
    OpcodeEntry { op: 0x005a, grade: OpcodeGrade::Proven, evidence: "handler 0x757612", open: "" },
    OpcodeEntry { op: 0x005b, grade: OpcodeGrade::Proven, evidence: "handler 0x7576a1; chain 0x753cea cmp eax,0x5b; 2042 samples", open: "" },
    OpcodeEntry { op: 0x005c, grade: OpcodeGrade::Proven, evidence: "handler 0x757736; round130 pushfd/popfd watch", open: "" },
    OpcodeEntry { op: 0x005d, grade: OpcodeGrade::Proven, evidence: "handler 0x757751; round130 pushfd/popfd watch", open: "" },
    OpcodeEntry { op: 0x005e, grade: OpcodeGrade::Proven, evidence: "handler 0x75776c; base-relative push order (errata)", open: "" },
    OpcodeEntry { op: 0x005f, grade: OpcodeGrade::Proven, evidence: "handler 0x757820; base-relative pop order (errata)", open: "" },
    OpcodeEntry { op: 0x0060, grade: OpcodeGrade::Proven, evidence: "handler 0x7578d4; round125 0x00022764 + 0x5fd000 = 0x61f764", open: "" },
    OpcodeEntry { op: 0x0061, grade: OpcodeGrade::Proven, evidence: "handler 0x757979; 974 samples", open: "host continuation at the returned thunk (0x757979) undecoded" },
    OpcodeEntry { op: 0x0065, grade: OpcodeGrade::Proven, evidence: "handler 0x756193", open: "" },
    OpcodeEntry { op: 0x0066, grade: OpcodeGrade::Proven, evidence: "handler 0x7561b6", open: "" },
    OpcodeEntry { op: 0x0231, grade: OpcodeGrade::Proven, evidence: "inline 0x753b4d; target [rec+4] + [0x7d98ac], args rec+8", open: "" },
    OpcodeEntry { op: 0x0232, grade: OpcodeGrade::Proven, evidence: "handler 0x757935; token push 0x757960..0x75796f; sub eax,0x1cc", open: "" },
];

/// A `未解码` value span outside [`DISPATCH`]: the comparison chain has no
/// entry, so the value falls back to the main loop and fails as an unknown
/// instruction.
#[derive(Clone, Copy, Debug)]
pub struct OpcodeGap {
    pub low: u32,
    pub high: u32,
    pub grade: OpcodeGrade,
    pub evidence: &'static str,
}

/// The opcode space outside the dispatch census. Together with `DISPATCH`
/// these spans cover `0x0000..=0xFFFF_FFFF` exactly.
pub const UNDISPATCHED_GAPS: &[OpcodeGap] = &[
    OpcodeGap {
        low: 0x62,
        high: 0x64,
        grade: OpcodeGrade::Undecoded,
        evidence: "no chain entry after 0x61; 0x753d5e-0x753d86 compares 0x61/0x65/0x66/0x232 only",
    },
    OpcodeGap {
        low: 0x67,
        high: 0x230,
        grade: OpcodeGrade::Undecoded,
        evidence: "no chain entry; same fallback jmp 0x753b36",
    },
    OpcodeGap {
        low: 0x233,
        high: 0x233,
        grade: OpcodeGrade::Undecoded,
        evidence: "0x753d5e-0x753d86: sub eax,0x1cc matches only 0x232; falls to jmp 0x753b36 (E21-6 census corrected)",
    },
    OpcodeGap {
        low: 0x234,
        high: u32::MAX,
        grade: OpcodeGrade::Undecoded,
        evidence: "above the chain's last compare; fallback jmp 0x753b36",
    },
];

fn dispatched(op: u32) -> bool {
    DISPATCH
        .iter()
        .any(|(low, high)| (*low..=*high).contains(&op))
}
