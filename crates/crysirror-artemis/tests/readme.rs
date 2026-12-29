//! Documentation contract for this crate.
//!
//! The onboarding contract asks the adapter README to state the mode, the
//! entry points, the ABI profile, mounts, the writable namespace, the encoding
//! policy, the remaining gaps and a four-state platform matrix. It is checked
//! here so a rewrite cannot drop it silently.

const README: &str = include_str!("../README.md");

/// `YYYY-MM-DD` anywhere in the text.
fn has_iso_date(text: &str) -> bool {
    text.as_bytes().windows(10).any(|window| {
        window[4] == b'-'
            && window[7] == b'-'
            && &window[..2] == b"20"
            && window[..4].iter().all(u8::is_ascii_digit)
            && window[5..7].iter().all(u8::is_ascii_digit)
            && window[8..].iter().all(u8::is_ascii_digit)
    })
}

#[test]
fn test_readme_records_adopt_mode_and_profile() {
    assert!(README.contains("Mode: `adopt`"), "the adopt mode is not declared");
    for needle in [
        "crysirror_artemis::adapter::register",
        "artemis-pf8-v1",
        "root.pfs.000",
        "savedata/",
        "Encoding:",
        "## Limitations",
        "## Platform matrix",
        "detect/artemis.rs",
    ] {
        assert!(README.contains(needle), "README lost `{needle}`");
    }
    // The four platform states are named, not folded into one "supported".
    for state in [
        "not connected",
        "source implemented",
        "release compiled",
        "behavior observed",
    ] {
        assert!(README.contains(state), "platform state `{state}` is missing");
    }
    // Every module is listed as an entry point.
    for module in ["`pfs`", "`script`", "`bindings`", "`vm`", "`host_map`", "`adapter`"] {
        assert!(README.contains(module), "module `{module}` is not documented");
    }
}

