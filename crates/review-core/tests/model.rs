//! Tests for the review model: the analyzer version, degradation, rules and
//! config from the base, and determinism.

use review_core::{Options, analyzer_version};

fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[test]
fn analyzer_version_has_source_hash() {
    // The build script hashes src/ and exports the result at compile time.
    let hash = option_env!("REVIEW_CORE_SRC_HASH").expect("build.rs did not set the hash");
    assert!(is_hex64(hash), "not 64 lowercase hex characters: {hash:?}");
    let version = analyzer_version(&Options::default());
    assert!(is_hex64(&version), "{version:?}");
}

#[test]
fn analyzer_version_changes_with_options() {
    let default = analyzer_version(&Options::default());
    let other = [
        Options {
            max_blob_bytes: 10,
            ..Options::default()
        },
        Options {
            max_hunks: 1,
            ..Options::default()
        },
        Options {
            rename_percentage: 0.9,
            ..Options::default()
        },
        Options {
            rename_limit: 2,
            ..Options::default()
        },
    ];
    for opts in other {
        assert_ne!(analyzer_version(&opts), default, "{opts:?}");
    }
    assert_eq!(analyzer_version(&Options::default()), default);
}
