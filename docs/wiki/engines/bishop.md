# Bishop / BSXX

[Engine Wiki](../README.md) · Adapter ID: `bishop`

## Game status

| Game or project | Status and evidence | What the test reached |
| --- | --- | --- |
| Unidentified BSXX release | Blocked | The retail boot did not reach a title frame. Tests of the rewritten menu used synthetic inputs. |

<!-- vndb:begin -->

## Unverified games (1)

[VNDB catalog](../README.md#vndb-catalog) · 2026-12-15 · BSXX

At least one release uses the listed engine. **Unverified** means this page has no CrySirror run result for that game.

- [Gakuen 3 &#126;Karei Naru Etsujoku&#126;](https://vndb.org/v5033)

<!-- vndb:end -->

## Implementation and references

- [Adapter guide](../../../crates/crysirror-bishop/README.md)
- [Technical reference](../../native-api/bishop.md)
- [Implementation](../../../crates/crysirror-bishop/src)
- [Installed-game detector](../../../crates/crysirror-launch/src/detect/bishop.rs)

## Known gaps

- **001.** All 85 thunks begin with `jmp dword ptr [0x72c2xx]`; a wrapper body reaches the same gate with `call dword ptr [iat]` (visible in 8 of the 63 recorded windows, slots `0x70f0xx` and `0x71dxxx`). The slot cannot be named: twelve import descriptors parse in the dumped inner PE (`kernel32` … `shlwapi`), every one carries `OriginalFirstThunk = 0`, and the packed outer image keeps one representative function per DLL.
- **002.** The class covers three shapes (length at `[reg-4]`, refcount at `[reg-8]`, or the `shr 1` form) and the bodies are heterogeneous: `0x201148` drops `[eax]`, `lock dec [edx-8]` and calls `0x5ff744`; `0x202878` adjusts its own return address and tail-calls `0x6026ec`.
- **003.** `0x1ff93c` is a `rep movsd`/`rep movsb` block copy with no signature work at all, `0x207544` scans for NUL and then `repe cmpsb`-compares with case folding (`cmp al, 0x61`), and `0x207584`/`0x2075ac` scan with an explicit count before copying. The pass labelled the copy `rtl-strscan` from a `f2 ae`-family byte pattern, so the label is not a contract here either.
- **004.** `0x201564` compares lengths through `[reg-4]`; `0x201608` is `lock inc [eax-8]`;
- **005.** Each body calls through a vtable slot of its receiver (`call dword ptr [ecx-4]`, `[edx-8]`, `[eax-0xc]`). The container names exactly one object (`@museum_state`), so the receiver set and therefore the target set cannot be enumerated statically.
- **006.** `0x1ffbd0` is `FillChar` (`rep stosd`/`rep stosb`); `0x1ffbf0` is an LCG state update at `[0x70f008]` with multiplier `0x8088405` (Delphi `Random`), labelled a hash from that constant alone;
- **007.** The contract is established (E24-1, E25-3): `len == 0` raises, `len < 3` or an existing directory succeeds, otherwise `ExtractFilePath` recursion and `CreateDirectory` (`0x62aa8c`). It needs a filesystem, and the adapter owns only the client Save mount ([`src/save.rs`](src/save.rs)), while the licence chain passes an absolute Windows path (E26-3) that has no mapping there.
- **008.** The classifier found neither a named anchor nor the `ff 25`/`call [iat]`/`call [reg]` signature in the recorded window. Per-row RVAs are the row ids; the disassembly windows stay in the private analysis output.
- **009.** Each is an `op 0x60` record whose slot 0 type is `0x8c` (8) or `0x8d` (45), so the target is `variable@refA + addend` and is materialised at run time. The record RVA, slot type, `refA` and `addend` are in the row text.
- **010.** The three globals are `boot.lua` call sites (`LoadExScript("ScrollBar")` … `OutputData(_out, CommonData)`); argument shapes are known from the call sites and returns are unobserved. The two operators appear only as `bsxx.dat` expression fragments (`random #w,5`, `is animeted #result , 1` — spelling native); the evaluator is not recovered.
- **Lua native.** Measured in the private runtime dump only: name pool RVAs 0x177FF8–0x1788E0, `{name, impl}` arrays at RVAs 0x1782E0–0x1784A0, the registration loop at RVA 0x3EB10 with the `lua_pushcclosure`/`lua_setglobal` call sites 0x3EB16/0x3EB25 and the drawing loop at 0x4448F4. The static unpack is zero across the whole pool and ciphertext at every body RVA (the binding table is virtualized in `docs/native-api/bishop.md`), so the dump is the only readable source and must be reproduced by the 02-10 procedure.
- **Save body.** `save/common.dat` (40,123 B) is a 32-byte ASCII hex title constant plus a 40,091-byte body of entropy 0.0423 with 118 non-zero bytes. `save/no000`–`no026` share that prefix, then carry a `u32` at `+0x20` and UTF-16LE `2026/03/27`, `13:15:36`, `map_base1b`, `place1_event_bar1`, `place4_event_bar2V`.
- **Dispatch seam.** 02.10b landed the seam: `call_native(machine, host, id, args)` takes the record machine and the host boundary, and the record machine routes CALLHOST (0x60) and NATIVECALL (0x231) through it after materialising the target (VA = addend + the payload base, id = VA − 0x400000). Every census row is still `Open`, so each call fails with the row id and its key; an unlisted target fails as not in the inventory; a variable-slot 0x60 target keeps its dynamic-id refusal (that gap).
- **Subset arrival.** The 2,010-pair label table at 0x169470 is decoded (02.10d): an entry is `(code offset, name offset)` into the code block `[0x100, 0x169469)`, the name offset counts UTF-16 code units from 0x16D340, and every entry is a `0x38 <id>` marker on an instruction boundary (2,010/2,010). The label graph over the `0x03`/`0x07`/`0x08`/`0x09` label operands is `boot`(2) → `boot_end`(3) as the only edge out of `boot`;
- **Variable store.** The names (`#day`, `#time`, `#result`, `#select_value`, `#select_type`, `@museum_state`, …) and dotted suffixes (`#nanako.progres`) exist in the container, but the table's record layout and the object field layout are unassigned; the native table route reads and writes no value yet. The machine's own script store is separate: it starts from the measured engine state (that gap) and is written by the executed operators (that gap).
- **Pack directory.** The fields `@0x10` (`0x400`), `@0x14` (`3`), `@0x18` (`0x56`), `@0x1C` (`1`), `@0x24` (`0`), `@0x28` (`0xA`) and descriptors 2–13 (object index/names, variable/character/message tables) have no assigned meaning here; the last descriptor's size (`0x2E73E6`) leaves the sample file, so its span is recorded but not enforced. `0x1D` variants beyond `v2 ∈ {0,1,2}` and the `0x3E` payload stay under that gap.
- **Opcodes.** The VM data-segment leaf (reloc operands and the 0x52 `args` byte-1 form) and the host-continuation contracts of `0x61` and the `0x2B` non-immediate path. The record form is the Enigma protection shell's statically resident start-up VM (design §02.10.6), not a loader expansion of `data/bsxx.dat`: the bytecode program's own operand/flow semantics stay under that gap, and a record stream is installed only through `Machine::with_record_program` (no production boot feeds it).
- **Bsx semantics.** The sample decodes 128,338 instructions over 46 opcode values with 0 unknown and ends exactly at block end 0x169469; the label entries and the `0x38` identity are 2,010/2,010. The `0x12` operand layout is measured over all 53,067 instances: destination kind at +6 (2 engine register / 3 script variable / 4 argument register 1..=4), source kind at +12 (0 integer / 1 name reference / 3 variable / 5 true), ids at +8/+14, constant 1 at +7/+13.
- **Entry rewrite.** The retail engine's own entry selection at boot (which code path picks `title`/`opening`) stays undecoded, the named dispatcher's scene bodies beyond its table are unread, and the scene state machine (Boot→Title→Game/Blocked) is the adapter's own: no cross-scene behaviour is claimed. When a licensed run or a PlayDRM unpack makes the entry functions readable, the rewrite gives way to the original bodies (design §02.10.4 priority unchanged).
- **Title scene.** The layout/order/wording/behaviour are the rewrite's own; no retail screenshot comparison is a valid restoration measure (owner ruling 2026-12-08, option (b)). 读取 is implemented against the adapter's rewritten save store (design §02.10.10, that gap); configuration, museum, opening movie and quit stay named unreachable in the menu, each naming the measured absence (no `config` label, museum counters only, `op.mpg` unmapped, host-owned close). Cross-scene gameplay is not claimed: `main`'s `0x1B`@0x121c is the Game scene's first named stop (that gap), and the first display line is the declared game-text start of that gap, not a flow the retail engine was observed to take.
- **Game scene.** The compact command effects and the retail scene selection stay unrecovered; the first line is a declared start, not the retail one, and the following lines are whatever the program's own instruction order puts next (`L00_001_replay_begin` carries 938 `0x1D` sites) until an unread form stops the machine visibly. Under the Game-scene execution policy the runtime semantics carry the flow to `L07_001`/`L02_000` text (that key's gate), which is still not the retail selection.
- **Select family.** The native menu presentation (window, row geometry, captions inside the window) is not recovered; the option captions ride the message pool and the 09.4 key face (`bishop:bsxx.dat#msg:<index>`).
- **Variable init.** The `-1` owner (cell vs name) and any per-scene reinitialization are unpinned; a licensed run settles both.
- **Native calls.** Map the denoted native procedures onto `system::call_native` entries (02.10b wires the machine→`system::API` seam) and bind the dynamic form (slot kinds 0x8C/0x8D, 53 of 3,382 records) through the variable store. The binding table must name procedures (the `native:<rva>` ids), not addresses, so a relinked or rebased image still maps.
- **Script registry.** The original native unit bodies (engine image, an undiscovered container, or a run-time injection) so the retail entry interface can replace the rewritten one and the per-unit open entries (that gap) can be served. Until then the rewrite defines the entry surface.
- **Unit entries.** The retail bodies are gone (that gap), so the entry shape is the adapter's minimal contract from design §02.10.3: `ScrollBar` (`show`, `place`, `set_range`, `scroll`, `offset`) and `CHInfoWindow` (`show`, `hide`) are `Implemented`; `territory` (`enter`, `select`), `training` (`open`, `select`), `day_result` (`show`) and `check_achievement` (`check`) declare `Open` entries only, because the minimal path never reaches them and their variable source (that gap) and panel geometry are undecoded.
- **Unit parameters.** No retail call sites of the unit entries survive, so argument shapes are the declaration's own: `ScrollBar` takes integers/booleans, the info window takes the engine's UTF-16LE text bytes plus a millisecond duration. A wrong count or type, a negative duration, a non-positive track extent, an odd UTF-16LE byte count, an unpaired surrogate or an empty body is refused by name before any state changes or any shared command is submitted (the info window is not shown, ⊘ silent empty window).
- **Snapshot.** The machine's script state lives in the shared `crysirror_lua::Lua` arenas (tables, functions, cells, threads, the global table) and the shared VM exposes no serialisation of them. A snapshot built from the machine's own fields (`pc`, the `LoadExScript` chain, the boot flags) would restore a session that has lost its script state, so snapshots are refused until the shared VM can serialise its arenas.
