//! The crate README must state its own contract.
//!
//! These are structure assertions over checked-in text: they prove the document
//! names the mode, the profile, the writable namespace, the limits and the four
//! platform states. They cannot prove the statements are true.

use std::path::PathBuf;

fn crate_file(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

#[test]
fn test_readme_records_adopt_mode_and_profile() {
    let readme = crate_file("README.md");
    for required in [
        "`adopt`",
        "aoi-win32-x86-box8",
        "## Entry point",
        "## Mounts",
        "## Writable namespace",
        "dragon.sav",
        "## Encoding policy",
        "## Limits and remaining gaps",
        "## Platform matrix",
    ] {
        assert!(
            readme.contains(required),
            "README.md does not mention {required}"
        );
    }
    // The mode is a native-semantics claim, not an engine reimplementation: the
    // README must also say which side owns the decoders.
    assert!(
        readme.contains("aoi/iph"),
        "README.md names the shared decoder"
    );
    assert!(
        readme.contains("no pixel or PCM decoder exists in this crate")
            || readme.contains("No pixel or PCM decoder exists in this crate"),
        "README.md states that the crate owns no decoder"
    );
}

#[test]
fn test_platform_matrix_uses_four_states() {
    let readme = crate_file("README.md");
    let matrix = readme.split("## Platform matrix").nth(1).expect("a matrix");
    for state in [
        "not connected",
        "source implemented",
        "release compiled",
        "behavior observed",
    ] {
        assert!(
            matrix.contains(state),
            "the platform matrix never uses the state {state}"
        );
    }
    // Every target row is present, so a platform is never silently dropped.
    for target in ["Desktop (macOS", "PS Vita", "Switch", "Headless replay"] {
        assert!(
            matrix.contains(target),
            "the platform matrix has no {target} row"
        );
    }
}
