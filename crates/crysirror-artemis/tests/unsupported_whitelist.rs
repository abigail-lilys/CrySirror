//! Policy-refusal whitelist contract tests for Artemis `host_map`.

use crysirror_artemis::host_map::{
    self, Entry, Inventory, Namespace, Route, Row, State, UNSUPPORTED_WHITELIST,
};

const REFERENCE_DOC: &str = include_str!("../../../docs/native-api/artemis.md");

#[test]
fn artemis_unsupported_whitelist_covers_all_refusals_bidirectionally() {
    let inventory = Inventory::build();
    host_map::validate_unsupported_whitelist(inventory.rows(), UNSUPPORTED_WHITELIST)
        .expect("live inventory and UNSUPPORTED_WHITELIST agree bidirectionally");

    assert_eq!(UNSUPPORTED_WHITELIST.len(), 19);
    assert_eq!(inventory.count(State::Unsupported), UNSUPPORTED_WHITELIST.len());
    assert!(
        REFERENCE_DOC.contains("<!-- BEGIN GENERATED DISPATCH TABLES -->"),
        "docs/native-api/artemis.md is missing generated dispatch projection marker"
    );

    for row in inventory
        .rows()
        .iter()
        .filter(|row| row.entry.route.state() == State::Unsupported)
    {
        let pinned = host_map::unsupported_policy(row.namespace, row.entry.name)
            .unwrap_or_else(|| panic!("missing whitelist entry for {}", row.entry.name));
        let reason = row.entry.route.reason().expect("Route::Unsupported reason");
        assert_eq!(pinned.rationale, reason);
        assert!(!pinned.policy.label().is_empty());
        assert!(
            REFERENCE_DOC.contains(row.entry.name),
            "docs/native-api/artemis.md missing {}",
            row.entry.name
        );
        assert!(
            REFERENCE_DOC.contains(pinned.policy.label()),
            "docs/native-api/artemis.md missing policy label {}",
            pinned.policy.label()
        );
        assert!(
            REFERENCE_DOC.contains(reason),
            "docs/native-api/artemis.md missing rationale for {}",
            row.entry.name
        );
    }
}

#[test]
fn artemis_unsupported_whitelist_rejects_unlisted_or_drifted_refusal() {
    let base_rows = Inventory::build().rows().to_vec();

    let mut with_unlisted = base_rows.clone();
    with_unlisted.push(Row {
        namespace: Namespace::Tag,
        entry: Entry {
            name: "unlisted_refusal_tag",
            route: Route::Unsupported("unlisted policy refusal"),
        },
    });
    let unlisted_err = host_map::validate_unsupported_whitelist(&with_unlisted, UNSUPPORTED_WHITELIST)
        .expect_err("unlisted Route::Unsupported entry is rejected");
    assert!(unlisted_err.contains("unlisted_refusal_tag"), "{unlisted_err}");

    let mut with_empty_reason = base_rows.clone();
    with_empty_reason.push(Row {
        namespace: Namespace::Tag,
        entry: Entry {
            name: "empty_reason_tag",
            route: Route::Unsupported("   "),
        },
    });
    let empty_err =
        host_map::validate_unsupported_whitelist(&with_empty_reason, UNSUPPORTED_WHITELIST)
            .expect_err("unreasoned Route::Unsupported entry is rejected");
    assert!(empty_err.contains("empty_reason_tag"), "{empty_err}");

    let mut with_drifted_reason = base_rows.clone();
    let idx = with_drifted_reason
        .iter()
        .position(|row| row.namespace == Namespace::Tag && row.entry.name == "openbrowser")
        .expect("openbrowser in inventory");
    with_drifted_reason[idx].entry.route = Route::Unsupported("drifted policy rationale");
    let drift_err =
        host_map::validate_unsupported_whitelist(&with_drifted_reason, UNSUPPORTED_WHITELIST)
            .expect_err("drifted rationale is rejected");
    assert!(drift_err.contains("openbrowser"), "{drift_err}");

    let mut extra_whitelist = UNSUPPORTED_WHITELIST.to_vec();
    extra_whitelist.push(host_map::UnsupportedEntry {
        namespace: Namespace::Tag,
        name: "jump",
        policy: host_map::UnsupportedPolicy::HostContract,
        rationale: "not actually unsupported",
    });
    let state_err = host_map::validate_unsupported_whitelist(&base_rows, &extra_whitelist)
        .expect_err("non-Unsupported whitelist entry is rejected");
    assert!(state_err.contains("jump"), "{state_err}");
}
