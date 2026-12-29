// SPDX-License-Identifier: MIT
//! Bishop native dispatch surface: the `API` denominator and `call_native`.
//!
//! The 02.1 static pass enumerates every native target the shipped container
//! reaches: 580 distinct RVAs from `op 0x60` immediate operands in the
//! system-script program table, 53 `op 0x60` records whose slot 0 is a
//! variable operand, and the five host names / expression operators that
//! `boot.lua` and `bsxx.dat` use by name. Those are the 638 rows below. A
//! target keeps its established name where the pass found one; the rest are
//! `native:<rva>` (immediate target) or `dynamic:<record-rva>` (variable
//! operand) with the semantic class the pass assigned.
//!
//! The classes are deterministic code signatures, not symbol names, so they
//! are not contracts. Both `rtl-string-hash` rows are `FillChar` and the
//! `Random` LCG; one `rtl-managed-release` row is a string-length compare and
//! another ends in a jump into the middle of a following `mov` immediate.
//! The text of each row says what its body does; only three bodies carry a
//! complete contract (a pure function of their arguments), and only those are
//! `Handled`. Nothing is `Partial` and nothing returns nil for a value.
//!
//! `gap` names the missing piece, so the inventory cannot
//! drift apart.
//!
//! ## Six-unit API subset (design §02.10.2)
//!
//! The 02.10b design gate fixes the native API subset the six `LoadExScript`
//! units need by three criteria: ① the `boot.lua` call surface, ② the
//! `bsxx.dat` record-level census (580 immediate + 53 variable targets) and
//! ③ the minimal-path labels `boot` → `boot_end` → `title` → first scene.
//! [`SUBSET`] is that table: each row names its criterion, the adapter or
//! shared location that serves it, the `adopt` boundary and, when unfinished,
//! the gap. It promotes no `native:` or `dynamic:` row: the label table
//! holds entry offsets into the compact code stream whose loader expansion
//! into 0x48-byte records is undecoded, so
//! per-target arrival on the minimal path is unproven and no census row
//! changes status — the three complete contracts stay `Handled`, the other
//! 630 stay `Open`. A reachable-sample subset is never passed off as the
//! whole (D3).
//!
//! 02.10c landed the *rewritten* six units and their registry in
//! [`crate::units`] (verbatim `LoadExScript` names, entry tables, shared
//! text/input consumption); this table still measures the **native** subset,
//! whose bodies and exact entry interface remain absent, so its row statuses
//! are unchanged and the rewritten entry surface is documented in
//! `docs/native-api/bishop.md` §02.10.3.
//!
//! ## Dispatch seam
//!
//! [`call_native`] carries the machine and host seam (design §02.10.2 item 5):
//! the record machine's CALLHOST (0x60) and NATIVECALL (0x231) forms
//! materialise their target, map it to a `native:<rva>` row id through
//! [`target_id`] and dispatch here. An id outside the inventory and an `Open`
//! row fail with the id and the row's gap.
//!
//! Provenance: the analysis output (`unpack-report.md` E27 and the 02.1d
//! table, `native-targets.tsv`, the unpacked image) stays in the private
//! analysis directory and is not part of this crate; the rows here are its
//! numeric result.

use crate::vm::Machine;
use anyhow::{Result, bail};
use crysirror_core::service::HostServices;
use crysirror_lua::Value;

/// Dispatch state of one native target.
///
/// `Partial` is deliberately absent: a row either runs a complete contract, is
/// a confirmed no-op, or fails by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    /// The complete contract is implemented and dispatched here.
    Handled,
    /// The original dispatch was confirmed to have no effect.
    OriginalNoop,
    /// Not implemented; `call_native` fails with the id and the gap.
    Open,
}

/// One row of the denominator.
///
/// `gap` is empty for a dispatchable row and the gap that carries the
/// missing piece for an `Open` row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ApiEntry {
    pub id: &'static str,
    pub purpose: &'static str,
    pub status: Status,
    pub gap: &'static str,
}

/// Gaps for `gap`: the win32 import layer.
pub const GAP_WIN32: &str = "win32 import layer";
/// Delphi string-header operations that are not a complete leaf.
pub const GAP_STRING_OP: &str = "Delphi string-header operation";
/// The `rtl-strscan` family beyond the one complete length leaf.
pub const GAP_STRSCAN: &str = "rtl-strscan family";
/// Managed string heap operations (refcount, free, container clear).
pub const GAP_MANAGED: &str = "managed string heap";
/// Virtual dispatch through a runtime object's vtable.
pub const GAP_VMT: &str = "virtual dispatch";
/// Bodies the class pass labelled `hash`/`helper` and the disassembly does not.
pub const GAP_HELPER: &str = "unclassified helper body";
/// `sysutils.ForceDirectories`, which needs a host filesystem seam.
pub const GAP_FORCE_DIRECTORIES: &str = "ForceDirectories host seam";
/// Targets with no semantic class.
pub const GAP_UNMAPPED: &str = "unmapped target";
/// Targets computed from a variable operand at run time.
pub const GAP_DYNAMIC: &str = "dynamic target";
/// Host names and expression operators called by name from the scripts.
pub const GAP_NAMED: &str = "script-named host call";

/// A `win32-api-wrapper` body: it reaches the import gate through an indirect
/// call. The recorded window for the 63 rows does not always include the slot,
/// so the slot is not part of the row text; the 85 `win32-iat-thunk` rows do
/// carry theirs.
const W32_WRAPPER: &str = "win32-api-wrapper: body calls through the import gate (call dword ptr [iat])";
/// A Delphi string header read: length at `[reg-4]`, refcount at `[reg-8]`, or
/// the `shr 1` form. Which of the three, and the argument/return convention,
/// differ per row and are not recovered.
const STRING_OP: &str = "rtl-string-op: Delphi string header operation (length at [reg-4], refcount at [reg-8], or the shr 1 form)";
/// A call through a vtable slot of a runtime object.
const VMT_CALL: &str = "rtl-vmt-call: call through a runtime object's vtable slot";
/// A body the signature pass could not classify.
const UNMAPPED: &str = "unmapped: no semantic class from the code signature";

const fn open(id: &'static str, purpose: &'static str, gap: &'static str) -> ApiEntry {
    ApiEntry { id, purpose, status: Status::Open, gap }
}

const fn handled(id: &'static str, purpose: &'static str) -> ApiEntry {
    ApiEntry { id, purpose, status: Status::Handled, gap: "" }
}

/// Every native target the 02.1 pass enumerated, in RVA order, then the
/// variable-operand records, then the names the scripts use directly.
pub const API: &[ApiEntry] = &[
    open("native:1ff724", W32_WRAPPER, GAP_WIN32),
    open("native:1ff744", W32_WRAPPER, GAP_WIN32),
    open("native:1ff93c", "rtl-strscan: rep movsd/rep movsb block copy (writes the destination)", GAP_STRSCAN),
    open("native:1ffbd0", "mislabelled as a hash: FillChar (rep stosd/rep stosb)", GAP_HELPER),
    open("native:1ffbf0", "mislabelled as a hash: LCG state update at [0x70f008], multiplier 0x8088405 (Delphi Random)", GAP_HELPER),
    open("native:1ffd10", UNMAPPED, GAP_UNMAPPED),
    open("native:200240", VMT_CALL, GAP_VMT),
    open("native:200260", VMT_CALL, GAP_VMT),
    open("native:200270", VMT_CALL, GAP_VMT),
    open("native:2005d4", VMT_CALL, GAP_VMT),
    open("native:200624", VMT_CALL, GAP_VMT),
    open("native:20062c", UNMAPPED, GAP_UNMAPPED),
    open("native:20063c", UNMAPPED, GAP_UNMAPPED),
    open("native:200ab8", UNMAPPED, GAP_UNMAPPED),
    open("native:201148", STRING_OP, GAP_STRING_OP),
    open("native:20116c", STRING_OP, GAP_STRING_OP),
    open("native:20119c", STRING_OP, GAP_STRING_OP),
    open("native:2011e0", UNMAPPED, GAP_UNMAPPED),
    open("native:201238", UNMAPPED, GAP_UNMAPPED),
    open("native:201330", STRING_OP, GAP_STRING_OP),
    open("native:201350", STRING_OP, GAP_STRING_OP),
    open("native:2013bc", STRING_OP, GAP_STRING_OP),
    open("native:2013c8", STRING_OP, GAP_STRING_OP),
    open("native:2013e0", STRING_OP, GAP_STRING_OP),
    open("native:201464", STRING_OP, GAP_STRING_OP),
    open("native:2014d8", STRING_OP, GAP_STRING_OP),
    open("native:201564", "string length compare through the [reg-4] header", GAP_MANAGED),
    open("native:201608", "string refcount increment (lock inc [eax-8])", GAP_MANAGED),
    open("native:201618", "test eax,eax; je into the middle of a following mov eax, imm32 (not a clean no-op)", GAP_MANAGED),
    open("native:201670", STRING_OP, GAP_STRING_OP),
    open("native:20167c", STRING_OP, GAP_STRING_OP),
    open("native:201760", STRING_OP, GAP_STRING_OP),
    open("native:2017a8", STRING_OP, GAP_STRING_OP),
    open("native:201868", STRING_OP, GAP_STRING_OP),
    open("native:201880", STRING_OP, GAP_STRING_OP),
    open("native:2018a4", STRING_OP, GAP_STRING_OP),
    open("native:2018c8", UNMAPPED, GAP_UNMAPPED),
    open("native:20195c", STRING_OP, GAP_STRING_OP),
    open("native:2019c0", STRING_OP, GAP_STRING_OP),
    open("native:201a14", STRING_OP, GAP_STRING_OP),
    open("native:201a30", STRING_OP, GAP_STRING_OP),
    open("native:201aac", STRING_OP, GAP_STRING_OP),
    handled("native:201abc", "rtl.WideStringLength: test eax,eax; je -> 0; mov eax,[eax-4]; shr eax,1; ret (UTF-16 code units)"),
    open("native:201ac8", STRING_OP, GAP_STRING_OP),
    open("native:201b28", STRING_OP, GAP_STRING_OP),
    open("native:201b8c", STRING_OP, GAP_STRING_OP),
    open("native:201bd4", STRING_OP, GAP_STRING_OP),
    open("native:201c58", UNMAPPED, GAP_UNMAPPED),
    open("native:201e20", STRING_OP, GAP_STRING_OP),
    open("native:201e64", STRING_OP, GAP_STRING_OP),
    open("native:201e84", W32_WRAPPER, GAP_WIN32),
    open("native:201f54", W32_WRAPPER, GAP_WIN32),
    open("native:201fa0", W32_WRAPPER, GAP_WIN32),
    open("native:2020b0", UNMAPPED, GAP_UNMAPPED),
    open("native:2022c0", UNMAPPED, GAP_UNMAPPED),
    open("native:2022d4", UNMAPPED, GAP_UNMAPPED),
    open("native:2026bc", STRING_OP, GAP_STRING_OP),
    open("native:2026c4", STRING_OP, GAP_STRING_OP),
    open("native:202878", "forwarder: adjusts its return address and tail-calls 0x6026ec", GAP_MANAGED),
    open("native:202884", "container clear: drops [eax] then lock dec [ecx-8]", GAP_MANAGED),
    open("native:2028e8", STRING_OP, GAP_STRING_OP),
    open("native:20304c", W32_WRAPPER, GAP_WIN32),
    open("native:20305c", W32_WRAPPER, GAP_WIN32),
    open("native:2033d8", STRING_OP, GAP_STRING_OP),
    open("native:203990", "win32-iat-thunk: jmp dword ptr [0x72c300]", GAP_WIN32),
    open("native:2039b8", "win32-iat-thunk: jmp dword ptr [0x72c2f0]", GAP_WIN32),
    open("native:2039c0", "win32-iat-thunk: jmp dword ptr [0x72c2ec]", GAP_WIN32),
    open("native:2039c8", "win32-iat-thunk: jmp dword ptr [0x72c2e8]", GAP_WIN32),
    open("native:2039d8", "win32-iat-thunk: jmp dword ptr [0x72c2e0]", GAP_WIN32),
    open("native:2039e8", "win32-iat-thunk: jmp dword ptr [0x72c2d8]", GAP_WIN32),
    open("native:2039f8", "win32-iat-thunk: jmp dword ptr [0x72c2d0]", GAP_WIN32),
    open("native:203a38", "win32-iat-thunk: jmp dword ptr [0x72c5a8]", GAP_WIN32),
    open("native:203a98", "win32-iat-thunk: jmp dword ptr [0x72c58c]", GAP_WIN32),
    open("native:203ad0", "win32-iat-thunk: jmp dword ptr [0x72c570]", GAP_WIN32),
    open("native:203b30", "win32-iat-thunk: jmp dword ptr [0x72c544]", GAP_WIN32),
    open("native:203b50", "win32-iat-thunk: jmp dword ptr [0x72c538]", GAP_WIN32),
    open("native:203b98", "win32-iat-thunk: jmp dword ptr [0x72c514]", GAP_WIN32),
    open("native:203ba0", "win32-iat-thunk: jmp dword ptr [0x72c514]", GAP_WIN32),
    open("native:203ba8", "win32-iat-thunk: jmp dword ptr [0x72c510]", GAP_WIN32),
    open("native:203bb0", "win32-iat-thunk: jmp dword ptr [0x72c50c]", GAP_WIN32),
    open("native:203bd8", "win32-iat-thunk: jmp dword ptr [0x72c4fc]", GAP_WIN32),
    open("native:203be0", "win32-iat-thunk: jmp dword ptr [0x72c4f8]", GAP_WIN32),
    open("native:203be8", "win32-iat-thunk: jmp dword ptr [0x72c4f4]", GAP_WIN32),
    open("native:203bf0", "win32-iat-thunk: jmp dword ptr [0x72c4f0]", GAP_WIN32),
    open("native:203c08", "win32-iat-thunk: jmp dword ptr [0x72c4e4]", GAP_WIN32),
    open("native:203c10", "win32-iat-thunk: jmp dword ptr [0x72c4e0]", GAP_WIN32),
    open("native:203c58", "win32-iat-thunk: jmp dword ptr [0x72c4c0]", GAP_WIN32),
    open("native:203c68", "win32-iat-thunk: jmp dword ptr [0x72c4b8]", GAP_WIN32),
    open("native:203c78", "win32-iat-thunk: jmp dword ptr [0x72c4b0]", GAP_WIN32),
    open("native:203c98", "win32-iat-thunk: jmp dword ptr [0x72c4a4]", GAP_WIN32),
    open("native:203ca0", "win32-iat-thunk: jmp dword ptr [0x72c4a4]", GAP_WIN32),
    open("native:203ca8", "win32-iat-thunk: jmp dword ptr [0x72c4a0]", GAP_WIN32),
    open("native:203cb0", "win32-iat-thunk: jmp dword ptr [0x72c49c]", GAP_WIN32),
    open("native:203cb8", "win32-iat-thunk: jmp dword ptr [0x72c498]", GAP_WIN32),
    open("native:203cc0", "win32-iat-thunk: jmp dword ptr [0x72c494]", GAP_WIN32),
    open("native:203cf8", "win32-iat-thunk: jmp dword ptr [0x72c47c]", GAP_WIN32),
    open("native:203d38", "win32-iat-thunk: jmp dword ptr [0x72c45c]", GAP_WIN32),
    open("native:203d48", "win32-iat-thunk: jmp dword ptr [0x72c454]", GAP_WIN32),
    open("native:203d50", "win32-iat-thunk: jmp dword ptr [0x72c450]", GAP_WIN32),
    open("native:203d58", "win32-iat-thunk: jmp dword ptr [0x72c44c]", GAP_WIN32),
    open("native:203d70", "win32-iat-thunk: jmp dword ptr [0x72c444]", GAP_WIN32),
    open("native:203df0", "win32-iat-thunk: jmp dword ptr [0x72c408]", GAP_WIN32),
    open("native:203e00", "win32-iat-thunk: jmp dword ptr [0x72c400]", GAP_WIN32),
    open("native:203e10", "win32-iat-thunk: jmp dword ptr [0x72c3f8]", GAP_WIN32),
    open("native:203e68", "win32-iat-thunk: jmp dword ptr [0x72c3d0]", GAP_WIN32),
    open("native:203e78", "win32-iat-thunk: jmp dword ptr [0x72c3c8]", GAP_WIN32),
    open("native:203eb8", "win32-iat-thunk: jmp dword ptr [0x72c3a8]", GAP_WIN32),
    open("native:203ee8", "win32-iat-thunk: jmp dword ptr [0x72c390]", GAP_WIN32),
    open("native:203ef0", "win32-iat-thunk: jmp dword ptr [0x72c38c]", GAP_WIN32),
    open("native:203f10", "win32-iat-thunk: jmp dword ptr [0x72c37c]", GAP_WIN32),
    open("native:203f28", "win32-iat-thunk: jmp dword ptr [0x72c370]", GAP_WIN32),
    open("native:203f50", "win32-iat-thunk: jmp dword ptr [0x72c35c]", GAP_WIN32),
    open("native:203f60", "win32-iat-thunk: jmp dword ptr [0x72c354]", GAP_WIN32),
    open("native:203f70", "win32-iat-thunk: jmp dword ptr [0x72c34c]", GAP_WIN32),
    open("native:203f88", "win32-iat-thunk: jmp dword ptr [0x72c344]", GAP_WIN32),
    open("native:203f98", "win32-iat-thunk: jmp dword ptr [0x72c33c]", GAP_WIN32),
    open("native:203fa8", "win32-iat-thunk: jmp dword ptr [0x72c334]", GAP_WIN32),
    open("native:203fb8", "win32-iat-thunk: jmp dword ptr [0x72c32c]", GAP_WIN32),
    open("native:203fc0", "win32-iat-thunk: jmp dword ptr [0x72c328]", GAP_WIN32),
    open("native:203fc8", "win32-iat-thunk: jmp dword ptr [0x72c324]", GAP_WIN32),
    open("native:204298", "win32-iat-thunk: jmp dword ptr [0x72c9f8]", GAP_WIN32),
    open("native:2043f8", "win32-iat-thunk: jmp dword ptr [0x72c94c]", GAP_WIN32),
    open("native:204410", "win32-iat-thunk: jmp dword ptr [0x72c940]", GAP_WIN32),
    open("native:204418", "win32-iat-thunk: jmp dword ptr [0x72c93c]", GAP_WIN32),
    open("native:204670", "win32-iat-thunk: jmp dword ptr [0x72c824]", GAP_WIN32),
    open("native:204688", "win32-iat-thunk: jmp dword ptr [0x72c818]", GAP_WIN32),
    open("native:2046b8", "win32-iat-thunk: jmp dword ptr [0x72c800]", GAP_WIN32),
    open("native:2046c0", "win32-iat-thunk: jmp dword ptr [0x72c800]", GAP_WIN32),
    open("native:2046c8", "win32-iat-thunk: jmp dword ptr [0x72c7fc]", GAP_WIN32),
    open("native:2047f8", "win32-iat-thunk: jmp dword ptr [0x72c768]", GAP_WIN32),
    open("native:204904", STRING_OP, GAP_STRING_OP),
    open("native:20490c", STRING_OP, GAP_STRING_OP),
    open("native:204914", STRING_OP, GAP_STRING_OP),
    open("native:204bf0", "win32-iat-thunk: jmp dword ptr [0x72ca1c]", GAP_WIN32),
    open("native:204bf8", "win32-iat-thunk: jmp dword ptr [0x72ca18]", GAP_WIN32),
    open("native:204d1c", "win32-iat-thunk: jmp dword ptr [0x72ca38]", GAP_WIN32),
    open("native:204d24", "win32-iat-thunk: jmp dword ptr [0x72ca34]", GAP_WIN32),
    open("native:206508", STRING_OP, GAP_STRING_OP),
    open("native:206574", STRING_OP, GAP_STRING_OP),
    open("native:2066e8", STRING_OP, GAP_STRING_OP),
    open("native:2068bc", UNMAPPED, GAP_UNMAPPED),
    open("native:206bd4", UNMAPPED, GAP_UNMAPPED),
    open("native:206dcc", UNMAPPED, GAP_UNMAPPED),
    open("native:206df4", UNMAPPED, GAP_UNMAPPED),
    open("native:207280", UNMAPPED, GAP_UNMAPPED),
    open("native:207314", STRING_OP, GAP_STRING_OP),
    handled("native:207444", "rtl-strscan: NUL-scan length: mov ecx,-1; xor al,al; repne scasb; mov eax,-2; sub eax,ecx; ret"),
    open("native:207544", "rtl-strscan: NUL scan then case-folded cmpsb compare", GAP_STRSCAN),
    open("native:207584", "rtl-strscan: bounded NUL scan (explicit count, then a copy)", GAP_STRSCAN),
    open("native:2075ac", "rtl-strscan: bounded NUL scan (explicit count, then a copy)", GAP_STRSCAN),
    open("native:207ee4", STRING_OP, GAP_STRING_OP),
    open("native:209604", STRING_OP, GAP_STRING_OP),
    open("native:209834", UNMAPPED, GAP_UNMAPPED),
    open("native:20ca60", "win32-iat-thunk: jmp dword ptr [0x72cab0]", GAP_WIN32),
    open("native:20ce04", UNMAPPED, GAP_UNMAPPED),
    open("native:20cea0", UNMAPPED, GAP_UNMAPPED),
    open("native:20cef0", UNMAPPED, GAP_UNMAPPED),
    open("native:20cf5c", STRING_OP, GAP_STRING_OP),
    open("native:20d640", UNMAPPED, GAP_UNMAPPED),
    open("native:20d680", UNMAPPED, GAP_UNMAPPED),
    open("native:20d6b4", UNMAPPED, GAP_UNMAPPED),
    open("native:20d6bc", UNMAPPED, GAP_UNMAPPED),
    open("native:20d6fc", UNMAPPED, GAP_UNMAPPED),
    open("native:20d730", STRING_OP, GAP_STRING_OP),
    open("native:215930", "returns (f(eax) - eax) / 2 over a call to 0x615948 (pointer difference)", GAP_HELPER),
    open("native:2159e8", STRING_OP, GAP_STRING_OP),
    open("native:215ab0", "pushes 1 and tail-calls 0x615a40", GAP_HELPER),
    open("native:21a618", UNMAPPED, GAP_UNMAPPED),
    open("native:21a664", UNMAPPED, GAP_UNMAPPED),
    open("native:21a774", UNMAPPED, GAP_UNMAPPED),
    open("native:21a910", UNMAPPED, GAP_UNMAPPED),
    open("native:21a930", UNMAPPED, GAP_UNMAPPED),
    open("native:21ccd8", STRING_OP, GAP_STRING_OP),
    open("native:21d730", UNMAPPED, GAP_UNMAPPED),
    open("native:21f764", STRING_OP, GAP_STRING_OP),
    open("native:222cd4", UNMAPPED, GAP_UNMAPPED),
    open("native:224c64", UNMAPPED, GAP_UNMAPPED),
    open("native:224ca8", UNMAPPED, GAP_UNMAPPED),
    open("native:224d10", STRING_OP, GAP_STRING_OP),
    open("native:224d40", STRING_OP, GAP_STRING_OP),
    open("native:224da4", STRING_OP, GAP_STRING_OP),
    open("native:2250d0", UNMAPPED, GAP_UNMAPPED),
    open("native:2250f8", UNMAPPED, GAP_UNMAPPED),
    open("native:2251ec", STRING_OP, GAP_STRING_OP),
    open("native:225200", STRING_OP, GAP_STRING_OP),
    open("native:225340", UNMAPPED, GAP_UNMAPPED),
    open("native:2294d0", UNMAPPED, GAP_UNMAPPED),
    open("native:229518", STRING_OP, GAP_STRING_OP),
    open("native:2298d0", UNMAPPED, GAP_UNMAPPED),
    open("native:229920", STRING_OP, GAP_STRING_OP),
    handled("native:229a58", "sysutils.ExtractFilePath: Copy(S,1,LastDelimiter(\"\\:\",S)) over the delimiter set at 0x629a84"),
    open("native:229a8c", UNMAPPED, GAP_UNMAPPED),
    open("native:229b24", UNMAPPED, GAP_UNMAPPED),
    open("native:229ba8", STRING_OP, GAP_STRING_OP),
    open("native:229ca8", STRING_OP, GAP_STRING_OP),
    open("native:229d08", STRING_OP, GAP_STRING_OP),
    open("native:229d28", "sysutils.ForceDirectories: len==0 raises, len<3 or an existing directory succeeds, else ExtractFilePath recursion then CreateDirectory (0x62aa8c)", GAP_FORCE_DIRECTORIES),
    open("native:229e2c", UNMAPPED, GAP_UNMAPPED),
    open("native:229ec0", UNMAPPED, GAP_UNMAPPED),
    open("native:229f0c", UNMAPPED, GAP_UNMAPPED),
    open("native:229f64", STRING_OP, GAP_STRING_OP),
    open("native:229f98", STRING_OP, GAP_STRING_OP),
    open("native:22a83c", STRING_OP, GAP_STRING_OP),
    open("native:22adec", STRING_OP, GAP_STRING_OP),
    open("native:22af48", STRING_OP, GAP_STRING_OP),
    open("native:22afe0", STRING_OP, GAP_STRING_OP),
    open("native:22b178", STRING_OP, GAP_STRING_OP),
    open("native:22b254", STRING_OP, GAP_STRING_OP),
    open("native:22b330", STRING_OP, GAP_STRING_OP),
    open("native:22bad8", UNMAPPED, GAP_UNMAPPED),
    open("native:22bb54", UNMAPPED, GAP_UNMAPPED),
    open("native:22bb68", UNMAPPED, GAP_UNMAPPED),
    open("native:22bb8c", UNMAPPED, GAP_UNMAPPED),
    open("native:22bbb0", UNMAPPED, GAP_UNMAPPED),
    open("native:22bbd4", UNMAPPED, GAP_UNMAPPED),
    open("native:22bbfc", UNMAPPED, GAP_UNMAPPED),
    open("native:22bc24", UNMAPPED, GAP_UNMAPPED),
    open("native:22bc4c", UNMAPPED, GAP_UNMAPPED),
    open("native:22bc74", UNMAPPED, GAP_UNMAPPED),
    open("native:22bc94", UNMAPPED, GAP_UNMAPPED),
    open("native:22bd74", UNMAPPED, GAP_UNMAPPED),
    open("native:22c6a4", STRING_OP, GAP_STRING_OP),
    open("native:22e774", UNMAPPED, GAP_UNMAPPED),
    open("native:244654", UNMAPPED, GAP_UNMAPPED),
    open("native:24512c", UNMAPPED, GAP_UNMAPPED),
    open("native:245304", STRING_OP, GAP_STRING_OP),
    open("native:245334", STRING_OP, GAP_STRING_OP),
    open("native:245370", STRING_OP, GAP_STRING_OP),
    open("native:245b0c", UNMAPPED, GAP_UNMAPPED),
    open("native:245b94", UNMAPPED, GAP_UNMAPPED),
    open("native:246688", STRING_OP, GAP_STRING_OP),
    open("native:2467e4", STRING_OP, GAP_STRING_OP),
    open("native:246afc", UNMAPPED, GAP_UNMAPPED),
    open("native:246b7c", UNMAPPED, GAP_UNMAPPED),
    open("native:246f94", UNMAPPED, GAP_UNMAPPED),
    open("native:248128", STRING_OP, GAP_STRING_OP),
    open("native:248184", STRING_OP, GAP_STRING_OP),
    open("native:25c860", VMT_CALL, GAP_VMT),
    open("native:25cb9c", UNMAPPED, GAP_UNMAPPED),
    open("native:25cc40", UNMAPPED, GAP_UNMAPPED),
    open("native:25cc4c", "win32-iat-thunk: jmp dword ptr [0x72cae4]", GAP_WIN32),
    open("native:25cc54", "win32-iat-thunk: jmp dword ptr [0x72cae0]", GAP_WIN32),
    open("native:25cca4", "win32-iat-thunk: jmp dword ptr [0x72cb00]", GAP_WIN32),
    open("native:25ccac", "win32-iat-thunk: jmp dword ptr [0x72cafc]", GAP_WIN32),
    open("native:25ccb4", "win32-iat-thunk: jmp dword ptr [0x72caf8]", GAP_WIN32),
    open("native:25ccbc", "win32-iat-thunk: jmp dword ptr [0x72caf4]", GAP_WIN32),
    open("native:25ccc4", "win32-iat-thunk: jmp dword ptr [0x72caf0]", GAP_WIN32),
    open("native:25cccc", "win32-iat-thunk: jmp dword ptr [0x72caec]", GAP_WIN32),
    open("native:25cd7c", "win32-iat-thunk: jmp dword ptr [0x72cb10]", GAP_WIN32),
    open("native:25cd84", "win32-iat-thunk: jmp dword ptr [0x72cb0c]", GAP_WIN32),
    open("native:25d5e8", STRING_OP, GAP_STRING_OP),
    open("native:25d620", UNMAPPED, GAP_UNMAPPED),
    open("native:25d750", W32_WRAPPER, GAP_WIN32),
    open("native:25d7f0", W32_WRAPPER, GAP_WIN32),
    open("native:25d824", W32_WRAPPER, GAP_WIN32),
    open("native:25d874", W32_WRAPPER, GAP_WIN32),
    open("native:25d890", W32_WRAPPER, GAP_WIN32),
    open("native:25d8e0", W32_WRAPPER, GAP_WIN32),
    open("native:25d938", W32_WRAPPER, GAP_WIN32),
    open("native:25d9a0", W32_WRAPPER, GAP_WIN32),
    open("native:25d9cc", W32_WRAPPER, GAP_WIN32),
    open("native:25da00", W32_WRAPPER, GAP_WIN32),
    open("native:25da20", W32_WRAPPER, GAP_WIN32),
    open("native:25da54", W32_WRAPPER, GAP_WIN32),
    open("native:25db0c", W32_WRAPPER, GAP_WIN32),
    open("native:25db6c", W32_WRAPPER, GAP_WIN32),
    open("native:25db88", W32_WRAPPER, GAP_WIN32),
    open("native:25dba4", W32_WRAPPER, GAP_WIN32),
    open("native:25dbf4", W32_WRAPPER, GAP_WIN32),
    open("native:25dc14", W32_WRAPPER, GAP_WIN32),
    open("native:25dc54", W32_WRAPPER, GAP_WIN32),
    open("native:25dcc8", W32_WRAPPER, GAP_WIN32),
    open("native:25dd10", W32_WRAPPER, GAP_WIN32),
    open("native:25dd50", W32_WRAPPER, GAP_WIN32),
    open("native:25dd90", W32_WRAPPER, GAP_WIN32),
    open("native:25ddac", W32_WRAPPER, GAP_WIN32),
    open("native:25ddc8", W32_WRAPPER, GAP_WIN32),
    open("native:25dde4", W32_WRAPPER, GAP_WIN32),
    open("native:25de00", W32_WRAPPER, GAP_WIN32),
    open("native:25de20", W32_WRAPPER, GAP_WIN32),
    open("native:25de80", W32_WRAPPER, GAP_WIN32),
    open("native:25dec0", W32_WRAPPER, GAP_WIN32),
    open("native:25dee0", W32_WRAPPER, GAP_WIN32),
    open("native:25df00", W32_WRAPPER, GAP_WIN32),
    open("native:25df1c", W32_WRAPPER, GAP_WIN32),
    open("native:25df48", W32_WRAPPER, GAP_WIN32),
    open("native:25df64", W32_WRAPPER, GAP_WIN32),
    open("native:25df80", W32_WRAPPER, GAP_WIN32),
    open("native:25e004", W32_WRAPPER, GAP_WIN32),
    open("native:25e038", W32_WRAPPER, GAP_WIN32),
    open("native:25e100", W32_WRAPPER, GAP_WIN32),
    open("native:25e120", W32_WRAPPER, GAP_WIN32),
    open("native:25e168", W32_WRAPPER, GAP_WIN32),
    open("native:25e19c", W32_WRAPPER, GAP_WIN32),
    open("native:25e1b8", W32_WRAPPER, GAP_WIN32),
    open("native:25e218", W32_WRAPPER, GAP_WIN32),
    open("native:25e24c", W32_WRAPPER, GAP_WIN32),
    open("native:25e268", W32_WRAPPER, GAP_WIN32),
    open("native:25e284", W32_WRAPPER, GAP_WIN32),
    open("native:25e2b8", W32_WRAPPER, GAP_WIN32),
    open("native:25e318", W32_WRAPPER, GAP_WIN32),
    open("native:25e360", W32_WRAPPER, GAP_WIN32),
    open("native:25e37c", W32_WRAPPER, GAP_WIN32),
    open("native:25e3b0", W32_WRAPPER, GAP_WIN32),
    open("native:25e3e4", W32_WRAPPER, GAP_WIN32),
    open("native:25e43c", W32_WRAPPER, GAP_WIN32),
    open("native:25e4a4", W32_WRAPPER, GAP_WIN32),
    open("native:25e4e4", W32_WRAPPER, GAP_WIN32),
    open("native:25f0f4", UNMAPPED, GAP_UNMAPPED),
    open("native:25f3a8", STRING_OP, GAP_STRING_OP),
    open("native:25f99c", STRING_OP, GAP_STRING_OP),
    open("native:25fca8", STRING_OP, GAP_STRING_OP),
    open("native:261094", STRING_OP, GAP_STRING_OP),
    open("native:2610a8", STRING_OP, GAP_STRING_OP),
    open("native:2610ac", STRING_OP, GAP_STRING_OP),
    open("native:262d68", UNMAPPED, GAP_UNMAPPED),
    open("native:262d9c", UNMAPPED, GAP_UNMAPPED),
    open("native:262ed8", STRING_OP, GAP_STRING_OP),
    open("native:262fe0", STRING_OP, GAP_STRING_OP),
    open("native:2630f4", STRING_OP, GAP_STRING_OP),
    open("native:263210", STRING_OP, GAP_STRING_OP),
    open("native:26333c", STRING_OP, GAP_STRING_OP),
    open("native:26347c", STRING_OP, GAP_STRING_OP),
    open("native:263714", STRING_OP, GAP_STRING_OP),
    open("native:2637e0", STRING_OP, GAP_STRING_OP),
    open("native:2638a4", STRING_OP, GAP_STRING_OP),
    open("native:263918", STRING_OP, GAP_STRING_OP),
    open("native:263994", STRING_OP, GAP_STRING_OP),
    open("native:2647f8", UNMAPPED, GAP_UNMAPPED),
    open("native:264830", UNMAPPED, GAP_UNMAPPED),
    open("native:264868", UNMAPPED, GAP_UNMAPPED),
    open("native:2648a0", UNMAPPED, GAP_UNMAPPED),
    open("native:2648d8", STRING_OP, GAP_STRING_OP),
    open("native:264910", STRING_OP, GAP_STRING_OP),
    open("native:264948", STRING_OP, GAP_STRING_OP),
    open("native:264980", STRING_OP, GAP_STRING_OP),
    open("native:267244", STRING_OP, GAP_STRING_OP),
    open("native:26746c", UNMAPPED, GAP_UNMAPPED),
    open("native:2674e4", UNMAPPED, GAP_UNMAPPED),
    open("native:267504", UNMAPPED, GAP_UNMAPPED),
    open("native:267510", STRING_OP, GAP_STRING_OP),
    open("native:267574", STRING_OP, GAP_STRING_OP),
    open("native:26a178", STRING_OP, GAP_STRING_OP),
    open("native:26dd6c", UNMAPPED, GAP_UNMAPPED),
    open("native:2732f8", UNMAPPED, GAP_UNMAPPED),
    open("native:284268", UNMAPPED, GAP_UNMAPPED),
    open("native:2847b0", STRING_OP, GAP_STRING_OP),
    open("native:284bb4", UNMAPPED, GAP_UNMAPPED),
    open("native:284c88", UNMAPPED, GAP_UNMAPPED),
    open("native:287058", UNMAPPED, GAP_UNMAPPED),
    open("native:287138", UNMAPPED, GAP_UNMAPPED),
    open("native:28caf4", STRING_OP, GAP_STRING_OP),
    open("native:28e868", UNMAPPED, GAP_UNMAPPED),
    open("native:28eec8", UNMAPPED, GAP_UNMAPPED),
    open("native:291254", UNMAPPED, GAP_UNMAPPED),
    open("native:2913fc", STRING_OP, GAP_STRING_OP),
    open("native:294878", UNMAPPED, GAP_UNMAPPED),
    open("native:2a30b0", STRING_OP, GAP_STRING_OP),
    open("native:2a30d4", STRING_OP, GAP_STRING_OP),
    open("native:2a30fc", STRING_OP, GAP_STRING_OP),
    open("native:2a3120", STRING_OP, GAP_STRING_OP),
    open("native:2a3860", UNMAPPED, GAP_UNMAPPED),
    open("native:2a3a6c", UNMAPPED, GAP_UNMAPPED),
    open("native:2a3ae0", UNMAPPED, GAP_UNMAPPED),
    open("native:2a3b04", UNMAPPED, GAP_UNMAPPED),
    open("native:2aa128", UNMAPPED, GAP_UNMAPPED),
    open("native:2b3dac", UNMAPPED, GAP_UNMAPPED),
    open("native:2b3dd0", UNMAPPED, GAP_UNMAPPED),
    open("native:2b486c", STRING_OP, GAP_STRING_OP),
    open("native:2b4a74", UNMAPPED, GAP_UNMAPPED),
    open("native:2b4ba0", STRING_OP, GAP_STRING_OP),
    open("native:2b6088", UNMAPPED, GAP_UNMAPPED),
    open("native:2b6110", UNMAPPED, GAP_UNMAPPED),
    open("native:2b70f4", STRING_OP, GAP_STRING_OP),
    open("native:2bd028", VMT_CALL, GAP_VMT),
    open("native:2bd3d4", UNMAPPED, GAP_UNMAPPED),
    open("native:2bd414", UNMAPPED, GAP_UNMAPPED),
    open("native:2bd434", UNMAPPED, GAP_UNMAPPED),
    open("native:2bd454", UNMAPPED, GAP_UNMAPPED),
    open("native:2bd474", UNMAPPED, GAP_UNMAPPED),
    open("native:2bd494", UNMAPPED, GAP_UNMAPPED),
    open("native:2bd640", UNMAPPED, GAP_UNMAPPED),
    open("native:2bd828", UNMAPPED, GAP_UNMAPPED),
    open("native:2bd998", UNMAPPED, GAP_UNMAPPED),
    open("native:2bd9b0", UNMAPPED, GAP_UNMAPPED),
    open("native:2bda50", UNMAPPED, GAP_UNMAPPED),
    open("native:2bdad8", UNMAPPED, GAP_UNMAPPED),
    open("native:2bdc0c", UNMAPPED, GAP_UNMAPPED),
    open("native:2bdd64", UNMAPPED, GAP_UNMAPPED),
    open("native:2be278", STRING_OP, GAP_STRING_OP),
    open("native:2be2fc", UNMAPPED, GAP_UNMAPPED),
    open("native:2be350", UNMAPPED, GAP_UNMAPPED),
    open("native:2be714", STRING_OP, GAP_STRING_OP),
    open("native:2be844", STRING_OP, GAP_STRING_OP),
    open("native:2be95c", UNMAPPED, GAP_UNMAPPED),
    open("native:2beb7c", STRING_OP, GAP_STRING_OP),
    open("native:2bf15c", STRING_OP, GAP_STRING_OP),
    open("native:2bf344", UNMAPPED, GAP_UNMAPPED),
    open("native:2bf6e0", UNMAPPED, GAP_UNMAPPED),
    open("native:2bfa7c", UNMAPPED, GAP_UNMAPPED),
    open("native:2bfebc", UNMAPPED, GAP_UNMAPPED),
    open("native:2c00c0", UNMAPPED, GAP_UNMAPPED),
    open("native:2c0320", UNMAPPED, GAP_UNMAPPED),
    open("native:2c0498", UNMAPPED, GAP_UNMAPPED),
    open("native:2c0c98", STRING_OP, GAP_STRING_OP),
    open("native:2c0f9c", UNMAPPED, GAP_UNMAPPED),
    open("native:2c1504", UNMAPPED, GAP_UNMAPPED),
    open("native:2c1d9c", UNMAPPED, GAP_UNMAPPED),
    open("native:2c6170", "win32-iat-thunk: jmp dword ptr [0x72cb28]", GAP_WIN32),
    open("native:2c6178", "win32-iat-thunk: jmp dword ptr [0x72cb24]", GAP_WIN32),
    open("native:2c6180", "win32-iat-thunk: jmp dword ptr [0x72cb20]", GAP_WIN32),
    open("native:2cac48", STRING_OP, GAP_STRING_OP),
    open("native:2cac98", STRING_OP, GAP_STRING_OP),
    open("native:2cb018", STRING_OP, GAP_STRING_OP),
    open("native:2cb6c4", STRING_OP, GAP_STRING_OP),
    open("native:2cb868", STRING_OP, GAP_STRING_OP),
    open("native:2cb990", STRING_OP, GAP_STRING_OP),
    open("native:2cc134", UNMAPPED, GAP_UNMAPPED),
    open("native:2cc158", UNMAPPED, GAP_UNMAPPED),
    open("native:2ccc40", UNMAPPED, GAP_UNMAPPED),
    open("native:2ccca4", STRING_OP, GAP_STRING_OP),
    open("native:2ccfa0", STRING_OP, GAP_STRING_OP),
    open("native:2cd04c", UNMAPPED, GAP_UNMAPPED),
    open("native:2cd0c0", UNMAPPED, GAP_UNMAPPED),
    open("native:2cd12c", STRING_OP, GAP_STRING_OP),
    open("native:2cd40c", STRING_OP, GAP_STRING_OP),
    open("native:2cd438", STRING_OP, GAP_STRING_OP),
    open("native:2cf444", STRING_OP, GAP_STRING_OP),
    open("native:2d04f4", UNMAPPED, GAP_UNMAPPED),
    open("native:2d08f0", STRING_OP, GAP_STRING_OP),
    open("native:2d135c", STRING_OP, GAP_STRING_OP),
    open("native:2d1858", STRING_OP, GAP_STRING_OP),
    open("native:2d1d4c", STRING_OP, GAP_STRING_OP),
    open("native:2d1e58", STRING_OP, GAP_STRING_OP),
    open("native:2d1ec4", STRING_OP, GAP_STRING_OP),
    open("native:2d200c", STRING_OP, GAP_STRING_OP),
    open("native:2d213c", STRING_OP, GAP_STRING_OP),
    open("native:2d21dc", STRING_OP, GAP_STRING_OP),
    open("native:2d2304", STRING_OP, GAP_STRING_OP),
    open("native:2d3578", STRING_OP, GAP_STRING_OP),
    open("native:2d35a0", STRING_OP, GAP_STRING_OP),
    open("native:2d39b0", STRING_OP, GAP_STRING_OP),
    open("native:2d3e48", STRING_OP, GAP_STRING_OP),
    open("native:2d3e98", STRING_OP, GAP_STRING_OP),
    open("native:2d3ffc", STRING_OP, GAP_STRING_OP),
    open("native:2d4124", UNMAPPED, GAP_UNMAPPED),
    open("native:2d4130", UNMAPPED, GAP_UNMAPPED),
    open("native:2d4144", UNMAPPED, GAP_UNMAPPED),
    open("native:2d4184", UNMAPPED, GAP_UNMAPPED),
    open("native:2d41c8", UNMAPPED, GAP_UNMAPPED),
    open("native:2d421c", UNMAPPED, GAP_UNMAPPED),
    open("native:2d427c", UNMAPPED, GAP_UNMAPPED),
    open("native:2d42c4", UNMAPPED, GAP_UNMAPPED),
    open("native:2d430c", UNMAPPED, GAP_UNMAPPED),
    open("native:2d4350", UNMAPPED, GAP_UNMAPPED),
    open("native:2d43a8", UNMAPPED, GAP_UNMAPPED),
    open("native:2d4444", UNMAPPED, GAP_UNMAPPED),
    open("native:2d4494", UNMAPPED, GAP_UNMAPPED),
    open("native:2d4578", UNMAPPED, GAP_UNMAPPED),
    open("native:2d46d4", STRING_OP, GAP_STRING_OP),
    open("native:2d4720", STRING_OP, GAP_STRING_OP),
    open("native:2d4914", STRING_OP, GAP_STRING_OP),
    open("native:2d4d54", STRING_OP, GAP_STRING_OP),
    open("native:2d4ff0", STRING_OP, GAP_STRING_OP),
    open("native:2d5090", STRING_OP, GAP_STRING_OP),
    open("native:2d513c", UNMAPPED, GAP_UNMAPPED),
    open("native:2d51dc", UNMAPPED, GAP_UNMAPPED),
    open("native:2d53f4", STRING_OP, GAP_STRING_OP),
    open("native:2d56d0", STRING_OP, GAP_STRING_OP),
    open("native:2d7240", STRING_OP, GAP_STRING_OP),
    open("native:2d772c", STRING_OP, GAP_STRING_OP),
    open("native:2d77e0", UNMAPPED, GAP_UNMAPPED),
    open("native:2d7988", STRING_OP, GAP_STRING_OP),
    open("native:2d7b2c", UNMAPPED, GAP_UNMAPPED),
    open("native:2d7b64", UNMAPPED, GAP_UNMAPPED),
    open("native:2d7bb8", STRING_OP, GAP_STRING_OP),
    open("native:2d7c0c", STRING_OP, GAP_STRING_OP),
    open("native:2d7f24", STRING_OP, GAP_STRING_OP),
    open("native:2d7ff4", STRING_OP, GAP_STRING_OP),
    open("native:2d80ec", STRING_OP, GAP_STRING_OP),
    open("native:2d8144", STRING_OP, GAP_STRING_OP),
    open("native:2d82d8", UNMAPPED, GAP_UNMAPPED),
    open("native:2d8368", UNMAPPED, GAP_UNMAPPED),
    open("native:2d8674", STRING_OP, GAP_STRING_OP),
    open("native:2d92d8", UNMAPPED, GAP_UNMAPPED),
    open("native:2d95c4", STRING_OP, GAP_STRING_OP),
    open("native:2d96d4", STRING_OP, GAP_STRING_OP),
    open("native:2d9700", STRING_OP, GAP_STRING_OP),
    open("native:2d9c90", STRING_OP, GAP_STRING_OP),
    open("native:2d9d38", STRING_OP, GAP_STRING_OP),
    open("native:2d9e64", UNMAPPED, GAP_UNMAPPED),
    open("native:2d9edc", STRING_OP, GAP_STRING_OP),
    open("native:2d9fa8", STRING_OP, GAP_STRING_OP),
    open("native:2da030", STRING_OP, GAP_STRING_OP),
    open("native:2da338", STRING_OP, GAP_STRING_OP),
    open("native:2da724", STRING_OP, GAP_STRING_OP),
    open("native:2dbf20", STRING_OP, GAP_STRING_OP),
    open("native:2dca8c", STRING_OP, GAP_STRING_OP),
    open("native:2dd35c", STRING_OP, GAP_STRING_OP),
    open("native:2dd46c", UNMAPPED, GAP_UNMAPPED),
    open("native:2ddf54", STRING_OP, GAP_STRING_OP),
    open("native:2de000", STRING_OP, GAP_STRING_OP),
    open("native:2df9bc", STRING_OP, GAP_STRING_OP),
    open("native:2df9f8", STRING_OP, GAP_STRING_OP),
    open("native:2dfa94", STRING_OP, GAP_STRING_OP),
    open("native:2dfcd4", STRING_OP, GAP_STRING_OP),
    open("native:2dff48", UNMAPPED, GAP_UNMAPPED),
    open("native:2dff68", UNMAPPED, GAP_UNMAPPED),
    open("native:2dff70", UNMAPPED, GAP_UNMAPPED),
    open("native:2dff78", UNMAPPED, GAP_UNMAPPED),
    open("native:2e0008", UNMAPPED, GAP_UNMAPPED),
    open("native:2e0344", UNMAPPED, GAP_UNMAPPED),
    open("native:2e0780", UNMAPPED, GAP_UNMAPPED),
    open("native:2e0974", UNMAPPED, GAP_UNMAPPED),
    open("native:2e0a38", UNMAPPED, GAP_UNMAPPED),
    open("native:2e0a44", UNMAPPED, GAP_UNMAPPED),
    open("native:2e0a64", STRING_OP, GAP_STRING_OP),
    open("native:2e0a70", STRING_OP, GAP_STRING_OP),
    open("native:2e0a90", STRING_OP, GAP_STRING_OP),
    open("native:2e0a9c", STRING_OP, GAP_STRING_OP),
    open("native:2e0abc", STRING_OP, GAP_STRING_OP),
    open("native:2e0ac8", STRING_OP, GAP_STRING_OP),
    open("native:2e0ae8", STRING_OP, GAP_STRING_OP),
    open("native:2e0aec", STRING_OP, GAP_STRING_OP),
    open("native:2e0b50", STRING_OP, GAP_STRING_OP),
    open("native:2e15dc", UNMAPPED, GAP_UNMAPPED),
    open("native:2e3f0c", UNMAPPED, GAP_UNMAPPED),
    open("native:2e42f4", UNMAPPED, GAP_UNMAPPED),
    open("native:2e430c", UNMAPPED, GAP_UNMAPPED),
    open("native:2e6c88", STRING_OP, GAP_STRING_OP),
    open("native:2e6ea8", UNMAPPED, GAP_UNMAPPED),
    open("native:2e82b0", STRING_OP, GAP_STRING_OP),
    open("native:2e842c", STRING_OP, GAP_STRING_OP),
    open("native:2eab4c", STRING_OP, GAP_STRING_OP),
    open("native:2ead10", STRING_OP, GAP_STRING_OP),
    open("native:2eb858", VMT_CALL, GAP_VMT),
    open("native:2ef144", STRING_OP, GAP_STRING_OP),
    open("native:2efb30", STRING_OP, GAP_STRING_OP),
    open("native:2f0ac8", STRING_OP, GAP_STRING_OP),
    open("native:2f0d3c", STRING_OP, GAP_STRING_OP),
    open("native:2f1010", VMT_CALL, GAP_VMT),
    open("native:2f1030", VMT_CALL, GAP_VMT),
    open("native:2f1040", VMT_CALL, GAP_VMT),
    open("native:2f1930", STRING_OP, GAP_STRING_OP),
    open("native:2f1a40", STRING_OP, GAP_STRING_OP),
    open("native:2f1cec", UNMAPPED, GAP_UNMAPPED),
    open("native:2f4fa8", STRING_OP, GAP_STRING_OP),
    open("native:2f50f4", STRING_OP, GAP_STRING_OP),
    open("native:2f5140", STRING_OP, GAP_STRING_OP),
    open("native:2f51b4", STRING_OP, GAP_STRING_OP),
    open("native:2f54cc", STRING_OP, GAP_STRING_OP),
    open("native:2f5858", UNMAPPED, GAP_UNMAPPED),
    open("native:2f5f44", "win32-iat-thunk: jmp dword ptr [0x72cb38]", GAP_WIN32),
    open("native:2f5f98", STRING_OP, GAP_STRING_OP),
    open("native:2f6234", UNMAPPED, GAP_UNMAPPED),
    open("native:2f6b34", STRING_OP, GAP_STRING_OP),
    open("native:2f6bdc", STRING_OP, GAP_STRING_OP),
    open("native:2f6c6c", STRING_OP, GAP_STRING_OP),
    open("native:2f6cec", STRING_OP, GAP_STRING_OP),
    open("native:2f6d58", STRING_OP, GAP_STRING_OP),
    open("native:2f7610", UNMAPPED, GAP_UNMAPPED),
    open("native:2f76f8", UNMAPPED, GAP_UNMAPPED),
    open("native:2f7c4c", UNMAPPED, GAP_UNMAPPED),
    open("native:2f7d00", UNMAPPED, GAP_UNMAPPED),
    open("native:2f81c8", UNMAPPED, GAP_UNMAPPED),
    open("native:2f8ef8", UNMAPPED, GAP_UNMAPPED),
    open("native:2f99fc", STRING_OP, GAP_STRING_OP),
    open("native:2f9b28", STRING_OP, GAP_STRING_OP),
    open("native:2fa284", STRING_OP, GAP_STRING_OP),
    open("native:2fc328", STRING_OP, GAP_STRING_OP),
    open("native:2fc494", STRING_OP, GAP_STRING_OP),
    open("native:2fda88", STRING_OP, GAP_STRING_OP),
    open("native:3006ac", STRING_OP, GAP_STRING_OP),
    open("native:303cbc", STRING_OP, GAP_STRING_OP),
    open("native:303e30", UNMAPPED, GAP_UNMAPPED),
    open("native:3042e4", STRING_OP, GAP_STRING_OP),
    open("native:304fb4", UNMAPPED, GAP_UNMAPPED),
    open("native:305c3c", STRING_OP, GAP_STRING_OP),
    open("native:30bf14", UNMAPPED, GAP_UNMAPPED),
    open("native:30c560", STRING_OP, GAP_STRING_OP),
    open("dynamic:cb184f", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x2a + addend 0xffffffd8", GAP_DYNAMIC),
    open("dynamic:cb7a2f", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x2a + addend 0xfffffff0", GAP_DYNAMIC),
    open("dynamic:cb7f3f", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x2a + addend 0xfffffff8", GAP_DYNAMIC),
    open("dynamic:cba1d7", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x27 + addend 0x00000008", GAP_DYNAMIC),
    open("dynamic:cbf4cf", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x28 + addend 0x00000184", GAP_DYNAMIC),
    open("dynamic:cd3b0f", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x25 + addend 0x0000f8ec", GAP_DYNAMIC),
    open("dynamic:cefba7", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x2a + addend 0xfffffffc", GAP_DYNAMIC),
    open("dynamic:cefd57", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x2a + addend 0xfffffff0", GAP_DYNAMIC),
    open("dynamic:cf3a17", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x28 + addend 0x00000010", GAP_DYNAMIC),
    open("dynamic:cf3ce7", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x26 + addend 0x00000018", GAP_DYNAMIC),
    open("dynamic:cf3d2f", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x27 + addend 0x00000000", GAP_DYNAMIC),
    open("dynamic:cf4827", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x27 + addend 0x000000ec", GAP_DYNAMIC),
    open("dynamic:cf4ca7", "dynamic op 0x60: slot0 is a variable operand (type 0x8c), target = variable refA=0x25 + addend 0x00000000", GAP_DYNAMIC),
    open("dynamic:cf555f", "dynamic op 0x60: slot0 is a variable operand (type 0x8c), target = variable refA=0x28 + addend 0x00000000", GAP_DYNAMIC),
    open("dynamic:cf5907", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x2a + addend 0xfffffff0", GAP_DYNAMIC),
    open("dynamic:cf906f", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x26 + addend 0x00000068", GAP_DYNAMIC),
    open("dynamic:cf94ef", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x26 + addend 0x00000068", GAP_DYNAMIC),
    open("dynamic:cf99b7", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x26 + addend 0x00000068", GAP_DYNAMIC),
    open("dynamic:cf9e37", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x26 + addend 0x00000068", GAP_DYNAMIC),
    open("dynamic:cfa3d7", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x26 + addend 0x00000068", GAP_DYNAMIC),
    open("dynamic:cfa7c7", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x26 + addend 0x00000068", GAP_DYNAMIC),
    open("dynamic:cfaa07", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x26 + addend 0x00000068", GAP_DYNAMIC),
    open("dynamic:cfad67", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x26 + addend 0x00000068", GAP_DYNAMIC),
    open("dynamic:cfb037", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x26 + addend 0x00000068", GAP_DYNAMIC),
    open("dynamic:cfb61f", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x27 + addend 0x000000ec", GAP_DYNAMIC),
    open("dynamic:d0044f", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x26 + addend 0x0000002c", GAP_DYNAMIC),
    open("dynamic:d006d7", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x26 + addend 0x00000024", GAP_DYNAMIC),
    open("dynamic:d00767", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x26 + addend 0x00000000", GAP_DYNAMIC),
    open("dynamic:d1109f", "dynamic op 0x60: slot0 is a variable operand (type 0x8c), target = variable refA=0x28 + addend 0x00000000", GAP_DYNAMIC),
    open("dynamic:d1112f", "dynamic op 0x60: slot0 is a variable operand (type 0x8c), target = variable refA=0x28 + addend 0x00000000", GAP_DYNAMIC),
    open("dynamic:d400f7", "dynamic op 0x60: slot0 is a variable operand (type 0x8c), target = variable refA=0x25 + addend 0x00000000", GAP_DYNAMIC),
    open("dynamic:d4d747", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x26 + addend 0x00000068", GAP_DYNAMIC),
    open("dynamic:d4d81f", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x26 + addend 0x0000005c", GAP_DYNAMIC),
    open("dynamic:d4e0d7", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x26 + addend 0x00000068", GAP_DYNAMIC),
    open("dynamic:d4e1af", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x26 + addend 0x0000005c", GAP_DYNAMIC),
    open("dynamic:d4e6bf", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x26 + addend 0x00000068", GAP_DYNAMIC),
    open("dynamic:d4ed37", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x26 + addend 0x00000068", GAP_DYNAMIC),
    open("dynamic:d4fcaf", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x27 + addend 0x000000ec", GAP_DYNAMIC),
    open("dynamic:d5804f", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x25 + addend 0x00000440", GAP_DYNAMIC),
    open("dynamic:d58637", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x25 + addend 0x00000444", GAP_DYNAMIC),
    open("dynamic:d5ab0f", "dynamic op 0x60: slot0 is a variable operand (type 0x8c), target = variable refA=0x28 + addend 0x00000000", GAP_DYNAMIC),
    open("dynamic:d5b607", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x0 + addend 0x0012c8bc", GAP_DYNAMIC),
    open("dynamic:d5bcc7", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x2a + addend 0xfffffff8", GAP_DYNAMIC),
    open("dynamic:d5faef", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x2a + addend 0xfffffffc", GAP_DYNAMIC),
    open("dynamic:d60e0f", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x27 + addend 0x000000ec", GAP_DYNAMIC),
    open("dynamic:d61a27", "dynamic op 0x60: slot0 is a variable operand (type 0x8c), target = variable refA=0x25 + addend 0x00000000", GAP_DYNAMIC),
    open("dynamic:d61c67", "dynamic op 0x60: slot0 is a variable operand (type 0x8c), target = variable refA=0x25 + addend 0x00000000", GAP_DYNAMIC),
    open("dynamic:d67dff", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x25 + addend 0x00000020", GAP_DYNAMIC),
    open("dynamic:d6842f", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x25 + addend 0x00000010", GAP_DYNAMIC),
    open("dynamic:d6854f", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x26 + addend 0x00000024", GAP_DYNAMIC),
    open("dynamic:d68ce7", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x25 + addend 0x00000010", GAP_DYNAMIC),
    open("dynamic:d68dbf", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x26 + addend 0x0000002c", GAP_DYNAMIC),
    open("dynamic:d68e4f", "dynamic op 0x60: slot0 is a variable operand (type 0x8d), target = variable refA=0x26 + addend 0x00000024", GAP_DYNAMIC),
    open("global:LoadExScript", "host name called by boot.lua (ScrollBar, CHInfoWindow, territory, training, day_result, check_achievement); returns unobserved", GAP_NAMED),
    handled("global:OutputData", "host name called by boot.lua (OutputData(_out, CommonData/PrivateData)); records the rewrite save request, slot = the caller's stream handle"),
    handled("global:InputData", "host name called by boot.lua (InputData(_in, CommonData/PrivateData)); records the rewrite load request, slot = the caller's stream handle"),
    open("expr:random", "expression operator in bsxx.dat (0x18E9CE \"random bg\", 0x18EA14 \"random #w,5\"); evaluator not recovered", GAP_NAMED),
    open("expr:is animeted", "expression operator in bsxx.dat (0x18E99E \"is animeted #result , 1\", spelling native); evaluator not recovered", GAP_NAMED),
];

/// The row for `id`, if the inventory lists it.
pub fn entry(id: &str) -> Option<&'static ApiEntry> {
    API.iter().find(|row| row.id == id)
}

/// The dumped engine image's module base VA; a materialised native target
/// minus this value is the `native:<rva>` row id (native calls:
/// `VA = RVA + 0x400000`).
pub const MODULE_BASE: u32 = 0x0040_0000;

/// The `native:<rva>` id for a materialised native target VA.
///
/// The 0x60/0x61/0x232 handlers add the payload base at `[0x7D98B0]` and the
/// inline 0x231 the base at `[0x7D98AC]`, both `0x5FD000` in the dumped image,
/// so the result is an exact engine VA. The id is the VA minus the module
/// base, so a relinked or rebased image still maps.
pub fn target_id(target: u32) -> String {
    format!("native:{:06x}", target.wrapping_sub(MODULE_BASE))
}

/// Implementation state of one [`SUBSET`] row.
///
/// `Open` is the D3 marker: the capability is not reached by the minimal path
/// (or its arrival is unproven), so nothing is implemented or promised.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SubsetStatus {
    /// Served by adapter code or an already-shared capability.
    Implemented,
    /// Needed by the six units and scheduled for the rewrite (02.10c); the
    /// row's `gap` carries the gap.
    Pending,
    /// Not reached by the minimal path (or per-target arrival unproven); stays
    /// `Open`.
    Open,
}

/// One row of the six-unit native API subset (design §02.10.2).
///
/// `evidence` names the enumeration criterion and its anchor, `location` the
/// adapter file or shared binding that serves the row, `capability` the
/// `adopt` boundary (engine policy in the adapter, capability through the
/// shared API), and `gap` the gap of an unfinished row. `api` lists the
/// inventory rows the subset entry is proved against; it is empty when the
/// row is a capability family the gap already scopes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubsetEntry {
    pub item: &'static str,
    pub evidence: &'static str,
    pub status: SubsetStatus,
    pub location: &'static str,
    pub capability: &'static str,
    pub gap: &'static str,
    pub api: &'static [&'static str],
}

/// The six-unit native API subset, one row per design §02.10.2 entry.
///
/// The 580 immediate and 53 variable census rows are not repeated here: they
/// are the `API` denominator above, and this leaf promotes none of them
/// (arrival unproven). The three `Handled`
/// string leaves are named because their complete contracts are the only
/// executable part of the census.
pub const SUBSET: &[SubsetEntry] = &[
    SubsetEntry {
        item: "LoadExScript binding (six unit names recorded in call order; a body-less unit fails by name)",
        evidence: "① boot.lua 30-35",
        status: SubsetStatus::Implemented,
        location: "vm.rs#Bridge",
        capability: "crysirror_lua host functions",
        gap: "",
        api: &[],
    },
    SubsetEntry {
        item: "LoadExScript unit registry (six names to entry table, names verbatim)",
        evidence: "① boot.lua 30-35",
        status: SubsetStatus::Pending,
        location: "vm.rs (02.10c)",
        capability: "adapter-only unit policy",
        gap: "script registry",
        api: &["global:LoadExScript"],
    },
    SubsetEntry {
        item: "BSXScript record decode (0x48-byte form, slot width check)",
        evidence: "② container",
        status: SubsetStatus::Implemented,
        location: "vm.rs#Record::decode",
        capability: "adapter-only record form",
        gap: "",
        api: &[],
    },
    SubsetEntry {
        item: "Record execution (102-value catalogue over 10 dispatch ranges)",
        evidence: "② census",
        status: SubsetStatus::Implemented,
        location: "vm.rs#Record::execute",
        capability: "adapter-only opcode semantics",
        gap: "",
        api: &[],
    },
    SubsetEntry {
        item: "Native dispatch seam (0x60/0x231 to call_native, machine and host)",
        evidence: "② census",
        status: SubsetStatus::Implemented,
        location: "system.rs#call_native, vm.rs#Machine::step_native",
        capability: "crysirror_core HostServices",
        gap: "",
        api: &[],
    },
    SubsetEntry {
        item: "Complete Delphi string leaves (WideStringLength, NUL length, ExtractFilePath)",
        evidence: "② census",
        status: SubsetStatus::Implemented,
        location: "system.rs",
        capability: "crysirror_lua string values",
        gap: "",
        api: &["native:201abc", "native:207444", "native:229a58"],
    },
    SubsetEntry {
        item: "Remaining Delphi string-header operations",
        evidence: "② census; ③ arrival unproven",
        status: SubsetStatus::Open,
        location: "system.rs",
        capability: "crysirror_lua string values",
        gap: "Delphi string-header operation",
        api: &[],
    },
    SubsetEntry {
        item: "Managed string heap, refcount and container clear",
        evidence: "② census; ③ arrival unproven",
        status: SubsetStatus::Open,
        location: "system.rs",
        capability: "adapter-only string-cell policy",
        gap: "managed string heap",
        api: &[],
    },
    SubsetEntry {
        item: "VMT slot dispatch",
        evidence: "② census; ③ arrival unproven",
        status: SubsetStatus::Open,
        location: "system.rs",
        capability: "adapter-only object model",
        gap: "virtual dispatch",
        api: &[],
    },
    SubsetEntry {
        item: "Random LCG and the expression operators (random, is animeted)",
        evidence: "② census; bsxx.dat expressions",
        status: SubsetStatus::Pending,
        location: "system.rs (expression evaluator)",
        capability: "adapter-only seed policy, crysirror_core session seeds",
        gap: "unclassified helper body",
        api: &["native:1ffbf0", "expr:random", "expr:is animeted"],
    },
    SubsetEntry {
        item: "Script variables and object fields (#day, #result, #select_*, @museum_state)",
        evidence: "② variable table; ③ arrival unproven",
        status: SubsetStatus::Pending,
        location: "vm.rs (02.10c)",
        capability: "adapter-only variable store",
        gap: "variable store",
        api: &[],
    },
    SubsetEntry {
        item: "Text and UI (message window, name, choices, info window, scroll bar)",
        evidence: "③ minimal path title/enter",
        status: SubsetStatus::Implemented,
        location: "crysirror_text binding (02.10c)",
        capability: "crysirror_text and crysirror_scene layers",
        gap: "",
        api: &[],
    },
    SubsetEntry {
        item: "Input consumption (click, wheel, key to script wait)",
        evidence: "③ minimal path title/enter",
        status: SubsetStatus::Implemented,
        location: "vm.rs (02.10c)",
        capability: "crysirror_core InputFrame",
        gap: "",
        api: &[],
    },
    SubsetEntry {
        item: "Image, composition and layers (backgrounds, panels, buttons)",
        evidence: "③ minimal path title/first scene",
        status: SubsetStatus::Implemented,
        location: "image.rs/layout.rs",
        capability: "crysirror_image and crysirror_scene",
        gap: "",
        api: &[],
    },
    SubsetEntry {
        item: "Audio (BGM, SE, voice)",
        evidence: "③ audio opcodes 0x2C–0x31; data/bgm.bsa, sesys.bsa, VoiceNN/VoiceETC.bsa",
        status: SubsetStatus::Implemented,
        location: "vm.rs#Machine::exec_audio, audio.rs#AudioCatalog",
        capability: "crysirror_core Command::PlayAudio/StopAudio/SetAudioGain",
        gap: "",
        api: &[],
    },
    SubsetEntry {
        item: "Save OutputData and InputData",
        evidence: "① boot.lua 42-54; ③ in-game F5/F9 on bishop/rewrite/no000",
        status: SubsetStatus::Implemented,
        location: "vm.rs + save.rs",
        capability: "crysirror_core Save mount",
        gap: "",
        api: &["global:OutputData", "global:InputData"],
    },
    SubsetEntry {
        item: "Variable-operand call targets (53 op 0x60 records)",
        evidence: "② census",
        status: SubsetStatus::Open,
        location: "system.rs",
        capability: "adapter-only variable store",
        gap: "dynamic target",
        api: &[],
    },
];

/// Run one native target with the script-visible arguments in order.
///
/// `machine` is the record machine the call came from (the 0x60/0x231 seam in
/// [`crate::vm::Machine::step`]) and supplies the program counter for the
/// failure text; `host` is the host boundary a row may reach. No `Handled`
/// leaf reads either today — the three complete contracts are pure functions
/// of `args` — so the parameters are threaded to the row dispatch for the
/// host-bound rows (win32, `ForceDirectories`, save) without a second
/// dispatcher. The record machine passes no script values yet: a record's
/// argument block is guest memory (record+8 for 0x231, the pushed token for
/// 0x60) and its translation into script values is unproven, so an argumented
/// row refuses on arity instead of receiving fabricated values.
///
/// A `Handled` row runs its complete contract, an `OriginalNoop` row returns
/// no values, and an `Open` row or an id outside the inventory fails with the
/// id (and, for `Open`, the gap).
pub fn call_native(
    machine: &mut Machine,
    host: &mut dyn HostServices,
    id: &str,
    args: &[Value],
) -> Result<Vec<Value>> {
    let Some(row) = entry(id) else {
        bail!(
            "native call `{id}` is not in the Bishop API inventory at script pc 0x{:x}",
            machine.pc()
        );
    };
    match row.status {
        Status::Handled => dispatch(machine, host, id, args),
        Status::OriginalNoop => Ok(Vec::new()),
        Status::Open => bail!(
            "native call `{id}` is Open ({gap}) at script pc 0x{pc:x}: {purpose}",
            gap = row.gap,
            pc = machine.pc(),
            purpose = row.purpose
        ),
    }
}

/// The `Handled` contracts. A row marked `Handled` without an arm here fails
/// on its own name instead of returning a value.
fn dispatch(
    machine: &mut Machine,
    host: &mut dyn HostServices,
    id: &str,
    args: &[Value],
) -> Result<Vec<Value>> {
    // The seam's context is threaded to the row contract so a host-needing
    // row lands in this dispatch; the two save bindings record their request
    // on the machine the next tick consumes.
    let _ = host;
    match id {
        "native:201abc" => wide_string_length(args),
        "native:207444" => nul_terminated_length(args),
        "native:229a58" => extract_file_path(args),
        "global:OutputData" => {
            machine.record_save_binding(true, args)?;
            Ok(Vec::new())
        }
        "global:InputData" => {
            machine.record_save_binding(false, args)?;
            Ok(Vec::new())
        }
        other => bail!("native call `{other}` is Handled but has no contract"),
    }
}

/// First argument as UTF-8 text; anything else fails naming the call.
fn text_argument<'a>(id: &str, args: &'a [Value]) -> Result<&'a str> {
    match args.first() {
        Some(Value::Str(bytes)) => std::str::from_utf8(bytes)
            .map_err(|error| anyhow::anyhow!("native call `{id}` argument is not UTF-8: {error}")),
        Some(other) => bail!(
            "native call `{id}` expects a string argument, found {}",
            other.type_name()
        ),
        None => bail!("native call `{id}` expects one argument, found none"),
    }
}

/// `0x601abc` (`rtl.WideStringLength`): `test eax,eax; je -> 0;
/// mov eax,[eax-4]; shr eax,1; ret`. A nil string yields 0, otherwise the
/// number of UTF-16 code units, so a surrogate pair counts as two.
fn wide_string_length(args: &[Value]) -> Result<Vec<Value>> {
    const ID: &str = "native:201abc";
    match args.first() {
        Some(Value::Nil) => Ok(vec![Value::Int(0)]),
        None => bail!("native call `{ID}` expects one argument, found none"),
        Some(_) => {
            let text = text_argument(ID, args)?;
            Ok(vec![Value::Int(text.encode_utf16().count() as i64)])
        }
    }
}

/// `0x607444` (`rtl-strscan`): `mov ecx,-1; xor al,al; repne scasb;
/// mov eax,-2; sub eax,ecx; ret` — the byte count before the first NUL, or the
/// whole string. The body has no nil guard, so nil fails instead of yielding a
/// length.
fn nul_terminated_length(args: &[Value]) -> Result<Vec<Value>> {
    const ID: &str = "native:207444";
    match args.first() {
        Some(Value::Str(bytes)) => {
            let length = bytes.iter().position(|&byte| byte == 0).unwrap_or(bytes.len());
            Ok(vec![Value::Int(length as i64)])
        }
        Some(other) => bail!(
            "native call `{ID}` expects a string argument, found {}",
            other.type_name()
        ),
        None => bail!("native call `{ID}` expects one argument, found none"),
    }
}

/// `0x229a58` (`sysutils.ExtractFilePath`): `Copy(S,1,LastDelimiter("\:",S))`
/// over the two-character delimiter set at `0x629a84` (`\` then `:`). A string
/// with neither delimiter yields the empty string; run 56 recorded exactly
/// that for a bare script token.
fn extract_file_path(args: &[Value]) -> Result<Vec<Value>> {
    let text = text_argument("native:229a58", args)?;
    let end = text.rfind(['\\', ':']).map_or(0, |at| at + 1);
    Ok(vec![Value::bytes(&text.as_bytes()[..end])])
}
