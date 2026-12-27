//! Scenarios for the coverage stage (M1.5c Task 38, R84). Builders only: the
//! tests that use them live in `review-core`. Every name here is invented.
//!
//! Each scenario changes `src/a.rs` (or, for the shared-directory builder, the
//! `a.rs` of each directory) between `base` and `head`. Everything else is the
//! same in both commits.

use std::collections::BTreeMap;

use super::hash_blob;
use super::hostile::{commit_tree, literal_tree};
use crate::{RepoBuilder, Scenario};

fn blob_of(repo: &mut RepoBuilder, blobs: &mut BTreeMap<Vec<u8>, String>, bytes: &[u8]) -> String {
    if let Some(oid) = blobs.get(bytes) {
        return oid.clone();
    }
    let oid = hash_blob(repo, bytes);
    blobs.insert(bytes.to_vec(), oid.clone());
    oid
}

/// `src/a.rs` changes from `old` to `new`. The root also has `tests/`, which
/// holds the files of `tests` (name, bytes). With `as_given` the entries of
/// `tests` and of the root are in the order given (the root puts `tests` before
/// `src`): trees that no git client writes, whose entries mean the same.
///
/// Not git-safe (R17b): exported by name only. It runs no program, and git is
/// not called after the last write.
pub fn coverage_tests_dir(
    tests: &[(&str, &[u8])],
    old: &[u8],
    new: &[u8],
    as_given: bool,
) -> Scenario {
    let mut repo = RepoBuilder::new();
    let mut blobs = BTreeMap::new();
    let (old, new) = (
        blob_of(&mut repo, &mut blobs, old),
        blob_of(&mut repo, &mut blobs, new),
    );
    let ids: Vec<(&str, String)> = tests
        .iter()
        .map(|(n, b)| (*n, blob_of(&mut repo, &mut blobs, b)))
        .collect();
    let mut rows: Vec<(&str, &str, &str)> = ids
        .iter()
        .map(|(n, id)| ("100644", *n, id.as_str()))
        .collect();
    if !as_given {
        rows.sort_by(|a, b| a.1.as_bytes().cmp(b.1.as_bytes()));
    }
    let dir = literal_tree(&mut repo, &rows);
    let mut root = |a: &str| {
        let src = literal_tree(&mut repo, &[("100644", "a.rs", a)]);
        if as_given {
            literal_tree(
                &mut repo,
                &[("40000", "tests", &dir), ("40000", "src", &src)],
            )
        } else {
            literal_tree(
                &mut repo,
                &[("40000", "src", &src), ("40000", "tests", &dir)],
            )
        }
    };
    let (before, after) = (root(&old), root(&new));
    let base = commit_tree(&mut repo, &before, None, "base");
    let head = commit_tree(&mut repo, &after, Some(&base), "head");
    Scenario { repo, base, head }
}

/// `pkg/m.py` changes from `old` to `new`. The root also has `tests/`, which
/// holds the files of `tests` (name, bytes), for the Python import tier (R85).
/// With `as_given` the entries of `tests` and of the root are in the order given
/// (the root puts `tests` before `pkg`): trees that no git client writes, whose
/// entries mean the same.
///
/// Not git-safe (R17b): exported by name only. It runs no program, and git is
/// not called after the last write.
pub fn coverage_py_tests_dir(
    tests: &[(&str, &[u8])],
    old: &[u8],
    new: &[u8],
    as_given: bool,
) -> Scenario {
    let mut repo = RepoBuilder::new();
    let mut blobs = BTreeMap::new();
    let (old, new) = (
        blob_of(&mut repo, &mut blobs, old),
        blob_of(&mut repo, &mut blobs, new),
    );
    let ids: Vec<(&str, String)> = tests
        .iter()
        .map(|(n, b)| (*n, blob_of(&mut repo, &mut blobs, b)))
        .collect();
    let mut rows: Vec<(&str, &str, &str)> = ids
        .iter()
        .map(|(n, id)| ("100644", *n, id.as_str()))
        .collect();
    if !as_given {
        rows.sort_by(|a, b| a.1.as_bytes().cmp(b.1.as_bytes()));
    }
    let dir = literal_tree(&mut repo, &rows);
    let mut root = |m: &str| {
        let pkg = literal_tree(&mut repo, &[("100644", "m.py", m)]);
        if as_given {
            literal_tree(
                &mut repo,
                &[("40000", "tests", &dir), ("40000", "pkg", &pkg)],
            )
        } else {
            literal_tree(
                &mut repo,
                &[("40000", "pkg", &pkg), ("40000", "tests", &dir)],
            )
        }
    };
    let (before, after) = (root(&old), root(&new));
    let base = commit_tree(&mut repo, &before, None, "base");
    let head = commit_tree(&mut repo, &after, Some(&base), "head");
    Scenario { repo, base, head }
}

/// `pkg/m.py` changes. `tests/` holds `test_x.py` as a file entry (mode 100644)
/// that names an empty tree object, and `test_y.py`, a real test (`test`): a
/// lying entry next to an honest one.
///
/// Not git-safe (R17b), like `coverage_tests_dir`.
pub fn coverage_py_lying_test(old: &[u8], new: &[u8], test: &[u8]) -> Scenario {
    let mut repo = RepoBuilder::new();
    let mut blobs = BTreeMap::new();
    let (old, new) = (
        blob_of(&mut repo, &mut blobs, old),
        blob_of(&mut repo, &mut blobs, new),
    );
    let test = blob_of(&mut repo, &mut blobs, test);
    let empty = literal_tree(&mut repo, &[]);
    let dir = literal_tree(
        &mut repo,
        &[
            ("100644", "test_x.py", &empty),
            ("100644", "test_y.py", &test),
        ],
    );
    let mut root = |m: &str| {
        let pkg = literal_tree(&mut repo, &[("100644", "m.py", m)]);
        literal_tree(
            &mut repo,
            &[("40000", "pkg", &pkg), ("40000", "tests", &dir)],
        )
    };
    let (before, after) = (root(&old), root(&new));
    let base = commit_tree(&mut repo, &before, None, "base");
    let head = commit_tree(&mut repo, &after, Some(&base), "head");
    Scenario { repo, base, head }
}

/// `src/a.rs` changes. `tests/` holds the name `a.rs` twice, as a blob (`test`)
/// and as a tree: a tree that git would refuse as a duplicate entry. The blob
/// comes first.
///
/// Not git-safe (R17b), like `coverage_tests_dir`.
pub fn coverage_repeated_name(old: &[u8], new: &[u8], test: &[u8]) -> Scenario {
    let mut repo = RepoBuilder::new();
    let mut blobs = BTreeMap::new();
    let (old, new) = (
        blob_of(&mut repo, &mut blobs, old),
        blob_of(&mut repo, &mut blobs, new),
    );
    let test = blob_of(&mut repo, &mut blobs, test);
    let inner = literal_tree(&mut repo, &[]);
    let dir = literal_tree(
        &mut repo,
        &[("100644", "a.rs", &test), ("40000", "a.rs", &inner)],
    );
    let mut root = |a: &str| {
        let src = literal_tree(&mut repo, &[("100644", "a.rs", a)]);
        literal_tree(
            &mut repo,
            &[("40000", "src", &src), ("40000", "tests", &dir)],
        )
    };
    let (before, after) = (root(&old), root(&new));
    let base = commit_tree(&mut repo, &before, None, "base");
    let head = commit_tree(&mut repo, &after, Some(&base), "head");
    Scenario { repo, base, head }
}

/// `src/a.rs` changes. `tests/` is one tree object of `total` entries: the
/// entry at index `at` is `a.rs` (a test), and every other entry is a file
/// `fNNNNNN.rs` that holds `filler`. The tree is in the order described (not
/// git's order), so an `at` past a scan's cap is never seen.
///
/// Not git-safe (R17b), like `coverage_tests_dir`.
pub fn coverage_wide_tests(
    total: usize,
    at: usize,
    old: &[u8],
    new: &[u8],
    test: &[u8],
) -> Scenario {
    assert!(at < total, "the test must be an entry");
    let mut repo = RepoBuilder::new();
    let mut blobs = BTreeMap::new();
    let (old, new) = (
        blob_of(&mut repo, &mut blobs, old),
        blob_of(&mut repo, &mut blobs, new),
    );
    let test = blob_of(&mut repo, &mut blobs, test);
    let filler = blob_of(&mut repo, &mut blobs, b"// filler\n");
    let names: Vec<String> = (0..total)
        .map(|i| {
            if i == at {
                "a.rs".to_owned()
            } else {
                format!("f{i:06}.rs")
            }
        })
        .collect();
    let rows: Vec<(&str, &str, &str)> = names
        .iter()
        .enumerate()
        .map(|(i, n)| ("100644", n.as_str(), if i == at { &test } else { &filler }))
        .map(|(m, n, id)| (m, n, id.as_str()))
        .collect();
    let dir = literal_tree(&mut repo, &rows);
    let mut root = |a: &str| {
        let src = literal_tree(&mut repo, &[("100644", "a.rs", a)]);
        literal_tree(
            &mut repo,
            &[("40000", "src", &src), ("40000", "tests", &dir)],
        )
    };
    let (before, after) = (root(&old), root(&new));
    let base = commit_tree(&mut repo, &before, None, "base");
    let head = commit_tree(&mut repo, &after, Some(&base), "head");
    Scenario { repo, base, head }
}

/// `dirs` directories `d000`, `d001` and so on of ONE tree object each commit:
/// the directory holds `a.rs` (changes from `old` to `new`) and `tests/`, which
/// holds `a.rs` (a test, `test`). A model of it has `dirs` changed files and
/// three tree objects in the head tree: the root, the directory and `tests`.
///
/// Not git-safe (R17b), like `coverage_tests_dir`.
pub fn coverage_shared_dirs(dirs: usize, old: &[u8], new: &[u8], test: &[u8]) -> Scenario {
    let mut repo = RepoBuilder::new();
    let mut blobs = BTreeMap::new();
    let (old, new) = (
        blob_of(&mut repo, &mut blobs, old),
        blob_of(&mut repo, &mut blobs, new),
    );
    let test = blob_of(&mut repo, &mut blobs, test);
    let tests = literal_tree(&mut repo, &[("100644", "a.rs", &test)]);
    let names: Vec<String> = (0..dirs).map(|i| format!("d{i:03}")).collect();
    let mut root = |a: &str| {
        let dir = literal_tree(
            &mut repo,
            &[("100644", "a.rs", a), ("40000", "tests", &tests)],
        );
        let rows: Vec<(&str, &str, &str)> = names
            .iter()
            .map(|n| ("40000", n.as_str(), dir.as_str()))
            .collect();
        literal_tree(&mut repo, &rows)
    };
    let (before, after) = (root(&old), root(&new));
    let base = commit_tree(&mut repo, &before, None, "base");
    let head = commit_tree(&mut repo, &after, Some(&base), "head");
    Scenario { repo, base, head }
}
