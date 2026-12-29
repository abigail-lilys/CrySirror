// SPDX-License-Identifier: MIT
//! The 02.5 acceptance surface: the `API` denominator and `call_native`, and
//! the 02.10b six-unit native API subset.

use crysirror_bishop::system::{
    API, ApiEntry, SUBSET, Status, SubsetStatus, call_native, target_id,
};
use crysirror_bishop::vm::{BOOT_ARCHIVE, CANVAS, Config, Machine};
use crysirror_core::path::VfsPath;
use crysirror_core::service::{FileSystem, HostServices};
use crysirror_core::state::{ClientId, Command};
use crysirror_lua::Value;
use std::collections::{BTreeMap, BTreeSet};

const CLIENT: ClientId = ClientId(12);
const NOW: u64 = 9_000;

/// A host with no assets and no writable mount: the seam never boots the
/// machine, so the client identity and the host boundary are all it reads.
struct NoAssets;

impl FileSystem for NoAssets {
    fn read(&mut self, _: ClientId, _: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::NotFound)
    }

    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
}

impl HostServices for NoAssets {
    fn submit(&mut self, _: ClientId, _: &[Command]) -> crysirror_core::Result<()> {
        Ok(())
    }

    fn now_ms(&self) -> u64 {
        NOW
    }
}

fn machine() -> (Machine, NoAssets) {
    let config = Config {
        archives: vec![BOOT_ARCHIVE.to_owned()],
        canvas: CANVAS,
    };
    (Machine::new(CLIENT, config).expect("machine"), NoAssets)
}

fn open_rows() -> impl Iterator<Item = &'static ApiEntry> {
    API.iter().filter(|row| row.status == Status::Open)
}

/// The arguments one row needs at the seam. The two save bindings take
/// `(slot, data)`; every other exercised row takes one string.
fn row_arguments(id: &str) -> Vec<Value> {
    match id {
        "global:OutputData" | "global:InputData" => vec![Value::Int(0), Value::Nil],
        _ => vec![Value::str("x")],
    }
}

fn int_result(values: Vec<Value>) -> i64 {
    match values.as_slice() {
        [Value::Int(value)] => *value,
        other => panic!("expected one integer, got {other:?}"),
    }
}

fn text_result(values: Vec<Value>) -> String {
    match values.as_slice() {
        [Value::Str(bytes)] => String::from_utf8(bytes.to_vec()).expect("string result is UTF-8"),
        other => panic!("expected one string, got {other:?}"),
    }
}

/// No row may be half-implemented: `Handled` rows dispatch, `Open` rows fail
/// with their own name, and no row is `Partial` or silently empty.
#[test]
fn bishop_inventory_has_no_partial_rows() {
    assert_eq!(API.len(), 638);
    let (mut machine, mut host) = machine();
    let mut handled = 0;
    for row in API {
        assert!(!row.purpose.is_empty(), "{} carries no purpose", row.id);
        match row.status {
            Status::Handled => {
                handled += 1;
                assert!(
                    row.gap.is_empty(),
                    "{} is Handled but carries gap `{}`",
                    row.id,
                    row.gap
                );
                assert!(
                    call_native(&mut machine, &mut host, row.id, &row_arguments(row.id)).is_ok(),
                    "{} is Handled but has no contract",
                    row.id
                );
            }
            Status::OriginalNoop => {
                assert!(
                    row.gap.is_empty(),
                    "{} is OriginalNoop but carries gap `{}`",
                    row.id,
                    row.gap
                );
                assert!(
                    call_native(&mut machine, &mut host, row.id, &[])
                        .expect("an OriginalNoop row dispatches")
                        .is_empty(),
                    "{} is OriginalNoop but returns values",
                    row.id
                );
            }
            Status::Open => {
                assert!(
                    !row.gap.is_empty(),
                    "{} is Open without a gap",
                    row.id
                );
                let error = format!(
                    "{:#}",
                    call_native(&mut machine, &mut host, row.id, &[Value::str("x")])
                        .expect_err("an Open row must fail")
                );
                assert!(
                    error.contains(row.id),
                    "{} fails without its name: {error}",
                    row.id
                );
            }
        }
    }
    assert_eq!(handled, 5, "the Handled set is the three string contracts and the two save bindings");
}

/// The three complete contracts, exercised through `call_native`.
#[test]
fn bishop_native_call_dispatches_listed_api() {
    let (mut machine, mut host) = machine();
    // 0x601abc rtl.WideStringLength: UTF-16 code units; nil is 0.
    assert_eq!(
        int_result(call_native(&mut machine, &mut host, "native:201abc", &[Value::str("abc")]).unwrap()),
        3
    );
    assert_eq!(
        int_result(call_native(&mut machine, &mut host, "native:201abc", &[Value::str("武将")]).unwrap()),
        2
    );
    assert_eq!(
        int_result(
            call_native(&mut machine, &mut host, "native:201abc", &[Value::str("\u{1d11e}")])
                .unwrap()
        ),
        2,
        "a surrogate pair counts as two code units"
    );
    assert_eq!(
        int_result(call_native(&mut machine, &mut host, "native:201abc", &[Value::Nil]).unwrap()),
        0,
        "the body returns 0 for a nil string"
    );

    // 0x229a58 sysutils.ExtractFilePath: Copy(S,1,LastDelimiter("\:",S)).
    assert_eq!(
        text_result(
            call_native(
                &mut machine,
                &mut host,
                "native:229a58",
                &[Value::str(r"c:\game\data\x.bsg")]
            )
            .unwrap()
        ),
        r"c:\game\data\"
    );
    assert_eq!(
        text_result(
            call_native(
                &mut machine,
                &mut host,
                "native:229a58",
                &[Value::str(r"\\srv\share\f.txt")]
            )
            .unwrap()
        ),
        r"\\srv\share\"
    );
    assert_eq!(
        text_result(call_native(&mut machine, &mut host, "native:229a58", &[Value::str("d:x")]).unwrap()),
        "d:",
        "the colon is a delimiter too"
    );
    assert_eq!(
        text_result(
            call_native(&mut machine, &mut host, "native:229a58", &[Value::str("co010011")])
                .unwrap()
        ),
        "",
        "no delimiter yields the empty string"
    );

    // 0x607444 rtl-strscan: byte count before the first NUL.
    assert_eq!(
        int_result(
            call_native(&mut machine, &mut host, "native:207444", &[Value::bytes(b"abc\0tail")])
                .unwrap()
        ),
        3
    );
    assert_eq!(
        int_result(call_native(&mut machine, &mut host, "native:207444", &[Value::bytes(b"abc")]).unwrap()),
        3
    );

    let handled: Vec<&str> = API
        .iter()
        .filter(|row| row.status == Status::Handled)
        .map(|row| row.id)
        .collect();
    assert_eq!(
        handled,
        [
            "native:201abc",
            "native:207444",
            "native:229a58",
            "global:OutputData",
            "global:InputData",
        ]
    );
}

/// Ids are unique, and the id namespaces pin the denominator the 02.1 pass
/// produced: 580 immediate targets, 53 variable-operand records, 5 names.
#[test]
fn bishop_native_inventory_has_unique_ids() {
    let mut seen = BTreeSet::new();
    for row in API {
        assert!(seen.insert(row.id), "duplicate id {}", row.id);
    }

    let mut namespaces = BTreeMap::new();
    for row in API {
        let namespace = row.id.split(':').next().unwrap_or_default();
        *namespaces.entry(namespace).or_insert(0usize) += 1;
    }
    assert_eq!(namespaces.get("native"), Some(&580));
    assert_eq!(namespaces.get("dynamic"), Some(&53));
    assert_eq!(namespaces.get("global"), Some(&3));
    assert_eq!(namespaces.get("expr"), Some(&2));

    let mut statuses = BTreeMap::new();
    for row in API {
        *statuses.entry(row.status).or_insert(0usize) += 1;
    }
    assert_eq!(statuses.get(&Status::Handled), Some(&5));
    assert_eq!(statuses.get(&Status::Open), Some(&633));
    assert_eq!(statuses.get(&Status::OriginalNoop), None);
}

/// An id outside the inventory, and an id that is listed but `Open`, both fail
/// with the id in the message; matching is exact, not by prefix.
#[test]
fn bishop_unlisted_native_call_fails_with_name() {
    let (mut machine, mut host) = machine();
    let error = format!(
        "{:#}",
        call_native(&mut machine, &mut host, "native:00dead00", &[])
            .expect_err("an unlisted id must fail")
    );
    assert!(error.contains("native:00dead00"), "{error}");
    assert!(error.contains("not in the Bishop API inventory"), "{error}");

    let error = format!(
        "{:#}",
        call_native(&mut machine, &mut host, "global:LoadExScript", &[])
            .expect_err("a listed Open id must fail")
    );
    assert!(error.contains("global:LoadExScript"), "{error}");
    assert!(error.contains("script-named host call"), "{error}");

    assert!(
        call_native(&mut machine, &mut host, "native:201ab", &[]).is_err(),
        "prefix match is not a row"
    );
    assert!(call_native(&mut machine, &mut host, "", &[]).is_err());
}

/// Anchor: the six-unit subset maps row by row onto the shared capabilities
/// and the `system::API` dispatch.
///
/// Every subset row names its criterion, location and `adopt` boundary, and
/// the reference mirrors it. A finished row's inventory ids dispatch through
/// `call_native`; an unfinished row carries a gap and every
/// id it names fails with the id and that row's key. No census row is
/// promoted: the minimal-path arrival set is unproven (D3).
#[test]
fn bishop_native_subset_maps_to_shared_capabilities() {
    const DOC: &str = include_str!("../../../docs/native-api/bishop.md");
    let (mut machine, mut host) = machine();

    let mut statuses = BTreeMap::new();
    for row in SUBSET {
        for field in [row.item, row.evidence, row.location, row.capability] {
            assert!(!field.is_empty(), "`{}` carries an empty field", row.item);
        }
        *statuses.entry(row.status).or_insert(0usize) += 1;
        // The reference carries every row, its location and its boundary.
        assert!(
            DOC.contains(row.item),
            "bishop.md does not carry the subset row `{}`",
            row.item
        );
        assert!(
            DOC.contains(row.location),
            "bishop.md does not carry location `{}`",
            row.location
        );
        assert!(
            DOC.contains(row.capability),
            "bishop.md does not carry capability `{}`",
            row.capability
        );
        match row.status {
            SubsetStatus::Implemented => {
                assert!(
                    row.gap.is_empty(),
                    "`{}` is Implemented but carries gap `{}`",
                    row.item,
                    row.gap
                );
                for id in row.api {
                    let api = API
                        .iter()
                        .find(|api| api.id == *id)
                        .unwrap_or_else(|| panic!("`{}` names unlisted `{id}`", row.item));
                    assert_eq!(
                        api.status,
                        Status::Handled,
                        "`{}` lists `{id}` as implemented but the row is {:?}",
                        row.item,
                        api.status
                    );
                    assert!(
                        call_native(&mut machine, &mut host, id, &row_arguments(id)).is_ok(),
                        "`{}` lists `{id}` as implemented but it does not dispatch",
                        row.item
                    );
                }
            }
            SubsetStatus::Pending | SubsetStatus::Open => {
                assert!(
                    !row.gap.is_empty(),
                    "`{}` is unfinished without a gap",
                    row.item
                );
                for id in row.api {
                    let api = API
                        .iter()
                        .find(|api| api.id == *id)
                        .unwrap_or_else(|| panic!("`{}` names unlisted `{id}`", row.item));
                    assert_eq!(
                        api.status,
                        Status::Open,
                        "`{}` lists `{id}` as unfinished but the row is {:?}",
                        row.item,
                        api.status
                    );
                    let error = format!(
                        "{:#}",
                        call_native(&mut machine, &mut host, id, &[Value::str("x")])
                            .expect_err("an unfinished subset binding must fail")
                    );
                    assert!(error.contains(id), "`{}`: {error}", row.item);
                    assert!(error.contains(api.gap), "`{}`: {error}", row.item);
                }
            }
        }
    }
    assert_eq!(SUBSET.len(), 17, "the subset table drifted");
    assert_eq!(statuses.get(&SubsetStatus::Implemented), Some(&10));
    assert_eq!(statuses.get(&SubsetStatus::Pending), Some(&3));
    assert_eq!(statuses.get(&SubsetStatus::Open), Some(&4));

    // The implemented subset is reachable through the machine/host seam and
    // serves the shared string capability.
    assert_eq!(
        int_result(
            call_native(&mut machine, &mut host, "native:201abc", &[Value::str("abc")]).unwrap()
        ),
        3
    );
    assert_eq!(
        int_result(
            call_native(&mut machine, &mut host, "native:207444", &[Value::bytes(b"a\0b")]).unwrap()
        ),
        1
    );
    assert_eq!(
        text_result(
            call_native(&mut machine, &mut host, "native:229a58", &[Value::str(r"dir\f")]).unwrap()
        ),
        r"dir\"
    );
    assert_eq!(machine.pc(), 0, "the seam leaves the machine pc alone");
    assert!(
        machine.boot_chain().is_empty(),
        "no seam call boots the machine"
    );

    // The boot surface (①) is covered: every global/expr row is a subset id,
    // and the three complete contracts are the implemented census part.
    for api in API
        .iter()
        .filter(|api| api.id.starts_with("global:") || api.id.starts_with("expr:"))
    {
        assert!(
            SUBSET.iter().any(|row| row.api.contains(&api.id)),
            "{} is not in the subset table",
            api.id
        );
    }
    for id in ["native:201abc", "native:207444", "native:229a58"] {
        assert!(
            SUBSET.iter().any(|row| row.api.contains(&id)),
            "the Handled row {id} is not in the subset"
        );
    }

    // The adopt boundary of the six capability families is stated.
    for boundary in [
        "六单元原生 API subset",
        "共享能力映射（adopt 边界）",
        "crysirror_text",
        "crysirror_image",
        "crysirror_audio",
        "crysirror_core InputFrame",
        "crysirror_core Save mount",
    ] {
        assert!(DOC.contains(boundary), "bishop.md lacks `{boundary}`");
    }
}

/// Anchor: an unlisted binding, an unreached census target and an unfinished
/// subset row all fail by name, with the row's gap.
#[test]
fn bishop_native_subset_gap_fails_by_name() {
    let (mut machine, mut host) = machine();

    // The materialised target maps to its inventory id (VA - 0x400000).
    assert_eq!(target_id(0x005f_f724), "native:1ff724");
    assert_eq!(target_id(0x0061_f764), "native:21f764");
    assert_eq!(target_id(0x007d_98a8), "native:3d98a8");

    // Unreached or unimplemented bindings name the id and the row's key.
    for (id, gap) in [
        ("native:1ff724", "win32 import layer"),
        ("native:1ffbf0", "unclassified helper body"),
        ("native:21f764", "Delphi string-header operation"),
        ("dynamic:cb184f", "dynamic target"),
        ("global:LoadExScript", "script-named host call"),
    ] {
        let error = format!(
            "{:#}",
            call_native(&mut machine, &mut host, id, &[])
                .expect_err("an Open row must fail by name")
        );
        assert!(error.contains(id), "{id}: {error}");
        assert!(error.contains(gap), "{id}: {error}");
        assert!(error.contains("script pc 0x0"), "{id}: {error}");
    }

    // A target outside the inventory is not a row; a prefix is not a row.
    let error = format!(
        "{:#}",
        call_native(&mut machine, &mut host, &target_id(0x0040_0000), &[])
            .expect_err("an unlisted target must fail")
    );
    assert!(error.contains("native:000000"), "{error}");
    assert!(error.contains("not in the Bishop API inventory"), "{error}");
    assert!(call_native(&mut machine, &mut host, "native:201ab", &[]).is_err());

    // Every subset row that still names a binding fails the same way.
    for row in SUBSET
        .iter()
        .filter(|row| row.status != SubsetStatus::Implemented)
    {
        for id in row.api {
            let error = format!(
                "{:#}",
                call_native(&mut machine, &mut host, id, &[Value::str("x")])
                    .expect_err("an unfinished subset row must fail")
            );
            assert!(error.contains(id), "`{}`: {error}", row.item);
        }
    }
    assert_eq!(machine.pc(), 0);
    assert!(machine.boot_chain().is_empty(), "no gap call boots the machine");
}
