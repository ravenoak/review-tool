//! Every file that reaches `analyzer_version` is pinned to LF in the root
//! `.gitattributes` (issue #16, ADR 0012), so a CRLF checkout cannot change the
//! version. The file is parsed here with a few lines of code: git is never run.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Every file below `dir`, as `/`-separated paths relative to `root`.
fn walk(root: &Path, dir: &Path, out: &mut BTreeSet<String>) {
    for entry in fs::read_dir(dir).expect("read a directory") {
        let path = entry.expect("read an entry").path();
        if path.is_dir() {
            walk(root, &path, out);
        } else {
            out.insert(relative(root, &path));
        }
    }
}

fn relative(root: &Path, path: &Path) -> String {
    let path = fs::canonicalize(path).expect("canonicalize");
    let root = fs::canonicalize(root).expect("canonicalize");
    let parts: Vec<_> = path
        .strip_prefix(root)
        .expect("below the root")
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    parts.join("/")
}

/// Files the source reads at compile time with `include_bytes!` or
/// `include_str!`, resolved against the file that names them.
fn included(root: &Path, source_files: &BTreeSet<String>) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for file in source_files.iter().filter(|f| f.ends_with(".rs")) {
        let text = fs::read_to_string(root.join(file)).expect("read a source file");
        for macro_name in ["include_bytes!(\"", "include_str!(\""] {
            for piece in text.split(macro_name).skip(1) {
                let target = piece.split('"').next().expect("a quoted path");
                let dir = root.join(file).parent().expect("a parent").to_owned();
                found.insert(relative(root, &dir.join(target)));
            }
        }
    }
    found
}

/// The files whose bytes reach the analyzer version.
fn hashed_files() -> BTreeSet<String> {
    let root = root();
    let mut sources = BTreeSet::new();
    walk(&root, &root.join("crates/review-core/src"), &mut sources);
    let mut hashed = included(&root, &sources);
    // A guard on the scan itself: these are the includes today.
    for expected in [
        "Cargo.lock",
        "rust-toolchain.toml",
        "Cargo.toml",
        "crates/review-core/Cargo.toml",
        "crates/review-core/build.rs",
    ] {
        assert!(
            hashed.contains(expected),
            "analyzer_version no longer includes {expected}: update ADR 0012 and this test"
        );
    }
    hashed.extend(sources); // the build script hashes every file under src/
    hashed.insert("crates/review-core/build.rs".into());
    hashed
}

/// Whether the last rule that matches `path` and sets `eol` or `text` pins it
/// to LF (`eol=lf`, or `-text` for no conversion). Patterns are an exact path
/// or `dir/**`; anything else with a `*` is refused so no rule is skipped.
fn pinned_to_lf(attributes: &str, path: &str) -> bool {
    let mut pinned = false;
    for line in attributes.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let pattern = parts.next().expect("a pattern").trim_start_matches('/');
        let attrs: Vec<&str> = parts.collect();
        let matches = match pattern.strip_suffix("/**") {
            Some(dir) => path.starts_with(&format!("{dir}/")),
            None if pattern.contains('*') => {
                panic!("this test does not understand the pattern {pattern:?}")
            }
            None => pattern == path,
        };
        if !matches {
            continue;
        }
        if attrs.iter().any(|a| *a == "eol=lf" || *a == "-text") {
            pinned = true;
        } else if attrs
            .iter()
            .any(|a| a.starts_with("eol=") || a.starts_with("text"))
        {
            pinned = false;
        }
    }
    pinned
}

#[test]
fn every_hashed_file_is_pinned_to_lf() {
    let attributes = fs::read_to_string(root().join(".gitattributes"))
        .expect("the repo root needs a .gitattributes with eol=lf for the hashed files (#16)");
    let loose: Vec<String> = hashed_files()
        .into_iter()
        .filter(|f| !pinned_to_lf(&attributes, f))
        .collect();
    assert!(
        loose.is_empty(),
        "not pinned to LF in .gitattributes: {loose:?}"
    );
}

#[test]
fn the_matcher_follows_the_last_rule_and_rejects_unknown_patterns() {
    let rules = "# comment\n/a.toml eol=lf\n/dir/** -text\n/dir/crlf.rs eol=crlf\n";
    assert!(pinned_to_lf(rules, "a.toml"));
    assert!(pinned_to_lf(rules, "dir/x/y.rs"));
    assert!(!pinned_to_lf(rules, "dir/crlf.rs"));
    assert!(!pinned_to_lf(rules, "b.toml"));
    assert!(!pinned_to_lf(rules, "dirx/y.rs"));
    assert!(!pinned_to_lf("", "a.toml"));
    let refused = std::panic::catch_unwind(|| pinned_to_lf("*.rs eol=lf\n", "a.rs"));
    assert!(refused.is_err());
}
